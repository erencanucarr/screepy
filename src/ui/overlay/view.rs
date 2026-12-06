use gtk4::{pango, prelude::*};

use super::{Chrome, Overlay, Phase};
use crate::geom::Rect;
use crate::theme::{Color, Theme};
use crate::ui::draw;
use crate::ui::paint::PaintArea;

const ZOOM: f64 = 12.0;
const CELLS: f64 = 13.0;

pub fn paint(o: &Overlay, w: &PaintArea, s: &gtk4::Snapshot, width: f64, height: f64) {
    let app = o.app();
    let t = app.theme.borrow();
    for i in 0..o.0.surfaces.len() {
        let r = o.surface_rect(i);
        s.append_texture(&o.0.surfaces[i].texture, &draw::rect(r.x, r.y, r.w, r.h));
    }
    let layer = o.layer();
    if let Some(l) = &layer {
        l.snapshot(o, s);
    }
    let sel = o.selection();
    let phase = o.phase();
    let chrome = layer.as_ref().map_or_else(
        || Chrome {
            handles: phase == Phase::Adjust,
            guides: phase == Phase::Aim,
            loupe: phase == Phase::Aim,
            size_pill: true,
        },
        |l| l.chrome(),
    );
    let idle = sel.w <= 0.0 || sel.h <= 0.0;
    draw::scrim(
        s,
        width,
        height,
        &sel,
        t.c(if idle { "scrimIdle" } else { "scrim" }),
    );

    let m = o.mouse();
    let inside = m.x >= 0.0 && m.y >= 0.0 && m.x <= width && m.y <= height;
    if chrome.guides && inside {
        draw::fill(s, &Rect::new(0.0, m.y.round(), width, 1.0), t.c("guide"));
        draw::fill(s, &Rect::new(m.x.round(), 0.0, 1.0, height), t.c("guide"));
    }
    if !idle {
        draw::selection_frame(s, &sel, chrome.handles, &t);
        if chrome.size_pill
            && let Some(c) = o.crop_of(&sel)
        {
            let label = format!("{} × {}", c.w, c.h);
            let (_, ph) = draw::pill_size(w, &label, &t);
            let (x, y) = if sel.y < ph + 12.0 {
                (sel.x + 8.0, sel.y + 8.0)
            } else {
                (sel.x, sel.y - ph - 8.0)
            };
            draw::pill(s, w, &label, x, y, &t, 1.0);
        }
    }
    if chrome.loupe && inside && o.hovering() {
        loupe(o, w, s, width, height, &t);
    }
}

pub fn loupe_hex(o: &Overlay) -> String {
    let (px, py) = loupe_pixel(o);
    let [r, g, b, _] = o.probe(o.mouse()).0.pixel(px, py);
    Color {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: 1.0,
    }
    .hex()
}

fn loupe_pixel(o: &Overlay) -> (u32, u32) {
    let m = o.mouse();
    let (frame, _, k, at) = o.probe(m);
    let fw = f64::from(frame.width().saturating_sub(1));
    let fh = f64::from(frame.height().saturating_sub(1));
    (
        ((m.x - at.x) * k).floor().clamp(0.0, fw) as u32,
        ((m.y - at.y) * k).floor().clamp(0.0, fh) as u32,
    )
}

fn loupe(o: &Overlay, w: &PaintArea, s: &gtk4::Snapshot, width: f64, height: f64, t: &Theme) {
    let (px, py) = loupe_pixel(o);
    let hex = loupe_hex(o);
    let m = o.mouse();
    let (frame, texture, _, bounds) = o.probe(m);
    let size = CELLS * ZOOM + 2.0;

    let coords = draw::layout(
        w,
        &format!("{px}, {py}"),
        &t.family,
        t.m.size_sm,
        pango::Weight::Normal,
    );
    let code = draw::layout(w, &hex, &t.mono, t.m.size_sm, pango::Weight::Normal);
    let (cw, ch) = draw::pixel_size(&coords);
    let (hw, _) = draw::pixel_size(&code);
    let readout_h = ch + 10.0;
    let total_h = size + readout_h + 6.0;

    let x = if m.x + 24.0 + size > bounds.right().min(width) {
        m.x - 24.0 - size
    } else {
        m.x + 24.0
    };
    let y = if m.y + 24.0 + total_h > bounds.bottom().min(height) {
        m.y - 24.0 - total_h
    } else {
        m.y + 24.0
    };
    let lens = Rect::new(x, y, size, size);
    let r = t.m.radius_lg;

    draw::shadow(s, &lens, r, t, 1.0);
    draw::fill_rounded(s, &lens, r, t.c("ground"));
    s.push_rounded_clip(&draw::rounded(lens.x, lens.y, lens.w, lens.h, r));
    let half = (CELLS / 2.0).floor();
    let img = Rect::new(
        x + 1.0 + (half - f64::from(px)) * ZOOM,
        y + 1.0 + (half - f64::from(py)) * ZOOM,
        f64::from(frame.width()) * ZOOM,
        f64::from(frame.height()) * ZOOM,
    );
    draw::texture_nearest(s, texture, &img);
    let cell = Rect::new(
        x + 1.0 + half * ZOOM - 1.0,
        y + 1.0 + half * ZOOM - 1.0,
        ZOOM + 2.0,
        ZOOM + 2.0,
    );
    draw::border(s, &cell, 0.0, 1.0, t.c("frame"));
    s.pop();
    draw::border(s, &lens, r, 1.0, t.c("barEdge"));

    let panel = Rect::new(x, y + size + 6.0, size, readout_h);
    draw::panel(s, &panel, t.m.radius, t.c("bar"), t.c("barEdge"), t, 0.6);
    let row_w = cw + 8.0 + 10.0 + 8.0 + hw;
    let mut cx = x + (size - row_w) / 2.0;
    let ty = panel.y + 5.0;
    draw::text(s, &coords, cx, ty, t.c("bright"));
    cx += cw + 8.0;
    let sw = Rect::new(cx, panel.y + (readout_h - 10.0) / 2.0, 10.0, 10.0);
    let [pr, pg, pb, _] = frame.pixel(px, py);
    let pix = Color {
        r: f32::from(pr) / 255.0,
        g: f32::from(pg) / 255.0,
        b: f32::from(pb) / 255.0,
        a: 1.0,
    };
    draw::fill_rounded(s, &sw, 2.0, pix);
    draw::border(s, &sw, 2.0, 1.0, t.c("swatchEdge"));
    cx += 18.0;
    draw::text(s, &code, cx, ty, t.c("dim"));
}
