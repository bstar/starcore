//! Glyph images for proportional UI text: unhinted outlines at the shaped
//! fractional positions, so letters keep the font's own spacing and shapes,
//! with RGB subpixel coverage where the caller can use it.
//!
//! Dark ink on a light ground reads thinner than the same letters reversed,
//! so text can be drawn at a heavier grade: its outlines are thickened while
//! every advance stays the font's own, and measured widths stay exact.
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
    images: HashMap<(CacheKey, bool, u8), Option<Image>>,
}

/// Grade steps per pixel of stroke growth: grades are cached in whole steps.
const GRADE_STEPS: f32 = 64.;

/// How far a light-ground grade thickens each side of a stroke at `size`
/// pixels: about one weight step of a text face, Regular toward Medium.
pub(super) fn light_ground_grade(size: f32) -> f32 {
    (size * 0.025).clamp(0.2, 0.6)
}

impl Glyphs {
    /// Calls `plot` with each covered pixel of the glyph, relative to its
    /// origin. `subpixel` asks for per-channel (RGB) coverage; `grade`
    /// thickens each side of every stroke by that many pixels.
    pub(super) fn draw(
        &mut self,
        fonts: &mut FontSystem,
        key: CacheKey,
        subpixel: bool,
        grade: f32,
        mut plot: impl FnMut(i32, i32, Ink),
    ) {
        let step = (grade.max(0.) * GRADE_STEPS).round().min(255.) as u8;
        if self.images.len() >= MAX_IMAGES {
            self.images.clear();
        }
        let context = &mut self.context;
        let Some(image) = self.images.entry((key, subpixel, step)).or_insert_with(|| {
            render(fonts, context, key, subpixel, f32::from(step) / GRADE_STEPS)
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

fn render(
    fonts: &mut FontSystem,
    context: &mut ScaleContext,
    key: CacheKey,
    subpixel: bool,
    grade: f32,
) -> Option<Image> {
    let font = fonts.get_font(key.font_id)?;
    let mut scaler = context
        .builder(font.as_swash())
        .size(f32::from_bits(key.font_size_bits))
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
    .embolden(grade)
    .render(&mut scaler, key.glyph_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};

    fn pixels(subpixel: bool) -> Vec<(i32, i32, [u8; 3])> {
        graded(subpixel, 0.)
    }

    fn graded(subpixel: bool, grade: f32) -> Vec<(i32, i32, [u8; 3])> {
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
                glyphs.draw(&mut fonts, p.cache_key, subpixel, grade, |x, y, ink| {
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
    fn a_heavier_grade_lays_down_more_ink_in_the_same_place() {
        let ink =
            |p: &[(i32, i32, [u8; 3])]| p.iter().map(|(_, _, c)| u32::from(c[0])).sum::<u32>();
        let span = |p: &[(i32, i32, [u8; 3])]| {
            let xs = p.iter().filter(|(_, _, c)| c[0] > 128).map(|(x, _, _)| *x);
            (xs.clone().min().unwrap(), xs.max().unwrap())
        };
        let regular = graded(false, 0.);
        let heavy = graded(false, light_ground_grade(14.));
        assert!(
            ink(&heavy) > ink(&regular) * 21 / 20,
            "{} {}",
            ink(&heavy),
            ink(&regular)
        );
        // Strokes thicken about their centre; letters do not move.
        let (a, b) = (span(&regular), span(&heavy));
        assert!(
            (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1,
            "{a:?} {b:?}"
        );
    }
}
