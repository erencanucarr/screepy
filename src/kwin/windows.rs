use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use gtk4::gio::prelude::*;
use gtk4::{gio, glib};
use serde::Deserialize;

use super::{SERVICE, bus, drain, owner, pump, serial};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Window {
    pub id: String,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub normal: bool,
    #[serde(default)]
    pub minimized: bool,
    #[serde(default = "yes")]
    pub here: bool,
}

fn yes() -> bool {
    true
}

impl Window {
    pub fn shown(&self) -> bool {
        self.normal && self.here && !self.minimized && self.w > 0.0 && self.h > 0.0
    }
}

const INTERFACE: &str = "dev.screepy.KWin";

const NODE: &str = "<node><interface name=\"dev.screepy.KWin\">\
<method name=\"Windows\"><arg type=\"s\" direction=\"in\"/></method>\
</interface></node>";

const SCRIPT: &str = "var out = [];
var list = workspace.stackingOrder;
var desk = workspace.currentDesktop;
for (var i = list.length - 1; i >= 0; i--) {
    var w = list[i];
    if (w.deleted) continue;
    var here = w.onAllDesktops || w.desktops.length === 0 || w.desktops.indexOf(desk) >= 0;
    out.push({
        id: String(w.internalId),
        app: String(w.desktopFileName || w.resourceClass || \"\"),
        title: String(w.caption || \"\"),
        x: w.x, y: w.y, w: w.width, h: w.height,
        normal: !!(w.normalWindow || w.dialog) && String(w).indexOf(\"LayerShell\") < 0,
        minimized: !!w.minimized,
        here: !!here
    });
}
callDBus(\"@NAME@\", \"@PATH@\", \"dev.screepy.KWin\", \"Windows\", JSON.stringify(out));
";

pub fn script(name: &str, path: &str) -> String {
    SCRIPT.replace("@NAME@", name).replace("@PATH@", path)
}

pub fn parse(json: &str) -> Result<Vec<Window>> {
    serde_json::from_str(json).context("unexpected window list from KWin")
}

fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    params: Option<&glib::Variant>,
) -> Result<glib::Variant> {
    bus.call_sync(
        Some(SERVICE),
        path,
        interface,
        method,
        params,
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
    )
    .map_err(|e| anyhow!("KWin {method} failed: {}", e.message()))
}

fn query(bus: &gio::DBusConnection, ctx: &glib::MainContext) -> Result<String> {
    let me = bus
        .unique_name()
        .ok_or_else(|| anyhow!("no D-Bus name"))?
        .to_string();
    let kwin = owner(bus, SERVICE).ok_or_else(|| anyhow!("KWin is not on the session bus"))?;
    let n = serial();
    let tag = format!("screepy{}_{n}", std::process::id());
    let path = format!("/dev/screepy/KWin/{tag}");
    let info = gio::DBusNodeInfo::for_xml(NODE)
        .ok()
        .and_then(|node| node.lookup_interface(INTERFACE))
        .ok_or_else(|| anyhow!("bad interface description"))?;
    let got: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let sink = got.clone();
    let registration = bus
        .register_object(&path, &info)
        .method_call(move |_, sender, _, _, method, params, invocation| {
            if sender == Some(kwin.as_str())
                && method == "Windows"
                && let Some((json,)) = params.get::<(String,)>()
            {
                sink.replace(Some(json));
            }
            invocation.return_value(None);
        })
        .build()
        .map_err(|e| anyhow!("cannot export the reply object: {}", e.message()))?;

    let file = crate::files::runtime_dir().join(format!("{tag}.js"));
    let run = || -> Result<String> {
        std::fs::write(&file, script(&me, &path))
            .with_context(|| format!("cannot write {}", file.display()))?;
        let loaded = call(
            bus,
            "/Scripting",
            "org.kde.kwin.Scripting",
            "loadScript",
            Some(&(file.to_string_lossy().as_ref(), tag.as_str()).to_variant()),
        )?;
        let id = loaded.get::<(i32,)>().map_or(-1, |(i,)| i);
        if id < 0 {
            bail!("KWin did not load the window list script");
        }
        call(
            bus,
            &format!("/Scripting/Script{id}"),
            "org.kde.kwin.Script",
            "run",
            None,
        )?;
        let deadline = Instant::now() + Duration::from_secs(2);
        if !pump(ctx, deadline, &|| got.borrow().is_some()) {
            bail!("KWin did not answer the window list script");
        }
        got.take().ok_or_else(|| anyhow!("no window list"))
    };
    let result = run();
    let _ = call(
        bus,
        "/Scripting",
        "org.kde.kwin.Scripting",
        "unloadScript",
        Some(&(tag.as_str(),).to_variant()),
    );
    let _ = std::fs::remove_file(&file);
    let _ = bus.unregister_object(registration);
    drain(ctx);
    result
}

pub fn list() -> Result<Vec<Window>> {
    let bus = bus()?;
    let ctx = glib::MainContext::new();
    let json = ctx
        .with_thread_default(|| query(&bus, &ctx))
        .map_err(|_| anyhow!("cannot run a D-Bus loop on this thread"))??;
    parse(&json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_script_output() {
        let json = r#"[
            {"id":"{a}","app":"org.kde.konsole","title":"one","x":10.5,"y":20,"w":300,"h":200,"normal":true,"minimized":false,"here":true},
            {"id":"{b}","app":"","title":"","x":0,"y":0,"w":1920,"h":44,"normal":false,"minimized":false,"here":true},
            {"id":"{c}","x":0,"y":0,"w":10,"h":10,"normal":true,"minimized":true,"here":true},
            {"id":"{d}","x":0,"y":0,"w":10,"h":10,"normal":true,"minimized":false,"here":false}
        ]"#;
        let list = parse(json).unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].app, "org.kde.konsole");
        assert_eq!(list[0].x, 10.5);
        let shown: Vec<&str> = list
            .iter()
            .filter(|w| w.shown())
            .map(|w| w.id.as_str())
            .collect();
        assert_eq!(shown, ["{a}"]);
        assert!(parse("{}").is_err());
    }

    #[test]
    fn script_names_the_caller() {
        let s = script(":1.42", "/dev/screepy/KWin/screepy1_1");
        assert!(s.contains("callDBus(\":1.42\", \"/dev/screepy/KWin/screepy1_1\""));
        assert!(!s.contains('@'));
    }
}
