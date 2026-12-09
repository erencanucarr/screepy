use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

use super::{Backend, Compositor, OutputInfo, Parked};
use crate::geom::Rect;

pub struct Hyprland {
    socket: PathBuf,
}

#[derive(Deserialize)]
struct Workspace {
    #[serde(default)]
    id: i64,
}

#[derive(Deserialize)]
struct Monitor {
    name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    #[serde(default = "one")]
    scale: f64,
    #[serde(default)]
    transform: i32,
    #[serde(default)]
    focused: bool,
    #[serde(rename = "activeWorkspace")]
    active_workspace: Option<Workspace>,
    #[serde(rename = "specialWorkspace")]
    special_workspace: Option<Workspace>,
}

fn one() -> f64 {
    1.0
}

#[derive(Deserialize)]
pub(crate) struct Client {
    #[serde(default = "yes")]
    mapped: bool,
    #[serde(default)]
    hidden: bool,
    at: [f64; 2],
    size: [f64; 2],
    workspace: Option<Workspace>,
    #[serde(default)]
    floating: bool,
    #[serde(default)]
    fullscreen: serde_json::Value,
    #[serde(rename = "focusHistoryID", default)]
    focus_history: i64,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct CursorPos {
    x: i32,
    y: i32,
}

impl Monitor {
    fn logical(&self) -> (i32, i32) {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (w, h) = if self.transform % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        (
            (f64::from(w) / s).floor() as i32,
            (f64::from(h) / s).floor() as i32,
        )
    }
}

impl Hyprland {
    pub fn connect() -> Option<Self> {
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
        let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
        let socket = run.join("hypr").join(sig).join(".socket.sock");
        socket.exists().then_some(Self { socket })
    }

    fn request(&self, msg: &str) -> Option<String> {
        let mut s = UnixStream::connect(&self.socket).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        s.write_all(msg.as_bytes()).ok()?;
        let mut out = String::new();
        s.read_to_string(&mut out).ok()?;
        Some(out)
    }

    fn json<T: for<'de> Deserialize<'de>>(&self, what: &str) -> Option<T> {
        serde_json::from_str(&self.request(&format!("j/{what}"))?).ok()
    }

    fn monitors(&self) -> Vec<Monitor> {
        self.json("monitors").unwrap_or_default()
    }

    fn move_cursor(&self, x: i32, y: i32) -> bool {
        let lua = self.request(&format!(
            "dispatch hl.dsp.cursor.move({{ x = {x}, y = {y} }})"
        ));
        if lua.as_deref().map(str::trim) == Some("ok") {
            return true;
        }
        self.request(&format!("dispatch movecursor {x} {y}"))
            .as_deref()
            .map(str::trim)
            == Some("ok")
    }
}

pub(crate) fn rank(c: &Client) -> i32 {
    let full = match &c.fullscreen {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    };
    if full {
        2
    } else if c.floating {
        1
    } else {
        0
    }
}

pub(crate) fn visible_windows(
    clients: Vec<Client>,
    workspaces: &[i64],
    output: &OutputInfo,
) -> Vec<Rect> {
    let mut list: Vec<Client> = clients
        .into_iter()
        .filter(|c| c.mapped && !c.hidden && c.size[0] > 0.0)
        .filter(|c| {
            c.workspace
                .as_ref()
                .is_some_and(|w| workspaces.contains(&w.id))
        })
        .collect();
    list.sort_by(|a, b| {
        rank(b)
            .cmp(&rank(a))
            .then(a.focus_history.cmp(&b.focus_history))
    });
    list.iter()
        .map(|c| Rect::new(c.at[0] - output.x, c.at[1] - output.y, c.size[0], c.size[1]))
        .collect()
}

impl Compositor for Hyprland {
    fn backend(&self) -> Backend {
        Backend::Hyprland
    }

    fn focused_output(&self) -> Option<String> {
        self.monitors()
            .into_iter()
            .find(|m| m.focused)
            .map(|m| m.name)
    }

    fn windows(&self, output: &OutputInfo) -> Vec<Rect> {
        let Some(mon) = self.monitors().into_iter().find(|m| m.name == output.name) else {
            return Vec::new();
        };
        let mut ws: Vec<i64> = Vec::new();
        if let Some(w) = mon.special_workspace.as_ref().filter(|w| w.id != 0) {
            ws.push(w.id);
        }
        if let Some(w) = mon.active_workspace.as_ref() {
            ws.push(w.id);
        }
        let clients: Vec<Client> = self.json("clients").unwrap_or_default();
        visible_windows(clients, &ws, output)
    }

    fn park_pointer(&self, output: &str) -> Option<Parked> {
        let here: CursorPos = self.json("cursorpos")?;
        let monitors = self.monitors();
        let spot = monitors
            .iter()
            .find(|m| m.name != output)
            .or_else(|| monitors.iter().find(|m| m.name == output))?;
        let (w, h) = spot.logical();
        if !self.move_cursor(spot.x + w - 1, spot.y + h - 1) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(30));
        Some(Parked {
            x: here.x,
            y: here.y,
        })
    }

    fn unpark_pointer(&self, parked: Parked) {
        self.move_cursor(parked.x, parked.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_surfaces_keep_their_names() {
        let hyprland = Hyprland {
            socket: PathBuf::new(),
        };
        assert_eq!(hyprland.layer_namespace("screepy"), "screepy");
        assert_eq!(hyprland.layer_namespace("screepy-pin"), "screepy-pin");
    }

    #[test]
    fn windows_sorted_and_relative() {
        let json = r#"[
            {"mapped":true,"hidden":false,"at":[1930,40],"size":[800,600],"workspace":{"id":6},"floating":false,"fullscreen":0,"focusHistoryID":1},
            {"mapped":true,"hidden":false,"at":[2000,100],"size":[300,200],"workspace":{"id":6},"floating":true,"fullscreen":0,"focusHistoryID":3},
            {"mapped":true,"hidden":false,"at":[10,10],"size":[300,200],"workspace":{"id":1},"floating":false,"fullscreen":0,"focusHistoryID":0},
            {"mapped":false,"hidden":false,"at":[1920,0],"size":[10,10],"workspace":{"id":6},"floating":false,"fullscreen":0,"focusHistoryID":0}
        ]"#;
        let clients: Vec<Client> = serde_json::from_str(json).unwrap();
        let out = OutputInfo {
            name: "B".into(),
            x: 1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let wins = visible_windows(clients, &[6], &out);
        assert_eq!(
            wins,
            vec![
                Rect::new(80.0, 100.0, 300.0, 200.0),
                Rect::new(10.0, 40.0, 800.0, 600.0)
            ]
        );
    }

    #[test]
    fn parses_live_monitor_shape() {
        let json = r#"[{"name":"A","x":0,"y":0,"width":1920,"height":1080,"scale":1,"transform":0,"focused":true,
            "activeWorkspace":{"id":1,"name":"1"},"specialWorkspace":{"address":"","type":"","name":""}}]"#;
        let m: Vec<Monitor> = serde_json::from_str(json).unwrap();
        assert!(m[0].focused);
        assert_eq!(m[0].special_workspace.as_ref().map(|w| w.id), Some(0));
    }

    #[test]
    fn monitor_logical_size() {
        let m: Monitor = serde_json::from_str(
            r#"{"name":"A","x":0,"y":0,"width":2560,"height":1440,"scale":1.25,"transform":1}"#,
        )
        .unwrap();
        assert_eq!(m.logical(), (1152, 2048));
    }
}
