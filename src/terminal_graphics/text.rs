//! Text measurement for applications that lay out native text themselves.
//!
//! A surface marked [`Surface::ui_sans`](crate::native_surface::Surface::ui_sans)
//! is drawn in the bundled UI sans face (Inter). Because the face ships with
//! the library, these widths match what the frontend draws, locally and over
//! SSH alike.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight, Wrap};

use super::native::{emoji_spans, UI_SANS, UI_SANS_BOLD, UI_SANS_FONTS};

/// Advance of a color emoji, in ems (Noto Color Emoji: 2550/2048).
const EMOJI_EM: f32 = 1.245;
const CACHE_LIMIT: usize = 8192;

struct Measurer {
    fonts: FontSystem,
    cache: HashMap<(String, u32, bool), f32>,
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
    if text.is_empty() || size <= 0. {
        return 0.;
    }
    let mut m = measurer().lock().unwrap_or_else(|e| e.into_inner());
    let key = (text.to_owned(), size.to_bits(), bold);
    if let Some(w) = m.cache.get(&key) {
        return *w;
    }
    let mut width = 0.;
    for (range, emoji) in emoji_spans(text) {
        let part = &text[range];
        width += if emoji {
            emoji_count(part) as f32 * EMOJI_EM * size
        } else {
            shaped(&mut m.fonts, part, size, bold)
        };
    }
    if m.cache.len() >= CACHE_LIMIT {
        m.cache.clear();
    }
    m.cache.insert(key, width);
    width
}

fn shaped(fonts: &mut FontSystem, text: &str, size: f32, bold: bool) -> f32 {
    let mut b = Buffer::new(fonts, Metrics::new(size, size * 1.25));
    b.set_wrap(fonts, Wrap::None);
    let attrs = Attrs::new().family(Family::Name(UI_SANS)).weight(if bold {
        UI_SANS_BOLD
    } else {
        Weight::NORMAL
    });
    b.set_text(fonts, text, &attrs, Shaping::Advanced);
    b.shape_until_scroll(fonts, false);
    b.layout_runs().map(|r| r.line_w).fold(0., f32::max)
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
        assert!(ui_sans_width("Hello", 28., false) > a * 1.9);
        assert!(ui_sans_width("Hello", 14., true) >= a);
        // Proportional: an i is narrower than an m.
        assert!(ui_sans_width("iiii", 14., false) < ui_sans_width("mmmm", 14., false));
        assert_eq!(ui_sans_width("", 14., false), 0.);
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
