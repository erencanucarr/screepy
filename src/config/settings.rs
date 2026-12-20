use super::{
    Appearance, Config, DELAY_CHOICES, DELAY_SECONDS, Engine, Format, GIF_FPS, GIF_WIDTH,
    Highlight, Invert, OCR_DPI, OCR_OEM, OCR_PSM, OXIPNG, RECORD_DIM, SCROLL_HEIGHT,
    SCROLL_INTERVAL, SHOT_QUALITY, VIDEO_FPS, VIDEO_QUALITY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Int { range: (u32, u32) },
    Ints { range: (u32, u32), most: usize },
    Enum(&'static [&'static str]),
    Folder,
    Name,
    Dir,
    List,
    Map,
}

#[derive(Clone, Copy, Debug)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    pub summary: &'static str,
    pub site_anchor: &'static str,
}

impl Setting {
    pub fn section(&self) -> &'static str {
        self.key.rsplit_once('.').map_or("", |(s, _)| s)
    }

    pub fn name(&self) -> &'static str {
        self.key.rsplit_once('.').map_or(self.key, |(_, n)| n)
    }
}

const fn setting(
    key: &'static str,
    kind: Kind,
    summary: &'static str,
    site_anchor: &'static str,
) -> Setting {
    Setting {
        key,
        kind,
        summary,
        site_anchor,
    }
}

const fn int(range: (u32, u32)) -> Kind {
    Kind::Int { range }
}

pub const SETTINGS: [Setting; 36] = [
    setting(
        "appearance",
        Kind::Enum(&Appearance::NAMES),
        "Light or dark interface; \"auto\" follows the desktop.",
        "cfg-appearance",
    ),
    setting(
        "overlay.hints",
        Kind::Bool,
        "Show the shortcut hints under the capture bar.",
        "cfg-overlay-hints",
    ),
    setting(
        "card.enable",
        Kind::Bool,
        "Show the result card after a screenshot or recording; off, captures are still saved and copied.",
        "cfg-card-enable",
    ),
    setting(
        "folders.pictures",
        Kind::Folder,
        "Where screenshots go: a name inside your pictures folder, an absolute path, or ~/path.",
        "cfg-folders-pictures",
    ),
    setting(
        "folders.videos",
        Kind::Folder,
        "Where recordings go: a name inside your videos folder, an absolute path, or ~/path.",
        "cfg-folders-videos",
    ),
    setting(
        "folders.fileName",
        Kind::Name,
        "Name of saved files, without the extension: strftime codes such as %Y, plus {kind}.",
        "cfg-folders-filename",
    ),
    setting(
        "delay.choices",
        Kind::Ints {
            range: DELAY_SECONDS,
            most: DELAY_CHOICES,
        },
        "Countdowns in seconds that t steps through, from the first.",
        "cfg-delay-choices",
    ),
    setting(
        "screenshot.format",
        Kind::Enum(&Format::NAMES),
        "File format of saved screenshots; the clipboard always gets a PNG.",
        "cfg-screenshot-format",
    ),
    setting(
        "screenshot.quality",
        int(SHOT_QUALITY),
        "Quality of JPEG and WebP files; below 100 WebP is lossy. Unset: JPEG 90, WebP lossless.",
        "cfg-screenshot-quality",
    ),
    setting(
        "screenshot.oxipng",
        int(OXIPNG),
        "PNG compression (0 off, 1 fast, 2 stronger but slower).",
        "cfg-screenshot-oxipng",
    ),
    setting(
        "video.enable",
        Kind::Bool,
        "Offer video recording in the capture bar.",
        "cfg-video-enable",
    ),
    setting(
        "video.fps",
        int(VIDEO_FPS),
        "Frames per second.",
        "cfg-video-fps",
    ),
    setting(
        "video.quality",
        int(VIDEO_QUALITY),
        "x264 quality (CRF); lower looks better and makes bigger files.",
        "cfg-video-quality",
    ),
    setting(
        "video.highlight",
        Kind::Enum(&Highlight::NAMES),
        "Marks the recorded area: dim the rest, or a border around it.",
        "cfg-video-highlight",
    ),
    setting(
        "video.dim",
        int(RECORD_DIM),
        "How dark the rest gets with highlight \"dim\", in percent; 0 turns it off.",
        "cfg-video-dim",
    ),
    setting(
        "video.audio",
        Kind::Bool,
        "Record the sound your computer plays; press a in the overlay to switch it.",
        "cfg-video-audio",
    ),
    setting(
        "video.mic",
        Kind::Bool,
        "Record the microphone too; press m in the overlay to switch it.",
        "cfg-video-mic",
    ),
    setting(
        "gif.enable",
        Kind::Bool,
        "Offer GIF recording in the capture bar.",
        "cfg-gif-enable",
    ),
    setting("gif.fps", int(GIF_FPS), "Frames per second.", "cfg-gif-fps"),
    setting(
        "gif.maxWidth",
        int(GIF_WIDTH),
        "Widest a GIF can be, in pixels; wider recordings are scaled down.",
        "cfg-gif-maxwidth",
    ),
    setting(
        "gif.highlight",
        Kind::Enum(&Highlight::NAMES),
        "Marks the recorded area: dim the rest, or a border around it.",
        "cfg-gif-highlight",
    ),
    setting(
        "gif.dim",
        int(RECORD_DIM),
        "How dark the rest gets with highlight \"dim\", in percent; 0 turns it off.",
        "cfg-gif-dim",
    ),
    setting(
        "ocr.enable",
        Kind::Bool,
        "Offer text recognition in the capture bar.",
        "cfg-ocr-enable",
    ),
    setting(
        "ocr.languages",
        Kind::List,
        "Languages to read, as tesseract codes; their models must be installed.",
        "cfg-ocr-languages",
    ),
    setting(
        "ocr.engine",
        Kind::Enum(&Engine::NAMES),
        "Which engine reads the text; \"auto\" picks by language.",
        "cfg-ocr-engine",
    ),
    setting(
        "ocr.psm",
        int(OCR_PSM),
        "Tesseract page segmentation mode; 6 is one block, 7 one line. 2 is not supported.",
        "cfg-ocr-psm",
    ),
    setting(
        "ocr.oem",
        int(OCR_OEM),
        "Tesseract engine mode; 0 and 2 need legacy models.",
        "cfg-ocr-oem",
    ),
    setting(
        "ocr.dpi",
        int(OCR_DPI),
        "Resolution passed to tesseract.",
        "cfg-ocr-dpi",
    ),
    setting(
        "ocr.invert",
        Kind::Enum(&Invert::NAMES),
        "Invert the image before reading; \"auto\" inverts dark ones.",
        "cfg-ocr-invert",
    ),
    setting(
        "ocr.upscale",
        Kind::Bool,
        "Enlarge small selections before reading.",
        "cfg-ocr-upscale",
    ),
    setting(
        "ocr.tessdata",
        Kind::Dir,
        "Folder with tesseract's language models, absolute or ~/path. Unset: tesseract's own.",
        "cfg-ocr-tessdata",
    ),
    setting(
        "ocr.models",
        Kind::Dir,
        "Folder with the PP-OCRv5 models, absolute or ~/path. Unset: the folder `screepy models` shows.",
        "cfg-ocr-models",
    ),
    setting(
        "ocr.options",
        Kind::Map,
        "Tesseract variables, passed as -c name=value.",
        "cfg-ocr-options",
    ),
    setting(
        "qr.enable",
        Kind::Bool,
        "Offer QR reading in the capture bar.",
        "cfg-qr-enable",
    ),
    setting(
        "scroll.interval",
        int(SCROLL_INTERVAL),
        "Milliseconds between frames of a scrolling capture.",
        "cfg-scroll-interval",
    ),
    setting(
        "scroll.maxHeight",
        int(SCROLL_HEIGHT),
        "Tallest a scrolling capture can get, in pixels.",
        "cfg-scroll-maxheight",
    ),
];

pub const THEME: &str = "theme";
pub const THEME_ANCHOR: &str = "cfg-theme";
pub const THEME_VARIANTS: [&str; 2] = ["light", "dark"];

pub fn all() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter()
}

pub fn find(key: &str) -> Option<&'static Setting> {
    all().find(|s| s.key == key)
}

pub fn sections() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in all() {
        let section = s.section();
        if !section.is_empty() && !out.contains(&section) {
            out.push(section);
        }
    }
    out.push(THEME);
    out
}

pub fn names_in(section: &str) -> Vec<&'static str> {
    all()
        .filter(|s| s.section() == section)
        .map(Setting::name)
        .collect()
}

pub fn top_level() -> Vec<&'static str> {
    let mut out = names_in("");
    out.extend(sections());
    out
}

pub fn defaults() -> toml::Table {
    toml::Table::try_from(Config::default()).unwrap_or_default()
}

pub fn lookup<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    let (first, rest) = key.split_once('.').unwrap_or((key, ""));
    let value = table.get(first)?;
    if rest.is_empty() {
        return Some(value);
    }
    lookup(value.as_table()?, rest)
}

pub fn range_text((lo, hi): (u32, u32)) -> String {
    format!("{lo}..={hi}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flatten(prefix: &str, table: &toml::Table, out: &mut Vec<String>) {
        for (key, value) in table {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match value {
                toml::Value::Table(inner) => flatten(&path, inner, out),
                _ => out.push(path),
            }
        }
    }

    fn sample(kind: Kind) -> toml::Value {
        use toml::Value as V;
        match kind {
            Kind::Bool => V::Boolean(false),
            Kind::Int { range } => V::Integer(i64::from(range.1)),
            Kind::Enum(choices) => V::String(choices[choices.len() - 1].into()),
            Kind::Folder => V::String("Sample".into()),
            Kind::Name => V::String("Sample-%H".into()),
            Kind::Dir => V::String("/sample/dir".into()),
            Kind::Ints { range, .. } => V::Array(vec![V::Integer(i64::from(range.1) - 1)]),
            Kind::List => V::Array(vec![V::String("deu".into())]),
            Kind::Map => {
                let mut map = toml::Table::new();
                map.insert("sample_name".into(), V::String("1".into()));
                V::Table(map)
            }
        }
    }

    fn nested(key: &str, value: toml::Value) -> toml::Table {
        let mut table = toml::Table::new();
        match key.split_once('.') {
            Some((section, name)) => {
                table.insert(section.into(), toml::Value::Table(nested(name, value)));
            }
            None => {
                table.insert(key.into(), value);
            }
        }
        table
    }

    fn full() -> Config {
        use crate::config::{
            Appearance, Card, Delay, Engine, Folders, Format, Gif, Highlight, Invert, Ocr, Overlay,
            Qr, Screenshot, Scroll, ThemeOverrides, Video,
        };
        Config {
            appearance: Appearance::Auto,
            overlay: Overlay { hints: false },
            card: Card { enable: false },
            folders: Folders {
                pictures: Some("Shots".into()),
                videos: Some("Clips".into()),
                file_name: "Sample-%H".into(),
            },
            delay: Delay {
                choices: vec![0, 3, 10],
            },
            screenshot: Screenshot {
                format: Format::Webp,
                quality: Some(90),
                oxipng: 2,
            },
            video: Video {
                enable: true,
                fps: 60,
                quality: 20,
                highlight: Highlight::Border,
                dim: 50,
                audio: true,
                mic: true,
            },
            gif: Gif {
                enable: true,
                fps: 15,
                max_width: 960,
                highlight: Highlight::Border,
                dim: 50,
            },
            ocr: Ocr {
                enable: true,
                languages: vec!["eng".into()],
                engine: Engine::Auto,
                psm: 3,
                oem: 1,
                dpi: 300,
                invert: Invert::Auto,
                upscale: true,
                tessdata: Some("/sample/tessdata".into()),
                models: Some("/sample/models".into()),
                options: [("sample_name".to_owned(), "1".to_owned())].into(),
            },
            qr: Qr { enable: true },
            scroll: Scroll {
                interval: 150,
                max_height: 30000,
            },
            theme: ThemeOverrides {
                common: Default::default(),
                light: Default::default(),
                dark: Default::default(),
            },
        }
    }

    #[test]
    fn every_config_key_has_exactly_one_entry() {
        let full = toml::Table::try_from(full()).unwrap();
        let mut expected = Vec::new();
        flatten("", &full, &mut expected);
        for key in &mut expected {
            if let Some(map) = key.strip_suffix(".sample_name") {
                *key = map.to_owned();
            }
        }
        expected.sort();
        let mut listed: Vec<String> = all().map(|s| s.key.to_owned()).collect();
        listed.sort();
        assert_eq!(listed, expected);
        let mut unique = listed.clone();
        unique.dedup();
        assert_eq!(unique.len(), listed.len());
        let mut plain = Vec::new();
        flatten("", &defaults(), &mut plain);
        assert!(plain.iter().all(|key| expected.contains(key)));
        assert!(plain.len() < expected.len());
    }

    #[test]
    fn every_entry_is_a_real_config_key() {
        for s in all() {
            let value = match lookup(&defaults(), s.key) {
                Some(toml::Value::Boolean(on)) => toml::Value::Boolean(!on),
                _ => sample(s.kind),
            };
            let text = toml::to_string(&nested(s.key, value.clone())).unwrap();
            let config = Config::parse(&text).unwrap();
            assert_ne!(config, Config::default(), "{} is not read", s.key);
            let back = toml::Table::try_from(config).unwrap();
            assert_eq!(lookup(&back, s.key), Some(&value), "{}", s.key);
        }
    }

    #[test]
    fn enum_choices_are_the_ones_serde_accepts() {
        for s in all() {
            let Kind::Enum(choices) = s.kind else {
                continue;
            };
            for choice in choices {
                let text =
                    toml::to_string(&nested(s.key, toml::Value::String((*choice).into()))).unwrap();
                assert!(Config::parse(&text).is_ok(), "{} = {choice}", s.key);
            }
            let table = defaults();
            let default = lookup(&table, s.key).and_then(toml::Value::as_str);
            assert!(default.is_some_and(|d| choices.contains(&d)), "{}", s.key);
            let text = toml::to_string(&nested(s.key, toml::Value::String("zzz".into()))).unwrap();
            assert!(Config::parse(&text).is_err(), "{}", s.key);
            for other in ["light", "dark", "tesseract", "paddle", "always", "never"] {
                let text =
                    toml::to_string(&nested(s.key, toml::Value::String(other.into()))).unwrap();
                assert_eq!(
                    Config::parse(&text).is_ok(),
                    choices.contains(&other),
                    "{} = {other}",
                    s.key
                );
            }
        }
    }

    #[test]
    fn ranges_are_the_ones_the_daemon_clamps_with() {
        let mut seen = 0;
        for s in all() {
            let Kind::Int { range: (lo, hi) } = s.kind else {
                continue;
            };
            seen += 1;
            let read = |n: i64| {
                let text = toml::to_string(&nested(s.key, toml::Value::Integer(n))).unwrap();
                let back = toml::Table::try_from(Config::parse(&text).unwrap()).unwrap();
                lookup(&back, s.key).and_then(toml::Value::as_integer)
            };
            assert_eq!(read(i64::from(hi) + 1), Some(i64::from(hi)), "{}", s.key);
            assert_eq!(read(i64::from(hi)), Some(i64::from(hi)), "{}", s.key);
            assert_eq!(read(i64::from(lo)), Some(i64::from(lo)), "{}", s.key);
            if lo > 0 {
                assert_eq!(read(i64::from(lo) - 1), Some(i64::from(lo)), "{}", s.key);
            }
            let default = lookup(&defaults(), s.key).and_then(toml::Value::as_integer);
            assert_eq!(
                default.is_none(),
                s.key == "screenshot.quality",
                "{}",
                s.key
            );
            assert!(default.is_none_or(|d| (i64::from(lo)..=i64::from(hi)).contains(&d)));
        }
        assert_eq!(seen, 13);
    }

    #[test]
    fn site_has_every_anchor() {
        let site = include_str!("../../site/index.html");
        let has = |id: &str| site.contains(&format!("id=\"{id}\""));
        for s in all() {
            assert!(has(s.site_anchor), "{} -> {}", s.key, s.site_anchor);
        }
        assert!(has(THEME_ANCHOR));
        assert!(has("config"));
        assert!(has("config-edit"));
        for key in crate::theme::FONTS.into_iter().chain(crate::theme::LISTS) {
            assert!(has(&format!("cfg-theme-{key}")), "{key}");
        }
        assert!(site.contains("id=\"cfg-theme-${k}\""));
        let rows = crate::theme::colours()
            .chain(crate::theme::metrics())
            .filter(|k| !crate::theme::UNUSED.contains(k));
        for key in rows {
            assert!(site.contains(&format!("[\"{key}\", ")), "{key}");
        }
    }

    #[test]
    fn sections_and_names() {
        assert_eq!(
            sections(),
            [
                "overlay",
                "card",
                "folders",
                "delay",
                "screenshot",
                "video",
                "gif",
                "ocr",
                "qr",
                "scroll",
                "theme"
            ]
        );
        assert_eq!(names_in(""), ["appearance"]);
        assert_eq!(
            names_in("gif"),
            ["enable", "fps", "maxWidth", "highlight", "dim"]
        );
        assert_eq!(names_in("scroll"), ["interval", "maxHeight"]);
        assert_eq!(find("video.fps").map(|s| s.kind), Some(int(VIDEO_FPS)));
        assert!(find("video.fsp").is_none());
        assert_eq!(range_text(GIF_FPS), "1..=50");
    }
}
