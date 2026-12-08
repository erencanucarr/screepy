use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context, Result};
use gtk4::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};

use crate::shot::Kind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub videos: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub enable: bool,
    pub fps: u32,
    pub quality: u32,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            enable: true,
            fps: 60,
            quality: 20,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Gif {
    pub enable: bool,
    pub fps: u32,
    pub max_width: u32,
}

impl Default for Gif {
    fn default() -> Self {
        Self {
            enable: true,
            fps: 15,
            max_width: 960,
        }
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Auto,
    Tesseract,
    Paddle,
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
    pub folders: Folders,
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
pub const GIF_FPS: (u32, u32) = (1, 50);
pub const GIF_WIDTH: (u32, u32) = (16, 7680);
pub const SCROLL_INTERVAL: (u32, u32) = (30, 2000);
pub const SCROLL_HEIGHT: (u32, u32) = (500, 200_000);
pub const OCR_PSM: (u32, u32) = (1, 13);
pub const OCR_OEM: (u32, u32) = (0, 3);
pub const OCR_DPI: (u32, u32) = (70, 2400);

fn clamp(v: &mut u32, (lo, hi): (u32, u32)) {
    *v = (*v).clamp(lo, hi);
}

fn folder(name: Option<String>) -> Option<String> {
    name.map(|s| s.trim().trim_matches('/').to_owned())
        .filter(|s| !s.is_empty() && !s.split('/').any(|p| p == ".." || p == "."))
}

fn language_ok(code: &str) -> bool {
    !code.is_empty()
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn option_ok(key: &str, value: &str) -> bool {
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
        toml::from_str::<Self>(text).map(Self::sanitized)
    }

    pub fn sanitized(mut self) -> Self {
        clamp(&mut self.video.fps, VIDEO_FPS);
        clamp(&mut self.video.quality, VIDEO_QUALITY);
        clamp(&mut self.gif.fps, GIF_FPS);
        clamp(&mut self.gif.max_width, GIF_WIDTH);
        clamp(&mut self.scroll.interval, SCROLL_INTERVAL);
        clamp(&mut self.scroll.max_height, SCROLL_HEIGHT);
        self.folders.pictures = folder(self.folders.pictures.take());
        self.folders.videos = folder(self.folders.videos.take());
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
        self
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

    pub fn kinds(&self) -> Vec<Kind> {
        Kind::ALL.into_iter().filter(|k| self.offers(*k)).collect()
    }

    pub fn try_load() -> Result<Self> {
        let path = Self::path();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        Self::parse(&text).with_context(|| format!("invalid config {}", path.display()))
    }

    pub fn load() -> Self {
        Self::try_load().unwrap_or_else(|e| {
            crate::log_warn!("ignoring config: {e:#}");
            Self::default()
        })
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
    fn empty_is_default() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        let d = Config::default();
        assert_eq!(d.appearance, Appearance::Auto);
        assert_eq!((d.video.fps, d.video.quality), (60, 20));
        assert_eq!((d.gif.fps, d.gif.max_width), (15, 960));
        assert_eq!((d.scroll.interval, d.scroll.max_height), (150, 30000));
        assert!(d.ocr.enable && d.qr.enable);
        assert!(d.video.enable && d.gif.enable);
        assert_eq!(d.kinds(), Kind::ALL);
        assert_eq!(d.ocr.languages, ["eng"]);
        assert_eq!(d.folders, Folders::default());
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
                max_width: 640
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
    fn cleans_folders_and_languages() {
        let c = Config::parse(
            "[folders]\npictures = \"/Shots/\"\nvideos = \"../escape\"\n[ocr]\nlanguages = [\"\", \"tur\", \"tur\", \"-l x;\"]",
        )
        .unwrap();
        assert_eq!(c.folders.pictures.as_deref(), Some("Shots"));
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
