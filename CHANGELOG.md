# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
On 0.x, an API change is a minor bump and a fix is a patch.

## [Unreleased]

### Added

- Linux apps can register a native StarWM title menu with `app_menu::AppMenu`.
  Settings and optional tab and layout actions run in the owning app.

- Native viewers can negotiate `list_page_v1` for a bounded row atlas and
  per-connection input reconciliation. Unchanged atlases are omitted on the
  wire. Existing peers continue receiving complete ordinary scenes.

- With `gpu-renderer`, `terminal_graphics::renderer::TextureRenderer` uses an
  application's wgpu 30 device and queue to render native scenes to sampleable
  premultiplied RGBA textures without CPU readback.
- `session::has_window` reports whether a session server has a window
  attached. The server holds an advisory lock on `<session>.window` while one
  is, so an application can open another window on its own session instead of
  being refused by an exclusive one, including through a terminal bridge.
- UI sans text has faces. Inter ships at Regular, Medium, SemiBold and Bold,
  and `native_surface::TextFace` sets a text node's weight, tabular figures,
  tracking, case-sensitive forms and stylistic sets (`Surface::face`,
  `Surface::text_faces`). `text::ui_sans_face_width` measures faced text.
  Older frontends ignore faces.
- UI sans text is tracked for its size: open below 13 px, closed from 16 px
  up, close to Inter's dynamic metrics. Widths from `ui_sans_width` follow.

- `theme::desktop`: the period desktop a program runs on. STAR/WM (starwm) writes
  `$XDG_STATE_HOME/star/desktop/<display>.toml` naming its scheme, a STAR
  theme, a chrome, a font and a palette; `desktop::current()` reads it and
  ignores one whose desktop is gone. `desktop::Chrome` is the one list of
  period chromes (`Warp`, `Nextstep`) applications draw from, with `parse`,
  `id` and the theme that dresses each.
- The `os2-warp` and `nextstep` desktop themes are built in (from STAR/FOLD).
- `system` follows a running desktop before Stylix, Omarchy and COSMIC, and
  hands back that desktop's whole theme, chrome included. `Source::Desktop`
  reports it. Applications that poll the system theme follow a scheme switch.

- `client::run_terminal_socket_with_notices` runs a terminal-socket frontend
  with a notices callback, so it can send the host work finished outside an
  input event (STAR/FLUX sends files pasted on the presenting computer).
- A frontend's event callback can answer a paste, as it already could a key
  press: its input goes in place of `Input::Paste`. Callbacks that return
  `None` for pastes are unchanged.
- A proportional UI face. CORE now bundles Inter (Regular and SemiBold, SIL
  Open Font License, `assets/fonts/Inter-LICENSE.txt`). A surface with
  `Surface::ui_sans` (`with_ui_sans()`) draws its text in Inter, SemiBold for
  bold; text marked `mono` keeps the terminal face.
- `Application::native_sans` and `Runtime::native_sans` turn that on for every
  native surface an application or the hosted UI draws. It takes precedence
  over `native_monospace`.
- `terminal_graphics::text::ui_sans_width(text, size, bold)` measures a line as
  a `ui_sans` surface draws it, emoji included, so applications can wrap and
  truncate proportional text exactly. The face is bundled, so the measurement
  matches the frontend locally and over SSH.
- `Application::native_window_radius` and `Runtime::native_window_radius` round
  the outer corners of the native frame onto the theme background.

### Changed

- The bundled UI sans is Inter 4.1 (Regular, Medium, SemiBold, Bold) in
  place of Geist: drawn for screens, it is closer to the system UI faces of
  macOS and holds its shapes at 11 to 13 px.
- UI sans text is drawn with grayscale coverage instead of RGB subpixel
  coverage: frames are shown on displays of any density and subpixel order,
  often scaled, where colour fringes read as blur.
- UI sans text is drawn as macOS draws it: outlines are darkened by 0.0121 of
  the size, at most 0.3 pixels, and coverage blends in display space for light
  and dark text alike. Grid text keeps its linear-light blend.
- On macOS, outline glyphs off the terminal grid are rasterised by Core Text,
  with the system's font smoothing. cosmic-text still shapes and places them
  from the bundled fonts, so widths match other platforms exactly. Colour
  glyphs and font collections keep the swash rasteriser.

### Fixed

- The graphical frontend no longer stops presenting when the pointer leaves
  a Kitty window. crossterm drops Kitty's mouse-leave report, which it cannot
  parse, and then blocked reading stdin until the next input arrived.
  Terminal input is now read through a non-blocking description of the
  terminal, separate from the one frames are written to.
- A graphical session no longer freezes when a frontend loses one presentation
  acknowledgement. The server sends the next scene after 500 ms without one,
  and logs the lost revision. Before, the picture stopped until the pointer
  moved over the window and forced a repaint.
- Surround movie audio reaches ALSA/PipeWire in ALSA's channel order. 5.1 and
  7.1 were sent in FFmpeg's order, so the centre (dialogue) played as
  rear-left and a stereo downmix put speech in the left ear alone.

- Movie frames are released on a steady timeline instead of the moment the
  audio clock passes them. The audio clock is anchored to callback times and
  carried about a millisecond of jitter into frame spacing; frames now follow
  a monotonic timeline slewed gradually toward audio, re-anchoring only after
  seeks, pauses or underruns. Timestamps rounded by the container (Matroska's
  1 ms ticks turn 23.976 fps into 41/42 ms steps) are presented at their true
  cadence. On a 144 Hz display 24p frames now hold a steady six refreshes,
  where about one in seven previously held five or seven, visible as judder
  in pans.

## [0.27.0] - 2026-12-03

### Added

- `drop_target::DropTarget` takes files dragged onto the window (OSC 72)
  without each application writing the protocol. Feed it each
  `Input::Osc72` with a callback that says where files are accepted, and send
  its `effects()`. It reports `DropEvent::Hover` for a drop highlight, then
  `Files` with `DroppedFiles`: the original paths for a drop from the same
  machine, or copies received through the terminal over SSH, kept in a private
  folder until the value is dropped.

- Paste events (OSC 5522). `Application::with_paste_events` turns on Kitty's
  paste events (`client::run_with_paste_events`): a paste then lists the
  clipboard's MIME types as `Input::Osc5522` instead of typing text, and
  `clipboard::Paste` reads the wanted types with the paste's one-time password,
  so pictures and copied files can be pasted, over SSH too.
  `ServerMessage::Osc5522` carries the reads; a client that writes them
  reports `clipboard_v1`, and the session drops them for peers that do not.

- `Application::with_terminal_events` maps terminal events CORE does not read
  itself, such as OSC 72 and OSC 5522 from a crossterm that parses them, to
  inputs, with or without a presentation preference.

- `Host::app_mut` gives the application outside an input, for example to pass
  pasted text it read back to the host as an ordinary paste.

## [0.26.0] - 2026-12-03

### Added

- `ServerMessage::FocusCanvas` lets an application hand a live canvas the
  keyboard, for example after a mouse click outside it. A client that can take
  it reports `canvas_focus_v1`, and the session drops the message for peers
  that do not, so older frontends never see an unknown message.

- Pointer shapes. `native_surface::Cursor` names the CSS cursors terminals
  accept in OSC 22 (default, pointer, text, column and row resize, grab,
  grabbing, move, crosshair, not-allowed, wait, help). A surface declares them
  with `Surface::cursor(rect, cursor)`, stored in the new serde-defaulted
  `Surface::cursors`, so older frontends ignore them. `Content::cursors` adds
  frame-level regions, for a drag handle that straddles two panes. Field
  widgets show a text cursor and hit regions without a declared shape show a
  hand. The frontend takes the topmost surface's shape, ignores anything
  beneath a modal, and a pane divider's resize shape wins over all of them.

### Changed

- A client key hook may consume a key press it handled itself, instead of the
  press always reaching the application as well.

### Fixed

- Emoji draw in color even when the terminal's font has its own monochrome
  glyph for the code point, as JetBrains Mono Nerd Font does for ❤. Emoji
  presentation sequences (default-emoji pictographs, VS16, keycaps, flags,
  skin tones and ZWJ sequences) are shaped with the installed color emoji
  family.

## [0.25.4] - 2026-11-26

### Added

- `theme = "system"` follows the active Omarchy theme when there is no Stylix
  palette. `theme::system` reads Omarchy's `colors.toml` for the current theme,
  maps its colour roles onto base16 and uses the theme's declared light or dark
  mode. Omarchy rewrites that file on every theme switch, so an application
  that checks the system theme again picks up the change.
  `theme::system::parse_omarchy` is public for applications that watch the file
  themselves.

## [0.25.3] - 2026-11-25

### Added

- `Controller::wake` lets a controller hand the session a channel it signals
  when it has output ready, such as a terminal frame produced on another
  thread. The session then ticks immediately instead of at its next interval.
  The default returns `None`, keeping existing controllers unchanged. In
  STAR/FLUX this took keystroke-to-frame latency from about 18 ms to about
  2 ms.

## [0.25.2] - 2026-11-20

### Changed

- A quiet session (no live producer active) now honours a controller's
  `tick_interval` above the 33 ms default, up to 250 ms, so idle controllers
  can sleep longer. The default is unchanged and input still wakes a session
  immediately.

## [0.25.1] - 2026-11-19

### Fixed

- A view that re-executes itself (a machine switch, or returning to the local
  view) no longer fails with "File exists": each process image creates its own
  private Kitty helper directory instead of one named only by PID.

## [0.25.0] - 2026-11-19

### Changed

- The library is renamed from STAR/KIT (`starkit`) to STAR/CORE (`starcore`),
  and the repository moves to `github.com/bstar/starcore`. Applications change
  the dependency key to `starcore`, point `git` at the new repository, and
  replace `starkit::` paths with `starcore::`. Log filters use `starcore=`.
- Environment variables use the `STAR_CORE_` / `STARCORE_` prefixes, built-in
  commands use the `core.` namespace (`core.quit`, `core.theme`, ...), and
  runtime directories are `starcore-<uid>`. The frontend/host handshake is now
  `STAR_CORE_BRIDGE` / `STAR_CORE_CLIENT`, so frontends and hosts from before
  0.25 cannot attach to each other; restart running sessions after upgrading.
- The Swift package is `apple/StarCore` with the `StarCore` library product.

## [0.24.0] - 2026-11-18

First tagged release since 0.8.1. It collects the 0.9 to 0.24 development
candidates that applications pinned by revision, including the 0.19 fleet
typography, 0.23 workspace interactions and 0.24 movie streaming.

### Added (0.24 movie streaming)

- Authenticated adaptive HLS with seekable VOD playlists, per-segment lazy FFmpeg encoding, HEVC hardware probing, H.264 software fallback, MKV input and AAC audio conversion. Bound each of two movie caches to 384 MiB; stop codec workers on session shutdown. Existing original-file clients remain compatible.

- Optional codec-free `streaming` engine: loopback HTTP GET/HEAD and bounded original-file byte ranges, opaque media IDs, bearer-token sessions, catalog/clock endpoints and supervised OpenSSH bootstrap/forwarding. Applications own catalog and channel policy; native clients can reuse the wire contract without terminal rendering.

### Fixed (0.24 movie streaming)

- Default Linux adaptive movies to CPU HEVC, preserving 4K while avoiding Radeon VAAPI's silently corrupt pictures and black Apple TV playback. Keep VAAPI opt-in for driver testing; compare decoded pixels against source frames in the streaming integration proof.

### Fixed (0.23.1 flat checkboxes)

- Flat graphical checkboxes use a compact square, vector checkmark and left-aligned label. Focus rings surround the square; the full label remains clickable.

### Added (0.23.0 action presentation)

- Per-action theme color overrides and bounded physical icon sizes for shared buttons, preserving default styling for existing apps.

### Added (0.22.2 burn icon)

- Shared flame icon uses portable vector paths, including on existing native-path frontends.

### Fixed (0.22.1 bridge shutdown)

- Consume the asynchronous terminal bridge shutdown reply before returning input to the shell, including after UI updates. Preserve shell keys queued after the reply and bound missing-client waits.

### Added (0.22.0 candidate)

- Opt-in physical 1 px flat pane borders, including focused outlines. Existing applications retain 2 px outlines.

### Fixed (0.21.1 bounded icons and field insets)

- Icon paths clamp to strict local bounds on mounted surfaces.
- Field padding preserves line height and uses matching physical text insets.
- Explicit button font sizes apply to native controls as well as labels.

### Added (0.21 workspace presentation and idle updates)

- Opt-in persistent hosts can replace a newly installed executable only after
  the app permits it and saves its UI state. Frontends reconnect to the same
  session; active workers are never stopped by the framework.
- Button icons use shared bounded vector paths, independent of Nerd Font glyphs
  and available to existing native-path frontends.
- Flat panes now highlight the ancestor pane of the focused control. Custom
  content retains its pane highlight without a second interior focus rectangle.


### Added (0.20 anchored context menus)

- Shared modal menus can anchor to their invocation point, clamped within cells
  or graphics, with the same solved keyboard focus and pointer targets.
- Hosted native input preserves right/middle buttons for application context
  actions instead of discarding them. Left-control activation remains separate.

### Fixed (HDR preview chroma)

- Preserve saturated HDR colors when converting movie previews to SDR. Bright
  colored titles retain their hue in playback, posters and SSH proxies instead
  of becoming mostly white; reference shadow luminance remains unchanged.


### Changed (0.19 STAR/FLEET typography)

- STAR/FLUX is the shared graphical typography reference. UI surfaces and hosted
  controls use the attaching display's terminal family, physical pixel sizing,
  and KIT's existing cosmic-text/Swash native renderer. SSH hosts do not choose
  the display font. Cell mode continues to use the terminal grid.
- `with_ui_text` now follows that family instead of forcing bundled Liberation.
  `with_bundled_ui_text` retains an explicit opt-in for fixed-face artwork.
- Hosted controls default to monospace body text at 12 px, with explicit heading
  sizes preserved. Applications should inherit these defaults.


### Added (0.18 workspace hierarchy)

- Shared workflow steps reuse navigation command state and pointer handling.
- Configurable native base typography keeps explicit headlines independent,
  across directly rendered controls and mounted graphical content.


### Added (0.17 container spacing)

- Opt-in container padding and physical group gaps share KIT's solved body,
  rendering and hit geometry. Native panes inset their headings consistently;
  cell fallback rounds physical spacing to its grid. Defaults stay unchanged.


### Added (0.16 graphical workspace presentation)

- Applications can request the negotiated terminal monospace font for all shared
  graphical controls through `Application::native_monospace`. Existing consumers
  retain their UI faces. Both direct and mounted scene rendering use the policy.
- Optional flat chrome, shared navigation destinations with selected/hover states,
  and headline sizing let native workspaces follow reviewed graphical layouts
  without replacing KIT's layout, controls, hit regions or terminal frontend.


### Added (0.15 workspace interaction)

- Optional domain mouse interception uses the shared frame coordinates in cell
  and graphical hosts. Unconsumed input retains KIT capture and focus behavior.
- Optional compact group spacing, semantic primary actions and striped data lists;
  existing consumers keep their previous defaults.


### Added (0.14 domain paste input)

- Optional `Application::intercept_paste` handles dropped folder URLs before
  focused-field editing in both cell and graphical hosts. Existing applications
  keep their normal paste behavior by default.

### Added (0.13 frontend URL actions)

- Negotiated HTTP/HTTPS opening on the attaching computer, with bounded
  asynchronous startup, process reaping and typed failures. Host requests carry
  URLs only; remote commands and local paths are rejected.
- `frontend_actions::Requests` supplies bounded application tracking and
  disconnect cleanup. Hosted applications receive results through
  `Application::frontend_action`. Legacy peers receive no new wire messages.

### Added (0.13 shared list scrollbars)

- Overflowing lists, tables and trees share bounded cell/native tracks and
  draggable thumbs, with space reserved beside text and table columns.
  Scrolling retains selection; resizing, modal changes and removed targets
  cancel capture. Short lists reclaim the track without a new pane solve.
- Resolved list geometry is available through `Placement::list_layout`.
- Cell modals clear the covered backing cells before painting their own chrome,
  preventing background borders, text and selection styles from showing through.

### Added (0.13 application migration hooks)

- Controlled focus requests and user focus events retain modal isolation and
  restore temporarily hidden controls. Custom slots receive local wheel events
  in cells and native sessions.
- Hosts expose resolved geometry for domain paging and a release-filtered key
  interceptor for stateful chords, while ordinary commands/editing stay shared.
- Inline cancellation reports its editor, and presentation switching remains
  available inside modal fields without losing their values or focus.

### Added (0.13 table control candidate)

- Shared bounded table columns with fixed, fill and weighted widths, left/center/
  right alignment, Unicode clipping and stable heading/row geometry in cells
  and graphics. Native numeric values align using shaped text advances.
- The independent gallery now shows track durations and aligned shortcut columns.
  Scrolling, pointer selection, narrow windows and geometry invalidation have
  regression coverage. Consumer migrations remain pending.

### Fixed (0.13 terminal reply ownership)

- Ordinary presentation preferences no longer enable OSC 72 negotiation. Its
  capability reply was parsed as keyboard input by stock crossterm, making
  apps with a plain `q` shortcut exit after their first real Kitty frame.
- Extension-aware consumers explicitly opt in through the OSC 72 preference
  entry points, preserving FOLD's vendored parser and drag/drop contract.

### Fixed (0.13 frontend acceleration)

- Terminal frontends prefer GPU rendering when supported, including when the
  shell requests `gpu`, and recover through CPU if setup or a GPU frame fails.
  Explicit `cpu` remains available; offscreen GPU benchmarks stay strict.
- A small frontend GPU/CPU indicator follows the actual renderer, including
  fallback, without changing controller geometry or the transport protocol.
- Composite that indicator once after pane, modal and live-canvas layers, so
  each window has one indicator rather than one in every surface.

### Fixed (0.13 text control candidate)

- Multiline navigation follows the active presentation before painting, rather
  than retaining a previous cell wrap width in native proportional text.
- Password cells scroll and show the caret without placing plaintext in the
  render buffer; non-caret native lines retain their beginning in large values.
- Public multiline/password constructors and the independent gallery exercise
  native edits, submission, masked cells and state across presentation changes.

### Fixed (0.13 terminal and movie compatibility)

- Retain bounded keyboard/paste input while resize or presentation frames are pending, preserving command order without replay after disconnect. Verify frontend loss by closing the fixture's terminal rather than invoking the application's Quit shortcut.

- Bound Unix graphics probing to one synchronous terminal owner, preserving terminal attributes and following keyboard input without a detached reader. Distinguish measured cell geometry from image-picker estimates; allow an explicit bounded query deadline for slow SSH links.
- Preserve container-declared anamorphic pixel aspect in native playback, posters and SSH proxies when decoder frames report square or missing metadata. Fit proxies by display dimensions, retain source data without an extra pixel copy, and reject excessive normalized frame sizes before filter allocation.

### STAR/MUX integration candidate

- Stream native terminal cells and font controls alongside independently paced app canvases and PCM audio.
- Preserve bounded multi-window presentation, file-drop reception, and lossless canvas transport.
- Skip transparent native-terminal image tiles and batch graphics recovery to reduce idle GPU work while preserving lost-image recovery.
- Update ZIP and TLS dependencies to versions passing the current advisory gate; retain the explicitly pinned upstream mouse-coordinate parser fix.

### Added (0.13 terminal typography candidate)

- Negotiate the presenting terminal's fractional font size, actual cell dimensions and face-derived zoom metrics without requiring fonts on an SSH host.
- Opt-in terminal surface typography shapes complete styled runs, anchors glyph clusters to measured columns and preserves cell-joining symbols. Existing editor grids and UI text retain their presentation behavior.


### Added (0.13 GPU renderer candidate)

- Optional `gpu-renderer` feature using Vello/wgpu for native vector and image composition, with CPU as the default and explicit GPU or Auto selection through `STAR_GRAPHICS_RENDERER`.
- Reusable `SceneRenderer` and backend diagnostics, bounded GPU image caching, readback limits, and a changing-scene hardware benchmark. Linux/Vulkan is verified; text coverage and terminal transport remain on CPU.

### Added (0.13 application UI candidate)

- A retained application UI tree shared by cell and graphical presentation, with stable control identities, bounded custom content slots and presentation-specific headings.
- A validated command registry for controls, scoped shortcuts and help; shared modal focus, text editing, selection, pointer capture and generation-aware cancellation.
- An event-driven persistent application adapter that retains quiet scenes while preserving existing media, live-canvas, export and SSH transport paths.
- An independent component gallery using the public application contract in both presentations. The five application migrations remain acceptance work; this candidate is not a framework release.

### Fixed (0.13 terminal drag-and-drop candidate)

- Coalesce hover positions across interleaved mouse reports and frame/effect acknowledgments, preserving ordered interaction boundaries and increasing input IDs. Include bounded message-type counts in queue overflow errors without exposing typed content or file paths.


- Coalesce queued OSC 72 drag-hover positions under writer backpressure, retaining the MIME offer and preserving drop, data, chunk, client and enter/leave boundaries. Prevent a held file drag from exhausting the frontend control queue.


- Cancel incoming drop requests and unregister OSC 72 drop reporting before restoring the shell, including error and panic restoration. Prevent drag metadata from reaching the parent terminal after the frontend exits.

### Fixed (0.13 GPU renderer candidate)

- Preserve the GPU image atlas through empty and vector-only live-canvas overlay passes, preventing cached workspace text from disappearing after its first frame. Add a hardware regression covering 120 redraws.

### Fixed (0.13 verification candidate)

- Reserve PCM cache space with an MSRV-compatible atomic compare-and-exchange loop; exercise concurrent reservations at the process limit.
- Isolate Kitty verification state, wait for actual resized pixels, and retain live-canvas logs and terminal text for failures.

### Fixed (0.13 application UI candidate)

- Add page-aware list/table navigation and explicit selected-item activation. Preserve modified navigation shortcuts, synchronize retained scroll with data changes and hit geometry, and finish slider drags released outside their bounds.
- Reconcile focus and enabled state before pasted or pointer input, and cancel pending list clicks when scrolling changes their target.
- Highlight the active pane and modal shell in both presentations, including read-only dialogs without focusable controls.

- Align graphical heading, label, field and list text; use consistent workspace margins and pane gaps. Honor explicit dialog dimensions in both presentations instead of forcing them to at least half the viewport.
- Pin the upstream Crossterm coordinate-underflow fix in KIT and standalone example roots, preventing a zero mouse/cursor coordinate from crashing the gallery. Optimize starter dependencies in development and provide a release preview build.

- Retain native surface rasters in a 16 MB / 64-entry cache so live presentation does not rerasterize unchanged chrome. Fractional placements retain their original rendering path.
- Centralize the reference Classic, Silver and raised Kanagawa chrome palette interpretation inside KIT.

### Fixed (0.12.2 candidate)

- Backpressure graphical input against available acknowledgment capacity instead of disconnecting a busy frontend and tearing down its paused movie. Keep ordered inputs queued while output catches up, and log attachment timeout diagnostics.
- Match movie letterboxing to the preview well in native placements. Highlight A/S/F in movie Audio, Subtitles and Full screen controls using the same geometry as their labels and cell counterparts.
- Preserve HDR shadows and midtones with a Mobius SDR conversion shared by movie playback, proxies and posters. Fit color processing to the actual preview placement before float conversion; resizing does not reopen the stream and fullscreen can recover source detail. Coalesce pending seeks to the final decoder generation.
- Redraw retired cell-image footprints when previews become text, move, shrink or are covered by a modal. Preserve incremental updates for unchanged images and avoid terminal cursor queries.
- Overlap live-canvas transport and decoding with a bounded two-frame window, retaining ordered H.264 packets and compatibility with existing hosts. Disconnect both decoder channels before joining on close or reattachment.

### Fixed (0.12.1 candidate)

- Composite live-canvas overlays with their own alpha after clearing the stream hole, avoiding opaque bands behind rounded borders and floating controls. Renderer requests retain the active stream set alongside the exact scene.

### Added (0.12 candidate)

- Theme-derived rounded desktop viewport frames that stay outside native video placements.

- Negotiated, frontend-local mouse hiding over a live canvas, restoring the cursor over controls, on focus loss, disconnect and exit. Kitty/Cocoa owns a balanced cursor hide with a client-lifetime watchdog.

### Added (0.11 candidate)

- Opt-in soft workspace chrome, negotiated native theme gradients with bounded raster caching, floating panels and context menus.
- Credit-bounded export delivery to a frontend-owned folder with checksum verification, atomic no-clobber completion and disconnect cleanup.

### Fixed (0.11 candidate)

- Keep independently mounted native surfaces in their own physical placements,
  preventing duplicated, shifted desktop docks and overlapping controls.
- Composite transparent placements over existing pixels so rounded docks and focus outlines preserve the desktop beneath them.
- Route modal and floating-control input ahead of live canvases and preserve precise local hover across physical placements.

### Added (0.10 candidate)

- Additive `canvas_video_high_quality` negotiation for full-resolution H.264
  canvases up to 3840×2160, including 4:4:4 software decoding. Legacy peers keep
  their 1280×720/2 MiB contract; new clients accept bounded 8 MiB access units.


- Start persistent application controllers before attaching a terminal-owned
  frontend, so normal SSH launch and `--restart` work for fresh sessions.

- Negotiated H.264 live canvases on media-enabled local frontends, using the
  movie hardware/software decoder helpers on a worker without playback buffering.
  One access unit in flight, packet/dimension bounds, local Kitty file feedback
  and epoch cancellation bound work independently of input and recording.
  Compatibility JPEG/remote-TTY previews retain 10 fps pacing; inline PNGs have
  an 8 MiB/s per-canvas payload budget. Embedded input also routes streamed frames.

- SIMD bilinear scaling for live canvases, with a direct pixel path at 1:1,
  reducing per-frame work on the terminal input thread without changing captures.
- Shared theme-picker pointer handling in native and cell views: wheel to browse,
  click to choose, and modal bounds that prevent input reaching the underlying app.
- Shared searchable command guide with native/cell layouts, ranked and typo-tolerant search, category filters, and modal input handling.

### Added (0.9 candidate)

- Negotiated, bounded live-canvas video over SSH, including inline Kitty
  presentation in remote shells. A presentation-only frontend example reuses
  KIT's independent PCM worker for remote app audio without application backend
  dependencies on the terminal computer.

- Active local live-canvas sessions sample producers every 8 ms, independently
  of UI scene painting. Quiet apps and detached sessions keep the 33 ms timer.

- Retained-framebuffer display recovery: exact frame/layout snapshots, automatic
  focus restoration, bounded cached-tile repairs, and restoration of idle live
  canvases and paused video. Ctrl+L refreshes all layers without restarting the
  rasterizer. Real Kitty tests fault-inject missing terminal placements.

- Audio transport uses one state-dependent Play/Pause button in a stable slot,
  matching the existing movie transport behavior.

- Shared tutorial keycap surfaces and node filtering that remaps text rules,
  centered labels and hover references when a panel is collapsed.

- Shared workspace panels, full-target toolbar controls, aligned property fields,
  section rules and numeric/time-ruler presentation. Palette-derived neutral
  surfaces support dense video editors without private chrome. Additive `ui_font`
  native surfaces use bundled UI faces; legacy terminal typography stays intact,
  and cache identities distinguish the font choice.

- Shared `theme::picker::Picker`: Alt+T opener, search, navigation, cancellation,
  current-theme checks, native palette swatches and cell fallback over any theme
  registry. `Style::from_named` prepares selected chrome without app-side palette
  tables. REEL persists the selection separately from the recorded background.

- Default `native_surface::style::Style`: AMP's Classic Rack palette, original
  1x/2x panel artwork, title strips, centered compact buttons, local hover,
  selection rows, meters and quiet ledger/timeline treatments. `scene` and
  `mount` share physical presentation and pointer placement. AMP, REEL and
  the external starter consume it; primitive-only clients retain a fallback.
  Generic `style::Palette` keeps the compatible `media_controls::Palette` alias.
  Consumer checks can build/test a candidate in a disposable tree with `--cargo`.
- Native surface text can opt into measured horizontal centering. Editor buttons
  use centered labels and even horizontal padding, retaining their full hit area
  and existing vertical alignment. Legacy surface text stays left aligned.
- Frontend OSC 11 background detection reported as optional
  `Capabilities::terminal_background`; legacy capability reports remain valid.
  Live canvas masking respects physical placements of overlaid UI surfaces.
- `Application::close_matching` sends application-defined quit inputs and waits
  for orderly resource cleanup, allowing explicit restarts after local updates
  without killing retained recording or media workers on a timeout.
- Resizing hides live placements and discards obsolete hit targets until a scene
  for the new viewport arrives. Retained pixels are then placed again; stale
  scene geometry cannot trigger a fatal canvas bounds check during the wait.
- Live frame leases remain valid until acknowledgement rather than expiring
  while a frontend is paused. Frontends skip already-retired descriptors from
  older controllers and generation changes while retaining usable pixels.
- Applications can opt into resource-based controller reattachment. Launch
  directories are retained for relative argument matching, including legacy
  sessions. Controller startup failures reach the frontend with their underlying
  error instead of disappearing behind a generic handshake failure.
- Drag input coalesces both at terminal ingress and before a blocked session
  writer, preserving button/key/control ordering within the original 64-entry
  control bound. Terminal restoration drains parsed and partial kernel mouse
  reports before giving cooked input back to the shell.

- Graphics-only local live canvases with bounded latest-frame queues, private
  immutable mapped-frame leases, generation/sequence acknowledgements and
  independent Kitty layers. Raw pixels stay out of the JSON protocol and codecs.
- `ContentView` for shared aspect-fit display/input geometry; timestamped embedded
  key phases, pointer capture, paste and explicit input release. Ordinary `Key`
  and `Pointer` fields retain their existing shape. Relative pointer capture
  remains an explicitly unsupported capability.
- Local `application::Application` lifecycle, opaque domain arguments and
  frontend reattachment; cancellable `Worker` jobs with coalesced progress.
- Render-only timeline transforms/snapping, sliders, buttons and waveform peaks.
- Independent `examples/live-canvas` consumer and real Kitty live-layer proof.

The Cargo version is 0.9.0 for local candidate testing. No 0.9 tag is published
by this change; the starter and four application release pins remain v0.8.1.

## [0.8.1] - 2026-10-13

### Fixed

- ASCII adaptation preserves the columns reserved for combining text, flags and
  ZWJ emoji instead of expanding each codepoint into a replacement character.

## [0.8.0] - 2026-10-13

### Added

- Shared render-only transport controls, native movie track pickers and bounded
  cell grids, extracted from AMP without audio/player dependencies.
- Explicit ASCII/cell/native capability profiles, reduced-color adaptation,
  independent graphics/input/media evidence and inspectable fallback reasons.
- Deterministic presentation replay, bounded agent diagnostics and an independent
  public-API starter with local/SSH native presentation and headless inspection.
- Scoped terminal ownership that restores modes on early returns; restoration
  attempts to release raw keyboard mode even if terminal writes fail.
- Physical text sizing for fixed native artwork, retaining legacy scaling by default.

### Changed

- `terminal-graphics` no longer implies `media`. Enable `media` explicitly for
  video and `audio-output` for PCM frontends. Media descriptions remain codec-free.
- Anonymous PCM caches now enforce per-track/process disk and metadata budgets,
  releasing reservations on close and reporting exhaustion without host fallback.
- CI verifies graphics-only builds without native codec/audio development packages
  and compiles the starter outside the KIT workspace.

## [0.7.0] - 2026-10-13

### Added

- Backend-independent responsive panes with nested rows/columns, wrapping,
  minimum/preferred/maximum sizes, capped weighted growth, priority collapse
  and hiding, explicit fallback reasons and immutable solved hit geometry.
- Shared focus traversal, viewport restoration, exclusive modal scopes and
  origin-based divider capture with cell/pixel unit scaling.
- Renderer-free JSON layout inspection, interactive pane example, property
  tests and a release-mode solver benchmark. The legacy dock API remains available.

## [0.6.1] - 2026-10-13

### Fixed

- Unbridged SSH terminals use bounded video proxies and advertise audio output
  only when the frontend can reach the presentation machine's speakers.
- Remote preview work scales before HDR and subtitle processing, uses checked
  hardware decoding, and resets proxy timestamps across repeated seeks.
- Original-media seeks keep their generation stable during proxy-quality tuning;
  bounded video lookahead allows the shared demuxer to refill audio.
- The graphics benchmark changes rendered row colors on every frame, so its
  incremental payload and timing measurements exercise actual visual updates.

### Added

- Four-application consumer compatibility CI using isolated candidate builds.
- A public framework charter with explicit phased readiness and API boundaries.

## [0.6.0] - 2026-10-12

### Added

- Optional native surface text rules placed after the actual rendered glyph
  edge, including ellipsized text, local font selection and display density.
  Older frontends safely ignore the decoration.

## [0.5.0] - 2026-10-12

### Added

- Negotiated whole-track PCM disk caching, paused background downloads and
  received-buffer progress for SSH audio. Legacy frontends keep bounded credits.

### Fixed

- Audio refill and playback run independently of UI polling, with a larger device
  reserve to tolerate workspace changes and drawing stalls.
- Resize handling measures cells and pixels together, detects settled geometry
  after missed events and invalidates cached presentations before redrawing.

## [0.4.0] - 2026-10-12

### Added

- Negotiated `audio_pcm_v2` SSH audio alongside the existing audio relay.
  Source rate, speaker layout, valid precision and integer/float representation
  travel with bounded, epoch-scoped PCM blocks. Float64 processing provenance,
  credits, device progress and end-of-stream draining preserve audio and timing.
  Shared native output selects a preserving device format or requires explicit
  compatibility conversion, with float64 resampling and TPDF integer dither.
- Terminal bridge attachments can choose their initial cell or pixel
  presentation without starting another SSH connection.

### Fixed

- Native surface row hover can be painted by the frontend in physical pixels,
  without waiting for controller scene rebuilds or sending motion within the
  surface. Negotiated hover fills preserve selection and legacy clients.

- Graphical frontends coalesce queued hover motion before forwarding input,
  avoiding lag and session input queue overflow during fast pointer movement.
  Clicks, drags, wheel input, keyboard events and resizes retain their order.

- Terminal resize generations invalidate graphical image placements and cell
  diff buffers, including rapid shrink/grow sequences that finish at the same
  dimensions. The next frame replaces the complete presentation.

- Kitty graphical sessions use SGR pixel mouse coordinates when geometry is
  measured, avoiding character-cell steps during EQ and other native drags.
  Ordinary terminals and multiplexers retain cell input. The optional
  `pixel_mouse` capability preserves legacy reports, and shutdown/panic restore
  the terminal mode. `scripts/test-pixel-mouse.py` exercises actual SGR input
  through the frontend and relay using the isolated `pixel-mouse-probe` example.

- Native text now contributes glyph opacity on transparent canvases, keeping
  footer labels visible in Kitty without painting the terminal background.

### Added

- Experimental native media previews: bounded FFmpeg posters, H.264/AAC SSH
  proxy, local video scheduling and CPAL audio, generation-scoped seek/cancel,
  priority media transport and a shared native seek timeline.

- **A `webp` feature.** The `image` decoder for WebP, which is what news
  sites serve now, behind its own feature the way GIF and BMP are, so only
  an application that draws pictures out of web pages carries it.

- **How big a cell is, not just how tall** (`Graphics::cell_size`). The
  companion to `cell_aspect`: the measurement the ratio is taken from, in
  pixels, under the same condition -- `None` when nothing has measured one.
  `Resize::Fit` never upsizes, so an application that wants a small picture
  grown has to scale it itself, to the exact pixel size of the rectangle it
  will occupy, and the ratio alone cannot say what that is.

## [0.3.0] - 2026-09-15

### Added

- **A panel's frame, in one place** (`chrome::frame::Frame`, `frame()`,
  `body()`, `NoWords`, `NO_WORDS`, `Badge`, `Tone`). starcord and starfold
  each carried a byte-identical `panels::frame`, and staramp built nine
  frames by hand with four different treatments of the title, the corners
  and the background. The double border, the uppercased title with its
  `— detail`, an optional badge at the right end of the top border, a
  footer of key hints on the bottom border, and the header words are now
  drawn from one struct, which hands back the body a panel draws its own
  contents into. A title that does not fit drops its
  detail before it drops itself, and a panel with no header words reserves
  no header row rather than leaving a blank one. `chrome::rgb`,
  `chrome::empty` and `text::fit` came out with it, lifted from the same
  panels.

- **One scrollbar for every list** (`chrome::scrollbar`: `thumb`, `rows`,
  `virtual_list`, `track`, `track_at`, `render`, `fraction_at`, `GLYPH`,
  `THUMB_MAX_DIV`). A `█` thumb drawn on the panel's right border, in the
  accent, sized by how much of the list is showing but never longer than a
  quarter of the track and never shorter than a row -- the honest ratio
  reads as a second border at the sizes these panels actually run at, and a
  fixed one-row bead throws away the one thing a sized thumb has over a
  scroll percentage: a sense of how much more there is. `thumb` is the
  arithmetic; `rows` and `virtual_list` are the two ways a caller reaches
  it, for a flat list and for one anchored through `VirtualList`; `render`
  draws it and `fraction_at` turns a click or a drag back into a position.
  starcord's chat and staramp's playlist each drew their own version of
  this and every other list in the three applications drew nothing.

- **A scrollbar the mouse can drag** (`chrome::scrollbar`: `grab`, `drag`,
  `Grab`, `index_at`, `virtual_extent`, `Scrollbars`; `list::cursor_into_view`).
  Only starcord's chat dragged, and it did its own hit-testing against
  `fraction_at` and kept its own held-thumb state; staramp's playlist and
  every list in starfold had a bar to look at and nothing to grab. `grab`
  and `drag` are the arithmetic -- a press either takes hold of the row
  under the pointer or, off the thumb, jumps it so its middle lands there,
  and a drag afterwards is the exact inverse of the sizing in `thumb`, run
  through the same geometry so the mouse and the drawing never disagree.
  `Scrollbars` is the part that turns that into three event handlers: it
  keeps the bars drawn each frame and the one grab a button-down is holding,
  across frames and even across a frame that redraws without that bar, until
  `release` lets go. The one thing a caller cannot skip is feeding the
  `above` a drag returns back into the next frame's `record` or `draw` for
  that bar -- a list that instead re-derives its scroll from a cursor every
  frame needs `cursor_into_view` to move the cursor into the new viewport
  too, or the next frame snaps the thumb straight back to where the cursor
  still is. `index_at` and `virtual_extent` are what a variable-height list
  needs to turn a dragged `above` back into `VirtualList::scroll_to`.

- **The overlay a full-screen dialog draws through** (`chrome::overlay`:
  `rect`, `inner`, `Overlay`, `render`). Clear, then the same frame a
  docked panel draws, always focused, its title uppercased -- one shape
  for settings, help and confirmation rather than three that happen to
  agree. `SettingsView` gains a required `footer: &str` field and its
  cursor row is now drawn with `row_cursor_*` in place of
  `row_selected_*`. `HelpView` draws through the overlay too, which gives
  it the `═ ` lead, the uppercase title and `panel_bg` it did not have
  before, and moves "more below" and "the end" out of the title and onto
  the bottom-border footer; its rect is exported as `keymap::help_rect`
  and `HelpView::rect` for the mouse side to test against.

- **A yes/no dialog** (`chrome::confirm`: `Confirm`, `layout`, `render`,
  `answer`, `Answer`, `hit`). One dialog for every place an application
  asks before doing something it cannot undo: a wrapped body, and the
  question's own answer words written on the bottom border as
  `y {yes} · n {no}`, clickable there as well as bound to `y`/`n`/`esc`/
  `ctrl+c`, resolving to an `Answer` of `Yes`, `No`, `Waiting` or `Quit`.
  Enter is deliberately not bound to yes -- starfold asks this before a
  permanent delete, and the key a hand rests on is not the key that should
  answer it.

### Changed

- **Breaking:** `SettingsView` has a new required `footer: &str` field, and
  its cursor row is drawn with `row_cursor_*` rather than `row_selected_*`.
- **Breaking:** `HelpView`'s title no longer says how much more there is to
  scroll -- "more below" and "the end" moved to the bottom-border footer
  the overlay draws -- and the title itself is now uppercased with the
  overlay's `═ ` lead, matching every other panel.
- **Breaking:** The corner gradient is gone. Every panel frame is one border
  colour all the way round -- `border` or `border_focused` -- rather than
  four corners lifted to a different weight and fading back into the edges
  either side. `frame::render_corners` is removed; no consumer called it
  directly, since all three draw their frames through `chrome::frame`.

## [0.2.1] - 2026-09-13

### Fixed

- **The terminal no longer drops out of raw mode under tmux.** The picture
  probe is not asked inside a multiplexer under `auto`. tmux relays the
  query only with `allow-passthrough` on, and when nobody answers, the
  library's reader thread outlives the probe and later restores the cooked
  terminal mode it had saved -- after the application has entered raw mode,
  which left the screen frozen with keystrokes echoing. Half blocks inside
  tmux by default; `graphics = "kitty"` still asks through it on purpose.

## [0.2.0] - 2026-09-13

### Added

- **Re-anchoring a list that grew at the front** (`VirtualList::prepended`).
  A page of history loaded above the view moves every index along, and a view
  that does not move with them jumps back by a page at the moment somebody is
  reading. The anchor is an index, so the answer was always
  `scroll_to(anchor() + n)`; that is now written down as the supported way to
  do it, and `prepended` is the same call with the row *within* the top item
  kept, which matters on a message taller than the viewport.

- **Wrapping text that is already styled** (`wrap::wrap_runs`). The same
  wrapping as `wrap`, over a line that arrives as a list of runs and has to
  leave as one: which bytes of which run are on each row. STAR/CORD was
  writing the cluster loop a second time to produce `Vec<Span>`, and a second
  copy of it is a copy that disagrees with the first about a family emoji --
  which shows up as a message list whose heights and whose drawing are
  measuring different things. A run boundary is not a break opportunity, so a
  word with a bold half and a plain half wraps as a word, and the break space
  is covered by a piece but left out of the drawn ones: a styled space at the
  end of a row is a visible cell of the wrong colour.

- **Two more directories both applications had written out by hand**
  (`Paths::session_file`, `Paths::media_cache_dir`). `<base>/session.toml` for
  what was open when the application was last closed -- data rather than
  config, because nobody typed it, and 0700 rather than 0644, because it names
  everything the user reads -- and `<cache>/media` for the pictures that came
  off somebody else's server, in a directory of its own so that clearing them
  does not take the log with it. STAR/CORD kept a whole copy of `paths.rs` for
  these two; it can now be the thin wrapper the others are.

- **Which settings row is under the pointer** (`chrome::settings::hit`). The
  overlay could be scrolled and chosen from with the keyboard but not clicked,
  because the arithmetic that says where a row was drawn lived inside the
  widget's render loop. It is now a function beside `rect` and `list_rect`,
  which is where both applications keep geometry that drawing and the mouse
  have to agree on.

- **A binding on the slash key, written in the column that prints it**
  (`keymap::alternatives`). The column separates alternatives on `/` and `,`,
  which left the one key every client binds to search unwritable in it:
  STAR/CORD kept a one-entry `UNSPELLABLE` table beside its bindings and
  checked it before the keymap. A separator with nothing on one side of it is
  now the key rather than a separator, so `"ctrl+f / /"` is two spellings of
  search and the help overlay prints what is actually bound.

- **The two columns the help overlay lays out** (`keymap::KEYS_COLUMN`,
  `keymap::GESTURE_COLUMN`). STAR/CORD generates `docs/keys-and-mouse.md` from
  the same table the overlay draws, and a copy of the number in the generator
  is a document that drifts from the screen it documents.

- **Putting the cursor somewhere, and putting a string where it is**
  (`TextInput::set_cursor`, `TextInput::insert_str`). Accepting an
  autocomplete is replacing the typed query with what was chosen and leaving
  the caret after it, and there was no way to say the second half: STAR/CORD
  rebuilt the string, called `set_text`, which parks the caret at the end, and
  then walked it back over the tail one synthetic `Left` key at a time.
  `set_cursor` clamps to the end and rounds down to a character boundary, so
  arithmetic on a string the caller built itself cannot land inside one;
  `insert_str` is the insertion `paste` was already doing privately, minus the
  clipboard's carriage returns.

- **Focus reporting, turned on with everything else** (`term::init`). An
  application has things to stop doing when its window is not in front --
  acknowledging messages somebody else is reading, animating a picture nobody
  can see -- and STAR/CORD was writing the escape for it itself immediately
  after `init`, which left `restore` not knowing to undo it. A terminal that
  does not support it sends neither event, so an application that ignores both
  is where it was.

### Fixed

- **A key arrives spelled the way the table writes it** (`Keymap::resolve`).
  `KeySpec::parse` already normalises what is written -- `shift+tab` is
  `BackTab`, `shift+d` is `D` -- but the arriving event was matched as the
  terminal happened to send it, so a table was correct in one terminal and
  silently wrong in the next, and STAR/CORD had a `normalise` of its own in
  front of every lookup. `resolve` now does it, and resolves presses only: a
  terminal that reports releases sent every action twice.

- **Taking the terminal no longer asks it a question** (`term::init`). ratatui's
  `Terminal::clear` reads the cursor position back so it can put the cursor
  where it found it, which means writing `\e[6n` and blocking on an answer. A
  terminal with nobody behind it -- a tmux pane with no attached client, a bare
  pty, a CI harness -- never answers, and the application hung before its first
  frame with nothing on screen to say why: STAR/CORD would only start with its
  output piped through `cat`, which turns the query into a no-op. The screen is
  now cleared with an escape of this crate's own and the terminal built
  afterwards, over the blank screen its own blank back buffer already assumes.

## [0.1.0] - 2026-09-13

### Added

- **A layout tree for docked panels** (`dock`). One `layout` call per frame
  answers where every panel is, and both drawing and mouse handling read that
  answer; nothing else computes a rect. Splits, fixed and flexible sizes,
  minimums, seams that drag, hidden panels, focus order, and a config shape
  that round-trips through TOML. Placed rects always tile the area exactly;
  what does not fit is reported, not overlapped.

- **A text field** (`input`). One line or several, a cursor that steps by
  cluster so a family emoji is one backspace, the readline keys, bracketed
  paste, and a `render` that says where the terminal's own cursor goes. Any
  key it does not know is reported as such, so an application's `alt+` panel
  keys keep working while the field has focus.

- **Wrapping that reports where it cut** (`wrap`). Byte ranges per row,
  measured per cluster with `unicode-width`, so a message list can know how
  tall a message is before deciding what is on screen and which byte is
  under the pointer. With a bounded cache keyed by text and width.

- **A bottom-anchored virtual list** (`vlist`). Variable-height items,
  stick-to-end that lets go on the first upward scroll and returns when the
  end comes back into view, hit-testing that inverts the layout.

- **Animated GIF frames** (`anim`, feature `gif`). Decoded with caps on
  pixels and frames checked before anything is allocated, a 20 ms floor on
  frame delay, and the time until the next frame for a redraw loop to sleep
  on.

- **A theme file that dresses both applications** (`theme::schema`,
  `theme::resolve`). The format and the derivation chain: every role is
  optional and anything omitted is derived from what was given, so an
  eight-line theme is usable and a two-hundred-line one is exact without two
  code paths. The core resolves the tables every application has -- the
  palette, the chrome, the rows, the status line -- and keeps every other
  table verbatim in `ThemeFile::extra`, handed back by `ThemeFile::table` to
  whichever application asked for it. That is what lets one file carry
  STAR/AMP's `[vis]` and STAR/CORD's `[chat]` at once and neither see the
  other's as an error.

- **Finding a theme, once, for both of them** (`theme::Registry`). Built-in,
  or a file in the user's themes directory, or the desktop's own scheme, in
  that order, with a reason string for what it settled on and a fallback
  rather than a refusal when a config file has a typo in it. Generic over
  what a theme resolves *to*, via `theme::Resolve`, because the lookup is
  shared and the roles are not. The sixteen built-in themes come with it.

- **Following the desktop** (`theme::base16`, `theme::system`). A line scanner
  rather than a YAML dependency -- a scheme file is sixteen `baseXX: value`
  lines, and Stylix's `palette.json` is the same shape -- and the detection
  that turns one into a theme file. A file rather than a resolved theme,
  because each application resolves its own roles out of it.

- **Importing classic Winamp skins** (`theme::wsz`, feature `wsz`). A `.wsz`
  is a ZIP of bitmaps plus `VISCOLOR.TXT` and `PLEDIT.TXT`, which is where an
  imported skin's analyzer colours come from. Behind a feature because only
  one of the two applications imports skins, and it is the only thing here
  that wants a ZIP reader.

- **One set of HTTP defaults** (`net`, feature `net`). Blocking, because
  neither application has an async runtime and a frame never waits on a
  request. The agent names its caller -- MusicBrainz answers 503 to a client
  that does not, and a header that silently failed to apply looks exactly like
  the service being down -- reads statuses rather than having them raised,
  follows five redirects rather than ten, gives up after fifteen seconds, and
  refuses plaintext so that an intercepted 302 cannot put a request back on the
  wire in the clear. `builder` is the same without that last rule, for the one
  caller that points an agent at a socket of its own.

- **The key table, and the overlay that prints it** (`keymap`). `Binding<A>`
  and `MouseHelp` are the one place a key is described, so the dispatcher and
  the help screen cannot drift; `KeySpec::parse` reads the spellings such a
  table already writes for the reader (`ctrl+s`, `alt+1`, `space`, `?`, `F1`,
  `shift+left`), and `Keymap<A>` answers a key press from the table for an
  application whose dispatch is flat. A column may also describe a chord or a
  range, and those are dropped rather than refused: it is written for a person,
  and some of what a person reads is a summary. `HelpView` draws the two
  columns, group headings and all, and says in its title whether there is more
  below.

- **The parts of a panel that are not its contents** (`chrome`). The border
  decoration that makes four corners read as one frame, the row of action words
  at the top, and the settings overlay a panel opens to change itself. The
  header is generic over a `Word` the application owns, because which words a
  panel offers is the application's business and the width of them is all this
  needs to know. Words are dropped from the left as a panel narrows rather than
  the header vanishing whole: losing the way to close a panel because it got
  narrow is worse than losing the way to reorder it. One function places the
  words and both the renderer and the mouse read it, so a word that was never
  drawn cannot be clicked.

- **Pictures on a terminal that will have them** (`graphics`, feature `image`).
  Capability probing, the four modes (`auto`, `kitty`, `blocks`, `off`), the
  cell measurement a font zoom invalidates, and the half-block and `░`
  fallbacks for everything else. `Graphics::probe` must run before raw mode,
  since the terminal's reply arrives on stdin; `term::init` now records that it
  ran and probing afterwards asserts in a debug build and degrades to no
  pictures in a release one, rather than reading the user's keystrokes as the
  terminal's answer.

- **One cache for every encoded picture** (`graphics::ImageCache`). Keyed by
  what the picture *is* rather than by any name the application knows it by --
  keying a cover on its track served the second cover of an album as the first
  -- and by its placement in cells *and* in pixels, which are two different
  facts: four cells of seven pixels and two of fourteen are both twenty-eight,
  and a protocol placed over cells it was not built for leaves the rest showing
  whatever the terminal had there. Least-recently-used, because what is on the
  other side of it is the terminal's own memory, with `forget`, `forget_all`
  and a `forget_unused` for a view that knows what it just drew.

- **Shapes drawn as pixels rather than as glyphs** (`graphics::raster`). A
  polygon scan-converter that anti-aliases by supersampling the same shape test
  that decides the fill, so an edge cannot disagree with its interior. A
  terminal program cannot ship a font: a text icon is drawn by whatever typeface
  the terminal fell back to, and two machines set to different fonts draw two
  different rows of buttons from the same bytes.

- **Refusing a picture that lies about its size** (`graphics::decode_limited`).
  The `image` crate's defaults allow any dimensions and cap only the total
  allocation, at 512 MiB, so a few kilobytes claiming to be 10000x10000 turn
  into four hundred megabytes before anything notices. The header is checked
  before the pixels are read.

- **Colour and the perceptual maths under the theme engine** (`theme::color`).
  `Rgb`, hex parsing, WCAG contrast and luminance, Oklab conversion, mixing,
  ramps, and the two contrast repairs the derivation chain leans on. Blending
  in sRGB gives muddy midpoints; Oklab is perceptually uniform, which is what
  lets a theme omit a role and have the derived one look deliberate.

- **Editing one setting in a config file without disturbing the rest**
  (`config::edit`). A line editor rather than a TOML round-trip, because
  serialising the whole struct back throws away every comment, the section
  order, and any key the application does not know about. Property tests come
  with it: the file being edited is one a person typed.

- **Where an application keeps its files** (`paths::Paths`). One directory per
  application -- `~/.local/<app>`, overridable with `$<APP>_DIR` -- rather than
  three XDG roots, so a whole setup can be backed up or deleted by moving one
  folder. Const-constructible, and it names its own environment variables,
  because STAR/CORD honouring `STARAMP_DIR` would be a surprise.

- **File logging** (`logging::init`). To `<cache>/<app>.log`, filtered by
  `$<APP>_LOG` or by the `-v` flag, and covering this crate as well as the
  application: half of what an application does now happens in here, and a
  default filter naming only the application turns all of it off. Never
  stdout: it corrupts the alternate screen, and a TUI that scribbles on itself
  when something goes wrong is worse than one that says nothing.

- **Writes that cannot be half-done** (`fs::write_atomic`, `fs::write_private`).
  Temporary file in the same directory, then a rename. Everything either
  application saves while running is written over its own previous version, and
  a truncating write that is interrupted leaves a file that parses as far as it
  got. The private variant sets 0600 when the file is *created*, so a token is
  never briefly world-readable.

- **Terminal setup and teardown** (`term`). Raw mode, the alternate screen,
  mouse capture, bracketed paste, and the panic hook that undoes all of it
  before the panic is printed. Without the hook a crash leaves the user with no
  echo, no cursor and a scrambled screen, blind-typing `reset`.

- **Fitting text into columns** (`text::marquee`, `text::truncate`). Both
  measure display width rather than counting characters, because half the
  interesting titles are CJK or carry an emoji and `chars().take(n)` overflows
  the panel on one and cuts a character in half on the other.

- **Keeping a cursor on screen** (`list::clamp_scroll`). The arithmetic every
  fixed-height list in both applications was writing out for itself. A
  `VirtualList` for variable-height rows belongs beside it and is not here yet.

- **Pointer arithmetic and double clicks** (`mouse`). `hit` against a `Rect`,
  and a `ClickTracker` that pairs two clicks within 450 ms on the same cell.
  The same cell as well as the same moment: a second click a row away is a new
  selection, not an activation of the first. It clears on a pair, so a rapid
  run fires on every second click rather than on every click after the first.

- **A seven-segment font in three rows** (`digits`). Box-drawing characters
  rather than a bitmap, so it needs no font the terminal might not have.

- **The crate itself, and one copy of ratatui for both applications.**
  `ratatui`, `crossterm` and, under the `image` feature, `ratatui-image` and
  `image` are re-exported from the crate root. A widget implemented against a
  second copy of ratatui does not satisfy a signature expecting the first, and
  the compiler reports that as a mismatch between two versions carrying the
  same number. Taking all four from here makes that impossible rather than
  unlikely.
