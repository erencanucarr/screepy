use std::path::PathBuf;
use std::process::{Command, Output};
use std::rc::Rc;

use anyhow::Result;
use gtk4::{gio, glib};
use image::RgbaImage;

use crate::app::App;
use crate::shot::{Area, ResultKind, ShotResult};
use crate::{clipboard, files, notify};

const NOTHING_FOUND: i32 = 4;

pub fn scan_image(path: &std::path::Path) -> Result<String> {
    let raw = zbarimg(path, &["--polygon", "-Sbinary"])?;
    if raw.stdout.is_empty() && raw.status.code() == Some(NOTHING_FOUND) {
        return Ok(String::new());
    }
    if !raw.stdout.is_empty()
        && let Some(text) = decode_records(&raw.stdout)
    {
        return Ok(text);
    }
    let text = zbarimg(path, &[])?.stdout;
    Ok(String::from_utf8_lossy(&text)
        .trim_end_matches('\n')
        .to_owned())
}

fn zbarimg(path: &std::path::Path, extra: &[&str]) -> Result<Output> {
    Command::new("zbarimg")
        .args(["-q", "--raw", "-Sdisable", "-Sqrcode.enable"])
        .args(extra)
        .arg(path)
        .output()
        .map_err(|e| crate::tools::spawn_error("zbarimg", e))
}

fn decode_records(raw: &[u8]) -> Option<String> {
    let texts = split_records(raw)?
        .into_iter()
        .map(|r| std::str::from_utf8(r).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(texts.join("\n"))
}

fn split_records(raw: &[u8]) -> Option<Vec<&[u8]>> {
    if raw.is_empty() {
        return Some(Vec::new());
    }
    let mut records = Vec::new();
    let mut start = header_len(raw, 0)?;
    let mut i = start;
    while i < raw.len() {
        if let Some(len) = header_len(raw, i) {
            records.push(&raw[start..i]);
            start = i + len;
            i = start;
        } else {
            i += 1;
        }
    }
    records.push(&raw[start..]);
    Some(records)
}

fn header_len(raw: &[u8], at: usize) -> Option<usize> {
    let mut i = at;
    for point in 0..4 {
        if point > 0 {
            (raw.get(i) == Some(&b' ')).then_some(())?;
            i += 1;
        }
        i = signed_int(raw, i)?;
        (raw.get(i) == Some(&b',')).then_some(())?;
        i = signed_int(raw, i + 1)?;
    }
    (raw.get(i) == Some(&b':')).then_some(i + 1 - at)
}

fn signed_int(raw: &[u8], at: usize) -> Option<usize> {
    matches!(raw.get(at), Some(b'+' | b'-')).then_some(())?;
    let digits = raw[at + 1..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    (digits > 0).then_some(at + 1 + digits)
}

pub fn scratch_image(img: &RgbaImage, prefix: &str) -> Result<PathBuf> {
    let dir = files::runtime_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(prefix) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let path = dir.join(format!("{prefix}{}.png", files::stamp()));
    files::write_png(&path, img)?;
    Ok(path)
}

pub fn scan(app: &Rc<App>, img: RgbaImage, area: Area) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let t = app.t;
        let job = gio::spawn_blocking(move || -> Result<(PathBuf, String)> {
            let path = scratch_image(&img, "screepy-scan-")?;
            let text = scan_image(&path)?;
            if !text.is_empty() {
                clipboard::copy_secret(&text)?;
            }
            Ok((path, text))
        })
        .await;
        match job {
            Ok(Ok((path, text))) => {
                let mut r = ShotResult::new(ResultKind::Qr);
                r.empty = text.is_empty();
                r.dims = (if r.empty { t.no_qr } else { t.qr_code }).to_owned();
                r.image = Some(path);
                r.body = text;
                r.what = format!("{} · {}", t.kind(crate::shot::Kind::Qr), files::clock());
                r.area = Some(area);
                app.card.show(&app, r);
            }
            Ok(Err(e)) => {
                crate::log_error!("{e:#}");
                let why = crate::tools::missing(&e).map(t.missing).unwrap_or_default();
                notify::send(t.app, t.qr_failed, &why);
            }
            Err(_) => notify::failure(
                t.app,
                t.qr_failed,
                &anyhow::anyhow!("the QR thread crashed"),
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_polygon_records() {
        let raw = b"+198,+12 +198,+75 +261,+75 +261,+12:abc+9,+1 +9,+8 +1,+8 +1,+1:x\ny";
        assert_eq!(split_records(raw).unwrap(), vec![&b"abc"[..], &b"x\ny"[..]]);
    }

    #[test]
    fn empty_output_has_no_records() {
        assert_eq!(split_records(b"").unwrap(), Vec::<&[u8]>::new());
        assert_eq!(decode_records(b"").unwrap(), "");
    }

    #[test]
    fn unexpected_format_falls_back() {
        assert!(split_records(b"QR-Code:hello").is_none());
    }

    #[test]
    fn utf8_payload_round_trips() {
        let mut raw = b"+1,+1 +1,+9 +9,+9 +9,+1:".to_vec();
        raw.extend_from_slice("Merhaba ğüşıöç İ".as_bytes());
        raw.extend_from_slice(b"-2,+1 +1,+9 +9,+9 +9,+1:hello");
        assert_eq!(decode_records(&raw).unwrap(), "Merhaba ğüşıöç İ\nhello");
    }

    #[test]
    fn non_utf8_payload_falls_back() {
        assert!(decode_records(b"+1,+1 +1,+9 +9,+9 +9,+1:\x82\xa0").is_none());
    }

    #[test]
    fn partial_header_in_payload_is_data() {
        let raw = b"+1,+1 +1,+9 +9,+9 +9,+1:a+1,+2 b";
        assert_eq!(split_records(raw).unwrap(), vec![&b"a+1,+2 b"[..]]);
    }

    #[test]
    #[ignore = "needs qrencode and zbarimg"]
    fn zbarimg_round_trips_utf8() {
        let dir = std::env::temp_dir().join(format!("screepy-qr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tr.png");
        let text = "Merhaba ğüşıöç İ";
        let ok = Command::new("qrencode")
            .arg("-o")
            .arg(&path)
            .arg(text)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        assert_eq!(scan_image(&path).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
