//! New: tablet and stylus input.
//!
//! A tablet tool's report (`InputEvent::Tablet`) reaches a node as a `tablet` event, bubbling like a
//! pointer event. A hovering tool reports to the node under it; a tool that touches the surface is
//! captured by the node under it until it lifts (`engine_core::TabletRouter`). The engine emulates
//! nothing: no pointer event is made from a tablet event, and the pointer events a compositor
//! sends alongside a pen are not removed (see the guide's "Tablet and stylus").

use engine_core::{InputEvent, NodeId, TabletButtons, TabletPhase};
use pyo3::prelude::*;

use crate::dispatch::WindowIo;
use crate::event::NodeContext;
use crate::listeners::{EventType, deliver, stamp_modifiers};

/// A value from the platform held to its range; anything that is not a number reads as 0.
fn bounded(value: f64, low: f64, high: f64) -> f64 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        0.0
    }
}

/// Routes and delivers one tablet event.
pub(crate) fn process(
    ctx: &NodeContext<'_>,
    io: &WindowIo<'_>,
    root: NodeId,
    event: &InputEvent,
    py: Python<'_>,
) {
    let InputEvent::Tablet {
        position,
        pressure,
        tilt_x,
        tilt_y,
        distance,
        twist,
        tool,
        buttons,
        phase,
    } = *event
    else {
        return;
    };
    // The router is not borrowed while listeners run: one may simulate another event.
    let route = io.window.tablet.borrow_mut().route(
        tool,
        phase,
        buttons,
        || {
            // Input aims as pointer input does: an open modal layer blocks what is beneath it.
            ctx.tree.borrow().hit_test_input(root, position)
        },
        |id| {
            // A node taken out of the tree (`remove`) is still in the arena but no longer hit.
            let tree = ctx.tree.borrow();
            tree.get(id).is_some() && {
                let top = tree.root_of(id);
                top == root || tree.is_layer(top)
            }
        },
    );
    let tilt = (bounded(tilt_x, -90.0, 90.0), bounded(tilt_y, -90.0, 90.0));
    let distance = bounded(distance, 0.0, 1.0);
    let twist = if twist.is_finite() {
        twist.rem_euclid(360.0)
    } else {
        0.0
    };
    let fire = |target: NodeId, phase: TabletPhase, buttons: TabletButtons, pressure: f64| {
        deliver(
            ctx,
            py,
            EventType::Tablet,
            target,
            Some(position),
            |e: &mut crate::event::Event| {
                stamp_modifiers(e);
                e.phase = Some(phase.name().to_string());
                e.tool = Some(tool.name().to_string());
                e.pressure = Some(pressure);
                e.tilt_x = Some(tilt.0);
                e.tilt_y = Some(tilt.1);
                e.distance = Some(distance);
                e.twist = Some(twist);
                e.buttons = Some(buttons.names().into_iter().map(String::from).collect());
            },
        );
    };
    // A stroke this event ends without an `up` of its own gets one first (see `TabletRoute::lift`).
    if let Some(old) = route.lift {
        fire(
            old,
            TabletPhase::Up,
            route.buttons.without(TabletButtons::TIP),
            0.0,
        );
    }
    if let Some(target) = route.target {
        fire(target, phase, route.buttons, bounded(pressure, 0.0, 1.0));
    }
}
