//! Smooth video presentation timeline.
//!
//! The audio clock is re-anchored at every device callback to the instant the
//! callback ran, so it carries a millisecond or more of thread-scheduling
//! jitter. Releasing frames the moment that clock passes their timestamp puts
//! the same jitter into frame spacing; on a display whose refresh is a whole
//! multiple of the frame rate (24p at 144 Hz), frames then land on uneven
//! refreshes and pans judder. Instead, frames are released at deadlines on a
//! monotonic timeline that is slewed gradually toward audio, and only jumps
//! when the two disagree by more than a seek, pause or underrun would explain.
use std::time::{Duration, Instant};

/// Disagreement beyond this re-anchors immediately instead of slewing.
const RESYNC_SECONDS: f64 = 0.080;
/// Largest correction applied per frame: 0.5 ms is 1.2% of a 24p frame,
/// below what is visible while still absorbing audio-device drift quickly.
const SLEW_PER_FRAME: f64 = 0.000_5;
/// Low-pass weight for the measured error; averages callback jitter away.
const ERROR_WEIGHT: f64 = 0.1;
/// Fraction of the filtered error corrected per frame.
const CORRECTION_GAIN: f64 = 0.05;

#[derive(Default)]
pub(super) struct Timeline {
    /// Media seconds that correspond to the anchor instant.
    anchor: Option<(f64, Instant)>,
    error: f64,
}

impl Timeline {
    /// Forget the anchor, e.g. while paused, so the next frame re-anchors.
    pub fn reset(&mut self) {
        self.anchor = None;
        self.error = 0.0;
    }

    fn media_at(anchor: (f64, Instant), now: Instant) -> f64 {
        let (media, instant) = anchor;
        if now >= instant {
            media + now.duration_since(instant).as_secs_f64()
        } else {
            media - instant.duration_since(now).as_secs_f64()
        }
    }

    /// Re-anchor when the reference has moved too far to slew toward.
    /// Returns whether it did. Cheap enough to call while waiting.
    pub fn check(&mut self, reference: f64, now: Instant) -> bool {
        match self.anchor {
            Some(anchor) if (reference - Self::media_at(anchor, now)).abs() <= RESYNC_SECONDS => {
                false
            }
            _ => {
                self.anchor = Some((reference, now));
                self.error = 0.0;
                true
            }
        }
    }

    /// Fold one reference-clock observation in. Call once per frame.
    pub fn observe(&mut self, reference: f64, now: Instant) {
        if self.check(reference, now) {
            return;
        }
        let Some((media, instant)) = self.anchor else {
            return;
        };
        let error = reference - Self::media_at((media, instant), now);
        self.error += (error - self.error) * ERROR_WEIGHT;
        let step = (self.error * CORRECTION_GAIN).clamp(-SLEW_PER_FRAME, SLEW_PER_FRAME);
        self.anchor = Some((media + step, instant));
    }

    /// When media time `seconds` falls due; `None` before the first anchor.
    pub fn deadline(&self, seconds: f64) -> Option<Instant> {
        let (media, instant) = self.anchor?;
        let offset = seconds - media;
        Some(if offset >= 0.0 {
            instant + Duration::from_secs_f64(offset)
        } else {
            instant
                .checked_sub(Duration::from_secs_f64(-offset))
                .unwrap_or(instant)
        })
    }
}

/// Containers often store timestamps rounded to a coarse tick: Matroska's
/// default is 1 ms, so 23.976 fps arrives as 41/42 ms steps. Presenting those
/// rounded times reintroduces a millisecond of uneven spacing. When the
/// timestamps are within rounding of a steady cadence, present the cadence.
const CADENCE_TOLERANCE: f64 = 0.002_5;
/// Weight of each new interval in the estimated frame duration.
const CADENCE_WEIGHT: f64 = 0.05;
/// Pull of the smoothed time toward the stored timestamp, per frame. Keeps the
/// two within rounding instead of letting the estimate drift.
const CADENCE_PULL: f64 = 0.05;
/// A step beyond this (or backward) is a discontinuity, not a cadence.
const CADENCE_GAP: f64 = 0.25;

#[derive(Default)]
pub(super) struct Cadence {
    last: Option<(f64, f64)>,
    duration: Option<f64>,
}

impl Cadence {
    /// The presentation time for a frame stored at `pts`.
    pub fn smooth(&mut self, pts: f64) -> f64 {
        let Some((raw, smooth)) = self.last else {
            self.last = Some((pts, pts));
            return pts;
        };
        let delta = pts - raw;
        if !(delta > 0.0 && delta < CADENCE_GAP) {
            *self = Self {
                last: Some((pts, pts)),
                duration: None,
            };
            return pts;
        }
        let duration = match self.duration {
            Some(d) if (delta - d).abs() < CADENCE_TOLERANCE => d + (delta - d) * CADENCE_WEIGHT,
            _ => delta,
        };
        self.duration = Some(duration);
        let predicted = smooth + duration;
        let error = pts - predicted;
        let out = if error.abs() < CADENCE_TOLERANCE {
            predicted + error * CADENCE_PULL
        } else {
            pts
        };
        self.last = Some((pts, out));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: f64) -> Duration {
        Duration::from_secs_f64(n / 1000.0)
    }

    #[test]
    fn jittery_reference_yields_evenly_spaced_deadlines() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        let frame = 1.0 / 23.976;
        let mut deadlines = Vec::new();
        // Deterministic ±1.5 ms reference noise, as callback anchoring gives.
        for i in 0..2000 {
            let pts = i as f64 * frame;
            let now = start + Duration::from_secs_f64(pts);
            let noise = (((i * 7919) % 31) as f64 - 15.0) / 10_000.0;
            timeline.observe(pts + noise, now);
            deadlines.push(timeline.deadline(pts).unwrap());
        }
        let intervals: Vec<f64> = deadlines
            .windows(2)
            .skip(200)
            .map(|w| w[1].duration_since(w[0]).as_secs_f64() - frame)
            .collect();
        let worst = intervals.iter().fold(0.0f64, |a, b| a.max(b.abs()));
        assert!(worst < 0.000_25, "frame spacing deviated by {worst}s");
    }

    #[test]
    fn follows_drifting_audio_without_resyncing() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        let frame = 1.0 / 24.0;
        // Audio runs 0.1% fast, as a device clock may.
        for i in 0..3000 {
            let wall = i as f64 * frame;
            timeline.observe(wall * 1.001, start + Duration::from_secs_f64(wall));
        }
        let wall = 3000.0 * frame;
        let now = start + Duration::from_secs_f64(wall);
        let lag = (wall * 1.001) - Timeline::media_at(timeline.anchor.unwrap(), now);
        assert!(lag.abs() < 0.002, "timeline lagged audio by {lag}s");
    }

    #[test]
    fn millisecond_rounded_timestamps_present_at_the_true_cadence() {
        let mut cadence = Cadence::default();
        let frame = 1001.0 / 24_000.0;
        let out: Vec<f64> = (0..2000)
            .map(|i| cadence.smooth((i as f64 * frame * 1000.0).round() / 1000.0))
            .collect();
        for (i, pair) in out.windows(2).enumerate().skip(200) {
            let spacing = pair[1] - pair[0];
            assert!(
                (spacing - frame).abs() < 0.000_1,
                "frame {i} spaced {spacing}"
            );
            // Never strays from the stored time by more than its rounding.
            let stored = ((i + 1) as f64 * frame * 1000.0).round() / 1000.0;
            assert!((pair[1] - stored).abs() < 0.001, "frame {i} drifted");
        }
    }

    #[test]
    fn cadence_passes_discontinuities_and_variable_rates_through() {
        let mut cadence = Cadence::default();
        for i in 0..10 {
            cadence.smooth(i as f64 * 0.040);
        }
        // A seek backward and a long gap are presented as stored.
        assert_eq!(cadence.smooth(1.0), 1.0);
        assert_eq!(cadence.smooth(0.2), 0.2);
        assert_eq!(cadence.smooth(5.0), 5.0);
        // A frame-rate change re-seeds instead of smoothing across it.
        cadence.smooth(5.040);
        cadence.smooth(5.080);
        assert_eq!(cadence.smooth(5.097), 5.097);
    }

    #[test]
    fn large_jumps_reanchor_immediately() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        timeline.observe(10.0, start);
        assert_eq!(timeline.deadline(10.5), Some(start + ms(500.0)));
        // A seek or long underrun moves audio far from the timeline.
        let later = start + ms(100.0);
        assert!(timeline.check(30.0, later));
        assert_eq!(timeline.deadline(30.0), Some(later));
        assert!(!timeline.check(30.01, later + ms(10.0)));
        // Frames already due are released at once, never in the past.
        assert!(timeline.deadline(0.0).unwrap() <= later);
    }
}
