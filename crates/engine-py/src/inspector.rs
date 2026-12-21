//! Data for a developer inspector: `Window.dump_tree` (the node tree as plain dicts) and
//! `Window.pick` (the node under a point). No UI and no side effects: nothing here changes
//! the tree, hover, focus or what is drawn.

use std::collections::{HashMap, HashSet};

use engine_core::{AccessSummary, NodeId, node_id_as_u64};
use peniko::kurbo::Point;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};

use crate::node::{Node, NodeState};
use crate::window::PyWindow;

/// Nodes a dump holds unless told otherwise.
const DEFAULT_MAX_NODES: usize = 50_000;
/// How deep a dump goes when `max_depth` is not given: a dict nested deeper than Python's
/// recursion limit cannot be `json.dumps`ed or `deepcopy`d.
const DEFAULT_MAX_DEPTH: usize = 64;
/// The deepest a dump goes, whatever `max_depth` says: one stack frame a level.
const HARD_MAX_DEPTH: usize = 512;

/// The groups of a dump's `include`.
#[derive(Default, Clone, Copy)]
struct Include {
    props: bool,
    layout: bool,
    a11y: bool,
    state: bool,
}

impl Include {
    fn parse(value: &Bound<'_, PyAny>) -> PyResult<Self> {
        let names: Vec<String> = if let Ok(one) = value.extract::<String>() {
            vec![one]
        } else {
            value
                .extract()
                .map_err(|_| PyValueError::new_err("include takes a name or a sequence of names"))?
        };
        let mut include = Self::default();
        for name in names {
            match name.as_str() {
                "props" => include.props = true,
                "layout" => include.layout = true,
                "a11y" => include.a11y = true,
                "state" => include.state = true,
                other => {
                    return Err(PyValueError::new_err(format!(
                        "unknown include {other:?} -- one of props, layout, a11y, state"
                    )));
                }
            }
        }
        Ok(include)
    }
}

/// `value` as plain Python (bool, int, float, str, None, and lists, tuples and dicts of them),
/// a node as its `id`; `None` for what has no such form (a callable, an image).
fn plain<'py>(value: &Bound<'py, PyAny>) -> Option<Bound<'py, PyAny>> {
    let py = value.py();
    if value.is_none()
        || value.is_instance_of::<PyBool>()
        || value.is_instance_of::<PyInt>()
        || value.is_instance_of::<PyFloat>()
        || value.is_instance_of::<PyString>()
    {
        return Some(value.clone());
    }
    if let Ok(node) = value.cast::<Node>() {
        let id = node_id_as_u64(node.borrow().id);
        return id.into_pyobject(py).ok().map(Bound::into_any);
    }
    if let Ok(tuple) = value.cast::<PyTuple>() {
        let items: Option<Vec<_>> = tuple.iter().map(|v| plain(&v)).collect();
        return PyTuple::new(py, items?).ok().map(Bound::into_any);
    }
    if let Ok(list) = value.cast::<PyList>() {
        let items: Option<Vec<_>> = list.iter().map(|v| plain(&v)).collect();
        return PyList::new(py, items?).ok().map(Bound::into_any);
    }
    if let Ok(dict) = value.cast::<PyDict>() {
        let out = PyDict::new(py);
        for (k, v) in dict.iter() {
            out.set_item(plain(&k)?, plain(&v)?).ok()?;
        }
        return Some(out.into_any());
    }
    None
}

/// Whether two plain values are equal, a NaN equal to a NaN.
fn same(a: &Bound<'_, PyAny>, b: &Bound<'_, PyAny>) -> bool {
    if let (Ok(x), Ok(y)) = (a.extract::<f64>(), b.extract::<f64>())
        && x.is_nan()
        && y.is_nan()
    {
        return true;
    }
    a.eq(b).unwrap_or(false)
}

/// Every property name `get` reads that is not a layout property or a callback.
fn prop_names() -> Vec<&'static str> {
    use crate::node_kind_props::KIND_PROPS;
    crate::node_props::SETTABLE
        .iter()
        .copied()
        .chain(KIND_PROPS.iter().copied())
        .chain(crate::scrollbar_props::names())
        .chain(crate::list_selection::NAMES)
        .chain(crate::reorder::NAMES)
        .chain(crate::outline_props::NAMES)
        .chain(crate::layer_policy::NAMES)
        .chain(crate::state_layer_props::NAMES)
        .filter(|name| !matches!(*name, "draw" | "materialize" | "size_hint"))
        .collect()
}

/// What one dump carries from node to node.
struct Dump<'a, 'py> {
    py: Python<'py>,
    /// A handle to any node of the window, to make handles to the rest from.
    anchor: &'a NodeState,
    include: Include,
    max_depth: usize,
    budget: usize,
    emitted: usize,
    truncated: bool,
    props: Vec<&'static str>,
    /// A node of each kind with the engine's own defaults, in a scratch tree of its own (the
    /// window's tree is never touched), for what a property is by default.
    defaults: HashMap<&'static str, Option<Node>>,
    /// The scratch tree the baselines live in.
    scratch: std::rc::Rc<std::cell::RefCell<engine_core::Tree>>,
    access: HashMap<NodeId, AccessSummary>,
    hover_chain: HashSet<NodeId>,
    press_chain: HashSet<NodeId>,
}

impl<'py> Dump<'_, 'py> {
    fn node(&mut self, id: NodeId, depth: usize) -> PyResult<Bound<'py, PyDict>> {
        let py = self.py;
        self.emitted += 1;
        let handle = self.anchor.handle_to(id);
        let d = PyDict::new(py);
        let (kind, rect, visible, enabled, children, hovered, pressed, captured) = {
            let tree = self.anchor.tree.borrow();
            let node = tree.get(id).ok_or(crate::error::EngineError::Destroyed)?;
            (
                crate::node::kind_id(&node.kind),
                tree.window_rect(id),
                node.visible,
                !node.access.states.disabled,
                tree.content_children(id).to_vec(),
                tree.hovered() == Some(id),
                tree.pressed() == Some(id),
                tree.pointer_capture() == Some(id),
            )
        };
        d.set_item("id", node_id_as_u64(id))?;
        d.set_item("kind", kind)?;
        d.set_item("rect", rect)?;
        d.set_item("visible", visible)?;
        d.set_item("focused", self.anchor.tree.borrow().focused() == Some(id))?;
        d.set_item(
            "focusable",
            handle.get("focusable", py)?.bind(py).is_truthy()?,
        )?;
        d.set_item("enabled", enabled)?;
        if self.include.props {
            d.set_item("props", self.changed_props(kind, &handle)?)?;
        }
        if self.include.layout {
            let layout = PyDict::new(py);
            for name in crate::node_layout::LAYOUT_PROPS
                .iter()
                .chain(&crate::node_layout::LOGICAL_PROPS)
            {
                if let Ok(value) = handle.get(name, py)
                    && let Some(value) = plain(value.bind(py))
                {
                    layout.set_item(*name, value)?;
                }
            }
            d.set_item("layout", layout)?;
        }
        if self.include.a11y {
            let a11y = match self.access.get(&id) {
                Some(summary) => {
                    let a = PyDict::new(py);
                    // An obscured field is a password input to a reader whatever role the app set.
                    if summary.password {
                        a.set_item("role", "password")?;
                    } else {
                        a.set_item("role", handle.get("role", py)?)?;
                    }
                    a.set_item("name", &summary.label)?;
                    a.set_item("description", &summary.description)?;
                    a.set_item("value", &summary.value)?;
                    a.set_item("numeric_value", summary.numeric_value)?;
                    a.set_item("states", summary.states.clone())?;
                    a.set_item("set_size", summary.set_size)?;
                    a.set_item("position_in_set", summary.position_in_set)?;
                    a.set_item("level", summary.level)?;
                    a.into_any()
                }
                None => py.None().into_bound(py),
            };
            d.set_item("a11y", a11y)?;
        }
        if self.include.state {
            let s = PyDict::new(py);
            s.set_item("hovered", hovered)?;
            s.set_item("hover_within", self.hover_chain.contains(&id))?;
            s.set_item("pressed", pressed)?;
            s.set_item("press_within", self.press_chain.contains(&id))?;
            s.set_item("captured", captured)?;
            d.set_item("state", s)?;
        }
        let out = PyList::empty(py);
        if depth >= self.max_depth {
            if !children.is_empty() {
                d.set_item("truncated", true)?;
                d.set_item("child_count", children.len())?;
                self.truncated = true;
            }
        } else {
            for (taken, child) in children.iter().enumerate() {
                if self.emitted >= self.budget {
                    d.set_item("truncated", true)?;
                    d.set_item("child_count", children.len())?;
                    d.set_item("children_shown", taken)?;
                    self.truncated = true;
                    break;
                }
                out.append(self.node(*child, depth + 1)?)?;
            }
        }
        d.set_item("children", out)?;
        Ok(d)
    }

    /// A node of `kind` as the engine makes it with no property given (no `set_defaults`), in the
    /// scratch tree. `None` for a kind the engine has no blank for.
    fn baseline(&self, kind: &str) -> Option<Node> {
        use engine_core::{AccessNodeData, Action, NodeKind, PaintProperties, Role};
        let (node_kind, paint) = if kind == "container" {
            (
                NodeKind::Container,
                PaintProperties::new(peniko::Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
            )
        } else {
            crate::defaults::blank_kind(kind, 1, 1)?
        };
        let interactive = matches!(node_kind, NodeKind::TextField(_) | NodeKind::Terminal(_));
        let id = {
            let mut tree = self.scratch.borrow_mut();
            let id = tree.insert(node_kind, taffy::prelude::Style::default(), paint);
            if interactive {
                tree.set_access(
                    id,
                    AccessNodeData::new(Role::TextInput).with_action(Action::Focus),
                );
            }
            id
        };
        Some(Node::from(NodeState {
            id,
            tree: self.scratch.clone(),
            handlers: self.anchor.handlers.clone(),
            completions: self.anchor.completions.clone(),
        }))
    }

    /// The properties of `handle` that differ from a fresh node of its kind.
    fn changed_props(&mut self, kind: &'static str, handle: &Node) -> PyResult<Bound<'py, PyDict>> {
        let py = self.py;
        if !self.defaults.contains_key(kind) {
            let made = self.baseline(kind);
            self.defaults.insert(kind, made);
        }
        let out = PyDict::new(py);
        let fresh = self.defaults.get(kind).and_then(Option::as_ref);
        // An obscured field's text is a secret: a dump shows a fixed marker, not the text and not its length.
        let obscured = kind == "text_input"
            && handle
                .get("obscured", py)
                .is_ok_and(|v| v.bind(py).is_truthy().unwrap_or(false));
        // A secret input shows only what an allow-list names: its text and its length are not a
        // property of its dump beyond `length`.
        let secret = kind == "secret_input";
        for name in &self.props {
            if secret && !crate::secret_props::DUMPED.contains(name) {
                continue;
            }
            let Ok(value) = handle.get(name, py) else {
                continue;
            };
            let Some(mut value) = plain(value.bind(py)) else {
                continue;
            };
            if obscured
                && matches!(*name, "text" | "value" | "value_text")
                && value.is_instance_of::<PyString>()
            {
                value = PyString::new(py, "[hidden]").into_any();
            }
            if let Some(fresh) = fresh
                && let Ok(base) = fresh.get(name, py)
                && let Some(base) = plain(base.bind(py))
                && same(&value, &base)
            {
                continue;
            }
            if fresh.is_none() && value.is_none() {
                continue;
            }
            out.set_item(*name, value)?;
        }
        Ok(out)
    }
}

/// An empty tree for baselines, with the window's color scheme so scheme-derived defaults read
/// the same.
fn scratch_tree(
    live: &std::rc::Rc<std::cell::RefCell<engine_core::Tree>>,
) -> std::rc::Rc<std::cell::RefCell<engine_core::Tree>> {
    let mut tree = engine_core::Tree::new();
    tree.set_scheme_colors(live.borrow().scheme_colors().clone());
    std::rc::Rc::new(std::cell::RefCell::new(tree))
}

#[pymethods]
impl PyWindow {
    /// New: the node tree under `root` (default the window's root) as nested dicts of plain
    /// Python values, a snapshot to inspect. See `docs/guide/inspector-data.md`.
    #[pyo3(signature = (root=None, max_depth=None, include=None, max_nodes=DEFAULT_MAX_NODES))]
    fn dump_tree<'py>(
        &self,
        py: Python<'py>,
        root: Option<PyRef<'_, Node>>,
        max_depth: Option<usize>,
        include: Option<&Bound<'py, PyAny>>,
        max_nodes: usize,
    ) -> PyResult<Bound<'py, PyDict>> {
        let include = match include {
            Some(value) => Include::parse(value)?,
            None => Include::default(),
        };
        let window_root = self.root();
        let start = match &root {
            Some(node) => {
                if !std::rc::Rc::ptr_eq(&node.tree, &self.handles.tree) {
                    return Err(PyValueError::new_err("root is a node of another window"));
                }
                node.check_alive()?;
                node.id
            }
            None => window_root.id,
        };
        // Lay out the window as a frame would, so rects are current.
        window_root.layout_box(py);
        let tree = self.handles.tree.borrow();
        let access = if include.a11y {
            tree.access_summaries(start)
        } else {
            HashMap::new()
        };
        let chain = |id: Option<NodeId>| -> HashSet<NodeId> {
            id.map(|id| tree.ancestors(id).collect())
                .unwrap_or_default()
        };
        let (hover_chain, press_chain) = (chain(tree.hovered()), chain(tree.pressed()));
        drop(tree);
        let mut dump = Dump {
            py,
            anchor: &window_root,
            include,
            max_depth: max_depth.unwrap_or(DEFAULT_MAX_DEPTH).min(HARD_MAX_DEPTH),
            budget: max_nodes.max(1),
            emitted: 0,
            truncated: false,
            props: if include.props {
                prop_names()
            } else {
                Vec::new()
            },
            defaults: HashMap::new(),
            scratch: scratch_tree(&self.handles.tree),
            access,
            hover_chain,
            press_chain,
        };
        // A max_depth beyond the hard cap truncates, as a deeper tree than the cap does.
        let top = dump.node(start, 0)?;
        top.set_item("truncated", dump.truncated)?;
        top.set_item("node_count", dump.emitted)?;
        Ok(top)
    }

    /// New: the node input at window point `(x, y)` reaches, found as a pointer event finds
    /// it (an open modal layer blocks what is beneath it), or `None`. With `all=True`, the
    /// list from that node up to the window's root (empty when nothing is hit). Changes
    /// nothing: no hover, no events.
    #[pyo3(signature = (x, y, all=false))]
    fn pick<'py>(&self, py: Python<'py>, x: f64, y: f64, all: bool) -> PyResult<Bound<'py, PyAny>> {
        let root = self.root();
        root.layout_box(py);
        let chain = self
            .handles
            .tree
            .borrow()
            .pick_chain(root.id, Point::new(x, y));
        if all {
            let nodes: Vec<Node> = chain.into_iter().map(|id| root.handle_to(id)).collect();
            return Ok(PyList::new(py, nodes)?.into_any());
        }
        match chain.first() {
            Some(&id) => Ok(Bound::new(py, root.handle_to(id))?.into_any()),
            None => Ok(py.None().into_bound(py)),
        }
    }
}
