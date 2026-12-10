use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4::{gdk, gio, glib, prelude::*};

use crate::config::{Appearance, Config};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub fn parse(s: &str) -> Option<Color> {
        let hex = s.trim().strip_prefix('#')?;
        let byte = |i: usize| {
            u8::from_str_radix(hex.get(i..i + 2)?, 16)
                .ok()
                .map(|v| f32::from(v) / 255.0)
        };
        match hex.len() {
            6 => Some(Color {
                r: byte(0)?,
                g: byte(2)?,
                b: byte(4)?,
                a: 1.0,
            }),
            8 => Some(Color {
                a: byte(0)?,
                r: byte(2)?,
                g: byte(4)?,
                b: byte(6)?,
            }),
            _ => None,
        }
    }

    pub fn rgba(self) -> gdk::RGBA {
        gdk::RGBA::new(self.r, self.g, self.b, self.a)
    }

    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }

    pub fn css(self) -> String {
        let c = |v: f32| (v * 255.0).round() as u8;
        format!(
            "rgba({},{},{},{:.3})",
            c(self.r),
            c(self.g),
            c(self.b),
            self.a
        )
    }

    pub fn hex(self) -> String {
        let c = |v: f32| (v * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", c(self.r), c(self.g), c(self.b))
    }
}

// ---- palettes

const DARK: &[(&str, &str)] = &[
    ("ground", "#0D1117"),
    ("raised", "#18202A"),
    ("rule", "#263140"),
    ("edge", "#29BED2EB"),
    ("ring", "#59000000"),
    ("lift", "#0DC8DCF5"),
    ("hover", "#0DBED2EB"),
    ("sel", "#13BED2EB"),
    ("text", "#E3E8EF"),
    ("bright", "#F5F7FA"),
    ("dim", "#8794A6"),
    ("accent", "#5FB3C8"),
    ("warm", "#E0B45C"),
    ("hot", "#E06C75"),
    ("bar", "#F2151C25"),
    ("barEdge", "#24C8DCF5"),
    ("sep", "#2E3A4A"),
    ("press", "#1FBED2EB"),
    ("active", "#2E5FB3C8"),
    ("activeText", "#8FD3E3"),
    ("tipBg", "#F00A0E13"),
    ("tipText", "#F5F7FA"),
    ("tipKey", "#8794A6"),
    ("tipEdge", "#1FC8DCF5"),
    ("frame", "#5FB3C8"),
    ("handle", "#F5F7FA"),
    ("handleEdge", "#5FB3C8"),
    ("scrim", "#B8000000"),
    ("scrimIdle", "#59000000"),
    ("scrimRecord", "#000000"),
    ("guide", "#40FFFFFF"),
    ("textSel", "#665FB3C8"),
    ("shadow", "#8C000000"),
    ("swatchEdge", "#33FFFFFF"),
    ("swatchRing", "#F5F7FA"),
    ("pill", "#E60A0E13"),
    ("pillText", "#F5F7FA"),
    ("thumbEdge", "#33FFFFFF"),
    ("ok", "#6CC490"),
];

const LIGHT: &[(&str, &str)] = &[
    ("ground", "#EEF1F5"),
    ("raised", "#FBFCFD"),
    ("rule", "#D9DFE7"),
    ("edge", "#1A0D1117"),
    ("ring", "#24000000"),
    ("lift", "#B3FFFFFF"),
    ("hover", "#0F1B2430"),
    ("sel", "#1A2B8AA3"),
    ("text", "#1D2631"),
    ("bright", "#0D1117"),
    ("dim", "#5D6A7B"),
    ("accent", "#2B8AA3"),
    ("warm", "#B07D22"),
    ("hot", "#C9424F"),
    ("bar", "#F7FBFCFD"),
    ("barEdge", "#1F0D1117"),
    ("sep", "#DCE2E9"),
    ("press", "#1C1B2430"),
    ("active", "#262B8AA3"),
    ("activeText", "#1A6F86"),
    ("tipBg", "#F51D2631"),
    ("tipText", "#F5F7FA"),
    ("tipKey", "#A9B4C2"),
    ("tipEdge", "#00000000"),
    ("frame", "#2B8AA3"),
    ("handle", "#FFFFFF"),
    ("handleEdge", "#2B8AA3"),
    ("scrim", "#8C0D1117"),
    ("scrimIdle", "#400D1117"),
    ("scrimRecord", "#0D1117"),
    ("guide", "#59FFFFFF"),
    ("textSel", "#5C2B8AA3"),
    ("shadow", "#400D1117"),
    ("swatchEdge", "#2E0D1117"),
    ("swatchRing", "#1D2631"),
    ("pill", "#F21D2631"),
    ("pillText", "#F5F7FA"),
    ("thumbEdge", "#1F0D1117"),
    ("ok", "#2F9460"),
];

const STROKES: [f64; 3] = [2.0, 4.0, 8.0];

const INKS: [&str; 7] = [
    "#E5484D", "#F5A524", "#3DBE6B", "#3E8EF7", "#9B6BF2", "#FFFFFF", "#11151A",
];

#[derive(Clone, Debug)]
pub struct Metrics {
    pub size: f64,
    pub size_sm: f64,
    pub pad: f64,
    pub radius_sm: f64,
    pub radius: f64,
    pub radius_lg: f64,
    pub bar_radius: f64,
    pub bar_pad: f64,
    pub btn: f64,
    pub btn_radius: f64,
    pub icon: f64,
    pub gap: f64,
    pub group_gap: f64,
    pub swatch: f64,
    pub handle_size: f64,
    pub shadow_blur: f64,
    pub shadow_y: f64,
    pub disabled: f64,
    pub tip_delay: u32,
    pub anim_fast: u32,
    pub anim: u32,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            size: 12.0,
            size_sm: 11.0,
            pad: 10.0,
            radius_sm: 4.0,
            radius: 6.0,
            radius_lg: 10.0,
            bar_radius: 10.0,
            bar_pad: 4.0,
            btn: 30.0,
            btn_radius: 7.0,
            icon: 18.0,
            gap: 2.0,
            group_gap: 5.0,
            swatch: 16.0,
            handle_size: 8.0,
            shadow_blur: 22.0,
            shadow_y: 6.0,
            disabled: 0.35,
            tip_delay: 450,
            anim_fast: 90,
            anim: 160,
        }
    }
}

struct Metric {
    key: &'static str,
    max: f64,
    get: fn(&Metrics) -> f64,
    set: fn(&mut Metrics, f64),
}

const fn metric(key: &'static str, get: fn(&Metrics) -> f64, set: fn(&mut Metrics, f64)) -> Metric {
    Metric {
        key,
        max: 10_000.0,
        get,
        set,
    }
}

const METRIC_TABLE: [Metric; 21] = [
    metric("size", |m| m.size, |m, v| m.size = v),
    metric("sizeSm", |m| m.size_sm, |m, v| m.size_sm = v),
    metric("pad", |m| m.pad, |m, v| m.pad = v),
    metric("radiusSm", |m| m.radius_sm, |m, v| m.radius_sm = v),
    metric("radius", |m| m.radius, |m, v| m.radius = v),
    metric("radiusLg", |m| m.radius_lg, |m, v| m.radius_lg = v),
    metric("barRadius", |m| m.bar_radius, |m, v| m.bar_radius = v),
    metric("barPad", |m| m.bar_pad, |m, v| m.bar_pad = v),
    metric("btn", |m| m.btn, |m, v| m.btn = v),
    metric("btnRadius", |m| m.btn_radius, |m, v| m.btn_radius = v),
    metric("icon", |m| m.icon, |m, v| m.icon = v),
    metric("gap", |m| m.gap, |m, v| m.gap = v),
    metric("groupGap", |m| m.group_gap, |m, v| m.group_gap = v),
    metric("swatch", |m| m.swatch, |m, v| m.swatch = v),
    metric("handleSize", |m| m.handle_size, |m, v| m.handle_size = v),
    metric("shadowBlur", |m| m.shadow_blur, |m, v| m.shadow_blur = v),
    metric("shadowY", |m| m.shadow_y, |m, v| m.shadow_y = v),
    Metric {
        key: "disabled",
        max: 1.0,
        get: |m| m.disabled,
        set: |m, v| m.disabled = v,
    },
    metric(
        "tipDelay",
        |m| f64::from(m.tip_delay),
        |m, v| m.tip_delay = v.round() as u32,
    ),
    metric(
        "animFast",
        |m| f64::from(m.anim_fast),
        |m, v| m.anim_fast = v.round() as u32,
    ),
    metric(
        "anim",
        |m| f64::from(m.anim),
        |m, v| m.anim = v.round() as u32,
    ),
];

pub fn metrics() -> impl Iterator<Item = &'static str> {
    METRIC_TABLE.iter().map(|m| m.key)
}

pub const UNUSED: [&str; 3] = ["pad", "ring", "warm"];

pub const FONTS: [&str; 2] = ["family", "mono"];

pub const LISTS: [&str; 2] = ["inks", "strokes"];

const FAMILY: &str = "Inter";
const MONO: &str = "JetBrains Mono";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Colour,
    Metric,
    Font,
    Inks,
    Strokes,
}

impl Slot {
    pub fn of(key: &str) -> Option<Slot> {
        match key {
            "inks" => Some(Slot::Inks),
            "strokes" => Some(Slot::Strokes),
            k if FONTS.contains(&k) => Some(Slot::Font),
            k if metrics().any(|m| m == k) => Some(Slot::Metric),
            k if colours().any(|c| c == k) => Some(Slot::Colour),
            _ => None,
        }
    }

    pub fn expects(self, key: &str) -> &'static str {
        match self {
            Slot::Colour => "a colour like \"#RRGGBB\" or \"#AARRGGBB\"",
            Slot::Metric if key == "disabled" => "a number from 0 to 1",
            Slot::Metric => "a number from 0 to 10000",
            Slot::Font => "a font name",
            Slot::Inks => "a list of colours",
            Slot::Strokes => "a list of sizes above 0, up to 64",
        }
    }
}

pub fn colours() -> impl Iterator<Item = &'static str> {
    DARK.iter().map(|t| t.0)
}

pub fn palette(dark: bool) -> &'static [(&'static str, &'static str)] {
    if dark { DARK } else { LIGHT }
}

pub fn common_keys() -> Vec<&'static str> {
    FONTS
        .into_iter()
        .chain(LISTS)
        .chain(metrics())
        .chain(colours())
        .collect()
}

pub fn common_defaults() -> Vec<(&'static str, toml::Value)> {
    use toml::Value as V;
    let m = Metrics::default();
    let number = |v: f64| {
        if v.fract() == 0.0 {
            V::Integer(v as i64)
        } else {
            V::Float(v)
        }
    };
    let mut out = vec![
        ("family", V::String(FAMILY.into())),
        ("mono", V::String(MONO.into())),
        (
            "inks",
            V::Array(INKS.iter().map(|c| V::String((*c).into())).collect()),
        ),
        (
            "strokes",
            V::Array(STROKES.iter().map(|s| number(*s)).collect()),
        ),
    ];
    for key in metrics() {
        if !UNUSED.contains(&key)
            && let Some(v) = m.get(key)
        {
            out.push((key, number(v)));
        }
    }
    out
}

impl Metrics {
    pub fn get(&self, key: &str) -> Option<f64> {
        METRIC_TABLE
            .iter()
            .find(|m| m.key == key)
            .map(|m| (m.get)(self))
    }

    pub fn set(&mut self, key: &str, v: f64) -> bool {
        if !v.is_finite() || !(0.0..=10_000.0).contains(&v) {
            return false;
        }
        match METRIC_TABLE.iter().find(|m| m.key == key) {
            Some(m) if v <= m.max => {
                (m.set)(self, v);
                true
            }
            _ => false,
        }
    }
}

fn number(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Integer(i) => Some(*i as f64),
        toml::Value::Float(f) => Some(*f),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    tokens: BTreeMap<String, Color>,
    pub inks: Vec<Color>,
    pub strokes: Vec<f64>,
    pub family: String,
    pub mono: String,
    pub m: Metrics,
    pub ignored: Vec<String>,
}

impl Theme {
    pub fn resolve(config: &Config, system_dark: bool) -> Theme {
        let forced = std::env::var("SCREEPY_APPEARANCE").ok();
        Self::resolve_with(config, system_dark, forced.as_deref())
    }

    pub fn is_dark(appearance: Appearance, system_dark: bool, forced: Option<&str>) -> bool {
        match (forced.map(str::trim), appearance) {
            (Some("light"), _) => false,
            (Some("dark"), _) => true,
            (_, Appearance::Light) => false,
            (_, Appearance::Dark) => true,
            (_, Appearance::Auto) => system_dark,
        }
    }

    pub fn resolve_with(config: &Config, system_dark: bool, forced: Option<&str>) -> Theme {
        let dark = Self::is_dark(config.appearance, system_dark, forced);
        let mut tokens: BTreeMap<String, Color> = BTreeMap::new();
        for (k, v) in if dark { DARK } else { LIGHT } {
            if let Some(c) = Color::parse(v) {
                tokens.insert((*k).to_owned(), c);
            }
        }
        let mut theme = Theme {
            dark,
            tokens,
            inks: INKS.iter().filter_map(|c| Color::parse(c)).collect(),
            strokes: STROKES.to_vec(),
            family: FAMILY.into(),
            mono: MONO.into(),
            m: Metrics::default(),
            ignored: Vec::new(),
        };
        let o = &config.theme;
        for (k, v) in &o.common {
            if !theme.apply(k, v) {
                theme.ignored.push(k.clone());
            }
        }
        let (name, per) = if dark {
            ("dark", &o.dark)
        } else {
            ("light", &o.light)
        };
        for (k, v) in per {
            if !theme.set_colour(k, v) {
                theme.ignored.push(format!("{name}.{k}"));
            }
        }
        theme
    }

    pub fn accepts(key: &str, value: &toml::Value) -> bool {
        Self::resolve_with(&Config::default(), true, None).apply(key, value)
    }

    pub fn accepts_colour(key: &str, value: &str) -> bool {
        Self::resolve_with(&Config::default(), true, None).set_colour(key, value)
    }

    fn set_colour(&mut self, key: &str, value: &str) -> bool {
        match (self.tokens.get_mut(key), Color::parse(value)) {
            (Some(slot), Some(c)) => {
                *slot = c;
                true
            }
            _ => false,
        }
    }

    fn apply(&mut self, key: &str, value: &toml::Value) -> bool {
        use toml::Value as V;
        match (key, value) {
            ("family" | "mono", V::String(s)) if !s.trim().is_empty() => {
                let s = s.trim().replace(['"', '\\', ';', '{', '}'], "");
                if key == "family" {
                    self.family = s;
                } else {
                    self.mono = s;
                }
                true
            }
            ("inks", V::Array(list)) => {
                let inks: Option<Vec<Color>> = list
                    .iter()
                    .map(|v| v.as_str().and_then(Color::parse))
                    .collect();
                match inks {
                    Some(inks) if !inks.is_empty() => {
                        self.inks = inks;
                        true
                    }
                    _ => false,
                }
            }
            ("strokes", V::Array(list)) => {
                let strokes: Option<Vec<f64>> = list
                    .iter()
                    .map(|v| number(v).filter(|n| *n > 0.0 && *n <= 64.0))
                    .collect();
                match strokes {
                    Some(strokes) if !strokes.is_empty() => {
                        self.strokes = strokes;
                        true
                    }
                    _ => false,
                }
            }
            (k, V::String(s)) => self.set_colour(k, s),
            (k, v) => number(v).is_some_and(|n| self.m.set(k, n)),
        }
    }

    pub fn c(&self, name: &str) -> Color {
        self.tokens.get(name).copied().unwrap_or(Color {
            r: 1.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        })
    }

    pub fn rgba(&self, name: &str) -> gdk::RGBA {
        self.c(name).rgba()
    }

    pub fn css(&self) -> String {
        let mut s = String::new();
        for (k, v) in &self.tokens {
            s.push_str(&format!("@define-color {k} {};\n", v.css()));
        }
        let m = &self.m;
        s.push_str(&format!(
            r#"
.screepy, .screepy label {{ font-family: "{family}", sans-serif; font-size: {size}px; }}
window.screepy {{ background: transparent; }}
.screepy .toolbar {{
  background-color: @bar; border: 1px solid @barEdge; border-radius: {bar_radius}px;
  padding: {bar_pad}px; box-shadow: 0 {shadow_y}px {shadow_blur}px -2px @shadow;
}}
.screepy .toolbar.flat {{ box-shadow: none; }}
.screepy .group {{ border-spacing: {gap}px; }}
.screepy .group-sep {{ background-color: @sep; min-width: 1px; min-height: 1px; margin: 0 {group_gap}px; }}
.screepy .toolbar.vertical .group-sep {{ margin: {group_gap}px 0; }}
.screepy button.tool {{
  min-width: {btn}px; min-height: {btn}px; padding: 0; margin: 0; border: none; border-radius: {btn_radius}px;
  background: transparent; box-shadow: none; color: @text; outline: none;
  transition: background-color {fast}ms ease-out, transform {fast}ms ease-out;
}}
.screepy button.tool.labelled {{ padding: 0 9px; }}
.screepy button.tool label {{ font-weight: 500; }}
.screepy button.tool.mode {{ padding: 0 13px; }}
.screepy button.tool.mode label {{ font-size: {mode_size}px; font-weight: 600; }}
.screepy button.tool:hover {{ background-color: @hover; color: @bright; }}
.screepy button.tool:active {{ background-color: @press; transform: scale(0.94); }}
.screepy button.tool.active {{ background-color: @active; color: @activeText; }}
.screepy button.tool.accent {{ color: @accent; }}
.screepy button.tool.danger:hover {{ color: @hot; }}
.screepy button.tool:disabled {{ opacity: {disabled}; }}
.screepy .pill {{
  background-color: @pill; color: @pillText; border-radius: 11px; min-height: 22px; padding: 0 8px;
  font-size: {size_sm}px; font-weight: 600;
}}
.screepy .panel {{
  background-color: @raised; border: 1px solid @edge; border-radius: {radius_lg}px;
  box-shadow: 0 {shadow_y}px {shadow_blur}px -2px @shadow;
}}
tooltip, tooltip.background {{ background: none; border: none; border-radius: 0; box-shadow: none; outline: none; padding: 0; margin: 0; }}
.screepy-tip {{ background-color: @tipBg; color: @tipText; border-radius: {radius}px; border: 1px solid @tipEdge; padding: 4px 8px; }}
.screepy-tip label {{ font-size: {tip_size}px; font-weight: 500; color: @tipText; }}
.screepy-tip .keycap {{
  border: 1px solid alpha(@tipKey, 0.45); border-radius: {radius_sm}px; color: @tipKey;
  font-size: {key_size}px; font-weight: 600; padding: 0 4px; min-width: 8px; min-height: 14px;
}}
"#,
            family = self.family,
            size = m.size,
            size_sm = m.size_sm,
            bar_radius = m.bar_radius,
            bar_pad = m.bar_pad,
            shadow_y = m.shadow_y,
            shadow_blur = m.shadow_blur,
            gap = m.gap,
            group_gap = m.group_gap,
            btn = m.btn,
            btn_radius = m.btn_radius,
            fast = m.anim_fast,
            disabled = m.disabled,
            radius = m.radius,
            radius_lg = m.radius_lg,
            radius_sm = m.radius_sm,
            tip_size = m.size_sm + 1.0,
            mode_size = m.size + 1.5,
            key_size = m.size_sm - 1.0,
        ));
        s
    }
}

// ---- css provider

pub const PRIORITY: u32 = gtk4::STYLE_PROVIDER_PRIORITY_USER + 1;

thread_local! {
    static PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
}

pub fn install(theme: &Theme) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    PROVIDER.with(|p| {
        let mut p = p.borrow_mut();
        let provider = p.get_or_insert_with(|| {
            let provider = gtk4::CssProvider::new();
            gtk4::style_context_add_provider_for_display(&display, &provider, PRIORITY);
            provider
        });
        provider.load_from_string(&theme.css());
    });
}

// ---- system colour scheme

fn scheme_is_dark(v: &glib::Variant) -> Option<bool> {
    let mut v = v.clone();
    while v.is_type(glib::VariantTy::VARIANT) {
        v = v.as_variant()?;
    }
    v.get::<u32>().map(|n| n != 2)
}

pub fn gnome_scheme_is_dark(value: &str) -> bool {
    value.trim().trim_matches('\'') != "prefer-light"
}

thread_local! {
    static WATCHERS: RefCell<Vec<glib::Object>> = const { RefCell::new(Vec::new()) };
    static SUBSCRIPTION: RefCell<Option<gio::SignalSubscription>> = const { RefCell::new(None) };
}

fn keep(obj: impl IsA<glib::Object>) {
    WATCHERS.with(|w| w.borrow_mut().push(obj.upcast()));
}

fn watch_gsettings(on_change: Rc<dyn Fn(bool)>) {
    let Some(schema) = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup("org.gnome.desktop.interface", true))
    else {
        return;
    };
    if !schema.has_key("color-scheme") {
        return;
    }
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
    on_change(gnome_scheme_is_dark(&settings.string("color-scheme")));
    settings.connect_changed(Some("color-scheme"), move |s, key| {
        on_change(gnome_scheme_is_dark(&s.string(key)));
    });
    keep(settings);
}

pub fn watch_system<F: Fn(bool) + 'static>(on_change: F) {
    let on_change: Rc<dyn Fn(bool)> = Rc::new(on_change);
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        watch_gsettings(on_change);
        return;
    };
    let first = on_change.clone();
    bus.call(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
        "ReadOne",
        Some(&("org.freedesktop.appearance", "color-scheme").to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
        move |res| match res
            .ok()
            .and_then(|v| v.try_child_value(0))
            .and_then(|v| scheme_is_dark(&v))
        {
            Some(dark) => first(dark),
            None => watch_gsettings(first),
        },
    );
    let sub = bus.subscribe_to_signal(
        Some("org.freedesktop.portal.Desktop"),
        Some("org.freedesktop.portal.Settings"),
        Some("SettingChanged"),
        Some("/org/freedesktop/portal/desktop"),
        Some("org.freedesktop.appearance"),
        gio::DBusSignalFlags::NONE,
        move |sig| {
            let params = sig.parameters;
            let key = params.try_child_value(1).and_then(|v| v.get::<String>());
            if key.as_deref() == Some("color-scheme")
                && let Some(dark) = params.try_child_value(2).and_then(|v| scheme_is_dark(&v))
            {
                on_change(dark);
            }
        },
    );
    SUBSCRIPTION.with(|s| s.replace(Some(sub)));
    keep(bus);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qt_colours() {
        assert_eq!(
            Color::parse("#FF0000"),
            Some(Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0
            })
        );
        let c = Color::parse("#80000000").unwrap();
        assert!((c.a - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(Color::parse("red"), None);
        assert_eq!(Color::parse("#12345"), None);
    }

    #[test]
    fn overrides_apply_per_appearance() {
        let mut cfg = Config {
            appearance: Appearance::Light,
            ..Default::default()
        };
        cfg.theme.common.insert("accent".into(), "#112233".into());
        cfg.theme.common.insert("frame".into(), "#000000".into());
        cfg.theme.light.insert("frame".into(), "#445566".into());
        cfg.theme.dark.insert("frame".into(), "#778899".into());
        cfg.theme.common.insert("bogus".into(), "#000000".into());
        let t = Theme::resolve_with(&cfg, true, None);
        assert!(!t.dark);
        assert_eq!(t.c("accent").hex(), "#112233");
        assert_eq!(t.c("frame").hex(), "#445566");
        assert_eq!(t.c("ground").hex(), "#EEF1F5");
        assert_eq!(t.ignored, ["bogus"]);
        cfg.appearance = Appearance::Dark;
        let t = Theme::resolve_with(&cfg, false, None);
        assert_eq!(t.c("frame").hex(), "#778899");
        assert_eq!(t.c("ground").hex(), "#0D1117");
    }

    #[test]
    fn appearance_resolution_order() {
        assert!(Theme::is_dark(Appearance::Auto, true, None));
        assert!(!Theme::is_dark(Appearance::Auto, false, None));
        assert!(Theme::is_dark(Appearance::Dark, false, None));
        assert!(!Theme::is_dark(Appearance::Light, true, None));
        assert!(!Theme::is_dark(Appearance::Dark, true, Some("light")));
        assert!(Theme::is_dark(Appearance::Light, false, Some("dark")));
        assert!(!Theme::is_dark(Appearance::Light, true, Some("sepia")));
        assert!(gnome_scheme_is_dark("'prefer-dark'"));
        assert!(gnome_scheme_is_dark("default"));
        assert!(!gnome_scheme_is_dark("'prefer-light'"));
    }

    #[test]
    fn non_colour_overrides() {
        let cfg = Config::parse(
            r##"
[theme]
family = "Iosevka"
radius = 4
disabled = 0.5
tipDelay = 300.4
inks = ["#FF0000", "#00FF00"]
strokes = [1, 3.5]
size = "big"
handleSize = -2
[theme.light]
nope = "#000000"
"##,
        )
        .unwrap();
        let t = Theme::resolve_with(&cfg, true, Some("light"));
        assert_eq!(t.family, "Iosevka");
        assert_eq!(t.m.radius, 4.0);
        assert_eq!(t.m.disabled, 0.5);
        assert_eq!(t.m.tip_delay, 300);
        assert_eq!(t.inks.len(), 2);
        assert_eq!(t.inks[1].hex(), "#00FF00");
        assert_eq!(t.strokes, [1.0, 3.5]);
        assert_eq!(t.m.size, 12.0);
        assert_eq!(t.m.handle_size, 8.0);
        assert_eq!(t.ignored, ["handleSize", "size", "light.nope"]);
        assert!(t.css().contains("font-family: \"Iosevka\""));
    }

    #[test]
    fn defaults_match_design() {
        let t = Theme::resolve_with(&Config::default(), true, None);
        assert!(t.dark);
        assert_eq!(t.c("accent").hex(), "#5FB3C8");
        assert_eq!(t.inks.len(), 7);
        assert_eq!(t.strokes, STROKES);
        assert_eq!((t.m.btn, t.m.icon, t.m.tip_delay), (30.0, 18.0, 450));
        assert!(t.ignored.is_empty());
        let css = t.css();
        assert!(css.contains("@define-color accent"));
        assert!(css.contains("@define-color barEdge"));
    }

    #[test]
    fn key_lists_match_what_is_applied() {
        for key in metrics() {
            let mut m = Metrics::default();
            assert!(m.set(key, 0.5), "{key}");
            let got = m.get(key).unwrap();
            assert!(got == 0.5 || got == 1.0, "{key}");
            assert_eq!(Slot::of(key), Some(Slot::Metric));
            let plain = Metrics::default();
            for other in metrics().filter(|o| *o != key) {
                assert_eq!(m.get(other), plain.get(other), "{key} also changes {other}");
            }
            assert!(!m.set(key, 10_000.5) && !m.set(key, -1.0) && !m.set(key, f64::NAN));
        }
        let mut m = Metrics::default();
        assert!(!m.set("nope", 1.0));
        assert_eq!(m.get("nope"), None);
        let keys = common_keys();
        let mut unique = keys.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), keys.len());
        assert_eq!(keys.len(), 2 + 2 + METRIC_TABLE.len() + DARK.len());
        for key in &keys {
            assert!(Slot::of(key).is_some(), "{key}");
        }
        assert_eq!(Slot::of("bogus"), None);
        assert!(UNUSED.iter().all(|k| Slot::of(k).is_some()));
    }

    #[test]
    fn defaults_are_accepted_and_change_nothing() {
        let plain = Theme::resolve_with(&Config::default(), true, None);
        let mut cfg = Config::default();
        for (key, value) in common_defaults() {
            assert!(Theme::accepts(key, &value), "{key}");
            cfg.theme.common.insert(key.into(), value);
        }
        for dark in [true, false] {
            for (key, value) in palette(dark) {
                assert!(Theme::accepts_colour(key, value), "{key}");
                assert!(Theme::accepts(key, &toml::Value::String((*value).into())));
            }
        }
        let themed = Theme::resolve_with(&cfg, true, None);
        assert!(themed.ignored.is_empty());
        assert_eq!(themed.css(), plain.css());
        assert_eq!(themed.strokes, plain.strokes);
        assert_eq!(themed.inks.len(), plain.inks.len());
        assert_eq!(
            common_defaults().len(),
            common_keys().len()
                - DARK.len()
                - UNUSED
                    .iter()
                    .filter(|k| metrics().any(|m| m == **k))
                    .count()
        );
        assert!(!Theme::accepts("size", &toml::Value::String("big".into())));
        assert!(!Theme::accepts("bogus", &toml::Value::Integer(1)));
        assert!(!Theme::accepts_colour("accent", "teal"));
        assert!(!Theme::accepts_colour("bogus", "#000000"));
    }

    #[test]
    fn palettes_cover_same_tokens() {
        let a: Vec<_> = DARK.iter().map(|t| t.0).collect();
        let b: Vec<_> = LIGHT.iter().map(|t| t.0).collect();
        assert_eq!(a, b);
        assert!(DARK.iter().all(|(_, v)| Color::parse(v).is_some()));
        assert!(LIGHT.iter().all(|(_, v)| Color::parse(v).is_some()));
    }
}
