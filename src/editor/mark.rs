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
}

impl History {
    pub fn commit(&mut self, next: Vec<Mark>) {
        let prev = std::mem::replace(&mut self.marks, next);
        self.past.push(prev);
        self.future.clear();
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
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.future.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.marks, next);
        self.past.push(cur);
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
    fn short_drags_are_dropped() {
        assert!(!span(Tool::Line, (0.0, 0.0), (2.0, 2.0), 2.0).worth_keeping());
        assert!(span(Tool::Line, (0.0, 0.0), (5.0, 0.0), 2.0).worth_keeping());
        assert!(pale(Color::parse("#FFFFFF").unwrap_or(RED)));
        assert!(!pale(Color::parse("#11151A").unwrap_or(RED)));
    }
}
