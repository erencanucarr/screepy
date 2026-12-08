use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;

use super::mark::{SIZE_MAX, SIZE_MIN, Tool, light, preset};
use crate::geom::Rect;
use crate::i18n::Strings;
use crate::theme::{Color, Metrics, Theme};
use crate::ui::widgets::{SizeDots, SizeStepper, Swatch, Tone, ToolButton, ToolGroup, Toolbar};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Full,
    Compact,
    Stacked,
}

pub fn layout_for(room: f64, m: &Metrics, inks: usize) -> Layout {
    let tools = Tool::ALL.len() as f64;
    let inks = inks as f64;
    let sep = m.group_gap * 2.0 + 1.0;
    let tools_w = tools * m.btn + (tools - 1.0) * m.gap;
    let inks_w = (inks + 1.0) * (m.swatch + 10.0) + inks * m.gap;
    let sizes_w = 3.0 * (m.btn - 4.0) + 3.0 * m.gap + SizeStepper::width(m.btn, m.gap);
    let rest_w = 8.0 * m.btn + 5.0 * m.gap + 2.0 * sep;
    let full = tools_w + inks_w + sizes_w + rest_w + 3.0 * sep + m.bar_pad * 2.0;
    let tight = tools_w + m.swatch + 10.0 + rest_w + 2.0 * sep + m.bar_pad * 2.0;
    if full <= room {
        Layout::Full
    } else if tight <= room {
        Layout::Compact
    } else {
        Layout::Stacked
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub under: bool,
}

pub fn place(area: &Rect, bw: f64, bh: f64, vw: f64, vh: f64) -> Placement {
    let below = area.bottom() + 10.0;
    let above = area.y - bh - 10.0;
    let under = below + bh <= vh - 8.0;
    let x = (area.right() - bw).min(vw - bw - 8.0).max(8.0);
    let y = if under {
        below
    } else if above >= 8.0 {
        above
    } else {
        (area.bottom() - bh - 10.0).min(vh - bh - 8.0).max(8.0)
    };
    Placement { x, y, under }
}

#[derive(Clone, Copy, Debug)]
pub enum Cmd {
    Tool(Tool),
    Ink(usize),
    Pick,
    Size(usize),
    Grow(i32),
    Pop(usize),
    Undo,
    Redo,
    Ocr,
    Pin,
    Save,
    Copy,
    Cancel,
    Done,
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub tool: Tool,
    pub ink: usize,
    pub colour: Color,
    pub custom: Color,
    pub picking: bool,
    pub size: f64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub ocr: bool,
    pub popped: bool,
}

struct Tail {
    ink_group: ToolGroup,
    ink: Swatch,
    history: ToolGroup,
    undo: ToolButton,
    redo: ToolButton,
    actions: ToolGroup,
    ocr: ToolButton,
    finish: ToolGroup,
}

struct Inks {
    group: ToolGroup,
    swatches: Vec<(Color, Swatch)>,
    custom: Swatch,
}

struct Sizes {
    group: ToolGroup,
    dots: SizeDots,
    stepper: SizeStepper,
}

pub struct EditBar {
    pub root: gtk4::Box,
    pub pop: gtk4::Box,
    row2: gtk4::Box,
    tools: Vec<(Tool, ToolButton)>,
    inks: [Inks; 2],
    sizes: [Sizes; 2],
    tails: [Tail; 2],
    strokes: Vec<f64>,
    inks_dark: Color,
    inks_light: Color,
    layout: Cell<Layout>,
}

type On = Rc<dyn Fn(Cmd)>;

fn button(group: &ToolGroup, icon: &str, tip: &str, keys: &str, on: &On, cmd: Cmd) -> ToolButton {
    let b = ToolButton::new(icon, tip, keys);
    let on = on.clone();
    b.on_click(move || on(cmd));
    group.add(&b.button);
    b
}

fn inks(bar: &Toolbar, theme: &Theme, t: &Strings, on: &On) -> Inks {
    let group = bar.group();
    let swatches = theme
        .inks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let name = t.colours.get(i).copied().unwrap_or_default();
            let s = Swatch::new(theme, *c, name, &(i + 1).to_string());
            let on = on.clone();
            s.on_click(move || on(Cmd::Ink(i)));
            group.add(&s.button);
            (*c, s)
        })
        .collect();
    let custom = Swatch::new(theme, theme.c("bright"), t.pick_colour, "I");
    let o = on.clone();
    custom.on_click(move || o(Cmd::Pick));
    group.add(&custom.button);
    Inks {
        group,
        swatches,
        custom,
    }
}

fn sizes(bar: &Toolbar, theme: &Theme, t: &Strings, on: &On) -> Sizes {
    let group = bar.group();
    let dots = SizeDots::new(theme, &theme.strokes, t.tip("size"));
    let o = on.clone();
    dots.on_pick(move |i| o(Cmd::Size(i)));
    group.add(&dots.root);
    let stepper = SizeStepper::new(theme, t.tip("thinner"), t.tip("thicker"), t.tip("size"));
    let o = on.clone();
    stepper.on_step(move |d| o(Cmd::Grow(d)));
    group.add(&stepper.root);
    let scroll = gtk4::EventControllerScroll::new(
        gtk4::EventControllerScrollFlags::VERTICAL | gtk4::EventControllerScrollFlags::DISCRETE,
    );
    let o = on.clone();
    scroll.connect_scroll(move |_, _, dy| {
        if dy != 0.0 {
            o(Cmd::Grow(if dy < 0.0 { 1 } else { -1 }));
        }
        gtk4::glib::Propagation::Stop
    });
    group.cells.add_controller(scroll);
    Sizes {
        group,
        dots,
        stepper,
    }
}

fn tail(bar: &Toolbar, lane: usize, theme: &Theme, t: &Strings, on: &On) -> Tail {
    let ink_group = bar.group();
    let ink = Swatch::new(
        theme,
        theme.c("bright"),
        &format!("{} · {}", t.tip("colour"), t.tip("size")),
        "",
    );
    let o = on.clone();
    ink.on_click(move || o(Cmd::Pop(lane)));
    ink_group.add(&ink.button);

    let history = bar.group();
    let undo = button(&history, "undo", t.tip("undo"), "Ctrl+Z", on, Cmd::Undo);
    let redo = button(&history, "redo", t.tip("redo"), "Ctrl+Y", on, Cmd::Redo);

    let actions = bar.group();
    let ocr = button(&actions, "ocr", t.tip("ocr"), "O", on, Cmd::Ocr);
    button(&actions, "pin", t.tip("pin"), "Ctrl+P", on, Cmd::Pin);
    button(&actions, "save", t.save_copy, "Ctrl+S", on, Cmd::Save);
    button(&actions, "copy", t.copy_only, "Ctrl+C", on, Cmd::Copy);

    let finish = bar.group();
    let close = button(&finish, "close", t.tip("close"), "Esc", on, Cmd::Cancel);
    close.set_tone(Tone::Danger);
    let check = button(&finish, "check", t.tip("check"), "Enter", on, Cmd::Done);
    check.set_tone(Tone::Accent);

    Tail {
        ink_group,
        ink,
        history,
        undo,
        redo,
        actions,
        ocr,
        finish,
    }
}

impl EditBar {
    pub fn new(theme: &Theme, t: &'static Strings, on: On) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        root.set_halign(gtk4::Align::Start);
        root.set_valign(gtk4::Align::Start);

        let row1 = Toolbar::new(false);
        row1.root.set_halign(gtk4::Align::End);
        let g = row1.group();
        let tools = Tool::ALL
            .into_iter()
            .map(|tool| {
                let key = tool.key().to_ascii_uppercase().to_string();
                let b = button(
                    &g,
                    tool.name(),
                    t.tip(tool.name()),
                    &key,
                    &on,
                    Cmd::Tool(tool),
                );
                (tool, b)
            })
            .collect();
        let inks1 = inks(&row1, theme, t, &on);
        let sizes1 = sizes(&row1, theme, t, &on);
        let tail1 = tail(&row1, 0, theme, t, &on);
        root.append(&row1.root);

        let row2 = Toolbar::new(false);
        row2.root.set_halign(gtk4::Align::End);
        let tail2 = tail(&row2, 1, theme, t, &on);
        root.append(&row2.root);

        let pop = Toolbar::new(false);
        pop.root.set_halign(gtk4::Align::Start);
        pop.root.set_valign(gtk4::Align::Start);
        pop.root.set_visible(false);
        let inks2 = inks(&pop, theme, t, &on);
        let sizes2 = sizes(&pop, theme, t, &on);

        let bar = Self {
            root,
            pop: pop.root,
            row2: row2.root,
            tools,
            inks: [inks1, inks2],
            sizes: [sizes1, sizes2],
            tails: [tail1, tail2],
            strokes: theme.strokes.clone(),
            inks_dark: theme.inks.get(6).copied().unwrap_or(theme.c("bright")),
            inks_light: theme.inks.get(5).copied().unwrap_or(theme.c("bright")),
            layout: Cell::new(Layout::Full),
        };
        bar.set_layout(Layout::Full);
        bar
    }

    pub fn layout(&self) -> Layout {
        self.layout.get()
    }

    pub fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        let full = l == Layout::Full;
        let stacked = l == Layout::Stacked;
        self.inks[0].group.set_visible(full);
        self.sizes[0].group.set_visible(full);
        let t = &self.tails[0];
        t.ink_group.set_visible(l == Layout::Compact);
        t.history.set_visible(!stacked);
        t.actions.set_visible(!stacked);
        t.finish.set_visible(!stacked);
        self.row2.set_visible(stacked);
    }

    pub fn ink_button(&self, lane: usize) -> &gtk4::Button {
        &self.tails[lane.min(1)].ink.button
    }

    pub fn sync(&self, v: &View) {
        for (tool, b) in &self.tools {
            b.set_active(*tool == v.tool && !v.picking);
        }
        let tint = if light(v.custom) {
            self.inks_dark
        } else {
            self.inks_light
        };
        for set in &self.inks {
            for (i, (c, s)) in set.swatches.iter().enumerate() {
                s.set(*c, v.ink == i && !v.picking);
            }
            set.custom
                .set(v.custom, v.ink == set.swatches.len() || v.picking);
            set.custom.set_icon("picker", tint);
        }
        let quick = preset(&self.strokes, v.size);
        for s in &self.sizes {
            s.dots.set(quick, v.colour);
            s.stepper.set(v.size, SIZE_MIN, SIZE_MAX);
        }
        for t in &self.tails {
            t.ink.set(v.colour, v.popped);
            t.undo.button.set_sensitive(v.can_undo);
            t.redo.button.set_sensitive(v.can_redo);
            t.ocr.button.set_sensitive(v.ocr);
        }
        self.pop
            .set_visible(v.popped && self.layout.get() != Layout::Full);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_collapses_with_room() {
        let m = Metrics::default();
        assert_eq!(layout_for(2000.0, &m, 7), Layout::Full);
        assert_eq!(layout_for(690.0, &m, 7), Layout::Compact);
        assert_eq!(layout_for(400.0, &m, 7), Layout::Stacked);
    }

    #[test]
    fn bar_goes_below_then_above_then_inside() {
        let a = Rect::new(100.0, 100.0, 400.0, 200.0);
        let p = place(&a, 300.0, 40.0, 1920.0, 1080.0);
        assert_eq!(
            p,
            Placement {
                x: 200.0,
                y: 310.0,
                under: true
            }
        );
        let low = Rect::new(100.0, 600.0, 400.0, 470.0);
        let p = place(&low, 300.0, 40.0, 1920.0, 1080.0);
        assert!(!p.under);
        assert_eq!(p.y, 550.0);
        let full = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let p = place(&full, 300.0, 40.0, 1920.0, 1080.0);
        assert_eq!(p.y, 1030.0);
        assert_eq!(p.x, 1612.0);
        let left = Rect::new(0.0, 0.0, 50.0, 50.0);
        assert_eq!(place(&left, 300.0, 40.0, 1920.0, 1080.0).x, 8.0);
    }
}
