mod grim;
pub(crate) mod pixels;
mod span;
mod wayland;

pub use span::{bounds, compose, scale_of, sharpest};
pub use wayland::{Support, Toplevel, offered, support};

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use anyhow::{Result, anyhow};
use image::RgbaImage;

use crate::compositor::{Compositor, OutputInfo};
use crate::geom::PixelRect;
use crate::kwin;

#[derive(Clone)]
pub struct Frame {
    pub output: String,
    pub image: Arc<RgbaImage>,
}

impl Frame {
    pub fn width(&self) -> u32 {
        self.image.width()
    }

    pub fn height(&self) -> u32 {
        self.image.height()
    }

    pub fn crop(&self, r: PixelRect) -> RgbaImage {
        let x = r.x.min(self.width().saturating_sub(1));
        let y = r.y.min(self.height().saturating_sub(1));
        let w = r.w.min(self.width() - x).max(1);
        let h = r.h.min(self.height() - y).max(1);
        image::imageops::crop_imm(self.image.as_ref(), x, y, w, h).to_image()
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let x = x.min(self.width().saturating_sub(1));
        let y = y.min(self.height().saturating_sub(1));
        self.image.get_pixel(x, y).0
    }
}

static CAPTURE: Mutex<()> = Mutex::new(());

fn capture_lock() -> MutexGuard<'static, ()> {
    CAPTURE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn native_or_grim(output: &str) -> Result<RgbaImage> {
    wayland::grab(output).or_else(|e| {
        if kwin::present() {
            return kwin::grab_screen(output);
        }
        crate::log_warn!("native capture failed ({e:#}), using grim");
        grim::grab(output).map_err(|g| anyhow!("{e:#}; grim: {g:#}"))
    })
}

// ---- recording

pub enum Stream {
    Wayland(Box<wayland::Stream>),
    Kwin(kwin::Stream),
}

impl Stream {
    pub fn open(output: &str, cursor: bool) -> Result<Self> {
        match wayland::Stream::open(output, cursor) {
            Ok(s) => Ok(Stream::Wayland(Box::new(s))),
            Err(_) if kwin::present() => kwin::Stream::open(output, cursor).map(Stream::Kwin),
            Err(e) => Err(e),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Stream::Wayland(s) => s.size(),
            Stream::Kwin(s) => s.size(),
        }
    }

    pub fn next(
        &mut self,
        deadline: Instant,
        crop: Option<PixelRect>,
    ) -> Result<Option<RgbaImage>> {
        match self {
            Stream::Wayland(s) => s.next(deadline, crop),
            Stream::Kwin(s) => s.next(deadline, crop),
        }
    }
}

// ---- windows

pub fn toplevels(capture: bool) -> Result<Vec<Toplevel>> {
    wayland::toplevels(capture).or_else(|e| {
        if !kwin::present() {
            return Err(e);
        }
        let list = kwin::list()?;
        Ok(list
            .into_iter()
            .filter(|w| w.normal)
            .map(|w| Toplevel {
                id: w.id,
                app_id: w.app,
                title: w.title,
            })
            .collect())
    })
}

pub fn grab_toplevel(id: &str) -> Result<RgbaImage> {
    wayland::grab_toplevel(id).or_else(|e| {
        if kwin::present() {
            kwin::grab_window(id)
        } else {
            Err(e)
        }
    })
}

pub fn grab_unparked(output: &str) -> Result<RgbaImage> {
    let _guard = capture_lock();
    native_or_grim(output)
}

pub fn grab_output(output: &str, compositor: &dyn Compositor) -> Result<Frame> {
    let _guard = capture_lock();
    let parked = compositor.park_pointer(output);
    let result = native_or_grim(output);
    if let Some(p) = parked {
        compositor.unpark_pointer(p);
    }
    Ok(Frame {
        output: output.to_owned(),
        image: Arc::new(result?),
    })
}

pub fn grab_outputs(
    outputs: &[OutputInfo],
    focused: &str,
    compositor: Option<&dyn Compositor>,
) -> Result<Vec<Frame>> {
    let _guard = capture_lock();
    kwin::set_layout(outputs);
    let parked = compositor.and_then(|c| c.park_pointer(focused));
    let result: Result<Vec<Frame>> = outputs
        .iter()
        .map(|o| {
            Ok(Frame {
                output: o.name.clone(),
                image: Arc::new(native_or_grim(&o.name)?),
            })
        })
        .collect();
    if let (Some(c), Some(p)) = (compositor, parked) {
        c.unpark_pointer(p);
    }
    result
}

pub fn desktop(outputs: &[OutputInfo], frames: &[Frame], k: Option<f64>) -> Frame {
    if let [f] = frames {
        return f.clone();
    }
    let parts: Vec<(&OutputInfo, &RgbaImage)> = outputs
        .iter()
        .zip(frames)
        .map(|(o, f)| (o, f.image.as_ref()))
        .collect();
    let k = k.unwrap_or_else(|| sharpest(&parts));
    Frame {
        output: String::new(),
        image: Arc::new(compose(&parts, k)),
    }
}
