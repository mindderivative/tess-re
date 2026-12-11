//! `App.clipboard` and the `clipboard_changed` event: the app's way to the clipboard thread of
//! `engine_platform::ClipboardHost` (Wayland data-control: any format, the primary selection, no
//! keyboard focus needed). `Window.read_clipboard` / `write_clipboard` and the text inputs' copy, cut
//! and paste use the same host for text (see "The text path" below), falling back to `arboard`.
//!
//! **Privacy.** The event carries the offered MIME types only: the app looks at them
//! (`x-kde-passwordManagerHint`) before it reads anything. Nothing in this file logs or
//! formats clipboard bytes, and no error text contains any. The limits live in
//! `engine_platform::clipboard`: 64 MiB, 0.5 s by default, a write allowlist.
//!
//! **Threads.** The Python objects only ever hold an `Arc<ClipboardShared>`, so they are
//! `Send + Sync` and a blocking call releases the GIL. The clipboard thread never touches
//! Python: it pushes a [`ClipboardChange`] (formats and two flags) onto a bounded queue and
//! wakes the event loop, and the loop thread hands the queue to the app's handler at the top
//! of its next frame (`deliver_pending`). A change that arrives while no loop runs waits in
//! the queue, bounded: the oldest are dropped.
//!
//! **Lifetime.** The thread starts the first time the app uses `app.clipboard` or registers a
//! `clipboard_changed` handler, never at import; it stops when the last holder of the host
//! (the `App` and any `Clipboard` object) is gone. Whatever a write offered is lost then
//! unless a clipboard manager copied it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use engine_platform::clipboard::{
    ClipboardChange, DEFAULT_READ_TIMEOUT, MAX_BYTES, MAX_MIME_LEN, MAX_READ_TIMEOUT,
    MAX_WRITE_ITEMS, WriteRefusal, check_write, hint_value_ok,
};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict};

use crate::thread_handle::CallQueue;

/// The event name for `App.on` / `App.off` / `App.simulate`.
pub(crate) const CLIPBOARD_CHANGED: &str = "clipboard_changed";

/// Changes kept for the loop while it is not draining; the oldest go first.
const MAX_PENDING: usize = 16;

/// `App`'s handler for `clipboard_changed`: the callable and whether it takes the event.
pub(crate) type ClipboardListener = Rc<RefCell<Option<(Py<PyAny>, bool)>>>;

#[cfg(target_os = "linux")]
use engine_platform::ClipboardHost as Host;

/// Off Linux there is no clipboard thread: the clipboard reports itself unsupported.
#[cfg(not(target_os = "linux"))]
struct Host;

#[cfg(not(target_os = "linux"))]
impl Host {
    fn start(_: impl Fn(ClipboardChange) + Send + 'static) -> Result<Self, ()> {
        Err(())
    }
    fn protocol(&self) -> Option<&'static str> {
        None
    }
    fn mimes(&self, _: bool) -> Vec<String> {
        Vec::new()
    }
    fn serial(&self, _: bool) -> u64 {
        0
    }
    fn read(&self, _: &str, _: bool, _: Option<u64>, _: Duration, _: usize) -> Option<Vec<u8>> {
        None
    }
    fn write(
        &self,
        _: Vec<(String, Vec<u8>)>,
        _: bool,
    ) -> Result<bool, engine_platform::clipboard::WriteRefusal> {
        Ok(false)
    }
    fn clear(&self, _: bool) {}
}

/// Where the older text path (`Window.read_clipboard`, copy, cut, paste) finds the host: the
/// clipboard of the newest `App` still alive. A `Window` has no link to its `App`, so this is
/// process-wide; with no live `App` the text path uses `arboard` alone.
static CURRENT: Mutex<Weak<ClipboardShared>> = Mutex::new(Weak::new());

enum Slot {
    /// Not started: nothing has asked for the clipboard yet.
    Idle,
    Running(Arc<Host>),
    /// Starting failed (no Wayland, no data-control): remembered, not retried.
    Unavailable,
}

/// What the `App` and its `Clipboard` objects share. `Send + Sync`.
pub(crate) struct ClipboardShared {
    slot: Mutex<Slot>,
    pending: Arc<Mutex<VecDeque<ClipboardChange>>>,
    calls: CallQueue,
}

impl ClipboardShared {
    pub(crate) fn new(calls: CallQueue) -> Arc<Self> {
        let shared = Arc::new(Self {
            slot: Mutex::new(Slot::Idle),
            pending: Arc::default(),
            calls,
        });
        *CURRENT.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&shared);
        shared
    }

    /// The running host, starting it on first use; `None` when the platform has no clipboard
    /// thread to offer. May take a moment on the first call (the thread connects to the
    /// compositor): call it with the GIL released.
    pub(crate) fn host(&self) -> Option<Arc<Host>> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        match &*slot {
            Slot::Running(host) => return Some(host.clone()),
            Slot::Unavailable => return None,
            Slot::Idle => {}
        }
        let pending = self.pending.clone();
        let calls = self.calls.clone();
        let started = Host::start(move |change| {
            {
                let mut queue = pending.lock().unwrap_or_else(PoisonError::into_inner);
                if queue.len() >= MAX_PENDING {
                    queue.pop_front();
                }
                queue.push_back(change);
            }
            // Wakes the event loop, if one runs; the lock above is already released.
            calls.wake();
        });
        match started {
            Ok(host) => {
                let host = Arc::new(host);
                *slot = Slot::Running(host.clone());
                Some(host)
            }
            Err(_) => {
                *slot = Slot::Unavailable;
                None
            }
        }
    }

    fn take_pending(&self) -> Vec<ClipboardChange> {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect()
    }
}

// The text path.
//
// `Window.read_clipboard` / `write_clipboard` and the text inputs' copy (Ctrl+C), cut (Ctrl+X),
// paste (Ctrl+V) and the terminal's copy all go through `text_read` / `text_write` below: the
// data-control host when the newest `App` has one running (`supported()` is not `None`), else
// `arboard`, as before. The fallback is decided only by the host being unavailable, never by a
// failed read or write: a write is applied once, to one backend. Same security rules as
// `app.clipboard`: the 64 MiB cap, the write allowlist, and no text in any log. A text write
// carries no password hint (a text input that is `obscured` never reaches this path).

/// The text formats a read looks for, in order.
const TEXT_READ: [&str; 3] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];
/// What a text write offers: both spellings, so every paste target finds one.
const TEXT_WRITE: [&str; 2] = ["text/plain;charset=utf-8", "text/plain"];

/// A write's formats: MIME type and its bytes.
type Items = Vec<(String, Vec<u8>)>;

/// The part of the host the text path needs: the real one, or a fake in tests.
pub(crate) trait Selection {
    /// Whether the clipboard connection is still alive.
    fn live(&self) -> bool;
    fn mimes(&self) -> Vec<String>;
    fn serial(&self) -> u64;
    fn read(&self, mime: &str, serial: u64) -> Option<Vec<u8>>;
    fn write(&self, items: Items) -> Result<bool, WriteRefusal>;
}

impl Selection for Host {
    fn live(&self) -> bool {
        self.protocol().is_some()
    }
    fn mimes(&self) -> Vec<String> {
        Host::mimes(self, false)
    }
    fn serial(&self) -> u64 {
        Host::serial(self, false)
    }
    fn read(&self, mime: &str, serial: u64) -> Option<Vec<u8>> {
        Host::read(
            self,
            mime,
            false,
            Some(serial),
            DEFAULT_READ_TIMEOUT,
            MAX_BYTES,
        )
    }
    fn write(&self, items: Items) -> Result<bool, WriteRefusal> {
        Host::write(self, items, false)
    }
}

/// The running host of the newest live `App`, started on first use; `None` where there is none
/// (no `App`, no Wayland display, no data-control protocol, the connection gone). May take a
/// moment the first time.
pub(crate) fn text_host() -> Option<Arc<Host>> {
    let shared = CURRENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade()?;
    shared.host().filter(|host| host.live())
}

/// The clipboard's text through `selection`, or through `fallback` when there is no live host.
/// `None`: no text on offer (or not UTF-8, over the cap, or the owner did not answer in time).
pub(crate) fn text_read(
    selection: Option<&dyn Selection>,
    fallback: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let Some(selection) = selection.filter(|s| s.live()) else {
        return fallback();
    };
    // The serial first: the read is refused if the selection changes after the formats were looked at.
    let serial = selection.serial();
    let mimes = selection.mimes();
    let mime = TEXT_READ
        .iter()
        .find_map(|wanted| mimes.iter().find(|m| m.eq_ignore_ascii_case(wanted)))?;
    String::from_utf8(selection.read(mime, serial)?).ok()
}

/// Puts `text` on the clipboard through `selection` (both text spellings, one selection, one
/// serial bump), or through `fallback` when there is no live host. `false`: refused (over 64 MiB)
/// or not applied; it is then not retried on the other backend.
pub(crate) fn text_write(
    selection: Option<&dyn Selection>,
    text: &str,
    fallback: impl FnOnce(&str) -> bool,
) -> bool {
    let Some(selection) = selection.filter(|s| s.live()) else {
        return fallback(text);
    };
    let items = TEXT_WRITE
        .iter()
        .map(|mime| ((*mime).to_string(), text.as_bytes().to_vec()))
        .collect();
    selection.write(items).unwrap_or(false)
}

/// What a `clipboard_changed` handler receives: the formats now on offer and two flags. There
/// is deliberately no data here (read it with `Clipboard.read` once the formats say it is fine).
#[pyclass(name = "ClipboardEvent", frozen, skip_from_py_object)]
pub struct PyClipboardEvent {
    mimes: Vec<String>,
    primary: bool,
    own: bool,
    serial: u64,
}

impl From<ClipboardChange> for PyClipboardEvent {
    fn from(change: ClipboardChange) -> Self {
        Self {
            mimes: change.mimes,
            primary: change.primary,
            own: change.own,
            serial: change.serial,
        }
    }
}

#[pymethods]
impl PyClipboardEvent {
    /// The MIME types now on offer, in the owner's order; empty when the selection was cleared.
    #[getter]
    fn mimes(&self) -> Vec<String> {
        self.mimes.clone()
    }

    /// Whether it is the primary selection rather than the clipboard.
    #[getter]
    fn primary(&self) -> bool {
        self.primary
    }

    /// Whether this app called `write` or `clear` for it. Not a statement about the content now:
    /// a selection another client makes at the same moment can be reported this way too.
    #[getter]
    fn own(&self) -> bool {
        self.own
    }

    /// Names this selection: pass it to `Clipboard.read(serial=...)` so the read is refused if
    /// the selection has changed since this event.
    #[getter]
    fn serial(&self) -> u64 {
        self.serial
    }

    fn __repr__(&self) -> String {
        format!(
            "ClipboardEvent(mimes={:?}, primary={}, own={}, serial={})",
            self.mimes,
            if self.primary { "True" } else { "False" },
            if self.own { "True" } else { "False" },
            self.serial,
        )
    }
}

/// `app.clipboard`: the compositor's clipboard and primary selection.
#[pyclass(name = "Clipboard", frozen, skip_from_py_object)]
pub struct PyClipboard {
    shared: Arc<ClipboardShared>,
}

impl PyClipboard {
    pub(crate) fn new(shared: Arc<ClipboardShared>) -> Self {
        Self { shared }
    }

    /// The host, started with the GIL released.
    fn host(&self, py: Python<'_>) -> Option<Arc<Host>> {
        py.detach(|| self.shared.host())
    }
}

#[pymethods]
impl PyClipboard {
    /// The protocol in use (`"ext-data-control-v1"` or `"zwlr-data-control-v1"`), or `None`:
    /// no Wayland display, no data-control protocol in the compositor, or the connection is gone.
    fn supported(&self, py: Python<'_>) -> Option<&'static str> {
        self.host(py).and_then(|host| host.protocol())
    }

    /// The MIME types on offer now (`primary`: the primary selection). Empty when nothing is
    /// selected or the clipboard is unsupported. Does not read any data.
    #[pyo3(signature = (primary=false))]
    fn mimes(&self, py: Python<'_>, primary: bool) -> Vec<String> {
        self.host(py)
            .map(|host| host.mimes(primary))
            .unwrap_or_default()
    }

    /// The serial of the selection now (`primary`: the primary selection): it changes whenever
    /// the selection does (another client's copy, this app's `write` or `clear`), so it names
    /// the selection `mimes()` listed when read **before** `mimes()`. `0` before anything has
    /// been seen or where the clipboard is unsupported. Pass it, or an event's `serial`, to
    /// `read`.
    #[pyo3(signature = (primary=false))]
    fn serial(&self, py: Python<'_>, primary: bool) -> u64 {
        self.host(py).map_or(0, |host| host.serial(primary))
    }

    /// The data on offer as `mime`, or `None`: unsupported, nothing selected, `mime` not on offer,
    /// the owner did not finish within `timeout` seconds (at most 30), or more than 64 MiB.
    /// Blocks the calling thread (with the GIL released) for at most `timeout`.
    ///
    /// With `serial` the read happens only if that is still the selection's serial when the
    /// clipboard thread resolves it; if the selection changed since (the event or `serial()` the
    /// number came from), the result is `None`. Use it whenever the decision to read rests on
    /// `mimes` (above all the password hint): without it the read takes whatever is selected
    /// when it runs. `primary` must be the event's `primary`.
    #[pyo3(signature = (mime, primary=false, timeout=0.5, serial=None))]
    fn read<'py>(
        &self,
        py: Python<'py>,
        mime: &str,
        primary: bool,
        timeout: f64,
        serial: Option<u64>,
    ) -> Option<Bound<'py, PyBytes>> {
        if mime.len() > MAX_MIME_LEN {
            return None;
        }
        let host = self.host(py)?;
        let wait = if timeout.is_nan() || timeout <= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(timeout.min(MAX_READ_TIMEOUT.as_secs_f64()))
        };
        let mime = mime.to_string();
        let bytes = py.detach(move || host.read(&mime, primary, serial, wait, MAX_BYTES))?;
        Some(PyBytes::new(py, &bytes))
    }

    /// `read` for a `clipboard_changed` handler: always bound to the event's `serial` and
    /// `primary`, so it returns `None` if the selection has changed since the event (what the
    /// handler checked is what is read). `event` must be the `ClipboardEvent` the handler got.
    #[pyo3(signature = (event, mime, timeout=0.5))]
    fn read_event<'py>(
        &self,
        py: Python<'py>,
        event: &Bound<'py, PyAny>,
        mime: &str,
        timeout: f64,
    ) -> PyResult<Option<Bound<'py, PyBytes>>> {
        let event = event.cast::<PyClipboardEvent>().map_err(|_| {
            pyo3::exceptions::PyTypeError::new_err(
                "Clipboard.read_event: event must be a ClipboardEvent",
            )
        })?;
        let (primary, serial) = {
            let event = event.get();
            (event.primary, event.serial)
        };
        Ok(self.read(py, mime, primary, timeout, Some(serial)))
    }

    /// Offers `items` (MIME type to `bytes`) as the selection, all at once. `False` when the
    /// write is refused (a format outside the allowlist, `x-kde-passwordManagerHint` with any value but `b"secret"`, more than 8 formats, more than 64 MiB
    /// in all, no formats), or the clipboard is unsupported or did not answer. Raises
    /// `ValueError` only for `items` that is not a dict of `str` to `bytes`.
    #[pyo3(signature = (items, primary=false))]
    fn write(&self, py: Python<'_>, items: &Bound<'_, PyAny>, primary: bool) -> PyResult<bool> {
        let wrong = || {
            PyValueError::new_err(
                "Clipboard.write: items must be a dict of MIME type (str) to bytes",
            )
        };
        let dict = items.cast::<PyDict>().map_err(|_| wrong())?;
        if dict.len() > MAX_WRITE_ITEMS {
            return Ok(false);
        }
        let mut given: Vec<(String, Bound<'_, PyBytes>)> = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let mime: String = key.extract().map_err(|_| wrong())?;
            let bytes = value.cast_into::<PyBytes>().map_err(|_| wrong())?;
            given.push((mime, bytes));
        }
        // Refused on the names and sizes alone, before any byte is copied.
        if check_write(
            given
                .iter()
                .map(|(mime, bytes)| (mime.as_str(), bytes.as_bytes().len())),
        )
        .is_err()
        {
            return Ok(false);
        }
        if !given
            .iter()
            .all(|(mime, bytes)| hint_value_ok(mime, bytes.as_bytes()))
        {
            return Ok(false);
        }
        let owned: Vec<(String, Vec<u8>)> = given
            .iter()
            .map(|(mime, bytes)| (mime.clone(), bytes.as_bytes().to_vec()))
            .collect();
        let Some(host) = self.host(py) else {
            return Ok(false);
        };
        Ok(py
            .detach(move || host.write(owned, primary))
            .unwrap_or(false))
    }

    /// Empties the clipboard (`primary`: the primary selection), whoever set it. Does nothing
    /// where the clipboard is unsupported.
    #[pyo3(signature = (primary=false))]
    fn clear(&self, py: Python<'_>, primary: bool) {
        if let Some(host) = self.host(py) {
            py.detach(move || host.clear(primary));
        }
    }
}

/// Calls the app's handler for each change the clipboard thread queued (none: nothing to do).
/// Runs on the loop thread with the GIL held. Changes with no handler registered are dropped.
pub(crate) fn deliver_pending(
    shared: &ClipboardShared,
    listener: &ClipboardListener,
    py: Python<'_>,
) {
    for change in shared.take_pending() {
        deliver(listener, py, change);
    }
}

/// Calls the handler once, logging what it raises. The handler is looked up per change: it may
/// `off` or replace itself.
pub(crate) fn deliver(listener: &ClipboardListener, py: Python<'_>, change: ClipboardChange) {
    let Some((handler, wants)) = listener
        .borrow()
        .as_ref()
        .map(|(handler, wants)| (handler.clone_ref(py), *wants))
    else {
        return;
    };
    let result = Py::new(py, PyClipboardEvent::from(change)).and_then(|event| {
        if wants {
            handler.call1(py, (event,))
        } else {
            handler.call0(py)
        }
    });
    if let Err(err) = result {
        crate::dispatch::log_uncaught_exception(&err, py);
    }
}

/// The checks `App.on("clipboard_changed", handler)` makes.
pub(crate) fn check_handler(py: Python<'_>, handler: &Py<PyAny>) -> PyResult<bool> {
    if !handler.bind(py).is_callable() {
        return Err(PyTypeError::new_err(
            "App.on: the clipboard_changed handler must be callable",
        ));
    }
    crate::dispatch::wants_event(py, handler)
}

/// `App.simulate("clipboard_changed", mimes=[...], primary=False, own=False, serial=0)`, for
/// tests with no display.
pub(crate) fn simulated(fields: Option<&Bound<'_, PyDict>>) -> PyResult<ClipboardChange> {
    let mut change = ClipboardChange {
        mimes: Vec::new(),
        primary: false,
        own: false,
        serial: 0,
    };
    if let Some(fields) = fields {
        for (key, value) in fields.iter() {
            let key: String = key.extract()?;
            let bad = || PyValueError::new_err(format!("App.simulate: `{key}` has the wrong type"));
            match key.as_str() {
                "mimes" => change.mimes = value.extract().map_err(|_| bad())?,
                "primary" => change.primary = value.extract().map_err(|_| bad())?,
                "own" => change.own = value.extract().map_err(|_| bad())?,
                "serial" => change.serial = value.extract().map_err(|_| bad())?,
                other => {
                    return Err(PyValueError::new_err(format!(
                        "App.simulate: unknown field `{other}`; a clipboard_changed event has \
                         mimes, primary, own and serial"
                    )));
                }
            }
        }
    }
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Fake {
        dead: bool,
        mimes: Vec<String>,
        data: Vec<u8>,
        serial: u64,
        /// The serial the selection has by the time the read runs.
        serial_at_read: Cell<Option<u64>>,
        writes: RefCell<Vec<Items>>,
        refuse: bool,
        unanswered: bool,
        reads: RefCell<Vec<String>>,
    }

    impl Selection for Fake {
        fn live(&self) -> bool {
            !self.dead
        }
        fn mimes(&self) -> Vec<String> {
            self.mimes.clone()
        }
        fn serial(&self) -> u64 {
            self.serial
        }
        fn read(&self, mime: &str, serial: u64) -> Option<Vec<u8>> {
            self.reads.borrow_mut().push(mime.to_string());
            let now = self.serial_at_read.get().unwrap_or(self.serial);
            (serial == now).then(|| self.data.clone())
        }
        fn write(&self, items: Items) -> Result<bool, WriteRefusal> {
            if self.refuse {
                return Err(WriteRefusal::TooLarge);
            }
            self.writes.borrow_mut().push(items);
            Ok(!self.unanswered)
        }
    }

    fn fake(mimes: &[&str], data: &str) -> Fake {
        Fake {
            mimes: mimes.iter().map(|m| (*m).to_string()).collect(),
            data: data.as_bytes().to_vec(),
            serial: 7,
            ..Fake::default()
        }
    }

    fn no_fallback_read() -> Option<String> {
        panic!("fallback used");
    }

    fn no_fallback_write(_: &str) -> bool {
        panic!("fallback used");
    }

    #[test]
    fn read_prefers_utf8_text_and_ignores_other_formats() {
        let f = fake(
            &["image/png", "text/plain", "text/plain;charset=UTF-8"],
            "héllo",
        );
        assert_eq!(text_read(Some(&f), no_fallback_read), Some("héllo".into()));
        assert_eq!(*f.reads.borrow(), ["text/plain;charset=UTF-8"]);
    }

    #[test]
    fn read_without_a_text_format_is_none_and_does_not_fall_back() {
        let f = fake(&["image/png"], "x");
        assert_eq!(text_read(Some(&f), no_fallback_read), None);
        assert!(f.reads.borrow().is_empty());
        assert_eq!(text_read(Some(&fake(&[], "")), no_fallback_read), None);
    }

    #[test]
    fn read_of_invalid_utf8_or_a_changed_selection_is_none() {
        let mut f = fake(&["text/plain"], "");
        f.data = vec![0xff, 0xfe];
        assert_eq!(text_read(Some(&f), no_fallback_read), None);
        let f = Fake {
            serial_at_read: Cell::new(Some(8)),
            ..fake(&["text/plain"], "late")
        };
        assert_eq!(text_read(Some(&f), no_fallback_read), None);
    }

    #[test]
    fn empty_text_reads_as_empty_string() {
        let f = fake(&["text/plain"], "");
        assert_eq!(text_read(Some(&f), no_fallback_read), Some(String::new()));
    }

    #[test]
    fn no_host_or_a_dead_one_uses_the_fallback() {
        assert_eq!(text_read(None, || Some("fb".into())), Some("fb".into()));
        let dead = Fake {
            dead: true,
            ..fake(&["text/plain"], "x")
        };
        assert_eq!(
            text_read(Some(&dead), || Some("fb".into())),
            Some("fb".into())
        );
        assert!(text_write(Some(&dead), "t", |t| t == "t"));
        assert!(dead.writes.borrow().is_empty());
        assert!(!text_write(None, "t", |_| false));
    }

    #[test]
    fn write_offers_both_text_spellings_once() {
        let f = fake(&[], "");
        assert!(text_write(Some(&f), "hi", no_fallback_write));
        let writes = f.writes.borrow();
        assert_eq!(writes.len(), 1);
        let names: Vec<&str> = writes[0].iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(names, ["text/plain;charset=utf-8", "text/plain"]);
        assert!(writes[0].iter().all(|(_, d)| d == b"hi"));
        // No password hint: a text write is never a secret write.
        assert!(!names.contains(&engine_platform::clipboard::PASSWORD_HINT_MIME));
    }

    #[test]
    fn a_refused_or_unanswered_write_is_false_and_not_retried_elsewhere() {
        let refused = Fake {
            refuse: true,
            ..fake(&[], "")
        };
        assert!(!text_write(Some(&refused), "t", no_fallback_write));
        let unanswered = Fake {
            unanswered: true,
            ..fake(&[], "")
        };
        assert!(!text_write(Some(&unanswered), "t", no_fallback_write));
    }
}
