mod bar;
mod mark;
mod render;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk4::{gdk, gio, glib, graphene, prelude::*};
use image::RgbaImage;

use crate::geom::{Point, Rect};
use crate::theme::{Color, Theme};
use crate::ui::overlay::{Chrome, Overlay, OverlayLayer, PointerEvent, WeakOverlay};
use crate::ui::widgets::pill_label;
use crate::{files, notify, ocr};

use bar::{Cmd, EditBar, View};
use mark::{Edges, FONTS, History, REDACT};
pub use mark::{Mark, Shape, Tool};
use render::{BlurCache, Painter};

pub fn begin(overlay: &Overlay) {
    let ed = Editor::new(overlay);
    ed.attach(overlay);
    overlay.set_layer(Some(ed));
}

// ---- state

#[derive(Clone, Copy)]
enum Op {
    Resize { e: Edges, from: Rect, p: Point },
    Move { from: Rect, p: Point },
    New { from: Rect, p: Point },
    Mark { p: Point },
    Draw,
}

struct Typing {
    at: Point,
    color: Color,
    size: f64,
}

type Sizes = [f64; Tool::ALL.len()];

thread_local! {
    static SIZES: Cell<Option<Sizes>> = const { Cell::new(None) };
}

struct State {
    tool: Tool,
    ink: usize,
    custom: Color,
    sizes: Sizes,
    preview: bool,
    picking: bool,
    history: History,
    live: Option<Mark>,
    picked: Option<usize>,
    nudge: Point,
    op: Option<Op>,
    busy: bool,
    popped: bool,
    lane: usize,
    typing: Option<Typing>,
}

impl State {
    fn sized(&self) -> Option<(usize, Tool, f64)> {
        let i = self.picked?;
        let m = self.history.marks.get(i)?;
        Some((i, m.tool, m.size()?))
    }

    fn size(&self) -> f64 {
        self.sized()
            .map_or(self.sizes[self.tool.index()], |(_, _, s)| s)
    }
}

pub struct Editor {
    me: Weak<Editor>,
    overlay: WeakOverlay,
    st: RefCell<State>,
    bar: EditBar,
    hint: gtk4::Label,
    entry_box: gtk4::Box,
    entry: gtk4::Text,
    css: gtk4::CssProvider,
    blur: BlurCache,
    attached: Cell<bool>,
    ocr_ready: bool,
    scroll: gtk4::EventControllerScroll,
    tick: Cell<u32>,
}

fn editor_css(t: &Theme, typing: Option<&Typing>) -> String {
    let m = &t.m;
    let (color, size) = typing.map_or((t.c("bright"), FONTS[1]), |ty| (ty.color, ty.size));
    format!(
        r#"
.screepy button.swatch {{
  min-width: 0; min-height: 0; padding: 0; margin: 0; border: none; border-radius: {r}px;
  background: none; box-shadow: none; outline: none;
}}
.screepy button.tool.dot {{ min-width: {dot}px; }}
.screepy button.tool.nudge {{ min-width: {nudge}px; }}
.screepy .size-value {{ font-size: {small}px; font-weight: 600; color: @text; }}
.screepy .typing {{ border: 1px solid {edge}; border-radius: 3px; padding: 3px; background: none; }}
.screepy .typing text {{
  background: none; color: {color}; caret-color: {color}; padding: 0; margin: 0; min-height: 0;
  font-family: "{family}", sans-serif; font-size: {size}px; font-weight: 600;
}}
.screepy .typing text selection {{ background-color: {sel}; color: {color}; }}
"#,
        r = m.radius_sm,
        dot = m.btn - 4.0,
        nudge = m.btn - 10.0,
        small = m.size_sm,
        edge = t.c("bright").with_alpha(0.5).css(),
        color = color.css(),
        family = t.family,
        size = size,
        sel = t.c("sel").css(),
    )
}

fn shift_held(o: &Overlay) -> bool {
    WidgetExt::display(o.window())
        .default_seat()
        .and_then(|s| s.keyboard())
        .is_some_and(|k| k.modifier_state().contains(gdk::ModifierType::SHIFT_MASK))
}

fn scratch_path(prefix: &str) -> PathBuf {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    files::runtime_dir().join(format!("{prefix}{ms}.png"))
}

impl Editor {
    fn new(overlay: &Overlay) -> Rc<Editor> {
        let app = overlay.app();
        let theme = app.theme.borrow();
        let t = app.t;
        let ocr_ready = app.config.borrow().ocr.enable;
        Rc::new_cyclic(|me: &Weak<Editor>| {
            let w = me.clone();
            let on: Rc<dyn Fn(Cmd)> = Rc::new(move |c| {
                if let Some(e) = w.upgrade() {
                    e.command(c);
                }
            });
            let bar = EditBar::new(&theme, t, on);

            let hint = pill_label(t.pick_hint);
            hint.set_halign(gtk4::Align::Center);
            hint.set_visible(false);
            hint.set_can_target(false);

            let entry = gtk4::Text::new();
            let entry_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            entry_box.add_css_class("typing");
            entry_box.set_halign(gtk4::Align::Start);
            entry_box.set_valign(gtk4::Align::Start);
            entry_box.append(&entry);
            entry_box.set_visible(false);
            let w = me.clone();
            entry.connect_activate(move |_| {
                if let Some(e) = w.upgrade() {
                    e.commit_word();
                    e.refresh();
                }
            });
            let w = me.clone();
            entry.connect_changed(move |_| {
                if let Some(e) = w.upgrade() {
                    e.fit_entry();
                }
            });

            let scroll = gtk4::EventControllerScroll::new(
                gtk4::EventControllerScrollFlags::VERTICAL
                    | gtk4::EventControllerScrollFlags::DISCRETE,
            );
            let w = me.clone();
            scroll.connect_scroll(move |c, _, dy| {
                let ctrl = c
                    .current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK);
                if dy == 0.0 || !ctrl {
                    return glib::Propagation::Proceed;
                }
                if let Some(e) = w.upgrade() {
                    e.command(Cmd::Grow(if dy < 0.0 { 1 } else { -1 }));
                }
                glib::Propagation::Stop
            });

            let base = theme
                .strokes
                .get(1)
                .or(theme.strokes.first())
                .copied()
                .map_or(4.0, mark::clamp_size);
            let sizes = SIZES.get().unwrap_or([base; Tool::ALL.len()]);

            Editor {
                me: me.clone(),
                overlay: overlay.downgrade(),
                st: RefCell::new(State {
                    tool: Tool::Pen,
                    ink: 0,
                    custom: theme.c("bright"),
                    sizes,
                    preview: false,
                    picking: false,
                    history: History::default(),
                    live: None,
                    picked: None,
                    nudge: Point::default(),
                    op: None,
                    busy: false,
                    popped: false,
                    lane: 0,
                    typing: None,
                }),
                bar,
                hint,
                entry_box,
                entry,
                css: gtk4::CssProvider::new(),
                blur: BlurCache::default(),
                attached: Cell::new(false),
                ocr_ready,
                scroll,
                tick: Cell::new(0),
            }
        })
    }

    // ---- widgets

    fn attach(&self, o: &Overlay) {
        if self.attached.replace(true) {
            return;
        }
        let stage = o.stage();
        stage.add_overlay(&self.entry_box);
        stage.add_overlay(&self.bar.root);
        stage.add_overlay(&self.bar.pop);
        stage.add_overlay(&self.hint);
        stage.add_controller(self.scroll.clone());
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &self.css,
                crate::theme::PRIORITY + 1,
            );
        }
        self.load_css();
        self.refresh();
    }

    fn load_css(&self) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        let app = o.app();
        let theme = app.theme.borrow();
        self.css
            .load_from_string(&editor_css(&theme, self.st.borrow().typing.as_ref()));
    }

    fn inks(&self) -> Vec<Color> {
        self.overlay
            .upgrade()
            .map(|o| o.app().theme.borrow().inks.clone())
            .unwrap_or_default()
    }

    fn colour(&self) -> Color {
        let st = self.st.borrow();
        self.inks().get(st.ink).copied().unwrap_or(st.custom)
    }

    fn view(&self) -> View {
        let colour = self.colour();
        let st = self.st.borrow();
        View {
            tool: st.tool,
            ink: st.ink,
            colour,
            custom: st.custom,
            picking: st.picking,
            size: st.size(),
            can_undo: st.history.can_undo(),
            can_redo: st.history.can_redo(),
            ocr: self.ocr_ready,
            popped: st.popped,
        }
    }

    fn refresh(&self) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        self.bar.sync(&self.view());
        let drawing = matches!(
            self.st.borrow().op,
            Some(Op::Resize { .. } | Op::Move { .. } | Op::New { .. } | Op::Draw)
        );
        self.bar.root.set_opacity(if drawing { 0.35 } else { 1.0 });
        self.place(&o);
        o.queue_draw();
    }

    fn place(&self, o: &Overlay) {
        let home = o.stage_rect();
        let (vw, vh) = (home.w, home.h);
        let app = o.app();
        let m = app.theme.borrow().m.clone();
        let layout = bar::layout_for(vw - 16.0, &m, app.theme.borrow().inks.len());
        if layout != self.bar.layout() {
            self.bar.set_layout(layout);
            self.st.borrow_mut().popped = false;
            self.bar.sync(&self.view());
        }
        let (bw, bh) = natural_size(&self.bar.root);
        let sel = o.selection().translate(-home.x, -home.y);
        let p = bar::place(&sel, bw, bh, vw, vh);
        self.bar.root.set_margin_start(p.x.max(0.0) as i32);
        self.bar.root.set_margin_top(p.y.max(0.0) as i32);

        let picking = self.st.borrow().picking;
        self.hint.set_visible(picking);
        if p.y + bh > vh - 70.0 {
            self.hint.set_valign(gtk4::Align::Start);
            self.hint.set_margin_top(24);
            self.hint.set_margin_bottom(0);
        } else {
            self.hint.set_valign(gtk4::Align::End);
            self.hint.set_margin_bottom(24);
            self.hint.set_margin_top(0);
        }

        if self.bar.pop.is_visible() {
            let me = self.me.clone();
            let above = !p.under;
            glib::idle_add_local_once(move || {
                if let Some(e) = me.upgrade() {
                    e.place_pop(above);
                }
            });
        }
    }

    fn place_pop(&self, above: bool) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        let lane = self.st.borrow().lane;
        let from = self.bar.ink_button(lane);
        let Some(at) = from.compute_point(
            o.stage(),
            &graphene::Point::new(from.width() as f32 / 2.0, 0.0),
        ) else {
            return;
        };
        let (at_x, at_y) = (f64::from(at.x()), f64::from(at.y()));
        let home = o.stage_rect();
        let (vw, vh) = (home.w, home.h);
        let app = o.app();
        let m = app.theme.borrow().m.clone();
        let (pw, ph) = natural_size(&self.bar.pop);
        let x = (at_x - pw / 2.0).min(vw - pw - 8.0).max(8.0);
        let y = if above {
            at_y - ph - 8.0
        } else {
            at_y + m.btn + m.bar_pad + 8.0
        };
        self.bar.pop.set_margin_start(x.max(0.0) as i32);
        self.bar
            .pop
            .set_margin_top(y.clamp(0.0, (vh - ph).max(0.0)) as i32);
    }

    fn page(o: &Overlay) -> Rect {
        let k = o.k();
        o.crop().map_or_else(Rect::default, |c| {
            Rect::new(
                f64::from(c.x) / k,
                f64::from(c.y) / k,
                f64::from(c.w) / k,
                f64::from(c.h) / k,
            )
        })
    }

    // ---- commands

    fn command(&self, c: Cmd) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        if self.st.borrow().busy {
            return;
        }
        match c {
            Cmd::Tool(t) => self.use_tool(t),
            Cmd::Ink(i) => self.tint(i),
            Cmd::Pick => self.toggle_pick(),
            Cmd::Size(i) => self.pick_size(i),
            Cmd::Grow(d) => self.step_size(d),
            Cmd::Pop(lane) => {
                let mut st = self.st.borrow_mut();
                st.lane = lane;
                st.popped = !st.popped;
            }
            Cmd::Undo => self.undo(),
            Cmd::Redo => self.redo(),
            Cmd::Ocr => return self.ocr(&o),
            Cmd::Pin => return self.pin(&o),
            Cmd::Save | Cmd::Done => return self.save(&o, false),
            Cmd::Copy => return self.save(&o, true),
            Cmd::Cancel => return o.cancel(),
        }
        self.refresh();
    }

    fn use_tool(&self, t: Tool) {
        self.commit_word();
        let mut st = self.st.borrow_mut();
        st.picking = false;
        st.tool = t;
        if t != Tool::Select {
            st.picked = None;
        }
    }

    fn tint(&self, i: usize) {
        let inks = self.inks();
        let mut st = self.st.borrow_mut();
        st.ink = i.min(inks.len());
        st.picking = false;
        let c = inks.get(st.ink).copied().unwrap_or(st.custom);
        if let Some(p) = st.picked
            && let Some(m) = st.history.marks.get(p)
            && m.tool != Tool::Blur
            && m.color != c
        {
            let m = Mark {
                color: c,
                ..m.clone()
            };
            st.history.replace(p, m);
        }
    }

    fn toggle_pick(&self) {
        self.commit_word();
        let mut st = self.st.borrow_mut();
        st.picking = !st.picking;
        st.popped = false;
    }

    fn pick_size(&self, i: usize) {
        let size = self
            .overlay
            .upgrade()
            .and_then(|o| o.app().theme.borrow().strokes.get(i).copied());
        if let Some(size) = size {
            self.set_size(size);
        }
    }

    fn step_size(&self, d: i32) {
        let cur = self.st.borrow().size();
        self.set_size(mark::step_size(cur, d));
    }

    fn set_size(&self, size: f64) {
        let size = mark::clamp_size(size);
        let mut st = self.st.borrow_mut();
        let picked = st.sized();
        let tool = match picked {
            Some((i, tool, _)) => {
                st.history.resize(i, size);
                tool
            }
            None => st.tool,
        };
        st.sizes[tool.index()] = size;
        SIZES.set(Some(st.sizes));
        let typing = match st.typing.as_mut() {
            Some(ty) if picked.is_none() => {
                ty.size = Tool::Text.extent(size);
                true
            }
            _ => false,
        };
        drop(st);
        if let Some((i, _, _)) = picked {
            self.refit(i);
        }
        if typing {
            self.load_css();
            self.fit_entry();
        }
        self.flash();
    }

    fn refit(&self, i: usize) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        let word = match self.st.borrow().history.marks.get(i).map(|m| &m.shape) {
            Some(Shape::Text { text, size, .. }) => Some((text.clone(), *size)),
            _ => None,
        };
        let Some((text, size)) = word else {
            return;
        };
        let app = o.app();
        let (w, h) = {
            let theme = app.theme.borrow();
            ui_size(&render::text_layout(
                o.canvas().upcast_ref(),
                &theme,
                &text,
                size,
            ))
        };
        self.st.borrow_mut().history.refit(i, w, h);
    }

    fn flash(&self) {
        let n = self.tick.get().wrapping_add(1);
        self.tick.set(n);
        self.st.borrow_mut().preview = true;
        let me = self.me.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
            let Some(e) = me.upgrade() else {
                return;
            };
            if e.tick.get() != n {
                return;
            }
            e.st.borrow_mut().preview = false;
            if let Some(o) = e.overlay.upgrade()
                && !o.is_closed()
            {
                o.queue_draw();
            }
        });
    }

    fn undo(&self) {
        self.commit_word();
        let mut st = self.st.borrow_mut();
        st.history.undo();
        st.picked = None;
    }

    fn redo(&self) {
        let mut st = self.st.borrow_mut();
        st.history.redo();
        st.picked = None;
    }

    fn remove(&self) {
        let mut st = self.st.borrow_mut();
        if let Some(p) = st.picked.take() {
            st.history.remove(p);
        }
    }

    // ---- text entry

    fn start_word(&self, o: &Overlay, at: Point) {
        let colour = self.colour();
        let size = Tool::Text.extent(self.st.borrow().sizes[Tool::Text.index()]);
        let app = o.app();
        let h = {
            let theme = app.theme.borrow();
            let l = render::text_layout(o.canvas().upcast_ref(), &theme, "Ag", size);
            ui_size(&l).1
        };
        let top = Point::new(at.x, at.y - h / 2.0);
        self.st.borrow_mut().typing = Some(Typing {
            at: top,
            color: colour,
            size,
        });
        self.load_css();
        self.entry.set_text("");
        self.entry.set_width_chars(1);
        self.fit_entry();
        let home = o.stage_rect();
        self.entry_box
            .set_margin_start((top.x - home.x - 4.0).max(0.0) as i32);
        self.entry_box
            .set_margin_top((top.y - home.y - 4.0).max(0.0) as i32);
        self.entry_box.set_visible(true);
        self.entry.grab_focus();
    }

    fn fit_entry(&self) {
        let Some(o) = self.overlay.upgrade() else {
            return;
        };
        let Some(size) = self.st.borrow().typing.as_ref().map(|t| t.size) else {
            return;
        };
        let text = self.entry.text();
        let app = o.app();
        let theme = app.theme.borrow();
        let sample = if text.is_empty() { " " } else { text.as_str() };
        let l = render::text_layout(o.canvas().upcast_ref(), &theme, sample, size);
        let (w, _) = ui_size(&l);
        self.entry.set_size_request(w.ceil() as i32 + 4, -1);
    }

    fn hide_word(&self) {
        self.st.borrow_mut().typing = None;
        self.entry_box.set_visible(false);
        if let Some(o) = self.overlay.upgrade() {
            GtkWindowExt::set_focus(o.window(), None::<&gtk4::Widget>);
        }
    }

    fn commit_word(&self) {
        let Some(ty) = self.st.borrow_mut().typing.take() else {
            return;
        };
        let text = self.entry.text().to_string();
        if !text.trim().is_empty()
            && let Some(o) = self.overlay.upgrade()
        {
            let app = o.app();
            let (w, h) = {
                let theme = app.theme.borrow();
                ui_size(&render::text_layout(
                    o.canvas().upcast_ref(),
                    &theme,
                    &text,
                    ty.size,
                ))
            };
            self.st.borrow_mut().history.push(Mark {
                tool: Tool::Text,
                color: ty.color,
                width: 0.0,
                shape: Shape::Text {
                    at: ty.at,
                    text,
                    size: ty.size,
                    w,
                    h,
                },
            });
        }
        self.hide_word();
    }

    // ---- finishing

    fn render(&self, o: &Overlay) -> Option<RgbaImage> {
        let c = o.crop()?;
        let marks = self.st.borrow().history.marks.clone();
        if marks.is_empty() {
            return Some(o.frame().crop(c));
        }
        let renderer = o.window().renderer()?;
        let app = o.app();
        let theme = app.theme.borrow();
        let frame = o.frame();
        let canvas = o.canvas().clone().upcast::<gtk4::Widget>();
        let painter = Painter {
            widget: &canvas,
            theme: &theme,
            frame: &frame,
            k: o.k(),
            blur: &self.blur,
        };
        render::flatten(&painter, &renderer, &o.texture(), o.view_size(), c, &marks)
    }

    fn settle(&self) {
        self.commit_word();
        let mut st = self.st.borrow_mut();
        st.picked = None;
        st.picking = false;
        st.popped = false;
    }

    fn save(&self, o: &Overlay, copy_only: bool) {
        self.settle();
        if o.crop().is_none() {
            return;
        }
        self.st.borrow_mut().busy = true;
        match self.render(o) {
            Some(img) => o.deliver_photo(img, copy_only),
            None => {
                let t = o.app().t;
                notify::send(t.app, t.edit_failed, "");
                o.cancel();
            }
        }
    }

    fn ocr(&self, o: &Overlay) {
        if !self.ocr_ready || o.crop().is_none() {
            return;
        }
        self.settle();
        self.refresh();
        ocr::open(o, Self::page(o));
    }

    fn pin(&self, o: &Overlay) {
        self.settle();
        let Some(img) = self.render(o) else {
            return;
        };
        self.st.borrow_mut().busy = true;
        self.refresh();
        let app = o.app();
        let area = o.area_of(Self::page(o));
        let weak = o.downgrade();
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let path = scratch_path("screepy-pin-");
            let p = path.clone();
            let written = gio::spawn_blocking(move || files::write_png(&p, &img)).await;
            let t = app.t;
            let result = match written {
                Ok(Ok(_)) => app.pins.add(&app, &path, Some(area)),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(anyhow::anyhow!("pin thread failed")),
            };
            match result {
                Ok(()) => {
                    if let Some(o) = weak.upgrade() {
                        o.cancel();
                    }
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&path);
                    notify::send(t.app, t.pin_failed, &e.to_string());
                    if let Some(ed) = me.upgrade() {
                        ed.st.borrow_mut().busy = false;
                        ed.refresh();
                    }
                }
            }
        });
    }

    // ---- pointer

    fn cursor_for(&self, o: &Overlay, p: Point) -> &'static str {
        let st = self.st.borrow();
        if st.picking {
            return "crosshair";
        }
        let area = o.selection();
        if let Some(e) = mark::edge_at(&area, p) {
            return e.cursor();
        }
        if !mark::inside(&area, p) {
            return "crosshair";
        }
        match st.tool {
            Tool::Select if mark::mark_at(&st.history.marks, p).is_some() => "pointer",
            Tool::Select => "move",
            Tool::Text => "text",
            _ => "crosshair",
        }
    }

    fn press(&self, o: &Overlay, p: Point) {
        self.commit_word();
        let inks = self.inks();
        let colour = self.colour();
        let mut st = self.st.borrow_mut();
        st.popped = false;
        st.preview = false;
        st.history.settle();
        if st.picking {
            if let Some(c) = Color::parse(&o.pixel_hex()) {
                st.custom = c;
            }
            drop(st);
            self.tint(inks.len());
            return;
        }
        let area = o.selection();
        if let Some(e) = mark::edge_at(&area, p) {
            st.op = Some(Op::Resize { e, from: area, p });
            return;
        }
        if !mark::inside(&area, p) {
            st.picked = None;
            st.op = Some(Op::New { from: area, p });
            return;
        }
        let w = st.tool.extent(st.sizes[st.tool.index()]);
        let mk = |tool: Tool, width: f64, shape: Shape| Mark {
            tool,
            color: colour,
            width,
            shape,
        };
        let live = match st.tool {
            Tool::Select => {
                let picked = mark::mark_at(&st.history.marks, p);
                st.picked = picked;
                st.op = Some(if st.picked.is_some() {
                    Op::Mark { p }
                } else {
                    Op::Move { from: area, p }
                });
                return;
            }
            Tool::Text => {
                drop(st);
                self.start_word(o, p);
                return;
            }
            Tool::Step => {
                let n = mark::next_step(&st.history.marks);
                st.history
                    .push(mk(Tool::Step, 0.0, Shape::Step { at: p, r: w, n }));
                return;
            }
            t @ (Tool::Pen | Tool::Highlighter) => mk(t, w, Shape::Path(vec![p])),
            Tool::Redact => Mark {
                tool: Tool::Redact,
                color: REDACT,
                width: 0.0,
                shape: Shape::Span(p, p),
            },
            t => mk(t, w, Shape::Span(p, p)),
        };
        st.live = Some(live);
        st.op = Some(Op::Draw);
    }

    fn drag(&self, o: &Overlay, p: Point) {
        let (vw, vh) = o.view_size();
        let mut st = self.st.borrow_mut();
        let Some(op) = st.op else {
            return;
        };
        let reshape = match op {
            Op::Resize { e, from, p: q } => {
                Some(mark::resize(&from, e, p.x - q.x, p.y - q.y, vw, vh))
            }
            Op::Move { from, p: q } => Some(mark::moved(&from, p.x - q.x, p.y - q.y, vw, vh)),
            Op::New { p: q, .. } => Some(Rect::from_points(q, p)),
            Op::Mark { p: q } => {
                st.nudge = Point::new(p.x - q.x, p.y - q.y);
                None
            }
            Op::Draw => {
                let shift = shift_held(o);
                if let Some(l) = st.live.as_mut() {
                    match &mut l.shape {
                        Shape::Path(pts) => pts.push(p),
                        Shape::Span(a, b) => {
                            *b = if shift && l.tool != Tool::Blur {
                                let square =
                                    matches!(l.tool, Tool::Rect | Tool::Ellipse | Tool::Redact);
                                mark::snap(*a, p, square)
                            } else {
                                p
                            };
                        }
                        _ => {}
                    }
                }
                None
            }
        };
        drop(st);
        if let Some(r) = reshape {
            o.set_selection(r);
        }
    }

    fn release(&self, o: &Overlay) {
        let mut st = self.st.borrow_mut();
        let op = st.op.take();
        let live = st.live.take();
        let nudge = std::mem::take(&mut st.nudge);
        match op {
            Some(Op::New { from, .. }) => {
                let a = o.selection();
                if a.w < 4.0 || a.h < 4.0 {
                    drop(st);
                    o.set_selection(from);
                }
            }
            Some(Op::Mark { .. }) if nudge.x != 0.0 || nudge.y != 0.0 => {
                if let Some(i) = st.picked
                    && let Some(m) = st.history.marks.get(i)
                {
                    let m = m.shifted(nudge.x, nudge.y);
                    st.history.replace(i, m);
                }
            }
            Some(Op::Draw) => {
                if let Some(l) = live
                    && l.worth_keeping()
                {
                    st.history.push(l);
                }
            }
            _ => {}
        }
    }
}

fn natural_size(w: &impl IsA<gtk4::Widget>) -> (f64, f64) {
    let (_, nw, _, _) = w.measure(gtk4::Orientation::Horizontal, -1);
    let (_, nh, _, _) = w.measure(gtk4::Orientation::Vertical, nw);
    let mx = w.margin_start() + w.margin_end();
    let my = w.margin_top() + w.margin_bottom();
    (f64::from(nw - mx), f64::from(nh - my))
}

fn ui_size(l: &gtk4::pango::Layout) -> (f64, f64) {
    crate::ui::draw::pixel_size(l)
}

// ---- overlay layer

impl OverlayLayer for Editor {
    fn key(&self, o: &Overlay, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        if self.st.borrow().busy {
            return true;
        }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let ch = key.to_lower().to_unicode().map(|c| c.to_ascii_lowercase());
        match key {
            gdk::Key::Escape => {
                let (typing, picking) = {
                    let st = self.st.borrow();
                    (st.typing.is_some(), st.picking)
                };
                if typing {
                    self.hide_word();
                } else if picking {
                    self.st.borrow_mut().picking = false;
                } else {
                    o.cancel();
                    return true;
                }
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                self.save(o, false);
                return true;
            }
            _ if ctrl => match ch {
                Some('s') => {
                    self.save(o, false);
                    return true;
                }
                Some('c') => {
                    self.save(o, true);
                    return true;
                }
                Some('y') => self.redo(),
                Some('z') if shift => self.redo(),
                Some('z') => self.undo(),
                Some('p') => {
                    self.pin(o);
                    return true;
                }
                _ => return false,
            },
            gdk::Key::Delete | gdk::Key::BackSpace | gdk::Key::KP_Delete => self.remove(),
            _ => match ch {
                Some(c) if Tool::from_key(c).is_some() => {
                    if let Some(t) = Tool::from_key(c) {
                        self.use_tool(t);
                    }
                }
                Some('o') => {
                    self.ocr(o);
                    return true;
                }
                Some(c @ '1'..='8') => self.tint(c as usize - '1' as usize),
                Some('i') => self.toggle_pick(),
                Some('[') => self.step_size(-1),
                Some(']') => self.step_size(1),
                _ => return false,
            },
        }
        self.refresh();
        true
    }

    fn snapshot(&self, o: &Overlay, s: &gtk4::Snapshot) {
        if !self.attached.get() {
            let me = self.me.clone();
            let weak = o.downgrade();
            glib::idle_add_local_once(move || {
                if let (Some(e), Some(o)) = (me.upgrade(), weak.upgrade())
                    && !o.is_closed()
                {
                    e.attach(&o);
                }
            });
        }
        let app = o.app();
        let theme = app.theme.borrow();
        let frame = o.frame();
        let canvas = o.canvas().clone().upcast::<gtk4::Widget>();
        let painter = Painter {
            widget: &canvas,
            theme: &theme,
            frame: &frame,
            k: o.k(),
            blur: &self.blur,
        };
        let st = self.st.borrow();
        let marks: Vec<Mark> = st
            .history
            .marks
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if Some(i) == st.picked && (st.nudge.x != 0.0 || st.nudge.y != 0.0) {
                    m.shifted(st.nudge.x, st.nudge.y)
                } else {
                    m.clone()
                }
            })
            .chain(st.live.clone())
            .collect();
        painter.marks(s, &Self::page(o), marks.iter());
        if st.preview && st.typing.is_none() && st.sized().is_none() && st.live.is_none() {
            let area = o.selection();
            let at = Some(o.mouse())
                .filter(|p| mark::inside(&area, *p))
                .unwrap_or(Point::new(area.x + area.w / 2.0, area.y + area.h / 2.0));
            let n = mark::next_step(&st.history.marks);
            let size = st.sizes[st.tool.index()];
            if let Some(m) = mark::sample(st.tool, self.colour(), size, at, n) {
                painter.marks(s, &Self::page(o), std::iter::once(&m));
            }
        }
        if st.tool == Tool::Select
            && let Some(m) = st.picked.and_then(|i| st.history.marks.get(i))
        {
            let b = m.bounds().translate(st.nudge.x, st.nudge.y);
            render::outline(s, &b, theme.c("accent"));
        }
    }

    fn wants_pointer(&self, _o: &Overlay, _at: Point) -> bool {
        true
    }

    fn pointer(&self, o: &Overlay, event: PointerEvent) {
        if self.st.borrow().busy {
            return;
        }
        match event {
            PointerEvent::Press { at, button: 1, .. } => self.press(o, at),
            PointerEvent::Press { .. } => return,
            PointerEvent::Motion { at, pressed } => {
                if pressed && self.st.borrow().op.is_some() {
                    self.drag(o, at);
                } else {
                    o.set_cursor(self.cursor_for(o, at));
                    if self.st.borrow().picking {
                        o.queue_draw();
                    }
                    return;
                }
            }
            PointerEvent::Release { .. } => self.release(o),
        }
        self.refresh();
    }

    fn chrome(&self) -> Chrome {
        Chrome {
            handles: true,
            guides: false,
            loupe: self.st.borrow().picking,
            size_pill: true,
        }
    }

    fn confirm(&self, o: &Overlay) -> bool {
        if !self.st.borrow().busy {
            self.save(o, false);
        }
        true
    }

    fn selection_changed(&self, _o: &Overlay) {
        self.refresh();
    }

    fn detach(&self, o: &Overlay) {
        if !self.attached.replace(false) {
            return;
        }
        let stage = o.stage();
        stage.remove_overlay(&self.entry_box);
        stage.remove_overlay(&self.bar.root);
        stage.remove_overlay(&self.bar.pop);
        stage.remove_overlay(&self.hint);
        stage.remove_controller(&self.scroll);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_remove_provider_for_display(&display, &self.css);
        }
        o.set_cursor("crosshair");
    }
}
