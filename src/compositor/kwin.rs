use super::{Backend, Compositor, OutputInfo};
use crate::geom::Rect;
use crate::kwin::Window;

pub struct Kwin;

pub fn session(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let set = |key: &str| env(key).is_some_and(|v| !v.is_empty());
    let desktop = env("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase();
    desktop.split(':').any(|d| d == "kde") || set("KDE_FULL_SESSION")
}

pub fn visible_windows(list: &[Window], output: &OutputInfo) -> Vec<Rect> {
    let (right, bottom) = (output.x + output.width, output.y + output.height);
    list.iter()
        .filter(|w| w.shown())
        .filter(|w| w.x < right && w.x + w.w > output.x && w.y < bottom && w.y + w.h > output.y)
        .map(|w| Rect::new(w.x - output.x, w.y - output.y, w.w, w.h))
        .collect()
}

impl Compositor for Kwin {
    fn backend(&self) -> Backend {
        Backend::Kwin
    }

    fn focused_output(&self) -> Option<String> {
        crate::kwin::active_output()
    }

    fn windows(&self, output: &OutputInfo) -> Vec<Rect> {
        match crate::kwin::list() {
            Ok(list) => visible_windows(&list, output),
            Err(e) => {
                crate::log_warn!("window list unavailable ({e:#})");
                Vec::new()
            }
        }
    }

    fn layer_namespace(&self, _name: &'static str) -> &'static str {
        "utility"
    }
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

    fn win(x: f64, y: f64, w: f64, h: f64) -> Window {
        Window {
            id: "{w}".into(),
            x,
            y,
            w,
            h,
            normal: true,
            here: true,
            ..Window::default()
        }
    }

    #[test]
    fn detects_a_plasma_session() {
        assert!(session(&env_of(&[("XDG_CURRENT_DESKTOP", "KDE")])));
        assert!(session(&env_of(&[("XDG_CURRENT_DESKTOP", "plasma:KDE")])));
        assert!(session(&env_of(&[("KDE_FULL_SESSION", "true")])));
        assert!(!session(&env_of(&[("XDG_CURRENT_DESKTOP", "GNOME")])));
        assert!(!session(&env_of(&[("XDG_CURRENT_DESKTOP", "Hyprland")])));
        assert!(!session(&env_of(&[])));
    }

    #[test]
    fn layer_surfaces_are_utility_windows_only_on_kwin() {
        assert_eq!(Kwin.layer_namespace("screepy"), "utility");
        assert_eq!(Kwin.layer_namespace("screepy-pin"), "utility");
        let sway = crate::compositor::sway::Sway::new(std::path::PathBuf::new());
        let others: [&dyn Compositor; 2] = [&crate::compositor::Generic, &sway];
        for other in others {
            assert_eq!(other.layer_namespace("screepy"), "screepy");
            assert_eq!(other.layer_namespace("screepy-pin"), "screepy-pin");
        }
    }

    #[test]
    fn windows_keep_stacking_order_relative_to_the_output() {
        let out = OutputInfo {
            name: "B".into(),
            x: 1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let list = [
            win(2000.0, 100.0, 300.0, 200.0),
            Window {
                normal: false,
                ..win(1920.0, 0.0, 1920.0, 44.0)
            },
            Window {
                minimized: true,
                ..win(1930.0, 40.0, 800.0, 600.0)
            },
            Window {
                here: false,
                ..win(1930.0, 40.0, 800.0, 600.0)
            },
            win(100.0, 100.0, 300.0, 200.0),
            win(1800.0, 50.0, 400.0, 300.0),
        ];
        assert_eq!(
            visible_windows(&list, &out),
            vec![
                Rect::new(80.0, 100.0, 300.0, 200.0),
                Rect::new(-120.0, 50.0, 400.0, 300.0)
            ]
        );
    }
}
