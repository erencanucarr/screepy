pub mod child;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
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

pub fn native_args(
    kind: Kind,
    size: (u32, u32),
    fps: u32,
    crf: u32,
    audio: Option<&str>,
    queue: bool,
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
        if queue {
            a.extend(["-thread_queue_size", "1024"].map(str::to_owned));
        }
        a.extend(["-f", "pulse", "-i"].map(str::to_owned));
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

const RING_GAP: f64 = 2.0;
const RING_WIDTH: f64 = 2.0;

pub fn ring(area: &Rect) -> Rect {
    let d = RING_GAP + RING_WIDTH;
    let (x, y) = (area.x.floor() - d, area.y.floor() - d);
    let (r, b) = (area.right().ceil() + d, area.bottom().ceil() + d);
    Rect::new(x, y, r - x, b - y)
}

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

fn use_native() -> bool {
    match capture::support() {
        Ok(s) => !s.wlr && (s.ext || crate::kwin::present()),
        Err(_) => false,
    }
}

pub fn has_input(devices: &str, name: &str) -> bool {
    devices.lines().any(|l| {
        let mut words = l.split_whitespace();
        let flags = words.next().unwrap_or("");
        flags.starts_with('D')
            && flags.len() <= 3
            && words
                .next()
                .is_some_and(|n| n.split(',').any(|n| n == name))
    })
}

pub fn ffmpeg_major(version: &str) -> Option<u32> {
    let word = version
        .lines()
        .next()?
        .strip_prefix("ffmpeg version ")?
        .split_whitespace()
        .next()?;
    let word = word.strip_prefix('n').unwrap_or(word);
    let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|n| *n > 0)
}

pub fn wants_queue(version: &str) -> bool {
    ffmpeg_major(version).is_some_and(|n| n < 7)
}

fn ffmpeg_has_pulse() -> bool {
    run("ffmpeg", &["-hide_banner", "-devices"]).is_some_and(|out| has_input(&out, "pulse"))
}

fn ffmpeg_wants_queue() -> bool {
    run("ffmpeg", &["-version"]).is_some_and(|out| wants_queue(&out))
}

pub const TAIL_LINES: usize = 8;
const TAIL_CHARS: usize = 300;

pub fn tail_push(tail: &mut VecDeque<String>, line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if tail.len() == TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line.chars().take(TAIL_CHARS).collect());
}

pub fn tail_of(text: &str) -> String {
    let mut tail = VecDeque::new();
    for line in text.split(['\n', '\r']) {
        tail_push(&mut tail, line);
    }
    Vec::from(tail).join("\n")
}

fn watch(pipe: impl Read + Send + 'static) -> Option<JoinHandle<String>> {
    std::thread::Builder::new()
        .name("screepy-record-log".into())
        .spawn(move || {
            let mut tail = VecDeque::new();
            let mut pipe = BufReader::new(pipe);
            let mut raw = Vec::new();
            loop {
                raw.clear();
                match pipe.read_until(b'\n', &mut raw) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let text = String::from_utf8_lossy(&raw);
                for line in text.split('\r') {
                    tail_push(&mut tail, line);
                }
                let _ = std::io::stderr().write_all(&raw);
            }
            Vec::from(tail).join("\n")
        })
        .ok()
}

fn collect(watcher: Option<JoinHandle<String>>) -> String {
    watcher.and_then(|w| w.join().ok()).unwrap_or_default()
}

pub fn nothing_recorded(tool: &str, tail: &str) -> String {
    if tail.is_empty() {
        format!("{tool} recorded nothing")
    } else {
        format!("{tool} recorded nothing: {tail}")
    }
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
    stop: Arc<AtomicBool>,
    tail: Arc<Mutex<String>>,
}

impl Plan {
    fn tool(&self) -> &'static str {
        if self.native { "ffmpeg" } else { "wf-recorder" }
    }

    fn note(&self, tail: String) {
        *self.tail.lock().unwrap_or_else(PoisonError::into_inner) = tail;
    }

    fn noted(&self) -> String {
        self.tail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn interrupt(&self) {
        self.stop.store(true, Ordering::SeqCst);
        interrupt(Some(self.pid.load(Ordering::SeqCst)).filter(|p| *p != 0));
    }
}

enum Event {
    Started,
    Muted(String),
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

pub const AUDIO_GRACE: Duration = Duration::from_secs(3);

pub fn audio_at_fault(audio: bool, stopped: bool, ran: Duration) -> bool {
    audio && !stopped && ran < AUDIO_GRACE
}

fn mute(epoch: u64, why: &str) {
    crate::log_warn!("recording without audio: {why}");
    send(epoch, Event::Muted(notify::detail(why)));
}

fn started(epoch: u64, plan: &Plan, pid: u32, announced: &mut bool) {
    plan.pid.store(pid, Ordering::SeqCst);
    if plan.stop.load(Ordering::SeqCst) {
        interrupt(Some(pid));
    }
    if !*announced {
        *announced = true;
        send(epoch, Event::Started);
    }
}

fn ended(plan: &Plan, child: &mut Child, watcher: Option<JoinHandle<String>>) -> Result<String> {
    let waited = child.wait();
    plan.pid.store(0, Ordering::SeqCst);
    let tail = collect(watcher);
    waited?;
    Ok(tail)
}

fn retry_muted(epoch: u64, plan: &Plan, audio: bool, began: Instant, tail: &str) -> bool {
    let stopped = plan.stop.load(Ordering::SeqCst);
    if !audio_at_fault(audio, stopped, began.elapsed()) {
        return false;
    }
    mute(
        epoch,
        &format!(
            "{} stopped at once when asked for audio: {tail}",
            plan.tool()
        ),
    );
    true
}

fn record(epoch: u64, plan: &Plan) -> Result<()> {
    let (fps, mut sink) = if plan.kind == Kind::Gif {
        for ext in [".mp4", ".mov"] {
            clear("screepy-rec-", ext);
        }
        (plan.config.gif.fps, None)
    } else {
        let sink = if plan.req.audio { audio_sink() } else { None };
        if plan.req.audio && sink.is_none() {
            crate::log_info!(
                "recording without audio: no default audio output found (wpctl inspect @DEFAULT_AUDIO_SINK@)"
            );
        }
        (plan.config.video.fps, sink)
    };
    if plan.native {
        return record_native(epoch, plan, fps.max(1), sink);
    }
    if matches!(capture::support(), Ok(s) if !s.wlr) {
        bail!(
            "this compositor offers neither wlr-screencopy-v1 nor ext-image-copy-capture-v1, \
so the screen cannot be recorded"
        );
    }
    let mut announced = false;
    loop {
        let args = wf_args(
            &target(&plan.req),
            fps,
            plan.config.video.quality,
            sink.as_deref(),
            &plan.file,
        );
        let began = Instant::now();
        let mut child = child::tie(&mut Command::new("wf-recorder"), Signal::INT)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::tools::spawn_error("wf-recorder", e))?;
        let watcher = child.stderr.take().and_then(watch);
        started(epoch, plan, child.id(), &mut announced);
        let tail = ended(plan, &mut child, watcher)?;
        if retry_muted(epoch, plan, sink.is_some(), began, &tail) {
            sink = None;
            continue;
        }
        plan.note(tail);
        return Ok(());
    }
}

fn record_native(epoch: u64, plan: &Plan, fps: u32, sink: Option<String>) -> Result<()> {
    let mut stream = capture::Stream::open(&plan.req.output.name, true)?;
    let first = stream
        .next(Instant::now() + Duration::from_secs(2), None)?
        .ok_or_else(|| anyhow::anyhow!("the compositor sent no frame"))?;
    let (w, h) = stream.size();
    let crop = stream_crop(&plan.req, w, h)
        .ok_or_else(|| anyhow::anyhow!("the recorded area is empty"))?;
    let mut latest = image::imageops::crop_imm(&first, crop.x, crop.y, crop.w, crop.h).to_image();
    drop(first);
    let mut sink = sink.filter(|_| {
        let ok = ffmpeg_has_pulse();
        if !ok {
            mute(epoch, "this ffmpeg build has no pulse input");
        }
        ok
    });
    let queue = sink.is_some() && ffmpeg_wants_queue();
    let mut announced = false;
    loop {
        let args = native_args(
            plan.kind,
            (crop.w, crop.h),
            fps,
            plan.config.video.quality,
            sink.as_deref(),
            queue,
            &plan.file,
        );
        let began = Instant::now();
        let mut child = child::tie(&mut Command::new("ffmpeg"), Signal::INT)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::tools::spawn_error("ffmpeg", e))?;
        let stdin = child.stdin.take().expect("ffmpeg stdin is piped");
        let watcher = child.stderr.take().and_then(watch);
        started(epoch, plan, child.id(), &mut announced);
        feed(stdin, &mut child, &mut stream, &mut latest, crop, fps);
        let tail = ended(plan, &mut child, watcher)?;
        if retry_muted(epoch, plan, sink.is_some(), began, &tail) {
            sink = None;
            continue;
        }
        plan.note(tail);
        return Ok(());
    }
}

fn feed(
    mut stdin: ChildStdin,
    child: &mut Child,
    stream: &mut capture::Stream,
    latest: &mut image::RgbaImage,
    crop: PixelRect,
    fps: u32,
) {
    let start = Instant::now();
    let rate = f64::from(fps);
    let mut written: u64 = 0;
    loop {
        let due = (start.elapsed().as_secs_f64() * rate) as u64 + 1;
        while written < due {
            if stdin.write_all(latest.as_raw()).is_err() {
                return;
            }
            written += 1;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let next = start + Duration::from_secs_f64(written as f64 / rate);
        match stream.next(next, Some(crop)) {
            Ok(Some(img)) => *latest = img,
            Ok(None) => {}
            Err(e) => {
                crate::log_error!("recording stopped: {e:#}");
                return;
            }
        }
    }
}

fn ffmpeg(args: &[&str]) -> Result<()> {
    let out = child::tie(&mut Command::new("ffmpeg"), Signal::TERM)
        .args(["-y", "-loglevel", "error"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| crate::tools::spawn_error("ffmpeg", e))?;
    if !out.status.success() {
        let tail = tail_of(&String::from_utf8_lossy(&out.stderr));
        bail!("ffmpeg failed ({}): {tail}", out.status);
    }
    Ok(())
}

pub fn thumb_args<'a>(src: &'a str, dst: &'a str) -> [&'a str; 9] {
    [
        "-i",
        src,
        "-frames:v",
        "1",
        "-update",
        "1",
        "-vf",
        "scale=592:-2",
        dst,
    ]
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
            bail!("{}", nothing_recorded(plan.tool(), &plan.noted()));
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
            bail!("{}", nothing_recorded(plan.tool(), &plan.noted()));
        }
        plan.file.clone()
    };
    clipboard::snapshot("text/uri-list", files::file_uri(&file).as_bytes());
    clipboard::copy_file(&file)?;
    clear("screepy-rec-thumb-", ".png");
    let thumb = files::runtime_dir().join(format!("screepy-rec-thumb-{}.png", plan.stamp));
    let src = file.to_string_lossy().into_owned();
    let dst = thumb.to_string_lossy().into_owned();
    let thumb = match ffmpeg(&thumb_args(&src, &dst)) {
        Ok(()) => Some(thumb),
        Err(e) => {
            crate::log_warn!("no thumbnail for the recording: {e:#}");
            None
        }
    };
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
    muted: RefCell<Option<String>>,
    timer: RefCell<Option<glib::SourceId>>,
    plan: RefCell<Option<Plan>>,
    worker: RefCell<Option<JoinHandle<()>>>,
    indicator: Option<Indicator>,
    outline: Option<Outline>,
}

impl Session {
    fn sync(&self, t: &Strings) {
        if let Some(o) = &self.outline {
            o.window.set_visible(self.phase.get() != Phase::Saving);
            o.frame.queue_draw();
        }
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

    fn interrupt(&self) {
        if let Some(plan) = self.plan.borrow().as_ref() {
            plan.interrupt();
        }
    }

    fn close(&self) {
        self.stop_timer();
        if let Some(ind) = &self.indicator {
            ind.window.destroy();
        }
        if let Some(o) = &self.outline {
            o.window.destroy();
        }
    }
}

struct Outline {
    window: gtk4::Window,
    frame: PaintArea,
}

fn outline(app: &Rc<App>, req: &RecordRequest, live: Rc<Cell<Phase>>) -> Option<Outline> {
    if req.full {
        return None;
    }
    let scr = ui::monitor_named(&req.output.name)?;
    let window = surface::layer_window(app, &scr, KeyboardMode::None);
    surface::fullscreen(&window);
    surface::click_through(&window);
    let frame = PaintArea::new();
    frame.set_can_target(false);
    window.set_child(Some(&frame));
    let ring = ring(&req.area);
    let app_w = Rc::downgrade(app);
    frame.set_draw(move |_, s, _, _| {
        let Some(app) = app_w.upgrade() else {
            return;
        };
        let t = app.theme.borrow();
        let c = match live.get() {
            Phase::Countdown => t.c("frame"),
            _ => t.c("hot"),
        };
        draw::border(s, &ring, 0.0, RING_WIDTH, c);
    });
    window.present();
    Some(Outline { window, frame })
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
        let outline = outline(app, &req, phase.clone());
        let delay = req.delay;
        let se = Rc::new(Session {
            epoch,
            req,
            phase,
            countdown: Cell::new(delay),
            elapsed: Cell::new(0),
            stop_asked: Cell::new(false),
            muted: RefCell::new(None),
            timer: RefCell::new(None),
            plan: RefCell::new(None),
            worker: RefCell::new(None),
            indicator: ind,
            outline,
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
            stop: Arc::new(AtomicBool::new(false)),
            tail: Arc::default(),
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
        let Some(worker) = se.worker.take() else {
            return;
        };
        se.interrupt();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() && Instant::now() < deadline {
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
            Phase::Recording => se.interrupt(),
            Phase::Saving => {}
        }
    }

    fn event(&self, app: &Rc<App>, epoch: u64, ev: Event) {
        let Some(se) = self.current().filter(|s| s.epoch == epoch) else {
            return;
        };
        let t = app.t;
        match ev {
            Event::Started => {
                se.phase.set(Phase::Recording);
                se.sync(t);
                if se.stop_asked.get() {
                    se.interrupt();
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
            Event::Muted(why) => {
                se.muted.replace(Some(why));
            }
            Event::Exited => {
                se.stop_timer();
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
                            if let Some(why) = se.muted.take() {
                                let why = notify::with_hint(&why, t.log_hint);
                                notify::send(t.app_rec, t.rec_no_audio, &why);
                            }
                        }
                        Ok(Err(e)) => {
                            let text = format!("{e:#}");
                            crate::log_error!("{text}");
                            let why =
                                crate::tools::missing(&e).map(t.missing).unwrap_or_else(|| {
                                    notify::with_hint(&notify::detail(&text), t.log_hint)
                                });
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
            false,
            Path::new("/v/a.mp4"),
        );
        assert_eq!(
            v.join(" "),
            "-nostdin -y -loglevel error -f rawvideo -pix_fmt rgba -video_size 602x402 \
             -framerate 30 -i pipe:0 -f pulse -i alsa_output.usb.monitor \
             -c:v libx264 -preset veryfast -crf 20 -color_range tv -pix_fmt yuv420p -c:a aac /v/a.mp4"
        );
        let old = native_args(
            Kind::Video,
            (602, 402),
            30,
            20,
            Some("alsa_output.usb"),
            true,
            Path::new("/v/a.mp4"),
        );
        assert!(
            old.join(" ")
                .contains("-i pipe:0 -thread_queue_size 1024 -f pulse -i alsa_output.usb.monitor")
        );
        let silent = native_args(
            Kind::Video,
            (10, 10),
            30,
            20,
            None,
            true,
            Path::new("a.mp4"),
        );
        assert!(
            !silent
                .iter()
                .any(|s| s == "pulse" || s == "aac" || s == "-thread_queue_size")
        );
        let g = native_args(
            Kind::Gif,
            (10, 10),
            15,
            20,
            Some("ignored"),
            true,
            Path::new("/r/a.mov"),
        );
        assert!(
            !g.iter()
                .any(|s| s == "pulse" || s == "libx264" || s == "-thread_queue_size")
        );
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
    fn ring_stays_clear_of_the_recorded_pixels() {
        let r = ring(&Rect::new(100.0, 50.0, 300.0, 200.0));
        assert_eq!(r, Rect::new(96.0, 46.0, 308.0, 208.0));
        let a = Rect::new(100.5, 50.5, 300.6, 200.6);
        let r = ring(&a);
        let inner = Rect::new(
            r.x + RING_WIDTH,
            r.y + RING_WIDTH,
            r.w - 2.0 * RING_WIDTH,
            r.h - 2.0 * RING_WIDTH,
        );
        let mut q = req(false, 1.0);
        q.area = a;
        q.crop = geom::crop(&a, 1920.0, 1080.0, 1920, 1080).unwrap();
        let t = target(&q);
        let (xy, wh) = t[1].split_once(' ').unwrap();
        let (x, y) = xy.split_once(',').unwrap();
        let (w, h) = wh.split_once('x').unwrap();
        let [x, y, w, h] = [x, y, w, h].map(|v| v.parse::<f64>().unwrap());
        let (x, y) = (x - q.output.x, y - q.output.y);
        assert!(
            inner.x + 1.0 <= x && inner.y + 1.0 <= y,
            "{inner:?} vs {t:?}"
        );
        assert!(inner.right() >= x + w + 1.0 && inner.bottom() >= y + h + 1.0);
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
    fn finds_input_devices() {
        let devices = "Devices:\n D. = Demuxing supported\n .E = Muxing supported\n ---\n \
DE alsa            ALSA audio output\n D  lavfi           Libavfilter virtual input device\n \
DE pulse           Pulse audio output\n  E sdl,sdl2        SDL2 output device\n \
DE video4linux2,v4l2 Video4Linux2 output device\n";
        assert!(has_input(devices, "pulse"));
        assert!(has_input(devices, "lavfi"));
        assert!(has_input(devices, "v4l2"));
        assert!(!has_input(devices, "sdl"));
        assert!(!has_input(devices, "pipewire"));
        assert!(!has_input(devices, "Demuxing"));
        assert!(!has_input(
            " DE alsa   ALSA audio output\n  E pulse  Pulse audio output\n",
            "pulse"
        ));
        assert!(!has_input("", "pulse"));
    }

    #[test]
    fn input_queue_is_only_for_old_ffmpeg() {
        let v = |s: &str| {
            format!(
                "ffmpeg version {s} Copyright (c) 2000-2026 the FFmpeg developers\nbuilt with gcc\n"
            )
        };
        assert_eq!(ffmpeg_major(&v("9.1")), Some(9));
        assert_eq!(ffmpeg_major(&v("n7.1.1")), Some(7));
        assert_eq!(ffmpeg_major(&v("6.1.1-3ubuntu5")), Some(6));
        assert_eq!(ffmpeg_major(&v("5.1.3")), Some(5));
        assert_eq!(ffmpeg_major(&v("N-118193-g5f38c82536")), None);
        assert_eq!(ffmpeg_major(&v("git-2026-01-01-abcdef0")), None);
        assert_eq!(ffmpeg_major(""), None);
        assert!(wants_queue(&v("5.1.3")));
        assert!(wants_queue(&v("6.1.6")));
        assert!(!wants_queue(&v("7.0")));
        assert!(!wants_queue(&v("9.1")));
        assert!(!wants_queue(&v("N-118193-g5f38c82536")));
        assert!(!wants_queue("not ffmpeg"));
    }

    #[test]
    fn keeps_the_last_lines_of_a_tool() {
        let many: String = (1..=20).map(|n| format!("line {n}\n\n")).collect();
        let tail = tail_of(&many);
        assert_eq!(tail.lines().count(), TAIL_LINES);
        assert!(tail.starts_with("line 13\n"));
        assert!(tail.ends_with("line 20"));
        assert_eq!(tail_of("  a\rb  \n\n"), "a\nb");
        assert_eq!(tail_of(&"x".repeat(1000)).len(), 300);
        assert_eq!(tail_of(""), "");
    }

    #[test]
    fn empty_recording_quotes_the_tool() {
        assert_eq!(nothing_recorded("ffmpeg", ""), "ffmpeg recorded nothing");
        assert_eq!(
            nothing_recorded("ffmpeg", "Error opening input files: Invalid argument"),
            "ffmpeg recorded nothing: Error opening input files: Invalid argument"
        );
    }

    #[test]
    fn audio_is_dropped_only_for_an_instant_unasked_exit() {
        let soon = Duration::from_millis(200);
        assert!(audio_at_fault(true, false, soon));
        assert!(!audio_at_fault(false, false, soon));
        assert!(!audio_at_fault(true, true, soon));
        assert!(!audio_at_fault(true, false, AUDIO_GRACE));
    }

    #[test]
    fn thumbnail_is_a_single_image() {
        assert_eq!(
            thumb_args("a.mp4", "t.png").join(" "),
            "-i a.mp4 -frames:v 1 -update 1 -vf scale=592:-2 t.png"
        );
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
