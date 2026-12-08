use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;

use crate::ipc;

pub const UNIT: &str = "screepy.service";

const MARK: &str = "# Written by `screepy service enable`; `screepy service disable` removes it.";

const SYSTEM_DIRS: [&str; 3] = [
    "/etc/systemd/user",
    "/usr/local/lib/systemd/user",
    "/usr/lib/systemd/user",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Step {
    Enable,
    Disable,
    Status,
}

pub fn unit_text(exe: &Path) -> String {
    format!(
        "{MARK}
[Unit]
Description=screepy screenshot daemon
Documentation=man:screepy(1)
PartOf=graphical-session.target
After=graphical-session.target
ConditionEnvironment=WAYLAND_DISPLAY

[Service]
ExecStart=\"{}\" daemon
Restart=on-failure
RestartSec=2

[Install]
WantedBy=graphical-session.target
",
        exe.display()
    )
}

pub fn written_by_us(text: &str) -> bool {
    text.lines().next() == Some(MARK)
}

fn user_unit() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("systemd/user")
        .join(UNIT)
}

fn installed_unit() -> Option<PathBuf> {
    std::iter::once(user_unit())
        .chain(SYSTEM_DIRS.iter().map(|d| Path::new(d).join(UNIT)))
        .find(|p| p.exists())
}

fn systemctl(args: &[&str]) -> Result<(bool, String)> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| crate::tools::spawn_error("systemctl", e))?;
    let text = String::from_utf8_lossy(
        if out.status.success() || !out.stdout.trim_ascii().is_empty() {
            &out.stdout
        } else {
            &out.stderr
        },
    )
    .trim()
    .to_owned();
    Ok((out.status.success(), text))
}

fn state(args: &[&str]) -> String {
    systemctl(args).map_or_else(|_| "unknown".into(), |(_, s)| s)
}

fn session_hints() -> Vec<String> {
    let mut out = Vec::new();
    let env = systemctl(&["show-environment"])
        .map(|(_, s)| s)
        .unwrap_or_default();
    if !env.lines().any(|l| l.starts_with("WAYLAND_DISPLAY=")) {
        out.push(
            "The systemd user manager doesn't know WAYLAND_DISPLAY, so the service won't start. \
Add `systemctl --user import-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP` (or \
`dbus-update-activation-environment --systemd --all`) to your compositor's startup."
                .into(),
        );
    }
    if state(&["is-active", "graphical-session.target"]) != "active" {
        out.push(
            "graphical-session.target isn't active, so the service won't start at login by itself. \
Sessions started with uwsm or a compositor's systemd integration activate it. Until then \
screepy keeps starting on the first capture."
                .into(),
        );
    }
    out
}

fn enable() -> Result<String> {
    let mut report = Vec::new();
    if installed_unit().is_none() {
        let exe = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .context("cannot find the screepy executable")?;
        if exe.starts_with("/nix/store") {
            bail!(
                "on Nix, run the daemon with the Home Manager option \
programs.screepy.systemd.enable (on by default) instead"
            );
        }
        let path = user_unit();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        std::fs::write(&path, unit_text(&exe))
            .with_context(|| format!("cannot write {}", path.display()))?;
        report.push(format!("Wrote {}", path.display()));
    }
    let _ = ipc::send(&ipc::Command::Quit);
    systemctl(&["daemon-reload"])?;
    let (ok, msg) = systemctl(&["enable", "--now", UNIT])?;
    if !ok {
        bail!("systemctl --user enable --now {UNIT} failed: {msg}");
    }
    let hints = session_hints();
    if state(&["is-active", UNIT]) == "active" && hints.is_empty() {
        report.push(format!(
            "Enabled {UNIT}: the daemon is running and starts with your graphical session."
        ));
    } else {
        report.push(format!("Enabled {UNIT}, but it can't run yet:"));
    }
    report.extend(hints);
    report.push("Undo with `screepy service disable`.".into());
    Ok(report.join("\n") + "\n")
}

fn disable() -> Result<String> {
    let mut report = Vec::new();
    let (ok, msg) = systemctl(&["disable", "--now", UNIT])?;
    if !ok && !msg.contains("not exist") && !msg.contains("not loaded") {
        bail!("systemctl --user disable --now {UNIT} failed: {msg}");
    }
    let path = user_unit();
    if std::fs::read_to_string(&path).is_ok_and(|t| written_by_us(&t)) {
        std::fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
        systemctl(&["daemon-reload"])?;
        report.push(format!("Removed {}", path.display()));
    }
    report.push(format!(
        "Disabled {UNIT}: screepy starts on the first capture again."
    ));
    Ok(report.join("\n") + "\n")
}

fn status() -> String {
    let unit = installed_unit().map_or_else(|| "not installed".into(), |p| p.display().to_string());
    let mut out = format!(
        "unit:    {unit}\nenabled: {}\nactive:  {}\n",
        state(&["is-enabled", UNIT]),
        state(&["is-active", UNIT])
    );
    for hint in session_hints() {
        out.push_str(&format!("\n{hint}\n"));
    }
    out
}

pub fn active() -> bool {
    state(&["is-active", UNIT]) == "active"
}

pub fn summary() -> String {
    let unit = installed_unit().map_or_else(
        || "unit not installed".to_owned(),
        |p| format!("unit {}", p.display()),
    );
    let word = |args: &[&str]| {
        let s = state(args);
        let first = s.lines().next().unwrap_or_default().trim();
        if first.is_empty() || first.contains(char::is_whitespace) {
            "unknown".to_owned()
        } else {
            first.to_owned()
        }
    };
    format!(
        "{unit}, enabled: {}, active: {}",
        word(&["is-enabled", UNIT]),
        word(&["is-active", UNIT])
    )
}

pub fn run(step: Step) -> Result<String> {
    match step {
        Step::Enable => enable(),
        Step::Disable => disable(),
        Step::Status => Ok(status()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_runs_the_given_binary() {
        let text = unit_text(Path::new("/opt/screepy dir/screepy"));
        assert!(written_by_us(&text));
        assert!(text.contains("ExecStart=\"/opt/screepy dir/screepy\" daemon\n"));
        assert!(text.contains("WantedBy=graphical-session.target"));
        assert!(text.contains("ConditionEnvironment=WAYLAND_DISPLAY"));
    }

    #[test]
    fn foreign_units_are_left_alone() {
        assert!(!written_by_us("[Unit]\nDescription=screepy\n"));
        assert!(!written_by_us(""));
    }

    #[test]
    fn packaged_unit_matches_the_generated_one() {
        let packaged = include_str!("../packaging/screepy.service");
        let generated = unit_text(Path::new("/usr/bin/screepy"));
        let body = |t: &str| {
            t.lines()
                .filter(|l| !l.starts_with('#'))
                .map(|l| l.replace("\"/usr/bin/screepy\"", "/usr/bin/screepy"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(body(packaged), body(&generated));
    }
}
