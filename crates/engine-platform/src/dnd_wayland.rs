//! New: the Wayland drop target. `winit` 0.30 never binds `wl_data_device_manager`, so on a
//! Wayland session nothing dropped on a window reaches it: not a file (`file_drop` never fired
//! there), not text. This module binds it on a second event queue of the connection `winit`
//! already owns (as `layer` does for layer surfaces), makes a `wl_data_device` per seat and turns
//! its `enter` / `motion` / `leave` / `drop` into [`DndEvent`]s the event loop delivers as
//! `InputEvent::DragEnter` and its siblings (`engine-py` routes them exactly as `simulate` does).
//!
//! **Threads.** The Wayland thread (`tre-dnd`) owns the queue and answers the compositor; the
//! event loop thread owns every window and the app's Python. They meet in two places only:
//!
//! * events go out through a callback that posts `PlatformEvent::Dnd` (the loop thread then finds
//!   the window, scales the position, calls the host's `on_input`);
//! * the app's answer comes back through the shared [`DragOffer`] (`engine_core::dnd`): after the
//!   app's `drag_over` handlers return, the offer holds the accepted type and action. The Wayland
//!   thread looks at it every [`ANSWER_POLL`] while a drag is over a window and sends
//!   `wl_data_offer.accept` / `set_actions` when it changed. Until the app has answered nothing
//!   is accepted (the compositor shows "not droppable"), and the answer is never read while a
//!   `drag_over` is half-handled ([`DragOffer::settled_answer`]).
//!
//! **The drop.** `wl_data_offer.receive` hands the source a pipe; the Python handler runs on the
//! loop thread while the queue runs on this one, so a `read()` inside the handler could not wait
//! for the queue without risking a deadlock. Instead the bytes are read *eagerly*, at the drop and
//! never before it, on a short-lived worker thread (`tre-dnd-drop`), then put in the offer
//! ([`DragOffer::fill`]), `wl_data_offer.finish` is sent and only then does the loop thread hear
//! the drop; `read()` is an in-memory lookup. What is read (see [`eager_plan`]): the type the app
//! accepted, `text/uri-list` if offered (it is what `file_drop` needs), and the other offered
//! types the clipboard may also write (`clipboard::allowed_write_mime`), at most
//! [`MAX_EAGER_ITEMS`] types and `engine_core::dnd::MAX_BYTES` in all, within
//! [`DROP_READ_BUDGET`]. If the accepted type cannot be read in full (a stalled source, too
//! large) nothing is finished (the source sees the drag cancelled, so a `move` does not delete
//! what the app never got) and the app hears `drag_leave`, not `drop`. Any other type that fails
//! is simply not in the offer (`read` gives `None`).
//!
//! **Lifetime.** Every libwayland request a worker makes goes through [`Life::wayland`], which
//! runs it only while the host lives; dropping the host (in `exiting`, before `winit` closes the
//! display) stops that gate, cancels the workers' blocked reads and waits (at most
//! [`WORKER_WAIT`]) for them. A worker whose offer was overtaken by a newer `enter` (the toolkit
//! destroys the dropped offer then) or is no longer alive delivers a leave, never a drop, and an
//! empty read of a dead offer is a failure ([`settle_read`]).
//!
//! **Privacy.** No byte is requested before the drop; offered names go through
//! `engine_core::dnd::sanitize_offered` (an offer with more than [`MAX_RAW_NAMES`] names, or
//! none usable, is ignored: never accepted); nothing here logs or prints payload bytes or puts
//! them in an error. The offer's `wl_data_offer` is destroyed at the leave or after the drop.
//!
//! **Not covered:** a drag started by this very process (no drag source exists yet), the
//! `ask` action (the app can answer `copy` or `move`), and Wayland has no `link` action.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use engine_core::dnd::{MAX_BYTES, MAX_MIMES, URI_LIST_MIME, normalize_mime, sanitize_offered};
use engine_core::{DragOffer, DropAction, InputEvent, OfferRef};
use peniko::kurbo::Point;
use smithay_client_toolkit::data_device_manager::DataDeviceManagerState;
use smithay_client_toolkit::data_device_manager::data_device::{
    DataDevice, DataDeviceData, DataDeviceHandler,
};
use smithay_client_toolkit::data_device_manager::data_offer::{
    DataOfferHandler, DragOffer as WlDragOffer,
};
use smithay_client_toolkit::data_device_manager::data_source::DataSourceHandler;
use smithay_client_toolkit::reexports::client::backend::{ObjectId, WaylandError};
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::wl_data_device::WlDataDevice;
use smithay_client_toolkit::reexports::client::protocol::wl_data_device_manager::DndAction;
use smithay_client_toolkit::reexports::client::protocol::wl_data_source::WlDataSource;
use smithay_client_toolkit::reexports::client::protocol::{wl_seat, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::{
    delegate_data_device, delegate_registry, delegate_seat, registry_handlers,
};
use wayland_backend::client::Backend;
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::{Window, WindowId};

use crate::clipboard::allowed_write_mime;
use crate::clipboard_host::{Drained, drain_cancel, pipe};
use crate::layer::RawPtr;
use crate::{MultiWindowApp, PlatformEvent, WindowLifecycle};

/// How often the Wayland thread looks at the app's answer while a drag is over a window.
const ANSWER_POLL: Duration = Duration::from_millis(10);
/// The most types read at a drop.
pub(crate) const MAX_EAGER_ITEMS: usize = 8;
/// How long all reads of one drop may take together.
pub(crate) const DROP_READ_BUDGET: Duration = Duration::from_secs(10);
/// An offer listing more names than this is ignored whole (the names are not read, so a source
/// cannot make this process hold or scan an unbounded list).
pub(crate) const MAX_RAW_NAMES: usize = 4 * MAX_MIMES;

/// What the Wayland thread reports, in the surface's own logical coordinates.
pub(crate) struct DndEvent {
    /// The address of the `wl_surface` proxy the drag is over (see [`surface_key`]).
    pub surface: usize,
    pub kind: DndKind,
}

pub(crate) enum DndKind {
    Enter {
        offer: Arc<DragOffer>,
        at: (f64, f64),
    },
    Over {
        offer: Arc<DragOffer>,
        at: (f64, f64),
    },
    Leave {
        offer: Arc<DragOffer>,
    },
    /// The payload is in the offer already.
    Drop {
        offer: Arc<DragOffer>,
        at: (f64, f64),
    },
}

// ---- pure rules (no compositor): unit-tested ---------------------------------------------

/// The usable names of an offer heard from the compositor as `(normalized, as sent)` pairs: the
/// normalized name is what the app sees (lowercase, validated, at most [`MAX_MIMES`]), the
/// other is the exact spelling the source offered, which `accept` and `receive` must use.
/// `None` when the offer is over [`MAX_RAW_NAMES`] names or none is usable.
pub(crate) fn offered_pairs(raw: &[String]) -> Option<Vec<(String, String)>> {
    if raw.len() > MAX_RAW_NAMES {
        return None;
    }
    let pairs: Vec<(String, String)> = sanitize_offered(raw.iter().cloned())
        .into_iter()
        .filter_map(|name| {
            let wire = raw
                .iter()
                .find(|r| normalize_mime(r).as_deref() == Some(name.as_str()))?
                .clone();
            Some((name, wire))
        })
        .collect();
    (!pairs.is_empty()).then_some(pairs)
}

/// The spelling of normalized `name` to put on the wire.
fn wire_name<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, wire)| wire.as_str())
}

/// The actions a source offers, as the app sees them. A source with none (protocol version 1 or
/// 2, which cannot negotiate) or only `ask` is treated as offering `copy`.
pub(crate) fn actions_of(flags: DndAction) -> Vec<DropAction> {
    let mut actions = Vec::new();
    if flags.contains(DndAction::Copy) {
        actions.push(DropAction::Copy);
    }
    if flags.contains(DndAction::Move) {
        actions.push(DropAction::Move);
    }
    if actions.is_empty() {
        actions.push(DropAction::Copy);
    }
    actions
}

/// The wire flag for an action. Wayland has no `link`: it cannot be offered, so it cannot be
/// accepted, and this maps it to nothing.
fn action_flag(action: DropAction) -> DndAction {
    match action {
        DropAction::Copy => DndAction::Copy,
        DropAction::Move => DndAction::Move,
        DropAction::Link => DndAction::empty(),
    }
}

/// What the compositor has been told about the drag over the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// Nothing is accepted (the start state, and any `drag_over` the app left unanswered).
    Reject,
    Accept {
        /// Normalized.
        mime: String,
        action: DropAction,
    },
}

/// What to send now, given the offer's settled answer (`None`: the app is still answering) and
/// what was sent last; `None` when nothing needs sending.
pub(crate) fn next_reply(
    settled: Option<Option<(String, DropAction)>>,
    sent: &Reply,
) -> Option<Reply> {
    let reply = match settled? {
        None => Reply::Reject,
        Some((mime, action)) => Reply::Accept { mime, action },
    };
    (reply != *sent).then_some(reply)
}

/// The types to read at a drop, in order: the one the app accepted, `text/uri-list` if offered,
/// then every other offered type the clipboard may also write; at most [`MAX_EAGER_ITEMS`].
pub(crate) fn eager_plan(listed: &[String], accepted: &str) -> Vec<String> {
    let mut plan = vec![accepted.to_string()];
    let mut push = |mime: &str| {
        if plan.len() < MAX_EAGER_ITEMS && !plan.iter().any(|p| p == mime) {
            plan.push(mime.to_string());
        }
    };
    if listed.iter().any(|m| m == URI_LIST_MIME) {
        push(URI_LIST_MIME);
    }
    for mime in listed {
        if allowed_write_mime(mime).is_some() {
            push(mime);
        }
    }
    plan
}

/// Reads every type of `plan` through `read(type, bytes_left)`. The first (the accepted type)
/// must come whole or the drop fails (`None`); any other that does not is left out. The bytes of
/// all together stay within `MAX_BYTES`. After the first `TimedOut` or `TooBig` nothing more is
/// asked for: the time or the bytes are spent, and a source should not be made to start
/// transfers whose pipe is closed at once.
pub(crate) fn collect_payload(
    plan: &[String],
    mut read: impl FnMut(&str, usize) -> Drained,
) -> Option<Vec<(String, Vec<u8>)>> {
    let mut total = 0usize;
    let mut out = Vec::with_capacity(plan.len());
    for (i, mime) in plan.iter().enumerate() {
        match read(mime, MAX_BYTES - total) {
            Drained::Complete(bytes) => {
                total += bytes.len();
                out.push((mime.clone(), bytes));
            }
            _ if i == 0 => return None,
            Drained::TimedOut | Drained::TooBig => break,
            Drained::Failed => {}
        }
    }
    Some(out)
}

/// A read that ended at once with no bytes on a drop offer that is no longer alive was never
/// served (the request went to a destroyed object, and our own end of the pipe closing looks like
/// an empty answer): it failed, it is not an empty payload.
pub(crate) fn settle_read(result: Drained, offer_alive: bool) -> Drained {
    match result {
        Drained::Complete(bytes) if bytes.is_empty() && !offer_alive => Drained::Failed,
        other => other,
    }
}

/// Whether a drop that began at generation `started_at` has been overtaken by a newer `enter`
/// (which makes the toolkit destroy the dropped offer under the worker).
pub(crate) fn is_stale(generation: &AtomicU64, started_at: u64) -> bool {
    generation.load(Ordering::Acquire) != started_at
}

/// What keeps the drop workers from touching `winit`'s `wl_display` after the loop ended. A worker
/// makes every libwayland call through [`wayland`](Self::wayland), which runs it only while the
/// host is not stopped; [`stop_and_wait`](Self::stop_and_wait) takes the same gate to stop, so
/// no call is in flight once it has returned, and none starts later.
pub(crate) struct Life {
    stopped: AtomicBool,
    gate: Mutex<()>,
    workers: Mutex<usize>,
    done: Condvar,
}

impl Life {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            stopped: AtomicBool::new(false),
            gate: Mutex::new(()),
            workers: Mutex::new(0),
            done: Condvar::new(),
        })
    }

    /// Counts a worker until the token is dropped.
    pub(crate) fn register_worker(self: &Arc<Self>) -> WorkerToken {
        *self.workers.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        WorkerToken(self.clone())
    }

    /// Runs `call` (one or a few short libwayland requests, never a wait) unless stopped.
    pub(crate) fn wayland<T>(&self, call: impl FnOnce() -> T) -> Option<T> {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if self.stopped.load(Ordering::Acquire) {
            None
        } else {
            Some(call())
        }
    }

    /// The flag a blocked read polls to end early.
    pub(crate) fn stopped_flag(&self) -> &AtomicBool {
        &self.stopped
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Stops: blocked reads return, no further call runs. Then waits up to `limit` for the
    /// workers to finish; `false` if some did not (they make no more libwayland calls).
    pub(crate) fn stop_and_wait(&self, limit: Duration) -> bool {
        {
            let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            self.stopped.store(true, Ordering::Release);
        }
        let deadline = Instant::now() + limit;
        let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
        while *workers > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            workers = self
                .done
                .wait_timeout(workers, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// A live drop worker, counted in its [`Life`].
pub(crate) struct WorkerToken(Arc<Life>);

impl Drop for WorkerToken {
    fn drop(&mut self) {
        let mut workers = self
            .0
            .workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *workers -= 1;
        self.0.done.notify_all();
    }
}

/// A surface-local logical position as window pixels at `scale`.
pub(crate) fn window_position(at: (f64, f64), scale: f64) -> Point {
    Point::new(at.0 * scale, at.1 * scale)
}

/// The key of a `wl_surface`: the address of its proxy, the same number a window's raw handle
/// gives (`winit` and the layer thread hand the same pointer to `wgpu`).
pub(crate) fn surface_key(ptr: NonNull<c_void>) -> usize {
    ptr.as_ptr() as usize
}

/// Which of the loop's surfaces `key` names: `candidates` are `(id, surface key if it has one,
/// scale)`; the first with that key wins. A surface of the client that is none of them (a
/// decoration subsurface, say) finds nothing and the drag is simply not answered.
pub(crate) fn find_target<T>(
    key: usize,
    candidates: impl IntoIterator<Item = (T, Option<usize>, f64)>,
) -> Option<(T, f64)> {
    candidates
        .into_iter()
        .find(|(_, k, _)| *k == Some(key))
        .map(|(id, _, scale)| (id, scale))
}

// ---- the Wayland thread --------------------------------------------------------------------

/// The loop's callback for what the thread reports; `false` once the loop has ended.
type Callback = Box<dyn FnMut(DndEvent) -> bool + Send>;

/// Where events go: the loop's callback, shared with the drop workers. `false` once the loop has
/// ended.
#[derive(Clone)]
struct Sink(Arc<Mutex<Callback>>);

impl Sink {
    fn send(&self, event: DndEvent) -> bool {
        let mut callback = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (*callback)(event)
    }
}

/// A drag over one of the client's surfaces, as the thread tracks it.
struct Drag {
    surface: usize,
    offer: Arc<DragOffer>,
    /// The compositor's offer as it was at `enter`.
    wl: WlDragOffer,
    /// `(normalized, as sent)` names.
    pairs: Vec<(String, String)>,
    /// The `enter` serial `accept` must carry.
    serial: u32,
    sent: Reply,
    at: (f64, f64),
    /// A motion not yet reported.
    moved: bool,
}

struct State {
    registry: RegistryState,
    seats: SeatState,
    manager: DataDeviceManagerState,
    conn: Connection,
    /// By seat.
    devices: HashMap<ObjectId, DataDevice>,
    /// By data device.
    drags: HashMap<ObjectId, Drag>,
    sink: Sink,
    life: Arc<Life>,
    /// Bumped by every `enter`; see [`is_stale`].
    generation: Arc<AtomicU64>,
    alive: bool,
}

fn drag_offer_of(device: &WlDataDevice) -> Option<WlDragOffer> {
    device.data::<DataDeviceData>()?.drag_offer()
}

impl State {
    fn send(&mut self, event: DndEvent) {
        if !self.sink.send(event) {
            self.alive = false;
        }
    }

    fn ensure_device(&mut self, qh: &QueueHandle<Self>, seat: &wl_seat::WlSeat) {
        if !self.devices.contains_key(&seat.id()) {
            let device = self.manager.get_data_device(qh, seat);
            self.devices.insert(seat.id(), device);
        }
    }

    /// Reports the motions heard since the last report (one `Over` per drag, the latest
    /// position: a fast mouse sends hundreds a second).
    fn flush_over(&mut self) {
        let mut events = Vec::new();
        for drag in self.drags.values_mut() {
            if drag.moved {
                drag.moved = false;
                events.push(DndEvent {
                    surface: drag.surface,
                    kind: DndKind::Over {
                        offer: drag.offer.clone(),
                        at: drag.at,
                    },
                });
            }
        }
        for event in events {
            self.send(event);
        }
    }

    /// Sends the compositor the app's answers that changed.
    fn answer(&mut self) {
        for drag in self.drags.values_mut() {
            let Some(reply) = next_reply(drag.offer.settled_answer(), &drag.sent) else {
                continue;
            };
            match &reply {
                Reply::Reject => {
                    drag.wl.accept_mime_type(drag.serial, None);
                    drag.wl.set_actions(DndAction::empty(), DndAction::empty());
                }
                Reply::Accept { mime, action } => {
                    let Some(wire) = wire_name(&drag.pairs, mime) else {
                        continue;
                    };
                    let flag = action_flag(*action);
                    drag.wl.set_actions(flag, flag);
                    drag.wl
                        .accept_mime_type(drag.serial, Some(wire.to_string()));
                }
            }
            drag.sent = reply;
        }
    }

    /// Ends the drag of `device` without a drop: the app hears `drag_leave`.
    fn end_drag(&mut self, device: &ObjectId) {
        if let Some(drag) = self.drags.remove(device) {
            self.send(DndEvent {
                surface: drag.surface,
                kind: DndKind::Leave { offer: drag.offer },
            });
        }
    }
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
        surface: &wl_surface::WlSurface,
    ) {
        // Every enter makes the toolkit destroy the previous (dropped) offer: a drop worker
        // still reading it is stale from here on.
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.flush_over();
        let id = device.id();
        self.end_drag(&id);
        // An enter with no offer (a drag with no data) or one this process will not take: never
        // answered, so the compositor shows it as not droppable.
        let Some(wl) = drag_offer_of(device) else {
            return;
        };
        let raw = wl.with_mime_types(|names| {
            names
                .iter()
                .take(MAX_RAW_NAMES + 1)
                .cloned()
                .collect::<Vec<_>>()
        });
        let Some(pairs) = offered_pairs(&raw) else {
            return;
        };
        let names = pairs.iter().map(|(name, _)| name.clone()).collect();
        let Ok(offer) = DragOffer::new(names, actions_of(wl.source_actions), Vec::new()) else {
            return;
        };
        let offer = Arc::new(offer);
        let key = surface.id().as_ptr() as usize;
        self.drags.insert(
            id,
            Drag {
                surface: key,
                offer: offer.clone(),
                serial: wl.serial,
                wl,
                pairs,
                sent: Reply::Reject,
                at: (x, y),
                moved: false,
            },
        );
        self.send(DndEvent {
            surface: key,
            kind: DndKind::Enter { offer, at: (x, y) },
        });
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        self.flush_over();
        self.end_drag(&device.id());
    }

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
    ) {
        if let Some(drag) = self.drags.get_mut(&device.id()) {
            drag.at = (x, y);
            drag.moved = true;
        }
    }

    /// The clipboard's selection offers (any app copying anything) are of no use here: the
    /// offer is destroyed at once. The toolkit has already collected its names (it appends every
    /// `offer` event with no limit), so that much memory is held transiently, once per
    /// selection change.
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        if let Some(offer) = device
            .data::<DataDeviceData>()
            .and_then(DataDeviceData::selection_offer)
        {
            offer.destroy();
        }
    }

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        self.flush_over();
        let Some(drag) = self.drags.remove(&device.id()) else {
            // An offer this module ignored (or never tracked): nothing is taken, nothing is
            // finished; the source is told so by the offer's destruction.
            if let Some(wl) = drag_offer_of(device) {
                wl.destroy();
            }
            return;
        };
        // The offer as it is now: the action the compositor selected last.
        let wl = drag_offer_of(device).unwrap_or_else(|| drag.wl.clone());
        let negotiated = wl.inner().version() < 3 || !wl.selected_action.is_empty();
        let accepted = match &drag.sent {
            Reply::Accept { mime, .. } if negotiated => Some(mime.clone()),
            _ => None,
        };
        let job = accepted.map(|accepted| DropJob {
            wl: wl.clone(),
            conn: self.conn.clone(),
            offer: drag.offer.clone(),
            pairs: drag.pairs.clone(),
            accepted,
            surface: drag.surface,
            at: drag.at,
            sink: self.sink.clone(),
            life: self.life.clone(),
            generation: self.generation.clone(),
            started_at: self.generation.load(Ordering::Acquire),
            _worker: self.life.register_worker(),
        });
        let started = job.and_then(|job| {
            // A failed spawn drops the job (and its worker count): the offer is destroyed below
            // like a refused drop.
            thread::Builder::new()
                .name("tre-dnd-drop".into())
                .spawn(move || job.run())
                .ok()
        });
        if started.is_none() {
            wl.destroy();
            self.send(DndEvent {
                surface: drag.surface,
                kind: DndKind::Leave { offer: drag.offer },
            });
        }
    }
}

impl DataOfferHandler for State {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut WlDragOffer,
        _: DndAction,
    ) {
    }
    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut WlDragOffer,
        _: DndAction,
    ) {
    }
}

/// This module makes no data sources; the toolkit's dispatch wants the handler.
impl DataSourceHandler for State {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: String,
        _: smithay_client_toolkit::data_device_manager::WritePipe,
    ) {
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.ensure_device(qh, &seat);
    }
    fn new_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        _: Capability,
    ) {
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        _: Capability,
    ) {
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if let Some(device) = self.devices.remove(&seat.id()) {
            self.end_drag(&device.inner().id());
        }
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![SeatState];
}

delegate_data_device!(State);
delegate_seat!(State);
delegate_registry!(State);

/// What a worker needs to finish one drop. All its Wayland objects are thread-safe handles.
struct DropJob {
    wl: WlDragOffer,
    conn: Connection,
    offer: Arc<DragOffer>,
    pairs: Vec<(String, String)>,
    /// Normalized.
    accepted: String,
    surface: usize,
    at: (f64, f64),
    sink: Sink,
    life: Arc<Life>,
    generation: Arc<AtomicU64>,
    /// The generation when the drop happened; see [`is_stale`].
    started_at: u64,
    _worker: WorkerToken,
}

impl DropJob {
    fn stale(&self) -> bool {
        is_stale(&self.generation, self.started_at)
    }

    fn run(self) {
        let deadline = Instant::now() + DROP_READ_BUDGET;
        let plan = eager_plan(self.offer.mimes(), &self.accepted);
        let payload = collect_payload(&plan, |mime, cap| self.read_one(mime, deadline, cap));
        let filled = payload
            .and_then(|data| self.offer.fill(data).ok())
            .is_some();
        // Every request below goes out only while the host lives and the offer is still the
        // compositor's (a newer enter destroys it); otherwise the drop is over, the app hears a
        // leave and the source is told nothing.
        let delivered = self
            .life
            .wayland(|| {
                let current = filled && !self.stale() && self.wl.inner().is_alive();
                if current {
                    // The bytes are in hand: the source may now consider the transfer done.
                    self.wl.finish();
                }
                self.wl.destroy();
                let _ = self.conn.flush();
                current
            })
            .unwrap_or(false);
        if self.life.is_stopped() {
            return;
        }
        let offer = self.offer.clone();
        let kind = if delivered {
            DndKind::Drop { offer, at: self.at }
        } else {
            // No `finish`: the source sees the drag cancelled and keeps what it offered.
            DndKind::Leave { offer }
        };
        self.sink.send(DndEvent {
            surface: self.surface,
            kind,
        });
    }

    /// One type, through a pipe the source writes into. Blocks this worker, not the Wayland
    /// thread or the loop; the host stopping ends the wait.
    fn read_one(&self, mime: &str, deadline: Instant, cap: usize) -> Drained {
        if Instant::now() >= deadline {
            return Drained::TimedOut;
        }
        if cap == 0 {
            return Drained::TooBig;
        }
        let Some(wire) = wire_name(&self.pairs, mime) else {
            return Drained::Failed;
        };
        let Ok((read_end, write_end)) = pipe() else {
            return Drained::Failed;
        };
        let sent = self.life.wayland(|| {
            if self.stale() || !self.wl.inner().is_alive() {
                return false;
            }
            self.wl.inner().receive(wire.to_string(), write_end.as_fd());
            self.conn.flush().is_ok()
        });
        // Our copy of the write end must close, or the read never sees the end of the data.
        drop(write_end);
        if sent != Some(true) {
            return Drained::Failed;
        }
        let result = drain_cancel(read_end, deadline, cap, self.life.stopped_flag());
        let alive = self
            .life
            .wayland(|| !self.stale() && self.wl.inner().is_alive())
            .unwrap_or(false);
        settle_read(result, alive)
    }
}

/// Owns the Wayland thread; dropping it stops the thread and the drop workers and waits for them.
pub(crate) struct DndHost {
    stop: Arc<AtomicBool>,
    wake: UnixStream,
    life: Arc<Life>,
    thread: Option<JoinHandle<()>>,
}

/// How long `start` waits for the Wayland thread to answer its first roundtrips.
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How long dropping the host waits for drop workers (they are cancelled at once; this is only
/// the time they have to notice).
const WORKER_WAIT: Duration = Duration::from_secs(2);

impl DndHost {
    /// Starts the thread on `winit`'s `wl_display`. `on_event` runs on that thread (and on drop
    /// workers) and returns `false` once the loop has ended. An error says why there is no drop
    /// target (the compositor has no `wl_data_device_manager`, say).
    pub(crate) fn start(
        display: NonNull<c_void>,
        on_event: impl FnMut(DndEvent) -> bool + Send + 'static,
    ) -> Result<Self, String> {
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|e| format!("no wake pipe: {e}"))?;
        wake_rx.set_nonblocking(true).ok();
        let stop = Arc::new(AtomicBool::new(false));
        let life = Life::new();
        let (ready_tx, ready_rx) = mpsc::channel();
        let display = RawPtr(display);
        let callback: Callback = Box::new(on_event);
        let sink = Sink(Arc::new(Mutex::new(callback)));
        let thread_stop = stop.clone();
        let thread_life = life.clone();
        let thread = thread::Builder::new()
            .name("tre-dnd".into())
            .spawn(move || run(display, sink, thread_life, thread_stop, wake_rx, ready_tx))
            .map_err(|e| format!("no drop-target thread: {e}"))?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                stop,
                wake: wake_tx,
                life,
                thread: Some(thread),
            }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(message)
            }
            Err(_) => {
                // Not answering (a stalled compositor): ask it to end and leave it, as the
                // clipboard host does; the loop must not wait on it.
                use std::io::Write;
                stop.store(true, Ordering::Release);
                let _ = (&wake_tx).write(&[1]);
                Err("the drop-target thread did not start in time".into())
            }
        }
    }
}

impl Drop for DndHost {
    fn drop(&mut self) {
        use std::io::Write;
        // Workers first: blocked reads return and no libwayland call of theirs runs from here on
        // (the gate), then the Wayland thread, all before `winit` closes the display.
        self.stop.store(true, Ordering::Release);
        let _ = (&self.wake).write(&[1]);
        self.life.stop_and_wait(WORKER_WAIT);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    display: RawPtr,
    sink: Sink,
    life: Arc<Life>,
    stop: Arc<AtomicBool>,
    mut wake: UnixStream,
    ready: mpsc::Sender<Result<(), String>>,
) {
    // SAFETY: the pointer is `winit`'s `wl_display`, alive until the loop ends and the host is
    // dropped (the loop drops it in `exiting`); the backend does not own it.
    let backend = unsafe { Backend::from_foreign_display(display.0.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        let _ = ready.send(Err("the Wayland registry is unavailable".into()));
        return;
    };
    let qh = queue.handle();
    let Ok(manager) = DataDeviceManagerState::bind(&globals, &qh) else {
        let _ = ready.send(Err("this compositor has no wl_data_device_manager".into()));
        return;
    };
    let mut state = State {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        manager,
        conn: conn.clone(),
        devices: HashMap::new(),
        drags: HashMap::new(),
        sink,
        life,
        generation: Arc::new(AtomicU64::new(0)),
        alive: true,
    };
    // Learn the seats; one that existed at start never reaches `new_seat`.
    let _ = queue.roundtrip(&mut state);
    let seats: Vec<wl_seat::WlSeat> = state.seats.seats().collect();
    for seat in &seats {
        state.ensure_device(&qh, seat);
    }
    let _ = queue.roundtrip(&mut state);
    let _ = ready.send(Ok(()));

    while state.alive && !stop.load(Ordering::Acquire) {
        let mut buffer = [0u8; 64];
        while matches!(wake.read(&mut buffer), Ok(n) if n > 0) {}
        let _ = queue.flush();
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        state.flush_over();
        state.answer();
        let _ = queue.flush();
        let timeout = if state.drags.is_empty() {
            -1
        } else {
            ANSWER_POLL.as_millis() as i32
        };
        if let Some(guard) = queue.prepare_read() {
            let mut fds = [
                libc::pollfd {
                    fd: guard.connection_fd().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two valid pollfds, live for the call.
            unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if fds[0].revents & libc::POLLIN != 0 {
                match guard.read() {
                    Ok(_) => {}
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
            } else {
                drop(guard);
            }
        }
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        state.flush_over();
        state.answer();
    }
    // Objects go before the thread does; `winit`'s connection stays.
    state.drags.clear();
    state.devices.clear();
    let _ = queue.flush();
}

// ---- the event loop's side ------------------------------------------------------------------

/// The address of `window`'s `wl_surface`, `None` off Wayland.
fn window_surface_key(window: &Window) -> Option<usize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Wayland(handle) => Some(surface_key(handle.surface)),
        _ => None,
    }
}

impl<C, F, A, N, X, L> MultiWindowApp<C, F, A, N, X, L>
where
    C: FnMut(WindowId, u64, Arc<Window>) -> bool,
    F: FnMut(WindowId, u32, bool) -> bool,
    A: FnMut(WindowId) -> accesskit::TreeUpdate,
    N: FnMut(WindowId, InputEvent),
    X: FnMut(WindowId, accesskit::ActionRequest),
    L: FnMut(WindowId, WindowLifecycle) -> bool,
{
    /// Starts the drop target once, on a Wayland session whose compositor has a data device
    /// manager. Anywhere else there is simply no typed drop target (X11's `winit` target stays).
    pub(crate) fn ensure_dnd_host(&mut self, event_loop: &ActiveEventLoop) {
        if self.dnd_tried {
            return;
        }
        self.dnd_tried = true;
        let display = match event_loop.display_handle().map(|h| h.as_raw()) {
            Ok(RawDisplayHandle::Wayland(handle)) => handle.display,
            _ => return,
        };
        let proxy = self.proxy.clone();
        if let Ok(host) = DndHost::start(display, move |event| {
            proxy.send_event(PlatformEvent::Dnd(event)).is_ok()
        }) {
            self.dnd_host = Some(host);
        }
    }

    /// The loop is exiting: the thread goes before `winit`'s connection does.
    pub(crate) fn stop_dnd(&mut self) {
        self.dnd_host = None;
    }

    /// `PlatformEvent::Dnd`: one thing the drop-target thread reports, as the host's input.
    pub(crate) fn dnd_event(&mut self, event: DndEvent) {
        let candidates = self
            .windows
            .iter()
            .map(|(id, win)| {
                (
                    *id,
                    window_surface_key(&win.window),
                    win.window.scale_factor(),
                )
            })
            .chain(
                self.layers
                    .iter()
                    .filter(|(_, layer)| layer.opened)
                    .map(|(id, layer)| (*id, layer.surface.map(|s| surface_key(s.0)), layer.scale)),
            );
        let Some((id, scale)) = find_target(event.surface, candidates) else {
            return;
        };
        let input = match event.kind {
            DndKind::Enter { offer, at } => InputEvent::DragEnter {
                offer: OfferRef(offer),
                position: window_position(at, scale),
            },
            DndKind::Over { offer, at } => InputEvent::DragOver {
                offer: OfferRef(offer),
                position: window_position(at, scale),
            },
            DndKind::Leave { offer } => InputEvent::DragLeave {
                offer: OfferRef(offer),
            },
            DndKind::Drop { offer, at } => InputEvent::DragDrop {
                offer: OfferRef(offer),
                position: window_position(at, scale),
            },
        };
        (self.on_input)(id, input);
        if let Some(win) = self.windows.get_mut(&id) {
            win.request_redraw();
        } else if let Some(layer) = self.layers.get_mut(&id) {
            layer.needs_frame = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn offered_names_keep_the_sources_spelling_for_the_wire() {
        let pairs = offered_pairs(&names(&[
            "text/plain;charset=UTF-8",
            "TEXT/uri-list",
            "bad\nname",
            "text/plain;charset=utf-8",
        ]))
        .unwrap();
        assert_eq!(
            pairs,
            vec![
                (
                    "text/plain;charset=utf-8".to_string(),
                    "text/plain;charset=UTF-8".to_string()
                ),
                ("text/uri-list".to_string(), "TEXT/uri-list".to_string()),
            ],
            "the first spelling of a repeated name is the one used"
        );
        assert_eq!(wire_name(&pairs, "text/uri-list"), Some("TEXT/uri-list"));
        assert_eq!(wire_name(&pairs, "x/y"), None);
    }

    #[test]
    fn an_offer_with_no_usable_name_or_too_many_is_ignored() {
        assert_eq!(offered_pairs(&[]), None);
        assert_eq!(
            offered_pairs(&names(&["", "nonsense", "a/b\u{202e}"])),
            None
        );
        let many: Vec<String> = (0..=MAX_RAW_NAMES).map(|i| format!("a/{i}")).collect();
        assert_eq!(offered_pairs(&many), None, "over the cap: ignored whole");
        let at_cap: Vec<String> = (0..MAX_RAW_NAMES).map(|i| format!("a/{i}")).collect();
        assert_eq!(
            offered_pairs(&at_cap).map(|p| p.len()),
            Some(MAX_MIMES),
            "at the cap: the first {MAX_MIMES} names are kept"
        );
    }

    #[test]
    fn source_actions_become_copy_and_move_with_copy_as_the_floor() {
        assert_eq!(
            actions_of(DndAction::Copy | DndAction::Move),
            vec![DropAction::Copy, DropAction::Move]
        );
        assert_eq!(actions_of(DndAction::Move), vec![DropAction::Move]);
        assert_eq!(actions_of(DndAction::empty()), vec![DropAction::Copy]);
        assert_eq!(actions_of(DndAction::Ask), vec![DropAction::Copy]);
        assert_eq!(action_flag(DropAction::Move), DndAction::Move);
        assert_eq!(action_flag(DropAction::Link), DndAction::empty());
    }

    #[test]
    fn a_reply_is_sent_only_when_settled_and_changed() {
        let accept = |m: &str, a| Some(Some((m.to_string(), a)));
        let copy = Reply::Accept {
            mime: "a/b".into(),
            action: DropAction::Copy,
        };
        assert_eq!(next_reply(None, &Reply::Reject), None, "still answering");
        assert_eq!(next_reply(Some(None), &Reply::Reject), None, "same");
        assert_eq!(
            next_reply(accept("a/b", DropAction::Copy), &Reply::Reject),
            Some(copy.clone())
        );
        assert_eq!(next_reply(accept("a/b", DropAction::Copy), &copy), None);
        assert_eq!(
            next_reply(accept("a/b", DropAction::Move), &copy),
            Some(Reply::Accept {
                mime: "a/b".into(),
                action: DropAction::Move
            })
        );
        assert_eq!(next_reply(Some(None), &copy), Some(Reply::Reject));
        assert_eq!(next_reply(None, &copy), None, "no flicker while handling");
    }

    #[test]
    fn the_app_answer_reaches_the_reply_through_the_offer() {
        let offer = DragOffer::new(
            names(&["a/b"]),
            vec![DropAction::Copy, DropAction::Move],
            vec![],
        )
        .unwrap();
        let mut sent = Reply::Reject;
        assert_eq!(next_reply(offer.settled_answer(), &sent), None);
        let g = offer.begin_over();
        assert_eq!(next_reply(offer.settled_answer(), &sent), None);
        offer.accept(g, "a/b", DropAction::Move).unwrap();
        assert_eq!(
            next_reply(offer.settled_answer(), &sent),
            None,
            "not yet over"
        );
        offer.end_over();
        let reply = next_reply(offer.settled_answer(), &sent).unwrap();
        assert_eq!(
            reply,
            Reply::Accept {
                mime: "a/b".into(),
                action: DropAction::Move
            }
        );
        sent = reply;
        let g = offer.begin_over();
        let _ = g;
        offer.end_over();
        assert_eq!(
            next_reply(offer.settled_answer(), &sent),
            Some(Reply::Reject),
            "an over the app leaves unanswered withdraws the acceptance"
        );
    }

    #[test]
    fn the_plan_reads_the_accepted_type_first_then_uris_then_the_allowlisted() {
        let listed = names(&[
            "application/x-secret",
            "image/png",
            "text/uri-list",
            "text/plain",
            "application/x-mine",
        ]);
        assert_eq!(
            eager_plan(&listed, "application/x-mine"),
            names(&[
                "application/x-mine",
                "text/uri-list",
                "image/png",
                "text/plain"
            ]),
            "x-secret is neither accepted nor allowlisted: never read"
        );
        assert_eq!(
            eager_plan(&listed, "text/plain"),
            names(&["text/plain", "text/uri-list", "image/png"])
        );
    }

    #[test]
    fn the_plan_stays_within_its_item_cap() {
        let listed: Vec<String> = std::iter::once("text/uri-list".to_string())
            .chain((0..20).map(|i| format!("a/{i}")))
            .collect();
        let plan = eager_plan(&listed, "a/3");
        assert_eq!(
            plan,
            names(&["a/3", "text/uri-list"]),
            "a/N are not allowlisted"
        );
        let mut allowed = names(&["text/plain", "text/plain;charset=utf-8", "image/png"]);
        allowed.push("text/uri-list".into());
        assert!(eager_plan(&allowed, "x/y").len() <= MAX_EAGER_ITEMS);
        assert_eq!(eager_plan(&allowed, "x/y")[0], "x/y");
    }

    #[test]
    fn a_failed_accepted_type_fails_the_drop_other_failures_only_skip() {
        let plan = names(&["a/b", "text/uri-list", "image/png"]);
        let ok = |mime: &str, _cap: usize| Drained::Complete(mime.as_bytes().to_vec());
        let got = collect_payload(&plan, ok).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(
            got[1],
            ("text/uri-list".to_string(), b"text/uri-list".to_vec())
        );

        for failure in [Drained::TimedOut, Drained::TooBig, Drained::Failed] {
            let failing_first = |mime: &str, _: usize| {
                if mime == "a/b" {
                    match &failure {
                        Drained::TimedOut => Drained::TimedOut,
                        Drained::TooBig => Drained::TooBig,
                        _ => Drained::Failed,
                    }
                } else {
                    Drained::Complete(vec![1])
                }
            };
            assert_eq!(collect_payload(&plan, failing_first), None);
        }
        let failing_second = |mime: &str, _: usize| {
            if mime == "text/uri-list" {
                Drained::Failed
            } else {
                Drained::Complete(vec![1])
            }
        };
        let got = collect_payload(&plan, failing_second).unwrap();
        assert_eq!(
            got.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>(),
            ["a/b", "image/png"]
        );
    }

    #[test]
    fn reads_share_one_byte_budget() {
        let plan = names(&["a/b", "text/plain", "image/png"]);
        let mut caps = Vec::new();
        let got = collect_payload(&plan, |_, cap| {
            caps.push(cap);
            Drained::Complete(vec![0; 1000])
        })
        .unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(
            caps,
            vec![MAX_BYTES, MAX_BYTES - 1000, MAX_BYTES - 2000],
            "each read may only take what the earlier ones left"
        );
    }

    #[test]
    fn a_payload_that_fits_the_budget_fills_the_offer() {
        let offer = DragOffer::new(
            names(&["text/uri-list", "a/b"]),
            vec![DropAction::Copy],
            vec![],
        )
        .unwrap();
        let plan = eager_plan(offer.mimes(), "a/b");
        let data = collect_payload(&plan, |mime, _| {
            Drained::Complete(if mime == "a/b" {
                b"x".to_vec()
            } else {
                b"file:///tmp/f\r\n".to_vec()
            })
        })
        .unwrap();
        offer.fill(data).unwrap();
        assert_eq!(offer.read("a/b", 0.5).unwrap(), Some(b"x".to_vec()));
        assert_eq!(offer.file_paths(), vec![std::path::PathBuf::from("/tmp/f")]);
    }

    #[test]
    fn positions_scale_from_surface_logical_to_window_pixels() {
        assert_eq!(window_position((10.0, 20.5), 1.0), Point::new(10.0, 20.5));
        assert_eq!(window_position((10.0, 20.5), 2.0), Point::new(20.0, 41.0));
        assert_eq!(window_position((10.0, 4.0), 1.5), Point::new(15.0, 6.0));
    }

    #[test]
    fn a_surface_key_finds_its_window_or_layer_and_nothing_else() {
        let candidates = || {
            vec![
                ("window", Some(0x1000usize), 1.0),
                ("window2", None, 1.0),
                ("layer", Some(0x2000usize), 2.0),
            ]
        };
        assert_eq!(find_target(0x1000, candidates()), Some(("window", 1.0)));
        assert_eq!(find_target(0x2000, candidates()), Some(("layer", 2.0)));
        assert_eq!(find_target(0x3000, candidates()), None, "a decoration, say");
        assert_eq!(find_target(0, candidates()), None);
        let ptr = NonNull::new(0x1000usize as *mut c_void).unwrap();
        assert_eq!(surface_key(ptr), 0x1000);
    }

    #[test]
    fn a_drop_overtaken_by_a_newer_enter_is_stale() {
        let generation = AtomicU64::new(7);
        assert!(!is_stale(&generation, 7));
        generation.fetch_add(1, Ordering::AcqRel);
        assert!(is_stale(&generation, 7), "an enter after the drop");
        assert!(!is_stale(&generation, 8));
    }

    #[test]
    fn an_empty_read_of_a_dead_offer_is_a_failure_not_an_empty_payload() {
        assert_eq!(
            settle_read(Drained::Complete(vec![]), false),
            Drained::Failed
        );
        assert_eq!(
            settle_read(Drained::Complete(vec![]), true),
            Drained::Complete(vec![]),
            "a live source may send nothing"
        );
        assert_eq!(
            settle_read(Drained::Complete(vec![1]), false),
            Drained::Complete(vec![1]),
            "bytes that came are bytes"
        );
        assert_eq!(settle_read(Drained::TimedOut, false), Drained::TimedOut);
    }

    #[test]
    fn collection_stops_after_the_first_timeout_or_overflow() {
        let plan = names(&["a/b", "text/uri-list", "image/png", "text/plain"]);
        for stop in [Drained::TimedOut, Drained::TooBig] {
            let mut asked = Vec::new();
            let got = collect_payload(&plan, |mime, _| {
                asked.push(mime.to_string());
                if mime == "text/uri-list" {
                    match stop {
                        Drained::TimedOut => Drained::TimedOut,
                        _ => Drained::TooBig,
                    }
                } else {
                    Drained::Complete(vec![1])
                }
            })
            .unwrap();
            assert_eq!(
                asked,
                ["a/b", "text/uri-list"],
                "nothing is asked for after it"
            );
            assert_eq!(got.len(), 1);
        }
        // A plain failure of a later type does not end the collection.
        let mut asked = 0;
        collect_payload(&plan, |mime, _| {
            asked += 1;
            if mime == "text/uri-list" {
                Drained::Failed
            } else {
                Drained::Complete(vec![1])
            }
        })
        .unwrap();
        assert_eq!(asked, 4);
    }

    #[test]
    fn a_cancel_ends_a_read_that_waits_on_a_silent_writer() {
        let (read_end, write_end) = pipe().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            flag.store(true, Ordering::Release);
        });
        let started = Instant::now();
        // The write end stays open and silent; the deadline is far away.
        let result = drain_cancel(read_end, started + Duration::from_secs(30), 1024, &cancel);
        assert_eq!(result, Drained::Failed);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the cancel was noticed within a poll interval"
        );
        canceller.join().unwrap();
        drop(write_end);
    }

    #[test]
    fn after_stopping_no_wayland_call_runs_and_workers_are_waited_for() {
        let life = Life::new();
        assert_eq!(life.wayland(|| 5), Some(5));
        let token = life.register_worker();
        let waiter = life.clone();
        // A worker is still counted: the wait runs out and says so (and stops the calls).
        assert!(!waiter.stop_and_wait(Duration::from_millis(100)));
        assert!(life.is_stopped());
        assert_eq!(
            life.wayland(|| 5),
            None,
            "no libwayland call after the stop"
        );
        let ended = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            drop(token);
        });
        assert!(
            life.stop_and_wait(Duration::from_secs(5)),
            "returns once the worker is gone"
        );
        ended.join().unwrap();
        assert!(
            life.stop_and_wait(Duration::from_millis(1)),
            "no workers: at once"
        );
    }
}
