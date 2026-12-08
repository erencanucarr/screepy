use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};

use super::{Command, Reply, VERSION, socket_path};

fn connect() -> Option<UnixStream> {
    UnixStream::connect(socket_path()).ok()
}

fn spawn_daemon() -> Result<UnixStream> {
    let exe = std::env::current_exe().context("cannot locate the screepy binary")?;
    Process::new(exe)
        .arg("daemon")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot start the screepy daemon")?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if let Some(s) = connect() {
            return Ok(s);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Err(anyhow!("the screepy daemon did not start"))
}

pub fn send(cmd: &Command) -> Result<Reply> {
    let mut stream = match connect() {
        Some(s) => s,
        None if !cmd.starts_daemon() => {
            return Err(anyhow!("the screepy daemon is not running"));
        }
        None => spawn_daemon()?,
    };
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut line = serde_json::to_string(cmd)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    if answer.trim().is_empty() {
        return Ok(Reply::ok());
    }
    Ok(serde_json::from_str(answer.trim())?)
}

// ---- stale daemon

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stale {
    Unversioned,
    Version(String),
}

pub fn stale(cmd: &Command, reply: &Reply, own: &str) -> Option<Stale> {
    if matches!(cmd, Command::Quit) || reply.version == own {
        None
    } else if reply.version.is_empty() {
        Some(Stale::Unversioned)
    } else {
        Some(Stale::Version(reply.version.clone()))
    }
}

pub fn stale_message(stale: &Stale, own: &str, service: bool) -> String {
    let from = match stale {
        Stale::Unversioned => "an older version".to_owned(),
        Stale::Version(v) => format!("screepy {v}"),
    };
    let fix = if service {
        "run `systemctl --user restart screepy` to start this version"
    } else {
        "run `screepy quit` so the next command starts this version"
    };
    format!("the running daemon is from {from}, not screepy {own}; {fix}")
}

pub fn warn_if_stale(cmd: &Command, reply: &Reply) {
    if let Some(found) = stale(cmd, reply, VERSION) {
        let message = stale_message(&found, VERSION, crate::service::active());
        crate::log_warn!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(version: &str) -> Reply {
        Reply {
            ok: true,
            error: String::new(),
            version: version.to_owned(),
        }
    }

    #[test]
    fn matching_daemons_are_not_stale() {
        assert_eq!(stale(&Command::Screen, &reply("0.2.0"), "0.2.0"), None);
        assert_eq!(stale(&Command::Screen, &Reply::ok(), VERSION), None);
    }

    #[test]
    fn other_versions_are_stale() {
        assert_eq!(
            stale(&Command::Screen, &reply("0.1.9"), "0.2.0"),
            Some(Stale::Version("0.1.9".into()))
        );
        assert_eq!(
            stale(&Command::Ping, &reply("0.3.0"), "0.2.0"),
            Some(Stale::Version("0.3.0".into()))
        );
        assert_eq!(
            stale(&Command::Screen, &reply(""), "0.2.0"),
            Some(Stale::Unversioned)
        );
        let failed = Reply {
            ok: false,
            ..reply("")
        };
        assert_eq!(
            stale(&Command::Reload, &failed, "0.2.0"),
            Some(Stale::Unversioned)
        );
    }

    #[test]
    fn quit_never_warns() {
        assert_eq!(stale(&Command::Quit, &reply(""), "0.2.0"), None);
        assert_eq!(stale(&Command::Quit, &reply("0.1.9"), "0.2.0"), None);
    }

    #[test]
    fn message_names_the_fix() {
        assert_eq!(
            stale_message(&Stale::Unversioned, "0.2.0", false),
            "the running daemon is from an older version, not screepy 0.2.0; \
run `screepy quit` so the next command starts this version"
        );
        assert_eq!(
            stale_message(&Stale::Version("0.1.9".into()), "0.2.0", true),
            "the running daemon is from screepy 0.1.9, not screepy 0.2.0; \
run `systemctl --user restart screepy` to start this version"
        );
    }
}
