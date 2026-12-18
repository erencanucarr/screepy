use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk4::{gdk, gio, glib, gsk, prelude::*};
use gtk4_layer_shell::{KeyboardMode, LayerShell};

use super::load;
use super::menu::{self, Menu};
use super::place::{self, Placement};
use crate::app::{self, App};
use crate::desk::{self, Saved};
use crate::geom::{Point, Rect};
use crate::theme::Theme;
use crate::ui::anim::{self, Anim, Timer};
use crate::ui::paint::PaintArea;
use crate::ui::widgets::{Tone, ToolButton, Toolbar};
use crate::ui::{draw, kit};
use crate::{clipboard, notify};

const READOUT_MS: u32 = 900;
const FLASH_MS: u32 = 420;

// ---- pin

pub struct Pin {
    pub uid: u64,
    pub path: PathBuf,
    area: Option<Rect>,
    frames: RefCell<Vec<(gdk::Texture, u32)>>,
    frame: Cell<usize>,
    px: Cell<(f64, f64)>,
    pub x: Cell<f64>,
    pub y: Cell<f64>,
    pub s: Cell<f64>,
    pub op: Cell<f64>,
    pub through: Cell<bool>,
    t: Cell<f64>,
    flash: Cell<f64>,
    readout: Cell<f64>,
    closing: Cell<bool>,
    ready: Cell<bool>,
    corner: Toolbar,
    close_btn: ToolButton,
    through_btn: ToolButton,
    corner_rect: Cell<Option<Rect>>,
    life: Anim,
    flash_fx: Anim,
    readout_fx: Anim,
    readout_hide: Timer,
    gif: Timer,
}

impl Pin {
    fn new(uid: u64, path: PathBuf, area: Option<Rect>, app: &App) -> Pin {
        let t = app.t;
        let corner = Toolbar::new(false);
        corner.root.set_halign(gtk4::Align::Start);
        corner.root.set_valign(gtk4::Align::Start);
        corner.root.set_visible(false);
        let group = corner.group();
        let through_btn = ToolButton::new("pin", t.menu.through, "T");
        through_btn.set_active(true);
        let close_btn = ToolButton::new("close", t.menu.close, "Esc");
        close_btn.set_tone(Tone::Danger);
        group.add(&through_btn.button);
        group.add(&close_btn.button);
        Pin {
            uid,
            path,
            area,
            frames: RefCell::new(Vec::new()),
            frame: Cell::new(0),
            px: Cell::new((1.0, 1.0)),
            x: Cell::new(0.0),
            y: Cell::new(0.0),
            s: Cell::new(1.0),
            op: Cell::new(1.0),
            through: Cell::new(false),
            t: Cell::new(0.0),
            flash: Cell::new(0.0),
            readout: Cell::new(0.0),
            closing: Cell::new(false),
            ready: Cell::new(false),
            corner,
            close_btn,
            through_btn,
            corner_rect: Cell::new(None),
            life: Anim::new(),
            flash_fx: Anim::new(),
            readout_fx: Anim::new(),
            readout_hide: Timer::new(),
            gif: Timer::new(),
        }
    }

    fn base(&self, dpr: f64) -> (f64, f64) {
        let (w, h) = self.px.get();
        ((w / dpr).max(1.0), (h / dpr).max(1.0))
    }

    fn rect(&self, dpr: f64) -> Rect {
        let (bw, bh) = self.base(dpr);
        let s = self.s.get();
        Rect::new(self.x.get(), self.y.get(), bw * s, bh * s)
    }

    fn placement(&self) -> Placement {
        Placement {
            x: self.x.get(),
            y: self.y.get(),
            s: self.s.get(),
        }
    }

    fn apply(&self, p: Placement) {
        self.x.set(p.x);
        self.y.set(p.y);
        self.s.set(p.s);
    }

    fn live(&self) -> bool {
        self.ready.get() && !self.closing.get()
    }

    fn texture(&self) -> Option<gdk::Texture> {
        let frames = self.frames.borrow();
        frames
            .get(self.frame.get().min(frames.len().saturating_sub(1)))
            .map(|f| f.0.clone())
    }
}

// ---- capture settling

pub(super) struct Painted {
    flag: Rc<Cell<bool>>,
    hook: Option<(gdk::FrameClock, glib::SignalHandlerId)>,
}

impl Painted {
    pub(super) fn done(&self) -> bool {
        self.flag.get()
    }

    pub(super) fn finish(self) {
        if let Some((clock, id)) = self.hook {
            clock.disconnect(id);
        }
    }
}

// ---- layer

struct Drag {
    pin: Rc<Pin>,
    x: f64,
    y: f64,
}

pub struct PinLayer {
    pub output: String,
    app: Weak<App>,
    dpr: f64,
    size: (f64, f64),
    pub(super) window: gtk4::Window,
    pub(super) root: gtk4::Overlay,
    canvas: PaintArea,
    fixed: gtk4::Fixed,
    pins: RefCell<Vec<Rc<Pin>>>,
    hover: RefCell<Option<Rc<Pin>>>,
    drag: RefCell<Option<Drag>>,
    mouse: Cell<Option<Point>>,
    pub(super) menu: RefCell<Option<Menu>>,
    focusable: Cell<bool>,
    me: Weak<PinLayer>,
}

impl PinLayer {
    pub fn new(app: &Rc<App>, monitor: &gdk::Monitor, output: &str) -> Rc<PinLayer> {
        let window = kit::layer_window(
            &app.gtk,
            monitor,
            app.compositor.layer_namespace("screepy-pin"),
        );
        let root = gtk4::Overlay::new();
        let canvas = PaintArea::new();
        canvas.set_hexpand(true);
        canvas.set_vexpand(true);
        canvas.set_can_target(false);
        let fixed = gtk4::Fixed::new();
        root.set_child(Some(&canvas));
        root.add_overlay(&fixed);
        window.set_child(Some(&root));
        let g = monitor.geometry();
        let layer = Rc::new_cyclic(|me| PinLayer {
            output: output.to_owned(),
            app: Rc::downgrade(app),
            dpr: monitor.scale().max(1.0),
            size: (f64::from(g.width()), f64::from(g.height())),
            window,
            root,
            canvas,
            fixed,
            pins: RefCell::new(Vec::new()),
            hover: RefCell::new(None),
            drag: RefCell::new(None),
            mouse: Cell::new(None),
            menu: RefCell::new(None),
            focusable: Cell::new(false),
            me: me.clone(),
        });
        layer.wire();
        WidgetExt::realize(&layer.window);
        kit::set_input(&layer.window, &[]);
        layer.window.present();
        layer
    }

    pub fn len(&self) -> usize {
        self.pins.borrow().len()
    }

    pub(super) fn app(&self) -> Option<Rc<App>> {
        self.app.upgrade()
    }

    pub(super) fn pin_count(&self) -> usize {
        self.app().map_or(0, |a| a.pins.count())
    }

    fn weak(&self) -> Weak<PinLayer> {
        self.me.clone()
    }

    // ---- wiring

    fn wire(&self) {
        let w = self.weak();
        self.canvas.set_draw(move |area, s, _, _| {
            if let Some(l) = w.upgrade() {
                l.draw(area, s);
            }
        });

        let motion = gtk4::EventControllerMotion::new();
        let w = self.weak();
        motion.connect_enter(move |_, x, y| {
            if let Some(l) = w.upgrade() {
                l.moved(Some(Point::new(x, y)));
            }
        });
        let w = self.weak();
        motion.connect_motion(move |_, x, y| {
            if let Some(l) = w.upgrade() {
                l.moved(Some(Point::new(x, y)));
            }
        });
        let w = self.weak();
        motion.connect_leave(move |_| {
            if let Some(l) = w.upgrade() {
                l.moved(None);
            }
        });
        self.root.add_controller(motion);

        let drag = gtk4::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let w = self.weak();
        drag.connect_drag_begin(move |g, x, y| {
            let Some(l) = w.upgrade() else { return };
            match l.body_at(Point::new(x, y)) {
                Some(pin) => {
                    l.drag.replace(Some(Drag {
                        x: pin.x.get(),
                        y: pin.y.get(),
                        pin,
                    }));
                    l.refresh();
                }
                None => {
                    g.set_state(gtk4::EventSequenceState::Denied);
                }
            }
        });
        let w = self.weak();
        drag.connect_drag_update(move |_, ox, oy| {
            let Some(l) = w.upgrade() else { return };
            let Some((pin, sx, sy)) = l.drag.borrow().as_ref().map(|d| (d.pin.clone(), d.x, d.y))
            else {
                return;
            };
            if ox.hypot(oy) < 2.0 && pin.x.get() == sx && pin.y.get() == sy {
                return;
            }
            let r = pin.rect(l.dpr);
            let (x, y) = place::clamp_drag(sx + ox, sy + oy, r.w, r.h, l.size.0, l.size.1);
            pin.x.set(x);
            pin.y.set(y);
            l.refresh();
        });
        let w = self.weak();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(l) = w.upgrade() {
                l.drag.replace(None);
                l.refresh();
            }
        });
        self.root.add_controller(drag);

        let click = gtk4::GestureClick::new();
        click.set_button(0);
        let w = self.weak();
        click.connect_pressed(move |g, n, x, y| {
            let Some(l) = w.upgrade() else { return };
            let p = Point::new(x, y);
            let Some(pin) = l.body_at(p) else { return };
            match g.current_button() {
                gdk::BUTTON_SECONDARY => menu::open(&l, &pin, p, false),
                gdk::BUTTON_MIDDLE => l.close(&pin),
                gdk::BUTTON_PRIMARY if n == 2 => l.close(&pin),
                _ => {}
            }
        });
        self.root.add_controller(click);

        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
        let w = self.weak();
        scroll.connect_scroll(move |c, dx, dy| {
            let Some(l) = w.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let Some(p) = l.mouse.get() else {
                return glib::Propagation::Proceed;
            };
            let Some(pin) = l.body_at(p) else {
                return glib::Propagation::Proceed;
            };
            let mut d = -(if dy != 0.0 { dy } else { dx });
            if c.unit() == gdk::ScrollUnit::Surface {
                d /= 10.0;
            }
            let shift = c
                .current_event_state()
                .contains(gdk::ModifierType::SHIFT_MASK);
            if shift {
                l.fade(&pin, d * 0.05);
            } else {
                l.zoom(&pin, 1.1f64.powf(d), p.x - pin.x.get(), p.y - pin.y.get());
            }
            glib::Propagation::Stop
        });
        self.root.add_controller(scroll);

        let keys = gtk4::EventControllerKey::new();
        let w = self.weak();
        keys.connect_key_pressed(move |_, key, code, mods| {
            let Some(l) = w.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let key = crate::ui::keys::latin(key, code);
            let hot = l.hover.borrow().clone();
            match hot {
                Some(pin) if l.key(&pin, key, mods) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        self.window.add_controller(keys);
    }

    // ---- pins

    pub fn add(&self, uid: u64, path: PathBuf, area: Option<Rect>) {
        let Some(app) = self.app() else { return };
        let pin = Rc::new(Pin::new(uid, path.clone(), area, &app));
        self.fixed.put(&pin.corner.root, 0.0, 0.0);
        let (w, p) = (self.weak(), Rc::downgrade(&pin));
        pin.close_btn.on_click(move || {
            if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade()) {
                l.close(&p);
            }
        });
        let (w, p) = (self.weak(), Rc::downgrade(&pin));
        pin.through_btn.on_click(move || {
            if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade()) {
                l.set_through(&p, false);
            }
        });
        self.pins.borrow_mut().push(pin.clone());
        let w = self.weak();
        glib::spawn_future_local(async move {
            let decode_path = path.clone();
            let decoded = gio::spawn_blocking(move || load::decode_frames(&decode_path)).await;
            let Some(l) = w.upgrade() else { return };
            let frames: Vec<(gdk::Texture, u32)> = match decoded {
                Ok(Ok(frames)) => frames
                    .into_iter()
                    .map(|(img, d)| (kit::texture(&img), d))
                    .collect(),
                _ => gdk::Texture::from_filename(&path)
                    .map(|t| vec![(t, 0)])
                    .unwrap_or_default(),
            };
            l.loaded(&pin, frames);
        });
    }

    fn loaded(&self, pin: &Rc<Pin>, frames: Vec<(gdk::Texture, u32)>) {
        if pin.closing.get() {
            return;
        }
        let Some(first) = frames.first().map(|f| f.0.clone()) else {
            if let Some(app) = self.app() {
                notify::send(app.t.app, app.t.pin_failed, &pin.path.to_string_lossy());
            }
            self.remove(pin.uid);
            return;
        };
        pin.px
            .set((f64::from(first.width()), f64::from(first.height())));
        let animated = frames.len() > 1;
        pin.frames.replace(frames);
        let (bw, bh) = pin.base(self.dpr);
        pin.apply(place::place(pin.area, bw, bh, self.size.0, self.size.1));
        pin.ready.set(true);
        if animated {
            self.next_frame(pin);
        }
        let (w, p) = (self.weak(), Rc::downgrade(pin));
        pin.life.start(
            self.anim_ms(),
            anim::out_cubic,
            move |e| {
                if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade()) {
                    p.t.set(e);
                    l.refresh();
                }
            },
            || {},
        );
    }

    fn next_frame(&self, pin: &Rc<Pin>) {
        let delay = {
            let frames = pin.frames.borrow();
            frames.get(pin.frame.get()).map_or(0, |f| f.1)
        };
        if delay == 0 {
            return;
        }
        let (w, p) = (self.weak(), Rc::downgrade(pin));
        pin.gif.start(delay, move || {
            if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade()) {
                let n = p.frames.borrow().len().max(1);
                p.frame.set((p.frame.get() + 1) % n);
                l.canvas.queue_draw();
                l.next_frame(&p);
            }
        });
    }

    fn anim_ms(&self) -> u32 {
        self.app().map_or(160, |a| a.theme.borrow().m.anim)
    }

    pub(super) fn close(&self, pin: &Rc<Pin>) {
        if pin.closing.replace(true) {
            return;
        }
        if self.menu_pin().is_some_and(|m| m == pin.uid) {
            menu::close(self);
        }
        let from = pin.t.get();
        let (w, p) = (self.weak(), Rc::downgrade(pin));
        let (w2, uid) = (self.weak(), pin.uid);
        pin.life.start(
            self.anim_ms(),
            anim::in_cubic,
            move |e| {
                if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade()) {
                    p.t.set(from * (1.0 - e));
                    l.refresh();
                }
            },
            move || {
                if let Some(l) = w2.upgrade() {
                    l.remove(uid);
                }
            },
        );
    }

    pub fn close_all(&self) {
        let pins: Vec<_> = self.pins.borrow().clone();
        for p in pins {
            self.close(&p);
        }
    }

    pub(super) fn vanish(&self) -> Option<Painted> {
        let closing: Vec<_> = self
            .pins
            .borrow()
            .iter()
            .filter(|p| p.closing.get())
            .cloned()
            .collect();
        if closing.is_empty() {
            return None;
        }
        for p in &closing {
            p.life.stop();
            p.t.set(0.0);
        }
        let flag = Rc::new(Cell::new(false));
        let hook = match self.window.frame_clock() {
            Some(clock) if self.window.is_mapped() => {
                let f = flag.clone();
                let id = clock.connect_after_paint(move |_| f.set(true));
                Some((clock, id))
            }
            _ => {
                flag.set(true);
                None
            }
        };
        self.refresh();
        Some(Painted { flag, hook })
    }

    pub(super) fn drop_closed(&self) {
        let gone: Vec<u64> = self
            .pins
            .borrow()
            .iter()
            .filter(|p| p.closing.get())
            .map(|p| p.uid)
            .collect();
        for uid in gone {
            self.remove(uid);
        }
    }

    fn remove(&self, uid: u64) {
        let removed: Vec<Rc<Pin>> = {
            let mut pins = self.pins.borrow_mut();
            let (gone, keep): (Vec<_>, Vec<_>) = pins.drain(..).partition(|p| p.uid == uid);
            *pins = keep;
            gone
        };
        for p in &removed {
            p.gif.stop();
            p.life.stop();
            p.readout_hide.stop();
            self.fixed.remove(&p.corner.root);
            if is_scratch(&p.path) {
                let _ = std::fs::remove_file(&p.path);
            }
        }
        if self.hover.borrow().as_ref().is_some_and(|p| p.uid == uid) {
            self.hover.replace(None);
        }
        if self
            .drag
            .borrow()
            .as_ref()
            .is_some_and(|d| d.pin.uid == uid)
        {
            self.drag.replace(None);
        }
        if self.pins.borrow().is_empty() {
            menu::close(self);
            self.window.set_visible(false);
            self.window.destroy();
            if let Some(app) = self.app() {
                app.pins.drop_layer(&self.output);
            }
            return;
        }
        self.refresh();
    }

    pub(super) fn menu_pin(&self) -> Option<u64> {
        self.menu.borrow().as_ref().map(|m| m.uid)
    }

    // ---- actions

    pub(super) fn zoom(&self, pin: &Rc<Pin>, factor: f64, mx: f64, my: f64) {
        pin.apply(place::zoom(pin.placement(), factor, mx, my));
        self.peek(pin);
    }

    pub(super) fn zoom_centre(&self, pin: &Rc<Pin>, factor: f64) {
        let r = pin.rect(self.dpr);
        self.zoom(pin, factor, r.w / 2.0, r.h / 2.0);
    }

    pub(super) fn fade(&self, pin: &Rc<Pin>, delta: f64) {
        pin.op.set(place::fade(pin.op.get(), delta));
        self.peek(pin);
    }

    pub(super) fn set_opacity(&self, pin: &Rc<Pin>, op: f64) {
        pin.op.set(op.clamp(place::MIN_OPACITY, 1.0));
        self.refresh();
    }

    fn peek(&self, pin: &Rc<Pin>) {
        pin.readout.set(1.0);
        pin.readout_fx.stop();
        let (w, p) = (self.weak(), Rc::downgrade(pin));
        let ms = self.anim_ms();
        pin.readout_hide.start(READOUT_MS, move || {
            let Some(pin) = p.upgrade() else { return };
            let (w2, p2) = (w.clone(), p.clone());
            pin.readout_fx.start(
                ms,
                anim::out_cubic,
                move |e| {
                    if let (Some(l), Some(p)) = (w2.upgrade(), p2.upgrade()) {
                        p.readout.set(1.0 - e);
                        l.canvas.queue_draw();
                    }
                },
                || {},
            );
        });
        self.refresh();
    }

    pub(super) fn set_through(&self, pin: &Rc<Pin>, on: bool) {
        pin.through.set(on);
        self.refresh();
    }

    pub(super) fn copy(&self, pin: &Rc<Pin>) {
        if let Err(e) = clipboard::copy_path(&pin.path) {
            match self.app() {
                Some(app) => notify::failure(app.t.app, app.t.failed, &e),
                None => crate::log_error!("{e:#}"),
            }
            return;
        }
        let (w, p) = (self.weak(), Rc::downgrade(pin));
        pin.flash_fx.start(
            FLASH_MS,
            anim::out_quad,
            move |e| {
                if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade()) {
                    p.flash.set(0.35 * (1.0 - e));
                    l.canvas.queue_draw();
                }
            },
            || {},
        );
    }

    pub(super) fn open(&self, pin: &Rc<Pin>) {
        desk::open(&pin.path);
    }

    pub(super) fn reveal(&self, pin: &Rc<Pin>) {
        desk::reveal(&pin.path);
    }

    pub(super) fn save_as(&self, pin: &Rc<Pin>) {
        let Some(app) = self.app() else { return };
        let (w, p) = (self.weak(), Rc::downgrade(pin));
        let src = pin.path.clone();
        desk::save_dialog(
            app.t.menu.save_as.trim_end_matches('…'),
            &pin.path,
            move |r| match r {
                Saved::To(dst) => save_copy(&src, &dst),
                Saved::Cancelled => {}
                Saved::Unavailable => {
                    if let (Some(l), Some(p)) = (w.upgrade(), p.upgrade())
                        && p.live()
                    {
                        let at = Point::new(p.x.get() + 16.0, p.y.get() + 16.0);
                        menu::open(&l, &p, at, true);
                    }
                }
            },
        );
    }

    fn key(&self, pin: &Rc<Pin>, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let k = key.to_lower();
        match k {
            gdk::Key::Escape => self.close(pin),
            gdk::Key::c if ctrl => self.copy(pin),
            gdk::Key::s if ctrl => self.save_as(pin),
            _ if ctrl => return false,
            gdk::Key::o => self.open(pin),
            gdk::Key::t => self.set_through(pin, !pin.through.get()),
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => self.zoom_centre(pin, 1.1),
            gdk::Key::minus | gdk::Key::KP_Subtract => self.zoom_centre(pin, 1.0 / 1.1),
            gdk::Key::_0 | gdk::Key::KP_0 => self.zoom_centre(pin, 1.0 / pin.s.get()),
            gdk::Key::bracketleft => self.fade(pin, -0.1),
            gdk::Key::bracketright => self.fade(pin, 0.1),
            _ => return false,
        }
        true
    }

    // ---- pointer and hit testing

    fn moved(&self, p: Option<Point>) {
        self.mouse.set(p);
        self.refresh();
    }

    fn corner_hit(pin: &Pin, p: Point) -> bool {
        pin.corner.root.is_visible() && pin.corner_rect.get().is_some_and(|r| r.contains(p))
    }

    fn pick(&self, p: Point) -> Option<Rc<Pin>> {
        self.pins
            .borrow()
            .iter()
            .rev()
            .filter(|pin| pin.live())
            .find(|pin| {
                Self::corner_hit(pin, p) || (!pin.through.get() && pin.rect(self.dpr).contains(p))
            })
            .cloned()
    }

    fn body_at(&self, p: Point) -> Option<Rc<Pin>> {
        self.pick(p)
            .filter(|pin| !pin.through.get() && !Self::corner_hit(pin, p))
    }

    // ---- state sync

    pub(super) fn refresh(&self) {
        let dragging = self.drag.borrow().as_ref().map(|d| d.pin.clone());
        let hot = dragging
            .clone()
            .or_else(|| self.mouse.get().and_then(|p| self.pick(p)));
        self.hover.replace(hot.clone());

        let mut zones = Vec::new();
        for pin in self.pins.borrow().iter() {
            let r = pin.rect(self.dpr);
            let hovered = hot.as_ref().is_some_and(|h| h.uid == pin.uid);
            let through = pin.through.get();
            let show = pin.ready.get()
                && pin.t.get() > 0.0
                && (through || (hovered && r.w > 80.0 && r.h > 50.0));
            pin.close_btn.button.set_visible(!through);
            pin.through_btn.button.set_visible(through);
            pin.corner.root.set_visible(show);
            pin.corner
                .root
                .set_opacity(pin.t.get() * if through { 0.9 } else { 1.0 });
            let (_, cw, _, _) = pin.corner.root.measure(gtk4::Orientation::Horizontal, -1);
            let (_, ch, _, _) = pin.corner.root.measure(gtk4::Orientation::Vertical, cw);
            let cr = Rect::new(
                r.right() - 6.0 - f64::from(cw),
                r.y + 6.0,
                f64::from(cw),
                f64::from(ch),
            );
            self.fixed.move_(&pin.corner.root, cr.x, cr.y);
            pin.corner_rect.set(Some(cr));
            if !pin.ready.get() {
                continue;
            }
            if through {
                zones.push(cr);
            } else {
                zones.push(r);
            }
        }
        kit::set_input(&self.window, &zones);

        let cursor = match (&dragging, &hot, self.mouse.get()) {
            (Some(_), _, _) => Some("grabbing"),
            (None, Some(pin), Some(p)) if !pin.through.get() && !Self::corner_hit(pin, p) => {
                Some("grab")
            }
            _ => None,
        };
        self.root.set_cursor_from_name(cursor);

        let want = hot.is_some() || self.menu.borrow().is_some();
        if want != self.focusable.get() {
            self.focusable.set(want);
            self.window.set_keyboard_mode(if want {
                KeyboardMode::OnDemand
            } else {
                KeyboardMode::None
            });
        }
        self.canvas.queue_draw();
    }

    // ---- drawing

    fn draw(&self, area: &PaintArea, s: &gtk4::Snapshot) {
        let Some(app) = self.app() else { return };
        let theme = app.theme.borrow();
        let hot = self.hover.borrow().as_ref().map(|p| p.uid);
        for pin in self.pins.borrow().iter() {
            if pin.ready.get() {
                self.draw_pin(area, s, pin, &theme, hot == Some(pin.uid));
            }
        }
    }

    fn draw_pin(&self, area: &PaintArea, s: &gtk4::Snapshot, pin: &Pin, t: &Theme, hovered: bool) {
        let life = pin.t.get();
        let Some(tex) = pin.texture() else { return };
        if life <= 0.0 {
            return;
        }
        let r = pin.rect(self.dpr);
        let radius = t.m.radius_lg;
        let op = pin.op.get();
        let k = 0.94 + 0.06 * life;
        let (cx, cy) = ((r.x + r.w / 2.0) as f32, (r.y + r.h / 2.0) as f32);
        s.push_opacity(life);
        s.save();
        s.translate(&gtk4::graphene::Point::new(cx, cy));
        s.scale(k as f32, k as f32);
        s.translate(&gtk4::graphene::Point::new(-cx, -cy));

        s.push_opacity(op);
        draw::shadow(s, &r, radius, t, 1.2);
        draw::fill_rounded(s, &r, radius, t.c("ground"));
        s.pop();

        s.push_opacity(op * if pin.through.get() { 0.85 } else { 1.0 });
        s.push_rounded_clip(&draw::rounded(r.x, r.y, r.w, r.h, radius));
        s.append_scaled_texture(
            &tex,
            gsk::ScalingFilter::Trilinear,
            &draw::rect(r.x, r.y, r.w, r.h),
        );
        let flash = pin.flash.get();
        if flash > 0.0 {
            draw::fill(s, &r, t.c("handle").with_alpha(flash as f32));
        }
        s.pop();
        s.pop();

        let dragging = self
            .drag
            .borrow()
            .as_ref()
            .is_some_and(|d| d.pin.uid == pin.uid);
        let edge = if (hovered && !pin.through.get()) || dragging {
            t.c("frame")
        } else {
            t.c("thumbEdge")
        };
        s.push_opacity(op);
        draw::border(s, &r, radius, 1.0, edge);
        s.pop();

        let readout = pin.readout.get();
        if readout > 0.0 && r.w > 120.0 && r.h > 50.0 {
            let label = format!(
                "{}%  ·  {}%",
                (pin.s.get() * 100.0).round(),
                (op * 100.0).round()
            );
            draw::pill(
                s,
                area,
                &label,
                r.x + 8.0,
                r.bottom() - 8.0 - 22.0,
                t,
                readout,
            );
        }
        s.restore();
        s.pop();
    }
}

pub(super) fn save_copy(src: &std::path::Path, dst: &std::path::Path) {
    if let Err(e) = desk::copy_to(src, dst) {
        match app::current() {
            Some(app) => notify::failure(app.t.app, app.t.save_failed, &e),
            None => crate::log_error!("{e:#}"),
        }
    }
}

fn is_scratch(path: &std::path::Path) -> bool {
    path.parent() == Some(crate::files::runtime_dir().as_path())
        && path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("screepy-pin-"))
}
