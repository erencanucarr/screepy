pub mod child;

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use gtk4::{gio, glib, prelude::*};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use rustix::process::Signal;

use crate::app::{self, App};
use crate::compositor::OutputInfo;
use crate::config::Config;
use crate::geom::{self, PixelRect, Point, Rect};
use crate::i18n::Strings;
use crate::scroll::{place, surface};
use crate::shot::{Area, Kind, ResultKind, ShotResult};
use crate::ui::draw;
use crate::ui::paint::PaintArea;
use crate::ui::widgets::{Tone, ToolButton, Toolbar};
use crate::{capture, clipboard, files, notify, ui};

#[derive(Clone, Debug)]
pub struct RecordRequest {
    pub kind: Kind,
    pub output: OutputInfo,
    pub area: Rect,
    pub crop: PixelRect,
    pub k: f64,
    pub full: bool,
    pub delay: u32,
    pub audio: bool,
}

// ---- command lines

pub fn clock(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn target(req: &RecordRequest) -> Vec<String> {
    if req.full {
        return vec!["-o".into(), req.output.name.clone()];
    }
    let k = if req.k > 0.0 { req.k } else { 1.0 };
    let c = req.crop;
    let x = (req.output.x + f64::from(c.x) / k).round() as i64;
    let y = (req.output.y + f64::from(c.y) / k).round() as i64;
    let w = (f64::from(c.w) / k).round() as i64 & !1;
    let h = (f64::from(c.h) / k).round() as i64 & !1;
    vec!["-g".into(), format!("{x},{y} {w}x{h}")]
}

pub fn wf_args(
    target: &[String],
    fps: u32,
    crf: u32,
    audio: Option<&str>,
    file: &Path,
) -> Vec<String> {
    let mut a = vec!["-y".to_owned()];
    a.extend(target.iter().cloned());
    a.extend(["-r".to_owned(), fps.to_string()]);
    if let Some(sink) = audio {
        a.push("--audio-backend=pipewire".into());
        a.push(format!("--audio={sink}.monitor"));
    }
    a.extend(
        [
            "-c",
            "libx264",
            "-p",
            "preset=veryfast",
            "-p",
            &format!("crf={crf}"),
            "-p",
            "color_range=tv",
            "-x",
            "yuv420p",
            "-f",
        ]
        .map(str::to_owned),
    );
    a.push(file.to_string_lossy().into_owned());
    a
}

pub fn gif_filter(fps: u32, width: u32) -> String {
    format!(
        "fps={fps},scale='min({width},iw)':-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4"
    )
}

/// ffmpeg arguments for the built-in recorder, which pipes raw RGBA frames into ffmpeg.
/// GIFs go through lossless QuickTime RLE, which every ffmpeg build can encode.
pub fn native_args(
    kind: Kind,
    size: (u32, u32),
    fps: u32,
    crf: u32,
    audio: Option<&str>,
    file: &Path,
) -> Vec<String> {
    let mut a: Vec<String> = [
        "-nostdin",
        "-y",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-video_size",
    ]
    .map(str::to_owned)
    .into();
    a.push(format!("{}x{}", size.0, size.1));
    a.extend(["-framerate".to_owned(), fps.to_string()]);
    a.extend(["-i", "pipe:0"].map(str::to_owned));
    let audio = audio.filter(|_| kind != Kind::Gif);
    if let Some(sink) = audio {
        a.extend(["-thread_queue_size", "1024", "-f", "pulse", "-i"].map(str::to_owned));
        a.push(format!("{sink}.monitor"));
    }
    if kind == Kind::Gif {
        a.extend(["-c:v", "qtrle", "-pix_fmt", "rgb24", "-f", "mov"].map(str::to_owned));
    } else {
        a.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf"].map(str::to_owned));
        a.push(crf.to_string());
        a.extend(["-color_range", "tv", "-pix_fmt", "yuv420p"].map(str::to_owned));
        if audio.is_some() {
            a.extend(["-c:a", "aac"].map(str::to_owned));
        }
    }
    a.push(file.to_string_lossy().into_owned());
    a
}

/// The recorded area in pixels of a `w`x`h` frame, with even sides for yuv420p.
pub fn stream_crop(req: &RecordRequest, w: u32, h: u32) -> Option<PixelRect> {
    let (ow, oh) = (req.output.width, req.output.height);
    let area = if req.full {
        Rect::new(0.0, 0.0, ow, oh)
    } else {
        req.area
    };
    let mut c = geom::crop(&area, ow, oh, w, h)?;
    c.w &= !1;
    c.h &= !1;
    (c.w > 0 && c.h > 0).then_some(c)
}

/// wf-recorder needs wlr-screencopy; compositors that only offer ext-image-copy-capture
/// (COSMIC, for one) are recorded by screepy itself.
fn use_native() -> bool {
    match capture::support() {
        Ok(s) => !s.wlr && (s.ext || crate::kwin::present()),
        Err(_) => false,
    }
}

fn ffmpeg_has_pulse() -> bool {
    run("ffmpeg", &["-hide_banner", "-devices"]).is_some_and(|out| {
        out.lines()
            .any(|l| l.split_whitespace().nth(1) == Some("pulse"))
    })
}

pub fn sink_name(wpctl: &str) -> Option<String> {
    wpctl.lines().find_map(|l| {
        let rest = &l[l.find("node.name = \"")? + 13..];
        let end = rest.rfind('"')?;
        Some(rest[..end].to_owned()).filter(|s| !s.is_empty())
    })
}

pub fn sink_target(pw_dump: &str, sink: &str) -> Option<String> {
    let nodes: Vec<serde_json::Value> = serde_json::from_str(pw_dump).ok()?;
    let want = format!("{sink}.out");
    nodes
        .iter()
        .filter(|n| n["type"] == "PipeWire:Interface:Node")
        .map(|n| &n["info"]["props"])
        .find(|p| p["node.name"].as_str() == Some(want.as_str()))
        .and_then(|p| p["target.object"].as_str())
        .map(str::to_owned)
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn audio_sink() -> Option<String> {
    let sink = sink_name(&run("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"])?)?;
    Some(
        run("pw-dump", &[])
            .and_then(|d| sink_target(&d, &sink))
            .unwrap_or(sink),
    )
}

fn clear(prefix: &str, ext: &str) {
    let Ok(dir) = std::fs::read_dir(files::runtime_dir()) else {
        return;
    };
    for e in dir.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(prefix) && name.ends_with(ext) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---- worker

#[derive(Clone)]
struct Plan {
    kind: Kind,
    stamp: String,
    file: PathBuf,
    req: RecordRequest,
    native: bool,
    config: Config,
    t: &'static Strings,
    pid: Arc<AtomicU32>,
}

enum Event {
    Started(u32),
    Exited,
    Failed(Option<&'static str>, String),
}

fn send(epoch: u64, ev: Event) {
    glib::MainContext::default().invoke(move || {
        if let Some(app) = app::current() {
            app.recorder.event(&app, epoch, ev);
        }
    });
}

fn record(epoch: u64, plan: &Plan) -> Result<()> {
    let (fps, sink) = if plan.kind == Kind::Gif {
        for ext in [".mp4", ".mov"] {
            clear("screepy-rec-", ext);
        }
        (plan.config.gif.fps, None)
    } else {
        let sink = if plan.req.audio { audio_sink() } else { None };
        (plan.config.video.fps, sink)
    };
    if plan.native {
        return record_native(epoch, plan, fps.max(1), sink.as_deref());
    }
    if matches!(capture::support(), Ok(s) if !s.wlr) {
        bail!(
            "this compositor offers neither wlr-screencopy-v1 nor ext-image-copy-capture-v1, \
so the screen cannot be recorded"
        );
    }
    let args = wf_args(
        &target(&plan.req),
        fps,
        plan.config.video.quality,
        sink.as_deref(),
        &plan.file,
    );
    let mut child = child::tie(&mut Command::new("wf-recorder"), Signal::INT)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| crate::tools::spawn_error("wf-recorder", e))?;
    plan.pid.store(child.id(), Ordering::SeqCst);
    send(epoch, Event::Started(child.id()));
    child.wait()?;
    Ok(())
}

fn record_native(epoch: u64, plan: &Plan, fps: u32, sink: Option<&str>) -> Result<()> {
    let mut stream = capture::Stream::open(&plan.req.output.name, true)?;
    let first = stream
        .next(Instant::now() + Duration::from_secs(2), None)?
        .ok_or_else(|| anyhow::anyhow!("the compositor sent no frame"))?;
    let (w, h) = stream.size();
    let crop = stream_crop(&plan.req, w, h)
        .ok_or_else(|| anyhow::anyhow!("the recorded area is empty"))?;
    let mut latest = image::imageops::crop_imm(&first, crop.x, crop.y, crop.w, crop.h).to_image();
    drop(first);
    let sink = sink.filter(|_| {
        let ok = ffmpeg_has_pulse();
        if !ok {
            crate::log_warn!("ffmpeg has no pulse input, recording without audio");
        }
        ok
    });
    let args = native_args(
        plan.kind,
        (crop.w, crop.h),
        fps,
        plan.config.video.quality,
        sink,
        &plan.file,
    );
    let mut child = child::tie(&mut Command::new("ffmpeg"), Signal::INT)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| crate::tools::spawn_error("ffmpeg", e))?;
    let mut stdin = child.stdin.take().expect("ffmpeg stdin is piped");
    plan.pid.store(child.id(), Ordering::SeqCst);
    send(epoch, Event::Started(child.id()));

    // Frames arrive only when the screen changes, so the last one is repeated at a constant
    // rate. Stopping sends SIGINT to ffmpeg, which finalises the file and closes the pipe.
    let start = Instant::now();
    let rate = f64::from(fps);
    let mut written: u64 = 0;
    'run: loop {
        let due = (start.elapsed().as_secs_f64() * rate) as u64 + 1;
        while written < due {
            if stdin.write_all(latest.as_raw()).is_err() {
                break 'run;
            }
            written += 1;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        let next = start + Duration::from_secs_f64(written as f64 / rate);
        match stream.next(next, Some(crop)) {
            Ok(Some(img)) => latest = img,
            Ok(None) => {}
            Err(e) => {
                crate::log_error!("recording stopped: {e:#}");
                break;
            }
        }
    }
    drop(stdin);
    drop(stream);
    child.wait()?;
    Ok(())
}

fn ffmpeg(args: &[&str]) -> Result<()> {
    let ok = child::tie(&mut Command::new("ffmpeg"), Signal::TERM)
        .args(["-y", "-loglevel", "error"])
        .args(args)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| crate::tools::spawn_error("ffmpeg", e))?
        .success();
    if !ok {
        bail!("ffmpeg failed");
    }
    Ok(())
}

pub const PROBE_ARGS: [&str; 9] = [
    "-v",
    "error",
    "-select_streams",
    "v:0",
    "-count_packets",
    "-show_entries",
    "stream=nb_read_packets",
    "-of",
    "csv=p=0",
];

pub fn packet_count(probe: &str) -> u64 {
    probe
        .lines()
        .find_map(|l| l.trim().trim_end_matches(',').parse().ok())
        .unwrap_or(0)
}

fn has_frames(p: &Path, fallback_bytes: u64) -> bool {
    let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return false;
    }
    let probe = child::tie(&mut Command::new("ffprobe"), Signal::TERM)
        .args(PROBE_ARGS)
        .arg(p)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match probe {
        Ok(o) => o.status.success() && packet_count(&String::from_utf8_lossy(&o.stdout)) > 0,
        Err(_) => size >= fallback_bytes,
    }
}

fn finish(plan: &Plan) -> Result<(PathBuf, Option<PathBuf>)> {
    let file = if plan.kind == Kind::Gif {
        if !has_frames(&plan.file, 1024) {
            let _ = std::fs::remove_file(&plan.file);
            bail!("no recording");
        }
        let out = files::unique(&files::videos(&plan.config, plan.t)?, &plan.stamp, "gif");
        let filter = gif_filter(plan.config.gif.fps, plan.config.gif.max_width);
        let src = plan.file.to_string_lossy().into_owned();
        let dst = out.to_string_lossy().into_owned();
        let made = ffmpeg(&["-i", &src, "-vf", &filter, &dst]);
        let _ = std::fs::remove_file(&plan.file);
        if made.is_err() || !has_frames(&out, 1) {
            let _ = std::fs::remove_file(&out);
            made?;
            bail!("the gif has no frames");
        }
        out
    } else {
        if !has_frames(&plan.file, 1024) {
            let _ = std::fs::remove_file(&plan.file);
            bail!("no recording");
        }
        plan.file.clone()
    };
    clipboard::snapshot("text/uri-list", files::file_uri(&file).as_bytes());
    clipboard::copy_file(&file)?;
    clear("screepy-rec-thumb-", ".png");
    let thumb = files::runtime_dir().join(format!("screepy-rec-thumb-{}.png", plan.stamp));
    let src = file.to_string_lossy().into_owned();
    let dst = thumb.to_string_lossy().into_owned();
    let thumb = ffmpeg(&["-i", &src, "-frames:v", "1", "-vf", "scale=592:-2", &dst])
        .ok()
        .map(|_| thumb);
    Ok((file, thumb))
}

// ---- indicator

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Countdown,
    Starting,
    Recording,
    Saving,
}

struct Indicator {
    window: gtk4::Window,
    dot: PaintArea,
    label: gtk4::Label,
    stop: ToolButton,
}

struct Session {
    epoch: u64,
    req: RecordRequest,
    phase: Rc<Cell<Phase>>,
    countdown: Cell<u32>,
    elapsed: Cell<u32>,
    stop_asked: Cell<bool>,
    pid: Cell<Option<u32>>,
    timer: RefCell<Option<glib::SourceId>>,
    plan: RefCell<Option<Plan>>,
    worker: RefCell<Option<JoinHandle<()>>>,
    indicator: Option<Indicator>,
}

impl Session {
    fn sync(&self, t: &Strings) {
        let Some(ind) = &self.indicator else {
            return;
        };
        let (text, icon, tone, tip) = match self.phase.get() {
            Phase::Countdown => (
                self.countdown.get().to_string(),
                "close",
                Tone::Danger,
                t.cancel,
            ),
            Phase::Starting | Phase::Recording => {
                (clock(self.elapsed.get()), "check", Tone::Accent, t.rec_stop)
            }
            Phase::Saving => (t.rec_saving.to_owned(), "check", Tone::Accent, t.rec_stop),
        };
        ind.label.set_text(&text);
        ind.stop.set_icon(icon);
        ind.stop.set_tone(tone);
        ind.stop.set_tip(tip, "");
        ind.stop
            .button
            .set_sensitive(self.phase.get() != Phase::Saving);
        ind.dot.queue_draw();
    }

    fn stop_timer(&self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }

    fn close(&self) {
        self.stop_timer();
        if let Some(ind) = &self.indicator {
            ind.window.destroy();
        }
    }
}

fn indicator(app: &Rc<App>, req: &RecordRequest, live: Rc<Cell<Phase>>) -> Option<Indicator> {
    let scr = ui::monitor_named(&req.output.name)?;
    surface::install_css(&app.theme.borrow());
    let bar = Toolbar::new(false);
    let g = bar.group();
    let dot = PaintArea::new();
    dot.set_size_request(14, 30);
    dot.set_can_target(false);
    let app_w = Rc::downgrade(app);
    dot.set_draw(move |_, s, w, h| {
        let Some(app) = app_w.upgrade() else {
            return;
        };
        let t = app.theme.borrow();
        let c = if live.get() == Phase::Countdown {
            t.c("dim")
        } else {
            t.c("hot")
        };
        let r = Rect::new((w - 10.0) / 2.0 + 2.0, (h - 10.0) / 2.0, 10.0, 10.0);
        draw::fill_rounded(s, &r, 5.0, c);
    });
    let label = gtk4::Label::new(Some("0:00"));
    label.add_css_class("clock");
    label.set_width_chars(5);
    g.add(&dot);
    g.add(&label);
    let stop = ToolButton::new("check", app.t.rec_stop, "");
    bar.group().add(&stop.button);
    let app_s = Rc::downgrade(app);
    stop.on_click(move || {
        if let Some(app) = app_s.upgrade() {
            app.recorder.stop(&app);
        }
    });

    let window = surface::layer_window(app, &scr, KeyboardMode::None);
    window.set_child(Some(&bar.root));
    let size = surface::measure(&bar.root);

    let area = if req.full {
        Rect::new(0.0, 0.0, req.output.width, req.output.height)
    } else {
        req.area
    };
    let screen = (req.output.width, req.output.height);
    let (host, at, screen) = match place::beside(screen, &area, size) {
        Some(p) => (scr, p, screen),
        None => {
            let Some(other) = surface::others(&req.output.name).into_iter().next() else {
                window.destroy();
                return None;
            };
            let g = other.geometry();
            let (w, h) = (f64::from(g.width()), f64::from(g.height()));
            (
                other,
                Point::new(((w - size.0) / 2.0).round(), 12.0),
                (w, h),
            )
        }
    };
    window.set_monitor(Some(&host));
    surface::put(
        &window,
        &bar.root,
        surface::frame_for(screen, at.x, at.y, size.0, size.1),
    );
    surface::input_only(&window, vec![bar.root.clone().upcast()]);
    window.present();
    Some(Indicator {
        window,
        dot,
        label,
        stop,
    })
}

// ---- recorder

#[derive(Default)]
pub struct Recorder {
    session: RefCell<Option<Rc<Session>>>,
    epoch: Cell<u64>,
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn busy(&self) -> bool {
        self.session.borrow().is_some()
    }

    fn current(&self) -> Option<Rc<Session>> {
        self.session.borrow().clone()
    }

    fn end(&self) {
        if let Some(se) = self.session.take() {
            se.close();
        }
    }

    pub fn start(&self, app: &Rc<App>, req: RecordRequest) {
        if self.busy() {
            return;
        }
        let epoch = self.epoch.get() + 1;
        self.epoch.set(epoch);
        let phase = Rc::new(Cell::new(Phase::Countdown));
        let ind = indicator(app, &req, phase.clone());
        let delay = req.delay;
        let se = Rc::new(Session {
            epoch,
            req,
            phase,
            countdown: Cell::new(delay),
            elapsed: Cell::new(0),
            stop_asked: Cell::new(false),
            pid: Cell::new(None),
            timer: RefCell::new(None),
            plan: RefCell::new(None),
            worker: RefCell::new(None),
            indicator: ind,
        });
        se.sync(app.t);
        let app_w = Rc::downgrade(app);
        let id = if delay > 0 {
            glib::timeout_add_local(Duration::from_secs(1), move || {
                let Some(app) = app_w.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let Some(se) = app.recorder.current().filter(|s| s.epoch == epoch) else {
                    return glib::ControlFlow::Break;
                };
                let n = se.countdown.get().saturating_sub(1);
                se.countdown.set(n);
                se.sync(app.t);
                if n > 0 {
                    return glib::ControlFlow::Continue;
                }
                se.timer.take();
                app.recorder.begin(&app, &se);
                glib::ControlFlow::Break
            })
        } else {
            glib::timeout_add_local_once(Duration::from_millis(250), move || {
                let Some(app) = app_w.upgrade() else {
                    return;
                };
                if let Some(se) = app.recorder.current().filter(|s| s.epoch == epoch) {
                    se.timer.take();
                    app.recorder.begin(&app, &se);
                }
            })
        };
        se.timer.replace(Some(id));
        self.session.replace(Some(se));
    }

    fn begin(&self, app: &Rc<App>, se: &Rc<Session>) {
        se.phase.set(Phase::Starting);
        se.sync(app.t);
        let config = app.config.borrow().clone();
        let stamp = files::stamp();
        let native = use_native();
        let file = if se.req.kind == Kind::Gif {
            let ext = if native { "mov" } else { "mp4" };
            Ok(files::runtime_dir().join(format!("screepy-rec-{stamp}.{ext}")))
        } else {
            files::videos(&config, app.t).map(|d| files::unique(&d, &stamp, "mp4"))
        };
        let file = match file {
            Ok(f) => f,
            Err(e) => {
                self.end();
                notify::failure(app.t.app_rec, app.t.rec_failed, &e);
                return;
            }
        };
        let job = Plan {
            kind: se.req.kind,
            stamp,
            file,
            req: se.req.clone(),
            native,
            config,
            t: app.t,
            pid: Arc::new(AtomicU32::new(0)),
        };
        se.plan.replace(Some(job.clone()));
        let epoch = se.epoch;
        let spawned = std::thread::Builder::new()
            .name("screepy-record".into())
            .spawn(move || match record(epoch, &job) {
                Ok(()) => send(epoch, Event::Exited),
                Err(e) => {
                    crate::log_error!("{e:#}");
                    let why = notify::detail(&format!("{e:#}"));
                    send(epoch, Event::Failed(crate::tools::missing(&e), why));
                }
            });
        match spawned {
            Ok(handle) => {
                se.worker.replace(Some(handle));
            }
            Err(e) => {
                self.end();
                let e = anyhow::Error::new(e).context("cannot start the recording thread");
                notify::failure(app.t.app_rec, app.t.rec_failed, &e);
            }
        }
    }

    pub fn shutdown(&self) {
        let Some(se) = self.session.take() else {
            return;
        };
        se.close();
        let pid = se.plan.borrow().as_ref().map(|p| p.pid.clone());
        let Some(worker) = se.worker.take() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut signalled = false;
        while !worker.is_finished() && Instant::now() < deadline {
            let id = pid.as_ref().map_or(0, |p| p.load(Ordering::SeqCst));
            if id != 0 && !signalled {
                interrupt(Some(id));
                signalled = true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn stop(&self, _app: &Rc<App>) {
        let Some(se) = self.current() else {
            return;
        };
        match se.phase.get() {
            Phase::Countdown => self.end(),
            Phase::Starting => se.stop_asked.set(true),
            Phase::Recording => interrupt(se.pid.get()),
            Phase::Saving => {}
        }
    }

    fn event(&self, app: &Rc<App>, epoch: u64, ev: Event) {
        let Some(se) = self.current().filter(|s| s.epoch == epoch) else {
            return;
        };
        let t = app.t;
        match ev {
            Event::Started(pid) => {
                se.pid.set(Some(pid));
                se.phase.set(Phase::Recording);
                se.sync(t);
                if se.stop_asked.get() {
                    interrupt(Some(pid));
                    return;
                }
                let se_w = Rc::downgrade(&se);
                let id = glib::timeout_add_local(Duration::from_secs(1), move || {
                    let Some(se) = se_w.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    if se.phase.get() != Phase::Recording {
                        return glib::ControlFlow::Break;
                    }
                    se.elapsed.set(se.elapsed.get() + 1);
                    se.sync(t);
                    glib::ControlFlow::Continue
                });
                se.timer.replace(Some(id));
            }
            Event::Exited => {
                se.stop_timer();
                se.pid.set(None);
                se.phase.set(Phase::Saving);
                se.sync(t);
                let Some(job) = se.plan.borrow().clone() else {
                    self.end();
                    return;
                };
                let app = app.clone();
                glib::spawn_future_local(async move {
                    let done = gio::spawn_blocking(move || finish(&job)).await;
                    app.recorder.end();
                    match done {
                        Ok(Ok((file, thumb))) => {
                            let kind = se.req.kind;
                            let mut r = ShotResult::new(if kind == Kind::Gif {
                                ResultKind::Gif
                            } else {
                                ResultKind::Video
                            });
                            r.image = thumb;
                            r.file = Some(file);
                            r.what = format!("{} · {}", t.kind(kind), files::clock());
                            r.dims = clock(se.elapsed.get());
                            r.area = Some(Area {
                                output: se.req.output.name.clone(),
                                rect: se.req.area,
                            });
                            app.card.show(&app, r);
                        }
                        Ok(Err(e)) => {
                            crate::log_error!("{e:#}");
                            let why = crate::tools::missing(&e).map(t.missing).unwrap_or_default();
                            notify::send(t.app_rec, t.rec_failed, &why);
                        }
                        Err(_) => notify::failure(
                            t.app_rec,
                            t.rec_failed,
                            &anyhow::anyhow!("the encoding thread crashed"),
                        ),
                    }
                });
            }
            Event::Failed(tool, detail) => {
                self.end();
                let why = tool
                    .map(t.missing)
                    .unwrap_or_else(|| notify::with_hint(&detail, t.log_hint));
                notify::send(t.app_rec, t.rec_failed, &why);
            }
        }
    }
}

fn interrupt(pid: Option<u32>) {
    let Some(pid) = pid
        .and_then(|p| i32::try_from(p).ok())
        .and_then(rustix::process::Pid::from_raw)
    else {
        return;
    };
    if let Err(e) = rustix::process::kill_process(pid, rustix::process::Signal::INT) {
        crate::log_error!("cannot stop the recorder: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(full: bool, k: f64) -> RecordRequest {
        RecordRequest {
            kind: Kind::Video,
            output: OutputInfo {
                name: "DP-2".into(),
                x: 1920.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
            },
            area: Rect::new(100.5, 50.0, 301.0, 201.0),
            crop: PixelRect {
                x: 201,
                y: 100,
                w: 603,
                h: 403,
            },
            k,
            full,
            delay: 0,
            audio: true,
        }
    }

    #[test]
    fn target_is_global_and_even() {
        assert_eq!(target(&req(false, 2.0)), ["-g", "2021,50 302x202"]);
        assert_eq!(target(&req(true, 2.0)), ["-o", "DP-2"]);
    }

    #[test]
    fn recorder_arguments() {
        let a = wf_args(
            &["-g".into(), "0,0 10x10".into()],
            60,
            20,
            Some("alsa_output.usb"),
            Path::new("/v/a.mp4"),
        );
        assert_eq!(
            a.join(" "),
            "-y -g 0,0 10x10 -r 60 --audio-backend=pipewire --audio=alsa_output.usb.monitor \
             -c libx264 -p preset=veryfast -p crf=20 -p color_range=tv -x yuv420p -f /v/a.mp4"
        );
        let b = wf_args(
            &["-o".into(), "DP-1".into()],
            15,
            23,
            None,
            Path::new("x.mp4"),
        );
        assert!(!b.iter().any(|s| s.starts_with("--audio")));
        assert!(b.contains(&"crf=23".to_owned()));
    }

    #[test]
    fn native_arguments() {
        let v = native_args(
            Kind::Video,
            (602, 402),
            30,
            20,
            Some("alsa_output.usb"),
            Path::new("/v/a.mp4"),
        );
        assert_eq!(
            v.join(" "),
            "-nostdin -y -loglevel error -f rawvideo -pix_fmt rgba -video_size 602x402 \
             -framerate 30 -i pipe:0 -thread_queue_size 1024 -f pulse -i alsa_output.usb.monitor \
             -c:v libx264 -preset veryfast -crf 20 -color_range tv -pix_fmt yuv420p -c:a aac /v/a.mp4"
        );
        let g = native_args(
            Kind::Gif,
            (10, 10),
            15,
            20,
            Some("ignored"),
            Path::new("/r/a.mov"),
        );
        assert!(!g.iter().any(|s| s == "pulse" || s == "libx264"));
        assert!(
            g.join(" ")
                .ends_with("-c:v qtrle -pix_fmt rgb24 -f mov /r/a.mov")
        );
    }

    #[test]
    fn stream_crop_follows_the_frame_scale() {
        let r = req(false, 2.0);
        assert_eq!(
            stream_crop(&r, 3840, 2160),
            Some(PixelRect {
                x: 201,
                y: 100,
                w: 602,
                h: 402
            })
        );
        assert_eq!(
            stream_crop(&req(true, 2.0), 1921, 1081),
            Some(PixelRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            })
        );
    }

    #[test]
    fn gif_filter_uses_palette() {
        assert_eq!(
            gif_filter(15, 960),
            "fps=15,scale='min(960,iw)':-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4"
        );
    }

    #[test]
    fn finds_the_default_sink_and_its_target() {
        let wpctl = "id 52, type PipeWire:Interface:Node\n    alsa.card = \"1\"\n  * node.name = \"effect_input.eq\"\n    node.nick = \"x\"\n";
        assert_eq!(sink_name(wpctl).as_deref(), Some("effect_input.eq"));
        assert_eq!(sink_name("nothing here"), None);
        let dump = r#"[
            {"type":"PipeWire:Interface:Client","info":{"props":{"node.name":"effect_input.eq.out"}}},
            {"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"other"}}},
            {"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"effect_input.eq.out","target.object":"alsa_output.pci"}}}
        ]"#;
        assert_eq!(
            sink_target(dump, "effect_input.eq").as_deref(),
            Some("alsa_output.pci")
        );
        assert_eq!(sink_target(dump, "missing"), None);
        assert_eq!(sink_target("not json", "x"), None);
    }

    #[test]
    fn clock_pads_seconds() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(65), "1:05");
        assert_eq!(clock(600), "10:00");
    }

    #[test]
    fn counts_probe_packets() {
        assert_eq!(packet_count("179\n"), 179);
        assert_eq!(packet_count("42,\n"), 42);
        assert_eq!(packet_count(""), 0);
        assert_eq!(packet_count("N/A\n"), 0);
    }
}
