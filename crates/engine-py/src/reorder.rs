//! 0.6.18: `reorderable` containers. The properties of a box, container or scroll view whose rows
//! the pointer and the keyboard can move (`reorderable`, `reorder_axis`, `reorder_items`), the
//! properties of a row (`reorder_row`, `reorder_exempt`, `reorder_handle`), and the events the
//! engine's drag state machine (`Tree::take_reorder_events`) is reported by: `reorder_start`,
//! `reorder` and `reorder_cancel`, on the list.
//!
//! The engine never changes the tree. `reorder` says which row (`item`) goes from where
//! (`from_index`) to where (`to_index`, the row's index once it is taken out and put back), and
//! the app moves its own rows -- `insert_child(to_index, item)` keeps the row's identity and
//! focus.

use engine_core::{NodeKind, ReorderAxis, ReorderItems, ReorderList, ReorderWhat, Tree};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::event::{Event, NodeContext};
use crate::listeners::{self, EventType};
use crate::node_kind_props::{KindChange, change};
use crate::node_props::{color_to_py, parse_color};

/// The properties of this module.
pub(crate) const NAMES: [&str; 11] = [
    "reorderable",
    "reorder_axis",
    "reorder_items",
    "reorder_line_color",
    "reorder_line_thickness",
    "reorder_ghost",
    "reorder_ghost_opacity",
    "reorder_announce",
    "reorder_row",
    "reorder_exempt",
    "reorder_handle",
];

const LIST_ONLY: &str = "applies only to a box, container or scroll_view node";

fn invalid(name: &str, expected: &str) -> PyErr {
    PyValueError::new_err(format!("node property `{name}` must be {expected}"))
}

/// A finite number that `fits`, not a bool.
fn number(
    name: &str,
    value: &Bound<'_, PyAny>,
    expected: &str,
    fits: impl Fn(f64) -> bool,
) -> PyResult<f64> {
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(invalid(name, expected));
    }
    value
        .extract::<f64>()
        .ok()
        .filter(|v| v.is_finite() && fits(*v))
        .ok_or_else(|| invalid(name, expected))
}

fn boolean(name: &str, value: &Bound<'_, PyAny>) -> PyResult<bool> {
    if value.is_instance_of::<pyo3::types::PyBool>() {
        value.extract()
    } else {
        Err(invalid(name, "a bool"))
    }
}

/// `value` as one of `names`, or `None` (the first) when it is `None`.
fn choice<T: Copy>(
    name: &str,
    value: &Bound<'_, PyAny>,
    names: &[(&'static str, T)],
) -> PyResult<T> {
    if value.is_none() {
        return Ok(names[0].1);
    }
    let text: String = value.extract().unwrap_or_default();
    names
        .iter()
        .find(|(n, _)| *n == text)
        .map(|(_, v)| *v)
        .ok_or_else(|| {
            let all: Vec<String> = names.iter().map(|(n, _)| format!("{n:?}")).collect();
            invalid(name, &format!("one of {}", all.join(", ")))
        })
}

/// Parses `name` if it is one of `NAMES`; `None` otherwise. A list property is refused on a node
/// that is not a box, container or scroll view.
pub(crate) fn parse(
    name: &str,
    value: &Bound<'_, PyAny>,
    kind: &NodeKind,
) -> Option<PyResult<KindChange>> {
    if !NAMES.contains(&name) {
        return None;
    }
    let row = matches!(name, "reorder_row" | "reorder_exempt" | "reorder_handle");
    if !row && !Tree::holds_items(kind) {
        return Some(Err(PyValueError::new_err(format!(
            "node property `{name}` {LIST_ONLY}"
        ))));
    }
    Some(parse_known(name, value))
}

fn parse_known(name: &str, value: &Bound<'_, PyAny>) -> PyResult<KindChange> {
    match name {
        "reorderable" => {
            let on = boolean(name, value)?;
            change(move |node| {
                if on || node.reorder.is_some() {
                    node.reorder.get_or_insert_with(Default::default).enabled = on;
                }
            })
        }
        "reorder_axis" => {
            let axis = choice(name, value, &ReorderAxis::ALL)?;
            change(move |node| node.reorder.get_or_insert_with(Default::default).axis = axis)
        }
        "reorder_items" => {
            let items = choice(name, value, &ReorderItems::ALL)?;
            change(move |node| node.reorder.get_or_insert_with(Default::default).items = items)
        }
        "reorder_row" => {
            let on = boolean(name, value)?;
            change(move |node| node.reorder_row.row = on)
        }
        "reorder_exempt" => {
            let on = boolean(name, value)?;
            change(move |node| node.reorder_row.exempt = on)
        }
        "reorder_line_color" => {
            let color = if value.is_none() {
                None
            } else {
                Some(parse_color(value, name)?)
            };
            change(move |node| node.reorder.get_or_insert_with(Default::default).line_color = color)
        }
        "reorder_line_thickness" => {
            let thickness = number(name, value, "a number above 0, up to 100", |v| {
                v > 0.0 && v <= 100.0
            })?;
            change(move |node| {
                node.reorder
                    .get_or_insert_with(Default::default)
                    .line_thickness = thickness;
            })
        }
        "reorder_ghost" => {
            let on = boolean(name, value)?;
            change(move |node| node.reorder.get_or_insert_with(Default::default).ghost = on)
        }
        "reorder_ghost_opacity" => {
            let opacity = number(name, value, "a number from 0 to 1", |v| {
                (0.0..=1.0).contains(&v)
            })?;
            change(move |node| {
                node.reorder
                    .get_or_insert_with(Default::default)
                    .ghost_opacity = opacity;
            })
        }
        "reorder_announce" => {
            let text: String = value
                .extract()
                .map_err(|_| invalid(name, "a string (empty: no announcement)"))?;
            change(move |node| node.reorder.get_or_insert_with(Default::default).announce = text)
        }
        _ => {
            let on = boolean(name, value)?;
            change(move |node| node.reorder_row.handle = on)
        }
    }
}

fn name_of<T: Copy + PartialEq>(names: &[(&'static str, T)], value: T) -> &'static str {
    names
        .iter()
        .find(|(_, v)| *v == value)
        .map_or(names[0].0, |(n, _)| *n)
}

/// The value of `name` of `node`, or `None` if it is not one of these.
pub(crate) fn read(
    name: &str,
    node: &engine_core::Node,
    py: Python<'_>,
) -> Option<PyResult<Py<PyAny>>> {
    if !NAMES.contains(&name) {
        return None;
    }
    let to_py = |value: bool| pyo3::IntoPyObjectExt::into_py_any(value, py);
    let text = |value: &str| pyo3::IntoPyObjectExt::into_py_any(value, py);
    let list = || -> PyResult<ReorderList> {
        if Tree::holds_items(&node.kind) {
            Ok(node.reorder.as_deref().cloned().unwrap_or_default())
        } else {
            Err(PyValueError::new_err(format!(
                "node property `{name}` {LIST_ONLY}"
            )))
        }
    };
    let number = |value: f64| pyo3::IntoPyObjectExt::into_py_any(value, py);
    Some(match name {
        "reorderable" => list().and_then(|l| to_py(l.enabled)),
        "reorder_axis" => list().and_then(|l| text(name_of(&ReorderAxis::ALL, l.axis))),
        "reorder_items" => list().and_then(|l| text(name_of(&ReorderItems::ALL, l.items))),
        "reorder_line_color" => list().and_then(|l| {
            l.line_color
                .map_or_else(|| Ok(py.None()), |c| color_to_py(c, py))
        }),
        "reorder_line_thickness" => list().and_then(|l| number(l.line_thickness)),
        "reorder_ghost" => list().and_then(|l| to_py(l.ghost)),
        "reorder_ghost_opacity" => list().and_then(|l| number(l.ghost_opacity)),
        "reorder_announce" => list().and_then(|l| text(&l.announce)),
        "reorder_row" => to_py(node.reorder_row.row),
        "reorder_exempt" => to_py(node.reorder_row.exempt),
        _ => to_py(node.reorder_row.handle),
    })
}

/// The events the engine queued for `reorderable` lists, delivered to the list: `reorder_start`
/// (the row whose press it took first hears `pointer_cancel`), `reorder` and `reorder_cancel`.
/// Called after input, after each Python call that can change the tree, and each frame.
pub(crate) fn fire(ctx: &NodeContext<'_>, py: Python<'_>) {
    let events = ctx.tree.borrow_mut().take_reorder_events();
    for event in events {
        let (event_type, to, count, reason) = match event.what {
            ReorderWhat::Start { press } => {
                if let Some(pressed) = press {
                    listeners::deliver(ctx, py, EventType::PointerCancel, pressed, None, |e| {
                        listeners::stamp_modifiers(e);
                    });
                }
                (EventType::ReorderStart, None, None, None)
            }
            ReorderWhat::Move {
                to,
                count,
                keyboard,
            } => (
                EventType::Reorder,
                Some(to),
                u32::try_from(count).ok(),
                Some(if keyboard { "keyboard" } else { "pointer" }),
            ),
            ReorderWhat::Cancel(why) => (EventType::ReorderCancel, None, None, Some(why.name())),
        };
        listeners::deliver(ctx, py, event_type, event.list, None, |e| {
            e.from_index = Some(event.from);
            e.to_index = to;
            e.count = count;
            e.reason = reason.map(str::to_string);
            e.item = Event::build_node(py, event.row, ctx).ok();
        });
    }
}
