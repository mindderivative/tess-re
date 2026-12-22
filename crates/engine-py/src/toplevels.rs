//! `App.toplevels` and `Toplevel`: the window list of the compositor (TRE-4,
//! `docs/design/toplevel-capture.md`), on `engine_platform::ToplevelHost` (Wayland
//! `ext_foreign_toplevel_list_v1`, with `zwlr_foreign_toplevel_manager_v1` for state and control).
//!
//! **Privacy.** The list tells any client every window's title and application. Nothing here
//! logs it, and nothing here parses it: titles and application ids are untrusted text from other
//! programs.
//!
//! **Threads.** The Python objects hold an `Arc<ToplevelShared>`, so they are `Send + Sync`. The
//! host thread never touches Python: it pushes a change onto a bounded queue and wakes the event
//! loop, which hands the queue to the watches at the top of its next frame (`deliver_pending`).
//! When the queue overflows the changes are dropped and every watch is brought up to date from
//! a snapshot instead, so a watch never misses a window for good. Every open watch sees every
//! change (one host serves them all).
//!
//! **Lifetime.** The thread starts the first time a watch is made, never at import, and stops
//! when the last holder of the host (the `App` and the watches) is gone.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use engine_platform::toplevel::{ToplevelChange, Window, WindowState};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyList, PyTuple};

use crate::layer_window::UnsupportedPlatform;
use crate::thread_handle::CallQueue;

/// `App`'s live and not yet closed watches.
pub(crate) type ToplevelWatches = Rc<RefCell<Vec<Py<PyToplevelWatch>>>>;

/// Watches an app may hold at once.
const MAX_WATCHES: usize = 4;
/// Changes the queue holds before it falls back to a snapshot.
const MAX_QUEUED: usize = 2048;

#[cfg(target_os = "linux")]
pub(crate) use engine_platform::ToplevelHost as Host;

/// Off Linux there is no window list: `toplevels` raises `UnsupportedPlatform`.
#[cfg(not(target_os = "linux"))]
pub(crate) struct Host;

#[cfg(not(target_os = "linux"))]
impl Host {
    fn start(_: impl Fn(ToplevelChange) + Send + 'static) -> Result<Self, ()> {
        Err(())
    }
    fn alive(&self) -> bool {
        false
    }
    fn windows(&self) -> Result<Vec<Window>, ()> {
        Err(())
    }
    fn activate(&self, _: &str) -> bool {
        false
    }
    fn close(&self, _: &str) -> bool {
        false
    }
    fn set_minimized(&self, _: &str, _: bool) -> bool {
        false
    }
    fn capture_supported(&self) -> bool {
        false
    }
    fn capture_start(
        &self,
        _: &str,
        _: bool,
        _: impl Fn(engine_platform::capture::CaptureEvent) + Send + 'static,
    ) -> Result<u64, engine_platform::capture::CaptureError> {
        Err(engine_platform::capture::CaptureError::NoProtocol)
    }
    fn capture_frame(&self, _: u64) -> bool {
        false
    }
    fn capture_frame_in(&self, _: u64, _: std::time::Duration) {}
    fn capture_stop(&self, _: u64) {}
}

enum Slot {
    Idle,
    Running(Arc<Host>),
    /// Starting failed (no Wayland, no list protocol): remembered, not retried.
    Unavailable,
}

#[derive(Default)]
struct Queue {
    changes: Vec<ToplevelChange>,
    /// Changes were dropped: bring every watch up to date from a snapshot.
    overflowed: bool,
}

/// What the `App` and its watches share. `Send + Sync`.
pub(crate) struct ToplevelShared {
    slot: Mutex<Slot>,
    pending: Arc<Mutex<Queue>>,
    calls: CallQueue,
    /// `App(allow_window_capture=True)`.
    allow_capture: bool,
    /// The open captures (`window_capture.rs`) and what the host thread queued for them.
    captures: Mutex<Vec<Py<crate::window_capture::PyCapture>>>,
    capture_events: Arc<Mutex<Vec<engine_platform::capture::CaptureEvent>>>,
}

impl ToplevelShared {
    pub(crate) fn new(calls: CallQueue, allow_capture: bool) -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(Slot::Idle),
            pending: Arc::default(),
            calls,
            allow_capture,
            captures: Mutex::default(),
            capture_events: Arc::default(),
        })
    }

    pub(crate) fn allow_capture(&self) -> bool {
        self.allow_capture
    }

    pub(crate) fn captures(&self) -> MutexGuard<'_, Vec<Py<crate::window_capture::PyCapture>>> {
        self.captures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn take_capture_events(&self) -> Vec<engine_platform::capture::CaptureEvent> {
        std::mem::take(
            &mut *self
                .capture_events
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// What the host thread calls for each capture event: queue it (a frame replaces the one
    /// not yet taken, which `dropped` counts) and wake the loop.
    pub(crate) fn capture_sink(
        &self,
        dropped: Arc<std::sync::atomic::AtomicU64>,
    ) -> impl Fn(engine_platform::capture::CaptureEvent) + Send + 'static {
        let queue = self.capture_events.clone();
        let calls = self.calls.clone();
        move |event| {
            crate::window_capture::push_event(&queue, event, &dropped);
            calls.wake();
        }
    }

    /// The running host, starting it on first use; `None` when there is none. May take a moment
    /// the first time: call it with the GIL released.
    fn host(&self) -> Option<Arc<Host>> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        match &*slot {
            Slot::Running(host) if host.alive() => return Some(host.clone()),
            Slot::Running(_) | Slot::Unavailable => return None,
            Slot::Idle => {}
        }
        let pending = self.pending.clone();
        let calls = self.calls.clone();
        let started = Host::start(move |change| {
            {
                let mut queue = pending.lock().unwrap_or_else(PoisonError::into_inner);
                if queue.changes.len() >= MAX_QUEUED {
                    queue.changes.clear();
                    queue.overflowed = true;
                } else if !queue.overflowed {
                    queue.changes.push(change);
                }
            }
            // Wakes the event loop, if one runs; the lock above is already released.
            calls.wake();
        });
        if let Ok(host) = started {
            let host = Arc::new(host);
            *slot = Slot::Running(host.clone());
            Some(host)
        } else {
            *slot = Slot::Unavailable;
            None
        }
    }

    fn take_pending(&self) -> Queue {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What a request asked of a window, for a simulated watch to record.
type Requests = Arc<Mutex<Vec<(String, String)>>>;

/// A window of the compositor, as of the last change delivered. The object stays readable after
/// the window is gone (`alive` is then `False`). Made by `App.toplevels`.
#[pyclass(name = "Toplevel", frozen, skip_from_py_object)]
pub struct PyToplevel {
    data: Mutex<Window>,
    alive: AtomicBool,
    host: Option<Arc<Host>>,
    /// A simulated watch's record of the requests made.
    simulated: Option<Requests>,
    shared: Arc<ToplevelShared>,
}

impl PyToplevel {
    pub(crate) fn host(&self) -> Option<Arc<Host>> {
        self.host.clone()
    }

    pub(crate) fn shared(&self) -> &Arc<ToplevelShared> {
        &self.shared
    }

    pub(crate) fn id_string(&self) -> String {
        self.data().id.clone()
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn data(&self) -> MutexGuard<'_, Window> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn request(&self, what: &str, send: impl FnOnce(&Host, &str) -> bool) -> PyResult<()> {
        let (id, control) = {
            let data = self.data();
            (data.id.clone(), data.control)
        };
        if !control {
            return Err(UnsupportedPlatform::new_err(format!(
                "Toplevel.{what}: this window cannot be controlled: the compositor has no \
                 zwlr_foreign_toplevel_manager_v1, or another window has the same title and \
                 application id, so the two cannot be told apart"
            )));
        }
        if !self.alive.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(record) = &self.simulated {
            record
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((id, what.to_string()));
        } else if let Some(host) = &self.host {
            // The compositor may still decide otherwise, and a window that just went is not an
            // error: the next change says what happened.
            let _ = send(host, &id);
        }
        Ok(())
    }
}

#[pymethods]
impl PyToplevel {
    /// The compositor's identifier for the window (up to 32 printable ASCII bytes), stable for
    /// its life and never reused.
    #[getter]
    fn id(&self) -> String {
        self.data().id.clone()
    }

    /// The window's title; `""` when unset. Untrusted text from another program.
    #[getter]
    fn title(&self) -> String {
        self.data().title.clone()
    }

    /// The window's application id; `""` when unset. Untrusted text from another program.
    #[getter]
    fn app_id(&self) -> String {
        self.data().app_id.clone()
    }

    /// A frozenset of `"maximized"`, `"minimized"`, `"activated"`, `"fullscreen"`, or `None` when
    /// the compositor does not say (see `control`).
    #[getter]
    fn state<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyFrozenSet>>> {
        let state = self.data().state;
        state
            .map(|state| PyFrozenSet::new(py, state.names()))
            .transpose()
    }

    /// Whether `activate`, `close` and `set_minimized` can be used on it.
    #[getter]
    fn control(&self) -> bool {
        self.data().control
    }

    /// The names of the outputs the window is on. Always empty in this version.
    #[getter]
    fn outputs<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::empty(py).cast_into().map_err(Into::into)
    }

    /// `False` once the compositor said the window is closed.
    #[getter]
    fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Asks the compositor to activate the window (give it the focus). Raises
    /// `UnsupportedPlatform` without `control`. The compositor may decline.
    fn activate(&self) -> PyResult<()> {
        self.request("activate", |host, id| host.activate(id))
    }

    /// Asks the window to close itself. It may refuse: `on_close` says it did. Raises
    /// `UnsupportedPlatform` without `control`.
    fn close(&self) -> PyResult<()> {
        self.request("close", |host, id| host.close(id))
    }

    /// Asks to minimize (`True`) or restore (`False`) the window. Raises `UnsupportedPlatform`
    /// without `control`.
    fn set_minimized(&self, on: bool) -> PyResult<()> {
        self.request(if on { "minimize" } else { "restore" }, |host, id| {
            host.set_minimized(id, on)
        })
    }

    /// (New) Opens a capture of the window: `on_frame(frame)` gets a `CaptureFrame` (upright RGBA
    /// pixels) at most `max_fps` times a second, scaled down to fit `max_size` if given;
    /// `on_error(reason)` gets `"unsupported"` (the compositor offers no shared-memory picture),
    /// `"stopped"` (the window closed or the compositor ended it) or `"failed"` (one frame
    /// failed; the capture goes on). Handlers run on the loop's thread. Needs
    /// `App(allow_window_capture=True)` (else `PermissionError`) and
    /// `tess_re.supports("window_capture")` (else `UnsupportedPlatform`).
    #[pyo3(signature = (*, on_frame, on_error=None, max_fps=5.0, max_size=None, cursor=false))]
    fn capture(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        on_frame: Py<PyAny>,
        on_error: Option<Py<PyAny>>,
        max_fps: f64,
        max_size: Option<&Bound<'_, PyAny>>,
        cursor: bool,
    ) -> PyResult<Py<crate::window_capture::PyCapture>> {
        let options = crate::window_capture::Options {
            on_frame,
            on_error,
            max_fps,
            max_size: crate::window_capture::parse_max_size(max_size)?,
            cursor,
        };
        crate::window_capture::start(py, slf, options)
    }

    fn __repr__(&self) -> String {
        let data = self.data();
        format!(
            "Toplevel(id={:?}, title={:?}, app_id={:?}, alive={})",
            data.id,
            data.title,
            data.app_id,
            if self.alive() { "True" } else { "False" }
        )
    }
}

type Handler = Option<(Py<PyAny>, bool)>;

#[derive(Default)]
struct Handlers {
    open: Handler,
    change: Handler,
    close: Handler,
}

impl Handlers {
    fn slot(&mut self, event: &str) -> Option<&mut Handler> {
        match event {
            "open" => Some(&mut self.open),
            "change" => Some(&mut self.change),
            "close" => Some(&mut self.close),
            _ => None,
        }
    }
}

/// A live view of the compositor's windows, with handlers for `"open"`, `"change"` and
/// `"close"`. Made by `App.toplevels`.
#[pyclass(name = "ToplevelWatch", frozen, skip_from_py_object)]
pub struct PyToplevelWatch {
    closed: AtomicBool,
    handlers: Mutex<Handlers>,
    windows: Mutex<Vec<Py<PyToplevel>>>,
    host: Option<Arc<Host>>,
    simulated: Option<Requests>,
    shared: Arc<ToplevelShared>,
}

impl PyToplevelWatch {
    fn lock(&self) -> MutexGuard<'_, Handlers> {
        self.handlers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn windows(&self) -> MutexGuard<'_, Vec<Py<PyToplevel>>> {
        self.windows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close_now(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        *self.lock() = Handlers::default();
        self.windows().clear();
    }
}

#[pymethods]
impl PyToplevelWatch {
    /// The windows now, as of the last change delivered, in the order the compositor sent them.
    /// Empty after `close()`.
    #[getter(windows)]
    fn windows_list<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        PyList::new(py, self.windows().iter().map(|w| w.clone_ref(py)))
    }

    #[getter]
    fn closed(&self) -> bool {
        self.is_closed()
    }

    /// For a watch made by `simulate_toplevels`: the `(id, request)` pairs asked of its windows,
    /// `request` being `"activate"`, `"close"`, `"minimize"` or `"restore"`. Empty for a real one.
    #[getter]
    fn simulated_requests(&self) -> Vec<(String, String)> {
        self.simulated.as_ref().map_or_else(Vec::new, |record| {
            record
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        })
    }

    /// Registers `handler` for `"open"`, `"close"` or `"change"` (a second replaces the first). It
    /// is called with the `Toplevel`, or with nothing if it takes no argument. `ValueError` for
    /// another event name, `TypeError` for something that is not callable.
    fn on(&self, py: Python<'_>, event: &str, handler: Py<PyAny>) -> PyResult<()> {
        let entry = check_handler(py, handler)?;
        let mut handlers = self.lock();
        let slot = handlers.slot(event).ok_or_else(|| unknown_event(event))?;
        if !self.is_closed() {
            *slot = Some(entry);
        }
        Ok(())
    }

    /// Removes the handler for `"open"`, `"change"` or `"close"`.
    fn off(&self, event: &str) -> PyResult<()> {
        *self
            .lock()
            .slot(event)
            .ok_or_else(|| unknown_event(event))? = None;
        Ok(())
    }

    /// Stops the watch: no more events, its handlers are dropped and its slot (4 per app) is
    /// free. Safe to call again.
    fn close(&self) {
        self.close_now();
    }

    fn __repr__(&self) -> String {
        format!(
            "ToplevelWatch(windows={}, closed={})",
            self.windows().len(),
            if self.is_closed() { "True" } else { "False" }
        )
    }

    fn __traverse__(&self, visit: pyo3::PyVisit<'_>) -> Result<(), pyo3::PyTraverseError> {
        let handlers = self.lock();
        for (handler, _) in [&handlers.open, &handlers.change, &handlers.close]
            .into_iter()
            .flatten()
        {
            visit.call(handler)?;
        }
        Ok(())
    }

    fn __clear__(&self) {
        *self.lock() = Handlers::default();
    }
}

impl Drop for PyToplevelWatch {
    fn drop(&mut self) {
        self.close_now();
    }
}

fn unknown_event(event: &str) -> PyErr {
    PyValueError::new_err(format!(
        "ToplevelWatch: unknown event {event:?} -- valid events: open, change, close"
    ))
}

fn check_handler(py: Python<'_>, handler: Py<PyAny>) -> PyResult<(Py<PyAny>, bool)> {
    if !handler.bind(py).is_callable() {
        return Err(PyTypeError::new_err(
            "ToplevelWatch: a handler must be callable",
        ));
    }
    let wants = crate::dispatch::wants_event(py, &handler)?;
    Ok((handler, wants))
}

/// What `App.toplevels` and `App.simulate_toplevels` take, checked.
pub(crate) struct Request {
    handlers: Handlers,
}

impl Request {
    pub(crate) fn new(
        py: Python<'_>,
        on_open: Option<Py<PyAny>>,
        on_change: Option<Py<PyAny>>,
        on_close: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        Ok(Self {
            handlers: Handlers {
                open: on_open.map(|h| check_handler(py, h)).transpose()?,
                change: on_change.map(|h| check_handler(py, h)).transpose()?,
                close: on_close.map(|h| check_handler(py, h)).transpose()?,
            },
        })
    }
}

fn make_room(watches: &ToplevelWatches) -> PyResult<()> {
    let mut list = watches.borrow_mut();
    list.retain(|w| !w.get().is_closed());
    if list.len() >= MAX_WATCHES {
        return Err(PyRuntimeError::new_err(format!(
            "App.toplevels: at most {MAX_WATCHES} watches may be open at once; close one first"
        )));
    }
    Ok(())
}

fn new_toplevel(
    py: Python<'_>,
    window: Window,
    host: &Option<Arc<Host>>,
    simulated: &Option<Requests>,
    shared: &Arc<ToplevelShared>,
) -> PyResult<Py<PyToplevel>> {
    Py::new(
        py,
        PyToplevel {
            data: Mutex::new(window),
            alive: AtomicBool::new(true),
            host: host.clone(),
            simulated: simulated.clone(),
            shared: shared.clone(),
        },
    )
}

fn register(
    py: Python<'_>,
    watches: &ToplevelWatches,
    request: Request,
    initial: Vec<Window>,
    host: Option<Arc<Host>>,
    simulated: Option<Requests>,
    shared: &Arc<ToplevelShared>,
) -> PyResult<Py<PyToplevelWatch>> {
    let windows = initial
        .into_iter()
        .map(|w| new_toplevel(py, w, &host, &simulated, shared))
        .collect::<PyResult<Vec<_>>>()?;
    let watch = Py::new(
        py,
        PyToplevelWatch {
            closed: AtomicBool::new(false),
            handlers: Mutex::new(request.handlers),
            windows: Mutex::new(windows),
            host,
            simulated,
            shared: shared.clone(),
        },
    )?;
    watches.borrow_mut().push(watch.clone_ref(py));
    Ok(watch)
}

/// `App.toplevels`: raises `UnsupportedPlatform` when there is no window list to ask.
pub(crate) fn open(
    py: Python<'_>,
    watches: &ToplevelWatches,
    shared: &Arc<ToplevelShared>,
    request: Request,
) -> PyResult<Py<PyToplevelWatch>> {
    make_room(watches)?;
    let unsupported = || {
        UnsupportedPlatform::new_err(
            "App.toplevels: this compositor has no ext_foreign_toplevel_list_v1 (sway, \
             Hyprland, river, labwc and COSMIC have it; KWin and GNOME do not)",
        )
    };
    let host = {
        let shared = shared.clone();
        py.detach(move || shared.host())
    };
    let Some(host) = host else {
        return Err(unsupported());
    };
    let windows = {
        let host = host.clone();
        py.detach(move || host.windows())
    };
    let windows = windows.map_err(|_| unsupported())?;
    register(py, watches, request, windows, Some(host), None, shared)
}

/// `App.simulate_toplevels`: a watch no compositor is asked about, for tests with no display.
pub(crate) fn open_simulated(
    py: Python<'_>,
    watches: &ToplevelWatches,
    shared: &Arc<ToplevelShared>,
    request: Request,
) -> PyResult<Py<PyToplevelWatch>> {
    make_room(watches)?;
    register(
        py,
        watches,
        request,
        Vec::new(),
        None,
        Some(Arc::new(Mutex::new(Vec::new()))),
        shared,
    )
}

/// Calls the handlers for each change the host thread queued. Runs on the loop thread with the
/// GIL held.
pub(crate) fn deliver_pending(shared: &ToplevelShared, watches: &ToplevelWatches, py: Python<'_>) {
    crate::window_capture::deliver_pending(shared, py);
    let queue = shared.take_pending();
    if queue.changes.is_empty() && !queue.overflowed {
        return;
    }
    let open: Vec<Py<PyToplevelWatch>> = watches
        .borrow()
        .iter()
        .filter(|w| !w.get().is_closed() && w.get().host.is_some())
        .map(|w| w.clone_ref(py))
        .collect();
    if queue.overflowed {
        for watch in &open {
            resync(py, watch);
        }
        return;
    }
    for change in queue.changes {
        for watch in &open {
            apply(py, watch, change.clone());
        }
    }
}

/// Brings `watch` up to date from the host's own list: what the watch lacks is opened, what
/// differs is changed, what is gone is closed.
fn resync(py: Python<'_>, watch: &Py<PyToplevelWatch>) {
    let Some(host) = watch.get().host.clone() else {
        return;
    };
    let Ok(now) = py.detach(move || host.windows()) else {
        return;
    };
    let known: Vec<String> = watch
        .get()
        .windows()
        .iter()
        .map(|w| w.get().data().id.clone())
        .collect();
    for id in known {
        if !now.iter().any(|w| w.id == id) {
            apply(py, watch, ToplevelChange::Closed(id));
        }
    }
    for window in now {
        apply(py, watch, ToplevelChange::Changed(window));
    }
}

fn find(py: Python<'_>, watch: &PyToplevelWatch, id: &str) -> Option<Py<PyToplevel>> {
    watch
        .windows()
        .iter()
        .find(|w| w.get().data().id == id)
        .map(|w| w.clone_ref(py))
}

fn call(py: Python<'_>, watch: &PyToplevelWatch, which: &str, toplevel: &Py<PyToplevel>) {
    // Looked up per call: the handler may `off` or replace itself.
    let handler = {
        let mut handlers = watch.lock();
        handlers
            .slot(which)
            .and_then(|slot| slot.as_ref())
            .map(|(h, wants)| (h.clone_ref(py), *wants))
    };
    let Some((handler, wants)) = handler else {
        return;
    };
    let result = if wants {
        handler.call1(py, (toplevel.clone_ref(py),))
    } else {
        handler.call0(py)
    };
    if let Err(err) = result {
        crate::dispatch::log_uncaught_exception(&err, py);
    }
}

/// Applies one change to `watch` and calls its handler. Idempotent: an `Opened` for a window it
/// has is a `Changed`, a `Changed` that changes nothing and a `Closed` for an unknown window do
/// nothing, so a change a snapshot already included is harmless.
pub(crate) fn apply(py: Python<'_>, watch: &Py<PyToplevelWatch>, change: ToplevelChange) {
    let inner = watch.get();
    if inner.is_closed() {
        return;
    }
    match change {
        ToplevelChange::Opened(window) | ToplevelChange::Changed(window) => {
            if let Some(existing) = find(py, inner, &window.id) {
                {
                    let mut data = existing.get().data();
                    if *data == window {
                        return;
                    }
                    *data = window;
                }
                call(py, inner, "change", &existing);
            } else if let Ok(created) =
                new_toplevel(py, window, &inner.host, &inner.simulated, &inner.shared)
            {
                inner.windows().push(created.clone_ref(py));
                call(py, inner, "open", &created);
            }
        }
        ToplevelChange::Closed(id) => {
            let Some(existing) = find(py, inner, &id) else {
                return;
            };
            existing.get().alive.store(false, Ordering::Release);
            inner.windows().retain(|w| w.as_ptr() != existing.as_ptr());
            call(py, inner, "close", &existing);
        }
    }
}

/// `tess_re.supports(feature)` for the window list; the other names go on to the lock's.
pub(crate) fn supports(feature: &str, refresh: bool) -> bool {
    match feature {
        #[cfg(target_os = "linux")]
        "toplevel_list" => engine_platform::toplevel_available(refresh).list,
        #[cfg(target_os = "linux")]
        "toplevel_control" => engine_platform::toplevel_available(refresh).control,
        #[cfg(target_os = "linux")]
        "window_capture" => engine_platform::toplevel_available(refresh).capture,
        other => crate::lock_api::supports(other, refresh),
    }
}

/// `App.simulate("toplevel_open" | "toplevel_change" | "toplevel_close", watch=w, id=..., ...)`.
/// `toplevel_open` and `toplevel_change` take `title`, `app_id`, `state` (a list of state names,
/// or `None`) and `control` (default `False`; a simulated window with no control refuses
/// requests like a real one).
pub(crate) fn simulate(
    py: Python<'_>,
    watches: &ToplevelWatches,
    event: &str,
    fields: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let mut watch = None;
    let mut window = Window {
        id: String::new(),
        title: String::new(),
        app_id: String::new(),
        state: None,
        control: false,
    };
    let closing = event == "toplevel_close";
    if let Some(fields) = fields {
        for (key, value) in fields.iter() {
            let key: String = key.extract()?;
            match key.as_str() {
                "watch" => {
                    watch = Some(value.cast_into::<PyToplevelWatch>().map_err(|_| {
                        PyTypeError::new_err("App.simulate: `watch` must be a ToplevelWatch")
                    })?);
                }
                "id" => window.id = value.extract()?,
                "title" if !closing => window.title = value.extract()?,
                "app_id" if !closing => window.app_id = value.extract()?,
                "control" if !closing => window.control = value.extract()?,
                "state" if !closing => {
                    window.state = if value.is_none() {
                        None
                    } else {
                        let names: Vec<String> = value.extract()?;
                        let mut ids = Vec::new();
                        for name in &names {
                            ids.push(match name.as_str() {
                                "maximized" => 0,
                                "minimized" => 1,
                                "activated" => 2,
                                "fullscreen" => 3,
                                other => {
                                    return Err(PyValueError::new_err(format!(
                                        "App.simulate: unknown window state {other:?} -- valid: \
                                         maximized, minimized, activated, fullscreen"
                                    )));
                                }
                            });
                        }
                        Some(WindowState::from_wire(ids))
                    };
                }
                _ => {
                    return Err(PyValueError::new_err(format!(
                        "App.simulate: unknown field `{key}` for a {event} event"
                    )));
                }
            }
        }
    }
    let Some(watch) = watch else {
        return Err(PyValueError::new_err(format!(
            "App.simulate: a {event} event needs `watch`"
        )));
    };
    if window.id.is_empty() {
        return Err(PyValueError::new_err(format!(
            "App.simulate: a {event} event needs `id`"
        )));
    }
    if window.state.is_some() {
        // A window with state has a wlr handle joined, as in the compositor.
        window.control = true;
    }
    let watch = watch.unbind();
    if !watches
        .borrow()
        .iter()
        .any(|w| w.as_ptr() == watch.as_ptr() && !w.get().is_closed())
    {
        return Err(PyValueError::new_err(
            "App.simulate: `watch` is closed or belongs to another app",
        ));
    }
    let change = match event {
        "toplevel_open" => ToplevelChange::Opened(window),
        "toplevel_change" => ToplevelChange::Changed(window),
        _ => ToplevelChange::Closed(window.id),
    };
    apply(py, &watch, change);
    Ok(())
}
