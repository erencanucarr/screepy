use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use rustix::fs::FlockOperation;

use super::{Command, Reply, scratch, socket_path};

struct Owned {
    _lock: File,
    socket: PathBuf,
}

static OWNED: Mutex<Option<Owned>> = Mutex::new(None);

pub fn lock_path(socket: &Path) -> PathBuf {
    let mut name = socket.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

pub fn try_lock(socket: &Path) -> Result<Option<File>> {
    let path = lock_path(socket);
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    match rustix::fs::flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot lock {}", path.display())),
    }
}

fn clean_scratch(socket: &Path) {
    if let Some(dir) = socket.parent() {
        scratch::clean(dir, &lock_path(socket));
    }
}

pub fn listen<F>(handler: F) -> Result<()>
where
    F: Fn(Command) -> Reply + Clone + Send + 'static,
{
    let path = socket_path();
    let Some(lock) = try_lock(&path)? else {
        return Err(anyhow!("a screepy daemon is already running"));
    };
    if UnixStream::connect(&path).is_ok() {
        return Err(anyhow!("a screepy daemon is already running"));
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    clean_scratch(&path);
    if let Ok(mut slot) = OWNED.lock() {
        *slot = Some(Owned {
            _lock: lock,
            socket: path,
        });
    }
    std::thread::Builder::new()
        .name("screepy-ipc".into())
        .spawn(move || accept_loop(&listener, handler))?;
    Ok(())
}

// ---- accept loop

pub struct Backoff {
    delay: Duration,
    failures: u64,
}

impl Backoff {
    pub const FIRST: Duration = Duration::from_millis(10);
    pub const MAX: Duration = Duration::from_secs(1);

    pub fn new() -> Self {
        Self {
            delay: Duration::ZERO,
            failures: 0,
        }
    }

    pub fn fail(&mut self) -> (Duration, bool) {
        self.failures += 1;
        self.delay = if self.failures == 1 {
            Self::FIRST
        } else {
            (self.delay * 2).min(Self::MAX)
        };
        (self.delay, self.failures == 1)
    }

    pub fn ok(&mut self) -> u64 {
        self.delay = Duration::ZERO;
        std::mem::take(&mut self.failures)
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

fn accept_loop<F>(listener: &UnixListener, handler: F)
where
    F: Fn(Command) -> Reply + Clone + Send + 'static,
{
    let mut backoff = Backoff::new();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let failed = backoff.ok();
                if failed > 0 {
                    crate::log_info!("accepting connections again after {failed} errors");
                }
                let _ = serve(stream, handler.clone());
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                let (delay, first) = backoff.fail();
                if first {
                    crate::log_error!("cannot accept a connection: {e}");
                }
                std::thread::sleep(delay);
            }
        }
    }
}

fn serve<F>(stream: UnixStream, handler: F) -> Result<()>
where
    F: Fn(Command) -> Reply + Send + 'static,
{
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let reply = match serde_json::from_str::<Command>(line.trim()) {
        Ok(cmd) => {
            let (tx, rx) = mpsc::channel();
            gtk4::glib::MainContext::default().invoke(move || {
                let _ = tx.send(handler(cmd));
            });
            rx.recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| Reply::err("the daemon did not answer"))
        }
        Err(e) => Reply::err(format!("bad request: {e}")),
    };
    let mut out = serde_json::to_string(&reply)?;
    out.push('\n');
    (&stream).write_all(out.as_bytes())?;
    Ok(())
}

pub fn remove_socket() {
    let owned = OWNED.lock().ok().and_then(|mut slot| slot.take());
    if let Some(o) = owned {
        clean_scratch(&o.socket);
        let _ = std::fs::remove_file(&o.socket);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive() {
        let dir = std::env::temp_dir().join(format!("screepy-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s.sock");
        assert_eq!(lock_path(&sock), dir.join("s.sock.lock"));
        let first = try_lock(&sock).unwrap();
        assert!(first.is_some());
        assert!(try_lock(&sock).unwrap().is_none());
        drop(first);
        assert!(try_lock(&sock).unwrap().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn backoff_grows_and_resets() {
        let mut b = Backoff::new();
        assert_eq!(b.fail(), (Backoff::FIRST, true));
        assert_eq!(b.fail(), (Backoff::FIRST * 2, false));
        for _ in 0..20 {
            let (d, first) = b.fail();
            assert!(!first);
            assert!(d <= Backoff::MAX);
        }
        assert_eq!(b.fail().0, Backoff::MAX);
        assert_eq!(b.ok(), 23);
        assert_eq!(b.ok(), 0);
        assert_eq!(b.fail(), (Backoff::FIRST, true));
    }
}
