use std::cell::RefCell;
use std::f64::consts::PI;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Instant;

use anyhow::Result;
use gtk4::{gdk, gio, glib, graphene, gsk, pango, prelude::*};

use super::engine::{self, Job, Outcome};
use super::model::{self, Doc};
use crate::geom::{Point, Rect};
use crate::shot::{ResultKind, ShotResult};
use crate::theme::{Color, Theme};
use crate::ui::draw;
use crate::ui::overlay::{Chrome, Overlay, OverlayLayer, PointerEvent, WeakOverlay};
use crate::ui::paint::PaintArea;
use crate::ui::widgets::{Tone, ToolButton, ToolGroup, Toolbar, pill_label};
use crate::{clipboard, notify};

const SWEEP: f64 = 48.0;
const BLINK_MS: f64 = 520.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Busy,
    Ready,
    Empty,
    Failed,
    Missing(&'static str),
}

struct Press {
    clicks: u32,
    from: Point,
    moved: bool,
}

struct State {
    status: Status,
    doc: Doc,
    image: Option<PathBuf>,
    sel: Option<(usize, usize)>,
    anchor: Option<(usize, usize)>,
    press: Option<Press>,
    serial: u64,
    since: Instant,
    hidden: Vec<gtk4::Widget>,
}

struct Ui {
    bar: Toolbar,
    dot: PaintArea,
    status: gtk4::Label,
    actions: ToolGroup,
    copy: ToolButton,
    copy_all: ToolButton,
    hint: gtk4::Label,
}

struct Inner {
    overlay: WeakOverlay,
    area: Rect,
    what: String,
    parent: RefCell<Option<Rc<dyn OverlayLayer>>>,
    nested: bool,
    job: RefCell<Job>,
    st: RefCell<State>,
    ui: Ui,
    tick: RefCell<Option<gtk4::TickCallbackId>>,
}

#[derive(Clone)]
pub struct Reader(Rc<Inner>);

fn ease_in_out_sine(t: f64) -> f64 {
    -((PI * t).cos() - 1.0) / 2.0
}

fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn shift_held(o: &Overlay) -> bool {
    WidgetExt::display(o.window())
        .default_seat()
        .and_then(|s| s.keyboard())
        .is_some_and(|d| d.modifier_state().contains(gdk::ModifierType::SHIFT_MASK))
}

fn colour_attrs(c: Color) -> pango::AttrList {
    let list = pango::AttrList::new();
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
    list.insert(pango::AttrColor::new_foreground(ch(c.r), ch(c.g), ch(c.b)));
    list.insert(pango::AttrInt::new_foreground_alpha(ch(c.a)));
    list.insert(pango::AttrInt::new_weight(pango::Weight::Medium));
    list
}

impl Reader {
    pub fn new(
        o: &Overlay,
        area: Rect,
        what: String,
        parent: Option<Rc<dyn OverlayLayer>>,
    ) -> Reader {
        let app = o.app();
        let t = app.t;
        let nested = parent.is_some();

        let bar = Toolbar::new(false);
        bar.root.set_halign(gtk4::Align::Start);
        bar.root.set_valign(gtk4::Align::Start);
        bar.root.set_visible(false);
        let info = bar.group();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.set_margin_start(10);
        row.set_margin_end(10);
        row.set_size_request(-1, app.theme.borrow().m.btn as i32);
        let dot = PaintArea::new();
        dot.set_size_request(6, 6);
        dot.set_valign(gtk4::Align::Center);
        let status = gtk4::Label::new(None);
        status.set_valign(gtk4::Align::Center);
        row.append(&dot);
        row.append(&status);
        info.add(&row);

        let actions = bar.group();
        let copy = ToolButton::new("copy", t.copy, "Ctrl+C");
        copy.set_label(t.copy);
        let copy_all = ToolButton::new("", t.copy_all, "");
        copy_all.set_label(t.copy_all);
        actions.add(&copy.button);
        actions.add(&copy_all.button);

        let exit = bar.group();
        let close = ToolButton::new("close", t.tip(if nested { "back" } else { "close" }), "Esc");
        close.set_tone(Tone::Danger);
        exit.add(&close.button);

        let hint = pill_label(t.ocr_hint);
        hint.set_halign(gtk4::Align::Center);
        hint.set_valign(gtk4::Align::End);
        hint.set_margin_bottom(28);
        hint.set_opacity(0.92);
        hint.set_can_target(false);
        hint.set_visible(false);

        let inner = Rc::new(Inner {
            overlay: o.downgrade(),
            area,
            what,
            parent: RefCell::new(parent),
            nested,
            job: RefCell::new(Job::default()),
            st: RefCell::new(State {
                status: Status::Idle,
                doc: Doc::default(),
                image: None,
                sel: None,
                anchor: None,
                press: None,
                serial: 0,
                since: Instant::now(),
                hidden: Vec::new(),
            }),
            ui: Ui {
                bar,
                dot,
                status,
                actions,
                copy,
                copy_all,
                hint,
            },
            tick: RefCell::new(None),
        });

        let weak = Rc::downgrade(&inner);
        inner.ui.dot.set_draw(move |_, s, w, h| {
            if let Some(i) = weak.upgrade() {
                i.paint_dot(s, w, h);
            }
        });
        let on = |f: fn(&Inner, &Overlay)| {
            let weak: Weak<Inner> = Rc::downgrade(&inner);
            move || {
                if let Some(i) = weak.upgrade()
                    && let Some(o) = i.overlay.upgrade()
                {
                    f(&i, &o);
                }
            }
        };
        inner.ui.copy.on_click(on(|i, o| i.copy(o, false)));
        inner.ui.copy_all.on_click(on(|i, o| i.copy(o, true)));
        close.on_click(on(|i, o| i.back(o)));
        Reader(inner)
    }

    pub fn attach(&self, o: &Overlay) {
        let i = &self.0;
        if i.nested {
            let mut hidden = Vec::new();
            let canvas: gtk4::Widget = o.canvas().clone().upcast();
            let mut next = o.stage().first_child();
            while let Some(w) = next {
                next = w.next_sibling();
                if w != canvas && w.is_visible() {
                    w.set_visible(false);
                    hidden.push(w);
                }
            }
            i.st.borrow_mut().hidden = hidden;
        }
        o.stage().add_overlay(&i.ui.bar.root);
        o.stage().add_overlay(&i.ui.hint);
        let weak = Rc::downgrade(i);
        let id = o.canvas().add_tick_callback(move |_, _| {
            let Some(i) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if i.animating()
                && let Some(o) = i.overlay.upgrade()
            {
                o.queue_draw();
                i.ui.dot.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        i.tick.replace(Some(id));
        i.start(o);
    }
}

impl Inner {
    // ---- recognition

    fn start(self: &Rc<Self>, o: &Overlay) {
        let serial = {
            let mut st = self.st.borrow_mut();
            st.serial += 1;
            st.status = Status::Busy;
            st.since = Instant::now();
            st.doc = Doc::default();
            st.sel = None;
            st.anchor = None;
            st.serial
        };
        self.job.borrow().kill();
        let job = Job::default();
        self.job.replace(job.clone());
        let Some(c) = o.crop_of(&self.area) else {
            self.finish(serial, Err(anyhow::anyhow!("empty area")));
            return;
        };
        let img = o.frame().crop(c);
        let langs = super::languages(&o.app());
        let weak = Rc::downgrade(self);
        self.refresh();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || engine::run(&img, &langs, &job)).await;
            let res = res.unwrap_or_else(|_| Err(anyhow::anyhow!("recognition panicked")));
            if let Some(i) = weak.upgrade() {
                i.finish(serial, res);
            }
        });
    }

    fn finish(&self, serial: u64, res: Result<Option<Outcome>>) {
        {
            let mut st = self.st.borrow_mut();
            if st.serial != serial || st.status != Status::Busy {
                return;
            }
            match res {
                Ok(None) => return,
                Ok(Some(out)) => {
                    st.status = if out.doc.is_empty() {
                        Status::Empty
                    } else {
                        Status::Ready
                    };
                    st.doc = out.doc;
                    st.image = Some(out.image);
                }
                Err(e) => {
                    eprintln!("screepy: {e:#}");
                    st.status = crate::tools::missing(&e).map_or(Status::Failed, Status::Missing);
                }
            }
            st.since = Instant::now();
        }
        self.refresh();
        if let Some(o) = self.overlay.upgrade() {
            self.update_cursor(&o, o.mouse());
            o.queue_draw();
        }
    }

    fn stop(&self) {
        self.st.borrow_mut().serial += 1;
        self.job.borrow().kill();
    }

    // ---- text and selection

    fn status(&self) -> Status {
        self.st.borrow().status
    }

    fn selection_text(&self) -> Option<String> {
        let st = self.st.borrow();
        st.sel.map(|(a, b)| st.doc.text_of(a, b))
    }

    fn select_all(&self) {
        {
            let mut st = self.st.borrow_mut();
            if st.status != Status::Ready || st.doc.is_empty() {
                return;
            }
            st.sel = Some((0, st.doc.words.len() - 1));
        }
        self.changed();
    }

    fn changed(&self) {
        self.refresh();
        if let Some(o) = self.overlay.upgrade() {
            o.queue_draw();
        }
    }

    fn copy(&self, o: &Overlay, all: bool) {
        let (text, image) = {
            let st = self.st.borrow();
            if st.status != Status::Ready {
                return;
            }
            let text = if all {
                st.doc.all_text()
            } else {
                st.sel
                    .map(|(a, b)| st.doc.text_of(a, b))
                    .unwrap_or_default()
            };
            (text, st.image.clone())
        };
        if text.is_empty() {
            return;
        }
        let app = o.app();
        let area = o.area_of(self.area);
        let what = self.what.clone();
        o.close();
        glib::spawn_future_local(async move {
            let t = app.t;
            let body = text.clone();
            let copied = gio::spawn_blocking(move || clipboard::copy_text(&body)).await;
            if !matches!(copied, Ok(Ok(()))) {
                notify::send(t.app, t.text_failed, "");
                return;
            }
            let (n, c) = model::stats(&text);
            let mut r = ShotResult::new(ResultKind::Text);
            r.dims = (t.lines)(n, c);
            r.image = image;
            r.body = text;
            r.what = what;
            r.area = Some(area);
            app.card.show(&app, r);
        });
    }

    fn back(&self, o: &Overlay) {
        if !self.nested {
            o.cancel();
            return;
        }
        self.teardown(o);
        let hidden = std::mem::take(&mut self.st.borrow_mut().hidden);
        for w in hidden {
            w.set_visible(true);
        }
        let parent = self.parent.borrow_mut().take();
        o.replace_layer(parent);
        o.set_cursor("crosshair");
    }

    fn teardown(&self, o: &Overlay) {
        self.stop();
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
        o.stage().remove_overlay(&self.ui.bar.root);
        o.stage().remove_overlay(&self.ui.hint);
    }

    // ---- pointer

    fn local(&self, at: Point, k: f64) -> (f64, f64) {
        ((at.x - self.area.x) * k, (at.y - self.area.y) * k)
    }

    fn update_cursor(&self, o: &Overlay, at: Point) {
        let text = self.status() == Status::Ready && self.area.contains(at);
        o.set_cursor(if text { "text" } else { "default" });
    }

    fn extend(&self, o: &Overlay, at: Point) {
        let (px, py) = self.local(at, o.k());
        let mut st = self.st.borrow_mut();
        let clicks = st.press.as_ref().map_or(1, |p| p.clicks);
        let Some(anchor) = st.anchor else {
            return;
        };
        let Some(unit) = st.doc.hit(px, py).and_then(|i| st.doc.unit(i, clicks)) else {
            return;
        };
        st.sel = Some(model::extend(anchor, unit));
    }

    fn press(&self, o: &Overlay, at: Point, clicks: i32) {
        if self.status() != Status::Ready || !self.area.contains(at) {
            return;
        }
        let clicks = model::click_cycle(clicks);
        let shift = shift_held(o);
        {
            let mut st = self.st.borrow_mut();
            st.press = Some(Press {
                clicks,
                from: at,
                moved: false,
            });
            if shift && st.sel.is_some() && clicks == 1 {
                if let Some(p) = st.press.as_mut() {
                    p.moved = true;
                }
                drop(st);
                self.extend(o, at);
                self.changed();
                return;
            }
            let (px, py) = self.local(at, o.k());
            let Some(unit) = st.doc.hit(px, py).and_then(|i| st.doc.unit(i, clicks)) else {
                return;
            };
            st.anchor = Some(unit);
            st.sel = if clicks == 1 { None } else { Some(unit) };
        }
        self.changed();
    }

    fn drag(&self, o: &Overlay, at: Point) {
        {
            let mut st = self.st.borrow_mut();
            let Some(p) = st.press.as_mut() else {
                return;
            };
            let dist = (at.x - p.from.x).abs() + (at.y - p.from.y).abs();
            if !p.moved && p.clicks == 1 && dist < 4.0 {
                return;
            }
            p.moved = true;
        }
        self.extend(o, at);
        self.changed();
    }

    // ---- ui

    fn refresh(&self) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        let app = o.app();
        let t = app.t;
        let theme = app.theme.borrow();
        let status = self.status();
        let picked = self.selection_text();
        let text = match status {
            Status::Idle => String::new(),
            Status::Busy => t.recognising.to_owned(),
            Status::Empty => t.text_none.to_owned(),
            Status::Failed => t.text_failed.to_owned(),
            Status::Missing(tool) => (t.missing)(tool),
            Status::Ready => match &picked {
                Some(s) => {
                    let (n, c) = model::stats(s);
                    (t.picked)(n, c)
                }
                None => {
                    let (n, c) = model::stats(&self.st.borrow().doc.all_text());
                    (t.lines)(n, c)
                }
            },
        };
        let colour = match status {
            Status::Empty | Status::Failed | Status::Missing(_) => theme.c("hot"),
            _ if picked.is_some() => theme.c("bright"),
            _ => theme.c("dim"),
        };
        self.ui.status.set_text(&text);
        self.ui.status.set_attributes(Some(&colour_attrs(colour)));
        let ready = status == Status::Ready;
        self.ui.actions.set_visible(ready);
        self.ui.copy.button.set_sensitive(picked.is_some());
        self.ui.copy_all.set_tone(if picked.is_some() {
            Tone::Plain
        } else {
            Tone::Accent
        });
        self.ui.hint.set_visible(ready);
        self.ui.bar.root.set_visible(status != Status::Idle);
        self.ui.dot.queue_draw();
        drop(theme);
        self.place(&o);
    }

    fn place(&self, o: &Overlay) {
        let root = &self.ui.bar.root;
        root.set_margin_start(0);
        root.set_margin_top(0);
        let (_, w, _, _) = root.measure(gtk4::Orientation::Horizontal, -1);
        let (_, h, _, _) = root.measure(gtk4::Orientation::Vertical, w);
        let (w, h) = (f64::from(w), f64::from(h));
        let home = o.stage_rect();
        let (vw, vh) = (home.w, home.h);
        let a = self.area.translate(-home.x, -home.y);
        let x = (a.right() - w).min(vw - w - 8.0).max(8.0);
        let below = a.bottom() + 10.0;
        let above = a.y - h - 10.0;
        let y = if below + h + 8.0 <= vh {
            below
        } else if above >= 8.0 {
            above
        } else {
            a.bottom() - h - 10.0
        };
        root.set_margin_start(x.round().max(0.0) as i32);
        root.set_margin_top(y.round().max(0.0) as i32);
    }

    fn animating(&self) -> bool {
        let st = self.st.borrow();
        let anim = self.anim_ms();
        st.status == Status::Busy
            || (st.status == Status::Ready && st.since.elapsed().as_secs_f64() * 1000.0 < anim)
    }

    fn anim_ms(&self) -> f64 {
        self.overlay
            .upgrade()
            .map_or(160.0, |o| f64::from(o.app().theme.borrow().m.anim))
    }

    fn paint_dot(&self, s: &gtk4::Snapshot, w: f64, h: f64) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        let app = o.app();
        let theme = app.theme.borrow();
        let (status, since) = {
            let st = self.st.borrow();
            (st.status, st.since)
        };
        let colour = match status {
            Status::Busy => theme.c("accent"),
            Status::Ready => theme.c("ok"),
            _ => theme.c("hot"),
        };
        let alpha = if status == Status::Busy {
            let ms = since.elapsed().as_secs_f64() * 1000.0 % (BLINK_MS * 2.0);
            let (from, to, t) = if ms < BLINK_MS {
                (1.0, 0.25, ms / BLINK_MS)
            } else {
                (0.25, 1.0, ms / BLINK_MS - 1.0)
            };
            from + (to - from) * ease_in_out_sine(t)
        } else {
            1.0
        };
        let d = w.min(h);
        let r = Rect::new((w - d) / 2.0, (h - d) / 2.0, d, d);
        s.push_opacity(alpha);
        draw::fill_rounded(s, &r, d / 2.0, colour);
        s.pop();
    }

    fn paint(&self, o: &Overlay, s: &gtk4::Snapshot, t: &Theme) {
        let a = self.area;
        let st = self.st.borrow();
        s.push_clip(&draw::rect(a.x, a.y, a.w, a.h));
        if st.status == Status::Busy {
            let period = (a.h * 3.0).max(900.0);
            let ms = st.since.elapsed().as_secs_f64() * 1000.0 % period;
            let y = a.y - SWEEP + (a.h + SWEEP) * ease_in_out_sine(ms / period);
            let accent = t.c("accent");
            let band = draw::rect(a.x, y, a.w, SWEEP);
            s.append_linear_gradient(
                &band,
                &graphene::Point::new(a.x as f32, y as f32),
                &graphene::Point::new(a.x as f32, (y + SWEEP) as f32),
                &[
                    gsk::ColorStop::new(0.0, accent.with_alpha(0.0).rgba()),
                    gsk::ColorStop::new(1.0, accent.with_alpha(0.16).rgba()),
                ],
            );
            draw::fill(
                s,
                &Rect::new(a.x, y + SWEEP - 1.0, a.w, 1.0),
                accent.with_alpha(0.7),
            );
        }
        if st.status == Status::Ready {
            let k = o.k().max(f64::MIN_POSITIVE);
            let fade = ease_out_cubic(st.since.elapsed().as_secs_f64() * 1000.0 / self.anim_ms());
            s.push_opacity(fade);
            let hover = t.c("hover");
            for w in &st.doc.words {
                let r = Rect::new(
                    a.x + w.x / k - 1.0,
                    a.y + w.y / k - 1.0,
                    w.w / k + 2.0,
                    w.h / k + 2.0,
                );
                draw::fill_rounded(s, &r, 2.0, hover);
            }
            if let Some((lo, hi)) = st.sel {
                let sel = t.c("textSel");
                for l in &st.doc.lines {
                    let (x0, x1) = (l.first.max(lo), l.last.min(hi));
                    if x0 > x1 {
                        continue;
                    }
                    let (wa, wb) = (&st.doc.words[x0], &st.doc.words[x1]);
                    let r = Rect::new(
                        a.x + wa.x / k - 2.0,
                        a.y + l.y / k - 2.0,
                        (wb.x + wb.w - wa.x) / k + 4.0,
                        l.h / k + 4.0,
                    );
                    draw::fill_rounded(s, &r, 3.0, sel);
                }
            }
            s.pop();
        }
        s.pop();
    }
}

impl OverlayLayer for Reader {
    fn key(&self, o: &Overlay, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        let i = &self.0;
        if key == gdk::Key::Escape {
            i.back(o);
            return true;
        }
        if mods.contains(gdk::ModifierType::CONTROL_MASK) {
            match key.to_lower() {
                gdk::Key::a => i.select_all(),
                gdk::Key::c => i.copy(o, false),
                _ => {}
            }
        }
        true
    }

    fn snapshot(&self, o: &Overlay, s: &gtk4::Snapshot) {
        let parent = self.0.parent.borrow().clone();
        if let Some(p) = parent {
            p.snapshot(o, s);
        }
        let app = o.app();
        let theme = app.theme.borrow();
        self.0.paint(o, s, &theme);
    }

    fn wants_pointer(&self, _o: &Overlay, _at: Point) -> bool {
        true
    }

    fn pointer(&self, o: &Overlay, event: PointerEvent) {
        let i = &self.0;
        match event {
            PointerEvent::Press {
                at,
                button: 1,
                clicks,
            } => i.press(o, at, clicks),
            PointerEvent::Press { .. } => {}
            PointerEvent::Motion { at, pressed } => {
                i.update_cursor(o, at);
                if pressed {
                    i.drag(o, at);
                }
            }
            PointerEvent::Release { .. } => i.st.borrow_mut().press = None,
        }
    }

    fn chrome(&self) -> Chrome {
        Chrome {
            handles: false,
            guides: false,
            loupe: false,
            size_pill: true,
        }
    }

    fn detach(&self, o: &Overlay) {
        let i = &self.0;
        i.teardown(o);
        let parent = i.parent.borrow_mut().take();
        if let Some(p) = parent {
            p.detach(o);
        }
    }
}
