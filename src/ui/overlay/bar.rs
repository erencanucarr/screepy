use std::rc::Rc;

use gtk4::prelude::*;

use crate::i18n::Strings;
use crate::shot::{Kind, Mode};
use crate::ui::widgets::{ToolButton, ToolGroup, Toolbar, pill_label};

#[derive(Clone, Copy, Debug)]
pub enum BarAction {
    Kind(Kind),
    Mode(Mode),
    Delay,
    Audio,
    Mic,
}

#[derive(Clone, Copy, Debug)]
pub struct BarState {
    pub kind: Kind,
    pub mode: Mode,
    pub delay: u32,
    pub audio: bool,
    pub mic: bool,
}

pub struct CaptureBar {
    pub root: gtk4::Box,
    kinds: Vec<(Kind, ToolButton)>,
    modes: Vec<(Mode, ToolButton)>,
    extra: ToolGroup,
    timer: ToolButton,
    audio: ToolButton,
    mic: ToolButton,
    hint: gtk4::Label,
    has_windows: bool,
    t: &'static Strings,
}

pub fn hint_text(t: &Strings, kind: Kind, has_windows: bool) -> String {
    let hint = match kind {
        Kind::Scroll => t.scroll_hint.to_owned(),
        Kind::Text => (t.scan_hint)(t.read_text),
        Kind::Qr => (t.scan_hint)(t.read_qr),
        Kind::Video => (t.rec_hint)(true),
        Kind::Gif => (t.rec_hint)(false),
        Kind::Photo => t.shot_hint.to_owned(),
    };
    if has_windows {
        hint
    } else {
        hint.split("     ")
            .filter(|p| *p != t.window_key)
            .collect::<Vec<_>>()
            .join("     ")
    }
}

impl CaptureBar {
    pub fn new(
        t: &'static Strings,
        kinds: &[Kind],
        has_windows: bool,
        hints: bool,
        on: Rc<dyn Fn(BarAction)>,
    ) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        root.set_halign(gtk4::Align::Center);
        root.set_valign(gtk4::Align::End);
        root.set_margin_bottom(28);
        let bar = Toolbar::new(false);
        root.append(&bar.root);

        let g = bar.group();
        let kinds: Vec<(Kind, ToolButton)> = kinds
            .iter()
            .map(|&k| {
                let b = ToolButton::new(k.icon(), t.kind_tip(k), "R");
                let on = on.clone();
                b.on_click(move || on(BarAction::Kind(k)));
                g.add(&b.button);
                (k, b)
            })
            .collect();

        let g = bar.group();
        let modes: Vec<(Mode, ToolButton)> = Mode::ALL
            .iter()
            .map(|&m| {
                let keys = if m == Mode::Window { "Space" } else { "Tab" };
                let b = ToolButton::new(m.icon(), t.tip(m.icon()), keys);
                b.set_label(t.modes[m.index()]);
                b.button.add_css_class("mode");
                b.button.set_visible(m != Mode::Window || has_windows);
                let on = on.clone();
                b.on_click(move || on(BarAction::Mode(m)));
                g.add(&b.button);
                (m, b)
            })
            .collect();

        let extra = bar.group();
        let timer = ToolButton::new("timer", t.tip("timer"), "T");
        let o = on.clone();
        timer.on_click(move || o(BarAction::Delay));
        extra.add(&timer.button);
        let audio = ToolButton::new("audio", t.audio_on, "A");
        let o = on.clone();
        audio.on_click(move || o(BarAction::Audio));
        extra.add(&audio.button);
        let mic = ToolButton::new("mic-off", t.mic_off, "M");
        mic.on_click(move || on(BarAction::Mic));
        extra.add(&mic.button);

        let hint = pill_label("");
        hint.set_halign(gtk4::Align::Center);
        hint.set_opacity(0.92);
        hint.set_visible(hints);
        root.append(&hint);

        Self {
            root,
            kinds,
            modes,
            extra,
            timer,
            audio,
            mic,
            hint,
            has_windows,
            t,
        }
    }

    pub fn sync(&self, s: BarState) {
        for (k, b) in &self.kinds {
            b.set_active(*k == s.kind);
        }
        for (m, b) in &self.modes {
            b.set_active(*m == s.mode);
        }
        let timed = s.kind.takes_delay();
        self.timer.button.set_visible(timed);
        let d = s.delay;
        self.timer.set_label(&if d > 0 {
            (self.t.seconds)(d)
        } else {
            String::new()
        });
        self.timer.set_active(d > 0);
        self.audio.button.set_visible(s.kind == Kind::Video);
        self.audio.set_icon(if s.audio { "audio" } else { "mute" });
        self.audio.set_tip(
            if s.audio {
                self.t.audio_on
            } else {
                self.t.audio_off
            },
            "A",
        );
        self.audio.set_active(s.audio);
        self.mic.button.set_visible(s.kind == Kind::Video);
        self.mic.set_icon(if s.mic { "mic" } else { "mic-off" });
        self.mic
            .set_tip(if s.mic { self.t.mic_on } else { self.t.mic_off }, "M");
        self.mic.set_active(s.mic);
        self.extra.set_visible(timed || s.kind == Kind::Video);
        self.hint
            .set_text(&hint_text(self.t, s.kind, self.has_windows));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::EN;

    #[test]
    fn hint_drops_window_key_without_windows() {
        let with = hint_text(&EN, Kind::Photo, true);
        let without = hint_text(&EN, Kind::Photo, false);
        assert!(with.contains("space  window"));
        assert!(!without.contains("space  window"));
        assert!(without.starts_with("drag  area     tab  mode"));
    }
}
