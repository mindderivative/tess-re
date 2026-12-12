//! New: typed drag and drop onto a window -- `drag_enter`, `drag_over`, `drag_leave` and `drop` on
//! the node under the pointer.
//!
//! Two things feed this: `Window.simulate`, and the platform (`InputEvent::DragEnter` and its
//! siblings, from the Wayland drop target in `engine-platform`; see [`from_platform`]). `run`
//! holds all of the routing:
//!
//! * the node is found by a hit test at the position, like a pointer event;
//! * when the pointer moves to another node, the old one hears `drag_leave` and the new one
//!   `drag_enter` before the `drag_over`;
//! * every `drag_over` starts without an answer; `accept` in its handlers records the type and
//!   action on the offer (`Window.drag_accepted`, what the platform layer will send back);
//! * `drop` gives `read`; a drop whose offer holds a `text/uri-list` payload also fires the
//!   older `file_hover` (on enter) / `file_hover_cancel` (on leave) / `file_drop` (after `drop`)
//!   with the `file:` paths in it, through the same queue a platform file drop uses.

use std::path::PathBuf;
use std::sync::Arc;

use engine_core::{DragOffer, DropAction, InputEvent, NodeId};
use peniko::kurbo::Point;
use pyo3::prelude::*;

use crate::dispatch::{HandlerKey, WindowIo};
use crate::event::NodeContext;
use crate::listeners::{self, EventType, WindowEventType};

/// The four events `simulate` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Enter,
    Over,
    Leave,
    Drop,
}

/// A window's typed drag.
#[derive(Default)]
pub(crate) struct DragState {
    /// The offer of the drag in progress, or of the last drop (kept so `drag_accepted` still
    /// answers); `None` after a leave.
    offer: Option<Arc<DragOffer>>,
    /// The node that last heard the drag.
    target: Option<NodeId>,
    active: bool,
    /// Whether `file_hover` was fired for this drag, so a leave knows to cancel it.
    file_hover: bool,
}

impl DragState {
    /// Whether a drag is over the window (and no drop or leave has ended it).
    pub(crate) fn in_progress(&self) -> bool {
        self.active
    }

    /// The type and action the app accepted last, as `(mime, action)`.
    pub(crate) fn accepted(&self) -> Option<(String, &'static str)> {
        let (mime, action) = self.offer.as_ref()?.accepted()?;
        Some((mime, action.name()))
    }
}

/// What moving the pointer onto `new` does: the node that hears `drag_leave` (if another heard
/// the drag before) and whether `new` hears `drag_enter`.
pub(crate) fn transition<T: PartialEq + Copy>(prev: Option<T>, new: T) -> (Option<T>, bool) {
    match prev {
        Some(p) if p == new => (None, false),
        other => (other, true),
    }
}

fn point_args(offer: &Arc<DragOffer>, generation: u64, e: &mut crate::event::Event) {
    e.mimes = Some(offer.mimes().to_vec());
    e.actions = Some(
        offer
            .actions()
            .iter()
            .map(|a| a.name().to_string())
            .collect(),
    );
    e.offer = Some(offer.clone());
    e.over_generation = generation;
}

fn send(
    ctx: &NodeContext<'_>,
    py: Python<'_>,
    kind: EventType,
    target: NodeId,
    offer: &Arc<DragOffer>,
    at: Option<Point>,
) {
    listeners::deliver(ctx, py, kind, target, at, |e| point_args(offer, 0, e));
}

/// Whether `offer` is still the window's drag: a handler may have started another through a
/// nested `simulate`, and then this step must not write the window's state.
fn current(io: &WindowIo<'_>, offer: &Arc<DragOffer>) -> bool {
    io.window
        .drag
        .borrow()
        .offer
        .as_ref()
        .is_some_and(|o| Arc::ptr_eq(o, offer))
}

fn file_events(io: &WindowIo<'_>, paths: Vec<PathBuf>, at: Point, drop: bool) {
    for path in paths {
        let event = if drop {
            InputEvent::FileDropped { path, position: at }
        } else {
            InputEvent::FileHovered { path, position: at }
        };
        crate::files::queue(io, &event);
    }
}

/// Moves the drag onto the node under `at`, with the `drag_leave` / `drag_enter` that takes.
/// `None` if a handler replaced the drag meanwhile.
fn retarget(
    ctx: &NodeContext<'_>,
    io: &WindowIo<'_>,
    root: NodeId,
    py: Python<'_>,
    offer: &Arc<DragOffer>,
    at: Point,
) -> Option<NodeId> {
    let new = ctx.tree.borrow().hit_test_input(root, at).unwrap_or(root);
    let prev = io.window.drag.borrow().target;
    let (leave, enter) = transition(prev, new);
    if let Some(old) = leave {
        send(ctx, py, EventType::DragLeave, old, offer, Some(at));
        if !current(io, offer) {
            return None;
        }
    }
    if enter {
        io.window.drag.borrow_mut().target = Some(new);
        offer.clear_accepted();
        send(ctx, py, EventType::DragEnter, new, offer, Some(at));
        if !current(io, offer) {
            return None;
        }
    }
    Some(new)
}

/// Starts a drag with `offer`; a drag it replaces has its payload dropped.
fn begin(io: &WindowIo<'_>, offer: Arc<DragOffer>) {
    let mut state = io.window.drag.borrow_mut();
    if let Some(old) = &state.offer {
        old.close();
    }
    *state = DragState {
        offer: Some(offer),
        target: None,
        active: true,
        file_hover: false,
    };
}

/// Runs one step of a drag. `offer` is the new drag's offer, given when the step starts one
/// (`drag_enter`, or a `drag_over` / `drop` with none in progress); `at` is the pointer in window
/// coordinates (a leave ignores it). The offer's payload is dropped when the drop's handlers have
/// returned, on a leave, and when another drag replaces it.
pub(crate) fn run(
    ctx: &NodeContext<'_>,
    io: &WindowIo<'_>,
    root: NodeId,
    py: Python<'_>,
    phase: Phase,
    offer: Option<Arc<DragOffer>>,
    at: Point,
) {
    if let Some(offer) = offer {
        begin(io, offer);
    }
    let Some(offer) = io.window.drag.borrow().offer.clone() else {
        return;
    };
    match phase {
        Phase::Leave => {
            let (target, hovered) = {
                let mut state = io.window.drag.borrow_mut();
                let was = (state.target.take(), state.file_hover);
                state.active = false;
                state.file_hover = false;
                state.offer = None;
                was
            };
            offer.clear_accepted();
            if let Some(target) = target {
                send(ctx, py, EventType::DragLeave, target, &offer, None);
            }
            offer.close();
            if hovered {
                crate::files::queue(io, &InputEvent::FileHoverCancelled);
                crate::files::flush(ctx, io, root, py);
            }
        }
        Phase::Enter | Phase::Over | Phase::Drop => {
            let fresh = io.window.drag.borrow().target.is_none();
            let Some(target) = retarget(ctx, io, root, py, &offer, at) else {
                return;
            };
            if fresh && phase != Phase::Drop {
                let paths = offer.file_paths();
                if !paths.is_empty() {
                    io.window.drag.borrow_mut().file_hover = true;
                    file_events(io, paths, at, false);
                    crate::files::flush(ctx, io, root, py);
                    if !current(io, &offer) {
                        return;
                    }
                }
            }
            match phase {
                Phase::Over => {
                    let generation = offer.begin_over();
                    listeners::deliver(ctx, py, EventType::DragOver, target, Some(at), |e| {
                        point_args(&offer, generation, e)
                    });
                    accept_files_by_default(ctx, io, &offer, generation);
                    offer.end_over();
                }
                Phase::Drop => {
                    send(ctx, py, EventType::Drop, target, &offer, Some(at));
                    if !current(io, &offer) {
                        return;
                    }
                    {
                        let mut state = io.window.drag.borrow_mut();
                        state.active = false;
                        state.target = None;
                        state.file_hover = false;
                    }
                    let paths = offer.file_paths();
                    if !paths.is_empty() {
                        file_events(io, paths, at, true);
                        crate::files::flush(ctx, io, root, py);
                    }
                    // The drop is over: the payload goes, only the answer stays.
                    offer.close();
                }
                _ => {}
            }
        }
    }
}

/// The action to answer a `text/uri-list` offer with when the app listens for `file_drop` and
/// gave no answer of its own: `copy` if the source allows it, else the first it allows.
fn default_file_action(actions: &[DropAction]) -> Option<DropAction> {
    [DropAction::Copy, DropAction::Move, DropAction::Link]
        .into_iter()
        .find(|a| actions.contains(a))
}

/// An app written for `file_drop` never heard of `accept`; its drops must still land. When a
/// `drag_over` ended without an answer, the offer lists `text/uri-list` and a `file_drop`
/// listener exists (on the window or on any node), the offer is accepted as `text/uri-list`.
/// Called inside the `drag_over` of `generation`.
fn accept_files_by_default(
    ctx: &NodeContext<'_>,
    io: &WindowIo<'_>,
    offer: &DragOffer,
    generation: u64,
) {
    if offer.accepted().is_some() || !offer.lists(engine_core::dnd::URI_LIST_MIME) {
        return;
    }
    let Some(action) = default_file_action(offer.actions()) else {
        return;
    };
    let listening = io
        .listeners
        .borrow()
        .contains_key(&WindowEventType::FileDrop)
        || ctx
            .handlers
            .borrow()
            .keys()
            .any(|(_, key)| *key == HandlerKey::Listener(EventType::FileDrop));
    if listening {
        let _ = offer.accept(generation, engine_core::dnd::URI_LIST_MIME, action);
    }
}

/// Runs a typed drag the platform reports, as `simulate` runs its own: `true` when `event` was
/// one (`DragEnter`, `DragOver`, `DragLeave`, `DragDrop`), `false` for any other event. The enter
/// is also the first `drag_over`: a compositor may send no motion to a pointer that holds still,
/// and only a `drag_over` can answer. Only an enter starts a drag: a motion or a drop of an offer
/// that is not the window's current drag (it was overtaken by a newer enter; the drop worker of
/// the platform delivers from another thread, so it can arrive late) is ignored and its payload
/// dropped, it never replaces the current drag. A leave of such an offer likewise only drops its
/// payload.
pub(crate) fn from_platform(
    ctx: &NodeContext<'_>,
    io: &WindowIo<'_>,
    root: NodeId,
    event: &InputEvent,
    py: Python<'_>,
) -> bool {
    match event {
        InputEvent::DragEnter { offer, position } => {
            run(
                ctx,
                io,
                root,
                py,
                Phase::Enter,
                Some(offer.0.clone()),
                *position,
            );
            if current(io, &offer.0) {
                run(ctx, io, root, py, Phase::Over, None, *position);
            }
        }
        InputEvent::DragOver { offer, position } => {
            if current(io, &offer.0) {
                run(ctx, io, root, py, Phase::Over, None, *position);
            }
        }
        InputEvent::DragLeave { offer } => {
            if current(io, &offer.0) {
                run(ctx, io, root, py, Phase::Leave, None, Point::ZERO);
            } else {
                offer.0.close();
            }
        }
        InputEvent::DragDrop { offer, position } => {
            if current(io, &offer.0) {
                run(ctx, io, root, py, Phase::Drop, None, *position);
            } else {
                offer.0.close();
            }
        }
        // A drag this window started has ended: the window's `drag_end` (see `drag_out`).
        InputEvent::DragEnded { action } => {
            listeners::deliver_window(io.listeners, py, WindowEventType::DragEnd, |e| {
                e.action = Some(crate::drag_out::action_name(*action).to_string());
            });
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_listener_answers_copy_first_then_what_the_source_allows() {
        use DropAction::{Copy, Link, Move};
        assert_eq!(default_file_action(&[Move, Copy]), Some(Copy));
        assert_eq!(default_file_action(&[Link, Move]), Some(Move));
        assert_eq!(default_file_action(&[Link]), Some(Link));
        assert_eq!(default_file_action(&[]), None);
    }

    #[test]
    fn pointer_moving_between_nodes_leaves_then_enters() {
        assert_eq!(transition(None, 1), (None, true), "first node: enter only");
        assert_eq!(transition(Some(1), 1), (None, false), "same node: nothing");
        assert_eq!(transition(Some(1), 2), (Some(1), true), "leave 1, enter 2");
    }

    #[test]
    fn accepted_reads_what_the_offer_recorded() {
        let offer =
            Arc::new(DragOffer::new(vec!["a/b".into()], vec![DropAction::Move], vec![]).unwrap());
        let state = DragState {
            offer: Some(offer.clone()),
            ..Default::default()
        };
        assert_eq!(state.accepted(), None);
        let generation = offer.begin_over();
        offer.accept(generation, "a/b", DropAction::Move).unwrap();
        assert_eq!(state.accepted(), Some(("a/b".to_string(), "move")));
        assert_eq!(DragState::default().accepted(), None);
    }
}
