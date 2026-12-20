use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::config::{
    Config, DELAY_CHOICES, DELAY_SECONDS, GIF_FPS, GIF_WIDTH, Highlight, OCR_DPI, OCR_OEM, OCR_PSM,
    RECORD_DIM, SCROLL_HEIGHT, SCROLL_INTERVAL, SHOT_QUALITY, VIDEO_FPS, VIDEO_QUALITY,
};
use crate::ipc::{self, Invocation};
use crate::setup::{Choice, Target};
use crate::window::{Output, Query, Request};

const ABOUT: &str = "Screenshot, screen recording, OCR and QR tool for Wayland";

const LONG_ABOUT: &str = "Screenshot, screen recording, OCR and QR tool for Hyprland, Sway and \
other layer-shell Wayland compositors.

`screepy daemon` keeps a small GTK service running; most other commands talk to it over a \
Unix socket in $XDG_RUNTIME_DIR. The capture commands, `pin` and `restore-clipboard` start it \
when it is not running; the others fail with exit status 1 instead. `window` and \
`screen --output` capture in the calling process without it. Bind the commands to \
keys in your compositor, for example `bind = , Print, exec, screepy open` on Hyprland or \
`bindsym Print exec screepy open` on Sway; `screepy setup` prints the bindings for yours.

Overlay keys: drag selects an area, Space toggles window mode, Tab and Shift+Tab cycle \
area/window/screen, Ctrl+A selects every display, r cycles the kind, t cycles the delay (0, 3, 10 s by default), a toggles audio for \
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

impl ModeArg {
    fn word(self) -> &'static str {
        match self {
            ModeArg::Region => "region",
            ModeArg::Window => "window",
            ModeArg::Screen => "screen",
        }
    }
}

const MODE_HELP: &str = "Start in this selection mode; window mode needs Hyprland or Sway";

fn with_mode(cmd: &str, mode: Option<ModeArg>) -> Vec<String> {
    let mut out = vec![cmd.to_owned()];
    if let Some(m) = mode {
        out.extend(["--mode".to_owned(), m.word().to_owned()]);
    }
    out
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
    Open {
        #[arg(long, value_enum, help = MODE_HELP)]
        mode: Option<ModeArg>,
    },
    #[command(
        about = "Save and copy the whole focused screen without the overlay",
        long_about = "Save and copy the whole focused screen without the overlay. The daemon \
saves it in the screenshots folder, copies it to the clipboard and shows the result card.

With --output the screen is captured in the calling process instead, without the daemon, the \
result card or the clipboard (unless --copy is given). The command exits once the file is \
written, so scripts and AI agents can read it right away."
    )]
    Screen {
        #[arg(
            long,
            help = "Capture every display in one image, scaled to the sharpest one"
        )]
        all: bool,
        #[arg(
            short,
            long,
            value_name = "FILE",
            value_hint = clap::ValueHint::FilePath,
            help = "Write the image to this file, as PNG, JPEG or WebP by its extension, or a PNG to \
standard output with `-`, without the daemon"
        )]
        output: Option<PathBuf>,
        #[arg(
            long,
            requires = "output",
            help = "With --output, also copy the PNG to the clipboard"
        )]
        copy: bool,
    },
    #[command(about = "Open the overlay for a scrolling (long) screenshot")]
    Scroll {
        #[arg(long, value_enum, help = MODE_HELP)]
        mode: Option<ModeArg>,
    },
    #[command(
        about = "Open the overlay for a video recording; stops a running recording",
        long_about = "Open the overlay for a video recording (MP4, H.264). While a recording \
runs, this command, `open`, `gif` and `stop` end it and save the file."
    )]
    Record {
        #[arg(long, value_enum, help = MODE_HELP)]
        mode: Option<ModeArg>,
    },
    #[command(about = "Open the overlay for a GIF recording; stops a running recording")]
    Gif {
        #[arg(long, value_enum, help = MODE_HELP)]
        mode: Option<ModeArg>,
    },
    #[command(about = "Recognise text in an area and select or copy it")]
    Text {
        #[arg(long, value_enum, help = MODE_HELP)]
        mode: Option<ModeArg>,
    },
    #[command(about = "Read a QR code in an area (zbarimg) and copy its content")]
    Qr {
        #[arg(long, value_enum, help = MODE_HELP)]
        mode: Option<ModeArg>,
    },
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
printed. `screepy config` edits the file, checks it and saves it, and the daemon then reloads \
it for you."
    )]
    Reload,
    #[command(
        about = "Edit the configuration file in your editor and check it",
        long_about = "Open $XDG_CONFIG_HOME/screepy/config.toml in your editor: $VISUAL, then \
$EDITOR (both may carry arguments, for example `code --wait`), then nano, vim or vi. A file \
that does not exist yet starts as a template that lists every setting with its default, \
commented out.

You edit a copy, config.toml.edit. When the editor closes, the copy is checked. Syntax errors, \
wrong types and unknown values are errors: you can edit again or discard. Unknown keys, numbers \
outside their range and values screepy would skip are warnings: you can also save anyway. A \
saved file replaces config.toml in one step and the running daemon reloads it. Without a \
terminal nothing is asked: warnings are saved, and with errors the copy is kept for the next \
`screepy config`. Needs no daemon.

A file written by Home Manager is read-only: change programs.screepy.settings instead. \
`screepy config check` works on it too."
    )]
    Config {
        #[command(subcommand)]
        action: Option<ConfigCmd>,
    },
    #[command(about = "Check that the daemon is running (exit status 1 when it is not)")]
    Ping,
    #[command(about = "Stop the daemon")]
    Quit,
    #[command(
        about = "Print key binding snippets for your compositor (screepy binds no keys itself)",
        long_about = "Print ready-to-paste key bindings for the running compositor, detected \
from the environment: Hyprland (hyprland.lua syntax when $XDG_CONFIG_HOME/hypr/hyprland.lua \
exists, hyprland.conf otherwise), Sway, niri, river, COSMIC or KDE Plasma. When the compositor is unknown \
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
        about = "Run the daemon as a systemd user service, or stop doing so",
        long_about = "Optional: without a service the daemon starts on the first capture. \
`enable` installs a user unit when no package provides one, stops a daemon started on demand \
and runs `systemctl --user enable --now screepy.service`, so the daemon starts with your \
graphical session. `disable` turns it off and removes the unit it wrote. `status` shows where \
the unit is and whether it runs. With Nix, use the Home Manager option \
programs.screepy.systemd.enable instead."
    )]
    Service {
        #[arg(value_enum)]
        step: crate::service::Step,
    },
    #[command(
        about = "Show screepy's log, or a report to paste into a bug report",
        long_about = "Print the last lines of screepy's log. The daemon, its helpers and failing \
commands append their errors and warnings, with a time stamp, to \
$XDG_STATE_HOME/screepy/screepy.log (default ~/.local/state/screepy/screepy.log); at about 1 MB \
the file moves to screepy.log.1. The log holds error messages and paths, never clipboard, \
text recognition or QR contents. `--report` prints a Markdown code block for a GitHub issue: \
version, install method, compositor, capture protocols, helper tools, daemon and service state \
and the last log lines, with your home directory and user name removed. Needs no daemon."
    )]
    Log {
        #[arg(
            short = 'n',
            long = "lines",
            value_name = "N",
            default_value_t = crate::log::DEFAULT_LINES,
            help = "How many of the last lines to print"
        )]
        lines: usize,
        #[arg(short, long, help = "Keep printing lines as they are written")]
        follow: bool,
        #[arg(long, conflicts_with_all = ["follow", "report"], help = "Print the path of the log file")]
        path: bool,
        #[arg(
            long,
            conflicts_with = "follow",
            help = "Print a report to paste into a GitHub issue"
        )]
        report: bool,
    },
    #[command(
        about = "Capture one window's own contents, even when it is covered or not focused",
        long_about = "Capture one window's own contents as a PNG, without the cursor, without \
raising or focusing it and without whatever covers it on screen. Made for scripts and AI agents \
that need to look at an app under test. Runs in the calling process and needs no daemon.

`--list` prints one line per open window: identifier, app id and title, separated by tabs. \
Pick the window with --app-id, --title and --id; together they must match exactly one window, \
otherwise the command exits with status 1 and lists what matched. Without --output the image \
is saved in the screenshots folder and its path is printed.

Needs a compositor with ext_foreign_toplevel_list_v1, \
ext_foreign_toplevel_image_capture_source_manager_v1 and ext_image_copy_capture_manager_v1, \
for example Hyprland or Sway 1.12."
    )]
    Window {
        #[arg(
            long,
            conflicts_with_all = ["app_id", "title", "id", "output", "copy"],
            help = "Print identifier, app id and title of every open window, tab-separated"
        )]
        list: bool,
        #[arg(
            long,
            value_name = "APP_ID",
            help = "Window whose app id equals this, ignoring case"
        )]
        app_id: Option<String>,
        #[arg(
            long,
            value_name = "TEXT",
            help = "Window whose title contains this, ignoring case"
        )]
        title: Option<String>,
        #[arg(
            long,
            value_name = "IDENTIFIER",
            help = "Window with this identifier from --list"
        )]
        id: Option<String>,
        #[arg(
            short,
            long,
            value_name = "FILE",
            value_hint = clap::ValueHint::FilePath,
            help = "Write the image to this file, as PNG, JPEG or WebP by its extension, or a PNG to \
standard output with `-` (default: the screenshots folder in screenshot.format, printing the path)"
        )]
        output: Option<PathBuf>,
        #[arg(long, help = "Also copy the PNG to the clipboard")]
        copy: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Subcommand)]
pub enum ConfigCmd {
    #[command(about = "Open the configuration file in your editor (the default)")]
    Edit,
    #[command(
        about = "Check the configuration file without opening an editor",
        long_about = "Check $XDG_CONFIG_HOME/screepy/config.toml and print what is wrong with \
it, with line numbers: syntax errors, wrong types, unknown keys, numbers outside their range \
and values screepy would skip. Exits with status 1 when the file has errors the daemon would \
reject; warnings alone exit with 0. Works on a read-only file, such as one written by Home \
Manager."
    )]
    Check,
    #[command(about = "Print the path of the configuration file")]
    Path,
}

fn config_section() -> String {
    let d = Config::default();
    let range = |(lo, hi): (u32, u32)| format!("{lo}–{hi}");
    format!(
        "  $XDG_CONFIG_HOME/screepy/config.toml (default ~/.config/screepy/config.toml).
  Every key is optional: missing keys keep their defaults and out-of-range numbers
  are clamped. The daemon reloads the file when it changes.

  `screepy config` opens the file in $VISUAL or $EDITOR (then nano, vim, vi), creates it
  from a template of every setting when it is missing, and checks it before saving.
  `screepy config check` only checks it; `screepy config path` prints where it is.

  appearance        auto | light | dark (default {appearance}); auto follows the desktop
                    colour scheme
  [folders]
  pictures          where screenshots are saved: an absolute or ~/ path, or a folder
                    inside the XDG pictures directory (default \"Screenshots\", localised)
  videos            where recordings are saved: an absolute or ~/ path, or a folder
                    inside the XDG videos directory (default \"Screen Recordings\", localised)
  fileName          name of saved files without the extension: strftime codes plus
                    {{kind}} for screenshot, scroll, video or gif (default \"{name}\")
  [delay]
  choices           countdown choices in seconds, up to {dm} values, {dlr} each (default {dc});
                    t in the overlay cycles through them in order, starting at the first
  [screenshot]
  format            png | jpeg | webp (default {sf}); an image too large for jpeg or webp is
                    saved as png; the clipboard always gets a png
  quality           jpeg and webp quality, {sqr}; webp is lossless at 100 and lossy below
                    (default: {sq} for jpeg, lossless webp)
  oxipng            PNG optimization (default {so}): 0 off, 1 fast, 2 stronger but slower
  [video]
  enable            offer the video kind (default {video})
  fps               recording frame rate, {vfr} (default {vfps})
  quality           x264 CRF, {vqr}, lower is better (default {vq})
  highlight         {hn} (default {vh}): how the recorded area is marked
  dim               with highlight dim, how dark the rest gets in percent, {dr}, 0 hides it
                    (default {vd})
  audio             start recordings with sound; a in the overlay switches it (default {va})
  mic               start recordings with the microphone; m in the overlay switches it
                    (default {vm})
  [gif]
  enable            offer the GIF kind (default {gif})
  fps               GIF frame rate, {gfr} (default {gfps})
  maxWidth          maximum GIF width in pixels, {gwr} (default {gw})
  highlight         {hn} (default {gh}): how the recorded area is marked
  dim               with highlight dim, how dark the rest gets in percent, {dr}, 0 hides it
                    (default {gd})
  [ocr]
  enable            offer the text kind (default {ocr})
  languages         tesseract language codes, models must be installed (default [\"{lang}\"])
  engine            auto | tesseract | paddle (default auto); auto runs the PP-OCRv5 models in
                    a worker process when languages lists jpn, chi_sim, chi_tra or kor and
                    `screepy models` finds them, tesseract otherwise; when the list also has
                    other languages, tesseract reads the lines without CJK characters with
                    those languages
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
        name = d.folders.file_name,
        video = d.video.enable,
        vfr = range(VIDEO_FPS),
        vfps = d.video.fps,
        vqr = range(VIDEO_QUALITY),
        vq = d.video.quality,
        dr = range(RECORD_DIM),
        vd = d.video.dim,
        hn = Highlight::NAMES.join(" | "),
        vh = Highlight::NAMES[d.video.highlight as usize],
        gh = Highlight::NAMES[d.gif.highlight as usize],
        gd = d.gif.dim,
        va = d.video.audio,
        vm = d.video.mic,
        dm = DELAY_CHOICES,
        sf = d.screenshot.format.name(),
        so = d.screenshot.oxipng,
        sqr = range(SHOT_QUALITY),
        sq = crate::config::Format::Jpeg.default_quality(),
        dlr = range(DELAY_SECONDS),
        dc = toml::Value::try_from(d.delay.choices.clone())
            .map(|v| v.to_string())
            .unwrap_or_default(),
        gif = d.gif.enable,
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
  VISUAL, EDITOR       editor of `screepy config`, may carry arguments
  LC_ALL, LC_MESSAGES, LANG
                       interface language (English, Turkish)
  XDG_RUNTIME_DIR      directory of the daemon socket";

const EXIT_STATUS: &str = "  0   success
  1   the command failed, the daemon is not running (stop, cancel, capture, mode,
      unpin-all, reload, ping, quit), another daemon already runs on this display,
      or the configuration has errors (config, config check)
  2   invalid arguments";

const FILES: &str = "  $XDG_CONFIG_HOME/screepy/config.toml
  $XDG_CONFIG_HOME/screepy/config.toml.edit (unsaved edit of `screepy config`)
  $XDG_STATE_HOME/screepy/screepy.log, screepy.log.1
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
        Cmd::Open { mode } => with_mode("open", *mode),
        Cmd::Screen { all: false, .. } => w("screen"),
        Cmd::Screen { all: true, .. } => vec!["screen".into(), "--all".into()],
        Cmd::Scroll { mode } => with_mode("scroll", *mode),
        Cmd::Record { mode } => with_mode("record", *mode),
        Cmd::Gif { mode } => with_mode("gif", *mode),
        Cmd::Text { mode } => with_mode("text", *mode),
        Cmd::Qr { mode } => with_mode("qr", *mode),
        Cmd::Stop => w("stop"),
        Cmd::Cancel => w("cancel"),
        Cmd::Capture => w("capture"),
        Cmd::Mode { mode } => vec!["mode".into(), mode.word().into()],
        Cmd::Pin { file } => vec!["pin".into(), file.to_string_lossy().into_owned()],
        Cmd::UnpinAll => w("unpin-all"),
        Cmd::RestoreClipboard => w("restore-clipboard"),
        Cmd::Reload => w("reload"),
        Cmd::Ping => w("ping"),
        Cmd::Quit => w("quit"),
        Cmd::External(args) => args.clone(),
        Cmd::Completions { .. }
        | Cmd::Config { .. }
        | Cmd::Manpage { .. }
        | Cmd::ServeClipboard { .. }
        | Cmd::Setup { .. }
        | Cmd::Service { .. }
        | Cmd::Log { .. }
        | Cmd::Window { .. }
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
    Service(crate::service::Step),
    Log(crate::log::Request),
    Config(crate::config::edit::Request),
    Window(Request),
    Screen {
        all: bool,
        output: Output,
        copy: bool,
    },
    Manpage(Option<PathBuf>),
    ServeClipboard {
        mime: String,
        sensitive: bool,
    },
}

const WINDOW_USAGE: &str = "window needs --list or a window to capture: --app-id, --title or --id";

fn window_request(
    list: bool,
    query: Query,
    output: Option<&Path>,
    copy: bool,
) -> Result<Request, String> {
    match (list, query.is_empty()) {
        (true, _) => Ok(Request::List),
        (false, true) => Err(WINDOW_USAGE.to_owned()),
        (false, false) => Ok(Request::Capture {
            query,
            output: Output::from_arg(output),
            copy,
        }),
    }
}

pub fn action(cli: &Cli) -> Result<Action, String> {
    match &cli.command {
        Cmd::Window {
            list,
            app_id,
            title,
            id,
            output,
            copy,
        } => {
            let query = Query {
                app_id: app_id.clone(),
                title: title.clone(),
                id: id.clone(),
            };
            window_request(*list, query, output.as_deref(), *copy).map(Action::Window)
        }
        Cmd::Screen {
            all,
            output: Some(output),
            copy,
        } => Ok(Action::Screen {
            all: *all,
            output: Output::from_arg(Some(output)),
            copy: *copy,
        }),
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
        Cmd::Service { step } => Ok(Action::Service(*step)),
        Cmd::Config { action } => Ok(Action::Config(match action {
            None | Some(ConfigCmd::Edit) => crate::config::edit::Request::Edit,
            Some(ConfigCmd::Check) => crate::config::edit::Request::Check,
            Some(ConfigCmd::Path) => crate::config::edit::Request::Path,
        })),
        Cmd::Log {
            lines,
            follow,
            path,
            report,
        } => Ok(Action::Log(match (path, report) {
            (true, _) => crate::log::Request::Path,
            (_, true) => crate::log::Request::Report,
            _ => crate::log::Request::Show {
                lines: *lines,
                follow: *follow,
            },
        })),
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

    fn long_help(sub: Option<&str>) -> String {
        let mut cmd = command().term_width(1000);
        match sub {
            Some(name) => cmd
                .find_subcommand_mut(name)
                .unwrap()
                .clone()
                .term_width(1000)
                .render_long_help()
                .to_string(),
            None => cmd.render_long_help().to_string(),
        }
    }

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
                kind: Kind::Gif,
                mode: None
            })))
        ));
        assert!(matches!(
            parse("open --mode window"),
            Ok(Action::Run(Invocation::Send(Command::Open {
                kind: Kind::Photo,
                mode: Some(Mode::Window)
            })))
        ));
        assert!(matches!(
            parse("record --mode screen"),
            Ok(Action::Run(Invocation::Send(Command::Open {
                kind: Kind::Video,
                mode: Some(Mode::Screen)
            })))
        ));
        assert!(parse("open --mode sideways").is_err());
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
    fn parses_log() {
        use crate::log::Request as Log;
        assert!(matches!(
            parse("log"),
            Ok(Action::Log(Log::Show {
                lines: crate::log::DEFAULT_LINES,
                follow: false
            }))
        ));
        assert!(matches!(
            parse("log -n 5 --follow"),
            Ok(Action::Log(Log::Show {
                lines: 5,
                follow: true
            }))
        ));
        assert!(matches!(parse("log --path"), Ok(Action::Log(Log::Path))));
        assert!(matches!(
            parse("log --report"),
            Ok(Action::Log(Log::Report))
        ));
        assert!(Cli::try_parse_from(["screepy", "log", "--report", "--follow"]).is_err());
        assert!(Cli::try_parse_from(["screepy", "log", "--path", "--report"]).is_err());
    }

    #[test]
    fn parses_config() {
        use crate::config::edit::Request as Edit;
        assert!(matches!(parse("config"), Ok(Action::Config(Edit::Edit))));
        assert!(matches!(
            parse("config edit"),
            Ok(Action::Config(Edit::Edit))
        ));
        assert!(matches!(
            parse("config check"),
            Ok(Action::Config(Edit::Check))
        ));
        assert!(matches!(
            parse("config path"),
            Ok(Action::Config(Edit::Path))
        ));
        assert!(parse("config reload").is_err());
        assert!(parse("config check extra").is_err());
        let help = command().term_width(1000).render_help().to_string();
        assert!(help.contains("  config "));
        let reload = long_help(Some("reload"));
        assert!(reload.contains("screepy config"));
        let config = long_help(Some("config"));
        for word in ["edit", "check", "path", "$VISUAL", "Home Manager"] {
            assert!(config.contains(word), "{word}");
        }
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
    fn parses_window() {
        assert!(matches!(
            parse("window --list"),
            Ok(Action::Window(Request::List))
        ));
        match parse("window --app-id foot --title log -o -") {
            Ok(Action::Window(Request::Capture {
                query,
                output,
                copy,
            })) => {
                assert_eq!(query.app_id.as_deref(), Some("foot"));
                assert_eq!(query.title.as_deref(), Some("log"));
                assert_eq!(query.id, None);
                assert_eq!(output, Output::Stdout);
                assert!(!copy);
            }
            _ => panic!("window --app-id"),
        }
        match parse("window --id abc --output /tmp/a.png --copy") {
            Ok(Action::Window(Request::Capture {
                query,
                output,
                copy,
            })) => {
                assert_eq!(query.id.as_deref(), Some("abc"));
                assert_eq!(output, Output::File(PathBuf::from("/tmp/a.png")));
                assert!(copy);
            }
            _ => panic!("window --id"),
        }
        assert!(matches!(
            parse("window --title docs"),
            Ok(Action::Window(Request::Capture {
                output: Output::Folder,
                copy: false,
                ..
            }))
        ));
        assert_eq!(parse("window").err().as_deref(), Some(WINDOW_USAGE));
        assert_eq!(parse("window --copy").err().as_deref(), Some(WINDOW_USAGE));
        assert!(parse("window --list --app-id foot").is_err());
        assert!(parse("window --list -o a.png").is_err());
        assert!(parse("window foot").is_err());
    }

    #[test]
    fn parses_screen() {
        assert!(matches!(
            parse("screen"),
            Ok(Action::Run(Invocation::Send(Command::Screen)))
        ));
        assert!(matches!(
            parse("screen --all"),
            Ok(Action::Run(Invocation::Send(Command::ScreenAll)))
        ));
        match parse("screen -o -") {
            Ok(Action::Screen { all, output, copy }) => {
                assert!(!all);
                assert_eq!(output, Output::Stdout);
                assert!(!copy);
            }
            _ => panic!("screen -o -"),
        }
        match parse("screen --all --output /tmp/a.webp --copy") {
            Ok(Action::Screen { all, output, copy }) => {
                assert!(all);
                assert_eq!(output, Output::File(PathBuf::from("/tmp/a.webp")));
                assert!(copy);
            }
            _ => panic!("screen --all --output"),
        }
        assert!(parse("screen --copy").is_err());
        assert!(parse("screen --all --copy").is_err());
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
        let help = long_help(None);
        assert!(help.contains("config.toml"));
        assert!(help.contains("maxWidth"));
        assert!(help.contains("default 960"));
        let mut page = Vec::new();
        render_man(&mut page).unwrap();
        let page = String::from_utf8_lossy(&page);
        assert!(page.contains(".SH CONFIGURATION\n.nf\n$XDG_CONFIG_HOME"));
        assert!(page.contains("maxWidth"));
        assert!(page.contains("screepy\\-reload(1)"));
        assert!(page.contains("screepy\\-config(1)"));
        assert!(page.contains("`screepy config check` only checks it"));
        assert!(page.contains("config.toml.edit"));
        assert!(help.contains("screepy config path"));
        assert!(page.contains(".SH FILES"));
        assert_eq!(page.matches(".SH CONFIGURATION").count(), 1);
        let mut out = Vec::new();
        completions(Shell::Bash, &mut out);
        let script = String::from_utf8_lossy(&out);
        assert!(script.contains("restore-clipboard"));
    }
}
