pub mod anim;
pub mod draw;
pub mod keys;
pub mod kit;
pub mod overlay;
pub mod paint;
pub mod widgets;

use gtk4::{gdk, prelude::*};

use crate::compositor::OutputInfo;

pub fn monitors() -> Vec<gdk::Monitor> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };
    let list = display.monitors();
    (0..list.n_items())
        .filter_map(|i| list.item(i).and_downcast::<gdk::Monitor>())
        .collect()
}

pub fn monitor_named(name: &str) -> Option<gdk::Monitor> {
    monitors()
        .into_iter()
        .find(|m| m.connector().as_deref() == Some(name))
}

pub fn output_info(m: &gdk::Monitor) -> OutputInfo {
    let g = m.geometry();
    OutputInfo {
        name: m.connector().map(|s| s.to_string()).unwrap_or_default(),
        x: f64::from(g.x()),
        y: f64::from(g.y()),
        width: f64::from(g.width()),
        height: f64::from(g.height()),
    }
}
