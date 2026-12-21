//! M54 Phase 2 (§8, §16.2): the real `Event` payload object a
//! `node.on(...)`/`window.on(...)` listener receives, when it declared
//! it wants one (arity-sniffed at registration, `dispatch.rs`). M94
//! reshaped it around the M93 target API (`type`, `target`, `current`,
//! and per-event fields).
//!
//! Re-entrancy is exactly as safe as this crate's own established
//! "clone the `Rc`s out, drop the borrow, *then* call" discipline
//! already guarantees everywhere else: every `Event` is fully built,
//! `Py<Node>` handles included, before the real Python handler ever
//! runs, and building a `Node` costs only cheap `Rc` clones, never a
//! `Tree` borrow of its own.
//!
//! `#[pyo3(get)]` field access (`event.type`, `event.x`, ...), not
//! `Node`'s `get(name)`: a node's properties are live, mutable `Tree`
//! state that can change out from under a stale read -- an `Event` is
//! an immutable snapshot, handed to one dispatch and never touched
//! again, the same real distinction a plain Python `dataclass` is for.
//! (`target`/`current` are live `Node` handles, not inert data, but
//! they're still handed out once and never mutated by `Event` itself.)

use std::cell::RefCell;
use std::rc::Rc;

use engine_core::{ChangedValue, NodeId, PointerButton, Tree};
use pyo3::prelude::*;

use crate::dispatch::{HandlerMap, SharedCompletions};
use crate::node::{Node, NodeState};

/// M56 (§8, §16.2): the shared handles every `Node` needs besides its
/// own `id` -- the bundle `Node`'s own struct already carries
/// (`node.rs`), and `PyWindow`/`WindowRuntime` each already hold as
/// their own fields. Named once here since these travel together
/// through every delivery path's plain function signature
/// (`dispatch::run_dispatch_outcome`, `dispatch::fire_focus_transition`,
/// `listeners.rs`). Borrowed, not owned, since most real callers
/// already hold these as borrows/refs too, so cloning into a `Node`
/// only happens once, right where one is actually being built.
pub(crate) struct NodeContext<'a> {
    pub(crate) tree: &'a Rc<RefCell<Tree>>,
    pub(crate) handlers: &'a HandlerMap,
    pub(crate) completions: &'a SharedCompletions,
}

/// `PointerButton`'s own real Python-facing name, lowercased from its
/// Rust variant name -- no existing cross-boundary convention to match
/// (`PointerButton` has never reached Python before this), so this is
/// simply the plainest honest mapping.
pub(crate) fn button_name(button: PointerButton) -> &'static str {
    match button {
        PointerButton::Primary => "primary",
        PointerButton::Secondary => "secondary",
        PointerButton::Middle => "middle",
        PointerButton::Back => "back",
        PointerButton::Forward => "forward",
    }
}

/// `ChangedValue`'s own real conversion to a Python value -- the one
/// place a `Tree::dispatch`-detected `Changed` outcome's mechanical
/// `old_value` becomes a real Python object. A cut's own direct
/// (non-`Tree::dispatch`) `change` firing never goes through this --
/// it reads its `old` value straight from the tree.
pub(crate) fn changed_value_to_py(py: Python<'_>, value: &ChangedValue) -> PyResult<Py<PyAny>> {
    match value {
        ChangedValue::Text(text) => Ok(text.into_pyobject(py)?.unbind().into_any()),
    }
}

/// The real payload object every arity-sniffed handler that declared it
/// wants one receives as its own one real argument. Every field beyond
/// `kind`/`source` is `None` when this event's own real `kind` has
/// nothing to say about it -- never fabricated (a `click` from a real
/// keyboard `Enter`/`Space` activation genuinely has no pointer
/// position/button; a `pointer_enter`/`pointer_leave` genuinely has no
/// old/new value).
#[pyclass(name = "Event")]
pub struct Event {
    #[pyo3(get)]
    pub(crate) button: Option<String>,
    #[pyo3(get)]
    pub(crate) old_value: Option<Py<PyAny>>,
    #[pyo3(get)]
    pub(crate) new_value: Option<Py<PyAny>>,
    // M94: the M93 target-API fields. `type`/`target` are set for every
    // event; the rest only where the event has
    // something to say, never fabricated.
    #[pyo3(get, name = "type")]
    event_type: String,
    #[pyo3(get)]
    target: Option<Py<Node>>,
    /// The node whose listener is running -- updated at each step of
    /// bubbling, as are `x`/`y`, which are local to it.
    #[pyo3(get)]
    pub(crate) current: Option<Py<Node>>,
    #[pyo3(get)]
    pub(crate) x: Option<f64>,
    #[pyo3(get)]
    pub(crate) y: Option<f64>,
    #[pyo3(get)]
    pub(crate) window_x: Option<f64>,
    #[pyo3(get)]
    pub(crate) window_y: Option<f64>,
    #[pyo3(get)]
    pub(crate) delta_x: Option<f64>,
    #[pyo3(get)]
    pub(crate) delta_y: Option<f64>,
    #[pyo3(get)]
    pub(crate) key: Option<String>,
    #[pyo3(get)]
    pub(crate) repeat: Option<bool>,
    #[pyo3(get)]
    pub(crate) shift: Option<bool>,
    #[pyo3(get)]
    pub(crate) ctrl: Option<bool>,
    #[pyo3(get)]
    pub(crate) alt: Option<bool>,
    #[pyo3(get)]
    pub(crate) meta: Option<bool>,
    #[pyo3(get)]
    pub(crate) text: Option<String>,
    #[pyo3(get)]
    pub(crate) action: Option<String>,
    #[pyo3(get)]
    pub(crate) value: Option<Py<PyAny>>,
    #[pyo3(get)]
    pub(crate) width: Option<f64>,
    #[pyo3(get)]
    pub(crate) height: Option<f64>,
    #[pyo3(get)]
    pub(crate) dark: Option<bool>,
    /// 0.5.4 (#115): `reduced_motion` -- whether the OS now asks for less motion.
    #[pyo3(get)]
    pub(crate) reduced_motion: Option<bool>,
    /// 0.5.4 (#115): `high_contrast` -- whether the OS now asks for more contrast.
    #[pyo3(get)]
    pub(crate) high_contrast: Option<bool>,
    /// 0.5.4 (#116): `frame` -- the frame's costs, as `Window.frame_stats()`'s `last`.
    #[pyo3(get)]
    pub(crate) stats: Option<Py<PyAny>>,
    /// 0.5.0 M2: the window's `maximized` event -- whether it now is.
    #[pyo3(get)]
    pub(crate) maximized: Option<bool>,
    /// 0.5.0 M2: the window's `active` event -- whether it now has focus.
    #[pyo3(get)]
    pub(crate) active: Option<bool>,
    /// 0.5.10 (#246): the window's `occluded` event -- whether it is now completely hidden.
    #[pyo3(get)]
    pub(crate) occluded: Option<bool>,
    /// 0.5.0 M4: the window's `titlebar_inset` event -- the new
    /// `(height, width)`.
    #[pyo3(get)]
    pub(crate) titlebar_inset: Option<(f64, f64)>,
    /// 0.5.1 (#65): `gpu_lost`'s reason, `"unknown"` for a fault or
    /// `"destroyed"` for a destroyed device.
    #[pyo3(get)]
    pub(crate) reason: Option<String>,
    /// 0.5.1 (#65): `gpu_lost`'s and `gpu_error`'s message.
    #[pyo3(get)]
    pub(crate) message: Option<String>,
    /// 0.5.1 (#65): `gpu_stalled`'s wait so far, in seconds.
    #[pyo3(get)]
    pub(crate) seconds: Option<f64>,
    #[pyo3(get)]
    pub(crate) scale_factor: Option<f64>,
    /// `focus`/`unfocus`: the node on the other side of the move -- losing
    /// focus for `focus`, gaining it for `unfocus`.
    #[pyo3(get)]
    pub(crate) related_target: Option<Py<Node>>,
    /// `focus`: whether focus arrived by keyboard or assistive technology
    /// rather than a pointer press (`listeners::note_input_modality`).
    #[pyo3(get)]
    pub(crate) focus_visible: Option<bool>,
    /// M99: `dock_target`/`dock_drop`: the dock zone -- `"left"`,
    /// `"right"`, `"top"`, `"bottom"`, or `"center"` -- or `None` when the
    /// pointer is over no zone.
    #[pyo3(get)]
    pub(crate) side: Option<String>,
    /// M99: `dock_drop`: the panel whose drag ended.
    #[pyo3(get)]
    pub(crate) panel: Option<Py<Node>>,
    /// 0.5.4 (#113): `touch_*`: which finger.
    #[pyo3(get)]
    pub(crate) pointer_id: Option<u64>,
    /// 0.5.4: `pan`/`pinch`: `"began"`, `"changed"`, `"ended"` or `"cancelled"`. New: `tablet`:
    /// `"proximity_in"`, `"down"`, `"move"`, `"up"` or `"proximity_out"`.
    #[pyo3(get)]
    pub(crate) phase: Option<String>,
    /// New: `tablet`: how hard the tool presses, 0 to 1.
    #[pyo3(get)]
    pub(crate) pressure: Option<f64>,
    /// New: `tablet`: how far the tool leans from vertical, in degrees, -90 to 90 (`tilt_x` to the
    /// right, `tilt_y` toward the user); 0 when the tablet does not sense it.
    #[pyo3(get)]
    pub(crate) tilt_x: Option<f64>,
    #[pyo3(get)]
    pub(crate) tilt_y: Option<f64>,
    /// New: `tablet`: how far the tool hovers above the surface, 0 (touching) to 1.
    #[pyo3(get)]
    pub(crate) distance: Option<f64>,
    /// New: `tablet`: the tool's turn about its own axis, in degrees, 0 or more and under 360.
    #[pyo3(get)]
    pub(crate) twist: Option<f64>,
    /// New: `tablet`: `"pen"`, `"eraser"`, `"brush"`, `"pencil"`, `"airbrush"`, `"finger"`,
    /// `"mouse"` or `"lens"`.
    #[pyo3(get)]
    pub(crate) tool: Option<String>,
    /// New: `tablet`: the buttons held, from `"tip"`, `"barrel"` and `"barrel2"`, in that order.
    #[pyo3(get)]
    pub(crate) buttons: Option<Vec<String>>,
    /// 0.5.4: `tap`: 1, or 2 for a double tap.
    #[pyo3(get)]
    pub(crate) count: Option<u32>,
    /// 0.5.4: `pinch`: the distance between fingers over what it was at the start.
    #[pyo3(get)]
    pub(crate) scale: Option<f64>,
    /// 0.5.4: `pinch`: `scale` over the previous event's, the step to apply.
    #[pyo3(get)]
    pub(crate) scale_delta: Option<f64>,
    /// 0.5.8 (#132): `rotate`: the angle the fingers have turned, in radians,
    /// positive clockwise on the screen.
    #[pyo3(get)]
    pub(crate) rotation: Option<f64>,
    /// 0.5.8 (#132): `rotate`: the turn since the last event, in radians.
    #[pyo3(get)]
    pub(crate) rotation_delta: Option<f64>,
    /// 0.5.8 (#132): `swipe`: `"left"`, `"right"`, `"up"` or `"down"`.
    #[pyo3(get)]
    pub(crate) direction: Option<String>,
    /// 0.5.8 (#198): `output_changed`: the output's connector name. (`closed` on a layer
    /// window reuses `reason`; `warning` reuses `key` for the setting and `message`.)
    #[pyo3(get)]
    pub(crate) output: Option<String>,
    /// 0.5.8 (#205): `moved`: the surface's margin `(top, right, bottom, left)` after a drag.
    #[pyo3(get)]
    pub(crate) margin: Option<(i32, i32, i32, i32)>,
    /// 0.5.4: `pan`/`pinch`: how far the gesture has moved in all.
    #[pyo3(get)]
    pub(crate) total_x: Option<f64>,
    #[pyo3(get)]
    pub(crate) total_y: Option<f64>,
    /// 0.5.4: `pan` ending: the speed the finger lifted at, pixels a second.
    #[pyo3(get)]
    pub(crate) velocity_x: Option<f64>,
    #[pyo3(get)]
    pub(crate) velocity_y: Option<f64>,
    /// 0.5.4 (#114): `file_hover`/`file_drop`: the files, as paths; `path` is
    /// the first.
    #[pyo3(get)]
    pub(crate) path: Option<String>,
    #[pyo3(get)]
    pub(crate) paths: Option<Vec<String>>,
    /// New: `drag_enter`/`drag_over`/`drag_leave`/`drop`: the offered MIME types, the offered
    /// actions (`"copy"`, `"move"`, `"link"`); the pointer is `window_x`/`window_y`.
    #[pyo3(get)]
    pub(crate) mimes: Option<Vec<String>>,
    #[pyo3(get)]
    pub(crate) actions: Option<Vec<String>>,
    /// The drag's offer: what `accept` records into and `read` reads from.
    pub(crate) offer: Option<std::sync::Arc<engine_core::DragOffer>>,
    /// `drag_over`: which of the offer's `drag_over`s this event is; `accept` only answers it.
    pub(crate) over_generation: u64,
    /// 0.5.4 (#131): `link`: the clicked span's `link` string.
    #[pyo3(get)]
    pub(crate) href: Option<String>,
    /// 0.5.6 (#161): `animation_end`: the animated property, and whether the
    /// animation ran to its end (`True`) or was replaced or stopped (`False`).
    #[pyo3(get)]
    pub(crate) property: Option<String>,
    #[pyo3(get)]
    pub(crate) finished: Option<bool>,
    /// 0.5.6 (#162): `compose_*`: the IME's cursor range inside the preedit
    /// text, in bytes, if it gave one.
    #[pyo3(get)]
    pub(crate) preedit_cursor: Option<(usize, usize)>,
    /// 0.5.6 (#165): `caret_move`: the caret's rectangle `(x, y, w, h)` in the
    /// node's coordinates, and the bytes the edit inserted, if it inserted any.
    #[pyo3(get)]
    pub(crate) caret: Option<(f64, f64, f64, f64)>,
    #[pyo3(get)]
    pub(crate) inserted: Option<(usize, usize)>,
    /// 0.6.12: `selection_change`: the chosen rows' keys, ascending, as ranges (half-open, the
    /// same set), the anchor row, and what changed it -- `"pointer"`, `"keyboard"` or `"api"`.
    /// `count` is how many rows are chosen. 0.6.13: a container's `selection` and `anchor` are
    /// its child nodes (`ranges` are still the children's indices).
    #[pyo3(get)]
    pub(crate) selection: Option<Py<PyAny>>,
    #[pyo3(get)]
    pub(crate) ranges: Option<Vec<(usize, usize)>>,
    #[pyo3(get)]
    pub(crate) anchor: Option<Py<PyAny>>,
    #[pyo3(get)]
    pub(crate) selection_source: Option<String>,
    /// 0.6.18: `reorder_start`, `reorder` and `reorder_cancel`: the row's index among the list's
    /// rows when the move began, where it goes (`reorder`), and the row itself. `reason` and
    /// `count` (how many rows the list has) are shared with other events.
    #[pyo3(get)]
    pub(crate) from_index: Option<usize>,
    #[pyo3(get)]
    pub(crate) to_index: Option<usize>,
    #[pyo3(get)]
    pub(crate) item: Option<Py<Node>>,
    /// New: `before_input`: the bytes of the text now that the edit replaces (`start..end`, equal
    /// for a pure insertion), and what made the edit: `"typing"`, `"paste"`, `"cut"`, `"delete"`,
    /// `"undo"` or `"redo"`. `text` is what it inserts, and `selection` the `(anchor, caret)`
    /// before it.
    #[pyo3(get)]
    pub(crate) start: Option<usize>,
    #[pyo3(get)]
    pub(crate) end: Option<usize>,
    #[pyo3(get)]
    pub(crate) origin: Option<String>,
    /// A secret input's `input` and `submit`: how many characters it holds (or held). The only
    /// thing an event says about the password.
    #[pyo3(get)]
    pub(crate) length: Option<usize>,
    pub(crate) stopped: bool,
    pub(crate) cancelled: bool,
    pub(crate) cancellable: bool,
}

#[pymethods]
impl Event {
    /// Ends propagation: no listener on a further ancestor runs. A no-op
    /// on an event that doesn't bubble.
    fn stop(&mut self) {
        self.stopped = true;
    }

    /// Prevents a cancelable event's default: `close_requested` leaves the
    /// window open, `key_down` on a focused text input stops the engine
    /// handling the key, and `before_input` cancels the edit. Raises
    /// `ValueError` for any other event. `cancel()` is the same call.
    fn prevent_default(&mut self) -> PyResult<()> {
        if !self.cancellable {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "`{}` can't be cancelled -- only `close_requested`, a `key_down` press and `before_input` can",
                self.event_type
            )));
        }
        self.cancelled = true;
        Ok(())
    }

    /// `drag_over`: takes the drag, for `mime` with `action` (`"copy"` by default). The last
    /// call in a `drag_over` handler stands; the window keeps it for the platform to answer the
    /// compositor with (`Window.drag_accepted`). `ValueError` for a type or action the drag does
    /// not offer, or outside a `drag_over` handler.
    #[pyo3(signature = (mime, action="copy"))]
    fn accept(&self, mime: &str, action: &str) -> PyResult<()> {
        let value =
            |e: engine_core::DndError| pyo3::exceptions::PyValueError::new_err(e.to_string());
        let action = engine_core::DropAction::parse(action).map_err(value)?;
        match (&self.offer, self.event_type.as_str()) {
            (Some(offer), "drag_over") => offer
                .accept(self.over_generation, mime, action)
                .map_err(value),
            _ => Err(value(engine_core::DndError::NotAccepting)),
        }
    }

    /// `drop`: the bytes of `mime`, or `None` if the drag did not offer it (or offered it
    /// without data). `timeout` is seconds to wait for a slow source, 0 to 30 (default 0.5).
    /// All reads of one drop together are capped at 64 MiB. `ValueError` for a bad name,
    /// timeout or an over-budget read, and on any event but `drop`.
    #[pyo3(signature = (mime, timeout=0.5))]
    fn read<'py>(
        &self,
        py: Python<'py>,
        mime: &str,
        timeout: f64,
    ) -> PyResult<Option<Bound<'py, pyo3::types::PyBytes>>> {
        let (Some(offer), "drop") = (&self.offer, self.event_type.as_str()) else {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "`read` only works on a `drop` event",
            ));
        };
        let bytes = offer
            .read(mime, timeout)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
        Ok(bytes.map(|b| pyo3::types::PyBytes::new(py, &b)))
    }

    /// The same as `prevent_default()`.
    fn cancel(&mut self) -> PyResult<()> {
        self.prevent_default()
    }

    /// Whether a listener has called `prevent_default()` (or `cancel()`) on
    /// this event -- `False` for an event that can't be.
    #[getter]
    fn default_prevented(&self) -> bool {
        self.cancelled
    }
}

impl Event {
    /// M56 (§8, §16.2): builds a real, live `Node` handle (`Event.target`,
    /// `current`, ...) from the same shared handles every `Node` a
    /// `Window` hands out carries (`node.rs`'s own module doc comment).
    /// Fallible (`Py::new`) -- the same reason every other real place
    /// this crate builds a fresh pyclass instance inside a dispatch path
    /// is fallible too.
    pub(crate) fn build_node(
        py: Python<'_>,
        id: NodeId,
        ctx: &NodeContext<'_>,
    ) -> PyResult<Py<Node>> {
        Py::new(
            py,
            Node::from(NodeState {
                id,
                tree: ctx.tree.clone(),
                handlers: ctx.handlers.clone(),
                completions: ctx.completions.clone(),
            }),
        )
    }

    /// M94: an event with only its names and node set -- every other
    /// field `None`, for the constructor to fill in what applies.
    fn blank(event_type: &str, target: Option<Py<Node>>) -> Self {
        Self {
            target,
            button: None,
            old_value: None,
            new_value: None,
            event_type: event_type.to_string(),
            current: None,
            x: None,
            y: None,
            window_x: None,
            window_y: None,
            delta_x: None,
            delta_y: None,
            key: None,
            repeat: None,
            shift: None,
            ctrl: None,
            alt: None,
            meta: None,
            text: None,
            action: None,
            value: None,
            width: None,
            height: None,
            dark: None,
            reduced_motion: None,
            high_contrast: None,
            stats: None,
            maximized: None,
            active: None,
            occluded: None,
            titlebar_inset: None,
            reason: None,
            message: None,
            seconds: None,
            scale_factor: None,
            related_target: None,
            focus_visible: None,
            side: None,
            panel: None,
            pointer_id: None,
            phase: None,
            pressure: None,
            tilt_x: None,
            tilt_y: None,
            distance: None,
            twist: None,
            tool: None,
            buttons: None,
            count: None,
            scale: None,
            scale_delta: None,
            rotation: None,
            rotation_delta: None,
            direction: None,
            output: None,
            margin: None,
            total_x: None,
            total_y: None,
            velocity_x: None,
            velocity_y: None,
            path: None,
            paths: None,
            mimes: None,
            actions: None,
            offer: None,
            over_generation: 0,
            href: None,
            property: None,
            finished: None,
            preedit_cursor: None,
            caret: None,
            inserted: None,
            selection: None,
            ranges: None,
            anchor: None,
            selection_source: None,
            from_index: None,
            to_index: None,
            item: None,
            start: None,
            end: None,
            origin: None,
            length: None,
            stopped: false,
            cancelled: false,
            cancellable: false,
        }
    }

    /// M94: a `node.on(...)` listener event aimed at `target`.
    pub(crate) fn for_node(
        py: Python<'_>,
        event_type: &str,
        target: NodeId,
        ctx: &NodeContext<'_>,
    ) -> PyResult<Self> {
        Ok(Self::blank(
            event_type,
            Some(Self::build_node(py, target, ctx)?),
        ))
    }

    /// M94: a `window.on(...)` listener event -- no node at all.
    pub(crate) fn for_window(event_type: &str) -> Self {
        Self::blank(event_type, None)
    }
}
