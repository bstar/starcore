//! The application side of Kitty's OSC 72 file drops: accept a drop where the
//! application wants it, collect the dropped file list and, when the files
//! live on another machine, receive their bytes into a private staging folder.
//!
//! The frontend relays the terminal's messages as `Input::Osc72` once the
//! launcher opts in (`Application::with_drops`). Feed each one to
//! [`DropTarget::input`] and send [`DropTarget::effects`] from
//! `Application::effects`. Only copies are accepted: the source keeps its files.
//!
//! <https://sw.kovidgoyal.net/kitty/dnd-protocol/>
use super::{
    drop_receive::{self, Incoming, Progress},
    protocol::ServerMessage,
};
use base64::Engine as _;
use std::path::PathBuf;

const URI_LIST: &str = "text/uri-list";
const MAX_LIST: usize = 8 * 1024 * 1024;

/// What one terminal message changed.
#[derive(Debug)]
pub enum DropEvent {
    /// The drag moved, entered or left. `Some` holds the logical position of
    /// a drag this application accepts there; repaint any drop highlight.
    Hover(Option<(i32, i32)>),
    /// The drop was accepted and its file list is being read.
    Started,
    /// Files from another machine are arriving through the terminal.
    Receiving { files: usize },
    /// The dropped files, ready to read.
    Files(DroppedFiles),
    /// The drop could not be completed.
    Failed(String),
}

/// Dropped files. Files received from another machine live in a private
/// staging folder that is removed when this value is dropped, so keep it for
/// as long as the paths are needed. Local files are their original paths.
#[derive(Debug)]
pub struct DroppedFiles {
    pub paths: Vec<PathBuf>,
    stage: Option<tempfile::TempDir>,
}

impl DroppedFiles {
    /// Whether the paths are received copies rather than the originals.
    pub fn staged(&self) -> bool {
        self.stage.is_some()
    }
}

enum Receiving {
    List {
        mime: u64,
        bytes: Vec<u8>,
        remote: bool,
    },
    Files(Incoming),
}

#[derive(Default)]
pub struct DropTarget {
    enabled: bool,
    offers_files: bool,
    hover: Option<(i32, i32)>,
    answered: Option<bool>,
    receiving: Option<Receiving>,
    out: Vec<(String, Option<String>)>,
}

impl DropTarget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the terminal answered the capability query: drops work.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The logical position of an accepted drag over the window.
    pub fn hover(&self) -> Option<(i32, i32)> {
        self.hover
    }

    /// A drop is being read.
    pub fn busy(&self) -> bool {
        self.receiving.is_some()
    }

    /// Handle one `Input::Osc72` text. `accepts` says whether the application
    /// takes files at a logical position.
    pub fn input(
        &mut self,
        text: &str,
        mut accepts: impl FnMut(i32, i32) -> bool,
    ) -> Option<DropEvent> {
        let message = Message::parse(text)?;
        if message.number("i") != Some(1) {
            return None;
        }
        match message.get("t") {
            Some("q") if !self.enabled => {
                self.enabled = true;
                // Accepting drops and naming this machine are separate
                // requests; the name lets the terminal send local paths
                // instead of file contents when both ends share a machine.
                self.send("t=a:i=1", Some(URI_LIST));
                self.send("t=a:x=1:i=1", drop_receive::machine_identity().as_deref());
                None
            }
            Some("m") if self.enabled => {
                let (x, y) = (message.number("x")?, message.number("y")?);
                let allowed = message.number("o").unwrap_or(0);
                if x >= 0 && y >= 0 && !message.payload.is_empty() {
                    self.offers_files = message.payload.split_whitespace().any(|m| m == URI_LIST);
                }
                let accept = x >= 0
                    && y >= 0
                    && allowed & 1 != 0
                    && self.offers_files
                    && self.receiving.is_none()
                    && accepts(x, y);
                // Answer only changes: some terminals send another hover for
                // every answer, which would otherwise never settle.
                if self.answered != Some(accept) {
                    self.answered = Some(accept);
                    if accept {
                        self.send("t=m:o=1:i=1", Some(URI_LIST));
                    } else {
                        self.send("t=m:o=0:i=1", None);
                    }
                }
                let hover = accept.then_some((x, y));
                (hover != self.hover).then(|| {
                    self.hover = hover;
                    DropEvent::Hover(hover)
                })
            }
            Some("M") if self.enabled => {
                let left = self.hover.take().is_some();
                self.answered = None;
                self.offers_files = false;
                let mime = message
                    .payload
                    .split_whitespace()
                    .position(|m| m == URI_LIST)
                    .map(|i| i as u64 + 1);
                let at = message.number("x").zip(message.number("y"));
                let wanted = message.number("o").unwrap_or(1) & 1 != 0
                    && self.receiving.is_none()
                    && at.is_some_and(|(x, y)| x >= 0 && y >= 0 && accepts(x, y));
                match mime.filter(|_| wanted) {
                    Some(mime) => {
                        self.receiving = Some(Receiving::List {
                            mime,
                            bytes: Vec::new(),
                            remote: false,
                        });
                        self.send(&format!("t=r:x={mime}:i=1"), None);
                        Some(DropEvent::Started)
                    }
                    None => {
                        self.send("t=r:o=0:i=1", None);
                        left.then_some(DropEvent::Hover(None))
                    }
                }
            }
            Some("r") | None if self.receiving.is_some() => match self.receive(text, &message) {
                Ok(event) => event,
                Err(error) => Some(self.fail(error)),
            },
            // The frontend reports its own failures as `t=R`; the terminal
            // reports cancelled or failed transfers as `t=E`.
            Some("R" | "E") if self.receiving.is_some() && message.payload != "OK" => {
                let reason = message
                    .payload
                    .split_once(':')
                    .map_or(message.payload, |(_, r)| r);
                Some(self.fail(anyhow::anyhow!(
                    "{}",
                    if reason.is_empty() {
                        "cancelled"
                    } else {
                        reason
                    }
                )))
            }
            _ => None,
        }
    }

    /// Give up on the drop being read.
    pub fn cancel(&mut self) {
        if self.receiving.take().is_some() {
            self.send("t=r:o=0:i=1", None);
        }
    }

    /// Messages for the terminal, to return from `Application::effects`.
    pub fn effects(&mut self) -> Vec<ServerMessage> {
        self.out
            .drain(..)
            .map(|(meta, payload)| ServerMessage::Osc72 {
                id: 0,
                meta,
                payload,
            })
            .collect()
    }

    fn send(&mut self, meta: &str, payload: Option<&str>) {
        self.out.push((meta.into(), payload.map(String::from)));
    }

    fn fail(&mut self, error: anyhow::Error) -> DropEvent {
        self.cancel();
        DropEvent::Failed(format!("{error:#}"))
    }

    fn receive(&mut self, text: &str, message: &Message<'_>) -> anyhow::Result<Option<DropEvent>> {
        match self.receiving.as_mut() {
            Some(Receiving::Files(incoming)) => match incoming.receive(text)? {
                Progress::Chunk => Ok(None),
                Progress::Next(request) => {
                    self.send(&request, None);
                    Ok(None)
                }
                Progress::Complete => {
                    let Some(Receiving::Files(incoming)) = self.receiving.take() else {
                        unreachable!()
                    };
                    self.send("t=r:o=1:i=1", None);
                    let (stage, paths) = incoming.into_files();
                    Ok(Some(DropEvent::Files(DroppedFiles {
                        paths,
                        stage: Some(stage),
                    })))
                }
            },
            Some(Receiving::List {
                mime,
                bytes,
                remote,
            }) => {
                anyhow::ensure!(
                    message.number("x") == Some(*mime as i32)
                        && message.number("y").unwrap_or(0) == 0,
                    "Unexpected drop data"
                );
                *remote |= message.number("X") == Some(1);
                let data = base64::engine::general_purpose::STANDARD
                    .decode(message.payload)
                    .or_else(|_| {
                        base64::engine::general_purpose::STANDARD_NO_PAD.decode(message.payload)
                    })?;
                anyhow::ensure!(
                    bytes.len() + data.len() <= MAX_LIST,
                    "Dropped file list too large"
                );
                bytes.extend(data);
                // A nonempty m=0 chunk still precedes the empty terminator.
                if !message.payload.is_empty() || message.number("m").unwrap_or(0) != 0 {
                    return Ok(None);
                }
                let list = String::from_utf8(std::mem::take(bytes))?;
                if *remote {
                    let incoming = Incoming::new(&list, *mime)?;
                    let request = incoming.request();
                    let files = list
                        .lines()
                        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
                        .count();
                    self.receiving = Some(Receiving::Files(incoming));
                    self.send(&request, None);
                    return Ok(Some(DropEvent::Receiving { files }));
                }
                let paths = local_paths(&list)?;
                self.receiving = None;
                self.send("t=r:o=1:i=1", None);
                Ok(Some(DropEvent::Files(DroppedFiles { paths, stage: None })))
            }
            None => Ok(None),
        }
    }
}

/// Paths named by a local `text/uri-list`.
fn local_paths(list: &str) -> anyhow::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for uri in list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let path = uri
            .strip_prefix("file://")
            .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
            .ok_or_else(|| anyhow::anyhow!("Drop is not a file"))?;
        let bytes: Vec<u8> = percent_decode(path.as_bytes())?;
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_vec(bytes))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(String::from_utf8(bytes)?);
        paths.push(path);
    }
    anyhow::ensure!(!paths.is_empty(), "Nothing was dropped");
    Ok(paths)
}

fn percent_decode(raw: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            anyhow::ensure!(i + 2 < raw.len(), "Invalid file name");
            out.push(u8::from_str_radix(
                std::str::from_utf8(&raw[i + 1..i + 3])?,
                16,
            )?);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    anyhow::ensure!(!out.contains(&0), "Invalid file name");
    Ok(out)
}

struct Message<'a> {
    fields: Vec<(&'a str, &'a str)>,
    payload: &'a str,
}

impl<'a> Message<'a> {
    fn parse(raw: &'a str) -> Option<Self> {
        let (header, payload) = raw.split_once(';').unwrap_or((raw, ""));
        let fields = header
            .split(':')
            .map(|part| part.split_once('=').filter(|(k, _)| !k.is_empty()))
            .collect::<Option<Vec<_>>>()?;
        Some(Self { fields, payload })
    }
    fn get(&self, key: &str) -> Option<&'a str> {
        self.fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }
    fn number(&self, key: &str) -> Option<i32> {
        self.get(key)?.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(target: &mut DropTarget) -> Vec<String> {
        target
            .effects()
            .into_iter()
            .map(|e| match e {
                ServerMessage::Osc72 { meta, payload, .. } => match payload {
                    Some(p) => format!("{meta};{p}"),
                    None => meta,
                },
                _ => unreachable!(),
            })
            .collect()
    }

    fn enabled() -> DropTarget {
        let mut target = DropTarget::new();
        assert!(target.input("t=q:i=1", |_, _| true).is_none());
        assert!(target.enabled());
        let out = sent(&mut target);
        assert_eq!(out[0], "t=a:i=1;text/uri-list");
        assert!(out[1].starts_with("t=a:x=1:i=1"));
        target
    }

    #[test]
    fn local_drop_where_accepted_yields_the_original_paths() {
        let mut target = enabled();
        let event = target.input("t=m:x=3:y=4:o=3:i=1;text/plain text/uri-list", |x, _| {
            x < 10
        });
        assert!(matches!(event, Some(DropEvent::Hover(Some((3, 4))))));
        assert_eq!(sent(&mut target), ["t=m:o=1:i=1;text/uri-list"]);
        // Moving within the accepted area does not answer again.
        target.input("t=m:x=5:y=4:o=3:i=1", |x, _| x < 10);
        assert!(sent(&mut target).is_empty());
        // Outside it the drag is refused.
        assert!(matches!(
            target.input("t=m:x=12:y=4:o=3:i=1", |x, _| x < 10),
            Some(DropEvent::Hover(None))
        ));
        assert_eq!(sent(&mut target), ["t=m:o=0:i=1"]);
        target.input("t=m:x=5:y=4:o=3:i=1", |x, _| x < 10);
        sent(&mut target);
        assert!(matches!(
            target.input("t=M:x=5:y=4:o=3:i=1;text/plain text/uri-list", |x, _| x
                < 10),
            Some(DropEvent::Started)
        ));
        assert_eq!(sent(&mut target), ["t=r:x=2:i=1"]);
        let list =
            base64::engine::general_purpose::STANDARD.encode("file:///home/me/a%20b.png\r\n");
        assert!(target
            .input(&format!("t=r:x=2:m=1:i=1;{list}"), |_, _| true)
            .is_none());
        let Some(DropEvent::Files(files)) = target.input("t=r:x=2:m=0:i=1;", |_, _| true) else {
            panic!("no files")
        };
        assert_eq!(files.paths, [PathBuf::from("/home/me/a b.png")]);
        assert!(!files.staged());
        assert_eq!(sent(&mut target), ["t=r:o=1:i=1"]);
        assert!(!target.busy());
    }

    #[test]
    fn remote_drop_receives_file_contents_into_a_stage() {
        let mut target = enabled();
        target.input("t=m:x=1:y=1:o=1:i=1;text/uri-list", |_, _| true);
        target.input("t=M:x=1:y=1:o=1:i=1;text/uri-list", |_, _| true);
        sent(&mut target);
        let list =
            base64::engine::general_purpose::STANDARD.encode("file://mac/Users/me/note.txt\n");
        target.input(&format!("t=r:x=1:X=1:i=1;{list}"), |_, _| true);
        assert!(matches!(
            target.input("t=r:x=1:X=1:i=1;", |_, _| true),
            Some(DropEvent::Receiving { files: 1 })
        ));
        assert_eq!(sent(&mut target), ["t=r:x=1:y=1:i=1"]);
        target.input("t=r:x=1:y=1:m=1:i=1;aGk", |_, _| true);
        let Some(DropEvent::Files(files)) = target.input("t=r:x=1:y=1:m=0:i=1;", |_, _| true)
        else {
            panic!("no files")
        };
        assert!(files.staged());
        assert_eq!(std::fs::read(&files.paths[0]).unwrap(), b"hi");
        assert_eq!(sent(&mut target), ["t=r:o=1:i=1"]);
    }

    #[test]
    fn refused_and_failed_drops_close_the_transfer() {
        let mut target = enabled();
        target.input("t=M:x=1:y=1:o=1:i=1;text/plain", |_, _| true);
        assert_eq!(sent(&mut target), ["t=r:o=0:i=1"]);
        target.input("t=M:x=1:y=1:o=1:i=1;text/uri-list", |_, _| false);
        assert_eq!(sent(&mut target), ["t=r:o=0:i=1"]);
        target.input("t=M:x=1:y=1:o=1:i=1;text/uri-list", |_, _| true);
        sent(&mut target);
        assert!(
            matches!(target.input("t=E:i=1;EPERM:denied", |_, _| true), Some(DropEvent::Failed(r)) if r == "denied")
        );
        assert_eq!(sent(&mut target), ["t=r:o=0:i=1"]);
        assert!(!target.busy());
        // Messages for another client are not ours.
        assert!(DropTarget::new().input("t=q:i=2", |_, _| true).is_none());
    }
}
