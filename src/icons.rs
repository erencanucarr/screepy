use std::cell::RefCell;
use std::collections::HashMap;

use gtk4::{gdk, glib};

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*
        ];
    };
}

icons!(
    "arrow",
    "audio",
    "blur",
    "camera",
    "check",
    "close",
    "copy",
    "ellipse",
    "folder",
    "gif",
    "highlighter",
    "line",
    "mic",
    "mic-off",
    "mute",
    "ocr",
    "open",
    "pen",
    "picker",
    "pin",
    "qr",
    "record",
    "rect",
    "redact",
    "redo",
    "region",
    "save",
    "screen",
    "scroll",
    "select",
    "step",
    "text",
    "timer",
    "trash",
    "undo",
    "window",
);

pub fn names() -> impl Iterator<Item = &'static str> {
    ICONS.iter().map(|(n, _)| *n)
}

pub fn svg(name: &str) -> Option<&'static [u8]> {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, d)| *d)
}

pub fn render(name: &str, px: u32) -> Option<resvg::tiny_skia::Pixmap> {
    let tree = resvg::usvg::Tree::from_data(svg(name)?, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let t = resvg::tiny_skia::Transform::from_scale(
        px as f32 / size.width(),
        px as f32 / size.height(),
    );
    resvg::render(&tree, t, &mut pixmap.as_mut());
    Some(pixmap)
}

thread_local! {
    static CACHE: RefCell<HashMap<(&'static str, u32), gdk::Texture>> = RefCell::new(HashMap::new());
}

pub fn texture(name: &str, px: u32) -> Option<gdk::Texture> {
    let key = ICONS.iter().find(|(n, _)| *n == name)?.0;
    CACHE.with(|c| {
        if let Some(t) = c.borrow().get(&(key, px)) {
            return Some(t.clone());
        }
        let pixmap = render(name, px)?;
        let bytes = glib::Bytes::from_owned(pixmap.data().to_vec());
        let tex: gdk::Texture = gdk::MemoryTexture::new(
            px as i32,
            px as i32,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &bytes,
            px as usize * 4,
        )
        .into();
        c.borrow_mut().insert((key, px), tex.clone());
        Some(tex)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_renders() {
        for n in names() {
            let p = render(n, 36).unwrap_or_else(|| panic!("{n} failed"));
            assert!(
                p.data().as_chunks::<4>().0.iter().any(|px| px[3] > 0),
                "{n} is empty"
            );
        }
        assert!(svg("nope").is_none());
    }
}
