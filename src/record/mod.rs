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
use crate::capture::Transform;
use crate::compositor::OutputInfo;
use crate::config::{Config, Highlight};
use crate::geom::{self, PixelRect, Point, Rect};
use crate::i18n::Strings;
use crate::scroll::{place, surface};
use crate::shot::{Area, Kind, ResultKind, ShotResult};
use crate::theme::Color;
use crate::ui::anim::{self, Anim};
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
    pub mic: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Audio {
    pub sink: Option<String>,
    pub mic: Option<String>,
    pub anchor: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    Switch,
    Mic,
    All,
}

impl Audio {
    pub fn any(&self) -> bool {
        self.sink.is_some() || self.mic.is_some() || self.anchor.is_some()
    }

    pub fn both(&self) -> bool {
        self.sink.is_some() && self.mic.is_some()
    }

    pub fn degrade(&mut self) -> Option<Lost> {
        if self.anchor.take().is_some() {
            return Some(Lost::Switch);
        }
        if self.both() {
            self.mic = None;
            return Some(Lost::Mic);
        }
        if self.any() {
            *self = Self::default();
            return Some(Lost::All);
        }
        None
    }

    pub fn wf_device(&self) -> Option<String> {
        match (&self.anchor, &self.sink, &self.mic) {
            (Some(_), _, _) => Some(String::new()),
            (None, Some(sink), _) => Some(format!("{sink}.monitor")),
            (None, None, Some(mic)) => Some(mic.clone()),
            (None, None, None) => None,
        }
    }

    pub fn pulse_inputs(&self) -> Vec<String> {
        self.sink
            .iter()
            .map(|sink| format!("{sink}.monitor"))
            .chain(self.mic.iter().cloned())
            .collect()
    }
}

// ---- microphone switch

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NoTrack,
    Fixed,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicView {
    Hidden,
    On,
    Off,
    Locked { on: bool, why: Why },
}

impl MicView {
    pub fn initial(kind: Kind, audio: bool, mic: bool) -> Self {
        match (kind, audio, mic) {
            (Kind::Video, _, true) => Self::On,
            (Kind::Video, true, false) => Self::Off,
            (Kind::Video, false, false) => Self::Locked {
                on: false,
                why: Why::NoTrack,
            },
            _ => Self::Hidden,
        }
    }

    pub fn at_begin(self, native: bool) -> Self {
        match self {
            Self::Off if native => Self::Locked {
                on: false,
                why: Why::NoTrack,
            },
            other => other,
        }
    }

    pub fn clicked(self) -> Self {
        match self {
            Self::On => Self::Off,
            Self::Off => Self::On,
            other => other,
        }
    }

    pub fn on(self) -> bool {
        matches!(self, Self::On | Self::Locked { on: true, .. })
    }

    pub fn switchable(self) -> bool {
        matches!(self, Self::On | Self::Off)
    }

    pub fn locked(self, on: bool, why: Why) -> Self {
        match self {
            Self::Hidden => Self::Hidden,
            _ => Self::Locked { on, why },
        }
    }

    pub fn fixed(self) -> Self {
        self.locked(self.on(), Why::Fixed)
    }

    pub fn icon(self) -> &'static str {
        if self.on() { "mic" } else { "mic-off" }
    }
}

pub const MIX_FILTER: &str = "[1:a][2:a]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0,\
alimiter=limit=0.9:level=false[a]";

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

pub fn wf_turn(t: Transform) -> Vec<String> {
    let filter = match t {
        Transform::_90 => "transpose=clock",
        Transform::_180 => "hflip,vflip",
        Transform::_270 => "transpose=cclock",
        Transform::Flipped => "hflip",
        Transform::Flipped90 => "transpose=clock,hflip",
        Transform::Flipped180 => "vflip",
        Transform::Flipped270 => "transpose=cclock,hflip",
        _ => return Vec::new(),
    };
    vec!["-F".into(), filter.into()]
}

pub fn wf_args(target: &[String], fps: u32, crf: u32, audio: &Audio, file: &Path) -> Vec<String> {
    let mut a = vec!["-y".to_owned()];
    a.extend(target.iter().cloned());
    a.extend(["-r".to_owned(), fps.to_string()]);
    if let Some(device) = audio.wf_device() {
        a.push("--audio-backend=pipewire".into());
        a.push(if device.is_empty() {
            "--audio".to_owned()
        } else {
            format!("--audio={device}")
        });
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
    audio: &Audio,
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
    let inputs = if kind == Kind::Gif {
        Vec::new()
    } else {
        audio.pulse_inputs()
    };
    for input in &inputs {
        if queue {
            a.extend(["-thread_queue_size", "1024"].map(str::to_owned));
        }
        a.extend(["-f", "pulse", "-i"].map(str::to_owned));
        a.push(input.clone());
    }
    if kind == Kind::Gif {
        a.extend(["-c:v", "qtrle", "-pix_fmt", "rgb24", "-f", "mov"].map(str::to_owned));
    } else {
        a.extend(["-c:v", "libx264", "-preset", "veryfast", "-crf"].map(str::to_owned));
        a.push(crf.to_string());
        a.extend(["-color_range", "tv", "-pix_fmt", "yuv420p"].map(str::to_owned));
        if inputs.len() > 1 {
            a.extend(
                ["-filter_complex", MIX_FILTER, "-map", "0:v", "-map", "[a]"].map(str::to_owned),
            );
        }
        if !inputs.is_empty() {
            a.extend(["-c:a", "aac"].map(str::to_owned));
        }
        if audio.mic.is_some() {
            a.extend(["-ac", "2"].map(str::to_owned));
        }
    }
    a.push(file.to_string_lossy().into_owned());
    a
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

pub fn prefers_native(ext: bool, wlr: bool, kwin: bool, turned: bool) -> bool {
    if wlr { ext && turned } else { ext || kwin }
}

fn use_native(transform: Transform) -> bool {
    match capture::support() {
        Ok(s) => {
            let kwin = !s.wlr && !s.ext && crate::kwin::present();
            prefers_native(s.ext, s.wlr, kwin, transform != Transform::Normal)
        }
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

fn mic_source() -> Option<String> {
    sink_name(&run("wpctl", &["inspect", "@DEFAULT_AUDIO_SOURCE@"])?)
}

pub fn is_muted(wpctl_volume: &str) -> bool {
    wpctl_volume.contains("[MUTED]")
}

fn mic_is_muted() -> bool {
    run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]).is_some_and(|v| is_muted(&v))
}

fn id_of(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

struct Graph(Vec<serde_json::Value>);

impl Graph {
    fn parse(pw_dump: &str) -> Option<Self> {
        serde_json::from_str(pw_dump).ok().map(Self)
    }

    fn of(&self, kind: &'static str) -> impl Iterator<Item = &serde_json::Value> {
        self.0
            .iter()
            .filter(move |o| o["type"].as_str() == Some(kind))
    }

    fn streams_of(&self, pid: u32) -> Vec<&serde_json::Value> {
        let clients: Vec<u64> = self
            .of("PipeWire:Interface:Client")
            .filter(|c| {
                let p = &c["info"]["props"];
                [&p["application.process.id"], &p["pipewire.sec.pid"]]
                    .into_iter()
                    .any(|v| id_of(v) == Some(u64::from(pid)))
            })
            .filter_map(|c| id_of(&c["id"]))
            .collect();
        self.of("PipeWire:Interface:Node")
            .filter(|n| {
                let p = &n["info"]["props"];
                p["media.class"].as_str() == Some("Stream/Input/Audio")
                    && id_of(&p["client.id"]).is_some_and(|c| clients.contains(&c))
            })
            .collect()
    }

    fn named(&self, name: &str) -> Option<u64> {
        self.of("PipeWire:Interface:Node")
            .find(|n| n["info"]["props"]["node.name"].as_str() == Some(name))
            .and_then(|n| id_of(&n["id"]))
    }

    fn ports(&self, node: u64, direction: &str) -> Vec<(u64, String)> {
        self.of("PipeWire:Interface:Port")
            .filter(|p| {
                id_of(&p["info"]["props"]["node.id"]) == Some(node)
                    && p["info"]["direction"].as_str() == Some(direction)
            })
            .filter_map(|p| {
                let channel = p["info"]["props"]["audio.channel"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                Some((id_of(&p["id"])?, channel))
            })
            .collect()
    }

    fn links(&self) -> Vec<(u64, u64, u64)> {
        self.of("PipeWire:Interface:Link")
            .filter_map(|l| {
                Some((
                    id_of(&l["id"])?,
                    id_of(&l["info"]["output-port-id"])?,
                    id_of(&l["info"]["input-port-id"])?,
                ))
            })
            .collect()
    }
}

fn pairs(ins: &[(u64, String)], outs: &[(u64, String)]) -> Vec<(u64, u64)> {
    let known = |c: &str| !c.is_empty() && c != "UNK";
    ins.iter()
        .enumerate()
        .map(|(i, (input, channel))| {
            let out = outs
                .iter()
                .find(|(_, c)| known(c) && c == channel)
                .unwrap_or(&outs[i % outs.len()]);
            (out.0, *input)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    Dump,
    Recorder,
    Anchor,
    Mic,
}

impl Missing {
    pub fn why(self) -> &'static str {
        match self {
            Self::Dump => "pw-dump did not answer",
            Self::Recorder => "the recorder's audio stream did not appear",
            Self::Anchor => "the silent stream that keeps the sound track running did not appear",
            Self::Mic => "the microphone is gone",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPlan {
    pub add: Vec<(u64, u64)>,
    pub remove: Vec<u64>,
}

impl LinkPlan {
    pub fn settled(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }
}

pub fn mic_plan(
    pw_dump: &str,
    pid: u32,
    mic: Option<&str>,
    anchor: Option<&str>,
    want: bool,
) -> Result<LinkPlan, Missing> {
    let graph = Graph::parse(pw_dump).ok_or(Missing::Dump)?;
    let recorder = graph
        .streams_of(pid)
        .first()
        .and_then(|n| id_of(&n["id"]))
        .ok_or(Missing::Recorder)?;
    let ins = graph.ports(recorder, "input");
    if ins.is_empty() {
        return Err(Missing::Recorder);
    }
    let mut wanted = Vec::new();
    if let Some(anchor) = anchor {
        let outs = graph
            .named(anchor)
            .map(|n| graph.ports(n, "output"))
            .unwrap_or_default();
        if outs.is_empty() {
            return Err(Missing::Anchor);
        }
        wanted.extend(pairs(&ins, &outs));
    }
    let mic_outs = mic
        .and_then(|name| graph.named(name))
        .map(|n| graph.ports(n, "output"))
        .unwrap_or_default();
    if want {
        if mic_outs.is_empty() {
            return Err(Missing::Mic);
        }
        wanted.extend(pairs(&ins, &mic_outs));
    }
    let links = graph.links();
    let add = wanted
        .into_iter()
        .filter(|pair| !links.iter().any(|(_, o, i)| (*o, *i) == *pair))
        .collect();
    let remove = links
        .iter()
        .filter(|(_, o, i)| {
            !want && mic_outs.iter().any(|(p, _)| p == o) && ins.iter().any(|(p, _)| p == i)
        })
        .map(|(id, _, _)| *id)
        .collect();
    Ok(LinkPlan { add, remove })
}

pub fn mic_stream(pw_dump: &str, pid: u32, mic: &str) -> Result<(u64, bool), Missing> {
    let graph = Graph::parse(pw_dump).ok_or(Missing::Dump)?;
    let outs = graph
        .named(mic)
        .map(|n| graph.ports(n, "output"))
        .unwrap_or_default();
    if outs.is_empty() {
        return Err(Missing::Mic);
    }
    let links = graph.links();
    graph
        .streams_of(pid)
        .into_iter()
        .find_map(|n| {
            let id = id_of(&n["id"])?;
            let ins = graph.ports(id, "input");
            let fed = links.iter().any(|(_, o, i)| {
                outs.iter().any(|(p, _)| p == o) && ins.iter().any(|(p, _)| p == i)
            });
            let keep = &n["info"]["props"]["state.restore-props"];
            let safe = keep.as_bool() == Some(false) || keep.as_str() == Some("false");
            fed.then_some((id, safe))
        })
        .ok_or(Missing::Recorder)
}

pub const PULSE_PROP: &str = "state.restore-props=false";

pub fn anchor_args(name: &str) -> [String; 2] {
    let quiet = "node.autoconnect=false state.restore-props=false node.description=screepy";
    [
        format!("--capture-props={quiet} node.name={name}-in"),
        format!("--playback-props={quiet} node.name={name}"),
    ]
}

struct Helper(Child);

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn anchor(name: &str) -> Option<Helper> {
    child::tie(&mut Command::new("pw-loopback"), Signal::TERM)
        .args(anchor_args(name))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
        .map(Helper)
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
    name: String,
    file: PathBuf,
    req: RecordRequest,
    native: bool,
    transform: Transform,
    config: Config,
    t: &'static Strings,
    pid: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    want_mic: Arc<AtomicBool>,
    fallback: Arc<AtomicBool>,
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
    MicLost(String),
    MicLocked(Why),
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

fn lose_mic(epoch: u64, why: &str) {
    crate::log_warn!("recording without the microphone: {why}");
    send(epoch, Event::MicLost(notify::detail(why)));
}

fn fix_mic(epoch: u64, why: &str) {
    crate::log_warn!("the microphone cannot be switched in this recording: {why}");
    send(epoch, Event::MicLocked(Why::Fixed));
}

const MIC_WAIT: Duration = Duration::from_secs(4);
const MIC_STEP: Duration = Duration::from_millis(100);
const MIC_WATCH: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
enum MicMode {
    Links { anchor: Option<String> },
    Stream,
}

enum Applied {
    Done,
    Pending(&'static str),
    Gone(Missing),
    Unsafe,
}

fn apply_mic(mode: &MicMode, pid: u32, mic: Option<&str>, want: bool, changed: bool) -> Applied {
    let Some(dump) = run("pw-dump", &[]) else {
        return Applied::Gone(Missing::Dump);
    };
    match mode {
        MicMode::Links { anchor } => {
            let plan = match mic_plan(&dump, pid, mic, anchor.as_deref(), want) {
                Ok(plan) => plan,
                Err(missing) => return Applied::Gone(missing),
            };
            if plan.settled() {
                return Applied::Done;
            }
            let mut why = "the links are being made";
            for (out, input) in &plan.add {
                if run("pw-link", &[&out.to_string(), &input.to_string()]).is_none() {
                    why = "pw-link could not connect it";
                }
            }
            for link in &plan.remove {
                if run("pw-link", &["-d", &link.to_string()]).is_none() {
                    why = "pw-link could not disconnect it";
                }
            }
            Applied::Pending(why)
        }
        MicMode::Stream => match mic.map(|mic| mic_stream(&dump, pid, mic)) {
            None => Applied::Gone(Missing::Mic),
            Some(Err(missing)) => Applied::Gone(missing),
            Some(Ok((_, false))) => Applied::Unsafe,
            Some(Ok(_)) if !changed => Applied::Done,
            Some(Ok((node, true))) => {
                let props = format!("{{ mute: {} }}", !want);
                match run("pw-cli", &["set-param", &node.to_string(), "Props", &props]) {
                    Some(_) => Applied::Done,
                    None => Applied::Pending("pw-cli could not mute it"),
                }
            }
        },
    }
}

fn tend_mic(
    epoch: u64,
    plan: &Plan,
    pid: u32,
    mode: MicMode,
    mic: Option<String>,
) -> Option<JoinHandle<()>> {
    let live = plan.pid.clone();
    let want_mic = plan.want_mic.clone();
    let fallback = plan.fallback.clone();
    std::thread::Builder::new()
        .name("screepy-record-mic".into())
        .spawn(move || {
            let anchored = matches!(&mode, MicMode::Links { anchor: Some(_) });
            let mut mic = mic;
            let mut applied = match mode {
                MicMode::Stream => Some(true),
                MicMode::Links { .. } if !anchored => Some(false),
                MicMode::Links { .. } => None,
            };
            let mut asked = applied;
            let mut since = Instant::now();
            let mut checked = Instant::now();
            while live.load(Ordering::SeqCst) == pid {
                let want = want_mic.load(Ordering::SeqCst);
                if asked != Some(want) {
                    asked = Some(want);
                    since = Instant::now();
                }
                let changed = applied != Some(want);
                if !changed && !(want && checked.elapsed() >= MIC_WATCH) {
                    std::thread::sleep(MIC_STEP);
                    continue;
                }
                if !changed {
                    since = Instant::now();
                }
                if want && mic.is_none() {
                    mic = mic_source();
                }
                let lose = |why: &str| {
                    want_mic.store(false, Ordering::SeqCst);
                    lose_mic(epoch, why);
                };
                match apply_mic(&mode, pid, mic.as_deref(), want, changed) {
                    Applied::Done => {
                        applied = Some(want);
                        checked = Instant::now();
                    }
                    Applied::Unsafe => {
                        fix_mic(epoch, "its stream would keep the mute for later recordings");
                        return;
                    }
                    Applied::Gone(Missing::Mic) if want => {
                        lose(if mic.is_none() {
                            "no default microphone found (wpctl inspect @DEFAULT_AUDIO_SOURCE@)"
                        } else {
                            Missing::Mic.why()
                        });
                        if mode == MicMode::Stream {
                            return;
                        }
                    }
                    Applied::Gone(missing) if since.elapsed() >= MIC_WAIT => {
                        if anchored && applied.is_none() {
                            crate::log_warn!(
                                "no switchable sound track: {}; recording the microphone directly",
                                missing.why()
                            );
                            fallback.store(true, Ordering::SeqCst);
                            kill(pid);
                            return;
                        }
                        if want {
                            lose(&format!("it could not be mixed in: {}", missing.why()));
                        } else {
                            applied = Some(false);
                        }
                    }
                    Applied::Pending(why) if since.elapsed() >= MIC_WAIT => {
                        if want {
                            lose(&format!("it could not be mixed in: {why}"));
                        } else {
                            fix_mic(epoch, why);
                            return;
                        }
                    }
                    Applied::Gone(_) | Applied::Pending(_) => {}
                }
                std::thread::sleep(MIC_STEP);
            }
        })
        .ok()
}

struct Found {
    sink: Option<String>,
    mic: Option<String>,
}

fn find_audio(epoch: u64, plan: &Plan) -> Found {
    let req = &plan.req;
    let sink = if req.audio { audio_sink() } else { None };
    if req.audio && sink.is_none() {
        crate::log_info!(
            "recording without audio: no default audio output found (wpctl inspect @DEFAULT_AUDIO_SINK@)"
        );
    }
    let want = plan.want_mic.load(Ordering::SeqCst);
    let mic = if req.mic || want { mic_source() } else { None };
    if want {
        if mic.is_none() {
            plan.want_mic.store(false, Ordering::SeqCst);
            lose_mic(
                epoch,
                "no default microphone found (wpctl inspect @DEFAULT_AUDIO_SOURCE@)",
            );
        } else if mic_is_muted() {
            crate::log_warn!(
                "the microphone is muted (wpctl get-volume @DEFAULT_AUDIO_SOURCE@); it records silence until it is unmuted"
            );
        }
    }
    Found { sink, mic }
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

fn retry_muted(epoch: u64, plan: &Plan, audio: &mut Audio, ran: Duration, tail: &str) -> bool {
    let stopped = plan.stop.load(Ordering::SeqCst);
    if !audio_at_fault(audio.any(), stopped, ran) {
        return false;
    }
    match audio.degrade() {
        Some(Lost::Switch) => fix_mic(epoch, &format!("{} stopped at once: {tail}", plan.tool())),
        Some(Lost::Mic) => lose_mic(
            epoch,
            &format!(
                "{} stopped at once when asked for the microphone too: {tail}",
                plan.tool()
            ),
        ),
        Some(Lost::All) => mute(
            epoch,
            &format!(
                "{} stopped at once when asked for audio: {tail}",
                plan.tool()
            ),
        ),
        None => return false,
    }
    true
}

fn record(epoch: u64, plan: &Plan) -> Result<()> {
    let (fps, found) = if plan.kind == Kind::Gif {
        for ext in [".mp4", ".mov"] {
            clear("screepy-rec-", ext);
        }
        (
            plan.config.gif.fps,
            Found {
                sink: None,
                mic: None,
            },
        )
    } else {
        (plan.config.video.fps, find_audio(epoch, plan))
    };
    if plan.native {
        return record_native(epoch, plan, fps.max(1), found);
    }
    if matches!(capture::support(), Ok(s) if !s.wlr) {
        bail!(
            "this compositor offers neither wlr-screencopy-v1 nor ext-image-copy-capture-v1, \
so the screen cannot be recorded"
        );
    }
    let track = plan.kind == Kind::Video && found.sink.is_none() && plan.req.mic;
    let name = format!("screepy-anchor-{}-{epoch}", std::process::id());
    let mut helper = if track { anchor(&name) } else { None };
    let mut audio = Audio {
        sink: found.sink.clone(),
        mic: None,
        anchor: helper.as_ref().map(|_| name.clone()),
    };
    let direct = |audio: &mut Audio| {
        if track && plan.want_mic.load(Ordering::SeqCst) {
            audio.mic = found.mic.clone();
        }
    };
    if track && helper.is_none() {
        fix_mic(epoch, "pw-loopback is not available");
        direct(&mut audio);
    }
    if plan.kind == Kind::Video && found.sink.is_none() && !track {
        send(epoch, Event::MicLocked(Why::NoTrack));
    }
    let mut announced = false;
    loop {
        let mut aim = target(&plan.req);
        aim.extend(wf_turn(plan.transform));
        let args = wf_args(&aim, fps, plan.config.video.quality, &audio, &plan.file);
        let began = Instant::now();
        let mut command = Command::new("wf-recorder");
        if audio.anchor.is_some() {
            command.env("PIPEWIRE_AUTOCONNECT", "false");
        }
        let mut child = child::tie(&mut command, Signal::INT)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::tools::spawn_error("wf-recorder", e))?;
        let watcher = child.stderr.take().and_then(watch);
        started(epoch, plan, child.id(), &mut announced);
        let tender = (audio.sink.is_some() || audio.anchor.is_some())
            .then(|| {
                let mode = MicMode::Links {
                    anchor: audio.anchor.clone(),
                };
                tend_mic(epoch, plan, child.id(), mode, found.mic.clone())
            })
            .flatten();
        let ended = ended(plan, &mut child, watcher);
        let ran = began.elapsed();
        if let Some(tender) = tender {
            let _ = tender.join();
        }
        let tail = ended?;
        let stopped = plan.stop.load(Ordering::SeqCst);
        if plan.fallback.swap(false, Ordering::SeqCst) && !stopped {
            audio.anchor = None;
            helper = None;
            fix_mic(epoch, "the sound track could not be set up");
            direct(&mut audio);
            continue;
        }
        if retry_muted(epoch, plan, &mut audio, ran, &tail) {
            if audio.anchor.is_none() && helper.take().is_some() {
                direct(&mut audio);
            }
            continue;
        }
        drop(helper);
        plan.note(tail);
        return Ok(());
    }
}

fn record_native(epoch: u64, plan: &Plan, fps: u32, found: Found) -> Result<()> {
    let mut stream = capture::Stream::open(&plan.req.output.name, true)?;
    let first = stream
        .next(Instant::now() + Duration::from_secs(2), None)?
        .ok_or_else(|| anyhow::anyhow!("the compositor sent no frame"))?;
    let (w, h) = stream.size();
    let crop = stream_crop(&plan.req, w, h)
        .ok_or_else(|| anyhow::anyhow!("the recorded area is empty"))?;
    let mut latest = image::imageops::crop_imm(&first, crop.x, crop.y, crop.w, crop.h).to_image();
    drop(first);
    let mut audio = Audio {
        sink: found.sink,
        mic: found.mic.filter(|_| plan.want_mic.load(Ordering::SeqCst)),
        anchor: None,
    };
    if audio.any() && !ffmpeg_has_pulse() {
        mute(epoch, "this ffmpeg build has no pulse input");
        audio = Audio::default();
    }
    let queue = audio.any() && ffmpeg_wants_queue();
    if plan.kind == Kind::Video && audio.mic.is_none() {
        send(epoch, Event::MicLocked(Why::NoTrack));
    }
    let mut announced = false;
    loop {
        let args = native_args(
            plan.kind,
            (crop.w, crop.h),
            fps,
            plan.config.video.quality,
            &audio,
            queue,
            &plan.file,
        );
        let began = Instant::now();
        let mut command = Command::new("ffmpeg");
        if audio.any() {
            command.env("PULSE_PROP", PULSE_PROP);
        }
        let mut child = child::tie(&mut command, Signal::INT)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| crate::tools::spawn_error("ffmpeg", e))?;
        let stdin = child.stdin.take().expect("ffmpeg stdin is piped");
        let watcher = child.stderr.take().and_then(watch);
        started(epoch, plan, child.id(), &mut announced);
        let tender = audio
            .mic
            .clone()
            .and_then(|mic| tend_mic(epoch, plan, child.id(), MicMode::Stream, Some(mic)));
        feed(stdin, &mut child, &mut stream, &mut latest, crop, fps);
        let ended = ended(plan, &mut child, watcher);
        let ran = began.elapsed();
        if let Some(tender) = tender {
            let _ = tender.join();
        }
        let tail = ended?;
        if retry_muted(epoch, plan, &mut audio, ran, &tail) {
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
        let out = files::unique(&files::videos(&plan.config, plan.t)?, &plan.name, "gif");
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
    mic: Option<ToolButton>,
    stop: ToolButton,
}

fn mic_tip(t: &Strings, view: MicView) -> &'static str {
    match view {
        MicView::Hidden => "",
        MicView::On => t.mic_live,
        MicView::Off => t.mic_idle,
        MicView::Locked {
            why: Why::NoTrack, ..
        } => t.mic_no_track,
        MicView::Locked {
            why: Why::Fixed, ..
        } => t.mic_fixed,
        MicView::Locked { why: Why::Lost, .. } => t.mic_gone,
    }
}

struct Session {
    epoch: u64,
    req: RecordRequest,
    phase: Rc<Cell<Phase>>,
    countdown: Cell<u32>,
    elapsed: Cell<u32>,
    stop_asked: Cell<bool>,
    muted: RefCell<Option<String>>,
    mic_lost: RefCell<Option<String>>,
    mic: Cell<MicView>,
    timer: RefCell<Option<glib::SourceId>>,
    plan: RefCell<Option<Plan>>,
    worker: RefCell<Option<JoinHandle<()>>>,
    indicator: Option<Indicator>,
    spotlight: RefCell<Option<Spotlight>>,
}

impl Session {
    fn sync(&self, t: &Strings) {
        if let Some(sp) = self.spotlight.borrow().as_ref() {
            sp.follow(self.phase.get());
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
        if let Some(mic) = &ind.mic {
            let view = self.mic.get();
            mic.set_icon(view.icon());
            mic.set_tip(mic_tip(t, view), "");
            for (class, on) in [
                ("mic-live", view.on()),
                ("mic-off", !view.on()),
                ("locked", !view.switchable()),
            ] {
                if on {
                    mic.button.add_css_class(class);
                } else {
                    mic.button.remove_css_class(class);
                }
            }
            mic.button
                .set_visible(view != MicView::Hidden && self.phase.get() != Phase::Saving);
        }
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
        if let Some(sp) = self.spotlight.borrow().as_ref() {
            sp.dismiss();
        }
    }

    fn drop_now(&self) {
        self.close();
        if let Some(sp) = self.spotlight.borrow().as_ref() {
            sp.remove();
        }
    }
}

// ---- spotlight

const SPOT_GAP: f64 = 2.0;
const SPOT_EDGE: f64 = 1.0;
const SPOT_BORDER: f64 = 2.0;
const SPOT_HALO: f32 = 0.55;

pub fn spot(area: &Rect, k: f64) -> Rect {
    let d = (SPOT_GAP / k.clamp(0.25, 1.0)).ceil();
    let (x, y) = (area.x.floor() - d, area.y.floor() - d);
    let (r, b) = (area.right().ceil() + d, area.bottom().ceil() + d);
    Rect::new(x, y, r - x, b - y)
}

pub fn spot_shows(spot: &Rect, screen: (f64, f64)) -> bool {
    spot.x > 0.0 || spot.y > 0.0 || spot.right() < screen.0 || spot.bottom() < screen.1
}

pub fn blend(a: Color, b: Color, t: f64) -> Color {
    let t = t.clamp(0.0, 1.0) as f32;
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Color {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: mix(a.a, b.a),
    }
}

struct Spotlight {
    window: gtk4::Window,
    paint: PaintArea,
    level: Rc<Cell<f64>>,
    live: Rc<Cell<f64>>,
    strength: Rc<Cell<f64>>,
    mode: Rc<Cell<Highlight>>,
    fade: Anim,
    settle: Anim,
    settled: Cell<bool>,
    leaving: Cell<bool>,
    ms: (u32, u32),
}

impl Spotlight {
    fn glide(
        &self,
        anim: &Anim,
        value: &Rc<Cell<f64>>,
        to: f64,
        ms: u32,
        then: impl FnOnce() + 'static,
    ) {
        let from = value.get();
        let value = value.clone();
        let paint = self.paint.clone();
        anim.start(
            ms,
            anim::out_cubic,
            move |p| {
                value.set(anim::lerp(from, to, p));
                paint.queue_draw();
            },
            then,
        );
    }

    fn follow(&self, phase: Phase) {
        match phase {
            Phase::Countdown => {}
            Phase::Starting | Phase::Recording => {
                if !self.settled.replace(true) {
                    self.glide(&self.settle, &self.live, 1.0, self.ms.1, || {});
                }
            }
            Phase::Saving => self.dismiss(),
        }
    }

    fn restyle(&self, mode: Highlight, strength: f64) {
        if marks(mode, strength) {
            self.mode.set(mode);
            self.strength.set(strength);
            self.paint.queue_draw();
        } else {
            self.dismiss();
        }
    }

    fn dismiss(&self) {
        if self.leaving.replace(true) {
            return;
        }
        let window = self.window.clone();
        self.glide(&self.fade, &self.level, 0.0, self.ms.0, move || {
            window.destroy();
        });
    }

    fn remove(&self) {
        self.leaving.set(true);
        self.fade.stop();
        self.settle.stop();
        self.window.destroy();
    }
}

pub fn marks(mode: Highlight, strength: f64) -> bool {
    match mode {
        Highlight::Dim => strength > 0.0,
        Highlight::Border => true,
        Highlight::Off => false,
    }
}

pub fn rim(spot: &Rect, width: f64) -> Rect {
    Rect::new(
        spot.x - width,
        spot.y - width,
        spot.w + 2.0 * width,
        spot.h + 2.0 * width,
    )
}

fn spotlight(app: &Rc<App>, req: &RecordRequest) -> Option<Spotlight> {
    let (mode, strength) = {
        let config = app.config.borrow();
        (config.highlight(req.kind), config.dim(req.kind))
    };
    if req.full || !marks(mode, strength) {
        return None;
    }
    let spot = spot(&req.area, req.k);
    if !spot_shows(&spot, (req.output.width, req.output.height)) {
        return None;
    }
    let scr = ui::monitor_named(&req.output.name)?;
    let window = surface::layer_window(app, &scr, KeyboardMode::None);
    surface::fullscreen(&window);
    surface::click_through(&window);
    let paint = PaintArea::new();
    paint.set_can_target(false);
    window.set_child(Some(&paint));
    let level = Rc::new(Cell::new(0.0_f64));
    let live = Rc::new(Cell::new(0.0_f64));
    let app_w = Rc::downgrade(app);
    let strength = Rc::new(Cell::new(strength));
    let mode = Rc::new(Cell::new(mode));
    let (level_d, live_d, strength_d, mode_d) =
        (level.clone(), live.clone(), strength.clone(), mode.clone());
    paint.set_draw(move |_, s, w, h| {
        let Some(app) = app_w.upgrade() else {
            return;
        };
        let t = app.theme.borrow();
        let shown = level_d.get().clamp(0.0, 1.0) as f32;
        if shown <= 0.0 {
            return;
        }
        if mode_d.get() == Highlight::Border {
            let halo = t.c("scrimRecord").with_alpha(SPOT_HALO * shown);
            draw::border(s, &rim(&spot, SPOT_BORDER + 1.0), 0.0, 1.0, halo);
            let edge = blend(t.c("frame"), t.c("hot"), live_d.get());
            let r = rim(&spot, SPOT_BORDER);
            draw::border(s, &r, 0.0, SPOT_BORDER, edge.with_alpha(edge.a * shown));
            return;
        }
        let dim = t.c("scrimRecord");
        let strength = strength_d.get() as f32;
        draw::scrim(s, w, h, &spot, dim.with_alpha(strength * shown));
        let edge = blend(t.c("frame"), t.c("guide"), live_d.get());
        let r = rim(&spot, SPOT_EDGE);
        draw::border(s, &r, 0.0, SPOT_EDGE, edge.with_alpha(edge.a * shown));
    });
    let ms = {
        let t = app.theme.borrow();
        (t.m.anim * 3 / 2, t.m.anim * 2)
    };
    let sp = Spotlight {
        window,
        paint,
        level,
        live,
        strength,
        mode,
        fade: Anim::new(),
        settle: Anim::new(),
        settled: Cell::new(false),
        leaving: Cell::new(false),
        ms,
    };
    sp.window.present();
    sp.glide(&sp.fade, &sp.level, 1.0, sp.ms.0, || {});
    Some(sp)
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
    let actions = bar.group();
    let view = MicView::initial(req.kind, req.audio, req.mic);
    let mic = (view != MicView::Hidden).then(|| {
        let mic = ToolButton::new(view.icon(), mic_tip(app.t, view), "");
        let app_m = Rc::downgrade(app);
        mic.on_click(move || {
            if let Some(app) = app_m.upgrade() {
                app.recorder.toggle_mic(&app);
            }
        });
        actions.add(&mic.button);
        mic
    });
    let stop = ToolButton::new("check", app.t.rec_stop, "");
    actions.add(&stop.button);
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
        mic,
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

    pub fn restyle(&self, config: &Config) {
        let Some(se) = self.current() else {
            return;
        };
        let (mode, strength) = (config.highlight(se.req.kind), config.dim(se.req.kind));
        let live = se
            .spotlight
            .borrow()
            .as_ref()
            .is_some_and(|sp| !sp.leaving.get());
        if live {
            if let Some(sp) = se.spotlight.borrow().as_ref() {
                sp.restyle(mode, strength);
            }
        } else if marks(mode, strength)
            && se.phase.get() != Phase::Saving
            && let Some(app) = app::current()
            && let Some(sp) = spotlight(&app, &se.req)
        {
            sp.follow(se.phase.get());
            if let Some(old) = se.spotlight.replace(Some(sp)) {
                old.remove();
            }
            if let Some(ind) = &se.indicator {
                ind.window.set_visible(false);
                ind.window.set_visible(true);
            }
        }
        if let Some(ind) = &se.indicator {
            ind.dot.queue_draw();
        }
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
        let spotlight = spotlight(app, &req);
        let ind = indicator(app, &req, phase.clone());
        let view = MicView::initial(req.kind, req.audio, req.mic);
        let delay = req.delay;
        let se = Rc::new(Session {
            epoch,
            req,
            phase,
            countdown: Cell::new(delay),
            elapsed: Cell::new(0),
            stop_asked: Cell::new(false),
            muted: RefCell::new(None),
            mic_lost: RefCell::new(None),
            mic: Cell::new(view),
            timer: RefCell::new(None),
            plan: RefCell::new(None),
            worker: RefCell::new(None),
            indicator: ind,
            spotlight: RefCell::new(spotlight),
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
        let name = files::name(&config, se.req.kind);
        let transform = capture::output_transform(&se.req.output.name);
        let native = use_native(transform);
        se.mic.set(se.mic.get().at_begin(native));
        se.sync(app.t);
        let file = if se.req.kind == Kind::Gif {
            let ext = if native { "mov" } else { "mp4" };
            Ok(files::runtime_dir().join(format!("screepy-rec-{stamp}.{ext}")))
        } else {
            files::videos(&config, app.t).map(|d| files::unique(&d, &name, "mp4"))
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
            name,
            file,
            req: se.req.clone(),
            native,
            transform,
            config,
            t: app.t,
            pid: Arc::new(AtomicU32::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
            want_mic: Arc::new(AtomicBool::new(se.mic.get().on())),
            fallback: Arc::new(AtomicBool::new(false)),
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
        se.drop_now();
        let Some(worker) = se.worker.take() else {
            return;
        };
        se.interrupt();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn toggle_mic(&self, app: &Rc<App>) {
        let Some(se) = self.current() else {
            return;
        };
        let view = se.mic.get().clicked();
        if view == se.mic.get() || se.phase.get() == Phase::Saving {
            return;
        }
        se.mic.set(view);
        if let Some(plan) = se.plan.borrow().as_ref() {
            plan.want_mic.store(view.on(), Ordering::SeqCst);
        }
        se.sync(app.t);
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
                se.mic.set(se.mic.get().locked(false, Why::NoTrack));
                se.sync(t);
            }
            Event::MicLost(why) => {
                se.mic_lost.replace(Some(why));
                se.mic.set(se.mic.get().locked(false, Why::Lost));
                se.sync(t);
            }
            Event::MicLocked(why) => {
                let view = se.mic.get();
                se.mic.set(match why {
                    Why::Fixed => view.fixed(),
                    other => view.locked(false, other),
                });
                se.sync(t);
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
                            let mic_lost = se.mic_lost.take();
                            if let Some(why) = se.muted.take() {
                                let why = notify::with_hint(&why, t.log_hint);
                                notify::send(t.app_rec, t.rec_no_audio, &why);
                            } else if let Some(why) = mic_lost {
                                let why = notify::with_hint(&why, t.log_hint);
                                notify::send(t.app_rec, t.rec_no_mic, &why);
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

fn kill(pid: u32) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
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
            mic: false,
        }
    }

    fn audio(sink: Option<&str>, mic: Option<&str>) -> Audio {
        Audio {
            sink: sink.map(str::to_owned),
            mic: mic.map(str::to_owned),
            anchor: None,
        }
    }

    #[test]
    fn target_is_global_and_even() {
        assert_eq!(target(&req(false, 2.0)), ["-g", "2021,50 302x202"]);
        assert_eq!(target(&req(true, 2.0)), ["-o", "DP-2"]);
    }

    #[test]
    fn turned_outputs_record_natively_when_frames_say_how() {
        assert!(!prefers_native(true, true, false, false));
        assert!(prefers_native(true, true, false, true));
        assert!(!prefers_native(false, true, false, true));
        assert!(prefers_native(true, false, false, false));
        assert!(prefers_native(false, false, true, false));
        assert!(!prefers_native(false, false, false, true));
    }

    #[test]
    fn recorder_filter_turns_frames_upright() {
        use image::imageops;
        assert!(wf_turn(Transform::Normal).is_empty());
        let mut raw = image::RgbaImage::new(3, 2);
        for (i, p) in raw.pixels_mut().enumerate() {
            *p = image::Rgba([i as u8, 0, 0, 255]);
        }
        for t in [
            Transform::_90,
            Transform::_180,
            Transform::_270,
            Transform::Flipped,
            Transform::Flipped90,
            Transform::Flipped180,
            Transform::Flipped270,
        ] {
            let args = wf_turn(t);
            assert_eq!(args[0], "-F");
            let mut img = raw.clone();
            for step in args[1].split(',') {
                img = match step {
                    "hflip" => imageops::flip_horizontal(&img),
                    "vflip" => imageops::flip_vertical(&img),
                    "transpose=clock" => imageops::rotate90(&img),
                    "transpose=cclock" => imageops::rotate270(&img),
                    other => panic!("unknown filter {other}"),
                };
            }
            assert_eq!(
                img,
                crate::capture::pixels::untransform(raw.clone(), t),
                "{t:?}"
            );
        }
    }

    #[test]
    fn recorder_arguments() {
        let a = wf_args(
            &["-g".into(), "0,0 10x10".into()],
            60,
            20,
            &audio(Some("alsa_output.usb"), None),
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
            &Audio::default(),
            Path::new("x.mp4"),
        );
        assert!(!b.iter().any(|s| s.starts_with("--audio")));
        assert!(b.contains(&"crf=23".to_owned()));
    }

    #[test]
    fn microphone_arguments() {
        let g = ["-g".to_owned(), "0,0 10x10".to_owned()];
        let wf = |a: &Audio| wf_args(&g, 60, 20, a, Path::new("a.mp4")).join(" ");
        assert!(
            wf(&audio(None, Some("usb_mic")))
                .contains("--audio-backend=pipewire --audio=usb_mic -c")
        );
        assert!(wf(&audio(Some("out"), Some("usb_mic"))).contains("--audio=out.monitor -c"));
        assert!(!wf(&audio(Some("out"), Some("usb_mic"))).contains("usb_mic"));
        let native = |a: &Audio, queue: bool| {
            native_args(Kind::Video, (10, 10), 30, 20, a, queue, Path::new("a.mp4")).join(" ")
        };
        assert_eq!(
            native(&audio(None, Some("usb_mic")), false),
            "-nostdin -y -loglevel error -f rawvideo -pix_fmt rgba -video_size 10x10 \
             -framerate 30 -i pipe:0 -f pulse -i usb_mic \
             -c:v libx264 -preset veryfast -crf 20 -color_range tv -pix_fmt yuv420p \
             -c:a aac -ac 2 a.mp4"
        );
        let both = native(&audio(Some("out"), Some("usb_mic")), true);
        assert!(both.contains(
            "-i pipe:0 -thread_queue_size 1024 -f pulse -i out.monitor \
             -thread_queue_size 1024 -f pulse -i usb_mic -c:v"
        ));
        assert!(both.ends_with(
            "-filter_complex [1:a][2:a]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0,\
alimiter=limit=0.9:level=false[a] -map 0:v -map [a] -c:a aac -ac 2 a.mp4"
        ));
        let system = native(&audio(Some("out"), None), false);
        assert!(!system.contains("-ac") && !system.contains("-map"));
    }

    #[test]
    fn audio_falls_back_one_step_at_a_time() {
        let mut a = audio(Some("out"), Some("mic"));
        assert!(a.both() && a.any());
        assert_eq!(a.degrade(), Some(Lost::Mic));
        assert_eq!(a, audio(Some("out"), None));
        assert_eq!(a.degrade(), Some(Lost::All));
        assert_eq!(a, Audio::default());
        assert_eq!(a.degrade(), None);
        let mut only_mic = audio(None, Some("mic"));
        assert_eq!(only_mic.wf_device().as_deref(), Some("mic"));
        assert_eq!(only_mic.pulse_inputs(), ["mic"]);
        assert_eq!(only_mic.degrade(), Some(Lost::All));
        assert!(!only_mic.any());
        assert_eq!(
            audio(Some("out"), Some("mic")).pulse_inputs(),
            ["out.monitor", "mic"]
        );
        assert_eq!(Audio::default().wf_device(), None);
        assert!(is_muted("Volume: 0.40 [MUTED]\n"));
        assert!(!is_muted("Volume: 1.00\n"));
    }

    const GRAPH: &str = r#"[
      {"id":58,"type":"PipeWire:Interface:Client","info":{"props":{"application.process.id":4242,"pipewire.sec.pid":4242}}},
      {"id":90,"type":"PipeWire:Interface:Client","info":{"props":{"application.process.id":"7","pipewire.sec.pid":7}}},
      {"id":44,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"usb_mic","media.class":"Audio/Source"}}},
      {"id":49,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"out","media.class":"Audio/Sink"}}},
      {"id":30,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"anchor","media.class":"Stream/Output/Audio"}}},
      {"id":55,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"wf-recorder","media.class":"Stream/Input/Audio","client.id":58,"state.restore-props":false}}},
      {"id":91,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"wf-recorder","media.class":"Stream/Input/Audio","client.id":90}}},
      {"id":31,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":30,"audio.channel":"FL"}}},
      {"id":32,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":30,"audio.channel":"FR"}}},
      {"id":45,"type":"PipeWire:Interface:Port","info":{"direction":"input","props":{"node.id":44,"audio.channel":"MONO"}}},
      {"id":50,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":44,"audio.channel":"MONO"}}},
      {"id":57,"type":"PipeWire:Interface:Port","info":{"direction":"input","props":{"node.id":55,"audio.channel":"FL"}}},
      {"id":63,"type":"PipeWire:Interface:Port","info":{"direction":"input","props":{"node.id":55,"audio.channel":"FR"}}},
      {"id":64,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":55,"audio.channel":"FL"}}},
      {"id":92,"type":"PipeWire:Interface:Port","info":{"direction":"input","props":{"node.id":91,"audio.channel":"FL"}}},
      {"id":70,"type":"PipeWire:Interface:Link","info":{"output-port-id":46,"input-port-id":57}}
    ]"#;

    fn links(add: &[(u64, u64)], remove: &[u64]) -> Result<LinkPlan, Missing> {
        Ok(LinkPlan {
            add: add.to_vec(),
            remove: remove.to_vec(),
        })
    }

    #[test]
    fn microphone_is_linked_to_the_recorder_stream() {
        let plan = |dump: &str, pid: u32, mic: &str| mic_plan(dump, pid, Some(mic), None, true);
        assert_eq!(
            plan(GRAPH, 4242, "usb_mic"),
            links(&[(50, 57), (50, 63)], &[])
        );
        assert_eq!(plan(GRAPH, 7, "usb_mic"), links(&[(50, 92)], &[]));
        assert_eq!(plan(GRAPH, 4242, "other_mic"), Err(Missing::Mic));
        assert_eq!(plan(GRAPH, 1, "usb_mic"), Err(Missing::Recorder));
        assert_eq!(plan("not json", 4242, "usb_mic"), Err(Missing::Dump));
        assert_eq!(mic_plan(GRAPH, 4242, None, None, true), Err(Missing::Mic));
        let half = GRAPH.replace(
            r#""output-port-id":46,"input-port-id":57"#,
            r#""output-port-id":50,"input-port-id":57"#,
        );
        assert_eq!(plan(&half, 4242, "usb_mic"), links(&[(50, 63)], &[]));
        let stereo = GRAPH.replace(
            r#"{"id":50,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":44,"audio.channel":"MONO"}}},"#,
            r#"{"id":50,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":44,"audio.channel":"FR"}}},
               {"id":51,"type":"PipeWire:Interface:Port","info":{"direction":"output","props":{"node.id":44,"audio.channel":"FL"}}},"#,
        );
        assert_eq!(
            plan(&stereo, 4242, "usb_mic"),
            links(&[(51, 57), (50, 63)], &[])
        );
        let no_ports = GRAPH.replace(r#""node.id":55"#, r#""node.id":555"#);
        assert_eq!(plan(&no_ports, 4242, "usb_mic"), Err(Missing::Recorder));
    }

    #[test]
    fn microphone_is_unlinked_without_touching_other_links() {
        let live = GRAPH.replace(
            r#"{"id":70,"type":"PipeWire:Interface:Link","info":{"output-port-id":46,"input-port-id":57}}"#,
            r#"{"id":70,"type":"PipeWire:Interface:Link","info":{"output-port-id":46,"input-port-id":57}},
               {"id":71,"type":"PipeWire:Interface:Link","info":{"output-port-id":50,"input-port-id":57}},
               {"id":72,"type":"PipeWire:Interface:Link","info":{"output-port-id":50,"input-port-id":63}},
               {"id":73,"type":"PipeWire:Interface:Link","info":{"output-port-id":50,"input-port-id":92}}"#,
        );
        let off = |dump: &str, mic: Option<&str>| mic_plan(dump, 4242, mic, None, false);
        assert_eq!(off(&live, Some("usb_mic")), links(&[], &[71, 72]));
        assert_eq!(off(GRAPH, Some("usb_mic")), links(&[], &[]));
        assert_eq!(off(&live, None), links(&[], &[]));
        assert_eq!(off(&live, Some("gone_mic")), links(&[], &[]));
        assert!(
            mic_plan(&live, 4242, Some("usb_mic"), None, true)
                .unwrap()
                .settled()
        );
    }

    #[test]
    fn a_silent_anchor_keeps_a_microphone_only_track_running() {
        let plan =
            |dump: &str, want: bool| mic_plan(dump, 4242, Some("usb_mic"), Some("anchor"), want);
        assert_eq!(plan(GRAPH, false), links(&[(31, 57), (32, 63)], &[]));
        assert_eq!(
            plan(GRAPH, true),
            links(&[(31, 57), (32, 63), (50, 57), (50, 63)], &[])
        );
        let running = GRAPH.replace(
            r#"{"id":70,"type":"PipeWire:Interface:Link","info":{"output-port-id":46,"input-port-id":57}}"#,
            r#"{"id":80,"type":"PipeWire:Interface:Link","info":{"output-port-id":31,"input-port-id":57}},
               {"id":81,"type":"PipeWire:Interface:Link","info":{"output-port-id":32,"input-port-id":63}},
               {"id":82,"type":"PipeWire:Interface:Link","info":{"output-port-id":50,"input-port-id":57}},
               {"id":83,"type":"PipeWire:Interface:Link","info":{"output-port-id":50,"input-port-id":63}}"#,
        );
        assert!(plan(&running, true).unwrap().settled());
        assert_eq!(plan(&running, false), links(&[], &[82, 83]));
        assert_eq!(
            mic_plan(GRAPH, 4242, Some("usb_mic"), Some("nowhere"), false),
            Err(Missing::Anchor)
        );
        assert_eq!(
            mic_plan(&running, 4242, Some("gone"), Some("anchor"), true),
            Err(Missing::Mic)
        );
        let unnamed = GRAPH
            .replace(
                r#""node.id":55,"audio.channel":"FL""#,
                r#""node.id":55,"audio.channel":"UNK""#,
            )
            .replace(r#""node.id":55,"audio.channel":"FR""#, r#""node.id":55"#);
        assert_eq!(
            mic_plan(&unnamed, 4242, None, Some("anchor"), false),
            links(&[(31, 57), (32, 63)], &[])
        );
        let args = anchor_args("screepy-anchor-1-2");
        assert!(
            args[0].starts_with("--capture-props=node.autoconnect=false state.restore-props=false")
        );
        assert!(args[0].ends_with("node.name=screepy-anchor-1-2-in"));
        assert!(args[1].ends_with("node.name=screepy-anchor-1-2"));
        let managed = Audio {
            anchor: Some("screepy-anchor-1-2".into()),
            ..Audio::default()
        };
        let wf = wf_args(
            &["-o".into(), "X".into()],
            60,
            20,
            &managed,
            Path::new("a.mp4"),
        )
        .join(" ");
        assert!(wf.contains("--audio-backend=pipewire --audio -c libx264"));
        let mut failing = managed.clone();
        assert_eq!(failing.degrade(), Some(Lost::Switch));
        assert_eq!(failing, Audio::default());
    }

    #[test]
    fn the_ffmpeg_microphone_stream_is_found_and_checked() {
        let fed = GRAPH.replace(
            r#""output-port-id":46,"input-port-id":57"#,
            r#""output-port-id":50,"input-port-id":57"#,
        );
        assert_eq!(mic_stream(&fed, 4242, "usb_mic"), Ok((55, true)));
        assert_eq!(mic_stream(GRAPH, 4242, "usb_mic"), Err(Missing::Recorder));
        assert_eq!(mic_stream(&fed, 4242, "gone"), Err(Missing::Mic));
        assert_eq!(mic_stream("x", 4242, "usb_mic"), Err(Missing::Dump));
        let kept = fed.replace(r#","state.restore-props":false"#, "");
        assert_eq!(mic_stream(&kept, 4242, "usb_mic"), Ok((55, false)));
        let text = fed.replace(
            r#""state.restore-props":false"#,
            r#""state.restore-props":"false""#,
        );
        assert_eq!(mic_stream(&text, 4242, "usb_mic"), Ok((55, true)));
        assert_eq!(PULSE_PROP, "state.restore-props=false");
    }

    #[test]
    fn the_microphone_button_follows_its_rules() {
        let no_track = MicView::Locked {
            on: false,
            why: Why::NoTrack,
        };
        assert_eq!(MicView::initial(Kind::Video, true, true), MicView::On);
        assert_eq!(MicView::initial(Kind::Video, false, true), MicView::On);
        assert_eq!(MicView::initial(Kind::Video, true, false), MicView::Off);
        assert_eq!(MicView::initial(Kind::Video, false, false), no_track);
        assert_eq!(MicView::initial(Kind::Gif, true, true), MicView::Hidden);
        assert_eq!(MicView::On.clicked(), MicView::Off);
        assert_eq!(MicView::Off.clicked(), MicView::On);
        assert_eq!(no_track.clicked(), no_track);
        assert_eq!(MicView::Hidden.clicked(), MicView::Hidden);
        assert_eq!(MicView::Off.at_begin(true), no_track);
        assert_eq!(MicView::Off.at_begin(false), MicView::Off);
        assert_eq!(MicView::On.at_begin(true), MicView::On);
        assert_eq!(
            MicView::On.fixed(),
            MicView::Locked {
                on: true,
                why: Why::Fixed
            }
        );
        assert!(MicView::On.fixed().on() && !MicView::On.fixed().switchable());
        assert_eq!(MicView::On.fixed().clicked(), MicView::On.fixed());
        let lost = MicView::On.locked(false, Why::Lost);
        assert!(!lost.on() && !lost.switchable());
        assert_eq!(lost.icon(), "mic-off");
        assert_eq!(MicView::On.icon(), "mic");
        assert_eq!(MicView::Off.icon(), "mic-off");
        assert_eq!(MicView::Hidden.locked(false, Why::Lost), MicView::Hidden);
        assert_eq!(MicView::Hidden.fixed(), MicView::Hidden);
        for s in [&crate::i18n::EN, &crate::i18n::TR] {
            let tips = [
                mic_tip(s, MicView::On),
                mic_tip(s, MicView::Off),
                mic_tip(s, no_track),
                mic_tip(s, MicView::On.fixed()),
                mic_tip(s, lost),
            ];
            for (i, a) in tips.iter().enumerate() {
                assert!(!a.is_empty());
                assert!(tips.iter().skip(i + 1).all(|b| a != b));
            }
        }
    }

    #[test]
    fn native_arguments() {
        let v = native_args(
            Kind::Video,
            (602, 402),
            30,
            20,
            &audio(Some("alsa_output.usb"), None),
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
            &audio(Some("alsa_output.usb"), None),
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
            &Audio::default(),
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
            &audio(Some("ignored"), Some("mic")),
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
        let r = spot(&Rect::new(100.0, 50.0, 300.0, 200.0), 1.0);
        assert_eq!(r, Rect::new(98.0, 48.0, 304.0, 204.0));
        assert_eq!(spot(&Rect::new(100.0, 50.0, 300.0, 200.0), 2.0), r);
        let wide = spot(&Rect::new(100.0, 50.0, 300.0, 200.0), 0.5);
        assert_eq!(wide, Rect::new(96.0, 46.0, 308.0, 208.0));
        let (ow, oh) = (1920.0_f64, 1080.0_f64);
        for k in [0.5, 0.75, 1.0, 1.25, 1.5, 1.6, 1.75, 2.0, 2.5, 3.0] {
            let (fw, fh) = ((ow * k).round() as u32, (oh * k).round() as u32);
            for step in 0..900 {
                let s = f64::from(step);
                let a = Rect::new(
                    7.0 + s * 1.3125,
                    3.0 + s * 0.6875,
                    40.0 + s * 0.4375,
                    30.0 + s * 0.3125,
                );
                let Some(crop) = geom::crop(&a, ow, oh, fw, fh) else {
                    continue;
                };
                let hole = spot(&a, k);
                let mut q = req(false, k);
                q.area = a;
                q.crop = crop;
                let t = target(&q);
                let (xy, wh) = t[1].split_once(' ').unwrap();
                let (x, y) = xy.split_once(',').unwrap();
                let (w, h) = wh.split_once('x').unwrap();
                let [x, y, w, h] = [x, y, w, h].map(|v| v.parse::<f64>().unwrap());
                let (x, y) = (x - q.output.x, y - q.output.y);
                let px = 1.0 / k;
                assert!(
                    hole.x + px <= x && hole.y + px <= y,
                    "{k}: {hole:?} vs {t:?}"
                );
                assert!(
                    hole.right() >= x + w + px && hole.bottom() >= y + h + px,
                    "{k}: {hole:?} vs {t:?}"
                );
                let c = stream_crop(&q, fw, fh).unwrap();
                let (cx, cy) = (f64::from(c.x) / k, f64::from(c.y) / k);
                let (cr, cb) = (f64::from(c.x + c.w) / k + px, f64::from(c.y + c.h) / k + px);
                assert!(
                    hole.x + px <= cx && hole.y + px <= cy,
                    "{k}: {hole:?} {c:?}"
                );
                assert!(
                    hole.right() >= cr && hole.bottom() >= cb,
                    "{k}: {hole:?} {c:?}"
                );
            }
        }
    }

    #[test]
    fn spotlight_needs_room_to_dim() {
        let screen = (1920.0, 1080.0);
        assert!(spot_shows(&Rect::new(98.0, 48.0, 304.0, 204.0), screen));
        assert!(spot_shows(&Rect::new(-2.0, -2.0, 1922.0, 600.0), screen));
        assert!(!spot_shows(
            &spot(&Rect::new(0.0, 0.0, 1920.0, 1080.0), 1.0),
            screen
        ));
        assert!(!spot_shows(
            &spot(&Rect::new(1.0, 2.0, 1918.5, 1077.0), 1.5),
            screen
        ));
    }

    #[test]
    fn highlight_decides_what_is_drawn() {
        assert!(marks(Highlight::Dim, 0.5));
        assert!(!marks(Highlight::Dim, 0.0));
        assert!(marks(Highlight::Border, 0.0));
        assert!(marks(Highlight::Border, 0.5));
        assert!(!marks(Highlight::Off, 0.5));
        let hole = spot(&Rect::new(100.0, 50.0, 300.0, 200.0), 1.0);
        let line = rim(&hole, SPOT_BORDER);
        assert_eq!(line, Rect::new(96.0, 46.0, 308.0, 208.0));
        assert_eq!(line.x + SPOT_BORDER, hole.x);
        assert_eq!(line.right() - SPOT_BORDER, hole.right());
        let read = |text: &str| Config::parse(text).unwrap();
        assert_eq!(read("").highlight(Kind::Video), Highlight::Dim);
        let c = read("[video]\nhighlight = \"border\"\ndim = 0\n[gif]\nhighlight = \"off\"\n");
        assert_eq!(c.highlight(Kind::Video), Highlight::Border);
        assert_eq!(c.highlight(Kind::Gif), Highlight::Off);
        assert_eq!(c.highlight(Kind::Photo), Highlight::Off);
        assert!(marks(c.highlight(Kind::Video), c.dim(Kind::Video)));
        assert!(Config::parse("[video]\nhighlight = \"ring\"\n").is_err());
    }

    #[test]
    fn blend_moves_between_colours() {
        let a = Color::parse("#FF102030").unwrap();
        let b = Color::parse("#00FFFFFF").unwrap();
        assert_eq!(blend(a, b, 0.0), a);
        assert_eq!(blend(a, b, 1.0), b);
        assert_eq!(blend(a, b, 7.0), b);
        assert!((blend(a, b, 0.5).a - 0.5).abs() < 1e-6);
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
