//! A `secret_input` in Python: its own properties (`bullet`, `submit_sink`, `length`), the
//! properties of a text input it refuses (everything that would show, take or place its text),
//! and the clocks and wipes the window loop runs for it.
//!
//! Python never holds the password: not as a property (there is none), not in an event (they carry
//! `length`), not in a dump (an allow-list, below), not on the way in (the platform's carrier goes
//! to the engine, which edits the buffer; `submit_sink` is a socket the engine writes to itself).

use engine_core::secret::SubmitSink;
use engine_core::{NodeKind, TextFieldState};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::node_kind_props::{KindChange, change};

/// Whether `kind` is a `secret_input`.
pub(crate) fn is_secret(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::TextField(state) if state.secret.is_some())
}

/// What a text input has that a secret input must not: its text and anything that reads, sets,
/// selects, remembers or decorates it, and the accessibility values an app could put the text
/// into.
const REFUSED: [&str; 30] = [
    "text",
    "value",
    "value_text",
    "value_now",
    "value_min",
    "value_max",
    "value_step",
    "selection",
    "selection_start",
    "selection_end",
    "selection_anchor",
    "selection_fill",
    "selection_foreground",
    "selection_radius",
    "history",
    "syntax_spans",
    "folded_ranges",
    "style_spans",
    "inline_nodes",
    "current_line_fill",
    "line_fills",
    "fold_marker",
    "fold_marker_color",
    "multiline",
    "overwrite",
    "tab_navigates",
    "show_whitespace",
    "obscured",
    "max_length",
    "read_only",
    "input_mode",
];

/// The error for `name` on a secret input, if it is one it refuses.
pub(crate) fn refuse(name: &str, kind: &NodeKind) -> Option<PyErr> {
    (is_secret(kind) && REFUSED.contains(&name)).then(|| {
        PyValueError::new_err(format!(
            "node property `{name}` does not apply to a secret_input: its text is never \
             readable, settable or selectable"
        ))
    })
}

fn invalid(name: &str, expected: &str) -> PyErr {
    PyValueError::new_err(format!("node property `{name}` must be {expected}"))
}

/// `bullet`: the one character painted for each typed character.
pub(crate) fn parse_bullet(value: &Bound<'_, PyAny>) -> PyResult<KindChange> {
    let expected = "a str of one printable character";
    let text: String = value.extract().map_err(|_| invalid("bullet", expected))?;
    let mut chars = text.chars();
    let (Some(bullet), None) = (chars.next(), chars.next()) else {
        return Err(invalid("bullet", expected));
    };
    if bullet.is_control() || bullet.is_whitespace() {
        return Err(invalid("bullet", expected));
    }
    change(move |node| {
        if let NodeKind::TextField(state) = &mut node.kind
            && let Some(secret) = state.secret.as_deref_mut()
        {
            secret.set_bullet(bullet);
            state.sync_secret();
        }
    })
}

/// `submit_sink`: the number of a socket the engine duplicates and writes the password to on
/// Enter, or `None` to disarm it.
pub(crate) fn parse_submit_sink(value: &Bound<'_, PyAny>) -> PyResult<KindChange> {
    let expected = "the number of an open socket, or None";
    let sink = if value.is_none() {
        None
    } else {
        if value.is_instance_of::<pyo3::types::PyBool>() {
            return Err(invalid("submit_sink", expected));
        }
        let fd: i32 = value
            .extract()
            .map_err(|_| invalid("submit_sink", expected))?;
        Some(SubmitSink::from_fd_number(fd).map_err(|err| {
            PyValueError::new_err(format!(
                "node property `submit_sink` must be {expected}: {err}"
            ))
        })?)
    };
    change(move |node| {
        if let NodeKind::TextField(state) = &mut node.kind
            && let Some(secret) = state.secret.as_deref_mut()
        {
            secret.set_sink(sink);
        }
    })
}

/// `bullet`, `submit_sink` (whether one is armed) and `length` of a secret input.
pub(crate) fn read_secret(
    name: &str,
    state: &TextFieldState,
    py: Python<'_>,
) -> PyResult<Py<PyAny>> {
    use pyo3::IntoPyObjectExt;
    let secret = state.secret.as_deref().ok_or_else(|| {
        PyValueError::new_err(format!(
            "node property `{name}` applies only to a secret_input node"
        ))
    })?;
    match name {
        "bullet" => secret.bullet().to_string().into_py_any(py),
        "submit_sink" => secret.armed().into_py_any(py),
        _ => secret.length().into_py_any(py),
    }
}

/// Properties the dump of a secret input shows: shape, never anything about the text but its
/// length.
pub(crate) const DUMPED: [&str; 12] = [
    "length",
    "bullet",
    "placeholder",
    "disabled",
    "focusable",
    "tab_index",
    "visible",
    "opacity",
    "role",
    "label",
    "description",
    "cursor",
];

/// Wipes the password of `id` if it is a disabled secret input (after a `set`, which may just
/// have disabled it).
pub(crate) fn wipe_if_disabled(
    tree: &std::rc::Rc<std::cell::RefCell<engine_core::Tree>>,
    id: engine_core::NodeId,
) {
    let disabled = tree
        .borrow()
        .get(id)
        .is_some_and(|node| node.access.states.disabled && is_secret(&node.kind));
    if disabled {
        tree.borrow_mut().clear_secret(id);
    }
}

thread_local! {
    /// Trees whose secret inputs must be wiped but were borrowed when it was asked for (the lock
    /// ended inside a callback that holds the tree). The next frame's `tick` wipes them.
    static PENDING: std::cell::RefCell<Vec<std::rc::Weak<std::cell::RefCell<engine_core::Tree>>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Wipes every secret input of `tree` now, or, when the tree is borrowed, at the next frame's
/// tick: never skipped.
pub(crate) fn wipe_now_or_later(tree: &std::rc::Rc<std::cell::RefCell<engine_core::Tree>>) {
    match tree.try_borrow_mut() {
        Ok(mut tree) => {
            tree.wipe_secrets();
        }
        Err(_) => PENDING.with(|pending| pending.borrow_mut().push(std::rc::Rc::downgrade(tree))),
    }
}

/// Wipes the trees `wipe_now_or_later` could not reach; the ones still borrowed stay pending.
/// Returns how many are still waiting.
pub(crate) fn run_pending() -> usize {
    PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        pending.retain(|weak| match weak.upgrade() {
            None => false,
            Some(tree) => match tree.try_borrow_mut() {
                Ok(mut tree) => {
                    tree.wipe_secrets();
                    false
                }
                Err(_) => true,
            },
        });
        pending.len()
    })
}

/// The clocks of the window's secret inputs, once a frame: wipes what sat too long (reported to
/// listeners as an `input` with length 0) and wakes the loop for the next deadline.
pub(crate) fn tick(
    tree: &std::rc::Rc<std::cell::RefCell<engine_core::Tree>>,
    handlers: &crate::dispatch::HandlerMap,
    completions: &crate::dispatch::SharedCompletions,
    alarm: &crate::timers::SharedAlarm,
    now: std::time::Instant,
    py: Python<'_>,
) {
    run_pending();
    let tick = tree.borrow_mut().tick_secrets(now);
    if let (Some(next), Some(alarm)) = (tick.next, alarm.borrow().as_ref()) {
        alarm.arm(next);
    }
    for node in tick.wiped {
        crate::dispatch::run_dispatch_outcome(
            handlers,
            tree,
            completions,
            &engine_core::DispatchOutcome::SecretEdited { node, length: 0 },
            None,
            py,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::secret::SecretText;
    use engine_core::{NodeKind, PaintProperties, TextFieldState, Tree};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;

    fn tree_with_password() -> (Rc<RefCell<Tree>>, engine_core::NodeId) {
        let mut tree = Tree::new();
        let field = tree.insert(
            NodeKind::TextField(Box::new(TextFieldState::new_secret("Roboto", 400.0, 14.0))),
            taffy::prelude::Style::default(),
            PaintProperties::new(peniko::Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
        );
        tree.set_focus_to(field);
        for c in "abc".chars() {
            tree.secret_text(SecretText::from_char(c), Instant::now());
        }
        (Rc::new(RefCell::new(tree)), field)
    }

    #[test]
    fn a_wipe_asked_for_while_the_tree_is_borrowed_waits_for_the_tick_and_is_not_lost() {
        let (tree, field) = tree_with_password();
        let guard = tree.borrow_mut();
        wipe_now_or_later(&tree);
        // Still borrowed: it cannot run, and it stays pending.
        assert_eq!(run_pending(), 1);
        drop(guard);
        assert_eq!(tree.borrow().secret_length(field), Some(3));
        assert_eq!(run_pending(), 0);
        assert_eq!(tree.borrow().secret_length(field), Some(0));
        assert_eq!(run_pending(), 0);
    }

    #[test]
    fn a_free_tree_is_wiped_at_once() {
        let (tree, field) = tree_with_password();
        wipe_now_or_later(&tree);
        assert_eq!(tree.borrow().secret_length(field), Some(0));
        assert_eq!(run_pending(), 0);
    }

    #[test]
    fn a_dropped_tree_leaves_nothing_pending() {
        let (tree, _) = tree_with_password();
        let guard = tree.borrow_mut();
        wipe_now_or_later(&tree);
        drop(guard);
        drop(tree);
        assert_eq!(run_pending(), 0);
    }
}
