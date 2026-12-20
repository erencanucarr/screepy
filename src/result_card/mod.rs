pub mod thumb;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk4::{gdk, gio, glib, pango, prelude::*};

use crate::app::App;
use crate::geom::{Point, Rect};
use crate::shot::{ResultKind, ShotResult};
use crate::ui::anim::{self, Anim, Timer};
use crate::ui::paint::PaintArea;
use crate::ui::widgets::{Tone, ToolButton, Toolbar};
use crate::ui::{self, draw, kit};
use crate::{clipboard, desk, files, notify};

const EDGE_GAP: f64 = 24.0;
const SLIDE: f64 = 48.0;
const FLASH_MS: u32 = 700;
const COPIED_MS: u32 = 1400;
const MEDIA_MS: u32 = 5000;
const SCAN_MS: u32 = 3200;

// ---- pure gesture rules

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    None,
    Horizontal,
    Vertical,
}

pub fn lock_axis(dx: f64, dy: f64) -> Axis {
    if dx.hypot(dy) < 6.0 {
        Axis::None
    } else if dx.abs() > dy.abs() {
        Axis::Horizontal
    } else {
        Axis::Vertical
    }
}

pub fn rubber(d: f64) -> f64 {
    if d > 0.0 { d } else { d * 0.2 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    Activate,
    Dismiss,
    Delete,
    Back,
}

pub fn release(axis: Axis, dx: f64, dy: f64) -> Release {
    if axis == Axis::None {
        Release::Activate
    } else if dx > 90.0 {
        Release::Dismiss
    } else if dy > 80.0 {
        Release::Delete
    } else {
        Release::Back
    }
}

pub fn fade_out(dx: f64, dy: f64) -> f64 {
    1.0 - (dx.max(dy) / 260.0).clamp(0.0, 1.0)
}

fn is_media(kind: ResultKind) -> bool {
    matches!(
        kind,
        ResultKind::Photo | ResultKind::Video | ResultKind::Gif
    )
}

fn is_pinnable(kind: ResultKind) -> bool {
    matches!(kind, ResultKind::Photo | ResultKind::Gif)
}

// ---- result card

#[derive(Default)]
pub struct ResultCard {
    cur: RefCell<Option<Rc<Card>>>,
    generation: Cell<u64>,
}

impl ResultCard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn show(&self, app: &Rc<App>, result: ShotResult) {
        self.hide();
        if !app.config.borrow().card.enable
            && matches!(
                result.kind,
                ResultKind::Photo | ResultKind::Copy | ResultKind::Video | ResultKind::Gif
            )
        {
            return;
        }
        let generation = self.generation.get();
        let monitor = result
            .area
            .as_ref()
            .and_then(|a| ui::monitor_named(&a.output))
            .or_else(|| app.focused_monitor());
        let Some(monitor) = monitor else {
            return;
        };
        let density = monitor.scale().max(1.0) * 2.0;
        let source = result.image.clone();
        let app = app.clone();
        glib::spawn_future_local(async move {
            let thumb = match source {
                Some(path) => gio::spawn_blocking(move || thumb::make(&path, density))
                    .await
                    .ok()
                    .and_then(Result::ok),
                None => None,
            };
            if app.card.generation.get() != generation {
                return;
            }
            let card = Card::open(&app, &monitor, result, thumb);
            app.card.cur.replace(Some(card));
        });
    }

    pub fn hide(&self) {
        self.generation.set(self.generation.get() + 1);
        let card = self.cur.borrow_mut().take();
        if let Some(c) = card {
            c.destroy();
        }
    }

    fn forget(&self, card: &Card) {
        let mine = self
            .cur
            .borrow()
            .as_ref()
            .is_some_and(|c| std::ptr::eq(Rc::as_ptr(c), card));
        if mine {
            self.cur.replace(None);
        }
    }
}

// ---- card surface

struct Card {
    app: Weak<App>,
    result: ShotResult,
    output: String,
    size: (f64, f64),
    window: gtk4::Window,
    root: gtk4::Overlay,
    flash_area: PaintArea,
    fixed: gtk4::Fixed,
    frame: gtk4::Box,
    thumb: PaintArea,
    texture: Option<gdk::Texture>,
    copy_btn: ToolButton,
    frame_size: Cell<(f64, f64)>,
    t: Cell<f64>,
    dx: Cell<f64>,
    dy: Cell<f64>,
    flash: Cell<f64>,
    live: Cell<bool>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    ignore: Cell<bool>,
    axis: Cell<Axis>,
    closed: Cell<bool>,
    dnd: RefCell<Option<gdk::Drag>>,
    show_fx: Anim,
    flash_fx: Anim,
    out: Anim,
    back: Anim,
    timer: Timer,
    copied_reset: Timer,
    me: Weak<Card>,
}

impl Card {
    fn open(
        app: &Rc<App>,
        monitor: &gdk::Monitor,
        result: ShotResult,
        thumb: Option<thumb::Thumb>,
    ) -> Rc<Card> {
        let t = app.t;
        let window =
            kit::layer_window(&app.gtk, monitor, app.compositor.layer_namespace("screepy"));
        let root = gtk4::Overlay::new();
        let flash_area = PaintArea::new();
        flash_area.set_hexpand(true);
        flash_area.set_vexpand(true);
        flash_area.set_can_target(false);
        let fixed = gtk4::Fixed::new();
        root.set_child(Some(&flash_area));
        root.add_overlay(&fixed);
        window.set_child(Some(&root));

        let (sw, sh) = thumb.as_ref().map_or((0.0, 0.0), |th| {
            (f64::from(th.source.0), f64::from(th.source.1))
        });
        let thumb_size = thumb::frame_size(sw, sh, thumb::MAX_W, thumb::MAX_H);
        let texture = thumb.as_ref().map(|th| kit::texture(&th.image));

        let frame = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        frame.add_css_class("thumbcard");
        frame.set_cursor_from_name(Some("pointer"));
        let thumb_area = PaintArea::new();
        thumb_area.set_size_request(thumb_size.0 as i32, thumb_size.1 as i32);
        thumb_area.set_halign(gtk4::Align::Center);
        frame.append(&thumb_area);

        let info = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        info.set_size_request(thumb_size.0.max(248.0) as i32, -1);
        let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let dims = gtk4::Label::new(Some(&result.dims));
        dims.add_css_class("dims");
        dims.set_hexpand(true);
        dims.set_xalign(0.0);
        dims.set_ellipsize(pango::EllipsizeMode::End);
        dims.set_margin_start(4);
        let what = gtk4::Label::new(Some(&result.what));
        what.add_css_class("what");
        what.set_margin_end(4);
        head.append(&dims);
        head.append(&what);
        info.append(&head);

        if result.kind == ResultKind::Text && !result.empty && !result.body.is_empty() {
            let body = gtk4::Label::new(Some(&result.body));
            body.add_css_class("body");
            body.set_xalign(0.0);
            body.set_wrap(true);
            body.set_wrap_mode(pango::WrapMode::WordChar);
            body.set_lines(4);
            body.set_ellipsize(pango::EllipsizeMode::End);
            body.set_max_width_chars(1);
            body.set_hexpand(true);
            body.set_margin_start(4);
            body.set_margin_end(4);
            info.append(&body);
        }

        let status_text = match (result.kind, result.empty) {
            (ResultKind::Text, true) => t.text_none,
            (ResultKind::Text, false) => t.text_copied,
            (ResultKind::Qr, true) => t.qr_none,
            (ResultKind::Qr, false) => t.qr_copied,
            (ResultKind::Gif, _) => t.gif_saved,
            (ResultKind::Video, _) => t.video_saved,
            (ResultKind::Copy, _) => t.photo_copied,
            (ResultKind::Photo, _) => t.photo_saved,
        };
        let status = gtk4::Label::new(Some(status_text));
        status.add_css_class("status");
        if result.empty {
            status.add_css_class("empty");
        }
        status.set_xalign(0.0);
        status.set_wrap(true);
        status.set_max_width_chars(1);
        status.set_hexpand(true);
        status.set_margin_start(4);
        status.set_margin_end(4);
        info.append(&status);

        let media = is_media(result.kind);
        let bar = Toolbar::new(false);
        bar.root.add_css_class("bare");
        let open_btn = ToolButton::new("open", t.tip("open"), "");
        let copy_btn = ToolButton::new("copy", t.tip("copy"), "");
        let pin_btn = ToolButton::new("pin", t.tip("pin"), "");
        let folder_btn = ToolButton::new("folder", t.tip("folder"), "");
        let trash_btn = ToolButton::new("trash", t.tip("trash"), "");
        trash_btn.set_tone(Tone::Danger);
        if media {
            let g = bar.group();
            g.add(&open_btn.button);
            g.add(&copy_btn.button);
            if is_pinnable(result.kind) {
                g.add(&pin_btn.button);
            }
            g.add(&folder_btn.button);
            g.add(&trash_btn.button);
        }
        let close_btn = ToolButton::new("close", t.tip("dismiss"), "");
        bar.group().add(&close_btn.button);
        info.append(&bar.root);
        frame.append(&info);
        fixed.put(&frame, 0.0, 0.0);

        let g = monitor.geometry();
        let card = Rc::new_cyclic(|me| Card {
            app: Rc::downgrade(app),
            output: monitor
                .connector()
                .map(|s| s.to_string())
                .unwrap_or_default(),
            result,
            size: (f64::from(g.width()), f64::from(g.height())),
            window,
            root,
            flash_area,
            fixed,
            frame,
            thumb: thumb_area,
            texture,
            copy_btn,
            frame_size: Cell::new((0.0, 0.0)),
            t: Cell::new(0.0),
            dx: Cell::new(0.0),
            dy: Cell::new(0.0),
            flash: Cell::new(1.0),
            live: Cell::new(true),
            hovered: Cell::new(false),
            pressed: Cell::new(false),
            ignore: Cell::new(false),
            axis: Cell::new(Axis::None),
            closed: Cell::new(false),
            dnd: RefCell::new(None),
            show_fx: Anim::new(),
            flash_fx: Anim::new(),
            out: Anim::new(),
            back: Anim::new(),
            timer: Timer::new(),
            copied_reset: Timer::new(),
            me: me.clone(),
        });

        let bind = |b: &ToolButton, f: fn(&Card)| {
            let w = card.me.clone();
            b.on_click(move || {
                if let Some(c) = w.upgrade() {
                    f(&c);
                }
            });
        };
        bind(&open_btn, Card::open_file);
        bind(&card.copy_btn, Card::copy);
        bind(&pin_btn, Card::pin);
        bind(&folder_btn, Card::reveal);
        bind(&trash_btn, Card::remove);
        bind(&close_btn, |c| c.dismiss(false));

        card.wire();
        card.measure();
        WidgetExt::realize(&card.window);
        card.layout();
        card.window.present();
        card.start();
        card
    }

    fn weak(&self) -> Weak<Card> {
        self.me.clone()
    }

    fn app(&self) -> Option<Rc<App>> {
        self.app.upgrade()
    }

    fn anim_ms(&self) -> u32 {
        self.app().map_or(160, |a| a.theme.borrow().m.anim)
    }

    fn media(&self) -> bool {
        is_media(self.result.kind)
    }

    fn file(&self) -> Option<PathBuf> {
        self.result
            .file
            .clone()
            .or_else(|| self.result.image.clone())
    }

    // ---- wiring

    fn wire(&self) {
        let w = self.weak();
        self.flash_area.set_draw(move |_, s, _, _| {
            if let Some(c) = w.upgrade() {
                c.draw_flash(s);
            }
        });
        let w = self.weak();
        self.thumb.set_draw(move |area, s, width, height| {
            if let Some(c) = w.upgrade() {
                c.draw_thumb(area, s, width, height);
            }
        });

        let hover = gtk4::EventControllerMotion::new();
        let w = self.weak();
        hover.connect_enter(move |_, _, _| {
            if let Some(c) = w.upgrade() {
                c.hovered.set(true);
                c.arm();
                c.thumb.queue_draw();
            }
        });
        let w = self.weak();
        hover.connect_leave(move |_| {
            if let Some(c) = w.upgrade() {
                c.hovered.set(false);
                c.arm();
                c.thumb.queue_draw();
            }
        });
        self.frame.add_controller(hover);

        let drag = gtk4::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let w = self.weak();
        drag.connect_drag_begin(move |g, x, y| {
            let Some(c) = w.upgrade() else { return };
            let p = Point::new(x, y);
            let on_button = c
                .root
                .pick(x, y, gtk4::PickFlags::DEFAULT)
                .and_then(|wd| wd.ancestor(gtk4::Button::static_type()))
                .is_some();
            if !c.frame_rect().contains(p) || on_button || c.out.running() {
                c.ignore.set(true);
                g.set_state(gtk4::EventSequenceState::Denied);
                return;
            }
            c.ignore.set(false);
            c.axis.set(Axis::None);
            c.back.stop();
            c.pressed.set(true);
            c.arm();
        });
        let w = self.weak();
        drag.connect_drag_update(move |g, ox, oy| {
            if let Some(c) = w.upgrade() {
                c.dragged(g, ox, oy);
            }
        });
        let w = self.weak();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(c) = w.upgrade() {
                c.released();
            }
        });
        self.root.add_controller(drag);
    }

    // ---- geometry

    fn measure(&self) {
        let (_, w, _, _) = self.frame.measure(gtk4::Orientation::Horizontal, -1);
        let (_, h, _, _) = self.frame.measure(gtk4::Orientation::Vertical, w);
        self.frame_size.set((f64::from(w), f64::from(h)));
    }

    fn base(&self) -> (f64, f64) {
        let (w, h) = self.frame_size.get();
        (self.size.0 - EDGE_GAP - w, self.size.1 - EDGE_GAP - h)
    }

    fn frame_rect(&self) -> Rect {
        let (bx, by) = self.base();
        let (w, h) = self.frame_size.get();
        Rect::new(
            bx + SLIDE * (1.0 - self.t.get()) + self.dx.get(),
            by + self.dy.get(),
            w,
            h,
        )
    }

    fn doom(&self) -> f64 {
        if self.media() {
            (self.dy.get() / 80.0).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn layout(&self) {
        if self.closed.get() {
            return;
        }
        let r = self.frame_rect();
        self.fixed.move_(&self.frame, r.x, r.y);
        self.frame
            .set_opacity(self.t.get() * fade_out(self.dx.get(), self.dy.get()));
        kit::set_input(&self.window, &[r]);
        self.thumb.queue_draw();
    }

    // ---- life cycle

    fn start(&self) {
        let w = self.weak();
        self.show_fx.start(
            self.anim_ms(),
            anim::out_cubic,
            move |e| {
                if let Some(c) = w.upgrade() {
                    c.t.set(e);
                    c.layout();
                }
            },
            || {},
        );
        let w = self.weak();
        self.flash_fx.start(
            FLASH_MS,
            anim::out_quad,
            move |e| {
                if let Some(c) = w.upgrade() {
                    c.flash.set(1.0 - e);
                    c.flash_area.queue_draw();
                }
            },
            || {},
        );
        self.arm();
    }

    fn arm(&self) {
        self.timer.stop();
        if !self.live.get() || self.hovered.get() || self.pressed.get() {
            return;
        }
        let ms = if self.media() { MEDIA_MS } else { SCAN_MS };
        let w = self.weak();
        self.timer.start(ms, move || {
            if let Some(c) = w.upgrade() {
                c.dismiss(false);
            }
        });
    }

    fn destroy(&self) {
        if self.closed.replace(true) {
            return;
        }
        for a in [&self.show_fx, &self.flash_fx, &self.out, &self.back] {
            a.stop();
        }
        self.timer.stop();
        self.copied_reset.stop();
        self.dnd.replace(None);
        self.window.set_visible(false);
        self.window.destroy();
    }

    fn hide(&self) {
        self.destroy();
        if let Some(app) = self.app() {
            app.card.forget(self);
        }
    }

    fn dismiss(&self, down: bool) {
        if self.closed.get() || self.out.running() {
            return;
        }
        self.live.set(false);
        self.timer.stop();
        self.show_fx.stop();
        self.back.stop();
        let (bx, by) = self.base();
        let (x0, y0) = (self.dx.get(), self.dy.get());
        let tx = if down {
            x0
        } else {
            self.size.0 - bx + EDGE_GAP
        };
        let ty = if down {
            self.size.1 - by + EDGE_GAP
        } else {
            y0
        };
        let w = self.weak();
        let w2 = self.weak();
        self.out.start(
            self.anim_ms(),
            anim::in_cubic,
            move |e| {
                if let Some(c) = w.upgrade() {
                    c.dx.set(anim::lerp(x0, tx, e));
                    c.dy.set(anim::lerp(y0, ty, e));
                    c.layout();
                }
            },
            move || {
                if let Some(c) = w2.upgrade() {
                    c.hide();
                }
            },
        );
    }

    fn spring_back(&self) {
        let (x0, y0) = (self.dx.get(), self.dy.get());
        let w = self.weak();
        self.back.start(
            self.anim_ms(),
            anim::out_cubic,
            move |e| {
                if let Some(c) = w.upgrade() {
                    c.dx.set(x0 * (1.0 - e));
                    c.dy.set(y0 * (1.0 - e));
                    c.layout();
                }
            },
            || {},
        );
    }

    // ---- gestures

    fn dragged(&self, g: &gtk4::GestureDrag, ox: f64, oy: f64) {
        if self.ignore.get() || self.dnd.borrow().is_some() || self.out.running() {
            return;
        }
        if self.axis.get() == Axis::None {
            let a = lock_axis(ox, oy);
            if a == Axis::None {
                return;
            }
            self.axis.set(a);
        }
        let along = if self.axis.get() == Axis::Horizontal {
            ox
        } else {
            oy
        };
        if self.media() && self.file().is_some() && along < -28.0 {
            self.dx.set(0.0);
            self.dy.set(0.0);
            self.axis.set(Axis::None);
            self.layout();
            self.drag_out(g);
            return;
        }
        if self.axis.get() == Axis::Horizontal {
            self.dx.set(rubber(ox));
        } else {
            self.dy.set(rubber(oy));
        }
        self.layout();
    }

    fn released(&self) {
        if self.ignore.replace(false) {
            return;
        }
        let axis = self.axis.replace(Axis::None);
        self.pressed.set(false);
        if self.dnd.borrow().is_some() || self.closed.get() {
            return;
        }
        match release(axis, self.dx.get(), self.dy.get()) {
            Release::Activate => self.activate(),
            Release::Dismiss => self.dismiss(false),
            Release::Delete => self.remove(),
            Release::Back => {
                self.spring_back();
                self.arm();
            }
        }
    }

    fn drag_out(&self, g: &gtk4::GestureDrag) {
        let (Some(device), Some(surface), Some(file)) =
            (g.device(), self.window.surface(), self.file())
        else {
            return;
        };
        let uri = format!("{}\r\n", files::file_uri(&file));
        let content = gdk::ContentProvider::for_bytes(
            "text/uri-list",
            &glib::Bytes::from_owned(uri.into_bytes()),
        );
        let Some(drag) =
            gdk::Drag::begin(&surface, &device, &content, gdk::DragAction::COPY, 0.0, 0.0)
        else {
            return;
        };
        g.set_state(gtk4::EventSequenceState::Denied);
        if let Some(tex) = &self.texture {
            let icon = gtk4::DragIcon::for_drag(&drag);
            if let Ok(icon) = icon.downcast::<gtk4::DragIcon>() {
                let pic = gtk4::Picture::for_paintable(tex);
                pic.set_content_fit(gtk4::ContentFit::Cover);
                pic.set_size_request(160, 90);
                icon.set_child(Some(&pic));
            }
        }
        let w = self.weak();
        drag.connect_dnd_finished(move |_| {
            if let Some(c) = w.upgrade() {
                c.dnd.replace(None);
                c.pressed.set(false);
                c.dismiss(false);
            }
        });
        let w = self.weak();
        drag.connect_cancel(move |_, _| {
            if let Some(c) = w.upgrade() {
                c.dnd.replace(None);
                c.pressed.set(false);
                c.arm();
            }
        });
        self.dnd.replace(Some(drag));
        self.timer.stop();
    }

    // ---- actions

    fn activate(&self) {
        let target = match self.result.kind {
            ResultKind::Photo | ResultKind::Copy => self.result.image.clone(),
            ResultKind::Video | ResultKind::Gif => self.result.file.clone(),
            ResultKind::Text | ResultKind::Qr => None,
        };
        self.hide();
        if let Some(p) = target {
            desk::open(&p);
        }
    }

    fn open_file(&self) {
        if let Some(p) = self.file() {
            desk::open(&p);
        }
        self.hide();
    }

    fn copy(&self) {
        let Some(p) = self.file() else { return };
        if let Err(e) = clipboard::copy_path(&p) {
            match self.app() {
                Some(app) => notify::failure(app.t.app, app.t.failed, &e),
                None => crate::log_error!("{e:#}"),
            }
            return;
        }
        let Some(app) = self.app() else { return };
        self.copy_btn.set_icon("check");
        self.copy_btn.set_tone(Tone::Accent);
        self.copy_btn.set_tip(app.t.copied, "");
        let w = self.weak();
        self.copied_reset.start(COPIED_MS, move || {
            if let Some(c) = w.upgrade()
                && let Some(app) = c.app()
            {
                c.copy_btn.set_icon("copy");
                c.copy_btn.set_tone(Tone::Plain);
                c.copy_btn.set_tip(app.t.tip("copy"), "");
            }
        });
    }

    fn pin(&self) {
        let (Some(app), Some(p)) = (self.app(), self.file()) else {
            return;
        };
        let area = if self.result.kind == ResultKind::Photo {
            self.result.area.clone()
        } else {
            None
        };
        self.hide();
        if let Err(e) = app.pins.add(&app, &p, area) {
            notify::send(app.t.app, &e.to_string(), "");
        }
    }

    fn reveal(&self) {
        if let Some(p) = self.file() {
            desk::reveal(&p);
        }
        self.hide();
    }

    fn remove(&self) {
        let Some(file) = self.result.file.clone().filter(|_| self.media()) else {
            self.dismiss(true);
            return;
        };
        let mut doomed = vec![file.clone()];
        if let Some(img) = self.result.image.clone()
            && img != file
        {
            doomed.push(img);
        }
        clipboard::discard(doomed);
        self.dismiss(true);
    }

    // ---- drawing

    fn draw_flash(&self, s: &gtk4::Snapshot) {
        let k = self.flash.get();
        let Some(area) = self
            .result
            .area
            .as_ref()
            .filter(|a| a.output == self.output)
        else {
            return;
        };
        let Some(app) = self.app() else { return };
        if k <= 0.0 {
            return;
        }
        let t = app.theme.borrow();
        s.push_opacity(k);
        draw::fill(s, &area.rect, t.c("handle").with_alpha(0.12));
        draw::border(s, &area.rect, 0.0, 1.0, t.c("frame"));
        s.pop();
    }

    fn draw_thumb(&self, area: &PaintArea, s: &gtk4::Snapshot, w: f64, h: f64) {
        let Some(app) = self.app() else { return };
        let t = app.theme.borrow();
        let r = Rect::new(0.0, 0.0, w, h);
        let radius = t.m.radius_lg - 2.0;
        s.push_rounded_clip(&draw::rounded(0.0, 0.0, w, h, radius));
        draw::fill(s, &r, t.c("ground"));
        if let Some(tex) = &self.texture {
            s.append_scaled_texture(
                tex,
                gtk4::gsk::ScalingFilter::Trilinear,
                &draw::rect(0.0, 0.0, w, h),
            );
        }
        let doom = self.doom();
        if doom > 0.0 {
            draw::fill(s, &r, t.c("hot").with_alpha((doom * 0.55) as f32));
        }
        s.pop();
        draw::border(s, &r, radius, 1.0, t.c("thumbEdge"));
        if self.hovered.get() {
            draw::border(s, &r, radius, 1.0, t.c("accent").with_alpha(0.6));
        }
        if doom > 0.0 {
            let l = draw::layout(
                area,
                app.t.tip("trash"),
                &t.family,
                t.m.size + 2.0,
                pango::Weight::Semibold,
            );
            let (lw, lh) = draw::pixel_size(&l);
            s.push_opacity(doom);
            draw::text(s, &l, (w - lw) / 2.0, (h - lh) / 2.0, t.c("bright"));
            s.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_locks_after_six_pixels() {
        assert_eq!(lock_axis(3.0, 3.0), Axis::None);
        assert_eq!(lock_axis(10.0, 2.0), Axis::Horizontal);
        assert_eq!(lock_axis(-2.0, -10.0), Axis::Vertical);
    }

    #[test]
    fn pulling_back_is_damped() {
        assert_eq!(rubber(50.0), 50.0);
        assert_eq!(rubber(-50.0), -10.0);
    }

    #[test]
    fn release_rules() {
        assert_eq!(release(Axis::None, 0.0, 0.0), Release::Activate);
        assert_eq!(release(Axis::Horizontal, 120.0, 0.0), Release::Dismiss);
        assert_eq!(release(Axis::Vertical, 0.0, 90.0), Release::Delete);
        assert_eq!(release(Axis::Vertical, 0.0, 40.0), Release::Back);
    }

    #[test]
    fn swipes_fade_the_card() {
        assert_eq!(fade_out(0.0, 0.0), 1.0);
        assert_eq!(fade_out(130.0, 0.0), 0.5);
        assert_eq!(fade_out(0.0, 400.0), 0.0);
    }

    #[test]
    fn only_media_can_be_pinned_or_deleted() {
        assert!(is_media(ResultKind::Video));
        assert!(!is_media(ResultKind::Copy));
        assert!(is_pinnable(ResultKind::Gif));
        assert!(!is_pinnable(ResultKind::Video));
    }
}
