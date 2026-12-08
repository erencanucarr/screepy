use std::cell::RefCell;
use std::rc::Rc;

use gtk4::{gsk, prelude::*};

use super::draw;
use super::paint::PaintArea;
use crate::geom::Rect;
use crate::icons;
use crate::theme::{Color, Theme};

// ---- icon

#[derive(Clone)]
pub struct Icon {
    pub area: PaintArea,
    name: Rc<RefCell<String>>,
}

impl Icon {
    pub fn new(name: &str, size: i32) -> Self {
        let area = PaintArea::new();
        area.set_size_request(size, size);
        area.set_valign(gtk4::Align::Center);
        area.set_halign(gtk4::Align::Center);
        area.set_can_target(false);
        let name = Rc::new(RefCell::new(name.to_owned()));
        let n = name.clone();
        area.set_draw(move |w, s, width, height| {
            let px = (width.max(height) * f64::from(w.scale_factor())).ceil() as u32;
            let Some(tex) = icons::texture(&n.borrow(), px.max(1)) else {
                return;
            };
            let bounds = draw::rect(0.0, 0.0, width, height);
            s.push_mask(gsk::MaskMode::Alpha);
            s.append_texture(&tex, &bounds);
            s.pop();
            s.append_color(&w.color(), &bounds);
            s.pop();
        });
        Self { area, name }
    }

    pub fn set_name(&self, name: &str) {
        if *self.name.borrow() != name {
            self.name.replace(name.to_owned());
            self.area.queue_draw();
        }
    }
}

// ---- tooltip

pub type TipText = Rc<RefCell<(String, String)>>;

pub fn attach_tip(widget: &impl IsA<gtk4::Widget>, text: &str, keys: &str) -> TipText {
    let widget = widget.as_ref();
    let cell: TipText = Rc::new(RefCell::new((text.to_owned(), keys.to_owned())));
    widget.set_has_tooltip(!text.is_empty());
    let state = cell.clone();
    widget.connect_query_tooltip(move |_, _, _, _, tip| {
        let (text, keys) = state.borrow().clone();
        if text.is_empty() {
            return false;
        }
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.add_css_class("screepy-tip");
        row.append(&gtk4::Label::new(Some(&text)));
        if !keys.is_empty() {
            let caps = gtk4::Box::new(gtk4::Orientation::Horizontal, 3);
            for k in keys.split('+') {
                let cap = gtk4::Label::new(Some(k));
                cap.add_css_class("keycap");
                caps.append(&cap);
            }
            row.append(&caps);
        }
        tip.set_custom(Some(&row));
        true
    });
    cell
}

// ---- tool button

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Accent,
    Danger,
}

#[derive(Clone)]
pub struct ToolButton {
    pub button: gtk4::Button,
    icon: Icon,
    label: gtk4::Label,
    tip: TipText,
}

impl ToolButton {
    pub fn new(icon: &str, tip: &str, keys: &str) -> Self {
        let button = gtk4::Button::new();
        button.add_css_class("tool");
        button.set_focusable(false);
        button.set_focus_on_click(false);
        button.set_cursor_from_name(Some("pointer"));
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        row.set_halign(gtk4::Align::Center);
        let ic = Icon::new(icon, 18);
        ic.area.set_visible(!icon.is_empty());
        let label = gtk4::Label::new(None);
        label.set_visible(false);
        row.append(&ic.area);
        row.append(&label);
        button.set_child(Some(&row));
        let tip = attach_tip(&button, tip, keys);
        Self {
            button,
            icon: ic,
            label,
            tip,
        }
    }

    pub fn set_icon(&self, name: &str) {
        self.icon.set_name(name);
    }

    pub fn set_tip(&self, tip: &str, keys: &str) {
        self.tip.replace((tip.to_owned(), keys.to_owned()));
        self.button.set_has_tooltip(!tip.is_empty());
    }

    pub fn set_label(&self, text: &str) {
        self.label.set_text(text);
        self.label.set_visible(!text.is_empty());
        if text.is_empty() {
            self.button.remove_css_class("labelled");
        } else {
            self.button.add_css_class("labelled");
        }
    }

    pub fn set_active(&self, on: bool) {
        if on {
            self.button.add_css_class("active");
        } else {
            self.button.remove_css_class("active");
        }
    }

    pub fn set_tone(&self, tone: Tone) {
        self.button.remove_css_class("accent");
        self.button.remove_css_class("danger");
        match tone {
            Tone::Accent => self.button.add_css_class("accent"),
            Tone::Danger => self.button.add_css_class("danger"),
            Tone::Plain => {}
        }
    }

    pub fn on_click<F: Fn() + 'static>(&self, f: F) {
        self.button.connect_clicked(move |_| f());
    }
}

// ---- toolbar and groups

#[derive(Clone)]
pub struct ToolGroup {
    pub cells: gtk4::Box,
    sep: gtk4::Box,
}

impl ToolGroup {
    pub fn add(&self, w: &impl IsA<gtk4::Widget>) {
        self.cells.append(w);
    }

    pub fn set_visible(&self, on: bool) {
        self.cells.set_visible(on);
        self.sep
            .set_visible(on && self.sep.prev_sibling().is_some());
    }
}

#[derive(Clone)]
pub struct Toolbar {
    pub root: gtk4::Box,
    vertical: bool,
}

impl Toolbar {
    pub fn new(vertical: bool) -> Self {
        let orient = if vertical {
            gtk4::Orientation::Vertical
        } else {
            gtk4::Orientation::Horizontal
        };
        let root = gtk4::Box::new(orient, 0);
        root.add_css_class("toolbar");
        if vertical {
            root.add_css_class("vertical");
        }
        root.set_halign(gtk4::Align::Center);
        root.set_valign(gtk4::Align::Center);
        Self { root, vertical }
    }

    pub fn group(&self) -> ToolGroup {
        let orient = if self.vertical {
            gtk4::Orientation::Vertical
        } else {
            gtk4::Orientation::Horizontal
        };
        let sep = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        sep.add_css_class("group-sep");
        if !self.vertical {
            sep.set_size_request(1, 18);
            sep.set_valign(gtk4::Align::Center);
        } else {
            sep.set_size_request(18, 1);
            sep.set_halign(gtk4::Align::Center);
        }
        sep.set_visible(self.root.first_child().is_some());
        let cells = gtk4::Box::new(orient, 2);
        cells.add_css_class("group");
        self.root.append(&sep);
        self.root.append(&cells);
        ToolGroup { cells, sep }
    }
}

pub fn pill_label(text: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(text));
    l.add_css_class("pill");
    l
}

// ---- colour swatch

#[derive(Clone)]
struct SwatchState {
    color: Color,
    on: bool,
    icon: Option<(String, Color)>,
}

#[derive(Clone)]
pub struct Swatch {
    pub button: gtk4::Button,
    area: PaintArea,
    state: Rc<RefCell<SwatchState>>,
}

impl Swatch {
    pub fn new(theme: &Theme, color: Color, tip: &str, keys: &str) -> Self {
        let button = gtk4::Button::new();
        button.add_css_class("swatch");
        button.set_focusable(false);
        button.set_focus_on_click(false);
        button.set_cursor_from_name(Some("pointer"));
        let m = &theme.m;
        let area = PaintArea::new();
        area.set_size_request((m.swatch + 10.0) as i32, m.btn as i32);
        area.set_can_target(false);
        button.set_child(Some(&area));
        let state = Rc::new(RefCell::new(SwatchState {
            color,
            on: false,
            icon: None,
        }));
        let st = state.clone();
        let (size, radius) = (m.swatch, m.radius_sm);
        let ring = theme.c("swatchRing");
        let edge = theme.c("swatchEdge");
        let b = button.downgrade();
        area.set_draw(move |w, s, width, height| {
            let st = st.borrow();
            let flags = b
                .upgrade()
                .map_or(gtk4::StateFlags::NORMAL, |b| b.state_flags());
            let (cx, cy) = (width / 2.0, height / 2.0);
            if st.on {
                let o = size + 6.0;
                let r = Rect::new(cx - o / 2.0, cy - o / 2.0, o, o);
                draw::border(s, &r, radius + 3.0, 1.5, ring);
            }
            let scale = if flags.contains(gtk4::StateFlags::ACTIVE) {
                0.88
            } else if flags.contains(gtk4::StateFlags::PRELIGHT) && !st.on {
                1.1
            } else {
                1.0
            };
            let z = size * scale;
            let r = Rect::new(cx - z / 2.0, cy - z / 2.0, z, z);
            draw::fill_rounded(s, &r, radius, st.color);
            draw::border(s, &r, radius, 1.0, edge);
            if let Some((name, tint)) = &st.icon {
                let px = (12.0 * f64::from(w.scale_factor())).ceil() as u32;
                if let Some(tex) = icons::texture(name, px) {
                    let bounds = draw::rect(cx - 6.0, cy - 6.0, 12.0, 12.0);
                    s.push_mask(gsk::MaskMode::Alpha);
                    s.append_texture(&tex, &bounds);
                    s.pop();
                    s.append_color(&tint.rgba(), &bounds);
                    s.pop();
                }
            }
        });
        let a = area.clone();
        button.connect_state_flags_changed(move |_, _| a.queue_draw());
        attach_tip(&button, tip, keys);
        Self {
            button,
            area,
            state,
        }
    }

    pub fn set(&self, color: Color, on: bool) {
        let mut st = self.state.borrow_mut();
        if st.color != color || st.on != on {
            st.color = color;
            st.on = on;
            self.area.queue_draw();
        }
    }

    pub fn set_icon(&self, name: &str, tint: Color) {
        let mut st = self.state.borrow_mut();
        let next = Some((name.to_owned(), tint));
        if st.icon != next {
            st.icon = next;
            self.area.queue_draw();
        }
    }

    pub fn on_click<F: Fn() + 'static>(&self, f: F) {
        self.button.connect_clicked(move |_| f());
    }
}

// ---- stroke size dots

#[derive(Clone)]
pub struct SizeDots {
    pub root: gtk4::Box,
    cells: Vec<(gtk4::Button, PaintArea)>,
    color: Rc<RefCell<Color>>,
}

impl SizeDots {
    pub fn new(theme: &Theme, sizes: &[f64], tip: &str) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, theme.m.gap as i32);
        let color = Rc::new(RefCell::new(theme.c("text")));
        let edge = theme.c("swatchEdge");
        let btn = theme.m.btn;
        let cells = sizes
            .iter()
            .map(|&size| {
                let button = gtk4::Button::new();
                button.add_css_class("tool");
                button.add_css_class("dot");
                button.set_focusable(false);
                button.set_focus_on_click(false);
                button.set_cursor_from_name(Some("pointer"));
                let area = PaintArea::new();
                area.set_size_request((btn - 4.0) as i32, btn as i32);
                area.set_can_target(false);
                let c = color.clone();
                area.set_draw(move |_, s, width, height| {
                    let d = (btn - 12.0).min(3.0 + size * 1.25);
                    let r = Rect::new((width - d) / 2.0, (height - d) / 2.0, d, d);
                    draw::fill_rounded(s, &r, d / 2.0, *c.borrow());
                    draw::border(s, &r, d / 2.0, 1.0, edge);
                });
                button.set_child(Some(&area));
                attach_tip(&button, &format!("{tip} · {size} px"), "");
                root.append(&button);
                (button, area)
            })
            .collect();
        Self { root, cells, color }
    }

    pub fn set(&self, current: Option<usize>, color: Color) {
        let changed = *self.color.borrow() != color;
        self.color.replace(color);
        for (i, (b, a)) in self.cells.iter().enumerate() {
            if Some(i) == current {
                b.add_css_class("active");
            } else {
                b.remove_css_class("active");
            }
            if changed {
                a.queue_draw();
            }
        }
    }

    pub fn on_pick<F: Fn(usize) + 'static>(&self, f: F) {
        let f = Rc::new(f);
        for (i, (b, _)) in self.cells.iter().enumerate() {
            let f = f.clone();
            b.connect_clicked(move |_| f(i));
        }
    }
}

// ---- stroke size stepper

pub const STEPPER_VALUE: f64 = 44.0;

pub fn size_text(size: f64) -> String {
    if (size - size.round()).abs() < 0.05 {
        format!("{size:.0} px")
    } else {
        format!("{size:.1} px")
    }
}

#[derive(Clone)]
pub struct SizeStepper {
    pub root: gtk4::Box,
    less: gtk4::Button,
    more: gtk4::Button,
    value: gtk4::Label,
}

fn nudge(theme: &Theme, plus: bool, tip: &str, keys: &str) -> gtk4::Button {
    let btn = theme.m.btn;
    let button = gtk4::Button::new();
    button.add_css_class("tool");
    button.add_css_class("nudge");
    button.set_focusable(false);
    button.set_focus_on_click(false);
    button.set_cursor_from_name(Some("pointer"));
    let area = PaintArea::new();
    area.set_size_request((btn - 10.0) as i32, btn as i32);
    area.set_can_target(false);
    area.set_draw(move |w, s, width, height| {
        let c = w.color();
        let (cx, cy) = ((width / 2.0).floor(), (height / 2.0).floor());
        s.append_color(&c, &draw::rect(cx - 4.0, cy - 0.75, 9.0, 1.5));
        if plus {
            s.append_color(&c, &draw::rect(cx - 0.25, cy - 4.5, 1.5, 9.0));
        }
    });
    button.set_child(Some(&area));
    attach_tip(&button, tip, keys);
    button
}

impl SizeStepper {
    pub fn width(theme_btn: f64, gap: f64) -> f64 {
        2.0 * (theme_btn - 10.0) + STEPPER_VALUE + 2.0 * gap
    }

    pub fn new(theme: &Theme, less: &str, more: &str, value: &str) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, theme.m.gap as i32);
        let down = nudge(theme, false, less, "[");
        let up = nudge(theme, true, more, "]");
        let label = gtk4::Label::new(None);
        label.add_css_class("size-value");
        label.set_size_request(STEPPER_VALUE as i32, -1);
        label.set_xalign(0.5);
        let attrs = gtk4::pango::AttrList::new();
        attrs.insert(gtk4::pango::AttrFontFeatures::new("tnum 1"));
        label.set_attributes(Some(&attrs));
        attach_tip(&label, value, "Ctrl+Scroll");
        root.append(&down);
        root.append(&label);
        root.append(&up);
        Self {
            root,
            less: down,
            more: up,
            value: label,
        }
    }

    pub fn set(&self, size: f64, min: f64, max: f64) {
        let text = size_text(size);
        if self.value.text() != text {
            self.value.set_text(&text);
        }
        self.less.set_sensitive(size > min);
        self.more.set_sensitive(size < max);
    }

    pub fn on_step<F: Fn(i32) + 'static>(&self, f: F) {
        let f = Rc::new(f);
        let g = f.clone();
        self.less.connect_clicked(move |_| g(-1));
        self.more.connect_clicked(move |_| f(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_whole_pixels_when_they_are() {
        assert_eq!(size_text(13.0), "13 px");
        assert_eq!(size_text(3.5), "3.5 px");
        assert_eq!(size_text(64.0), "64 px");
    }
}
