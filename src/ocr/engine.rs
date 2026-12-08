use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use image::imageops::{self, FilterType};
use image::{GrayImage, RgbaImage};
use rustix::process::Signal;

use super::mixed;
use super::model::{self, Doc, RawWord};
use super::models::{self, Script};
use crate::config::{Engine, Invert, Ocr};
use crate::{files, qr, record};

pub const IMAGE_PREFIX: &str = "screepy-text-";

#[derive(Default)]
struct Slot {
    cancelled: bool,
    child: Option<Child>,
}

#[derive(Clone, Default)]
pub struct Job(Arc<Mutex<Slot>>);

fn stop(child: Option<Child>) {
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Job {
    fn with<T>(&self, f: impl FnOnce(&mut Slot) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn kill(&self) {
        stop(self.with(|s| {
            s.cancelled = true;
            s.child.take()
        }));
    }

    fn put(&self, child: Child) {
        stop(self.with(|s| {
            if s.cancelled {
                Some(child)
            } else {
                s.child = Some(child);
                None
            }
        }));
    }

    fn take(&self) -> Option<Child> {
        self.with(|s| s.child.take())
    }
}

pub struct Outcome {
    pub doc: Doc,
    pub image: PathBuf,
}

// ---- preprocessing

pub fn upscale_for(w: u32, h: u32) -> u32 {
    let px = u64::from(w) * u64::from(h);
    if px <= 300_000 {
        3
    } else if px <= 4_000_000 {
        2
    } else {
        1
    }
}

pub fn mean(img: &GrayImage) -> f64 {
    let n = img.as_raw().len();
    if n == 0 {
        return 255.0;
    }
    img.as_raw().iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / n as f64
}

pub fn prepare(img: &RgbaImage, invert: Invert, upscale: bool) -> (GrayImage, u32) {
    let mut grey = imageops::grayscale(img);
    let flip = match invert {
        Invert::Auto => mean(&grey) < 110.0,
        Invert::Always => true,
        Invert::Never => false,
    };
    if flip {
        imageops::invert(&mut grey);
    }
    let s = if upscale {
        upscale_for(img.width(), img.height())
    } else {
        1
    };
    if s > 1 {
        grey = imageops::resize(
            &grey,
            img.width() * s,
            img.height() * s,
            FilterType::Lanczos3,
        );
    }
    (grey, s)
}

// ---- languages

pub fn parse_list_langs(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(' ') && !l.ends_with(':'))
        .map(String::from)
        .collect()
}

fn installed_langs(tessdata: Option<&str>) -> Option<Vec<String>> {
    type Cache = Option<(Option<String>, Option<Vec<String>>)>;
    static LANGS: Mutex<Cache> = Mutex::new(None);
    let mut cache = LANGS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((dir, langs)) = cache.as_ref()
        && dir.as_deref() == tessdata
    {
        return langs.clone();
    }
    let mut cmd = Command::new("tesseract");
    cmd.arg("--list-langs");
    if let Some(dir) = tessdata {
        cmd.args(["--tessdata-dir", dir]);
    }
    let langs = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|out| {
            let langs = parse_list_langs(&String::from_utf8_lossy(&out.stdout));
            (out.status.success() && !langs.is_empty()).then_some(langs)
        });
    *cache = Some((tessdata.map(String::from), langs.clone()));
    langs
}

pub fn pick_langs(wanted: &str, installed: &[String]) -> (String, Vec<String>) {
    let has = |l: &str| installed.iter().any(|i| i == l);
    let (kept, missing): (Vec<&str>, Vec<&str>) = wanted
        .split('+')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .partition(|l| has(l));
    let missing = missing.into_iter().map(String::from).collect();
    if !kept.is_empty() {
        return (kept.join("+"), missing);
    }
    let fallback = if has("eng") {
        "eng"
    } else {
        installed
            .iter()
            .map(String::as_str)
            .find(|l| *l != "osd" && *l != "equ")
            .unwrap_or("eng")
    };
    (fallback.into(), missing)
}

fn resolve_langs(wanted: &str, tessdata: Option<&str>) -> String {
    static WARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let Some(installed) = installed_langs(tessdata) else {
        return wanted.into();
    };
    let (langs, missing) = pick_langs(wanted, &installed);
    let mut warned = WARNED.lock().unwrap_or_else(PoisonError::into_inner);
    for l in missing {
        if !warned.contains(&l) {
            crate::log_warn!("OCR language `{l}` is not installed for tesseract, using {langs}");
            warned.push(l);
        }
    }
    langs
}

// ---- tesseract

pub fn tesseract_args(ocr: &Ocr, langs: &str) -> Vec<String> {
    let mut args: Vec<String> = vec!["stdout".into()];
    if let Some(dir) = &ocr.tessdata {
        args.extend(["--tessdata-dir".into(), dir.clone()]);
    }
    for (k, v) in [("--oem", ocr.oem), ("--psm", ocr.psm), ("--dpi", ocr.dpi)] {
        args.extend([k.into(), v.to_string()]);
    }
    args.extend(["-l".into(), langs.into()]);
    for (k, v) in &ocr.options {
        args.extend(["-c".into(), format!("{k}={v}")]);
    }
    args.push("tsv".into());
    args
}

fn capture(cmd: &mut Command, name: &'static str, job: &Job) -> Result<Option<String>> {
    let mut child = record::child::tie(cmd, Signal::TERM)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| crate::tools::spawn_error(name, e))?;
    let mut out = child
        .stdout
        .take()
        .with_context(|| format!("{name} has no output"))?;
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut log = String::new();
            let _ = e.read_to_string(&mut log);
            log
        })
    });
    job.put(child);
    let mut text = String::new();
    let read = out.read_to_string(&mut text);
    let log = err.and_then(|t| t.join().ok()).unwrap_or_default();
    let Some(mut child) = job.take() else {
        return Ok(None);
    };
    let status = child.wait()?;
    read?;
    if !status.success() {
        match log.lines().map(str::trim).rfind(|l| !l.is_empty()) {
            Some(why) => bail!("{name} failed: {why}"),
            None => bail!("{name} failed"),
        }
    }
    Ok(Some(text))
}

fn tesseract(path: &Path, ocr: &Ocr, langs: &str, job: &Job) -> Result<Option<String>> {
    let mut cmd = Command::new("tesseract");
    cmd.arg(path).args(tesseract_args(ocr, langs));
    capture(&mut cmd, "tesseract", job)
}

// ---- engine choice

#[derive(Clone, Debug, PartialEq)]
pub enum Backend {
    Tesseract,
    Paddle(Script, PathBuf),
}

pub fn choose(ocr: &Ocr, find: impl Fn(Script) -> Option<PathBuf>) -> Result<Backend> {
    let script = Script::for_languages(&ocr.languages);
    match ocr.engine {
        Engine::Tesseract => Ok(Backend::Tesseract),
        Engine::Auto => Ok(script
            .and_then(|s| find(s).map(|dir| Backend::Paddle(s, dir)))
            .unwrap_or(Backend::Tesseract)),
        Engine::Paddle => {
            let s = script.unwrap_or(Script::Chinese);
            match find(s) {
                Some(dir) => Ok(Backend::Paddle(s, dir)),
                None => bail!("OCR models are not installed, run `screepy models --install`"),
            }
        }
    }
}

fn hint_models(ocr: &Ocr) {
    static SHOWN: Mutex<bool> = Mutex::new(false);
    if ocr.engine != Engine::Auto || Script::for_languages(&ocr.languages).is_none() {
        return;
    }
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if !*shown {
        crate::log_info!(
            "using tesseract; `screepy models --install` adds a much better engine for Japanese, Chinese and Korean"
        );
        *shown = true;
    }
}

fn worker_exe() -> PathBuf {
    std::env::current_exe()
        .ok()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("screepy"))
}

fn paddle(path: &Path, script: Script, dir: &Path, job: &Job) -> Result<Option<String>> {
    let mut cmd = Command::new(worker_exe());
    cmd.arg("ocr-worker")
        .arg("--script")
        .arg(script.name())
        .arg("--models")
        .arg(dir)
        .arg(path);
    capture(&mut cmd, "ocr-worker", job)
}

fn tesseract_words(
    img: &RgbaImage,
    ocr: &Ocr,
    langs: &str,
    job: &Job,
) -> Result<Option<Vec<RawWord>>> {
    let (work, s) = prepare(img, ocr.invert, ocr.upscale);
    let path = files::runtime_dir().join(format!(
        "screepy-ocrwork-{}-{}.png",
        std::process::id(),
        files::stamp()
    ));
    work.save(&path)
        .context("could not write the scratch image")?;
    let tsv = tesseract(&path, ocr, langs, job);
    let _ = std::fs::remove_file(&path);
    Ok(tsv?.map(|tsv| model::parse_tsv(&tsv, f64::from(s))))
}

// ---- mixed scripts

pub fn second_langs(wanted: &[String], installed: Option<&[String]>) -> Result<String> {
    if let Some(installed) = installed
        && !wanted.iter().any(|l| installed.contains(l))
    {
        bail!("tesseract has no data for {}", wanted.join("+"));
    }
    Ok(wanted.join("+"))
}

fn second_pass(
    img: &RgbaImage,
    ocr: &Ocr,
    wanted: &[String],
    job: &Job,
) -> Result<Option<Vec<RawWord>>> {
    let tessdata = ocr.tessdata.as_deref();
    let langs = second_langs(wanted, installed_langs(tessdata).as_deref())?;
    tesseract_words(img, ocr, &resolve_langs(&langs, tessdata), job)
}

fn warn_second_pass(why: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if *last != why {
        crate::log_warn!(
            "could not read the text without CJK characters with tesseract, keeping what PP-OCRv5 read: {why}"
        );
        *last = why.into();
    }
}

fn outcome(words: Vec<RawWord>, image: PathBuf) -> Outcome {
    Outcome {
        doc: model::group_lines(words),
        image,
    }
}

pub fn run(img: &RgbaImage, ocr: &Ocr, job: &Job) -> Result<Option<Outcome>> {
    if img.width() == 0 || img.height() == 0 {
        bail!("empty area");
    }
    let image = qr::scratch_image(img, IMAGE_PREFIX)?;
    let Backend::Paddle(script, dir) = choose(ocr, |s| models::find(ocr.models.as_deref(), s))?
    else {
        hint_models(ocr);
        let langs = resolve_langs(&ocr.languages.join("+"), ocr.tessdata.as_deref());
        let words = tesseract_words(img, ocr, &langs, job)?;
        return Ok(words.map(|w| outcome(w, image)));
    };
    let Some(tsv) = paddle(&image, script, &dir, job)? else {
        return Ok(None);
    };
    let first = model::parse_tsv(&tsv, 1.0);
    let wanted = mixed::other_languages(ocr);
    if wanted.is_empty() || !mixed::wants_second_pass(&first) {
        return Ok(Some(outcome(first, image)));
    }
    let words = match second_pass(img, ocr, &wanted, job) {
        Ok(Some(second)) => mixed::merge(first, second),
        Ok(None) => return Ok(None),
        Err(e) => {
            warn_second_pass(&format!("{e:#}"));
            first
        }
    };
    Ok(Some(outcome(words, image)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn upscale_steps() {
        assert_eq!(upscale_for(500, 600), 3);
        assert_eq!(upscale_for(1000, 1000), 2);
        assert_eq!(upscale_for(2000, 2000), 2);
        assert_eq!(upscale_for(3840, 2160), 1);
    }

    #[test]
    fn dark_crops_are_inverted_and_upscaled() {
        let img = RgbaImage::from_pixel(10, 4, Rgba([20, 20, 20, 255]));
        let (g, s) = prepare(&img, Invert::Auto, true);
        assert_eq!(s, 3);
        assert_eq!(g.dimensions(), (30, 12));
        assert!(mean(&g) > 200.0);
    }

    fn langs(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn list_langs_output_is_parsed() {
        let out = "List of available languages in \"/usr/share/tessdata/\" (3):\neng\nosd\ntur\n";
        assert_eq!(parse_list_langs(out), langs(&["eng", "osd", "tur"]));
    }

    #[test]
    fn installed_languages_are_kept() {
        let (l, missing) = pick_langs("tur+eng", &langs(&["eng", "osd", "tur"]));
        assert_eq!(l, "tur+eng");
        assert!(missing.is_empty());
    }

    #[test]
    fn missing_languages_are_dropped() {
        let (l, missing) = pick_langs("tur+eng", &langs(&["eng", "osd"]));
        assert_eq!(l, "eng");
        assert_eq!(missing, ["tur"]);
    }

    #[test]
    fn nothing_installed_falls_back() {
        let (l, missing) = pick_langs("tur", &langs(&["eng", "osd"]));
        assert_eq!((l.as_str(), missing), ("eng", langs(&["tur"])));
        let (l, _) = pick_langs("tur", &langs(&["osd", "deu"]));
        assert_eq!(l, "deu");
    }

    #[test]
    fn default_args_match_the_old_command() {
        assert_eq!(
            tesseract_args(&Ocr::default(), "eng"),
            [
                "stdout", "--oem", "1", "--psm", "3", "--dpi", "300", "-l", "eng", "tsv"
            ]
        );
    }

    #[test]
    fn tuned_args_reach_tesseract() {
        let mut ocr = Ocr {
            psm: 6,
            oem: 3,
            dpi: 150,
            tessdata: Some("/data/tess".into()),
            ..Ocr::default()
        };
        ocr.options
            .insert("preserve_interword_spaces".into(), "1".into());
        assert_eq!(
            tesseract_args(&ocr, "jpn+eng"),
            [
                "stdout",
                "--tessdata-dir",
                "/data/tess",
                "--oem",
                "3",
                "--psm",
                "6",
                "--dpi",
                "150",
                "-l",
                "jpn+eng",
                "-c",
                "preserve_interword_spaces=1",
                "tsv"
            ]
        );
    }

    #[test]
    fn invert_and_upscale_can_be_forced() {
        let dark = RgbaImage::from_pixel(10, 4, Rgba([20, 20, 20, 255]));
        let light = RgbaImage::from_pixel(10, 4, Rgba([240, 240, 240, 255]));
        let (g, s) = prepare(&dark, Invert::Never, false);
        assert_eq!((s, g.dimensions()), (1, (10, 4)));
        assert!(mean(&g) < 50.0);
        let (g, _) = prepare(&light, Invert::Always, true);
        assert!(mean(&g) < 50.0);
    }

    fn ocr(langs: &[&str], engine: Engine) -> Ocr {
        Ocr {
            languages: langs.iter().map(|s| s.to_string()).collect(),
            engine,
            ..Ocr::default()
        }
    }

    #[test]
    fn auto_uses_models_only_for_cjk() {
        let dir = PathBuf::from("/m");
        let have = |_: Script| Some(dir.clone());
        let none = |_: Script| None;
        assert_eq!(
            choose(&ocr(&["eng"], Engine::Auto), have).unwrap(),
            Backend::Tesseract
        );
        assert_eq!(
            choose(&ocr(&["eng", "jpn"], Engine::Auto), have).unwrap(),
            Backend::Paddle(Script::Chinese, dir.clone())
        );
        assert_eq!(
            choose(&ocr(&["kor"], Engine::Auto), have).unwrap(),
            Backend::Paddle(Script::Korean, dir.clone())
        );
        assert_eq!(
            choose(&ocr(&["jpn"], Engine::Auto), none).unwrap(),
            Backend::Tesseract
        );
        assert_eq!(
            choose(&ocr(&["jpn"], Engine::Tesseract), have).unwrap(),
            Backend::Tesseract
        );
    }

    #[test]
    fn second_pass_needs_one_installed_language() {
        let wanted = langs(&["tur", "eng"]);
        assert_eq!(second_langs(&wanted, None).unwrap(), "tur+eng");
        let installed = langs(&["eng", "jpn", "osd"]);
        assert_eq!(second_langs(&wanted, Some(&installed)).unwrap(), "tur+eng");
        assert_eq!(pick_langs("tur+eng", &installed).0, "eng");
        let err = second_langs(&wanted, Some(&langs(&["jpn", "osd"]))).unwrap_err();
        assert!(err.to_string().contains("tur+eng"));
    }

    #[test]
    fn mixed_lists_reread_only_under_auto() {
        let rest = |l: &[&str], e: Engine| mixed::other_languages(&ocr(l, e));
        assert_eq!(rest(&["eng", "tur", "jpn"], Engine::Auto), ["eng", "tur"]);
        assert!(rest(&["eng", "tur", "jpn"], Engine::Paddle).is_empty());
        assert!(rest(&["eng", "tur", "jpn"], Engine::Tesseract).is_empty());
        assert!(rest(&["jpn", "kor"], Engine::Auto).is_empty());
        assert!(rest(&["tur", "eng"], Engine::Auto).is_empty());
    }

    #[test]
    fn forced_paddle_needs_models() {
        let dir = PathBuf::from("/m");
        assert_eq!(
            choose(&ocr(&["eng"], Engine::Paddle), |_| Some(dir.clone())).unwrap(),
            Backend::Paddle(Script::Chinese, dir.clone())
        );
        let err = choose(&ocr(&["jpn"], Engine::Paddle), |_| None).unwrap_err();
        assert!(err.to_string().contains("screepy models --install"));
    }

    #[test]
    fn light_crops_stay() {
        let img = RgbaImage::from_pixel(4, 4, Rgba([240, 240, 240, 255]));
        let (g, _) = prepare(&img, Invert::Auto, true);
        assert!(mean(&g) > 200.0);
    }
}
