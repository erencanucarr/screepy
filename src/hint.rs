use std::io::{ErrorKind, IsTerminal};
use std::path::Path;

use crate::cli::Action;
use crate::ipc::{Command, Invocation};

pub const TIP: &str = "screepy: tip: bind this to a key instead of running it from a terminal. \
Run 'screepy setup' for your compositor's config.";

const MARKER: &str = "keybind-tip-shown";

pub fn should_show(action: &Action, terminal: bool, seen: bool) -> bool {
    terminal
        && !seen
        && matches!(
            action,
            Action::Run(Invocation::Send(
                Command::Open { .. } | Command::Screen | Command::ScreenAll
            ))
        )
}

pub fn seen(dir: &Path) -> bool {
    match std::fs::symlink_metadata(dir.join(MARKER)) {
        Ok(_) => true,
        Err(e) => e.kind() != ErrorKind::NotFound,
    }
}

pub fn mark(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(MARKER))
        .map(drop)
}

pub fn maybe_show(action: &Action) {
    if !should_show(action, std::io::stderr().is_terminal(), false) {
        return;
    }
    let Some(dir) = crate::files::state_dir() else {
        return;
    };
    if seen(&dir) {
        return;
    }
    eprintln!("{TIP}");
    let _ = mark(&dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shot::Kind;
    use clap_complete::Shell;

    fn send(cmd: Command) -> Action {
        Action::Run(Invocation::Send(cmd))
    }

    #[test]
    fn only_capture_commands_in_a_terminal_before_the_marker() {
        for kind in [
            Kind::Photo,
            Kind::Scroll,
            Kind::Video,
            Kind::Gif,
            Kind::Text,
            Kind::Qr,
        ] {
            assert!(should_show(
                &send(Command::Open { kind, mode: None }),
                true,
                false
            ));
            assert!(!should_show(
                &send(Command::Open { kind, mode: None }),
                false,
                false
            ));
            assert!(!should_show(
                &send(Command::Open { kind, mode: None }),
                true,
                true
            ));
        }
        assert!(should_show(&send(Command::Screen), true, false));
        assert!(!should_show(&send(Command::Screen), false, false));
        assert!(!should_show(&send(Command::Screen), true, true));
        for cmd in [
            Command::Ping,
            Command::Quit,
            Command::Stop,
            Command::Cancel,
            Command::Reload,
        ] {
            assert!(!should_show(&send(cmd), true, false));
        }
        assert!(!should_show(&Action::Run(Invocation::Daemon), true, false));
        assert!(!should_show(&Action::Run(Invocation::Help), true, false));
        assert!(!should_show(&Action::Completions(Shell::Zsh), true, false));
        assert!(!should_show(&Action::Manpage(None), true, false));
    }

    #[test]
    fn marker_round_trip() {
        let base = std::env::temp_dir().join(format!("screepy-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("state").join("screepy");
        assert!(!seen(&dir));
        mark(&dir).unwrap();
        assert!(seen(&dir));
        mark(&dir).unwrap();
        assert!(seen(&dir));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn unwritable_dir_fails_without_panicking() {
        let base = std::env::temp_dir().join(format!("screepy-hint-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let blocker = base.join("file");
        std::fs::write(&blocker, b"").unwrap();
        let dir = blocker.join("screepy");
        assert!(mark(&dir).is_err());
        assert!(seen(&dir));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
