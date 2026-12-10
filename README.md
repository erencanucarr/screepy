> **📖 Everything in detail lives in the guide: [erencanucarr.github.io/screepy](https://erencanucarr.github.io/screepy/).**
> This page is the short version.

<div align="center">

<img src="assets/logo/screepy.svg" width="104" alt="screepy logo">

# screepy

**Screenshots, recordings, OCR and QR for Wayland, in one small daemon.**

**[Guide](https://erencanucarr.github.io/screepy/)** · [Install](#install) · [Get started](#get-started) · [Report a problem](#report-a-problem) · [Contributing](CONTRIBUTING.md)

<img src="docs/screenshots/demo.gif" alt="Selecting an area, annotating it and saving it with screepy">

</div>

> [!NOTE]
> screepy is in **beta**. Expect rough edges, and please
> [report anything that breaks](#report-a-problem).

Press a key, drag a box, and the PNG is on your clipboard. From the same overlay you can
annotate it, pin it above your windows, pull the text out of it, read a QR code, or record
that area as a video or GIF.

## Features

- **Capture** an area, a window or the whole screen, across every monitor, from a frozen frame.
- **Annotate** with pen, arrows, shapes, numbered steps, text, pixelate and a solid redact box.
- **Copy text off the screen** (OCR), Japanese, Chinese and Korean included, or read QR codes.
- **Record** MP4 or GIF, with optional desktop audio and microphone; the rest of the screen dims around the recorded area.
- **Pin** any shot or image above your windows.
- **Scrolling capture** stitches a long page into one image.
- **Capture a window from a script**, even when it's covered: `screepy window --app-id firefox`.
- **Light and dark**, fully themeable, in English and Turkish.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/editor-dark.png" alt="Annotation editor"><p align="center"><sub>Annotation editor</sub></p></td>
    <td width="50%"><img src="docs/screenshots/ocr-dark.png" alt="Selectable OCR text"><p align="center"><sub>Selectable text (OCR)</sub></p></td>
  </tr>
</table>

Works on **Hyprland, Sway, KDE Plasma 6, COSMIC, niri, river** and other layer-shell
compositors. Window mode needs Hyprland, Sway or KDE Plasma.

## Install

| | |
|---|---|
| **Debian 13+ / Ubuntu 25.04+** | Download the `.deb` from the [latest release](https://github.com/erencanucarr/screepy/releases), then `sudo apt install ./screepy_*_amd64.deb` |
| **Fedora 42+** | Download the `.rpm`, then `sudo dnf install ./screepy-*.x86_64.rpm` |
| **Arch** | `git clone https://github.com/erencanucarr/screepy && cd screepy/packaging/aur && makepkg -si` |
| **Nix** | `inputs.screepy.url = "github:erencanucarr/screepy";`, import `inputs.screepy.homeManagerModules.default` and set `programs.screepy.enable = true;` |
| **Anything else** | the `.tar.gz` from the [latest release](https://github.com/erencanucarr/screepy/releases), or [build from source](CONTRIBUTING.md#building-from-source) |

The [install guide](https://erencanucarr.github.io/screepy/#install) has the details for
each, including the Home Manager options and the tools a tarball needs.

## Get started

1. **Bind your keys.** screepy binds none itself. Run `screepy setup`: it detects your
   compositor and prints the lines to add.
2. **Press Print.** Drag a box and press <kbd>Enter</kbd>: the PNG is saved and on your
   clipboard. <kbd>Space</kbd> switches to window mode, <kbd>R</kbd> changes what you capture.
3. **Want more?** Everything is in the [guide](https://erencanucarr.github.io/screepy/):
   [shortcuts](https://erencanucarr.github.io/screepy/#shortcuts),
   [every setting](https://erencanucarr.github.io/screepy/#config) (change them with
   `screepy config`, which opens the config file in your editor and checks it) and
   [troubleshooting](https://erencanucarr.github.io/screepy/#help). Offline, see
   `screepy --help` and `man screepy`.

## Report a problem

Reproduce it, run `screepy log --report` and paste what it prints into a
[new issue](https://github.com/erencanucarr/screepy/issues/new/choose). It shows your
version, compositor and the last errors, with your home directory and user name hidden;
read it before you post. `screepy log` shows the same log for yourself.

## License

[MIT](LICENSE)
