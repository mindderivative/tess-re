//! The clipboard on Wayland: a thread with a Wayland connection of its own that speaks the
//! compositor's data-control protocol (`ext_data_control_v1`, else `zwlr_data_control_v1`), and
//! the handle ([`ClipboardHost`]) the app uses to reach it. The rules it applies (formats,
//! sizes, what a change may carry) are in [`crate::clipboard`]; read that module's header for
//! the privacy rules.
//!
//! **Who owns what.** The thread owns the connection, the event queue, the data device and
//! every Wayland object, and is the only thing that touches them. The [`ClipboardHost`] owns
//! the thread's `JoinHandle`, the command channel and one end of a wake socket; it never holds a
//! Wayland object. The only state both sides see is [`Shared`]: the formats currently on offer
//! (a `Mutex`, read without waiting for the thread) and whether the thread is alive.
//!
//! **Where bytes pass.** Only three places handle clipboard data:
//! 1. `drain`, on the *caller's* thread: reads what a source wrote into a pipe, up to the cap
//!    and the deadline, and returns it to the caller. The thread never reads data.
//! 2. `write_all_deadline`, on a short-lived writer thread per request: writes a
//!    [`Payload`]'s bytes into the pipe a receiver gave us, stalling out after
//!    [`STALL`] without progress and [`WRITE_BUDGET`] in all.
//! 3. `ReadPlan::Local`: when this process's own write is the selection, a read is answered from
//!    the stored [`Payload`]; the thread hands over the `Arc` and the *caller's* thread makes the
//!    copy, after the size cap is known to hold.
//!
//! The thread keeps a write's [`Payload`] only while its source is the selection: `cancelled`
//! (another client took the clipboard), a replacing `write`, and `clear` drop it at once (a
//! writer thread keeps only the one format it is serving, for at most [`WRITE_BUDGET`]). The
//! data is gone when the process exits, unless a clipboard manager copied it.
//!
//! **Which selection a read means.** Every change of a selection (another client's, our write
//! or clear) gets the next serial; a read may name the serial it means and is refused if the
//! selection has another when the thread resolves the offer. A write or clear retires the old
//! offer at once, so no read after it reaches the previous owner.
//!
//! **Waiting.** Nothing blocks the thread on a client: a receiver that never reads blocks one
//! writer thread for at most [`WRITE_BUDGET`] (and at most [`MAX_WRITERS`] run at once, the
//! rest are refused by closing their pipe); a source that never writes makes `read` return
//! `None` at the caller's deadline. Calls from the app wait for the thread at most
//! [`ACK_TIMEOUT`].
//!
//! Only the first seat is used (v1).

use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::client::backend::WaylandError;
use smithay_client_toolkit::reexports::client::globals::{GlobalListContents, registry_queue_init};
use smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_device, ext_data_control_manager_v1 as ext_manager,
    ext_data_control_offer_v1 as ext_offer, ext_data_control_source_v1 as ext_source,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_device, zwlr_data_control_manager_v1 as wlr_manager,
    zwlr_data_control_offer_v1 as wlr_offer, zwlr_data_control_source_v1 as wlr_source,
};

use crate::clipboard::{
    ClipboardChange, MAX_BYTES, OwnTracker, Payload, WriteRefusal, accept_offered_mime,
    foreign_change, read_is_local, serial_matches,
};

/// How long a call from the app waits for the thread to answer a command.
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long starting the thread may take (connect, two round trips).
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// A writer thread gives up when its receiver takes nothing for this long.
const STALL: Duration = Duration::from_secs(2);
/// A writer thread gives up after this long in all, however slowly the receiver reads.
const WRITE_BUDGET: Duration = Duration::from_secs(20);
/// Writer threads at once; a request beyond it is refused (its pipe closed).
const MAX_WRITERS: usize = 8;

/// Why the clipboard could not start. Carries no clipboard data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardError {
    /// No Wayland connection (no display, or a compositor that refused us).
    NoDisplay,
    /// The compositor has neither `ext_data_control_v1` nor `zwlr_data_control_v1`, or no seat.
    NoProtocol,
    /// The thread could not be started or did not answer in time.
    Thread,
}

/// What both sides of the host see.
struct Shared {
    /// The formats on offer now: `[clipboard, primary]`.
    mimes: Mutex<[Vec<String>; 2]>,
    /// The serial of each selection now (see [`ClipboardChange::serial`]).
    serials: [AtomicU64; 2],
    alive: AtomicBool,
}

impl Shared {
    fn mimes(&self) -> std::sync::MutexGuard<'_, [Vec<String>; 2]> {
        self.mimes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How a read gets its bytes, decided by the thread.
enum ReadPlan {
    /// A pipe the source was asked to write into; the caller drains it.
    Pipe(OwnedFd),
    /// This process's own write is the selection: the caller copies the format it asked for.
    Local(Arc<Payload>),
    /// No offer, the format is not on it, or the selection is not the one named.
    NotOffered,
}

enum Command {
    Read {
        mime: String,
        primary: bool,
        serial: Option<u64>,
        /// Set by the caller when it stopped waiting: the thread then does nothing.
        abandoned: Arc<AtomicBool>,
        reply: SyncSender<ReadPlan>,
    },
    Write {
        payload: Arc<Payload>,
        primary: bool,
        abandoned: Arc<AtomicBool>,
        reply: SyncSender<bool>,
    },
    Clear {
        primary: bool,
        abandoned: Arc<AtomicBool>,
        reply: SyncSender<()>,
    },
    Shutdown,
}

/// The app's handle to the clipboard thread. Thread-safe; dropping it stops the thread.
pub struct ClipboardHost {
    protocol: &'static str,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    wake: Mutex<UnixStream>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl ClipboardHost {
    /// Starts the thread. `on_change` runs on that thread for every change another client makes
    /// and every write or clear of ours, with the formats only; it must not block (queue and
    /// wake, no more). The selection already on the clipboard at start is not a change.
    pub fn start(
        on_change: impl Fn(ClipboardChange) + Send + 'static,
    ) -> Result<Self, ClipboardError> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err(ClipboardError::NoDisplay);
        }
        let (commands, command_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|_| ClipboardError::Thread)?;
        wake_rx.set_nonblocking(true).ok();
        wake_tx.set_nonblocking(true).ok();
        let (ready_tx, ready_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            mimes: Mutex::new([Vec::new(), Vec::new()]),
            alive: AtomicBool::new(true),
            serials: [AtomicU64::new(0), AtomicU64::new(0)],
        });
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("tre-clipboard".into())
            .spawn(move || {
                run(
                    Box::new(on_change),
                    command_rx,
                    wake_rx,
                    ready_tx,
                    thread_shared,
                );
            })
            .map_err(|_| ClipboardError::Thread)?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(protocol)) => Ok(Self {
                protocol,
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
                Err(ClipboardError::Thread)
            }
        }
    }

    /// The protocol in use: `"ext-data-control-v1"` or `"zwlr-data-control-v1"`; `None` once the
    /// thread has ended (the compositor went away).
    pub fn protocol(&self) -> Option<&'static str> {
        self.shared
            .alive
            .load(Ordering::Acquire)
            .then_some(self.protocol)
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

    /// The formats on offer now (`primary`: the primary selection). Does not wait for the
    /// thread. Empty when nothing is selected.
    pub fn mimes(&self, primary: bool) -> Vec<String> {
        self.shared.mimes()[usize::from(primary)].clone()
    }

    /// The serial of the selection now (`primary`: the primary selection): changes whenever the
    /// selection does, so a value read together with [`mimes`](Self::mimes) names what those
    /// formats were the formats of. See [`read`](Self::read).
    pub fn serial(&self, primary: bool) -> u64 {
        self.shared.serials[usize::from(primary)].load(Ordering::Acquire)
    }

    /// The data on offer as `mime`, or `None`: nothing selected, the format is not on offer,
    /// the owner did not finish within `timeout` (at most [`crate::clipboard::MAX_READ_TIMEOUT`]),
    /// the data is more than `cap` bytes (at most [`MAX_BYTES`]), or the thread is gone. Blocks
    /// the calling thread, never the clipboard thread.
    ///
    /// With `serial` (from a [`ClipboardChange`] or [`serial`](Self::serial)) the read is refused
    /// (`None`) unless that is still the selection's serial when the thread resolves the offer: a
    /// check made on the formats of a selection stays true of the data read.
    pub fn read(
        &self,
        mime: &str,
        primary: bool,
        serial: Option<u64>,
        timeout: Duration,
        cap: usize,
    ) -> Option<Vec<u8>> {
        let deadline = Instant::now() + timeout.min(crate::clipboard::MAX_READ_TIMEOUT);
        let cap = cap.min(MAX_BYTES);
        let (reply, answer) = mpsc::sync_channel(1);
        let abandoned = Arc::new(AtomicBool::new(false));
        if !self.send(Command::Read {
            mime: mime.to_string(),
            primary,
            serial,
            abandoned: abandoned.clone(),
            reply,
        }) {
            return None;
        }
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .min(ACK_TIMEOUT);
        let Ok(plan) = answer.recv_timeout(wait) else {
            abandoned.store(true, Ordering::Release);
            return None;
        };
        match plan {
            // The copy is made here, after the cap is known to hold, not on the clipboard thread.
            ReadPlan::Local(payload) => payload
                .get(mime)
                .filter(|bytes| bytes.len() <= cap)
                .map(<[u8]>::to_vec),
            ReadPlan::NotOffered => None,
            ReadPlan::Pipe(read_end) => match drain(read_end, deadline, cap) {
                Drained::Complete(bytes) => Some(bytes),
                Drained::TimedOut | Drained::TooBig | Drained::Failed => None,
            },
        }
    }

    /// Offers `items` (format, bytes) as the selection, all at once. `Err` when the write breaks
    /// a rule of [`crate::clipboard`] (nothing is sent); `Ok(false)` when the compositor or the
    /// thread could not take it (no primary selection, no answer in time). After a timeout the
    /// command is marked abandoned: the thread drops it unless it was already past that check,
    /// so `Ok(false)` after a timeout means "not applied", or applied late only in that race.
    pub fn write(
        &self,
        items: Vec<(String, Vec<u8>)>,
        primary: bool,
    ) -> Result<bool, WriteRefusal> {
        let payload = Arc::new(Payload::new(items)?);
        let (reply, answer) = mpsc::sync_channel(1);
        let abandoned = Arc::new(AtomicBool::new(false));
        if !self.send(Command::Write {
            payload,
            primary,
            abandoned: abandoned.clone(),
            reply,
        }) {
            return Ok(false);
        }
        match answer.recv_timeout(ACK_TIMEOUT) {
            Ok(done) => Ok(done),
            Err(_) => {
                abandoned.store(true, Ordering::Release);
                Ok(false)
            }
        }
    }

    /// Empties the selection (whoever set it). Like [`write`](Self::write), a clear the thread
    /// does not answer in time is abandoned.
    pub fn clear(&self, primary: bool) {
        let (reply, answer) = mpsc::sync_channel(1);
        let abandoned = Arc::new(AtomicBool::new(false));
        if self.send(Command::Clear {
            primary,
            abandoned: abandoned.clone(),
            reply,
        }) && answer.recv_timeout(ACK_TIMEOUT).is_err()
        {
            abandoned.store(true, Ordering::Release);
        }
    }
}

impl Drop for ClipboardHost {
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

// ---- pipes -------------------------------------------------------------------------------

pub(crate) fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `fds` has room for the two descriptors `pipe2` writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `pipe2` returned two new descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Makes `fd` non-blocking; `false` when that failed.
fn set_nonblocking(fd: &OwnedFd) -> bool {
    let raw = fd.as_raw_fd();
    // SAFETY: `raw` is a live descriptor for the whole call.
    unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        flags >= 0 && libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    }
}

/// How a wait on a descriptor ended.
enum Wait {
    Ready,
    /// The time passed (or a signal interrupted the wait: the caller looks at its deadline).
    TimedOut,
    /// `poll` itself failed.
    Failed,
}

/// Waits until `fd` has `events` or `limit` passes.
fn wait_for(fd: &OwnedFd, events: libc::c_short, limit: Duration) -> Wait {
    let millis = limit
        .as_millis()
        .saturating_add(1)
        .min(libc::c_int::MAX as u128) as libc::c_int;
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events,
        revents: 0,
    };
    // SAFETY: one valid pollfd, live for the call.
    match unsafe { libc::poll(&mut poll, 1, millis) } {
        n if n > 0 => Wait::Ready,
        0 => Wait::TimedOut,
        _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {
            Wait::TimedOut
        }
        _ => Wait::Failed,
    }
}

/// How a pipe read ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Drained {
    Complete(Vec<u8>),
    TimedOut,
    TooBig,
    Failed,
}

pub(crate) fn drain(fd: OwnedFd, deadline: Instant, cap: usize) -> Drained {
    drain_cancel(fd, deadline, cap, &AtomicBool::new(false))
}

/// How often a wait for data looks at the cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Reads `fd` to its end, or until `deadline`, or until more than `cap` bytes came, or until
/// `cancel` is set (`Failed`, within [`CANCEL_POLL`], even if the writer never writes or closes).
/// Runs on the caller's thread; the pipe's read end is closed on return.
pub(crate) fn drain_cancel(
    fd: OwnedFd,
    deadline: Instant,
    cap: usize,
    cancel: &AtomicBool,
) -> Drained {
    if !set_nonblocking(&fd) {
        return Drained::Failed;
    }
    let mut data: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Drained::Failed;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Drained::TimedOut;
        }
        match wait_for(&fd, libc::POLLIN, left.min(CANCEL_POLL)) {
            Wait::Ready => {}
            Wait::TimedOut => {
                if Instant::now() >= deadline {
                    return Drained::TimedOut;
                }
                continue;
            }
            Wait::Failed => return Drained::Failed,
        }
        // SAFETY: `chunk` is a live buffer of the length passed; `fd` is a live descriptor.
        let n = unsafe { libc::read(fd.as_raw_fd(), chunk.as_mut_ptr().cast(), chunk.len()) };
        match n {
            0 => return Drained::Complete(data),
            n if n > 0 => {
                let n = n as usize;
                if data.len() + n > cap {
                    return Drained::TooBig;
                }
                // A failed allocation is a failed read, not an abort.
                if data.try_reserve(n).is_err() {
                    return Drained::Failed;
                }
                data.extend_from_slice(&chunk[..n]);
            }
            _ => match std::io::Error::last_os_error().kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => {}
                _ => return Drained::Failed,
            },
        }
    }
}

/// Writes all of `data` into `fd`, giving up after `stall` with no progress or `budget` in all.
/// `SIGPIPE` is blocked on this thread, so a receiver that closed its end gives an error here.
pub(crate) fn write_all_deadline(
    fd: OwnedFd,
    data: &[u8],
    stall: Duration,
    budget: Duration,
) -> bool {
    write_all_cancel(fd, data, stall, budget, &AtomicBool::new(false))
}

/// [`write_all_deadline`] that also gives up (`false`, within [`CANCEL_POLL`], and writing
/// nothing more) once `cancel` is set: a drag that was cancelled or finished must not keep
/// writing into a pipe whose reader may be gone.
pub(crate) fn write_all_cancel(
    fd: OwnedFd,
    data: &[u8],
    stall: Duration,
    budget: Duration,
    cancel: &AtomicBool,
) -> bool {
    block_sigpipe();
    if !set_nonblocking(&fd) {
        // Without it a write could block past every limit here.
        return false;
    }
    let end = Instant::now() + budget;
    let mut last_progress = Instant::now();
    let mut sent = 0;
    while sent < data.len() {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let now = Instant::now();
        if now >= end || now.duration_since(last_progress) >= stall {
            return false;
        }
        let wait = end
            .saturating_duration_since(now)
            .min(stall.saturating_sub(now.duration_since(last_progress)))
            .min(CANCEL_POLL);
        match wait_for(&fd, libc::POLLOUT, wait) {
            Wait::Ready => {}
            Wait::TimedOut => continue,
            Wait::Failed => return false,
        }
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let rest = &data[sent..];
        // SAFETY: `rest` is a live slice of the length passed; `fd` is a live descriptor.
        let n = unsafe { libc::write(fd.as_raw_fd(), rest.as_ptr().cast(), rest.len()) };
        match n {
            n if n > 0 => {
                sent += n as usize;
                last_progress = Instant::now();
            }
            0 => return false,
            _ => match std::io::Error::last_os_error().kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => {}
                _ => return false,
            },
        }
    }
    true
}

fn block_sigpipe() {
    // SAFETY: the set is initialized by `sigemptyset` before use; only this thread's mask changes.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
}

static WRITERS: AtomicUsize = AtomicUsize::new(0);

/// Counts one running writer thread; gives it back on drop.
struct WriterSlot;

impl WriterSlot {
    fn take() -> Option<Self> {
        if WRITERS.fetch_add(1, Ordering::AcqRel) >= MAX_WRITERS {
            WRITERS.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self)
    }
}

impl Drop for WriterSlot {
    fn drop(&mut self) {
        WRITERS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Serves one `send` request: writes the bytes of `mime` into `fd` from a thread of its own.
/// Refuses (closing `fd`) a format the payload does not hold, and requests beyond [`MAX_WRITERS`]
/// (a limit for the whole process, shared by every paste of every selection: a program that
/// keeps eight pipes open and unread can make the next pastes of our selection come back empty
/// for as long as it does). The thread holds only the one format it serves, so the rest of the
/// payload is freed when the selection ends, whatever a slow receiver is doing.
fn serve(fd: OwnedFd, payload: &Payload, mime: &str) {
    let Some(data) = payload.share(mime) else {
        return;
    };
    let Some(slot) = WriterSlot::take() else {
        return;
    };
    let _ = thread::Builder::new()
        .name("tre-clipboard-send".into())
        .spawn(move || {
            let _slot = slot;
            let _ = write_all_deadline(fd, &data, STALL, WRITE_BUDGET);
        });
}

/// How long a drag's writer waits for a reader that takes nothing while the drag is live. A dead
/// reader is already seen at once (`EPIPE`) and the drag's end sets the cancel flag, so this is
/// only the limit for a reader that holds its end open and reads nothing: generous, because
/// giving up early would hand the target a short payload.
const DRAG_STALL: Duration = Duration::from_secs(30);
/// The most time one drag transfer may take in all.
const DRAG_BUDGET: Duration = Duration::from_secs(120);

/// [`serve`] for a drag: the same writer threads (the pool of [`MAX_WRITERS`] is shared with the
/// clipboard), and the writer stops at once, writing nothing more, when `cancel` is set (the drag
/// was cancelled or finished, so nobody reads the pipe any more). `false` when the request is
/// refused (a type the payload lacks, no free writer, no thread). A writer that ends for any
/// reason other than `cancel` without having written everything (a reader that left, a stall, the
/// time budget) sets `cut`: the target saw end of file and may take the short payload for a whole
/// one.
pub(crate) fn serve_cancelable(
    fd: OwnedFd,
    payload: &Payload,
    mime: &str,
    cancel: Arc<AtomicBool>,
    cut: Arc<AtomicBool>,
) -> bool {
    let Some(data) = payload.share(mime) else {
        return false;
    };
    let Some(slot) = WriterSlot::take() else {
        return false;
    };
    thread::Builder::new()
        .name("tre-drag-send".into())
        .spawn(move || {
            let _slot = slot;
            let complete = write_all_cancel(fd, &data, DRAG_STALL, DRAG_BUDGET, &cancel);
            if !complete && !cancel.load(Ordering::Acquire) {
                cut.store(true, Ordering::Release);
            }
        })
        .is_ok()
}

// ---- wayland objects -----------------------------------------------------------------------

/// The formats an offer lists, filled as its `offer` events come.
#[derive(Default)]
struct OfferData {
    mimes: Mutex<Vec<String>>,
}

/// What a source needs to answer a `send`: its payload, until it is cancelled.
struct SourceData {
    id: u64,
    primary: bool,
    payload: Mutex<Option<Arc<Payload>>>,
}

impl SourceData {
    fn payload(&self) -> Option<Arc<Payload>> {
        self.payload
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn drop_payload(&self) {
        self.payload
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

#[derive(Clone)]
enum Manager {
    Ext(ext_manager::ExtDataControlManagerV1),
    Wlr(wlr_manager::ZwlrDataControlManagerV1),
}

#[derive(Clone)]
enum Device {
    Ext(ext_device::ExtDataControlDeviceV1),
    Wlr(wlr_device::ZwlrDataControlDeviceV1),
}

#[derive(Clone)]
enum Offer {
    Ext(ext_offer::ExtDataControlOfferV1),
    Wlr(wlr_offer::ZwlrDataControlOfferV1),
}

#[derive(Clone)]
enum Source {
    Ext(ext_source::ExtDataControlSourceV1),
    Wlr(wlr_source::ZwlrDataControlSourceV1),
}

impl Manager {
    fn source(&self, qh: &QueueHandle<State>, data: Arc<SourceData>) -> Source {
        match self {
            Self::Ext(m) => Source::Ext(m.create_data_source(qh, data)),
            Self::Wlr(m) => Source::Wlr(m.create_data_source(qh, data)),
        }
    }

    fn device(&self, seat: &WlSeat, qh: &QueueHandle<State>) -> Device {
        match self {
            Self::Ext(m) => Device::Ext(m.get_data_device(seat, qh, ())),
            Self::Wlr(m) => Device::Wlr(m.get_data_device(seat, qh, ())),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Ext(_) => "ext-data-control-v1",
            Self::Wlr(_) => "zwlr-data-control-v1",
        }
    }

    /// Whether the primary selection can be set (`zwlr` has it from version 2).
    fn has_primary(&self) -> bool {
        match self {
            Self::Ext(_) => true,
            Self::Wlr(m) => m.version() >= 2,
        }
    }
}

impl Device {
    fn set_selection(&self, primary: bool, source: Option<&Source>) {
        match (self, source) {
            (Self::Ext(d), None) => {
                if primary {
                    d.set_primary_selection(None)
                } else {
                    d.set_selection(None)
                }
            }
            (Self::Ext(d), Some(Source::Ext(s))) => {
                if primary {
                    d.set_primary_selection(Some(s))
                } else {
                    d.set_selection(Some(s))
                }
            }
            (Self::Wlr(d), None) => {
                if primary {
                    d.set_primary_selection(None)
                } else {
                    d.set_selection(None)
                }
            }
            (Self::Wlr(d), Some(Source::Wlr(s))) => {
                if primary {
                    d.set_primary_selection(Some(s))
                } else {
                    d.set_selection(Some(s))
                }
            }
            // A source always comes from the manager of the device's own family.
            _ => {}
        }
    }
}

impl Offer {
    fn mimes(&self) -> Vec<String> {
        let data = match self {
            Self::Ext(o) => o.data::<OfferData>(),
            Self::Wlr(o) => o.data::<OfferData>(),
        };
        data.map(|d| {
            d.mimes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        })
        .unwrap_or_default()
    }

    fn receive(&self, mime: String, fd: &OwnedFd) {
        match self {
            Self::Ext(o) => o.receive(mime, fd.as_fd()),
            Self::Wlr(o) => o.receive(mime, fd.as_fd()),
        }
    }

    fn destroy(&self) {
        match self {
            Self::Ext(o) => o.destroy(),
            Self::Wlr(o) => o.destroy(),
        }
    }
}

impl Source {
    fn offer(&self, mime: &str) {
        match self {
            Self::Ext(s) => s.offer(mime.to_string()),
            Self::Wlr(s) => s.offer(mime.to_string()),
        }
    }

    fn destroy(&self) {
        match self {
            Self::Ext(s) => s.destroy(),
            Self::Wlr(s) => s.destroy(),
        }
    }
}

/// Our own source, the one that is the selection now (per selection).
struct Active {
    source: Source,
    data: Arc<SourceData>,
    payload: Arc<Payload>,
}

struct State {
    manager: Manager,
    device: Device,
    /// The offer for the selection now: `[clipboard, primary]`.
    offers: [Option<Offer>; 2],
    active: [Option<Active>; 2],
    tracker: OwnTracker,
    next_source: u64,
    shared: Arc<Shared>,
    on_change: Box<dyn Fn(ClipboardChange) + Send>,
    /// Off while the selection that was there at start is learned: that is not a change.
    announce: bool,
    /// A `primary_selection` event has come: the compositor has a primary selection.
    primary_seen: bool,
    alive: bool,
    /// Counts selection changes, over both selections (`ClipboardChange::serial`).
    counter: u64,
    /// The selection is the one our own source offers (not yet taken, no one else's announced).
    own_current: [bool; 2],
}

impl State {
    /// Whether the primary selection can be set: the protocol has it and the compositor has
    /// announced one (a compositor without a primary selection sends no such event, and the
    /// `ext` protocol would ignore the request without a word).
    fn primary_ok(&self) -> bool {
        self.manager.has_primary() && self.primary_seen
    }

    /// Publishes the formats of the selection `kind` for readers that do not wait for this thread,
    /// and (`bump`) gives the selection a new serial, which is returned. The serial is stored
    /// while the formats' lock is held, so a reader that takes the serial first and the formats
    /// second never sees formats older than its serial.
    fn publish(&mut self, kind: usize, mimes: &[String], bump: bool) -> u64 {
        let mut formats = self.shared.mimes();
        formats[kind] = mimes.to_vec();
        if bump {
            self.counter += 1;
            self.shared.serials[kind].store(self.counter, Ordering::Release);
        }
        self.shared.serials[kind].load(Ordering::Acquire)
    }

    /// The compositor announced the selection (`offer`: `None` = empty).
    fn selection(&mut self, primary: bool, offer: Option<Offer>) {
        self.primary_seen |= primary;
        let kind = usize::from(primary);
        if let Some(old) = self.offers[kind].take() {
            old.destroy();
        }
        let mimes = offer.as_ref().map(Offer::mimes).unwrap_or_default();
        self.offers[kind] = offer;
        if self.tracker.take_echo(primary, &mimes) {
            // The echo of our own write: the write told the app already, and the selection keeps
            // the serial the write gave it.
            self.publish(kind, &mimes, false);
            return;
        }
        // Someone else's: whatever of ours was current is not any more.
        self.own_current[kind] = false;
        let serial = self.publish(kind, &mimes, true);
        if let Some(change) = foreign_change(self.announce, mimes, primary, serial) {
            (self.on_change)(change);
        }
    }

    /// Our source `id` was cancelled (another client took the selection) or is being ended.
    fn cancelled(&mut self, data: &SourceData, source: &Source) {
        data.drop_payload();
        source.destroy();
        let kind = usize::from(data.primary);
        if self.active[kind]
            .as_ref()
            .is_some_and(|active| active.data.id == data.id)
        {
            self.active[kind] = None;
            self.own_current[kind] = false;
            // A cancel is definitive: another client holds the selection. If no announcement
            // of it was judged foreign yet (it was taken for our echo, or has not come), tell
            // it now with the formats of the offer we have.
            if self.tracker.cancel(data.primary) {
                let mimes = self.offers[kind]
                    .as_ref()
                    .map(Offer::mimes)
                    .unwrap_or_default();
                let serial = self.publish(kind, &mimes, true);
                if let Some(change) = foreign_change(self.announce, mimes, data.primary, serial) {
                    (self.on_change)(change);
                }
            }
        }
    }

    /// Ends the offer and the source of the selection `kind` that were ours or someone's before
    /// a write or clear, at once: a read after it must not reach the previous owner, and a
    /// replaced payload is freed now, not when the compositor's `cancelled` comes.
    fn retire(&mut self, kind: usize) {
        if let Some(old) = self.offers[kind].take() {
            old.destroy();
        }
        if let Some(old) = self.active[kind].take() {
            old.data.drop_payload();
            old.source.destroy();
        }
        self.own_current[kind] = false;
    }

    fn write(&mut self, qh: &QueueHandle<State>, payload: Arc<Payload>, primary: bool) -> bool {
        if primary && !self.primary_ok() {
            return false;
        }
        let kind = usize::from(primary);
        self.next_source += 1;
        let data = Arc::new(SourceData {
            id: self.next_source,
            primary,
            payload: Mutex::new(Some(payload.clone())),
        });
        let source = self.manager.source(qh, data.clone());
        for mime in payload.mimes() {
            source.offer(mime);
        }
        self.device.set_selection(primary, Some(&source));
        // The previous source (ours) is destroyed here, after the new one is set; its
        // `cancelled`, if it still comes, finds nothing to do.
        self.retire(kind);
        self.active[kind] = Some(Active {
            source,
            data,
            payload: payload.clone(),
        });
        self.own_current[kind] = true;
        let mimes: Vec<String> = payload.mimes().map(str::to_string).collect();
        let serial = self.publish(kind, &mimes, true);
        self.tracker.expect(primary, mimes.clone());
        (self.on_change)(ClipboardChange {
            mimes,
            primary,
            own: true,
            serial,
        });
        true
    }

    fn clear(&mut self, primary: bool) {
        let kind = usize::from(primary);
        if primary && !self.primary_ok() {
            return;
        }
        self.device.set_selection(primary, None);
        self.retire(kind);
        let serial = self.publish(kind, &[], true);
        self.tracker.expect(primary, Vec::new());
        (self.on_change)(ClipboardChange {
            mimes: Vec::new(),
            primary,
            own: true,
            serial,
        });
    }

    /// How `mime` of the selection can be read now. `serial`: the selection the caller means; if
    /// it is not the current one nothing is read.
    fn read(&mut self, mime: &str, primary: bool, serial: Option<u64>) -> ReadPlan {
        let kind = usize::from(primary);
        // This thread is the only writer of the serial.
        if !serial_matches(serial, self.shared.serials[kind].load(Ordering::Acquire)) {
            return ReadPlan::NotOffered;
        }
        // Our own write is the selection: its bytes, not a trip through the compositor.
        if let Some(active) = &self.active[kind]
            && read_is_local(self.own_current[kind], active.data.payload().is_some())
        {
            return if active.payload.get(mime).is_some() {
                ReadPlan::Local(active.payload.clone())
            } else {
                ReadPlan::NotOffered
            };
        }
        let Some(offer) = &self.offers[kind] else {
            return ReadPlan::NotOffered;
        };
        // `receive` is only ever asked for a name the offer itself listed (names that were kept
        // by `accept_offered_mime`: no NUL, no control character, bounded): a name the caller
        // made up never goes on the wire.
        if !offer.mimes().iter().any(|offered| offered == mime) {
            return ReadPlan::NotOffered;
        }
        let Ok((read_end, write_end)) = pipe() else {
            return ReadPlan::NotOffered;
        };
        offer.receive(mime.to_string(), &write_end);
        // Our copy of the write end closes here; the compositor has its own.
        ReadPlan::Pipe(read_end)
    }
}

// ---- dispatch (one set of impls per protocol family) ------------------------------------------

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

/// The impls for one protocol family; the two families have the same shape and different types.
macro_rules! family {
    ($Family:ident, $device:ident, $offer:ident, $source:ident,
     $Manager:ty, $Device:ty, $Offer:ty, $Source:ty) => {
        impl Dispatch<$Manager, ()> for State {
            fn event(
                _: &mut Self,
                _: &$Manager,
                _: <$Manager as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<$Device, ()> for State {
            // `data_offer` is event 0 in both protocols.
            event_created_child!(State, $Device, [
                0 => ($Offer, OfferData::default())
            ]);

            fn event(
                state: &mut Self,
                _: &$Device,
                event: <$Device as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $device::Event::Selection { id } => {
                        state.selection(false, id.map(Offer::$Family));
                    }
                    $device::Event::PrimarySelection { id } => {
                        state.selection(true, id.map(Offer::$Family));
                    }
                    $device::Event::Finished => state.alive = false,
                    _ => {}
                }
            }
        }

        impl Dispatch<$Offer, OfferData> for State {
            fn event(
                _: &mut Self,
                _: &$Offer,
                event: <$Offer as Proxy>::Event,
                data: &OfferData,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $offer::Event::Offer { mime_type } = event {
                    let mut mimes = data.mimes.lock().unwrap_or_else(PoisonError::into_inner);
                    if accept_offered_mime(mimes.len(), &mime_type) {
                        mimes.push(mime_type);
                    }
                }
            }
        }

        impl Dispatch<$Source, Arc<SourceData>> for State {
            fn event(
                state: &mut Self,
                source: &$Source,
                event: <$Source as Proxy>::Event,
                data: &Arc<SourceData>,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $source::Event::Send { mime_type, fd } => {
                        if let Some(payload) = data.payload() {
                            serve(fd, &payload, &mime_type);
                        }
                    }
                    $source::Event::Cancelled => {
                        state.cancelled(data, &Source::$Family(source.clone()));
                    }
                    _ => {}
                }
            }
        }
    };
}

family!(
    Ext,
    ext_device,
    ext_offer,
    ext_source,
    ext_manager::ExtDataControlManagerV1,
    ext_device::ExtDataControlDeviceV1,
    ext_offer::ExtDataControlOfferV1,
    ext_source::ExtDataControlSourceV1
);
family!(
    Wlr,
    wlr_device,
    wlr_offer,
    wlr_source,
    wlr_manager::ZwlrDataControlManagerV1,
    wlr_device::ZwlrDataControlDeviceV1,
    wlr_offer::ZwlrDataControlOfferV1,
    wlr_source::ZwlrDataControlSourceV1
);

// ---- the thread ---------------------------------------------------------------------------

fn run(
    on_change: Box<dyn Fn(ClipboardChange) + Send>,
    commands: Receiver<Command>,
    wake: UnixStream,
    ready: Sender<Result<&'static str, ClipboardError>>,
    shared: Arc<Shared>,
) {
    let ended = EndGuard(shared.clone());
    let Ok(conn) = Connection::connect_to_env() else {
        let _ = ready.send(Err(ClipboardError::NoDisplay));
        return;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        let _ = ready.send(Err(ClipboardError::NoDisplay));
        return;
    };
    let qh = queue.handle();
    let manager =
        if let Ok(m) = globals.bind::<ext_manager::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()) {
            Manager::Ext(m)
        } else if let Ok(m) =
            globals.bind::<wlr_manager::ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ())
        {
            Manager::Wlr(m)
        } else {
            let _ = ready.send(Err(ClipboardError::NoProtocol));
            return;
        };
    // The first seat only (v1).
    let Ok(seat) = globals.bind::<WlSeat, _, _>(&qh, 1..=1, ()) else {
        let _ = ready.send(Err(ClipboardError::NoProtocol));
        return;
    };
    let device = manager.device(&seat, &qh);
    let protocol = manager.name();
    let mut state = State {
        manager,
        device,
        offers: [None, None],
        active: [None, None],
        tracker: OwnTracker::default(),
        next_source: 0,
        shared: shared.clone(),
        on_change,
        announce: false,
        primary_seen: false,
        alive: true,
        counter: 0,
        own_current: [false, false],
    };
    // The selection already there arrives with the first round trips.
    let _ = queue.roundtrip(&mut state);
    let _ = queue.roundtrip(&mut state);
    state.announce = true;
    let _ = ready.send(Ok(protocol));

    let mut wake = wake;
    while state.alive {
        let mut buffer = [0u8; 64];
        while matches!(wake.read(&mut buffer), Ok(n) if n > 0) {}
        let mut shutdown = false;
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Read {
                    mime,
                    primary,
                    serial,
                    abandoned,
                    reply,
                } => {
                    // A caller that stopped waiting gets nothing started for it.
                    if !abandoned.load(Ordering::Acquire) {
                        let _ = reply.try_send(state.read(&mime, primary, serial));
                    }
                }
                Command::Write {
                    payload,
                    primary,
                    abandoned,
                    reply,
                } => {
                    if !abandoned.load(Ordering::Acquire) {
                        let _ = reply.try_send(state.write(&qh, payload, primary));
                    }
                }
                Command::Clear {
                    primary,
                    abandoned,
                    reply,
                } => {
                    if !abandoned.load(Ordering::Acquire) {
                        state.clear(primary);
                        let _ = reply.try_send(());
                    }
                }
                Command::Shutdown => shutdown = true,
            }
        }
        if shutdown {
            break;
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
            unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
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
    // Our sources die with the connection: drop what they held before it goes.
    for active in state.active.iter_mut().filter_map(Option::take) {
        active.data.drop_payload();
        active.source.destroy();
    }
    let _ = queue.flush();
    drop(ended);
}

/// Marks the thread ended however it leaves `run`.
struct EndGuard(Arc<Shared>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The writer-slot pool is process-wide, so the tests that take slots (or start writer
    /// threads, which hold one until they end) run one at a time, each starting with the pool
    /// empty again (a writer drops its slot a moment after its last visible effect).
    static SLOT_TESTS: Mutex<()> = Mutex::new(());

    fn slot_guard() -> std::sync::MutexGuard<'static, ()> {
        let guard = SLOT_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        let end = Instant::now() + Duration::from_secs(10);
        while WRITERS.load(Ordering::Acquire) != 0 && Instant::now() < end {
            thread::sleep(Duration::from_millis(10));
        }
        guard
    }

    fn deadline(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn dnd_a_cancelled_drag_writer_writes_nothing_more() {
        // The reader never reads, so a large write would stall; with `cancel` set the writer
        // returns at once, and none of the bytes reaches the pipe.
        let (read_end, write_end) = pipe().unwrap();
        let cancel = AtomicBool::new(true);
        let started = Instant::now();
        assert!(!write_all_cancel(
            write_end,
            &vec![7u8; 1 << 20],
            Duration::from_secs(5),
            Duration::from_secs(20),
            &cancel
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            drain(read_end, deadline(1000), 1 << 21),
            Drained::Complete(Vec::new()),
            "the pipe closed with nothing in it"
        );
    }

    #[test]
    fn dnd_a_drag_writer_stops_when_the_drag_ends_midway() {
        let (read_end, write_end) = pipe().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let writer_cancel = cancel.clone();
        let writer = thread::spawn(move || {
            // More than a pipe holds: the writer blocks until cancelled.
            write_all_cancel(
                write_end,
                &vec![1u8; 4 << 20],
                Duration::from_secs(30),
                Duration::from_secs(60),
                &writer_cancel,
            )
        });
        thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::Release);
        let started = Instant::now();
        assert!(!writer.join().unwrap());
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(read_end);
    }

    #[test]
    fn dnd_a_drag_writer_delivers_the_whole_payload_when_not_cancelled() {
        let (read_end, write_end) = pipe().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let expected = data.clone();
        let writer = thread::spawn(move || {
            write_all_cancel(
                write_end,
                &data,
                Duration::from_secs(5),
                Duration::from_secs(20),
                &cancel,
            )
        });
        let got = drain(read_end, deadline(10_000), 1 << 20);
        assert!(writer.join().unwrap());
        assert_eq!(got, Drained::Complete(expected));
    }

    #[test]
    fn dnd_a_receiver_that_closed_its_end_is_an_error_not_a_crash() {
        let (read_end, write_end) = pipe().unwrap();
        drop(read_end);
        assert!(!write_all_cancel(
            write_end,
            b"data",
            Duration::from_secs(1),
            Duration::from_secs(2),
            &AtomicBool::new(false)
        ));
    }

    fn big_payload() -> Payload {
        Payload::new(vec![("image/png".to_string(), vec![9u8; 1 << 20])]).unwrap()
    }

    fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if done() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        done()
    }

    #[test]
    fn dnd_a_drag_writer_whose_reader_left_marks_the_transfer_cut() {
        let _serial = slot_guard();
        let (read_end, write_end) = pipe().unwrap();
        drop(read_end);
        let cancel = Arc::new(AtomicBool::new(false));
        let cut = Arc::new(AtomicBool::new(false));
        assert!(serve_cancelable(
            write_end,
            &big_payload(),
            "image/png",
            cancel,
            cut.clone()
        ));
        assert!(wait_until(Duration::from_secs(5), || cut.load(Ordering::Acquire)));
    }

    #[test]
    fn dnd_a_drag_writer_stopped_by_the_drags_end_is_not_a_cut() {
        let _serial = slot_guard();
        let (read_end, write_end) = pipe().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let cut = Arc::new(AtomicBool::new(false));
        assert!(serve_cancelable(
            write_end,
            &big_payload(),
            "image/png",
            cancel.clone(),
            cut.clone()
        ));
        thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::Release);
        // The writer ends (the pool slot is free again) without having been cut.
        thread::sleep(Duration::from_millis(300));
        assert!(!cut.load(Ordering::Acquire));
        drop(read_end);
    }

    #[test]
    fn dnd_a_complete_drag_transfer_is_not_a_cut() {
        let _serial = slot_guard();
        let (read_end, write_end) = pipe().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let cut = Arc::new(AtomicBool::new(false));
        assert!(serve_cancelable(
            write_end,
            &big_payload(),
            "image/png",
            cancel,
            cut.clone()
        ));
        assert_eq!(
            drain(read_end, deadline(10_000), 2 << 20),
            Drained::Complete(vec![9u8; 1 << 20])
        );
        thread::sleep(Duration::from_millis(100));
        assert!(!cut.load(Ordering::Acquire));
    }

    #[test]
    fn dnd_a_refused_serve_is_reported_to_the_caller() {
        let _serial = slot_guard();
        let (_read_end, write_end) = pipe().unwrap();
        assert!(!serve_cancelable(
            write_end,
            &big_payload(),
            "text/plain",
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false))
        ));
    }

    #[test]
    fn a_pipe_read_returns_what_the_writer_wrote_when_it_closes() {
        let (read_end, write_end) = pipe().unwrap();
        let writer = thread::spawn(move || {
            assert!(write_all_deadline(
                write_end,
                b"hello clipboard",
                Duration::from_secs(1),
                Duration::from_secs(5)
            ));
        });
        let got = drain(read_end, deadline(5000), 1024);
        writer.join().unwrap();
        assert_eq!(got, Drained::Complete(b"hello clipboard".to_vec()));
    }

    #[test]
    fn a_pipe_read_times_out_on_a_writer_that_never_answers() {
        let (read_end, _write_end) = pipe().unwrap();
        let started = Instant::now();
        assert_eq!(drain(read_end, deadline(100), 1024), Drained::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_pipe_read_times_out_on_a_writer_that_trickles_forever() {
        let (read_end, write_end) = pipe().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_writer = stop.clone();
        let writer = thread::spawn(move || {
            let mut file = std::fs::File::from(write_end);
            while !stop_writer.load(Ordering::Acquire) {
                if file.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let started = Instant::now();
        let got = drain(read_end, deadline(150), 1 << 20);
        stop.store(true, Ordering::Release);
        writer.join().unwrap();
        assert_eq!(got, Drained::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_pipe_read_stops_at_the_cap() {
        let (read_end, write_end) = pipe().unwrap();
        let writer = thread::spawn(move || {
            let big = vec![7u8; 300_000];
            // The reader gives up before the end: the write fails or stalls out.
            write_all_deadline(
                write_end,
                &big,
                Duration::from_millis(300),
                Duration::from_secs(2),
            )
        });
        assert_eq!(drain(read_end, deadline(5000), 100_000), Drained::TooBig);
        assert!(!writer.join().unwrap());
        // Exactly the cap is allowed.
        let (read_end, write_end) = pipe().unwrap();
        assert!(write_all_deadline(
            write_end,
            &[1u8; 1000],
            Duration::from_secs(1),
            Duration::from_secs(2)
        ));
        assert_eq!(
            drain(read_end, deadline(1000), 1000),
            Drained::Complete(vec![1u8; 1000])
        );
    }

    #[test]
    fn a_write_to_a_receiver_that_never_reads_gives_up() {
        let (_read_end, write_end) = pipe().unwrap();
        let big = vec![0u8; 4 * 1024 * 1024];
        let started = Instant::now();
        assert!(!write_all_deadline(
            write_end,
            &big,
            Duration::from_millis(200),
            Duration::from_secs(5)
        ));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_write_to_a_closed_receiver_fails_without_a_signal() {
        let (read_end, write_end) = pipe().unwrap();
        drop(read_end);
        assert!(!write_all_deadline(
            write_end,
            b"data",
            Duration::from_secs(1),
            Duration::from_secs(1)
        ));
    }

    #[test]
    fn writer_slots_are_limited_and_given_back() {
        let _serial = slot_guard();
        let slots: Vec<_> = (0..MAX_WRITERS).map(|_| WriterSlot::take()).collect();
        assert!(slots.iter().all(Option::is_some));
        assert!(WriterSlot::take().is_none(), "a ninth writer is refused");
        drop(slots);
        assert!(WriterSlot::take().is_some(), "slots come back");
    }

    #[test]
    fn without_a_display_the_host_does_not_start() {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            assert_eq!(
                ClipboardHost::start(|_| {}).err(),
                Some(ClipboardError::NoDisplay)
            );
        }
    }

    #[test]
    fn a_hostile_offer_cannot_grow_the_format_list() {
        let mut kept: Vec<String> = Vec::new();
        for i in 0..10_000 {
            let mime = format!("x/{i}");
            if accept_offered_mime(kept.len(), &mime) {
                kept.push(mime);
            }
        }
        assert_eq!(kept.len(), crate::clipboard::MAX_OFFERED_MIMES);
    }
}
