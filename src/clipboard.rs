use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use rustix::event::{PollFd, PollFlags};
use wl_clipboard_rs::copy::{self, MimeType, Options, Source};
use wl_clipboard_rs::paste;

use crate::files::{self, file_uri};

const PASSWORD_HINT: &str = "x-kde-passwordManagerHint";
const READ_TIMEOUT: Duration = Duration::from_secs(2);

// ---- copy

pub fn serve(bytes: Vec<u8>, mime: &str, sensitive: bool) -> Result<()> {
    let mut opts = Options::new();
    opts.foreground(true);
    opts.sensitive(sensitive);
    let mime = match mime {
        "text/plain;charset=utf-8" => MimeType::Text,
        m => MimeType::Specific(m.to_owned()),
    };
    opts.copy(Source::Bytes(bytes.into_boxed_slice()), mime)?;
    Ok(())
}

fn put(bytes: Vec<u8>, mime: &str, sensitive: bool) -> Result<()> {
    put_with(bytes, mime, sensitive, Stdio::inherit())
}

fn put_with(bytes: Vec<u8>, mime: &str, sensitive: bool, errors: Stdio) -> Result<()> {
    let exe = std::env::current_exe().context("cannot locate the screepy binary")?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve-clipboard").arg(mime);
    if sensitive {
        cmd.arg("--sensitive");
    }
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(errors)
        .spawn()
        .context("cannot start the clipboard helper")?;
    let written = child
        .stdin
        .take()
        .context("no pipe to the clipboard helper")
        .and_then(|mut pipe| Ok(pipe.write_all(&bytes)?));
    std::thread::Builder::new()
        .name("screepy-clip-wait".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    written
}

pub fn copy_png(bytes: Vec<u8>) -> Result<()> {
    put(bytes, "image/png", false)
}

pub fn copy_png_detached(bytes: Vec<u8>) -> Result<()> {
    put_with(bytes, "image/png", false, Stdio::null())
}

pub fn copy_text(text: &str) -> Result<()> {
    put(text.as_bytes().to_vec(), "text/plain;charset=utf-8", false)
}

pub fn copy_secret(text: &str) -> Result<()> {
    put(text.as_bytes().to_vec(), "text/plain;charset=utf-8", true)
}

pub fn copy_file(path: &Path) -> Result<()> {
    put(file_uri(path).into_bytes(), "text/uri-list", false)
}

pub fn mime_for(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "text/uri-list",
    }
}

pub fn copy_path(path: &Path) -> Result<()> {
    match mime_for(path) {
        "text/uri-list" => copy_file(path),
        mime => put(std::fs::read(path)?, mime, false),
    }
}

// ---- reading

fn with_timeout<T: Send + 'static>(job: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(job());
    });
    rx.recv_timeout(READ_TIMEOUT).ok().flatten()
}

fn offered_types() -> Vec<String> {
    with_timeout(|| {
        paste::get_mime_types_ordered(paste::ClipboardType::Regular, paste::Seat::Unspecified).ok()
    })
    .unwrap_or_default()
}

fn read_clip(mime: &str) -> Option<Vec<u8>> {
    let (pipe, _) = paste::get_contents(
        paste::ClipboardType::Regular,
        paste::Seat::Unspecified,
        paste::MimeType::Specific(mime),
    )
    .ok()?;
    read_until(pipe, Instant::now() + READ_TIMEOUT)
}

fn read_until(pipe: impl Read + AsFd, deadline: Instant) -> Option<Vec<u8>> {
    let mut pipe = pipe;
    let flags = rustix::fs::fcntl_getfl(&pipe).ok()?;
    rustix::fs::fcntl_setfl(&pipe, flags | rustix::fs::OFlags::NONBLOCK).ok()?;
    let mut data = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => return Some(data),
            Ok(n) => data.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                let timeout = rustix::event::Timespec {
                    tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                    tv_nsec: i64::from(left.subsec_nanos()),
                };
                let mut fds = [PollFd::new(&pipe, PollFlags::IN)];
                match rustix::event::poll(&mut fds, Some(&timeout)) {
                    Ok(_) | Err(rustix::io::Errno::INTR) => {}
                    Err(_) => return None,
                }
            }
            Err(_) => return None,
        }
    }
}

pub fn pick_type(types: &[String]) -> Option<&str> {
    if types.iter().any(|t| t == PASSWORD_HINT) {
        return None;
    }
    let rules: [&dyn Fn(&str) -> bool; 7] = [
        &|t| t == "image/png",
        &|t| t.starts_with("image/"),
        &|t| t == "text/uri-list",
        &|t| t == "text/plain;charset=utf-8",
        &|t| t == "UTF8_STRING",
        &|t| t == "text/plain",
        &|t| t.contains('/'),
    ];
    rules
        .iter()
        .find_map(|rule| types.iter().find(|t| rule(t)))
        .map(String::as_str)
}

pub fn same_content(mime: &str, current: &[u8], ours: &[u8]) -> bool {
    if mime == "text/uri-list" {
        String::from_utf8_lossy(current).trim() == String::from_utf8_lossy(ours).trim()
    } else {
        current == ours
    }
}

// ---- snapshot and restore

fn clip_dir() -> PathBuf {
    files::runtime_dir().join("screepy-clip")
}

fn write_snapshot(
    dir: &Path,
    prev: Option<(&str, &[u8])>,
    ours_mime: &str,
    ours: &[u8],
) -> Result<()> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    let (t, data) = prev.unwrap_or(("", &[]));
    std::fs::write(dir.join("type"), t)?;
    std::fs::write(dir.join("data"), data)?;
    std::fs::write(dir.join("ours.type"), ours_mime)?;
    std::fs::write(dir.join("ours"), ours)?;
    Ok(())
}

pub fn snapshot(ours_mime: &str, ours: &[u8]) {
    let types = offered_types();
    let prev = pick_type(&types).and_then(|t| read_clip(t).map(|d| (t.to_owned(), d)));
    let dir = clip_dir();
    let fresh = dir.with_extension("new");
    let written = write_snapshot(
        &fresh,
        prev.as_ref().map(|(t, d)| (t.as_str(), d.as_slice())),
        ours_mime,
        ours,
    )
    .and_then(|()| {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&fresh, &dir)?;
        Ok(())
    });
    if let Err(e) = written {
        eprintln!("screepy: clipboard snapshot: {e:#}");
        let _ = std::fs::remove_dir_all(&fresh);
    }
}

pub fn restore_now() {
    let dir = clip_dir();
    let Ok(ours_mime) = std::fs::read_to_string(dir.join("ours.type")) else {
        return;
    };
    let ours = std::fs::read(dir.join("ours")).unwrap_or_default();
    let holds_ours = read_clip(&ours_mime).is_some_and(|cur| same_content(&ours_mime, &cur, &ours));
    if holds_ours {
        let prev = std::fs::read_to_string(dir.join("type")).unwrap_or_default();
        let result = if prev.is_empty() {
            copy::clear(copy::ClipboardType::Regular, copy::Seat::All).map_err(anyhow::Error::from)
        } else {
            std::fs::read(dir.join("data"))
                .map_err(anyhow::Error::from)
                .and_then(|data| put(data, &prev, false))
        };
        if let Err(e) = result {
            eprintln!("screepy: clipboard restore: {e:#}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

pub fn restore() {
    std::thread::spawn(restore_now);
}

pub fn discard(paths: Vec<PathBuf>) {
    std::thread::spawn(move || {
        restore_now();
        for p in paths {
            let _ = std::fs::remove_file(p);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn picks_preferred_type() {
        assert_eq!(
            pick_type(&v(&["text/plain", "image/jpeg", "image/png"])),
            Some("image/png")
        );
        assert_eq!(
            pick_type(&v(&["TEXT", "text/plain", "text/plain;charset=utf-8"])),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(
            pick_type(&v(&["text/html", "text/uri-list"])),
            Some("text/uri-list")
        );
        assert_eq!(pick_type(&v(&["STRING", "text/html"])), Some("text/html"));
        assert_eq!(pick_type(&v(&["STRING"])), None);
        assert_eq!(pick_type(&v(&[])), None);
    }

    #[test]
    fn skips_password_managers() {
        assert_eq!(
            pick_type(&v(&["text/plain", "x-kde-passwordManagerHint"])),
            None
        );
    }

    #[test]
    fn uri_lists_compare_trimmed() {
        assert!(same_content(
            "text/uri-list",
            b"file:///a.mp4\r\n",
            b"file:///a.mp4"
        ));
        assert!(!same_content("image/png", b"ab ", b"ab"));
    }

    #[test]
    fn mime_by_extension() {
        assert_eq!(mime_for(Path::new("/a/b.PNG")), "image/png");
        assert_eq!(mime_for(Path::new("/a/b.jpeg")), "image/jpeg");
        assert_eq!(mime_for(Path::new("/a/b.mp4")), "text/uri-list");
        assert_eq!(mime_for(Path::new("/a/b")), "text/uri-list");
    }

    #[test]
    fn pipe_reads_end_at_the_deadline() {
        let (r, mut w) = std::io::pipe().unwrap();
        w.write_all(b"abc").unwrap();
        drop(w);
        assert_eq!(
            read_until(r, Instant::now() + READ_TIMEOUT).unwrap(),
            b"abc"
        );
        let (r, w) = std::io::pipe().unwrap();
        let t0 = Instant::now();
        assert!(read_until(r, t0 + Duration::from_millis(50)).is_none());
        assert!(t0.elapsed() < Duration::from_secs(1));
        drop(w);
    }

    #[test]
    fn snapshot_files_round_trip() {
        let dir = std::env::temp_dir().join(format!("screepy-clip-test-{}", std::process::id()));
        write_snapshot(&dir, Some(("text/plain", b"hi")), "image/png", b"png").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("type")).unwrap(),
            "text/plain"
        );
        assert_eq!(std::fs::read(dir.join("ours")).unwrap(), b"png");
        write_snapshot(&dir, None, "text/uri-list", b"file:///x").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("type")).unwrap(), "");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
