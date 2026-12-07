use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};

pub const FILE: &str = "screepy.log";
pub const OLD: &str = "screepy.log.1";
pub const MAX_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_LINES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
}

impl Level {
    pub fn word(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
        }
    }
}

#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => {
        $crate::log::write($crate::log::Level::Error, format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {
        $crate::log::write($crate::log::Level::Warn, format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => {
        $crate::log::write($crate::log::Level::Info, format_args!($($arg)*))
    };
}

// ---- writing

static ROLE: OnceLock<&'static str> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

pub fn init(role: &'static str) {
    let _ = ROLE.set(role);
}

pub fn dir() -> Option<PathBuf> {
    crate::files::state_dir()
}

pub fn path() -> Option<PathBuf> {
    dir().map(|d| d.join(FILE))
}

pub fn line(stamp: &str, level: Level, role: &str, pid: u32, message: &str) -> String {
    let flat = message
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    format!("{stamp} {:<5} {role}[{pid}]: {flat}\n", level.word())
}

pub fn prepare_dir(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() || meta.uid() != rustix::process::getuid().as_raw() {
        return Err(std::io::Error::other("the log directory is not ours"));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn rotate(dir: &Path, incoming: u64, max: u64) -> std::io::Result<bool> {
    let file = dir.join(FILE);
    let len = match std::fs::symlink_metadata(&file) {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if len == 0 || len + incoming <= max {
        return Ok(false);
    }
    std::fs::rename(&file, dir.join(OLD))?;
    Ok(true)
}

pub fn append(dir: &Path, text: &str, max: u64) -> std::io::Result<()> {
    prepare_dir(dir)?;
    rotate(dir, text.len() as u64, max)?;
    let nofollow = rustix::fs::OFlags::NOFOLLOW.bits();
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(i32::try_from(nofollow).unwrap_or(0))
        .open(dir.join(FILE))?;
    let meta = file.metadata()?;
    if meta.mode() & 0o077 != 0 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(text.as_bytes())
}

pub fn record(level: Level, message: &str) {
    if cfg!(test) {
        return;
    }
    let Some(dir) = dir() else {
        return;
    };
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let role = ROLE.get().copied().unwrap_or("cli");
    let text = line(&stamp, level, role, std::process::id(), message);
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = append(&dir, &text, MAX_BYTES);
}

pub fn write(level: Level, args: fmt::Arguments<'_>) {
    let message = args.to_string();
    eprintln!("screepy: {message}");
    record(level, &message);
}

// ---- reading

pub fn last_lines(text: &str, n: usize) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

fn read_lossy(file: &Path) -> String {
    std::fs::read(file)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

pub fn tail_in(dir: &Path, n: usize) -> Vec<String> {
    let now = read_lossy(&dir.join(FILE));
    let mut out: Vec<String> = Vec::new();
    if now.lines().count() < n {
        let old = read_lossy(&dir.join(OLD));
        let missing = n - now.lines().count();
        out.extend(last_lines(&old, missing).into_iter().map(str::to_owned));
    }
    out.extend(last_lines(&now, n).into_iter().map(str::to_owned));
    out
}

pub fn tail(n: usize) -> Vec<String> {
    dir().map(|d| tail_in(&d, n)).unwrap_or_default()
}

fn follow(file: &Path) -> Result<()> {
    let mut out = std::io::stdout().lock();
    let mut open: Option<(File, u64)> = None;
    let mut at = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    loop {
        let meta = std::fs::metadata(file).ok();
        let ino = meta.as_ref().map(MetadataExt::ino);
        if open.as_ref().map(|(_, i)| *i) != ino {
            if open.is_some() {
                at = 0;
            }
            open = match (File::open(file), ino) {
                (Ok(f), Some(i)) => Some((f, i)),
                _ => None,
            };
        }
        if let (Some((f, _)), Some(meta)) = (open.as_mut(), meta) {
            if meta.len() < at {
                at = 0;
            }
            if meta.len() > at {
                f.seek(SeekFrom::Start(at))?;
                let mut fresh = Vec::new();
                f.take(meta.len() - at).read_to_end(&mut fresh)?;
                at += fresh.len() as u64;
                out.write_all(&fresh)?;
                out.flush()?;
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Show { lines: usize, follow: bool },
    Path,
    Report,
}

pub fn run(request: Request) -> Result<()> {
    let file = path().ok_or_else(|| anyhow!("cannot find the state directory"))?;
    match request {
        Request::Path => println!("{}", file.display()),
        Request::Report => print!("{}", crate::report::run()),
        Request::Show { lines, follow: on } => {
            let recent = tail(lines);
            if recent.is_empty() && !on {
                eprintln!("screepy: the log is empty ({})", file.display());
            }
            let mut out = std::io::stdout().lock();
            for l in recent {
                writeln!(out, "{l}").context("cannot write to standard output")?;
            }
            out.flush().context("cannot write to standard output")?;
            drop(out);
            if on {
                follow(&file)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("screepy-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn lines_have_stamp_level_and_role() {
        assert_eq!(
            line(
                "2026-01-02 03:04:05",
                Level::Error,
                "daemon",
                42,
                "grim failed"
            ),
            "2026-01-02 03:04:05 error daemon[42]: grim failed\n"
        );
        assert_eq!(
            line("s", Level::Warn, "cli", 1, "one\n  two\n\nthree\n"),
            "s warn  cli[1]: one |   two | three\n"
        );
        assert!(line("s", Level::Info, "cli", 1, "x").starts_with("s info  cli[1]: x"));
    }

    #[test]
    fn directory_and_file_are_private() {
        let dir = scratch("modes").join("state").join("screepy");
        append(&dir, "first\n", MAX_BYTES).unwrap();
        append(&dir, "second\n", MAX_BYTES).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(FILE)), 0o600);
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            "first\nsecond\n"
        );
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(dir.join(FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
        append(&dir, "third\n", MAX_BYTES).unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(FILE)), 0o600);
        let _ = std::fs::remove_dir_all(scratch("modes"));
    }

    #[test]
    fn rotates_once_the_cap_is_reached() {
        let dir = scratch("rotate");
        append(&dir, "aaaaaaaaa\n", 25).unwrap();
        append(&dir, "bbbbbbbbb\n", 25).unwrap();
        assert!(!dir.join(OLD).exists());
        append(&dir, "ccccccccc\n", 25).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(OLD)).unwrap(),
            "aaaaaaaaa\nbbbbbbbbb\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            "ccccccccc\n"
        );
        append(&dir, "ddddddddd\n", 25).unwrap();
        append(&dir, "eeeeeeeee\n", 25).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(OLD)).unwrap(),
            "ccccccccc\nddddddddd\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            "eeeeeeeee\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_line_still_lands_in_an_empty_file() {
        let dir = scratch("big");
        append(&dir, "0123456789\n", 4).unwrap();
        assert!(!dir.join(OLD).exists());
        assert!(rotate(&dir, 1, 4).unwrap());
        assert!(!rotate(&dir, 1, 4).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_spans_the_rotated_file() {
        let dir = scratch("tail");
        prepare_dir(&dir).unwrap();
        std::fs::write(dir.join(OLD), "o1\no2\no3\n").unwrap();
        std::fs::write(dir.join(FILE), "n1\nn2\n").unwrap();
        assert_eq!(tail_in(&dir, 1), ["n2"]);
        assert_eq!(tail_in(&dir, 2), ["n1", "n2"]);
        assert_eq!(tail_in(&dir, 4), ["o2", "o3", "n1", "n2"]);
        assert_eq!(tail_in(&dir, 99).len(), 5);
        assert!(tail_in(&scratch("none"), 5).is_empty());
        assert_eq!(last_lines("a\nb\nc", 2), ["b", "c"]);
        assert!(last_lines("a", 0).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
