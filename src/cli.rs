use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::config::{
    Config, GIF_FPS, GIF_WIDTH, OCR_DPI, OCR_OEM, OCR_PSM, SCROLL_HEIGHT, SCROLL_INTERVAL,
    VIDEO_FPS, VIDEO_QUALITY,
};
use crate::ipc::{self, Invocation};
use crate::setup::{Choice, Target};

const ABOUT: &str = "Screenshot, screen recording, OCR and QR tool for Wayland";

const LONG_ABOUT: &str = "Screenshot, screen recording, OCR and QR tool for Hyprland, Sway and \
other layer-shell Wayland compositors.

`screepy daemon` keeps a small GTK service running; every other command talks to it over a \
Unix socket in $XDG_RUNTIME_DIR. The capture commands, `pin` and `restore-clipboard` start it \
when it is not running; the others fail with exit status 1 instead. Bind the commands to \
keys in your compositor, for example `bind = , Print, exec, screepy open` on Hyprland or \
`bindsym Print exec screepy open` on Sway; `screepy setup` prints the bindings for yours.

Overlay keys: drag selects an area, Space toggles window mode, Tab and Shift+Tab cycle \
area/window/screen, Ctrl+A selects every display, r cycles the kind, t cycles the delay (0, 3, 10 s), a toggles audio for \
recordings, Enter captures, Esc cancels.";

#[derive(Debug, Parser)]
#[command(
    name = "screepy",
    version,
    about = ABOUT,
    long_about = LONG_ABOUT,
    after_help = "Bind the capture commands to keys; 'screepy setup' prints the config for your compositor.",
    after_long_help = config_help(),
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    Region,
    Window,
    Screen,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    #[command(
        about = "Run the resident daemon (started on demand by the capture commands)",
        long_about = "Run the resident daemon in the foreground. It owns every on-screen \
surface and listens on $XDG_RUNTIME_DIR/screepy-$WAYLAND_DISPLAY.sock. The capture commands start \
it on demand, so running it yourself (or from a systemd user service) only saves the start-up \
time of the first capture. Exits with status 1 when a daemon already runs on this display."
    )]
    Daemon,
    #[command(about = "Open the capture overlay for a screenshot of an area, window or screen")]
    Open,
    #[command(about = "Save and copy the whole focused screen without the overlay")]
    Screen {
        #[arg(
            long,
            help = "Capture every display in one image, scaled to the sharpest one"
        )]
        all: bool,
    },
    #[command(about = "Open the overlay for a scrolling (long) screenshot")]
    Scroll,
    #[command(
        about = "Open the overlay for a video recording; stops a running recording",
        long_about = "Open the overlay for a video recording (MP4, H.264). While a recording \
runs, this command, `open`, `gif` and `stop` end it and save the file."
    )]
    Record,
    #[command(about = "Open the overlay for a GIF recording; stops a running recording")]
    Gif,
    #[command(about = "Recognise text in an area and select or copy it")]
    Text,
    #[command(about = "Read a QR code in an area (zbarimg) and copy its content")]
    Qr,
    #[command(about = "Finish the running recording or scrolling capture")]
    Stop,
    #[command(about = "Cancel the overlay or the running scrolling capture")]
    Cancel,
    #[command(about = "Confirm the current selection, like pressing Enter in the overlay")]
    Capture,
    #[command(about = "Switch the open overlay to area, window or screen selection")]
    Mode {
        #[arg(value_enum)]
        mode: ModeArg,
    },
    #[command(about = "Pin an image to the screen as a floating window")]
    Pin {
        #[arg(value_hint = clap::ValueHint::FilePath, help = "Image file (PNG, JPEG, WebP, …)")]
        file: PathBuf,
    },
    #[command(about = "Close every pinned image")]
    UnpinAll,
    #[command(about = "Put back the clipboard content from before the last capture")]
    RestoreClipboard,
    #[command(
        about = "Reload the configuration file",
        long_about = "Reload $XDG_CONFIG_HOME/screepy/config.toml. The daemon also reloads it \
by itself when the file changes; on errors the previous settings stay active and the error is \
printed."
    )]
    Reload,
    #[command(about = "Check that the daemon is running (exit status 1 when it is not)")]
    Ping,
    #[command(about = "Stop the daemon")]
    Quit,
    #[command(
        about = "Print key binding snippets for your compositor (screepy binds no keys itself)",
        long_about = "Print ready-to-paste key bindings for the running compositor, detected \
from the environment: Hyprland (hyprland.lua syntax when $XDG_CONFIG_HOME/hypr/hyprland.lua \
exists, hyprland.conf otherwise), Sway, niri, river or COSMIC. When the compositor is unknown \
the bindings for every supported compositor are printed. Needs no daemon and no Wayland session."
    )]
    Setup {
        #[arg(
            long,
            value_enum,
            conflicts_with = "all",
            help = "Print the bindings for this compositor instead of the detected one"
        )]
        compositor: Option<Target>,
        #[arg(long, help = "Print the bindings for every supported compositor")]
        all: bool,
    },
    #[command(
        about = "Show or install the OCR models for Japanese, Chinese and Korean",
        long_about = "Show where the PP-OCRv5 models are found. With --install, download them \
(about 35 MB, checked against pinned SHA-256 sums) into $XDG_DATA_HOME/screepy/models. When \
[ocr] languages lists jpn, chi_sim, chi_tra or kor and the models are present, text recognition \
runs them in a short-lived worker process instead of tesseract."
    )]
    Models {
        #[arg(long, help = "Download the models")]
        install: bool,
    },
    #[command(about = "Print a shell completion script to standard output")]
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
    #[command(
        hide = true,
        about = "Write man pages into a directory, or print screepy(1) to standard output"
    )]
    Manpage {
        #[arg(value_hint = clap::ValueHint::DirPath)]
        dir: Option<PathBuf>,
    },
    #[command(
        hide = true,
        about = "Recognise text in an image with the PP-OCRv5 models"
    )]
    OcrWorker {
        #[arg(long)]
        script: String,
        #[arg(long)]
        models: PathBuf,
        image: PathBuf,
    },
    #[command(hide = true, about = "Serve clipboard data read from standard input")]
    ServeClipboard {
        mime: String,
        #[arg(long)]
        sensitive: bool,
    },
    #[command(external_subcommand)]
    External(Vec<String>),
}

fn config_section() -> String {
    let d = Config::default();
    let range = |(lo, hi): (u32, u32)| format!("{lo}–{hi}");
    format!(
        "  $XDG_CONFIG_HOME/screepy/config.toml (default ~/.config/screepy/config.toml).
  Every key is optional: missing keys keep their defaults and out-of-range numbers
  are clamped. The daemon reloads the file when it changes.

  appearance        auto | light | dark (default {appearance}); auto follows the desktop
                    colour scheme
  [folders]
  pictures          folder in the XDG pictures directory (default \"Screenshots\", localised)
  videos            folder in the XDG videos directory (default \"Screen Recordings\", localised)
  [video]
  fps               recording frame rate, {vfr} (default {vfps})
  quality           x264 CRF, {vqr}, lower is better (default {vq})
  [gif]
  fps               GIF frame rate, {gfr} (default {gfps})
  maxWidth          maximum GIF width in pixels, {gwr} (default {gw})
  [ocr]
  enable            offer the text kind (default {ocr})
  languages         tesseract language codes, models must be installed (default [\"{lang}\"])
  engine            auto | tesseract | paddle (default auto); auto runs the PP-OCRv5 models in
                    a worker process when languages lists jpn, chi_sim, chi_tra or kor and
                    `screepy models` finds them, tesseract otherwise
  models            absolute or ~/ path to a folder with the PP-OCRv5 files (default:
                    $XDG_DATA_HOME/screepy/models, then share/screepy/models)
  psm               tesseract page segmentation mode, {psr} (default {psm}); 6 is one block,
                    7 one line, 5 vertical text
  oem               tesseract engine mode, {oer} (default {oem}); 0 and 2 need legacy models
  dpi               resolution passed to tesseract, {dpr} (default {dpi})
  invert            auto | always | never (default auto); auto inverts dark crops
  upscale           enlarge small crops before recognition (default {up})
  tessdata          absolute or ~/ path to a tessdata folder (default: tesseract's own)
  [ocr.options]     tesseract variables passed as -c name=value, for example
                    preserve_interword_spaces = \"1\"
  [qr]
  enable            offer the QR kind (default {qr})
  [scroll]
  interval          milliseconds between frames, {sir} (default {si})
  maxHeight         stop growing at this height in pixels, {shr} (default {sh})
  [theme]           overrides for both appearances: colour tokens (accent, bar, frame, …) as
                    \"#RRGGBB\" or \"#AARRGGBB\", metrics (radius, btn, size, …), family, mono,
                    inks (list of colours) and strokes (list of sizes)
  [theme.light], [theme.dark]
                    colour tokens for one appearance only

  Example:
    appearance = \"dark\"
    [ocr]
    languages = [\"eng\", \"tur\"]
    [theme]
    accent = \"#5FB3C8\"
    [theme.light]
    accent = \"#2B8AA3\"",
        appearance = "auto",
        vfr = range(VIDEO_FPS),
        vfps = d.video.fps,
        vqr = range(VIDEO_QUALITY),
        vq = d.video.quality,
        gfr = range(GIF_FPS),
        gfps = d.gif.fps,
        gwr = range(GIF_WIDTH),
        gw = d.gif.max_width,
        ocr = d.ocr.enable,
        lang = d.ocr.languages.join("\", \""),
        psr = range(OCR_PSM),
        psm = d.ocr.psm,
        oer = range(OCR_OEM),
        oem = d.ocr.oem,
        dpr = range(OCR_DPI),
        dpi = d.ocr.dpi,
        up = d.ocr.upscale,
        qr = d.qr.enable,
        sir = range(SCROLL_INTERVAL),
        si = d.scroll.interval,
        shr = range(SCROLL_HEIGHT),
        sh = d.scroll.max_height,
    )
}

const ENVIRONMENT: &str = "  SCREEPY_APPEARANCE   light or dark, overrides the appearance setting
  LC_ALL, LC_MESSAGES, LANG
                       interface language (English, Turkish)
  XDG_RUNTIME_DIR      directory of the daemon socket";

const EXIT_STATUS: &str = "  0   success
  1   the command failed, the daemon is not running (stop, cancel, capture, mode,
      unpin-all, reload, ping, quit) or another daemon already runs on this display
  2   invalid arguments";

const FILES: &str = "  $XDG_CONFIG_HOME/screepy/config.toml
  $XDG_RUNTIME_DIR/screepy-$WAYLAND_DISPLAY.sock
  $XDG_PICTURES_DIR/Screenshots, $XDG_VIDEOS_DIR/Screen Recordings";

fn config_help() -> String {
    format!(
        "CONFIGURATION:\n{}\n\nENVIRONMENT:\n{ENVIRONMENT}\n\nEXIT STATUS:\n{EXIT_STATUS}",
        config_section()
    )
}

pub fn command() -> clap::Command {
    Cli::command()
}

fn roff_block(title: &str, body: &str) -> String {
    let mut out = format!(".SH {title}\n.nf\n");
    for line in body.lines() {
        let line = line.strip_prefix("  ").unwrap_or(line);
        let escaped = line.replace('\\', "\\e").replace('-', "\\-");
        if escaped.starts_with(['.', '\'']) {
            out.push_str("\\&");
        }
        out.push_str(&escaped);
        out.push('\n');
    }
    out.push_str(".fi\n");
    out
}

pub fn render_man(out: &mut dyn Write) -> std::io::Result<()> {
    let man = clap_mangen::Man::new(command().after_long_help(None::<&str>));
    man.render_title(out)?;
    man.render_name_section(out)?;
    man.render_synopsis_section(out)?;
    man.render_description_section(out)?;
    man.render_options_section(out)?;
    man.render_subcommands_section(out)?;
    out.write_all(roff_block("CONFIGURATION", &config_section()).as_bytes())?;
    out.write_all(roff_block("ENVIRONMENT", ENVIRONMENT).as_bytes())?;
    out.write_all(roff_block("EXIT STATUS", EXIT_STATUS).as_bytes())?;
    out.write_all(roff_block("FILES", FILES).as_bytes())?;
    man.render_version_section(out)
}

fn words(cmd: &Cmd) -> Vec<String> {
    let w = |s: &str| vec![s.to_owned()];
    match cmd {
        Cmd::Daemon => w("daemon"),
        Cmd::Open => w("open"),
        Cmd::Screen { all: false } => w("screen"),
        Cmd::Screen { all: true } => vec!["screen".into(), "--all".into()],
        Cmd::Scroll => w("scroll"),
        Cmd::Record => w("record"),
        Cmd::Gif => w("gif"),
        Cmd::Text => w("text"),
        Cmd::Qr => w("qr"),
        Cmd::Stop => w("stop"),
        Cmd::Cancel => w("cancel"),
        Cmd::Capture => w("capture"),
        Cmd::Mode { mode } => vec![
            "mode".into(),
            match mode {
                ModeArg::Region => "region",
                ModeArg::Window => "window",
                ModeArg::Screen => "screen",
            }
            .into(),
        ],
        Cmd::Pin { file } => vec!["pin".into(), file.to_string_lossy().into_owned()],
        Cmd::UnpinAll => w("unpin-all"),
        Cmd::RestoreClipboard => w("restore-clipboard"),
        Cmd::Reload => w("reload"),
        Cmd::Ping => w("ping"),
        Cmd::Quit => w("quit"),
        Cmd::External(args) => args.clone(),
        Cmd::Completions { .. }
        | Cmd::Manpage { .. }
        | Cmd::ServeClipboard { .. }
        | Cmd::Setup { .. }
        | Cmd::Models { .. }
        | Cmd::OcrWorker { .. } => Vec::new(),
    }
}

pub enum Action {
    Run(Invocation),
    Models {
        install: bool,
    },
    OcrWorker {
        script: String,
        models: PathBuf,
        image: PathBuf,
    },
    Completions(Shell),
    Setup(Choice),
    Manpage(Option<PathBuf>),
    ServeClipboard {
        mime: String,
        sensitive: bool,
    },
}

pub fn action(cli: &Cli) -> Result<Action, String> {
    match &cli.command {
        Cmd::Completions { shell } => Ok(Action::Completions(*shell)),
        Cmd::Models { install } => Ok(Action::Models { install: *install }),
        Cmd::OcrWorker {
            script,
            models,
            image,
        } => Ok(Action::OcrWorker {
            script: script.clone(),
            models: models.clone(),
            image: image.clone(),
        }),
        Cmd::Manpage { dir } => Ok(Action::Manpage(dir.clone())),
        Cmd::Setup { compositor, all } => Ok(Action::Setup(match (compositor, all) {
            (_, true) => Choice::All,
            (Some(target), false) => Choice::Only(*target),
            (None, false) => Choice::Detect,
        })),
        Cmd::ServeClipboard { mime, sensitive } => Ok(Action::ServeClipboard {
            mime: mime.clone(),
            sensitive: *sensitive,
        }),
        cmd => ipc::parse_args(&words(cmd)).map(Action::Run),
    }
}

pub fn completions(shell: Shell, out: &mut dyn Write) {
    clap_complete::generate(shell, &mut command(), "screepy", out);
}

pub fn manpages(dir: Option<&Path>) -> Result<()> {
    let Some(dir) = dir else {
        return render_man(&mut std::io::stdout().lock()).context("cannot write the man page");
    };
    let fail = || format!("cannot write man pages to {}", dir.display());
    std::fs::create_dir_all(dir).with_context(fail)?;
    clap_mangen::generate_to(command().after_long_help(None::<&str>), dir).with_context(fail)?;
    let mut page = Vec::new();
    render_man(&mut page).with_context(fail)?;
    std::fs::write(dir.join("screepy.1"), page).with_context(fail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::Command;
    use crate::shot::{Kind, Mode};

    fn parse(line: &str) -> Result<Action, String> {
        let args = std::iter::once("screepy").chain(line.split_whitespace());
        let cli = Cli::try_parse_from(args).map_err(|e| e.to_string())?;
        action(&cli)
    }

    #[test]
    fn definition_is_valid() {
        command().debug_assert();
    }

    #[test]
    fn maps_to_ipc_commands() {
        assert!(matches!(
            parse("daemon"),
            Ok(Action::Run(Invocation::Daemon))
        ));
        assert!(matches!(
            parse("gif"),
            Ok(Action::Run(Invocation::Send(Command::Open {
                kind: Kind::Gif
            })))
        ));
        assert!(matches!(
            parse("mode window"),
            Ok(Action::Run(Invocation::Send(Command::Mode {
                mode: Mode::Window
            })))
        ));
        assert!(matches!(
            parse("reload"),
            Ok(Action::Run(Invocation::Send(Command::Reload)))
        ));
        assert!(matches!(
            parse("unpin-all"),
            Ok(Action::Run(Invocation::Send(Command::UnpinAll)))
        ));
        assert!(matches!(
            parse("completions zsh"),
            Ok(Action::Completions(Shell::Zsh))
        ));
        assert!(parse("mode sideways").is_err());
        assert!(parse("pin /definitely/not/here.png").is_err());
        assert!(parse("frobnicate").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn parses_setup() {
        assert!(matches!(parse("setup"), Ok(Action::Setup(Choice::Detect))));
        assert!(matches!(
            parse("setup --all"),
            Ok(Action::Setup(Choice::All))
        ));
        assert!(matches!(
            parse("setup --compositor hyprland-lua"),
            Ok(Action::Setup(Choice::Only(Target::HyprlandLua)))
        ));
        assert!(matches!(
            parse("setup --compositor cosmic"),
            Ok(Action::Setup(Choice::Only(Target::Cosmic)))
        ));
        for (name, target) in [
            ("hyprland", Target::Hyprland),
            ("sway", Target::Sway),
            ("niri", Target::Niri),
            ("river", Target::River),
        ] {
            match parse(&format!("setup --compositor {name}")) {
                Ok(Action::Setup(Choice::Only(got))) => assert_eq!(got, target),
                _ => panic!("setup --compositor {name}"),
            }
        }
        assert!(parse("setup --compositor kwin").is_err());
        assert!(parse("setup --compositor sway --all").is_err());
        assert!(parse("setup sway").is_err());
    }

    #[test]
    fn every_ipc_word_has_a_subcommand() {
        let names: Vec<String> = command()
            .get_subcommands()
            .map(|c| c.get_name().to_owned())
            .collect();
        for word in [
            "daemon",
            "open",
            "screen",
            "scroll",
            "record",
            "gif",
            "text",
            "qr",
            "stop",
            "cancel",
            "capture",
            "mode",
            "pin",
            "unpin-all",
            "restore-clipboard",
            "reload",
            "ping",
            "quit",
        ] {
            assert!(names.iter().any(|n| n == word), "missing {word}");
        }
    }

    #[test]
    fn help_documents_config() {
        let help = command().render_long_help().to_string();
        assert!(help.contains("config.toml"));
        assert!(help.contains("maxWidth"));
        assert!(help.contains("default 960"));
        let mut page = Vec::new();
        render_man(&mut page).unwrap();
        let page = String::from_utf8_lossy(&page);
        assert!(page.contains(".SH CONFIGURATION\n.nf\n$XDG_CONFIG_HOME"));
        assert!(page.contains("maxWidth"));
        assert!(page.contains("screepy\\-reload(1)"));
        assert!(page.contains(".SH FILES"));
        assert_eq!(page.matches(".SH CONFIGURATION").count(), 1);
        let mut out = Vec::new();
        completions(Shell::Bash, &mut out);
        let script = String::from_utf8_lossy(&out);
        assert!(script.contains("restore-clipboard"));
    }
}
