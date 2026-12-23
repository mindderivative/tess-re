//! M94: `Node`'s M93 event surface -- `on`/`off` listeners and pointer
//! capture. `listeners.rs` does the routing.

use std::rc::Rc;

use engine_core::node_id_as_u64;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::dispatch::{HandlerKey, register_listener};
use crate::listeners::EventType;
use crate::node::Node;
use crate::touch::PanClaim;

#[pymethods]
impl Node {
    /// Registers `handler` for `event` on this node, replacing any earlier
    /// listener for the same event. `handler` receives an `Event`, or
    /// nothing if it takes no parameters. Bubbling events also reach a
    /// node's listeners when they happen on a descendant.
    ///
    /// `claim_axis` (`pan` only) says which pans the listener takes from a
    /// scroll view around it: `"both"`, `"x"`, `"y"` or `"none"`.
    #[pyo3(signature = (event, handler, *, claim_axis = "both"))]
    fn on(
        &self,
        event: &str,
        handler: Py<PyAny>,
        claim_axis: &str,
        py: Python<'_>,
    ) -> PyResult<()> {
        let event = EventType::parse(event)?;
        let claim = PanClaim::parse(claim_axis)?;
        if claim != PanClaim::Both && event != EventType::Pan {
            return Err(PyValueError::new_err(
                "claim_axis applies only to the \"pan\" event",
            ));
        }
        register_listener(&self.handlers, self.id, event, handler, py)?;
        if event == EventType::Pan {
            claim.store(&self.handlers, self.id, py);
        }
        // 0.5.7 (#178): only a node with a `layout` listener is watched.
        if event == EventType::Layout {
            self.tree.borrow_mut().watch_layout(self.id, true);
        }
        // 0.6.17: likewise a text input is watched for scrolling only while it has a listener.
        if event == EventType::TextScroll {
            self.tree.borrow_mut().watch_text_scroll(self.id, true);
        }
        // New: the first `tablet` listener has the platform read the tablets (Wayland): a
        // compositor that is asked for them stops sending the pen as pointer events, so an app
        // that never listens must not ask. Kept after the listener is gone (see the guide).
        if event == EventType::Tablet {
            engine_platform::tablet::want();
        }
        Ok(())
    }

    /// Removes this node's listener for `event`, if any.
    fn off(&self, event: &str) -> PyResult<()> {
        let event = EventType::parse(event)?;
        self.handlers
            .borrow_mut()
            .remove(&(self.id, HandlerKey::Listener(event)));
        if event == EventType::Pan {
            PanClaim::forget(&self.handlers, self.id);
        }
        if event == EventType::Layout {
            self.tree.borrow_mut().watch_layout(self.id, false);
        }
        if event == EventType::TextScroll {
            self.tree.borrow_mut().watch_text_scroll(self.id, false);
        }
        Ok(())
    }

    /// Routes every later pointer event to this node -- wherever the
    /// pointer goes -- until the pointer button is released or
    /// `release_pointer()` is called. Call it from `pointer_down`.
    fn capture_pointer(&self) {
        self.tree.borrow_mut().set_pointer_capture(Some(self.id));
    }

    /// Two handles are equal when they name the same node of the same
    /// window -- `Event.target`/`current` hand out fresh handles, so a
    /// listener compares or looks nodes up by value.
    fn __eq__(&self, other: PyRef<'_, Node>) -> bool {
        self.id == other.id && Rc::ptr_eq(&self.tree, &other.tree)
    }

    /// New: a number naming this node, the same on every handle to it and never reused by
    /// another node of its window while the window lives. `Window.dump_tree` and
    /// `Window.pick` carry it, to match a dump to a live node. Read only.
    #[getter]
    fn id(&self) -> u64 {
        node_id_as_u64(self.id)
    }

    fn __hash__(&self) -> u64 {
        node_id_as_u64(self.id) ^ (Rc::as_ptr(&self.tree) as u64)
    }

    /// Ends this node's pointer capture, if it holds it.
    fn release_pointer(&self) {
        let mut tree = self.tree.borrow_mut();
        if tree.pointer_capture() == Some(self.id) {
            tree.set_pointer_capture(None);
        }
    }
}
