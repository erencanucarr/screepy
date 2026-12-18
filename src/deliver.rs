use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context, Result};
use gtk4::{gio, glib};
use image::RgbaImage;

use crate::app::App;
use crate::capture;
use crate::compositor::OutputInfo;
use crate::config::{Config, Format};
use crate::files;
use crate::geom::PixelRect;
use crate::i18n::Strings;
use crate::notify;
use crate::shot::{Area, ResultKind, ShotResult};
use crate::window::Output;
use crate::{clipboard, ui};

fn clear_clips(keep: &std::path::Path) {
    let Ok(dir) = std::fs::read_dir(files::runtime_dir()) else {
        return;
    };
    for e in dir.flatten() {
        let p = e.path();
        let name = e.file_name();
        if name.to_string_lossy().starts_with("screepy-clip-") && p != keep {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn store_photo(
    img: &RgbaImage,
    copy_only: bool,
    config: &Config,
    t: &Strings,
) -> Result<PathBuf> {
    let rgb = files::opaque(img);
    let encoded = if copy_only {
        files::Encoded {
            format: Format::Png,
            bytes: files::encode(&rgb, Format::Png, 100)?,
        }
    } else {
        files::encode_shot(&rgb, &config.screenshot)?
    };
    let path = if copy_only {
        let stem = format!("screepy-clip-{}", files::stamp());
        files::reserve(&files::runtime_dir(), &stem, "png")?
    } else {
        files::reserve(
            &files::pictures(config, t)?,
            &files::name(config, crate::shot::Kind::Photo),
            encoded.format.ext(),
        )?
    };
    files::write_atomic(&path, &encoded.bytes).inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
    })?;
    let bytes = encoded.png(&rgb)?;
    if copy_only {
        clear_clips(&path);
    } else {
        clipboard::snapshot("image/png", &bytes);
    }
    clipboard::copy_png(bytes)?;
    Ok(path)
}

pub fn photo(app: &Rc<App>, img: RgbaImage, copy_only: bool, what: String, area: Option<Area>) {
    let config = app.config.borrow().clone();
    let t = app.t;
    let dims = format!("{} × {}", img.width(), img.height());
    let app = app.clone();
    glib::spawn_future_local(async move {
        let saved = gio::spawn_blocking(move || store_photo(&img, copy_only, &config, t)).await;
        match saved {
            Ok(Ok(path)) => {
                let mut r = ShotResult::new(if copy_only {
                    ResultKind::Copy
                } else {
                    ResultKind::Photo
                });
                r.image = Some(path.clone());
                r.file = Some(path);
                r.what = what;
                r.dims = dims;
                r.area = area;
                app.card.show(&app, r);
            }
            Ok(Err(e)) => notify::failure(t.app, t.save_failed, &e),
            Err(_) => notify::failure(
                t.app,
                t.save_failed,
                &anyhow::anyhow!("the save thread crashed"),
            ),
        }
    });
}

pub fn grab(
    app: &Rc<App>,
    output: String,
) -> impl std::future::Future<Output = Result<capture::Frame>> {
    let comp = app.compositor.clone();
    async move {
        gio::spawn_blocking(move || capture::grab_output(&output, comp.as_ref()))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the capture thread crashed")))
    }
}

pub fn delayed_photo(
    app: &Rc<App>,
    outputs: Vec<OutputInfo>,
    k: Option<f64>,
    crop: PixelRect,
    delay: u32,
    what: String,
    area: Area,
) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future_seconds(delay).await;
        app.pins.settle().await;
        let job = gio::spawn_blocking(move || {
            let frames = capture::grab_outputs(&outputs, "", None)?;
            anyhow::Ok(capture::desktop(&outputs, &frames, k))
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the capture thread crashed")));
        match job {
            Ok(frame) => photo(&app, frame.crop(crop), false, what, Some(area)),
            Err(e) => {
                notify::failure(app.t.app, app.t.failed, &e);
            }
        }
    });
}

pub fn screen(app: &Rc<App>) {
    let Some(monitor) = app.focused_monitor() else {
        notify::failure(
            app.t.app,
            app.t.failed,
            &anyhow::anyhow!("no monitor found"),
        );
        return;
    };
    let info = ui::output_info(&monitor);
    let what = format!("{} · {}", app.t.modes[2], files::clock());
    let app = app.clone();
    app.set_capturing(true);
    glib::spawn_future_local(async move {
        app.pins.settle().await;
        let grabbed = grab(&app, info.name.clone()).await;
        app.set_capturing(false);
        match grabbed {
            Ok(frame) => {
                let img = frame.image.as_ref().clone();
                let area = Area {
                    output: info.name.clone(),
                    rect: crate::geom::Rect::new(0.0, 0.0, info.width, info.height),
                };
                photo(&app, img, false, what, Some(area));
            }
            Err(e) => {
                notify::failure(app.t.app, app.t.failed, &e);
            }
        }
    });
}

// `screepy screen --output`: runs in the calling process, so it needs no daemon and shows no card.
pub fn screen_to(all: bool, output: &Output, copy: bool) -> Result<()> {
    let frame = grab_screen(all).inspect_err(|e| {
        crate::log::record(crate::log::Level::Error, &format!("screen: {e:#}"));
    })?;
    crate::window::deliver(&files::opaque(&frame.image), output, copy)
}

fn grab_screen(all: bool) -> Result<capture::Frame> {
    // Without this GTK falls back to X11 and could capture another desktop.
    gtk4::gdk::set_allowed_backends("wayland");
    gtk4::init().context("cannot connect to the display")?;
    let outputs: Vec<OutputInfo> = ui::monitors().iter().map(ui::output_info).collect();
    let comp = crate::compositor::detect();
    let focused = comp
        .focused_output()
        .and_then(|n| outputs.iter().find(|o| o.name == n))
        .or(outputs.first())
        .context("no monitor found")?;
    if all {
        let frames = capture::grab_outputs(&outputs, &focused.name, Some(comp.as_ref()))?;
        Ok(capture::desktop(&outputs, &frames, None))
    } else {
        // The KWin portal fallback crops the desktop to this output by the layout.
        crate::kwin::set_layout(&outputs);
        capture::grab_output(&focused.name, comp.as_ref())
    }
}

pub fn screen_all(app: &Rc<App>) {
    let monitors = ui::monitors();
    if monitors.is_empty() {
        notify::failure(
            app.t.app,
            app.t.failed,
            &anyhow::anyhow!("no monitor found"),
        );
        return;
    }
    let outputs: Vec<OutputInfo> = monitors.iter().map(ui::output_info).collect();
    let focused = app
        .focused_monitor()
        .map(|m| ui::output_info(&m))
        .unwrap_or_else(|| outputs[0].clone());
    let what = format!("{} · {}", app.t.modes[2], files::clock());
    let app = app.clone();
    app.set_capturing(true);
    glib::spawn_future_local(async move {
        app.pins.settle().await;
        let comp = app.compositor.clone();
        let name = focused.name.clone();
        let job = gio::spawn_blocking(move || {
            let frames = capture::grab_outputs(&outputs, &name, Some(comp.as_ref()))?;
            anyhow::Ok(capture::desktop(&outputs, &frames, None))
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the capture thread crashed")));
        app.set_capturing(false);
        match job {
            Ok(frame) => {
                let area = Area {
                    output: focused.name.clone(),
                    rect: crate::geom::Rect::new(0.0, 0.0, focused.width, focused.height),
                };
                photo(&app, frame.image.as_ref().clone(), false, what, Some(area));
            }
            Err(e) => {
                notify::failure(app.t.app, app.t.failed, &e);
            }
        }
    });
}
