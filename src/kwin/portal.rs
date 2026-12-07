use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use gtk4::gio::prelude::*;
use gtk4::{gio, glib};
use image::RgbaImage;

use super::{bus, drain, pump, serial};
use crate::compositor::OutputInfo;
use crate::geom::PixelRect;

static LAYOUT: Mutex<Vec<OutputInfo>> = Mutex::new(Vec::new());

pub fn set_layout(outputs: &[OutputInfo]) {
    let mut layout = LAYOUT.lock().unwrap_or_else(PoisonError::into_inner);
    if layout.as_slice() != outputs {
        *layout = outputs.to_vec();
    }
}

pub fn output_crop(layout: &[OutputInfo], name: &str, w: u32, h: u32) -> Option<PixelRect> {
    let o = layout.iter().find(|o| o.name == name)?;
    let b = crate::capture::bounds(layout);
    if b.w <= 0.0 || b.h <= 0.0 || w == 0 || h == 0 {
        return None;
    }
    let (kx, ky) = (f64::from(w) / b.w, f64::from(h) / b.h);
    let x = (((o.x - b.x) * kx).round().max(0.0) as u32).min(w - 1);
    let y = (((o.y - b.y) * ky).round().max(0.0) as u32).min(h - 1);
    let cw = ((o.width * kx).round() as u32).clamp(1, w - x);
    let ch = ((o.height * ky).round() as u32).clamp(1, h - y);
    Some(PixelRect { x, y, w: cw, h: ch })
}

pub fn call_error(remote: Option<&str>, message: &str) -> anyhow::Error {
    let absent = [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
        "org.freedesktop.DBus.Error.UnknownMethod",
        "org.freedesktop.DBus.Error.UnknownInterface",
        "org.freedesktop.DBus.Error.Spawn.ServiceNotFound",
    ];
    if remote.is_some_and(|r| absent.contains(&r)) {
        anyhow!(
            "org.freedesktop.portal.Screenshot is not available; install \
xdg-desktop-portal and xdg-desktop-portal-kde"
        )
    } else {
        anyhow!("org.freedesktop.portal.Screenshot failed: {message}")
    }
}

enum Answer {
    Uri(String),
    Refused(u32),
}

fn request(bus: &gio::DBusConnection, ctx: &glib::MainContext) -> Result<String> {
    let unique = bus.unique_name().ok_or_else(|| anyhow!("no D-Bus name"))?;
    let token = format!("screepy{}_k{}", std::process::id(), serial());
    let handle = crate::desk::request_path(&unique, &token);
    let got: Rc<RefCell<Option<Answer>>> = Rc::new(RefCell::new(None));
    let sink = got.clone();
    let subscription = bus.subscribe_to_signal(
        Some("org.freedesktop.portal.Desktop"),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&handle),
        None,
        gio::DBusSignalFlags::NONE,
        move |sig| {
            let p = sig.parameters;
            let code = p
                .try_child_value(0)
                .and_then(|v| v.get::<u32>())
                .unwrap_or(2);
            let uri = p
                .try_child_value(1)
                .and_then(|v| glib::VariantDict::new(Some(&v)).lookup_value("uri", None))
                .and_then(|v| v.get::<String>());
            sink.replace(Some(match (code, uri) {
                (0, Some(uri)) => Answer::Uri(uri),
                (code, _) => Answer::Refused(code),
            }));
        },
    );
    let opts = glib::VariantDict::new(None);
    opts.insert_value("handle_token", &token.to_variant());
    opts.insert_value("interactive", &false.to_variant());
    opts.insert_value("modal", &false.to_variant());
    let params = glib::Variant::tuple_from_iter(["".to_variant(), opts.end()]);
    let call = bus.call_sync(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    );
    let result = match call {
        Err(e) => Err(call_error(
            gio::DBusError::remote_error(&e).as_deref(),
            e.message(),
        )),
        Ok(_) => {
            let deadline = Instant::now() + Duration::from_secs(60);
            if pump(ctx, deadline, &|| got.borrow().is_some()) {
                match got.take() {
                    Some(Answer::Uri(uri)) => Ok(uri),
                    Some(Answer::Refused(1)) => Err(anyhow!("the portal request was cancelled")),
                    _ => Err(anyhow!("the portal could not take the screenshot")),
                }
            } else {
                Err(anyhow!("the portal did not answer"))
            }
        }
    };
    drop(subscription);
    drain(ctx);
    result
}

fn desktop() -> Result<RgbaImage> {
    let bus = bus()?;
    let ctx = glib::MainContext::new();
    let uri = ctx
        .with_thread_default(|| request(&bus, &ctx))
        .map_err(|_| anyhow!("cannot run a D-Bus loop on this thread"))??;
    let path = gio::File::for_uri(&uri)
        .path()
        .ok_or_else(|| anyhow!("the portal returned {uri}, not a local file"))?;
    let img = image::open(&path).with_context(|| format!("cannot read {}", path.display()));
    let _ = std::fs::remove_file(&path);
    let mut rgba = img?.to_rgba8();
    for p in rgba.pixels_mut() {
        p.0[3] = 255;
    }
    Ok(rgba)
}

pub fn grab(output: &str) -> Result<RgbaImage> {
    let layout = LAYOUT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if layout.len() > 1 && !layout.iter().any(|o| o.name == output) {
        bail!("output {output} is not in the known monitor layout");
    }
    let img = desktop()?;
    if layout.len() <= 1 {
        return Ok(img);
    }
    let c = output_crop(&layout, output, img.width(), img.height())
        .ok_or_else(|| anyhow!("cannot place {output} in the portal screenshot"))?;
    Ok(image::imageops::crop_imm(&img, c.x, c.y, c.w, c.h).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(name: &str, x: f64, y: f64, width: f64, height: f64) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn crops_an_output_out_of_the_desktop_image() {
        let layout = [
            out("A", 0.0, 0.0, 1920.0, 1080.0),
            out("B", 1920.0, 0.0, 1280.0, 720.0),
        ];
        assert_eq!(
            output_crop(&layout, "B", 3200, 1080),
            Some(PixelRect {
                x: 1920,
                y: 0,
                w: 1280,
                h: 720
            })
        );
        assert_eq!(
            output_crop(&layout, "A", 6400, 2160),
            Some(PixelRect {
                x: 0,
                y: 0,
                w: 3840,
                h: 2160
            })
        );
        assert_eq!(output_crop(&layout, "C", 3200, 1080), None);
        assert_eq!(output_crop(&layout, "A", 0, 0), None);
    }

    #[test]
    fn missing_portal_names_the_packages() {
        let gone = call_error(Some("org.freedesktop.DBus.Error.ServiceUnknown"), "x");
        assert!(gone.to_string().contains("xdg-desktop-portal-kde"));
        let slow = call_error(None, "Timeout was reached");
        assert_eq!(
            slow.to_string(),
            "org.freedesktop.portal.Screenshot failed: Timeout was reached"
        );
    }

    #[test]
    fn crop_handles_negative_origins() {
        let layout = [
            out("L", -1280.0, 0.0, 1280.0, 1024.0),
            out("R", 0.0, 0.0, 1920.0, 1080.0),
        ];
        assert_eq!(
            output_crop(&layout, "R", 3200, 1080),
            Some(PixelRect {
                x: 1280,
                y: 0,
                w: 1920,
                h: 1080
            })
        );
    }
}
