//! Glyph images drawn by Core Text, so UI text on a Mac is rasterised by the
//! same engine, with the same font smoothing, as the system's own apps.
//!
//! Only rasterisation moves here: cosmic-text still shapes and places every
//! glyph from the bundled font, so advances and measured widths are the same
//! on every platform. Each glyph is drawn dark on a light ground in an
//! opaque RGB context, where Core Graphics applies font smoothing, and its
//! coverage is read back as a grayscale mask.
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use cosmic_text::{fontdb, CacheKey};
use objc2_core_foundation::{CFData, CFRetained, CGFloat, CGPoint, CGRect, CGSize, Type};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGFont, CGGlyph,
    CGImageAlphaInfo,
};
use objc2_core_text::{CTFont, CTFontOrientation};
use swash::scale::image::{Content, Image};
use swash::scale::Source;
use swash::zeno::Placement;

/// Pixels of margin around a glyph's outline bounds, for font smoothing and
/// antialiasing to spread into.
const MARGIN: i32 = 2;
/// Bounded like the glyph image cache: cleared when full.
const MAX_FONTS: usize = 256;

/// A font object shared between threads. Core Text fonts and graphics
/// fonts are immutable, and Apple documents both as safe to use from any
/// thread.
struct Shared<T: Type>(CFRetained<T>);
impl<T: Type> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
// SAFETY: only CTFont and CGFont are wrapped; see above.
unsafe impl<T: Type> Send for Shared<T> {}
// SAFETY: as for Send.
unsafe impl<T: Type> Sync for Shared<T> {}

#[derive(Default)]
pub(super) struct CoreText {
    /// Graphics fonts made from the bundled font data, by face.
    faces: HashMap<fontdb::ID, Option<Shared<CGFont>>>,
    /// Core Text fonts at each size.
    fonts: HashMap<(fontdb::ID, u32), Shared<CTFont>>,
}

impl CoreText {
    /// The glyph `key` drawn by Core Text, or `None` where it cannot draw it
    /// from `data` (a font collection, or font data it refuses).
    pub(super) fn render(&mut self, data: &[u8], key: CacheKey) -> Option<Image> {
        let font = self.font(data, key)?;
        let glyph = CGGlyph::try_from(key.glyph_id).ok()?;
        let x = CGFloat::from(key.x_bin.as_float());
        // Placements count up from the baseline, as Core Graphics does; a
        // y offset moves the glyph down the screen.
        let y = -CGFloat::from(key.y_bin.as_float());
        // SAFETY: one glyph in, no per-glyph rectangles out.
        let bounds = unsafe {
            font.bounding_rects_for_glyphs(
                CTFontOrientation::Horizontal,
                NonNull::from(&glyph),
                std::ptr::null_mut(),
                1,
            )
        };
        if bounds.size.width <= 0. || bounds.size.height <= 0. {
            return None;
        }
        let left = (bounds.origin.x + x).floor() as i32 - MARGIN;
        let right = (bounds.origin.x + bounds.size.width + x).ceil() as i32 + MARGIN;
        let bottom = (bounds.origin.y + y).floor() as i32 - MARGIN;
        let top = (bounds.origin.y + bounds.size.height + y).ceil() as i32 + MARGIN;
        let (width, height) = ((right - left) as usize, (top - bottom) as usize);
        if width > 1024 || height > 1024 {
            return None;
        }
        let mut pixels = vec![0u8; width * height * 4];
        let space = CGColorSpace::new_device_rgb()?;
        // SAFETY: `pixels` holds `height` rows of `width * 4` bytes and
        // outlives the context, which is dropped at the end of this scope.
        let context = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast::<c_void>(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
        }?;
        draw(
            &context,
            &font,
            glyph,
            width,
            height,
            x - f64::from(left),
            y - f64::from(bottom),
        );
        drop(context);
        // Rows run from the top in memory. Ink is the light ground taken
        // away: the green channel, as the text was drawn in gray.
        let data = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| 255 - p[1])
            .collect();
        Some(Image {
            source: Source::Outline,
            content: Content::Mask,
            placement: Placement {
                left,
                top,
                width: width as u32,
                height: height as u32,
            },
            data,
        })
    }

    fn font(&mut self, data: &[u8], key: CacheKey) -> Option<CFRetained<CTFont>> {
        let size = key.font_size_bits;
        if let Some(font) = self.fonts.get(&(key.font_id, size)) {
            return Some(font.0.clone());
        }
        if self.fonts.len() >= MAX_FONTS {
            self.fonts.clear();
        }
        let face = self
            .faces
            .entry(key.font_id)
            .or_insert_with(|| {
                let data = CFData::from_bytes(data);
                let provider = CGDataProvider::with_cf_data(Some(&data))?;
                CGFont::with_data_provider(&provider).map(Shared)
            })
            .clone()?
            .0;
        // SAFETY: no transform; the size is the glyph's in pixels.
        let font = unsafe {
            CTFont::with_graphics_font(
                &face,
                CGFloat::from(f32::from_bits(size)),
                std::ptr::null(),
                None,
            )
        };
        self.fonts.insert((key.font_id, size), Shared(font.clone()));
        Some(font)
    }
}

fn draw(
    context: &CGContext,
    font: &CTFont,
    glyph: CGGlyph,
    width: usize,
    height: usize,
    x: CGFloat,
    y: CGFloat,
) {
    let c = Some(context);
    CGContext::set_rgb_fill_color(c, 1., 1., 1., 1.);
    CGContext::fill_rect(
        c,
        CGRect::new(
            CGPoint::new(0., 0.),
            CGSize::new(width as CGFloat, height as CGFloat),
        ),
    );
    CGContext::set_allows_antialiasing(c, true);
    CGContext::set_should_antialias(c, true);
    CGContext::set_allows_font_smoothing(c, true);
    CGContext::set_should_smooth_fonts(c, true);
    CGContext::set_allows_font_subpixel_positioning(c, true);
    CGContext::set_should_subpixel_position_fonts(c, true);
    CGContext::set_allows_font_subpixel_quantization(c, false);
    CGContext::set_should_subpixel_quantize_fonts(c, false);
    CGContext::set_rgb_fill_color(c, 0., 0., 0., 1.);
    let origin = CGPoint::new(x, y);
    // SAFETY: one glyph and one position.
    unsafe { font.draw_glyphs(NonNull::from(&glyph), NonNull::from(&origin), 1, context) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
    use swash::scale::{Render, ScaleContext};
    use swash::zeno::{Format, Vector};

    /// Where the ink of an image sits, from the glyph origin: its centroid.
    fn centroid(image: &Image) -> (f64, f64, f64) {
        let (mut sum, mut x, mut y) = (0., 0., 0.);
        let w = image.placement.width as usize;
        for (i, &a) in image.data.iter().enumerate() {
            let a = f64::from(a);
            sum += a;
            x += a * ((i % w) as f64 + 0.5 + f64::from(image.placement.left));
            y += a * ((i / w) as f64 + 0.5 - f64::from(image.placement.top));
        }
        (x / sum, y / sum, sum / 255.)
    }

    #[test]
    fn core_text_draws_each_glyph_where_swash_does() {
        let mut db = fontdb::Database::new();
        db.load_font_data(super::super::native::UI_SANS_FONTS[0].to_vec());
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(13., 16.));
        buffer.set_text(
            &mut fonts,
            "Hamburgefonstiv 0123",
            &Attrs::new().family(Family::Name(super::super::native::UI_SANS)),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut fonts, false);
        let mut context = ScaleContext::new();
        let mut core_text = CoreText::default();
        let mut drawn = 0;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                for (dx, dy) in [(0., 0.), (0.3, 0.), (0.6, 0.4)] {
                    let key = glyph.physical((dx, dy), 1.).cache_key;
                    let font = fonts.get_font(key.font_id).unwrap();
                    let mut scaler = context
                        .builder(font.as_swash())
                        .size(f32::from_bits(key.font_size_bits))
                        .hint(false)
                        .build();
                    let Some(reference) = Render::new(&[swash::scale::Source::Outline])
                        .format(Format::Alpha)
                        .offset(Vector::new(key.x_bin.as_float(), key.y_bin.as_float()))
                        .render(&mut scaler, key.glyph_id)
                    else {
                        continue;
                    };
                    let Some(image) = core_text.render(font.data(), key) else {
                        assert!(reference.data.iter().all(|&a| a == 0));
                        continue;
                    };
                    let (sx, sy, s_ink) = centroid(&reference);
                    let (cx, cy, c_ink) = centroid(&image);
                    assert!((sx - cx).abs() < 0.25, "x {sx} vs {cx} for {key:?}");
                    // Core Text draws small lowercase up to half a pixel
                    // taller than the outline (Inter at 13 px); a misplaced
                    // row would still be a whole pixel out.
                    assert!((sy - cy).abs() < 0.5, "y {sy} vs {cy} for {key:?}");
                    // Font smoothing adds a little weight, never a lot.
                    assert!(
                        c_ink >= s_ink * 0.95 && c_ink <= s_ink * 1.6,
                        "{s_ink} vs {c_ink}"
                    );
                    drawn += 1;
                }
            }
        }
        assert!(drawn > 40);
    }
}
