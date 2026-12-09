mod generic;
mod hyprland;
mod kwin;
mod sway;

use crate::geom::Rect;

pub use generic::Generic;
pub use hyprland::Hyprland;
pub use kwin::Kwin;
pub use sway::Sway;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Hyprland,
    Sway,
    Kwin,
    Generic,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub struct Parked {
    pub x: i32,
    pub y: i32,
}

pub trait Compositor: Send + Sync {
    fn backend(&self) -> Backend;

    fn has_windows(&self) -> bool {
        self.backend() != Backend::Generic
    }

    fn focused_output(&self) -> Option<String>;

    fn windows(&self, output: &OutputInfo) -> Vec<Rect>;

    fn park_pointer(&self, _output: &str) -> Option<Parked> {
        None
    }

    fn unpark_pointer(&self, _parked: Parked) {}

    fn layer_namespace(&self, name: &'static str) -> &'static str {
        name
    }
}

pub fn detect() -> Box<dyn Compositor> {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        && let Some(h) = Hyprland::connect()
    {
        return Box::new(h);
    }
    if let Some(s) = std::env::var_os("SWAYSOCK") {
        return Box::new(Sway::new(s.into()));
    }
    if kwin::session(&|key| std::env::var(key).ok()) && crate::kwin::present() {
        return Box::new(Kwin);
    }
    Box::new(Generic)
}
