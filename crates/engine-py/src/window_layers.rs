//! M96: `window.show_layer` and `window.hide_layer` -- the one mechanism
//! dialogs, menus, tooltips, snackbars, sheets, and drawers are built from
//! (target API, "Layers"). A layer stacks over the window's content in show
//! order, is placed against an optional anchor at every layout, and -- when
//! modal -- blocks input beneath it and holds focus until hidden. Its
//! dismissal (an outside press or Escape) arrives as a `dismiss` event; what
//! that means is the framework's call. `tess_re` draws no scrim (R12).

use std::rc::Rc;

use engine_core::{FocusDirection, NodeId, OverlayMeta, Placement};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::dispatch::fire_focus_transition;
use crate::error::EngineError;
use crate::node::Node;
use crate::node_handles;
use crate::window::PyWindow;

pub(crate) const PLACEMENT: [(&str, Placement); 15] = [
    ("below", Placement::Below),
    ("above", Placement::Above),
    ("start", Placement::Start),
    ("end", Placement::End),
    // 0.5.7 (#179): the node's center on a point of the anchor.
    ("top_start", Placement::TopStart),
    ("top_end", Placement::TopEnd),
    ("bottom_start", Placement::BottomStart),
    ("bottom_end", Placement::BottomEnd),
    ("center", Placement::Center),
    // Physical sides and corners: the same whatever the anchor's direction.
    ("left", Placement::Left),
    ("right", Placement::Right),
    ("top_left", Placement::TopLeft),
    ("top_right", Placement::TopRight),
    ("bottom_left", Placement::BottomLeft),
    ("bottom_right", Placement::BottomRight),
];

type FocusTransition = Option<(Option<NodeId>, Option<NodeId>)>;

#[pymethods]
impl PyWindow {
    /// Shows `node` as a layer over the window's content, on top of any
    /// layer already open. With `anchor`, it's placed against that node on
    /// the `placement` side (`"below"`, `"above"`, `"start"`, `"end"`),
    /// flipped or shifted to fit the window -- `node.get("layer_placement")`
    /// reports the side used; without one it sits at its own `x`/`y`.
    /// (0.5.7) `placement` also takes `"top_start"`, `"top_end"`,
    /// `"bottom_start"`, `"bottom_end"` and `"center"`: the layer's center on
    /// that point of the anchor, never flipped or shifted. `offset=(dx, dy)`
    /// moves the attachment point, in the anchor's own coordinates; `flip=False`
    /// keeps a side placement from flipping or shifting too.
    /// (Logical placement) `"start"`, `"end"` and the start and end corners follow the
    /// anchor's resolved `direction` (in right to left, `"start"` is its right side and
    /// +x of `offset` goes left); `"left"`, `"right"`, `"top_left"`, `"top_right"`,
    /// `"bottom_left"` and `"bottom_right"` are the physical names.
    /// `modal` blocks input beneath it (layers shown after it still get input) and
    /// moves focus into it;
    /// `dismissible` delivers `dismiss` to it on an outside press or Escape.
    /// (0.6.12, P10) `viewport_margin` (a number, or `(top, right, bottom, left)`) is the
    /// distance a flipped or shifted layer keeps from the window's edges and `flip_threshold` the
    /// free space beyond its own size the preferred side needs; `None` follows the window's
    /// `layer_viewport_margin` and `layer_flip_threshold` (both 0). `align` lines the layer up with
    /// the anchor's `"start"` (default), `"center"` or `"end"` edge; `shift=False` keeps it from
    /// being moved inside the window (`None` follows `flip`, as before).
    #[pyo3(signature = (
        node,
        anchor=None,
        placement="below",
        modal=false,
        dismissible=true,
        offset=(0.0, 0.0),
        flip=true,
        viewport_margin=None,
        flip_threshold=None,
        align=None,
        shift=None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn show_layer(
        &self,
        node: PyRef<'_, Node>,
        anchor: Option<PyRef<'_, Node>>,
        placement: &str,
        modal: bool,
        dismissible: bool,
        offset: (f64, f64),
        flip: bool,
        viewport_margin: Option<&Bound<'_, PyAny>>,
        flip_threshold: Option<&Bound<'_, PyAny>>,
        align: Option<&Bound<'_, PyAny>>,
        shift: Option<bool>,
        py: Python<'_>,
    ) -> PyResult<()> {
        let viewport_margin = viewport_margin
            .filter(|v| !v.is_none())
            .map(|v| crate::layer_policy::parse_margin("show_layer:", "viewport_margin", v))
            .transpose()?;
        let flip_threshold = flip_threshold
            .filter(|v| !v.is_none())
            .map(|v| crate::layer_policy::parse_threshold("show_layer:", "flip_threshold", v))
            .transpose()?;
        let align = match align.filter(|v| !v.is_none()) {
            Some(v) => crate::layer_policy::parse_align("show_layer:", "align", v)?,
            None => engine_core::Align::default(),
        };
        if !(offset.0.is_finite() && offset.1.is_finite()) {
            return Err(PyValueError::new_err(
                "show_layer: `offset` must be a pair of finite numbers",
            ));
        }
        let (tree, root) = (self.handles.tree.clone(), self.handles.root);
        for handle in std::iter::once(&node).chain(anchor.as_ref()) {
            if !Rc::ptr_eq(&handle.tree, &tree) {
                return Err(EngineError::ForeignNode.into());
            }
            handle.check_alive()?;
        }
        let placement = crate::node_layout::lookup(&PLACEMENT, placement).map_err(|expected| {
            PyValueError::new_err(format!("show_layer: `placement` must be {expected}"))
        })?;
        let restore_focus = tree.borrow().focused();
        let meta = OverlayMeta {
            anchor: anchor.map(|a| a.id),
            modal,
            dismissible,
            placement: Some(placement),
            offset,
            no_flip: !flip,
            no_shift: !shift.unwrap_or(flip),
            align,
            viewport_margin,
            flip_threshold,
            restore_focus,
            ..Default::default()
        };
        if !tree.borrow_mut().show_layer(root, node.id, meta) {
            return Err(EngineError::CycleRejected.into());
        }
        if modal {
            // Focus moves into the layer: Tab's scope is now the layer.
            let transition = tree.borrow_mut().move_focus(root, FocusDirection::Next);
            self.fire_focus(transition, py);
        }
        Ok(())
    }

    /// Hides the layer `node`: it's detached -- still alive while you hold
    /// it, and shown again with `show_layer` -- and focus inside it returns
    /// to the node that held it when the layer opened.
    fn hide_layer(&self, node: PyRef<'_, Node>, py: Python<'_>) -> PyResult<()> {
        let (tree, handlers) = (self.handles.tree.clone(), self.handles.handlers.clone());
        if !Rc::ptr_eq(&node.tree, &tree) {
            return Err(EngineError::ForeignNode.into());
        }
        let focus_inside = {
            let tree = tree.borrow();
            tree.focused()
                .is_some_and(|focused| tree.ancestors(focused).any(|id| id == node.id))
        };
        let Some(meta) = tree.borrow_mut().hide_layer(node.id) else {
            return Err(PyValueError::new_err(
                "hide_layer: this node isn't a shown layer",
            ));
        };
        if focus_inside {
            let restore = meta.restore_focus.filter(|id| {
                let tree = tree.borrow();
                tree.get(*id).is_some() && !tree.ancestors(*id).any(|a| a == node.id)
            });
            let transition = match restore {
                Some(id) => tree.borrow_mut().set_focus_to(id),
                None => tree.borrow_mut().clear_focus(),
            };
            self.fire_focus(transition, py);
        }
        node_handles::collect(&tree, &handlers, node.id);
        Ok(())
    }
}

impl PyWindow {
    /// Fires `focus`/`unfocus` listeners for a focus change a layer
    /// made.
    fn fire_focus(&self, transition: FocusTransition, py: Python<'_>) {
        let Some((old, new)) = transition else {
            return;
        };
        let (tree, handlers) = (self.handles.tree.clone(), self.handles.handlers.clone());
        fire_focus_transition(&handlers, &tree, &self.handles.completions, old, new, py);
    }
}
