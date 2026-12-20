//! Pixel mouse mode belongs to the frontend, never to an application's hit tests.
use super::protocol::Viewport;
use std::io::{self, Write};

pub(super) fn supported(
    graphics: bool,
    measured: bool,
    term: Option<&str>,
    program: Option<&str>,
    mux: bool,
) -> bool {
    // STAR/PORT uses Ghostty VT, with a 256-color fallback when its
    // terminfo is unavailable. Both profiles implement pixel SGR motion.
    let pixel_terminal = matches!(
        (term, program),
        (Some("xterm-kitty"), _) | (Some("xterm-ghostty" | "xterm-256color"), Some("starport"))
    );
    graphics && measured && pixel_terminal && !mux
}

pub(super) struct Mode(bool);
impl Mode {
    pub(super) fn enable(enabled: bool) -> io::Result<Self> {
        let mode = Self(enabled);
        if enabled {
            let mut out = io::stdout().lock();
            out.write_all(b"\x1b[?1016h")?;
            out.flush()?;
        }
        Ok(mode)
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        if self.0 {
            let mut out = io::stdout().lock();
            let _ = out.write_all(b"\x1b[?1016l");
            let _ = out.flush();
        }
    }
}

/// Cell clients still receive logical cell coordinates; native hit tests retain
/// the original pixel position, without cell-centre rounding at any font scale.
pub(super) fn logical(pixel: [u32; 2], viewport: Viewport) -> [u16; 2] {
    let axis = |value: u32, pixels: u32, cells: u16| {
        (u64::from(value) * u64::from(cells) / u64::from(pixels.max(1)))
            .min(u64::from(cells.saturating_sub(1))) as u16
    };
    [
        axis(pixel[0], viewport.width, viewport.columns),
        axis(pixel[1], viewport.height, viewport.rows),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_support_alone_does_not_enable_pixel_mouse() {
        for (term, program) in [
            (Some("xterm-kitty"), None),
            (Some("xterm-ghostty"), Some("starport")),
            (Some("xterm-256color"), Some("starport")),
        ] {
            assert!(supported(true, true, term, program, false));
            assert!(!supported(true, false, term, program, false));
            assert!(!supported(false, true, term, program, false));
            assert!(!supported(true, true, term, program, true));
        }
        assert!(!supported(true, true, Some("xterm-256color"), None, false));
        assert!(!supported(
            true,
            true,
            Some("xterm-ghostty"),
            Some("elsewhere"),
            false
        ));
        assert!(!supported(
            true,
            true,
            Some("screen-256color"),
            Some("starport"),
            false
        ));
    }
    #[test]
    fn pixel_motion_within_one_cell_survives_logical_projection() {
        for columns in [100, 80, 50] {
            let viewport = Viewport {
                width: 1000,
                height: 800,
                columns,
                rows: 40,
                generation: 1,
            };
            let points: Vec<_> = (200..210).map(|x| [x, 401]).collect();
            let cells: Vec<_> = points.iter().map(|p| logical(*p, viewport)).collect();
            assert!(cells.iter().all(|c| *c == cells[0]));
            assert_eq!(points.last().unwrap()[0] - points[0][0], 9);
            assert_eq!(logical([1000, 800], viewport), [columns - 1, 39]);
        }
    }
}
