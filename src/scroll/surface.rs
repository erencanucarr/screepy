use std::cell::RefCell;
use std::rc::Rc;

use gtk4::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use image::RgbaImage;

use crate::app::App;
use crate::theme::Theme;
use crate::ui;

pub const PAD: i32 = 30;

type Boxes = Vec<(i32, i32, i32, i32)>;

pub fn layer_window(app: &Rc<App>, monitor: &gdk::Monitor, keyboard: KeyboardMode) -> gtk4::Window {
    let window = gtk4::Window::new();
    window.set_application(Some(&app.gtk));
    window.add_css_class("screepy");
    window.set_decorated(false);
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some(app.compositor.layer_namespace("screepy")));
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(keyboard);
    window.set_monitor(Some(monitor));
    window
}

pub fn fullscreen(window: &gtk4::Window) {
    for e in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(e, true);
    }
}

pub fn click_through(window: &gtk4::Window) {
    let empty = |w: &gtk4::Window| {
        if let Some(s) = w.surface() {
            s.set_input_region(Some(&gtk4::cairo::Region::create()));
        }
    };
    window.connect_realize(empty);
    window.connect_map(empty);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub left: i32,
    pub top: i32,
    pub pads: [i32; 4],
}

pub fn frame_for(screen: (f64, f64), x: f64, y: f64, w: f64, h: f64) -> Frame {
    let (x, y, w, h) = (
        x.round() as i32,
        y.round() as i32,
        w.ceil() as i32,
        h.ceil() as i32,
    );
    let (sw, sh) = (screen.0 as i32, screen.1 as i32);
    let left = (x - PAD).max(0);
    let top = (y - PAD).max(0);
    Frame {
        left,
        top,
        pads: [
            x - left,
            y - top,
            (sw - x - w).clamp(0, PAD),
            (sh - y - h).clamp(0, PAD),
        ],
    }
}

pub fn put(window: &gtk4::Window, content: &impl IsA<gtk4::Widget>, f: Frame) {
    let c = content.as_ref();
    c.set_margin_start(f.pads[0]);
    c.set_margin_top(f.pads[1]);
    c.set_margin_end(f.pads[2]);
    c.set_margin_bottom(f.pads[3]);
    c.set_halign(gtk4::Align::Start);
    c.set_valign(gtk4::Align::Start);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Left, true);
    window.set_margin(Edge::Left, f.left);
    window.set_margin(Edge::Top, f.top);
}

pub fn input_only(window: &gtk4::Window, parts: Vec<gtk4::Widget>) {
    let last: Rc<RefCell<Boxes>> = Rc::default();
    window.connect_realize(move |win| {
        let Some(clock) = win.frame_clock() else {
            return;
        };
        let weak = win.downgrade();
        let parts = parts.clone();
        let last = last.clone();
        clock.connect_after_paint(move |_| {
            let Some(win) = weak.upgrade() else {
                return;
            };
            let rects: Boxes = parts
                .iter()
                .filter(|p| p.is_visible())
                .filter_map(|p| p.compute_bounds(&win))
                .map(|b| {
                    (
                        b.x().floor() as i32,
                        b.y().floor() as i32,
                        b.width().ceil() as i32,
                        b.height().ceil() as i32,
                    )
                })
                .collect();
            if *last.borrow() == rects {
                return;
            }
            if let Some(s) = win.surface() {
                let list: Vec<gtk4::cairo::RectangleInt> = rects
                    .iter()
                    .map(|r| gtk4::cairo::RectangleInt::new(r.0, r.1, r.2, r.3))
                    .collect();
                s.set_input_region(Some(&gtk4::cairo::Region::create_rectangles(&list)));
            }
            last.replace(rects);
        });
    });
}

pub fn texture(img: RgbaImage) -> gdk::Texture {
    let (w, h) = (img.width(), img.height());
    let bytes = glib::Bytes::from_owned(img.into_raw());
    gdk::MemoryTexture::new(
        w as i32,
        h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        w as usize * 4,
    )
    .upcast()
}

pub fn others(name: &str) -> Vec<gdk::Monitor> {
    ui::monitors()
        .into_iter()
        .filter(|m| m.connector().as_deref() != Some(name))
        .collect()
}

pub fn measure(w: &impl IsA<gtk4::Widget>) -> (f64, f64) {
    let (_, nw, _, _) = w.measure(gtk4::Orientation::Horizontal, -1);
    let (_, nh, _, _) = w.measure(gtk4::Orientation::Vertical, -1);
    (f64::from(nw), f64::from(nh))
}

thread_local! {
    static CSS: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
}

pub fn install_css(theme: &Theme) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let css = format!(
        ".screepy .pill.hot {{ background-color: {}; }}\n\
         .screepy button.tool.mic-live, .screepy button.tool.mic-live:hover {{ color: {}; }}\n\
         .screepy button.tool.mic-off {{ color: {}; }}\n\
         .screepy button.tool.locked {{ opacity: {}; }}\n\
         .screepy button.tool.locked:hover, .screepy button.tool.locked:active {{ background-color: transparent; transform: none; }}\n\
         .screepy .clock {{ font-family: \"{}\"; font-size: {}px; font-weight: 600; color: {}; padding: 0 6px; }}\n",
        theme.c("hot").css(),
        theme.c("hot").css(),
        theme.c("dim").css(),
        theme.m.disabled,
        theme.mono,
        theme.m.size,
        theme.c("text").css(),
    );
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(&css);
    CSS.with(|slot| {
        if let Some(old) = slot.replace(Some(provider.clone())) {
            gtk4::style_context_remove_provider_for_display(&display, &old);
        }
    });
    gtk4::style_context_add_provider_for_display(&display, &provider, crate::theme::PRIORITY + 2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pads_shadow_inside_the_screen() {
        let s = (1920.0, 1080.0);
        assert_eq!(
            frame_for(s, 912.0, 200.0, 40.0, 170.0),
            Frame {
                left: 882,
                top: 170,
                pads: [30, 30, 30, 30]
            }
        );
        assert_eq!(
            frame_for(s, 8.0, 8.0, 40.0, 170.0),
            Frame {
                left: 0,
                top: 0,
                pads: [8, 8, 30, 30]
            }
        );
        assert_eq!(
            frame_for(s, 1870.0, 902.0, 40.0, 170.0).pads,
            [30, 30, 10, 8]
        );
    }
}
