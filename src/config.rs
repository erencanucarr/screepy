use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context, Result};
use gtk4::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};

use crate::shot::Kind;

pub mod check;
pub mod edit;
pub mod settings;
pub mod template;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Auto,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Light, Self::Dark];
    pub const NAMES: [&'static str; 3] = ["auto", "light", "dark"];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Folders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub videos: Option<String>,
    pub file_name: String,
}

impl Default for Folders {
    fn default() -> Self {
        Self {
            pictures: None,
            videos: None,
            file_name: crate::files::NAME_DEFAULT.to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub enable: bool,
    pub fps: u32,
    pub quality: u32,
    pub highlight: Highlight,
    pub dim: u32,
    pub audio: bool,
    pub mic: bool,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            enable: true,
            fps: 60,
            quality: 20,
            highlight: Highlight::Dim,
            dim: 50,
            audio: true,
            mic: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Gif {
    pub enable: bool,
    pub fps: u32,
    pub max_width: u32,
    pub highlight: Highlight,
    pub dim: u32,
}

impl Default for Gif {
    fn default() -> Self {
        Self {
            enable: true,
            fps: 15,
            max_width: 960,
            highlight: Highlight::Dim,
            dim: 50,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Highlight {
    #[default]
    Dim,
    Border,
    Off,
}

impl Highlight {
    pub const ALL: [Self; 3] = [Self::Dim, Self::Border, Self::Off];
    pub const NAMES: [&'static str; 3] = ["dim", "border", "off"];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Png, Self::Jpeg, Self::Webp];
    pub const NAMES: [&'static str; 3] = ["png", "jpeg", "webp"];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub fn largest_side(self) -> u32 {
        match self {
            Self::Png => u32::MAX,
            Self::Jpeg => 65_535,
            Self::Webp => 16_383,
        }
    }

    pub fn default_quality(self) -> u32 {
        match self {
            Self::Jpeg => 90,
            Self::Png | Self::Webp => 100,
        }
    }

    pub fn from_ext(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Screenshot {
    pub format: Format,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<u32>,
    pub oxipng: u32,
}

impl Default for Screenshot {
    fn default() -> Self {
        Self {
            format: Format::Png,
            quality: None,
            oxipng: 1,
        }
    }
}

impl Screenshot {
    pub fn quality_for(&self, format: Format) -> u32 {
        self.quality.unwrap_or_else(|| format.default_quality())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Invert {
    #[default]
    Auto,
    Always,
    Never,
}

impl Invert {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Always, Self::Never];
    pub const NAMES: [&'static str; 3] = ["auto", "always", "never"];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Auto,
    Tesseract,
    Paddle,
}

impl Engine {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Tesseract, Self::Paddle];
    pub const NAMES: [&'static str; 3] = ["auto", "tesseract", "paddle"];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ocr {
    pub enable: bool,
    pub languages: Vec<String>,
    pub engine: Engine,
    pub psm: u32,
    pub oem: u32,
    pub dpi: u32,
    pub invert: Invert,
    pub upscale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tessdata: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

impl Default for Ocr {
    fn default() -> Self {
        Self {
            enable: true,
            languages: vec!["eng".into()],
            engine: Engine::Auto,
            psm: 3,
            oem: 1,
            dpi: 300,
            invert: Invert::Auto,
            upscale: true,
            tessdata: None,
            models: None,
            options: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Qr {
    pub enable: bool,
}

impl Default for Qr {
    fn default() -> Self {
        Self { enable: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Scroll {
    pub interval: u32,
    pub max_height: u32,
}

impl Default for Scroll {
    fn default() -> Self {
        Self {
            interval: 150,
            max_height: 30000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    pub hints: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self { hints: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub enable: bool,
}

impl Default for Card {
    fn default() -> Self {
        Self { enable: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Delay {
    pub choices: Vec<u32>,
}

impl Default for Delay {
    fn default() -> Self {
        Self {
            choices: vec![0, 3, 10],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeOverrides {
    #[serde(flatten)]
    pub common: BTreeMap<String, toml::Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub light: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub dark: BTreeMap<String, String>,
}

impl ThemeOverrides {
    pub fn is_empty(&self) -> bool {
        self.common.is_empty() && self.light.is_empty() && self.dark.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub overlay: Overlay,
    pub card: Card,
    pub folders: Folders,
    pub delay: Delay,
    pub screenshot: Screenshot,
    pub video: Video,
    pub gif: Gif,
    pub ocr: Ocr,
    pub qr: Qr,
    pub scroll: Scroll,
    #[serde(skip_serializing_if = "ThemeOverrides::is_empty")]
    pub theme: ThemeOverrides,
}

pub const VIDEO_FPS: (u32, u32) = (1, 240);
pub const VIDEO_QUALITY: (u32, u32) = (0, 51);
pub const RECORD_DIM: (u32, u32) = (0, 100);
pub const GIF_FPS: (u32, u32) = (1, 50);
pub const GIF_WIDTH: (u32, u32) = (16, 7680);
pub const SCROLL_INTERVAL: (u32, u32) = (30, 2000);
pub const SCROLL_HEIGHT: (u32, u32) = (500, 200_000);
pub const OCR_PSM: (u32, u32) = (1, 13);
pub const OCR_OEM: (u32, u32) = (0, 3);
pub const OCR_DPI: (u32, u32) = (70, 2400);
pub const DELAY_SECONDS: (u32, u32) = (0, 60);
pub const DELAY_CHOICES: usize = 6;
pub const SHOT_QUALITY: (u32, u32) = (1, 100);
pub const OXIPNG: (u32, u32) = (0, 2);

fn clamp(v: &mut u32, (lo, hi): (u32, u32)) {
    *v = (*v).clamp(lo, hi);
}

pub(crate) fn delay_choices(given: &[u32]) -> Vec<u32> {
    let (lo, hi) = DELAY_SECONDS;
    let mut out: Vec<u32> = Vec::new();
    for s in given.iter().map(|s| (*s).clamp(lo, hi)) {
        if !out.contains(&s) && out.len() < DELAY_CHOICES {
            out.push(s);
        }
    }
    if out.is_empty() {
        out = Delay::default().choices;
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    Absolute(PathBuf),
    Home(PathBuf),
    Inside(PathBuf),
}

impl Folder {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let value = value.trim();
        if value.is_empty() {
            return Err("it is empty");
        }
        if value.chars().any(char::is_control) {
            return Err("it contains control characters");
        }
        if value.starts_with('/') {
            return Ok(Self::Absolute(PathBuf::from(value)));
        }
        if value == "~" {
            return Ok(Self::Home(PathBuf::new()));
        }
        if let Some(rest) = value.strip_prefix("~/") {
            return Ok(Self::Home(PathBuf::from(rest.trim_start_matches('/'))));
        }
        if value.split('/').any(|p| p == "..") {
            return Err("a relative folder cannot contain `..`");
        }
        Ok(Self::Inside(PathBuf::from(value)))
    }

    pub fn under(&self, home: &Path, base: &Path) -> PathBuf {
        let dir = match self {
            Self::Absolute(dir) => dir.clone(),
            Self::Home(rest) => home.join(rest),
            Self::Inside(name) => base.join(name),
        };
        dir.components().collect()
    }
}

pub(crate) fn folder_note(key: &str, value: &str, why: &str) -> String {
    format!("ignoring folders.{key} = {value:?}: {why}; using the default folder")
}

fn folder(key: &str, value: Option<String>, notes: &mut Vec<String>) -> Option<String> {
    let value = value?;
    match Folder::parse(&value) {
        Ok(_) => Some(value.trim().to_owned()),
        Err(why) => {
            notes.push(folder_note(key, &value, why));
            None
        }
    }
}

pub(crate) fn name_note(value: &str, why: &str) -> String {
    format!("ignoring folders.fileName = {value:?}: {why}; using the default name")
}

fn file_name(value: String, notes: &mut Vec<String>) -> String {
    match crate::files::check_name(&value) {
        Ok(()) => value.trim().to_owned(),
        Err(why) => {
            notes.push(name_note(&value, why));
            crate::files::NAME_DEFAULT.to_owned()
        }
    }
}

pub(crate) fn dir_ok(dir: &str) -> bool {
    let dir = dir.trim();
    (dir.starts_with('/') || dir.starts_with("~/")) && !dir.chars().any(char::is_control)
}

pub(crate) fn language_ok(code: &str) -> bool {
    !code.is_empty()
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn option_ok(key: &str, value: &str) -> bool {
    !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !value.chars().any(char::is_control)
}

fn abs_dir(dir: Option<String>) -> Option<String> {
    let dir = dir?.trim().to_owned();
    let dir = match dir.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()?.join(rest).to_string_lossy().into_owned(),
        None => dir,
    };
    (dir.starts_with('/') && !dir.chars().any(char::is_control)).then_some(dir)
}

impl Config {
    pub fn dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from(".config"))
            .join("screepy")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("config.toml")
    }

    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        Self::parse_noting(text).map(|(config, _)| config)
    }

    pub fn parse_noting(text: &str) -> Result<(Self, Vec<String>), toml::de::Error> {
        toml::from_str::<Self>(text).map(Self::sanitized_noting)
    }

    pub fn sanitized_noting(mut self) -> (Self, Vec<String>) {
        let mut notes = Vec::new();
        clamp(&mut self.video.fps, VIDEO_FPS);
        clamp(&mut self.video.quality, VIDEO_QUALITY);
        clamp(&mut self.video.dim, RECORD_DIM);
        clamp(&mut self.gif.dim, RECORD_DIM);
        clamp(&mut self.gif.fps, GIF_FPS);
        clamp(&mut self.gif.max_width, GIF_WIDTH);
        clamp(&mut self.scroll.interval, SCROLL_INTERVAL);
        clamp(&mut self.scroll.max_height, SCROLL_HEIGHT);
        self.delay.choices = delay_choices(&self.delay.choices);
        clamp(&mut self.screenshot.oxipng, OXIPNG);
        if let Some(quality) = &mut self.screenshot.quality {
            clamp(quality, SHOT_QUALITY);
        }
        self.folders.pictures = folder("pictures", self.folders.pictures.take(), &mut notes);
        self.folders.videos = folder("videos", self.folders.videos.take(), &mut notes);
        self.folders.file_name = file_name(std::mem::take(&mut self.folders.file_name), &mut notes);
        self.ocr.languages.retain(|l| language_ok(l));
        self.ocr.languages.dedup();
        if self.ocr.languages.is_empty() {
            self.ocr.languages = Ocr::default().languages;
        }
        clamp(&mut self.ocr.psm, OCR_PSM);
        if self.ocr.psm == 2 {
            self.ocr.psm = Ocr::default().psm;
        }
        clamp(&mut self.ocr.oem, OCR_OEM);
        clamp(&mut self.ocr.dpi, OCR_DPI);
        self.ocr.tessdata = abs_dir(self.ocr.tessdata.take());
        self.ocr.models = abs_dir(self.ocr.models.take());
        self.ocr.options.retain(|k, v| option_ok(k, v));
        (self, notes)
    }

    pub fn switch(kind: Kind) -> Option<&'static str> {
        match kind {
            Kind::Photo | Kind::Scroll => None,
            Kind::Video => Some("video.enable"),
            Kind::Gif => Some("gif.enable"),
            Kind::Text => Some("ocr.enable"),
            Kind::Qr => Some("qr.enable"),
        }
    }

    pub fn offers(&self, kind: Kind) -> bool {
        match kind {
            Kind::Photo | Kind::Scroll => true,
            Kind::Video => self.video.enable,
            Kind::Gif => self.gif.enable,
            Kind::Text => self.ocr.enable,
            Kind::Qr => self.qr.enable,
        }
    }

    pub fn highlight(&self, kind: Kind) -> Highlight {
        match kind {
            Kind::Video => self.video.highlight,
            Kind::Gif => self.gif.highlight,
            _ => Highlight::Off,
        }
    }

    pub fn dim(&self, kind: Kind) -> f64 {
        let percent = match kind {
            Kind::Video => self.video.dim,
            Kind::Gif => self.gif.dim,
            _ => 0,
        };
        f64::from(percent.min(RECORD_DIM.1)) / f64::from(RECORD_DIM.1)
    }

    pub fn kinds(&self) -> Vec<Kind> {
        Kind::ALL.into_iter().filter(|k| self.offers(*k)).collect()
    }

    fn read(unknown: bool) -> Result<Self> {
        let path = Self::path();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        let (config, notes) = Self::parse_noting(&text)
            .with_context(|| format!("invalid config {}", path.display()))?;
        for note in notes {
            crate::log_warn!("{note}");
        }
        if unknown {
            for found in check::check(&text) {
                if found.topic == check::Topic::Unknown {
                    crate::log_warn!("config line {}: {}", found.line, found.message);
                }
            }
        }
        Ok(config)
    }

    pub fn try_load() -> Result<Self> {
        Self::read(false)
    }

    pub fn try_load_noting_unknown() -> Result<Self> {
        Self::read(true)
    }

    fn or_default(loaded: Result<Self>) -> Self {
        loaded.unwrap_or_else(|e| {
            crate::log_warn!("ignoring config: {e:#}");
            Self::default()
        })
    }

    pub fn load() -> Self {
        Self::or_default(Self::try_load())
    }

    pub fn load_noting_unknown() -> Self {
        Self::or_default(Self::try_load_noting_unknown())
    }

    pub fn default_toml() -> String {
        toml::to_string_pretty(&Self::default()).unwrap_or_default()
    }
}

// ---- file watching

thread_local! {
    static MONITOR: RefCell<Option<gio::FileMonitor>> = const { RefCell::new(None) };
}

pub fn watch<F: Fn() + 'static>(on_change: F) {
    let path = Config::path();
    if let Some(dir) = path.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        crate::log_error!("cannot create {}: {e}", dir.display());
    }
    let file = gio::File::for_path(&path);
    let monitor =
        match file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            Ok(m) => m,
            Err(e) => {
                crate::log_warn!("cannot watch the config file: {e}");
                return;
            }
        };
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let on_change = Rc::new(on_change);
    monitor.connect_changed(move |_, _, _, event| {
        use gio::FileMonitorEvent as E;
        if !matches!(
            event,
            E::ChangesDoneHint
                | E::Created
                | E::Deleted
                | E::Renamed
                | E::MovedIn
                | E::MovedOut
                | E::Changed
        ) {
            return;
        }
        if let Some(id) = pending.borrow_mut().take() {
            id.remove();
        }
        let slot = pending.clone();
        let run = on_change.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(250), move || {
            slot.borrow_mut().take();
            run();
        });
        pending.borrow_mut().replace(id);
    });
    MONITOR.with(|m| m.replace(Some(monitor)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_lists_cover_every_variant_with_its_serde_name() {
        fn name<T: Serialize>(value: T) -> String {
            toml::Value::try_from(value)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default()
        }
        let appearances = |v: Appearance| match v {
            Appearance::Auto | Appearance::Light | Appearance::Dark => 3,
        };
        let engines = |v: Engine| match v {
            Engine::Auto | Engine::Tesseract | Engine::Paddle => 3,
        };
        let inverts = |v: Invert| match v {
            Invert::Auto | Invert::Always | Invert::Never => 3,
        };
        let highlights = |v: Highlight| match v {
            Highlight::Dim | Highlight::Border | Highlight::Off => 3,
        };
        let formats = |v: Format| match v {
            Format::Png | Format::Jpeg | Format::Webp => 3,
        };
        assert_eq!(Appearance::ALL.len(), appearances(Appearance::default()));
        assert_eq!(Engine::ALL.len(), engines(Engine::default()));
        assert_eq!(Invert::ALL.len(), inverts(Invert::default()));
        assert_eq!(Format::ALL.len(), formats(Format::default()));
        assert_eq!(Highlight::ALL.len(), highlights(Highlight::default()));
        assert_eq!(Highlight::ALL.map(name), Highlight::NAMES);
        assert_eq!(Appearance::ALL.map(name), Appearance::NAMES);
        assert_eq!(Engine::ALL.map(name), Engine::NAMES);
        assert_eq!(Invert::ALL.map(name), Invert::NAMES);
        assert_eq!(Format::ALL.map(name), Format::NAMES);
        for names in [
            Appearance::NAMES,
            Engine::NAMES,
            Invert::NAMES,
            Format::NAMES,
            Highlight::NAMES,
        ] {
            let mut unique = names.to_vec();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), names.len());
        }
    }

    #[test]
    fn empty_is_default() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        let d = Config::default();
        assert_eq!(d.appearance, Appearance::Auto);
        assert_eq!((d.video.fps, d.video.quality), (60, 20));
        assert_eq!((d.gif.fps, d.gif.max_width), (15, 960));
        assert_eq!((d.scroll.interval, d.scroll.max_height), (150, 30000));
        assert!(d.ocr.enable && d.qr.enable);
        assert!(d.video.enable && d.gif.enable);
        assert_eq!((d.video.dim, d.gif.dim), (50, 50));
        assert_eq!((d.dim(Kind::Video), d.dim(Kind::Photo)), (0.5, 0.0));
        let c = Config::parse("[video]\ndim = 0\n[gif]\ndim = 250\n").unwrap();
        assert_eq!((c.dim(Kind::Video), c.dim(Kind::Gif)), (0.0, 1.0));
        assert_eq!(c.gif.dim, 100);
        assert!(Config::parse("[video]\ndim = true\n").is_err());
        assert_eq!(d.kinds(), Kind::ALL);
        assert_eq!(d.ocr.languages, ["eng"]);
        assert_eq!(d.folders, Folders::default());
    }

    #[test]
    fn delay_choices_keep_their_order_within_limits() {
        assert_eq!(Config::default().delay.choices, [0, 3, 10]);
        let read = |text: &str| Config::parse(text).unwrap().delay.choices;
        assert_eq!(read("[delay]\nchoices = [3, 10, 0]\n"), [3, 10, 0]);
        assert_eq!(read("[delay]\nchoices = [5]\n"), [5]);
        assert_eq!(read("[delay]\nchoices = [90, 5, 5, 60]\n"), [60, 5]);
        assert_eq!(
            read("[delay]\nchoices = [1, 2, 3, 4, 5, 6, 7]\n"),
            [1, 2, 3, 4, 5, 6]
        );
        assert_eq!(read("[delay]\nchoices = []\n"), [0, 3, 10]);
        assert!(Config::parse("[delay]\nchoices = [-1]\n").is_err());
        assert!(Config::parse("[delay]\nchoices = 3\n").is_err());
    }

    #[test]
    fn recordings_can_start_muted() {
        assert!(Config::default().video.audio);
        assert!(!Config::default().video.mic);
        assert!(Config::parse("[video]\nmic = true\n").unwrap().video.mic);
        assert!(Config::parse("[video]\nmic = \"on\"").is_err());
        let c = Config::parse("[video]\naudio = false\n").unwrap();
        assert!(!c.video.audio);
        assert_eq!(c.video.fps, Video::default().fps);
        assert!(Config::parse("[video]\naudio = \"off\"").is_err());
    }

    #[test]
    fn kinds_can_be_turned_off() {
        let c = Config::parse("[video]\nenable = false\nfps = 30\n").unwrap();
        assert!(!c.video.enable);
        assert_eq!(c.video.fps, 30);
        assert!(c.gif.enable);
        assert!(!c.offers(Kind::Video));
        assert!(c.offers(Kind::Gif));
        assert_eq!(
            c.kinds(),
            [Kind::Photo, Kind::Scroll, Kind::Gif, Kind::Text, Kind::Qr]
        );
        let c = Config::parse("[gif]\nenable = false\n").unwrap();
        assert!(c.video.enable && !c.gif.enable);
        assert_eq!(c.gif.max_width, 960);
        assert_eq!(
            c.kinds(),
            [Kind::Photo, Kind::Scroll, Kind::Video, Kind::Text, Kind::Qr]
        );
        let c = Config::parse(
            "[video]\nenable = false\n[gif]\nenable = false\n[ocr]\nenable = false\n[qr]\nenable = false\n",
        )
        .unwrap();
        assert_eq!(c.kinds(), [Kind::Photo, Kind::Scroll]);
        assert!(Config::parse("[video]\nenable = 1\n").is_err());
    }

    #[test]
    fn every_optional_kind_has_a_switch() {
        for kind in Kind::ALL {
            let optional = !matches!(kind, Kind::Photo | Kind::Scroll);
            assert_eq!(Config::switch(kind).is_some(), optional);
        }
        let text = Config::default_toml();
        for kind in Kind::ALL {
            if let Some((table, key)) = Config::switch(kind).and_then(|s| s.split_once('.')) {
                let body = text.split(&format!("[{table}]\n")).nth(1).unwrap();
                assert!(body.starts_with(&format!("{key} = true\n")));
            }
        }
    }

    #[test]
    fn partial_tables_keep_defaults() {
        let c = Config::parse(
            r##"
appearance = "light"
[folders]
pictures = "Shots"
[gif]
maxWidth = 640
[ocr]
languages = ["eng", "tur"]
[theme]
accent = "#112233"
radius = 4
family = "Iosevka"
[theme.dark]
bar = "#F2151C25"
"##,
        )
        .unwrap();
        assert_eq!(c.appearance, Appearance::Light);
        assert_eq!(c.folders.pictures.as_deref(), Some("Shots"));
        assert_eq!(
            c.gif,
            Gif {
                enable: true,
                fps: 15,
                max_width: 640,
                highlight: Highlight::Dim,
                dim: 50,
            }
        );
        assert!(c.ocr.enable);
        assert_eq!(c.ocr.languages, ["eng", "tur"]);
        assert_eq!(
            c.theme.common.get("accent").and_then(toml::Value::as_str),
            Some("#112233")
        );
        assert_eq!(
            c.theme
                .common
                .get("radius")
                .and_then(toml::Value::as_integer),
            Some(4)
        );
        assert_eq!(
            c.theme.dark.get("bar").map(String::as_str),
            Some("#F2151C25")
        );
        assert!(c.theme.light.is_empty());
    }

    #[test]
    fn rejects_wrong_types() {
        assert!(Config::parse("[video]\nfps = \"fast\"").is_err());
        assert!(Config::parse("appearance = \"sepia\"").is_err());
        assert!(Config::parse("[ocr]\nlanguages = \"eng\"").is_err());
        assert!(Config::parse("[theme.dark]\nbar = 3").is_err());
    }

    #[test]
    fn screenshot_quality_is_unset_until_written() {
        let d = Config::default();
        assert_eq!(
            (d.screenshot.format, d.screenshot.quality),
            (Format::Png, None)
        );
        let c = Config::parse("[screenshot]\nformat = \"webp\"").unwrap();
        assert_eq!(c.screenshot.quality, None);
        assert_eq!(c.screenshot.quality_for(Format::Webp), 100);
        assert_eq!(c.screenshot.quality_for(Format::Jpeg), 90);
        let c = Config::parse("[screenshot]\nformat = \"webp\"\nquality = 80").unwrap();
        assert_eq!(c.screenshot.quality_for(Format::Webp), 80);
        assert_eq!(c.screenshot.quality_for(Format::Jpeg), 80);
        let quality = |n: u32| {
            Config::parse(&format!("[screenshot]\nquality = {n}"))
                .unwrap()
                .screenshot
                .quality
        };
        assert_eq!(
            (quality(0), quality(100), quality(500)),
            (Some(1), Some(100), Some(100))
        );
    }

    #[test]
    fn clamps_out_of_range_values() {
        let c = Config::parse(
            "[video]\nfps = 0\nquality = 99\n[gif]\nfps = 500\nmaxWidth = 1\n[scroll]\ninterval = 5\nmaxHeight = 9999999",
        )
        .unwrap();
        assert_eq!((c.video.fps, c.video.quality), (1, 51));
        assert_eq!((c.gif.fps, c.gif.max_width), (50, 16));
        assert_eq!((c.scroll.interval, c.scroll.max_height), (30, 200_000));
    }

    #[test]
    fn ocr_tuning_is_read_and_cleaned() {
        let c = Config::parse(
            "[ocr]
psm = 6
oem = 3
dpi = 150
invert = \"never\"
upscale = false
tessdata = \"/data/tess\"
[ocr.options]
preserve_interword_spaces = \"1\"
\"bad key\" = \"1\"
ok = \"a\\nb\"",
        )
        .unwrap();
        assert_eq!((c.ocr.psm, c.ocr.oem, c.ocr.dpi), (6, 3, 150));
        assert_eq!((c.ocr.invert, c.ocr.upscale), (Invert::Never, false));
        assert_eq!(c.ocr.tessdata.as_deref(), Some("/data/tess"));
        assert_eq!(
            c.ocr.options.keys().collect::<Vec<_>>(),
            ["preserve_interword_spaces"]
        );
        let c = Config::parse(
            "[ocr]
psm = 2
oem = 9
dpi = 1
tessdata = \"rel/dir\"",
        )
        .unwrap();
        assert_eq!((c.ocr.psm, c.ocr.oem, c.ocr.dpi), (3, 3, 70));
        assert_eq!(c.ocr.tessdata, None);
        let c = Config::parse(
            "[ocr]
psm = 0",
        )
        .unwrap();
        assert_eq!(c.ocr.psm, 1);
        assert!(
            Config::parse(
                "[ocr]
invert = \"maybe\""
            )
            .is_err()
        );
        let d = Ocr::default();
        assert_eq!(
            (d.psm, d.oem, d.dpi, d.invert, d.upscale),
            (3, 1, 300, Invert::Auto, true)
        );
    }

    #[test]
    fn home_relative_tessdata_expands() {
        let c = Config::parse(
            "[ocr]
tessdata = \"~/tess\"",
        )
        .unwrap();
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            c.ocr.tessdata,
            Some(home.join("tess").to_string_lossy().into_owned())
        );
    }

    #[test]
    fn folders_are_absolute_home_or_inside() {
        let home = Path::new("/home/u");
        let base = Path::new("/home/u/Pictures");
        let at = |v: &str| Folder::parse(v).map(|f| f.under(home, base));
        let ok = |p: &str| Ok(PathBuf::from(p));
        assert_eq!(at("/data/shots"), ok("/data/shots"));
        assert_eq!(at("/data/shots//"), ok("/data/shots"));
        assert_eq!(at("/data/../shots"), ok("/data/../shots"));
        assert_eq!(at("/"), ok("/"));
        assert_eq!(at("~/shots"), ok("/home/u/shots"));
        assert_eq!(at("~/a/b/"), ok("/home/u/a/b"));
        assert_eq!(at("~//shots"), ok("/home/u/shots"));
        assert_eq!(at("~"), ok("/home/u"));
        assert_eq!(at("~/"), ok("/home/u"));
        assert_eq!(at("Shots"), ok("/home/u/Pictures/Shots"));
        assert_eq!(at("  Shots/ "), ok("/home/u/Pictures/Shots"));
        assert_eq!(at("Captures/Work"), ok("/home/u/Pictures/Captures/Work"));
        assert_eq!(at("./Shots"), ok("/home/u/Pictures/Shots"));
        assert_eq!(at("~shots"), ok("/home/u/Pictures/~shots"));
        assert_eq!(at("a..b"), ok("/home/u/Pictures/a..b"));
        assert!(at("../shots").is_err());
        assert!(at("a/../../b").is_err());
        assert!(at("..").is_err());
        assert!(at("").is_err());
        assert!(at("   ").is_err());
        assert!(at("Sho\nts").is_err());
        assert!(at("/data/\u{7}").is_err());
    }

    #[test]
    fn rejected_folders_are_noted_once_with_their_key() {
        let (c, notes) =
            Config::parse_noting("[folders]\npictures = \"../shots\"\nvideos = \"/data/clips\"")
                .unwrap();
        assert_eq!(c.folders.pictures, None);
        assert_eq!(c.folders.videos.as_deref(), Some("/data/clips"));
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("folders.pictures"));
        assert!(notes[0].contains("../shots"));
        assert!(notes[0].contains("`..`"));
        let (c, notes) = Config::parse_noting("[folders]\nvideos = \"\"").unwrap();
        assert_eq!(c.folders.videos, None);
        assert!(notes[0].contains("folders.videos"));
        let (_, notes) = Config::parse_noting("[folders]\npictures = \"~/shots\"").unwrap();
        assert!(notes.is_empty());
    }

    #[test]
    fn cleans_folders_and_languages() {
        let c = Config::parse(
            "[folders]\npictures = \" Shots/ \"\nvideos = \"../escape\"\n[ocr]\nlanguages = [\"\", \"tur\", \"tur\", \"-l x;\"]",
        )
        .unwrap();
        assert_eq!(c.folders.pictures.as_deref(), Some("Shots/"));
        assert_eq!(c.folders.videos, None);
        assert_eq!(c.ocr.languages, ["tur"]);
        let c = Config::parse("[ocr]\nlanguages = []").unwrap();
        assert_eq!(c.ocr.languages, ["eng"]);
    }

    #[test]
    fn default_toml_roundtrips() {
        let text = Config::default_toml();
        assert!(text.contains("[video]") && text.contains("maxWidth = 960"));
        assert!(!text.contains("[theme]"));
        assert_eq!(Config::parse(&text).unwrap(), Config::default());
    }

    #[test]
    fn theme_overrides_serialize_back() {
        let c = Config::parse("[theme]\naccent = \"#112233\"\n[theme.light]\nframe = \"#445566\"")
            .unwrap();
        let again = Config::parse(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(again, c);
    }
}
