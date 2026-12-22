//! `Toplevel.capture`, `Capture`, `CaptureFrame` and `App.captures`: pictures of other programs'
//! windows (TRE-4, `docs/design/toplevel-capture.md`), on the capture sessions of
//! `engine_platform::ToplevelHost` (Wayland `ext_image_copy_capture_v1`, shared memory only).
//!
//! **Off by default.** A window's contents can be anything: a password manager, a private
//! browsing window. `Toplevel.capture` raises `PermissionError` unless the app was made with
//! `App(allow_window_capture=True)`, so a library cannot capture windows by surprise. Every live
//! capture is in `App.captures`, so a shell can show an indicator. Nothing is captured until
//! `capture()` is called, nothing is cached on disk, nothing captured is logged.
//!
//! **Flow.** The host thread converts a frame to RGBA and queues it (newest wins: a frame the
//! app has not taken yet is replaced, and counted in `Capture.dropped`); the event loop hands it
//! to the handler at the top of its next frame, then asks the host for the next one after the
//! rest of `1 / max_fps`. At most one frame is ever in flight per capture, so a slow handler
//! makes frames drop, never pile up.
//!
//! **Untrusted pixels.** A frame is what another program drew. The engine only copies and scales
//! it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use engine_platform::capture::{CaptureError, CaptureEvent, MAX_CAPTURES, fit};
use pyo3::exceptions::{PyPermissionError, PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PyTuple};

use crate::layer_window::UnsupportedPlatform;
use crate::toplevels::{PyToplevel, ToplevelShared};

/// The longest frame side `max_size` may ask for.
const MAX_SIDE: u32 = 16384;
/// Events the host may have queued for the loop before the oldest failure is dropped.
const MAX_PENDING: usize = 64;
/// The shortest wait after a failed frame, so a window that keeps failing is not asked in a spin.
const RETRY_AFTER: Duration = Duration::from_millis(500);

/// One picture of a window: `width`, `height` and `rgba`, upright, `width * height * 4` bytes, top
/// row first.
#[pyclass(name = "CaptureFrame", frozen, skip_from_py_object)]
pub struct PyCaptureFrame {
    width: u32,
    height: u32,
    rgba: Py<PyBytes>,
}

#[pymethods]
impl PyCaptureFrame {
    #[getter]
    fn width(&self) -> u32 {
        self.width
    }

    #[getter]
    fn height(&self) -> u32 {
        self.height
    }

    /// `(width, height)`.
    #[getter]
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The pixels as `bytes`: R, G, B, A for each pixel, row by row, top row first. A copy the
    /// program owns. Untrusted: another program drew it.
    #[getter]
    fn rgba<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        self.rgba.bind(py).clone()
    }

    fn __repr__(&self) -> String {
        format!("CaptureFrame({}x{})", self.width, self.height)
    }
}

type Handler = Option<(Py<PyAny>, bool)>;

/// A live capture of one window, made by `Toplevel.capture`; `close()` ends it.
#[pyclass(name = "Capture", frozen, skip_from_py_object)]
pub struct PyCapture {
    window: Py<PyToplevel>,
    shared: Arc<ToplevelShared>,
    /// `None` for a simulated capture.
    host_id: Option<u64>,
    closed: AtomicBool,
    on_frame: Mutex<Handler>,
    on_error: Mutex<Handler>,
    max_fps: f64,
    max_size: Option<(u32, u32)>,
    cursor: bool,
    /// When the last frame was asked for (or is due to be).
    last_request: Mutex<Option<Instant>>,
    frames: AtomicU64,
    dropped: Arc<AtomicU64>,
}

impl PyCapture {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn interval(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.max_fps)
    }

    /// Ends it: no more events, the host's session destroyed, out of `App.captures`.
    fn end(&self, py: Python<'_>) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        *self.on_frame.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *self.on_error.lock().unwrap_or_else(PoisonError::into_inner) = None;
        if let (Some(id), Some(host)) = (self.host_id, self.window.get().host()) {
            host.capture_stop(id);
        }
        let me = self as *const PyCapture;
        self.shared
            .captures()
            .retain(|c| !std::ptr::eq(c.get() as *const PyCapture, me));
        let _ = py;
    }

    /// Asks the host for the next frame after what is left of the interval.
    fn schedule_next(&self, min_wait: Duration) {
        let (Some(id), Some(host)) = (self.host_id, self.window.get().host()) else {
            return;
        };
        let now = Instant::now();
        let mut last = self
            .last_request
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let due = last
            .map_or(now, |at| at + self.interval())
            .max(now + min_wait);
        *last = Some(due);
        host.capture_frame_in(id, due.saturating_duration_since(now));
    }
}

impl Drop for PyCapture {
    fn drop(&mut self) {
        if !self.closed.swap(true, Ordering::AcqRel)
            && let (Some(id), Some(host)) = (self.host_id, self.window.get().host())
        {
            host.capture_stop(id);
        }
    }
}

#[pymethods]
impl PyCapture {
    /// The window being captured.
    #[getter]
    fn window(&self, py: Python<'_>) -> Py<PyToplevel> {
        self.window.clone_ref(py)
    }

    /// Whether `close()` was called or the session ended (the window closed, an error).
    #[getter]
    fn closed(&self) -> bool {
        self.is_closed()
    }

    /// The frame rate ceiling it was made with.
    #[getter]
    fn max_fps(&self) -> f64 {
        self.max_fps
    }

    /// `(width, height)` frames are scaled down to fit, or `None`.
    #[getter]
    fn max_size(&self) -> Option<(u32, u32)> {
        self.max_size
    }

    /// Whether the compositor was asked to paint the pointer into the frames.
    #[getter]
    fn cursor(&self) -> bool {
        self.cursor
    }

    /// Frames handed to `on_frame` so far.
    #[getter]
    fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// Frames replaced by a newer one before the loop took them.
    #[getter]
    fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Ends the capture: no more frames, its slot is free. Calling it again does nothing.
    fn close(&self, py: Python<'_>) {
        self.end(py);
    }

    fn __repr__(&self) -> String {
        format!(
            "Capture(window={:?}, closed={})",
            self.window.get().id_string(),
            if self.is_closed() { "True" } else { "False" }
        )
    }
}

fn handler(py: Python<'_>, value: Option<Py<PyAny>>, what: &str) -> PyResult<Handler> {
    let Some(value) = value.filter(|v| !v.is_none(py)) else {
        return Ok(None);
    };
    if !value.bind(py).is_callable() {
        return Err(PyTypeError::new_err(format!(
            "Toplevel.capture: `{what}` must be callable"
        )));
    }
    let wants = crate::dispatch::wants_event(py, &value)?;
    Ok(Some((value, wants)))
}

/// What `Toplevel.capture` takes, checked.
pub(crate) struct Options {
    pub on_frame: Py<PyAny>,
    pub on_error: Option<Py<PyAny>>,
    pub max_fps: f64,
    pub max_size: Option<(u32, u32)>,
    pub cursor: bool,
}

/// `Toplevel.capture`: opens the capture and asks for its first frame.
pub(crate) fn start(
    py: Python<'_>,
    window: &Bound<'_, PyToplevel>,
    options: Options,
) -> PyResult<Py<PyCapture>> {
    let this = window.get();
    let shared = this.shared();
    if !shared.allow_capture() {
        return Err(PyPermissionError::new_err(
            "Toplevel.capture: window capture is off; make the app with \
             App(allow_window_capture=True) to allow it (it reads other programs' windows)",
        ));
    }
    let on_frame = handler(py, Some(options.on_frame), "on_frame")?
        .ok_or_else(|| PyTypeError::new_err("Toplevel.capture: `on_frame` must be callable"))?;
    let on_error = handler(py, options.on_error, "on_error")?;
    if !(options.max_fps.is_finite() && options.max_fps > 0.0 && options.max_fps <= 60.0) {
        return Err(PyValueError::new_err(
            "Toplevel.capture: `max_fps` must be a number above 0 and at most 60",
        ));
    }
    if let Some((w, h)) = options.max_size
        && !((1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h))
    {
        return Err(PyValueError::new_err(format!(
            "Toplevel.capture: `max_size` must be two whole numbers from 1 to {MAX_SIDE}"
        )));
    }
    if !this.is_alive() {
        return Err(PyRuntimeError::new_err(
            "Toplevel.capture: the window is closed",
        ));
    }
    shared.captures().retain(|c| !c.get().is_closed());
    if shared.captures().len() >= MAX_CAPTURES {
        return Err(PyRuntimeError::new_err(format!(
            "Toplevel.capture: at most {MAX_CAPTURES} captures may be open at once; close one first"
        )));
    }
    let dropped = Arc::new(AtomicU64::new(0));
    let host = this.host();
    let host_id = match &host {
        Some(host) => {
            if !host.capture_supported() {
                return Err(UnsupportedPlatform::new_err(
                    "Toplevel.capture: this compositor has no ext_image_copy_capture_v1 with a \
                     toplevel source (sway 1.10 and later, Hyprland, river, labwc; not KWin or \
                     GNOME): check tess_re.supports(\"window_capture\")",
                ));
            }
            let id = this.id_string();
            let sink = shared.capture_sink(dropped.clone());
            let host = host.clone();
            let cursor = options.cursor;
            let started = py.detach(move || host.capture_start(&id, cursor, sink));
            Some(started.map_err(|e| match e {
                CaptureError::NoProtocol => UnsupportedPlatform::new_err(
                    "Toplevel.capture: the compositor has no window capture",
                ),
                CaptureError::UnknownWindow => {
                    PyRuntimeError::new_err("Toplevel.capture: the compositor no longer lists it")
                }
                CaptureError::TooMany => PyRuntimeError::new_err(format!(
                    "Toplevel.capture: at most {MAX_CAPTURES} captures may be open at once"
                )),
                other => PyRuntimeError::new_err(format!("Toplevel.capture: {other:?}")),
            })?)
        }
        None => None,
    };
    let capture = Py::new(
        py,
        PyCapture {
            window: window.clone().unbind(),
            shared: shared.clone(),
            host_id,
            closed: AtomicBool::new(false),
            on_frame: Mutex::new(Some(on_frame)),
            on_error: Mutex::new(on_error),
            max_fps: options.max_fps,
            max_size: options.max_size,
            cursor: options.cursor,
            last_request: Mutex::new(None),
            frames: AtomicU64::new(0),
            dropped,
        },
    )?;
    shared.captures().push(capture.clone_ref(py));
    if let (Some(id), Some(host)) = (host_id, &host) {
        *capture
            .get()
            .last_request
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        // The constraints may not have come yet: the host takes the request when they do.
        host.capture_frame(id);
    }
    Ok(capture)
}

/// The queue the host thread fills, with newest-wins for frames.
pub(crate) fn push_event(
    queue: &Mutex<Vec<CaptureEvent>>,
    event: CaptureEvent,
    dropped: &AtomicU64,
) {
    let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
    if let CaptureEvent::Frame { capture, .. } = &event {
        let before = queue.len();
        queue.retain(|e| !matches!(e, CaptureEvent::Frame { capture: c, .. } if c == capture));
        if queue.len() < before {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    } else if queue.len() >= MAX_PENDING
        && let Some(oldest) = queue
            .iter()
            .position(|e| matches!(e, CaptureEvent::Failed { .. }))
    {
        queue.remove(oldest);
    }
    queue.push(event);
}

fn call(py: Python<'_>, slot: &Mutex<Handler>, arg: Bound<'_, PyAny>) {
    // Looked up per call: the handler may close the capture.
    let handler = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|(h, wants)| (h.clone_ref(py), *wants));
    let Some((handler, wants)) = handler else {
        return;
    };
    let result = if wants {
        handler.call1(py, (arg,))
    } else {
        handler.call0(py)
    };
    if let Err(err) = result {
        crate::dispatch::log_uncaught_exception(&err, py);
    }
}

fn error_name(error: Option<CaptureError>) -> &'static str {
    match error {
        Some(CaptureError::Unsupported | CaptureError::BadSize | CaptureError::NoProtocol) => {
            "unsupported"
        }
        Some(_) => "failed",
        None => "stopped",
    }
}

/// Hands one event to its capture's handler.
fn deliver_one(py: Python<'_>, capture: &Py<PyCapture>, event: CaptureEvent) {
    let this = capture.get();
    if this.is_closed() {
        return;
    }
    match event {
        CaptureEvent::Frame { frame, .. } => {
            let (width, height, rgba) = match this.max_size {
                Some((mw, mh)) => fit(frame.rgba, frame.width, frame.height, mw, mh),
                None => (frame.width, frame.height, frame.rgba),
            };
            let picture = PyCaptureFrame {
                width,
                height,
                rgba: PyBytes::new(py, &rgba).unbind(),
            };
            this.frames.fetch_add(1, Ordering::Relaxed);
            if let Ok(picture) = Bound::new(py, picture) {
                call(py, &this.on_frame, picture.into_any());
            }
            if !this.is_closed() {
                this.schedule_next(Duration::ZERO);
            }
        }
        CaptureEvent::Failed { .. } => {
            call(
                py,
                &this.on_error,
                "failed".into_pyobject(py).unwrap().into_any(),
            );
            if !this.is_closed() {
                this.schedule_next(RETRY_AFTER);
            }
        }
        CaptureEvent::Stopped { error, .. } => {
            let name = error_name(error);
            // The session is over: take it out of `App.captures` first, then say why.
            let on_error = this
                .on_error
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|(h, wants)| (h.clone_ref(py), *wants));
            // The host already destroyed it: no stop to send.
            this.closed.store(true, Ordering::Release);
            *this.on_frame.lock().unwrap_or_else(PoisonError::into_inner) = None;
            *this.on_error.lock().unwrap_or_else(PoisonError::into_inner) = None;
            let me = this as *const PyCapture;
            this.shared
                .captures()
                .retain(|c| !std::ptr::eq(c.get() as *const PyCapture, me));
            if let Some((handler, wants)) = on_error {
                let arg = name.into_pyobject(py).unwrap();
                let result = if wants {
                    handler.call1(py, (arg,))
                } else {
                    handler.call0(py)
                };
                if let Err(err) = result {
                    crate::dispatch::log_uncaught_exception(&err, py);
                }
            }
        }
    }
}

/// Calls the handlers for each event the host thread queued. Runs on the loop thread with the GIL
/// held.
pub(crate) fn deliver_pending(shared: &ToplevelShared, py: Python<'_>) {
    let events = shared.take_capture_events();
    for event in events {
        let id = match &event {
            CaptureEvent::Frame { capture, .. }
            | CaptureEvent::Failed { capture, .. }
            | CaptureEvent::Stopped { capture, .. } => *capture,
        };
        let found = shared
            .captures()
            .iter()
            .find(|c| c.get().host_id == Some(id))
            .map(|c| c.clone_ref(py));
        if let Some(capture) = found {
            deliver_one(py, &capture, event);
        }
    }
}

/// `App.captures`: the open captures, oldest first.
pub(crate) fn list<'py>(py: Python<'py>, shared: &ToplevelShared) -> PyResult<Bound<'py, PyList>> {
    let mut captures = shared.captures();
    captures.retain(|c| !c.get().is_closed());
    PyList::new(py, captures.iter().map(|c| c.clone_ref(py)))
}

/// `App.simulate("capture_frame" | "capture_failed" | "capture_stopped", capture=c, ...)`.
/// `capture_frame` takes `width`, `height` (required) and `rgba` (`bytes` of that size, default
/// mid-gray); `capture_stopped` takes `reason` (`"stopped"`, the default, or `"unsupported"`).
pub(crate) fn simulate(
    py: Python<'_>,
    shared: &ToplevelShared,
    event: &str,
    fields: Option<&Bound<'_, PyDict>>,
) -> PyResult<()> {
    let mut capture = None;
    let (mut width, mut height) = (None, None);
    let mut rgba: Option<Vec<u8>> = None;
    let mut reason = None;
    if let Some(fields) = fields {
        for (key, value) in fields.iter() {
            let key: String = key.extract()?;
            match (key.as_str(), event) {
                ("capture", _) => {
                    capture = Some(value.cast_into::<PyCapture>().map_err(|_| {
                        PyTypeError::new_err("App.simulate: `capture` must be a Capture")
                    })?);
                }
                ("width", "capture_frame") => width = Some(value.extract::<u32>()?),
                ("height", "capture_frame") => height = Some(value.extract::<u32>()?),
                ("rgba", "capture_frame") => rgba = Some(value.extract::<Vec<u8>>()?),
                ("reason", "capture_stopped") => reason = Some(value.extract::<String>()?),
                _ => {
                    return Err(PyValueError::new_err(format!(
                        "App.simulate: unknown field `{key}` for a {event} event"
                    )));
                }
            }
        }
    }
    let Some(capture) = capture else {
        return Err(PyValueError::new_err(format!(
            "App.simulate: a {event} event needs `capture`"
        )));
    };
    let capture: Py<PyCapture> = capture.unbind();
    let known = shared
        .captures()
        .iter()
        .any(|c| c.as_ptr() == capture.as_ptr());
    if !known || capture.get().is_closed() {
        return Err(PyValueError::new_err(
            "App.simulate: `capture` is closed or belongs to another app",
        ));
    }
    let id = capture.get().host_id.unwrap_or(0);
    let event = match event {
        "capture_frame" => {
            let (Some(width), Some(height)) = (width, height) else {
                return Err(PyValueError::new_err(
                    "App.simulate: a capture_frame event needs `width` and `height`",
                ));
            };
            let size = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .filter(|n| *n > 0 && *n <= 64 * 1024 * 1024)
                .ok_or_else(|| {
                    PyValueError::new_err("App.simulate: `width` and `height` are out of range")
                })?;
            let rgba = rgba.unwrap_or_else(|| vec![128; size]);
            if rgba.len() != size {
                return Err(PyValueError::new_err(format!(
                    "App.simulate: `rgba` must be width * height * 4 = {size} bytes"
                )));
            }
            CaptureEvent::Frame {
                capture: id,
                frame: engine_platform::capture::Frame {
                    width,
                    height,
                    rgba,
                },
            }
        }
        "capture_failed" => CaptureEvent::Failed {
            capture: id,
            reason: engine_platform::capture::FrameFailure::Unknown,
        },
        _ => CaptureEvent::Stopped {
            capture: id,
            error: match reason.as_deref() {
                None | Some("stopped") => None,
                Some("unsupported") => Some(CaptureError::Unsupported),
                Some(other) => {
                    return Err(PyValueError::new_err(format!(
                        "App.simulate: unknown reason {other:?} -- valid: stopped, unsupported"
                    )));
                }
            },
        },
    };
    deliver_one(py, &capture, event);
    Ok(())
}

/// The tuple `Toplevel.capture` takes `max_size` as.
pub(crate) fn parse_max_size(value: Option<&Bound<'_, PyAny>>) -> PyResult<Option<(u32, u32)>> {
    let Some(value) = value.filter(|v| !v.is_none()) else {
        return Ok(None);
    };
    let tuple = value.cast::<PyTuple>().map_err(|_| {
        PyTypeError::new_err("Toplevel.capture: `max_size` must be a (width, height) tuple")
    })?;
    if tuple.len() != 2 {
        return Err(PyValueError::new_err(
            "Toplevel.capture: `max_size` must be a (width, height) tuple",
        ));
    }
    let side = |i: usize| -> PyResult<u32> {
        tuple.get_item(i)?.extract::<u32>().map_err(|_| {
            PyValueError::new_err("Toplevel.capture: `max_size` must be whole numbers")
        })
    };
    Ok(Some((side(0)?, side(1)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_platform::capture::{Frame, FrameFailure};

    fn frame(capture: u64, mark: u8) -> CaptureEvent {
        CaptureEvent::Frame {
            capture,
            frame: Frame {
                width: 1,
                height: 1,
                rgba: vec![mark, 0, 0, 255],
            },
        }
    }

    #[test]
    fn a_newer_frame_replaces_the_one_not_yet_taken_and_is_counted() {
        let queue = Mutex::new(Vec::new());
        let dropped = AtomicU64::new(0);
        push_event(&queue, frame(1, 1), &dropped);
        push_event(&queue, frame(2, 7), &dropped);
        push_event(&queue, frame(1, 2), &dropped);
        push_event(&queue, frame(1, 3), &dropped);
        let queue = queue.into_inner().unwrap();
        assert_eq!(dropped.load(Ordering::Relaxed), 2);
        let marks: Vec<(u64, u8)> = queue
            .iter()
            .map(|e| match e {
                CaptureEvent::Frame { capture, frame } => (*capture, frame.rgba[0]),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            marks,
            vec![(2, 7), (1, 3)],
            "one frame per capture, the newest"
        );
    }

    #[test]
    fn failures_and_stops_are_kept_and_old_failures_go_first_when_full() {
        let queue = Mutex::new(Vec::new());
        let dropped = AtomicU64::new(0);
        for _ in 0..MAX_PENDING {
            push_event(
                &queue,
                CaptureEvent::Failed {
                    capture: 1,
                    reason: FrameFailure::Unknown,
                },
                &dropped,
            );
        }
        push_event(
            &queue,
            CaptureEvent::Stopped {
                capture: 1,
                error: None,
            },
            &dropped,
        );
        let queue = queue.into_inner().unwrap();
        assert_eq!(queue.len(), MAX_PENDING);
        assert!(matches!(queue.last(), Some(CaptureEvent::Stopped { .. })));
        assert_eq!(
            dropped.load(Ordering::Relaxed),
            0,
            "failures are not frames"
        );
    }

    #[test]
    fn errors_have_the_names_the_docs_give() {
        assert_eq!(error_name(None), "stopped");
        assert_eq!(error_name(Some(CaptureError::Unsupported)), "unsupported");
        assert_eq!(error_name(Some(CaptureError::BadSize)), "unsupported");
        assert_eq!(error_name(Some(CaptureError::Thread)), "failed");
    }
}
