#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_points(a: Point, b: Point) -> Self {
        Self {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            w: (a.x - b.x).abs(),
            h: (a.y - b.y).abs(),
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn usable(&self) -> bool {
        self.w > 2.0 && self.h > 2.0
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn clamp_to(&self, bounds: &Rect) -> Rect {
        let x1 = self.x.max(bounds.x).min(bounds.right());
        let y1 = self.y.max(bounds.y).min(bounds.bottom());
        let x2 = self.right().min(bounds.right()).max(x1);
        let y2 = self.bottom().min(bounds.bottom()).max(y1);
        Rect::new(x1, y1, x2 - x1, y2 - y1)
    }

    pub fn translate(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

pub fn crop(sel: &Rect, view_w: f64, view_h: f64, frame_w: u32, frame_h: u32) -> Option<PixelRect> {
    if view_w <= 0.0 || view_h <= 0.0 {
        return None;
    }
    let kx = f64::from(frame_w) / view_w;
    let ky = f64::from(frame_h) / view_h;
    let x1 = (sel.x.max(0.0) * kx).round();
    let x2 = (sel.right().min(view_w) * kx).round();
    let y1 = (sel.y.max(0.0) * ky).round();
    let y2 = (sel.bottom().min(view_h) * ky).round();
    if x2 > x1 && y2 > y1 {
        Some(PixelRect {
            x: x1 as u32,
            y: y1 as u32,
            w: (x2 - x1) as u32,
            h: (y2 - y1) as u32,
        })
    } else {
        None
    }
}

// ---- selection handles

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Move,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Nw,
}

impl Handle {
    pub const KNOBS: [Handle; 8] = [
        Handle::Nw,
        Handle::N,
        Handle::Ne,
        Handle::E,
        Handle::Se,
        Handle::S,
        Handle::Sw,
        Handle::W,
    ];

    pub fn spot(self, r: &Rect) -> Point {
        let (fx, fy) = match self {
            Handle::Nw => (0.0, 0.0),
            Handle::N => (0.5, 0.0),
            Handle::Ne => (1.0, 0.0),
            Handle::E => (1.0, 0.5),
            Handle::Se => (1.0, 1.0),
            Handle::S => (0.5, 1.0),
            Handle::Sw => (0.0, 1.0),
            Handle::W => (0.0, 0.5),
            Handle::Move => (0.5, 0.5),
        };
        Point::new(r.x + r.w * fx, r.y + r.h * fy)
    }

    pub fn cursor(self) -> &'static str {
        match self {
            Handle::Move => "move",
            Handle::N => "n-resize",
            Handle::S => "s-resize",
            Handle::E => "e-resize",
            Handle::W => "w-resize",
            Handle::Ne => "ne-resize",
            Handle::Nw => "nw-resize",
            Handle::Se => "se-resize",
            Handle::Sw => "sw-resize",
        }
    }
}

pub fn hit_handle(r: &Rect, p: Point, knob: f64) -> Option<Handle> {
    if r.is_empty() {
        return None;
    }
    let reach = knob.max(8.0);
    for h in Handle::KNOBS {
        let s = h.spot(r);
        if (p.x - s.x).abs() <= reach && (p.y - s.y).abs() <= reach {
            return Some(h);
        }
    }
    r.contains(p).then_some(Handle::Move)
}

pub fn drag_handle(handle: Handle, start: &Rect, dx: f64, dy: f64, bounds: &Rect) -> Rect {
    if handle == Handle::Move {
        let x = (start.x + dx).clamp(bounds.x, (bounds.right() - start.w).max(bounds.x));
        let y = (start.y + dy).clamp(bounds.y, (bounds.bottom() - start.h).max(bounds.y));
        return Rect::new(x, y, start.w, start.h);
    }
    let (mut l, mut t, mut r, mut b) = (start.x, start.y, start.right(), start.bottom());
    if matches!(handle, Handle::W | Handle::Nw | Handle::Sw) {
        l += dx;
    }
    if matches!(handle, Handle::E | Handle::Ne | Handle::Se) {
        r += dx;
    }
    if matches!(handle, Handle::N | Handle::Ne | Handle::Nw) {
        t += dy;
    }
    if matches!(handle, Handle::S | Handle::Se | Handle::Sw) {
        b += dy;
    }
    Rect::from_points(Point::new(l, t), Point::new(r, b)).clamp_to(bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_scales_to_device_pixels() {
        let sel = Rect::new(10.0, 20.0, 100.0, 50.0);
        let c = crop(&sel, 1000.0, 500.0, 2000, 1000).unwrap();
        assert_eq!(
            c,
            PixelRect {
                x: 20,
                y: 40,
                w: 200,
                h: 100
            }
        );
    }

    #[test]
    fn crop_clamps_and_rejects_outside() {
        let sel = Rect::new(-10.0, -10.0, 30.0, 30.0);
        assert_eq!(
            crop(&sel, 100.0, 100.0, 100, 100),
            Some(PixelRect {
                x: 0,
                y: 0,
                w: 20,
                h: 20
            })
        );
        let out = Rect::new(150.0, 150.0, 10.0, 10.0);
        assert_eq!(crop(&out, 100.0, 100.0, 100, 100), None);
    }

    #[test]
    fn crop_fractional_scale() {
        let sel = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let c = crop(&sel, 1280.0, 720.0, 1920, 1080).unwrap();
        assert_eq!((c.w, c.h), (1920, 1080));
    }

    #[test]
    fn rect_from_points_normalises() {
        let r = Rect::from_points(Point::new(50.0, 40.0), Point::new(10.0, 70.0));
        assert_eq!(r, Rect::new(10.0, 40.0, 40.0, 30.0));
    }

    #[test]
    fn handles_hit_corners_before_body() {
        let r = Rect::new(100.0, 100.0, 200.0, 100.0);
        assert_eq!(
            hit_handle(&r, Point::new(101.0, 99.0), 8.0),
            Some(Handle::Nw)
        );
        assert_eq!(
            hit_handle(&r, Point::new(200.0, 200.0), 8.0),
            Some(Handle::S)
        );
        assert_eq!(
            hit_handle(&r, Point::new(150.0, 150.0), 8.0),
            Some(Handle::Move)
        );
        assert_eq!(hit_handle(&r, Point::new(10.0, 10.0), 8.0), None);
    }

    #[test]
    fn drag_resizes_and_flips() {
        let bounds = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        let r = Rect::new(100.0, 100.0, 100.0, 100.0);
        assert_eq!(
            drag_handle(Handle::Se, &r, 50.0, 20.0, &bounds),
            Rect::new(100.0, 100.0, 150.0, 120.0)
        );
        assert_eq!(
            drag_handle(Handle::E, &r, -150.0, 0.0, &bounds),
            Rect::new(50.0, 100.0, 50.0, 100.0)
        );
        assert_eq!(
            drag_handle(Handle::N, &r, 0.0, -500.0, &bounds),
            Rect::new(100.0, 0.0, 100.0, 200.0)
        );
    }

    #[test]
    fn move_stays_inside_bounds() {
        let bounds = Rect::new(0.0, 0.0, 300.0, 300.0);
        let r = Rect::new(100.0, 100.0, 100.0, 100.0);
        assert_eq!(
            drag_handle(Handle::Move, &r, 500.0, -500.0, &bounds),
            Rect::new(200.0, 0.0, 100.0, 100.0)
        );
    }
}
