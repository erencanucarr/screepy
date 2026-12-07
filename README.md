<div align="center">

<img src="assets/logo/screepy.svg" width="104" alt="screepy logo">

# screepy

**Screenshots, recordings, OCR and QR for Wayland, in one small daemon.**

**[Guide](https://erencanucarr.github.io/screepy/)** · [Features](#features) · [Install](#install) · [Bind your keys](#bind-your-keys) · [Usage](#usage) · [Configuration](#configuration) · [Building](#building-from-source) · [Contributing](#contributing)

<img src="docs/screenshots/demo.gif" alt="Selecting an area, annotating it and saving it with screepy">

</div>

> [!NOTE]
> screepy is in **beta**. Expect rough edges, and please
> [report anything that breaks](https://github.com/erencanucarr/screepy/issues).

Press a key, drag a box, and the PNG is on your clipboard. From the same overlay you can
annotate the shot, pin it above your windows, pull the text out of it, or record that area
as a video or GIF. screepy is written in Rust with GTK 4 and gtk4-layer-shell, and runs on
Hyprland, Sway and other wlr-layer-shell compositors.

## Features

- **Capture** an area, a window or the whole screen from a frozen frame, with a loupe, pixel
  coordinates and an optional 3 s or 10 s delay.
- **Annotate** with pen, highlighter, line, arrow, rectangle, ellipse, numbered steps, text
  and blur. Includes 8 colours, an eyedropper, undo/redo and movable marks.
- **Pin** any shot or image above your windows, then zoom, fade, drag or copy it.
- **Recognise text (OCR)** with tesseract, or PP-OCRv5 for Japanese, Chinese and Korean, then select words by dragging or copy everything
  in reading order.
- **Read QR codes** anywhere on screen. UTF-8 text survives.
- **Scrolling capture** stitches a long page into one tall image while you scroll.
- **Record** MP4 (H.264) or GIF, with optional desktop audio.
- **Result card** after every capture: open, copy, pin or delete the file, and undo the
  clipboard change.
- **Light and dark themes** follow your desktop and can be themed in full. The interface is
  in English and Turkish.

<div align="center">
<img src="docs/screenshots/ocr.gif" width="720" alt="Selecting recognised Turkish text on screen, copying it and pasting it into a terminal">
<p><sub>Text recognition: select words on screen, copy them, paste anywhere</sub></p>
</div>

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/editor-dark.png" alt="Annotation editor"><p align="center"><sub>Annotation editor</sub></p></td>
    <td width="50%"><img src="docs/screenshots/card-dark.png" alt="Result card"><p align="center"><sub>Result card</sub></p></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/overlay-dark.png" alt="Capture overlay"><p align="center"><sub>Capture overlay</sub></p></td>
    <td width="50%"><img src="docs/screenshots/ocr-dark.png" alt="Selectable OCR text"><p align="center"><sub>Selectable text (OCR)</sub></p></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/pins-dark.png" alt="Pinned images"><p align="center"><sub>Pins</sub></p></td>
    <td width="50%"><img src="docs/screenshots/editor-light.png" alt="Editor in light appearance"><p align="center"><sub>Light appearance</sub></p></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/scroll-dark.png" alt="Scrolling capture"><p align="center"><sub>Scrolling capture</sub></p></td>
    <td width="50%"><img src="docs/screenshots/record-dark.png" alt="Screen recording"><p align="center"><sub>Recording</sub></p></td>
  </tr>
</table>

### Compositor support

| | Hyprland | Sway | KDE Plasma 6 | Other layer-shell compositors |
|---|:---:|:---:|:---:|:---:|
| Area and screen capture | ✓ | ✓ | ✓ | ✓ |
| Window mode | ✓ | ✓ | ✓ | — |
| Pointer kept out of frames (software cursors) | ✓ | — | ✓ | — |

Frames come from `ext-image-copy-capture-v1`. If that is missing screepy uses
`wlr-screencopy`, and `grim` as a last resort.

Recordings use `wf-recorder` where `wlr-screencopy` exists. On compositors that only offer
`ext-image-copy-capture-v1`, such as COSMIC, screepy captures the frames itself and encodes
them with `ffmpeg`.

**KDE Plasma (KWin).** KWin offers none of these protocols, so screepy asks KWin itself:
frames come from the `org.kde.KWin.ScreenShot2` D-Bus interface, the window list from a
short KWin script, and recordings are frames taken that way and encoded with `ffmpeg`
(`wf-recorder` is not needed). KWin 6.8 and newer serve any program outside a sandbox.
Older KWin only serves programs whose desktop file asks for the interface, so the packages
install `screepy.desktop` with `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2`.
With a tarball or a source build on KWin older than 6.8, copy `packaging/screepy.desktop` to
`~/.local/share/applications/`, set its `Exec=` line to the full path of your `screepy`
binary, then run `kbuildsycoca6` or log in again. With Nix, install the package into your
profile or system so its `share/applications` is on `XDG_DATA_DIRS`. Without it screepy falls back to the
Screenshot portal (`xdg-desktop-portal-kde`), which asks for permission once and cannot
capture single windows or record. Recording polls KWin for every frame, so it costs more
CPU than on other compositors.

## Install

### Nix

Add the flake and enable the Home Manager module:

```nix
# flake.nix
inputs.screepy.url = "github:erencanucarr/screepy";

# home.nix
imports = [ inputs.screepy.homeManagerModules.default ];
programs.screepy.enable = true;
```

The module installs screepy with every runtime tool it uses, writes the config file and
runs the daemon as a systemd user service.

<details>
<summary><b>Home Manager options</b></summary>

```nix
programs.screepy = {
  enable = true;
  systemd.enable = true;            # run `screepy daemon` with graphical-session.target
  settings = {                      # written to ~/.config/screepy/config.toml
    appearance = "auto";            # "auto" | "light" | "dark"
    folders.pictures = "Screenshots";
    folders.videos = "Screen Recordings";
    video = { fps = 60; quality = 20; };
    gif = { fps = 15; maxWidth = 960; };
    scroll = { interval = 150; maxHeight = 30000; };
    ocr = { enable = true; languages = [ "eng" "tur" ]; };  # only these models are installed
    qr.enable = true;
    theme = {
      accent = "#5FB3C8";
      light.accent = "#2B8AA3";
    };
  };
};
```

If you don't use Home Manager, the package is `inputs.screepy.packages.${system}.default`.
It accepts `ocrLanguages`, `withOcr`, `withOcrModels`, `withQr`, `withRecording`, `withGrim`
and `withWlClipboard` overrides. When `ocrLanguages` lists `jpn`, `chi_sim`, `chi_tra` or `kor`,
the PP-OCRv5 models for those scripts are added to the package.

</details>

### Arch Linux

An AUR package is coming. Until then, build it with the bundled PKGBUILD:

```sh
git clone https://github.com/erencanucarr/screepy
cd screepy/packaging/aur && makepkg -si
```

### Debian and Ubuntu

Download the `.deb` for your architecture from the
[latest release](https://github.com/erencanucarr/screepy/releases) and install it with apt,
which pulls in GTK 4, gtk4-layer-shell and the tools for OCR, QR codes and recording:

```sh
sudo apt install ./screepy_*_amd64.deb
```

It needs Debian 13 (trixie) or newer, or Ubuntu 25.04 or newer.

### Fedora

Download the `.rpm` for your architecture from the
[latest release](https://github.com/erencanucarr/screepy/releases) and install it with dnf:

```sh
sudo dnf install ./screepy-*.x86_64.rpm
```

It needs Fedora 42 or newer. Fedora's `ffmpeg-free` cannot encode H.264, so recording needs
`ffmpeg` from [RPM Fusion](https://rpmfusion.org/Howto/Multimedia).

### Prebuilt binaries

Every [release](https://github.com/erencanucarr/screepy/releases) has a `.tar.gz` for x86_64
and aarch64 Linux. It contains the binary, the man page, shell completions and the desktop
file [KDE Plasma](#compositor-support) needs before KWin 6.8. The binaries
are built on Debian 13, so they need glibc 2.41 or newer (Arch, Fedora 42+, Debian 13,
Ubuntu 25.04+), plus GTK 4.14+ and gtk4-layer-shell from your distribution. Install the
[runtime tools](#building-from-source) for the features you want.

```sh
tar -xzf screepy-v*-x86_64-linux.tar.gz
install -Dm755 screepy-v*-x86_64-linux/screepy ~/.local/bin/screepy
```

To build it yourself, see [Building from source](#building-from-source).

However you installed it, next [bind your keys](#bind-your-keys).

## Bind your keys

screepy binds no keys itself. Run `screepy setup` to print the bindings for your
compositor, or `screepy setup --all` to print them for every supported one. The daemon
starts by itself on the first capture.

Each selection mode can have its own key: `screepy open` selects an area, `screepy screen`
captures the focused screen right away, and `screepy open --mode window` opens the
overlay in window mode, where you click the window to capture. Window mode needs Hyprland or
Sway.

<details open>
<summary><b>Hyprland</b></summary>

```ini
bind = , Print, exec, screepy open
bind = SHIFT, Print, exec, screepy screen
bind = SUPER, Print, exec, screepy open --mode window
bind = CTRL, Print, exec, screepy record
bind = CTRL SHIFT, Print, exec, screepy gif
bind = ALT, Print, exec, screepy scroll
bind = SUPER SHIFT, T, exec, screepy text
bind = SUPER SHIFT, Q, exec, screepy qr

layerrule = noanim, ^screepy
```

</details>

<details>
<summary><b>Hyprland (Lua config)</b></summary>

```lua
local function shot(cmd) return hl.dsp.exec_cmd("screepy " .. cmd) end

hl.bind("Print", shot("open"))
hl.bind("SHIFT + Print", shot("screen"))
hl.bind("SUPER + Print", shot("open --mode window"))
hl.bind("CTRL + Print", shot("record"))
hl.bind("CTRL + SHIFT + Print", shot("gif"))
hl.bind("ALT + Print", shot("scroll"))
hl.bind("SUPER + SHIFT + T", shot("text"))
hl.bind("SUPER + SHIFT + Q", shot("qr"))

hl.layer_rule({ name = "screepy", match = { namespace = "^screepy" }, no_anim = true })
```

</details>

<details>
<summary><b>Sway</b></summary>

```ini
bindsym Print exec screepy open
bindsym Shift+Print exec screepy screen
bindsym Mod4+Print exec screepy open --mode window
bindsym Ctrl+Print exec screepy record
bindsym Ctrl+Shift+Print exec screepy gif
bindsym Alt+Print exec screepy scroll
bindsym Mod4+Shift+t exec screepy text
bindsym Mod4+Shift+q exec screepy qr
```

</details>

<details>
<summary><b>niri</b></summary>

Merge the lines into your existing binds block and remove niri's default Print, Ctrl+Print and Alt+Print screenshot binds.

```kdl
binds {
    Print { spawn "screepy" "open"; }
    Shift+Print { spawn "screepy" "screen"; }
    Ctrl+Print { spawn "screepy" "record"; }
    Ctrl+Shift+Print { spawn "screepy" "gif"; }
    Alt+Print { spawn "screepy" "scroll"; }
    Super+Shift+T { spawn "screepy" "text"; }
    Super+Shift+Q { spawn "screepy" "qr"; }
}
```

</details>

<details>
<summary><b>river</b></summary>

riverctl is river 0.3 and river-classic; on river 0.4 and later bind the commands in your window manager.

```sh
riverctl map normal None Print spawn "screepy open"
riverctl map normal Shift Print spawn "screepy screen"
riverctl map normal Control Print spawn "screepy record"
riverctl map normal Control+Shift Print spawn "screepy gif"
riverctl map normal Alt Print spawn "screepy scroll"
riverctl map normal Super+Shift T spawn "screepy text"
riverctl map normal Super+Shift Q spawn "screepy qr"
```

</details>

<details>
<summary><b>COSMIC</b></summary>

```
1. Open COSMIC Settings > Input devices > Keyboard > Keyboard shortcuts > Custom shortcuts.
2. For each row below choose "Add shortcut", enter a name and the command, then type the keys.
3. Print is already used by "Take a screenshot"; choose "Replace" when asked.

   Print              screepy open
   Shift+Print        screepy screen
   Ctrl+Print         screepy record
   Ctrl+Shift+Print   screepy gif
   Alt+Print          screepy scroll
   Super+Shift+T      screepy text
   Super+Shift+Q      screepy qr
```

</details>

<details>
<summary><b>KDE Plasma</b></summary>

```
1. Open System Settings > Keyboard > Shortcuts and choose "Add New" > "Command or Script".
2. Enter the command, give it a name, then select the new entry and set its shortcut.
3. Print and its combinations belong to Spectacle; choose "Reassign" when asked.

   Print              screepy open
   Shift+Print        screepy screen
   Meta+Print         screepy open --mode window
   Ctrl+Print         screepy record
   Ctrl+Shift+Print   screepy gif
   Alt+Print          screepy scroll
   Meta+Shift+T       screepy text
   Meta+Shift+Q       screepy qr
```

</details>

### Start with your session (optional)

Nothing else is needed: the daemon starts on the first capture and stays running. If you'd
rather have it start with your graphical session, so even the first capture opens instantly,
run it as a systemd user service:

```sh
screepy service enable    # start with the session from now on
screepy service status    # where the unit is and whether it runs
screepy service disable   # back to starting on the first capture
```

The `.deb`, `.rpm` and Arch packages install the unit; with a tarball or a source build
`screepy service enable` writes one for you. The service needs a session that activates
`graphical-session.target` and passes `WAYLAND_DISPLAY` to systemd, as uwsm and most
compositors' systemd integration do; `screepy service enable` tells you if something is
missing. With Nix, the Home Manager module runs the service for you
(`programs.screepy.systemd.enable`).

## Usage

With your keys bound (see [above](#bind-your-keys)), these are the commands and shortcuts.

<details>
<summary><b>All commands</b></summary>

| Command | What it does |
|---|---|
| `screepy open` | Open the overlay for a screenshot |
| `screepy open --mode window` | Open it in window mode (also `region`, `screen`; works with `record`, `gif`, `text`, `qr`, `scroll`) |
| `screepy screen` | Save and copy the focused screen right away |
| `screepy screen --all` | Save and copy every display in one image |
| `screepy window --app-id <id>` | Capture one window's own contents, even when it is covered (also `--title`, `--id`, `--list`, `-o <file>`, `--copy`) |
| `screepy scroll` | Scrolling (long) screenshot |
| `screepy record` · `gif` | Start a recording, or stop the running one |
| `screepy text` | Recognise text in an area |
| `screepy qr` | Read a QR code in an area |
| `screepy stop` · `cancel` | Finish or cancel a recording or scrolling capture |
| `screepy capture` | Confirm the selection, like <kbd>Enter</kbd> |
| `screepy mode region\|window\|screen` | Switch the open overlay's selection mode |
| `screepy pin <file>` | Pin any image to the screen |
| `screepy unpin-all` | Close every pin |
| `screepy service enable\|disable\|status` | Optionally run the daemon as a systemd user service |
| `screepy restore-clipboard` | Put back what was on the clipboard before the last capture |
| `screepy reload` | Reload the config (it also reloads by itself on change) |
| `screepy daemon` · `quit` · `ping` | Run, stop or check the daemon |
| `screepy setup` | Print key bindings for your compositor |
| `screepy log [-n N] [--follow] [--path]` | Show the last lines of screepy's log |
| `screepy log --report` | Print a block to paste into a bug report |
| `screepy models [--install]` | Show or download the OCR models for Japanese, Chinese and Korean |
| `screepy completions <shell>` | Print a bash, zsh, fish, elvish or PowerShell completion |

Exit status: `0` success, `1` failure or no daemon running, `2` invalid arguments.

</details>

<details>
<summary><b>Keyboard shortcuts</b></summary>

**Overlay**

| Key | |
|---|---|
| drag | select an area |
| <kbd>Space</kbd> | window mode |
| <kbd>Tab</kbd> · <kbd>Shift</kbd><kbd>Tab</kbd> | area → window → screen |
| <kbd>Ctrl</kbd><kbd>A</kbd> | select every display |
| <kbd>R</kbd> | photo · video · GIF · text · QR |
| <kbd>T</kbd> | delay 0 · 3 · 10 s |
| <kbd>A</kbd> | audio on or off |
| <kbd>Enter</kbd> · <kbd>Esc</kbd> | capture · cancel |

**Editor**

| Key | |
|---|---|
| <kbd>P</kbd> <kbd>H</kbd> <kbd>L</kbd> <kbd>A</kbd> | pen, highlighter, line, arrow |
| <kbd>R</kbd> <kbd>E</kbd> <kbd>N</kbd> <kbd>T</kbd> <kbd>B</kbd> | rectangle, ellipse, numbered step, text, blur |
| <kbd>V</kbd> · <kbd>Del</kbd> | select and move · delete a mark |
| <kbd>1</kbd>–<kbd>8</kbd> · <kbd>I</kbd> | colour · eyedropper |
| <kbd>[</kbd> · <kbd>]</kbd> | thinner · thicker |
| <kbd>Ctrl</kbd><kbd>Z</kbd> · <kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>Z</kbd> | undo · redo |
| <kbd>O</kbd> | read text in the selection |
| <kbd>Ctrl</kbd><kbd>P</kbd> | pin |
| <kbd>Ctrl</kbd><kbd>C</kbd> | copy without saving |
| <kbd>Enter</kbd> · <kbd>Ctrl</kbd><kbd>S</kbd> | save and copy |

**Pins**: drag to move, scroll or <kbd>+</kbd> <kbd>-</kbd> to zoom (<kbd>0</kbd> resets),
<kbd>[</kbd> <kbd>]</kbd> for opacity, <kbd>T</kbd> to let clicks pass through, <kbd>Ctrl</kbd><kbd>C</kbd> to copy,
<kbd>Ctrl</kbd><kbd>S</kbd> to save as, <kbd>O</kbd> to open, <kbd>Esc</kbd> to close, right-click for a menu.

</details>

### Capture a window from a script

`screepy window` captures one window's own contents without the overlay, without focusing or
raising it, and without whatever covers it on screen. It is made for scripts and AI agents
that need to look at an app under test while you keep working in another window. It runs on
its own, with no daemon.

```sh
screepy window --list                         # identifier, app id and title, tab-separated
screepy window --app-id foot -o shot.png      # app id, exact, ignoring case
screepy window --title "settings" -o - | …    # title substring, PNG on standard output
screepy window --id <identifier> --copy       # save in the screenshots folder, print the path, copy
```

The filters combine and must match exactly one window; otherwise the command exits with
status `1` and lists what matched. The cursor is not painted. The compositor has to offer
`ext_foreign_toplevel_list_v1`, `ext_foreign_toplevel_image_capture_source_manager_v1` and
`ext_image_copy_capture_manager_v1`, which Hyprland and Sway 1.12 do. On KDE Plasma the
list and the image come from KWin instead; identifiers are KWin's window ids.

## Configuration

screepy works without a config file. To change something, create
`~/.config/screepy/config.toml`. Every key is optional, and the daemon applies changes as
soon as you save the file.

```toml
appearance = "dark"

[ocr]
languages = ["eng", "tur"]
```

<details>
<summary><b>Full config reference</b></summary>

```toml
appearance = "auto"          # auto | light | dark; auto follows the desktop

[folders]
pictures = "Screenshots"     # inside your XDG pictures directory
videos = "Screen Recordings" # inside your XDG videos directory

[video]
fps = 60                     # 1–240
quality = 20                 # x264 CRF 0–51, lower is better

[gif]
fps = 15                     # 1–50
maxWidth = 960               # pixels

[ocr]
enable = true
languages = ["eng"]          # tesseract language codes, models must be installed
engine = "auto"              # auto | tesseract | paddle; auto uses PP-OCRv5 for jpn, chi_*, kor
# models = "~/ocr-models"    # folder with the PP-OCRv5 files, if not in a default place
psm = 3                      # page segmentation 1–13: 6 one block, 7 one line, 5 vertical text
oem = 1                      # engine 0–3; 0 and 2 need legacy models
dpi = 300                    # 70–2400
invert = "auto"              # auto | always | never; auto inverts dark crops
upscale = true               # enlarge small crops before recognition
# tessdata = "~/tessdata"    # your own models, for example tessdata_best

[ocr.options]                # tesseract -c variables
# preserve_interword_spaces = "1"

[qr]
enable = true

[scroll]
interval = 150               # ms between frames, 30–2000
maxHeight = 30000            # stop growing at this height
```

Out-of-range numbers are clamped. `man screepy` has the same reference.

</details>

<details>
<summary><b>Theming</b></summary>

`[theme]` applies to both appearances. `[theme.light]` and `[theme.dark]` override one of
them. Colours are `"#RRGGBB"` or `"#AARRGGBB"`.

```toml
[theme]
accent = "#5FB3C8"
radius = 4
family = "Inter"
mono = "JetBrains Mono"
inks = ["#E06C75", "#E0B45C", "#6CC490", "#5FB3C8", "#C678DD", "#F5F7FA", "#111111", "#8794A6"]
strokes = [2, 4, 8]

[theme.light]
accent = "#2B8AA3"
```

**Colour tokens:** `ground` `raised` `rule` `edge` `text` `bright` `dim` `accent` `warm`
`hot` `ok` `bar` `barEdge` `sep` `hover` `press` `active` `activeText` `tipBg` `tipText`
`tipKey` `tipEdge` `frame` `handle` `handleEdge` `scrim` `scrimIdle` `guide` `textSel`
`shadow` `pill` `pillText` `swatchEdge` `swatchRing` `thumbEdge`

**Metrics:** `size` `sizeSm` `pad` `radiusSm` `radius` `radiusLg` `barRadius` `barPad` `btn`
`btnRadius` `icon` `gap` `groupGap` `swatch` `handleSize` `shadowBlur` `shadowY` `disabled`
`tipDelay` `animFast` `anim`

</details>

## Building from source

You need Rust 1.94 or newer and the GTK 4 development files.

<details open>
<summary><b>Build dependencies</b></summary>

| Distribution | Packages |
|---|---|
| Arch | `rust gtk4 gtk4-layer-shell wayland libxkbcommon pkgconf` |
| Fedora | `cargo gtk4-devel gtk4-layer-shell-devel wayland-devel libxkbcommon-devel` |
| Debian / Ubuntu | `cargo libgtk-4-dev libgtk4-layer-shell-dev libwayland-dev libxkbcommon-dev pkg-config` |
| Nix | `nix develop` gives you everything |
| FreeBSD | `rust gtk4 gtk4-layer-shell wayland libxkbcommon pkgconf` |

</details>

```sh
git clone https://github.com/erencanucarr/screepy
cd screepy
cargo build --release
install -Dm755 target/release/screepy ~/.local/bin/screepy
```

Then install the runtime tools below for OCR, QR codes and recording.

<details open>
<summary><b>Runtime tools</b></summary>

A source build does not pull these in. screepy captures and copies on its own; these tools
turn on the remaining features. If one is missing, the feature that needs it says so.

| Tool | Enables |
|---|---|
| `tesseract` + language data | text recognition |
| `zbar` (`zbarimg`) | QR codes |
| `wf-recorder`, `ffmpeg` | video and GIF recording (`wf-recorder` is not needed on COSMIC, KDE Plasma and other compositors without `wlr-screencopy`) |
| `wireplumber`, `pipewire` | desktop audio in recordings |
| `grim` | capture on compositors without the screencopy protocols |
| `libnotify`, `xdg-utils` | notifications, opening files |

```sh
# Arch
sudo pacman -S tesseract tesseract-data-eng zbar wf-recorder ffmpeg wireplumber libnotify xdg-utils grim

# Fedora
sudo dnf install tesseract tesseract-langpack-eng zbar wf-recorder ffmpeg-free wireplumber libnotify xdg-utils grim

# Debian / Ubuntu
sudo apt install tesseract-ocr tesseract-ocr-eng zbar-tools wf-recorder ffmpeg wireplumber libnotify-bin xdg-utils grim

# FreeBSD
doas pkg install tesseract tesseract-data zbar wf-recorder ffmpeg wireplumber libnotify xdg-utils grim
```

Recording encodes with `libx264`, which Fedora's `ffmpeg-free` leaves out. If video and GIF
recording fail there, install `ffmpeg` from [RPM Fusion](https://rpmfusion.org/Howto/Multimedia).

For more OCR languages add their data packages, for example `tesseract-data-tur`,
`tesseract-langpack-tur` or `tesseract-ocr-tur`, and list them under `[ocr] languages`.

For Japanese, Chinese and Korean, run `screepy models --install`. It downloads the PP-OCRv5
models (about 35 MB, checked against pinned SHA-256 sums) into `~/.local/share/screepy/models`.
With `jpn`, `chi_sim`, `chi_tra` or `kor` in `[ocr] languages`, text recognition then runs
them in a short-lived worker process: it recognises these scripts far better than tesseract and
the daemon keeps no model in memory. Without the models screepy falls back to tesseract.

</details>

<details>
<summary><b>Man page and shell completions</b></summary>

```sh
screepy manpage ~/.local/share/man/man1
screepy completions bash > ~/.local/share/bash-completion/completions/screepy
screepy completions zsh  > ~/.local/share/zsh/site-functions/_screepy
screepy completions fish > ~/.config/fish/completions/screepy.fish
```

</details>

<details>
<summary><b>Development</b></summary>

```sh
nix develop          # or install the build dependencies above
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -- daemon
```

[ARCHITECTURE.md](ARCHITECTURE.md) explains the modules and how a capture moves through
them. `screepy daemon` is a GTK 4 application that owns every on-screen surface. Every other
command is a thin client that talks to it over a Unix socket in `$XDG_RUNTIME_DIR`.

</details>

## Contributing

screepy is still in beta, so feedback helps a lot.

- **Found a bug or have an idea?** [Open an issue](https://github.com/erencanucarr/screepy/issues/new/choose).
  Say what you did and attach the output of `screepy log --report`.
- **Want to help build it?** [Open a pull request](https://github.com/erencanucarr/screepy/pulls).
  Before you send it, run the checks under [Development](#building-from-source).

### Reporting a problem

screepy keeps a log of its errors and warnings in `~/.local/state/screepy/screepy.log`
(`$XDG_STATE_HOME/screepy/`), so they are not lost when a key binding starts the daemon. The
file is readable only by you, holds error messages and paths but never clipboard, recognised
text or QR contents, and moves to `screepy.log.1` at about 1 MB.

```sh
screepy log              # the last 100 lines; -n 20 for fewer, --follow to keep watching
screepy log --report     # version, compositor, capture protocols, tools and the last log lines
```

When something fails, reproduce it, run `screepy log --report` and paste the block it prints
into your issue. It replaces your home directory with `~` and removes your user name; read
it before you post it.

## License

[MIT](LICENSE)
