//! Glyph images for proportional UI text: unhinted outlines at the shaped
//! fractional positions, so letters keep the font's own spacing and shapes,
//! with RGB subpixel coverage where the caller can use it.
//!
//! As macOS does, every outline is darkened by a fraction of a pixel that
//! grows with size and stops at 0.3 pixels, whatever the colours: stems stay
//! solid at small sizes while advances, and so measured widths, are unchanged.
//! On a Mac, Core Text draws the outline glyphs instead, with the system's
//! own font smoothing; see `core_text`.
use std::collections::HashMap;

use cosmic_text::{CacheKey, FontSystem};
use swash::scale::image::{Content, Image};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Format, Vector};

/// One pixel of a glyph: its colour coverage per channel, or a colour
/// glyph's own straight RGBA.
pub(super) enum Ink {
    Coverage([u8; 3]),
    Color([u8; 4]),
}

/// Bounded by the same idea as the text buffer cache: cleared when full.
const MAX_IMAGES: usize = 8192;

#[derive(Default)]
pub(super) struct Glyphs {
    context: ScaleContext,
    #[cfg(target_os = "macos")]
    core_text: super::core_text::CoreText,
    images: HashMap<(CacheKey, bool), Option<Image>>,
}

impl Glyphs {
    /// Calls `plot` with each covered pixel of the glyph, relative to its
    /// origin. `subpixel` asks for per-channel (RGB) coverage.
    pub(super) fn draw(
        &mut self,
        fonts: &mut FontSystem,
        key: CacheKey,
        subpixel: bool,
        mut plot: impl FnMut(i32, i32, Ink),
    ) {
        if self.images.len() >= MAX_IMAGES {
            self.images.clear();
        }
        let context = &mut self.context;
        #[cfg(target_os = "macos")]
        let core_text = &mut self.core_text;
        let Some(image) = self.images.entry((key, subpixel)).or_insert_with(|| {
            let image = render(fonts, context, key, subpixel);
            // On a Mac, Core Text draws outline glyphs as the system does;
            // colour glyphs and RGB coverage stay with swash.
            #[cfg(target_os = "macos")]
            if !subpixel && image.as_ref().is_some_and(|i| i.content == Content::Mask) {
                if let Some(drawn) = fonts.get_font(key.font_id).and_then(|font| {
                    (font.as_swash().offset == 0)
                        .then(|| core_text.render(font.data(), key))
                        .flatten()
                }) {
                    return Some(drawn);
                }
            }
            image
        }) else {
            return;
        };
        let (left, top) = (image.placement.left, -image.placement.top);
        let (w, h) = (image.placement.width as i32, image.placement.height as i32);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let ink = match image.content {
                    Content::Mask => {
                        let a = image.data[i];
                        Ink::Coverage([a; 3])
                    }
                    Content::SubpixelMask => {
                        let d = &image.data[i * 4..i * 4 + 3];
                        Ink::Coverage([d[0], d[1], d[2]])
                    }
                    Content::Color => {
                        let d = &image.data[i * 4..i * 4 + 4];
                        Ink::Color([d[0], d[1], d[2], d[3]])
                    }
                };
                if !matches!(ink, Ink::Coverage([0, 0, 0]) | Ink::Color([_, _, _, 0])) {
                    plot(left + x, top + y, ink);
                }
            }
        }
    }
}

/// How much an outline at `size` pixels is darkened: Core Graphics' amount,
/// 0.0121 of the size, up to 0.3 pixels.
pub(super) fn stem_darkening(size: f32) -> f32 {
    (size * 0.0121).min(0.3)
}

fn render(
    fonts: &mut FontSystem,
    context: &mut ScaleContext,
    key: CacheKey,
    subpixel: bool,
) -> Option<Image> {
    let font = fonts.get_font(key.font_id)?;
    let size = f32::from_bits(key.font_size_bits);
    let mut scaler = context
        .builder(font.as_swash())
        .size(size)
        .hint(false)
        .build();
    Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ])
    .format(if subpixel {
        Format::Subpixel
    } else {
        Format::Alpha
    })
    .offset(Vector::new(key.x_bin.as_float(), key.y_bin.as_float()))
    .embolden(stem_darkening(size))
    .render(&mut scaler, key.glyph_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};

    fn pixels(subpixel: bool) -> Vec<(i32, i32, [u8; 3])> {
        let mut db = cosmic_text::fontdb::Database::new();
        db.load_font_data(super::super::native::UI_SANS_FONTS[0].to_vec());
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(14., 17.));
        buffer.set_text(
            &mut fonts,
            "Hi",
            &Attrs::new().family(Family::Name(super::super::native::UI_SANS)),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut fonts, false);
        let mut glyphs = Glyphs::default();
        let mut out = Vec::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let p = glyph.physical((0., 0.), 1.);
                glyphs.draw(&mut fonts, p.cache_key, subpixel, |x, y, ink| {
                    if let Ink::Coverage(c) = ink {
                        out.push((p.x + x, y, c));
                    }
                });
            }
        }
        out
    }

    #[test]
    fn subpixel_glyphs_carry_coverage_per_channel_and_gray_ones_do_not() {
        let gray = pixels(false);
        let rgb = pixels(true);
        assert!(!gray.is_empty() && !rgb.is_empty());
        assert!(gray.iter().all(|(_, _, c)| c[0] == c[1] && c[1] == c[2]));
        assert!(rgb.iter().any(|(_, _, c)| c[0] != c[2]));
    }

    #[test]
    fn stems_darken_with_size_up_to_a_limit() {
        assert!((stem_darkening(13.) - 0.1573).abs() < 1e-3);
        assert!(stem_darkening(10.) < stem_darkening(13.));
        assert_eq!(stem_darkening(48.), 0.3);
    }
}
