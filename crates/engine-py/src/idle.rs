//! `App.idle_watch` and `IdleWatch`: the app's way to the idle thread of
//! `engine_platform::IdleHost` (Wayland `ext_idle_notifier_v1`: no window and no keyboard focus
//! needed).
//!
//! **Privacy.** Whether the user is idle is an activity signal; the protocol lets any client
//! see it, and the only thing a handler learns is which watch changed. Nothing here logs it.
//!
//! **Threads.** The Python objects only hold an `Arc<IdleShared>`, so they are `Send + Sync`.
//! The idle thread never touches Python: it pushes an [`IdleChange`] onto a bounded queue and
//! wakes the event loop, and the loop thread hands the queue to the watches at the top of its
//! next frame (`deliver_pending`). A change that arrives while no loop runs waits in the queue,
//! bounded: the oldest are dropped (a state, not a count, is what a watch reports, and a repeat
//! of the state a watch already has is ignored).
//!
//! **Lifetime.** The thread starts the first time `idle_watch` is called, never at import; it
//! stops when the last holder of the host (the `App`, and the watches) is gone. The `App` keeps
//! each watch alive until it is closed, so `app.idle_watch(60, on_idle=f)` needs no variable.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use engine_platform::idle::{Coalesced, IdleChange, MAX_WATCHES, TimeoutError, timeout_ms};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::thread_handle::CallQueue;

/// `App`'s live and not yet closed watches.
pub(crate) type IdleWatches = Rc<RefCell<Vec<Py<PyIdleWatch>>>>;

#[cfg(target_os = "linux")]
use engine_platform::IdleHost as Host;

/// Off Linux there is no idle thread: `idle_watch` returns `None`.
#[cfg(not(target_os = "linux"))]
struct Host;

#[cfg(not(target_os = "linux"))]
impl Host {
    fn start(_: impl Fn(IdleChange) + Send + 'static) -> Result<Self, ()> {
        Err(())
    }
    fn alive(&self) -> bool {
        false
    }
    fn input_idle_supported(&self) -> bool {
        false
    }
    fn add(&self, _: u64, _: u32, _: bool) -> Result<(), engine_platform::idle::IdleError> {
        Err(engine_platform::idle::IdleError::Thread)
    }
    fn remove(&self, _: u64) {}
}

enum Slot {
    /// Not started: nothing has asked for a watch yet.
    Idle,
    Running(Arc<Host>),
    /// Starting failed (no Wayland, no idle protocol): remembered, not retried.
    Unavailable,
}

/// What the `App` and its watches share. `Send + Sync`.
pub(crate) struct IdleShared {
    slot: Mutex<Slot>,
    pending: Arc<Mutex<Coalesced>>,
    calls: CallQueue,
    next_id: AtomicU64,
}

impl IdleShared {
    pub(crate) fn new(calls: CallQueue) -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(Slot::Idle),
            pending: Arc::default(),
            calls,
            next_id: AtomicU64::new(1),
        })
    }

    /// The running host, starting it on first use; `None` when there is none (no Wayland, no
    /// `ext_idle_notifier_v1`, not Linux, or the connection is gone). May take a moment the
    /// first time: call it with the GIL released.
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
                queue.push(change);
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

    fn take_pending(&self) -> Vec<IdleChange> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn forget(&self, id: u64) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .forget(id);
    }
}

/// A handler and whether it takes the watch.
type Handler = Option<(Py<PyAny>, bool)>;

#[derive(Default)]
struct Handlers {
    idle: Handler,
    resume: Handler,
}

impl Handlers {
    fn slot(&mut self, event: &str) -> Option<&mut Handler> {
        match event {
            "idle" => Some(&mut self.idle),
            "resume" => Some(&mut self.resume),
            _ => None,
        }
    }
}

/// A watch on the user's activity: it fires `"idle"` once the seat has had no input for the
/// watch's time, and `"resume"` on the next input. Made by `App.idle_watch`.
#[pyclass(name = "IdleWatch", frozen, skip_from_py_object)]
pub struct PyIdleWatch {
    id: u64,
    seconds: f64,
    respect_inhibitors: bool,
    idle: AtomicBool,
    closed: AtomicBool,
    handlers: Mutex<Handlers>,
    shared: Arc<IdleShared>,
    /// `None` for a simulated watch: nothing is asked of any compositor.
    host: Option<Arc<Host>>,
}

impl PyIdleWatch {
    fn lock(&self) -> std::sync::MutexGuard<'_, Handlers> {
        self.handlers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close_now(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.idle.store(false, Ordering::Release);
        *self.lock() = Handlers::default();
        if let Some(host) = &self.host {
            host.remove(self.id);
        }
        self.shared.forget(self.id);
    }
}

#[pymethods]
impl PyIdleWatch {
    /// Whether the seat is idle now, as far as the handlers have been told: `False` after
    /// `close()`.
    #[getter]
    fn idle(&self) -> bool {
        self.idle.load(Ordering::Acquire)
    }

    #[getter]
    fn closed(&self) -> bool {
        self.is_closed()
    }

    /// The idle time this watch was made with, in seconds.
    #[getter]
    fn seconds(&self) -> f64 {
        self.seconds
    }

    /// What the compositor does, which can differ from what was asked: without
    /// `get_input_idle_notification` (protocol version 2) a watch made with
    /// `respect_inhibitors=False` respects inhibitors, and this says `True`.
    #[getter]
    fn respect_inhibitors(&self) -> bool {
        self.respect_inhibitors
    }

    /// Registers `handler` for `"idle"` or `"resume"` (a second replaces the first). It is called
    /// with the watch, or with nothing if it takes no argument. Raises `ValueError` for another
    /// event name and `TypeError` for something that is not callable. A closed watch ignores it.
    fn on(&self, py: Python<'_>, event: &str, handler: Py<PyAny>) -> PyResult<()> {
        let entry = check_handler(py, handler)?;
        let mut handlers = self.lock();
        let slot = handlers.slot(event).ok_or_else(|| unknown_event(event))?;
        if !self.is_closed() {
            *slot = Some(entry);
        }
        Ok(())
    }

    /// Removes the handler for `"idle"` or `"resume"`.
    fn off(&self, event: &str) -> PyResult<()> {
        *self
            .lock()
            .slot(event)
            .ok_or_else(|| unknown_event(event))? = None;
        Ok(())
    }

    /// Stops the watch: no more events, its handlers are dropped and its slot is free for
    /// another. Safe to call again.
    fn close(&self) {
        self.close_now();
    }

    fn __repr__(&self) -> String {
        format!(
            "IdleWatch(seconds={}, respect_inhibitors={}, idle={}, closed={})",
            self.seconds,
            if self.respect_inhibitors {
                "True"
            } else {
                "False"
            },
            if self.idle() { "True" } else { "False" },
            if self.is_closed() { "True" } else { "False" },
        )
    }

    fn __traverse__(&self, visit: pyo3::PyVisit<'_>) -> Result<(), pyo3::PyTraverseError> {
        let handlers = self.lock();
        for (handler, _) in [&handlers.idle, &handlers.resume].into_iter().flatten() {
            visit.call(handler)?;
        }
        Ok(())
    }

    fn __clear__(&self) {
        *self.lock() = Handlers::default();
    }
}

impl Drop for PyIdleWatch {
    fn drop(&mut self) {
        // An unreachable watch is closed (the app holds every open one, so this is app teardown).
        self.close_now();
    }
}

fn unknown_event(event: &str) -> PyErr {
    PyValueError::new_err(format!(
        "IdleWatch: unknown event {event:?} -- valid events: idle, resume"
    ))
}

fn check_handler(py: Python<'_>, handler: Py<PyAny>) -> PyResult<(Py<PyAny>, bool)> {
    if !handler.bind(py).is_callable() {
        return Err(PyTypeError::new_err(
            "IdleWatch: a handler must be callable",
        ));
    }
    let wants = crate::dispatch::wants_event(py, &handler)?;
    Ok((handler, wants))
}

fn timeout_error(error: TimeoutError) -> PyErr {
    PyValueError::new_err(match error {
        TimeoutError::NotPositive => "App.idle_watch: seconds must be a finite number above 0",
        TimeoutError::TooLong => "App.idle_watch: seconds must be at most 24 days (2073600)",
    })
}

/// What `App.idle_watch` and `App.simulate_idle_watch` take, checked.
pub(crate) struct Request {
    ms: u32,
    seconds: f64,
    respect_inhibitors: bool,
    handlers: Handlers,
}

impl Request {
    pub(crate) fn new(
        py: Python<'_>,
        seconds: f64,
        respect_inhibitors: bool,
        on_idle: Option<Py<PyAny>>,
        on_resume: Option<Py<PyAny>>,
    ) -> PyResult<Self> {
        let ms = timeout_ms(seconds).map_err(timeout_error)?;
        let handlers = Handlers {
            idle: on_idle.map(|h| check_handler(py, h)).transpose()?,
            resume: on_resume.map(|h| check_handler(py, h)).transpose()?,
        };
        Ok(Self {
            ms,
            seconds,
            respect_inhibitors,
            handlers,
        })
    }
}

/// Drops the closed watches from the app's list and says whether another may be opened.
fn make_room(watches: &IdleWatches) -> PyResult<()> {
    let mut list = watches.borrow_mut();
    list.retain(|w| !w.get().is_closed());
    if list.len() >= MAX_WATCHES {
        return Err(PyRuntimeError::new_err(format!(
            "App.idle_watch: at most {MAX_WATCHES} watches may be open at once; close one first"
        )));
    }
    Ok(())
}

fn register(
    py: Python<'_>,
    watches: &IdleWatches,
    shared: &Arc<IdleShared>,
    id: u64,
    request: Request,
    host: Option<Arc<Host>>,
) -> PyResult<Py<PyIdleWatch>> {
    let watch = Py::new(
        py,
        PyIdleWatch {
            id,
            seconds: request.seconds,
            respect_inhibitors: request.respect_inhibitors,
            idle: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            handlers: Mutex::new(request.handlers),
            shared: shared.clone(),
            host,
        },
    )?;
    watches.borrow_mut().push(watch.clone_ref(py));
    Ok(watch)
}

/// `App.idle_watch`: `None` when there is no compositor idle protocol to ask.
pub(crate) fn open(
    py: Python<'_>,
    watches: &IdleWatches,
    shared: &Arc<IdleShared>,
    request: Request,
) -> PyResult<Option<Py<PyIdleWatch>>> {
    make_room(watches)?;
    let host = {
        let shared = shared.clone();
        py.detach(move || shared.host())
    };
    let Some(host) = host else {
        return Ok(None);
    };
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    let (ms, respect) = (request.ms, request.respect_inhibitors);
    let added = {
        let host = host.clone();
        py.detach(move || host.add(id, ms, respect))
    };
    match added {
        Ok(()) => {
            // What the compositor actually does: a v1-only notifier has no input-only request,
            // so such a watch respects inhibitors whatever was asked.
            let effective = respect || !host.input_idle_supported();
            let request = Request {
                respect_inhibitors: effective,
                ..request
            };
            register(py, watches, shared, id, request, Some(host)).map(Some)
        }
        Err(engine_platform::idle::IdleError::Refused) => Err(PyRuntimeError::new_err(
            "App.idle_watch: the compositor connection refused another watch",
        )),
        Err(_) => Ok(None),
    }
}

/// `App.simulate_idle_watch`: a watch no compositor is asked about, for tests with no display.
/// It counts against the same limit.
pub(crate) fn open_simulated(
    py: Python<'_>,
    watches: &IdleWatches,
    shared: &Arc<IdleShared>,
    request: Request,
) -> PyResult<Py<PyIdleWatch>> {
    make_room(watches)?;
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    register(py, watches, shared, id, request, None)
}

/// Calls the handlers for each change the idle thread queued. Runs on the loop thread with the
/// GIL held.
pub(crate) fn deliver_pending(shared: &IdleShared, watches: &IdleWatches, py: Python<'_>) {
    for change in shared.take_pending() {
        let watch = watches
            .borrow()
            .iter()
            .find(|w| w.get().id == change.id)
            .map(|w| w.clone_ref(py));
        if let Some(watch) = watch {
            fire(py, &watch, change.idle);
        }
    }
}

/// Moves `watch` to `idle` and calls the handler for that, once: a repeat of the state it has
/// is ignored, and so is a closed watch. Logs what the handler raises.
pub(crate) fn fire(py: Python<'_>, watch: &Py<PyIdleWatch>, idle: bool) {
    let inner = watch.get();
    if inner.is_closed() || inner.idle.swap(idle, Ordering::AcqRel) == idle {
        return;
    }
    // Looked up per change: the handler may `off` or replace itself.
    let handler = {
        let handlers = inner.lock();
        let slot = if idle {
            &handlers.idle
        } else {
            &handlers.resume
        };
        slot.as_ref().map(|(h, wants)| (h.clone_ref(py), *wants))
    };
    let Some((handler, wants)) = handler else {
        return;
    };
    let result = if wants {
        handler.call1(py, (watch.clone_ref(py),))
    } else {
        handler.call0(py)
    };
    if let Err(err) = result {
        crate::dispatch::log_uncaught_exception(&err, py);
    }
}

/// `App.simulate("idle" | "resume", watch=w)`: the watch must belong to this app.
pub(crate) fn simulate(
    py: Python<'_>,
    watches: &IdleWatches,
    idle: bool,
    fields: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let name = if idle { "idle" } else { "resume" };
    let mut watch = None;
    if let Some(fields) = fields {
        for (key, value) in fields.iter() {
            let key: String = key.extract()?;
            if key == "watch" {
                watch = Some(value.cast_into::<PyIdleWatch>().map_err(|_| {
                    PyTypeError::new_err("App.simulate: `watch` must be an IdleWatch")
                })?);
            } else {
                return Err(PyValueError::new_err(format!(
                    "App.simulate: unknown field `{key}`; a {name} event has only `watch`"
                )));
            }
        }
    }
    let Some(watch) = watch else {
        return Err(PyValueError::new_err(format!(
            "App.simulate: a {name} event needs `watch`"
        )));
    };
    let watch = watch.unbind();
    if !watches
        .borrow()
        .iter()
        .any(|w| w.as_ptr() == watch.as_ptr())
    {
        return Err(PyValueError::new_err(
            "App.simulate: `watch` is closed or belongs to another app",
        ));
    }
    fire(py, &watch, idle);
    Ok(())
}
