use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};

use crate::compositor::OutputInfo;
use crate::geom::Rect;

pub fn bounds<'a>(outputs: impl IntoIterator<Item = &'a OutputInfo>) -> Rect {
    let mut it = outputs.into_iter();
    let Some(first) = it.next() else {
        return Rect::default();
    };
    let (mut x1, mut y1) = (first.x, first.y);
    let (mut x2, mut y2) = (first.x + first.width, first.y + first.height);
    for o in it {
        x1 = x1.min(o.x);
        y1 = y1.min(o.y);
        x2 = x2.max(o.x + o.width);
        y2 = y2.max(o.y + o.height);
    }
    Rect::new(x1, y1, x2 - x1, y2 - y1)
}

pub fn scale_of(output: &OutputInfo, image: &RgbaImage) -> f64 {
    f64::from(image.width()) / output.width.max(1.0)
}

pub fn sharpest(parts: &[(&OutputInfo, &RgbaImage)]) -> f64 {
    parts
        .iter()
        .map(|(o, img)| scale_of(o, img))
        .fold(f64::MIN_POSITIVE, f64::max)
}

pub fn compose(parts: &[(&OutputInfo, &RgbaImage)], k: f64) -> RgbaImage {
    let b = bounds(parts.iter().map(|p| p.0));
    let w = (b.w * k).round().max(1.0) as u32;
    let h = (b.h * k).round().max(1.0) as u32;
    let mut canvas = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]));
    for (o, img) in parts {
        let x = ((o.x - b.x) * k).round() as i64;
        let y = ((o.y - b.y) * k).round() as i64;
        let tw = (o.width * k).round().max(1.0) as u32;
        let th = (o.height * k).round().max(1.0) as u32;
        if img.dimensions() == (tw, th) {
            imageops::replace(&mut canvas, *img, x, y);
        } else {
            let scaled = imageops::resize(*img, tw, th, FilterType::CatmullRom);
            imageops::replace(&mut canvas, &scaled, x, y);
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(name: &str, x: f64, y: f64, w: f64, h: f64) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            x,
            y,
            width: w,
            height: h,
        }
    }

    #[test]
    fn bounds_cover_every_output() {
        let a = out("A", 0.0, 200.0, 1920.0, 1080.0);
        let b = out("B", 1920.0, 0.0, 1280.0, 800.0);
        assert_eq!(bounds([&a, &b]), Rect::new(0.0, 0.0, 3200.0, 1280.0));
    }

    #[test]
    fn compose_upscales_to_the_sharpest_output() {
        let a = out("A", 0.0, 0.0, 4.0, 2.0);
        let b = out("B", 4.0, 0.0, 2.0, 2.0);
        let ia = RgbaImage::from_pixel(4, 2, Rgba([255, 0, 0, 255]));
        let ib = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 255, 255]));
        let parts = [(&a, &ia), (&b, &ib)];
        let img = compose(&parts, sharpest(&parts));
        assert_eq!(img.dimensions(), (12, 4));
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(7, 3).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(8, 0).0, [0, 0, 255, 255]);
        assert_eq!(img.get_pixel(11, 3).0, [0, 0, 255, 255]);
    }

    #[test]
    fn compose_keeps_the_low_scale_output_native() {
        let a = out("A", 0.0, 0.0, 4.0, 2.0);
        let b = out("B", 4.0, 0.0, 2.0, 2.0);
        let ia = RgbaImage::from_pixel(4, 2, Rgba([255, 0, 0, 255]));
        let ib = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 255, 255]));
        let img = compose(&[(&a, &ia), (&b, &ib)], 1.0);
        assert_eq!(img.dimensions(), (6, 2));
        assert_eq!(img.get_pixel(3, 1).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(4, 0).0, [0, 0, 255, 255]);
    }

    #[test]
    fn compose_fills_gaps_opaque() {
        let a = out("A", 0.0, 0.0, 2.0, 2.0);
        let b = out("B", 2.0, 2.0, 2.0, 2.0);
        let ia = RgbaImage::from_pixel(2, 2, Rgba([9, 9, 9, 255]));
        let img = compose(&[(&a, &ia), (&b, &ia)], 1.0);
        assert_eq!(img.dimensions(), (4, 4));
        assert_eq!(img.get_pixel(3, 0).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(3, 3).0, [9, 9, 9, 255]);
    }
}
