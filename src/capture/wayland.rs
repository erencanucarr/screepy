use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use image::RgbaImage;
use rustix::event::{PollFd, PollFlags};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as ext_handle, ext_foreign_toplevel_list_v1 as ext_list,
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1 as ext_window_source,
    ext_image_capture_source_v1, ext_output_image_capture_source_manager_v1 as ext_source,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1 as ext_frame, ext_image_copy_capture_manager_v1 as ext_manager,
    ext_image_copy_capture_session_v1 as ext_session,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as wlr_frame, zwlr_screencopy_manager_v1 as wlr_manager,
};

use super::pixels::{Layout, crop_upright, to_rgba, untransform, upright_size};
use crate::geom::PixelRect;

#[derive(Default)]
struct State {
    names: Vec<(wl_output::WlOutput, Option<String>, wl_output::Transform)>,
    size: Option<(u32, u32)>,
    formats: Vec<wl_shm::Format>,
    session_done: bool,
    stopped: bool,
    wlr_offers: Vec<(wl_shm::Format, u32, u32, u32)>,
    wlr_done: bool,
    y_invert: bool,
    transform: Option<wl_output::Transform>,
    ready: bool,
    failed: bool,
    toplevels: Vec<Seen>,
}

struct Shm {
    shm: wl_shm::WlShm,
}

struct Globals {
    shm: Shm,
    ext: Option<(
        ext_source::ExtOutputImageCaptureSourceManagerV1,
        ext_manager::ExtImageCopyCaptureManagerV1,
    )>,
    wlr: Option<wlr_manager::ZwlrScreencopyManagerV1>,
}

struct Buffer {
    file: File,
    buffer: wl_buffer::WlBuffer,
    layout: Layout,
}

const PREFERRED: [wl_shm::Format; 4] = [
    wl_shm::Format::Xrgb8888,
    wl_shm::Format::Argb8888,
    wl_shm::Format::Xbgr8888,
    wl_shm::Format::Abgr8888,
];

type Connected = (Connection, EventQueue<State>, State, Globals);

fn connect() -> Result<Connected> {
    let conn = Connection::connect_to_env().context("no wayland connection")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State::default();

    for g in globals.contents().clone_list() {
        if g.interface == wl_output::WlOutput::interface().name && g.version >= 4 {
            let o: wl_output::WlOutput = globals.registry().bind(g.name, 4, &qh, ());
            state.names.push((o, None, wl_output::Transform::Normal));
        }
    }
    let shm = Shm {
        shm: globals.bind(&qh, 1..=1, ())?,
    };
    let ext = match (globals.bind(&qh, 1..=1, ()), globals.bind(&qh, 1..=1, ())) {
        (Ok(s), Ok(m)) => Some((s, m)),
        _ => None,
    };
    let wlr = globals.bind(&qh, 1..=3, ()).ok();
    let g = Globals { shm, ext, wlr };
    queue.roundtrip(&mut state)?;
    Ok((conn, queue, state, g))
}

fn find_output(state: &State, output: &str) -> Result<wl_output::WlOutput> {
    state
        .names
        .iter()
        .find(|(_, n, _)| n.as_deref() == Some(output))
        .map(|(o, _, _)| o.clone())
        .ok_or_else(|| anyhow!("output {output} not found"))
}

/// Which screen copy protocols the compositor offers.
pub struct Support {
    pub ext: bool,
    pub wlr: bool,
}

pub fn support() -> Result<Support> {
    let (_conn, _queue, _state, g) = connect()?;
    Ok(Support {
        ext: g.ext.is_some(),
        wlr: g.wlr.is_some(),
    })
}

pub fn offered(wanted: &[&'static str]) -> Result<Vec<(&'static str, bool)>> {
    let conn = Connection::connect_to_env().context("no wayland connection")?;
    let (globals, _queue) = registry_queue_init::<State>(&conn)?;
    let missing = lacking(&globals, wanted);
    Ok(wanted.iter().map(|w| (*w, !missing.contains(w))).collect())
}

pub fn grab(output: &str) -> Result<RgbaImage> {
    let (_conn, mut queue, mut state, g) = connect()?;
    let target = find_output(&state, output)?;

    let mut last =
        anyhow!("the compositor offers neither ext-image-copy-capture-v1 nor wlr-screencopy-v1");
    if g.ext.is_some() {
        match grab_ext(&g, &target, &mut queue, &mut state) {
            Ok(img) => return Ok(img),
            Err(e) => last = e,
        }
    }
    if g.wlr.is_some() {
        state = State {
            names: std::mem::take(&mut state.names),
            ..State::default()
        };
        match grab_wlr(&g, &target, &mut queue, &mut state) {
            Ok(img) => return Ok(img),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn make_buffer(shm: &Shm, qh: &QueueHandle<State>, layout: Layout) -> Result<Buffer> {
    let size = layout.stride as u64 * u64::from(layout.height);
    let fd: OwnedFd = rustix::fs::memfd_create("screepy-frame", rustix::fs::MemfdFlags::CLOEXEC)?;
    rustix::fs::ftruncate(&fd, size)?;
    let pool = shm
        .shm
        .create_pool(fd.as_fd(), i32::try_from(size)?, qh, ());
    let buffer = pool.create_buffer(
        0,
        i32::try_from(layout.width)?,
        i32::try_from(layout.height)?,
        i32::try_from(layout.stride)?,
        layout.format,
        qh,
        (),
    );
    pool.destroy();
    Ok(Buffer {
        file: File::from(fd),
        buffer,
        layout,
    })
}

fn read_buffer(mut buf: Buffer) -> Result<RgbaImage> {
    let mut data = vec![0u8; buf.layout.stride as usize * buf.layout.height as usize];
    buf.file.seek(SeekFrom::Start(0))?;
    buf.file.read_exact(&mut data)?;
    buf.buffer.destroy();
    to_rgba(&data, &buf.layout)
}

const WAIT: Duration = Duration::from_secs(2);

fn wait<F: Fn(&State) -> bool>(
    queue: &mut EventQueue<State>,
    state: &mut State,
    until: F,
) -> Result<()> {
    if !wait_until(queue, state, Instant::now() + WAIT, until)? {
        bail!("the compositor did not deliver the frame in time");
    }
    Ok(())
}

/// Dispatches events until `until` holds (true) or `deadline` passes (false). A deadline
/// already in the past still reads whatever the socket holds, without blocking.
fn wait_until<F: Fn(&State) -> bool>(
    queue: &mut EventQueue<State>,
    state: &mut State,
    deadline: Instant,
    until: F,
) -> Result<bool> {
    loop {
        queue.dispatch_pending(state)?;
        if until(state) {
            return Ok(true);
        }
        queue.flush()?;
        let left = deadline.saturating_duration_since(Instant::now());
        if let Some(guard) = queue.prepare_read() {
            let timeout = rustix::event::Timespec {
                tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(left.subsec_nanos()),
            };
            let ready = {
                let fd = guard.connection_fd();
                let mut fds = [PollFd::new(&fd, PollFlags::IN | PollFlags::ERR)];
                match rustix::event::poll(&mut fds, Some(&timeout)) {
                    Ok(n) => n > 0,
                    Err(rustix::io::Errno::INTR) => false,
                    Err(e) => return Err(e.into()),
                }
            };
            if ready {
                match guard.read() {
                    Ok(_) => {}
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if left.is_zero() {
            queue.dispatch_pending(state)?;
            return Ok(until(state));
        }
    }
}

fn grab_ext(
    g: &Globals,
    output: &wl_output::WlOutput,
    queue: &mut EventQueue<State>,
    state: &mut State,
) -> Result<RgbaImage> {
    let Some((sources, manager)) = &g.ext else {
        bail!("ext-image-copy-capture unavailable");
    };
    let source = sources.create_source(output, &queue.handle(), ());
    let img = copy_source(&g.shm, manager, &source, queue, state);
    source.destroy();
    img
}

fn copy_source(
    shm: &Shm,
    manager: &ext_manager::ExtImageCopyCaptureManagerV1,
    source: &ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    queue: &mut EventQueue<State>,
    state: &mut State,
) -> Result<RgbaImage> {
    let qh = queue.handle();
    let session = manager.create_session(source, ext_manager::Options::empty(), &qh, ());
    wait(queue, state, |s| s.session_done || s.stopped)?;
    if state.stopped {
        bail!("capture session stopped");
    }
    let (w, h) = state.size.ok_or_else(|| anyhow!("no buffer size"))?;
    if w == 0 || h == 0 {
        bail!("the capture source has no size");
    }
    let format = PREFERRED
        .into_iter()
        .find(|f| state.formats.contains(f))
        .ok_or_else(|| anyhow!("no supported shm format"))?;
    let buf = make_buffer(
        shm,
        &qh,
        Layout {
            format,
            width: w,
            height: h,
            stride: w * 4,
            y_invert: false,
        },
    )?;
    let frame = session.create_frame(&qh, ());
    frame.attach_buffer(&buf.buffer);
    frame.damage_buffer(0, 0, i32::try_from(w)?, i32::try_from(h)?);
    frame.capture();
    wait(queue, state, |s| s.ready || s.failed)?;
    frame.destroy();
    session.destroy();
    if state.failed {
        bail!("ext-image-copy-capture failed");
    }
    let transform = state.transform.unwrap_or(wl_output::Transform::Normal);
    Ok(untransform(read_buffer(buf)?, transform))
}

fn grab_wlr(
    g: &Globals,
    output: &wl_output::WlOutput,
    queue: &mut EventQueue<State>,
    state: &mut State,
) -> Result<RgbaImage> {
    let Some(manager) = &g.wlr else {
        bail!("wlr-screencopy unavailable");
    };
    let qh = queue.handle();
    let frame = manager.capture_output(0, output, &qh, ());
    let v3 = frame.version() >= 3;
    wait(queue, state, |s| {
        s.failed
            || if v3 {
                s.wlr_done
            } else {
                !s.wlr_offers.is_empty()
            }
    })?;
    if state.failed {
        bail!("wlr-screencopy failed");
    }
    let (format, w, h, stride) = PREFERRED
        .into_iter()
        .find_map(|f| state.wlr_offers.iter().find(|o| o.0 == f).copied())
        .ok_or_else(|| anyhow!("no supported shm format"))?;
    let buf = make_buffer(
        &g.shm,
        &qh,
        Layout {
            format,
            width: w,
            height: h,
            stride,
            y_invert: false,
        },
    )?;
    frame.copy(&buf.buffer);
    wait(queue, state, |s| s.ready || s.failed)?;
    frame.destroy();
    if state.failed {
        bail!("wlr-screencopy copy failed");
    }
    let mut buf = buf;
    buf.layout.y_invert = state.y_invert;
    let transform = state
        .names
        .iter()
        .find(|(o, _, _)| o == output)
        .map_or(wl_output::Transform::Normal, |e| e.2);
    Ok(untransform(read_buffer(buf)?, transform))
}

// ---- streaming (screen recording)

/// A shm buffer mapped read-only, reused for every frame of a [`Stream`].
struct Mapped {
    buffer: wl_buffer::WlBuffer,
    ptr: *mut std::ffi::c_void,
    len: usize,
    layout: Layout,
    _fd: OwnedFd,
}

impl Mapped {
    fn new(shm: &Shm, qh: &QueueHandle<State>, layout: Layout) -> Result<Self> {
        let len = layout.stride as usize * layout.height as usize;
        let fd: OwnedFd =
            rustix::fs::memfd_create("screepy-stream", rustix::fs::MemfdFlags::CLOEXEC)?;
        rustix::fs::ftruncate(&fd, len as u64)?;
        // SAFETY: a fresh shared mapping of a memfd we own, unmapped in Drop.
        let ptr = unsafe {
            rustix::mm::mmap(
                std::ptr::null_mut(),
                len,
                rustix::mm::ProtFlags::READ,
                rustix::mm::MapFlags::SHARED,
                &fd,
                0,
            )?
        };
        let pool = shm.shm.create_pool(fd.as_fd(), i32::try_from(len)?, qh, ());
        let buffer = pool.create_buffer(
            0,
            i32::try_from(layout.width)?,
            i32::try_from(layout.height)?,
            i32::try_from(layout.stride)?,
            layout.format,
            qh,
            (),
        );
        pool.destroy();
        Ok(Self {
            buffer,
            ptr,
            len,
            layout,
            _fd: fd,
        })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping lives as long as self; it is only read between a frame's
        // ready event and the next capture request, when the compositor does not write it.
        unsafe { std::slice::from_raw_parts(self.ptr.cast::<u8>(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        self.buffer.destroy();
        // SAFETY: ptr/len come from the mmap in new and are unmapped once.
        let _ = unsafe { rustix::mm::munmap(self.ptr, self.len) };
    }
}

/// A long-lived ext-image-copy-capture session on one output, for recording.
pub struct Stream {
    queue: EventQueue<State>,
    state: State,
    g: Globals,
    source: ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    session: ext_session::ExtImageCopyCaptureSessionV1,
    frame: Option<ext_frame::ExtImageCopyCaptureFrameV1>,
    buf: Option<Mapped>,
    size: (u32, u32),
    _conn: Connection,
}

impl Stream {
    pub fn open(output: &str, cursor: bool) -> Result<Self> {
        let (conn, mut queue, mut state, g) = connect()?;
        let target = find_output(&state, output)?;
        let Some((sources, manager)) = &g.ext else {
            bail!("ext-image-copy-capture unavailable");
        };
        let qh = queue.handle();
        let source = sources.create_source(&target, &qh, ());
        let options = if cursor {
            ext_manager::Options::PaintCursors
        } else {
            ext_manager::Options::empty()
        };
        let session = manager.create_session(&source, options, &qh, ());
        wait(&mut queue, &mut state, |s| s.session_done || s.stopped)?;
        if state.stopped {
            bail!("capture session stopped");
        }
        Ok(Self {
            queue,
            state,
            g,
            source,
            session,
            frame: None,
            buf: None,
            size: (0, 0),
            _conn: conn,
        })
    }

    /// Size of the last frame, upright.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    fn arm(&mut self) -> Result<()> {
        let qh = self.queue.handle();
        if self.buf.is_none() {
            let (w, h) = self.state.size.ok_or_else(|| anyhow!("no buffer size"))?;
            let format = PREFERRED
                .into_iter()
                .find(|f| self.state.formats.contains(f))
                .ok_or_else(|| anyhow!("no supported shm format"))?;
            let layout = Layout {
                format,
                width: w,
                height: h,
                stride: w * 4,
                y_invert: false,
            };
            self.buf = Some(Mapped::new(&self.g.shm, &qh, layout)?);
        }
        let Some(buf) = &self.buf else {
            bail!("no capture buffer");
        };
        let (w, h) = (buf.layout.width, buf.layout.height);
        self.state.ready = false;
        self.state.failed = false;
        self.state.transform = None;
        let frame = self.session.create_frame(&qh, ());
        frame.attach_buffer(&buf.buffer);
        frame.damage_buffer(0, 0, i32::try_from(w)?, i32::try_from(h)?);
        frame.capture();
        self.frame = Some(frame);
        Ok(())
    }

    /// Waits until `deadline` for a new frame and returns `crop` of it (the whole frame
    /// when `None`), upright. `Ok(None)` means nothing new arrived in time; the compositor
    /// only delivers a frame once the screen changes.
    pub fn next(
        &mut self,
        deadline: Instant,
        crop: Option<PixelRect>,
    ) -> Result<Option<RgbaImage>> {
        let mut failures = 0;
        loop {
            if self.frame.is_none() {
                self.arm()?;
            }
            let done = wait_until(&mut self.queue, &mut self.state, deadline, |s| {
                s.ready || s.failed || s.stopped
            })?;
            if !done {
                return Ok(None);
            }
            if let Some(frame) = self.frame.take() {
                frame.destroy();
            }
            if self.state.stopped {
                bail!("capture session stopped");
            }
            if self.state.failed {
                failures += 1;
                if failures > 3 {
                    bail!("ext-image-copy-capture keeps failing");
                }
                // Usually new buffer constraints: rebuild the buffer from them.
                self.buf = None;
                continue;
            }
            let transform = self.state.transform.unwrap_or(wl_output::Transform::Normal);
            let Some(buf) = &self.buf else {
                bail!("no capture buffer");
            };
            let img = crop_upright(buf.bytes(), &buf.layout, transform, crop);
            self.size = upright_size(&buf.layout, transform);
            self.arm()?;
            return img.map(Some);
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
        self.buf = None;
        self.session.destroy();
        self.source.destroy();
        let _ = self.queue.flush();
    }
}

// ---- windows

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Toplevel {
    pub id: String,
    pub app_id: String,
    pub title: String,
}

struct Seen {
    handle: ext_handle::ExtForeignToplevelHandleV1,
    info: Toplevel,
    closed: bool,
}

type WindowCapture = (
    ext_window_source::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_manager::ExtImageCopyCaptureManagerV1,
);

struct Windows {
    queue: EventQueue<State>,
    state: State,
    shm: Shm,
    capture: Option<WindowCapture>,
    _list: ext_list::ExtForeignToplevelListV1,
    _conn: Connection,
}

fn lacking(globals: &GlobalList, wanted: &[&'static str]) -> Vec<&'static str> {
    globals.contents().with_list(|list| {
        wanted
            .iter()
            .copied()
            .filter(|w| !list.iter().any(|g| g.interface == *w))
            .collect()
    })
}

fn window_protocols(capture: bool) -> Vec<&'static str> {
    let mut wanted = vec![ext_list::ExtForeignToplevelListV1::interface().name];
    if capture {
        wanted.push(
            ext_window_source::ExtForeignToplevelImageCaptureSourceManagerV1::interface().name,
        );
        wanted.push(ext_manager::ExtImageCopyCaptureManagerV1::interface().name);
    }
    wanted
}

fn connect_windows(capture: bool) -> Result<Windows> {
    let conn = Connection::connect_to_env().context("no wayland connection")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let missing = lacking(&globals, &window_protocols(capture));
    if !missing.is_empty() {
        bail!(
            "this compositor does not offer {}; capture an area or the screen with \
`screepy open` or `screepy screen` instead",
            missing.join(", ")
        );
    }
    let qh = queue.handle();
    let shm = Shm {
        shm: globals.bind(&qh, 1..=1, ())?,
    };
    let list = globals.bind(&qh, 1..=1, ())?;
    let capture = if capture {
        Some((globals.bind(&qh, 1..=1, ())?, globals.bind(&qh, 1..=1, ())?))
    } else {
        None
    };
    let mut state = State::default();
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    Ok(Windows {
        queue,
        state,
        shm,
        capture,
        _list: list,
        _conn: conn,
    })
}

pub fn toplevels(capture: bool) -> Result<Vec<Toplevel>> {
    let w = connect_windows(capture)?;
    let open = w.state.toplevels.iter().filter(|s| !s.closed);
    Ok(open.map(|s| s.info.clone()).collect())
}

pub fn grab_toplevel(id: &str) -> Result<RgbaImage> {
    let mut w = connect_windows(true)?;
    let Some((sources, manager)) = &w.capture else {
        bail!("window capture unavailable");
    };
    let handle = w
        .state
        .toplevels
        .iter()
        .find(|s| !s.closed && s.info.id == id)
        .map(|s| s.handle.clone())
        .ok_or_else(|| anyhow!("window {id} is gone"))?;
    let source = sources.create_source(&handle, &w.queue.handle(), ());
    let img = copy_source(&w.shm, manager, &source, &mut w.queue, &mut w.state);
    source.destroy();
    let _ = w.queue.flush();
    img
}

// ---- dispatch

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state.names.iter_mut().find(|(o, _, _)| o == proxy) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => entry.1 = Some(name),
            wl_output::Event::Geometry {
                transform: WEnum::Value(t),
                ..
            } => entry.2 = t,
            _ => {}
        }
    }
}

impl Dispatch<ext_session::ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_session::ExtImageCopyCaptureSessionV1,
        event: ext_session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_session::Event::BufferSize { width, height } => state.size = Some((width, height)),
            ext_session::Event::ShmFormat {
                format: WEnum::Value(f),
            } => state.formats.push(f),
            ext_session::Event::Done => state.session_done = true,
            ext_session::Event::Stopped => state.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ext_frame::ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_frame::ExtImageCopyCaptureFrameV1,
        event: ext_frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_frame::Event::Transform {
                transform: WEnum::Value(t),
            } => state.transform = Some(t),
            ext_frame::Event::Ready => state.ready = true,
            ext_frame::Event::Failed { reason } => {
                state.failed = true;
                if reason == WEnum::Value(ext_frame::FailureReason::Stopped) {
                    state.stopped = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wlr_frame::ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &wlr_frame::ZwlrScreencopyFrameV1,
        event: wlr_frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wlr_frame::Event::Buffer {
                format: WEnum::Value(f),
                width,
                height,
                stride,
            } => {
                state.wlr_offers.push((f, width, height, stride));
            }
            wlr_frame::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                state.y_invert = f.contains(wlr_frame::Flags::YInvert);
            }
            wlr_frame::Event::BufferDone => state.wlr_done = true,
            wlr_frame::Event::Ready { .. } => state.ready = true,
            wlr_frame::Event::Failed => state.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<ext_list::ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_list::ExtForeignToplevelListV1,
        event: ext_list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_list::Event::Toplevel { toplevel } = event {
            state.toplevels.push(Seen {
                handle: toplevel,
                info: Toplevel::default(),
                closed: false,
            });
        }
    }

    event_created_child!(State, ext_list::ExtForeignToplevelListV1, [
        ext_list::EVT_TOPLEVEL_OPCODE => (ext_handle::ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ext_handle::ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ext_handle::ExtForeignToplevelHandleV1,
        event: ext_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(seen) = state.toplevels.iter_mut().find(|s| &s.handle == proxy) else {
            return;
        };
        match event {
            ext_handle::Event::Identifier { identifier } => seen.info.id = identifier,
            ext_handle::Event::AppId { app_id } => seen.info.app_id = app_id,
            ext_handle::Event::Title { title } => seen.info.title = title,
            ext_handle::Event::Closed => seen.closed = true,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ext_source::ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ext_image_capture_source_v1::ExtImageCaptureSourceV1);
delegate_noop!(State: ext_manager::ExtImageCopyCaptureManagerV1);
delegate_noop!(State: wlr_manager::ZwlrScreencopyManagerV1);
delegate_noop!(State: ext_window_source::ExtForeignToplevelImageCaptureSourceManagerV1);
