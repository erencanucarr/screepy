use crate::geom::{Point, Rect};
use crate::theme::Color;

// ---- tools

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Pen,
    Highlighter,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Step,
    Text,
    Blur,
    Redact,
}

impl Tool {
    pub const ALL: [Tool; 11] = [
        Tool::Select,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Line,
        Tool::Arrow,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Step,
        Tool::Text,
        Tool::Blur,
        Tool::Redact,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "select",
            Tool::Pen => "pen",
            Tool::Highlighter => "highlighter",
            Tool::Line => "line",
            Tool::Arrow => "arrow",
            Tool::Rect => "rect",
            Tool::Ellipse => "ellipse",
            Tool::Step => "step",
            Tool::Text => "text",
            Tool::Blur => "blur",
            Tool::Redact => "redact",
        }
    }

    pub fn key(self) -> char {
        match self {
            Tool::Select => 'v',
            Tool::Pen => 'p',
            Tool::Highlighter => 'h',
            Tool::Line => 'l',
            Tool::Arrow => 'a',
            Tool::Rect => 'r',
            Tool::Ellipse => 'e',
            Tool::Step => 'n',
            Tool::Text => 't',
            Tool::Blur => 'b',
            Tool::Redact => 'x',
        }
    }

    pub fn from_key(c: char) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.key() == c)
    }

    pub fn area(self) -> bool {
        matches!(self, Tool::Blur | Tool::Redact)
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn sized(self) -> bool {
        !matches!(self, Tool::Select | Tool::Redact)
    }

    pub fn extent(self, size: f64) -> f64 {
        let s = clamp_size(size);
        match self {
            Tool::Select | Tool::Redact => 0.0,
            Tool::Highlighter => s * 4.0 + 4.0,
            Tool::Blur => scale(s, &PIXELS),
            Tool::Step => scale(s, &RADII),
            Tool::Text => scale(s, &FONTS),
            _ => s,
        }
    }

    pub fn size_of(self, extent: f64) -> f64 {
        let s = match self {
            Tool::Select | Tool::Redact => SIZE_MIN,
            Tool::Highlighter => (extent - 4.0) / 4.0,
            Tool::Blur => unscale(extent, &PIXELS),
            Tool::Step => unscale(extent, &RADII),
            Tool::Text => unscale(extent, &FONTS),
            _ => extent,
        };
        clamp_size((s * 100.0).round() / 100.0)
    }
}

pub const FONTS: [f64; 3] = [15.0, 21.0, 30.0];
pub const RADII: [f64; 3] = [10.0, 13.0, 17.0];
pub const PIXELS: [f64; 3] = [6.0, 10.0, 16.0];
pub const REDACT: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

// ---- sizes

pub const SIZE_MIN: f64 = 1.0;
pub const SIZE_MAX: f64 = 64.0;
const STOPS: [f64; 3] = [2.0, 4.0, 8.0];

pub fn clamp_size(s: f64) -> f64 {
    if s.is_finite() {
        s.clamp(SIZE_MIN, SIZE_MAX)
    } else {
        SIZE_MIN
    }
}

pub fn step_size(s: f64, d: i32) -> f64 {
    let s = clamp_size(s);
    if d == 0 {
        return s;
    }
    let from = if d > 0 { s.floor() } else { s.ceil() };
    clamp_size(from + f64::from(d))
}

pub fn preset(sizes: &[f64], s: f64) -> Option<usize> {
    sizes
        .iter()
        .position(|v| (clamp_size(*v) - s).abs() < 0.005)
}

fn slope(i: usize, table: &[f64; 3]) -> f64 {
    (table[i + 1] - table[i]) / (STOPS[i + 1] - STOPS[i])
}

fn scale(s: f64, table: &[f64; 3]) -> f64 {
    let i = usize::from(s > STOPS[1]);
    table[i] + (s - STOPS[i]) * slope(i, table)
}

fn unscale(v: f64, table: &[f64; 3]) -> f64 {
    let i = usize::from(v > table[1]);
    STOPS[i] + (v - table[i]) / slope(i, table)
}

// ---- marks

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Path(Vec<Point>),
    Span(Point, Point),
    Step {
        at: Point,
        r: f64,
        n: u32,
    },
    Text {
        at: Point,
        text: String,
        size: f64,
        w: f64,
        h: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub tool: Tool,
    pub color: Color,
    pub width: f64,
    pub shape: Shape,
}

pub fn pale(c: Color) -> bool {
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b > 0.6
}

pub fn light(c: Color) -> bool {
    let hi = c.r.max(c.g).max(c.b);
    let lo = c.r.min(c.g).min(c.b);
    (hi + lo) / 2.0 > 0.6
}

pub fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
}

impl Mark {
    pub fn bounds(&self) -> Rect {
        match &self.shape {
            Shape::Path(pts) => {
                let (mut x1, mut y1) = (f64::INFINITY, f64::INFINITY);
                let (mut x2, mut y2) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                for p in pts {
                    x1 = x1.min(p.x);
                    y1 = y1.min(p.y);
                    x2 = x2.max(p.x);
                    y2 = y2.max(p.y);
                }
                if pts.is_empty() {
                    return Rect::default();
                }
                let h = self.width / 2.0;
                Rect::new(x1 - h, y1 - h, x2 - x1 + self.width, y2 - y1 + self.width)
            }
            Shape::Step { at, r, .. } => Rect::new(at.x - r, at.y - r, r * 2.0, r * 2.0),
            Shape::Text { at, w, h, .. } => Rect::new(at.x, at.y, *w, *h),
            Shape::Span(a, b) => {
                let pad = if self.tool.area() {
                    0.0
                } else {
                    self.width / 2.0
                };
                let r = Rect::from_points(*a, *b);
                Rect::new(r.x - pad, r.y - pad, r.w + pad * 2.0, r.h + pad * 2.0)
            }
        }
    }

    pub fn hit(&self, p: Point) -> bool {
        const SLACK: f64 = 6.0;
        let reach = self.width / 2.0 + SLACK;
        match &self.shape {
            Shape::Path(pts) => pts.iter().enumerate().any(|(i, a)| {
                let b = pts.get(i + 1).unwrap_or(a);
                segment_distance(p, *a, *b) <= reach
            }),
            Shape::Span(a, b) if matches!(self.tool, Tool::Line | Tool::Arrow) => {
                segment_distance(p, *a, *b) <= reach
            }
            _ => {
                let b = self.bounds();
                p.x >= b.x - SLACK
                    && p.x <= b.right() + SLACK
                    && p.y >= b.y - SLACK
                    && p.y <= b.bottom() + SLACK
            }
        }
    }

    pub fn shifted(&self, dx: f64, dy: f64) -> Mark {
        let mv = |p: &Point| Point::new(p.x + dx, p.y + dy);
        let shape = match &self.shape {
            Shape::Path(pts) => Shape::Path(pts.iter().map(mv).collect()),
            Shape::Span(a, b) => Shape::Span(mv(a), mv(b)),
            Shape::Step { at, r, n } => Shape::Step {
                at: mv(at),
                r: *r,
                n: *n,
            },
            Shape::Text {
                at,
                text,
                size,
                w,
                h,
            } => Shape::Text {
                at: mv(at),
                text: text.clone(),
                size: *size,
                w: *w,
                h: *h,
            },
        };
        Mark {
            shape,
            ..self.clone()
        }
    }

    pub fn size(&self) -> Option<f64> {
        match &self.shape {
            Shape::Step { r, .. } => Some(Tool::Step.size_of(*r)),
            Shape::Text { size, .. } => Some(Tool::Text.size_of(*size)),
            _ if self.tool.sized() => Some(self.tool.size_of(self.width)),
            _ => None,
        }
    }

    pub fn resized(&self, size: f64) -> Mark {
        let mut m = self.clone();
        match &mut m.shape {
            Shape::Step { r, .. } => *r = Tool::Step.extent(size),
            Shape::Text {
                size: font, w, h, ..
            } => {
                let next = Tool::Text.extent(size);
                let k = if *font > 0.0 { next / *font } else { 1.0 };
                *font = next;
                *w *= k;
                *h *= k;
            }
            _ if self.tool.sized() => m.width = self.tool.extent(size),
            _ => {}
        }
        m
    }

    pub fn worth_keeping(&self) -> bool {
        match &self.shape {
            Shape::Path(pts) => pts.len() > 1,
            Shape::Span(a, b) => (b.x - a.x).hypot(b.y - a.y) > 4.0,
            _ => true,
        }
    }
}

pub fn mark_at(marks: &[Mark], p: Point) -> Option<usize> {
    marks
        .iter()
        .rposition(|m| m.tool == Tool::Redact && m.hit(p))
        .or_else(|| marks.iter().rposition(|m| m.hit(p)))
}

pub fn sample(tool: Tool, color: Color, size: f64, at: Point, n: u32) -> Option<Mark> {
    let e = tool.extent(size);
    let dot = Shape::Path(vec![at, Point::new(at.x + 0.1, at.y)]);
    let (tool, width, shape) = match tool {
        Tool::Select | Tool::Redact => return None,
        Tool::Step => (tool, 0.0, Shape::Step { at, r: e, n }),
        Tool::Text => (
            tool,
            0.0,
            Shape::Text {
                at: Point::new(at.x, at.y - e * 0.7),
                text: "Aa".to_owned(),
                size: e,
                w: 0.0,
                h: 0.0,
            },
        ),
        Tool::Blur => (
            tool,
            e,
            Shape::Span(
                Point::new(at.x - e * 2.0, at.y - e * 2.0),
                Point::new(at.x + e * 2.0, at.y + e * 2.0),
            ),
        ),
        Tool::Highlighter => (tool, e, dot),
        _ => (Tool::Pen, e, dot),
    };
    Some(Mark {
        tool,
        color,
        width,
        shape,
    })
}

pub fn next_step(marks: &[Mark]) -> u32 {
    marks
        .iter()
        .filter_map(|m| match m.shape {
            Shape::Step { n, .. } => Some(n),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        + 1
}

pub fn snap(a: Point, b: Point, square: bool) -> Point {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if square {
        let d = dx.abs().max(dy.abs());
        let sx = if dx == 0.0 { 1.0 } else { dx.signum() };
        let sy = if dy == 0.0 { 1.0 } else { dy.signum() };
        return Point::new(a.x + sx * d, a.y + sy * d);
    }
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    let len = dx.hypot(dy);
    Point::new(a.x + angle.cos() * len, a.y + angle.sin() * len)
}

// ---- selection edges

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub l: bool,
    pub r: bool,
    pub t: bool,
    pub b: bool,
}

impl Edges {
    pub fn cursor(self) -> &'static str {
        if (self.l && self.t) || (self.r && self.b) {
            "nwse-resize"
        } else if (self.r && self.t) || (self.l && self.b) {
            "nesw-resize"
        } else if self.l || self.r {
            "ew-resize"
        } else {
            "ns-resize"
        }
    }
}

pub fn edge_at(a: &Rect, p: Point) -> Option<Edges> {
    const S: f64 = 7.0;
    if p.x < a.x - S || p.x > a.right() + S || p.y < a.y - S || p.y > a.bottom() + S {
        return None;
    }
    let l = (p.x - a.x).abs() <= S;
    let r = !l && (p.x - a.right()).abs() <= S;
    let t = (p.y - a.y).abs() <= S;
    let b = !t && (p.y - a.bottom()).abs() <= S;
    (l || r || t || b).then_some(Edges { l, r, t, b })
}

pub fn inside(a: &Rect, p: Point) -> bool {
    p.x >= a.x && p.x <= a.right() && p.y >= a.y && p.y <= a.bottom()
}

pub fn resize(from: &Rect, e: Edges, dx: f64, dy: f64, w: f64, h: f64) -> Rect {
    let (mut x1, mut y1, mut x2, mut y2) = (from.x, from.y, from.right(), from.bottom());
    if e.l {
        x1 = (x1 + dx).clamp(0.0, w);
    }
    if e.r {
        x2 = (x2 + dx).clamp(0.0, w);
    }
    if e.t {
        y1 = (y1 + dy).clamp(0.0, h);
    }
    if e.b {
        y2 = (y2 + dy).clamp(0.0, h);
    }
    Rect::new(
        x1.min(x2),
        y1.min(y2),
        (x2 - x1).abs().max(4.0),
        (y2 - y1).abs().max(4.0),
    )
}

pub fn moved(from: &Rect, dx: f64, dy: f64, w: f64, h: f64) -> Rect {
    Rect::new(
        (from.x + dx).min(w - from.w).max(0.0),
        (from.y + dy).min(h - from.h).max(0.0),
        from.w,
        from.h,
    )
}

// ---- history

#[derive(Clone, Debug, Default)]
pub struct History {
    pub marks: Vec<Mark>,
    past: Vec<Vec<Mark>>,
    future: Vec<Vec<Mark>>,
    sizing: Option<usize>,
}

impl History {
    pub fn commit(&mut self, next: Vec<Mark>) {
        let prev = std::mem::replace(&mut self.marks, next);
        self.past.push(prev);
        self.future.clear();
        self.sizing = None;
    }

    pub fn settle(&mut self) {
        self.sizing = None;
    }

    pub fn resize(&mut self, i: usize, size: f64) -> bool {
        let Some(m) = self.marks.get(i) else {
            return false;
        };
        let next = m.resized(size);
        if next == *m {
            return false;
        }
        if self.sizing == Some(i) {
            self.marks[i] = next;
        } else {
            self.replace(i, next);
            self.sizing = Some(i);
        }
        true
    }

    pub fn refit(&mut self, i: usize, w: f64, h: f64) {
        if let Some(Shape::Text { w: mw, h: mh, .. }) = self.marks.get_mut(i).map(|m| &mut m.shape)
        {
            *mw = w;
            *mh = h;
        }
    }

    pub fn push(&mut self, m: Mark) {
        let mut next = self.marks.clone();
        next.push(m);
        self.commit(next);
    }

    pub fn replace(&mut self, i: usize, m: Mark) {
        if i < self.marks.len() {
            let mut next = self.marks.clone();
            next[i] = m;
            self.commit(next);
        }
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.marks.len() {
            let mut next = self.marks.clone();
            next.remove(i);
            self.commit(next);
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.past.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.marks, prev);
        self.future.push(cur);
        self.sizing = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.future.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.marks, next);
        self.past.push(cur);
        self.sizing = None;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color {
        r: 1.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };

    fn span(tool: Tool, a: (f64, f64), b: (f64, f64), width: f64) -> Mark {
        Mark {
            tool,
            color: RED,
            width,
            shape: Shape::Span(Point::new(a.0, a.1), Point::new(b.0, b.1)),
        }
    }

    fn step(x: f64, y: f64, n: u32) -> Mark {
        Mark {
            tool: Tool::Step,
            color: RED,
            width: 0.0,
            shape: Shape::Step {
                at: Point::new(x, y),
                r: 10.0,
                n,
            },
        }
    }

    #[test]
    fn tool_keys_round_trip() {
        for t in Tool::ALL {
            assert_eq!(Tool::from_key(t.key()), Some(t));
        }
        assert_eq!(Tool::from_key('z'), None);
    }

    #[test]
    fn bounds_pad_strokes_but_not_blur() {
        let r = span(Tool::Rect, (10.0, 10.0), (30.0, 40.0), 4.0);
        assert_eq!(r.bounds(), Rect::new(8.0, 8.0, 24.0, 34.0));
        let b = span(Tool::Blur, (30.0, 40.0), (10.0, 10.0), 6.0);
        assert_eq!(b.bounds(), Rect::new(10.0, 10.0, 20.0, 30.0));
        let x = span(Tool::Redact, (30.0, 40.0), (10.0, 10.0), 0.0);
        assert_eq!(x.bounds(), Rect::new(10.0, 10.0, 20.0, 30.0));
        let p = Mark {
            tool: Tool::Pen,
            color: RED,
            width: 2.0,
            shape: Shape::Path(vec![Point::new(0.0, 0.0), Point::new(10.0, 5.0)]),
        };
        assert_eq!(p.bounds(), Rect::new(-1.0, -1.0, 12.0, 7.0));
    }

    #[test]
    fn lines_hit_near_segment_only() {
        let l = span(Tool::Line, (0.0, 0.0), (100.0, 0.0), 4.0);
        assert!(l.hit(Point::new(50.0, 7.0)));
        assert!(!l.hit(Point::new(50.0, 9.0)));
        let r = span(Tool::Rect, (0.0, 0.0), (100.0, 100.0), 4.0);
        assert!(r.hit(Point::new(50.0, 50.0)));
        assert!(!r.hit(Point::new(120.0, 50.0)));
    }

    #[test]
    fn topmost_mark_wins() {
        let marks = vec![step(10.0, 10.0, 1), step(12.0, 12.0, 2)];
        assert_eq!(mark_at(&marks, Point::new(11.0, 11.0)), Some(1));
        assert_eq!(mark_at(&marks, Point::new(200.0, 200.0)), None);
        assert_eq!(next_step(&marks), 3);
        assert_eq!(next_step(&[]), 1);
    }

    #[test]
    fn redactions_are_picked_before_marks_drawn_later() {
        let marks = vec![
            span(Tool::Redact, (0.0, 0.0), (50.0, 50.0), 0.0),
            span(Tool::Rect, (10.0, 10.0), (40.0, 40.0), 2.0),
        ];
        assert_eq!(mark_at(&marks, Point::new(20.0, 20.0)), Some(0));
        assert_eq!(mark_at(&marks[1..], Point::new(20.0, 20.0)), Some(0));
        assert_eq!(Tool::from_key('x'), Some(Tool::Redact));
    }

    #[test]
    fn shift_moves_every_point() {
        let m = span(Tool::Arrow, (1.0, 2.0), (3.0, 4.0), 2.0).shifted(10.0, 20.0);
        assert_eq!(
            m.shape,
            Shape::Span(Point::new(11.0, 22.0), Point::new(13.0, 24.0))
        );
    }

    #[test]
    fn snapping_to_angles_and_squares() {
        let a = Point::new(0.0, 0.0);
        let p = snap(a, Point::new(100.0, 10.0), false);
        assert!((p.x - 100.5).abs() < 0.1 && p.y.abs() < 1e-9);
        let d = snap(a, Point::new(100.0, 90.0), false);
        assert!((d.x - d.y).abs() < 1e-9);
        assert_eq!(
            snap(a, Point::new(-30.0, 10.0), true),
            Point::new(-30.0, 30.0)
        );
        assert_eq!(snap(a, Point::new(0.0, 0.0), true), Point::new(0.0, 0.0));
    }

    #[test]
    fn edges_and_resizing() {
        let a = Rect::new(100.0, 100.0, 200.0, 100.0);
        assert_eq!(
            edge_at(&a, Point::new(102.0, 98.0)),
            Some(Edges {
                l: true,
                r: false,
                t: true,
                b: false
            })
        );
        assert_eq!(edge_at(&a, Point::new(200.0, 150.0)), None);
        assert_eq!(edge_at(&a, Point::new(50.0, 150.0)), None);
        let e = edge_at(&a, Point::new(300.0, 150.0)).unwrap_or_default();
        assert_eq!(e.cursor(), "ew-resize");
        let r = resize(&a, e, -250.0, 0.0, 1000.0, 1000.0);
        assert_eq!(r, Rect::new(50.0, 100.0, 50.0, 100.0));
        let r = resize(&a, e, 5000.0, 0.0, 1000.0, 1000.0);
        assert_eq!(r.right(), 1000.0);
        assert_eq!(
            moved(&a, 5000.0, -500.0, 1000.0, 1000.0),
            Rect::new(800.0, 0.0, 200.0, 100.0)
        );
    }

    #[test]
    fn history_undo_redo() {
        let mut h = History::default();
        h.push(step(0.0, 0.0, 1));
        h.push(step(5.0, 5.0, 2));
        assert_eq!(h.marks.len(), 2);
        assert!(h.undo());
        assert_eq!(h.marks.len(), 1);
        assert!(h.can_redo());
        assert!(h.redo());
        assert_eq!(h.marks.len(), 2);
        h.remove(0);
        assert_eq!(h.marks.len(), 1);
        assert!(!h.can_redo());
        assert!(h.undo() && h.undo() && h.undo());
        assert!(!h.undo());
        assert!(h.marks.is_empty());
    }

    #[test]
    fn sizes_clamp_and_step() {
        assert_eq!(clamp_size(0.0), SIZE_MIN);
        assert_eq!(clamp_size(500.0), SIZE_MAX);
        assert_eq!(clamp_size(f64::NAN), SIZE_MIN);
        assert_eq!(clamp_size(13.0), 13.0);
        assert_eq!(step_size(12.0, 1), 13.0);
        assert_eq!(step_size(13.0, -1), 12.0);
        assert_eq!(step_size(3.5, 1), 4.0);
        assert_eq!(step_size(3.5, -1), 3.0);
        assert_eq!(step_size(3.5, 0), 3.5);
        assert_eq!(step_size(1.0, -1), 1.0);
        assert_eq!(step_size(64.0, 1), 64.0);
        assert_eq!(step_size(63.0, 5), 64.0);
        assert_eq!(preset(&[2.0, 4.0, 8.0], 4.0), Some(1));
        assert_eq!(preset(&[2.0, 4.0, 8.0], 13.0), None);
    }

    #[test]
    fn presets_keep_their_old_extents() {
        for (i, s) in STOPS.into_iter().enumerate() {
            assert_eq!(Tool::Pen.extent(s), s);
            assert_eq!(Tool::Highlighter.extent(s), s * 4.0 + 4.0);
            assert_eq!(Tool::Text.extent(s), FONTS[i]);
            assert_eq!(Tool::Step.extent(s), RADII[i]);
            assert_eq!(Tool::Blur.extent(s), PIXELS[i]);
        }
        assert_eq!(Tool::Text.extent(1.0), 12.0);
        assert_eq!(Tool::Text.extent(64.0), 156.0);
        assert_eq!(Tool::Pen.extent(900.0), 64.0);
        assert_eq!(Tool::Redact.extent(8.0), 0.0);
    }

    #[test]
    fn sizes_round_trip_through_every_tool() {
        for (i, t) in Tool::ALL.into_iter().enumerate() {
            assert_eq!(t.index(), i);
            if !t.sized() {
                continue;
            }
            for s in [1.0, 2.0, 3.5, 4.0, 13.0, 37.0, 64.0] {
                assert_eq!(t.size_of(t.extent(s)), s, "{t:?} {s}");
            }
        }
    }

    #[test]
    fn marks_report_and_take_a_size() {
        let l = span(Tool::Line, (0.0, 0.0), (50.0, 0.0), 4.0);
        assert_eq!(l.size(), Some(4.0));
        assert_eq!(l.resized(13.0).width, 13.0);
        assert_eq!(l.resized(13.0).size(), Some(13.0));
        let h = span(Tool::Highlighter, (0.0, 0.0), (50.0, 0.0), 20.0);
        assert_eq!(h.size(), Some(4.0));
        assert_eq!(h.resized(13.0).width, 56.0);
        let s = step(0.0, 0.0, 1).resized(8.0);
        assert!(matches!(s.shape, Shape::Step { r, .. } if r == 17.0));
        assert_eq!(s.size(), Some(8.0));
        let x = span(Tool::Redact, (0.0, 0.0), (50.0, 50.0), 0.0);
        assert_eq!(x.size(), None);
        assert_eq!(x.resized(13.0), x);
        let t = Mark {
            tool: Tool::Text,
            color: RED,
            width: 0.0,
            shape: Shape::Text {
                at: Point::new(0.0, 0.0),
                text: "hi".to_owned(),
                size: 21.0,
                w: 21.0,
                h: 10.5,
            },
        };
        assert_eq!(t.size(), Some(4.0));
        let big = t.resized(8.0);
        assert!(matches!(
            big.shape,
            Shape::Text { size, w, h, .. } if size == 30.0 && w == 30.0 && h == 15.0
        ));
    }

    #[test]
    fn resizing_a_mark_is_one_undo_step() {
        let mut h = History::default();
        h.push(span(Tool::Line, (0.0, 0.0), (50.0, 0.0), 4.0));
        h.push(step(5.0, 5.0, 1));
        assert!(h.resize(0, 5.0));
        assert!(h.resize(0, 6.0));
        assert!(h.resize(0, 13.0));
        assert!(!h.resize(0, 13.0));
        assert!(!h.resize(9, 13.0));
        assert_eq!(h.marks[0].width, 13.0);
        assert_eq!(h.marks[1], step(5.0, 5.0, 1));
        assert!(h.undo());
        assert_eq!(h.marks[0].width, 4.0);
        assert!(h.redo());
        assert_eq!(h.marks[0].width, 13.0);
        h.settle();
        assert!(h.resize(0, 20.0));
        assert!(h.undo());
        assert_eq!(h.marks[0].width, 13.0);
        assert!(h.undo());
        assert_eq!(h.marks[0].width, 4.0);
        assert!(h.resize(1, 8.0));
        assert!(!h.can_redo());
        assert!(h.resize(0, 9.0));
        assert!(h.undo());
        assert_eq!(h.marks[0].width, 4.0);
        assert!(matches!(h.marks[1].shape, Shape::Step { r, .. } if r == 17.0));
    }

    #[test]
    fn samples_show_what_the_tool_would_draw() {
        let at = Point::new(50.0, 50.0);
        assert_eq!(sample(Tool::Select, RED, 4.0, at, 1), None);
        assert_eq!(sample(Tool::Redact, RED, 4.0, at, 1), None);
        let line = sample(Tool::Line, RED, 13.0, at, 1);
        assert!(line.is_some_and(|m| m.tool == Tool::Pen && m.width == 13.0));
        let hi = sample(Tool::Highlighter, RED, 2.0, at, 1);
        assert!(hi.is_some_and(|m| m.width == 12.0));
        let st = sample(Tool::Step, RED, 4.0, at, 7);
        assert!(
            st.is_some_and(|m| matches!(m.shape, Shape::Step { r, n, .. } if r == 13.0 && n == 7))
        );
    }

    #[test]
    fn short_drags_are_dropped() {
        assert!(!span(Tool::Line, (0.0, 0.0), (2.0, 2.0), 2.0).worth_keeping());
        assert!(span(Tool::Line, (0.0, 0.0), (5.0, 0.0), 2.0).worth_keeping());
        assert!(pale(Color::parse("#FFFFFF").unwrap_or(RED)));
        assert!(!pale(Color::parse("#11151A").unwrap_or(RED)));
    }
}
