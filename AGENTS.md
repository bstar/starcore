# Working notes

Context that is not derivable from the code or the history. It lives in the
repository rather than in any one machine's notes because this is developed on
both Linux and macOS and the repository is the only thing every session sees.

This is the only notes file of its kind here. Do not add a second one beside
it under another name; everything that reads such a file reads `AGENTS.md`.

## Commits

Commit each change on `main` once it builds and its tests pass, and push it.
One commit is one logical change: a feature, a fix, a refactor, a docs update,
a dependency bump. Work that spans several of these is several commits, staged
by path and made as each part is done, not at the end of a session. Do not leave
tested work uncommitted or unpushed between sessions, and never make empty or
filler commits. Work that does not build or pass its tests stays uncommitted.

## Public framework and four reference consumers

STAR/CORE is being prepared as a public framework for native terminal apps.
STAR/AMP, STAR/FOLD, STAR/CORD and STAR/WIRE are its reference consumers.
Keep cell and graphical presentations, SSH capability negotiation, bounded
media transport, visual fidelity and performance in shared engine code.
Application domain models and product rules remain in their own repositories.

Public readiness is a phased program. Alignment comes first, then responsive
panes and shared interaction, consumer migrations, examples and stability gates.
Do not describe APIs or platform behavior as mature without evidence.

Release through `CHANGELOG.md`, the Cargo version and an immutable `vX.Y.Z`
tag. Development main branches may pin an immutable candidate commit without
creating a release tag; their locks must retain the Git source. Each application
takes a release tag and regenerated git-sourced Cargo.lock in
a separate dependency commit. Never commit a path-patched lockfile. An API
change requires a minor version on 0.x; compatible fixes use a patch version.

Before changing a signature, read all four consumers. The consumer checkouts
on the Linux workstation are `../staramp`, `../starfold`, `../starcord` and
`../starwire`. Consumer CI tests disposable
copies against the candidate CORE checkout using `scripts/check-consumer.py`.

## Framework work program

The user authorized completing the framework plan autonomously. Preserve
uncommitted application work and keep release pins portable throughout.

- [x] Align four apps on a published baseline; restore FOLD graphics and cell dragging.
- [x] Four-consumer compatibility CI and a benchmark that changes rendered pixels.
- [x] Responsive panes, focus, visibility, wrapping and stable capture; migrate FOLD.
- [x] Migrate AMP, CORD and WIRE presentation geometry without moving domain models.
- [x] Shared media widgets and remove FOLD's AMP dependency for generic video controls.
- [x] Capability profiles for ASCII/cell/native presentation and explicit fallbacks.
- [x] Separate optional graphics/media dependencies and bound media cache resources.
- [x] Agent diagnostics/replay, external starter, feature/visual/performance gates,
      packaging and public preview documentation. Claim maturity only for proven paths.

## Working on it from an application

A released change reaches an application through its pinned tag, which is the
cost of pinning tags and is worth paying. To try one before it is, in any of
the four:

```toml
# ../staramp/.cargo/config.toml -- untracked, and in .gitignore
[patch."https://github.com/bstar/starcore"]
starcore = { path = "../starcore" }
```

`.cargo/` is ignored in all four applications rather than merely left
untracked: a committed one points their CI at a path that does not exist on
the runner, and the failure it produces names cargo rather than the file.
Delete it when the change is tagged and the application has moved to the new
tag. Never commit a `Cargo.lock` written while the patch was in place --
starfold's own `AGENTS.md` tells of the one time this happened, and says a
`Cargo.lock` changed with no dependency-version bump to explain it is the
tell to check for first; the same applies wherever the patch is used, so
watch for it in all four.

## Responsive layout adoption

`panes` is the new responsive API; `dock` remains compatible. FOLD is the first
pane consumer; the remaining app layouts are being migrated incrementally: one geometry must drive rendering, hit testing, capture,
wrapping and visibility. Preserve manual sizing and distinguish user hiding
from automatic collapse. Verify small windows and cell fallbacks alongside
native pixels before replacing an application's layout.

## Probe before raw mode

`Graphics::probe` owns a bounded, synchronous nonblocking `/dev/tty` query on
Unix before `term::init`. It restores the actual terminal attributes and never
leaves a reader thread alive. Do not restore the old crossterm drain: it could
consume user input and block on fragmented reports. The final device-status
response ends the query; following bytes remain available to the app.

The ordering remains enforced by `term::entered`: a debug build asserts and a
release build degrades to disabled graphics if probing happens after UI entry.
The default deadline is two seconds, overridden by
`STAR_GRAPHICS_PROBE_TIMEOUT_MS` (50–10,000 ms). Only queried or valid ioctl
geometry is measured; the image picker's fallback font size is an estimate.

## Themes are shared assets

The sixteen theme files here are read by all four applications. The core resolver
deserialises the tables it knows -- `meta`, `base16`, `app`, `chrome`, `panel`,
`row`, `status` -- and keeps everything else in `ThemeFile::extra`, so a file
may carry `[vis]` for STAR/AMP's analyzer and `[chat]` for STAR/CORD's message
list at the same time and neither one sees the other's table as an error.

That is a property to preserve. A resolver that rejects unknown tables, or a
schema that flattens the app tables into the core struct, makes every theme
file the property of one application.

Resolution is pinned at both ends: `testdata/golden/` here, and STAR/AMP's own
`testdata/theme-golden/`, record what each built-in resolves to role by role. A
derivation change that is deliberate is a diff of colours in those directories.
One that is not is a failing test.

## Chrome is shared

From 0.3, a panel or overlay is expected to be built out of what is here
rather than reimplemented against `ratatui::widgets::Block` directly: a
docked panel or a full-screen dialog goes through `chrome::frame` or
`chrome::overlay`, a list's scroll position through `chrome::scrollbar`, and
a yes/no question through `chrome::confirm`.
This is what `chrome::frame` existing at all bought back from starcord and
starfold's byte-identical `panels::frame` and staramp's nine hand-drawn
variants: a panel that builds its own `Block` instead is not a variation on
the look, it is a fork of it, and the next theming or border-colour change
will not reach it.

## `-A dead_code`, and why

CI runs `cargo clippy --all-targets --all-features -- -D warnings -A
dead_code`. `dead_code` is the one lint that is allowed, because a library
module lands here complete and tested one work package before the application
that will call it, and `--all-features` means the build always contains code
that only some of the four consumers ever reaches. Denying it would mean either
`#[allow]` scattered through the crate or writing the caller first. Every other
lint is an error.

## Building

Through the flake, always, on every machine:

```sh
nix develop -c cargo test --all-features
nix develop -c cargo test --no-default-features
```

Both ends of the feature matrix, because a feature only one application turns
on is exactly the one that rots. `nix flake check` builds the package, which
runs the tests with every feature on.

## Experimental native terminal pixels

On `experiment/terminal-graphics`, the optional renderer is a Rust thread using
cosmic-text/Swash and tiny-skia. Native RGBA frames pass directly to the Kitty
region presenter. No browser, JavaScript runtime or display server is used.
Bundled Liberation fonts and their OFL notice live in `assets/fonts`; installed
fonts supply Unicode fallback. Keep the native rendering, protocol and font
assets in CORE so applications share one implementation. The ordinary feature
matrix remains unaffected.

Native embedded surfaces use `native_surface::{Surface, Primitive, PixelRect}`.
The contract is available without the renderer feature so a helper can own its
UI without linking a rasterizer. Pixel coordinates are local, bounded and clipped
to the containing surface; opaque hit actions remain the helper's responsibility.
`native_surfaces` is an additive negotiated frontend capability. Terminal input
defaults to cell precision. The Kitty frontend can enable SGR 1016 only with
measured pixel geometry, outside multiplexers. `pixel_mouse` reports that enabled
mode separately from the legacy cell-precision enum; graphics support alone must
not claim pixel pointer precision. Restore 1016 on normal exit and panic.

Pixel root layout uses `terminal_graphics::placement`: bounded logical regions
mapped to pixel destinations, with shared column/split gaps and optional panel
insets. Pointer projection and raster row edges must stay identical. Preserve
terminal-derived font sizes when placing regions; do not resize text bitmaps.
Native surfaces carry physical text sizes, so resizing their host changes their
layout boxes without scaling the glyphs. `pixel_layout` is separately negotiated.


## Native video preview experiment

Movie presentation sends physical image-placement bounds to the decoder worker
through one packed atomic. Resize the decoded frame before float HDR conversion,
rebuild only the filter graph when bounds change, and preserve source-resolution
decoding and the playback generation. Use the shared Mobius conversion for
posters, playback and proxies; test reference HDR luminance, not only nonblack
output. Pending seek effects must open only the final requested generation.

`media` owns native FFmpeg poster/proxy/decoding and CPAL output. Terminal
`media` messages negotiate video and trusted local file access separately; a
remote frontend must never open a host-supplied local path. Generations scope
chunks, credits and status. Session output prioritizes control and scenes over
media. Keep cancellation out of UI locks and audio callbacks free of allocation.

FFmpeg 9 filter sink setters can silently fail to constrain channel layouts.
The AAC proxy uses an explicit `aformat` filter and checks format/rate/channels
before encoding; passing a mono plane to a stereo AAC encoder caused a confirmed
segfault during development. Keep that guard and the mono-source integration test.

Muxer writes are often small TS packets, not 32 KiB buffers. Aggregate them
before charging the byte credit window; otherwise eight small packets can fill
the bounded decoder channel while unused byte credits keep the sender running.
`StreamIo` flushes the final partial chunk when its output context is released.

## SSH audio relay

Standalone AMP uses the additive `audio_pcm_v2` capability and `Pcm*` messages.
`pcm` validates bounded source-format blocks without a device; `pcm_output`
owns native format selection and optional float64 conversion. `audio_v2` owns
the frontend worker, eight credits, epoch cancellation, callback progress and
end-of-stream drain. Negotiated `audio_cache_v1` returns credits after PCM is
written to an anonymous whole-track disk cache; legacy PCM returns them after
conversion enters the playback ring. Cached pause preserves the file. Standalone
connection workers receive, refill and play PCM independently of UI presentation.
Received frame reports drive the buffer bar; audible completion drives the queue.
Block format and processing provenance may differ from
the original source spec without reopening the output. Preserve the legacy
fixed-format relay for FOLD/embed clients. Never silently convert a strict PCM
route or fall back to server audio on a device error.

`terminal_graphics::audio` plays negotiated `audio_relay` PCM on the frontend.
Its separate opaque session and epoch never carry host paths. Blocks are
bounded 48 kHz stereo i16, converted by FFmpeg to the local device format on a
worker. CPAL's callback only drains a ring. Eight block credits bound transport;
credits return after conversion enters the bounded playback ring. New epochs,
route close and disconnect cancel and join the worker. A failed local device
reports an error to the host; it must not silently switch to host playback.

## Public preview acceptance

The 0.8 feature split is intentional: graphics-only consumers must not link
FFmpeg/CPAL. Run all/minimal/graphics-only/graphics+audio suites and the external
starter check. Native physical text is opt-in; preserve legacy/default text
scaling and editor grid behavior. Cache exhaustion is an explicit frontend error,
never permission to switch to host audio. Ordinary apps must apply cell profile
adaptation; the session cell frontend does so automatically.

The independent starter lives under examples/starter and must compile outside
this workspace using only public APIs. Before a tag, use check-starter.py
--candidate; afterwards test its published git pin. Physical Mac, Sixel/iTerm2
and sustained real-device listening remain acceptance gates for a maturity claim.

## REEL integration candidate (0.9)

Local live canvases are graphics-only. Keep frame coalescing, immutable leases,
acknowledgements, generations and byte/stream bounds in CORE; GStreamer/GES and
Smithay belong to REEL. Source pixels never enter scene JSON. `ContentView`
must drive both placement and embedded pointer coordinates. Relative pointer
capture remains false until it is implemented and physically verified.

Run `scripts/check-live-canvas.py` through the flake, alongside the starter and
feature matrix. The independent example exercises two producer workers using
public APIs. `scripts/test-live-canvas.py` checks real private Kitty pixels and
controller reattachment; use `--display-server wayland` on this workstation.
The four consumers expose `scripts/check-core.sh`; candidate checks modify only
disposable manifests/locks. Development main pins an immutable 0.9 candidate
revision so fresh checkouts build without a sibling repository. This is not a
release; release source pins still move only after tagging.

## Application UI renovation (0.13 candidate)

The user selected AMP-derived chrome and a CORE-owned UI tree/lifecycle, with
consistent actions in cells and graphics. Cell headings remain compact border
headings; graphical headings use physical title strips. Windows 3.11 describes
simplicity and consistency, not a visual recreation. SCREEN replaces REEL and
is the fifth migration target at `../starscreen`.

`ui` owns the new component tree, command registry, layout snapshots, focus,
editing, pointer capture and bounded custom content. `ui::application::Host`
adapts it to the persistent local/SSH session. Legacy controllers remain
compatible and periodic unless they opt into `scene_dirty`. Do not describe a
consumer as migrated merely because it compiles against the candidate.

- [x] Reconcile main with FOLD/SCREEN's 0.12 media and presentation fixes.
- [x] Implement the initial retained UI contract and independent public gallery.
- [ ] Complete the control catalog, visual fixtures and real terminal input gates.
- [ ] Migrate AMP, FOLD, CORD, WIRE and SCREEN to framework-owned presentation.
- [ ] Verify five-consumer behavior, performance, SSH, media and display recovery.
- [ ] Publish the accepted minor release and move application pins separately.

Preserve FOLD's existing terminal-lab and `src/ui/layout.rs` working edits.
The initial candidate deliberately does not tag a release or claim completed
consumer migrations. See `docs/application-ui.md` for the public API contract.

2026-10-28: shared list paging/activation, scroll/hit synchronization, modifier
shortcuts, outside slider release and modal/pane focus borders have regression
coverage. The independent gallery passed real private Kitty input/display
checks on Linux Wayland and Xvfb (optimized debug and release), including image
loss recovery. The Linux native-graphics workflow now runs that gallery gate
and uploads its screenshots/report. This does not complete the control catalog
or any of the five reference application migrations above.

2026-10-31: retained UI lists/tables/trees now own scrollbar drawing and drag
capture in both presentations. `Placement::list_layout` is the shared content,
track and visible-row contract. Rows and headings must stay outside the track;
scrolling does not rewrite selection or snap back on repaint. Preserve outside
release and cancellation on resize, modal/target changes and wheel input.
This closes the shared list control gap; custom article/editor scrollbars and
the five application migrations remain separate work.
The private Kitty/Xvfb gallery passed real cell thumb dragging, native scrollbar
pixels, modal/presentation preservation and display recovery (17–19 ms theme
delivery in this run). Minimal and all-feature suites, strict Clippy and all
five disposable consumer checks passed. Cell modal backing is cleared before
painting to prevent background text/borders and selection styles leaking in.

## Crossterm coordinate parser

2026-10-31: `frontend_actions::Requests` queues explicit HTTP/HTTPS actions for
the attaching desktop. Negotiate `open_urls_v1`; legacy peers must never receive
the new message variant. The session reports unsupported actions back to the
controller. Browser spawning belongs only in the local frontend, is bounded and
asynchronous, and uses one validated URL argument with detached terminal fds.
Applications reset the request tracker on detach and never replay its effects.
Video playback remains in the existing media protocols, not this URL service.

Crossterm 0.29.0 panics on zero SGR mouse/cursor coordinates in debug builds.
CORE and both independent examples patch crates.io to upstream commit
`d4e9929f9a1c4adf91505d54f8527c817ae504cd`, matching AMP/CORD. Cargo only
honors the root manifest's patch; applications must keep their own until a
released Crossterm contains the fix. FOLD's vendored parser already guards
these coordinates and retains its OSC drop extension. Do not silently remove
these root patches when updating CORE pins. The gallery proof injects zero
coordinates before exercising shortcuts and theme changes.

Hosted consumer CI currently covers AMP, FOLD, CORD and WIRE. The SCREEN repository is not accessible to the workflow token; keep its fifth-consumer migration gate pending and run it locally until that source is available. Do not count a skipped/inaccessible checkout as a passed migration.

## Delayed terminal probe acceptance

2026-10-30: a real Kitty import window revealed OSC 72 `t=q` replies being
replayed as ordinary keys by stock crossterm, immediately quitting AMP. Plain
`run_with_preference` and socket preferences must not query/emit OSC 72. FOLD's
vendored parser and mapping callback explicitly use `run_with_osc72_preference`
and `run_terminal_socket_with_osc72_preference`. Never fix this by dropping real
startup keys or suppressing the application's Quit command. AMP's PTY responder
now models Kitty's actual reply, which reproduces the failure before the fix.

2026-10-28 hosted Linux artifacts showed a cold software-rendered Kitty answering
after the former 250 ms timeout. The private pixel fixtures still warm the
terminal before launching the app, verifying UI behavior after terminal readiness.
The runtime now uses a synchronous, bounded Unix query with no detached reader.
`tests/graphics_probe.rs` runs isolated PTYs for delayed, fragmented, missing,
incomplete and late replies, exact raw/custom-mode restoration, descriptor flags,
subsequent/trailing keys, protocol choice and measured geometry. Linux also
checks that no reader thread survives. Keep those tests on Linux and macOS;
physical Mac/Sixel/iTerm2 acceptance remains separate.

The 0.13 compatibility checks also exposed dropped keyboard input during a
resize between displayed generations. The frontend now holds bounded keys and
paste until the new geometry is shown, retaining order and clearing on focus
loss/disconnect. The interactive frontend-loss gate closes its private Kitty
window; Ctrl+Q belongs to the app while connected. Its fresh controller
connection must still report selection and marks before clean shutdown.

2026-10-30: multiline navigation installs its current cell wrap width before
painting and resets to logical native lines on presentation changes. Password
cells retain scrolling/carets without plaintext. The public gallery's Alt+S text
dialog passed private Kitty/Xvfb edits, submission, masked cell rendering and
state preservation. Keep the fixture independent of inherited TMUX/SSH flags
and global GPU preferences. This is part of the control catalog gate, not a
completed consumer migration or physical Mac acceptance.

2026-10-30: table columns now share bounded geometry across headings/data and
cells/native text. `Frame` keeps window coordinates for input; modal scene
surfaces must translate column rectangles along with the control body. Testing
only `render_surface` misses that separate modal mounting path. The independent
gallery exercises full scenes and real Kitty checks aligned track durations.
Native right alignment is an additive shaped-text hint; old peers keep readable
left alignment. This remains control catalog work, not a WIRE migration.

2026-10-31: WIRE's first hosted shell exposed missing focus requests, custom
wheel delivery and inline cancellation. `Application::focus_request` is a
controlled target: handle user `Focused` events, including toolbar/dialog
buttons, rather than re-requesting an old pane after every input. Its layout
callback observes CORE's resolved frame; it must not introduce another solver.
The real WIRE fixture also exposed F9 being trapped by a modal editor. Keep
presentation switching available in modals while background domain shortcuts
remain blocked. Full app migrations and the remaining catalog/media gates
are still pending.

The hosted macOS PTY gate reached KEY_OK but sometimes waited forever for child
exit. The harness must keep draining output until exit; a 256 KiB post-marker
stress case reproduces the old backpressure stall without changing probe/key
assertions or their deadlines. The large Linux feature/starter CI job uses
debug-free, non-incremental check artifacts to stay within runner disk; retain
all feature, starter and media gates.

The hosted FFmpeg 6 movie gate exposed decoder frames with square/unknown SAR
for an anamorphic container. Processing now applies valid stream SAR before
frame SAR (FFmpeg's av_guess_sample_aspect_ratio policy), installs that metadata
without copying source pixels, and fits proxy output by display dimensions.
Both 6.1.6 and 9.0.1 passed movie and forced-frame-metadata regressions locally.

## STAR/FLEET rendering standard

STAR/FLUX is the visual reference for the fleet, including STAR/VAULT. Keep
font selection, shaping, rasterization, physical text sizing and remote display
ownership in STAR/CORE. Shared UI text uses the attaching terminal's font family;
12 px body text and explicit heading sizes follow FLUX chrome. Do not introduce
per-app font substitutions or rasterizers. `with_ui_text` follows this policy;
fixed artwork may explicitly opt into `with_bundled_ui_text`. Cell mode remains
native terminal text. A remote server update does not replace a running local
frontend; verify that frontend separately before claiming cross-machine parity.
