use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gtk4::{gdk, gio, glib, prelude::*};

use crate::compositor::OutputInfo;
use crate::compositor::{self, Compositor};
use crate::config::{self, Config};
use crate::geom::Rect;
use crate::i18n::{self, Strings};
use crate::ipc::{self, Command, Reply};
use crate::pins::Pins;
use crate::record::Recorder;
use crate::result_card::ResultCard;
use crate::scroll::Scroller;
use crate::shot::{Kind, Mode};
use crate::theme::{self, Theme};
use crate::ui::overlay::{Overlay, Shot};
use crate::{capture, clipboard, deliver, notify, ui};

pub const APP_ID: &str = "dev.screepy.Screepy";

#[derive(Clone, Copy, Debug, Default)]
pub struct Prefs {
    pub delay: usize,
    pub audio: bool,
    pub mic: bool,
}

pub struct App {
    pub gtk: gtk4::Application,
    pub config: RefCell<Config>,
    pub theme: RefCell<Theme>,
    pub t: &'static Strings,
    pub compositor: Arc<dyn Compositor>,
    pub prefs: Cell<Prefs>,
    pub card: ResultCard,
    pub pins: Pins,
    pub recorder: Recorder,
    pub scroller: Scroller,
    overlay: RefCell<Option<Overlay>>,
    pending_mode: Cell<Option<Mode>>,
    freezing: Cell<bool>,
    freeze_gen: Cell<u64>,
    system_dark: Cell<bool>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

pub fn current() -> Option<Rc<App>> {
    APP.with(|a| a.borrow().clone())
}

impl App {
    fn new(gtk: gtk4::Application) -> Rc<App> {
        let config = Config::load_noting_unknown();
        let theme = Theme::resolve(&config, true);
        let audio = config.video.audio;
        let mic = config.video.mic;
        Rc::new(App {
            gtk,
            config: RefCell::new(config),
            theme: RefCell::new(theme),
            t: i18n::t(),
            compositor: Arc::from(compositor::detect()),
            prefs: Cell::new(Prefs {
                delay: 0,
                audio,
                mic,
            }),
            card: ResultCard::new(),
            pins: Pins::new(),
            recorder: Recorder::new(),
            scroller: Scroller::new(),
            overlay: RefCell::new(None),
            pending_mode: Cell::new(None),
            freezing: Cell::new(false),
            freeze_gen: Cell::new(0),
            system_dark: Cell::new(true),
        })
    }

    pub fn refresh_theme(&self) {
        let theme = Theme::resolve(&self.config.borrow(), self.system_dark.get());
        theme::install(&theme);
        self.theme.replace(theme);
        if let Some(o) = self.overlay() {
            o.queue_draw();
        }
        self.recorder.restyle(&self.config.borrow());
    }

    pub fn reload_config(&self) -> anyhow::Result<()> {
        let config = Config::try_load_noting_unknown()?;
        let mut prefs = self.prefs.get();
        {
            let old = self.config.borrow();
            if config.video.audio != old.video.audio {
                prefs.audio = config.video.audio;
            }
            if config.video.mic != old.video.mic {
                prefs.mic = config.video.mic;
            }
            if config.delay.choices != old.delay.choices {
                prefs.delay = 0;
            }
        }
        self.prefs.set(prefs);
        self.config.replace(config);
        self.refresh_theme();
        for key in &self.theme.borrow().ignored {
            crate::log_warn!("ignoring theme override {key}");
        }
        Ok(())
    }

    pub fn overlay(&self) -> Option<Overlay> {
        self.overlay.borrow().clone()
    }

    pub(crate) fn overlay_closed(&self, o: &Overlay) {
        let mut slot = self.overlay.borrow_mut();
        if slot.as_ref().is_some_and(|cur| cur.same(o)) {
            *slot = None;
        }
    }

    pub fn focused_monitor(&self) -> Option<gdk::Monitor> {
        self.compositor
            .focused_output()
            .and_then(|n| ui::monitor_named(&n))
            .or_else(|| ui::monitors().into_iter().next())
    }

    pub fn quit(&self) {
        self.teardown();
        ipc::remove_socket();
        self.gtk.quit();
    }

    fn teardown(&self) {
        self.scroller.shutdown();
        self.recorder.shutdown();
    }

    // ---- commands

    pub fn open(self: &Rc<Self>, kind: Kind, mode: Option<Mode>) {
        if self.recorder.busy() {
            self.recorder.stop(self);
            return;
        }
        if self.scroller.busy() {
            self.scroller.finish(self);
            return;
        }
        if let Some(o) = self.overlay() {
            if let Some(mode) = mode {
                o.set_mode(mode);
            }
            return;
        }
        if self.freezing.get() {
            if mode.is_some() {
                self.pending_mode.set(mode);
            }
            return;
        }
        if !self.config.borrow().offers(kind) {
            if let Some(switch) = Config::switch(kind) {
                crate::log_info!("{switch} is false, so the overlay stays closed");
            }
            notify::send(self.t.app, self.t.kind_off(kind), "");
            return;
        }
        let Some(monitor) = self.focused_monitor() else {
            notify::failure(
                self.t.app,
                self.t.failed,
                &anyhow::anyhow!("no monitor found"),
            );
            return;
        };
        let focused = ui::output_info(&monitor);
        let mut monitors = ui::monitors();
        if monitors.is_empty() {
            monitors.push(monitor);
        }
        let infos: Vec<OutputInfo> = monitors.iter().map(ui::output_info).collect();
        let home = infos
            .iter()
            .position(|o| o.name == focused.name)
            .unwrap_or(0);
        self.pending_mode.set(mode);
        self.freezing.set(true);
        let ticket = self.freeze_gen.get();
        let app = self.clone();
        glib::spawn_future_local(async move {
            app.pins.settle().await;
            let comp = app.compositor.clone();
            let outs = infos.clone();
            let job = gio::spawn_blocking(move || {
                let frames = capture::grab_outputs(&outs, &outs[home].name, Some(comp.as_ref()))?;
                let b = capture::bounds(&outs);
                let windows: Vec<Rect> = outs
                    .iter()
                    .flat_map(|o| {
                        comp.windows(o)
                            .into_iter()
                            .map(|w| w.translate(o.x - b.x, o.y - b.y))
                    })
                    .collect();
                anyhow::Ok((frames, windows))
            })
            .await;
            app.freezing.set(false);
            let mode = app.pending_mode.take();
            if app.freeze_gen.get() != ticket {
                return;
            }
            match job {
                Ok(Ok((frames, windows))) => {
                    let shots = infos
                        .into_iter()
                        .zip(monitors)
                        .zip(frames)
                        .map(|((output, monitor), frame)| Shot {
                            output,
                            monitor,
                            frame,
                        })
                        .collect();
                    let o = Overlay::open(&app, kind, shots, home, windows);
                    if let Some(mode) = mode {
                        o.set_mode(mode);
                    }
                    app.overlay.replace(Some(o));
                }
                Ok(Err(e)) => {
                    notify::failure(app.t.app, app.t.failed, &e);
                }
                Err(_) => notify::failure(
                    app.t.app,
                    app.t.failed,
                    &anyhow::anyhow!("the capture thread crashed"),
                ),
            }
        });
    }

    pub fn screen(self: &Rc<Self>, all: bool) {
        if self.overlay.borrow().is_some()
            || self.freezing.get()
            || self.recorder.busy()
            || self.scroller.busy()
        {
            return;
        }
        if all {
            deliver::screen_all(self);
        } else {
            deliver::screen(self);
        }
    }

    pub fn set_capturing(&self, on: bool) {
        self.freezing.set(on);
    }

    pub fn dispatch(self: &Rc<Self>, cmd: Command) -> Reply {
        match cmd {
            Command::Open { kind, mode } => self.open(kind, mode),
            Command::Screen => self.screen(false),
            Command::ScreenAll => self.screen(true),
            Command::Stop => {
                if self.scroller.busy() {
                    self.scroller.finish(self);
                } else {
                    self.recorder.stop(self);
                }
            }
            Command::Cancel => {
                if self.freezing.get() {
                    self.freeze_gen.set(self.freeze_gen.get() + 1);
                }
                self.scroller.cancel(self);
                if let Some(o) = self.overlay() {
                    o.cancel();
                }
            }
            Command::Capture => {
                if let Some(o) = self.overlay() {
                    o.capture_now();
                }
            }
            Command::Mode { mode } => match self.overlay() {
                Some(o) => o.set_mode(mode),
                None if self.freezing.get() => self.pending_mode.set(Some(mode)),
                None => {}
            },
            Command::Pin { path } => {
                if let Err(e) = self.pins.add(self, &path, None) {
                    return Reply::err(e.to_string());
                }
            }
            Command::UnpinAll => self.pins.close_all(self),
            Command::RestoreClipboard => clipboard::restore(),
            Command::Reload => {
                if let Err(e) = self.reload_config() {
                    return Reply::err(format!("{e:#}"));
                }
            }
            Command::Ping => {}
            Command::Quit => self.quit(),
        }
        Reply::ok()
    }
}

fn dispatch(cmd: Command) -> Reply {
    match current() {
        Some(app) => app.dispatch(cmd),
        None => Reply::err("the daemon is starting"),
    }
}

pub fn run_daemon() -> glib::ExitCode {
    let gtk = gtk4::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let failed = Rc::new(Cell::new(false));
    let failed_in = failed.clone();
    gtk.connect_startup(move |g| {
        let app = App::new(g.clone());
        APP.with(|a| a.replace(Some(app.clone())));
        app.refresh_theme();
        let weak = Rc::downgrade(&app);
        theme::watch_system(move |dark| {
            if let Some(app) = weak.upgrade() {
                app.system_dark.set(dark);
                app.refresh_theme();
            }
        });
        let weak = Rc::downgrade(&app);
        config::watch(move || {
            if let Some(app) = weak.upgrade()
                && let Err(e) = app.reload_config()
            {
                crate::log_error!("{e:#}");
                notify::send(app.t.app, app.t.config_invalid, &format!("{e:#}"));
            }
        });
        if let Err(e) = ipc::listen(dispatch) {
            crate::log_error!("{e:#}");
            failed_in.set(true);
            g.quit();
            return;
        }
        crate::log::record(
            crate::log::Level::Info,
            &format!(
                "daemon {} started, {:?} backend",
                env!("CARGO_PKG_VERSION"),
                app.compositor.backend()
            ),
        );
        std::mem::forget(g.hold());
        for sig in [rustix::process::Signal::TERM, rustix::process::Signal::INT] {
            glib_unix::unix_signal_add_local(sig.as_raw(), || {
                if let Some(app) = current() {
                    app.quit();
                }
                glib::ControlFlow::Break
            });
        }
    });
    gtk.connect_activate(|_| {});
    gtk.connect_shutdown(|_| {
        if let Some(app) = APP.with(|a| a.replace(None)) {
            app.teardown();
            crate::log::record(crate::log::Level::Info, "daemon stopped");
        }
        ipc::remove_socket();
    });
    let code = gtk.run_with_args(&[] as &[&str]);
    if failed.get() {
        glib::ExitCode::FAILURE
    } else {
        code
    }
}
