mod engine;
mod layer;
pub mod mixed;
pub mod model;
pub mod models;
pub mod paddle;

use std::rc::Rc;

use crate::app::App;
use crate::geom::Rect;
use crate::notify;
use crate::shot::Mode;
use crate::ui::overlay::{Overlay, OverlayLayer, Phase};

pub use engine::{prepare, upscale_for};
pub use layer::{Reader, Status};
pub use model::{Doc, Line, Word};

pub fn settings(app: &App) -> crate::config::Ocr {
    app.config.borrow().ocr.clone()
}

pub fn enabled(app: &App) -> bool {
    app.config.borrow().ocr.enable
}

// ---- entry points

pub fn open(overlay: &Overlay, area: Rect) {
    let app = overlay.app();
    if !enabled(&app) {
        notify::send(app.t.app, app.t.ocr_off, "");
        return;
    }
    let what = overlay.what();
    let parent = overlay.replace_layer(None);
    if overlay.phase() == Phase::Aim {
        overlay.set_mode(Mode::Region);
    }
    overlay.set_selection(area);
    let area = overlay.selection();
    let reader = Reader::new(overlay, area, what, parent);
    let layer: Rc<dyn OverlayLayer> = Rc::new(reader.clone());
    overlay.replace_layer(Some(layer));
    reader.attach(overlay);
}
