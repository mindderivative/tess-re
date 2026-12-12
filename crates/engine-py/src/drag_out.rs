//! New: `Window.start_drag` -- a drag *out* of the window -- and the `drag_end` event that ends
//! it. The rules (what may be offered, the icon, which press may start one, the state machine of
//! the source) are in `engine_platform::dnd_source`; the Wayland side is in `dnd_wayland`. This
//! file is only the Python surface and the one thing that needs the window's own state: whether
//! the call comes from inside a `pointer_down` / `pointer_move` handler.
//!
//! * `start_drag(payload, actions=None, image=None, hotspot=None) -> bool` is callable only from a
//!   `pointer_down` or `pointer_move` handler, while the button that fired it is still held
//!   (the compositor checks that with the press's serial; see `dnd_wayland`). Anywhere else it
//!   returns `False`, so no timer or background task can start a drag.
//! * `False` is a refusal: outside such a handler, a payload the clipboard's rules refuse (a type
//!   outside the allowlist, over 8 types or 64 MiB, a duplicate, an empty dict), no Wayland data
//!   device or no live loop (headless, X11), no held press on this window, or a drag already
//!   live. `ValueError` is for arguments that are the wrong shape: `payload` not a dict of `str`
//!   to `bytes`, an unknown or empty `actions`, `link` (Wayland has none), a bad `image` or
//!   `hotspot`.
//! * A drag that starts ends the press: the pressed node hears `pointer_cancel` and the release
//!   goes to the drag, not to a listener (the same as a press that moves the window). The window
//!   then hears `drag_end` once, with `e.action` `"copy"`, `"move"` or `"none"`.
//!   **`"move"` only reports what the target asked for: the app deletes its own data.**
//!   `"none"` is a cancelled drag, one dropped where nothing took it, and a refused one.

use std::cell::Cell;

use engine_core::DropAction;
use engine_platform::dnd_source::{DragSpec, DragSpecError};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString};

use crate::window::PyWindow;

/// What a window remembers for `start_drag`: whether a pointer handler is running, and whether
/// one of them started a drag (the input pipeline then ends the press).
#[derive(Default)]
pub(crate) struct DragOut {
    in_pointer_handler: Cell<bool>,
    started: Cell<bool>,
}

/// While alive, `start_drag` is allowed on the window; restores the earlier state when dropped
/// (a handler may nest another input through `simulate`).
pub(crate) struct HandlerScope<'a> {
    owner: &'a DragOut,
    was: bool,
}

impl Drop for HandlerScope<'_> {
    fn drop(&mut self) {
        self.owner.in_pointer_handler.set(self.was);
    }
}

impl DragOut {
    /// Marks a `pointer_down` / `pointer_move` handler as running until the guard drops.
    pub(crate) fn pointer_handler(&self) -> HandlerScope<'_> {
        HandlerScope {
            was: self.in_pointer_handler.replace(true),
            owner: self,
        }
    }

    /// Whether a drag was started since the last call (and forgets it).
    pub(crate) fn take_started(&self) -> bool {
        self.started.replace(false)
    }

    fn allowed(&self) -> bool {
        self.in_pointer_handler.get()
    }
}

/// The name `drag_end`'s `action` carries.
pub(crate) fn action_name(action: Option<DropAction>) -> &'static str {
    action.map_or("none", DropAction::name)
}

/// The wire name of an action the app may name.
fn parse_action(name: &str) -> Result<DropAction, String> {
    match name {
        "copy" => Ok(DropAction::Copy),
        "move" => Ok(DropAction::Move),
        "link" => Err(
            "`actions` may only hold \"copy\" and \"move\": Wayland has no \"link\" action".into(),
        ),
        other => Err(format!(
            "an action must be \"copy\" or \"move\", got {other:?}"
        )),
    }
}

/// `actions`: `None` is `("copy",)`; else a list or tuple of names (a bare `str` is refused: it
/// would be read as its letters).
fn parse_actions(actions: Option<&Bound<'_, PyAny>>) -> PyResult<Vec<DropAction>> {
    let Some(actions) = actions.filter(|a| !a.is_none()) else {
        return Ok(vec![DropAction::Copy]);
    };
    let wrong =
        || PyValueError::new_err("`actions` must be a list or tuple of \"copy\" / \"move\"");
    if actions.is_instance_of::<PyString>() {
        return Err(wrong());
    }
    let mut parsed = Vec::new();
    for item in actions.try_iter().map_err(|_| wrong())? {
        let name: String = item.map_err(|_| wrong())?.extract().map_err(|_| wrong())?;
        parsed.push(parse_action(&name).map_err(PyValueError::new_err)?);
        if parsed.len() > 8 {
            return Err(wrong());
        }
    }
    Ok(parsed)
}

/// `payload`: a dict of `str` to `bytes`. Anything else is the app's mistake. `None`: the bytes
/// together are over the cap, which is a refusal; the sizes are summed on the borrowed bytes, so
/// nothing over the cap is copied.
/// The items of a drag payload: a type name and its bytes each.
type Items = Vec<(String, Vec<u8>)>;

fn parse_payload(payload: &Bound<'_, PyAny>) -> PyResult<Option<Items>> {
    let wrong = || {
        PyValueError::new_err("start_drag: `payload` must be a dict of MIME type (str) to bytes")
    };
    let dict = payload.cast::<PyDict>().map_err(|_| wrong())?;
    // More than the clipboard's cap is refused later by `DragSpec`; stop reading at once.
    let limit = engine_platform::clipboard::MAX_WRITE_ITEMS + 1;
    let mut given: Vec<(String, Bound<'_, PyBytes>)> = Vec::with_capacity(dict.len().min(limit));
    let mut total: usize = 0;
    for (key, value) in dict.iter().take(limit) {
        let mime: String = key.extract().map_err(|_| wrong())?;
        let bytes = value.cast_into::<PyBytes>().map_err(|_| wrong())?;
        total = total.saturating_add(bytes.as_bytes().len());
        given.push((mime, bytes));
    }
    if total > engine_platform::clipboard::MAX_BYTES {
        return Ok(None);
    }
    Ok(Some(
        given
            .into_iter()
            .map(|(mime, bytes)| (mime, bytes.as_bytes().to_vec()))
            .collect(),
    ))
}

/// `image`: `(width, height, rgba bytes)`.
type Image = (u32, u32, Vec<u8>);

fn parse_image(image: Option<&Bound<'_, PyAny>>) -> PyResult<Option<Image>> {
    let Some(image) = image.filter(|i| !i.is_none()) else {
        return Ok(None);
    };
    let (width, height, rgba): (u32, u32, Bound<'_, PyBytes>) = image.extract().map_err(|_| {
        PyValueError::new_err("start_drag: `image` must be (width, height, rgba bytes)")
    })?;
    // The shape is checked on the borrowed bytes: a wrong-sized image is not copied.
    if !engine_platform::dnd_source::icon_shape_ok(width, height, rgba.as_bytes().len()) {
        return Err(PyValueError::new_err(format!(
            "start_drag: {}",
            DragSpecError::Icon
        )));
    }
    Ok(Some((width, height, rgba.as_bytes().to_vec())))
}

fn parse_hotspot(hotspot: Option<&Bound<'_, PyAny>>) -> PyResult<(i32, i32)> {
    let Some(hotspot) = hotspot.filter(|h| !h.is_none()) else {
        return Ok((0, 0));
    };
    hotspot
        .extract()
        .map_err(|_| PyValueError::new_err("start_drag: `hotspot` must be two integers (x, y)"))
}

/// A refusal the app is told as `False` (the clipboard's own rules said no), not as an error.
fn is_refusal(error: &DragSpecError) -> bool {
    matches!(
        error,
        DragSpecError::Payload(_) | DragSpecError::PasswordHint
    )
}

#[pymethods]
impl PyWindow {
    /// New: starts dragging `payload` (a dict of MIME type `str` to `bytes`) out of this window
    /// and returns whether the compositor took it. Only from inside a `pointer_down` or
    /// `pointer_move` handler, while the button is held; `False` anywhere else. `actions` is a
    /// list of `"copy"` and/or `"move"` (default `("copy",)`); `image` is
    /// `(width, height, rgba_bytes)` for a drag icon (at most 256 by 256, 4 bytes a pixel);
    /// `hotspot` the pixel of the image under the pointer (default `(0, 0)`). The window hears
    /// `drag_end` when it ends. See the module notes for `False` against `ValueError`.
    #[pyo3(signature = (payload, actions=None, image=None, hotspot=None))]
    fn start_drag(
        &self,
        py: Python<'_>,
        payload: &Bound<'_, PyAny>,
        actions: Option<&Bound<'_, PyAny>>,
        image: Option<&Bound<'_, PyAny>>,
        hotspot: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<bool> {
        let items = parse_payload(payload)?;
        let actions = parse_actions(actions)?;
        let image = parse_image(image)?;
        let hotspot = parse_hotspot(hotspot)?;
        let Some(items) = items else {
            return Ok(false);
        };
        let spec = match DragSpec::new(items, &actions, image, hotspot) {
            Ok(spec) => spec,
            Err(error) if is_refusal(&error) => return Ok(false),
            Err(error) => return Err(PyValueError::new_err(format!("start_drag: {error}"))),
        };
        if !self.handles.drag_out.allowed() || self.handles.layer.is_some() {
            return Ok(false);
        }
        let Some(window) = self.handles.os_window.borrow().clone() else {
            return Ok(false);
        };
        let started = py.detach(move || engine_platform::dnd_source::start_drag(&window, spec));
        if started {
            self.handles.drag_out.started.set(true);
        }
        Ok(started)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_may_only_start_inside_a_pointer_handler() {
        let state = DragOut::default();
        assert!(!state.allowed());
        {
            let _scope = state.pointer_handler();
            assert!(state.allowed());
            {
                let _nested = state.pointer_handler();
                assert!(state.allowed());
            }
            assert!(state.allowed(), "the outer handler is still running");
        }
        assert!(!state.allowed(), "after the handler returned");
    }

    #[test]
    fn a_started_drag_is_reported_once() {
        let state = DragOut::default();
        assert!(!state.take_started());
        state.started.set(true);
        assert!(state.take_started());
        assert!(!state.take_started());
    }

    #[test]
    fn drag_end_names_what_the_target_did() {
        assert_eq!(action_name(Some(DropAction::Copy)), "copy");
        assert_eq!(action_name(Some(DropAction::Move)), "move");
        assert_eq!(action_name(None), "none");
    }

    #[test]
    fn action_names_are_copy_and_move_only() {
        assert_eq!(parse_action("copy"), Ok(DropAction::Copy));
        assert_eq!(parse_action("move"), Ok(DropAction::Move));
        assert!(parse_action("link").unwrap_err().contains("no \"link\""));
        assert!(parse_action("Copy").is_err());
    }

    #[test]
    fn only_the_clipboard_rules_refuse_quietly() {
        use engine_platform::clipboard::WriteRefusal;
        assert!(is_refusal(&DragSpecError::Payload(
            WriteRefusal::MimeNotAllowed
        )));
        assert!(is_refusal(&DragSpecError::PasswordHint));
        assert!(!is_refusal(&DragSpecError::NoActions));
        assert!(!is_refusal(&DragSpecError::Icon));
        assert!(!is_refusal(&DragSpecError::Hotspot));
        assert!(!is_refusal(&DragSpecError::LinkAction));
    }
}
