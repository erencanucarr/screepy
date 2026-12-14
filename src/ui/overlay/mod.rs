mod bar;
mod layer;
mod view;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4::{gdk, glib, graphene, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::app::App;
use crate::capture::{self, Frame};
use crate::compositor::OutputInfo;
use crate::geom::{self, Handle, PixelRect, Point, Rect};
use crate::shot::{Area, Kind, Mode};
use crate::ui::paint::PaintArea;
use crate::{deliver, editor, ocr, qr, record, scroll};

pub use bar::{BarAction, BarState, CaptureBar};
pub use layer::{Chrome, OverlayLayer, PointerEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Aim,
    Adjust,
}

enum Op {
    New(Point),
    Resize(Handle, Rect, Point),
    Layer,
}

struct State {
    kind: Kind,
    mode: Mode,
    delay: usize,
    audio: bool,
    mic: bool,
    drag: Rect,
    mouse: Point,
    phase: Phase,
    op: Option<Op>,
    last_press: Option<(Instant, Point, i32)>,
    what: Option<String>,
}

pub struct Shot {
    pub output: OutputInfo,
    pub monitor: gdk::Monitor,
    pub frame: Frame,
}

struct Surface {
    window: gtk4::Window,
    stage: gtk4::Overlay,
    canvas: PaintArea,
    output: OutputInfo,
    rect: Rect,
    frame: Frame,
    texture: gdk::Texture,
}

pub struct Inner {
    app: Rc<App>,
    surfaces: Vec<Surface>,
    home: Cell<usize>,
    bar: CaptureBar,
    desk: RefCell<Option<(f64, Frame, gdk::Texture)>>,
    windows: Vec<Rect>,
    kinds: Vec<Kind>,
    delays: Vec<u32>,
    st: RefCell<State>,
    layer: RefCell<Option<Rc<dyn OverlayLayer>>>,
    closed: Cell<bool>,
    hover: Cell<Option<usize>>,
}

#[derive(Clone)]
pub struct Overlay(Rc<Inner>);

#[derive(Clone)]
pub struct WeakOverlay(Weak<Inner>);

impl WeakOverlay {
    pub fn upgrade(&self) -> Option<Overlay> {
        self.0.upgrade().map(Overlay)
    }
}

fn frame_texture(frame: &Frame) -> gdk::Texture {
    let img = frame.image.as_ref();
    let bytes = glib::Bytes::from(img.as_raw().as_slice());
    gdk::MemoryTexture::new(
        img.width() as i32,
        img.height() as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        img.width() as usize * 4,
    )
    .upcast()
}

fn surface_window(app: &Rc<App>, monitor: &gdk::Monitor, keyboard: bool) -> gtk4::Window {
    let window = gtk4::Window::new();
    window.set_application(Some(&app.gtk));
    window.add_css_class("screepy");
    window.set_decorated(false);
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some(app.compositor.layer_namespace("screepy")));
    for e in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(e, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(if keyboard {
        KeyboardMode::Exclusive
    } else {
        KeyboardMode::None
    });
    window.set_monitor(Some(monitor));
    window
}

impl Overlay {
    pub fn open(
        app: &Rc<App>,
        kind: Kind,
        shots: Vec<Shot>,
        home: usize,
        windows: Vec<Rect>,
    ) -> Overlay {
        let home = home.min(shots.len().saturating_sub(1));
        let bounds = capture::bounds(shots.iter().map(|s| &s.output));

        let surfaces: Vec<Surface> = shots
            .into_iter()
            .enumerate()
            .map(|(i, shot)| {
                let window = surface_window(app, &shot.monitor, i == home);
                let stage = gtk4::Overlay::new();
                let canvas = PaintArea::new();
                canvas.set_hexpand(true);
                canvas.set_vexpand(true);
                canvas.set_cursor_from_name(Some("crosshair"));
                stage.set_child(Some(&canvas));
                window.set_child(Some(&stage));
                let rect = Rect::new(
                    shot.output.x - bounds.x,
                    shot.output.y - bounds.y,
                    shot.output.width,
                    shot.output.height,
                );
                Surface {
                    window,
                    stage,
                    canvas,
                    output: shot.output,
                    rect,
                    texture: frame_texture(&shot.frame),
                    frame: shot.frame,
                }
            })
            .collect();

        let kinds = app.config.borrow().kinds();
        let delays = app.config.borrow().delay.choices.clone();
        let prefs = app.prefs.get();

        let slot: Rc<RefCell<Option<WeakOverlay>>> = Rc::new(RefCell::new(None));
        let s = slot.clone();
        let on_bar: Rc<dyn Fn(BarAction)> = Rc::new(move |a| {
            if let Some(o) = s.borrow().as_ref().and_then(WeakOverlay::upgrade) {
                o.bar_action(a);
            }
        });
        let bar = CaptureBar::new(app.t, &kinds, app.compositor.has_windows(), on_bar);
        surfaces[home].stage.add_overlay(&bar.root);

        let inner = Rc::new(Inner {
            app: app.clone(),
            surfaces,
            home: Cell::new(home),
            bar,
            desk: RefCell::new(None),
            windows,
            kinds,
            delays,
            st: RefCell::new(State {
                kind,
                mode: Mode::Region,
                delay: prefs.delay,
                audio: prefs.audio,
                mic: prefs.mic,
                drag: Rect::default(),
                mouse: Point::new(-1000.0, -1000.0),
                phase: Phase::Aim,
                op: None,
                last_press: None,
                what: None,
            }),
            layer: RefCell::new(None),
            closed: Cell::new(false),
            hover: Cell::new(None),
        });
        let o = Overlay(inner);
        slot.replace(Some(o.downgrade()));
        o.wire();
        o.sync_bar();
        for (i, s) in o.0.surfaces.iter().enumerate() {
            if i != home {
                s.window.present();
            }
        }
        o.0.surfaces[home].window.present();
        o
    }

    pub fn downgrade(&self) -> WeakOverlay {
        WeakOverlay(Rc::downgrade(&self.0))
    }

    pub fn same(&self, other: &Overlay) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn spans(&self) -> bool {
        self.0.surfaces.len() > 1
    }

    fn wire(&self) {
        for (i, surface) in self.0.surfaces.iter().enumerate() {
            let weak = self.downgrade();
            surface.canvas.set_draw(move |w, s, _, _| {
                if let Some(o) = weak.upgrade() {
                    let r = o.surface_rect(i);
                    let (vw, vh) = o.view_size();
                    s.save();
                    s.translate(&graphene::Point::new(-r.x as f32, -r.y as f32));
                    view::paint(&o, w, s, vw, vh);
                    s.restore();
                }
            });

            let legacy = gtk4::EventControllerLegacy::new();
            let weak = self.downgrade();
            legacy.connect_event(move |_, ev| {
                let Some(o) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                o.pointer_event(i, ev)
            });
            surface.canvas.add_controller(legacy);

            let hover = gtk4::EventControllerMotion::new();
            let weak = self.downgrade();
            hover.connect_enter(move |_, x, y| {
                let Some(o) = weak.upgrade() else {
                    return;
                };
                o.0.hover.set(Some(i));
                if o.0.st.borrow().op.is_none() {
                    let p = o.at(i, x, y);
                    o.motion(p);
                }
            });
            let weak = self.downgrade();
            hover.connect_leave(move |_| {
                if let Some(o) = weak.upgrade() {
                    if o.0.hover.get() == Some(i) {
                        o.0.hover.set(None);
                    }
                    o.queue_draw();
                }
            });
            surface.canvas.add_controller(hover);

            let keys = gtk4::EventControllerKey::new();
            let weak = self.downgrade();
            keys.connect_key_pressed(move |_, key, _, mods| match weak.upgrade() {
                Some(o) if o.key(key, mods) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            });
            surface.window.add_controller(keys);

            let weak = self.downgrade();
            surface.window.connect_close_request(move |_| {
                if let Some(o) = weak.upgrade() {
                    o.close();
                }
                glib::Propagation::Proceed
            });
        }
    }

    // ---- surfaces

    fn surface_rect(&self, i: usize) -> Rect {
        if self.spans() {
            self.0.surfaces[i].rect
        } else {
            self.view_rect()
        }
    }

    fn surface_at(&self, p: Point) -> Option<usize> {
        (0..self.0.surfaces.len()).find(|&i| self.surface_rect(i).contains(p))
    }

    fn surface_for(&self, r: &Rect) -> usize {
        let best = (0..self.0.surfaces.len())
            .map(|i| {
                let a = r.clamp_to(&self.surface_rect(i));
                (i, a.w * a.h)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, area)) if area > 0.0 => i,
            _ => self.0.home.get(),
        }
    }

    fn rehome(&self, i: usize) {
        let old = self.0.home.replace(i);
        if old == i {
            return;
        }
        self.0.surfaces[old]
            .window
            .set_keyboard_mode(KeyboardMode::None);
        self.0.surfaces[i]
            .window
            .set_keyboard_mode(KeyboardMode::Exclusive);
    }

    fn follow_selection(&self) {
        if !self.spans() || self.phase() != Phase::Adjust {
            return;
        }
        let i = self.surface_for(&self.selection());
        if i == self.0.home.get() {
            return;
        }
        let layer = self.layer();
        if let Some(l) = &layer {
            l.detach(self);
        }
        self.rehome(i);
        self.queue_draw();
    }

    fn at(&self, i: usize, x: f64, y: f64) -> Point {
        let r = self.surface_rect(i);
        self.clamp(x + r.x, y + r.y)
    }

    pub(super) fn probe(&self, p: Point) -> (&Frame, &gdk::Texture, f64, Rect) {
        let i = self.surface_at(p).unwrap_or(self.0.home.get());
        let s = &self.0.surfaces[i];
        let r = self.surface_rect(i);
        let k = f64::from(s.frame.width()) / r.w.max(1.0);
        (&s.frame, &s.texture, k, r)
    }

    // ---- accessors for feature layers

    pub fn app(&self) -> Rc<App> {
        self.0.app.clone()
    }

    pub fn frame(&self) -> Frame {
        self.desk(self.k()).0
    }

    pub fn texture(&self) -> gdk::Texture {
        self.desk(self.k()).1
    }

    fn desk(&self, k: f64) -> (Frame, gdk::Texture) {
        if let [s] = self.0.surfaces.as_slice() {
            return (s.frame.clone(), s.texture.clone());
        }
        if let Some((dk, f, t)) = self.0.desk.borrow().as_ref()
            && *dk == k
        {
            return (f.clone(), t.clone());
        }
        let outputs: Vec<OutputInfo> = self.0.surfaces.iter().map(|s| s.output.clone()).collect();
        let frames: Vec<Frame> = self.0.surfaces.iter().map(|s| s.frame.clone()).collect();
        let frame = capture::desktop(&outputs, &frames, Some(k));
        let texture = frame_texture(&frame);
        self.0
            .desk
            .replace(Some((k, frame.clone(), texture.clone())));
        (frame, texture)
    }

    fn scale_for(&self, r: &Rect) -> f64 {
        let scales = self.0.surfaces.iter().enumerate().map(|(i, s)| {
            let a = r.clamp_to(&self.surface_rect(i));
            (
                a.w * a.h > 0.0,
                capture::scale_of(&s.output, &s.frame.image),
            )
        });
        let touched = scales
            .clone()
            .filter(|(hit, _)| *hit)
            .map(|(_, k)| k)
            .fold(0.0, f64::max);
        if touched > 0.0 {
            touched
        } else {
            scales.map(|(_, k)| k).fold(f64::MIN_POSITIVE, f64::max)
        }
    }

    fn crop_image(&self, r: &Rect) -> Option<image::RgbaImage> {
        let c = self.crop_of(r)?;
        let k = if self.spans() {
            self.scale_for(r)
        } else {
            self.k()
        };
        Some(self.desk(k).0.crop(c))
    }

    pub fn window(&self) -> &gtk4::Window {
        &self.0.surfaces[self.0.home.get()].window
    }

    pub fn stage(&self) -> &gtk4::Overlay {
        &self.0.surfaces[self.0.home.get()].stage
    }

    pub fn stage_rect(&self) -> Rect {
        self.surface_rect(self.0.home.get())
    }

    pub fn canvas(&self) -> &PaintArea {
        &self.0.surfaces[self.0.home.get()].canvas
    }

    pub fn set_cursor(&self, name: &str) {
        for s in &self.0.surfaces {
            s.canvas.set_cursor_from_name(Some(name));
        }
    }

    pub fn kind(&self) -> Kind {
        self.0.st.borrow().kind
    }

    pub fn mode(&self) -> Mode {
        self.0.st.borrow().mode
    }

    pub fn phase(&self) -> Phase {
        self.0.st.borrow().phase
    }

    pub fn mouse(&self) -> Point {
        self.0.st.borrow().mouse
    }

    pub fn pixel_hex(&self) -> String {
        view::loupe_hex(self)
    }

    pub fn is_closed(&self) -> bool {
        self.0.closed.get()
    }

    pub fn view_size(&self) -> (f64, f64) {
        if let [s] = self.0.surfaces.as_slice() {
            let w = f64::from(s.canvas.width());
            let h = f64::from(s.canvas.height());
            return if w > 0.0 && h > 0.0 {
                (w, h)
            } else {
                (s.output.width, s.output.height)
            };
        }
        let b = capture::bounds(self.0.surfaces.iter().map(|s| &s.output));
        (b.w, b.h)
    }

    pub fn view_rect(&self) -> Rect {
        let (w, h) = self.view_size();
        Rect::new(0.0, 0.0, w, h)
    }

    fn desk_px(&self, k: f64) -> (u32, u32) {
        if let [s] = self.0.surfaces.as_slice() {
            return (s.frame.width(), s.frame.height());
        }
        let (w, h) = self.view_size();
        (
            (w * k).round().max(1.0) as u32,
            (h * k).round().max(1.0) as u32,
        )
    }

    pub fn k(&self) -> f64 {
        if self.spans() {
            self.scale_for(&self.selection())
        } else {
            f64::from(self.desk_px(1.0).0) / self.view_size().0.max(1.0)
        }
    }

    pub fn hover_window(&self) -> Option<Rect> {
        let m = self.mouse();
        self.0.windows.iter().find(|w| w.contains(m)).copied()
    }

    pub fn selection(&self) -> Rect {
        let (mode, drag, phase) = {
            let st = self.0.st.borrow();
            (st.mode, st.drag, st.phase)
        };
        if phase == Phase::Adjust {
            return drag;
        }
        match mode {
            Mode::Screen => {
                let i = self.surface_at(self.mouse()).unwrap_or(self.0.home.get());
                self.surface_rect(i)
            }
            Mode::Window => self.hover_window().unwrap_or_default(),
            Mode::Region => drag,
        }
    }

    pub fn set_selection(&self, r: Rect) {
        self.0.st.borrow_mut().drag = r.clamp_to(&self.view_rect());
        self.queue_draw();
    }

    pub fn crop_of(&self, r: &Rect) -> Option<PixelRect> {
        let (w, h) = self.view_size();
        let k = if self.spans() { self.scale_for(r) } else { 1.0 };
        let (fw, fh) = self.desk_px(k);
        geom::crop(r, w, h, fw, fh)
    }

    pub fn crop(&self) -> Option<PixelRect> {
        self.crop_of(&self.selection())
    }

    pub fn area_of(&self, r: Rect) -> Area {
        let i = self.surface_for(&r);
        let s = self.surface_rect(i);
        Area {
            output: self.0.surfaces[i].output.name.clone(),
            rect: r.translate(-s.x, -s.y),
        }
    }

    pub fn area(&self) -> Area {
        self.area_of(self.selection())
    }

    pub fn what(&self) -> String {
        {
            let st = self.0.st.borrow();
            if st.phase == Phase::Adjust
                && let Some(w) = &st.what
            {
                return w.clone();
            }
        }
        let mode = self.mode();
        format!(
            "{} · {}",
            self.0.app.t.modes[mode.index()],
            crate::files::clock()
        )
    }

    pub fn hovering(&self) -> bool {
        self.0.hover.get().is_some()
    }

    pub fn queue_draw(&self) {
        for s in &self.0.surfaces {
            s.canvas.queue_draw();
        }
    }

    pub fn layer(&self) -> Option<Rc<dyn OverlayLayer>> {
        self.0.layer.borrow().clone()
    }

    pub fn set_layer(&self, layer: Option<Rc<dyn OverlayLayer>>) {
        let old = self.0.layer.replace(layer);
        if let Some(old) = old {
            old.detach(self);
        }
        self.sync_bar();
        self.queue_draw();
    }

    pub fn replace_layer(
        &self,
        layer: Option<Rc<dyn OverlayLayer>>,
    ) -> Option<Rc<dyn OverlayLayer>> {
        let old = self.0.layer.replace(layer);
        self.sync_bar();
        self.queue_draw();
        old
    }

    pub fn set_chrome_visible(&self, on: bool) {
        self.0.bar.root.set_visible(on);
    }

    // ---- closing and delivery

    pub fn close(&self) {
        if self.0.closed.replace(true) {
            return;
        }
        if let Some(layer) = self.0.layer.take() {
            layer.detach(self);
        }
        let mut prefs = self.0.app.prefs.get();
        {
            let st = self.0.st.borrow();
            prefs.delay = st.delay;
            prefs.audio = st.audio;
            prefs.mic = st.mic;
        }
        self.0.app.prefs.set(prefs);
        for s in &self.0.surfaces {
            s.window.set_visible(false);
            s.window.destroy();
        }
        self.0.app.overlay_closed(self);
    }

    pub fn cancel(&self) {
        self.close();
    }

    pub fn deliver_photo(&self, img: image::RgbaImage, copy_only: bool) {
        let app = self.app();
        let what = self.what();
        let area = Some(self.area());
        self.close();
        deliver::photo(&app, img, copy_only, what, area);
    }

    // ---- actions

    fn sync_bar(&self) {
        let (kind, mode, delay, audio, mic, phase) = {
            let st = self.0.st.borrow();
            (st.kind, st.mode, st.delay, st.audio, st.mic, st.phase)
        };
        self.0.bar.sync(BarState {
            kind,
            mode,
            delay: self.seconds(delay),
            audio,
            mic,
        });
        let layered = self.0.layer.borrow().is_some();
        let selecting = matches!(self.0.st.borrow().op, Some(Op::New(_)));
        self.0
            .bar
            .root
            .set_visible(phase == Phase::Aim && !layered && !selecting);
    }

    fn seconds(&self, delay: usize) -> u32 {
        let d = &self.0.delays;
        d.get(delay % d.len().max(1)).copied().unwrap_or(0)
    }

    fn bar_action(&self, a: BarAction) {
        {
            let mut st = self.0.st.borrow_mut();
            match a {
                BarAction::Kind(k) => st.kind = k,
                BarAction::Mode(m) => st.mode = m,
                BarAction::Delay => st.delay = (st.delay + 1) % self.0.delays.len().max(1),
                BarAction::Audio => st.audio = !st.audio,
                BarAction::Mic => st.mic = !st.mic,
            }
        }
        self.sync_bar();
        self.queue_draw();
    }

    pub fn set_mode(&self, m: Mode) {
        let m = if m == Mode::Window && !self.0.app.compositor.has_windows() {
            Mode::Region
        } else {
            m
        };
        self.0.st.borrow_mut().mode = m;
        self.sync_bar();
        self.queue_draw();
    }

    pub fn capture_now(&self) {
        if let Some(layer) = self.layer() {
            layer.confirm(self);
            return;
        }
        if self.phase() == Phase::Adjust {
            self.confirm();
        } else {
            self.fire(true);
        }
    }

    pub fn confirm(&self) {
        let Some(img) = self.crop_image(&self.selection()) else {
            return;
        };
        self.deliver_photo(img, false);
    }

    fn select_all(&self) {
        {
            let mut st = self.0.st.borrow_mut();
            st.drag = self.view_rect();
            st.mode = Mode::Region;
        }
        self.sync_bar();
        self.fire(false);
    }

    fn single_output(&self, r: &Rect) -> Option<(OutputInfo, Rect, PixelRect, f64)> {
        let i = self.surface_for(r);
        let s = &self.0.surfaces[i];
        let sr = self.surface_rect(i);
        let local = r.clamp_to(&sr).translate(-sr.x, -sr.y);
        let crop = geom::crop(&local, sr.w, sr.h, s.frame.width(), s.frame.height())?;
        let k = f64::from(s.frame.width()) / sr.w.max(1.0);
        Some((s.output.clone(), local, crop, k))
    }

    fn fire(&self, quick: bool) {
        if self.0.layer.borrow().is_some() {
            return;
        }
        let (kind, mode, delay) = {
            let st = self.0.st.borrow();
            (st.kind, st.mode, self.seconds(st.delay))
        };
        if mode == Mode::Window && self.hover_window().is_none() {
            return;
        }
        let sel = self.selection();
        let r = if sel.usable() { sel } else { self.view_rect() };
        let Some(c) = self.crop_of(&r) else {
            return;
        };
        let app = self.app();
        match kind {
            Kind::Video | Kind::Gif => {
                let Some((output, area, crop, k)) = self.single_output(&r) else {
                    return;
                };
                let req = record::RecordRequest {
                    kind,
                    output,
                    area,
                    crop,
                    k,
                    full: mode == Mode::Screen,
                    delay,
                    audio: self.0.st.borrow().audio,
                    mic: self.0.st.borrow().mic,
                };
                self.close();
                app.recorder.start(&app, req);
            }
            Kind::Scroll => {
                let Some((output, area, crop, k)) = self.single_output(&r) else {
                    return;
                };
                let req = scroll::ScrollRequest {
                    output,
                    area,
                    crop,
                    k,
                };
                self.close();
                app.scroller.start(&app, req);
            }
            Kind::Photo if !quick && delay == 0 => {
                let what = self.what();
                {
                    let mut st = self.0.st.borrow_mut();
                    st.what = Some(what);
                    st.drag = r;
                    st.mode = Mode::Region;
                    st.phase = Phase::Adjust;
                }
                self.rehome(self.surface_for(&r));
                self.sync_bar();
                self.queue_draw();
                editor::begin(self);
            }
            Kind::Text => {
                {
                    let mut st = self.0.st.borrow_mut();
                    st.drag = r;
                    st.mode = Mode::Region;
                }
                self.rehome(self.surface_for(&r));
                ocr::open(self, r);
            }
            Kind::Qr => {
                let Some(img) = self.crop_image(&r) else {
                    return;
                };
                let area = self.area_of(r);
                self.close();
                qr::scan(&app, img, area);
            }
            Kind::Photo if delay == 0 => {
                {
                    let mut st = self.0.st.borrow_mut();
                    st.drag = r;
                }
                self.confirm();
            }
            Kind::Photo => {
                let what = self.what();
                let area = self.area_of(r);
                let outputs: Vec<OutputInfo> =
                    self.0.surfaces.iter().map(|s| s.output.clone()).collect();
                self.close();
                let k = self.spans().then(|| self.scale_for(&r));
                deliver::delayed_photo(&app, outputs, k, c, delay, what, area);
            }
        }
    }

    // ---- input

    fn key(&self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        if let Some(layer) = self.layer()
            && layer.key(self, key, mods)
        {
            return true;
        }
        let phase = self.phase();
        let has_windows = self.0.app.compositor.has_windows();
        match key {
            gdk::Key::Escape => self.cancel(),
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if self.0.layer.borrow().is_some() {
                    return false;
                }
                if phase == Phase::Adjust {
                    self.confirm()
                } else {
                    self.fire(false)
                }
            }
            _ if phase != Phase::Aim || self.0.layer.borrow().is_some() => return false,
            gdk::Key::a | gdk::Key::A if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                self.select_all()
            }
            gdk::Key::space if has_windows => self.set_mode(Mode::Window),
            gdk::Key::Tab => {
                let m = self.mode().cycle(1, has_windows);
                self.set_mode(m);
            }
            gdk::Key::ISO_Left_Tab => {
                let m = self.mode().cycle(-1, has_windows);
                self.set_mode(m);
            }
            gdk::Key::t | gdk::Key::T if self.kind().takes_delay() => {
                self.bar_action(BarAction::Delay)
            }
            gdk::Key::r | gdk::Key::R => {
                let k = self.kind();
                let i = self.0.kinds.iter().position(|x| *x == k).unwrap_or(0);
                let next = self.0.kinds[(i + 1) % self.0.kinds.len()];
                self.bar_action(BarAction::Kind(next));
            }
            gdk::Key::a | gdk::Key::A if self.kind() == Kind::Video => {
                self.bar_action(BarAction::Audio)
            }
            gdk::Key::m | gdk::Key::M if self.kind() == Kind::Video => {
                self.bar_action(BarAction::Mic)
            }
            _ => return false,
        }
        true
    }

    fn clamp(&self, x: f64, y: f64) -> Point {
        let (w, h) = self.view_size();
        Point::new(x.clamp(0.0, w), y.clamp(0.0, h))
    }

    fn pointer_event(&self, i: usize, ev: &gdk::Event) -> glib::Propagation {
        let Some((x, y)) = ev.position() else {
            return glib::Propagation::Proceed;
        };
        let p = self.at(i, x, y);
        match ev.event_type() {
            gdk::EventType::MotionNotify => {
                if self.0.hover.get().is_none() {
                    self.0.hover.set(Some(i));
                }
                self.motion(p);
            }
            gdk::EventType::ButtonPress => {
                let button = ev
                    .downcast_ref::<gdk::ButtonEvent>()
                    .map_or(1, |b| b.button());
                self.press(p, button);
            }
            gdk::EventType::ButtonRelease => {
                let button = ev
                    .downcast_ref::<gdk::ButtonEvent>()
                    .map_or(1, |b| b.button());
                self.release(p, button);
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn clicks(&self, p: Point) -> i32 {
        let now = Instant::now();
        let mut st = self.0.st.borrow_mut();
        let n = match st.last_press {
            Some((t, q, n))
                if now.duration_since(t) < Duration::from_millis(400)
                    && (q.x - p.x).abs() < 5.0
                    && (q.y - p.y).abs() < 5.0 =>
            {
                n + 1
            }
            _ => 1,
        };
        st.last_press = Some((now, p, n));
        n
    }

    fn press(&self, p: Point, button: u32) {
        let clicks = self.clicks(p);
        self.0.st.borrow_mut().mouse = p;
        if let Some(layer) = self.layer()
            && layer.wants_pointer(self, p)
        {
            self.0.st.borrow_mut().op = Some(Op::Layer);
            layer.pointer(
                self,
                PointerEvent::Press {
                    at: p,
                    button,
                    clicks,
                },
            );
            return;
        }
        if button != 1 {
            return;
        }
        let (phase, mode) = {
            let st = self.0.st.borrow();
            (st.phase, st.mode)
        };
        if phase == Phase::Adjust {
            if let Some(h) = geom::hit_handle(
                &self.selection(),
                p,
                self.0.app.theme.borrow().m.handle_size,
            ) {
                let sel = self.selection();
                self.0.st.borrow_mut().op = Some(Op::Resize(h, sel, p));
                return;
            }
            if self.0.layer.borrow().is_some() {
                return;
            }
            let mut st = self.0.st.borrow_mut();
            st.phase = Phase::Aim;
            st.mode = Mode::Region;
            st.what = None;
            drop(st);
            self.sync_bar();
        } else if mode != Mode::Region {
            self.fire(false);
            return;
        }
        let mut st = self.0.st.borrow_mut();
        st.op = Some(Op::New(p));
        st.drag = Rect::new(p.x, p.y, 0.0, 0.0);
        drop(st);
        self.sync_bar();
        self.queue_draw();
    }

    fn motion(&self, p: Point) {
        let layer = self.layer();
        let bounds = self.view_rect();
        let mut forward = false;
        {
            let mut st = self.0.st.borrow_mut();
            st.mouse = p;
            match st.op {
                Some(Op::New(from)) => st.drag = Rect::from_points(from, p),
                Some(Op::Resize(h, start, origin)) => {
                    st.drag = geom::drag_handle(h, &start, p.x - origin.x, p.y - origin.y, &bounds);
                }
                Some(Op::Layer) => forward = true,
                None => {}
            }
        }
        let pressed = self.0.st.borrow().op.is_some();
        if let Some(layer) = &layer
            && (forward || (!pressed && layer.wants_pointer(self, p)))
        {
            layer.pointer(self, PointerEvent::Motion { at: p, pressed });
        }
        self.update_cursor(p, layer.as_ref());
        self.queue_draw();
    }

    fn update_cursor(&self, p: Point, layer: Option<&Rc<dyn OverlayLayer>>) {
        if layer.is_some_and(|l| l.wants_pointer(self, p)) {
            return;
        }
        let name = if self.phase() == Phase::Adjust {
            geom::hit_handle(
                &self.selection(),
                p,
                self.0.app.theme.borrow().m.handle_size,
            )
            .map_or("crosshair", Handle::cursor)
        } else {
            "crosshair"
        };
        self.set_cursor(name);
    }

    fn release(&self, p: Point, button: u32) {
        let op = self.0.st.borrow_mut().op.take();
        match op {
            Some(Op::Layer) => {
                if let Some(layer) = self.layer() {
                    layer.pointer(self, PointerEvent::Release { at: p, button });
                }
                self.follow_selection();
            }
            Some(Op::New(_)) => {
                self.sync_bar();
                let (phase, mode, drag) = {
                    let st = self.0.st.borrow();
                    (st.phase, st.mode, st.drag)
                };
                if phase == Phase::Aim && mode == Mode::Region && drag.usable() {
                    self.fire(false);
                } else if !drag.usable() {
                    self.0.st.borrow_mut().drag = Rect::default();
                }
            }
            Some(Op::Resize(..)) => {
                if let Some(layer) = self.layer() {
                    layer.selection_changed(self);
                }
                self.follow_selection();
            }
            None => {}
        }
        self.queue_draw();
    }
}
