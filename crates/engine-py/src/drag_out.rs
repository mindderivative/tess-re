//! New: `Window.start_drag` -- a drag *out* of the window -- and the `drag_end` event that ends
//! it. The rules (what may be offered, the icon, which press may start one, the state machine of
//! the source) are in `engine_platform::dnd_source`; the Wayland side is in `dnd_wayland`, the X11
//! side (XDND; the icon is ignored there) in `xdnd` and `xdnd_x11`. This
//! file is only the Python surface and the one thing that needs the window's own state: whether
//! the call comes from inside a `pointer_down` / `pointer_move` handler.
//!
//! * `start_drag(payload, actions=None, image=None, hotspot=None) -> bool` is callable only from a
//!   `pointer_down` or `pointer_move` handler, while the button that fired it is still held
//!   (the compositor checks that with the press's serial; see `dnd_wayland`). Anywhere else it
//!   returns `False`, so no timer or background task can start a drag.
//! * `False` is a refusal: outside such a handler, a payload the clipboard's rules refuse (a type
//!   outside the allowlist, over 8 types or 64 MiB, a duplicate, an empty dict), no Wayland data
//!   device or no live loop (headless), no held press on this window, on X11 a payload type over one
//!   X request (about 16 MiB), or a drag already
//!   live. `ValueError` is for arguments that are the wrong shape: `payload` not a dict of `str`
//!   to `bytes`, an unknown or empty `actions`, `link` (Wayland has none), a bad `image` or
//!   `hotspot`.
//! * A drag that starts ends the press: the pressed node hears `pointer_cancel` and the release
//!   goes to the drag, not to a listener (the same as a press that moves the window). The window
//!   then hears `drag_end` once, with `e.action` `"copy"`, `"move"` or `"none"`.
//!   **`"move"` only reports what the target asked for: the app deletes its own data.**
//!   `"none"` is a cancelled drag, one dropped where nothing took it, and a refused one.

use std::cell::Cell;
use std::rc::Rc;

use engine_core::{DropAction, NodeId};
use engine_platform::dnd_source::{DragSpec, DragSpecError, MAX_ICON_SIDE};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString};

use crate::node::Node;
use crate::window::PyWindow;

/// What a window remembers for `start_drag`: whether a pointer handler is running (and where the
/// pointer was), and whether one of them started a drag (the input pipeline then ends the press).
#[derive(Default)]
pub(crate) struct DragOut {
    in_pointer_handler: Cell<bool>,
    pointer: Cell<(f64, f64)>,
    started: Cell<bool>,
}

/// While alive, `start_drag` is allowed on the window; restores the earlier state when dropped
/// (a handler may nest another input through `simulate`).
pub(crate) struct HandlerScope<'a> {
    owner: &'a DragOut,
    was: bool,
    was_at: (f64, f64),
}

/// A node rendered as a drag icon: width, height, RGBA bytes and the hotspot.
type NodeIcon = (u32, u32, Vec<u8>, (i32, i32));

impl Drop for HandlerScope<'_> {
    fn drop(&mut self) {
        self.owner.in_pointer_handler.set(self.was);
        self.owner.pointer.set(self.was_at);
    }
}

impl DragOut {
    /// Marks a `pointer_down` / `pointer_move` handler at window position `at` as running until
    /// the guard drops.
    pub(crate) fn pointer_handler(&self, at: (f64, f64)) -> HandlerScope<'_> {
        HandlerScope {
            was: self.in_pointer_handler.replace(true),
            was_at: self.pointer.replace(at),
            owner: self,
        }
    }

    /// The pointer's window position in the handler that is running.
    fn pointer(&self) -> (f64, f64) {
        self.pointer.get()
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

fn parse_image(
    window: &PyWindow,
    image: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<IconSource>> {
    let Some(image) = image.filter(|i| !i.is_none()) else {
        return Ok(None);
    };
    if let Ok(node) = image.cast::<Node>() {
        let node = node.borrow();
        if !Rc::ptr_eq(&node.tree, &window.handles.tree) {
            return Err(PyValueError::new_err(
                "start_drag: `image` is a node of another window",
            ));
        }
        return Ok(Some(IconSource::Node(node.id)));
    }
    let (width, height, rgba): (u32, u32, Bound<'_, PyBytes>) = image.extract().map_err(|_| {
        PyValueError::new_err("start_drag: `image` must be (width, height, rgba bytes) or a Node")
    })?;
    // The shape is checked on the borrowed bytes: a wrong-sized image is not copied.
    if !engine_platform::dnd_source::icon_shape_ok(width, height, rgba.as_bytes().len()) {
        return Err(PyValueError::new_err(format!(
            "start_drag: {}",
            DragSpecError::Icon
        )));
    }
    Ok(Some(IconSource::Rgba((
        width,
        height,
        rgba.as_bytes().to_vec(),
    ))))
}

fn parse_hotspot(hotspot: Option<&Bound<'_, PyAny>>) -> PyResult<Option<(i32, i32)>> {
    let Some(hotspot) = hotspot.filter(|h| !h.is_none()) else {
        return Ok(None);
    };
    hotspot
        .extract()
        .map(Some)
        .map_err(|_| PyValueError::new_err("start_drag: `hotspot` must be two integers (x, y)"))
}

/// Downscales an RGBA image whose side is over [`MAX_ICON_SIDE`] to fit, keeping the aspect
/// ratio: a box filter (the mean of the source pixels each new pixel covers, weighted by alpha so
/// a transparent pixel's color does not bleed). An image that already fits is returned as is.
fn fit_icon(width: u32, height: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    if width <= MAX_ICON_SIDE && height <= MAX_ICON_SIDE {
        return (width, height, rgba);
    }
    let side = f64::from(MAX_ICON_SIDE);
    let factor = (side / f64::from(width)).min(side / f64::from(height));
    let fit = |n: u32| ((f64::from(n) * factor) as u32).clamp(1, MAX_ICON_SIDE);
    let (new_w, new_h) = (fit(width), fit(height));
    let span = |i: u32, new: u32, old: u32| {
        let from = (u64::from(i) * u64::from(old) / u64::from(new)) as usize;
        let to = (u64::from(i + 1) * u64::from(old) / u64::from(new)) as usize;
        (from, to.max(from + 1).min(old as usize))
    };
    let mut out = Vec::with_capacity(4 * new_w as usize * new_h as usize);
    for dy in 0..new_h {
        let (y0, y1) = span(dy, new_h, height);
        for dx in 0..new_w {
            let (x0, x1) = span(dx, new_w, width);
            let (mut r, mut g, mut b, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = 4 * (y * width as usize + x);
                    let alpha = u64::from(rgba[at + 3]);
                    r += u64::from(rgba[at]) * alpha;
                    g += u64::from(rgba[at + 1]) * alpha;
                    b += u64::from(rgba[at + 2]) * alpha;
                    a += alpha;
                    n += 1;
                }
            }
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let mean = |sum: u64| ((sum + a / 2) / a) as u8;
                out.extend_from_slice(&[mean(r), mean(g), mean(b), ((a + n / 2) / n) as u8]);
            }
        }
    }
    (new_w, new_h, out)
}

/// The part of a `width` by `height` RGBA image inside the box `(x, y, w, h)` (fractional,
/// window pixels): the box rounded outward and clipped to the image. `None` when nothing is
/// left. Returns the pixels and the crop's origin and size.
type Crop = (Vec<u8>, (u32, u32), (u32, u32));

fn crop_rgba(rgba: &[u8], width: u32, height: u32, rect: (f64, f64, f64, f64)) -> Option<Crop> {
    let (x, y, w, h) = rect;
    if ![x, y, w, h].iter().all(|v| v.is_finite()) {
        return None;
    }
    let x0 = x.floor().max(0.0) as u32;
    let y0 = y.floor().max(0.0) as u32;
    let x1 = ((x + w).ceil().max(0.0) as u32).min(width);
    let y1 = ((y + h).ceil().max(0.0) as u32).min(height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut out = Vec::with_capacity(4 * (x1 - x0) as usize * (y1 - y0) as usize);
    for row in y0..y1 {
        let from = 4 * (row as usize * width as usize + x0 as usize);
        out.extend_from_slice(&rgba[from..from + 4 * (x1 - x0) as usize]);
    }
    Some((out, (x0, y0), (x1 - x0, y1 - y0)))
}

/// The hotspot of a node icon of `from` pixels shown at `to` (after a downscale). `origin` is
/// the crop's corner and `node_at` the node's own corner, both in window pixels (they differ when
/// the window's edge clips the node, or the box is a rotated node's bounding box). `explicit` is
/// the app's, in the node's own pixels: moved into the crop, scaled with the icon, kept inside it.
/// Else the pointer's place inside the icon (`pointer` minus `origin`), scaled and kept inside.
fn node_hotspot(
    pointer: (f64, f64),
    origin: (u32, u32),
    node_at: (f64, f64),
    explicit: Option<(i32, i32)>,
    from: (u32, u32),
    to: (u32, u32),
) -> (i32, i32) {
    let (sx, sy) = (
        f64::from(to.0) / f64::from(from.0),
        f64::from(to.1) / f64::from(from.1),
    );
    let (px, py) = match explicit {
        Some((x, y)) => (
            f64::from(x) + node_at.0 - f64::from(origin.0),
            f64::from(y) + node_at.1 - f64::from(origin.1),
        ),
        None => (
            pointer.0 - f64::from(origin.0),
            pointer.1 - f64::from(origin.1),
        ),
    };
    let at = |p: f64, s: f64, max: u32| ((p * s).round().max(0.0) as i32).min(max as i32 - 1);
    (at(px, sx, to.0), at(py, sy, to.1))
}

/// Where `start_drag`'s icon comes from.
enum IconSource {
    Rgba(Image),
    /// A node of this window, rendered when the drag starts.
    Node(NodeId),
}

impl PyWindow {
    /// A node's box as a drag icon: the window drawn offscreen at scale 1 (the engine's snapshot
    /// path, which needs a GPU adapter, a software one is enough), cropped to the node's box,
    /// shrunk to fit [`MAX_ICON_SIDE`]. Returns `(width, height, rgba, hotspot)`.
    fn node_icon(
        &self,
        py: Python<'_>,
        id: NodeId,
        hotspot: Option<(i32, i32)>,
    ) -> PyResult<NodeIcon> {
        let shot = self.render_snapshot(py, None, None, Some(1.0), 0.0)?;
        let rect = {
            let tree = self.handles.tree.borrow();
            if tree.get(id).is_none() {
                return Err(PyValueError::new_err(
                    "start_drag: `image` is a node that was destroyed",
                ));
            }
            tree.window_rect(id)
        };
        let (cropped, origin, size) = crop_rgba(&shot.rgba, shot.width, shot.height, rect)
            .ok_or_else(|| {
                PyValueError::new_err(
                    "start_drag: `image` is a node with no area inside the window",
                )
            })?;
        let (width, height, rgba) = fit_icon(size.0, size.1, cropped);
        let spot = node_hotspot(
            self.handles.drag_out.pointer(),
            origin,
            (rect.0, rect.1),
            hotspot,
            size,
            (width, height),
        );
        Ok((width, height, rgba, spot))
    }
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
    /// `(width, height, rgba_bytes)` for a drag icon (at most 256 by 256, 4 bytes a pixel), or a
    /// `Node` of this window: its box is rendered offscreen at scale 1 and, if larger than
    /// 256 by 256, box-filtered down to fit (aspect kept). `hotspot` is the pixel of the image
    /// under the pointer (default `(0, 0)`; with a `Node`, in the node's own pixels, default the
    /// pointer's position inside the node). The window hears `drag_end` when it ends. See the
    /// module notes for `False` against `ValueError`.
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
        let source = parse_image(self, image)?;
        let hotspot = parse_hotspot(hotspot)?;
        let Some(items) = items else {
            return Ok(false);
        };
        let (image, node) = match source {
            Some(IconSource::Rgba(image)) => (Some(image), None),
            Some(IconSource::Node(id)) => (None, Some(id)),
            None => (None, None),
        };
        let mut spec = match DragSpec::new(items, &actions, image, hotspot.unwrap_or((0, 0))) {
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
        // A node icon is rendered here, on the loop thread inside the handler, once the drag is
        // known to be allowed (a refused call costs no render).
        if let Some(id) = node {
            let (width, height, rgba, spot) = self.node_icon(py, id, hotspot)?;
            spec.set_icon(width, height, rgba, spot)
                .map_err(|error| PyValueError::new_err(format!("start_drag: {error}")))?;
        }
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
            let _scope = state.pointer_handler((0.0, 0.0));
            assert!(state.allowed());
            {
                let _nested = state.pointer_handler((0.0, 0.0));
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

    #[test]
    fn the_pointer_is_known_inside_a_handler_and_restored_after() {
        let state = DragOut::default();
        let outer = state.pointer_handler((3.0, 4.0));
        assert_eq!(state.pointer(), (3.0, 4.0));
        drop(state.pointer_handler((9.0, 9.0)));
        assert_eq!(state.pointer(), (3.0, 4.0));
        drop(outer);
    }

    #[test]
    fn a_small_icon_is_not_resized() {
        let rgba = vec![7u8; 4 * 10 * 20];
        assert_eq!(fit_icon(10, 20, rgba.clone()), (10, 20, rgba));
    }

    #[test]
    fn a_large_icon_is_box_filtered_to_fit_keeping_the_aspect() {
        // 512 x 256, left half opaque red, right half opaque blue.
        let (w, h) = (512u32, 256u32);
        let mut rgba = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(if x < w / 2 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let (nw, nh, out) = fit_icon(w, h, rgba);
        assert_eq!((nw, nh), (256, 128));
        assert_eq!(out.len(), 4 * 256 * 128);
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
        let last = out.len() - 4;
        assert_eq!(&out[last..], &[0, 0, 255, 255]);
    }

    #[test]
    fn transparent_pixels_do_not_bleed_their_color_into_a_filtered_pixel() {
        // 512 x 1: pairs of (opaque green, transparent red) average to half-alpha green.
        let w = 512u32;
        let mut rgba = Vec::new();
        for x in 0..w {
            rgba.extend_from_slice(if x % 2 == 0 {
                &[0, 255, 0, 255]
            } else {
                &[255, 0, 0, 0]
            });
        }
        let (nw, nh, out) = fit_icon(w, 1, rgba);
        assert_eq!((nw, nh), (256, 1));
        assert_eq!(&out[0..4], &[0, 255, 0, 128]);
    }

    #[test]
    fn a_crop_is_rounded_outward_and_clipped_to_the_image() {
        // 4 x 3 image, pixel value = index of its column.
        let mut rgba = Vec::new();
        for _y in 0..3 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[x, 0, 0, 255]);
            }
        }
        let (out, origin, size) = crop_rgba(&rgba, 4, 3, (0.5, 1.0, 2.0, 5.0)).unwrap();
        assert_eq!((origin, size), ((0, 1), (3, 2)));
        assert_eq!(out.len(), 4 * 3 * 2);
        assert_eq!(out[0], 0);
        assert!(crop_rgba(&rgba, 4, 3, (10.0, 0.0, 2.0, 2.0)).is_none());
        assert!(crop_rgba(&rgba, 4, 3, (0.0, 0.0, 0.0, 2.0)).is_none());
        assert!(crop_rgba(&rgba, 4, 3, (f64::NAN, 0.0, 2.0, 2.0)).is_none());
    }

    #[test]
    fn the_default_hotspot_is_the_pointer_inside_the_icon() {
        assert_eq!(
            node_hotspot(
                (30.0, 25.0),
                (10, 20),
                (0.0, 0.0),
                None,
                (100, 50),
                (100, 50)
            ),
            (20, 5)
        );
        // Scaled with the icon, and kept inside it.
        assert_eq!(
            node_hotspot(
                (60.0, 20.0),
                (10, 20),
                (0.0, 0.0),
                None,
                (200, 100),
                (100, 50)
            ),
            (25, 0)
        );
        assert_eq!(
            node_hotspot(
                (500.0, 500.0),
                (0, 0),
                (0.0, 0.0),
                None,
                (100, 50),
                (100, 50)
            ),
            (99, 49)
        );
        assert_eq!(
            node_hotspot((0.0, 0.0), (10, 10), (0.0, 0.0), None, (100, 50), (100, 50)),
            (0, 0)
        );
    }

    #[test]
    fn an_explicit_hotspot_is_in_node_pixels_and_scaled_with_the_icon() {
        assert_eq!(
            node_hotspot(
                (0.0, 0.0),
                (0, 0),
                (0.0, 0.0),
                Some((40, 10)),
                (200, 100),
                (100, 50)
            ),
            (20, 5)
        );
        assert_eq!(
            node_hotspot(
                (0.0, 0.0),
                (0, 0),
                (0.0, 0.0),
                Some((4, 2)),
                (10, 10),
                (10, 10)
            ),
            (4, 2)
        );
    }

    #[test]
    fn an_explicit_hotspot_follows_the_node_when_the_window_clips_it() {
        // The node starts at (-10.5, -4) in the window; the crop starts at (0, 0). Node pixel
        // (20, 10) is window pixel (9.5, 6), so crop pixel (10, 6) after rounding.
        assert_eq!(
            node_hotspot(
                (0.0, 0.0),
                (0, 0),
                (-10.5, -4.0),
                Some((20, 10)),
                (50, 40),
                (50, 40)
            ),
            (10, 6)
        );
        // A hotspot in the clipped-off part stays inside the icon.
        assert_eq!(
            node_hotspot(
                (0.0, 0.0),
                (0, 0),
                (-10.0, -10.0),
                Some((2, 2)),
                (50, 40),
                (50, 40)
            ),
            (0, 0)
        );
        // Not clipped, downscaled by half: node pixel (40, 10) -> (20, 5).
        assert_eq!(
            node_hotspot(
                (0.0, 0.0),
                (30, 8),
                (30.0, 8.0),
                Some((40, 10)),
                (200, 100),
                (100, 50)
            ),
            (20, 5)
        );
    }
}
