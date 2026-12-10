use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::geom::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Photo,
    Scroll,
    Video,
    Gif,
    Text,
    Qr,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Photo,
        Kind::Scroll,
        Kind::Video,
        Kind::Gif,
        Kind::Text,
        Kind::Qr,
    ];

    pub fn icon(self) -> &'static str {
        match self {
            Kind::Photo => "camera",
            Kind::Scroll => "scroll",
            Kind::Video => "record",
            Kind::Gif => "gif",
            Kind::Text => "ocr",
            Kind::Qr => "qr",
        }
    }

    pub fn records(self) -> bool {
        matches!(self, Kind::Video | Kind::Gif)
    }

    pub fn scans(self) -> bool {
        matches!(self, Kind::Text | Kind::Qr)
    }

    pub fn takes_delay(self) -> bool {
        !self.scans() && self != Kind::Scroll
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Region,
    Window,
    Screen,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Region, Mode::Window, Mode::Screen];

    pub fn index(self) -> usize {
        match self {
            Mode::Region => 0,
            Mode::Window => 1,
            Mode::Screen => 2,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Mode::Region => "region",
            Mode::Window => "window",
            Mode::Screen => "screen",
        }
    }

    pub fn cycle(self, step: i32, has_windows: bool) -> Mode {
        let next = |m: Mode| Mode::ALL[(m.index() as i32 + step).rem_euclid(3) as usize];
        let m = next(self);
        if m == Mode::Window && !has_windows {
            next(m)
        } else {
            m
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    Photo,
    Copy,
    Video,
    Gif,
    Text,
    Qr,
}

#[derive(Clone, Debug)]
pub struct Area {
    pub output: String,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub struct ShotResult {
    pub kind: ResultKind,
    pub image: Option<PathBuf>,
    pub file: Option<PathBuf>,
    pub what: String,
    pub dims: String,
    pub body: String,
    pub empty: bool,
    pub area: Option<Area>,
}

impl ShotResult {
    pub fn new(kind: ResultKind) -> Self {
        Self {
            kind,
            image: None,
            file: None,
            what: String::new(),
            dims: String::new(),
            body: String::new(),
            empty: false,
            area: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_cycle_skips_window_without_compositor() {
        assert_eq!(Mode::Region.cycle(1, true), Mode::Window);
        assert_eq!(Mode::Region.cycle(1, false), Mode::Screen);
        assert_eq!(Mode::Screen.cycle(-1, false), Mode::Region);
        assert_eq!(Mode::Screen.cycle(1, true), Mode::Region);
    }
}
