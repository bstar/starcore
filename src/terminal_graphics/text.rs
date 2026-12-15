//! Text measurement for applications that lay out native text themselves.
//!
//! A surface marked [`Surface::ui_sans`](crate::native_surface::Surface::ui_sans)
//! is drawn in the bundled UI sans face (Geist). Because the face ships with
//! the library, these widths match what the frontend draws, locally and over
//! SSH alike.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cosmic_text::{
    Attrs, Buffer, Family, FeatureTag, FontFeatures, FontSystem, Metrics, Shaping, Weight, Wrap,
};

use super::native::{emoji_spans, UI_SANS, UI_SANS_FONTS};
pub use crate::native_surface::TextFace;

/// Advance of a color emoji, in ems (Noto Color Emoji: 2550/2048).
const EMOJI_EM: f32 = 1.245;
const CACHE_LIMIT: usize = 8192;

struct Measurer {
    fonts: FontSystem,
    cache: HashMap<(String, u32, TextFace), f32>,
}

fn measurer() -> &'static Mutex<Measurer> {
    static M: OnceLock<Mutex<Measurer>> = OnceLock::new();
    M.get_or_init(|| {
        let mut db = cosmic_text::fontdb::Database::new();
        for bytes in UI_SANS_FONTS {
            db.load_font_data(bytes.to_vec());
        }
        Mutex::new(Measurer {
            fonts: FontSystem::new_with_locale_and_db("en-US".into(), db),
            cache: HashMap::new(),
        })
    })
}

/// The width in pixels of one line of `text` at `size` pixels, as a
/// `ui_sans` surface draws it. Emoji count as color emoji.
pub fn ui_sans_width(text: &str, size: f32, bold: bool) -> f32 {
    ui_sans_face_width(text, size, TextFace::default(), bold)
}

/// [`ui_sans_width`] for a text node with a [`TextFace`]: its weight,
/// figures and tracking.
pub fn ui_sans_face_width(text: &str, size: f32, face: TextFace, bold: bool) -> f32 {
    if text.is_empty() || size <= 0. {
        return 0.;
    }
    let face = TextFace {
        weight: face.resolved_weight(bold),
        ..face
    };
    let mut m = measurer().lock().unwrap_or_else(|e| e.into_inner());
    let key = (text.to_owned(), size.to_bits(), face);
    if let Some(w) = m.cache.get(&key) {
        return *w;
    }
    let mut width = 0.;
    for (range, emoji) in emoji_spans(text) {
        let part = &text[range];
        width += if emoji {
            emoji_count(part) as f32 * EMOJI_EM * size
        } else {
            shaped(&mut m.fonts, part, size, face)
        };
    }
    if m.cache.len() >= CACHE_LIMIT {
        m.cache.clear();
    }
    m.cache.insert(key, width);
    width
}

fn shaped(fonts: &mut FontSystem, text: &str, size: f32, face: TextFace) -> f32 {
    let mut b = Buffer::new(fonts, Metrics::new(size, size * 1.25));
    b.set_wrap(fonts, Wrap::None);
    b.set_text(
        fonts,
        text,
        &ui_sans_attrs(size, face, false),
        Shaping::Advanced,
    );
    b.shape_until_scroll(fonts, false);
    b.layout_runs().map(|r| r.line_w).fold(0., f32::max)
}

/// Optical tracking for UI sans text declared at `size` pixels, in ems:
/// small text opens up to stay legible, display text closes up so its
/// letters hold together, as Geist's own type scale sets it.
pub fn optical_tracking(size: f32) -> f32 {
    match size {
        s if s < 12.5 => 0.01,
        s if s < 15.5 => 0.,
        s if s < 19.5 => -0.01,
        s if s < 23.5 => -0.02,
        s if s < 31.5 => -0.03,
        _ => -0.04,
    }
}

/// The shaping attributes of UI sans text declared at `size` pixels: the
/// one place drawing and measuring agree on weight, features and tracking.
pub(crate) fn ui_sans_attrs(size: f32, face: TextFace, bold: bool) -> Attrs<'static> {
    let mut features = FontFeatures::new();
    if face.tabular {
        features.enable(FeatureTag::new(b"tnum"));
    }
    if face.caps {
        features.enable(FeatureTag::new(b"case"));
    }
    for n in 0..16u8 {
        if face.sets & (1 << n) != 0 {
            let tag = format!("ss{:02}", n + 1);
            let tag: [u8; 4] = tag.as_bytes().try_into().unwrap_or(*b"ss01");
            features.enable(FeatureTag::new(&tag));
        }
    }
    let tracking = optical_tracking(size) + f32::from(face.tracking) / 1000.;
    let attrs = Attrs::new()
        .family(Family::Name(UI_SANS))
        .weight(Weight(face.resolved_weight(bold)))
        .font_features(features);
    if tracking == 0. {
        attrs
    } else {
        attrs.letter_spacing(tracking)
    }
}

/// Emoji in a run of them: joined sequences and flags count once.
fn emoji_count(run: &str) -> usize {
    let mut n = 0;
    let mut prev = None;
    let mut flag_half = false;
    for c in run.chars() {
        let u = u32::from(c);
        let joiner = matches!(u, 0x200D | 0xFE0F | 0x20E3 | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F);
        let regional = (0x1F1E6..=0x1F1FF).contains(&u);
        if joiner || prev == Some('\u{200D}') {
        } else if regional && flag_half {
            flag_half = false;
        } else {
            flag_half = regional;
            n += 1;
        }
        prev = Some(c);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_grow_with_text_and_size_and_weight() {
        let a = ui_sans_width("Hello", 14., false);
        let b = ui_sans_width("Hello there", 14., false);
        assert!(a > 20. && b > a, "{a} {b}");
        // Display sizes close up a little: not quite twice as wide.
        assert!(ui_sans_width("Hello", 28., false) > a * 1.8);
        assert!(ui_sans_width("Hello", 14., true) >= a);
        // Proportional: an i is narrower than an m.
        assert!(ui_sans_width("iiii", 14., false) < ui_sans_width("mmmm", 14., false));
        assert_eq!(ui_sans_width("", 14., false), 0.);
    }

    #[test]
    fn every_weight_is_a_drawn_face_and_heavier_ones_run_wider() {
        let at = |w| ui_sans_face_width("Hamburgefonts", 16., TextFace::weight(w), false);
        let widths = [400, 500, 600, 700].map(at);
        assert!(widths.windows(2).all(|w| w[1] > w[0]), "{widths:?}");
        // The bold flag is SemiBold, and weights between faces resolve.
        assert_eq!(ui_sans_width("Hamburgefonts", 16., true), at(600));
        assert_eq!(at(0), ui_sans_width("Hamburgefonts", 16., false));
    }

    #[test]
    fn tabular_figures_share_one_advance() {
        let w = |t, face| ui_sans_face_width(t, 14., face, false);
        let tab = TextFace::tabular();
        assert!((w("1111", tab) - w("0000", tab)).abs() < 0.01);
        assert!((w("1111", TextFace::default()) - w("0000", TextFace::default())).abs() > 0.5);
    }

    #[test]
    fn tracking_adds_its_share_of_an_em_to_every_letter() {
        let plain = ui_sans_width("Tracking", 14., false);
        let wide = ui_sans_face_width(
            "Tracking",
            14.,
            TextFace::default().with_tracking(100),
            false,
        );
        assert!(
            (wide - plain - 8. * 0.1 * 14.).abs() < 0.05,
            "{plain} {wide}"
        );
    }

    #[test]
    fn display_sizes_close_up_and_small_ones_open() {
        assert!(optical_tracking(11.) > 0. && optical_tracking(14.) == 0.);
        assert!(optical_tracking(40.) < optical_tracking(18.));
        let ratio = ui_sans_width("Display", 40., false) / ui_sans_width("Display", 14., false);
        assert!(ratio < 40. / 14., "{ratio}");
    }

    #[test]
    fn stylistic_sets_change_the_letters() {
        // Geist's sets swap alternates in; at least one changes a width.
        let base = ui_sans_width("aGgjlty1", 20., false);
        let set = (1..=11).any(|n| {
            (ui_sans_face_width("aGgjlty1", 20., TextFace::default().with_set(n), false) - base)
                .abs()
                > 0.01
        });
        assert!(set);
    }

    #[test]
    fn emoji_count_as_one_each() {
        assert_eq!(emoji_count("😀"), 1);
        assert_eq!(emoji_count("👍🏽😀"), 2);
        assert_eq!(emoji_count("👨\u{200D}👩\u{200D}👧"), 1);
        assert_eq!(emoji_count("🇺🇸🇫🇷"), 2);
        let w = ui_sans_width("a😀", 20., false);
        assert!((w - ui_sans_width("a", 20., false) - 20. * EMOJI_EM).abs() < 0.01);
    }
}
