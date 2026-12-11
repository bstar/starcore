//! The desktop a program runs on, and the period chrome it draws.
//!
//! A desktop that dresses programs to match itself -- STAR/WM, running one
//! of its schemes -- says so in `$XDG_STATE_HOME/star/desktop/<display>.toml`,
//! one file per X display (`12.toml` for `:12`, `host_10.toml` for
//! `host:10.0`):
//!
//! ```toml
//! scheme = "nextstep"        # the desktop's own name for what it is
//! name = "NeXTSTEP"
//! chrome = "nextstep"        # a [`Chrome`]; unknown ones draw no chrome
//! theme = "nextstep"         # a STAR theme id that dresses a program to match
//! font = "Helvetica"
//! display = ":12"
//! pid = 4242                 # the desktop's process; a dead one means stale
//!
//! [palette]                  # every colour optional
//! desktop = "#555555"
//! face = "#aaaaaa"           # dialogs, menus, buttons
//! light = "#ffffff"          # the lit and shaded edges of a raised face
//! shadow = "#555555"
//! text = "#000000"
//! title = "#000000"
//! title_text = "#ffffff"
//! title_inactive = "#aaaaaa"
//! title_inactive_text = "#000000"
//! select = "#ffffff"
//! select_text = "#000000"
//! ```
//!
//! A program whose theme is `system` follows it before any other source (see
//! [`super::system`]): it takes the named theme, chrome included, and when
//! the desktop switches scheme the file is rewritten and the next poll of the
//! system theme picks the new one up.
//!
//! [`Chrome`] is the one list of period chromes every program draws from. A
//! new desktop (Amiga Workbench, Windows 3.11, 98, 2000, CDE) is a variant
//! here and a theme in `themes/`; the compiler then names every program's
//! drawing code that has to learn it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::color::Rgb;

/// A period desktop's chrome: bevels, title bars, selection and scrollers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Chrome {
    /// OS/2 Warp 4's Workplace Shell.
    Warp,
    /// NeXTSTEP 3.3.
    Nextstep,
}

impl Chrome {
    pub const ALL: &'static [Chrome] = &[Chrome::Warp, Chrome::Nextstep];

    /// The name a theme's `chrome` key and the desktop file use.
    pub fn id(self) -> &'static str {
        match self {
            Chrome::Warp => "warp",
            Chrome::Nextstep => "nextstep",
        }
    }

    /// What a person calls it.
    pub fn name(self) -> &'static str {
        match self {
            Chrome::Warp => "OS/2 Warp 4",
            Chrome::Nextstep => "NeXTSTEP",
        }
    }

    /// The built-in theme that dresses a program in it.
    pub fn theme(self) -> &'static str {
        match self {
            Chrome::Warp => "os2-warp",
            Chrome::Nextstep => "nextstep",
        }
    }

    /// An id, or one of the names the desktops have gone by.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "warp" | "os2" | "os2-warp" | "warpwm" => Some(Chrome::Warp),
            "nextstep" | "next" | "nextwm" => Some(Chrome::Nextstep),
            _ => None,
        }
    }
}

impl std::fmt::Display for Chrome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// The desktop's colours. All optional: a desktop says what it has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Palette {
    pub desktop: Option<Rgb>,
    pub face: Option<Rgb>,
    pub light: Option<Rgb>,
    pub shadow: Option<Rgb>,
    pub text: Option<Rgb>,
    pub title: Option<Rgb>,
    pub title_text: Option<Rgb>,
    pub title_inactive: Option<Rgb>,
    pub title_inactive_text: Option<Rgb>,
    pub select: Option<Rgb>,
    pub select_text: Option<Rgb>,
}

/// What the running desktop says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Desktop {
    pub scheme: String,
    #[serde(default)]
    pub name: String,
    /// As written; [`Desktop::chrome`] is what a program can draw.
    #[serde(default, rename = "chrome")]
    pub chrome_id: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub font: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub palette: Palette,
}

impl Desktop {
    pub fn parse(text: &str) -> Option<Self> {
        toml::from_str(text).ok()
    }

    /// The chrome to draw, if this program knows it.
    pub fn chrome(&self) -> Option<Chrome> {
        Chrome::parse(&self.chrome_id)
    }
}

/// The file name for an X display: `:12` is `12`, `host:10.0` is `host_10`.
/// The screen is left out; a desktop looks the same on all of a display's.
pub fn key(display: &str) -> Option<String> {
    let (host, rest) = display.rsplit_once(':')?;
    let number = rest
        .split('.')
        .next()
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))?;
    let host: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(if host.is_empty() {
        number.to_string()
    } else {
        format!("{host}_{number}")
    })
}

/// Where the desktop on `$DISPLAY` describes itself, if there is a display.
pub fn path() -> Option<PathBuf> {
    let display = std::env::var("DISPLAY").ok()?;
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(
        state
            .join("star/desktop")
            .join(format!("{}.toml", key(&display)?)),
    )
}

/// Whether the desktop that wrote the file still runs. Where there is no
/// `/proc` to ask, a file that exists is taken at its word.
fn alive(pid: u32) -> bool {
    alive_in(Path::new("/proc"), pid)
}

fn alive_in(proc: &Path, pid: u32) -> bool {
    if !proc.join("self").exists() {
        return true;
    }
    // Checked by name too, since a pid is reused once its process is gone.
    // nextwm is STAR/WM's old name.
    std::fs::read_to_string(proc.join(pid.to_string()).join("comm"))
        .is_ok_and(|comm| matches!(comm.trim(), "starwm" | "nextwm"))
}

/// The desktop this program runs on, when it is one that describes itself.
///
/// One small read per call; programs that follow the system theme already
/// poll it about once a second, which is how a scheme switch reaches them.
pub fn current() -> Option<Desktop> {
    let text = std::fs::read_to_string(path()?).ok()?;
    let d = Desktop::parse(&text)?;
    (d.pid != 0 && alive(d.pid)).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chrome_round_trips_and_has_a_builtin_theme() {
        for &c in Chrome::ALL {
            assert_eq!(Chrome::parse(c.id()), Some(c));
            assert_eq!(Chrome::parse(c.theme()), Some(c));
            assert!(
                super::super::BUILTINS.iter().any(|b| b.id == c.theme()),
                "{c} names theme {} that is not built in",
                c.theme()
            );
        }
        assert_eq!(Chrome::parse("amiga"), None);
    }

    #[test]
    fn a_display_names_its_file() {
        assert_eq!(key(":12").as_deref(), Some("12"));
        assert_eq!(key(":0.1").as_deref(), Some("0"));
        assert_eq!(key("localhost:10.0").as_deref(), Some("localhost_10"));
        assert_eq!(key("wayland-1"), None);
        assert_eq!(key(":x"), None);
    }

    #[test]
    fn a_desktop_file_parses_and_unknown_keys_and_chromes_are_tolerated() {
        let d = Desktop::parse(
            r##"
scheme = "nextstep"
name = "NeXTSTEP"
chrome = "nextstep"
theme = "nextstep"
font = "Helvetica"
display = ":12"
pid = 42
future = true
[palette]
face = "#aaaaaa"
title = "#000000"
"##,
        )
        .unwrap();
        assert_eq!(d.chrome(), Some(Chrome::Nextstep));
        assert_eq!(d.palette.face, Some(Rgb::new(0xaa, 0xaa, 0xaa)));
        assert_eq!(d.palette.select, None);
        let amiga = Desktop::parse("scheme = \"amiga\"\nchrome = \"workbench\"").unwrap();
        assert_eq!(amiga.chrome(), None);
    }

    #[test]
    fn a_file_left_by_a_dead_desktop_is_stale() {
        let dir = tempdir();
        std::fs::create_dir_all(dir.join("self")).unwrap();
        std::fs::create_dir_all(dir.join("7")).unwrap();
        std::fs::write(dir.join("7/comm"), "starwm\n").unwrap();
        std::fs::create_dir_all(dir.join("6")).unwrap();
        std::fs::write(dir.join("6/comm"), "nextwm\n").unwrap();
        std::fs::create_dir_all(dir.join("8")).unwrap();
        std::fs::write(dir.join("8/comm"), "bash\n").unwrap();
        assert!(alive_in(&dir, 7));
        assert!(alive_in(&dir, 6), "the old name");
        assert!(!alive_in(&dir, 8), "a reused pid");
        assert!(!alive_in(&dir, 9), "a gone pid");
        assert!(alive_in(&dir.join("no-proc-here"), 9));
    }

    fn tempdir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "starcore-desktop-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::create_dir_all(&d);
        d
    }
}
