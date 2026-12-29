//! Local decoding, bounded frame scheduling and audio on the presentation machine.
use super::*;
mod clock;
mod pacing;
use av::{codec, format, frame, media};
use clock::AudioClock;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{bounded, Receiver, Sender};
use std::{
    io::Read,
    sync::atomic::{AtomicU32, AtomicU64},
    time::{Duration, Instant},
};

pub type InputFactory = Arc<
    dyn Fn(Arc<Controls>) -> std::result::Result<format::context::Input, av::Error> + Send + Sync,
>;

#[derive(Default)]
pub struct Controls {
    pub cancelled: Arc<AtomicBool>,
    pub paused: AtomicBool,
    pub volume: AtomicU32,
    pub position_ms: AtomicU64,
    pub buffering: AtomicBool,
    pub finished: AtomicBool,
    pub audio_active: AtomicBool,
    pub audio_eof: AtomicBool,
    pub video_ready: AtomicBool,
    pub audio_samples: AtomicU64,
    pub audio_rate: AtomicU32,
    pub source_bitrate: AtomicU64,
    pub audio_origin_us: AtomicU64,
    pub dropped: AtomicU64,
    pub underruns: AtomicU64,
    /// Packed physical output width/height. Zero preserves native resolution.
    pub(crate) render_bounds: AtomicU64,
    audio_clock: AudioClock,
}
impl Controls {
    // Use the same output-device clock as the presenter. A stalled or
    // unprimed device cannot advance this clock past delivered audio.
    fn late_for_audio(&self, seconds: f64) -> bool {
        if self.paused.load(Ordering::Relaxed)
            || !self.video_ready.load(Ordering::Acquire)
            || !self.audio_active.load(Ordering::Acquire)
        {
            return false;
        }
        let origin = self.audio_origin_us.load(Ordering::Relaxed) as f64 / 1_000_000.0;
        self.audio_clock
            .seconds(self.audio_rate.load(Ordering::Relaxed))
            .is_some_and(|time| origin + time > seconds + 0.065)
    }

    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            volume: AtomicU32::new(0),
            ..Self::default()
        })
    }
}
pub struct Frame {
    pub pixels: Arc<crate::image::RgbaImage>,
    pub seconds: f64,
}
pub struct Player {
    pub frames: Receiver<Frame>,
    pub notices: Receiver<String>,
    pub controls: Arc<Controls>,
}
impl Drop for Player {
    fn drop(&mut self) {
        self.controls.cancelled.store(true, Ordering::Relaxed);
    }
}
impl Player {
    pub fn file(path: std::path::PathBuf, start: f64) -> Result<Self> {
        Self::file_with_options(path, start, tracks::PlaybackOptions::default())
    }
    pub fn file_with_options(
        path: std::path::PathBuf,
        start: f64,
        options: tracks::PlaybackOptions,
    ) -> Result<Self> {
        let source = Some(path.clone());
        Self::spawn(
            move |stop| {
                format::input_with_interrupt(&path, move || stop.cancelled.load(Ordering::Relaxed))
            },
            start,
            Controls::new(),
            source,
            options,
            None,
        )
    }
    pub fn remote(
        open: InputFactory,
        start: f64,
        options: tracks::PlaybackOptions,
        controls: Arc<Controls>,
    ) -> Result<Self> {
        let factory = open.clone();
        Self::spawn(
            move |controls| factory(controls),
            start,
            controls,
            None,
            options,
            Some(open),
        )
    }
    pub fn stream(reader: impl Read + Send + 'static, start: f64) -> Result<Self> {
        Self::stream_with_controls(reader, start, Controls::new())
    }
    pub fn stream_with_controls(
        reader: impl Read + Send + 'static,
        start: f64,
        controls: Arc<Controls>,
    ) -> Result<Self> {
        Self::spawn(
            move |stop| {
                let io = format::context::StreamIo::from_read(reader)?;
                let mut opts = av::Dictionary::new();
                opts.set("probesize", "32768");
                opts.set("analyzeduration", "100000");
                format::input_from_stream_with_interrupt(
                    io,
                    Some("preview.ts"),
                    Some(opts),
                    move || stop.cancelled.load(Ordering::Relaxed),
                )
            },
            start,
            controls,
            None,
            tracks::PlaybackOptions::default(),
            None,
        )
    }
    fn spawn(
        open: impl FnOnce(Arc<Controls>) -> std::result::Result<format::context::Input, av::Error>
            + Send
            + 'static,
        start: f64,
        controls: Arc<Controls>,
        source: Option<std::path::PathBuf>,
        options: tracks::PlaybackOptions,
        remote: Option<InputFactory>,
    ) -> Result<Self> {
        init()?;
        let ctrl = controls.clone();
        // A stream cannot reopen its audio independently. MPEG-TS may deliver
        // video ahead of audio: leave enough bounded lookahead for the demuxer
        // to reach PCM without waiting for the audio-driven video clock.
        // Proxy frames are limited to 720p (32 frames use at most 113 MiB).
        let (decoded, queue) = bounded::<Frame>(if source.is_some() || remote.is_some() {
            1
        } else {
            32
        });
        let (show, frames) = bounded(1);
        let old = frames.clone();
        let (notice, notices) = bounded(8);
        let c = ctrl.clone();
        let clock_notice = notice.clone();
        std::thread::Builder::new()
            .name("star-video-clock".into())
            .spawn(move || schedule_frames(queue, show, old, c, clock_notice, start))?;
        std::thread::Builder::new()
            .name("star-video-decoder".into())
            .spawn(move || {
                let open_stop = ctrl.clone();
                let result = (|| -> Result<()> {
                    let mut input = open(open_stop)?;
                    ctrl.source_bitrate
                        .store(input.bit_rate().max(0) as u64, Ordering::Relaxed);
                    // The custom stream also observes cancellation while waiting for data.
                    let s = input
                        .streams()
                        .best(media::Type::Video)
                        .context("No video stream")?;
                    let index = s.index();
                    let time = s.time_base();
                    let parameters = s.parameters();
                    let mut video = if source.is_some() || remote.is_some() {
                        hardware::checked_decoder(&mut input, index)?
                    } else {
                        video_decoder(parameters)?
                    };
                    anyhow::ensure!(
                        u64::from(video.width()) * u64::from(video.height()) <= 32_000_000,
                        "Video exceeds preview limits"
                    );
                    let mut processor = if let Some(path) = &source {
                        Some(processing::Processor::new(
                            path,
                            &input,
                            &options.subtitle,
                            time,
                            start,
                            ctrl.cancelled.clone(),
                        )?)
                    } else if remote.is_some() {
                        Some(processing::Processor::new(
                            std::path::Path::new(""),
                            &input,
                            &tracks::Selection::Off,
                            time,
                            start,
                            ctrl.cancelled.clone(),
                        )?)
                    } else {
                        None
                    };
                    let native = source.is_some() || remote.is_some();
                    let mut scale = None;
                    // Local audio owns a separate demuxer: waiting for the video
                    // clock or converting a 4K frame must never starve the device.
                    let mut sound = if let Some(path) = source.clone() {
                        if options.audio != tracks::Selection::Off {
                            let audio_ctrl = ctrl.clone();
                            let audio_notice = notice.clone();
                            let selection = options.audio.clone();
                            std::thread::Builder::new()
                                .name("star-movie-audio".into())
                                .spawn(move || {
                                    if let Err(e) = local_audio(
                                        path,
                                        start,
                                        selection,
                                        &audio_ctrl,
                                        &audio_notice,
                                    ) {
                                        if !audio_ctrl.cancelled.load(Ordering::Relaxed) {
                                            tracing::warn!(error = %e, "Local movie audio failed");
                                            let _ = audio_notice.try_send(format!(
                                                "Audio unavailable; playing silently: {e:#}"
                                            ));
                                        }
                                    }
                                })?;
                        }
                        None
                    } else if let Some(factory) = remote.clone() {
                        if options.audio != tracks::Selection::Off {
                            let c = ctrl.clone();
                            let n = notice.clone();
                            let selection = options.audio.clone();
                            std::thread::Builder::new()
                                .name("star-original-audio".into())
                                .spawn(move || {
                                    let result =
                                        factory(c.clone()).map_err(anyhow::Error::from).and_then(
                                            |input| audio_input(input, start, selection, &c, &n),
                                        );
                                    if let Err(error) = result {
                                        c.audio_active.store(false, Ordering::Release);
                                        let _ = n.try_send(format!("Original audio: {error:#}"));
                                    }
                                })?;
                        }
                        None
                    } else {
                        open_audio(&input, &options.audio, &ctrl, &notice, 100)?
                    };
                    let local = native;
                    if start > 0.0 && local {
                        input.seek((start * 1_000_000.0) as i64, ..)?;
                    }
                    let mut skipped = 0;
                    let mut receive = |decoder: &mut codec::decoder::Video| -> Result<()> {
                        let mut f = frame::Video::empty();
                        while decoder.receive_frame(&mut f).is_ok() {
                            if ctrl.cancelled.load(Ordering::Relaxed) {
                                anyhow::bail!("Cancelled");
                            }
                            let timestamp = f.timestamp();
                            let seconds = timestamp.unwrap_or(0) as f64 * f64::from(time);
                            if local && seconds + 0.001 < start {
                                continue;
                            }
                            // Drop stale output before GPU readback and tone mapping.
                            // Still decode dependencies and force periodic progress
                            // across discontinuities in a damaged timestamp stream.
                            if local
                                && timestamp.is_some()
                                && skipped < 12
                                && ctrl.late_for_audio(seconds)
                            {
                                skipped += 1;
                                ctrl.dropped.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            skipped = 0;
                            let f = hardware::download(&f).context("Video frame transfer")?;
                            let started = Instant::now();
                            let processed = if let Some(processor) = &mut processor {
                                processor
                                    .fit_output(&f, ctrl.render_bounds.load(Ordering::Relaxed));
                                processor.process(&f).context("Video filters")?
                            } else {
                                hardware::download(&f)?
                            };
                            let bounds = if native {
                                (processed.width(), processed.height())
                            } else {
                                dimensions(processed.width(), processed.height(), 720)
                            };
                            let mut pixels = rgba(&processed, &mut scale, bounds)?;
                            if let Some(processor) = &mut processor {
                                processor.compose(&mut pixels, seconds, (f.width(), f.height()))?;
                            }
                            tracing::trace!(
                                decode_convert_us = started.elapsed().as_micros(),
                                width = bounds.0,
                                height = bounds.1,
                                "Video decoded"
                            );
                            ctrl.video_ready.store(true, Ordering::Release);
                            let mut item = Frame {
                                pixels: Arc::new(pixels),
                                seconds,
                            };
                            loop {
                                if ctrl.cancelled.load(Ordering::Relaxed) {
                                    anyhow::bail!("Cancelled");
                                }
                                match decoded.send_timeout(item, Duration::from_millis(20)) {
                                    Ok(()) => break,
                                    Err(crossbeam_channel::SendTimeoutError::Timeout(f)) => {
                                        item = f
                                    }
                                    Err(_) => anyhow::bail!("Playback closed"),
                                }
                            }
                        }
                        Ok(())
                    };
                    for (s, p) in input.packets() {
                        if ctrl.cancelled.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        if s.index() == index {
                            video.send_packet(&p).context("Video decode")?;
                            receive(&mut video)?;
                        } else if let Some((i, audio_time, d, o)) = &mut sound {
                            if s.index() == *i {
                                d.send_packet(&p)?;
                                o.drain(d, if local { start } else { 0.0 }, *audio_time)?;
                            }
                        }
                    }
                    video.send_eof()?;
                    receive(&mut video)?;
                    drop(decoded);
                    if let Some((_, audio_time, decoder, output)) = &mut sound {
                        decoder.send_eof()?;
                        output.drain(decoder, if local { start } else { 0.0 }, *audio_time)?;
                        ctrl.audio_eof.store(true, Ordering::Release);
                    }
                    while !ctrl.finished.load(Ordering::Relaxed)
                        && !ctrl.cancelled.load(Ordering::Relaxed)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    if !ctrl.cancelled.load(Ordering::Relaxed) {
                        let _ = notice.try_send(format!("Video preview: {e:#}"));
                    }
                }
            })?;
        Ok(Self {
            frames,
            notices,
            controls,
        })
    }
}
type Sound = (usize, av::Rational, codec::decoder::Audio, Audio);

fn open_audio(
    input: &format::context::Input,
    selection: &tracks::Selection,
    ctrl: &Arc<Controls>,
    notice: &Sender<String>,
    prebuffer_ms: usize,
) -> Result<Option<Sound>> {
    let Some(s) = tracks::audio_index(input, selection).and_then(|i| input.stream(i)) else {
        return Ok(None);
    };
    let mut decoder = codec::context::Context::from_parameters(s.parameters())?
        .decoder()
        .audio()?;
    if decoder.channel_layout().is_empty() {
        decoder.set_channel_layout(av::ChannelLayout::default(i32::from(decoder.channels())));
    }
    match Audio::open(&decoder, ctrl.clone(), prebuffer_ms) {
        Ok(output) => {
            tracing::info!(
                rate = output.rate,
                channels = output.channels,
                source_rate = decoder.rate(),
                source_channels = decoder.channels(),
                "Movie audio device opened"
            );
            let _ = notice.try_send(format!(
                "Audio · {} Hz · {} channels{}",
                output.rate,
                output.channels,
                if output.rate != decoder.rate() || output.channels != decoder.channels() as usize {
                    " · device conversion"
                } else {
                    " · source format"
                }
            ));
            Ok(Some((s.index(), s.time_base(), decoder, output)))
        }
        Err(e) => {
            let _ = notice.try_send(format!("Audio unavailable; playing silently: {e:#}"));
            Ok(None)
        }
    }
}

fn local_audio(
    path: std::path::PathBuf,
    start: f64,
    selection: tracks::Selection,
    ctrl: &Arc<Controls>,
    notice: &Sender<String>,
) -> Result<()> {
    let stop = ctrl.clone();
    let input =
        format::input_with_interrupt(&path, move || stop.cancelled.load(Ordering::Relaxed))?;
    audio_input(input, start, selection, ctrl, notice)
}
fn audio_input(
    mut input: format::context::Input,
    start: f64,
    selection: tracks::Selection,
    ctrl: &Arc<Controls>,
    notice: &Sender<String>,
) -> Result<()> {
    let Some((index, time, mut decoder, mut output)) =
        open_audio(&input, &selection, ctrl, notice, 100)?
    else {
        return Ok(());
    };
    if start > 0.0 {
        input.seek((start * 1_000_000.0) as i64, ..)?;
    }
    for (s, p) in input.packets() {
        if ctrl.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        if s.index() == index {
            decoder.send_packet(&p)?;
            output.drain(&mut decoder, start, time)?;
        }
    }
    decoder.send_eof()?;
    output.drain(&mut decoder, start, time)?;
    ctrl.audio_eof.store(true, Ordering::Release);
    // Keep the device alive until its final buffered samples have played.
    while !ctrl.cancelled.load(Ordering::Relaxed)
        && (output.producer.slots() < output.capacity || !ctrl.finished.load(Ordering::Relaxed))
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

// Commit/pop complete channel frames, never individual samples. A partial
// underrun must not swap left/right channels when the producer catches up.
type AudioFrame = [f32; 8];
struct AudioConsumer {
    ring: rtrb::Consumer<AudioFrame>,
    primed: bool,
    prebuffer: usize,
}
impl AudioConsumer {
    fn render<T: cpal::FromSample<f32>>(
        &mut self,
        data: &mut [T],
        channels: usize,
        ctrl: &Controls,
        device_latency: Duration,
    ) {
        let callback_ns = ctrl.audio_clock.elapsed_ns();
        let gain = ctrl.volume.load(Ordering::Relaxed).min(100) as f32 / 100.0;
        let running = !ctrl.paused.load(Ordering::Relaxed)
            && ctrl.video_ready.load(Ordering::Acquire)
            && ctrl.audio_active.load(Ordering::Acquire);
        if !self.primed
            && (self.ring.slots() >= self.prebuffer || ctrl.audio_eof.load(Ordering::Acquire))
        {
            self.primed = true;
        }
        let mut delivered = 0;
        let mut missed = false;
        // Device buffers are interleaved; chunks_mut also handles unusual
        // callback lengths without reading half of a source channel frame.
        for out in data.chunks_mut(channels) {
            let frame = if running && self.primed && out.len() == channels {
                match self.ring.pop() {
                    Ok(frame) => {
                        delivered += 1;
                        Some(frame)
                    }
                    Err(_) => {
                        self.primed = false;
                        missed = true;
                        None
                    }
                }
            } else {
                None
            };
            for (i, sample) in out.iter_mut().enumerate() {
                *sample = T::from_sample_(frame.map_or(0.0, |f| f[i] * gain));
            }
        }
        let first = ctrl.audio_samples.fetch_add(delivered, Ordering::Relaxed);
        if delivered > 0 {
            ctrl.audio_clock.publish(
                callback_ns.saturating_add(device_latency.as_nanos() as u64),
                first,
                first + delivered,
            );
        }
        if missed && !ctrl.audio_eof.load(Ordering::Acquire) {
            ctrl.underruns.fetch_add(1, Ordering::Relaxed);
            self.primed = false;
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        tracing::info!(
            underruns = self.ctrl.underruns.load(Ordering::Relaxed),
            played_frames = self.ctrl.audio_samples.load(Ordering::Relaxed),
            "Movie audio device closed"
        );
    }
}
struct Audio {
    _stream: cpal::Stream,
    producer: rtrb::Producer<AudioFrame>,
    capacity: usize,
    resample: av::software::resampling::Context,
    ctrl: Arc<Controls>,
    rate: u32,
    channels: usize,
    /// Device channel `i` takes FFmpeg channel `order[i]`.
    order: &'static [usize],
}

/// FFmpeg lays out its default 5.1 and 7.1 as FL FR FC LFE BL BR [SL SR].
/// ALSA, and PipeWire behind it, read six and eight channels as
/// FL FR RL RR FC LFE [SL SR]: without reordering, the centre (dialogue) is
/// played as rear-left and the LFE as rear-right, and a stereo downmix puts
/// speech in the left ear alone. CPAL reports no channel map, so only counts
/// whose ALSA order is fixed are used; others fall back to a supported count
/// and FFmpeg remixes. CoreAudio and WASAPI use FFmpeg's (WAVE) order.
fn device_order(channels: u16) -> Option<&'static [usize]> {
    const IDENTITY: [usize; 8] = [0, 1, 2, 3, 4, 5, 6, 7];
    if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        match channels {
            1 | 2 => Some(&IDENTITY[..channels as usize]),
            6 => Some(&[0, 1, 4, 5, 2, 3]),
            8 => Some(&[0, 1, 4, 5, 2, 3, 6, 7]),
            _ => None,
        }
    } else {
        (1..=8)
            .contains(&channels)
            .then(|| &IDENTITY[..channels as usize])
    }
}

impl Audio {
    fn open(
        decoder: &codec::decoder::Audio,
        ctrl: Arc<Controls>,
        prebuffer_ms: usize,
    ) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No audio device")?;
        let preferred = device.default_output_config()?;
        let supported = device
            .supported_output_configs()?
            .filter(|c| device_order(c.channels()).is_some())
            .map(|c| {
                let rate = decoder
                    .rate()
                    .clamp(c.min_sample_rate().0, c.max_sample_rate().0);
                let score = (u32::from(c.channels().abs_diff(decoder.channels())) * 100_000_000)
                    + rate.abs_diff(decoder.rate())
                    + if c.sample_format() == cpal::SampleFormat::F32 {
                        0
                    } else {
                        1
                    };
                (score, c.with_sample_rate(cpal::SampleRate(rate)))
            })
            .min_by_key(|(score, _)| *score)
            .map_or(preferred, |(_, c)| c);
        let config = supported.config();
        let channels = config.channels as usize;
        let rate = config.sample_rate.0;
        let order =
            device_order(config.channels).context("Unsupported audio device channel count")?;
        let capacity = rate as usize / 2;
        let (producer, ring) = rtrb::RingBuffer::new(capacity);
        let consumer = AudioConsumer {
            ring,
            primed: false,
            prebuffer: rate as usize * prebuffer_ms / 1000,
        };
        let mut consumer = Some(consumer);
        let c = ctrl.clone();
        ctrl.audio_rate.store(rate, Ordering::Relaxed);
        let error = |e| tracing::warn!(%e,"Video audio device error");
        macro_rules! stream {
            ($ty:ty) => {{
                let mut ring = consumer.take().unwrap();
                let c = c.clone();
                device.build_output_stream(
                    &config,
                    move |data: &mut [$ty], info| {
                        let timestamp = info.timestamp();
                        let latency = timestamp
                            .playback
                            .duration_since(&timestamp.callback)
                            .unwrap_or_default();
                        ring.render(data, channels, &c, latency);
                    },
                    error,
                    None,
                )?
            }};
        }
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => stream!(f32),
            cpal::SampleFormat::I16 => stream!(i16),
            cpal::SampleFormat::U16 => stream!(u16),
            cpal::SampleFormat::I32 => stream!(i32),
            cpal::SampleFormat::F64 => stream!(f64),
            _ => anyhow::bail!("Unsupported audio sample format"),
        };
        stream.play()?;
        let resample = av::software::resampling::Context::get(
            decoder.format(),
            decoder.channel_layout(),
            decoder.rate(),
            format::Sample::F32(format::sample::Type::Packed),
            av::ChannelLayout::default(channels as i32),
            rate,
        )?;
        Ok(Self {
            _stream: stream,
            producer,
            capacity,
            resample,
            ctrl,
            rate,
            channels,
            order,
        })
    }
    fn drain(
        &mut self,
        decoder: &mut codec::decoder::Audio,
        start: f64,
        time: av::Rational,
    ) -> Result<()> {
        let mut f = frame::Audio::empty();
        while decoder.receive_frame(&mut f).is_ok() {
            if start > 0.0
                && f.timestamp()
                    .is_some_and(|pts| pts as f64 * f64::from(time) + 0.001 < start)
            {
                continue;
            }
            if !self.ctrl.audio_active.load(Ordering::Relaxed) {
                let origin = f.timestamp().unwrap_or(0) as f64 * f64::from(time);
                self.ctrl
                    .audio_origin_us
                    .store((origin.max(0.0) * 1_000_000.0) as u64, Ordering::Relaxed);
                self.ctrl.audio_active.store(true, Ordering::Release);
            }
            let mut out = frame::Audio::empty();
            self.resample.run(&f, &mut out)?;
            let bytes = &out.data(0)[..out.samples() * out.channels() as usize * 4];
            for channel_bytes in bytes.chunks_exact(self.channels * 4) {
                let source = channel_bytes.as_chunks::<4>().0;
                let mut sample = [0.0; 8];
                for (slot, &from) in sample.iter_mut().zip(self.order) {
                    *slot = f32::from_ne_bytes(source[from]);
                }
                loop {
                    if self.ctrl.cancelled.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    match self.producer.push(sample) {
                        Ok(()) => break,
                        Err(rtrb::PushError::Full(v)) => {
                            sample = v;
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Blocking, bounded stream adapter. Only its decoder worker waits for data.
pub struct StreamReader {
    pub receiver: Receiver<Option<Vec<u8>>>,
    pub cancel: Arc<Controls>,
    pub consumed: Sender<usize>,
    pub current: std::io::Cursor<Vec<u8>>,
}
impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.cancel.cancelled.load(Ordering::Relaxed) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let n = self.current.read(out)?;
            if n > 0 {
                return Ok(n);
            }
            match self.receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(data)) => {
                    let _ = self.consumed.try_send(data.len());
                    self.current = std::io::Cursor::new(data);
                }
                Ok(None) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return Ok(0),
                Err(_) => {}
            }
        }
    }
}

// The first timed-out receive is part of the stall too. Excluding it moves
// the video clock ahead by 50 ms and presents buffered frames in a burst.
struct FrameClock {
    base: Instant,
    buffering_since: Option<Instant>,
}
impl FrameClock {
    fn new(base: Instant) -> Self {
        Self {
            base,
            buffering_since: None,
        }
    }
    fn starved(&mut self, wait_started: Instant) {
        self.buffering_since.get_or_insert(wait_started);
    }
    fn resume(&mut self, now: Instant) {
        if let Some(started) = self.buffering_since.take() {
            self.base += now.duration_since(started);
        }
    }
}

/// Frames are released this far ahead of audio to cover presentation latency.
const PRESENT_LEAD_SECONDS: f64 = 0.002;

fn schedule_frames(
    queue: Receiver<Frame>,
    show: Sender<Frame>,
    old: Receiver<Frame>,
    c: Arc<Controls>,
    clock_notice: Sender<String>,
    start: f64,
) {
    let mut clock = FrameClock::new(Instant::now());
    let mut timeline = pacing::Timeline::default();
    let mut cadence = pacing::Cadence::default();
    let mut first = None;
    let mut last_audio_samples = 0;
    let mut audio_progress = Instant::now();
    while !c.cancelled.load(Ordering::Relaxed) {
        let waiting_since = Instant::now();
        let f = match queue.recv_timeout(Duration::from_millis(50)) {
            Ok(f) => f,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                c.buffering.store(true, Ordering::Relaxed);
                clock.starved(waiting_since);
                continue;
            }
            Err(_) => break,
        };
        c.buffering.store(false, Ordering::Relaxed);
        clock.resume(Instant::now());
        // A paused seek still presents its first decoded frame.
        let initial = first.is_none();
        let origin = *first.get_or_insert(f.seconds);
        if first == Some(f.seconds) && c.position_ms.load(Ordering::Relaxed) == 0 {
            clock.base = Instant::now();
        }
        let mut observed = false;
        let presented = cadence.smooth(f.seconds);
        loop {
            if c.cancelled.load(Ordering::Relaxed) {
                return;
            }
            if !initial && c.paused.load(Ordering::Relaxed) {
                let t = Instant::now();
                std::thread::sleep(Duration::from_millis(10));
                audio_progress = Instant::now();
                clock.base += t.elapsed();
                timeline.reset();
                observed = false;
                continue;
            }
            let target = Duration::from_secs_f64((presented - origin).max(0.0));
            let samples = c.audio_samples.load(Ordering::Relaxed);
            if samples != last_audio_samples {
                last_audio_samples = samples;
                audio_progress = Instant::now();
            }
            // Acquire the initialized origin/rate before reading the clock.
            let audio_active = c.audio_active.load(Ordering::Acquire);
            let audio_time = c.audio_origin_us.load(Ordering::Relaxed) as f64 / 1_000_000.0
                + c.audio_clock
                    .seconds(c.audio_rate.load(Ordering::Relaxed))
                    .unwrap_or_else(|| {
                        c.audio_samples.load(Ordering::Relaxed) as f64
                            / f64::from(c.audio_rate.load(Ordering::Relaxed).max(1))
                    });
            let stalled = audio_progress.elapsed() > Duration::from_millis(250);
            let effective_audio = audio_time
                + if stalled {
                    audio_progress.elapsed().as_secs_f64()
                } else {
                    0.0
                };
            // Release at a precise deadline rather than polling: polling
            // the callback-anchored audio clock passes its jitter into frame
            // spacing (see `pacing`).
            let now = Instant::now();
            let due = if audio_active {
                if observed {
                    timeline.check(effective_audio, now);
                } else {
                    timeline.observe(effective_audio, now);
                    observed = true;
                }
                timeline
                    .deadline(presented - PRESENT_LEAD_SECONDS)
                    .unwrap_or(now)
            } else {
                timeline.reset();
                clock.base + target
            };
            if now >= due {
                break;
            }
            // Bounded so cancellation, pause and resyncs are still noticed.
            std::thread::sleep((due - now).min(Duration::from_millis(10)));
        }
        tracing::trace!(seconds = f.seconds, "Video frame scheduled");
        c.position_ms.store(
            ((start + f.seconds - origin) * 1000.0) as u64,
            Ordering::Relaxed,
        );
        if let Err(crossbeam_channel::TrySendError::Full(f)) = show.try_send(f) {
            let _ = old.try_recv();
            c.dropped.fetch_add(1, Ordering::Relaxed);
            let _ = show.try_send(f);
        }
    }
    c.finished.store(true, Ordering::Relaxed);
    let _ = clock_notice.try_send("Playback finished".into());
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn late_frames_follow_the_selected_audio_origin_and_respect_paused_seeks() {
        let c = Controls::new();
        c.audio_active.store(true, Ordering::Release);
        c.audio_origin_us.store(225_000_000, Ordering::Relaxed);
        c.audio_rate.store(48_000, Ordering::Relaxed);
        c.audio_clock.publish(0, 48_000, 48_000);
        assert!(!c.late_for_audio(225.0));
        c.video_ready.store(true, Ordering::Release);
        assert!(c.late_for_audio(225.8));
        assert!(!c.late_for_audio(225.96));
        c.paused.store(true, Ordering::Relaxed);
        assert!(!c.late_for_audio(225.0));
    }

    #[test]
    fn surround_reaches_alsa_in_its_channel_order() {
        // FFmpeg 5.1: FL FR FC LFE BL BR. ALSA: FL FR RL RR FC LFE.
        let ffmpeg = ["FL", "FR", "FC", "LFE", "BL", "BR", "SL", "SR"];
        let place = |n| -> Vec<&str> {
            device_order(n)
                .unwrap()
                .iter()
                .map(|&i| ffmpeg[i])
                .collect()
        };
        assert_eq!(place(2), ["FL", "FR"]);
        if cfg!(target_os = "linux") {
            assert_eq!(place(6), ["FL", "FR", "BL", "BR", "FC", "LFE"]);
            assert_eq!(place(8), ["FL", "FR", "BL", "BR", "FC", "LFE", "SL", "SR"]);
            // No fixed ALSA order: let FFmpeg remix to a count that has one.
            assert!(device_order(3).is_none() && device_order(4).is_none());
        }
    }
    #[test]
    fn preview_resize_restores_source_detail_without_reopening_playback() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("resize.mkv");
        assert!(std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=24",
                "-t",
                "2",
                "-c:v",
                "ffv1",
                "-y",
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let player = Player::file_with_options(
            path,
            0.0,
            tracks::PlaybackOptions {
                audio: tracks::Selection::Off,
                subtitle: tracks::Selection::Off,
            },
        )
        .unwrap();
        let mut last = -1.0;
        for (width, height, expected) in [
            (320_u64, 180_u64, (320, 180)),
            (1280, 720, (640, 360)),
            (160, 90, (160, 90)),
        ] {
            player
                .controls
                .render_bounds
                .store((width << 32) | height, Ordering::Relaxed);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let frame = player
                    .frames
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                assert!(frame.seconds > last, "Resize must not rewind playback");
                last = frame.seconds;
                if frame.pixels.dimensions() == expected {
                    break;
                }
                assert!(Instant::now() < deadline);
            }
        }
    }
    #[test]
    #[ignore = "Uses STAR_VIDEO_TEST_FILE for a bounded real-file playback diagnostic"]
    fn real_file_preview_seek_diagnostic() {
        let path = std::path::PathBuf::from(
            std::env::var_os("STAR_VIDEO_TEST_FILE").expect("STAR_VIDEO_TEST_FILE"),
        );
        let bounded = std::env::var_os("STAR_VIDEO_TEST_NATIVE").is_none();
        for position in [900.0, 1800.0, 600.0] {
            let player = Player::file_with_options(
                path.clone(),
                position,
                tracks::PlaybackOptions {
                    audio: if std::env::var_os("STAR_VIDEO_TEST_AUDIO").is_some() {
                        tracks::Selection::Auto
                    } else {
                        tracks::Selection::Off
                    },
                    subtitle: tracks::Selection::Off,
                },
            )
            .unwrap();
            if bounded {
                player
                    .controls
                    .render_bounds
                    .store((1280_u64 << 32) | 720, Ordering::Relaxed);
            }
            let began = Instant::now();
            let mut first = None;
            let mut last = 0.0;
            let mut frames = 0;
            let mut dimensions = (0, 0);
            while began.elapsed() < Duration::from_secs(4) {
                if let Ok(frame) = player.frames.recv_timeout(Duration::from_millis(100)) {
                    first.get_or_insert((began.elapsed().as_secs_f64(), frame.seconds));
                    last = frame.seconds;
                    frames += 1;
                    dimensions = frame.pixels.dimensions();
                    if frames == 1 {
                        if let Some(root) = std::env::var_os("STAR_VIDEO_TEST_CAPTURES") {
                            std::fs::create_dir_all(&root).unwrap();
                            frame
                                .pixels
                                .save(
                                    std::path::PathBuf::from(root)
                                        .join(format!("frame-{position:.0}.png")),
                                )
                                .unwrap();
                        }
                    }
                }
            }
            let (latency, start) = first.unwrap_or_else(|| {
                panic!(
                    "No frame: {:?}",
                    player.notices.try_iter().collect::<Vec<_>>()
                )
            });
            println!("seek={position} first_frame_s={latency:.3} frames={frames} media_s={:.3} dimensions={dimensions:?} underruns={} dropped={}", last - start, player.controls.underruns.load(Ordering::Relaxed), player.controls.dropped.load(Ordering::Relaxed));
            assert!(start >= position - 0.001);
            if bounded {
                assert!(dimensions.0 <= 1280 && dimensions.1 <= 720);
            }
            assert!(frames > 1);
        }
    }
    #[test]
    fn buffering_recovery_keeps_frames_paced() {
        let start = Instant::now();
        let mut clock = FrameClock::new(start);
        // Last frame was at 40 ms; the next receive times out at 90 ms.
        // A second timeout must not replace that first wait's origin.
        clock.starved(start + Duration::from_millis(40));
        clock.starved(start + Duration::from_millis(90));
        let recovered = start + Duration::from_millis(140);
        clock.resume(recovered);
        assert_eq!(clock.base + Duration::from_millis(40), recovered);
        assert_eq!(
            clock.base + Duration::from_millis(80),
            recovered + Duration::from_millis(40)
        );
        // Normal receives do not shift the clock again.
        clock.resume(recovered + Duration::from_millis(1));
        assert_eq!(
            clock.base + Duration::from_millis(80),
            recovered + Duration::from_millis(40)
        );
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    fn setup() -> (rtrb::Producer<AudioFrame>, AudioConsumer, Arc<Controls>) {
        let (producer, ring) = rtrb::RingBuffer::new(16);
        let ctrl = Controls::new();
        ctrl.volume.store(100, Ordering::Relaxed);
        ctrl.audio_active.store(true, Ordering::Relaxed);
        ctrl.video_ready.store(true, Ordering::Release);
        (
            producer,
            AudioConsumer {
                ring,
                primed: false,
                prebuffer: 3,
            },
            ctrl,
        )
    }
    fn stereo(left: f32, right: f32) -> AudioFrame {
        let mut frame = [0.0; 8];
        frame[0] = left;
        frame[1] = right;
        frame
    }

    #[test]
    fn startup_and_recovery_wait_for_audio_reserve() {
        let (mut producer, mut consumer, ctrl) = setup();
        producer.push(stereo(0.25, -0.25)).unwrap();
        let mut out = [1.0_f32; 4];
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.0; 4]);
        assert_eq!(ctrl.audio_samples.load(Ordering::Relaxed), 0);
        assert_eq!(ctrl.underruns.load(Ordering::Relaxed), 0);
        for _ in 0..2 {
            producer.push(stereo(0.25, -0.25)).unwrap();
        }
        let mut out = [0.0_f32; 8];
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.25, -0.25, 0.25, -0.25, 0.25, -0.25, 0.0, 0.0]);
        assert_eq!(ctrl.underruns.load(Ordering::Relaxed), 1);
        producer.push(stereo(0.5, -0.5)).unwrap();
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.0; 8]);
        for _ in 0..2 {
            producer.push(stereo(0.5, -0.5)).unwrap();
        }
        consumer.render(&mut out[..4], 2, &ctrl, Duration::ZERO);
        assert_eq!(&out[..4], &[0.5, -0.5, 0.5, -0.5]);
    }

    #[test]
    fn partial_callback_never_splits_channels_and_pause_keeps_buffer() {
        let (mut producer, mut consumer, ctrl) = setup();
        for _ in 0..3 {
            producer.push(stereo(0.25, -0.75)).unwrap();
        }
        let mut out = [0.0_f32; 3];
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.25, -0.75, 0.0]);
        ctrl.paused.store(true, Ordering::Relaxed);
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.0; 3]);
        assert_eq!(ctrl.audio_samples.load(Ordering::Relaxed), 1);
        ctrl.paused.store(false, Ordering::Relaxed);
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.25, -0.75, 0.0]);
        assert_eq!(ctrl.audio_samples.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn short_audio_tail_plays_without_false_underrun_or_video_start_race() {
        let (mut producer, mut consumer, ctrl) = setup();
        ctrl.audio_active.store(false, Ordering::Release);
        let mut startup = [1.0_f32; 4];
        consumer.prebuffer = 0; // Even without preroll, wait for the first audio packet.
        consumer.render(&mut startup, 2, &ctrl, Duration::ZERO);
        assert_eq!(startup, [0.0; 4]);
        assert_eq!(ctrl.underruns.load(Ordering::Relaxed), 0);
        ctrl.audio_active.store(true, Ordering::Release);
        producer.push(stereo(0.25, -0.25)).unwrap();
        ctrl.audio_eof.store(true, Ordering::Release);
        ctrl.video_ready.store(false, Ordering::Release);
        let mut out = [0.0_f32; 4];
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.0; 4]);
        ctrl.video_ready.store(true, Ordering::Release);
        consumer.render(&mut out, 2, &ctrl, Duration::ZERO);
        assert_eq!(out, [0.25, -0.25, 0.0, 0.0]);
        assert_eq!(ctrl.audio_samples.load(Ordering::Relaxed), 1);
        assert_eq!(ctrl.underruns.load(Ordering::Relaxed), 0);
    }
}
