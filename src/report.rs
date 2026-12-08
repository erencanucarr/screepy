use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{capture, compositor, ipc, kwin, log, service, setup};

pub const LOG_LINES: usize = 30;

pub const PROTOCOLS: [&str; 6] = [
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "zwlr_screencopy_manager_v1",
    "zwlr_layer_shell_v1",
];

pub const TOOLS: [(&str, Option<&str>); 7] = [
    ("tesseract", Some("--version")),
    ("zbarimg", Some("--version")),
    ("wf-recorder", Some("--version")),
    ("ffmpeg", Some("-version")),
    ("grim", None),
    ("wl-copy", Some("--version")),
    ("notify-send", Some("--version")),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub version: String,
    pub install: String,
    pub desktop: String,
    pub session: String,
    pub wayland: bool,
    pub compositor: String,
    pub protocols: Result<Vec<(String, bool)>, String>,
    pub kwin: bool,
    pub portal: bool,
    pub tools: Vec<Tool>,
    pub daemon: Option<String>,
    pub service: String,
    pub log_path: String,
    pub log: Vec<String>,
}

// ---- pure parts

pub fn install_kind(exe: &Path, home: Option<&Path>) -> String {
    let shown = exe.display();
    let under = |dir: &str| home.is_some_and(|h| exe.starts_with(h.join(dir)));
    if exe.starts_with("/nix/store") {
        format!("Nix ({shown})")
    } else if exe.starts_with("/usr/local") {
        format!("manual install ({shown})")
    } else if exe.starts_with("/usr") || exe.starts_with("/bin") {
        format!("distribution package ({shown})")
    } else if under(".cargo/bin") {
        format!("cargo install ({shown})")
    } else if exe.components().any(|c| c.as_os_str() == "target") {
        format!("source build ({shown})")
    } else {
        format!("manual install ({shown})")
    }
}

pub fn version_line(tool: &str, output: &str) -> Option<String> {
    let first = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let cut = first.split(" Copyright").next().unwrap_or(first);
    let cut = cut
        .split_once(char::is_whitespace)
        .filter(|(head, _)| *head == tool || head.ends_with(&format!("/{tool}")))
        .map(|(_, rest)| rest.trim().trim_start_matches("version").trim())
        .filter(|rest| !rest.is_empty())
        .unwrap_or(cut);
    Some(cut.chars().take(60).collect())
}

fn bounded(rest: &str) -> bool {
    !rest
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

fn replace_bounded(text: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(needle) {
        let after = &rest[at + needle.len()..];
        out.push_str(&rest[..at]);
        out.push_str(if bounded(after) { with } else { needle });
        rest = after;
    }
    out.push_str(rest);
    out
}

fn mask_home_dirs(text: &str) -> String {
    const ROOT: &str = "/home/";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(ROOT) {
        let after = &rest[at + ROOT.len()..];
        let end = after
            .find(|c: char| c == '/' || c.is_whitespace() || "\"'`:;,)".contains(c))
            .unwrap_or(after.len());
        out.push_str(&rest[..at]);
        out.push_str(if end == 0 { ROOT } else { "/home/USER" });
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

pub fn redact(text: &str, home: Option<&str>, user: Option<&str>) -> String {
    let mut out = text.to_owned();
    if let Some(home) = home
        .map(|h| h.trim_end_matches('/'))
        .filter(|h| h.len() > 1)
    {
        out = replace_bounded(&out, home, "~");
    }
    out = mask_home_dirs(&out);
    if let Some(user) = user.filter(|u| u.len() > 1) {
        out = replace_bounded(&out, &format!("/{user}"), "/USER");
    }
    out
}

fn yes_no(on: bool) -> &'static str {
    if on { "yes" } else { "no" }
}

fn rows(out: &mut String, label: &str, lines: &[String]) {
    for (i, l) in lines.iter().enumerate() {
        let head = if i == 0 { label } else { "" };
        out.push_str(&format!("{head:<12} {l}\n"));
    }
}

fn daemon_line(f: &Facts) -> String {
    match f.daemon.as_deref() {
        None => "not running".to_owned(),
        Some(v) if v == f.version => format!("running ({v})"),
        Some("") => "running (an older version; restart it with `screepy quit`)".to_owned(),
        Some(v) => format!("running ({v}; restart it with `screepy quit`)"),
    }
}

pub fn render(f: &Facts) -> String {
    let mut out = String::from("```text\n");
    rows(&mut out, "screepy", std::slice::from_ref(&f.version));
    rows(&mut out, "install", std::slice::from_ref(&f.install));
    rows(
        &mut out,
        "session",
        &[format!(
            "XDG_CURRENT_DESKTOP={} XDG_SESSION_TYPE={} WAYLAND_DISPLAY {}",
            f.desktop,
            f.session,
            if f.wayland { "set" } else { "unset" }
        )],
    );
    rows(&mut out, "compositor", std::slice::from_ref(&f.compositor));
    let protocols = match &f.protocols {
        Ok(list) => {
            let width = list.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
            list.iter()
                .map(|(n, on)| format!("{n:<width$}  {}", yes_no(*on)))
                .collect()
        }
        Err(e) => vec![format!("unknown ({e})")],
    };
    rows(&mut out, "protocols", &protocols);
    rows(
        &mut out,
        "d-bus",
        &[
            format!("org.kde.KWin.ScreenShot2        {}", yes_no(f.kwin)),
            format!("org.freedesktop.portal.Desktop  {}", yes_no(f.portal)),
        ],
    );
    let width = f.tools.iter().map(|t| t.name.len()).max().unwrap_or(0);
    let tools: Vec<String> = f
        .tools
        .iter()
        .map(|t| match (&t.path, &t.version) {
            (None, _) => format!("{:<width$}  missing", t.name),
            (Some(p), Some(v)) => format!("{:<width$}  {v} ({p})", t.name),
            (Some(p), None) => format!("{:<width$}  found ({p})", t.name),
        })
        .collect();
    rows(&mut out, "tools", &tools);
    rows(&mut out, "daemon", &[daemon_line(f)]);
    rows(&mut out, "service", std::slice::from_ref(&f.service));
    let shown = f.log.len();
    rows(
        &mut out,
        "log",
        &[if shown == 0 {
            format!("{} (empty)", f.log_path)
        } else {
            format!("{} (last {shown} lines)", f.log_path)
        }],
    );
    for l in &f.log {
        out.push_str(&l.replace("```", "'''"));
        out.push('\n');
    }
    out.push_str("```\n");
    out
}

// ---- collecting

fn find_on_path(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn output_of(path: &Path, arg: &str) -> Option<String> {
    let mut child = Command::new(path)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    let text = if out.stdout.iter().any(|b| !b.is_ascii_whitespace()) {
        out.stdout
    } else {
        out.stderr
    };
    Some(String::from_utf8_lossy(&text).into_owned())
}

fn tool(name: &str, flag: Option<&str>) -> Tool {
    let path = find_on_path(name);
    let version = match (&path, flag) {
        (Some(p), Some(flag)) => output_of(p, flag).and_then(|o| version_line(name, &o)),
        _ => None,
    };
    Tool {
        name: name.to_owned(),
        path: path.map(|p| p.display().to_string()),
        version,
    }
}

fn compositor_name() -> String {
    let backend = format!("{:?}", compositor::detect().backend()).to_lowercase();
    let target = setup::detect(&|key| std::env::var(key).ok())
        .map_or_else(|| "none".to_owned(), |t| setup::snippet(t).name.to_owned());
    format!("{backend} backend, setup target: {target}")
}

pub fn collect() -> Facts {
    let env = |key: &str| {
        std::env::var(key)
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "(unset)".to_owned())
    };
    let home = dirs::home_dir();
    let exe = std::env::current_exe().and_then(std::fs::canonicalize);
    let portal = kwin::bus()
        .ok()
        .and_then(|b| kwin::owner(&b, "org.freedesktop.portal.Desktop"))
        .is_some();
    Facts {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        install: exe.map_or_else(
            |_| "unknown".to_owned(),
            |p| install_kind(&p, home.as_deref()),
        ),
        desktop: env("XDG_CURRENT_DESKTOP"),
        session: env("XDG_SESSION_TYPE"),
        wayland: std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
        compositor: compositor_name(),
        protocols: capture::offered(&PROTOCOLS)
            .map(|list| list.into_iter().map(|(n, on)| (n.to_owned(), on)).collect())
            .map_err(|e| format!("{e:#}")),
        kwin: kwin::present(),
        portal,
        tools: TOOLS.iter().map(|(name, flag)| tool(name, *flag)).collect(),
        daemon: ipc::send(&ipc::Command::Ping)
            .ok()
            .filter(|r| r.ok)
            .map(|r| r.version),
        service: service::summary(),
        log_path: log::path().map_or_else(|| "unknown".to_owned(), |p| p.display().to_string()),
        log: log::tail(LOG_LINES),
    }
}

pub fn run() -> String {
    let home = dirs::home_dir().map(|h| h.display().to_string());
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok();
    redact(&render(&collect()), home.as_deref(), user.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_kinds() {
        let home = Path::new("/home/u");
        let kind = |p: &str| install_kind(Path::new(p), Some(home));
        assert!(kind("/nix/store/abc-screepy-0.1.8/bin/.screepy-wrapped").starts_with("Nix ("));
        assert!(kind("/usr/bin/screepy").starts_with("distribution package ("));
        assert!(kind("/usr/local/bin/screepy").starts_with("manual install ("));
        assert!(kind("/home/u/.cargo/bin/screepy").starts_with("cargo install ("));
        assert!(kind("/home/u/src/screepy/target/release/screepy").starts_with("source build ("));
        assert!(kind("/home/u/.local/bin/screepy").starts_with("manual install ("));
    }

    #[test]
    fn version_lines_are_short() {
        assert_eq!(
            version_line(
                "ffmpeg",
                "ffmpeg version 7.1.1 Copyright (c) 2000-2025 the FFmpeg\nbuilt"
            ),
            Some("7.1.1".into())
        );
        assert_eq!(
            version_line("tesseract", "\ntesseract 5.5.0\n leptonica-1.85"),
            Some("5.5.0".into())
        );
        assert_eq!(version_line("zbarimg", "0.23.93\n"), Some("0.23.93".into()));
        assert_eq!(
            version_line("wl-copy", "wl-clipboard 2.2.1\n"),
            Some("wl-clipboard 2.2.1".into())
        );
        assert_eq!(
            version_line("notify-send", "/run/sw/bin/notify-send 0.8.9\n"),
            Some("0.8.9".into())
        );
        assert_eq!(version_line("grim", "  \n"), None);
        assert_eq!(
            version_line("x", &"y".repeat(200)).map(|v| v.len()),
            Some(60)
        );
    }

    #[test]
    fn redacts_home_and_user_names() {
        let r = |t: &str| redact(t, Some("/home/sam"), Some("sam"));
        assert_eq!(
            r("cannot write /home/sam/Pictures/a.png"),
            "cannot write ~/Pictures/a.png"
        );
        assert_eq!(r("exe /home/sam"), "exe ~");
        assert_eq!(
            r("/home/samuel/x and /home/other/y"),
            "/home/USER/x and /home/USER/y"
        );
        assert_eq!(
            r("/etc/profiles/per-user/sam/bin/ffmpeg"),
            "/etc/profiles/per-user/USER/bin/ffmpeg"
        );
        assert_eq!(r("/run/user/1000/bus"), "/run/user/1000/bus");
        assert_eq!(r("/usr/bin/samba sam do"), "/usr/bin/samba sam do");
        assert_eq!(r("ls /home/ now"), "ls /home/ now");
        assert_eq!(
            redact("/var/home/ann/x", Some("/var/home/ann"), Some("ann")),
            "~/x"
        );
        assert_eq!(redact("/home/a/x", None, None), "/home/USER/x");
        assert_eq!(redact("/data/a/x", Some("/"), Some("a")), "/data/a/x");
    }

    fn facts() -> Facts {
        Facts {
            version: "0.1.8".into(),
            install: "distribution package (/usr/bin/screepy)".into(),
            desktop: "KDE".into(),
            session: "wayland".into(),
            wayland: true,
            compositor: "kwin backend, setup target: KDE Plasma".into(),
            protocols: Ok(vec![
                ("ext_image_copy_capture_manager_v1".into(), false),
                ("zwlr_layer_shell_v1".into(), true),
            ]),
            kwin: true,
            portal: false,
            tools: vec![
                Tool {
                    name: "ffmpeg".into(),
                    path: Some("/usr/bin/ffmpeg".into()),
                    version: Some("7.1".into()),
                },
                Tool {
                    name: "grim".into(),
                    path: Some("/usr/bin/grim".into()),
                    version: None,
                },
                Tool {
                    name: "wf-recorder".into(),
                    path: None,
                    version: None,
                },
            ],
            daemon: Some("0.1.8".into()),
            service: "unit not installed, enabled: disabled, active: inactive".into(),
            log_path: "/home/u/.local/state/screepy/screepy.log".into(),
            log: vec![
                "2026-01-02 03:04:05 error daemon[7]: grim failed ```".into(),
                "2026-01-02 03:04:06 info  daemon[7]: stopped".into(),
            ],
        }
    }

    #[test]
    fn report_is_one_fenced_block() {
        let text = render(&facts());
        assert!(text.starts_with("```text\nscreepy      0.1.8\n"));
        assert!(text.ends_with("daemon[7]: stopped\n```\n"));
        assert_eq!(text.matches("```").count(), 2);
        assert!(text.contains("install      distribution package (/usr/bin/screepy)\n"));
        assert!(text.contains(
            "session      XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY set\n"
        ));
        assert!(text.contains("protocols    ext_image_copy_capture_manager_v1  no\n"));
        assert!(text.contains("             zwlr_layer_shell_v1                yes\n"));
        assert!(text.contains("d-bus        org.kde.KWin.ScreenShot2        yes\n"));
        assert!(text.contains("             org.freedesktop.portal.Desktop  no\n"));
        assert!(text.contains("tools        ffmpeg       7.1 (/usr/bin/ffmpeg)\n"));
        assert!(text.contains("             grim         found (/usr/bin/grim)\n"));
        assert!(text.contains("             wf-recorder  missing\n"));
        assert!(text.contains("daemon       running (0.1.8)\n"));
        assert!(text.contains("(last 2 lines)\n"));
        assert!(text.contains("grim failed '''\n"));
    }

    #[test]
    fn report_flags_a_daemon_from_another_version() {
        let older = Facts {
            daemon: Some(String::new()),
            ..facts()
        };
        assert!(
            render(&older).contains(
                "daemon       running (an older version; restart it with `screepy quit`)\n"
            )
        );
        let other = Facts {
            daemon: Some("0.1.7".into()),
            ..facts()
        };
        assert!(
            render(&other)
                .contains("daemon       running (0.1.7; restart it with `screepy quit`)\n")
        );
    }

    #[test]
    fn report_without_a_session_or_log() {
        let f = Facts {
            protocols: Err("no wayland connection".into()),
            log: Vec::new(),
            wayland: false,
            daemon: None,
            ..facts()
        };
        let text = render(&f);
        assert!(text.contains("protocols    unknown (no wayland connection)\n"));
        assert!(text.contains("WAYLAND_DISPLAY unset\n"));
        assert!(text.contains("daemon       not running\n"));
        assert!(text.contains("screepy.log (empty)\n```\n"));
    }
}
