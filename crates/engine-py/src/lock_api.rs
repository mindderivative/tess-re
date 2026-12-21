//! New: the Python side of the session lock: `LockWindow`, `App.lock_session` and `SessionLock`,
//! the errors, `tess_re.supports("session_lock")` and the locker's exit helpers.
//!
//! The rules are the engine's (`engine-platform`, `docs/design/session-lock.md`); this file only
//! forwards to them and adds Python's face:
//!
//! * **One unlock path.** `SessionLock.unlock` is the only caller of `LockHandle::unlock`
//!   (`tools/check_session_lock_unlock.py` checks it). No `Drop`, `__del__`, finalizer, error
//!   path or `stop()` of this crate sends an unlock: a dropped `SessionLock`, a collected
//!   `App` or a finalized interpreter leaves the session locked.
//! * **A callback never ends the lock.** An exception a callback raises is logged and ignored.
//! * **The loop thread only.** `unlock` from another thread sends nothing (`LockStateError`).
//! * **Nothing typed is logged.** Nothing here formats an input event.

use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::layer_window::LayerState;
use crate::window::PyWindow;

pyo3::create_exception!(
    tess_re,
    LockError,
    PyRuntimeError,
    "The session lock cannot be asked for, or was refused: ordinary windows are open, or the \
     compositor has no `wp_viewporter`. Nothing was sent to the compositor."
);
pyo3::create_exception!(
    tess_re,
    LockStateError,
    LockError,
    "An operation the lock's state does not allow, such as `unlock()` before the compositor said \
     `locked`, or from a thread other than the loop's. Nothing was sent."
);
pyo3::create_exception!(
    tess_re,
    UnlockUnconfirmed,
    LockError,
    "`unlock()` was sent but the compositor did not confirm it: the session may still be \
     locked. The process leaves with status 70 so a supervisor locks again."
);

/// The first wait before a refused lock is asked for again in recovery mode.
const RECOVERY_FIRST: Duration = Duration::from_millis(200);
/// How long recovery mode keeps asking, in all.
const RECOVERY_BUDGET: Duration = Duration::from_secs(5);

/// The waits before each retry in recovery mode: `first`, doubling, until `budget` is spent (the
/// last wait is cut to what is left). A locker restarted after a crash can be refused while the
/// compositor has not cleaned up the dead client's lock.
pub(crate) fn recovery_schedule(first: Duration, budget: Duration) -> Vec<Duration> {
    let mut waits = Vec::new();
    if first.is_zero() {
        return waits;
    }
    let (mut spent, mut next) = (Duration::ZERO, first);
    while spent < budget {
        let wait = next.min(budget - spent);
        waits.push(wait);
        spent += wait;
        next = next.saturating_mul(2);
    }
    waits
}

/// `tess_re.supports(feature)` for the features of the lock; `false` for any other name.
pub(crate) fn supports(feature: &str, refresh: bool) -> bool {
    match feature {
        #[cfg(target_os = "linux")]
        "session_lock" => engine_platform::lock_available(refresh).is_ok(),
        _ => {
            let _ = refresh;
            false
        }
    }
}

/// The status a locker should leave with, per the sysexits table: `0` after a confirmed unlock,
/// `64` a refusal or a failed precondition, `65` the compositor ended the lock, `70` anything
/// that may have left the session locked. `None` while no lock was requested.
#[pyfunction]
pub(crate) fn lock_exit_status() -> Option<i32> {
    #[cfg(target_os = "linux")]
    {
        engine_platform::lock_exit_status()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Flushes `sys.stdout` and `sys.stderr`: `_exit` skips Python's own flush.
#[cfg(target_os = "linux")]
fn flush_streams(py: Python<'_>) {
    if let Ok(sys) = py.import("sys") {
        for name in ["stdout", "stderr"] {
            if let Ok(stream) = sys.getattr(name) {
                let _ = stream.call_method0("flush");
            }
        }
    }
}

/// Ends the process now with `code`, unless the lock decides first: a lock that may be held
/// gives 70 and a confirmed unlock 0, whatever `code` says. `_exit`: no Python finalization, no
/// atexit, no destructor and no request to the compositor (stdout and stderr are flushed
/// first). The way for a locker to leave; `sys.exit` is not.
#[pyfunction]
#[pyo3(signature = (code=70))]
pub(crate) fn lock_exit(py: Python<'_>, code: i32) -> PyResult<()> {
    #[cfg(target_os = "linux")]
    {
        flush_streams(py);
        engine_platform::lock_exit_now(code)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (py, code);
        Err(crate::layer_window::UnsupportedPlatform::new_err(
            "a session lock is Linux (Wayland) only",
        ))
    }
}

/// Run by the interpreter's own finalization (registered by `lock_session`): when Python is shut
/// down (`sys.exit`, `Py_Exit`, the end of the script) while a lock may be held, the process leaves
/// with status 70 through `_exit`, as any other end of a locker does, instead of a normal exit that
/// would read as success. Sends nothing: the session stays locked until a new locker takes over.
/// Does nothing when no lock is held.
#[pyfunction]
fn lock_at_exit(py: Python<'_>) {
    #[cfg(target_os = "linux")]
    if let Some(code @ (0 | 70)) = engine_platform::lock_exit_status() {
        flush_streams(py);
        engine_platform::lock_exit_now(code);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = py;
}

/// Registers [`lock_at_exit`] with `atexit`, once per process.
#[cfg(target_os = "linux")]
pub(crate) fn register_exit_guard(py: Python<'_>) -> PyResult<()> {
    static REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if REGISTERED.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    let guard = pyo3::wrap_pyfunction!(lock_at_exit, py)?;
    py.import("atexit")?.call_method1("register", (guard,))?;
    // Only after the registration worked: a failed one is tried again by the next call.
    REGISTERED.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

// -- LockWindow ----------------------------------------------------------------------------------

/// Window keys a lock window does not take: the ones a compositor-placed surface has no use for,
/// every layer setting, and the two that would make it see-through or click-through.
const REFUSED: &[&str] = &[
    "title",
    "decorations",
    "maximized",
    "minimized",
    "fullscreen",
    "resize_border",
    "system_menu",
    "titlebar_double_click",
    "resize_cursors",
    "undecorated_shadow",
    "min_width",
    "min_height",
    "icon",
    "x",
    "y",
    "always_on_top",
    "resizable",
    "skip_taskbar",
    "blur_behind",
    "layer",
    "anchor",
    "size",
    "min_size",
    "max_size",
    "exclusive_zone",
    "exclusive_edge",
    "margin",
    "keyboard",
    "input_region",
    "click_through",
    "transparent",
    "namespace",
    "output",
];

/// A logical size a lock window has headless, before a compositor sizes it.
const HEADLESS_SIZE: (u32, u32) = (1920, 1080);

/// One output's lock screen: a `Window` whose surface the compositor sizes to the output. Made by
/// the factory `App.lock_session` calls per output; tree, `simulate`, `advance` and `snapshot`
/// work headless as for a `LayerWindow`. It takes no position, anchor or layer, has no popups,
/// and refuses the clipboard, drag-out and file drops.
#[pyclass(name = "LockWindow", extends = PyWindow)]
pub struct PyLockWindow;

#[pymethods]
impl PyLockWindow {
    /// `output` is the `Output` the factory was given (or a connector name, or `None` headless).
    #[new]
    #[pyo3(signature = (output=None, *, scheme=None))]
    fn new(
        output: Option<&Bound<'_, PyAny>>,
        scheme: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<PyClassInitializer<Self>> {
        let mut name = None;
        let mut size = HEADLESS_SIZE;
        if let Some(value) = output.filter(|v| !v.is_none()) {
            if let Ok(found) = value.extract::<PyRef<'_, crate::outputs::PyOutput>>() {
                name = Some(found.info.name.clone());
                size = (found.info.width.max(1), found.info.height.max(1));
            } else if let Ok(text) = value.extract::<String>() {
                name = Some(text);
            } else {
                return Err(PyValueError::new_err(
                    "LockWindow output: must be an Output, a connector name, or None",
                ));
            }
        }
        let mut base = PyWindow::construct(size.0, size.1, "session lock", false, 0.0, 0.0)?;
        base.take_scheme(scheme, "LockWindow")?;
        let handles = &mut base.handles;
        // Layout is in logical pixels, drawn at the surface's scale; opaque: a lock screen shows
        // nothing of what is behind it.
        handles.dpi_scaling.set(true);
        handles.transparent.set(false);
        let state = LayerState::new_lock();
        state.config.borrow_mut().output = name;
        handles.layer = Some(Rc::new(state));
        handles.tree.borrow_mut().set_window_drag_allowed(false);
        Ok(PyClassInitializer::from(base).add_subclass(Self))
    }

    /// Sets properties as `Window.set` does, for the keys that mean something to a lock window;
    /// a placement or layer key raises `ValueError` and changes nothing.
    #[pyo3(signature = (**props))]
    fn set(slf: &Bound<'_, Self>, props: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        if let Some(props) = props {
            for key in props.keys() {
                let name: String = key.extract()?;
                if REFUSED.contains(&name.as_str()) {
                    return Err(PyValueError::new_err(format!(
                        "LockWindow {name}: means nothing to a lock surface, which the \
                         compositor places and sizes (settable: the keys Window shares that a \
                         surface has a use for)"
                    )));
                }
            }
        }
        slf.as_super().borrow().set(props)
    }

    /// Reads a property: `output` (the connector name or `None`), or as `Window.get`.
    fn get(slf: &Bound<'_, Self>, name: &str) -> PyResult<Py<PyAny>> {
        let py = slf.py();
        let base = slf.as_super().borrow();
        if name == "output" {
            let output = base
                .handles
                .layer
                .as_ref()
                .and_then(|layer| layer.config.borrow().output.clone());
            return Ok(output.into_pyobject(py)?.into_any().unbind());
        }
        base.get(name, py)
    }

    /// A lock window is not closed by the app: it ends with the unlock, or with the process.
    fn close(_slf: &Bound<'_, Self>) -> PyResult<()> {
        Err(LockStateError::new_err(
            "a LockWindow cannot be closed: it ends with the unlock, or with the process",
        ))
    }
}

// -- SessionLock ---------------------------------------------------------------------------------

/// What `SessionLock.state` says for the engine's state and whether the app was told it is over.
/// A refusal that recovery mode will retry still reads `"pending"`.
#[cfg(target_os = "linux")]
pub(crate) fn state_view(state: engine_platform::LockState, finished: bool) -> &'static str {
    use engine_platform::LockState;
    match state {
        LockState::Refused if !finished => "pending",
        LockState::NotRequested if finished => "finished",
        LockState::NotRequested | LockState::Pending => "pending",
        LockState::Locked => "locked",
        LockState::UnlockSent => "unlocking",
        LockState::Unlocked => "unlocked",
        LockState::Ended => "ended",
        LockState::Refused => "finished",
        LockState::UnlockUnconfirmed => "unlock_unconfirmed",
    }
}

/// The callbacks and the handle of one lock, shared by the `SessionLock` the app holds and the
/// loop's hooks. Nothing here is ever locked across a call into Python.
#[cfg(target_os = "linux")]
pub(crate) struct LockShared {
    inner: Mutex<Inner>,
}

#[cfg(target_os = "linux")]
struct Inner {
    /// Set once the compositor was asked: what `unlock()` sends through.
    handle: Option<engine_platform::LockHandle>,
    on_locked: Option<Py<PyAny>>,
    /// The handler and whether it takes the reason.
    on_finished: Option<(Py<PyAny>, bool)>,
    waker: Option<engine_platform::EventLoopWaker>,
    /// `"refused"` or `"ended"`, once the app was told.
    finished: Option<&'static str>,
    /// Recovery mode: the waits left before a refusal is reported.
    retries: std::collections::VecDeque<Duration>,
}

#[cfg(target_os = "linux")]
impl LockShared {
    pub(crate) fn new(recover: bool) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                handle: None,
                on_locked: None,
                on_finished: None,
                waker: None,
                finished: None,
                retries: if recover {
                    recovery_schedule(RECOVERY_FIRST, RECOVERY_BUDGET).into()
                } else {
                    Default::default()
                },
            }),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The run's waker: from here the lock can stop the loop (after `finished`, after an unlock).
    pub(crate) fn set_waker(&self, waker: engine_platform::EventLoopWaker) {
        self.inner().waker = Some(waker);
    }

    /// Whether this lock still keeps the app to lock windows: it was not reported over, and the
    /// engine's lock did not end or unlock.
    pub(crate) fn holds_app(&self) -> bool {
        use engine_platform::LockState;
        let state = engine_platform::lock_state();
        // A lock that may be live keeps the app to lock windows whatever the app was told.
        state.may_hold_lock()
            || (self.inner().finished.is_none()
                && !matches!(state, LockState::Unlocked | LockState::Ended))
    }

    pub(crate) fn state_name(&self) -> &'static str {
        let finished = self.inner().finished.is_some();
        state_view(engine_platform::lock_state(), finished)
    }

    /// What the loop tells the host about the lock.
    pub(crate) fn notice(self: &Arc<Self>, py: Python<'_>, notice: engine_platform::LockNotice) {
        use engine_platform::{LockNotice, LockState};
        match notice {
            LockNotice::Requested(handle) => self.inner().handle = Some(handle),
            LockNotice::Refused(refusal) => {
                tracing::error!(%refusal, "the session lock was not requested");
                self.finish(py, "refused");
            }
            LockNotice::State(LockState::Locked) => {
                let handler = self.inner().on_locked.as_ref().map(|h| h.clone_ref(py));
                if let Some(handler) = handler
                    && let Err(err) = handler.call0(py)
                {
                    crate::dispatch::log_uncaught_exception(&err, py);
                }
            }
            LockNotice::State(LockState::Refused) => {
                let (wait, waker) = {
                    let mut inner = self.inner();
                    (inner.retries.pop_front(), inner.waker.clone())
                };
                match (wait, waker) {
                    (Some(wait), Some(waker)) => {
                        tracing::warn!(?wait, "the lock was refused; asking again (recovery)");
                        // The compositor may not have cleaned up a dead locker's lock yet.
                        let spawned = std::thread::Builder::new()
                            .name("tre-lock-retry".into())
                            .spawn(move || {
                                std::thread::sleep(wait);
                                waker.lock_session();
                            });
                        if spawned.is_err() {
                            self.finish(py, "refused");
                        }
                    }
                    _ => self.finish(py, "refused"),
                }
            }
            LockNotice::State(LockState::Ended) => self.finish(py, "ended"),
            LockNotice::State(_) => {}
        }
    }

    /// Tells the app the lock is over without ever being (or no longer) held, once, then ends
    /// the loop: there is nothing left to draw. A lock that may still be held leaves the process
    /// with status 70 when the loop ends (the engine's rule, not this file's).
    fn finish(&self, py: Python<'_>, reason: &'static str) {
        let (handler, waker) = {
            let mut inner = self.inner();
            if inner.finished.is_some() {
                return;
            }
            inner.finished = Some(reason);
            (
                inner
                    .on_finished
                    .as_ref()
                    .map(|(h, wants)| (h.clone_ref(py), *wants)),
                inner.waker.clone(),
            )
        };
        if let Some((handler, wants)) = handler {
            let result = if wants {
                handler.call1(py, (reason,))
            } else {
                handler.call0(py)
            };
            if let Err(err) = result {
                crate::dispatch::log_uncaught_exception(&err, py);
            }
        }
        if let Some(waker) = waker {
            waker.stop();
        }
    }
}

/// The lock an `App` asked for: what `run()` needs to wire it to the loop.
#[cfg(target_os = "linux")]
pub(crate) struct LockRun {
    pub(crate) shared: Arc<LockShared>,
    /// `make_window(output)`: called on the loop thread for every output.
    pub(crate) make_window: Py<PyAny>,
}

/// The lock a locker process holds: its state, its events, and the one way to release it.
#[pyclass(name = "SessionLock")]
pub struct PySessionLock {
    #[cfg(target_os = "linux")]
    pub(crate) shared: Arc<LockShared>,
}

#[cfg(target_os = "linux")]
#[pymethods]
impl PySessionLock {
    /// `"pending"`, `"locked"`, `"unlocked"`, `"finished"` (refused before `locked`), `"ended"`
    /// (the compositor ended a held lock: nobody authenticated), `"unlocking"` (the unlock was sent and is
    /// not confirmed yet) or `"unlock_unconfirmed"`.
    #[getter]
    fn state(&self) -> &'static str {
        self.shared.state_name()
    }

    /// `on("locked", fn)`: `fn()` once the compositor says the session is locked and this
    /// client's frames are on every output (the only safe point to suspend or proceed).
    /// `on("finished", fn)`: `fn(reason)` (or `fn()`) once, when the lock is over without being
    /// held: `"refused"` (before `locked`; also when recovery mode has run out) or `"ended"`
    /// (the compositor ended a held lock). The loop ends right after it. One handler per event;
    /// register before `run()`. An exception a handler raises is logged and changes nothing.
    fn on(&self, py: Python<'_>, event: &str, handler: Py<PyAny>) -> PyResult<()> {
        if !handler.bind(py).is_callable() {
            return Err(PyTypeError::new_err(
                "SessionLock.on: the handler must be callable",
            ));
        }
        match event {
            "locked" => self.shared.inner().on_locked = Some(handler),
            "finished" => {
                let wants = crate::dispatch::wants_event(py, &handler)?;
                self.shared.inner().on_finished = Some((handler, wants));
            }
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unknown lock event {event:?} -- valid events: locked, finished"
                )));
            }
        }
        Ok(())
    }

    /// Unlocks the session. Call it only after authenticating the user, from the loop's thread
    /// (a handler of this app's windows, a timer or `LoopHandle.call_soon`) and while `state` is
    /// `"locked"`; it blocks until the compositor confirmed (up to a few seconds, with the GIL
    /// released). Raises `LockStateError` (nothing was sent) in any other state or thread, and
    /// `UnlockUnconfirmed` when the compositor did not confirm: the session may be locked, and
    /// the process leaves with status 70 so a supervisor locks again.
    ///
    /// After a confirmed unlock the process leaves with status 0 as soon as the loop turns, with
    /// no Python finalization: flush what you must write first. Dropping this object, the app or
    /// the windows never unlocks.
    fn unlock(&self, py: Python<'_>) -> PyResult<()> {
        let (handle, waker) = {
            let inner = self.shared.inner();
            (inner.handle.clone(), inner.waker.clone())
        };
        let Some(handle) = handle else {
            return Err(LockStateError::new_err(format!(
                "unlock() needs a locked session, but the lock is {}",
                self.shared.state_name()
            )));
        };
        let outcome = py.detach(move || handle.unlock());
        let stop = || {
            if let Some(waker) = &waker {
                waker.stop();
            }
        };
        match outcome {
            engine_platform::UnlockOutcome::Confirmed => {
                stop();
                Ok(())
            }
            engine_platform::UnlockOutcome::Unconfirmed => {
                stop();
                Err(UnlockUnconfirmed::new_err(
                    "the compositor did not confirm the unlock: the session may still be locked",
                ))
            }
            engine_platform::UnlockOutcome::NotLocked(state) => {
                Err(LockStateError::new_err(format!(
                    "unlock() needs a locked session, but the lock is {}",
                    state_view(state, self.shared.inner().finished.is_some())
                )))
            }
            engine_platform::UnlockOutcome::WrongThread => Err(LockStateError::new_err(
                "unlock() runs on the thread that runs the app's loop only",
            )),
        }
    }

    fn __repr__(&self) -> String {
        format!("SessionLock(state={:?})", self.shared.state_name())
    }

    fn __traverse__(&self, visit: pyo3::PyVisit<'_>) -> Result<(), pyo3::PyTraverseError> {
        if let Ok(inner) = self.shared.inner.try_lock() {
            if let Some(handler) = &inner.on_locked {
                visit.call(handler)?;
            }
            if let Some((handler, _)) = &inner.on_finished {
                visit.call(handler)?;
            }
        }
        Ok(())
    }

    fn __clear__(&self) {
        if let Ok(mut inner) = self.shared.inner.try_lock() {
            inner.on_locked = None;
            inner.on_finished = None;
        }
    }
}

#[cfg(not(target_os = "linux"))]
#[pymethods]
impl PySessionLock {}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(waits: &[Duration]) -> Vec<f64> {
        waits.iter().map(Duration::as_secs_f64).collect()
    }

    #[test]
    fn recovery_waits_double_from_a_fifth_of_a_second_and_spend_five_seconds() {
        let waits = recovery_schedule(RECOVERY_FIRST, RECOVERY_BUDGET);
        assert_eq!(seconds(&waits), vec![0.2, 0.4, 0.8, 1.6, 2.0]);
        assert_eq!(waits.iter().sum::<Duration>(), RECOVERY_BUDGET);
    }

    #[test]
    fn the_last_recovery_wait_is_cut_to_the_budget_and_a_zero_start_asks_never() {
        let waits = recovery_schedule(Duration::from_secs(2), Duration::from_secs(5));
        assert_eq!(seconds(&waits), vec![2.0, 3.0]);
        assert!(recovery_schedule(Duration::ZERO, RECOVERY_BUDGET).is_empty());
        assert!(recovery_schedule(RECOVERY_FIRST, Duration::ZERO).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_refusal_that_will_be_retried_reads_pending_and_every_end_reads_as_what_it_is() {
        use engine_platform::LockState as S;
        assert_eq!(state_view(S::Refused, false), "pending");
        assert_eq!(state_view(S::Refused, true), "finished");
        assert_eq!(state_view(S::NotRequested, false), "pending");
        assert_eq!(state_view(S::NotRequested, true), "finished");
        assert_eq!(state_view(S::Pending, false), "pending");
        assert_eq!(state_view(S::Locked, false), "locked");
        assert_eq!(state_view(S::UnlockSent, false), "unlocking");
        assert_eq!(state_view(S::Unlocked, true), "unlocked");
        assert_eq!(state_view(S::Ended, true), "ended");
        assert_eq!(
            state_view(S::UnlockUnconfirmed, false),
            "unlock_unconfirmed"
        );
    }
}
