pub mod portal;
mod shot;
mod windows;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use gtk4::gio::prelude::*;
use gtk4::{gio, glib};

pub use portal::set_layout;
pub use shot::{Stream, grab_screen, grab_window};
pub use windows::{Window, list};

pub const SERVICE: &str = "org.kde.KWin";
pub const SCREENSHOT: &str = "org.kde.KWin.ScreenShot2";
pub const DESKTOP_KEY: &str = "X-KDE-DBUS-Restricted-Interfaces";

pub fn bus() -> Result<gio::DBusConnection> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| anyhow!("no session bus: {}", e.message()))
}

pub(crate) fn serial() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed) + 1
}

pub fn owner(bus: &gio::DBusConnection, name: &str) -> Option<String> {
    bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetNameOwner",
        Some(&(name,).to_variant()),
        Some(glib::VariantTy::new("(s)").ok()?),
        gio::DBusCallFlags::NONE,
        1000,
        gio::Cancellable::NONE,
    )
    .ok()?
    .get::<(String,)>()
    .map(|(o,)| o)
}

pub fn present() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| bus().ok().and_then(|b| owner(&b, SCREENSHOT)).is_some())
}

pub fn active_output() -> Option<String> {
    bus()
        .ok()?
        .call_sync(
            Some(SERVICE),
            "/KWin",
            SERVICE,
            "activeOutputName",
            None,
            Some(glib::VariantTy::new("(s)").ok()?),
            gio::DBusCallFlags::NONE,
            500,
            gio::Cancellable::NONE,
        )
        .ok()?
        .get::<(String,)>()
        .map(|(n,)| n)
        .filter(|n| !n.is_empty())
}

pub(crate) fn pump(ctx: &glib::MainContext, deadline: Instant, done: &dyn Fn() -> bool) -> bool {
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        if !ctx.iteration(false) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

pub(crate) fn drain(ctx: &glib::MainContext) {
    for _ in 0..64 {
        if !ctx.iteration(false) {
            break;
        }
    }
}
