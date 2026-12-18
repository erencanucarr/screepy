use anyhow::{Result, bail};
use image::{RgbaImage, imageops};
use wayland_client::protocol::{wl_output::Transform, wl_shm::Format};

use crate::geom::PixelRect;

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub y_invert: bool,
}

pub fn to_rgba(data: &[u8], l: &Layout) -> Result<RgbaImage> {
    let bgr = match l.format {
        Format::Xrgb8888 | Format::Argb8888 => true,
        Format::Xbgr8888 | Format::Abgr8888 => false,
        other => bail!("unsupported pixel format {other:?}"),
    };
    let (w, h, stride) = (l.width as usize, l.height as usize, l.stride as usize);
    if h == 0 || stride < w * 4 || data.len() < stride * (h - 1) + w * 4 {
        bail!("short frame buffer");
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        let src = if l.y_invert { h - 1 - row } else { row };
        let line = &data[src * stride..src * stride + w * 4];
        for px in line.as_chunks::<4>().0 {
            if bgr {
                out.extend_from_slice(&[px[2], px[1], px[0], 255]);
            } else {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
    }
    RgbaImage::from_raw(l.width, l.height, out).ok_or_else(|| anyhow::anyhow!("bad frame size"))
}

pub fn untransform(img: RgbaImage, t: Transform) -> RgbaImage {
    let img = match t {
        Transform::_90 | Transform::Flipped90 => imageops::rotate90(&img),
        Transform::_180 | Transform::Flipped180 => imageops::rotate180(&img),
        Transform::_270 | Transform::Flipped270 => imageops::rotate270(&img),
        _ => img,
    };
    let flipped = matches!(
        t,
        Transform::Flipped | Transform::Flipped90 | Transform::Flipped180 | Transform::Flipped270
    );
    if flipped {
        imageops::flip_horizontal(&img)
    } else {
        img
    }
}

pub fn upright_size(l: &Layout, t: Transform) -> (u32, u32) {
    match t {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => {
            (l.height, l.width)
        }
        _ => (l.width, l.height),
    }
}

pub fn crop_upright(
    data: &[u8],
    l: &Layout,
    t: Transform,
    crop: Option<PixelRect>,
) -> Result<RgbaImage> {
    let (w, h) = upright_size(l, t);
    let r = crop.unwrap_or(PixelRect { x: 0, y: 0, w, h });
    if r.w == 0 || r.h == 0 || r.x + r.w > w || r.y + r.h > h {
        bail!("crop {r:?} is outside the {w}x{h} frame");
    }
    if t == Transform::Normal && !l.y_invert {
        let start = r.y as usize * l.stride as usize + r.x as usize * 4;
        let part = Layout {
            width: r.w,
            height: r.h,
            ..*l
        };
        return to_rgba(data.get(start..).unwrap_or_default(), &part);
    }
    let full = untransform(to_rgba(data, l)?, t);
    Ok(imageops::crop_imm(&full, r.x, r.y, r.w, r.h).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_xrgb_with_stride_and_invert() {
        let l = Layout {
            format: Format::Xrgb8888,
            width: 1,
            height: 2,
            stride: 8,
            y_invert: true,
        };
        let data = [10, 20, 30, 0, 0, 0, 0, 0, 1, 2, 3, 0, 0, 0, 0, 0];
        let img = to_rgba(&data, &l).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [3, 2, 1, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [30, 20, 10, 255]);
    }

    #[test]
    fn converts_xbgr() {
        let l = Layout {
            format: Format::Xbgr8888,
            width: 1,
            height: 1,
            stride: 4,
            y_invert: false,
        };
        let img = to_rgba(&[1, 2, 3, 0], &l).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [1, 2, 3, 255]);
    }

    #[test]
    fn rejects_short_buffer() {
        let l = Layout {
            format: Format::Xrgb8888,
            width: 2,
            height: 2,
            stride: 8,
            y_invert: false,
        };
        assert!(to_rgba(&[0; 8], &l).is_err());
    }

    #[test]
    fn crops_rows_up_to_the_last_pixel() {
        let l = Layout {
            format: Format::Xbgr8888,
            width: 3,
            height: 2,
            stride: 12,
            y_invert: false,
        };
        let data: Vec<u8> = (0..24).collect();
        let r = PixelRect {
            x: 1,
            y: 1,
            w: 2,
            h: 1,
        };
        let img = crop_upright(&data, &l, Transform::Normal, Some(r)).unwrap();
        assert_eq!(img.dimensions(), (2, 1));
        assert_eq!(img.get_pixel(0, 0).0, [16, 17, 18, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [20, 21, 22, 255]);
        let whole = crop_upright(&data, &l, Transform::Normal, None).unwrap();
        assert_eq!(whole.dimensions(), (3, 2));
        let out = PixelRect {
            x: 2,
            y: 0,
            w: 2,
            h: 1,
        };
        assert!(crop_upright(&data, &l, Transform::Normal, Some(out)).is_err());
    }

    #[test]
    fn crops_rotated_frames_upright() {
        let l = Layout {
            format: Format::Xbgr8888,
            width: 3,
            height: 2,
            stride: 12,
            y_invert: false,
        };
        let data = vec![0u8; 24];
        assert_eq!(upright_size(&l, Transform::_90), (2, 3));
        let r = PixelRect {
            x: 0,
            y: 1,
            w: 2,
            h: 2,
        };
        let img = crop_upright(&data, &l, Transform::_90, Some(r)).unwrap();
        assert_eq!(img.dimensions(), (2, 2));
    }

    #[test]
    fn rotation_swaps_dimensions() {
        let img = RgbaImage::new(4, 2);
        let r = untransform(img, Transform::_90);
        assert_eq!(r.dimensions(), (2, 4));
    }

    #[test]
    fn flipped_frames_turn_before_they_mirror() {
        let mut img = RgbaImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgba([1, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([2, 0, 0, 255]));
        let top = |t| untransform(img.clone(), t).get_pixel(0, 0).0[0];
        assert_eq!(top(Transform::_90), 1);
        assert_eq!(top(Transform::Flipped90), 1);
        assert_eq!(top(Transform::_270), 2);
        assert_eq!(top(Transform::Flipped270), 2);
        assert_eq!(top(Transform::Flipped), 2);
        assert_eq!(top(Transform::_180), 2);
        assert_eq!(top(Transform::Flipped180), 1);
    }
}
