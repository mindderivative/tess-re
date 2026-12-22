//! The window list on Wayland (TRE-4, `docs/design/toplevel-capture.md`): a thread with a Wayland
//! connection of its own that speaks `ext_foreign_toplevel_list_v1` (the list) and, when the
//! compositor has it, `zwlr_foreign_toplevel_manager_v1` (state and control), and the handle
//! ([`ToplevelHost`]) the app uses to reach it. No window is needed.
//!
//! **Who owns what.** Same shape as `IdleHost` (`idle_host.rs`): the thread owns the connection,
//! the event queue, every protocol object and the [`Model`]; the [`ToplevelHost`] owns the
//! thread's `JoinHandle`, the command channel and one end of a wake socket, never a Wayland
//! object. The callback runs on the thread and must not block (queue and wake, no more).
//!
//! **What it reports.** [`ToplevelChange`]s, as the model derives them from the two lists (see
//! `toplevel.rs` for the join rule). The windows that exist when the thread has started are not
//! announced: ask for them with [`ToplevelHost::windows`].
//!
//! **Requests.** `activate`, `close` and `set_minimized` go to the joined wlr handle of a window
//! and answer whether a request was sent; the compositor may still decide otherwise ("no
//! guarantee"), and the app learns what happened from the next change. A window with no joined
//! handle answers `false` and nothing is sent. The seat `activate` names is the first one the
//! compositor lists.
//!
//! **Capture.** With `ext_image_copy_capture_manager_v1`, the toplevel source manager and `wl_shm`
//! the same thread also runs capture sessions ([`ToplevelHost::capture_start`], shared memory
//! only; the protocol state machine and the pixel conversion are in `capture.rs`). A session
//! makes no picture until [`ToplevelHost::capture_frame`]; one frame object exists at a time (the
//! protocol's `duplicate_frame` is never provoked), and a request made while one is in flight is
//! dropped. Frames are copied out of the shared buffer to an owned RGBA `Vec` before the buffer
//! is reused. Nothing captured is logged or kept.
//!
//! **Teardown.** Captures are destroyed first; `stop` is sent on the list and the manager, the thread waits for one round trip
//! (for `finished`), then destroys the handles and the list: the order the protocol asks for.
//!
//! **Privacy.** The list tells any client every window's title and application. Nothing here
//! logs it; it leaves this module only through the callback and [`ToplevelHost::windows`].

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::client::backend::WaylandError;
use smithay_client_toolkit::reexports::client::globals::{GlobalListContents, registry_queue_init};
use smithay_client_toolkit::reexports::client::protocol::wl_buffer::WlBuffer;
use smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::protocol::wl_shm::{self, WlShm};
use smithay_client_toolkit::reexports::client::protocol::wl_shm_pool::WlShmPool;
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as ext_handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as ext_list, ExtForeignToplevelListV1},
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self as frame_ev, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self as session_ev, ExtImageCopyCaptureSessionV1},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as wlr_handle, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as wlr_manager, ZwlrForeignToplevelManagerV1},
};

use crate::capture::{
    CaptureError, CaptureEvent, Constraints, Frame, FrameFailure, FrameOutcome, FrameRequest,
    MAX_CAPTURES, Session, SessionAction, SessionEvent, to_rgba, upright,
};
use crate::toplevel::{Model, ToplevelChange, ToplevelError, Window, WindowState};

/// How long a call from the app waits for the thread to answer a command.
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long starting the thread may take (connect, round trips).
const START_TIMEOUT: Duration = Duration::from_secs(5);

enum Command {
    Windows(SyncSender<Vec<Window>>),
    Activate(String, SyncSender<bool>),
    Close(String, SyncSender<bool>),
    Minimize(String, bool, SyncSender<bool>),
    CaptureStart {
        window: String,
        paint_cursors: bool,
        on_event: Box<dyn Fn(CaptureEvent) + Send>,
        reply: SyncSender<Result<u64, CaptureError>>,
    },
    CaptureFrame(u64, SyncSender<bool>),
    CaptureFrameAt(u64, Instant),
    CaptureStop(u64),
    Shutdown,
}

/// What both sides of the host see.
struct Shared {
    alive: AtomicBool,
}

/// The app's handle to the window list thread. Thread-safe; dropping it stops the thread.
pub struct ToplevelHost {
    control: bool,
    capture: bool,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    wake: Mutex<UnixStream>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl ToplevelHost {
    /// Starts the thread. `on_change` runs on that thread for every change of the list after the
    /// start; it must not block (queue and wake, no more).
    pub fn start(
        on_change: impl Fn(ToplevelChange) + Send + 'static,
    ) -> Result<Self, ToplevelError> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err(ToplevelError::NoDisplay);
        }
        let (commands, command_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|_| ToplevelError::Thread)?;
        wake_rx.set_nonblocking(true).ok();
        wake_tx.set_nonblocking(true).ok();
        let (ready_tx, ready_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            alive: AtomicBool::new(true),
        });
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("tre-toplevels".into())
            .spawn(move || {
                run(
                    Box::new(on_change),
                    command_rx,
                    wake_rx,
                    ready_tx,
                    thread_shared,
                )
            })
            .map_err(|_| ToplevelError::Thread)?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok((control, capture))) => Ok(Self {
                control,
                capture,
                shared,
                commands,
                wake: Mutex::new(wake_tx),
                thread: Mutex::new(Some(thread)),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                // Not answering: ask it to end, and leave it.
                let _ = commands.send(Command::Shutdown);
                let _ = (&wake_tx).write(&[1]);
                Err(ToplevelError::Thread)
            }
        }
    }

    /// Whether the thread is still running (the compositor has not gone away).
    pub fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }

    /// Whether the compositor has the wlr manager, so state and control can be had at all (a
    /// window still needs a unique match to have them).
    pub fn control_supported(&self) -> bool {
        self.control
    }

    /// Whether the compositor has what window capture needs (`ext_image_copy_capture_manager_v1`,
    /// `ext_foreign_toplevel_image_capture_source_manager_v1` and `wl_shm`).
    pub fn capture_supported(&self) -> bool {
        self.capture
    }

    /// Opens a capture session on window `id` (shared-memory buffers; `paint_cursors` asks the
    /// compositor to draw the pointer into the frames). Nothing is captured until
    /// [`Self::capture_frame`]. Returns the capture's id; `on_event` runs on the host thread for
    /// every frame, failure and the end of the session, and must not block (queue and wake, no
    /// more). A session the compositor cannot serve (dmabuf only, a size over the limit) is
    /// ended by a `Stopped` event with the error, not refused here: the constraints arrive after
    /// this returns. At most [`MAX_CAPTURES`] sessions are open.
    pub fn capture_start(
        &self,
        window: &str,
        paint_cursors: bool,
        on_event: impl Fn(CaptureEvent) + Send + 'static,
    ) -> Result<u64, CaptureError> {
        if !self.capture {
            return Err(CaptureError::NoProtocol);
        }
        let (reply, answer) = mpsc::sync_channel(1);
        let command = Command::CaptureStart {
            window: window.to_string(),
            paint_cursors,
            on_event: Box::new(on_event),
            reply,
        };
        if !self.send(command) {
            return Err(CaptureError::Thread);
        }
        answer
            .recv_timeout(ACK_TIMEOUT)
            .map_err(|_| CaptureError::Thread)?
    }

    /// Asks for one picture of the window. `false` when none was asked for: a frame is already
    /// in flight, the buffer constraints are not settled yet, or the session is over. The
    /// request is dropped, not queued.
    pub fn capture_frame(&self, capture: u64) -> bool {
        self.ask(|reply| Command::CaptureFrame(capture, reply))
    }

    /// Asks for one picture `delay` from now (the app's frame rate ceiling): the same as
    /// [`Self::capture_frame`] at that time, with no answer. A frame that cannot be asked for
    /// then (one in flight, the session over) is dropped.
    pub fn capture_frame_in(&self, capture: u64, delay: Duration) {
        self.send(Command::CaptureFrameAt(capture, Instant::now() + delay));
    }

    /// Ends a capture; no event follows. Unknown ids are ignored.
    pub fn capture_stop(&self, capture: u64) {
        self.send(Command::CaptureStop(capture));
    }

    fn send(&self, command: Command) -> bool {
        if self.commands.send(command).is_err() {
            return false;
        }
        // One byte wakes the thread out of its poll. The socket is non-blocking: a full buffer
        // means the thread has wakes queued already.
        let _ = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(&[1]);
        true
    }

    /// The windows now, in the order the compositor sent them. `Err(Thread)` when the thread is
    /// gone or did not answer.
    pub fn windows(&self) -> Result<Vec<Window>, ToplevelError> {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(Command::Windows(reply)) {
            return Err(ToplevelError::Thread);
        }
        answer
            .recv_timeout(ACK_TIMEOUT)
            .map_err(|_| ToplevelError::Thread)
    }

    fn ask(&self, make: impl FnOnce(SyncSender<bool>) -> Command) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(make(reply)) {
            return false;
        }
        answer.recv_timeout(ACK_TIMEOUT).unwrap_or(false)
    }

    /// Asks the compositor to activate window `id` on the first seat. `false` when no request
    /// was sent (unknown window, no control for it, or the thread is gone).
    pub fn activate(&self, id: &str) -> bool {
        self.ask(|reply| Command::Activate(id.to_string(), reply))
    }

    /// Asks the window to close itself; it may refuse. `false` as for [`Self::activate`].
    pub fn close(&self, id: &str) -> bool {
        self.ask(|reply| Command::Close(id.to_string(), reply))
    }

    /// Asks to minimize (`true`) or restore (`false`) the window. `false` as for
    /// [`Self::activate`].
    pub fn set_minimized(&self, id: &str, minimized: bool) -> bool {
        self.ask(|reply| Command::Minimize(id.to_string(), minimized, reply))
    }
}

impl Drop for ToplevelHost {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        let thread = self
            .thread
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// What the compositor offers for the window list: the list itself (`ext_foreign_toplevel_list_v1`)
/// and the state and control manager (`zwlr_foreign_toplevel_manager_v1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToplevelSupport {
    pub list: bool,
    pub control: bool,
    /// The list, the copy-capture manager, the toplevel source manager and `wl_shm`.
    pub capture: bool,
}

/// Which of the two the compositor advertises, found out on a connection of its own that binds
/// nothing. The first answer is remembered; `refresh` asks the compositor again. Both `false`
/// where there is no Wayland compositor.
pub fn toplevel_available(refresh: bool) -> ToplevelSupport {
    static ANSWER: Mutex<Option<ToplevelSupport>> = Mutex::new(None);
    let mut remembered = ANSWER.lock().unwrap_or_else(PoisonError::into_inner);
    if !refresh && let Some(answer) = *remembered {
        return answer;
    }
    let answer = probe();
    *remembered = Some(answer);
    answer
}

fn probe() -> ToplevelSupport {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return ToplevelSupport::default();
    }
    let Ok(conn) = Connection::connect_to_env() else {
        return ToplevelSupport::default();
    };
    let Ok((globals, _queue)) = registry_queue_init::<State>(&conn) else {
        return ToplevelSupport::default();
    };
    let has = |interface: &str| {
        globals
            .contents()
            .with_list(|list| list.iter().any(|global| global.interface == interface))
    };
    let list = has("ext_foreign_toplevel_list_v1");
    ToplevelSupport {
        list,
        control: list && has("zwlr_foreign_toplevel_manager_v1"),
        capture: list
            && has("ext_image_copy_capture_manager_v1")
            && has("ext_foreign_toplevel_image_capture_source_manager_v1")
            && has("wl_shm"),
    }
}

// ---- the thread ---------------------------------------------------------------------------

struct State {
    list: ExtForeignToplevelListV1,
    manager: Option<ZwlrForeignToplevelManagerV1>,
    seat: Option<WlSeat>,
    model: Model,
    /// Handles by the model's key (the protocol object id, unique among the live objects).
    ext: HashMap<u64, ExtForeignToplevelHandleV1>,
    wlr: HashMap<u64, ZwlrForeignToplevelHandleV1>,
    /// False until the start is over: what the start finds is asked for, not announced.
    announce: bool,
    on_change: Box<dyn Fn(ToplevelChange) + Send>,
    qh: QueueHandle<State>,
    shm: Option<WlShm>,
    sources: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    copier: Option<ExtImageCopyCaptureManagerV1>,
    captures: HashMap<u64, Capture>,
    next_capture: u64,
    /// Frames asked for at a later time (a frame rate ceiling), by deadline.
    due: Vec<(Instant, u64)>,
}

/// A buffer shared with the compositor: the mapping the frame is read from, and the `wl_buffer`
/// made on it.
struct ShmBuffer {
    buffer: WlBuffer,
    map: memmap2::MmapMut,
    constraints: Constraints,
}

impl ShmBuffer {
    fn new(shm: &WlShm, constraints: Constraints, qh: &QueueHandle<State>) -> Option<Self> {
        let size = constraints.bytes();
        // SAFETY: a plain syscall with a NUL-terminated name; the descriptor is ours.
        let fd = unsafe { libc::memfd_create(c"tre-capture".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        // SAFETY: `fd` is a fresh descriptor nobody else owns.
        let file = unsafe { File::from_raw_fd(fd) };
        file.set_len(size as u64).ok()?;
        // SAFETY: the file is an anonymous memfd only this process and the compositor map; it is
        // only read after the compositor said `ready`.
        let map = unsafe { memmap2::MmapMut::map_mut(&file) }.ok()?;
        let pool = shm.create_pool(file.as_fd(), i32::try_from(size).ok()?, qh, ());
        let format = wl_shm::Format::try_from(constraints.format.to_wire()).ok()?;
        let buffer = pool.create_buffer(
            0,
            i32::try_from(constraints.width).ok()?,
            i32::try_from(constraints.height).ok()?,
            i32::try_from(constraints.stride()).ok()?,
            format,
            qh,
            (),
        );
        // The buffer keeps the memory; the pool and the descriptor are no longer needed.
        pool.destroy();
        Some(Self {
            buffer,
            map,
            constraints,
        })
    }
}

/// One open capture session.
struct Capture {
    session: ExtImageCopyCaptureSessionV1,
    state: Session,
    buffer: Option<ShmBuffer>,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    /// A frame was asked for before the constraints were settled: take it as soon as they are.
    wanted: bool,
    on_event: Box<dyn Fn(CaptureEvent) + Send>,
}

impl Capture {
    /// Destroys the protocol objects, frame first.
    fn destroy(mut self) {
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
        self.session.destroy();
        if let Some(buffer) = self.buffer.take() {
            buffer.buffer.destroy();
        }
    }
}

impl State {
    fn report(&self, changes: Vec<ToplevelChange>) {
        if self.announce {
            for change in changes {
                (self.on_change)(change);
            }
        }
    }

    fn wlr_handle_of(&self, id: &str) -> Option<&ZwlrForeignToplevelHandleV1> {
        self.model.wlr_key(id).and_then(|key| self.wlr.get(&key))
    }

    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Windows(reply) => {
                let _ = reply.try_send(self.model.windows());
            }
            Command::Activate(id, reply) => {
                let sent = match (self.wlr_handle_of(&id), &self.seat) {
                    (Some(handle), Some(seat)) => {
                        handle.activate(seat);
                        true
                    }
                    _ => false,
                };
                let _ = reply.try_send(sent);
            }
            Command::Close(id, reply) => {
                let sent = self.wlr_handle_of(&id).map(|h| h.close()).is_some();
                let _ = reply.try_send(sent);
            }
            Command::Minimize(id, minimized, reply) => {
                let sent = self
                    .wlr_handle_of(&id)
                    .map(|h| {
                        if minimized {
                            h.set_minimized();
                        } else {
                            h.unset_minimized();
                        }
                    })
                    .is_some();
                let _ = reply.try_send(sent);
            }
            Command::CaptureStart {
                window,
                paint_cursors,
                on_event,
                reply,
            } => {
                let _ = reply.try_send(self.capture_start(&window, paint_cursors, on_event));
            }
            Command::CaptureFrame(id, reply) => {
                let _ = reply.try_send(self.capture_frame(id));
            }
            Command::CaptureFrameAt(id, at) => self.due.push((at, id)),
            Command::CaptureStop(id) => {
                self.due.retain(|(_, due)| *due != id);
                if let Some(capture) = self.captures.remove(&id) {
                    capture.destroy();
                }
            }
            Command::Shutdown => return true,
        }
        false
    }

    fn capture_start(
        &mut self,
        window: &str,
        paint_cursors: bool,
        on_event: Box<dyn Fn(CaptureEvent) + Send>,
    ) -> Result<u64, CaptureError> {
        let (Some(sources), Some(copier), Some(_)) = (&self.sources, &self.copier, &self.shm)
        else {
            return Err(CaptureError::NoProtocol);
        };
        if self.captures.len() >= MAX_CAPTURES {
            return Err(CaptureError::TooMany);
        }
        let handle = self
            .model
            .ext_key(window)
            .and_then(|key| self.ext.get(&key))
            .ok_or(CaptureError::UnknownWindow)?;
        let id = self.next_capture;
        self.next_capture += 1;
        let source = sources.create_source(handle, &self.qh, ());
        let options = if paint_cursors {
            Options::PaintCursors
        } else {
            Options::empty()
        };
        let session = copier.create_session(&source, options, &self.qh, id);
        // The session holds what it needs of the source.
        source.destroy();
        self.captures.insert(
            id,
            Capture {
                session,
                state: Session::new(),
                buffer: None,
                frame: None,
                wanted: false,
                on_event,
            },
        );
        Ok(id)
    }

    fn capture_frame(&mut self, id: u64) -> bool {
        let qh = self.qh.clone();
        let Some(capture) = self.captures.get_mut(&id) else {
            return false;
        };
        match capture.state.request_frame() {
            FrameRequest::Create => {}
            FrameRequest::Busy => {
                // Not settled yet (the first batch is on its way): take it when it arrives. A
                // frame already in flight is the app's drop.
                if capture.state.constraints().is_none() && !capture.state.stopped() {
                    capture.wanted = true;
                    return true;
                }
                return false;
            }
            FrameRequest::Ended => return false,
        }
        let Some(buffer) = &capture.buffer else {
            capture.state.cancel_frame();
            return false;
        };
        let c = buffer.constraints;
        let frame = capture.session.create_frame(&qh, id);
        frame.attach_buffer(&buffer.buffer);
        frame.damage_buffer(
            0,
            0,
            i32::try_from(c.width).unwrap_or(i32::MAX),
            i32::try_from(c.height).unwrap_or(i32::MAX),
        );
        frame.capture();
        capture.frame = Some(frame);
        true
    }

    /// Ends capture `id` for good: the app hears `Stopped`, then nothing.
    fn end_capture(&mut self, id: u64, error: Option<CaptureError>) {
        if let Some(capture) = self.captures.remove(&id) {
            (capture.on_event)(CaptureEvent::Stopped { capture: id, error });
            capture.destroy();
        }
    }

    fn session_event(&mut self, id: u64, event: SessionEvent) {
        let qh = self.qh.clone();
        let Some(capture) = self.captures.get_mut(&id) else {
            return;
        };
        match capture.state.on_session(event) {
            SessionAction::None => {}
            SessionAction::NewBuffer(constraints) => {
                // A frame made for the old buffer is dropped with it.
                if let Some(frame) = capture.frame.take() {
                    frame.destroy();
                    capture.state.cancel_frame();
                    (capture.on_event)(CaptureEvent::Failed {
                        capture: id,
                        reason: FrameFailure::BufferConstraints,
                    });
                }
                if let Some(old) = capture.buffer.take() {
                    old.buffer.destroy();
                }
                let made = self
                    .shm
                    .as_ref()
                    .and_then(|shm| ShmBuffer::new(shm, constraints, &qh));
                match made {
                    Some(buffer) => {
                        capture.buffer = Some(buffer);
                        if std::mem::take(&mut capture.wanted) {
                            self.capture_frame(id);
                        }
                    }
                    None => self.end_capture(id, Some(CaptureError::BadSize)),
                }
            }
            SessionAction::Unsupported => self.end_capture(id, Some(CaptureError::Unsupported)),
            SessionAction::BadSize => self.end_capture(id, Some(CaptureError::BadSize)),
            SessionAction::Stopped => self.end_capture(id, None),
        }
    }

    fn frame_event(&mut self, id: u64, frame: &ExtImageCopyCaptureFrameV1, event: frame_ev::Event) {
        let Some(capture) = self.captures.get_mut(&id) else {
            return;
        };
        // Events of a frame this capture no longer holds (dropped on a size change) are stale.
        if capture.frame.as_ref().map(Proxy::id) != Some(frame.id()) {
            return;
        }
        let outcome = match event {
            frame_ev::Event::Transform { transform } => {
                capture.state.on_transform(u32::from(transform));
                FrameOutcome::Pending
            }
            frame_ev::Event::Ready => capture.state.on_ready(),
            frame_ev::Event::Failed { reason } => capture.state.on_failed(u32::from(reason)),
            _ => FrameOutcome::Pending,
        };
        match outcome {
            FrameOutcome::Pending => {}
            FrameOutcome::Ready { transform } => {
                if let Some(frame) = capture.frame.take() {
                    frame.destroy();
                }
                let picture = capture.buffer.as_ref().and_then(|b| {
                    let c = b.constraints;
                    to_rgba(c.format, &b.map, c.width, c.height, c.stride())
                        .map(|rgba| upright(rgba, c.width, c.height, transform))
                });
                match picture {
                    Some((width, height, rgba)) => (capture.on_event)(CaptureEvent::Frame {
                        capture: id,
                        frame: Frame {
                            width,
                            height,
                            rgba,
                        },
                    }),
                    None => (capture.on_event)(CaptureEvent::Failed {
                        capture: id,
                        reason: FrameFailure::Unknown,
                    }),
                }
            }
            FrameOutcome::Failed(reason) => {
                if let Some(frame) = capture.frame.take() {
                    frame.destroy();
                }
                (capture.on_event)(CaptureEvent::Failed {
                    capture: id,
                    reason,
                });
                if reason == FrameFailure::Stopped {
                    self.end_capture(id, None);
                }
            }
        }
    }
}

fn key_of(handle: &impl Proxy) -> u64 {
    u64::from(handle.id().protocol_id())
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    // `toplevel` is event 0: the compositor makes the handle and this module reads it.
    event_created_child!(State, ExtForeignToplevelListV1, [
        0 => (ExtForeignToplevelHandleV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _: &ExtForeignToplevelListV1,
        event: ext_list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_list::Event::Toplevel { toplevel } = event {
            let key = key_of(&toplevel);
            if state.model.ext_new(key) {
                state.ext.insert(key, toplevel);
            } else {
                // Over the limit: the handle is dropped unused.
                toplevel.destroy();
            }
        }
        // `finished`: the compositor sends nothing more; the thread ends with the handle.
    }
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ExtForeignToplevelHandleV1,
        event: ext_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let key = key_of(handle);
        match event {
            ext_handle::Event::Identifier { identifier } => {
                state.model.ext_identifier(key, &identifier);
            }
            ext_handle::Event::Title { title } => state.model.ext_title(key, &title),
            ext_handle::Event::AppId { app_id } => state.model.ext_app_id(key, &app_id),
            ext_handle::Event::Done => {
                let changes = state.model.ext_done(key);
                state.report(changes);
            }
            ext_handle::Event::Closed => {
                let changes = state.model.ext_closed(key);
                state.ext.remove(&key);
                handle.destroy();
                state.report(changes);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        0 => (ZwlrForeignToplevelHandleV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: wlr_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wlr_manager::Event::Toplevel { toplevel } = event {
            let key = key_of(&toplevel);
            if state.model.wlr_new(key) {
                state.wlr.insert(key, toplevel);
            } else {
                toplevel.destroy();
            }
        }
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: wlr_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let key = key_of(handle);
        match event {
            wlr_handle::Event::Title { title } => state.model.wlr_title(key, &title),
            wlr_handle::Event::AppId { app_id } => state.model.wlr_app_id(key, &app_id),
            wlr_handle::Event::State { state: bytes } => {
                let values = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c));
                state.model.wlr_state(key, WindowState::from_wire(values));
            }
            wlr_handle::Event::Done => {
                let changes = state.model.wlr_done(key);
                state.report(changes);
            }
            wlr_handle::Event::Closed => {
                let changes = state.model.wlr_closed(key);
                state.wlr.remove(&key);
                handle.destroy();
                state.report(changes);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlShm,
        _: <WlShm as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlShmPool,
        _: <WlShmPool as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlBuffer, ()> for State {
    // `release` is unused by the protocol for capture buffers.
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: <WlBuffer as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtForeignToplevelImageCaptureSourceManagerV1,
        _: <ExtForeignToplevelImageCaptureSourceManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCaptureSourceV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtImageCaptureSourceV1,
        _: <ExtImageCaptureSourceV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtImageCopyCaptureManagerV1,
        _: <ExtImageCopyCaptureManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, u64> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: session_ev::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let event = match event {
            session_ev::Event::BufferSize { width, height } => {
                SessionEvent::BufferSize { width, height }
            }
            session_ev::Event::ShmFormat { format } => SessionEvent::ShmFormat(u32::from(format)),
            session_ev::Event::DmabufDevice { .. } | session_ev::Event::DmabufFormat { .. } => {
                SessionEvent::Dmabuf
            }
            session_ev::Event::Done => SessionEvent::Done,
            session_ev::Event::Stopped => SessionEvent::Stopped,
            _ => return,
        };
        state.session_event(*id, event);
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, u64> for State {
    fn event(
        state: &mut Self,
        frame: &ExtImageCopyCaptureFrameV1,
        event: frame_ev::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.frame_event(*id, frame, event);
    }
}

fn run(
    on_change: Box<dyn Fn(ToplevelChange) + Send>,
    commands: Receiver<Command>,
    wake: UnixStream,
    ready: Sender<Result<(bool, bool), ToplevelError>>,
    shared: Arc<Shared>,
) {
    let _ended = EndGuard(shared);
    let Ok(conn) = Connection::connect_to_env() else {
        let _ = ready.send(Err(ToplevelError::NoDisplay));
        return;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        let _ = ready.send(Err(ToplevelError::NoDisplay));
        return;
    };
    let qh = queue.handle();
    let Ok(list) = globals.bind::<ExtForeignToplevelListV1, _, _>(&qh, 1..=1, ()) else {
        let _ = ready.send(Err(ToplevelError::NoProtocol));
        return;
    };
    let manager = globals
        .bind::<ZwlrForeignToplevelManagerV1, _, _>(&qh, 1..=3, ())
        .ok();
    // The first seat only (v1); without one, activation is unavailable and nothing else is.
    let seat = globals.bind::<WlSeat, _, _>(&qh, 1..=1, ()).ok();
    let control = manager.is_some();
    let shm = globals.bind::<WlShm, _, _>(&qh, 1..=1, ()).ok();
    let sources = globals
        .bind::<ExtForeignToplevelImageCaptureSourceManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let copier = globals
        .bind::<ExtImageCopyCaptureManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let capture = shm.is_some() && sources.is_some() && copier.is_some();
    let mut state = State {
        list,
        manager,
        seat,
        model: Model::new(),
        ext: HashMap::new(),
        wlr: HashMap::new(),
        announce: false,
        on_change,
        qh: qh.clone(),
        shm,
        sources,
        copier,
        captures: HashMap::new(),
        next_capture: 1,
        due: Vec::new(),
    };
    // Two round trips: the first brings the handles, the second their properties and `done`s.
    let _ = queue.roundtrip(&mut state);
    let _ = queue.roundtrip(&mut state);
    state.model.baseline();
    state.announce = true;
    let _ = ready.send(Ok((control, capture)));

    let mut wake = wake;
    'main: loop {
        let mut buffer = [0u8; 64];
        while matches!(wake.read(&mut buffer), Ok(n) if n > 0) {}
        while let Ok(command) = commands.try_recv() {
            if state.command(command) {
                break 'main;
            }
        }
        // Frames asked for at a time that has come.
        let now = Instant::now();
        let mut ripe = Vec::new();
        state.due.retain(|(at, id)| {
            if *at <= now {
                ripe.push(*id);
                false
            } else {
                true
            }
        });
        for id in ripe {
            state.capture_frame(id);
        }
        // A flush that would block leaves requests unsent: wait for the socket to take them too.
        let blocked = match queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(_) => break,
        };
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        if let Some(guard) = queue.prepare_read() {
            let mut fds = [
                libc::pollfd {
                    fd: guard.connection_fd().as_raw_fd(),
                    events: libc::POLLIN | if blocked { libc::POLLOUT } else { 0 },
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two valid pollfds, live for the call.
            let timeout = state
                .due
                .iter()
                .map(|(at, _)| at.saturating_duration_since(Instant::now()))
                .min()
                .map_or(-1, |d| i32::try_from(d.as_millis() + 1).unwrap_or(i32::MAX));
            unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            let broken = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
            // The wake socket's other end is gone (the handle was dropped): end.
            if fds[1].revents & broken != 0 && fds[1].revents & libc::POLLIN == 0 {
                break;
            }
            if fds[0].revents & libc::POLLIN != 0 {
                match guard.read() {
                    Ok(_) => {}
                    // Nothing to read after all (a spurious wake): not an end.
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
            } else if fds[0].revents & broken != 0 {
                // A connection that is in error or hung up with nothing to read is over.
                break;
            } else {
                drop(guard);
            }
        }
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
    }
    // Captures end first (frame, session, buffer); nobody is told, the app is stopping them.
    for (_, capture) in state.captures.drain() {
        capture.destroy();
    }
    if let Some(sources) = state.sources.take() {
        sources.destroy();
    }
    if let Some(copier) = state.copier.take() {
        copier.destroy();
    }
    // The protocols' order: stop, wait for `finished` (one round trip), the handles, the list.
    state.announce = false;
    state.list.stop();
    if let Some(manager) = &state.manager {
        manager.stop();
    }
    let _ = queue.roundtrip(&mut state);
    for (_, handle) in state.ext.drain() {
        handle.destroy();
    }
    for (_, handle) in state.wlr.drain() {
        handle.destroy();
    }
    state.list.destroy();
    let _ = queue.flush();
}

/// Marks the thread ended however it leaves `run`.
struct EndGuard(Arc<Shared>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::Release);
    }
}
