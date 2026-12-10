use std::fmt::{Display, Write as _};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, Local, TimeZone, Utc};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{DynamicImage, ImageEncoder, RgbImage, RgbaImage};

use crate::config::{Config, Folder, Format, Screenshot};
use crate::i18n::Strings;
use crate::shot::Kind;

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

// ---- names

pub const NAME_DEFAULT: &str = "%Y-%m-%d_%H-%M-%S";
pub const NAME_KIND: &str = "{kind}";
pub const NAME_KINDS: [Kind; 4] = [Kind::Photo, Kind::Scroll, Kind::Video, Kind::Gif];
pub const NAME_PATTERN_MAX: usize = 120;
pub const NAME_MAX: usize = 180;

pub fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Video => "video",
        Kind::Gif => "gif",
        Kind::Scroll => "scroll",
        Kind::Photo | Kind::Text | Kind::Qr => "screenshot",
    }
}

pub fn render_name<Tz: TimeZone>(
    pattern: &str,
    kind: Kind,
    at: &DateTime<Tz>,
) -> std::result::Result<String, &'static str>
where
    Tz::Offset: Display,
{
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err("it is empty");
    }
    if pattern.chars().count() > NAME_PATTERN_MAX {
        return Err("it is too long");
    }
    let filled = pattern.replace(NAME_KIND, kind_word(kind));
    let items: Vec<Item<'_>> = StrftimeItems::new(&filled).collect();
    if items.iter().any(|i| matches!(i, Item::Error)) {
        return Err("it has a % code that is not a date or time code (write %% for a plain %)");
    }
    let mut name = String::new();
    if write!(name, "{}", at.format_with_items(items.iter())).is_err() {
        return Err("its % codes cannot be filled in");
    }
    let name = name.trim();
    if name.is_empty() {
        return Err("the file name would be empty");
    }
    if name.contains('/') {
        return Err("the file name would contain `/`");
    }
    if name.chars().any(char::is_control) {
        return Err("the file name would contain control characters");
    }
    if name.chars().all(|c| c == '.') {
        return Err("the file name would be only dots");
    }
    if name.len() > NAME_MAX {
        return Err("the file name would be too long");
    }
    Ok(name.to_owned())
}

pub fn check_name(pattern: &str) -> std::result::Result<(), &'static str> {
    let at = DateTime::<Utc>::UNIX_EPOCH;
    for kind in NAME_KINDS {
        render_name(pattern, kind, &at)?;
    }
    Ok(())
}

pub fn name(config: &Config, kind: Kind) -> String {
    render_name(&config.folders.file_name, kind, &Local::now()).unwrap_or_else(|_| stamp())
}

pub fn stamp() -> String {
    Local::now().format(NAME_DEFAULT).to_string()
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

pub fn opaque(img: &RgbaImage) -> RgbImage {
    DynamicImage::ImageRgba8(img.clone()).into_rgb8()
}

pub fn encode_png(img: &RgbaImage) -> Result<Vec<u8>> {
    encode(&opaque(img), Format::Png, 100)
}

pub fn encode(rgb: &RgbImage, format: Format, quality: u32) -> Result<Vec<u8>> {
    let (w, h, px) = (rgb.width(), rgb.height(), rgb.as_raw());
    let color = image::ExtendedColorType::Rgb8;
    let mut out = Vec::new();
    match format {
        Format::Png => {
            PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
                .write_image(px, w, h, color)?;
        }
        Format::Jpeg => {
            let q = u8::try_from(quality.clamp(1, 100)).unwrap_or(90);
            JpegEncoder::new_with_quality(&mut out, q).write_image(px, w, h, color)?;
        }
        Format::Webp => WebPEncoder::new_lossless(&mut out).write_image(px, w, h, color)?,
    }
    Ok(out)
}

pub fn usable_format(format: Format, w: u32, h: u32) -> Format {
    if w.max(h) > format.largest_side() {
        Format::Png
    } else {
        format
    }
}

pub struct Encoded {
    pub format: Format,
    pub bytes: Vec<u8>,
}

impl Encoded {
    pub fn png(self, rgb: &RgbImage) -> Result<Vec<u8>> {
        match self.format {
            Format::Png => Ok(self.bytes),
            _ => encode(rgb, Format::Png, 100),
        }
    }
}

pub fn encode_shot(rgb: &RgbImage, shot: &Screenshot) -> Result<Encoded> {
    let format = usable_format(shot.format, rgb.width(), rgb.height());
    if format != shot.format {
        crate::log_warn!(
            "saving a {}x{} image as png: {} allows at most {} pixels per side",
            rgb.width(),
            rgb.height(),
            shot.format.name(),
            shot.format.largest_side()
        );
    }
    let bytes = encode(rgb, format, shot.quality)?;
    Ok(Encoded { format, bytes })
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

    fn at() -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp(1_796_378_405, 0).unwrap()
    }

    #[test]
    fn names_follow_the_pattern() {
        let name = |p: &str, k: Kind| render_name(p, k, &at());
        assert_eq!(
            name(NAME_DEFAULT, Kind::Photo).unwrap(),
            "2026-12-04_10-00-05"
        );
        assert_eq!(
            name("{kind}-%Y%m%d-%H%M%S", Kind::Photo).unwrap(),
            "screenshot-20261204-100005"
        );
        assert_eq!(name("{kind}_%H", Kind::Video).unwrap(), "video_10");
        assert_eq!(name("{kind}_%H", Kind::Gif).unwrap(), "gif_10");
        assert_eq!(name("{kind}_%H", Kind::Scroll).unwrap(), "scroll_10");
        assert_eq!(name("  shot %j  ", Kind::Photo).unwrap(), "shot 338");
        assert_eq!(
            name("100%% {kind} {other}", Kind::Qr).unwrap(),
            "100% screenshot {other}"
        );
        assert_eq!(
            name("ekran-görüntüsü %s", Kind::Photo).unwrap(),
            "ekran-görüntüsü 1796378405"
        );
        assert_eq!(name("%T %z %Z", Kind::Photo).unwrap(), "10:00:05 +0000 UTC");
        assert_eq!(check_name(NAME_DEFAULT), Ok(()));
        assert_eq!(check_name("plain"), Ok(()));
        assert_eq!(check_name(".hidden-%s"), Ok(()));
    }

    #[test]
    fn bad_name_patterns_are_refused_without_panicking() {
        for bad in [
            "",
            "   ",
            "%",
            "shot-%",
            "%Q",
            "%!",
            "%-",
            "%:",
            "%#Y%",
            "%10Y",
            "%E",
            "%ü",
            "a/b",
            "/etc/%Y",
            "../%Y",
            "%D",
            "%m/%d",
            "nul\0%Y",
            "line%nbreak",
            "tab%tbed",
            "real\nnewline",
            ".",
            "..",
            "...",
            " . ",
            "%%%",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
            assert!(render_name(bad, Kind::Photo, &at()).is_err(), "{bad:?}");
        }
        assert!(check_name(&"a".repeat(NAME_PATTERN_MAX)).is_ok());
        assert!(check_name(&"a".repeat(NAME_PATTERN_MAX + 1)).is_err());
        assert!(check_name(&"%A".repeat(NAME_PATTERN_MAX / 2)).is_err());
        assert!(check_name(&"ğ".repeat(NAME_MAX / 2 + 1)).is_err());
        assert!(check_name(&"%Y".repeat(10_000)).is_err());
        assert!(check_name("{kind}").is_ok());
        assert!(check_name("{kind").is_ok());
    }

    #[test]
    fn a_bad_pattern_falls_back_to_the_default_name() {
        let mut config = Config::default();
        assert_eq!(config.folders.file_name, NAME_DEFAULT);
        for bad in ["%Q", "a/b", "..", ""] {
            config.folders.file_name = bad.into();
            let got = name(&config, Kind::Photo);
            assert_eq!(got.len(), "2026-12-04_10-00-05".len(), "{bad:?}");
            assert!(check_name(&got).is_ok());
        }
        config.folders.file_name = "{kind}-fixed".into();
        assert_eq!(name(&config, Kind::Video), "video-fixed");
        assert_eq!(name(&config, Kind::Photo), "screenshot-fixed");
    }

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

    #[test]
    fn every_format_encodes_what_its_name_says() {
        let rgb = RgbImage::from_fn(40, 30, |x, y| {
            image::Rgb([(x * 6) as u8, (y * 8) as u8, 90])
        });
        for (format, sniffed) in [
            (Format::Png, image::ImageFormat::Png),
            (Format::Jpeg, image::ImageFormat::Jpeg),
            (Format::Webp, image::ImageFormat::WebP),
        ] {
            let bytes = encode(&rgb, format, 90).unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), sniffed, "{format:?}");
            let back = image::load_from_memory(&bytes).unwrap().to_rgb8();
            assert_eq!(back.dimensions(), (40, 30), "{format:?}");
            if format != Format::Jpeg {
                assert_eq!(back, rgb, "{format:?} is lossless");
            }
        }
        let low = encode(&rgb, Format::Jpeg, 10).unwrap();
        let high = encode(&rgb, Format::Jpeg, 100).unwrap();
        assert!(low.len() < high.len());
        assert!(!encode(&rgb, Format::Jpeg, 0).unwrap().is_empty());
    }

    #[test]
    fn oversized_images_fall_back_to_png() {
        assert_eq!(usable_format(Format::Webp, 1920, 16_383), Format::Webp);
        assert_eq!(usable_format(Format::Webp, 1920, 16_384), Format::Png);
        assert_eq!(usable_format(Format::Jpeg, 1920, 65_535), Format::Jpeg);
        assert_eq!(usable_format(Format::Jpeg, 65_536, 10), Format::Png);
        assert_eq!(usable_format(Format::Png, 1920, 200_000), Format::Png);
        let tall = RgbImage::new(4, 16_384);
        let shot = Screenshot {
            format: Format::Webp,
            quality: 90,
        };
        let encoded = encode_shot(&tall, &shot).unwrap();
        assert_eq!(encoded.format, Format::Png);
        assert_eq!(encoded.format.ext(), "png");
        let small = RgbImage::new(4, 4);
        let encoded = encode_shot(&small, &shot).unwrap();
        assert_eq!(
            (encoded.format, encoded.format.ext()),
            (Format::Webp, "webp")
        );
        let png = encoded.png(&small).unwrap();
        assert_eq!(image::guess_format(&png).unwrap(), image::ImageFormat::Png);
    }

    #[test]
    fn extensions_name_formats() {
        for (ext, format) in [
            ("png", Some(Format::Png)),
            ("JPG", Some(Format::Jpeg)),
            ("jpeg", Some(Format::Jpeg)),
            ("webp", Some(Format::Webp)),
            ("gif", None),
            ("", None),
        ] {
            assert_eq!(Format::from_ext(ext), format, "{ext}");
        }
        for format in Format::ALL {
            assert_eq!(Format::from_ext(format.ext()), Some(format));
        }
    }
}
