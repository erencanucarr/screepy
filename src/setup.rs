use std::path::{Path, PathBuf};

use clap::ValueEnum;

pub const BINDINGS: [(&str, &str); 7] = [
    ("Print", "screepy open"),
    ("Shift+Print", "screepy screen"),
    ("Ctrl+Print", "screepy record"),
    ("Ctrl+Shift+Print", "screepy gif"),
    ("Alt+Print", "screepy scroll"),
    ("Super+Shift+T", "screepy text"),
    ("Super+Shift+Q", "screepy qr"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Target {
    Hyprland,
    HyprlandLua,
    Sway,
    Niri,
    River,
    Cosmic,
    Kde,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Detect,
    Only(Target),
    All,
}

pub struct Snippet {
    pub name: &'static str,
    pub place: &'static str,
    pub note: Option<&'static str>,
    pub text: &'static str,
}

// ---- snippets

pub const HYPRLAND: &str = "bind = , Print, exec, screepy open
bind = SHIFT, Print, exec, screepy screen
bind = SUPER, Print, exec, screepy open --mode window
bind = CTRL, Print, exec, screepy record
bind = CTRL SHIFT, Print, exec, screepy gif
bind = ALT, Print, exec, screepy scroll
bind = SUPER SHIFT, T, exec, screepy text
bind = SUPER SHIFT, Q, exec, screepy qr

layerrule = noanim, ^screepy";

pub const HYPRLAND_LUA: &str =
    "local function shot(cmd) return hl.dsp.exec_cmd(\"screepy \" .. cmd) end

hl.bind(\"Print\", shot(\"open\"))
hl.bind(\"SHIFT + Print\", shot(\"screen\"))
hl.bind(\"SUPER + Print\", shot(\"open --mode window\"))
hl.bind(\"CTRL + Print\", shot(\"record\"))
hl.bind(\"CTRL + SHIFT + Print\", shot(\"gif\"))
hl.bind(\"ALT + Print\", shot(\"scroll\"))
hl.bind(\"SUPER + SHIFT + T\", shot(\"text\"))
hl.bind(\"SUPER + SHIFT + Q\", shot(\"qr\"))

hl.layer_rule({ name = \"screepy\", match = { namespace = \"^screepy\" }, no_anim = true })";

pub const SWAY: &str = "bindsym Print exec screepy open
bindsym Shift+Print exec screepy screen
bindsym Mod4+Print exec screepy open --mode window
bindsym Ctrl+Print exec screepy record
bindsym Ctrl+Shift+Print exec screepy gif
bindsym Alt+Print exec screepy scroll
bindsym Mod4+Shift+t exec screepy text
bindsym Mod4+Shift+q exec screepy qr";

pub const NIRI: &str = "binds {
    Print { spawn \"screepy\" \"open\"; }
    Shift+Print { spawn \"screepy\" \"screen\"; }
    Ctrl+Print { spawn \"screepy\" \"record\"; }
    Ctrl+Shift+Print { spawn \"screepy\" \"gif\"; }
    Alt+Print { spawn \"screepy\" \"scroll\"; }
    Super+Shift+T { spawn \"screepy\" \"text\"; }
    Super+Shift+Q { spawn \"screepy\" \"qr\"; }
}";

pub const RIVER: &str = "riverctl map normal None Print spawn \"screepy open\"
riverctl map normal Shift Print spawn \"screepy screen\"
riverctl map normal Control Print spawn \"screepy record\"
riverctl map normal Control+Shift Print spawn \"screepy gif\"
riverctl map normal Alt Print spawn \"screepy scroll\"
riverctl map normal Super+Shift T spawn \"screepy text\"
riverctl map normal Super+Shift Q spawn \"screepy qr\"";

pub const COSMIC: &str =
    "1. Open COSMIC Settings > Input devices > Keyboard > Keyboard shortcuts > Custom shortcuts.
2. For each row below choose \"Add shortcut\", enter a name and the command, then type the keys.
3. Print is already used by \"Take a screenshot\"; choose \"Replace\" when asked.

   Print              screepy open
   Shift+Print        screepy screen
   Ctrl+Print         screepy record
   Ctrl+Shift+Print   screepy gif
   Alt+Print          screepy scroll
   Super+Shift+T      screepy text
   Super+Shift+Q      screepy qr";

pub const KDE: &str =
    "1. Installed from a package, screepy's desktop file adds these under \"screepy\"
   (Plasma 6.1 or newer). If they are missing, run kbuildsycoca6 or log in again.
2. Spectacle already uses Print, Shift+Print and Meta+Print.
   Plasma 6.7 or newer: the keys show on screepy but still open Spectacle;
   clear them under \"Spectacle\".
   Plasma 6.1 to 6.6: these three have no key on screepy; set them there and
   choose \"Reassign\".
3. Plasma 6.0, a tarball or a source build: copy packaging/screepy.desktop to
   ~/.local/share/applications, set its Exec= lines to the full path of your
   screepy binary and run kbuildsycoca6; or add the commands below with
   \"Add New\" > \"Command or Script\".

   Print              screepy open
   Shift+Print        screepy screen
   Meta+Print         screepy open --mode window
   Ctrl+Print         screepy record
   Ctrl+Shift+Print   screepy gif
   Alt+Print          screepy scroll
   Meta+Shift+T       screepy text
   Meta+Shift+Q       screepy qr";

pub const ALL: [Target; 7] = [
    Target::Hyprland,
    Target::HyprlandLua,
    Target::Sway,
    Target::Niri,
    Target::River,
    Target::Cosmic,
    Target::Kde,
];

pub fn snippet(target: Target) -> Snippet {
    match target {
        Target::Hyprland => Snippet {
            name: "Hyprland",
            place: "~/.config/hypr/hyprland.conf",
            note: None,
            text: HYPRLAND,
        },
        Target::HyprlandLua => Snippet {
            name: "Hyprland (Lua config)",
            place: "~/.config/hypr/hyprland.lua",
            note: None,
            text: HYPRLAND_LUA,
        },
        Target::Sway => Snippet {
            name: "Sway",
            place: "~/.config/sway/config",
            note: None,
            text: SWAY,
        },
        Target::Niri => Snippet {
            name: "niri",
            place: "~/.config/niri/config.kdl",
            note: Some(
                "Merge the lines into your existing binds block and remove niri's default \
Print, Ctrl+Print and Alt+Print screenshot binds.",
            ),
            text: NIRI,
        },
        Target::River => Snippet {
            name: "river",
            place: "~/.config/river/init",
            note: Some(
                "riverctl is river 0.3 and river-classic; on river 0.4 and later bind the \
commands in your window manager.",
            ),
            text: RIVER,
        },
        Target::Cosmic => Snippet {
            name: "COSMIC",
            place: "COSMIC Settings",
            note: None,
            text: COSMIC,
        },
        Target::Kde => Snippet {
            name: "KDE Plasma",
            place: "System Settings > Keyboard > Shortcuts",
            note: None,
            text: KDE,
        },
    }
}

// ---- detection

pub fn detect(env: &dyn Fn(&str) -> Option<String>) -> Option<Target> {
    let set = |key: &str| env(key).is_some_and(|v| !v.is_empty());
    if set("HYPRLAND_INSTANCE_SIGNATURE") {
        return Some(Target::Hyprland);
    }
    if set("SWAYSOCK") {
        return Some(Target::Sway);
    }
    if set("NIRI_SOCKET") {
        return Some(Target::Niri);
    }
    let desktop = env("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase();
    if desktop.contains("river") {
        return Some(Target::River);
    }
    if desktop.contains("cosmic") {
        return Some(Target::Cosmic);
    }
    if desktop.split(':').any(|d| d == "kde") || set("KDE_FULL_SESSION") {
        return Some(Target::Kde);
    }
    None
}

pub fn config_home(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    match env("XDG_CONFIG_HOME").filter(|v| v.starts_with('/')) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => env("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| Path::new(&home).join(".config")),
    }
}

pub fn hyprland_flavour(
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Target {
    match config_home(env) {
        Some(dir) if exists(&dir.join("hypr").join("hyprland.lua")) => Target::HyprlandLua,
        _ => Target::Hyprland,
    }
}

// ---- output

fn section(out: &mut String, target: Target) {
    let s = snippet(target);
    out.push_str(&format!("==> {} ({})\n", s.name, s.place));
    if let Some(note) = s.note {
        out.push_str(note);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(s.text);
    out.push_str("\n\n");
}

fn intro(target: Target) -> String {
    let s = snippet(target);
    let into = match target {
        Target::Cosmic => format!("Add these custom shortcuts in {}:", s.place),
        Target::Kde => format!("See or change these shortcuts in {}:", s.place),
        _ => format!("Paste this into {}:", s.place),
    };
    let mut out = format!("{into}\n");
    if let Some(note) = s.note {
        out.push_str(note);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(s.text);
    out.push('\n');
    out
}

const BIND_NOTE: &str = "screepy binds no keys itself; add these bindings to your compositor.";
const KDE_NOTE: &str =
    "screepy binds no keys itself; Plasma reads them from screepy's desktop file.";

fn bind_note(target: Target) -> &'static str {
    match target {
        Target::Kde => KDE_NOTE,
        _ => BIND_NOTE,
    }
}

fn one(head: &str, target: Target) -> String {
    format!(
        "{head}: {}\n{}\n\n{}",
        snippet(target).name,
        bind_note(target),
        intro(target)
    )
}

pub fn render(
    choice: Choice,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> String {
    let all = |head: &str| {
        let mut out = format!("{head}\n{BIND_NOTE}\n\n");
        for target in ALL {
            section(&mut out, target);
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
        out
    };
    match choice {
        Choice::All => all("Key bindings for every supported compositor."),
        Choice::Only(target) => one("Compositor", target),
        Choice::Detect => match detect(env) {
            Some(Target::Hyprland | Target::HyprlandLua) => {
                one("Detected compositor", hyprland_flavour(env, exists))
            }
            Some(target) => one("Detected compositor", target),
            None => all(
                "Could not detect your compositor (supported: Hyprland, Sway, niri, river, COSMIC, KDE Plasma).",
            ),
        },
    }
}

pub fn run(choice: Choice) -> String {
    render(choice, &|key| std::env::var(key).ok(), &|path| {
        path.exists()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn detects_from_env() {
        type Case<'a> = (&'a [(&'a str, &'a str)], Option<Target>);
        let cases: [Case; 11] = [
            (&[("XDG_CURRENT_DESKTOP", "KDE")], Some(Target::Kde)),
            (&[("KDE_FULL_SESSION", "true")], Some(Target::Kde)),
            (
                &[("XDG_CURRENT_DESKTOP", "KDE"), ("SWAYSOCK", "/s")],
                Some(Target::Sway),
            ),
            (
                &[("HYPRLAND_INSTANCE_SIGNATURE", "abc"), ("SWAYSOCK", "/s")],
                Some(Target::Hyprland),
            ),
            (&[("SWAYSOCK", "/run/sway.sock")], Some(Target::Sway)),
            (&[("NIRI_SOCKET", "/run/niri.sock")], Some(Target::Niri)),
            (&[("XDG_CURRENT_DESKTOP", "river")], Some(Target::River)),
            (&[("XDG_CURRENT_DESKTOP", "COSMIC")], Some(Target::Cosmic)),
            (
                &[("XDG_CURRENT_DESKTOP", "pop:COSMIC")],
                Some(Target::Cosmic),
            ),
            (&[("XDG_CURRENT_DESKTOP", "GNOME")], None),
            (&[("SWAYSOCK", "")], None),
        ];
        for (pairs, want) in cases {
            assert_eq!(detect(&env_of(pairs)), want, "{pairs:?}");
        }
    }

    #[test]
    fn hyprland_lua_when_lua_config_exists() {
        let lua = |path: &Path| path == Path::new("/home/u/.config/hypr/hyprland.lua");
        let none = |_: &Path| false;
        let home = env_of(&[("HOME", "/home/u")]);
        assert_eq!(hyprland_flavour(&home, &lua), Target::HyprlandLua);
        assert_eq!(hyprland_flavour(&home, &none), Target::Hyprland);
        let xdg = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/cfg")]);
        assert_eq!(hyprland_flavour(&xdg, &lua), Target::Hyprland);
        let xdg_lua = |path: &Path| path == Path::new("/cfg/hypr/hyprland.lua");
        assert_eq!(hyprland_flavour(&xdg, &xdg_lua), Target::HyprlandLua);
        let relative = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "cfg")]);
        assert_eq!(hyprland_flavour(&relative, &lua), Target::HyprlandLua);
    }

    #[test]
    fn every_snippet_has_every_command() {
        for target in ALL {
            let s = snippet(target);
            let mut last = 0;
            for (_, command) in BINDINGS {
                let word = command.strip_prefix("screepy ").unwrap();
                let found = [
                    format!("screepy {word}"),
                    format!("\"screepy\" \"{word}\""),
                    format!("shot(\"{word}\")"),
                ]
                .iter()
                .filter_map(|needle| s.text.find(needle.as_str()))
                .min();
                let at = found.unwrap_or_else(|| panic!("{} lacks {command}", s.name));
                assert!(at >= last, "{} has {command} out of order", s.name);
                last = at;
            }
        }
        assert!(HYPRLAND.contains("noanim, ^screepy"));
        assert!(HYPRLAND_LUA.contains("namespace = \"^screepy\""));
    }

    #[test]
    fn renders_detected_forced_and_all() {
        let none = |_: &Path| false;
        let sway = render(Choice::Detect, &env_of(&[("SWAYSOCK", "/s")]), &none);
        assert!(sway.starts_with(&format!("Detected compositor: Sway\n{BIND_NOTE}\n\n")));
        assert!(sway.contains("Paste this into ~/.config/sway/config:"));
        assert!(sway.ends_with(&format!("{SWAY}\n")));
        let lua = render(
            Choice::Detect,
            &env_of(&[("HYPRLAND_INSTANCE_SIGNATURE", "x"), ("HOME", "/h")]),
            &|p: &Path| p.ends_with("hypr/hyprland.lua"),
        );
        assert!(lua.contains("Hyprland (Lua config)"));
        assert!(lua.contains(HYPRLAND_LUA));
        let unknown = render(Choice::Detect, &env_of(&[]), &none);
        assert!(unknown.starts_with("Could not detect"));
        let all = render(Choice::All, &env_of(&[("SWAYSOCK", "/s")]), &none);
        for target in ALL {
            assert!(unknown.contains(snippet(target).text));
            assert!(all.contains(snippet(target).text));
        }
        let kde = render(
            Choice::Detect,
            &env_of(&[("XDG_CURRENT_DESKTOP", "KDE")]),
            &none,
        );
        assert!(kde.starts_with(&format!("Detected compositor: KDE Plasma\n{KDE_NOTE}\n\n")));
        assert!(!kde.contains(BIND_NOTE));
        for word in [
            "6.1",
            "6.7",
            "kbuildsycoca6",
            "Reassign",
            "Command or Script",
        ] {
            assert!(KDE.contains(word), "{word}");
        }
        assert!(KDE.lines().all(|l| l.chars().count() <= 84));
        assert!(unknown.contains(BIND_NOTE) && !unknown.contains(KDE_NOTE));
        for target in ALL {
            let only = render(Choice::Only(target), &env_of(&[]), &none);
            assert_eq!(only.contains(KDE_NOTE), target == Target::Kde);
            assert_eq!(only.contains(BIND_NOTE), target != Target::Kde);
        }
        assert!(kde.contains("See or change these shortcuts in System Settings > Keyboard"));
        assert!(kde.ends_with(&format!("{KDE}\n")));
        let niri = render(Choice::Only(Target::Niri), &env_of(&[]), &none);
        assert!(niri.contains(NIRI));
        assert!(!niri.contains(SWAY));
    }
}
