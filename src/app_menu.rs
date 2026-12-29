//! Local StarWM title menus for native Starfleet applications.
//!
//! Register once per process and retain the handle for the lifetime of the UI.
//! Forward actions to the UI thread and request a repaint. The callback runs
//! on a worker and should return promptly. Keep an in-app settings shortcut
//! available on other desktops and when registration fails.
//!
//! ```no_run
//! use starcore::app_menu::{Action, AppMenu};
//! let (tx, rx) = std::sync::mpsc::sync_channel(8);
//! let menu = AppMenu::listen(&[Action::Settings], move |action| {
//!     let _ = tx.try_send(action);
//! })?;
//! // In the event loop, open the app's own settings for Action::Settings.
//! # drop((menu, rx));
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! Protocol v1 uses one Unix datagram socket with a filesystem link per
//! advertised action at `$XDG_RUNTIME_DIR/starcore-menu-v1-<pid>-<code>`.
//! The compositor obtains the PID from the Wayland client credentials and
//! sends exactly one ASCII byte matching the code. No commands, paths or
//! arbitrary labels are accepted. Only register local, non-destructive UI
//! actions. Processes sharing the user's runtime directory can request them.

use std::{
    io,
    os::unix::{fs::FileTypeExt, net::UnixDatagram},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

/// Standard title menu commands, ordered and labelled by the desktop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
#[repr(u8)]
pub enum Action {
    /// Open configuration. Use one settings variant per menu.
    Settings = b's',
    /// Open configuration with theme selection.
    ThemesAndSettings = b'p',
    /// Create a new tab in the application.
    NewTab = b't',
    /// Switch between tiling and scrolling.
    ToggleLayout = b'm',
}

/// Dropping this handle withdraws all actions and stops the listener.
pub struct AppMenu {
    paths: Vec<PathBuf>,
    stopped: Arc<AtomicBool>,
}

impl AppMenu {
    /// Advertise supported actions for the current process.
    pub fn listen(
        actions: &[Action],
        dispatch: impl FnMut(Action) + Send + 'static,
    ) -> io::Result<Self> {
        let root = std::env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
        Self::start(Path::new(&root), actions, dispatch)
    }

    fn start(
        root: &Path,
        actions: &[Action],
        mut dispatch: impl FnMut(Action) + Send + 'static,
    ) -> io::Result<Self> {
        if !root.is_absolute()
            || actions.is_empty()
            || (actions.contains(&Action::Settings) && actions.contains(&Action::ThemesAndSettings))
            || actions
                .iter()
                .enumerate()
                .any(|(i, a)| actions[..i].contains(a))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let pid = std::process::id();
        let base = root.join(format!("starcore-menu-v1-{pid}"));
        let names = actions
            .iter()
            .map(|a| root.join(format!("starcore-menu-v1-{pid}-{}", *a as u8 as char)));
        // A failed connect distinguishes a stale socket after PID reuse from
        // an existing registration. Never unlink other kinds of entries.
        let mut paths = vec![base.clone()];
        paths.extend(names);
        for path in std::iter::once(base).chain(
            b"sptm"
                .iter()
                .map(|code| root.join(format!("starcore-menu-v1-{pid}-{}", *code as char))),
        ) {
            if path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket())
            {
                match UnixDatagram::unbound()?.connect(&path) {
                    Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                        std::fs::remove_file(path)?
                    }
                    _ => return Err(io::ErrorKind::AddrInUse.into()),
                }
            }
        }
        let socket = UnixDatagram::bind(&paths[0])?;
        let stopped = Arc::new(AtomicBool::new(false));
        let mut menu = Self {
            stopped: stopped.clone(),
            paths: vec![paths[0].clone()],
        };
        for path in paths.into_iter().skip(1) {
            std::fs::hard_link(&menu.paths[0], &path)?;
            menu.paths.push(path);
        }
        let actions = actions.to_vec();
        std::thread::Builder::new()
            .name("starcore-menu".into())
            .spawn(move || {
                let mut packet = [0; 2];
                while !stopped.load(Ordering::Acquire) {
                    let result = socket.recv(&mut packet);
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    match result {
                        Ok(1) => {
                            if let Some(action) = actions.iter().find(|a| **a as u8 == packet[0]) {
                                dispatch(*action);
                            }
                        }
                        Ok(_) => (),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })?;
        Ok(menu)
    }
}

impl Drop for AppMenu {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(sender) = UnixDatagram::unbound() {
            let _ = sender
                .set_nonblocking(true)
                .and_then(|_| sender.send_to(&[0], &self.paths[0]));
        }
        for path in self.paths.iter().rev() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_filters_packets_and_withdraws_actions() {
        let root = std::env::temp_dir().join(format!("starcore-menu-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let menu = AppMenu::start(&root, &[Action::Settings, Action::NewTab], move |a| {
            tx.send(a).unwrap();
        })
        .unwrap();
        assert!(AppMenu::start(&root, &[Action::Settings], |_| {}).is_err());
        let sender = UnixDatagram::unbound().unwrap();
        for bytes in [b"ss".as_slice(), &[0], b"m", b"s", b"t"] {
            sender.send_to(bytes, &menu.paths[1]).unwrap();
        }
        for action in [Action::Settings, Action::NewTab] {
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap(),
                action
            );
        }
        drop(menu);
        std::fs::remove_dir(root).unwrap();
    }
}
