use std::fs::{File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageEncoder, RgbaImage};

use crate::config::{Config, Folder};
use crate::i18n::Strings;

fn folder(
    base: Option<PathBuf>,
    fallback: &str,
    custom: Option<&str>,
    name: &str,
) -> Result<PathBuf> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let base = base
        .filter(|d| *d != home)
        .unwrap_or_else(|| home.join(fallback));
    let dir = custom
        .and_then(|value| Folder::parse(value).ok())
        .map_or_else(|| base.join(name), |f| f.under(&home, &base));
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

pub fn pictures(config: &Config, t: &Strings) -> Result<PathBuf> {
    folder(
        dirs::picture_dir(),
        "Pictures",
        config.folders.pictures.as_deref(),
        t.pictures_dir,
    )
}

pub fn videos(config: &Config, t: &Strings) -> Result<PathBuf> {
    folder(
        dirs::video_dir(),
        "Videos",
        config.folders.videos.as_deref(),
        t.videos_dir,
    )
}

pub fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("cannot create {}", dir.display())),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    let uid = rustix::process::getuid().as_raw();
    if !meta.file_type().is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        anyhow::bail!("{} is not a private directory", dir.display());
    }
    Ok(())
}

fn find_runtime_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let uid = rustix::process::getuid().as_raw();
    let dir = std::env::temp_dir().join(format!("screepy-{uid}"));
    private_dir(&dir)?;
    Ok(dir)
}

pub fn ensure_runtime_dir() -> Result<PathBuf> {
    static DIR: std::sync::OnceLock<std::result::Result<PathBuf, String>> =
        std::sync::OnceLock::new();
    DIR.get_or_init(|| find_runtime_dir().map_err(|e| format!("{e:#}")))
        .clone()
        .map_err(anyhow::Error::msg)
}

pub fn runtime_dir() -> PathBuf {
    ensure_runtime_dir().unwrap_or_else(|_| PathBuf::from("/nonexistent/screepy"))
}

pub fn state_dir() -> Option<PathBuf> {
    dirs::state_dir().map(|d| d.join("screepy"))
}

pub fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}

pub fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn candidates(dir: &Path, stem: &str, ext: &str) -> impl Iterator<Item = PathBuf> {
    let first = dir.join(format!("{stem}.{ext}"));
    let rest = (2u32..).map(move |i| dir.join(format!("{stem}-{i}.{ext}")));
    std::iter::once(first).chain(rest)
}

pub fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    candidates(dir, stem, ext)
        .take(10_000)
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!("{stem}.{ext}")))
}

pub fn reserve(dir: &Path, stem: &str, ext: &str) -> Result<PathBuf> {
    for p in candidates(dir, stem, ext).take(10_000) {
        match OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).with_context(|| format!("cannot write {}", p.display())),
        }
    }
    bail!("no free file name in {}", dir.display())
}

fn temp_name(path: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{n}.part", std::process::id()));
    path.with_file_name(name)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = temp_name(path);
    let written = File::create(&tmp)
        .with_context(|| format!("cannot write {}", tmp.display()))
        .and_then(|f| {
            let mut f = BufWriter::new(f);
            f.write_all(bytes)?;
            f.flush()?;
            Ok(())
        })
        .and_then(|()| Ok(std::fs::rename(&tmp, path)?));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

pub fn encode_png(img: &RgbaImage) -> Result<Vec<u8>> {
    let rgb = DynamicImage::ImageRgba8(img.clone()).into_rgb8();
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )?;
    Ok(out)
}

pub fn write_png(path: &Path, img: &RgbaImage) -> Result<Vec<u8>> {
    let bytes = encode_png(img)?;
    write_atomic(path, &bytes)?;
    Ok(bytes)
}

pub fn file_uri(path: &Path) -> String {
    let mut s = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_escapes() {
        assert_eq!(
            file_uri(Path::new("/a b/ç.png")),
            "file:///a%20b/%C3%A7.png"
        );
    }

    #[test]
    fn reserve_never_hands_out_a_name_twice() {
        let dir = std::env::temp_dir().join(format!("screepy-reserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = reserve(&dir, "shot", "png").unwrap();
        let b = reserve(&dir, "shot", "png").unwrap();
        assert_eq!(a, dir.join("shot.png"));
        assert_eq!(b, dir.join("shot-2.png"));
        assert_eq!(unique(&dir, "shot", "png"), dir.join("shot-3.png"));
        write_atomic(&a, b"data").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"data");
        assert_ne!(temp_name(&a), temp_name(&a));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn private_dir_rejects_open_modes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("screepy-priv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        private_dir(&dir).unwrap();
        private_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(private_dir(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        let link = dir.with_extension("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(std::env::temp_dir(), &link).unwrap();
        assert!(private_dir(&link).is_err());
        std::fs::remove_file(&link).unwrap();
    }

    #[test]
    fn png_is_opaque_rgb() {
        let img = RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 0]));
        let bytes = encode_png(&img).unwrap();
        let back = image::load_from_memory(&bytes).unwrap();
        assert_eq!(back.color(), image::ColorType::Rgb8);
        assert_eq!(back.to_rgb8().get_pixel(2, 1).0, [10, 20, 30]);
    }
}
