//! Tablet and stylus input: the vocabulary of `InputEvent::Tablet` and the rule that decides which
//! node a tool's events go to.
//!
//! A pen, an eraser or another tablet tool reports a position together with how hard it presses,
//! how far it leans and which of its buttons are held. The engine delivers each report to a node as
//! a `tablet` event and emulates nothing: an app that does not listen gets nothing from a pen
//! beyond what the system's own pointer events already give it.
//!
//! Routing is the same as a pointer's. A tool that is hovering (in proximity, not touching) reports
//! to the node under it. A tool that touches the surface (`Down`) is captured by the node under it
//! until it lifts (`Up`), so a stroke that leaves the node keeps reporting to it. There is one
//! capture per tool kind: a pen and an eraser can be down at once, two pens cannot.

use crate::NodeId;

/// What a tablet tool is, as the tablet reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabletTool {
    Pen,
    Eraser,
    Brush,
    Pencil,
    Airbrush,
    /// A finger on a tablet that senses touch.
    Finger,
    Mouse,
    Lens,
}

impl TabletTool {
    /// Every tool, in the order the docs list them.
    pub const ALL: [TabletTool; 8] = [
        Self::Pen,
        Self::Eraser,
        Self::Brush,
        Self::Pencil,
        Self::Airbrush,
        Self::Finger,
        Self::Mouse,
        Self::Lens,
    ];

    /// The tool's name in Python: `"pen"`, `"eraser"`, ...
    pub fn name(self) -> &'static str {
        match self {
            Self::Pen => "pen",
            Self::Eraser => "eraser",
            Self::Brush => "brush",
            Self::Pencil => "pencil",
            Self::Airbrush => "airbrush",
            Self::Finger => "finger",
            Self::Mouse => "mouse",
            Self::Lens => "lens",
        }
    }

    /// The tool a name (as [`TabletTool::name`] gives it) stands for.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }
}

/// Where a tool is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabletPhase {
    /// The tool came near the surface (hovering).
    ProximityIn,
    /// The tip touched the surface.
    Down,
    /// The tool moved, or one of its values changed, hovering or touching.
    Move,
    /// The tip left the surface; the tool may still hover.
    Up,
    /// The tool went out of range.
    ProximityOut,
}

impl TabletPhase {
    /// Every phase, in the order of a tool's life.
    pub const ALL: [TabletPhase; 5] = [
        Self::ProximityIn,
        Self::Down,
        Self::Move,
        Self::Up,
        Self::ProximityOut,
    ];

    /// The phase's name in Python: `"proximity_in"`, `"down"`, ...
    pub fn name(self) -> &'static str {
        match self {
            Self::ProximityIn => "proximity_in",
            Self::Down => "down",
            Self::Move => "move",
            Self::Up => "up",
            Self::ProximityOut => "proximity_out",
        }
    }

    /// The phase a name (as [`TabletPhase::name`] gives it) stands for.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|phase| phase.name() == name)
    }
}

/// The buttons held on a tool: a bit set of the tip and the two barrel buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletButtons(u8);

impl TabletButtons {
    /// Nothing held.
    pub const NONE: Self = Self(0);
    /// The tip touches the surface.
    pub const TIP: Self = Self(1);
    /// The first button on the barrel.
    pub const BARREL: Self = Self(2);
    /// The second button on the barrel.
    pub const BARREL2: Self = Self(4);

    const NAMES: [(Self, &str); 3] = [
        (Self::TIP, "tip"),
        (Self::BARREL, "barrel"),
        (Self::BARREL2, "barrel2"),
    ];

    /// The set of buttons whose bits are in `bits`, ignoring bits that name no button.
    pub fn from_bits(bits: u8) -> Self {
        Self(bits & 0b111)
    }

    /// The set as bits: tip 1, barrel 2, barrel2 4.
    pub fn bits(self) -> u8 {
        self.0
    }

    /// Whether every button of `other` is in the set.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The set with the buttons of `other` added.
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The set with the buttons of `other` taken out.
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The names of the buttons held, in the order tip, barrel, barrel2.
    pub fn names(self) -> Vec<&'static str> {
        Self::NAMES
            .into_iter()
            .filter(|(button, _)| self.contains(*button))
            .map(|(_, name)| name)
            .collect()
    }

    /// The button a name (`"tip"`, `"barrel"`, `"barrel2"`) stands for.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES
            .into_iter()
            .find(|(_, n)| *n == name)
            .map(|(button, _)| button)
    }
}

/// Where one tablet event goes, from [`TabletRouter::route`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabletRoute {
    /// The node the event is for; `None` when nothing is under a hovering tool, or the node a
    /// touching tool was captured by is gone.
    pub target: Option<NodeId>,
    /// The buttons to report: the event's own, with `TIP` set exactly while the tool is touching
    /// (from the `Down` through the event before `Up`'s), whatever the source said.
    pub buttons: TabletButtons,
    /// A stroke this event ends without an `Up` of its own (the tool went out of range, came back
    /// in range, or touched down again, while it was touching): the node that stroke was captured
    /// by. The caller delivers an `Up` to it first, then the event, so every stroke ends with an
    /// `up`. `None` when there is nothing to end, or the captured node is gone.
    pub lift: Option<NodeId>,
}

/// A window's tablet tools that are touching, and the node each is captured by.
#[derive(Clone, Debug, Default)]
pub struct TabletRouter {
    down: Vec<(TabletTool, Option<NodeId>)>,
}

impl TabletRouter {
    /// Whether `tool` is touching.
    pub fn is_down(&self, tool: TabletTool) -> bool {
        self.down.iter().any(|(t, _)| *t == tool)
    }

    /// Decides where an event of `tool` in `phase` goes. `hit` finds the node under the event's
    /// position (asked only when the event is not routed to a capture); `exists` says whether a
    /// captured node is still in the tree.
    pub fn route(
        &mut self,
        tool: TabletTool,
        phase: TabletPhase,
        buttons: TabletButtons,
        hit: impl FnOnce() -> Option<NodeId>,
        exists: impl Fn(NodeId) -> bool,
    ) -> TabletRoute {
        let slot = self.down.iter().position(|(t, _)| *t == tool);
        let captured = |slot: Option<usize>, down: &[(TabletTool, Option<NodeId>)]| {
            slot.and_then(|i| down[i].1).filter(|id| exists(*id))
        };
        let old = captured(slot, &self.down);
        let (target, touching, lift) = match (phase, slot) {
            (TabletPhase::Down, _) => {
                let target = hit();
                match slot {
                    Some(i) => self.down[i].1 = target,
                    None => self.down.push((tool, target)),
                }
                (target, true, old)
            }
            (TabletPhase::Move, Some(_)) => (old, true, None),
            (TabletPhase::Up, Some(i)) => {
                self.down.remove(i);
                (old, false, None)
            }
            (TabletPhase::ProximityOut, Some(i)) => {
                self.down.remove(i);
                (old, false, old)
            }
            // A tool that is not touching, or one that comes back in range while a stroke is
            // still open (its `Up` was lost): the node under it.
            _ => {
                if let Some(i) = slot {
                    self.down.remove(i);
                }
                (hit(), false, old)
            }
        };
        TabletRoute {
            target,
            buttons: if touching {
                buttons.with(TabletButtons::TIP)
            } else {
                buttons.without(TabletButtons::TIP)
            },
            lift,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InputEvent, NodeKind, PaintProperties, Tree};
    use peniko::Color;
    use peniko::kurbo::Point;
    use std::time::Instant;
    use taffy::Style;

    fn paint() -> PaintProperties {
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0)
    }

    /// `N` distinct node ids from one tree.
    fn ids<const N: usize>() -> [NodeId; N] {
        let mut tree = Tree::new();
        std::array::from_fn(|_| tree.insert(NodeKind::Container, Style::default(), paint()))
    }

    fn route(
        router: &mut TabletRouter,
        tool: TabletTool,
        phase: TabletPhase,
        under: Option<NodeId>,
    ) -> TabletRoute {
        router.route(tool, phase, TabletButtons::NONE, || under, |_| true)
    }

    #[test]
    fn names_round_trip() {
        for tool in TabletTool::ALL {
            assert_eq!(TabletTool::parse(tool.name()), Some(tool));
        }
        for phase in TabletPhase::ALL {
            assert_eq!(TabletPhase::parse(phase.name()), Some(phase));
        }
        assert_eq!(TabletTool::parse("stylus"), None);
        assert_eq!(TabletPhase::parse("hover"), None);
    }

    #[test]
    fn buttons_are_a_set_with_names_in_a_fixed_order() {
        let held = TabletButtons::BARREL2.with(TabletButtons::TIP);
        assert!(held.contains(TabletButtons::TIP));
        assert!(!held.contains(TabletButtons::BARREL));
        assert_eq!(held.names(), vec!["tip", "barrel2"]);
        assert_eq!(held.bits(), 5);
        assert_eq!(TabletButtons::from_bits(0xff).bits(), 7);
        assert_eq!(held.without(TabletButtons::TIP).names(), vec!["barrel2"]);
        assert_eq!(
            TabletButtons::from_name("barrel"),
            Some(TabletButtons::BARREL)
        );
        assert_eq!(TabletButtons::from_name("eraser"), None);
        assert!(TabletButtons::NONE.names().is_empty());
    }

    #[test]
    fn hovering_goes_to_the_node_under_the_tool() {
        let [a, b] = ids();
        let mut router = TabletRouter::default();
        let r = route(
            &mut router,
            TabletTool::Pen,
            TabletPhase::ProximityIn,
            Some(a),
        );
        assert_eq!(r.target, Some(a));
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Move, Some(b));
        assert_eq!(r.target, Some(b));
        assert!(!r.buttons.contains(TabletButtons::TIP));
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Move, None);
        assert_eq!(r.target, None);
    }

    #[test]
    fn a_touching_tool_is_captured_until_it_lifts() {
        let [a, b] = ids();
        let mut router = TabletRouter::default();
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        assert_eq!(r.target, Some(a));
        assert!(r.buttons.contains(TabletButtons::TIP));
        // The stroke leaves `a`: the hit test is not even asked.
        let r = router.route(
            TabletTool::Pen,
            TabletPhase::Move,
            TabletButtons::BARREL,
            || panic!("a captured tool is not hit tested"),
            |_| true,
        );
        assert_eq!(r.target, Some(a));
        assert_eq!(r.buttons.names(), vec!["tip", "barrel"]);
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Up, Some(b));
        assert_eq!(r.target, Some(a));
        assert!(!r.buttons.contains(TabletButtons::TIP));
        assert!(!router.is_down(TabletTool::Pen));
        // Hovering again goes to what is under it.
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Move, Some(b));
        assert_eq!(r.target, Some(b));
    }

    #[test]
    fn the_pen_and_the_eraser_are_captured_separately() {
        let [a, b] = ids();
        let mut router = TabletRouter::default();
        route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        route(&mut router, TabletTool::Eraser, TabletPhase::Down, Some(b));
        let pen = route(&mut router, TabletTool::Pen, TabletPhase::Move, None);
        let eraser = route(&mut router, TabletTool::Eraser, TabletPhase::Move, None);
        assert_eq!((pen.target, eraser.target), (Some(a), Some(b)));
        route(&mut router, TabletTool::Pen, TabletPhase::Up, None);
        assert!(router.is_down(TabletTool::Eraser));
        assert!(!router.is_down(TabletTool::Pen));
    }

    #[test]
    fn a_captured_node_that_left_the_tree_gets_nothing_and_the_stroke_still_ends() {
        let [a] = ids();
        let mut router = TabletRouter::default();
        route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        let gone = |_| false;
        let r = router.route(
            TabletTool::Pen,
            TabletPhase::Move,
            TabletButtons::NONE,
            || panic!("not hit tested"),
            gone,
        );
        assert_eq!(r.target, None);
        assert!(r.buttons.contains(TabletButtons::TIP));
        let r = router.route(
            TabletTool::Pen,
            TabletPhase::Up,
            TabletButtons::NONE,
            || panic!("not hit tested"),
            gone,
        );
        assert_eq!(r.target, None);
        assert!(!router.is_down(TabletTool::Pen));
    }

    #[test]
    fn leaving_range_while_touching_lifts_first() {
        let [a] = ids();
        let mut router = TabletRouter::default();
        route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        let r = route(
            &mut router,
            TabletTool::Pen,
            TabletPhase::ProximityOut,
            None,
        );
        assert_eq!(r.target, Some(a));
        assert_eq!(r.lift, Some(a));
        assert!(!router.is_down(TabletTool::Pen));
        // Leaving range while hovering needs no lift.
        let r = route(
            &mut router,
            TabletTool::Pen,
            TabletPhase::ProximityOut,
            Some(a),
        );
        assert_eq!(r.lift, None);
        assert_eq!(r.target, Some(a));
    }

    #[test]
    fn a_stale_capture_is_dropped_when_the_tool_comes_back_in_range() {
        let [a, b] = ids();
        let mut router = TabletRouter::default();
        route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        let r = route(
            &mut router,
            TabletTool::Pen,
            TabletPhase::ProximityIn,
            Some(b),
        );
        assert_eq!(r.target, Some(b));
        // The old stroke ends with an `up` to the node that held it.
        assert_eq!(r.lift, Some(a));
        assert!(!router.is_down(TabletTool::Pen));
    }

    #[test]
    fn a_second_down_without_an_up_moves_the_capture() {
        let [a, b] = ids();
        let mut router = TabletRouter::default();
        route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(b));
        // The first stroke ends with an `up` to `a` before the new one begins on `b`.
        assert_eq!((r.target, r.lift), (Some(b), Some(a)));
        let r = route(&mut router, TabletTool::Pen, TabletPhase::Move, None);
        assert_eq!((r.target, r.lift), (Some(b), None));
    }

    #[test]
    fn a_lift_is_owed_only_to_a_node_that_is_still_there() {
        let [a, b] = ids();
        let mut router = TabletRouter::default();
        route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        let r = router.route(
            TabletTool::Pen,
            TabletPhase::Down,
            TabletButtons::NONE,
            || Some(b),
            |id| id != a,
        );
        assert_eq!((r.target, r.lift), (Some(b), None));
    }

    #[test]
    fn a_plain_down_and_up_owe_no_lift() {
        let [a] = ids();
        let mut router = TabletRouter::default();
        let down = route(&mut router, TabletTool::Pen, TabletPhase::Down, Some(a));
        let up = route(&mut router, TabletTool::Pen, TabletPhase::Up, None);
        assert_eq!((down.lift, up.lift), (None, None));
    }

    #[test]
    fn the_tree_leaves_a_tablet_event_to_the_window() {
        let mut tree = Tree::new();
        let root = tree.insert(NodeKind::Container, Style::default(), paint());
        let outcome = tree.dispatch(
            root,
            InputEvent::Tablet {
                position: Point::new(5.0, 5.0),
                pressure: 0.5,
                tilt_x: 0.0,
                tilt_y: 0.0,
                distance: 0.0,
                twist: 0.0,
                tool: TabletTool::Pen,
                buttons: TabletButtons::TIP,
                phase: TabletPhase::Down,
            },
            Instant::now(),
        );
        assert_eq!(outcome, crate::DispatchOutcome::None);
    }
}
