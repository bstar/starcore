//! Live layers below ordinary scene artwork. No media decoder is involved.
use super::{
    live_canvas::{self, Descriptor},
    protocol::{CanvasDrag, Component, Scene, Viewport},
};
use crate::image::RgbaImage;
use anyhow::{ensure, Result};
use std::{
    collections::HashMap,
    io::Write,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};
use tempfile::{NamedTempFile, TempDir};
static IMAGE_ID: AtomicU32 = AtomicU32::new(0x6c000000);
struct Layer {
    generation: u64,
    exact_sequence: Option<u64>,
    pixels: Arc<RgbaImage>,
    dirty: bool,
    image: Option<u32>,
    files: Vec<NamedTempFile>,
    view: Option<crate::content_view::ContentView>,
    presented_at: Option<std::time::Instant>,
    inline_interval: std::time::Duration,
}

pub(crate) fn drag_directory() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    if std::env::var("STAR_CANVAS_DRAG").as_deref() != Ok("1") {
        return None;
    }
    let path = std::path::PathBuf::from(std::env::var_os("STARPORT_PREVIEW_DIR")?);
    let meta = path.symlink_metadata().ok()?;
    (path.is_absolute()
        && meta.is_dir()
        && meta.mode() & 0o077 == 0
        && meta.uid() == rustix::process::geteuid().as_raw())
    .then_some(path)
}

pub(crate) struct Frontend {
    pub drag_dir: Option<std::path::PathBuf>,
    drag: Option<CanvasDrag>,
    versions: [u64; 3],
    layers: HashMap<String, Layer>,
    root: TempDir,
    terminal_files: bool,
    resizer: fast_image_resize::Resizer,
    stats_began: std::time::Instant,
    stats_frames: u64,
    stats_bytes: u64,
}
impl Frontend {
    pub fn new() -> Result<Self> {
        Ok(Self {
            drag_dir: None,
            drag: None,
            versions: [0; 3],
            layers: HashMap::new(),
            root: tempfile::Builder::new()
                .prefix("starcore-canvas-")
                .tempdir()?,
            terminal_files: true,
            resizer: fast_image_resize::Resizer::new(),
            stats_began: std::time::Instant::now(),
            stats_frames: 0,
            stats_bytes: 0,
        })
    }
    pub fn with_terminal_files(mut self, available: bool) -> Self {
        self.terminal_files = available;
        self
    }
    pub fn receive_pixels_exact(&mut self, frame: &super::pixel_stream::Pixels) -> Result<bool> {
        if self
            .layers
            .get(&frame.stream)
            .is_some_and(|l| l.generation > frame.generation)
        {
            return Ok(false);
        }
        let patch = frame.decode()?;
        let first = !self.layers.contains_key(&frame.stream);
        ensure!(
            !first || self.layers.len() < live_canvas::MAX_STREAMS,
            "Too many live layers"
        );
        if frame.base.is_none() {
            self.receive_pixels(frame.stream.clone(), frame.generation, Arc::new(patch))?;
            self.layers.get_mut(&frame.stream).unwrap().exact_sequence = Some(frame.sequence);
        } else {
            let layer = self
                .layers
                .get_mut(&frame.stream)
                .filter(|l| {
                    l.generation == frame.generation
                        && l.exact_sequence == frame.base
                        && l.pixels.dimensions() == (frame.width, frame.height)
                })
                .ok_or_else(|| anyhow::anyhow!("Lossless patch base is missing"))?;
            let image = Arc::make_mut(&mut layer.pixels);
            let [x, y, w, h] = frame.rect;
            for row in 0..h as usize {
                let dest = ((y as usize + row) * frame.width as usize + x as usize) * 4;
                let src = row * w as usize * 4;
                image.as_mut()[dest..dest + w as usize * 4]
                    .copy_from_slice(&patch.as_raw()[src..src + w as usize * 4]);
            }
            layer.exact_sequence = Some(frame.sequence);
            layer.dirty = true;
        }
        Ok(first)
    }
    pub fn receive_encoded(&mut self, frame: &live_canvas::EncodedFrame) -> Result<bool> {
        if self
            .layers
            .get(&frame.stream)
            .is_some_and(|l| l.generation > frame.generation)
        {
            return Ok(false);
        }
        ensure!(
            self.layers.contains_key(&frame.stream) || self.layers.len() < live_canvas::MAX_STREAMS,
            "Too many live layers"
        );
        let pixels = frame.decode()?;
        let first = !self.layers.contains_key(&frame.stream);
        let layer = self
            .layers
            .entry(frame.stream.clone())
            .or_insert_with(|| Layer {
                generation: frame.generation,
                exact_sequence: None,
                pixels: pixels.clone(),
                dirty: true,
                image: None,
                files: vec![],
                view: None,
                presented_at: None,
                inline_interval: INLINE_FRAME_INTERVAL,
            });
        layer.generation = frame.generation;
        layer.pixels = pixels;
        layer.dirty = true;
        Ok(first)
    }
    pub fn active(&self) -> bool {
        !self.layers.is_empty()
    }
    pub fn video_ready(&mut self) -> bool {
        self.layers.values_mut().all(|layer| {
            layer.files.retain(|file| file.path().exists());
            layer.files.len() < 3
        })
    }
    pub fn receive_pixels(
        &mut self,
        stream: String,
        generation: u64,
        pixels: Arc<RgbaImage>,
    ) -> Result<bool> {
        if self
            .layers
            .get(&stream)
            .is_some_and(|l| l.generation > generation)
        {
            return Ok(false);
        }
        ensure!(
            self.layers.contains_key(&stream) || self.layers.len() < live_canvas::MAX_STREAMS,
            "Too many live layers"
        );
        let first = !self.layers.contains_key(&stream);
        let layer = self.layers.entry(stream).or_insert_with(|| Layer {
            generation,
            exact_sequence: None,
            pixels: pixels.clone(),
            dirty: true,
            image: None,
            files: vec![],
            view: None,
            presented_at: None,
            inline_interval: INLINE_FRAME_INTERVAL,
        });
        layer.generation = generation;
        layer.pixels = pixels;
        layer.dirty = true;
        Ok(first)
    }
    pub fn receive(&mut self, d: &Descriptor, local: bool) -> Result<bool> {
        if self
            .layers
            .get(&d.stream)
            .is_some_and(|l| l.generation > d.generation)
        {
            return Ok(false);
        }
        ensure!(
            self.layers.contains_key(&d.stream) || self.layers.len() < live_canvas::MAX_STREAMS,
            "Too many live layers"
        );
        let first = !self.layers.contains_key(&d.stream);
        let pixels = match live_canvas::import(d, local) {
            Ok(pixels) => pixels,
            // Older retained controllers expire leases after two seconds. A
            // generation change/close can also retire a queued descriptor.
            // Acknowledge that obsolete frame and keep the last usable pixels.
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                tracing::warn!(stream = %d.stream, sequence = d.sequence, %error, "Discarding retired live frame");
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        let layer = self
            .layers
            .entry(d.stream.clone())
            .or_insert_with(|| Layer {
                exact_sequence: None,
                generation: d.generation,
                pixels: pixels.clone(),
                dirty: true,
                image: None,
                files: vec![],
                view: None,
                presented_at: None,
                inline_interval: INLINE_FRAME_INTERVAL,
            });
        layer.generation = d.generation;
        layer.pixels = pixels;
        layer.dirty = true;
        Ok(first)
    }
    pub fn close(&mut self, id: &str, generation: u64, out: &mut impl Write) -> Result<()> {
        if self
            .layers
            .get(id)
            .is_some_and(|l| l.generation <= generation)
        {
            if let Some(mut l) = self.layers.remove(id) {
                if let Some(i) = l.image.take() {
                    write!(out, "\x1b_Ga=d,d=I,i={i},q=2;\x1b\\")?;
                }
            }
        }
        Ok(())
    }
    pub fn set_drag(&mut self, drag: Option<CanvasDrag>) -> Result<()> {
        ensure!(drag.is_none_or(|d| d.valid()), "Invalid canvas drag");
        self.drag = drag;
        if let Some(root) = &self.drag_dir {
            let _ = std::fs::remove_file(root.join("drag.json"));
        }
        Ok(())
    }

    // The viewer supplies the private directory. Remote messages can select
    // neither paths nor filenames. Publish the manifest last and tag each
    // file so a reader racing a new frame cannot mix two revisions.
    fn publish_drag(&mut self) -> Result<()> {
        let (Some(root), Some(drag)) = (&self.drag_dir, self.drag) else {
            return Ok(());
        };
        let mut changed = false;
        for (index, name) in CanvasDrag::STREAMS.into_iter().enumerate() {
            let Some(layer) = self
                .layers
                .get(name)
                .filter(|l| l.generation == drag.generation)
            else {
                return Ok(());
            };
            let [w, h] = if index == 1 { drag.window } else { drag.size };
            ensure!(
                layer.pixels.dimensions() == (w, h),
                "Incorrect drag layer dimensions"
            );
            changed |= layer.dirty;
        }
        if !changed {
            return Ok(());
        }
        for (index, name) in CanvasDrag::STREAMS.into_iter().enumerate() {
            let layer = self.layers.get_mut(name).unwrap();
            if !layer.dirty {
                continue;
            }
            let mut file = NamedTempFile::new_in(root)?;
            self.versions[index] += 1;
            file.write_all(&self.versions[index].to_le_bytes())?;
            file.write_all(layer.pixels.as_raw())?;
            file.persist(root.join(format!("drag-{index}.rgba")))?;
            layer.dirty = false;
        }
        let mut meta = NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut meta, &(drag, self.versions))?;
        meta.persist(root.join("drag.json"))?;
        Ok(())
    }

    pub fn clear(&mut self, out: &mut impl Write) -> Result<()> {
        self.set_drag(None)?;
        for (_, mut l) in self.layers.drain() {
            if let Some(i) = l.image.take() {
                write!(out, "\x1b_Ga=d,d=I,i={i},q=2;\x1b\\")?;
            }
        }
        out.flush()?;
        Ok(())
    }
    pub fn invalidate(&mut self) {
        for l in self.layers.values_mut() {
            l.dirty = true;
        }
    }
    /// Remove terminal placements during a resize, retaining decoded pixels for
    /// the next scene. A screen clear/terminal clip invalidates their positions.
    pub fn hide(&mut self, out: &mut impl Write) -> Result<()> {
        for layer in self.layers.values_mut() {
            if let Some(image) = layer.image.take() {
                write!(out, "\x1b_Ga=d,d=I,i={image},q=2;\x1b\\")?;
            }
            layer.dirty = true;
        }
        out.flush()?;
        Ok(())
    }
    pub fn present(&mut self, scene: &Scene, v: Viewport, out: &mut impl Write) -> Result<()> {
        if scene.viewport.generation != v.generation
            || scene.viewport.width != v.width
            || scene.viewport.height != v.height
        {
            // A terminal resize is immediate; its replacement scene is
            // asynchronous. Geometry from the previous viewport is obsolete,
            // rather than an invalid canvas in the new viewport.
            return self.hide(out);
        }
        self.publish_drag()?;
        let visible: Vec<_> = scene
            .components
            .iter()
            .filter_map(|c| {
                if let Component::LiveCanvas { id, view, .. } = c {
                    Some((id, *view))
                } else {
                    None
                }
            })
            .collect();
        for (id, layer) in &mut self.layers {
            if self.drag_dir.is_some() && CanvasDrag::STREAMS.contains(&id.as_str()) {
                continue;
            }
            if !visible.iter().any(|(key, _)| *key == id) {
                if let Some(i) = layer.image.take() {
                    write!(out, "\x1b_Ga=d,d=I,i={i},q=2;\x1b\\")?;
                }
                layer.dirty = true;
            }
        }
        for (id, view) in visible {
            let Some(layer) = self.layers.get_mut(id) else {
                continue;
            };
            crate::content_view::ContentView::new(view.source, view.target)?;
            ensure!(
                u32::from(view.target.x) + u32::from(view.target.width) <= v.width
                    && u32::from(view.target.y) + u32::from(view.target.height) <= v.height,
                "Live canvas outside viewport"
            );
            if layer.view != Some(view) {
                layer.view = Some(view);
                layer.dirty = true;
            }
            if !self.terminal_files
                && layer
                    .presented_at
                    .is_some_and(|t| t.elapsed() < layer.inline_interval)
            {
                continue;
            }
            if !layer.dirty
                && layer
                    .presented_at
                    .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(2))
            {
                continue;
            }
            layer.files.retain(|f| f.path().exists());
            if layer.files.len() >= 3 {
                continue;
            }
            let [x, y, w, h] = view.fitted();
            let began = std::time::Instant::now();
            let width = (w.round() as u32).max(1);
            let height = (h.round() as u32).max(1);
            let scaled = if layer.pixels.dimensions() == (width, height) {
                std::borrow::Cow::Borrowed(layer.pixels.as_ref())
            } else {
                std::borrow::Cow::Owned(resize_preview(
                    &mut self.resizer,
                    layer.pixels.as_ref(),
                    width,
                    height,
                )?)
            };
            let cw = f64::from(v.width) / f64::from(v.columns);
            let ch = f64::from(v.height) / f64::from(v.rows);
            let col = (x / cw).floor() as u32;
            let row = (y / ch).floor() as u32;
            let ox = (x - f64::from(col) * cw).round() as u32;
            let oy = (y - f64::from(row) * ch).round() as u32;
            let image = IMAGE_ID.fetch_add(1, Ordering::Relaxed);
            write!(out, "\x1b[?2026h\x1b[{};{}H", row + 1, col + 1)?;
            if self.terminal_files {
                self.stats_bytes += scaled.as_raw().len() as u64;
                let mut file = tempfile::Builder::new()
                    .prefix("tty-graphics-protocol-")
                    .tempfile_in(self.root.path())?;
                file.write_all(scaled.as_raw())?;
                use base64::Engine as _;
                let path = base64::engine::general_purpose::STANDARD
                    .encode(file.path().as_os_str().as_encoded_bytes());
                write!(out,"\x1b_Ga=T,f=32,t=t,s={width},v={height},i={image},p=1,C=1,z=1,X={ox},Y={oy},q=2;{path}\x1b\\")?;
                layer.files.push(file);
            } else {
                let encoded = super::renderer::encode_pixels(&scaled)?;
                self.stats_bytes += encoded.len() as u64;
                layer.inline_interval = inline_interval(encoded.len());
                let chunks = encoded.as_bytes().chunks(4096);
                let count = chunks.len();
                for (i, chunk) in chunks.enumerate() {
                    let more = usize::from(i + 1 < count);
                    if i == 0 {
                        write!(
                            out,
                            "\x1b_Ga=T,f=100,t=d,i={image},p=1,C=1,z=1,X={ox},Y={oy},q=2,m={more};"
                        )?;
                    } else {
                        write!(out, "\x1b_Gm={more};")?;
                    }
                    out.write_all(chunk)?;
                    out.write_all(b"\x1b\\")?;
                }
            }
            if let Some(old) = layer.image.replace(image) {
                write!(out, "\x1b_Ga=d,d=I,i={old},q=2;\x1b\\")?;
            }
            out.write_all(b"\x1b[?2026l")?;
            out.flush()?;
            layer.dirty = false;
            self.stats_frames += 1;
            // Encoding and terminal writes count toward the frame interval;
            // adding a complete interval afterwards compounds latency.
            layer.presented_at = Some(began);
        }
        if self.stats_began.elapsed() >= std::time::Duration::from_secs(2) {
            if let Some(path) = std::env::var_os("STAR_CANVAS_STATS_FILE") {
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let seconds = self.stats_began.elapsed().as_secs_f64();
                    let record = serde_json::json!({"frames":self.stats_frames,"seconds":seconds,"fps":self.stats_frames as f64/seconds,"bytes":self.stats_bytes,"inline":!self.terminal_files});
                    let _ = writeln!(file, "{record}");
                }
            }
            tracing::debug!(
                frames = self.stats_frames,
                bytes = self.stats_bytes,
                elapsed_ms = self.stats_began.elapsed().as_millis(),
                inline = !self.terminal_files,
                "Live canvas presentation"
            );
            self.stats_frames = 0;
            self.stats_bytes = 0;
            self.stats_began = std::time::Instant::now();
        }
        Ok(())
    }
    pub fn active_streams(&self) -> Vec<String> {
        self.layers.keys().cloned().collect()
    }
}

const INLINE_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
// Legacy remote TTY images have no terminal decode acknowledgement. Keep their
// rate and payload budget conservative; local video frontends use file feedback.
// Slow terminal writes apply backpressure; only the latest decoded frame waits.
fn inline_interval(bytes: usize) -> std::time::Duration {
    std::time::Duration::from_secs_f64(bytes as f64 / (8. * 1024. * 1024.))
        .max(INLINE_FRAME_INTERVAL)
}

// Bilinear convolution preserves the existing Triangle preview filter, with
// SIMD acceleration. Reuse one scratch buffer rather than retaining one per
// stream. Source pixels and input coordinates are unchanged.
fn resize_preview(
    resizer: &mut fast_image_resize::Resizer,
    source: &RgbaImage,
    width: u32,
    height: u32,
) -> Result<RgbaImage> {
    let mut output = RgbaImage::new(width, height);
    let options = fast_image_resize::ResizeOptions::new()
        .resize_alg(fast_image_resize::ResizeAlg::Convolution(
            fast_image_resize::FilterType::Bilinear,
        ))
        .use_alpha(false);
    resizer.resize(source, &mut output, &options)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use live_canvas::{Frame, PixelFormat, Transport, Update};
    #[test]
    fn exact_pixels_apply_deltas_only_to_the_matching_base() {
        use super::super::pixel_stream::Pixels;
        let image =
            crate::image::RgbaImage::from_pixel(1600, 1000, crate::image::Rgba([10, 20, 30, 255]));
        let png = super::super::assets::encode_png(&image).unwrap();
        let mut frontend = Frontend::new().unwrap();
        let first = Pixels {
            stream: "terminal".into(),
            generation: 1,
            sequence: 1,
            base: None,
            width: 1600,
            height: 1000,
            rect: [0, 0, 1600, 1000],
            png,
        };
        frontend.receive_pixels_exact(&first).unwrap();
        assert_eq!(
            frontend.layers["terminal"].pixels.dimensions(),
            (1600, 1000)
        );
        let dot =
            crate::image::RgbaImage::from_pixel(1, 1, crate::image::Rgba([101, 102, 103, 255]));
        let patch = Pixels {
            sequence: 2,
            base: Some(1),
            rect: [1500, 900, 1, 1],
            png: super::super::assets::encode_png(&dot).unwrap(),
            ..first
        };
        frontend.receive_pixels_exact(&patch).unwrap();
        assert_eq!(
            frontend.layers["terminal"].pixels.get_pixel(1500, 900).0,
            [101, 102, 103, 255]
        );
        assert_eq!(
            frontend.layers["terminal"].pixels.get_pixel(0, 0).0,
            [10, 20, 30, 255]
        );
        assert!(frontend.receive_pixels_exact(&patch).is_err());
    }
    #[test]
    fn accelerated_preview_retains_bilinear_pixels_and_alpha() {
        let source = RgbaImage::from_fn(13, 9, |x, y| {
            crate::image::Rgba([(x * 17) as u8, (y * 29) as u8, 80, ((x + y) * 11) as u8])
        });
        let mut resizer = fast_image_resize::Resizer::new();
        for (width, height) in [(1, 1), (7, 5), (23, 17)] {
            let expected = crate::image::imageops::resize(
                &source,
                width,
                height,
                crate::image::imageops::FilterType::Triangle,
            );
            let actual = resize_preview(&mut resizer, &source, width, height).unwrap();
            assert_eq!(actual.dimensions(), expected.dimensions());
            assert!(actual
                .as_raw()
                .iter()
                .zip(expected.as_raw())
                .all(|(a, b)| a.abs_diff(*b) <= 2));
        }
    }
    #[test]
    fn legacy_inline_preview_limits_decode_load_and_bounds_large_payloads() {
        use std::time::{Duration, Instant};
        assert_eq!(inline_interval(100_000), INLINE_FRAME_INTERVAL);
        assert_eq!(inline_interval(8 * 1024 * 1024), Duration::from_secs(1));
        let mut frontend = Frontend::new().unwrap().with_terminal_files(false);
        let mut transport = Transport::new().unwrap();
        transport
            .submit(Update::Frame {
                stream: "demo".into(),
                generation: 1,
                frame: Frame {
                    width: 1,
                    height: 1,
                    stride: 4,
                    format: PixelFormat::Rgba8,
                    presentation_ns: 0,
                    pixels: Arc::new(vec![10, 20, 30, 255]),
                },
            })
            .unwrap();
        let frame = transport.flush_streamed().unwrap().pop().unwrap();
        frontend.receive_encoded(&frame).unwrap();
        let v = Viewport::default();
        let scene = scene(v, crate::native_surface::PixelRect::new(10, 10, 300, 200));
        frontend.present(&scene, v, &mut vec![]).unwrap();
        frontend.receive_encoded(&frame).unwrap();
        // Advance the presentation clock without sleeping.
        frontend.layers.get_mut("demo").unwrap().presented_at =
            Some(Instant::now() - Duration::from_millis(120));
        let mut output = vec![];
        frontend.present(&scene, v, &mut output).unwrap();
        assert!(!output.is_empty());
        frontend.receive_encoded(&frame).unwrap();
        frontend.layers.get_mut("demo").unwrap().presented_at = Some(Instant::now());
        output.clear();
        frontend.present(&scene, v, &mut output).unwrap();
        assert!(
            output.is_empty(),
            "a burst retains its latest frame rather than flooding the terminal"
        );
        assert!(frontend.layers["demo"].dirty);
    }
    #[test]
    fn ssh_terminal_receives_inline_pixels_without_reading_remote_files() {
        let mut transport = Transport::new().unwrap();
        transport
            .submit(Update::Frame {
                stream: "demo".into(),
                generation: 1,
                frame: Frame {
                    width: 1,
                    height: 1,
                    stride: 4,
                    format: PixelFormat::Rgba8,
                    presentation_ns: 0,
                    pixels: Arc::new(vec![10, 20, 30, 255]),
                },
            })
            .unwrap();
        let frame = transport.flush_streamed().unwrap().pop().unwrap();
        let mut frontend = Frontend::new().unwrap().with_terminal_files(false);
        frontend.receive_encoded(&frame).unwrap();
        let v = Viewport::default();
        let scene = scene(v, crate::native_surface::PixelRect::new(10, 10, 300, 200));
        let mut output = vec![];
        frontend.present(&scene, v, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("f=100,t=d"));
        assert!(!text.contains("t=t"));
        assert!(frontend.layers["demo"].files.is_empty());
        let encoded = text
            .split("\x1b_G")
            .skip(1)
            .filter_map(|s| {
                s.split_once(';')
                    .map(|(_, p)| p.split("\x1b\\").next().unwrap())
            })
            .collect::<String>();
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        let pixels = crate::image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(pixels.width(), 300);
        assert!((pixels.get_pixel(0, 0)[0] as i32 - 10).abs() < 8);
    }

    fn scene(viewport: Viewport, target: crate::native_surface::PixelRect) -> Scene {
        let buffer = crate::ratatui::buffer::Buffer::empty(crate::ratatui::layout::Rect::new(
            0,
            0,
            viewport.columns,
            viewport.rows,
        ));
        let mut scene = Scene::from_buffer(&buffer, viewport, 1);
        scene.components.push(Component::LiveCanvas {
            rect: super::super::protocol::Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            id: "demo".into(),
            view: crate::content_view::ContentView::new([1920, 1080], target).unwrap(),
            interactive: true,
        });
        scene
    }

    #[test]
    fn resize_hides_obsolete_geometry_and_reuses_pixels_for_the_new_scene() {
        use crate::native_surface::PixelRect;
        let mut frontend = Frontend::new().unwrap();
        frontend.layers.insert(
            "demo".into(),
            Layer {
                exact_sequence: None,
                generation: 1,
                pixels: Arc::new(RgbaImage::from_pixel(
                    1,
                    1,
                    crate::image::Rgba([10, 20, 30, 255]),
                )),
                dirty: true,
                image: None,
                files: vec![],
                view: None,
                presented_at: None,
                inline_interval: INLINE_FRAME_INTERVAL,
            },
        );
        let old = Viewport::default();
        let before = scene(old, PixelRect::new(900, 300, 280, 400));
        let mut output = vec![];
        frontend.present(&before, old, &mut output).unwrap();
        assert!(frontend.layers["demo"].image.is_some());
        let smaller = Viewport {
            width: 600,
            height: 400,
            columns: 50,
            rows: 20,
            generation: 2,
        };
        for viewport in [
            smaller,
            Viewport {
                generation: 1,
                ..smaller
            },
            Viewport {
                generation: 2,
                ..old
            },
        ] {
            output.clear();
            frontend.present(&before, viewport, &mut output).unwrap();
            assert!(!String::from_utf8_lossy(&output).contains("a=T"));
            assert!(frontend.layers["demo"].image.is_none());
            assert!(frontend.layers["demo"].dirty);
            assert_eq!(frontend.layers["demo"].pixels.as_raw(), &[10, 20, 30, 255]);
        }
        output.clear();
        let after = scene(smaller, PixelRect::new(20, 20, 550, 350));
        frontend.present(&after, smaller, &mut output).unwrap();
        assert!(String::from_utf8_lossy(&output).contains("a=T"));
        assert!(frontend.layers["demo"].image.is_some());
        output.clear();
        frontend.present(&after, smaller, &mut output).unwrap();
        assert!(
            output.is_empty(),
            "Unchanged live pixels should stay cached"
        );
        frontend.layers.get_mut("demo").unwrap().presented_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(3));
        frontend.present(&after, smaller, &mut output).unwrap();
        assert!(
            String::from_utf8_lossy(&output).contains("a=T"),
            "Idle canvases must recover without a producer update"
        );
        // Matching scenes still enforce the canvas bounds contract.
        let invalid = scene(smaller, PixelRect::new(580, 20, 100, 100));
        assert!(frontend.present(&invalid, smaller, &mut output).is_err());
    }

    #[test]
    fn retired_frames_preserve_pixels_and_do_not_hide_capability_errors() {
        let mut transport = Transport::new().unwrap();
        transport
            .submit(Update::Frame {
                stream: "demo".into(),
                generation: 1,
                frame: Frame {
                    width: 1,
                    height: 1,
                    stride: 4,
                    format: PixelFormat::Rgba8,
                    presentation_ns: 0,
                    pixels: Arc::new(vec![10, 20, 30, 255]),
                },
            })
            .unwrap();
        let descriptor = transport.flush().unwrap().pop().unwrap();
        let mut frontend = Frontend::new().unwrap();
        assert!(frontend.receive(&descriptor, true).unwrap());
        transport.acknowledge("demo", 1, descriptor.sequence);
        assert!(!descriptor.path.exists());
        assert!(!frontend.receive(&descriptor, true).unwrap());
        assert_eq!(frontend.layers["demo"].pixels.as_raw(), &[10, 20, 30, 255]);
        assert!(frontend.receive(&descriptor, false).is_err());
        drop(transport);
        assert!(!frontend.receive(&descriptor, true).unwrap());
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    #[test]
    fn wait_for_matching_layers_and_only_refresh_changed_textures() {
        let dir = tempfile::tempdir().unwrap();
        let mut f = Frontend::new().unwrap();
        f.drag_dir = Some(dir.path().into());
        let descriptor = CanvasDrag {
            generation: 8,
            size: [4, 3],
            window: [2, 2],
            origin: [2, 1],
            vertical: [0, 2],
        };
        let manifest = dir.path().join("drag.json");
        f.set_drag(Some(descriptor)).unwrap();
        for (i, id) in CanvasDrag::STREAMS.iter().enumerate() {
            let [w, h] = if i == 1 {
                descriptor.window
            } else {
                descriptor.size
            };
            f.receive_pixels(
                id.to_string(),
                if i == 1 { 7 } else { 8 },
                Arc::new(RgbaImage::new(w, h)),
            )
            .unwrap();
        }
        f.publish_drag().unwrap();
        assert!(!manifest.exists());
        for n in 1..=2 {
            f.receive_pixels("drag.window".into(), 8, Arc::new(RgbaImage::new(2, 2)))
                .unwrap();
            f.publish_drag().unwrap();
            let packet: (CanvasDrag, [u64; 3]) =
                serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
            assert_eq!(packet, (descriptor, [1, n, 1]));
        }
        f.set_drag(None).unwrap();
        assert!(!manifest.exists());
        assert!(f
            .set_drag(Some(CanvasDrag {
                window: [5, 1],
                ..descriptor
            }))
            .is_err());
    }
}
