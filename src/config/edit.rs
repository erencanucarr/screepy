use std::ffi::OsStr;
use std::io::{ErrorKind, IsTerminal, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::Config;
use super::check::{Diagnostic, check, has_errors};
use super::template::template;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Edit,
    Check,
    Path,
}

pub const FALLBACKS: [&str; 3] = ["nano", "vim", "vi"];
pub const STORE: &str = "/nix/store";
pub const DRAFT: &str = "config.toml.edit";

const QUICK: Duration = Duration::from_secs(1);

const NO_EDITOR: &str = "No editor found. Set $EDITOR, or install nano or vim.";

const RETURNED_AT_ONCE: &str = "The editor returned immediately. If it opens in a separate \
window, set EDITOR to wait for it, for example \"code --wait\".";

const RESUME: &str = "A previous unsaved edit exists. Continue it, or start over? [C/s]";

// ---- pure parts

pub fn resolve_editor(
    visual: Option<&str>,
    editor: Option<&str>,
    on_path: impl Fn(&str) -> bool,
) -> Option<String> {
    [visual, editor]
        .into_iter()
        .flatten()
        .find(|v| !v.trim().is_empty())
        .or_else(|| FALLBACKS.into_iter().find(|name| on_path(name)))
        .map(str::to_owned)
}

pub fn on_path(name: &str, path: Option<&OsStr>) -> bool {
    path.is_some_and(|path| {
        std::env::split_paths(path).any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

pub fn editor_command(editor: &str, file: &Path) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(file);
    cmd
}

pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

pub fn managed(path: &Path, store: &Path) -> bool {
    let link = std::fs::read_link(path).ok().map(|to| match path.parent() {
        Some(dir) if to.is_relative() => dir.join(to),
        _ => to,
    });
    let inside = |p: PathBuf| p.starts_with(store);
    link.is_some_and(inside)
        || std::fs::canonicalize(path).is_ok_and(inside)
        || path
            .parent()
            .and_then(|dir| std::fs::canonicalize(dir).ok())
            .is_some_and(inside)
}

pub fn managed_message(shown: &str) -> String {
    format!(
        "{shown} is managed by Home Manager. Change programs.screepy.settings in your Home \
Manager configuration and switch. To check the current file, run: screepy config check"
    )
}

pub fn report(shown: &str, found: &[Diagnostic]) -> String {
    let mut out = format!("{shown}:\n");
    for d in found {
        out.push_str(&format!("  {d}\n"));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Edit,
    Save,
    Discard,
}

pub fn question(errors: bool) -> &'static str {
    if errors {
        "Edit again or discard? [E/d]"
    } else {
        "Edit again, save anyway or discard? [E/s/d]"
    }
}

pub fn choice(answer: &str, errors: bool) -> Option<Choice> {
    match answer.trim().to_ascii_lowercase().as_str() {
        "" | "e" | "edit" => Some(Choice::Edit),
        "s" | "save" if !errors => Some(Choice::Save),
        "d" | "discard" => Some(Choice::Discard),
        _ => None,
    }
}

pub fn resume(answer: &str) -> Option<bool> {
    match answer.trim().to_ascii_lowercase().as_str() {
        "" | "c" | "continue" => Some(true),
        "s" | "start" | "start over" => Some(false),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Typed(char),
    Erase,
    Enter,
    Abort,
    Ignored,
}

pub fn key(byte: u8, empty: bool) -> Key {
    match byte {
        3 => Key::Abort,
        4 if empty => Key::Abort,
        b'\r' | b'\n' => Key::Enter,
        8 | 0x7f if !empty => Key::Erase,
        0x20..=0x7e => Key::Typed(char::from(byte)),
        _ => Key::Ignored,
    }
}

// ---- terminal

enum Answer {
    Line(String),
    Gone,
}

struct Cooked<'a> {
    fd: &'a std::io::Stdin,
    saved: rustix::termios::Termios,
}

impl Drop for Cooked<'_> {
    fn drop(&mut self) {
        let _ =
            rustix::termios::tcsetattr(self.fd, rustix::termios::OptionalActions::Now, &self.saved);
    }
}

fn read_byte(fd: &std::io::Stdin) -> Option<u8> {
    let mut byte = [0u8; 1];
    loop {
        match rustix::io::read(fd, &mut byte[..]) {
            Ok(0) => return None,
            Ok(_) => return Some(byte[0]),
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return None,
        }
    }
}

fn ask(prompt: &str) -> Answer {
    use rustix::termios::{LocalModes, OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
    let mut err = std::io::stderr();
    let _ = write!(err, "{prompt} ");
    let _ = err.flush();
    let stdin = std::io::stdin();
    let Ok(saved) = tcgetattr(&stdin) else {
        let mut line = String::new();
        return match stdin.read_line(&mut line) {
            Ok(n) if n > 0 => Answer::Line(line),
            _ => Answer::Gone,
        };
    };
    let mut raw = saved.clone();
    raw.local_modes
        .remove(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG);
    raw.special_codes[SpecialCodeIndex::VMIN] = 1;
    raw.special_codes[SpecialCodeIndex::VTIME] = 0;
    let _ = tcsetattr(&stdin, OptionalActions::Now, &raw);
    let _restore = Cooked { fd: &stdin, saved };
    let mut line = String::new();
    loop {
        let Some(byte) = read_byte(&stdin) else {
            let _ = writeln!(err);
            return Answer::Gone;
        };
        match key(byte, line.is_empty()) {
            Key::Typed(c) => {
                line.push(c);
                let _ = write!(err, "{c}");
            }
            Key::Erase => {
                line.pop();
                let _ = write!(err, "\u{8} \u{8}");
            }
            Key::Enter => {
                let _ = writeln!(err);
                return Answer::Line(line);
            }
            Key::Abort => {
                let _ = writeln!(err);
                return Answer::Gone;
            }
            Key::Ignored => {}
        }
        let _ = err.flush();
    }
}

fn ask_until<T>(prompt: &str, read: impl Fn(&str) -> Option<T>) -> Option<T> {
    loop {
        match ask(prompt) {
            Answer::Line(line) => {
                if let Some(value) = read(&line) {
                    return Some(value);
                }
            }
            Answer::Gone => return None,
        }
    }
}

// ---- editor

struct Deaf {
    int: libc::sighandler_t,
    quit: libc::sighandler_t,
}

impl Deaf {
    fn new() -> Self {
        unsafe {
            Self {
                int: libc::signal(libc::SIGINT, libc::SIG_IGN),
                quit: libc::signal(libc::SIGQUIT, libc::SIG_IGN),
            }
        }
    }
}

impl Drop for Deaf {
    fn drop(&mut self) {
        unsafe {
            libc::signal(libc::SIGINT, self.int);
            libc::signal(libc::SIGQUIT, self.quit);
        }
    }
}

fn launch(editor: &str, file: &Path) -> std::io::Result<ExitStatus> {
    let mut cmd = editor_command(editor, file);
    let listen = || {
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
        }
        Ok(())
    };
    unsafe {
        cmd.pre_exec(listen);
    }
    let _deaf = Deaf::new();
    cmd.status()
}

// ---- files

fn io_error(e: rustix::io::Errno) -> std::io::Error {
    std::io::Error::from(e)
}

fn writable(path: &Path) -> Result<()> {
    rustix::fs::access(path, rustix::fs::Access::WRITE_OK)
        .map_err(|e| anyhow::anyhow!("cannot write {}: {}", path.display(), io_error(e)))
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let fail = || format!("cannot write {}", path.display());
    let _ = std::fs::remove_file(path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(fail)?;
    file.write_all(text.as_bytes()).with_context(fail)
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn target_of(path: &Path) -> PathBuf {
    if !path.is_symlink() {
        return path.to_owned();
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| match std::fs::read_link(path) {
        Ok(to) if to.is_relative() => path.parent().map_or(to.clone(), |dir| dir.join(&to)),
        Ok(to) => to,
        Err(_) => path.to_owned(),
    })
}

// ---- commands

fn check_file(path: &Path, shown: &str) -> ExitCode {
    let text = match read_optional(path) {
        Ok(Some(text)) => text,
        Ok(None) => {
            println!(
                "{shown} does not exist, so screepy uses its defaults. Create it with: screepy config"
            );
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("screepy: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    let found = check(&text);
    if found.is_empty() {
        println!("{shown} is valid.");
        return ExitCode::SUCCESS;
    }
    print!("{}", report(shown, &found));
    if has_errors(&found) {
        println!("screepy does not load this file until the errors are fixed.");
        ExitCode::FAILURE
    } else {
        println!("Warnings only: screepy loads this file.");
        ExitCode::SUCCESS
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reload {
    Watched,
    Told,
    Refused(String),
    Absent,
}

pub fn saved(shown: &str, reload: Reload) -> String {
    match reload {
        Reload::Watched => format!("Saved {shown}. The daemon reloads it automatically."),
        Reload::Told => format!(
            "Saved {shown}. It is a link, so the running daemon was told to reload it, and it did."
        ),
        Reload::Refused(why) => format!(
            "Saved {shown}. It is a link, so the running daemon was told to reload it, but it \
could not: {why}"
        ),
        Reload::Absent => format!(
            "Saved {shown}. It is a link and no daemon is running; the next one to start reads it."
        ),
    }
}

fn reload_for(path: &Path) -> Reload {
    if !path.is_symlink() {
        return Reload::Watched;
    }
    match crate::ipc::send(&crate::ipc::Command::Reload) {
        Ok(reply) if reply.ok => Reload::Told,
        Ok(reply) => Reload::Refused(reply.error),
        Err(_) => Reload::Absent,
    }
}

fn kept(draft: &str) {
    eprintln!("Your edit is kept in {draft}. Run `screepy config` to continue it.");
}

fn edit_file(path: &Path, shown: &str, home: Option<&Path>) -> Result<ExitCode> {
    if managed(path, Path::new(STORE)) {
        eprintln!("{}", managed_message(shown));
        return Ok(ExitCode::FAILURE);
    }
    let target = target_of(path);
    let dir = target
        .parent()
        .map(Path::to_owned)
        .unwrap_or_else(|| PathBuf::from("."));
    if dir.exists() {
        writable(&dir)?;
    }
    let original = read_optional(&target)?;
    let permissions = match original {
        Some(_) => {
            writable(&target)?;
            std::fs::metadata(&target).ok().map(|m| m.permissions())
        }
        None => None,
    };
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    let search = std::env::var_os("PATH");
    let Some(editor) = resolve_editor(visual.as_deref(), editor.as_deref(), |name| {
        on_path(name, search.as_deref())
    }) else {
        eprintln!("{NO_EDITOR}\nThe configuration file is {}", path.display());
        return Ok(ExitCode::FAILURE);
    };
    let base = original.unwrap_or_else(|| {
        let t = crate::i18n::t();
        template(t.pictures_dir, t.videos_dir)
    });
    let draft = dir.join(DRAFT);
    let draft_shown = tilde(&draft, home);
    let tty = std::io::stdin().is_terminal();
    let mut resumed = false;
    if std::fs::symlink_metadata(&draft).is_ok() {
        resumed = if tty {
            match ask_until(RESUME, resume) {
                Some(answer) => answer,
                None => {
                    kept(&draft_shown);
                    return Ok(ExitCode::FAILURE);
                }
            }
        } else {
            eprintln!("Continuing the unsaved edit in {draft_shown}.");
            true
        };
    }
    let made_dir = !dir.exists();
    let forget = || {
        let _ = std::fs::remove_file(&draft);
        if made_dir {
            let _ = std::fs::remove_dir(&dir);
        }
    };
    if !resumed {
        std::fs::create_dir_all(&dir)
            .map_err(|e| anyhow::anyhow!("cannot write {}: {e}", dir.display()))?;
        write_private(&draft, &base)?;
    }
    let mut first = !resumed;
    loop {
        let started = Instant::now();
        let status = launch(&editor, &draft);
        let quick = started.elapsed() < QUICK;
        let text = std::fs::read_to_string(&draft)
            .with_context(|| format!("cannot read {}", draft.display()))?;
        let changed = text != base;
        let failure = match status {
            Ok(status) if status.success() => None,
            Ok(status) => Some(format!("The editor `{editor}` failed ({status}).")),
            Err(e) => Some(format!("cannot start the editor `{editor}`: {e}")),
        };
        if let Some(failure) = failure {
            eprintln!("{failure}");
            if changed {
                kept(&draft_shown);
            } else {
                forget();
            }
            return Ok(ExitCode::FAILURE);
        }
        if !changed {
            forget();
            if first && quick {
                eprintln!("{RETURNED_AT_ONCE}");
            }
            println!("No changes.");
            return Ok(ExitCode::SUCCESS);
        }
        first = false;
        let found = check(&text);
        let errors = has_errors(&found);
        if !found.is_empty() {
            eprint!("{}", report(shown, &found));
        }
        let decision = if found.is_empty() {
            Choice::Save
        } else if tty {
            match ask_until(question(errors), |answer| choice(answer, errors)) {
                Some(decision) => decision,
                None => {
                    kept(&draft_shown);
                    return Ok(ExitCode::FAILURE);
                }
            }
        } else if errors {
            kept(&draft_shown);
            return Ok(ExitCode::FAILURE);
        } else {
            Choice::Save
        };
        match decision {
            Choice::Edit => {}
            Choice::Discard => {
                forget();
                println!("Discarded the edit; {shown} is unchanged.");
                return Ok(if errors {
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                });
            }
            Choice::Save => {
                let fail = || format!("cannot write {}", target.display());
                if let Some(permissions) = permissions.clone() {
                    std::fs::set_permissions(&draft, permissions).with_context(fail)?;
                }
                std::fs::rename(&draft, &target).with_context(fail)?;
                println!("{}", saved(shown, reload_for(path)));
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
}

pub fn run(request: Request) -> ExitCode {
    let path = Config::path();
    let home = dirs::home_dir();
    let shown = tilde(&path, home.as_deref());
    match request {
        Request::Path => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Request::Check => check_file(&path, &shown),
        Request::Edit => edit_file(&path, &shown, home.as_deref()).unwrap_or_else(|e| {
            eprintln!("screepy: {e:#}");
            ExitCode::FAILURE
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::check::{Severity, Topic};

    #[test]
    fn visual_wins_then_editor_then_the_first_fallback() {
        let none = |_: &str| false;
        let all = |_: &str| true;
        assert_eq!(
            resolve_editor(Some("code --wait"), Some("nano"), all).as_deref(),
            Some("code --wait")
        );
        assert_eq!(
            resolve_editor(None, Some("nvim -u NONE"), all).as_deref(),
            Some("nvim -u NONE")
        );
        assert_eq!(
            resolve_editor(Some(""), Some("ed"), all).as_deref(),
            Some("ed")
        );
        assert_eq!(
            resolve_editor(Some("  "), Some(""), all).as_deref(),
            Some("nano")
        );
        assert_eq!(resolve_editor(None, None, all).as_deref(), Some("nano"));
        assert_eq!(
            resolve_editor(None, None, |n| n != "nano").as_deref(),
            Some("vim")
        );
        assert_eq!(
            resolve_editor(None, None, |n| n == "vi").as_deref(),
            Some("vi")
        );
        assert_eq!(resolve_editor(None, None, none), None);
        assert_eq!(resolve_editor(Some(""), Some(" "), none), None);
        assert_eq!(
            resolve_editor(Some("missing-editor"), None, none).as_deref(),
            Some("missing-editor")
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("screepy-config-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_executables_on_the_given_path_only() {
        let dir = scratch("path");
        let bin = dir.join("bin");
        let other = dir.join("other");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(bin.join("vim"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(bin.join("vim"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(bin.join("nano"), "not executable").unwrap();
        std::fs::set_permissions(bin.join("nano"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::create_dir_all(bin.join("vi")).unwrap();
        let search = std::env::join_paths([&other, &bin]).unwrap();
        assert!(on_path("vim", Some(&search)));
        assert!(!on_path("nano", Some(&search)));
        assert!(!on_path("vi", Some(&search)));
        assert!(!on_path("vim", Some(other.as_os_str())));
        assert!(!on_path("vim", None));
        let found = resolve_editor(None, None, |n| on_path(n, Some(&search)));
        assert_eq!(found.as_deref(), Some("vim"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editor_runs_through_the_shell_with_the_file_as_one_argument() {
        let file = Path::new("/home/sam/my config/screepy/config.toml.edit");
        let cmd = editor_command("code --wait", file);
        assert_eq!(cmd.get_program(), "sh");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            args,
            [
                OsStr::new("-c"),
                OsStr::new("code --wait \"$1\""),
                OsStr::new("sh"),
                file.as_os_str()
            ]
        );
        let dir = scratch("editor dir");
        let draft = dir.join("a b.toml");
        std::fs::write(&draft, "old\n").unwrap();
        let status = launch("printf '%s\\n' 'x = \"1 2\"' >", &draft).unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&draft).unwrap(), "x = \"1 2\"\n");
        assert!(!launch("exit 3 #", &draft).unwrap().success());
        assert!(
            !launch("screepy-test-no-such-editor 2>/dev/null", &draft)
                .unwrap()
                .success()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_are_shown_with_a_tilde() {
        let home = Path::new("/home/sam");
        let path = Path::new("/home/sam/.config/screepy/config.toml");
        assert_eq!(tilde(path, Some(home)), "~/.config/screepy/config.toml");
        assert_eq!(tilde(path, None), "/home/sam/.config/screepy/config.toml");
        assert_eq!(tilde(Path::new("/etc/x"), Some(home)), "/etc/x");
        assert_eq!(tilde(home, Some(home)), "~");
        assert_eq!(
            tilde(Path::new("/home/samuel/x"), Some(home)),
            "/home/samuel/x"
        );
    }

    #[test]
    fn a_link_into_the_store_is_managed() {
        let dir = scratch("store");
        let store = dir.join("nix/store");
        let generation = store.join("abc-home-manager-files/.config/screepy");
        std::fs::create_dir_all(&generation).unwrap();
        std::fs::write(generation.join("config.toml"), "[video]\nfps = 30\n").unwrap();
        let home = dir.join("home/sam/.config/screepy");
        std::fs::create_dir_all(&home).unwrap();
        let config = home.join("config.toml");
        assert!(!managed(&config, &store));
        std::fs::write(&config, "").unwrap();
        assert!(!managed(&config, &store));
        std::fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink(generation.join("config.toml"), &config).unwrap();
        assert!(managed(&config, &store));
        assert!(!managed(&config, &dir.join("elsewhere/store")));
        std::fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink(store.join("gone/config.toml"), &config).unwrap();
        assert!(managed(&config, &store));
        std::fs::remove_file(&config).unwrap();
        let dotfiles = dir.join("home/sam/dotfiles");
        std::fs::create_dir_all(&dotfiles).unwrap();
        std::fs::write(dotfiles.join("screepy.toml"), "").unwrap();
        std::os::unix::fs::symlink("../../dotfiles/screepy.toml", &config).unwrap();
        assert!(!managed(&config, &store));
        assert_eq!(
            target_of(&config),
            std::fs::canonicalize(dotfiles.join("screepy.toml")).unwrap()
        );
        std::fs::remove_file(&config).unwrap();
        std::os::unix::fs::symlink(dotfiles.join("screepy.toml"), dotfiles.join("hop")).unwrap();
        std::os::unix::fs::symlink(generation.join("config.toml"), dotfiles.join("deep")).unwrap();
        std::os::unix::fs::symlink(dotfiles.join("deep"), &config).unwrap();
        assert!(managed(&config, &store));
        let linked = dir.join("home/sam/linked");
        std::os::unix::fs::symlink(&generation, &linked).unwrap();
        assert!(managed(&linked.join("config.toml"), &store));
        assert!(managed(&linked.join("missing.toml"), &store));
        assert_eq!(target_of(&home.join("plain.toml")), home.join("plain.toml"));
        let message = managed_message("~/.config/screepy/config.toml");
        assert!(message.starts_with("~/.config/screepy/config.toml is managed by Home Manager."));
        assert!(message.contains("programs.screepy.settings"));
        assert!(message.ends_with("screepy config check"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_message_says_how_the_daemon_learns_of_it() {
        let shown = "~/.config/screepy/config.toml";
        assert_eq!(
            saved(shown, Reload::Watched),
            "Saved ~/.config/screepy/config.toml. The daemon reloads it automatically."
        );
        assert!(saved(shown, Reload::Told).ends_with("told to reload it, and it did."));
        assert!(saved(shown, Reload::Refused("bad file".into())).ends_with("could not: bad file"));
        assert!(saved(shown, Reload::Absent).contains("no daemon is running"));
        let dir = scratch("reload");
        std::fs::write(dir.join("plain.toml"), "").unwrap();
        assert_eq!(reload_for(&dir.join("plain.toml")), Reload::Watched);
        assert_eq!(reload_for(&dir.join("missing.toml")), Reload::Watched);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn answers_map_to_choices() {
        assert_eq!(choice("", false), Some(Choice::Edit));
        assert_eq!(choice("e\n", true), Some(Choice::Edit));
        assert_eq!(choice(" E ", true), Some(Choice::Edit));
        assert_eq!(choice("s", false), Some(Choice::Save));
        assert_eq!(choice("S\n", false), Some(Choice::Save));
        assert_eq!(choice("s", true), None);
        assert_eq!(choice("save", true), None);
        assert_eq!(choice("d", true), Some(Choice::Discard));
        assert_eq!(choice("Discard", false), Some(Choice::Discard));
        assert_eq!(choice("x", false), None);
        assert_eq!(question(true), "Edit again or discard? [E/d]");
        assert_eq!(
            question(false),
            "Edit again, save anyway or discard? [E/s/d]"
        );
        assert_eq!(resume(""), Some(true));
        assert_eq!(resume("C"), Some(true));
        assert_eq!(resume("s\n"), Some(false));
        assert_eq!(resume("q"), None);
    }

    #[test]
    fn prompt_keys() {
        assert_eq!(key(3, true), Key::Abort);
        assert_eq!(key(3, false), Key::Abort);
        assert_eq!(key(4, true), Key::Abort);
        assert_eq!(key(4, false), Key::Ignored);
        assert_eq!(key(b'\n', true), Key::Enter);
        assert_eq!(key(b'\r', false), Key::Enter);
        assert_eq!(key(0x7f, false), Key::Erase);
        assert_eq!(key(0x7f, true), Key::Ignored);
        assert_eq!(key(8, false), Key::Erase);
        assert_eq!(key(b's', true), Key::Typed('s'));
        assert_eq!(key(b' ', false), Key::Typed(' '));
        assert_eq!(key(0x1b, true), Key::Ignored);
        assert_eq!(key(0xc4, true), Key::Ignored);
    }

    #[test]
    fn report_lists_each_line_under_the_path() {
        let found = vec![
            Diagnostic {
                line: 12,
                column: 1,
                severity: Severity::Warning,
                topic: Topic::Unknown,
                message: "unknown key video.fsp (did you mean video.fps?)".into(),
            },
            Diagnostic {
                line: 18,
                column: 1,
                severity: Severity::Warning,
                topic: Topic::Range,
                message: "gif.fps = 99 is out of range 1..=50; 50 will be used".into(),
            },
        ];
        assert_eq!(
            report("~/.config/screepy/config.toml", &found),
            "~/.config/screepy/config.toml:\n  line 12: unknown key video.fsp (did you mean video.fps?)\n  line 18: gif.fps = 99 is out of range 1..=50; 50 will be used\n"
        );
    }
}
