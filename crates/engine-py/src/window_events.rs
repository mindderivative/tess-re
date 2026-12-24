//! M94: `Window`'s M93 event surface -- `on`/`off` window listeners,
//! `set`/`get` window properties, and `simulate`, the one headless-testing
//! entry point (D9, R7). `simulate` runs node events through
//! `dispatch::process_input`, the same pipeline `App.run()` uses for real
//! input, so a simulated event reaches listeners exactly as a real one
//! would.

use std::rc::Rc;
use std::time::Duration;

use engine_core::{
    AccessNodeData, Action, InputEvent, Key, Modifiers, NodeId, NodeKind, PaintProperties,
    PointerButton, Role, ScrollDelta, TextOptions, Tree,
};
use engine_render::FontSpec;
use peniko::kurbo::Point;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use taffy::prelude::Style;
use taffy::prelude::{AvailableSpace, Size};

use crate::clock;
use crate::dispatch::{
    WindowIo, fire_focus_transition, process_input, run_completions, wants_event,
};
use crate::error::EngineError;
use crate::event::NodeContext;
use crate::listeners::{self, WindowEventType};
use crate::node::{Node, NodeState};
use crate::node_callbacks;
use crate::node_handles;
use crate::node_kind_props::{FONT_STYLE, OVERFLOW, WRAP};
use crate::node_props::parse_all;
use crate::terminal::TerminalSession;
use crate::window::PyWindow;

/// Every event `simulate` accepts, for its own error message.
const SIMULATED_EVENTS: [&str; 46] = [
    "pointer_down",
    "pointer_up",
    "pointer_move",
    "pointer_enter",
    "pointer_leave",
    "touch_start",
    "touch_move",
    "touch_end",
    "touch_cancel",
    "trackpad_pinch",
    "tablet",
    "file_hover",
    "file_hover_cancel",
    "file_drop",
    "drag_enter",
    "drag_over",
    "drag_leave",
    "drop",
    "drag_end",
    "link",
    "click",
    "secondary_click",
    "wheel",
    "key_down",
    "key_up",
    "input",
    "secret_char",
    "ime_preedit",
    "focus",
    "unfocus",
    "a11y_action",
    "resize",
    "color_scheme",
    "reduced_motion",
    "high_contrast",
    "scale_factor",
    "close_requested",
    "closed",
    "change",
    "maximized",
    "active",
    "occluded",
    "titlebar_inset",
    "gpu_lost",
    "gpu_error",
    "gpu_stalled",
];

/// `simulate`'s keyword fields, consumed one by one so anything left over
/// is reported as a mistake rather than silently ignored.
struct Fields<'py> {
    event: String,
    entries: Vec<(String, Bound<'py, PyAny>)>,
}

impl<'py> Fields<'py> {
    fn new(event: &str, fields: Option<&Bound<'py, PyDict>>) -> PyResult<Self> {
        let mut entries = Vec::new();
        if let Some(fields) = fields {
            for (name, value) in fields.iter() {
                entries.push((name.extract::<String>()?, value));
            }
        }
        Ok(Self {
            event: event.to_string(),
            entries,
        })
    }

    fn take(&mut self, name: &str) -> Option<Bound<'py, PyAny>> {
        let index = self.entries.iter().position(|(n, _)| n == name)?;
        Some(self.entries.remove(index).1)
    }

    fn typed<T: for<'a> FromPyObject<'a, 'py>>(
        &mut self,
        name: &str,
        type_name: &str,
    ) -> PyResult<Option<T>> {
        match self.take(name) {
            None => Ok(None),
            Some(value) => value.extract::<T>().map(Some).map_err(|_| {
                PyValueError::new_err(format!(
                    "simulate({:?}): `{name}` must be {type_name}",
                    self.event
                ))
            }),
        }
    }

    fn f64(&mut self, name: &str) -> PyResult<Option<f64>> {
        self.typed(name, "a number")
    }

    fn bool(&mut self, name: &str) -> PyResult<Option<bool>> {
        self.typed(name, "a bool")
    }

    fn u64(&mut self, name: &str) -> PyResult<Option<u64>> {
        self.typed(name, "a non-negative int")
    }

    fn string(&mut self, name: &str) -> PyResult<Option<String>> {
        self.typed(name, "a str")
    }

    fn required<T>(&self, name: &str, value: Option<T>) -> PyResult<T> {
        value.ok_or_else(|| {
            PyValueError::new_err(format!("simulate({:?}) needs `{name}`", self.event))
        })
    }

    fn modifiers(&mut self) -> PyResult<Modifiers> {
        Ok(Modifiers {
            shift: self.bool("shift")?.unwrap_or(false),
            ctrl: self.bool("ctrl")?.unwrap_or(false),
            alt: self.bool("alt")?.unwrap_or(false),
            meta: self.bool("meta")?.unwrap_or(false),
        })
    }

    fn done(self) -> PyResult<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        let names: Vec<&str> = self.entries.iter().map(|(n, _)| n.as_str()).collect();
        Err(PyValueError::new_err(format!(
            "simulate({:?}) got unexpected field(s): {}",
            self.event,
            names.join(", ")
        )))
    }
}

/// The engine's own narrow key for a named key, so a simulated key press
/// drives focus movement and text editing exactly as a real one does.
fn engine_key(name: &str) -> Option<Key> {
    Some(match name {
        "tab" => Key::Tab,
        "enter" => Key::Enter,
        "space" => Key::Space,
        "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "arrow_left" => Key::ArrowLeft,
        "arrow_right" => Key::ArrowRight,
        "arrow_up" => Key::ArrowUp,
        "arrow_down" => Key::ArrowDown,
        "home" => Key::Home,
        "end" => Key::End,
        "page_up" => Key::PageUp,
        "page_down" => Key::PageDown,
        "insert" => Key::Insert,
        _ => return None,
    })
}

fn pointer_button(name: Option<String>) -> PyResult<PointerButton> {
    match name.as_deref() {
        None | Some("primary") => Ok(PointerButton::Primary),
        Some("secondary") => Ok(PointerButton::Secondary),
        Some("middle") => Ok(PointerButton::Middle),
        Some("back") => Ok(PointerButton::Back),
        Some("forward") => Ok(PointerButton::Forward),
        Some(other) => Err(PyValueError::new_err(format!(
            "unknown button {other:?} -- valid buttons: primary, secondary, middle, back, forward"
        ))),
    }
}

/// Runs `body` with `modifiers` held, then restores whatever was held.
fn with_modifiers<R>(modifiers: Modifiers, body: impl FnOnce() -> R) -> R {
    let held = listeners::modifiers();
    listeners::set_modifiers(modifiers);
    let result = body();
    listeners::set_modifiers(held);
    result
}

/// A simulated pointer position in window space: the center of the part of `node` that is
/// shown (clipping ancestors cut it), or
/// `x`/`y` local to `node`, or `x`/`y` in window space when there's no
/// node.
fn pointer_point(
    tree: &Tree,
    node: Option<NodeId>,
    x: Option<f64>,
    y: Option<f64>,
    event: &str,
) -> PyResult<Point> {
    match (node, x, y) {
        (Some(id), None, None) => Ok(tree.visible_center(id)),
        (Some(id), Some(x), Some(y)) => Ok(tree.local_to_window(id, Point::new(x, y))),
        (None, Some(x), Some(y)) => Ok(Point::new(x, y)),
        _ => Err(PyValueError::new_err(format!(
            "simulate({event:?}) needs `node`, `x` and `y` (window space), or all three (local to node)"
        ))),
    }
}

/// 0.5.10 (#253): a node checked and parsed, not yet made. `Window.create` is `prepare_node` then
/// `make_node`; `Window.build` prepares a whole spec first, so a bad one makes nothing.
pub(crate) struct PreparedNode {
    node_kind: NodeKind,
    paint: PaintProperties,
    changes: Vec<crate::node_props::Change>,
    session: Option<(String, u16, u16, usize)>,
}

impl PreparedNode {
    /// Whether making it starts a process (a terminal's shell).
    pub(crate) fn spawns(&self) -> bool {
        self.session.is_some()
    }
}

impl PyWindow {
    /// Checks `kind` and `props` exactly as `create` does and parses every property, with no
    /// side effect: nothing is made, spawned or stored.
    pub(crate) fn prepare_node(
        &self,
        kind: &str,
        props: Option<&Bound<'_, PyDict>>,
        py: Python<'_>,
    ) -> PyResult<PreparedNode> {
        const KINDS: &str = "box, text, text_input, secret_input, image, path, svg, canvas, scroll_view, virtual_list, terminal";
        if !crate::defaults::KINDS.contains(&kind) {
            return Err(PyValueError::new_err(format!(
                "unknown node kind {kind:?} -- create builds: {KINDS}"
            )));
        }
        // 0.6.11 (P12): the props over the window's and the app's defaults for the kind.
        let props = self.props_with_defaults(kind, props, py)?;
        let require = |names: &[&str]| -> PyResult<()> {
            for name in names {
                if !props.contains(*name)? {
                    return Err(PyValueError::new_err(format!(
                        "create({kind:?}) needs `{name}`"
                    )));
                }
            }
            Ok(())
        };
        let mut session = None;
        let (mut cols, mut rows) = (1_u16, 1_u16);
        match kind {
            "path" => require(&["data"])?,
            "svg" => require(&["svg"])?,
            "text" => require(&["text"])?,
            "image" => require(&["rgba", "pixel_width", "pixel_height"])?,
            "canvas" => require(&["draw"])?,
            "virtual_list" => {
                require(&["item_count", "materialize"])?;
                if props.contains("item_extent")? == props.contains("size_hint")? {
                    return Err(PyValueError::new_err(
                        "create(\"virtual_list\") needs exactly one of `item_extent` or `size_hint`",
                    ));
                }
            }
            "terminal" => {
                require(&["shell", "cols", "rows"])?;
                let shell: String = props.get_item("shell")?.map_or(Ok(String::new()), |v| {
                    v.extract().map_err(|_| {
                        PyValueError::new_err("create(\"terminal\"): `shell` must be a str")
                    })
                })?;
                let scrollback: usize = match props.get_item("scrollback_lines")? {
                    Some(v) => v.extract().map_err(|_| {
                        PyValueError::new_err(
                            "create(\"terminal\"): `scrollback_lines` must be a non-negative int",
                        )
                    })?,
                    None => 1000,
                };
                props.del_item("shell")?;
                if props.contains("scrollback_lines")? {
                    props.del_item("scrollback_lines")?;
                }
                cols = props
                    .get_item("cols")?
                    .and_then(|v| v.extract().ok())
                    .unwrap_or(1);
                rows = props
                    .get_item("rows")?
                    .and_then(|v| v.extract().ok())
                    .unwrap_or(1);
                session = Some((shell, cols, rows, scrollback));
            }
            _ => {}
        }
        let (node_kind, paint) =
            crate::defaults::blank_kind(kind, cols, rows).expect("a known kind");
        let changes = parse_all(Some(&props), &node_kind, &self.handles.tree)?;
        crate::container_selection::check_created(&node_kind, &props)?;
        // 0.5.7 (#179): `placement` and `offset` need an `anchor` in this call.
        crate::node_props::check_anchor_changes(
            &self.handles.tree.borrow(),
            None,
            false,
            &changes,
        )?;
        crate::node_props::check_template_changes(&node_kind, &changes)?;
        Ok(PreparedNode {
            node_kind,
            paint,
            changes,
            session,
        })
    }

    /// Makes the node: spawns a terminal's shell, inserts it into the tree, applies the parsed
    /// properties. Only a terminal's spawn can fail here.
    pub(crate) fn make_node(&self, prepared: PreparedNode, py: Python<'_>) -> PyResult<Node> {
        let PreparedNode {
            node_kind,
            paint,
            changes,
            session,
        } = prepared;
        let draws = matches!(node_kind, NodeKind::Canvas(_));
        let session = match session {
            Some((shell, cols, rows, scrollback)) => Some(
                TerminalSession::spawn(&shell, cols, rows, scrollback)
                    .map_err(|reason| EngineError::TerminalSpawnFailed { shell, reason })?,
            ),
            None => None,
        };
        let interactive = matches!(node_kind, NodeKind::TextField(_) | NodeKind::Terminal(_));
        let id = {
            let mut tree = self.handles.tree.borrow_mut();
            let id = tree.insert(node_kind, Style::default(), paint);
            if interactive {
                tree.set_access(
                    id,
                    AccessNodeData::new(Role::TextInput).with_action(Action::Focus),
                );
            }
            // M96: freed automatically once no handle points into it
            // (`node_handles`), until it's attached somewhere.
            tree.detach_collectible(id);
            id
        };
        let node = Node::from(NodeState {
            id,
            tree: self.handles.tree.clone(),
            handlers: self.handles.handlers.clone(),
            completions: self.handles.completions.clone(),
        });
        if let Some(session) = session {
            self.handles.terminals.borrow_mut().insert(id, session);
        }
        node.apply(changes);
        // 0.4.3 M15: a scroll view starts where `create` put it, so that's
        // what its first `scroll` event's `old_value` says, not 0.
        if let Some(NodeKind::ScrollView(state)) = self
            .handles
            .tree
            .borrow_mut()
            .get_mut(id)
            .map(|n| &mut n.kind)
        {
            state.reported = state.scroll.current;
        }
        if draws {
            node_callbacks::redraw(&node.tree, &node.handlers, id, py)?;
        }
        Ok(node)
    }
}

impl PyWindow {
    /// T-051: sends request `id` for a token to whoever can answer: the layer thread for a
    /// layer surface, `winit` for an ordinary window. `false`: nobody could be asked (not
    /// Linux, the window not open, or the system has no activation).
    fn ask_activation_token(&self, id: u64, app_id: Option<String>) -> bool {
        #[cfg(target_os = "linux")]
        {
            use winit::platform::startup_notify::WindowExtStartupNotify;
            if let Some(layer) = &self.handles.layer {
                let controller = layer.controller.borrow();
                return match (controller.as_ref(), layer.id.get()) {
                    (Some(controller), Some(surface)) => {
                        controller.request_activation_token(surface, id, app_id);
                        true
                    }
                    _ => false,
                };
            }
            if let Some(window) = self.handles.os_window.borrow().as_ref()
                && window.request_activation_token().is_ok()
            {
                self.handles.activation.borrow_mut().queue_winit(id);
                return true;
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (id, app_id);
        false
    }

    /// The window's size, as layout's available space.
    fn available(&self) -> Size<AvailableSpace> {
        let (width, height) = self.handles.logical_size();
        Size {
            width: AvailableSpace::Definite(width as f32),
            height: AvailableSpace::Definite(height as f32),
        }
    }
}

/// 0.5.0 M2: the window properties `set` takes, for its error messages.
const SETTABLE: &str = "title, partial_redraw, show_damage, profile_nodes, glyph_cache, decorations, fullscreen, \
    min_width, min_height, icon, resize_border, system_menu, outline_when_inactive, titlebar_double_click, resize_cursors, undecorated_shadow, gpu_watchdog, present_mode, \
    dpi_scaling, transparent, blur_behind, click_through, x, y, always_on_top, resizable, skip_taskbar, \
touch_slop, touch_target_slop, pause_when_occluded, reduced_motion, scheme, scheme_colors, background, \
    gesture_long_press_ms, gesture_tap_ms, gesture_double_tap_ms, gesture_double_tap_px, \
    gesture_swipe_speed, gesture_swipe_px, gesture_rotate_slop, multi_click_ms, multi_click_px, \
    drag_start_px, \
    layer_viewport_margin, layer_flip_threshold, ime_offset";

/// 0.5.8 (#132): a distance in layout pixels, zero or more.
fn extract_distance(name: &str, value: &Bound<'_, PyAny>) -> PyResult<f64> {
    value
        .extract::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| {
            PyValueError::new_err(format!(
                "window property `{name}` must be a number of pixels, zero or more"
            ))
        })
}

/// 0.5.6 (#159): a window position coordinate in logical pixels.
fn extract_coordinate(name: &str, value: &Bound<'_, PyAny>) -> PyResult<f64> {
    value
        .extract::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| PyValueError::new_err(format!("window property `{name}` must be a number")))
}

/// 0.5.6 (#159): a boolean window property.
fn extract_flag(name: &str, value: &Bound<'_, PyAny>) -> PyResult<bool> {
    value
        .extract::<bool>()
        .map_err(|_| PyValueError::new_err(format!("window property `{name}` must be a bool")))
}

/// 0.5.0 M2: a window icon from `(rgba, width, height)` -- straight-alpha
/// RGBA8 bytes, `width * height * 4` of them.
fn parse_icon(value: &Bound<'_, PyAny>) -> PyResult<(Vec<u8>, u32, u32)> {
    let bad = || {
        PyValueError::new_err(
            "window property `icon` must be (rgba, width, height): RGBA8 bytes and two \
             positive ints, or None",
        )
    };
    let (rgba, width, height): (Vec<u8>, u32, u32) = value.extract().map_err(|_| bad())?;
    if width == 0 || height == 0 {
        return Err(bad());
    }
    let wanted = width as usize * height as usize * 4;
    if rgba.len() != wanted {
        return Err(PyValueError::new_err(format!(
            "window property `icon`: {width}x{height} needs {wanted} bytes of RGBA8, got {}",
            rgba.len()
        )));
    }
    Ok((rgba, width, height))
}

/// 0.5.0 M4: whether the OS draws its window controls over the content --
/// macOS's traffic lights on an undecorated window, hidden in fullscreen --
/// so the framework leaves room for them rather than drawing its own.
pub(crate) fn native_controls(handles: &crate::window::WindowHandles) -> bool {
    engine_platform::titlebar::OVERLAY_TITLEBAR
        && !handles.decorations.get()
        && !handles.fullscreen.get()
}

/// 0.5.0 M4: re-reads the open window's titlebar inset, firing
/// `titlebar_inset` if it changed.
pub(crate) fn refresh_titlebar_inset(handles: &crate::window::WindowHandles, py: Python<'_>) {
    let inset = match handles.os_window.borrow().as_deref() {
        Some(window) => engine_platform::titlebar::titlebar_inset(window),
        None => return,
    };
    listeners::update_titlebar_inset(
        &handles.window_listeners,
        py,
        &handles.titlebar_inset,
        inset,
    );
}

/// 0.5.0 M2: grows the open window to its minimum size if it's smaller --
/// found live on Wayland, where a minimum only limits what the user can
/// resize to: a window already smaller, or restored from fullscreen to a
/// smaller size, stays that size. Checked when the minimum is set and after
/// every resize. A maximized or fullscreen window is left alone -- resizing
/// it would un-maximize it.
pub(crate) fn grow_to_minimum(handles: &crate::window::WindowHandles) {
    let (min_w, min_h) = handles.min_size.get();
    let window = handles.os_window.borrow();
    let Some(window) = window.as_ref() else {
        return;
    };
    if window.is_maximized() || window.fullscreen().is_some() {
        return;
    }
    let before = window.inner_size();
    let now: winit::dpi::LogicalSize<f64> = before.to_logical(window.scale_factor());
    let Some((width, height)) = grown_size((now.width, now.height), (min_w, min_h)) else {
        return;
    };
    let applied = window.request_inner_size(winit::dpi::LogicalSize::new(width, height));
    // Applied at once (Wayland), maybe with no resize event: the loop
    // reports it, so layout and `resize` listeners follow.
    if size_changed(before, applied)
        && let Some(waker) = handles.waker.borrow().as_ref()
    {
        waker.report_size(window.id());
    }
}

/// The size to ask for so a window of `now` (logical pixels) meets `min`, or
/// `None` when it already does.
fn grown_size(now: (f64, f64), min: (f64, f64)) -> Option<(f64, f64)> {
    (now.0 < min.0 || now.1 < min.1).then(|| (now.0.max(min.0), now.1.max(min.1)))
}

/// Whether a `request_inner_size` that answered `applied` changed the window
/// from `before`. `Some` alone does not say so: `winit`'s Wayland backend
/// answers `Some(current size)` when it declines to resize (the compositor's
/// last configure was maximized, fullscreen or tiled), and reporting that as
/// a resize made [`grow_to_minimum`] run again on the `Resized` it caused,
/// every frame, for as long as the window stayed below its minimum (#169).
/// `None` means the size arrives later as a resize event.
fn size_changed(
    before: winit::dpi::PhysicalSize<u32>,
    applied: Option<winit::dpi::PhysicalSize<u32>>,
) -> bool {
    applied.is_some_and(|size| size != before)
}

#[cfg(test)]
mod grow_tests {
    use super::{grown_size, size_changed};
    use winit::dpi::PhysicalSize;

    #[test]
    fn a_window_that_meets_the_minimum_is_left_alone() {
        assert_eq!(grown_size((400.0, 300.0), (400.0, 300.0)), None);
        assert_eq!(grown_size((800.0, 600.0), (400.0, 300.0)), None);
        assert_eq!(grown_size((300.0, 200.0), (0.0, 0.0)), None);
    }

    #[test]
    fn only_the_short_edge_grows() {
        assert_eq!(
            grown_size((300.0, 200.0), (400.0, 300.0)),
            Some((400.0, 300.0))
        );
        assert_eq!(
            grown_size((500.0, 200.0), (400.0, 300.0)),
            Some((500.0, 300.0))
        );
        assert_eq!(
            grown_size((300.0, 500.0), (400.0, 300.0)),
            Some((400.0, 500.0))
        );
    }

    #[test]
    fn a_new_size_is_a_change_and_the_same_size_is_not() {
        let before = PhysicalSize::new(300, 200);
        assert!(size_changed(before, Some(PhysicalSize::new(400, 300))));
        // winit on Wayland answers the current size when it declines.
        assert!(!size_changed(before, Some(before)));
    }

    #[test]
    fn an_answer_that_comes_later_is_not_reported_now() {
        assert!(!size_changed(PhysicalSize::new(300, 200), None));
    }
}

/// 0.5.1 (#65): the stall watchdog's limit: `None` turns it off, otherwise a
/// number of seconds greater than 0.
/// 0.5.4 (#101): `present_mode`, `"vsync"` or `"low_latency"`.
fn parse_present_mode(
    name: &str,
    value: &Bound<'_, PyAny>,
) -> PyResult<engine_render::PresentChoice> {
    let bad = || {
        PyValueError::new_err(format!(
            "window property `{name}` must be \"vsync\" or \"low_latency\""
        ))
    };
    let text: String = value.extract().map_err(|_| bad())?;
    engine_render::PresentChoice::from_name(&text).ok_or_else(bad)
}

fn parse_watchdog(name: &str, value: &Bound<'_, PyAny>) -> PyResult<Option<f64>> {
    if value.is_none() {
        return Ok(None);
    }
    let bad = || {
        PyValueError::new_err(format!(
            "window property `{name}` must be a number of seconds > 0, or None"
        ))
    };
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(bad());
    }
    let seconds: f64 = value.extract().map_err(|_| bad())?;
    if seconds <= 0.0 || !seconds.is_finite() {
        return Err(bad());
    }
    Ok(Some(seconds))
}

/// 0.5.0 M2: a minimum-size edge, a non-negative number of pixels.
fn parse_min_edge(name: &str, value: &Bound<'_, PyAny>) -> PyResult<f64> {
    let bad = || PyValueError::new_err(format!("window property `{name}` must be a number >= 0"));
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(bad());
    }
    let edge: f64 = value.extract().map_err(|_| bad())?;
    if edge < 0.0 || !edge.is_finite() {
        return Err(bad());
    }
    Ok(edge)
}

#[pymethods]
impl PyWindow {
    /// The window's root node -- the box its content lives in.
    #[getter]
    pub(crate) fn root(&self) -> Node {
        Node::from(NodeState {
            id: self.handles.root,
            tree: self.handles.tree.clone(),
            handlers: self.handles.handlers.clone(),
            completions: self.handles.completions.clone(),
        })
    }

    /// M95/M96: makes a detached node of `kind` in this window's tree and
    /// applies `props` atomically, as `node.set` does -- attach it with
    /// `add_child`. A kind's required properties must be among `props`; a
    /// terminal's `shell` and `scrollback_lines` are given here only. The
    /// node is freed once no handle points into it, until it's attached.
    #[pyo3(signature = (kind, **props))]
    fn create(
        &self,
        kind: &str,
        props: Option<&Bound<'_, PyDict>>,
        py: Python<'_>,
    ) -> PyResult<Node> {
        let prepared = self.prepare_node(kind, props, py)?;
        self.make_node(prepared, py)
    }

    /// Registers `handler` for the window event `event` (`resize`,
    /// `color_scheme`, `scale_factor`, `close_requested`, `closed`),
    /// replacing any earlier one. `handler` receives an `Event`, or
    /// nothing if it takes no parameters.
    fn on(&self, event: &str, handler: Py<PyAny>, py: Python<'_>) -> PyResult<()> {
        let event = WindowEventType::parse(event)?;
        let wants = wants_event(py, &handler)?;
        self.handles
            .window_listeners
            .borrow_mut()
            .insert(event, (handler, wants));
        Ok(())
    }

    /// Removes the window's listener for `event`, if any.
    fn off(&self, event: &str) -> PyResult<()> {
        let event = WindowEventType::parse(event)?;
        self.handles.window_listeners.borrow_mut().remove(&event);
        Ok(())
    }

    /// 0.5.6 (#163): calls `fn` once, `ms` milliseconds from now, on the loop's
    /// thread. Returns a `TimerHandle` that cancels it. The window's clock
    /// runs it, so `advance(ms)` moves it; it fires on the first frame at or
    /// after its time, and an idle window sleeps until then.
    #[pyo3(signature = (ms, r#fn))]
    fn after(
        &self,
        py: Python<'_>,
        ms: f64,
        r#fn: Py<PyAny>,
    ) -> PyResult<crate::timers::TimerHandle> {
        crate::timers::schedule(
            &self.handles.timers,
            &self.handles.alarm,
            clock::now(&self.handles.tree),
            (ms, false),
            r#fn,
            py,
        )
    }

    /// 0.5.6 (#163): calls `fn` every `ms` milliseconds (at least 1) until the
    /// returned `TimerHandle` is cancelled. It keeps its own beat, so it does
    /// not drift; a tick missed because the loop was busy is skipped, not
    /// replayed. An exception in `fn` is logged and the timer goes on.
    #[pyo3(signature = (ms, r#fn))]
    fn every(
        &self,
        py: Python<'_>,
        ms: f64,
        r#fn: Py<PyAny>,
    ) -> PyResult<crate::timers::TimerHandle> {
        crate::timers::schedule(
            &self.handles.timers,
            &self.handles.alarm,
            clock::now(&self.handles.tree),
            (ms, true),
            r#fn,
            py,
        )
    }

    /// T-051: asks the system for an activation token (`xdg_activation_v1` on Wayland, a
    /// startup-notification id on X11) and calls `callback(token)` on the loop's thread
    /// when it comes, or `callback(None)` when the system has none to give (no such
    /// protocol, the window not open, or the request failed). Start the app you launch with
    /// `XDG_ACTIVATION_TOKEN` set to the token and the compositor can focus its window.
    /// Ask from the handler of the click or key that launches: the token names the last
    /// input of this app, and a compositor ignores one that is stale. `app_id` names the
    /// app being launched (a layer surface only; an ordinary window reports its own).
    #[pyo3(signature = (callback, app_id=None))]
    fn request_activation_token(
        &self,
        py: Python<'_>,
        callback: Py<PyAny>,
        app_id: Option<String>,
    ) -> PyResult<()> {
        if !callback.bind(py).is_callable() {
            return Err(PyValueError::new_err(
                "request_activation_token: callback must be callable",
            ));
        }
        let id = self.handles.activation.borrow_mut().add(callback);
        let asked = self.ask_activation_token(id, app_id);
        if !asked {
            // Nothing was asked, so nothing will answer: say `None` on the next turn.
            let callback = self.handles.activation.borrow_mut().forget(id);
            if let Some(callback) = callback {
                let partial = py
                    .import("functools")?
                    .getattr("partial")?
                    .call1((callback, py.None()))?
                    .unbind();
                self.after(py, 0.0, partial)?;
            }
        }
        Ok(())
    }

    /// The string an XDG portal takes as `parent_window`, so its dialog is shown over this
    /// window: `"x11:<xid in hex>"` on X11, `"wayland:<handle>"` on Wayland (exported with
    /// `zxdg_exporter_v2`). `None` while the window is not open, for a layer window, and where
    /// the compositor has no `xdg_foreign`. The handle is made on the first call and kept:
    /// every call gives the same string until `release_export_handle` or the window's close,
    /// which revoke it on Wayland. Call it from the thread that runs the app.
    fn export_handle(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            if self.handles.layer.is_some() {
                return None;
            }
            if let Some(kept) = self.handles.exported.borrow().as_ref() {
                return Some(kept.handle().to_string());
            }
            let window = self.handles.os_window.borrow().as_ref().cloned()?;
            let made = engine_platform::portal_tails::export_handle(&window)?;
            let handle = made.handle().to_string();
            *self.handles.exported.borrow_mut() = Some(made);
            Some(handle)
        }
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// Revokes the handle `export_handle` made (on Wayland the compositor forgets it, and a
    /// dialog that had it as a parent loses the parent); the next `export_handle` makes a new
    /// one. `True` if there was one. Nothing to do on X11 (`True` only drops the kept string).
    fn release_export_handle(&self) -> bool {
        self.handles.exported.borrow_mut().take().is_some()
    }

    /// Asks the compositor to focus and raise this window for an XDG activation `token` (a
    /// notification's `activation-token`, a second launch's `XDG_ACTIVATION_TOKEN` or
    /// `DESKTOP_STARTUP_ID`): `xdg_activation_v1.activate` on Wayland, `_NET_STARTUP_ID` and
    /// `_NET_ACTIVE_WINDOW` on X11. `True` means the request was sent; the compositor decides
    /// whether to raise the window (a stale token only marks it as wanting attention). `False`
    /// when nothing was sent: the window is not open, it is a layer window, the token is empty
    /// or over 1024 bytes, or the compositor has no `xdg_activation_v1`.
    fn activate(&self, token: &str) -> bool {
        #[cfg(target_os = "linux")]
        {
            if self.handles.layer.is_some() {
                return false;
            }
            let Some(window) = self.handles.os_window.borrow().as_ref().cloned() else {
                return false;
            };
            engine_platform::portal_tails::activate(&window, token)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = token;
            false
        }
    }

    /// TRE-REQ-021: raises one live announcement for this window through the accessibility
    /// tree, with no node of the caller's, so a screen reader reads `text`. `politeness` is
    /// `"polite"` (waits for the reader to finish) or `"assertive"` (interrupts). It works for a
    /// hidden module and for a message said twice running; removing duplicates is the caller's
    /// job. Nothing is heard unless a screen reader is connected.
    #[pyo3(signature = (text, politeness="polite"))]
    fn announce(&self, text: &str, politeness: &str) -> PyResult<()> {
        let assertive = match politeness {
            "polite" => false,
            "assertive" => true,
            other => {
                return Err(PyValueError::new_err(format!(
                    "announce: politeness must be \"polite\" or \"assertive\", not {other:?}"
                )));
            }
        };
        if text.trim().is_empty() {
            return Err(PyValueError::new_err("announce: text must not be empty"));
        }
        self.handles.tree.borrow_mut().announce(text, assertive);
        // An update follows a drawn frame: wake a running loop to draw one.
        if let Some(waker) = self.handles.waker.borrow().as_ref() {
            waker.wake();
        }
        Ok(())
    }

    /// 0.5.0 M2 (issue #28): minimizes the window -- once `App.run()` opens
    /// it, if it isn't open yet.
    fn minimize(&self) {
        match self.handles.os_window.borrow().as_ref() {
            Some(window) => window.set_minimized(true),
            None => self.handles.minimized.set(true),
        }
    }

    /// 0.5.6 (#159): centers the open window on the monitor it is on. Returns
    /// `False` when it can't: the window isn't open yet, the system doesn't
    /// say where windows are or lets the app move them (Wayland).
    fn center(&self) -> bool {
        let os_window = self.handles.os_window.borrow();
        let Some(window) = os_window.as_ref() else {
            return false;
        };
        let (Some(monitor), Ok(origin)) = (window.current_monitor(), window.outer_position())
        else {
            return false;
        };
        let (screen, size) = (monitor.size(), window.outer_size());
        let at = monitor.position();
        let target = winit::dpi::PhysicalPosition::new(
            at.x + (i64::from(screen.width) - i64::from(size.width)) as i32 / 2,
            at.y + (i64::from(screen.height) - i64::from(size.height)) as i32 / 2,
        );
        window.set_outer_position(target);
        // Moved only if the system reports the new place.
        window.outer_position().is_ok_and(|now| now != origin) || target == origin
    }

    /// 0.5.0 M2: maximizes the window -- or opens it maximized.
    fn maximize(&self) {
        match self.handles.os_window.borrow().as_ref() {
            Some(window) => window.set_maximized(true),
            None => self.handles.maximized.set(true),
        }
    }

    /// 0.5.0 M2: restores a minimized or maximized window to its normal
    /// size -- or, before `App.run()`, undoes `minimize()`/`maximize()`.
    fn restore(&self) {
        match self.handles.os_window.borrow().as_ref() {
            Some(window) => {
                if window.is_minimized() == Some(true) {
                    window.set_minimized(false);
                }
                if window.is_maximized() {
                    window.set_maximized(false);
                }
            }
            None => {
                self.handles.minimized.set(false);
                self.handles.maximized.set(false);
            }
        }
    }

    /// 0.5.0 M2: closes the window as if the user had: `close_requested`
    /// fires first, and a listener that cancels it keeps the window open.
    /// It happens on the loop's next turn, not during this call. A window
    /// that isn't open has nothing to close.
    pub(crate) fn close(&self) {
        let window = self.handles.os_window.borrow();
        if let (Some(window), Some(waker)) = (window.as_ref(), self.handles.waker.borrow().as_ref())
        {
            waker.close_window(window.id());
        }
    }

    /// 0.5.1 (#65): a test hook, not API. The frame loop destroys this
    /// window's GPU device on its next turn, which then reports itself lost,
    /// so `gpu_lost` and the end of the run can be tested end to end. Does
    /// nothing for a window that never opens.
    fn _lose_gpu(&self) {
        self.handles.lose_gpu.set(true);
    }

    /// Sets window properties: `title`, (0.4.0 M5) `partial_redraw`,
    /// (0.4.1 M8) `show_damage`, and (0.5.0 M2) `decorations`; `width`,
    /// `height`, and `scale_factor` are read-only.
    #[pyo3(signature = (**props))]
    pub(crate) fn set(&self, props: Option<&Bound<'_, PyDict>>) -> PyResult<()> {
        let mut title = None;
        let mut partial_redraw = None;
        let mut show_damage = None;
        let mut profile_nodes = None;
        let mut glyph_cache = None;
        let mut decorations = None;
        let mut fullscreen = None;
        let (mut min_width, mut min_height) = (None, None);
        let mut icon = None;
        let mut resize_border = None;
        let mut gpu_watchdog = None;
        let mut present_mode = None;
        let mut dpi_scaling = None;
        let mut transparent = None;
        let mut blur_behind = None;
        let mut click_through = None;
        let (mut x, mut y) = (None, None);
        let (mut always_on_top, mut resizable, mut skip_taskbar) = (None, None, None);
        let mut system_menu = None;
        let mut outline_when_inactive = None;
        let mut titlebar_double_click = None;
        let mut resize_cursors = None;
        let mut undecorated_shadow = None;
        let mut pause_when_occluded = None;
        let (mut touch_slop, mut touch_target_slop) = (None, None);
        let mut thresholds = Vec::new();
        let mut reduced_motion: Option<Option<bool>> = None;
        let mut scheme = None;
        let mut scheme_colors = None;
        let mut background = None;
        let (mut layer_margin, mut layer_threshold, mut ime_offset) = (None, None, None);
        if let Some(props) = props {
            for (name, value) in props.iter() {
                let name: String = name.extract()?;
                match name.as_str() {
                    "title" => {
                        title = Some(value.extract::<String>().map_err(|_| {
                            PyValueError::new_err("window property `title` must be a str")
                        })?);
                    }
                    "partial_redraw" => {
                        partial_redraw = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `partial_redraw` must be a bool")
                        })?);
                    }
                    "show_damage" => {
                        show_damage = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `show_damage` must be a bool")
                        })?);
                    }
                    "profile_nodes" => {
                        profile_nodes = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `profile_nodes` must be a bool")
                        })?);
                    }
                    "glyph_cache" => {
                        glyph_cache = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `glyph_cache` must be a bool")
                        })?);
                    }
                    "decorations" => {
                        decorations = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `decorations` must be a bool")
                        })?);
                    }
                    "fullscreen" => {
                        fullscreen = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `fullscreen` must be a bool")
                        })?);
                    }
                    "min_width" => min_width = Some(parse_min_edge(&name, &value)?),
                    "min_height" => min_height = Some(parse_min_edge(&name, &value)?),
                    "resize_border" => resize_border = Some(parse_min_edge(&name, &value)?),
                    "gpu_watchdog" => gpu_watchdog = Some(parse_watchdog(&name, &value)?),
                    "present_mode" => present_mode = Some(parse_present_mode(&name, &value)?),
                    "transparent" => {
                        transparent = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `transparent` must be a bool")
                        })?);
                    }
                    "blur_behind" => {
                        blur_behind = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `blur_behind` must be a bool")
                        })?);
                    }
                    "click_through" => {
                        click_through = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `click_through` must be a bool")
                        })?);
                    }
                    "x" => x = Some(extract_coordinate(&name, &value)?),
                    "y" => y = Some(extract_coordinate(&name, &value)?),
                    "always_on_top" => always_on_top = Some(extract_flag(&name, &value)?),
                    "resizable" => resizable = Some(extract_flag(&name, &value)?),
                    "skip_taskbar" => skip_taskbar = Some(extract_flag(&name, &value)?),
                    "dpi_scaling" => {
                        dpi_scaling = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `dpi_scaling` must be a bool")
                        })?);
                    }
                    "outline_when_inactive" => {
                        outline_when_inactive = Some(
                            value
                                .cast::<pyo3::types::PyBool>()
                                .map(|b| b.is_true())
                                .map_err(|_| {
                                    PyValueError::new_err(
                                        "window property `outline_when_inactive` must be a bool",
                                    )
                                })?,
                        );
                    }
                    "system_menu" => {
                        system_menu = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err("window property `system_menu` must be a bool")
                        })?);
                    }
                    "titlebar_double_click" => {
                        titlebar_double_click =
                            Some(crate::window_hooks::parse_double_click(&value)?);
                    }
                    "resize_cursors" => {
                        resize_cursors = Some(crate::window_hooks::ResizeCursors::parse(&value)?);
                    }
                    "undecorated_shadow" => {
                        undecorated_shadow = Some(crate::window_hooks::parse_bool(&name, &value)?);
                    }
                    "pause_when_occluded" => {
                        pause_when_occluded = Some(value.extract::<bool>().map_err(|_| {
                            PyValueError::new_err(
                                "window property `pause_when_occluded` must be a bool",
                            )
                        })?);
                    }
                    // 0.6.11: `True`/`False` overrides the OS for the engine's own
                    // animations (the scrollbar's fades, smooth scrolling, the snap
                    // settle); `None` follows the OS again.
                    "reduced_motion" => {
                        reduced_motion = Some(if value.is_none() {
                            None
                        } else {
                            Some(value.extract::<bool>().map_err(|_| {
                                PyValueError::new_err(
                                    "window property `reduced_motion` must be a bool or None",
                                )
                            })?)
                        });
                    }
                    "touch_slop" => {
                        touch_slop = Some(extract_distance(&name, &value)?);
                    }
                    "touch_target_slop" => {
                        touch_target_slop = Some(extract_distance(&name, &value)?);
                    }
                    // 0.6.12 (P6): gesture, multi-click and drag start thresholds.
                    "gesture_long_press_ms"
                    | "gesture_tap_ms"
                    | "gesture_double_tap_ms"
                    | "gesture_double_tap_px"
                    | "gesture_swipe_speed"
                    | "gesture_swipe_px"
                    | "gesture_rotate_slop"
                    | "multi_click_ms"
                    | "multi_click_px"
                    | "drag_start_px" => {
                        thresholds
                            .extend(crate::pointer_settings::Threshold::parse(&name, &value)?);
                    }
                    // 0.6.12 (P10): the placement policy a layer follows unless it sets its own;
                    // `None` is the default, 0.
                    "layer_viewport_margin" => {
                        layer_margin = Some(if value.is_none() {
                            engine_core::Edges::default()
                        } else {
                            crate::layer_policy::parse_margin("window property", &name, &value)?
                        });
                    }
                    "layer_flip_threshold" => {
                        layer_threshold = Some(if value.is_none() {
                            0.0
                        } else {
                            crate::layer_policy::parse_threshold("window property", &name, &value)?
                        });
                    }
                    // 0.6.12 (P10): shifts where the input method puts its candidate window.
                    "ime_offset" => {
                        ime_offset = Some(if value.is_none() {
                            (0.0, 0.0)
                        } else {
                            value
                                .extract::<(f64, f64)>()
                                .ok()
                                .filter(|(x, y)| {
                                    x.is_finite()
                                        && y.is_finite()
                                        && !value.is_instance_of::<pyo3::types::PyBool>()
                                })
                                .ok_or_else(|| {
                                    PyValueError::new_err(
                                        "window property `ime_offset` must be a pair of numbers (dx, dy) or None",
                                    )
                                })?
                        });
                    }
                    // 0.6.11: `None` follows the app's scheme again.
                    "scheme" => {
                        scheme = Some(if value.is_none() {
                            None
                        } else {
                            Some(crate::scheme::Setting::parse(&value, "window")?)
                        });
                    }
                    "scheme_colors" => {
                        scheme_colors = Some(crate::scheme::parse_overrides(&value)?);
                    }
                    // 0.6.11 (P5): the color every frame is cleared to; `None` is the scheme's
                    // `surface`.
                    "background" => {
                        background = Some(crate::first_present::FirstPresent::parse_background(
                            &value,
                        )?);
                    }
                    "first_present" => {
                        return Err(PyValueError::new_err(
                            "window property `first_present` can only be given when the window is \
                             made: Window(first_present=...)",
                        ));
                    }
                    "icon" => {
                        icon = Some(if value.is_none() {
                            None
                        } else {
                            Some(parse_icon(&value)?)
                        });
                    }
                    "width" | "height" | "scale_factor" | "maximized" | "minimized" | "active"
                    | "occluded" | "platform" | "titlebar_inset" | "native_controls"
                    | "transparent_active" | "scheme_resolved" | "first_presented" => {
                        return Err(PyValueError::new_err(format!(
                            "window property `{name}` is read-only -- settable: {SETTABLE}"
                        )));
                    }
                    _ => {
                        return Err(PyValueError::new_err(format!(
                            "unknown window property {name:?} -- settable: {SETTABLE}"
                        )));
                    }
                }
            }
        }
        if let Some(title) = title {
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                window.set_title(&title);
            }
            *self.handles.title.borrow_mut() = title;
            // The root's accessible name follows the title: the next frame sends it.
            self.handles.tree.borrow_mut().mark_dirty();
        }
        if let Some(color) = background {
            self.handles.first_present.set_background(color);
            // A frame already drawn was cleared to the old color.
            self.handles.tree.borrow_mut().mark_dirty();
        }
        if scheme.is_some() || scheme_colors.is_some() {
            if let Some(setting) = scheme {
                self.handles.scheme.set_own(setting);
                // An open window that has not heard of the OS appearance yet reads it now.
                if self.handles.scheme.follows_os() && !self.handles.scheme.os_dark_known() {
                    let window = self.handles.os_window.borrow().clone();
                    if window.is_some() {
                        self.handles
                            .scheme
                            .set_os_dark(engine_platform::appearance::current_dark(
                                window.as_deref(),
                            ));
                    }
                }
            }
            if let Some(overrides) = scheme_colors {
                self.handles.scheme.set_overrides(overrides);
            }
            self.handles.sync_scheme();
        }
        if let Some(on) = partial_redraw {
            // 0.5.8 (#221): a change takes or gives back the kept frame on the next
            // frame, so an idle window is woken to make it.
            if self.handles.partial_redraw.replace(on) != on {
                self.handles.tree.borrow_mut().mark_dirty();
            }
        }
        if let Some(on) = show_damage {
            self.handles.show_damage.set(on);
        }
        if let Some(on) = profile_nodes {
            self.handles.profile_nodes.set(on);
        }
        if let Some(choice) = reduced_motion {
            let mut tree = self.handles.tree.borrow_mut();
            tree.set_reduced_motion_override(choice);
            tree.mark_dirty();
        }
        if layer_margin.is_some() || layer_threshold.is_some() {
            let mut tree = self.handles.tree.borrow_mut();
            let mut defaults = tree.layer_defaults();
            defaults.viewport_margin = layer_margin.unwrap_or(defaults.viewport_margin);
            defaults.flip_threshold = layer_threshold.unwrap_or(defaults.flip_threshold);
            tree.set_layer_defaults(defaults);
        }
        if let Some(offset) = ime_offset {
            self.handles.ime_offset.set(offset);
        }
        if let Some(slop) = touch_slop {
            self.handles.touch.borrow_mut().set_slop(slop);
        }
        if let Some(slop) = touch_target_slop {
            self.handles.touch.borrow_mut().set_target_slop(slop);
        }
        self.handles.apply_thresholds(&thresholds);
        if let Some(on) = glyph_cache {
            self.handles.glyph_cache.set(on);
            // The next frame is drawn again from the cache (or not).
            self.handles.tree.borrow_mut().mark_dirty();
        }
        if let Some(on) = decorations {
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                engine_platform::titlebar::set_decorations(window, on);
            }
            self.handles.decorations.set(on);
        }
        if let Some(seconds) = gpu_watchdog {
            self.handles.gpu_watchdog.set(seconds);
        }
        if let Some(choice) = present_mode {
            self.handles.present_mode.set(choice);
        }
        if let Some(on) = transparent {
            // The OS gives a window its alpha channel when it is made.
            if self.handles.os_window.borrow().is_some() {
                return Err(PyValueError::new_err(
                    "window property `transparent` can only be set before the window opens (App.run())",
                ));
            }
            self.handles.transparent.set(on);
        }
        if let Some(on) = blur_behind {
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                window.set_blur(on);
            }
            self.handles.blur_behind.set(on);
        }
        if let Some(on) = click_through {
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                window.set_cursor_hittest(!on).map_err(|err| {
                    PyValueError::new_err(format!(
                        "window property `click_through` isn't supported here: {err}"
                    ))
                })?;
            }
            self.handles.click_through.set(on);
        }
        if x.is_some() || y.is_some() {
            let current = self.handles.position.get().unwrap_or((0.0, 0.0));
            let live = self.handles.os_window.borrow().as_ref().map(|window| {
                let scale = window.scale_factor();
                window
                    .outer_position()
                    .ok()
                    .map(|p| (f64::from(p.x) / scale, f64::from(p.y) / scale))
            });
            // Without both coordinates, the other one stays where the window is.
            let base = live.flatten().unwrap_or(current);
            let to = (x.unwrap_or(base.0), y.unwrap_or(base.1));
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                // A no-op where the system places windows (Wayland).
                window.set_outer_position(winit::dpi::LogicalPosition::new(to.0, to.1));
            }
            self.handles.position.set(Some(to));
        }
        if let Some(on) = always_on_top {
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                window.set_window_level(if on {
                    winit::window::WindowLevel::AlwaysOnTop
                } else {
                    winit::window::WindowLevel::Normal
                });
            }
            self.handles.always_on_top.set(on);
        }
        if let Some(on) = resizable {
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                window.set_resizable(on);
            }
            self.handles.resizable.set(on);
        }
        if let Some(on) = skip_taskbar {
            #[cfg(target_os = "windows")]
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                use winit::platform::windows::WindowExtWindows;
                window.set_skip_taskbar(on);
            }
            #[cfg(not(target_os = "windows"))]
            if on {
                return Err(PyValueError::new_err(
                    "window property `skip_taskbar` is only supported on Windows",
                ));
            }
            self.handles.skip_taskbar.set(on);
        }
        if let Some(on) = dpi_scaling {
            self.handles.dpi_scaling.set(on);
            self.handles.refresh_scale();
            // Layout, the frame and the input all change units.
            self.handles.tree.borrow_mut().mark_dirty();
        }
        if let Some(border) = resize_border {
            self.handles.resize_border.set(border);
        }
        if let Some(shown) = outline_when_inactive {
            self.handles
                .tree
                .borrow_mut()
                .set_outline_when_inactive(shown);
        }
        if let Some(on) = system_menu {
            self.handles.system_menu.set(on);
        }
        if let Some(action) = titlebar_double_click {
            self.handles.titlebar_double_click.set(action);
        }
        if let Some(cursors) = resize_cursors {
            self.handles.resize_cursors.set(cursors);
        }
        if let Some(on) = undecorated_shadow {
            self.handles.undecorated_shadow.set(on);
            #[cfg(target_os = "windows")]
            if let Some(window) = self.handles.os_window.borrow().as_ref() {
                use winit::platform::windows::WindowExtWindows;
                window.set_undecorated_shadow(on);
            }
        }
        if let Some(on) = pause_when_occluded {
            self.handles.pause_when_occluded.set(on);
        }
        let window = self.handles.os_window.borrow();
        if let Some(on) = fullscreen {
            if let Some(window) = window.as_ref() {
                window.set_fullscreen(on.then_some(winit::window::Fullscreen::Borderless(None)));
            }
            self.handles.fullscreen.set(on);
        }
        if min_width.is_some() || min_height.is_some() {
            let (w, h) = self.handles.min_size.get();
            let size = (min_width.unwrap_or(w), min_height.unwrap_or(h));
            self.handles.min_size.set(size);
            if let Some(window) = window.as_ref() {
                window.set_min_inner_size(
                    (size != (0.0, 0.0)).then(|| winit::dpi::LogicalSize::new(size.0, size.1)),
                );
                grow_to_minimum(&self.handles);
            }
        }
        if let Some(icon) = icon {
            if let Some(window) = window.as_ref() {
                window.set_window_icon(
                    icon.clone()
                        .and_then(|(rgba, w, h)| winit::window::Icon::from_rgba(rgba, w, h).ok()),
                );
            }
            *self.handles.icon.borrow_mut() = icon;
        }
        Ok(())
    }

    /// Reads a window property: `width`, `height`, `title`,
    /// `scale_factor` (`1.0` until `App.run()` opens the window),
    /// `dark` -- M106 (issue #18): the OS's current appearance, `True`
    /// for dark, or `None` where the platform can't say (on macOS and
    /// Windows, until `App.run()` opens the window) -- `partial_redraw`,
    /// (0.4.0) `partial_redraw_active`, or (0.4.1) `show_damage`.
    pub(crate) fn get(&self, name: &str, py: Python<'_>) -> PyResult<Py<PyAny>> {
        // 0.6.12 (P6): gesture, multi-click and drag start thresholds.
        if let Some(value) = self.handles.threshold(name) {
            return Ok(value.into_pyobject(py)?.into_any().unbind());
        }
        Ok(match name {
            "width" => self
                .handles
                .logical_size()
                .0
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "height" => self
                .handles
                .logical_size()
                .1
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "title" => self
                .handles
                .title
                .borrow()
                .clone()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "partial_redraw" => self
                .handles
                .partial_redraw
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            // 0.4.0 M6: whether the open window really redraws only what
            // changed -- the setting, and a surface that allows it; `None`
            // until `App.run()` opens the window.
            // 0.5.0 M2: the open window's own answer, else the setting.
            // 0.5.0 M2: the open window's own answer, else the last known
            // state -- or, before `App.run()`, what it opens as.
            "maximized" => {
                let window = self.handles.os_window.borrow();
                window
                    .as_ref()
                    .map_or(self.handles.maximized.get(), |w| w.is_maximized())
                    .into_pyobject(py)?
                    .to_owned()
                    .into_any()
                    .unbind()
            }
            "minimized" => {
                let window = self.handles.os_window.borrow();
                window
                    .as_ref()
                    .and_then(|w| w.is_minimized())
                    .unwrap_or(self.handles.minimized.get())
                    .into_pyobject(py)?
                    .to_owned()
                    .into_any()
                    .unbind()
            }
            "active" => {
                let window = self.handles.os_window.borrow();
                window
                    .as_ref()
                    .map_or(self.handles.active.get(), |w| w.has_focus())
                    .into_pyobject(py)?
                    .to_owned()
                    .into_any()
                    .unbind()
            }
            "fullscreen" => {
                let window = self.handles.os_window.borrow();
                window
                    .as_ref()
                    .map_or(self.handles.fullscreen.get(), |w| w.fullscreen().is_some())
                    .into_pyobject(py)?
                    .to_owned()
                    .into_any()
                    .unbind()
            }
            "min_width" => self
                .handles
                .min_size
                .get()
                .0
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            // 0.5.10 (#246): hidden from view as the OS reports it (X11, macOS), or minimized.
            "occluded" => (self.handles.occluded.get()
                || self
                    .handles
                    .os_window
                    .borrow()
                    .as_ref()
                    .and_then(|w| w.is_minimized())
                    .unwrap_or(self.handles.minimized.get()))
            .into_pyobject(py)?
            .to_owned()
            .into_any()
            .unbind(),
            "pause_when_occluded" => self
                .handles
                .pause_when_occluded
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "outline_when_inactive" => self
                .handles
                .tree
                .borrow()
                .outline_when_inactive()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "system_menu" => self
                .handles
                .system_menu
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "titlebar_double_click" => {
                match crate::window_hooks::double_click_name(
                    self.handles.titlebar_double_click.get(),
                ) {
                    Some(name) => name.into_pyobject(py)?.into_any().unbind(),
                    None => py.None(),
                }
            }
            "resize_cursors" => self
                .handles
                .resize_cursors
                .get()
                .into_py_dict(py)?
                .into_any()
                .unbind(),
            "undecorated_shadow" => self
                .handles
                .undecorated_shadow
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "resize_border" => self
                .handles
                .resize_border
                .get()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "gpu_watchdog" => self
                .handles
                .gpu_watchdog
                .get()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "dpi_scaling" => self
                .handles
                .dpi_scaling
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "transparent" => self
                .handles
                .transparent
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "transparent_active" => self
                .handles
                .transparent_active
                .get()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "first_present" => self.handles.first_present.mode().to_py(py)?,
            "first_presented" => self
                .handles
                .first_present
                .presented()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "background" => match self.handles.first_present.background() {
                Some(color) => crate::node_props::color_to_py(color, py)?,
                None => py.None(),
            },
            "x" | "y" => {
                // The window's own position once it is open (None where the
                // system doesn't say, as on Wayland); before that, what was set.
                let scale_position = |window: &winit::window::Window| {
                    let scale = window.scale_factor();
                    window
                        .outer_position()
                        .ok()
                        .map(|p| (f64::from(p.x) / scale, f64::from(p.y) / scale))
                };
                let position = match self.handles.os_window.borrow().as_ref() {
                    Some(window) => scale_position(window),
                    None => self.handles.position.get(),
                };
                position
                    .map(|p| if name == "x" { p.0 } else { p.1 })
                    .into_pyobject(py)?
                    .into_any()
                    .unbind()
            }
            "always_on_top" => self
                .handles
                .always_on_top
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "resizable" => self
                .handles
                .resizable
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "skip_taskbar" => self
                .handles
                .skip_taskbar
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "click_through" => self
                .handles
                .click_through
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "blur_behind" => self
                .handles
                .blur_behind
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "present_mode" => self
                .handles
                .present_mode
                .get()
                .name()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "min_height" => self
                .handles
                .min_size
                .get()
                .1
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "platform" => {
                let window = self.handles.os_window.borrow();
                engine_platform::platform_name(window.as_deref())
                    .into_pyobject(py)?
                    .into_any()
                    .unbind()
            }
            // On macOS `winit` keeps an undecorated window decorated, under
            // an overlay title bar, so the setting answers there.
            "decorations" => self
                .handles
                .os_window
                .borrow()
                .as_ref()
                .filter(|_| !engine_platform::titlebar::OVERLAY_TITLEBAR)
                .map_or(self.handles.decorations.get(), |window| {
                    window.is_decorated()
                })
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            // 0.5.0 M4: the open window's own answer, else the last known.
            "titlebar_inset" => {
                let window = self.handles.os_window.borrow();
                window
                    .as_deref()
                    .map_or(
                        self.handles.titlebar_inset.get(),
                        engine_platform::titlebar::titlebar_inset,
                    )
                    .into_pyobject(py)?
                    .into_any()
                    .unbind()
            }
            "native_controls" => native_controls(&self.handles)
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "show_damage" => self
                .handles
                .show_damage
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "touch_slop" => self
                .handles
                .touch
                .borrow()
                .slop()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "layer_viewport_margin" => crate::layer_policy::margin_tuple(
                self.handles.tree.borrow().layer_defaults().viewport_margin,
            )
            .into_pyobject(py)?
            .into_any()
            .unbind(),
            "layer_flip_threshold" => self
                .handles
                .tree
                .borrow()
                .layer_defaults()
                .flip_threshold
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "ime_offset" => self
                .handles
                .ime_offset
                .get()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "touch_target_slop" => self
                .handles
                .touch
                .borrow()
                .target_slop()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "glyph_cache" => self
                .handles
                .glyph_cache
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "profile_nodes" => self
                .handles
                .profile_nodes
                .get()
                .into_pyobject(py)?
                .to_owned()
                .into_any()
                .unbind(),
            "partial_redraw_active" => self
                .handles
                .surface_partial
                .get()
                .map(|allowed| allowed && self.handles.partial_redraw.get())
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "scale_factor" => match &self.handles.layer {
                // A layer surface has no `winit` window: its scale is the compositor's.
                Some(layer) => layer.scale.get(),
                None => self
                    .handles
                    .os_window
                    .borrow()
                    .as_ref()
                    .map_or(1.0, |window| window.scale_factor()),
            }
            .into_pyobject(py)?
            .into_any()
            .unbind(),
            "scheme" => self
                .handles
                .scheme
                .setting()
                .name()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "scheme_resolved" => self
                .handles
                .scheme
                .resolved()
                .name()
                .into_pyobject(py)?
                .into_any()
                .unbind(),
            "scheme_colors" => crate::scheme::colors_to_py(&self.handles.scheme.colors(), py)?,
            "dark" => {
                let window = self.handles.os_window.borrow().clone();
                engine_platform::appearance::current_dark(window.as_deref())
                    .into_pyobject(py)?
                    .into_any()
                    .unbind()
            }
            // The window's own say if it has one, else what the OS reports.
            "reduced_motion" => {
                let window = self.handles.os_window.borrow().clone();
                let own = self.handles.tree.borrow().reduced_motion_override();
                own.or_else(|| {
                    engine_platform::appearance::current_reduced_motion(window.as_deref())
                })
                .into_pyobject(py)?
                .into_any()
                .unbind()
            }
            "high_contrast" => {
                let window = self.handles.os_window.borrow().clone();
                engine_platform::appearance::current_high_contrast(window.as_deref())
                    .into_pyobject(py)?
                    .into_any()
                    .unbind()
            }
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unknown window property {name:?} -- valid: width, height, title, \
                     scale_factor, dark, reduced_motion, high_contrast, partial_redraw, partial_redraw_active, show_damage, profile_nodes, glyph_cache, \
                     decorations, maximized, minimized, active, occluded, fullscreen, min_width, \
                     min_height, platform, resize_border, system_menu, outline_when_inactive, titlebar_double_click, resize_cursors, undecorated_shadow, titlebar_inset, \
                     native_controls, gpu_watchdog, present_mode, dpi_scaling, transparent, \
                     transparent_active, blur_behind, click_through, x, y, always_on_top, resizable, \
                     skip_taskbar, touch_slop, touch_target_slop, pause_when_occluded, scheme, scheme_resolved, scheme_colors, first_present, first_presented, background, \
                     layer_viewport_margin, layer_flip_threshold, ime_offset, {}",
                    crate::pointer_settings::NAMES
                )));
            }
        })
    }

    /// M96: the size `text` takes, as `(width, height)`, laid out exactly
    /// as a text node with these properties paints it -- wrapped within
    /// `max_width` when given, cut to `max_lines`. For sizing a widget by hand: the numbers
    /// are exact, and an unsized text node is this width plus 2 px (`FIT_CONTENT_SLACK`).
    /// `font_features` and `font_variations` are as on a text node.
    #[pyo3(signature = (
        text, font_family="Roboto", font_size=16.0, font_weight=400.0, font_style="normal",
        letter_spacing=0.0, line_height=None, max_width=None, wrap="word", max_lines=None,
        overflow="clip", font_features=None, font_variations=None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn measure_text(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: f32,
        font_style: &str,
        letter_spacing: f32,
        line_height: Option<f32>,
        max_width: Option<f32>,
        wrap: &str,
        max_lines: Option<usize>,
        overflow: &str,
        font_features: Option<&Bound<'_, PyAny>>,
        font_variations: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<(f64, f64)> {
        let word = |table: &[(&str, bool)], name: &str, value: &str| {
            crate::node_layout::lookup(table, value).map_err(|expected| {
                PyValueError::new_err(format!("measure_text: `{name}` must be {expected}"))
            })
        };
        let mut font_settings = engine_core::FontSettings::default();
        if let Some(features) = font_features {
            font_settings.set_features(crate::node_kind_props::parse_font_features(
                features,
                "font_features",
            )?);
        }
        if let Some(variations) = font_variations {
            font_settings.set_variations(crate::node_kind_props::parse_font_variations(
                variations,
                "font_variations",
            )?);
        }
        let options = TextOptions {
            italic: word(&FONT_STYLE, "font_style", font_style)?,
            letter_spacing,
            wrap: word(&WRAP, "wrap", wrap)?,
            max_lines: max_lines.filter(|n| *n > 0),
            ellipsis: word(&OVERFLOW, "overflow", overflow)?,
            font_settings,
            ..Default::default()
        };
        if !(font_size > 0.0 && font_size.is_finite()) {
            return Err(PyValueError::new_err(
                "measure_text: `font_size` must be a positive number",
            ));
        }
        let font = FontSpec {
            family: font_family,
            weight: font_weight,
            size: font_size,
            line_height,
            options: &options,
        };
        let (width, height) = crate::shaper::with(|shaper| shaper.measure(text, &font, max_width));
        Ok((f64::from(width), f64::from(height)))
    }

    /// M96 (R7): moves time forward by exactly `ms` milliseconds, then runs
    /// animations, their `on_complete` callbacks, and layout at the new
    /// time -- deterministic headless time for tests, where `App.run()`
    /// renders no frames. The first call pins this window's clock at the
    /// real current time; `App.run()` returns it to the real clock.
    fn advance(&self, ms: f64, py: Python<'_>) -> PyResult<()> {
        if !(ms.is_finite() && ms >= 0.0) {
            return Err(PyValueError::new_err(format!(
                "advance(ms): ms must be a non-negative number, got {ms}"
            )));
        }
        node_handles::reclaim();
        let (tree, root, handlers) = (
            self.handles.tree.clone(),
            self.handles.root,
            self.handles.handlers.clone(),
        );
        // 0.5.6 (#163): timers fire at their own times within the span, in
        // order, so `advance(1000)` with an `every(100)` runs it ten times.
        let target = clock::now(&tree) + Duration::from_secs_f64(ms / 1000.0);
        let mut fired = 0u32;
        loop {
            let next = self.handles.timers.borrow().next_due();
            let Some(due) = next.filter(|due| *due <= target) else {
                break;
            };
            let here = clock::now(&tree);
            clock::advance(&tree, due.saturating_duration_since(here));
            crate::timers::run_due(&self.handles.timers, clock::now(&tree), py);
            fired += 1;
            if fired >= 1_000_000 {
                tracing::warn!("advance: stopped after a million timer runs");
                break;
            }
        }
        let now = clock::advance(&tree, target.saturating_duration_since(clock::now(&tree)));
        let (_, mut completed) = tree.borrow_mut().tick_all(now);
        if let Some(layer) = &self.handles.layer {
            layer.tick_margins(now, &mut completed);
        }
        crate::caret::update_blink(&tree, now, &self.handles.alarm);
        crate::secret_props::tick(
            &tree,
            &handlers,
            &self.handles.completions,
            &self.handles.alarm,
            now,
            py,
        );
        let ctx = NodeContext {
            tree: &tree,
            handlers: &handlers,
            completions: &self.handles.completions,
        };
        run_completions(&ctx, completed, py);
        // 0.5.4 (#113): time passing can make a held touch a long press.
        crate::touch::poll(
            &ctx,
            &WindowIo {
                dock: &self.handles.dock,
                listeners: &self.handles.window_listeners,
                terminals: &self.handles.terminals,
                window: &self.handles,
            },
            root,
            now,
            py,
        );
        // 0.6.12 (UXREQ-007): hover and the dock target follow an edge auto-scroll step.
        crate::dispatch::follow_edge_scroll(
            &ctx,
            &WindowIo {
                dock: &self.handles.dock,
                listeners: &self.handles.window_listeners,
                terminals: &self.handles.terminals,
                window: &self.handles,
            },
            root,
            py,
        );
        node_callbacks::layout(
            &tree,
            root,
            self.available(),
            &handlers,
            &self.handles.completions,
            py,
        );
        listeners::fire_layout_changes(&ctx, py);
        listeners::fire_scroll_changes(&ctx, py);
        crate::list_selection::fire_changes(&ctx, py);
        crate::reorder::fire(&ctx, py);
        Ok(())
    }

    /// 0.5.4 (#116): what this window's frames cost, as a dict: `frames`
    /// (drawn since the window opened), `skipped` (passes that found nothing to
    /// draw), `last` (the last frame's stages, redraw and node count, or
    /// `None`) and `recent` (the last 240 frames: `fps`, `total_ms` and `cpu_ms`
    /// as `mean`/`p95`/`max`, `stage_ms` per stage, and how many `redraws` were
    /// `nothing`, `full` or `partial`). `reset=True` clears the history after
    /// reading it. Nothing is drawn, so nothing is recorded, before
    /// `App.run()` opens the window.
    #[pyo3(signature = (reset=false))]
    fn frame_stats<'py>(&self, py: Python<'py>, reset: bool) -> PyResult<Bound<'py, PyDict>> {
        let mut stats = crate::frame_stats::lock(&self.handles.frame_stats);
        let dict = crate::frame_stats::stats_dict(py, &stats)?;
        if let Some((frame, profile)) = stats.profile() {
            dict.set_item(
                "profile",
                crate::frame_stats::profile_dict(py, &self.handles, *frame, profile)?,
            )?;
        }
        if reset {
            stats.reset();
        }
        Ok(dict)
    }

    /// 0.5.4 (#135): a handle any thread can use to read this window's frame
    /// statistics (`handle.read()`, the dict `frame_stats()` returns) without
    /// waiting for the event loop. Make it on the loop's thread, then pass it
    /// on.
    fn stats_handle(&self) -> crate::frame_stats::StatsHandle {
        crate::frame_stats::StatsHandle::new(self.handles.frame_stats.clone())
    }

    /// 0.5.4 (#135): writes every frame this window draws from now on to `path`
    /// as a Chrome / Perfetto trace (open it at ui.perfetto.dev or
    /// `chrome://tracing`): a slice for each frame with its stages (tick,
    /// layout, prepare, acquire, draw, present) inside, and the GPU's time on a
    /// second track once the adapter has read it back. Raises `OSError` if
    /// the file can't be created and `ValueError` if a trace is already
    /// running. `stop_trace()` closes it.
    fn start_trace(&self, path: &str) -> PyResult<()> {
        let file = std::fs::File::create(path)?;
        let started = crate::frame_stats::lock(&self.handles.frame_stats)
            .start_trace(Box::new(std::io::BufWriter::new(file)))?;
        if !started {
            return Err(PyValueError::new_err(
                "a trace is already running -- stop_trace() first",
            ));
        }
        Ok(())
    }

    /// Closes the trace `start_trace` opened and returns how many frames it
    /// holds; `0` if none is running. Raises `OSError` if writing to the file
    /// failed (the trace stopped when it did).
    fn stop_trace(&self) -> PyResult<u64> {
        Ok(crate::frame_stats::lock(&self.handles.frame_stats).stop_trace()?)
    }

    /// The type and action the app last accepted for the typed drag over this window, as
    /// `(mime, action)`, or `None`: nothing accepted yet, or no drag. Set by `event.accept(...)`
    /// in a `drag_over` handler and cleared by every new `drag_over`, a `drag_leave` and a new
    /// `drag_enter`; it survives a `drop`. This is the answer a platform layer sends to the
    /// compositor; nothing sends it yet.
    /// Always `True`: a layer shown after a modal one gets presses as well as
    /// every other input. An older engine has no such attribute.
    #[getter]
    fn modal_passes_upper_layers(&self) -> bool {
        true
    }

    #[getter]
    fn drag_accepted(&self) -> Option<(String, &'static str)> {
        self.handles.drag.borrow().accepted()
    }

    /// Delivers a synthetic `event` exactly as real input would -- for
    /// headless tests. Pointer events aim at `node`'s center, at `x`/`y`
    /// local to `node`, or at window-space `x`/`y`; `shift`/`ctrl`/`alt`/
    /// `meta` hold modifiers for the event. See the Window API reference
    /// for each event's fields.
    #[pyo3(signature = (event, node=None, **fields))]
    fn simulate(
        &self,
        event: &str,
        node: Option<PyRef<'_, Node>>,
        fields: Option<&Bound<'_, PyDict>>,
        py: Python<'_>,
    ) -> PyResult<()> {
        let (tree, root, handlers) = (
            self.handles.tree.clone(),
            self.handles.root,
            self.handles.handlers.clone(),
        );
        let node_id = match &node {
            Some(node) if !Rc::ptr_eq(&node.tree, &tree) => {
                return Err(EngineError::ForeignNode.into());
            }
            Some(node) => Some(node.id),
            None => None,
        };
        node_callbacks::layout(
            &tree,
            root,
            self.available(),
            &handlers,
            &self.handles.completions,
            py,
        );
        // 0.6.13: a multiline input's scrollbar is sized from its shaped text, which a frame
        // measures; a headless window has had none, so the event finds it measured.
        crate::shaper::with(|shaper| crate::text_interaction::measure_bars(&tree, shaper));
        let ctx = NodeContext {
            tree: &tree,
            handlers: &handlers,
            completions: &self.handles.completions,
        };
        let io = WindowIo {
            dock: &self.handles.dock,
            listeners: &self.handles.window_listeners,
            terminals: &self.handles.terminals,
            window: &self.handles,
        };
        let mut f = Fields::new(event, fields)?;
        let need_node = |f: &Fields<'_>| -> PyResult<NodeId> {
            node_id.ok_or_else(|| {
                PyValueError::new_err(format!("simulate({:?}) needs `node`", f.event))
            })
        };

        match event {
            "pointer_down" | "pointer_up" | "pointer_move" | "pointer_enter" | "click"
            | "secondary_click" | "wheel" => {
                let modifiers = f.modifiers()?;
                let (x, y) = (f.f64("x")?, f.f64("y")?);
                let position = pointer_point(&tree.borrow(), node_id, x, y, event)?;
                let inputs = match event {
                    "pointer_down" => vec![InputEvent::PointerPressed {
                        position,
                        button: pointer_button(f.string("button")?)?,
                    }],
                    "pointer_up" => vec![InputEvent::PointerReleased {
                        position,
                        button: pointer_button(f.string("button")?)?,
                    }],
                    "pointer_move" | "pointer_enter" => vec![InputEvent::PointerMoved { position }],
                    "wheel" => {
                        // `wheel`'s own sign: positive `delta_y` scrolls down.
                        let dx = f.f64("delta_x")?.unwrap_or(0.0);
                        let dy = f.f64("delta_y")?.unwrap_or(0.0);
                        vec![InputEvent::Scroll {
                            delta: ScrollDelta::Pixels(-dx, -dy),
                            position,
                        }]
                    }
                    _ => {
                        let button = if event == "click" {
                            PointerButton::Primary
                        } else {
                            PointerButton::Secondary
                        };
                        vec![
                            InputEvent::PointerPressed { position, button },
                            InputEvent::PointerReleased { position, button },
                        ]
                    }
                };
                f.done()?;
                with_modifiers(modifiers, || {
                    for input in &inputs {
                        process_input(&ctx, &io, root, input, py);
                        // 0.5.4 (review): text selection, links and Shift+Up/Down,
                        // which need a text renderer; a headless one stands in.
                        crate::text_interaction::process_simulated(&self.handles, input, py);
                    }
                });
            }
            // 0.5.4 (#113): a finger. `id` tells fingers apart (default 0).
            "touch_start" | "touch_move" | "touch_end" | "touch_cancel" => {
                let (x, y) = (f.f64("x")?, f.f64("y")?);
                let position = pointer_point(&tree.borrow(), node_id, x, y, event)?;
                let id = f.u64("id")?.unwrap_or(0);
                f.done()?;
                let phase = match event {
                    "touch_start" => engine_core::TouchPhase::Started,
                    "touch_move" => engine_core::TouchPhase::Moved,
                    "touch_end" => engine_core::TouchPhase::Ended,
                    _ => engine_core::TouchPhase::Cancelled,
                };
                let input = InputEvent::Touch {
                    id,
                    phase,
                    position,
                };
                process_input(&ctx, &io, root, &input, py);
                // The pointer events the finger stood in for reach text too.
                crate::text_interaction::process_simulated(&self.handles, &input, py);
            }
            // 0.5.4 (#113): a trackpad pinch (what macOS reports), `delta` a
            // magnification step and `phase` `"started"`, `"moved"`, `"ended"`
            // or `"cancelled"` (default `"moved"`).
            "trackpad_pinch" => {
                let (x, y) = (f.f64("x")?, f.f64("y")?);
                let position = pointer_point(&tree.borrow(), node_id, x, y, event)?;
                let delta = f.f64("delta")?.unwrap_or(0.0);
                let phase = match f.string("phase")?.as_deref().unwrap_or("moved") {
                    "started" => engine_core::TouchPhase::Started,
                    "moved" => engine_core::TouchPhase::Moved,
                    "ended" => engine_core::TouchPhase::Ended,
                    "cancelled" => engine_core::TouchPhase::Cancelled,
                    other => {
                        return Err(PyValueError::new_err(format!(
                            "`trackpad_pinch` `phase` must be \"started\", \"moved\", \"ended\" or \"cancelled\", got {other:?}"
                        )));
                    }
                };
                f.done()?;
                process_input(
                    &ctx,
                    &io,
                    root,
                    &InputEvent::TrackpadPinch {
                        delta,
                        phase,
                        position,
                    },
                    py,
                );
            }
            // New: a tablet tool's report. `phase` is required; `tool` defaults to `"pen"`; the
            // rest default to 0 (`buttons` to none, `tip` is the engine's to set from the phase).
            "tablet" => {
                let (x, y) = (f.f64("x")?, f.f64("y")?);
                let position = pointer_point(&tree.borrow(), node_id, x, y, event)?;
                let bad =
                    |what: String| PyValueError::new_err(format!("simulate(\"tablet\"): {what}"));
                let phase = f.string("phase")?;
                let phase = f.required("phase", phase)?;
                let phase = engine_core::TabletPhase::parse(&phase).ok_or_else(|| {
                    let valid: Vec<&str> = engine_core::TabletPhase::ALL
                        .iter()
                        .map(|p| p.name())
                        .collect();
                    bad(format!(
                        "`phase` must be one of {}, got {phase:?}",
                        valid.join(", ")
                    ))
                })?;
                let tool = f.string("tool")?.unwrap_or_else(|| "pen".to_string());
                let tool = engine_core::TabletTool::parse(&tool).ok_or_else(|| {
                    let valid: Vec<&str> = engine_core::TabletTool::ALL
                        .iter()
                        .map(|t| t.name())
                        .collect();
                    bad(format!(
                        "`tool` must be one of {}, got {tool:?}",
                        valid.join(", ")
                    ))
                })?;
                let mut ranged = |name: &str, low: f64, high: f64| -> PyResult<f64> {
                    match f.f64(name)? {
                        None => Ok(0.0),
                        Some(v) if v.is_finite() && (low..=high).contains(&v) => Ok(v),
                        Some(v) => Err(bad(format!("`{name}` must be {low} to {high}, got {v}"))),
                    }
                };
                let pressure = ranged("pressure", 0.0, 1.0)?;
                let tilt_x = ranged("tilt_x", -90.0, 90.0)?;
                let tilt_y = ranged("tilt_y", -90.0, 90.0)?;
                let distance = ranged("distance", 0.0, 1.0)?;
                let twist = ranged("twist", 0.0, 360.0)?;
                if twist >= 360.0 {
                    return Err(bad(format!(
                        "`twist` must be 0 or more and under 360, got {twist}"
                    )));
                }
                let names: Option<Vec<String>> =
                    f.typed("buttons", "a list of \"tip\", \"barrel\" or \"barrel2\"")?;
                let mut buttons = engine_core::TabletButtons::NONE;
                for name in names.unwrap_or_default() {
                    let button = engine_core::TabletButtons::from_name(&name).ok_or_else(|| {
                        bad(format!(
                            "`buttons` holds \"tip\", \"barrel\" or \"barrel2\", got {name:?}"
                        ))
                    })?;
                    buttons = buttons.with(button);
                }
                let modifiers = f.modifiers()?;
                f.done()?;
                let input = InputEvent::Tablet {
                    position,
                    pressure,
                    tilt_x,
                    tilt_y,
                    distance,
                    twist,
                    tool,
                    buttons,
                    phase,
                };
                with_modifiers(modifiers, || process_input(&ctx, &io, root, &input, py));
            }
            // New: a drag this window started with `start_drag` ended; `action` is the
            // `drag_end`'s: "copy", "move" or "none".
            "drag_end" => {
                let name = f.string("action")?;
                f.done()?;
                let action = match name.as_deref() {
                    Some("copy") => Some(engine_core::DropAction::Copy),
                    Some("move") => Some(engine_core::DropAction::Move),
                    Some("none") => None,
                    _ => {
                        return Err(PyValueError::new_err(
                            "simulate(\"drag_end\") needs `action`: \"copy\", \"move\" or \"none\"",
                        ));
                    }
                };
                process_input(&ctx, &io, root, &InputEvent::DragEnded { action }, py);
            }
            // 0.5.4 (#114): files dragged from the OS. `paths` is a list of
            // paths (or `path` for one), aimed like a pointer event.
            "file_hover" | "file_drop" => {
                let (x, y) = (f.f64("x")?, f.f64("y")?);
                let position = pointer_point(&tree.borrow(), node_id, x, y, event)?;
                let mut paths: Vec<std::path::PathBuf> = match f.take("paths") {
                    Some(paths) => paths.extract().map_err(|_| {
                        PyValueError::new_err(format!(
                            "simulate({event:?}): `paths` must be a list of str paths"
                        ))
                    })?,
                    None => Vec::new(),
                };
                if let Some(path) = f.string("path")? {
                    paths.push(path.into());
                }
                if paths.is_empty() {
                    return Err(PyValueError::new_err(format!(
                        "simulate({event:?}) needs `paths` or `path`"
                    )));
                }
                f.done()?;
                for path in paths {
                    let input = if event == "file_hover" {
                        InputEvent::FileHovered { path, position }
                    } else {
                        InputEvent::FileDropped { path, position }
                    };
                    process_input(&ctx, &io, root, &input, py);
                }
                crate::files::flush(&ctx, &io, root, py);
            }
            // New: a typed drag from another app: `mimes`, `data` ({mime: bytes}), `actions`,
            // and `position` (window coordinates; or `node`/`x`/`y` like a pointer event).
            "drag_enter" | "drag_over" | "drag_leave" | "drop" => {
                let bad = |e: engine_core::DndError| {
                    PyValueError::new_err(format!("simulate({event:?}): {e}"))
                };
                let mimes: Option<Vec<String>> = f.typed("mimes", "a list of str MIME types")?;
                let actions: Option<Vec<String>> =
                    f.typed("actions", "a list of \"copy\", \"move\" or \"link\"")?;
                let mut data: Vec<(String, Vec<u8>)> = Vec::new();
                if let Some(raw) = f.take("data") {
                    let wrong = || {
                        PyValueError::new_err(format!(
                            "simulate({event:?}): `data` must be a dict of MIME str -> bytes"
                        ))
                    };
                    let dict = raw.cast::<PyDict>().map_err(|_| wrong())?;
                    for (key, value) in dict.iter() {
                        let key: String = key.extract().map_err(|_| wrong())?;
                        let bytes = value.cast::<pyo3::types::PyBytes>().map_err(|_| wrong())?;
                        data.push((key, bytes.as_bytes().to_vec()));
                    }
                }
                let position: Option<(f64, f64)> =
                    f.typed("position", "an (x, y) tuple of numbers")?;
                let (x, y) = (f.f64("x")?, f.f64("y")?);
                let at = match position {
                    Some((px, py_)) if x.is_none() && y.is_none() && node_id.is_none() => {
                        Point::new(px, py_)
                    }
                    Some(_) => {
                        return Err(PyValueError::new_err(format!(
                            "simulate({event:?}): give `position` alone, or `node`/`x`/`y`"
                        )));
                    }
                    None if event == "drag_leave" && x.is_none() && node_id.is_none() => {
                        Point::ZERO
                    }
                    None => pointer_point(&tree.borrow(), node_id, x, y, event)?,
                };
                f.done()?;
                let phase = match event {
                    "drag_enter" => crate::dnd::Phase::Enter,
                    "drag_over" => crate::dnd::Phase::Over,
                    "drag_leave" => crate::dnd::Phase::Leave,
                    _ => crate::dnd::Phase::Drop,
                };
                let in_progress = self.handles.drag.borrow().in_progress();
                let describes = mimes.is_some() || !data.is_empty() || actions.is_some();
                let offer = if describes {
                    if in_progress || phase == crate::dnd::Phase::Leave {
                        return Err(PyValueError::new_err(format!(
                            "simulate({event:?}): `mimes`, `data` and `actions` start a drag, and one is already in progress (or this ends one) -- send them with `drag_enter` only"
                        )));
                    }
                    let actions = match actions {
                        None => vec![engine_core::DropAction::Copy],
                        Some(names) => names
                            .iter()
                            .map(|n| engine_core::DropAction::parse(n))
                            .collect::<Result<_, _>>()
                            .map_err(bad)?,
                    };
                    let offer =
                        engine_core::DragOffer::new(mimes.unwrap_or_default(), actions, data)
                            .map_err(bad)?;
                    Some(std::sync::Arc::new(offer))
                } else if in_progress || phase == crate::dnd::Phase::Leave {
                    None
                } else {
                    return Err(PyValueError::new_err(format!(
                        "simulate({event:?}) needs `mimes` or `data` to start a drag (or a `drag_enter` before it)"
                    )));
                };
                crate::dnd::run(&ctx, &io, root, py, phase, offer, at);
            }
            "file_hover_cancel" => {
                f.done()?;
                process_input(&ctx, &io, root, &InputEvent::FileHoverCancelled, py);
                crate::files::flush(&ctx, &io, root, py);
            }
            "pointer_leave" => {
                f.done()?;
                process_input(&ctx, &io, root, &InputEvent::PointerLeft, py);
            }
            "key_down" | "key_up" => {
                let modifiers = f.modifiers()?;
                let key = f.string("key")?;
                let key = f.required("key", key)?;
                let repeat = f.bool("repeat")?.unwrap_or(false);
                f.done()?;
                let pressed = event == "key_down";
                // The same events a real key produces: the named key, then
                // the engine's own narrow key or, for an unmodified
                // character, the text it types.
                let mut inputs = vec![InputEvent::Key {
                    name: key.clone(),
                    pressed,
                    repeat,
                }];
                if let Some(engine_key) = engine_key(&key) {
                    inputs.push(if pressed {
                        InputEvent::KeyPressed {
                            key: engine_key,
                            shift: modifiers.shift,
                        }
                    } else {
                        InputEvent::KeyReleased {
                            key: engine_key,
                            shift: modifiers.shift,
                        }
                    });
                } else if pressed
                    && modifiers.ctrl
                    && let (Some(letter), None) = (key.chars().next(), key.chars().nth(1))
                    && let Some(shortcut) = engine_core::ctrl_shortcut(letter, modifiers.shift)
                {
                    // M100: Ctrl+letter means what it means live -- copy,
                    // cut, paste, select all, a terminal's control byte.
                    inputs.push(shortcut);
                } else if pressed
                    && key.chars().count() == 1
                    && !(modifiers.ctrl || modifiers.alt || modifiers.meta)
                {
                    inputs.push(InputEvent::TextInput(key));
                }
                with_modifiers(modifiers, || {
                    for input in &inputs {
                        process_input(&ctx, &io, root, input, py);
                        // 0.5.4 (review): text selection, links and Shift+Up/Down,
                        // which need a text renderer; a headless one stands in.
                        crate::text_interaction::process_simulated(&self.handles, input, py);
                    }
                });
            }
            // What a lock surface does for each character typed on it, by the same code: the key
            // press (named `character`, never the character), the character in its carrier, the
            // key release. A listener hears the two keys and an `input` with the length, no
            // character. Only a focused `secret_input` takes it.
            "secret_char" => {
                let text = f.string("text")?;
                let text = f.required("text", text)?;
                f.done()?;
                for c in text.chars() {
                    for pressed in [true, false] {
                        process_input(
                            &ctx,
                            &io,
                            root,
                            &InputEvent::Key {
                                name: "character".to_string(),
                                pressed,
                                repeat: false,
                            },
                            py,
                        );
                        if pressed {
                            crate::dispatch::process_secret_text(
                                &ctx,
                                engine_core::secret::SecretText::from_char(c),
                                py,
                            );
                        }
                    }
                }
            }
            "input" => {
                let text = f.string("text")?;
                let text = f.required("text", text)?;
                f.done()?;
                process_input(&ctx, &io, root, &InputEvent::TextInput(text), py);
            }
            // 0.5.6 (#162): an IME composition preview, as the OS sends it: the
            // preedit text (empty ends the composition) and the IME's cursor
            // range inside it. The commit that follows is an `input`.
            "ime_preedit" => {
                let text = f.string("text")?.unwrap_or_default();
                let cursor = f.take("cursor");
                f.done()?;
                let cursor = match cursor {
                    None => None,
                    Some(value) if value.is_none() => None,
                    Some(value) => Some(value.extract::<(usize, usize)>().map_err(|_| {
                        PyValueError::new_err("simulate(\"ime_preedit\"): cursor must be a (start, end) tuple of byte offsets, or None")
                    })?),
                };
                process_input(&ctx, &io, root, &InputEvent::ImePreedit(text, cursor), py);
            }
            "focus" | "unfocus" => {
                let id = need_node(&f)?;
                f.done()?;
                let now = crate::clock::now(&tree);
                tree.borrow_mut().set_clock(now);
                let transition = if event == "focus" {
                    tree.borrow_mut().set_focus_to(id)
                } else if tree.borrow().focused() == Some(id) {
                    tree.borrow_mut().clear_focus()
                } else {
                    None
                };
                if let Some((old, new)) = transition {
                    fire_focus_transition(
                        &handlers,
                        &tree,
                        &self.handles.completions,
                        old,
                        new,
                        py,
                    );
                }
            }
            "a11y_action" => {
                let id = need_node(&f)?;
                let action = f.string("action")?;
                let action = f.required("action", action)?;
                let value = f.take("value").map(Bound::unbind);
                f.done()?;
                if !listeners::A11Y_ACTIONS.contains(&action.as_str()) {
                    return Err(PyValueError::new_err(format!(
                        "unknown a11y action {action:?} -- valid actions: {}",
                        listeners::A11Y_ACTIONS.join(", ")
                    )));
                }
                listeners::deliver_a11y_action(&ctx, id, &action, value, py);
                listeners::fire_scroll_changes(&ctx, py);
            }
            "link" => {
                let id = need_node(&f)?;
                let href = f.string("href")?;
                let href = f.required("href", href)?;
                f.done()?;
                listeners::deliver(&ctx, py, listeners::EventType::Link, id, None, |e| {
                    e.href = Some(href);
                });
            }
            "change" => {
                return Err(PyValueError::new_err(
                    "`change` fires when a text_input's text changes -- simulate `input` or `key_down` instead",
                ));
            }
            "resize" => {
                let width = f.f64("width")?;
                let width = f.required("width", width)?;
                let height = f.f64("height")?;
                let height = f.required("height", height)?;
                f.done()?;
                if !(width.is_finite() && height.is_finite() && width >= 0.0 && height >= 0.0) {
                    return Err(PyValueError::new_err(
                        "`resize` needs a finite, non-negative width and height",
                    ));
                }
                // 0.5.4 (#102): `width` and `height` are logical; the stored
                // size is the physical one.
                let scale = self.handles.scale.get();
                self.handles
                    .width
                    .set(crate::scale::to_physical(width, scale));
                self.handles
                    .height
                    .set(crate::scale::to_physical(height, scale));
                tree.borrow_mut().dispatch(
                    root,
                    InputEvent::Resized {
                        width: width as f32,
                        height: height as f32,
                    },
                    crate::clock::now(&tree),
                );
                listeners::deliver_window(
                    &self.handles.window_listeners,
                    py,
                    WindowEventType::Resize,
                    |e| {
                        e.width = Some(width);
                        e.height = Some(height);
                    },
                );
            }
            "color_scheme" => {
                let dark = f.bool("dark")?;
                let dark = f.required("dark", dark)?;
                f.done()?;
                // What `App.run()` does for a real OS light/dark switch.
                self.handles.scheme.set_os_dark(Some(dark));
                self.handles.sync_scheme();
                listeners::deliver_window(
                    &self.handles.window_listeners,
                    py,
                    WindowEventType::ColorScheme,
                    |e| e.dark = Some(dark),
                );
            }
            // 0.5.4 (#115): what the live window reports when the OS's motion or
            // contrast preference changes.
            "reduced_motion" | "high_contrast" => {
                let value = f.bool("value")?;
                let value = f.required("value", value)?;
                f.done()?;
                if event == "reduced_motion" {
                    listeners::deliver_window(
                        &self.handles.window_listeners,
                        py,
                        WindowEventType::ReducedMotion,
                        |e| e.reduced_motion = Some(value),
                    );
                } else {
                    listeners::deliver_window(
                        &self.handles.window_listeners,
                        py,
                        WindowEventType::HighContrast,
                        |e| e.high_contrast = Some(value),
                    );
                }
            }
            // 0.5.0 M2: what the live window reports when it's maximized or
            // restored, or gains or loses focus -- the state changes, and
            // the event fires if it changed.
            "maximized" | "active" | "occluded" => {
                let value = f.bool(event)?;
                let value = f.required(event, value)?;
                f.done()?;
                let (cell, event_type) = match event {
                    "maximized" => (&self.handles.maximized, WindowEventType::Maximized),
                    "occluded" => (&self.handles.occluded, WindowEventType::Occluded),
                    _ => (&self.handles.active, WindowEventType::Active),
                };
                listeners::update_window_state(
                    &self.handles.window_listeners,
                    py,
                    cell,
                    value,
                    event_type,
                );
            }
            // 0.5.0 M4: what the live window reports when its title bar's
            // controls take a different area -- a macOS window entering or
            // leaving fullscreen, say.
            "titlebar_inset" => {
                let height = f.f64("height")?;
                let height = f.required("height", height)?;
                let width = f.f64("width")?;
                let width = f.required("width", width)?;
                f.done()?;
                listeners::update_titlebar_inset(
                    &self.handles.window_listeners,
                    py,
                    &self.handles.titlebar_inset,
                    (height, width),
                );
            }
            // 0.5.1 (#65): what a live window reports when the GPU is lost, errs
            // or stalls, delivered with no GPU so a handler can be tested.
            "gpu_lost" => {
                let reason = f.string("reason")?.unwrap_or_else(|| "unknown".to_string());
                let message = f.string("message")?.unwrap_or_default();
                f.done()?;
                listeners::deliver_window(
                    &self.handles.window_listeners,
                    py,
                    WindowEventType::GpuLost,
                    |e| {
                        e.reason = Some(reason);
                        e.message = Some(message);
                    },
                );
            }
            "gpu_error" => {
                let message = f.string("message")?;
                let message = f.required("message", message)?;
                f.done()?;
                listeners::deliver_window(
                    &self.handles.window_listeners,
                    py,
                    WindowEventType::GpuError,
                    |e| e.message = Some(message),
                );
            }
            "gpu_stalled" => {
                let seconds = f.f64("seconds")?;
                let seconds = f.required("seconds", seconds)?;
                f.done()?;
                listeners::deliver_window(
                    &self.handles.window_listeners,
                    py,
                    WindowEventType::GpuStalled,
                    |e| e.seconds = Some(seconds),
                );
            }
            "scale_factor" => {
                let scale_factor = f.f64("scale_factor")?;
                let scale_factor = f.required("scale_factor", scale_factor)?;
                f.done()?;
                listeners::deliver_window(
                    &self.handles.window_listeners,
                    py,
                    WindowEventType::ScaleFactor,
                    |e| e.scale_factor = Some(scale_factor),
                );
            }
            "close_requested" | "closed" => {
                f.done()?;
                let event_type = if event == "closed" {
                    WindowEventType::Closed
                } else {
                    WindowEventType::CloseRequested
                };
                listeners::deliver_window(&self.handles.window_listeners, py, event_type, |_| {});
            }
            _ => {
                return Err(PyValueError::new_err(format!(
                    "simulate can't deliver {event:?} -- valid events: {}",
                    SIMULATED_EVENTS.join(", ")
                )));
            }
        }
        Ok(())
    }
}
