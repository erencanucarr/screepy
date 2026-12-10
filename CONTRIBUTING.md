# Contributing to screepy

screepy is in beta, so feedback helps a lot.

- **Found a bug or have an idea?** [Open an issue](https://github.com/erencanucarr/screepy/issues/new/choose).
  Say what you did and attach the output of `screepy log --report`.
- **Want to help build it?** [Open a pull request](https://github.com/erencanucarr/screepy/pulls).
  Run the checks under [Development](#development) before you send it.

## Reporting a problem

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

After upgrading screepy, run `screepy quit` once so the next capture starts the new daemon; an
old one keeps running until then.

## Building from source

You need Rust 1.94 or newer and the GTK 4 development files.

| Distribution | Packages |
|---|---|
| Arch | `rust gtk4 gtk4-layer-shell wayland libxkbcommon pkgconf` |
| Fedora | `cargo gtk4-devel gtk4-layer-shell-devel wayland-devel libxkbcommon-devel` |
| Debian / Ubuntu | `cargo libgtk-4-dev libgtk4-layer-shell-dev libwayland-dev libxkbcommon-dev pkg-config` |
| Nix | `nix develop` gives you everything |
| FreeBSD | `rust gtk4 gtk4-layer-shell wayland libxkbcommon pkgconf` |

```sh
git clone https://github.com/erencanucarr/screepy
cd screepy
cargo build --release
install -Dm755 target/release/screepy ~/.local/bin/screepy
```

### Runtime tools

A source build does not pull these in. screepy captures and copies on its own; these tools
turn on the remaining features. If one is missing, the feature that needs it says so.

| Tool | Enables |
|---|---|
| `tesseract` + language data | text recognition |
| `zbar` (`zbarimg`) | QR codes |
| `wf-recorder`, `ffmpeg` | video and GIF recording (`wf-recorder` is not needed on COSMIC, KDE Plasma and other compositors without `wlr-screencopy`) |
| `wireplumber`, `pipewire` | desktop audio and microphone in recordings |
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
For Japanese, Chinese and Korean, run `screepy models --install`.

### KDE Plasma before 6.8

KWin older than 6.8 only lets programs take screenshots when their desktop file asks for it.
The packages install one; with a source build, copy `packaging/screepy.desktop` to
`~/.local/share/applications/`, set its `Exec=` lines to the full path of your `screepy`
binary, then run `kbuildsycoca6` or log in again.

The same file registers screepy's shortcuts on Plasma 6.1 or newer. Spectacle already uses
Print, Shift+Print and Meta+Print: on Plasma 6.7 or newer clear them on Spectacle, on 6.1 to
6.6 set them on screepy and choose "Reassign". `screepy setup` prints the steps.

### Man page and shell completions

```sh
screepy manpage ~/.local/share/man/man1
screepy completions bash > ~/.local/share/bash-completion/completions/screepy
screepy completions zsh  > ~/.local/share/zsh/site-functions/_screepy
screepy completions fish > ~/.config/fish/completions/screepy.fish
```

## Development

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

When you add a setting, add it to the table in `src/config/settings.rs` and to the
Configuration page in `site/index.html`. `screepy config` builds its template and its checks
from that table, and `cargo test` fails when a key is missing from it or its anchor is missing
from the site.
