//! Persistent user-owned application sessions; no TCP listener or browser needed.
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use crossbeam_channel::{bounded, Receiver, Sender};

use super::protocol::*;

/// Implemented by application UI controllers, never by the renderer.
/// The session tick while no live producer is active.
const QUIET_TICK: Duration = Duration::from_millis(33);
/// How long a sent scene may wait for its presentation acknowledgement before
/// the next one goes out anyway. A frontend that loses an acknowledgement
/// (a frame it dropped or replaced) would otherwise freeze the session until
/// something else made it repaint, such as the pointer moving over it.
const PRESENTATION_TIMEOUT: Duration = Duration::from_millis(500);
pub trait Controller {
    fn tick(&mut self);
    /// Quiet applications can avoid rebuilding unchanged scenes. Input and
    /// attachment always request a frame independently of this interval.
    fn frame_interval(&self) -> Duration {
        Duration::from_millis(33)
    }
    /// Event-driven adapters return false while their retained UI is unchanged.
    /// Legacy controllers retain their existing periodic scene behavior.
    /// Poll producers independently of the chrome redraw cadence. Live
    /// presentation can shorten this; while the session is otherwise quiet, a
    /// value above the default (up to 250 ms) lets an idle controller sleep.
    fn tick_interval(&self) -> Duration {
        QUIET_TICK
    }
    fn scene_dirty(&self) -> bool {
        true
    }
    /// A channel the controller signals when it has new output (for example a
    /// terminal frame produced on another thread). The session then ticks at
    /// once instead of at its next interval. Called once per session.
    fn wake(&mut self) -> Option<crossbeam_channel::Receiver<()>> {
        None
    }
    fn attached(&mut self) {}
    fn capabilities(&mut self, _capabilities: super::capabilities::Capabilities) {}
    fn supports_presentation_switch(&self) -> bool {
        false
    }
    fn presentation(&mut self, _cells: bool) {}
    fn detached(&mut self) {}
    fn output_pending(&mut self, _pending: bool) {}
    fn scene(&mut self, viewport: Viewport) -> Scene;
    fn input(&mut self, input: Input);
    fn export(&mut self, _message: super::exports::ToHost) {}
    fn media(&mut self, _message: super::media::ToHost) {}
    fn frontend_action(&mut self, _message: super::frontend_actions::ToHost) {}
    fn media_chunks(&mut self) -> Vec<ServerMessage> {
        vec![]
    }
    fn lossless_canvas(&self, _stream: &str) -> bool {
        false
    }
    fn live_frames(&mut self) -> Vec<super::live_canvas::Update> {
        vec![]
    }
    fn effects(&mut self) -> Vec<ServerMessage> {
        vec![]
    }
    /// A controller failure is reported to its attached frontend before close.
    fn failure(&self) -> Option<&str> {
        None
    }
    fn closed(&self) -> bool;
    fn shutdown(&mut self);
}

pub fn socket_path(root: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name.len() > 40
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        bail!("Session names must contain 1–40 letters, digits, '-' or '_'");
    }
    let path = root.join(format!("{name}.sock"));
    if path.as_os_str().len() > 100 {
        bail!("Graphical session socket path is too long");
    }
    Ok(path)
}
pub fn private_root(root: &Path) -> Result<()> {
    if !root.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
    }
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() || meta.file_type().is_symlink() || meta.permissions().mode() & 0o077 != 0 {
        bail!("Graphical session directory must be a private directory (mode 0700)");
    }
    Ok(())
}
pub fn list(root: &Path) -> Result<Vec<String>> {
    if !root.exists() {
        return Ok(vec![]);
    }
    private_root(root)?;
    let mut sessions = vec![];
    for item in fs::read_dir(root)? {
        let path = item?.path();
        if path.extension().is_some_and(|x| x == "sock") {
            if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                sessions.push(name.to_string());
            }
        }
    }
    sessions.sort();
    Ok(sessions)
}

#[derive(Default)]
struct PresentationBudget {
    enabled: bool,
    outstanding: Option<(u64, u64, Instant, usize)>,
}
impl PresentationBudget {
    fn ready(&self, generation: u64) -> bool {
        !self.enabled
            || self.outstanding.is_none_or(|(_, old, started, _)| {
                old != generation || started.elapsed() >= PRESENTATION_TIMEOUT
            })
    }
    fn sent(&mut self, revision: u64, generation: u64, bytes: usize) {
        if self.enabled {
            if let Some((lost, geometry, started, _)) = self.outstanding {
                if geometry == generation {
                    tracing::warn!(
                        revision = lost,
                        generation,
                        waited_ms = started.elapsed().as_millis(),
                        "Scene presentation was never acknowledged; sending the next scene"
                    );
                }
            }
            self.outstanding = Some((revision, generation, Instant::now(), bytes));
        }
    }
    fn presented(&mut self, revision: u64, generation: u64) {
        if let Some((sent, geometry, started, bytes)) = self.outstanding {
            if sent == revision && geometry == generation {
                tracing::debug!(
                    revision,
                    generation,
                    bytes,
                    delivery_ms = started.elapsed().as_millis(),
                    "Scene delivery and presentation acknowledged"
                );
                self.outstanding = None;
            }
        }
    }
}

fn encode_page(scene: &mut Scene, previous: &mut Option<crate::native_surface::Surface>) {
    let Some(page) = &mut scene.list_page else {
        *previous = None;
        return;
    };
    if page.atlas == *previous {
        page.atlas = None;
    } else {
        previous.clone_from(&page.atlas);
    }
}

struct Peer {
    socket: UnixStream,
    messages: Receiver<Option<ClientMessage>>,
    control: Sender<ServerMessage>,
    media: Sender<ServerMessage>,
    frames: Sender<ServerMessage>,
    old_frame: Receiver<ServerMessage>,
    client: Option<String>,
    list_pages: bool,
    navigation: u64,
    assets: std::sync::Mutex<HashSet<String>>,
    presentation: PresentationBudget,
    presentation_switch: bool,
    open_urls_v1: bool,
    canvas_focus_v1: bool,
    clipboard_v1: bool,
}
impl Peer {
    fn new(socket: UnixStream) -> Result<Self> {
        struct Setup<'a> {
            socket: &'a UnixStream,
            armed: bool,
        }
        impl Drop for Setup<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let _ = self.socket.shutdown(std::net::Shutdown::Both);
                }
            }
        }
        let mut setup = Setup {
            socket: &socket,
            armed: true,
        };
        // Accepted sockets can inherit the listener's nonblocking mode on BSD.
        // Dedicated reader/writer threads require blocking streams everywhere.
        socket.set_nonblocking(false)?;
        let (tx, messages) = bounded(64);
        let mut reader = BufReader::new(socket.try_clone()?);
        let mut writer = socket.try_clone()?;
        writer.set_write_timeout(Some(Duration::from_secs(10)))?;
        std::thread::Builder::new()
            .name("star-session-input".into())
            .spawn(move || loop {
                match read_message(&mut reader) {
                    Ok(Some(message)) => {
                        if tx.send(Some(message)).is_err() {
                            return;
                        }
                    }
                    _ => {
                        let _ = tx.send(None);
                        return;
                    }
                }
            })?;
        let (control, rx) = bounded(64);
        let (frames, frame_rx) = bounded(1);
        let (media, media_rx) = bounded(8);
        let old_frame = frame_rx.clone();
        let mut previous = None;
        std::thread::Builder::new()
            .name("star-session-output".into())
            .spawn(move || loop {
                let mut message = crossbeam_channel::select_biased! {
                    recv(rx)->m=>match m {Ok(m)=>m,Err(_)=>return},
                    recv(frame_rx)->m=>match m {Ok(m)=>m,Err(_)=>return},
                    recv(media_rx)->m=>match m {Ok(m)=>m,Err(_)=>return},
                };
                // Deduplicate only here, after the replaceable frame queue.
                // A superseded scene cannot seed the receiving peer's cache.
                if let ServerMessage::Scene { scene } = &mut message {
                    encode_page(scene, &mut previous);
                }
                if write_message(&message, &mut writer).is_err() {
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    return;
                }
            })?;
        setup.armed = false;
        drop(setup);
        Ok(Self {
            socket,
            messages,
            control,
            media,
            frames,
            old_frame,
            client: None,
            assets: std::sync::Mutex::new(HashSet::new()),
            list_pages: false,
            navigation: 0,
            presentation: PresentationBudget::default(),
            presentation_switch: false,
            open_urls_v1: false,
            canvas_focus_v1: false,
            clipboard_v1: false,
        })
    }
    fn control(&self, message: ServerMessage) -> bool {
        self.control.try_send(message).is_ok()
    }
    fn incoming(&self) -> Vec<Option<ClientMessage>> {
        // Every input can require one reliable reply. Only the session thread
        // produces controls, so reserving this much space before admission keeps
        // an input burst from mistaking a full reply queue for a lost peer.
        let available = self.control.capacity().unwrap_or(64) - self.control.len();
        self.messages.try_iter().take(available.min(64)).collect()
    }
    fn scene(&mut self, scene: &Scene) -> bool {
        if self.client.is_none() || !self.presentation.ready(scene.viewport.generation) {
            return false;
        }
        let mut scene = scene.clone();
        let mut assets = self.assets.lock().expect("asset cache");
        if assets.iter().filter(|id| !id.starts_with("skin/")).count() > 8 {
            assets.retain(|id| id.starts_with("skin/"));
        }
        for component in &mut scene.components {
            if let Component::Surface { surface, .. } = component {
                for (id, png) in &mut surface.assets {
                    if let Some(png) = png.take() {
                        if !assets.contains(id) {
                            if assets.iter().filter(|id| id.starts_with("skin/")).count()
                                >= super::assets::SKIN_COUNT
                                || !self.control(ServerMessage::Asset {
                                    id: id.clone(),
                                    png,
                                })
                            {
                                return false;
                            }
                            assets.insert(id.clone());
                        }
                    }
                }
            }
            if let Component::Image { id, png, .. } = component {
                if let Some(png) = png.take() {
                    if !assets.contains(id) {
                        if !self.control(ServerMessage::Asset {
                            id: id.clone(),
                            png,
                        }) {
                            return false;
                        }
                        assets.insert(id.clone());
                    }
                }
            }
        }
        let revision = scene.revision;
        let generation = scene.viewport.generation;
        let message = ServerMessage::Scene { scene };
        let bytes = if self.presentation.enabled {
            match serde_json::to_vec(&message) {
                Ok(encoded) => encoded.len() + 1,
                Err(_) => return false,
            }
        } else {
            0
        };
        let sent = match self.frames.try_send(message) {
            Ok(()) => true,
            Err(crossbeam_channel::TrySendError::Full(message)) => {
                let _ = self.old_frame.try_recv();
                self.frames.try_send(message).is_ok()
            }
            Err(_) => false,
        };
        if sent {
            self.presentation.sent(revision, generation, bytes);
        }
        sent
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}
struct SocketGuard(PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Held by a session server while a window is attached.
///
/// An exclusive session refuses a second window. Probing this lock lets an
/// application decide before connecting whether to attach or to open the new
/// window some other way, including through a terminal bridge that only
/// relays bytes.
struct WindowLock {
    file: Option<fs::File>,
    held: bool,
}
impl WindowLock {
    fn new(socket: &Path) -> Self {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(window_lock_path(socket))
            .inspect_err(|error| tracing::debug!(%error, "Session window lock unavailable"))
            .ok();
        Self { file, held: false }
    }

    /// Hold the lock while `attached`. A probe can hold it for a moment, so a
    /// failed attempt is retried on the next call.
    fn set(&mut self, attached: bool) {
        use rustix::fs::{flock, FlockOperation};
        let Some(file) = &self.file else { return };
        if attached != self.held {
            let operation = if attached {
                FlockOperation::NonBlockingLockExclusive
            } else {
                FlockOperation::Unlock
            };
            if flock(file, operation).is_ok() {
                self.held = attached;
            }
        }
    }
}

fn window_lock_path(socket: &Path) -> PathBuf {
    socket.with_extension("window")
}

/// Whether the session `name` under `root` has a window attached right now.
///
/// False when no server holds the session or the server predates this lock.
pub fn has_window(root: &Path, name: &str) -> bool {
    use rustix::fs::{flock, FlockOperation};
    let Ok(path) = socket_path(root, name) else {
        return false;
    };
    let Ok(file) = fs::File::open(window_lock_path(&path)) else {
        return false;
    };
    match flock(&file, FlockOperation::NonBlockingLockShared) {
        Ok(()) => false,
        Err(error) => error == rustix::io::Errno::WOULDBLOCK,
    }
}

pub fn serve(root: &Path, name: &str, controller: impl Controller) -> Result<()> {
    serve_with_policy(root, name, controller, false)
}

/// Serve one independent window, rejecting attachment while another frontend is active.
/// A disconnected frontend can still reconnect to its own running controller.
pub fn serve_exclusive(root: &Path, name: &str, controller: impl Controller) -> Result<()> {
    serve_with_policy(root, name, controller, true)
}

fn serve_with_policy(
    root: &Path,
    name: &str,
    mut controller: impl Controller,
    exclusive: bool,
) -> Result<()> {
    private_root(root)?;
    let path = socket_path(root, name)?;
    // A stale socket is removed only when no running server accepts it.
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            bail!("Session '{name}' is already running");
        }
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let mut window = WindowLock::new(&path);
    let _window_guard = SocketGuard(window_lock_path(&path));
    let _guard = SocketGuard(path);
    listener.set_nonblocking(true)?;
    let epoch = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    );
    let mut viewport = Viewport::default();
    let mut scene = controller.scene(viewport);
    scene.revision = 1;
    let mut peer: Option<Peer> = None;
    let mut candidates: Vec<(Peer, Instant)> = vec![];
    let mut clients: HashMap<String, Admission> = HashMap::new();
    let mut attached = true;
    let mut input_dirty = false;
    let mut effects = VecDeque::new();
    let mut in_flight = HashSet::new();
    let mut effect_id = 0u64;
    let mut painted = Instant::now();
    let mut live = super::live_canvas::Transport::new()?;
    let mut local_frames = false;
    let mut streamed_frames = false;
    let mut exact: Option<super::pixel_stream::Transport> = None;
    let mut canvas_video_active = false;
    let mut streamed_at = Instant::now() - Duration::from_secs(1);
    let mut history = VecDeque::from([(
        scene.revision,
        scene.viewport.generation,
        scene.interaction,
        scene.scroll_interaction,
    )]);
    let wake = controller.wake();
    loop {
        window.set(peer.is_some());
        let start = Instant::now();
        match listener.accept() {
            Ok((socket, _)) => {
                // Liveness probes and abandoned connections must not steal the
                // active attachment. Promote only a complete protocol handshake.
                if candidates.len() < 4 {
                    match Peer::new(socket) {
                        Ok(candidate) => candidates.push((candidate, Instant::now())),
                        Err(error) => {
                            tracing::debug!(%error, "Discarding connection that closed during session setup")
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        let mut handshake = None;
        let mut index = 0;
        while index < candidates.len() {
            match candidates[index].0.messages.try_recv() {
                Ok(Some(message @ ClientMessage::Hello { .. })) => {
                    let valid = match &message {
                        ClientMessage::Hello {
                            version,
                            viewport,
                            client,
                            ..
                        } => {
                            *version == VERSION
                                && client.len() <= 128
                                && viewport.validate().is_ok()
                        }
                        _ => false,
                    };
                    let (candidate, _) = candidates.swap_remove(index);
                    if valid {
                        if exclusive && peer.is_some() {
                            // No output is queued before Hello, so this socket has
                            // no competing writer. Deliver the error before Drop
                            // closes it; never alter the active window's state.
                            let mut socket = &candidate.socket;
                            let _ = write_message(
                                &ServerMessage::Error {
                                    message: format!("Session '{name}' is already open in another window. Launch starfold without --attach for an independent instance."),
                                },
                                &mut socket,
                            );
                            continue;
                        }
                        if peer.as_ref().is_some_and(|p| p.client.is_some()) {
                            controller.detached();
                        }
                        effects.clear();
                        in_flight.clear();
                        peer = Some(candidate);
                        handshake = Some(Some(message));
                        attached = true;
                    }
                }
                Ok(_) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    candidates.swap_remove(index);
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {
                    if candidates[index].1.elapsed() > Duration::from_secs(5) {
                        candidates.swap_remove(index);
                    } else {
                        index += 1;
                    }
                }
            }
        }
        let messages = match handshake {
            Some(message) => vec![message],
            None => peer.as_ref().map(Peer::incoming).unwrap_or_default(),
        };
        for message in messages {
            let Some(message) = message else {
                if peer.as_ref().is_some_and(|p| p.client.is_some()) {
                    controller.detached();
                }
                peer = None;
                break;
            };
            let Some(p) = peer.as_mut() else {
                break;
            };
            match message {
                ClientMessage::Presentation { viewport: v, cells } => {
                    if p.client.is_some()
                        && p.presentation_switch
                        && controller.supports_presentation_switch()
                        && v.generation > viewport.generation
                    {
                        if let Ok(v) = v.validate() {
                            viewport = v;
                            controller.presentation(cells);
                            input_dirty = true;
                        }
                    }
                }
                ClientMessage::Export { message } => controller.export(message),
                ClientMessage::Media { message } => controller.media(message),
                ClientMessage::FrontendAction { message } => {
                    if p.client.is_some() && p.open_urls_v1 {
                        controller.frontend_action(message);
                        input_dirty = true;
                    }
                }
                ClientMessage::Hello {
                    version,
                    viewport: v,
                    client,
                    capabilities,
                } => {
                    if version != VERSION || client.len() > 128 || v.validate().is_err() {
                        p.control(ServerMessage::Error {
                            message: "Incompatible protocol or viewport".into(),
                        });
                        peer = None;
                        break;
                    }
                    if !clients.contains_key(&client) && clients.len() >= 64 {
                        p.control(ServerMessage::Error {
                            message: "Session client limit reached".into(),
                        });
                        peer = None;
                        break;
                    }
                    clients.entry(client.clone()).or_default();
                    p.client = Some(client);
                    p.list_pages = capabilities.is_some_and(|c| c.list_page_v1);
                    p.navigation = 0;
                    viewport = v;
                    live = super::live_canvas::Transport::new()?;
                    local_frames = false;
                    streamed_frames = false;
                    exact = None;
                    canvas_video_active = false;
                    controller.attached();
                    p.open_urls_v1 = capabilities.is_some_and(|cap| cap.open_urls_v1);
                    p.canvas_focus_v1 = capabilities.is_some_and(|cap| cap.canvas_focus_v1);
                    p.clipboard_v1 = capabilities.is_some_and(|cap| cap.clipboard_v1);
                    if let Some(capabilities) = capabilities {
                        local_frames = capabilities.local_frames;
                        streamed_frames = capabilities.streamed_frames && !local_frames;
                        if streamed_frames && capabilities.lossless_frames {
                            exact = Some(super::pixel_stream::Transport::new()?);
                        }
                        p.presentation.enabled = capabilities.presentation_ack;
                        p.presentation_switch = capabilities.presentation_switch;
                        controller.capabilities(capabilities);
                    }
                    p.control(ServerMessage::Hello {
                        version: VERSION,
                        video_player: true,
                        presentation_switch: controller.supports_presentation_switch(),
                        session: name.into(),
                        epoch: epoch.clone(),
                    });
                    attached = true;
                }
                ClientMessage::Input {
                    id,
                    revision,
                    generation,
                    input,
                } => {
                    let Some(client) = p.client.as_ref() else {
                        peer = None;
                        break;
                    };
                    if p.list_pages
                        && (matches!(&input, Input::Key { code, modifiers: 0 } if matches!(code.as_str(), "up" | "down"))
                            || matches!(&input, Input::Pointer { action, modifiers: 0, .. } if matches!(action.as_str(), "scroll_up" | "scroll_down")))
                    {
                        // Even a rejected wheel or a key at the end of the list
                        // must retire the viewer's prediction on the next scene.
                        p.navigation = p.navigation.max(id);
                        input_dirty = true;
                    }
                    let admission = clients.get_mut(client).expect("registered client");
                    let stale_release = matches!(&input,Input::Pointer{action,..} if action=="up")
                        && admission.cancel_release(revision, generation, &scene);
                    let accepted = admission.admit(id, revision, generation, &scene, &input);
                    tracing::debug!(id, accepted, "Graphical input admitted");
                    let input = if stale_release {
                        Input::CancelPointer
                    } else {
                        input
                    };
                    if accepted {
                        input_dirty = true;
                        match input {
                            Input::Resize { viewport: v } => {
                                if let Ok(v) = v.validate() {
                                    viewport = v;
                                }
                            }
                            Input::Detach => {
                                controller.detached();
                                peer = None;
                                break;
                            }
                            input => controller.input(input),
                        }
                    }
                    if !p.control(ServerMessage::Ack { id, accepted }) {
                        tracing::warn!(id, "Graphical input reply channel closed");
                        peer = None;
                        break;
                    }
                }
                ClientMessage::Presented {
                    revision,
                    generation,
                } => {
                    p.presentation.presented(revision, generation);
                    if let Some((_, _, interaction, scroll)) = history
                        .iter()
                        .find(|(r, g, _, _)| *r == revision && *g == generation)
                    {
                        if let Some(a) = p.client.as_ref().and_then(|c| clients.get_mut(c)) {
                            a.target(revision, generation, *interaction);
                            a.scroll_target(revision, generation, *scroll);
                        }
                    }
                }
                ClientMessage::EffectAck { id } => {
                    in_flight.remove(&id);
                }
                ClientMessage::Ping => {
                    p.control(ServerMessage::Pong);
                }
                ClientMessage::CanvasAck {
                    stream,
                    generation,
                    sequence,
                } => {
                    live.acknowledge(&stream, generation, sequence);
                    if let Some(exact) = &exact {
                        exact.acknowledge(&stream, generation, sequence);
                    }
                }
            }
        }
        controller.output_pending(!effects.is_empty() || !in_flight.is_empty());
        controller.tick();
        for update in controller.live_frames() {
            let stream = match &update {
                super::live_canvas::Update::Frame { stream, .. }
                | super::live_canvas::Update::Close { stream, .. } => stream,
            };
            if controller.lossless_canvas(stream) {
                if let Some(exact) = exact.as_mut() {
                    exact.submit(update)?;
                    continue;
                }
            }
            if (local_frames || streamed_frames) && peer.is_some() {
                if let Some((stream, generation)) = live.submit(update)? {
                    if let Some(p) = &peer {
                        p.control(ServerMessage::CanvasClose { stream, generation });
                    }
                }
            }
        }
        if let Some(exact) = &exact {
            for output in exact.output.try_iter() {
                if let Some(p) = &peer {
                    match output {
                        super::pixel_stream::Output::Frame(frame) => {
                            p.control(ServerMessage::CanvasPixels { frame });
                        }
                        super::pixel_stream::Output::Close(stream, generation) => {
                            p.control(ServerMessage::CanvasClose { stream, generation });
                        }
                        super::pixel_stream::Output::Error(message) => {
                            p.control(ServerMessage::Error { message });
                        }
                    }
                }
            }
        }
        if local_frames || streamed_frames {
            if let Some(p) = &peer {
                if streamed_frames {
                    if streamed_at.elapsed() >= Duration::from_millis(100) {
                        let began = Instant::now();
                        for frame in live.flush_streamed()? {
                            p.control(ServerMessage::CanvasStream { frame });
                        }
                        streamed_at = began;
                    }
                } else {
                    for frame in live.flush()? {
                        p.control(ServerMessage::CanvasFrame { frame });
                    }
                }
            } else {
                live = super::live_canvas::Transport::new()?;
                exact = None;
                local_frames = false;
                streamed_frames = false;
            }
        }
        if let Some(p) = &peer {
            // Drain short bursts at network speed; controls still get a turn.
            for _ in 0..16 {
                if p.media.len() > 6 {
                    break;
                }
                let chunks = controller.media_chunks();
                if chunks.is_empty() {
                    break;
                }
                for message in chunks {
                    match &message {
                        ServerMessage::Media {
                            message: super::media::ToClient::CanvasVideoOpen { .. },
                        } => canvas_video_active = true,
                        ServerMessage::Media {
                            message: super::media::ToClient::CanvasVideoClose { .. },
                        } => canvas_video_active = false,
                        _ => {}
                    }
                    let _ = p.media.try_send(message);
                }
            }
        }
        if peer.as_ref().is_some_and(|p| p.client.is_some())
            && ((attached
                && peer
                    .as_ref()
                    .is_some_and(|p| p.presentation.ready(viewport.generation)))
                || input_dirty
                || (controller.scene_dirty() && painted.elapsed() >= controller.frame_interval()))
        {
            let mut next = controller.scene(viewport);
            if let Some(p) = peer.as_ref().filter(|p| p.list_pages) {
                if let Some(page) = &mut next.list_page {
                    page.through = p.navigation;
                }
            } else {
                next.list_page = None;
            }
            input_dirty = false;
            painted = Instant::now();
            if !next.same_content(&scene) {
                next.revision = scene.revision + 1;
                scene = next;
                attached = true;
            }
            if attached && peer.as_ref().is_some_and(|p| p.client.is_some()) {
                if let Some(p) = &mut peer {
                    attached = !p.scene(&scene);
                    if !attached {
                        let presented = (
                            scene.revision,
                            scene.viewport.generation,
                            scene.interaction,
                            scene.scroll_interaction,
                        );
                        if history.back() != Some(&presented) {
                            history.push_back(presented);
                        }
                        while history.len() > 64 {
                            history.pop_front();
                        }
                    }
                }
            }
        }
        if peer.is_none() {
            effects.clear();
            in_flight.clear();
            let _ = controller.effects();
        } else if effects.len() < 64 {
            effects.extend(controller.effects());
        }
        if let Some(p) = &peer {
            while in_flight.len() < 64 {
                let Some(mut effect) = effects.pop_front() else {
                    break;
                };
                if let ServerMessage::FrontendAction {
                    message: super::frontend_actions::ToClient::OpenUrl { id, .. },
                } = &effect
                {
                    if !p.open_urls_v1 {
                        controller.frontend_action(super::frontend_actions::ToHost::Result {
                            id: *id,
                            error: Some(super::frontend_actions::Error::Unsupported),
                        });
                        input_dirty = true;
                        continue;
                    }
                }
                if matches!(effect, ServerMessage::FocusCanvas { .. }) && !p.canvas_focus_v1 {
                    continue;
                }
                if matches!(effect, ServerMessage::Osc5522 { .. }) && !p.clipboard_v1 {
                    continue;
                }
                let wire = matches!(effect, ServerMessage::Osc72 { .. });
                if let ServerMessage::Osc72 { id, .. } = &mut effect {
                    effect_id += 1;
                    *id = effect_id;
                }
                if !p.control(effect.clone()) {
                    effects.push_front(effect);
                    break;
                }
                if wire {
                    in_flight.insert(effect_id);
                }
            }
        }
        if controller.closed() {
            controller.shutdown();
            if let Some(p) = &peer {
                if let Some(message) = controller.failure() {
                    p.control(ServerMessage::Error {
                        message: message.into(),
                    });
                }
                p.control(ServerMessage::Closed);
                std::thread::sleep(Duration::from_millis(50));
            }
            return Ok(());
        }
        // Live producers run independently of scene painting. Sample them fast
        // enough for 60 Hz interaction instead of imposing a second 30 Hz clock
        // between compositor input and terminal presentation. Ordinary apps and
        // detached sessions retain the quiet polling interval.
        let interval = if peer.is_some() && canvas_video_active {
            Duration::from_millis(2)
        } else if peer.is_some()
            && (((local_frames || streamed_frames)
                && (live.active() || exact.as_ref().is_some_and(|e| e.active())))
                || canvas_video_active)
        {
            Duration::from_millis(8)
        } else {
            QUIET_TICK
        };
        // Live producers may only shorten the tick. In the quiet state a
        // controller may also lengthen it (up to 250 ms) when it has nothing to
        // poll; input and acknowledgements still wake it immediately.
        let interval = if interval == QUIET_TICK {
            controller.tick_interval().min(Duration::from_millis(250))
        } else {
            interval.min(controller.tick_interval())
        };
        let remaining = interval.saturating_sub(start.elapsed());
        // Input and presentation acknowledgements wake the controller immediately.
        // Keep the timer for worker updates and accepting new attachments.
        if let Some(p) = &peer {
            let mut wait = crossbeam_channel::Select::new();
            if p.control.is_full() {
                // Pending input cannot advance until its reply has room. Wait
                // for output instead of spinning on the nonempty input queue.
                wait.send(&p.control);
            } else {
                wait.recv(&p.messages);
                // Controller output wakes the session too; a full control
                // queue must drain first, so it is not watched then.
                if let Some(wake) = &wake {
                    wait.recv(wake);
                }
            }
            let _ = wait.ready_timeout(remaining);
        } else if let Some(wake) = &wake {
            let _ = wake.recv_timeout(remaining);
        } else {
            std::thread::sleep(remaining);
        }
        if let Some(wake) = &wake {
            while wake.try_recv().is_ok() {}
        }
    }
}

/// Stdio relay is disposable: EOF closes only this attachment, not the session.
pub fn relay(socket: &Path) -> Result<()> {
    let mut stream = UnixStream::connect(socket).context("Connect to graphical session")?;
    let mut output = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut stream);
        let _ = stream.shutdown(std::net::Shutdown::Both);
    });
    let mut stdout = io::stdout().lock();
    let mut bytes = [0; 32768];
    loop {
        let n = output.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        stdout.write_all(&bytes[..n])?;
        // A relay must forward a small handshake immediately, even when the
        // controller's scene is idle and no later write would fill a buffer.
        stdout.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_pages_only_reuse_delivered_atlases_within_a_connection() {
        use crate::native_surface::{PixelRect, Surface};
        let mut scene = Scene::from_buffer(
            &crate::ratatui::buffer::Buffer::empty(crate::ratatui::layout::Rect::new(
                0, 0, 100, 40,
            )),
            Viewport::default(),
            1,
        );
        let mut page = ListPage {
            listing: 1,
            through: 0,
            first: 0,
            count: 6,
            total: 100,
            top: 0,
            cursor: 0,
            bounds: PixelRect::new(20, 50, 240, 80),
            row_height: 20,
            wheel_cursor: 0,
            atlas: Some(Surface::new(240, 240, "#000000".into())),
        };
        assert!(page.valid(scene.viewport));
        page.top = u32::MAX;
        assert!(!page.valid(scene.viewport));
        page.top = 0;
        page.row_height = 0;
        assert!(!page.valid(scene.viewport));
        page.row_height = 20;
        scene.list_page = Some(Box::new(page));
        let mut previous = None;
        let mut wire = scene.clone();
        encode_page(&mut wire, &mut previous);
        assert!(wire.list_page.unwrap().atlas.is_some());
        let mut wire = scene.clone();
        wire.list_page.as_mut().unwrap().through = 65;
        assert!(!wire.same_content(&scene));
        encode_page(&mut wire, &mut previous);
        assert!(wire.list_page.unwrap().atlas.is_none());
        let mut plain = scene.clone();
        plain.list_page = None;
        encode_page(&mut plain, &mut previous);
        assert!(previous.is_none());
        encode_page(&mut scene, &mut previous);
        assert!(scene.list_page.unwrap().atlas.is_some());
    }

    #[test]
    fn input_bursts_wait_for_reliable_reply_capacity_without_losing_order() {
        // Keep output deliberately stalled, as with a busy graphical frontend.
        // A live writer would make this regression depend on thread scheduling.
        let (_client, socket) = UnixStream::pair().unwrap();
        let (input, messages) = bounded(64);
        let (control, replies) = bounded(64);
        let (media, _media) = bounded(8);
        let (frames, old_frame) = bounded(1);
        let peer = Peer {
            socket,
            messages,
            control,
            media,
            frames,
            old_frame,
            client: Some("paused-movie".into()),
            assets: std::sync::Mutex::new(HashSet::new()),
            list_pages: false,
            navigation: 0,
            presentation: PresentationBudget::default(),
            presentation_switch: false,
            open_urls_v1: false,
            canvas_focus_v1: false,
            clipboard_v1: false,
        };
        let mut acknowledged = Vec::new();
        for burst in 0..16 {
            for _ in 0..63 {
                assert!(peer.control(ServerMessage::Pong));
            }
            for offset in 0..64 {
                input
                    .send(Some(ClientMessage::Input {
                        id: burst * 64 + offset,
                        revision: 1,
                        generation: 1,
                        input: Input::Key {
                            code: "space".into(),
                            modifiers: 0,
                        },
                    }))
                    .unwrap();
            }
            let first = peer.incoming();
            assert_eq!(first.len(), 1);
            let Some(ClientMessage::Input { id, .. }) = &first[0] else {
                panic!("input");
            };
            assert!(peer.control(ServerMessage::Ack {
                id: *id,
                accepted: true,
            }));
            assert!(peer.incoming().is_empty());
            assert_eq!(peer.messages.len(), 63);
            for reply in replies.try_iter() {
                if let ServerMessage::Ack { id, .. } = reply {
                    acknowledged.push(id);
                }
            }
            for message in peer.incoming() {
                let Some(ClientMessage::Input { id, .. }) = message else {
                    panic!("input");
                };
                assert!(peer.control(ServerMessage::Ack { id, accepted: true }));
            }
            for reply in replies.try_iter() {
                let ServerMessage::Ack { id, .. } = reply else {
                    panic!("acknowledgment");
                };
                acknowledged.push(id);
            }
        }
        assert_eq!(acknowledged, (0..1024).collect::<Vec<_>>());
        assert!(peer.messages.is_empty());
    }

    #[test]
    fn skin_assets_use_reliable_channel_once_and_survive_scene_replacement() {
        use crate::native_surface::{PixelRect, Primitive, Surface};
        use base64::Engine;
        let (client, server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(client);
        let mut peer = Peer::new(server).unwrap();
        peer.client = Some("skins".into());
        let png = super::super::assets::encode_png(&crate::image::RgbaImage::new(3, 3)).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&png)
            .unwrap();
        let id = super::super::assets::skin_id(&bytes);
        let mut surface = Surface::new(20, 20, "#000000".into());
        surface.assets.insert(id.clone(), Some(png.clone()));
        surface.nodes.push(Primitive::Sprite {
            rect: PixelRect::new(0, 0, 20, 20),
            asset: id.clone(),
            source: PixelRect::new(0, 0, 3, 3),
            insets: Some([1, 1, 1, 1]),
            tint: None,
        });
        let mut scene = Scene::from_buffer(
            &crate::ratatui::buffer::Buffer::empty(crate::ratatui::layout::Rect::new(0, 0, 2, 2)),
            Viewport {
                columns: 2,
                rows: 2,
                ..Viewport::default()
            },
            1,
        );
        scene.components.push(Component::Surface {
            rect: Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            surface,
        });
        assert!(peer.scene(&scene));
        let mut asset_count = 0;
        loop {
            match read_message::<ServerMessage>(&mut reader).unwrap().unwrap() {
                ServerMessage::Asset {
                    id: sent,
                    png: payload,
                } => {
                    assert_eq!(sent, id);
                    assert_eq!(payload, png);
                    asset_count += 1;
                }
                ServerMessage::Scene { scene: wire } => {
                    assert!(!serde_json::to_string(&wire).unwrap().contains(&png));
                    let Component::Surface { surface, .. } = &wire.components[0] else {
                        panic!("surface")
                    };
                    assert_eq!(surface.assets.get(&id), Some(&None));
                    break;
                }
                _ => panic!("unexpected message"),
            }
        }
        assert_eq!(asset_count, 1);
        // Preview rotation cannot make the reliable skin cache forget its IDs.
        for n in 0..10 {
            peer.assets.lock().unwrap().insert(format!("preview/{n}"));
        }
        scene.revision = 2;
        assert!(peer.scene(&scene));
        assert!(matches!(
            read_message::<ServerMessage>(&mut reader).unwrap(),
            Some(ServerMessage::Scene { .. })
        ));
        assert!(peer.assets.lock().unwrap().contains(&id));
    }
    #[test]
    fn frontend_url_actions_negotiate_without_sending_new_messages_to_old_peers() {
        use super::super::frontend_actions::{Error, ToClient, ToHost};
        struct Opener {
            ready: bool,
            offered: bool,
            result: Option<ToHost>,
            done: std::sync::mpsc::Sender<ToHost>,
        }
        impl Controller for Opener {
            fn tick(&mut self) {}
            fn attached(&mut self) {
                self.ready = true;
            }
            fn scene(&mut self, viewport: Viewport) -> Scene {
                Scene::from_buffer(
                    &crate::ratatui::buffer::Buffer::empty(crate::ratatui::layout::Rect::new(
                        0, 0, 100, 40,
                    )),
                    viewport,
                    0,
                )
            }
            fn input(&mut self, _: Input) {}
            fn effects(&mut self) -> Vec<ServerMessage> {
                if !self.ready {
                    return vec![];
                }
                if std::mem::replace(&mut self.offered, true) {
                    return vec![];
                }
                vec![ServerMessage::FrontendAction {
                    message: ToClient::OpenUrl {
                        id: 1,
                        url: "https://example.org/".into(),
                    },
                }]
            }
            fn frontend_action(&mut self, message: ToHost) {
                self.result = Some(message);
            }
            fn closed(&self) -> bool {
                self.result.is_some()
            }
            fn shutdown(&mut self) {
                self.done.send(self.result.take().unwrap()).unwrap();
            }
        }
        for supported in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("private");
            let socket = socket_path(&root, "opener").unwrap();
            let (done, result) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                serve(
                    &root,
                    "opener",
                    Opener {
                        ready: false,
                        offered: false,
                        result: None,
                        done,
                    },
                )
                .unwrap()
            });
            let start = Instant::now();
            let mut stream = loop {
                if let Ok(stream) = UnixStream::connect(&socket) {
                    break stream;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut capabilities = super::super::capabilities::Capabilities::detected(
                &crate::graphics::Graphics::disabled(),
            );
            capabilities.open_urls_v1 = true;
            write_message(
                &ClientMessage::Hello {
                    version: VERSION,
                    viewport: Viewport::default(),
                    client: "opener-proof".into(),
                    capabilities: supported.then_some(capabilities),
                },
                &mut stream,
            )
            .unwrap();
            let mut received = false;
            while let Some(message) = read_message::<ServerMessage>(&mut reader).unwrap() {
                match message {
                    ServerMessage::FrontendAction {
                        message: ToClient::OpenUrl { id, url },
                    } => {
                        assert!(supported, "new wire message reached a legacy peer");
                        assert_eq!(url, "https://example.org/");
                        received = true;
                        write_message(
                            &ClientMessage::FrontendAction {
                                message: ToHost::Result { id, error: None },
                            },
                            &mut stream,
                        )
                        .unwrap();
                    }
                    ServerMessage::Closed => break,
                    _ => {}
                }
            }
            assert_eq!(received, supported);
            assert_eq!(
                result.recv_timeout(Duration::from_secs(2)).unwrap(),
                ToHost::Result {
                    id: 1,
                    error: (!supported).then_some(Error::Unsupported),
                }
            );
            server.join().unwrap();
        }
    }
    #[test]
    fn ignored_input_is_acknowledged_without_resending_the_scene() {
        struct Quiet(bool);
        impl Controller for Quiet {
            fn tick(&mut self) {}
            fn frame_interval(&self) -> Duration {
                Duration::from_secs(60)
            }
            fn scene(&mut self, viewport: Viewport) -> Scene {
                Scene::from_buffer(
                    &crate::ratatui::buffer::Buffer::empty(crate::ratatui::layout::Rect::new(
                        0,
                        0,
                        viewport.columns,
                        viewport.rows,
                    )),
                    viewport,
                    0,
                )
            }
            fn input(&mut self, input: Input) {
                if matches!(input, Input::Key { code, .. } if code == "char:q") {
                    self.0 = true;
                }
            }
            fn closed(&self) -> bool {
                self.0
            }
            fn shutdown(&mut self) {}
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let socket = socket_path(&root, "quiet").unwrap();
        let server = std::thread::spawn(move || serve(&root, "quiet", Quiet(false)).unwrap());
        let start = Instant::now();
        let mut stream = loop {
            if let Ok(stream) = UnixStream::connect(&socket) {
                break stream;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        write_message(
            &ClientMessage::Hello {
                version: VERSION,
                viewport: Viewport::default(),
                client: "quiet-test".into(),
                capabilities: None,
            },
            &mut stream,
        )
        .unwrap();
        assert!(matches!(
            read_message::<ServerMessage>(&mut reader).unwrap(),
            Some(ServerMessage::Hello { .. })
        ));
        assert!(matches!(
            read_message::<ServerMessage>(&mut reader).unwrap(),
            Some(ServerMessage::Scene { .. })
        ));
        let send_key = |stream: &mut UnixStream, id, code: &str| {
            write_message(
                &ClientMessage::Input {
                    id,
                    revision: 1,
                    generation: 1,
                    input: Input::Key {
                        code: code.into(),
                        modifiers: 0,
                    },
                },
                stream,
            )
            .unwrap()
        };
        send_key(&mut stream, 1, "unknown");
        assert!(matches!(
            read_message::<ServerMessage>(&mut reader).unwrap(),
            Some(ServerMessage::Ack {
                id: 1,
                accepted: true
            })
        ));
        stream
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        assert!(
            read_message::<ServerMessage>(&mut reader).is_err(),
            "ignored input must not trigger a PNG render"
        );
        send_key(&mut stream, 2, "char:q");
        server.join().unwrap();
    }
    #[test]
    fn presentation_budget_preserves_legacy_clients_and_rejects_stale_feedback() {
        let mut budget = PresentationBudget::default();
        budget.sent(1, 1, 4096);
        assert!(budget.ready(1));
        budget.enabled = true;
        budget.sent(1, 1, 4096);
        assert!(!budget.ready(1));
        budget.presented(2, 1);
        budget.presented(1, 2);
        assert!(!budget.ready(1));
        // Resizing must not wait for a frame the frontend now discards.
        assert!(budget.ready(2));
        budget.sent(2, 2, 8192);
        budget.presented(1, 1);
        assert!(!budget.ready(2));
        budget.presented(2, 2);
        assert!(budget.ready(2));
    }

    #[test]
    fn window_lock_reports_an_attached_window() {
        let root = tempfile::tempdir().unwrap();
        let socket = socket_path(root.path(), "player").unwrap();
        assert!(!has_window(root.path(), "player"));
        let mut window = WindowLock::new(&socket);
        assert!(!has_window(root.path(), "player"));
        window.set(true);
        assert!(has_window(root.path(), "player"));
        assert!(!has_window(root.path(), "other"));
        window.set(false);
        assert!(!has_window(root.path(), "player"));
        window.set(true);
        drop(window);
        assert!(!has_window(root.path(), "player"));
    }

    #[test]
    fn lost_presentation_acknowledgement_expires() {
        let mut budget = PresentationBudget {
            enabled: true,
            ..Default::default()
        };
        budget.sent(1, 1, 4096);
        assert!(!budget.ready(1));
        budget.outstanding.as_mut().unwrap().2 = Instant::now() - PRESENTATION_TIMEOUT;
        assert!(budget.ready(1));
        budget.sent(2, 1, 4096);
        assert!(!budget.ready(1));
        budget.presented(2, 1);
        assert!(budget.ready(1));
    }

    #[test]
    fn slow_presentation_keeps_only_one_scene_in_flight() {
        let (client, server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(client);
        let mut peer = Peer::new(server).unwrap();
        peer.client = Some("paced".into());
        peer.presentation.enabled = true;
        let mut scene = Scene::from_buffer(
            &crate::ratatui::buffer::Buffer::empty(crate::ratatui::layout::Rect::new(0, 0, 80, 24)),
            Viewport {
                columns: 80,
                rows: 24,
                ..Viewport::default()
            },
            1,
        );
        assert!(peer.scene(&scene));
        scene.revision = 2;
        assert!(!peer.scene(&scene));
        let Some(ServerMessage::Scene { scene: first }) = read_message(&mut reader).unwrap() else {
            panic!("expected the first scene");
        };
        assert_eq!(first.revision, 1);
        assert!(!peer.scene(&scene));
        peer.presentation.presented(1, first.viewport.generation);
        scene.revision = 3;
        assert!(peer.scene(&scene));
        let Some(ServerMessage::Scene { scene: next }) = read_message(&mut reader).unwrap() else {
            panic!("expected the latest scene");
        };
        assert_eq!(next.revision, 3);
        assert!(peer.presentation.outstanding.unwrap().3 > 0);
    }

    #[test]
    fn accepted_nonblocking_stream_waits_for_a_complete_handshake() {
        let (mut client, server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let peer = Peer::new(server).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        write_message(
            &ClientMessage::Hello {
                capabilities: None,
                version: VERSION,
                viewport: Viewport::default(),
                client: "slow-handshake".into(),
            },
            &mut client,
        )
        .unwrap();
        assert!(matches!(
            peer.messages.recv_timeout(Duration::from_secs(1)).unwrap(),
            Some(ClientMessage::Hello { .. })
        ));
    }
    #[test]
    fn socket_names_cannot_escape_private_directory() {
        assert!(socket_path(Path::new("/tmp/core"), "../escape").is_err());
        assert!(socket_path(Path::new("/tmp/core"), "work_2").is_ok());
    }
}
