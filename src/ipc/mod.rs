mod client;
mod scratch;
mod server;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::shot::{Kind, Mode};

pub use client::{Stale, send, stale, stale_message, warn_if_stale};
pub use server::{listen, remove_socket};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    Open {
        kind: Kind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<Mode>,
    },
    Screen,
    ScreenAll,
    Stop,
    Cancel,
    Capture,
    Mode {
        mode: Mode,
    },
    Pin {
        path: PathBuf,
    },
    UnpinAll,
    RestoreClipboard,
    Reload,
    Ping,
    Quit,
}

impl Command {
    pub fn word(&self) -> &'static str {
        match self {
            Command::Open { kind, .. } => match kind {
                Kind::Photo => "open",
                Kind::Scroll => "scroll",
                Kind::Video => "record",
                Kind::Gif => "gif",
                Kind::Text => "text",
                Kind::Qr => "qr",
            },
            Command::Screen | Command::ScreenAll => "screen",
            Command::Stop => "stop",
            Command::Cancel => "cancel",
            Command::Capture => "capture",
            Command::Mode { .. } => "mode",
            Command::Pin { .. } => "pin",
            Command::UnpinAll => "unpin-all",
            Command::RestoreClipboard => "restore-clipboard",
            Command::Reload => "reload",
            Command::Ping => "ping",
            Command::Quit => "quit",
        }
    }

    pub fn starts_daemon(&self) -> bool {
        matches!(
            self,
            Command::Open { .. }
                | Command::Screen
                | Command::ScreenAll
                | Command::Pin { .. }
                | Command::RestoreClipboard
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

impl Reply {
    pub fn ok() -> Self {
        Self {
            ok: true,
            error: String::new(),
            version: VERSION.to_owned(),
        }
    }

    pub fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: error.into(),
            version: VERSION.to_owned(),
        }
    }
}

pub enum Invocation {
    Daemon,
    Send(Command),
    Help,
}

pub fn socket_path() -> PathBuf {
    let run = crate::files::runtime_dir();
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let display = display.rsplit('/').next().unwrap_or("wayland-0").to_owned();
    run.join(format!("screepy-{display}.sock"))
}

fn parse_mode(m: &str) -> Result<Mode, String> {
    match m {
        "region" | "0" => Ok(Mode::Region),
        "window" | "1" => Ok(Mode::Window),
        "screen" | "2" => Ok(Mode::Screen),
        other => Err(format!("unknown mode: {other}")),
    }
}

fn open_kind(word: &str) -> Option<Kind> {
    Some(match word {
        "open" => Kind::Photo,
        "scroll" => Kind::Scroll,
        "record" => Kind::Video,
        "gif" => Kind::Gif,
        "text" => Kind::Text,
        "qr" => Kind::Qr,
        _ => return None,
    })
}

pub fn parse_args(args: &[String]) -> Result<Invocation, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if let [w, rest @ ..] = words.as_slice()
        && let Some(kind) = open_kind(w)
    {
        let mode = match rest {
            [] => None,
            ["--mode", m] => Some(parse_mode(m)?),
            _ => return Err(format!("unknown command: {}", words.join(" "))),
        };
        return Ok(Invocation::Send(Command::Open { kind, mode }));
    }
    match words.as_slice() {
        ["daemon"] => Ok(Invocation::Daemon),
        ["screen"] => Ok(Invocation::Send(Command::Screen)),
        ["screen", "--all"] => Ok(Invocation::Send(Command::ScreenAll)),
        ["stop"] => Ok(Invocation::Send(Command::Stop)),
        ["cancel"] => Ok(Invocation::Send(Command::Cancel)),
        ["capture"] => Ok(Invocation::Send(Command::Capture)),
        ["unpin-all"] => Ok(Invocation::Send(Command::UnpinAll)),
        ["restore-clipboard"] => Ok(Invocation::Send(Command::RestoreClipboard)),
        ["reload"] => Ok(Invocation::Send(Command::Reload)),
        ["ping"] => Ok(Invocation::Send(Command::Ping)),
        ["quit"] => Ok(Invocation::Send(Command::Quit)),
        ["mode", m] => Ok(Invocation::Send(Command::Mode {
            mode: parse_mode(m)?,
        })),
        ["pin", file] => {
            let path =
                std::fs::canonicalize(file).map_err(|_| format!("file not found: {file}"))?;
            if !path.is_file() {
                return Err(format!("file not found: {file}"));
            }
            crate::pins::load::probe(&path).map_err(|_| format!("not an image: {file}"))?;
            Ok(Invocation::Send(Command::Pin { path }))
        }
        [] | ["help"] | ["-h"] | ["--help"] => Ok(Invocation::Help),
        _ => Err(format!("unknown command: {}", words.join(" "))),
    }
}

pub const USAGE: &str = "usage: screepy daemon
       screepy open|screen|scroll|record|gif|text|qr|stop|cancel|capture
       screepy open|scroll|record|gif|text|qr --mode region|window|screen
       screepy screen --all
       screepy mode region|window|screen
       screepy unpin-all|restore-clipboard|reload|quit
       screepy pin <file>";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Invocation, String> {
        let args: Vec<String> = s.split_whitespace().map(String::from).collect();
        parse_args(&args)
    }

    #[test]
    fn parses_kinds() {
        assert!(matches!(
            parse("record"),
            Ok(Invocation::Send(Command::Open {
                kind: Kind::Video,
                mode: None
            }))
        ));
        assert!(matches!(
            parse("text"),
            Ok(Invocation::Send(Command::Open {
                kind: Kind::Text,
                mode: None
            }))
        ));
        assert!(matches!(parse("daemon"), Ok(Invocation::Daemon)));
        assert!(matches!(parse(""), Ok(Invocation::Help)));
        assert!(parse("bogus").is_err());
        assert!(parse("pin /definitely/not/here.png").is_err());
    }

    #[test]
    fn opens_in_a_mode() {
        assert!(matches!(
            parse("open --mode window"),
            Ok(Invocation::Send(Command::Open {
                kind: Kind::Photo,
                mode: Some(Mode::Window)
            }))
        ));
        assert!(matches!(
            parse("gif --mode screen"),
            Ok(Invocation::Send(Command::Open {
                kind: Kind::Gif,
                mode: Some(Mode::Screen)
            }))
        ));
        assert!(parse("open --mode sideways").is_err());
        assert!(parse("open --mode").is_err());
        assert!(parse("open window").is_err());
        let old = r#"{"cmd":"open","kind":"photo"}"#;
        assert!(matches!(
            serde_json::from_str::<Command>(old),
            Ok(Command::Open {
                kind: Kind::Photo,
                mode: None
            })
        ));
    }

    #[test]
    fn pin_rejects_non_images() {
        let dir = std::env::temp_dir().join(format!("screepy-ipc-pin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("notes.png");
        std::fs::write(&text, "hello\n").unwrap();
        let png = dir.join("ok.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255]))
            .save(&png)
            .unwrap();
        let err = parse(&format!("pin {}", text.display())).err().unwrap();
        assert!(err.starts_with("not an image: "));
        assert!(matches!(
            parse(&format!("pin {}", png.display())),
            Ok(Invocation::Send(Command::Pin { .. }))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_useful_commands_start_the_daemon() {
        let starts = [
            Command::Open {
                kind: Kind::Photo,
                mode: None,
            },
            Command::Screen,
            Command::ScreenAll,
            Command::Pin {
                path: PathBuf::from("/tmp/a.png"),
            },
            Command::RestoreClipboard,
        ];
        let idle = [
            Command::Stop,
            Command::Cancel,
            Command::Capture,
            Command::Mode { mode: Mode::Region },
            Command::UnpinAll,
            Command::Reload,
            Command::Ping,
            Command::Quit,
        ];
        assert!(starts.iter().all(Command::starts_daemon));
        assert!(!idle.iter().any(Command::starts_daemon));
    }

    #[test]
    fn replies_carry_the_daemon_version() {
        let line = serde_json::to_string(&Reply::ok()).unwrap();
        assert_eq!(line, format!(r#"{{"ok":true,"version":"{VERSION}"}}"#));
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), Reply::ok());
        let failed = Reply::err("no monitor found");
        let line = serde_json::to_string(&failed).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), failed);
    }

    #[test]
    fn replies_from_older_daemons_still_parse() {
        let old = serde_json::from_str::<Reply>(r#"{"ok":true}"#).unwrap();
        assert!(old.ok);
        assert!(old.version.is_empty());
        let old = serde_json::from_str::<Reply>(r#"{"ok":false,"error":"busy"}"#).unwrap();
        assert_eq!(old.error, "busy");
        assert!(old.version.is_empty());
        let newer = r#"{"ok":true,"version":"9.9.9","extra":1}"#;
        assert_eq!(
            serde_json::from_str::<Reply>(newer).unwrap().version,
            "9.9.9"
        );
        let bare = Reply {
            ok: true,
            error: String::new(),
            version: String::new(),
        };
        assert_eq!(serde_json::to_string(&bare).unwrap(), r#"{"ok":true}"#);
    }

    #[test]
    fn wire_roundtrip() {
        let cmds = [
            Command::Open {
                kind: Kind::Gif,
                mode: Some(Mode::Window),
            },
            Command::Mode { mode: Mode::Window },
            Command::Pin {
                path: PathBuf::from("/tmp/a b.png"),
            },
            Command::UnpinAll,
        ];
        for c in cmds {
            let line = serde_json::to_string(&c).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<Command>(&line).unwrap(), c);
        }
        assert_eq!(
            serde_json::to_string(&Command::UnpinAll).unwrap(),
            r#"{"cmd":"unpin-all"}"#
        );
    }
}
