use std::fmt;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use gtk4::gio::prelude::*;
use gtk4::{gio, glib};
use image::RgbaImage;
use rustix::event::{PollFd, PollFlags};
use wayland_client::protocol::{wl_output::Transform, wl_shm::Format};

use super::{DESKTOP_KEY, SCREENSHOT, bus, portal};
use crate::capture::pixels::{Layout, crop_upright, to_rgba};
use crate::geom::PixelRect;

// ---- errors

#[derive(Debug)]
pub struct Denied;

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KWin does not authorize screepy to use {SCREENSHOT}")
    }
}

impl std::error::Error for Denied {}

pub fn is_denied(remote: &str) -> bool {
    remote == "org.kde.KWin.ScreenShot2.Error.NoAuthorized"
        || remote == "org.freedesktop.DBus.Error.AccessDenied"
}

pub fn denied_help(exe: &str) -> String {
    format!(
        "KWin refused {SCREENSHOT}: before KWin 6.8 it only serves programs whose desktop \
file has {DESKTOP_KEY}={SCREENSHOT} and an Exec line with the full path of the binary \
({exe}). Install screepy.desktop from the package into /usr/share/applications or \
~/.local/share/applications, then run kbuildsycoca6 or log in again."
    )
}

// ---- pixel formats

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub bgr: bool,
    pub alpha: bool,
    pub premultiplied: bool,
}

pub fn pixels(qimage_format: u32) -> Option<Pixels> {
    let p = |bgr, alpha, premultiplied| Pixels {
        bgr,
        alpha,
        premultiplied,
    };
    match qimage_format {
        4 => Some(p(true, false, false)),
        5 => Some(p(true, true, false)),
        6 => Some(p(true, true, true)),
        16 => Some(p(false, false, false)),
        17 => Some(p(false, true, false)),
        18 => Some(p(false, true, true)),
        _ => None,
    }
}

pub struct Raw {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixels: Pixels,
}

impl Raw {
    pub fn layout(&self) -> Layout {
        Layout {
            format: if self.pixels.bgr {
                Format::Xrgb8888
            } else {
                Format::Xbgr8888
            },
            width: self.width,
            height: self.height,
            stride: self.stride,
            y_invert: false,
        }
    }

    pub fn opaque(&self) -> Result<RgbaImage> {
        to_rgba(&self.data, &self.layout())
    }

    pub fn with_alpha(&self) -> Result<RgbaImage> {
        let (w, h, stride) = (
            self.width as usize,
            self.height as usize,
            self.stride as usize,
        );
        if h == 0 || stride < w * 4 || self.data.len() < stride * (h - 1) + w * 4 {
            bail!("short frame buffer");
        }
        let p = self.pixels;
        let mut out = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            let line = &self.data[row * stride..row * stride + w * 4];
            for px in line.as_chunks::<4>().0 {
                let (r, g, b) = if p.bgr {
                    (px[2], px[1], px[0])
                } else {
                    (px[0], px[1], px[2])
                };
                let a = if p.alpha { px[3] } else { 255 };
                if p.premultiplied && a != 0 && a != 255 {
                    let un = |c: u8| {
                        ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
                    };
                    out.extend_from_slice(&[un(r), un(g), un(b), a]);
                } else {
                    out.extend_from_slice(&[r, g, b, a]);
                }
            }
        }
        RgbaImage::from_raw(self.width, self.height, out).ok_or_else(|| anyhow!("bad frame size"))
    }
}

// ---- ScreenShot2

const READ_WAIT: Duration = Duration::from_secs(5);

fn read_pipe(file: &mut File, len: usize) -> Result<Vec<u8>> {
    let mut data = vec![0u8; len];
    let mut at = 0;
    let deadline = Instant::now() + READ_WAIT;
    while at < len {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("KWin did not send the screenshot in time");
        }
        let timeout = rustix::event::Timespec {
            tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(left.subsec_nanos()),
        };
        let ready = {
            let mut fds = [PollFd::new(&*file, PollFlags::IN | PollFlags::ERR)];
            match rustix::event::poll(&mut fds, Some(&timeout)) {
                Ok(n) => n > 0,
                Err(rustix::io::Errno::INTR) => false,
                Err(e) => return Err(e.into()),
            }
        };
        if !ready {
            continue;
        }
        match file.read(&mut data[at..]) {
            Ok(0) => bail!("KWin closed the screenshot pipe early"),
            Ok(n) => at += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(data)
}

fn field(results: &glib::VariantDict, key: &str) -> Result<u32> {
    results
        .lookup_value(key, None)
        .and_then(|v| v.get::<u32>())
        .ok_or_else(|| anyhow!("KWin's screenshot reply lacks {key}"))
}

fn capture(method: &str, target: &str, options: &[(&str, bool)]) -> Result<Raw> {
    let bus = bus()?;
    let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
    let fds = gio::UnixFDList::new();
    fds.append(writer.as_fd())
        .map_err(|e| anyhow!("cannot pass the pipe: {}", e.message()))?;
    drop(writer);
    let opts = glib::VariantDict::new(None);
    for (key, value) in options {
        opts.insert_value(key, &value.to_variant());
    }
    let params = glib::Variant::tuple_from_iter([
        target.to_variant(),
        opts.end(),
        glib::variant::Handle(0).to_variant(),
    ]);
    let reply = bus.call_with_unix_fd_list_sync(
        Some(SCREENSHOT),
        "/org/kde/KWin/ScreenShot2",
        SCREENSHOT,
        method,
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        Some(&fds),
        gio::Cancellable::NONE,
    );
    drop(fds);
    let (reply, _) = reply.map_err(|e| {
        let remote = gio::DBusError::remote_error(&e);
        if remote.as_deref().is_some_and(is_denied) {
            anyhow::Error::new(Denied)
        } else {
            anyhow!("KWin {method} failed: {}", e.message())
        }
    })?;
    let results = glib::VariantDict::new(reply.try_child_value(0).as_ref());
    let (width, height, stride) = (
        field(&results, "width")?,
        field(&results, "height")?,
        field(&results, "stride")?,
    );
    let format = field(&results, "format")?;
    let pixels = pixels(format).ok_or_else(|| anyhow!("unsupported KWin image format {format}"))?;
    if width == 0 || height == 0 || stride < width.saturating_mul(4) {
        bail!("KWin sent an empty screenshot");
    }
    let mut file = File::from(reader);
    let data = read_pipe(&mut file, stride as usize * height as usize)?;
    Ok(Raw {
        data,
        width,
        height,
        stride,
        pixels,
    })
}

fn screen(output: &str, cursor: bool) -> Result<Raw> {
    capture(
        "CaptureScreen",
        output,
        &[
            ("native-resolution", true),
            ("include-cursor", cursor),
            ("hide-caller-windows", false),
        ],
    )
}

pub fn unwrapped(exe: &Path) -> PathBuf {
    let inner = exe
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix('.'))
        .and_then(|n| n.strip_suffix("-wrapped"))
        .filter(|n| !n.is_empty());
    match inner {
        Some(name) => exe.with_file_name(name),
        None => exe.to_owned(),
    }
}

fn exe() -> String {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map(|p| unwrapped(&p).display().to_string())
        .unwrap_or_else(|_| "screepy".to_owned())
}

pub fn grab_screen(output: &str) -> Result<RgbaImage> {
    match screen(output, false) {
        Ok(raw) => raw.opaque(),
        Err(e) if e.is::<Denied>() => portal::grab(output).map_err(|p| {
            anyhow!(
                "{} The Screenshot portal fallback failed too: {p:#}",
                denied_help(&exe())
            )
        }),
        Err(e) => Err(e),
    }
}

pub fn grab_window(id: &str) -> Result<RgbaImage> {
    let raw = capture(
        "CaptureWindow",
        id,
        &[
            ("native-resolution", true),
            ("include-cursor", false),
            ("include-decoration", true),
            ("include-shadow", false),
        ],
    )
    .map_err(|e| {
        if e.is::<Denied>() {
            anyhow!("{}", denied_help(&exe()))
        } else {
            e
        }
    })?;
    raw.with_alpha()
}

// ---- recording

pub struct Stream {
    output: String,
    cursor: bool,
    size: (u32, u32),
    cost: Duration,
}

impl Stream {
    pub fn open(output: &str, cursor: bool) -> Result<Self> {
        if !super::present() {
            bail!("KWin's screenshot service is not running");
        }
        Ok(Self {
            output: output.to_owned(),
            cursor,
            size: (0, 0),
            cost: Duration::ZERO,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn next(
        &mut self,
        deadline: Instant,
        crop: Option<PixelRect>,
    ) -> Result<Option<RgbaImage>> {
        if self.size != (0, 0) {
            let start = deadline.checked_sub(self.cost).unwrap_or(deadline);
            std::thread::sleep(start.saturating_duration_since(Instant::now()));
        }
        let began = Instant::now();
        let raw = screen(&self.output, self.cursor).map_err(|e| {
            if e.is::<Denied>() {
                anyhow!("{}", denied_help(&exe()))
            } else {
                e
            }
        })?;
        let img = crop_upright(&raw.data, &raw.layout(), Transform::Normal, crop)?;
        self.size = (raw.width, raw.height);
        self.cost = began.elapsed();
        Ok(Some(img))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(format: u32, data: &[u8]) -> Raw {
        Raw {
            data: data.to_vec(),
            width: 1,
            height: 2,
            stride: 8,
            pixels: pixels(format).unwrap(),
        }
    }

    #[test]
    fn maps_qimage_formats() {
        assert!(pixels(4).is_some_and(|p| p.bgr && !p.alpha));
        assert!(pixels(6).is_some_and(|p| p.bgr && p.alpha && p.premultiplied));
        assert!(pixels(17).is_some_and(|p| !p.bgr && p.alpha && !p.premultiplied));
        assert!(pixels(18).is_some_and(|p| !p.bgr && p.premultiplied));
        assert_eq!(pixels(3), None);
        assert_eq!(pixels(0), None);
    }

    #[test]
    fn screens_are_opaque_and_follow_the_stride() {
        let data = [10, 20, 30, 0, 9, 9, 9, 9, 1, 2, 3, 128, 9, 9, 9, 9];
        let bgr = raw(6, &data).opaque().unwrap();
        assert_eq!(bgr.get_pixel(0, 0).0, [30, 20, 10, 255]);
        assert_eq!(bgr.get_pixel(0, 1).0, [3, 2, 1, 255]);
        let rgb = raw(18, &data).opaque().unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn windows_keep_alpha_unpremultiplied() {
        let data = [64, 32, 16, 128, 9, 9, 9, 9, 0, 0, 0, 0, 9, 9, 9, 9];
        let img = raw(6, &data).with_alpha().unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [32, 64, 128, 128]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 0, 0, 0]);
        let straight = raw(5, &data).with_alpha().unwrap();
        assert_eq!(straight.get_pixel(0, 0).0, [16, 32, 64, 128]);
        let opaque = raw(4, &data).with_alpha().unwrap();
        assert_eq!(opaque.get_pixel(0, 0).0, [16, 32, 64, 255]);
        assert!(raw(6, &data[..9]).with_alpha().is_err());
    }

    #[test]
    fn nix_wrappers_are_named_like_kwin_does() {
        assert_eq!(
            unwrapped(Path::new("/nix/store/x-screepy/bin/.screepy-wrapped")),
            PathBuf::from("/nix/store/x-screepy/bin/screepy")
        );
        assert_eq!(
            unwrapped(Path::new("/usr/bin/screepy")),
            PathBuf::from("/usr/bin/screepy")
        );
        assert_eq!(
            unwrapped(Path::new("/usr/bin/.-wrapped")),
            PathBuf::from("/usr/bin/.-wrapped")
        );
    }

    #[test]
    fn recognises_the_authorization_error() {
        assert!(is_denied("org.kde.KWin.ScreenShot2.Error.NoAuthorized"));
        assert!(!is_denied("org.kde.KWin.ScreenShot2.Error.InvalidScreen"));
        let help = denied_help("/usr/bin/screepy");
        assert!(help.contains("X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2"));
        assert!(help.contains("/usr/bin/screepy"));
    }
}
