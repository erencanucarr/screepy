# screepy architecture

screepy is a single Rust binary. `screepy daemon` runs a resident GTK 4 application
that owns every on-screen surface (gtk4-layer-shell). Every other subcommand is a thin
client that sends one JSON line to the daemon's Unix socket; capture commands, `pin` and
`restore-clipboard` start the daemon first when it is not running, the others fail with
exit status 1.

The behaviour, shortcuts and look follow the QML reference implementation (ecu-shot);
`DESIGN.md` there is the design spec and its tokens live in `src/theme.rs`.

## Build and run

```sh
nix develop -c cargo build          # debug build (dependencies optimised)
nix develop -c cargo clippy --all-targets
nix develop -c cargo test
nix build                           # wrapped package with grim, wl-clipboard, tesseract (eng+tur), zbar, wf-recorder, ffmpeg, wpctl, pw-dump on PATH
```

Live testing on Hyprland (start GUI processes through the compositor so they get the
session environment, stop them by PID):

```sh
hyprctl dispatch 'hl.dsp.exec_cmd("/path/to/target/debug/screepy daemon")'
target/debug/screepy open                 # overlay on the focused monitor
cargo run --example vpointer -- 3840 1080 drag 400 300 900 600   # virtual pointer: move | click | drag, layout size first
wtype -k Return                           # keys go to the overlay (exclusive keyboard)
target/debug/screepy quit
```

## Module map

| Path | Role |
| --- | --- |
| `src/main.rs` | Entry: parse args with `cli`, run the daemon or send one command |
| `src/cli.rs` | clap definition (help texts, config reference), mapping to `ipc::parse_args`, man pages, completions |
| `src/lib.rs` | Module list |
| `src/app.rs` | `App` (daemon state), command dispatch, open/screen flows |
| `src/ipc/` | `Command` enum (wire format), `parse_args`, socket server (accept back-off) and client, `scratch` (removes runtime scratch files at daemon start and stop unless another daemon shares the runtime dir) |
| `src/shot.rs` | Shared vocabulary: `Kind`, `Mode`, `DELAYS`, `ShotResult`, `ResultKind`, `Area` |
| `src/geom.rs` | `Point`, `Rect` (logical), `PixelRect` (device), `crop`, selection handles |
| `src/capture/` | `grab_output`: native Wayland capture, KWin D-Bus capture, grim fallback, Hyprland pointer parking, pixel conversion |
| `src/compositor/` | `Compositor` trait + `Hyprland`, `Sway`, `Kwin`, `Generic` |
| `src/kwin/` | KDE Plasma: `shot.rs` (`org.kde.KWin.ScreenShot2` screen and window capture over a pipe, polling `Stream` for recording), `windows.rs` (window list in stacking order through a one-shot KWin script that answers over D-Bus), `portal.rs` (Screenshot portal fallback when KWin older than 6.8 refuses an unauthorized binary) |
| `src/config.rs` | TOML config, every field defaulted, clamped values, file watcher (hot reload) |
| `src/theme.rs` | Ecu Slate tokens (light/dark), overrides, CSS provider, portal colour scheme |
| `src/i18n.rs` | `Strings` tables, English and Turkish, picked from `LC_ALL`/`LC_MESSAGES`/`LANG` |
| `src/icons.rs` | Embedded SVG icons (`assets/icons`), rendered with resvg, cached textures |
| `src/files.rs` | Pictures/Videos folders, timestamps, PNG, JPEG and WebP encoding (lossy WebP through the vendored libwebp of `libwebp-sys`), `file://` URIs |
| `src/clipboard.rs` | wl-clipboard-rs copy helpers (served by a detached `screepy serve-clipboard` helper so the clipboard outlives the daemon), `copy_path` by extension, `snapshot`/`restore`/`discard` (previous clipboard kept in `$XDG_RUNTIME_DIR/screepy-clip/`) |
| `src/desk.rs` | Desktop integration: open, show in folder (FileManager1, `xdg-open` fallback), portal FileChooser save dialog |
| `src/notify.rs` | `notify-send` wrapper; `failure` logs the error and shows it with a pointer to `screepy log` |
| `src/log.rs` | `log_error!`, `log_warn!`, `log_info!`: print to stderr as before and append to `$XDG_STATE_HOME/screepy/screepy.log` (0600 in a 0700 directory, rotated to `screepy.log.1` at 1 MB); `screepy log` (tail, `--follow`, `--path`) |
| `src/report.rs` | `screepy log --report`: collects version, install method, compositor, Wayland globals, D-Bus services, helper tools, daemon and service state and the log tail, renders one fenced block and redacts the home directory and user name |
| `src/window.rs` | `screepy window`: list toplevels, pick one by app id/title/identifier, capture it in the calling process |
| `src/deliver.rs` | Save + copy + show result for photos (plain, copy-only, delayed, full screen) |
| `src/qr.rs` | QR scan with `zbarimg`, scratch images in `$XDG_RUNTIME_DIR` |
| `src/ui/paint.rs` | `PaintArea`: a widget that draws with a `GtkSnapshot` closure |
| `src/ui/draw.rs` | Snapshot helpers: rects, borders, shadows, panel, scrim, selection frame, pill, text |
| `src/ui/widgets.rs` | `Icon`, `ToolButton`, `Toolbar`, `ToolGroup`, `attach_tip`, `pill_label` |
| `src/ui/anim.rs` | `Anim` (timed easing), `Timer` (restartable one-shot), easing curves |
| `src/ui/kit.rs` | Full-screen click-through layer windows, input regions, RGBA textures, CSS for pins/card/menu |
| `src/ui/keys.rs` | `latin`: maps a key pressed in a non-Latin layout to the Latin key of another layout group, or of its position, so shortcuts work in every layout |
| `src/ui/overlay/` | Capture overlay: `Overlay`, `OverlayLayer` trait, capture bar, frame/scrim/loupe drawing |
| `src/editor/` | Annotation editor hook (feature A) |
| `src/ocr/` | Text recognition hook (feature B) |
| `src/result_card/` | `ResultCard`: thumbnail card bottom-right, actions, auto-hide, swipe gestures, drag-out (`thumb.rs`: crop and size) |
| `src/pins/` | `Pins`: one click-through layer per output (`layer.rs`), context menu (`menu.rs`), placement maths (`place.rs`), PNG/GIF decoding and image probing (`load.rs`), `settle` drops fading pins before a capture |
| `src/scroll/` | `Scroller` (feature D) |
| `src/record/` | `Recorder` (feature D), `child.rs` ties wf-recorder, ffmpeg and tesseract to the daemon (PR_SET_PDEATHSIG). Without wlr-screencopy, and on rotated or flipped outputs that offer ext-image-copy-capture, `record_native` pipes RGBA frames from `capture::Stream` (ext-image-copy-capture) into ffmpeg; GIFs then go through a lossless qtrle `.mov` |
| `examples/vpointer.rs` | Dev tool: drives a virtual pointer for live tests (move, click, rclick, mclick, dclick, scroll, drag) |

## Data flow

```
screepy open ──socket──▶ ipc::server ──MainContext::invoke──▶ App::dispatch(Command::Open{kind})
   App::open
     ├─ ui::monitors() → OutputInfo per monitor (logical geometry), focused one is home
     ├─ gio::spawn_blocking: capture::grab_outputs(outputs)  (park pointer on Hyprland once,
     │                       ext-image-copy-capture → wlr-screencopy → grim)
     │                       + compositor.windows(output) for each, in desktop coordinates
     └─ Overlay::open(app, kind, shots, home, windows)
          ├─ one layer-shell surface per monitor, exclusive keyboard on the home one
          ├─ PaintArea canvas: frozen frame, layer snapshot, scrim, guides, frame, W × H pill, loupe
          └─ CaptureBar (kinds | modes | delay, audio) + key hints
   Overlay::fire (Enter, mouse release, IPC capture)
     ├─ photo, no delay    → Phase::Adjust (handles) → editor::begin(&overlay)
     │                         Enter / capture → Overlay::confirm → deliver::photo
     ├─ photo, delay       → close, deliver::delayed_photo (re-capture after the delay)
     ├─ text               → ocr::open(&overlay, rect)
     ├─ qr                 → qr::scan
     ├─ video, gif         → app.recorder.start(&app, RecordRequest)
     └─ scroll             → app.scroller.start(&app, ScrollRequest)
   deliver::photo → files::write_png (Pictures/<folder>/<stamp>.png) → clipboard → app.card.show(ShotResult)
```

Everything GTK runs on the main thread. Blocking work (capture, PNG encoding, external
tools) runs in `gio::spawn_blocking` and is awaited from `glib::spawn_future_local`.
`App` is reachable from the main thread through `app::current()`; features receive
`&Rc<App>` explicitly.

## Coordinate systems

- **Logical pixels**: GTK widget coordinates. The overlay has one surface per monitor and
  overlay coordinates are logical and relative to the top-left of the bounding box of all
  monitors (with one monitor, its top-left). Each canvas paints the whole scene translated
  by its monitor offset, and pointer events are shifted back, so a drag can cross monitors.
  Stage widgets live on the home surface: `Overlay::stage_rect()` is its rect in overlay
  coordinates, subtract its origin when setting margins. The home follows the selection. `Rect`,
  `Point`, `Area::rect`, `OutputInfo` and compositor window rects are logical.
  `OutputInfo.x/y` is the monitor's position in the global logical layout (what
  `grim -g`, `wf-recorder -g` and `hyprctl` use).
- **Device pixels**: the captured `Frame` (`RgbaImage`, opaque RGBA) is the output's
  real resolution after undoing the output transform. `PixelRect` is device pixels.
- **Scale**: `Overlay::k()` = frame width / logical width (1, 1.25, 2, …). With several
  monitors, `Overlay::frame()` is a composite of every monitor at the highest scale among
  the monitors the selection touches (`capture::compose`), so a selection on one monitor
  keeps its native resolution and a spanning one is upscaled to the sharpest. Recording and
  scrolling capture stay on one monitor (the one holding most of the selection). Convert with
  `geom::crop(&rect, view_w, view_h, frame_w, frame_h)` or `Overlay::crop_of(&rect)`;
  never assume integer scale. Global logical geometry for CLI tools is
  `output.x + rect.x` etc. (`RecordRequest`/`ScrollRequest` carry both `area` and `crop`).
- Export and flatten at device resolution: crop from `Frame`, draw annotations scaled
  by `k`.

## Extension points

All of these compile today with minimal behaviour; feature work replaces the bodies,
keeping the signatures (add methods freely).

### Overlay layer (`src/ui/overlay/layer.rs`)

```rust
pub trait OverlayLayer {
    fn key(&self, overlay: &Overlay, key: gdk::Key, mods: gdk::ModifierType) -> bool;  // first chance at keys
    fn snapshot(&self, overlay: &Overlay, snapshot: &gtk4::Snapshot);  // above the frame, below the scrim
    fn wants_pointer(&self, overlay: &Overlay, at: Point) -> bool;      // true: canvas pointer goes to the layer
    fn pointer(&self, overlay: &Overlay, event: PointerEvent);          // Press{at,button,clicks}/Motion/Release
    fn chrome(&self) -> Chrome;                                          // handles, guides, loupe, size pill
    fn confirm(&self, overlay: &Overlay) -> bool;                        // `screepy capture`
    fn selection_changed(&self, overlay: &Overlay);                      // after a handle drag
    fn detach(&self, overlay: &Overlay);                                 // remove your widgets
}
```

A feature installs itself with `overlay.set_layer(Some(Rc::new(...)))`, adds its own
widgets (toolbars, text entries) to `overlay.stage()` (a `gtk4::Overlay` above the
canvas) and removes them in `detach`. When `wants_pointer` is false the overlay keeps
handling the selection (new drag, move, resize by handles). Useful `Overlay` methods:
`app`, `frame`, `texture`, `output`, `k`, `view_size`, `selection`, `set_selection`,
`crop`, `crop_of`, `area`, `what`, `mouse`, `pixel_hex`, `queue_draw`, `set_layer`,
`deliver_photo(img, copy_only)`, `close`, `cancel`, `downgrade` (weak handle for
closures). Esc and Enter reach the layer first; Esc falls back to cancel.

### Editor (feature A): `src/editor/`

`editor::begin(&Overlay)` is called when a photo selection is confirmed without delay
(the overlay is in `Phase::Adjust` with handles). Install an `OverlayLayer` with the
annotation toolbar; finish with `overlay.deliver_photo(flattened, copy_only)`, pin with
`app.pins.add(...)`, OCR with `ocr::open(overlay, rect)` (the OCR layer should return to
editing on Esc when opened from the editor).

Implemented: `editor/mark.rs` (pure mark model, hit testing, snapping, selection edges,
undo history), `editor/render.rs` (GSK drawing of marks, pixelate cache, redact fill, flatten at device
resolution through the window's renderer), `editor/bar.rs` (edit toolbar, full / compact /
stacked layout, colour popover, placement below / above / inside the selection) and
`editor/mod.rs` (the `Editor` overlay layer). The editor takes every canvas pointer event
and resizes or moves the selection itself (7 px edge band, like the reference). If another
layer replaces it and later puts it back with `set_layer`, it re-attaches its widgets on the
next paint, so an OCR layer can restore editing by re-installing the previous layer.

### OCR (feature B): `src/ocr/`, `src/qr.rs`

`ocr::open(&Overlay, Rect)` installs the selectable text layer (`ocr::Reader`) over the
given area. If a layer is already installed (the editor), it is kept aside with
`Overlay::replace_layer` (no detach), its stage widgets are hidden and its snapshot is
still drawn underneath; Esc or the close button puts it back. Without a parent layer Esc
cancels the overlay. Copy / Copy all closes the overlay and shows a `ResultKind::Text`
card. Pipeline: `ocr::engine` picks a backend from `[ocr] engine` and `languages`
(`engine::choose`). Tesseract: crop, greyscale, invert dark crops, upscale ×3/×2,
`tesseract … tsv` with the `[ocr]` psm/oem/dpi/tessdata/options. PP-OCRv5 (jpn, chi_*, kor
when `ocr::models::find` locates the files): the daemon spawns `screepy ocr-worker`, which
loads the ONNX models with rten, detects text boxes, reads each line with CTC decoding and
prints tesseract-style TSV (one word per CJK glyph, space-split words otherwise), then
exits, so no model stays in the daemon. Both run under a killable `Job`. With
`engine = "auto"` and a list that mixes CJK and other codes, `ocr::mixed` (pure) decides the
rest: if any PP-OCRv5 line has no CJK character (`is_cjk`: Han, kana, Hangul, Bopomofo),
tesseract reads the same crop with only the non-CJK codes and `mixed::merge` keeps the
PP-OCRv5 lines that contain CJK plus the tesseract words outside them; a failed second pass
only logs a warning. `ocr::model` does
the pure TSV parsing, line grouping in reading order, column split on gaps > 2.5× median
word height, hit testing and selection text (no spaces around CJK glyphs). `qr::scan` is
complete.

### Result card, pins, clipboard (feature C): `src/result_card/`, `src/pins/`, `src/clipboard.rs`

- `ResultCard::show(&self, app: &Rc<App>, result: ShotResult)` and `hide()`;
  `ShotResult` carries kind, thumbnail/file paths, title (`what`), `dims`, text `body`,
  `empty` and the source `Area` (for the fly-out animation). Today it sends a notification.
- `Pins::add(&self, app, path, origin: Option<Area>) -> Result<()>`, `close_all`, `count`.
  `screepy pin <file>` and `screepy unpin-all` already reach these.
- `clipboard::snapshot(ours_mime, ours)` is called right before each copy;
  `clipboard::restore()` backs `screepy restore-clipboard` and the card's delete action.

### Scrolling capture and recording (feature D): `src/scroll/`, `src/record/`

- `Scroller::{busy, start(app, ScrollRequest), finish, cancel}`; `screepy stop` finishes
  and `screepy cancel` cancels. Port `stitch/ecu-stitch.c` into `src/scroll/` as pure
  Rust with unit tests. `capture::grab_output` or a region crop of it gives frames.
- `Recorder::{busy, start(app, RecordRequest), stop}`; `screepy open|record|gif` while
  busy stops it (as in the reference). Use `files::videos`, wf-recorder and ffmpeg with
  the reference arguments; deliver with `ShotResult { kind: Video | Gif, .. }`.
- Implemented in `src/scroll/stitch.rs` (pure stitcher: `Stitch::push`, `preview`,
  `into_image`), `src/scroll/place.rs` (control placement: beside, other monitor or
  narrowed region), `src/scroll/surface.rs` (layer windows, shadow padding with an
  input region limited to the bars, click-through outline), `src/scroll/mod.rs`
  (capture loop on a worker thread with `capture::grab_unparked`, control surface) and
  `src/record/mod.rs` (countdown, wf-recorder child stopped with SIGINT, GIF palette
  pass, thumbnail, indicator with elapsed time and stop button). Worker threads post
  events back with `MainContext::invoke`, tagged with an epoch so stale events are
  dropped.

### Config, theme, i18n, packaging (feature E)

`src/config.rs`, `src/theme.rs`, `src/i18n.rs`, `nix/`, `flake.nix`, packaging and CI.
The daemon watches `config.toml` and calls `App::reload_config` (also `screepy reload`);
an invalid file keeps the previous settings. `[theme]` takes colour tokens, metrics,
`family`, `mono`, `inks`, `strokes`; `[theme.light]`/`[theme.dark]` take colours. New
subcommands: add the word to `ipc::parse_args`; unknown clap subcommands fall through to it,
add a `Cmd` variant in `src/cli.rs` for help and completions. Packaging: `nix/package.nix`
(`ocrLanguages`, `withOcr`, `withOcrModels`, `withQr`, `withRecording`, `withGrim`,
`withWlClipboard`),
`nix/hm-module.nix` (`programs.screepy`), `packaging/aur/PKGBUILD`, `.github/workflows/ci.yml`.

## File ownership for parallel work

| Agent | Owns | May touch lightly |
| --- | --- | --- |
| A annotation | `src/editor/**` | `src/ui/widgets.rs` (new widgets: swatch, size dots), `src/ui/draw.rs` |
| B OCR | `src/ocr/**`, `src/qr.rs` | |
| C pins, card, clipboard | `src/pins/**`, `src/result_card/**`, `src/clipboard.rs` | `src/deliver.rs` |
| D scroll, record | `src/scroll/**`, `src/record/**` | `src/capture/**` (region capture helpers) |
| E config, theme, i18n, packaging | `src/config.rs`, `src/theme.rs`, `src/i18n.rs`, `nix/**`, `flake.nix`, CI, PKGBUILD | `Cargo.toml` |

Shared files (`src/app.rs`, `src/ui/overlay/**`, `src/shot.rs`, `src/geom.rs`,
`src/ipc/**`, `Cargo.toml`) should only get small additive changes; add new strings to
both tables in `src/i18n.rs` in one block per feature to keep merges trivial.

## Conventions

- English code, UI and docs; Turkish only in `src/i18n.rs`.
- No comment lines except short `// ---- section` dividers.
- No `unwrap()` on runtime paths; unit tests for pure logic.
- Report errors with `log_error!` / `log_warn!` (or `notify::failure`), not `eprintln!`, so they
  reach the log file. Never log clipboard, OCR or QR contents.
- Colours only from theme tokens (`theme.c("accent")`, CSS `@accent`); annotation
  colours from `theme.inks`.
