//! The application side of Kitty's paste events and clipboard reads (OSC 5522).
//!
//! With paste events on (`Application::with_paste_events`), a paste does not
//! arrive as text. The terminal lists the MIME types on its clipboard instead,
//! with a one-time password, and the application reads the types it wants
//! without a permission prompt. Because the terminal does the reading, this
//! reaches the clipboard of the computer at the terminal, over SSH too.
//!
//! Feed each `Input::Osc5522` text to [`Paste::input`]. On
//! [`PasteEvent::Offered`], call [`Paste::read`] once with the wanted types
//! (`text/plain` for an ordinary paste), then send [`Paste::effects`] from
//! `Application::effects`.
//!
//! <https://sw.kovidgoyal.net/kitty/clipboard/>
use super::protocol::ServerMessage;
use base64::{engine::general_purpose::STANDARD, Engine as _};

const ID: &str = "starpaste";
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum PasteEvent {
    /// The user pasted: the clipboard holds these MIME types. Call
    /// [`Paste::read`] with the ones to take.
    Offered(Vec<String>),
    /// The data read, by MIME type, in the order it arrived. Types the
    /// clipboard could not supply are missing.
    Data(Vec<(String, Vec<u8>)>),
    /// The terminal refused or could not read the clipboard.
    Failed(String),
}

#[derive(Default)]
pub struct Paste {
    /// The one-time password of the latest paste, still base64 as received.
    password: Option<String>,
    offered: Option<Vec<String>>,
    reading: Option<Vec<(String, Vec<u8>)>>,
    bytes: usize,
    out: Vec<(String, Option<String>)>,
}

impl Paste {
    pub fn new() -> Self {
        Self::default()
    }

    /// A read is in progress.
    pub fn busy(&self) -> bool {
        self.reading.is_some()
    }

    /// Handle one `Input::Osc5522` text.
    pub fn input(&mut self, text: &str) -> Option<PasteEvent> {
        let (header, payload) = text.split_once(';').unwrap_or((text, ""));
        let fields: Vec<(&str, &str)> = header
            .split(':')
            .filter_map(|f| f.split_once('='))
            .collect();
        let get = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        if get("type") != Some("read") {
            return None;
        }
        let status = get("status")?;
        let ours = get("id") == Some(ID);
        let mime = get("mime")
            .and_then(|m| STANDARD.decode(m).ok())
            .and_then(|m| String::from_utf8(m).ok());
        match (ours, status) {
            // A paste event: the type list, under a one-time password.
            (false, "OK") => {
                self.password = get("pw").map(str::to_owned);
                self.offered = Some(Vec::new());
                None
            }
            (false, "DATA") if mime.as_deref() == Some(".") => {
                let list = STANDARD.decode(payload).ok()?;
                let list = String::from_utf8_lossy(&list);
                self.offered
                    .get_or_insert_with(Vec::new)
                    .extend(list.split_whitespace().map(str::to_owned));
                None
            }
            (false, "DONE") => self.offered.take().map(PasteEvent::Offered),
            (true, "OK") => None,
            (true, "DATA") => {
                let mime = mime?;
                let reading = self.reading.as_mut()?;
                let Ok(bytes) = STANDARD.decode(payload) else {
                    self.reading = None;
                    return Some(PasteEvent::Failed("The clipboard sent invalid data".into()));
                };
                self.bytes += bytes.len();
                if self.bytes > MAX_BYTES {
                    self.reading = None;
                    return Some(PasteEvent::Failed(
                        "The clipboard holds more than 64 MiB".into(),
                    ));
                }
                match reading.last_mut() {
                    Some((last, data)) if *last == mime => data.extend(bytes),
                    _ => reading.push((mime, bytes)),
                }
                None
            }
            (true, "DONE") => self.reading.take().map(PasteEvent::Data),
            (_, error) => {
                let ours = ours && self.reading.take().is_some();
                let pasted = !ours && self.offered.take().is_some();
                (ours || pasted).then(|| {
                    PasteEvent::Failed(match error {
                        "EPERM" => "Reading the clipboard was not allowed".into(),
                        "ENOSYS" => "The clipboard is not available".into(),
                        "EBUSY" => "The clipboard is busy".into(),
                        other => format!("The clipboard could not be read ({other})"),
                    })
                })
            }
        }
    }

    /// Read these MIME types from the clipboard. After a paste event this uses
    /// its one-time password, so the terminal does not ask; a second read, or
    /// one without a paste, may ask for permission.
    pub fn read(&mut self, types: &[&str]) {
        let mut meta = format!("type=read:id={ID}");
        if let Some(password) = self.password.take() {
            meta += &format!(":pw={password}:name={}", STANDARD.encode("Paste event"));
        }
        self.reading = Some(Vec::new());
        self.bytes = 0;
        self.out
            .push((meta, Some(STANDARD.encode(types.join(" ")))));
    }

    /// Messages for the terminal, to return from `Application::effects`.
    pub fn effects(&mut self) -> Vec<ServerMessage> {
        self.out
            .drain(..)
            .map(|(meta, payload)| ServerMessage::Osc5522 { meta, payload })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        STANDARD.encode(s)
    }

    #[test]
    fn a_paste_event_offers_types_then_reads_with_its_password() {
        let mut paste = Paste::new();
        let pw = b64("one-time");
        assert_eq!(paste.input(&format!("type=read:status=OK:pw={pw}")), None);
        assert_eq!(
            paste.input(&format!(
                "type=read:status=DATA:mime={}:pw={pw};{}",
                b64("."),
                b64("text/plain image/png\n")
            )),
            None
        );
        assert_eq!(
            paste.input(&format!("type=read:status=DONE:pw={pw}")),
            Some(PasteEvent::Offered(vec![
                "text/plain".into(),
                "image/png".into()
            ]))
        );
        paste.read(&["image/png"]);
        let ServerMessage::Osc5522 { meta, payload } = paste.effects().remove(0) else {
            unreachable!()
        };
        assert_eq!(
            meta,
            format!("type=read:id=starpaste:pw={pw}:name={}", b64("Paste event"))
        );
        assert_eq!(payload.unwrap(), b64("image/png"));
        assert!(paste.busy());
        paste.input("type=read:status=OK:id=starpaste");
        let mime = b64("image/png");
        paste.input(&format!(
            "type=read:status=DATA:id=starpaste:mime={mime};{}",
            STANDARD.encode(b"\x89PN")
        ));
        paste.input(&format!(
            "type=read:status=DATA:id=starpaste:mime={mime};{}",
            STANDARD.encode(b"G")
        ));
        assert_eq!(
            paste.input("type=read:status=DONE:id=starpaste"),
            Some(PasteEvent::Data(vec![(
                "image/png".into(),
                b"\x89PNG".to_vec()
            )]))
        );
        assert!(!paste.busy());
    }

    #[test]
    fn refusals_are_reported_once() {
        let mut paste = Paste::new();
        paste.read(&["text/plain"]);
        assert_eq!(
            paste.input("type=read:status=EPERM:id=starpaste"),
            Some(PasteEvent::Failed(
                "Reading the clipboard was not allowed".into()
            ))
        );
        assert_eq!(paste.input("type=read:status=EPERM:id=starpaste"), None);
        // Writes and other replies are not paste traffic.
        assert_eq!(paste.input("type=write:status=DONE"), None);
    }
}
