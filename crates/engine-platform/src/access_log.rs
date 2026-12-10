//! An opt-in log of the accessibility updates the engine hands to the platform adapters, for
//! finding out why a screen reader does not follow the focus (is an update pushed after a focus
//! change, and which node does it say has the focus).
//!
//! Set `TESS_RE_A11Y_LOG=1` before the app starts: one line per update goes to stderr,
//! `A11Y_UPDATE mono=<seconds> window=<id> nodes=<n> focus=<role>:<label> moved=<yes|no>`, where
//! `moved` says the focus differs from the previous update of that window. Unset, the variable
//! is read once and nothing is formatted.

use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::{Mutex, OnceLock};

use accesskit::{NodeId, TreeUpdate};

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TESS_RE_A11Y_LOG").is_some_and(|v| !v.is_empty()))
}

/// Builds the update with `make` and, when the log is on, writes its line.
pub(crate) fn logged(window: impl Debug, make: impl FnOnce() -> TreeUpdate) -> TreeUpdate {
    let update = make();
    if enabled() {
        static LAST: OnceLock<Mutex<HashMap<String, NodeId>>> = OnceLock::new();
        let window = format!("{window:?}");
        let moved = LAST
            .get_or_init(Default::default)
            .lock()
            .map(|mut last| last.insert(window.clone(), update.focus) != Some(update.focus))
            .unwrap_or(false);
        let focus = update
            .nodes
            .iter()
            .find(|(id, _)| *id == update.focus)
            .map(|(_, node)| format!("{:?}:{}", node.role(), node.label().unwrap_or("")))
            .unwrap_or_else(|| "(not in the update)".into());
        eprintln!(
            "A11Y_UPDATE mono={:.3} window={window} nodes={} focus={focus} moved={}",
            crate::keylog::monotonic_seconds(),
            update.nodes.len(),
            if moved { "yes" } else { "no" },
        );
    }
    update
}
