use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

use anyhow::{Context, Result};
use gtk4::{gio, glib, prelude::*};

use crate::files::file_uri;

fn spawn_detached(cmd: &mut Command) {
    let spawned = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = spawned {
        std::thread::spawn(move || child.wait());
    }
}

pub fn open(path: &Path) {
    spawn_detached(Command::new("xdg-open").arg(file_uri(path)));
}

pub fn reveal(path: &Path) {
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let uri = file_uri(path);
    glib::spawn_future_local(async move {
        let shown = match gio::bus_get_future(gio::BusType::Session).await {
            Ok(bus) => bus
                .call_future(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1",
                    "ShowItems",
                    Some(&(vec![uri], "").to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    2000,
                )
                .await
                .is_ok(),
            Err(_) => false,
        };
        if !shown {
            spawn_detached(Command::new("xdg-open").arg(&dir));
        }
    });
}

pub fn expand_home(raw: &str) -> PathBuf {
    let s = raw.trim();
    match (s.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(s),
    }
}

pub fn copy_to(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::copy(src, dst).with_context(|| format!("cannot write {}", dst.display()))?;
    Ok(())
}

pub fn stem_range(path: &str) -> (usize, usize) {
    let start = path.rfind('/').map_or(0, |i| i + 1);
    let end = match path.rfind('.') {
        Some(dot) if dot > start => dot,
        _ => path.len(),
    };
    let chars = |b: usize| path[..b].chars().count();
    (chars(start), chars(end))
}

// ---- portal file chooser

pub enum Saved {
    To(PathBuf),
    Cancelled,
    Unavailable,
}

pub(crate) fn request_path(unique: &str, token: &str) -> String {
    let sender = unique.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

thread_local! {
    static SERIAL: Cell<u32> = const { Cell::new(0) };
}

pub fn save_dialog<F: FnOnce(Saved) + 'static>(title: &str, suggested: &Path, done: F) {
    let title = title.to_owned();
    let name = suggested
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = suggested.parent().map(Path::to_path_buf);
    glib::spawn_future_local(async move {
        let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await else {
            done(Saved::Unavailable);
            return;
        };
        let Some(unique) = bus.unique_name() else {
            done(Saved::Unavailable);
            return;
        };
        let token = SERIAL.with(|s| {
            s.set(s.get() + 1);
            format!("screepy{}_{}", std::process::id(), s.get())
        });
        let handle = request_path(&unique, &token);
        let done: Rc<RefCell<Option<F>>> = Rc::new(RefCell::new(Some(done)));
        let sub: Rc<RefCell<Option<gio::SignalSubscription>>> = Rc::new(RefCell::new(None));
        let (d, s) = (done.clone(), sub.clone());
        let subscription = bus.subscribe_to_signal(
            Some("org.freedesktop.portal.Desktop"),
            Some("org.freedesktop.portal.Request"),
            Some("Response"),
            Some(&handle),
            None,
            gio::DBusSignalFlags::NONE,
            move |sig| {
                let p = sig.parameters;
                let code = p.try_child_value(0).and_then(|v| v.get::<u32>());
                let path = p
                    .try_child_value(1)
                    .and_then(|v| {
                        glib::VariantDict::new(Some(&v))
                            .lookup_value("uris", Some(glib::VariantTy::STRING_ARRAY))
                    })
                    .and_then(|v| v.get::<Vec<String>>())
                    .and_then(|u| u.into_iter().next())
                    .and_then(|u| gio::File::for_uri(&u).path());
                let result = match (code, path) {
                    (Some(0), Some(p)) => Saved::To(p),
                    _ => Saved::Cancelled,
                };
                if let Some(f) = d.borrow_mut().take() {
                    f(result);
                }
                s.borrow_mut().take();
            },
        );
        sub.replace(Some(subscription));
        let opts = glib::VariantDict::new(None);
        opts.insert_value("handle_token", &token.to_variant());
        opts.insert_value("current_name", &name.to_variant());
        if let Some(dir) = folder {
            let mut bytes = dir.to_string_lossy().into_owned().into_bytes();
            bytes.push(0);
            opts.insert_value("current_folder", &bytes.to_variant());
        }
        let params =
            glib::Variant::tuple_from_iter(["".to_variant(), title.to_variant(), opts.end()]);
        let call = bus
            .call_future(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.FileChooser",
                "SaveFile",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                5000,
            )
            .await;
        if call.is_err() {
            sub.borrow_mut().take();
            if let Some(f) = done.borrow_mut().take() {
                f(Saved::Unavailable);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_handles_follow_portal_rules() {
        assert_eq!(
            request_path(":1.42", "tok"),
            "/org/freedesktop/portal/desktop/request/1_42/tok"
        );
    }

    #[test]
    fn stem_is_selected() {
        assert_eq!(stem_range("/a/shot.png"), (3, 7));
        assert_eq!(stem_range("/a.b/shot"), (5, 9));
        assert_eq!(stem_range("/ç/ğü.png"), (3, 5));
        assert_eq!(stem_range("name.png"), (0, 4));
    }

    #[test]
    fn tilde_expands() {
        if let Some(home) = dirs::home_dir() {
            assert_eq!(expand_home(" ~/x.png "), home.join("x.png"));
        }
        assert_eq!(expand_home("/tmp/x.png"), PathBuf::from("/tmp/x.png"));
    }
}
