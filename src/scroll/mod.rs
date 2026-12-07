pub mod place;
pub mod stitch;
pub mod surface;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use gtk4::{gdk, glib, gsk, prelude::*};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ImageEncoder, RgbImage, RgbaImage};

use crate::app::{self, App};
use crate::compositor::OutputInfo;
use crate::config::Config;
use crate::geom::{self, PixelRect, Rect};
use crate::i18n::Strings;
use crate::shot::{Area, Kind, ResultKind, ShotResult};
use crate::ui::draw;
use crate::ui::paint::PaintArea;
use crate::ui::widgets::{Tone, ToolButton, Toolbar};
use crate::{capture, clipboard, files, notify, ui};

use place::Spot;
use stitch::{Step, Stitch};

#[derive(Clone, Debug)]
pub struct ScrollRequest {
    pub output: OutputInfo,
    pub area: Rect,
    pub crop: PixelRect,
    pub k: f64,
}

// ---- worker

const RUN: u8 = 0;
const DONE: u8 = 1;
const CANCEL: u8 = 2;

enum Event {
    Frame {
        rows: u32,
        preview: Option<RgbaImage>,
    },
    State(Step),
    Saving,
    Saved {
        path: PathBuf,
        w: u32,
        h: u32,
    },
    Failed,
}

fn send(epoch: u64, ev: Event) {
    glib::MainContext::default().invoke(move || {
        if let Some(app) = app::current() {
            app.scroller.event(&app, epoch, ev);
        }
    });
}

struct Job {
    epoch: u64,
    output: OutputInfo,
    area: Rect,
    interval: Duration,
    max: u32,
    ctl: Arc<AtomicU8>,
    config: Config,
    t: &'static Strings,
}

fn grab(output: &OutputInfo, area: &Rect) -> Result<RgbaImage> {
    let img = capture::grab_unparked(&output.name)?;
    let c = geom::crop(area, output.width, output.height, img.width(), img.height())
        .context("empty region")?;
    Ok(image::imageops::crop_imm(&img, c.x, c.y, c.w, c.h).to_image())
}

fn pause(ctl: &AtomicU8, until: Instant) -> u8 {
    loop {
        let c = ctl.load(Ordering::Relaxed);
        let now = Instant::now();
        if c != RUN || now >= until {
            return c;
        }
        std::thread::sleep((until - now).min(Duration::from_millis(10)));
    }
}

fn work(job: Job) {
    let mut st = Stitch::new(job.max);
    let mut fails = 0;
    let mut last = None;
    loop {
        let t0 = Instant::now();
        match grab(&job.output, &job.area) {
            Err(e) => {
                crate::log_error!("{e:#}");
                fails += 1;
                if fails >= 5 {
                    send(job.epoch, Event::Failed);
                    return;
                }
            }
            Ok(img) => {
                fails = 0;
                let before = st.height();
                let m = st.push(&img);
                if st.height() != before || before == 0 || m.step == Step::Grow {
                    send(
                        job.epoch,
                        Event::Frame {
                            rows: st.height(),
                            preview: st.preview(),
                        },
                    );
                    last = Some(Step::Moved);
                } else if last != Some(m.step) {
                    send(job.epoch, Event::State(m.step));
                    last = Some(m.step);
                }
                if st.full() {
                    break;
                }
            }
        }
        match pause(&job.ctl, t0 + job.interval) {
            CANCEL => return,
            DONE => break,
            _ => {}
        }
    }
    if job.ctl.load(Ordering::Relaxed) == CANCEL {
        return;
    }
    send(job.epoch, Event::Saving);
    let ev = match st
        .into_image()
        .map(|img| save(&img, &job.config, job.t, &job.ctl))
    {
        Some(Ok((path, w, h))) => Event::Saved { path, w, h },
        Some(Err(e)) => {
            crate::log_error!("{e:#}");
            Event::Failed
        }
        None => Event::Failed,
    };
    if job.ctl.load(Ordering::Relaxed) != CANCEL {
        send(job.epoch, ev);
    }
}

fn save(
    img: &RgbImage,
    config: &Config,
    t: &Strings,
    ctl: &AtomicU8,
) -> Result<(PathBuf, u32, u32)> {
    let cancelled = || ctl.load(Ordering::Relaxed) == CANCEL;
    let dir = files::pictures(config, t)?;
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )?;
    if cancelled() {
        bail!("cancelled");
    }
    let path = files::reserve(&dir, &files::stamp(), "png")?;
    let written = files::write_atomic(&path, &bytes);
    if written.is_err() || cancelled() {
        let _ = std::fs::remove_file(&path);
        written?;
        bail!("cancelled");
    }
    clipboard::snapshot("image/png", &bytes);
    clipboard::copy_png(bytes)?;
    Ok((path, img.width(), img.height()))
}

// ---- control surface

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Running,
    Saving,
}

struct Session {
    epoch: u64,
    output: OutputInfo,
    area: Rect,
    phase: Cell<Phase>,
    status: Cell<Step>,
    rows: Cell<u32>,
    ctl: Arc<AtomicU8>,
    wait: RefCell<Option<glib::SourceId>>,
    outline: gtk4::Window,
    frame: PaintArea,
    control: gtk4::Window,
    thumb: PaintArea,
    preview: Rc<RefCell<Option<gdk::Texture>>>,
    state: ToolButton,
    check: ToolButton,
    close: ToolButton,
    pill: gtk4::Label,
}

impl Session {
    fn lost(&self) -> bool {
        self.status.get() == Step::Lost
    }

    fn sync(&self, t: &Strings) {
        let saving = self.phase.get() == Phase::Saving;
        let status = if saving {
            t.scroll_saving
        } else {
            match self.status.get() {
                Step::Up => t.scroll_up,
                Step::Lost => t.scroll_lost,
                _ => t.scroll_down,
            }
        };
        let text = match self.status.get() {
            Step::Up | Step::Lost => status.to_owned(),
            _ if saving => status.to_owned(),
            _ if self.rows.get() > 0 => (t.scroll_height)(self.rows.get()),
            _ => status.to_owned(),
        };
        self.state.set_active(!saving);
        self.state.set_tone(if self.lost() {
            Tone::Danger
        } else {
            Tone::Plain
        });
        self.state.set_tip(status, "");
        self.check.button.set_sensitive(!saving);
        self.close.button.set_sensitive(!saving);
        self.pill.set_text(&text);
        if self.lost() {
            self.pill.add_css_class("hot");
        } else {
            self.pill.remove_css_class("hot");
        }
        self.frame.queue_draw();
        self.thumb.queue_draw();
    }

    fn close(&self) {
        self.ctl.store(CANCEL, Ordering::Relaxed);
        if let Some(id) = self.wait.take() {
            id.remove();
        }
        self.outline.destroy();
        self.control.destroy();
    }
}

fn thumb_area(app: &Rc<App>, preview: Rc<RefCell<Option<gdk::Texture>>>) -> PaintArea {
    let area = PaintArea::new();
    let btn = app.theme.borrow().m.btn;
    area.set_size_request(btn as i32, 52);
    area.set_can_target(false);
    let app = Rc::downgrade(app);
    area.set_draw(move |_, s, w, h| {
        let Some(app) = app.upgrade() else {
            return;
        };
        let t = app.theme.borrow();
        let r = Rect::new(
            (w - (t.m.btn - 4.0)) / 2.0,
            (h - 48.0) / 2.0,
            t.m.btn - 4.0,
            48.0,
        );
        s.push_rounded_clip(&draw::rounded(r.x, r.y, r.w, r.h, t.m.radius_sm));
        draw::fill(s, &r, t.c("ground"));
        if let Some(tex) = preview.borrow().as_ref() {
            let th = r.w * f64::from(tex.height()) / f64::from(tex.width().max(1));
            s.append_scaled_texture(
                tex,
                gsk::ScalingFilter::Trilinear,
                &draw::rect(r.x, r.bottom() - th, r.w, th),
            );
        }
        s.pop();
        draw::border(s, &r, t.m.radius_sm, 1.0, t.c("thumbEdge"));
    });
    area
}

struct Layout {
    host: gdk::Monitor,
    spot: Spot,
    area: Rect,
}

fn layout(scr: &gdk::Monitor, out: &OutputInfo, a: &Rect, bar: (f64, f64)) -> Layout {
    let others = surface::others(&out.name);
    let sizes: Vec<(f64, f64)> = others
        .iter()
        .map(|m| {
            let g = m.geometry();
            (f64::from(g.width()), f64::from(g.height()))
        })
        .collect();
    let spot = place::place((out.width, out.height), a, bar, &sizes);
    match &spot {
        Spot::Beside(_) => Layout {
            host: scr.clone(),
            spot,
            area: *a,
        },
        Spot::Other { index, .. } => Layout {
            host: others.get(*index).cloned().unwrap_or_else(|| scr.clone()),
            spot,
            area: *a,
        },
        Spot::Inside { area, .. } => Layout {
            host: scr.clone(),
            area: *area,
            spot,
        },
    }
}

#[derive(Default)]
pub struct Scroller {
    session: RefCell<Option<Rc<Session>>>,
    epoch: Cell<u64>,
}

impl Scroller {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn busy(&self) -> bool {
        self.session.borrow().is_some()
    }

    fn current(&self) -> Option<Rc<Session>> {
        self.session.borrow().clone()
    }

    pub fn start(&self, app: &Rc<App>, req: ScrollRequest) {
        if self.busy() {
            return;
        }
        let Some(scr) = ui::monitor_named(&req.output.name) else {
            notify::send(app.t.app, app.t.scroll_failed, "");
            return;
        };
        surface::install_css(&app.theme.borrow());
        let t = app.t;
        let a = Rect::new(
            req.area.x.round(),
            req.area.y.round(),
            req.area.w.round(),
            req.area.h.round(),
        );

        let bar = Toolbar::new(true);
        let preview: Rc<RefCell<Option<gdk::Texture>>> = Rc::default();
        let thumb = thumb_area(app, preview.clone());
        bar.group().add(&thumb);
        let g = bar.group();
        let state = ToolButton::new("scroll", t.scroll_down, "");
        state.set_active(true);
        let check = ToolButton::new("check", t.tip("check"), "Enter");
        check.set_tone(Tone::Accent);
        let close = ToolButton::new("close", t.tip("close"), "Esc");
        close.set_tone(Tone::Danger);
        g.add(&state.button);
        g.add(&check.button);
        g.add(&close.button);
        let pill = ui::widgets::pill_label(t.scroll_down);
        pill.set_valign(gtk4::Align::Start);
        pill.set_margin_top(8);

        let control = surface::layer_window(app, &scr, KeyboardMode::OnDemand);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.append(&bar.root);
        control.set_child(Some(&row));
        let bar_size = surface::measure(&bar.root);
        let bar_size = (bar_size.0.max(1.0), bar_size.1.max(1.0));
        let pill_w = [
            t.scroll_down.to_owned(),
            t.scroll_up.to_owned(),
            t.scroll_lost.to_owned(),
            t.scroll_saving.to_owned(),
            (t.scroll_height)(app.config.borrow().scroll.max_height),
        ]
        .iter()
        .map(|s| {
            pill.set_text(s);
            surface::measure(&pill).0.ceil()
        })
        .fold(0.0, f64::max);
        pill.set_text(t.scroll_down);

        let lay = layout(&scr, &req.output, &a, bar_size);
        let area = lay.area;
        let outside = lay.spot.outside();
        let spot = match lay.spot {
            Spot::Beside(p) | Spot::Inside { at: p, .. } | Spot::Other { at: p, .. } => p,
        };
        let same = lay.host == scr;
        let hg = lay.host.geometry();
        let (hw, hh) = (f64::from(hg.width()), f64::from(hg.height()));
        let rx = spot.x + bar_size.0 + 8.0;
        let fits = rx + pill_w <= hw - 8.0 && !(same && spot.x < area.x);
        let lx = if fits { rx } else { spot.x - pill_w - 8.0 };
        let py = spot.y + 8.0;
        let clear = !same
            || lx + pill_w <= area.x - 2.0
            || lx >= area.right() + 2.0
            || py + 22.0 <= area.y - 2.0
            || py >= area.bottom() + 2.0;
        let shown = outside && clear && lx >= 8.0;
        let (x0, cw) = if !shown {
            (spot.x, bar_size.0)
        } else {
            let slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            slot.set_size_request(pill_w as i32, -1);
            slot.set_valign(gtk4::Align::Start);
            pill.set_hexpand(true);
            slot.append(&pill);
            if fits {
                pill.set_halign(gtk4::Align::Start);
                row.append(&slot);
            } else {
                pill.set_halign(gtk4::Align::End);
                row.prepend(&slot);
            }
            (spot.x.min(lx), bar_size.0 + 8.0 + pill_w)
        };
        pill.set_visible(shown);
        control.set_monitor(Some(&lay.host));
        let frame_at = surface::frame_for((hw, hh), x0, spot.y, cw, bar_size.1.max(30.0));
        surface::put(&control, &row, frame_at);
        surface::input_only(
            &control,
            vec![bar.root.clone().upcast(), pill.clone().upcast()],
        );

        let outline = surface::layer_window(app, &scr, KeyboardMode::None);
        surface::fullscreen(&outline);
        surface::click_through(&outline);
        let frame = PaintArea::new();
        frame.set_can_target(false);
        outline.set_child(Some(&frame));

        let epoch = self.epoch.get() + 1;
        self.epoch.set(epoch);
        let session = Rc::new(Session {
            epoch,
            output: req.output.clone(),
            area,
            phase: Cell::new(Phase::Waiting),
            status: Cell::new(Step::Same),
            rows: Cell::new(0),
            ctl: Arc::new(AtomicU8::new(RUN)),
            wait: RefCell::new(None),
            outline,
            frame: frame.clone(),
            control,
            thumb,
            preview,
            state,
            check,
            close,
            pill,
        });

        let weak = Rc::downgrade(&session);
        let app_w = Rc::downgrade(app);
        frame.set_draw(move |_, s, _, _| {
            let (Some(se), Some(app)) = (weak.upgrade(), app_w.upgrade()) else {
                return;
            };
            let t = app.theme.borrow();
            let a = se.area;
            let c = t.c(if se.lost() { "hot" } else { "frame" });
            draw::border(
                s,
                &Rect::new(a.x - 1.0, a.y - 1.0, a.w + 2.0, a.h + 2.0),
                0.0,
                1.0,
                c,
            );
        });

        let on = |app: &Rc<App>, f: fn(&Scroller, &Rc<App>)| {
            let app = Rc::downgrade(app);
            move || {
                if let Some(app) = app.upgrade() {
                    f(&app.scroller, &app);
                }
            }
        };
        session.check.on_click(on(app, Scroller::finish));
        session.close.on_click(on(app, Scroller::cancel));
        let keys = gtk4::EventControllerKey::new();
        let app_k = Rc::downgrade(app);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(app) = app_k.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match key {
                gdk::Key::Escape => app.scroller.cancel(&app),
                gdk::Key::Return | gdk::Key::KP_Enter => app.scroller.finish(&app),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        session.control.add_controller(keys);

        session.sync(t);
        session.outline.present();
        session.control.present();

        let job = Job {
            epoch,
            output: req.output,
            area,
            interval: Duration::from_millis(u64::from(app.config.borrow().scroll.interval.max(30))),
            max: app.config.borrow().scroll.max_height,
            ctl: session.ctl.clone(),
            config: app.config.borrow().clone(),
            t,
        };
        let weak = Rc::downgrade(&session);
        let id = glib::timeout_add_local_once(Duration::from_millis(300), move || {
            let Some(se) = weak.upgrade() else {
                return;
            };
            se.wait.take();
            se.phase.set(Phase::Running);
            if std::thread::Builder::new()
                .name("screepy-scroll".into())
                .spawn(move || work(job))
                .is_err()
            {
                send(se.epoch, Event::Failed);
            }
        });
        session.wait.replace(Some(id));
        self.session.replace(Some(session));
    }

    fn end(&self) -> Option<Rc<Session>> {
        let se = self.session.take()?;
        se.close();
        Some(se)
    }

    pub fn finish(&self, app: &Rc<App>) {
        let Some(se) = self.current() else {
            return;
        };
        match se.phase.get() {
            Phase::Waiting => self.cancel(app),
            Phase::Saving => {}
            Phase::Running => {
                se.phase.set(Phase::Saving);
                se.ctl.store(DONE, Ordering::Relaxed);
                se.sync(app.t);
            }
        }
    }

    pub fn shutdown(&self) {
        self.end();
    }

    pub fn cancel(&self, _app: &Rc<App>) {
        if self
            .current()
            .is_some_and(|se| se.phase.get() != Phase::Saving)
        {
            self.end();
        }
    }

    fn event(&self, app: &Rc<App>, epoch: u64, ev: Event) {
        let Some(se) = self.current().filter(|s| s.epoch == epoch) else {
            return;
        };
        let t = app.t;
        match ev {
            Event::Frame { rows, preview } => {
                se.rows.set(rows);
                se.status.set(Step::Moved);
                se.preview.replace(preview.map(surface::texture));
                se.sync(t);
            }
            Event::State(step) => {
                se.status.set(step);
                se.sync(t);
            }
            Event::Saving => {
                se.phase.set(Phase::Saving);
                se.sync(t);
            }
            Event::Saved { path, w, h } => {
                self.end();
                let mut r = ShotResult::new(ResultKind::Photo);
                r.image = Some(path.clone());
                r.file = Some(path);
                r.what = format!("{} · {}", t.kind(Kind::Scroll), files::clock());
                r.dims = format!("{w} × {h}");
                r.area = Some(Area {
                    output: se.output.name.clone(),
                    rect: se.area,
                });
                app.card.show(app, r);
            }
            Event::Failed => {
                self.end();
                notify::send(t.app, t.scroll_failed, "");
            }
        }
    }
}
