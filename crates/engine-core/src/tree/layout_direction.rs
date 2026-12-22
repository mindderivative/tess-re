//! Layout direction on the tree: a node's `direction` resolved down its subtree, handed to
//! taffy (which mirrors flex rows, the cross axis of flex columns and grid columns with it),
//! and to the scrollbar (which side `start` and `end` name). See `crate::direction`.

use super::*;
use crate::direction::{
    Direction, DirectionSetting, LogicalEdges, TextDirection, first_strong_direction,
};

impl Tree {
    /// The direction `id` is laid out in: its own `direction`, else its parent's resolved
    /// one, else left to right.
    pub fn resolved_direction(&self, id: NodeId) -> Direction {
        self.nodes
            .get(id)
            .expect("resolved_direction: NodeId not found in this Tree")
            .resolved_direction
    }

    /// Gives `id` a `direction` (`None` inherits its parent's; `Auto` takes it from the first
    /// strong character of its text, else inherits) and resolves it for the node and the
    /// descendants that inherit it.
    pub fn set_direction(&mut self, id: NodeId, direction: Option<DirectionSetting>) {
        if direction == Some(DirectionSetting::Auto) {
            self.nodes.watch_directions();
        }
        self.nodes
            .get_mut(id)
            .expect("set_direction: NodeId not found in this Tree")
            .direction = direction;
        self.refresh_direction(id);
    }

    /// The direction of the first strong character of `id`'s text: its own for a text node,
    /// the content of a text input (its placeholder while that is empty; a masked input, an
    /// `obscured` one or a `secret_input`, never reads its content), and for any other
    /// node the first of its descendants, in tree order, that has one. `None` when there is no
    /// strong character. What `direction="auto"` resolves from; stops at the first strong
    /// character.
    pub fn first_strong_direction(&self, id: NodeId) -> Option<Direction> {
        let node = self.nodes.get(id)?;
        match &node.kind {
            NodeKind::Text(state) => first_strong_direction(&state.content),
            NodeKind::TextField(state) => {
                if state.content.is_empty() {
                    first_strong_direction(&state.placeholder)
                } else if state.password() {
                    // What is hidden must not decide the layout (caret side, scrollbar side).
                    None
                } else {
                    first_strong_direction(&state.content)
                }
            }
            _ => node
                .children
                .iter()
                .find_map(|&child| self.first_strong_direction(child)),
        }
    }

    /// Brings every `auto` direction in line with the text that changed since the last call:
    /// the text nodes and inputs written to are looked at, and the `auto` nodes at or above them
    /// resolve again. A node whose direction does not change is left alone, so typing that keeps
    /// the direction relays nothing out. Runs ahead of each layout pass and at the end of each
    /// input event; free in a tree with no `auto` direction.
    pub fn settle_directions(&mut self) {
        if !self.nodes.directions_watched() {
            return;
        }
        let (all, mut touched) = self.nodes.take_direction_touched();
        self.nodes.set_direction_settling(true);
        if all {
            self.nodes.forget_directions_seen();
            let autos: Vec<NodeId> = self
                .nodes
                .iter()
                .filter(|(_, node)| node.direction == Some(DirectionSetting::Auto))
                .map(|(id, _)| id)
                .collect();
            for id in autos {
                self.refresh_direction(id);
            }
        } else {
            // A node reached a thousand times is looked at once.
            touched.sort_unstable();
            touched.dedup();
            for id in touched {
                let text_bearing = self.nodes.get(id).is_some_and(|node| {
                    matches!(node.kind, NodeKind::Text(_) | NodeKind::TextField(_))
                });
                if !text_bearing {
                    continue;
                }
                #[cfg(test)]
                {
                    self.nodes.direction_scans += 1;
                }
                // Only a text whose own direction differs from what its ancestors were last
                // resolved with can change one of them.
                let own = self.first_strong_direction(id);
                if self.nodes.direction_seen_changed(id, own) {
                    self.walk_auto_directions_above(id);
                }
            }
        }
        self.nodes.set_direction_settling(false);
    }

    /// The `text_direction` that applies to `id`: its own, else its parent's, else `Auto`.
    pub fn resolved_text_direction(&self, id: NodeId) -> TextDirection {
        self.nodes
            .get(id)
            .expect("resolved_text_direction: NodeId not found in this Tree")
            .resolved_text_direction
    }

    /// Gives `id` a `text_direction` (`None` inherits its parent's) and resolves it for the node
    /// and the descendants that inherit it.
    pub fn set_text_direction(&mut self, id: NodeId, setting: Option<TextDirection>) {
        self.nodes
            .get_mut(id)
            .expect("set_text_direction: NodeId not found in this Tree")
            .text_direction = setting;
        self.refresh_text_direction(id);
    }

    /// Brings `id`'s resolved `text_direction` in line with its own setting and its parent's,
    /// hands it to a text node or input, and does the same for the children when it changed.
    /// A node whose value did not change leaves its subtree alone.
    pub(super) fn refresh_text_direction(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get(id) else {
            return;
        };
        let inherited = node
            .parent
            .and_then(|parent| self.nodes.get(parent))
            .map_or(TextDirection::default(), |parent| {
                parent.resolved_text_direction
            });
        let resolved = node.text_direction.unwrap_or(inherited);
        if resolved == node.resolved_text_direction {
            return;
        }
        let node = &mut self.nodes[id];
        node.resolved_text_direction = resolved;
        node.kind.set_base_direction(resolved);
        if matches!(node.kind, NodeKind::Text(_) | NodeKind::TextField(_)) {
            self.push_style(id);
        }
        for index in 0..self.nodes[id].children.len() {
            let child = self.nodes[id].children[index];
            self.refresh_text_direction(child);
        }
    }

    /// Resolves again each `auto` node among `id` and its ancestors: the tree changed shape
    /// below them, or their own text did.
    pub(super) fn refresh_auto_directions_above(&mut self, id: NodeId) {
        if !self.nodes.directions_watched() {
            return;
        }
        self.walk_auto_directions_above(id);
    }

    fn walk_auto_directions_above(&mut self, id: NodeId) {
        let mut at = Some(id);
        while let Some(node_id) = at {
            let Some(node) = self.nodes.get(node_id) else {
                return;
            };
            at = node.parent;
            if node.direction == Some(DirectionSetting::Auto) {
                self.refresh_direction(node_id);
            }
        }
    }

    /// Turns `mirror_in_rtl` on or off for `id`: the node and its subtree paint flipped left
    /// to right about the node's center while its resolved direction is right to left. Only
    /// paint, hit testing and window coordinates follow; nothing is laid out again.
    pub fn set_mirror_in_rtl(&mut self, id: NodeId, mirror: bool) {
        let node = self
            .nodes
            .get_mut(id)
            .expect("set_mirror_in_rtl: NodeId not found in this Tree");
        node.paint.mirror_in_rtl = mirror;
        node.paint.mirrored = mirror && node.resolved_direction.is_rtl();
    }

    /// Replaces `id`'s logical (`start`/`end`) padding, margin and inset, and lays the node
    /// out again with them. Empty edges drop the storage.
    pub fn set_logical_edges(&mut self, id: NodeId, edges: LogicalEdges) {
        self.nodes
            .get_mut(id)
            .expect("set_logical_edges: NodeId not found in this Tree")
            .logical_edges = if edges.is_empty() {
            None
        } else {
            Some(Box::new(edges))
        };
        self.push_style(id);
    }

    /// Brings `id`'s resolved direction in line with its own `direction` (an `auto` one reads
    /// the node's text) and its parent's resolved one; when it changed, hands the new direction to taffy and the node's
    /// scrollbar, and does the same for the children. A node whose direction did not change
    /// leaves its subtree alone, so the common case (a left-to-right tree) costs one
    /// comparison per attach.
    pub(super) fn refresh_direction(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get(id) else {
            return;
        };
        let inherited = node
            .parent
            .and_then(|parent| self.nodes.get(parent))
            .map_or(Direction::default(), |parent| parent.resolved_direction);
        let (setting, current) = (node.direction, node.resolved_direction);
        let resolved = match setting {
            None => inherited,
            Some(DirectionSetting::Fixed(direction)) => direction,
            Some(DirectionSetting::Auto) => {
                if !self.nodes.direction_settling() {
                    self.nodes.forget_directions_seen();
                }
                self.first_strong_direction(id).unwrap_or(inherited)
            }
        };
        if resolved == current {
            return;
        }
        let node = &mut self.nodes[id];
        node.resolved_direction = resolved;
        node.paint.mirrored = node.paint.mirror_in_rtl && resolved.is_rtl();
        if let Some(scroller) = node.kind.scroller_mut() {
            scroller.bar_mut().direction = resolved;
        }
        node.kind.set_text_direction(resolved);
        self.push_style(id);
        for index in 0..self.nodes[id].children.len() {
            let child = self.nodes[id].children[index];
            self.refresh_direction(child);
        }
    }

    /// Whether the tree writes `id`'s `inset` itself, so that a logical `inset_start` or
    /// `inset_end` must not override it: an anchored node, a layer the tree places against
    /// its anchor (`place_layers`), the content of a scroll view and a row of a virtual
    /// list. (The value is kept and applies again when the node is no longer owned, the way
    /// a physical `x` set on an anchored node is overwritten while it is anchored.)
    pub(super) fn owns_inset(&self, id: NodeId) -> bool {
        let node = &self.nodes[id];
        node.anchored.is_some()
            || self.overlays.iter().any(|(layer, meta)| {
                *layer == id && meta.anchor.is_some() && meta.placement.is_some()
            })
            || node.parent.is_some_and(|parent| {
                matches!(
                    self.nodes[parent].kind,
                    NodeKind::ScrollView(_) | NodeKind::VirtualList(_)
                )
            })
    }

    /// The style `id` is laid out with as far as layout properties go: its `layout_style`
    /// with the logical (`start`/`end`) padding, margin and inset laid over it on the sides
    /// its direction gives them. What `get` reads back.
    pub fn effective_layout_style(&self, id: NodeId) -> std::borrow::Cow<'_, Style> {
        let node = self
            .nodes
            .get(id)
            .expect("effective_layout_style: NodeId not found in this Tree");
        let owned = node.logical_edges.is_some() && self.owns_inset(id);
        crate::direction::with_logical(
            &node.layout_style,
            node.logical_edges.as_deref(),
            node.resolved_direction,
            owned,
        )
    }

    /// Pushes `id`'s style again when it has logical edges: what makes the tree own its
    /// inset (an anchor, a parent, a layer) changed, and the edges' inset must follow.
    pub(super) fn resync_logical(&mut self, id: NodeId) {
        if self
            .nodes
            .get(id)
            .is_some_and(|node| node.logical_edges.is_some())
        {
            self.push_style(id);
        }
    }

    /// Drops `id`'s logical insets: the caller writes its inset outright, as a physical
    /// `set` of `x` or `right` does (`position_overlay_over`).
    pub(super) fn clear_logical_insets(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get_mut(id) else {
            return;
        };
        if let Some(logical) = node.logical_edges.as_deref_mut() {
            logical.inset = Default::default();
            if logical.is_empty() {
                node.logical_edges = None;
            }
        }
    }

    /// Hands taffy `id`'s style again, as `laid_out_style` makes it from the node's own.
    fn push_style(&mut self, id: NodeId) {
        self.dirty = true;
        let taffy_node = *self
            .taffy_nodes
            .get(id)
            .expect("push_style: NodeId not found in this Tree");
        let owned = self.owns_inset(id);
        let node = &self.nodes[id];
        let style = layout::laid_out_style(
            &node.kind,
            &node.layout_style,
            node.logical_edges.as_deref(),
            node.resolved_direction,
            owned,
        );
        self.taffy
            .set_style(taffy_node, style)
            .expect("push_style: taffy rejected the style update");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::ScrollViewState;
    use crate::scrollbar::ScrollAxis;
    use crate::scrollbar_props::Edge;
    use peniko::Color;
    use std::time::Duration;
    use taffy::prelude::{FlexDirection, LengthPercentage, LengthPercentageAuto};

    const RTL: Direction = Direction::RightToLeft;
    const LTR: Direction = Direction::LeftToRight;

    fn paint() -> PaintProperties {
        PaintProperties::new(Color::from_rgba8(255, 0, 0, 255), 0.0, 1.0)
    }

    /// A flex row `width` wide.
    fn row(tree: &mut Tree, width: f32) -> NodeId {
        let style = Style {
            display: taffy::Display::Flex,
            flex_direction: FlexDirection::Row,
            size: Size {
                width: length(width),
                height: length(50.0),
            },
            ..Default::default()
        };
        tree.insert(NodeKind::Container, style, paint())
    }

    /// A 100 by 50 box in `parent`.
    fn boxed(tree: &mut Tree, parent: NodeId) -> NodeId {
        let style = Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        };
        let id = tree.insert(NodeKind::Rect, style, paint());
        tree.add_child(parent, id);
        id
    }

    /// A row 400 wide with three boxes.
    fn row_of_three(tree: &mut Tree) -> (NodeId, Vec<NodeId>) {
        let root = row(tree, 400.0);
        let kids = (0..3).map(|_| boxed(tree, root)).collect();
        (root, kids)
    }

    fn lay(tree: &mut Tree, root: NodeId) {
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(400.0),
                height: AvailableSpace::Definite(50.0),
            },
        );
    }

    fn xs(tree: &Tree, ids: &[NodeId]) -> Vec<f32> {
        ids.iter().map(|&id| tree.layout(id).location.x).collect()
    }

    fn bar_edge(tree: &Tree, view: NodeId) -> Edge {
        let node = tree.get(view).expect("the view");
        node.kind
            .scroller()
            .expect("a scroll view")
            .metrics()
            .edge(ScrollAxis::Vertical)
    }

    #[test]
    fn a_tree_is_left_to_right_until_a_direction_is_set() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [0.0, 100.0, 200.0]);
        for id in kids.iter().chain([&root]) {
            assert_eq!(tree.resolved_direction(*id), LTR);
            assert_eq!(tree.get(*id).unwrap().direction, None);
        }
    }

    #[test]
    fn an_rtl_row_runs_from_the_right() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_direction(root, Some(RTL.into()));
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [300.0, 200.0, 100.0]);
        // Setting it back puts the row where it was.
        tree.set_direction(root, Some(LTR.into()));
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [0.0, 100.0, 200.0]);
    }

    #[test]
    fn a_child_inherits_a_direction_and_a_child_can_override_it() {
        let mut tree = Tree::new();
        let outer = row(&mut tree, 400.0);
        let (mid, kids) = {
            let mid = row(&mut tree, 400.0);
            tree.add_child(outer, mid);
            let kids: Vec<NodeId> = (0..3).map(|_| boxed(&mut tree, mid)).collect();
            (mid, kids)
        };
        tree.set_direction(outer, Some(RTL.into()));
        assert_eq!(tree.resolved_direction(mid), RTL);
        assert_eq!(
            tree.get(mid).unwrap().direction,
            None,
            "inherited, not copied"
        );
        lay(&mut tree, outer);
        assert_eq!(xs(&tree, &kids), [300.0, 200.0, 100.0]);

        tree.set_direction(mid, Some(LTR.into()));
        assert_eq!(tree.resolved_direction(outer), RTL);
        assert_eq!(tree.resolved_direction(mid), LTR);
        assert_eq!(tree.resolved_direction(kids[0]), LTR);
        lay(&mut tree, outer);
        assert_eq!(xs(&tree, &kids), [0.0, 100.0, 200.0]);

        // `None` inherits again.
        tree.set_direction(mid, None);
        assert_eq!(tree.resolved_direction(kids[2]), RTL);
        lay(&mut tree, outer);
        assert_eq!(xs(&tree, &kids), [300.0, 200.0, 100.0]);
    }

    #[test]
    fn a_node_moved_under_another_parent_takes_that_parents_direction() {
        let mut tree = Tree::new();
        let rtl_root = row(&mut tree, 400.0);
        let ltr_root = row(&mut tree, 400.0);
        tree.set_direction(rtl_root, Some(RTL.into()));
        let mid = row(&mut tree, 400.0);
        let kid = boxed(&mut tree, mid);
        tree.add_child(rtl_root, mid);
        assert_eq!(tree.resolved_direction(kid), RTL);
        // A move is an add under the new parent.
        tree.add_child(ltr_root, mid);
        assert_eq!(tree.resolved_direction(mid), LTR);
        assert_eq!(tree.resolved_direction(kid), LTR);
        lay(&mut tree, ltr_root);
        assert_eq!(xs(&tree, &[kid]), [0.0]);
        tree.add_child(rtl_root, mid);
        assert_eq!(tree.resolved_direction(kid), RTL);
        lay(&mut tree, rtl_root);
        assert_eq!(xs(&tree, &[kid]), [300.0]);
    }

    #[test]
    fn logical_padding_lands_on_the_start_side_of_the_direction() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_logical_edges(
            root,
            LogicalEdges {
                padding: [Some(LengthPercentage::length(20.0)), None],
                ..Default::default()
            },
        );
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [20.0, 120.0, 220.0]);
        // The same padding is the right one in an RTL row, where the row starts.
        tree.set_direction(root, Some(RTL.into()));
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [280.0, 180.0, 80.0]);
        let node = tree.get(root).unwrap();
        let effective = tree.effective_layout_style(root);
        assert_eq!(effective.padding.right, LengthPercentage::length(20.0));
        assert_eq!(
            node.layout_style.padding.right, node.layout_style.padding.left,
            "the physical style is not rewritten"
        );
    }

    #[test]
    fn logical_margin_is_the_start_margin_of_a_child() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_logical_edges(
            kids[0],
            LogicalEdges {
                margin: [Some(LengthPercentageAuto::length(10.0)), None],
                ..Default::default()
            },
        );
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [10.0, 110.0, 210.0]);
        tree.set_direction(root, Some(RTL.into()));
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [290.0, 190.0, 90.0]);
    }

    #[test]
    fn the_scrollbar_end_side_follows_the_resolved_direction() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let style = Style {
            size: Size {
                width: length(200.0),
                height: length(50.0),
            },
            ..Default::default()
        };
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(false)),
            style,
            paint(),
        );
        tree.add_child(root, view);
        assert_eq!(bar_edge(&tree, view), Edge::Far, "end is the right in ltr");
        tree.set_direction(root, Some(RTL.into()));
        assert_eq!(bar_edge(&tree, view), Edge::Near, "and the left in rtl");
        tree.set_direction(root, None);
        assert_eq!(bar_edge(&tree, view), Edge::Far);
    }

    /// A 200 by 100 scroll view of both axes over a 800 by 400 box (the gutter is 12), the
    /// bar sides named as given, laid out in `direction`; returns the content's box and
    /// the scroll range of each axis.
    fn scroll_view_layout(
        side_v: &str,
        side_h: &str,
        rtl: bool,
        content_edges: Option<LogicalEdges>,
    ) -> ((f32, f32, f32, f32), [Option<f64>; 2]) {
        use crate::scrollbar::ScrollOrientation;
        use crate::scrollbar_props::{Prop, Value};
        let mut state = ScrollViewState::new(false);
        state.set_orientation(ScrollOrientation::Both);
        for (prop, name) in [(Prop::SideV, side_v), (Prop::SideH, side_h)] {
            let index = prop
                .choices()
                .unwrap()
                .iter()
                .position(|n| *n == name)
                .unwrap();
            assert!(
                state
                    .bar
                    .settings
                    .set(prop, Some(Value::Choice(index as u8)))
            );
        }
        let mut tree = Tree::new();
        let view_style = Style {
            size: Size {
                width: length(200.0),
                height: length(100.0),
            },
            ..Default::default()
        };
        let view = tree.insert(NodeKind::ScrollView(state), view_style, paint());
        let content_style = Style {
            size: Size {
                width: length(800.0),
                height: length(400.0),
            },
            ..Default::default()
        };
        let content = tree.insert(NodeKind::Rect, content_style, paint());
        tree.add_child(view, content);
        if let Some(edges) = content_edges {
            tree.set_logical_edges(content, edges);
        }
        if rtl {
            tree.set_direction(view, Some(RTL.into()));
        }
        // The gutter is sized from the last layout, so two passes.
        for _ in 0..2 {
            tree.compute_layout(
                view,
                Size {
                    width: AvailableSpace::Definite(200.0),
                    height: AvailableSpace::Definite(100.0),
                },
            );
        }
        let layout = tree.layout(content);
        (
            (
                layout.location.x,
                layout.location.y,
                layout.size.width,
                layout.size.height,
            ),
            [
                tree.max_scroll_axis(view, ScrollAxis::Horizontal),
                tree.max_scroll_axis(view, ScrollAxis::Vertical),
            ],
        )
    }

    #[test]
    fn an_rtl_scroll_view_lays_its_content_out_as_the_same_bars_do_in_ltr() {
        use crate::scrollbar_props::HORIZONTAL_SIDE_NAMES;
        // In rtl, `end` is the left edge and `start` the right; `left` and `right` are
        // physical. taffy reserves the vertical gutter at the left in rtl whatever the
        // side, so the content must end up where the same physical bar puts it in ltr.
        for (rtl_side, ltr_side) in [
            ("end", "left"),
            ("start", "right"),
            ("left", "left"),
            ("right", "right"),
        ] {
            for side_h in HORIZONTAL_SIDE_NAMES {
                assert_eq!(
                    scroll_view_layout(rtl_side, side_h, true, None),
                    scroll_view_layout(ltr_side, side_h, false, None),
                    "rtl {rtl_side} / {side_h} against ltr {ltr_side}"
                );
            }
        }
        // The numbers: the content starts the gutter in at a left bar, and not at a right one.
        let (content, range) = scroll_view_layout("end", "end", true, None);
        assert_eq!((content.0, content.1), (12.0, 0.0));
        assert_eq!(range[0], Some(612.0));
        let (content, range) = scroll_view_layout("start", "end", true, None);
        assert_eq!((content.0, content.1), (0.0, 0.0));
        assert_eq!(range[0], Some(600.0));
        // And a left-to-right view is as it was.
        let (content, _) = scroll_view_layout("end", "end", false, None);
        assert_eq!((content.0, content.1), (0.0, 0.0));
        let (content, _) = scroll_view_layout("start", "top", false, None);
        assert_eq!((content.0, content.1), (12.0, 12.0));
    }

    #[test]
    fn a_logical_inset_does_not_move_the_content_of_a_scroll_view() {
        let edges = LogicalEdges {
            inset: [Some(LengthPercentageAuto::length(50.0)), None],
            ..Default::default()
        };
        for rtl in [false, true] {
            assert_eq!(
                scroll_view_layout("end", "end", rtl, Some(edges.clone())),
                scroll_view_layout("end", "end", rtl, None),
            );
        }
    }

    /// A 50 by 20 box anchored below a 100 by 50 target, in a row, with `edges` on it.
    fn anchored(edges: Option<LogicalEdges>) -> (Tree, NodeId) {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let target = boxed(&mut tree, root);
        let pop_style = Style {
            size: Size {
                width: length(50.0),
                height: length(20.0),
            },
            ..Default::default()
        };
        let pop = tree.insert(NodeKind::Rect, pop_style, paint());
        tree.add_child(root, pop);
        if let Some(edges) = edges {
            tree.set_logical_edges(pop, edges);
        }
        assert!(tree.set_anchor(
            pop,
            Some(crate::node::Anchored {
                anchor: target,
                placement: crate::overlay::Placement::Below,
                offset: (0.0, 0.0),
                align: crate::overlay::Align::Start,
            }),
        ));
        lay(&mut tree, root);
        (tree, pop)
    }

    #[test]
    fn an_anchored_node_ignores_a_logical_inset_while_it_is_anchored() {
        let edges = LogicalEdges {
            inset: [Some(LengthPercentageAuto::length(77.0)), None],
            ..Default::default()
        };
        let (plain, plain_pop) = anchored(None);
        let (with, pop) = anchored(Some(edges));
        let placed = plain.layout(plain_pop).location;
        assert_eq!((placed.x, placed.y), (0.0, 50.0), "below the target");
        let got = with.layout(pop).location;
        assert_eq!((got.x, got.y), (placed.x, placed.y));
        // The value is kept, and is the node's own again once it is no longer anchored.
        let mut with = with;
        assert!(with.set_anchor(pop, None));
        assert_eq!(
            with.effective_layout_style(pop).inset.left,
            LengthPercentageAuto::length(77.0)
        );
    }

    #[test]
    fn a_layout_animation_starts_from_a_logical_edge_and_takes_its_side_over() {
        use crate::animation::MotionCurve;
        use crate::layout_anim::LayoutProp;
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_logical_edges(
            root,
            LogicalEdges {
                padding: [Some(LengthPercentage::length(20.0)), None],
                ..Default::default()
            },
        );
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids)[0], 20.0);
        let start = Instant::now();
        tree.animate_layout(
            root,
            LayoutProp::PaddingLeft,
            0.0,
            Duration::from_millis(100),
            MotionCurve::Linear,
            start,
            None,
        )
        .expect("it starts from the 20 the layout uses");
        tree.tick_all(start + Duration::from_millis(50));
        let node = tree.get(root).unwrap();
        assert!(
            node.logical_edges.is_none(),
            "the animation took the side over"
        );
        let halfway = LayoutProp::PaddingLeft.read(&node.layout_style).unwrap();
        assert!(
            (halfway - 10.0).abs() < 0.5,
            "from 20, not from 0: {halfway}"
        );
        lay(&mut tree, root);
        assert!((xs(&tree, &kids)[0] - 10.0).abs() <= 1.0);
        tree.tick_all(start + Duration::from_millis(200));
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [0.0, 100.0, 200.0]);
    }

    /// A 100 by 50 box with no parent.
    fn boxed_alone(tree: &mut Tree) -> NodeId {
        let style = Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        };
        tree.insert(NodeKind::Rect, style, paint())
    }

    /// Whether `id` is flipped now.
    fn flipped(tree: &Tree, id: NodeId) -> bool {
        tree.get(id).unwrap().paint.mirrored
    }

    #[test]
    fn mirror_in_rtl_flips_a_node_only_when_it_is_on_and_the_direction_is_rtl() {
        for (direction, mirror, expect) in [
            (LTR, false, false),
            (LTR, true, false),
            (RTL, false, false),
            (RTL, true, true),
        ] {
            let mut tree = Tree::new();
            let node = boxed_alone(&mut tree);
            tree.set_direction(node, Some(direction.into()));
            tree.set_mirror_in_rtl(node, mirror);
            assert_eq!(
                flipped(&tree, node),
                expect,
                "{direction:?} mirror {mirror}"
            );
            let paint = &tree.get(node).unwrap().paint;
            assert_eq!(paint.mirror_in_rtl, mirror, "the setting reads back as set");
            let at = |x, y| paint.local_transform(100.0, 50.0) * peniko::kurbo::Point::new(x, y);
            if expect {
                assert_eq!(at(0.0, 0.0), peniko::kurbo::Point::new(100.0, 0.0));
                assert_eq!(at(100.0, 50.0), peniko::kurbo::Point::new(0.0, 50.0));
                assert_eq!(at(50.0, 25.0), peniko::kurbo::Point::new(50.0, 25.0));
            } else {
                assert_eq!(
                    paint.local_transform(100.0, 50.0),
                    peniko::kurbo::Affine::IDENTITY,
                    "the default is the identity, as before"
                );
            }
        }
    }

    /// A node that is not mirrored has the transform it had before the property existed.
    #[test]
    fn a_node_that_never_mirrors_keeps_its_transform_in_both_directions() {
        let mut tree = Tree::new();
        let node = boxed_alone(&mut tree);
        let paint = &mut tree.get_mut(node).unwrap().paint;
        paint.node_transform.scale.current = 2.0;
        paint.node_transform.translate_x.current = 7.0;
        let before = paint.local_transform(100.0, 50.0);
        tree.set_direction(node, Some(RTL.into()));
        assert_eq!(
            tree.get(node).unwrap().paint.local_transform(100.0, 50.0),
            before
        );
    }

    #[test]
    fn mirror_in_rtl_follows_the_inherited_direction_and_its_changes() {
        let mut tree = Tree::new();
        let outer = row(&mut tree, 400.0);
        let inner = boxed(&mut tree, outer);
        tree.set_mirror_in_rtl(inner, true);
        assert!(!flipped(&tree, inner), "ltr");

        tree.set_direction(outer, Some(RTL.into()));
        assert!(flipped(&tree, inner), "inherited rtl");
        assert!(!flipped(&tree, outer), "the parent never asked");

        tree.set_direction(inner, Some(LTR.into()));
        assert!(!flipped(&tree, inner), "its own ltr wins");
        tree.set_direction(inner, None);
        assert!(flipped(&tree, inner), "inheriting again");

        tree.set_mirror_in_rtl(inner, false);
        assert!(!flipped(&tree, inner));
        tree.set_mirror_in_rtl(inner, true);
        assert!(flipped(&tree, inner));

        // Moved under a left-to-right parent, then back.
        let other = row(&mut tree, 400.0);
        tree.add_child(other, inner);
        assert!(!flipped(&tree, inner), "attached under ltr");
        tree.add_child(outer, inner);
        assert!(flipped(&tree, inner), "attached under rtl");
    }

    #[test]
    fn a_node_created_mirrored_flips_once_it_is_attached_under_rtl() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_direction(root, Some(RTL.into()));
        let late = boxed_alone(&mut tree);
        tree.set_mirror_in_rtl(late, true);
        assert!(!flipped(&tree, late), "detached nodes are ltr");
        tree.add_child(root, late);
        assert!(flipped(&tree, late));
        assert!(kids.iter().all(|&kid| !flipped(&tree, kid)));
    }

    #[test]
    fn mirroring_lays_nothing_out_again() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_direction(root, Some(RTL.into()));
        lay(&mut tree, root);
        let before = xs(&tree, &kids);
        tree.set_mirror_in_rtl(root, true);
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), before, "boxes stay where layout put them");
        assert_eq!(before, [300.0, 200.0, 100.0]);
    }

    #[test]
    fn a_mirrored_group_is_hit_and_positioned_where_it_is_drawn() {
        let mut tree = Tree::new();
        let (root, kids) = row_of_three(&mut tree);
        tree.set_direction(root, Some(RTL.into()));
        lay(&mut tree, root);
        let point = |x| peniko::kurbo::Point::new(x, 25.0);
        // Unmirrored: the first child is the rightmost box, x 300..400.
        assert_eq!(tree.hit_test(root, point(350.0)), Some(kids[0]));
        assert_eq!(
            tree.hit_test(root, point(50.0)),
            Some(root),
            "nothing at the left"
        );
        assert_eq!(tree.absolute_position(kids[0]), (300.0, 0.0));

        tree.set_mirror_in_rtl(root, true);
        // The whole row flipped about its center: the first child is drawn at x 0..100.
        assert_eq!(tree.hit_test(root, point(50.0)), Some(kids[0]));
        assert_eq!(
            tree.hit_test(root, point(350.0)),
            Some(root),
            "nothing at the right now"
        );
        assert_eq!(tree.hit_test(root, point(150.0)), Some(kids[1]));
        assert_eq!(tree.hit_test(root, point(250.0)), Some(kids[2]));
        let (hit, local) = tree.hit_test_local(root, point(50.0)).unwrap();
        assert_eq!(hit, kids[0]);
        assert_eq!(
            local,
            peniko::kurbo::Point::new(50.0, 25.0),
            "its own frame is flipped too"
        );
        // Where a node is drawn: its left edge, whichever side of the flip its origin went to.
        assert_eq!(tree.absolute_position(root), (0.0, 0.0));
        assert_eq!(tree.absolute_position(kids[0]), (0.0, 0.0));
        assert_eq!(tree.absolute_position(kids[2]), (200.0, 0.0));

        // Mirroring a child as well flips it back: the second mirror cancels the first.
        tree.set_mirror_in_rtl(kids[0], true);
        assert_eq!(tree.absolute_position(kids[0]), (0.0, 0.0));
        assert_eq!(tree.hit_test(root, point(50.0)), Some(kids[0]));
    }

    /// A scroll view `view_w` by 50 over a strip of four 100 by 50 boxes (400 wide, the
    /// strip itself left to right whatever the view does), in `direction`. Laid out.
    fn strip_view(
        horizontal: bool,
        direction: Option<Direction>,
    ) -> (Tree, NodeId, NodeId, [NodeId; 4]) {
        let mut tree = Tree::new();
        let view_style = Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        };
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(horizontal)),
            view_style,
            paint(),
        );
        let strip_style = Style {
            display: taffy::Display::Flex,
            flex_direction: FlexDirection::Row,
            size: Size {
                width: length(400.0),
                height: length(50.0),
            },
            ..Default::default()
        };
        let strip = tree.insert(NodeKind::Container, strip_style, paint());
        tree.add_child(view, strip);
        tree.set_direction(strip, Some(LTR.into()));
        let boxes = [(); 4].map(|()| boxed(&mut tree, strip));
        if direction.is_some() {
            tree.set_direction(view, direction.map(Into::into));
        }
        for _ in 0..2 {
            lay_view(&mut tree, view);
        }
        (tree, view, strip, boxes)
    }

    fn lay_view(tree: &mut Tree, view: NodeId) {
        tree.compute_layout(
            view,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(50.0),
            },
        );
    }

    fn offset_x(tree: &Tree, view: NodeId) -> f64 {
        let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
            panic!("a scroll view");
        };
        state.offsets().0
    }

    fn wheel_pixels(tree: &mut Tree, view: NodeId, x: f64) {
        tree.dispatch(
            view,
            InputEvent::Scroll {
                delta: ScrollDelta::Pixels(x, 0.0),
                position: Point::new(50.0, 25.0),
            },
            std::time::Instant::now(),
        );
    }

    #[test]
    fn rtl_scroll_zero_is_the_right_edge_and_the_end_is_the_left_edge() {
        let (mut tree, view, strip, boxes) = strip_view(true, Some(RTL));
        // Offset 0: the strip's right end meets the view's right edge.
        assert_eq!(offset_x(&tree, view), 0.0);
        assert_eq!(tree.scroll_shift(strip), (-300.0, 0.0));
        assert_eq!(tree.absolute_position(strip), (-300.0, 0.0));
        assert_eq!(tree.absolute_position(boxes[3]).0, 0.0);
        assert_eq!(tree.max_scroll(view), Some(300.0));
        // Scrolling toward the end (a positive offset) reveals what is further left.
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 120.0);
        assert_eq!(offset_x(&tree, view), 120.0);
        assert_eq!(tree.scroll_shift(strip), (-180.0, 0.0));
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 1000.0);
        assert_eq!(
            offset_x(&tree, view),
            300.0,
            "clamped to the range, as ever"
        );
        assert_eq!(tree.scroll_shift(strip), (0.0, 0.0));
        assert_eq!(tree.absolute_position(boxes[0]).0, 0.0);
    }

    #[test]
    fn a_left_to_right_scroll_view_is_as_it_was() {
        for direction in [None, Some(LTR)] {
            let (mut tree, view, strip, _) = strip_view(true, direction);
            assert_eq!(tree.scroll_shift(strip), (0.0, 0.0));
            tree.scroll_axis_by(view, ScrollAxis::Horizontal, 120.0);
            assert_eq!(tree.scroll_shift(strip), (-120.0, 0.0));
        }
    }

    #[test]
    fn a_vertical_rtl_scroll_view_does_not_move_sideways() {
        let (mut tree, view, strip, _) = strip_view(false, Some(RTL));
        tree.scroll_axis_by(view, ScrollAxis::Vertical, 10.0);
        assert_eq!(tree.scroll_shift(strip).0, 0.0);
        assert_eq!(tree.physical_sign(view, ScrollAxis::Horizontal), 1.0);
    }

    #[test]
    fn hit_testing_follows_the_mirrored_offset() {
        let (mut tree, view, _, boxes) = strip_view(true, Some(RTL));
        let at = |x: f64| Point::new(x, 25.0);
        assert_eq!(tree.hit_test(view, at(50.0)), Some(boxes[3]));
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 300.0);
        assert_eq!(tree.hit_test(view, at(50.0)), Some(boxes[0]));
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, -150.0);
        assert_eq!(tree.hit_test(view, at(10.0)), Some(boxes[1]));
        assert_eq!(tree.hit_test(view, at(90.0)), Some(boxes[2]));
    }

    #[test]
    fn the_wheel_moves_the_content_the_way_it_looks_in_both_directions() {
        // winit's negative x is the content moving left; one notch is as the view reads it.
        for (direction, from, after) in [(Some(LTR), 150.0, 180.0), (Some(RTL), 150.0, 120.0)] {
            let (mut tree, view, strip, _) = strip_view(true, direction);
            tree.scroll_axis_by(view, ScrollAxis::Horizontal, from);
            let before = tree.absolute_position(strip).0;
            wheel_pixels(&mut tree, view, -30.0);
            assert_eq!(offset_x(&tree, view), after, "{direction:?}");
            assert_eq!(
                tree.absolute_position(strip).0,
                before - 30.0,
                "{direction:?}"
            );
        }
    }

    #[test]
    fn a_flick_coasts_the_way_the_finger_goes() {
        for (direction, from) in [(Some(LTR), 150.0), (Some(RTL), 150.0)] {
            let (mut tree, view, strip, _) = strip_view(true, direction);
            tree.scroll_axis_by(view, ScrollAxis::Horizontal, from);
            let before = tree.absolute_position(strip).0;
            // A finger moving left carries the content left.
            let now = std::time::Instant::now();
            assert!(tree.fling_scroll(strip, peniko::kurbo::Vec2::new(-2000.0, 0.0), now));
            tree.tick_all(now + Duration::from_secs(5));
            assert!(tree.absolute_position(strip).0 < before, "{direction:?}");
        }
    }

    #[test]
    fn arrows_are_visual_and_home_end_are_logical() {
        let (mut tree, view, strip, _) = strip_view(true, Some(RTL));
        // At the start (the right edge) the content cannot move left; Left reveals more.
        assert_eq!(tree.scroll_view_for_key(strip, Key::ArrowRight), None);
        assert_eq!(tree.scroll_view_for_key(strip, Key::ArrowLeft), Some(view));
        assert!(tree.scroll_by_key(view, Key::ArrowLeft));
        assert!(offset_x(&tree, view) > 0.0);
        assert_eq!(tree.scroll_view_for_key(strip, Key::ArrowRight), Some(view));
        let at = tree.absolute_position(strip).0;
        assert!(tree.scroll_by_key(view, Key::ArrowRight));
        assert!(
            tree.absolute_position(strip).0 < at,
            "Right moves the content left"
        );
        // Home is the start edge (the right), End the end (the left).
        assert!(tree.scroll_by_key(view, Key::End));
        assert_eq!(tree.absolute_position(strip).0, 0.0);
        assert!(tree.scroll_by_key(view, Key::Home));
        assert_eq!(tree.absolute_position(strip).0, -300.0);
        // And a left-to-right view reads them the old way.
        let (mut tree, view, strip, _) = strip_view(true, None);
        assert_eq!(tree.scroll_view_for_key(strip, Key::ArrowLeft), None);
        assert_eq!(tree.scroll_view_for_key(strip, Key::ArrowRight), Some(view));
        assert!(tree.scroll_by_key(view, Key::ArrowRight));
        assert!(tree.absolute_position(strip).0 < 0.0);
    }

    #[test]
    fn scroll_into_view_finds_a_box_on_the_left_of_an_rtl_view() {
        let (mut tree, view, _, boxes) = strip_view(true, Some(RTL));
        assert!(tree.scroll_into_view(boxes[0]));
        assert_eq!(offset_x(&tree, view), 300.0);
        assert_eq!(tree.absolute_position(boxes[0]).0, 0.0);
        assert!(!tree.scroll_into_view(boxes[0]), "already in view");
        assert!(tree.scroll_into_view(boxes[3]));
        assert_eq!(offset_x(&tree, view), 0.0);
        assert_eq!(tree.absolute_position(boxes[3]).0, 0.0);
        // A box half out of view moves by the least.
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 50.0);
        assert!(tree.scroll_into_view(boxes[3]));
        assert_eq!(offset_x(&tree, view), 0.0);
        assert!(tree.scroll_into_view(boxes[1]));
        assert_eq!(tree.absolute_position(boxes[1]).0, 0.0);
    }

    #[test]
    fn a_change_of_direction_keeps_the_offset_from_the_start() {
        let (mut tree, view, strip, _) = strip_view(true, None);
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 100.0);
        assert_eq!(tree.scroll_shift(strip).0, -100.0);
        tree.set_direction(view, Some(RTL.into()));
        lay_view(&mut tree, view);
        // Still 100 from the start, which is now the right edge.
        assert_eq!(offset_x(&tree, view), 100.0);
        assert_eq!(tree.scroll_shift(strip).0, -200.0);
        tree.set_direction(view, None);
        lay_view(&mut tree, view);
        assert_eq!(offset_x(&tree, view), 100.0);
        assert_eq!(tree.scroll_shift(strip).0, -100.0);
    }

    #[test]
    fn a_nested_direction_decides_per_scroll_view() {
        let mut tree = Tree::new();
        let root_style = Style {
            display: taffy::Display::Flex,
            flex_direction: FlexDirection::Column,
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        };
        let root = tree.insert(NodeKind::Container, root_style, paint());
        let mut strips = Vec::new();
        for direction in [None, Some(LTR)] {
            let view_style = Style {
                size: Size {
                    width: length(100.0),
                    height: length(50.0),
                },
                ..Default::default()
            };
            let view = tree.insert(
                NodeKind::ScrollView(ScrollViewState::new(true)),
                view_style,
                paint(),
            );
            let (w, h) = (400.0, 50.0);
            let style = Style {
                size: Size {
                    width: length(w),
                    height: length(h),
                },
                ..Default::default()
            };
            let strip = tree.insert(NodeKind::Rect, style, paint());
            tree.add_child(view, strip);
            tree.add_child(root, view);
            tree.set_direction(view, direction.map(Into::into));
            strips.push(strip);
        }
        tree.set_direction(root, Some(RTL.into()));
        for _ in 0..2 {
            tree.compute_layout(
                root,
                Size {
                    width: AvailableSpace::Definite(100.0),
                    height: AvailableSpace::Definite(100.0),
                },
            );
        }
        assert_eq!(tree.scroll_shift(strips[0]).0, -300.0, "inherits rtl");
        assert_eq!(tree.scroll_shift(strips[1]).0, 0.0, "its own ltr");
    }

    /// A 100 by 100 `both` view over a 1000 by 100 content in `direction`: only the
    /// horizontal bar shows.
    fn bar_view(direction: Option<Direction>) -> (Tree, NodeId) {
        let mut state = ScrollViewState::new(false);
        state.set_orientation(crate::scrollbar::ScrollOrientation::Both);
        let mut tree = Tree::new();
        let view_style = Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        };
        let view = tree.insert(NodeKind::ScrollView(state), view_style, paint());
        let content_style = Style {
            size: Size {
                width: length(1000.0),
                height: length(100.0),
            },
            ..Default::default()
        };
        let content = tree.insert(NodeKind::Rect, content_style, paint());
        tree.add_child(view, content);
        tree.set_direction(view, direction.map(Into::into));
        for _ in 0..2 {
            tree.compute_layout(
                view,
                Size {
                    width: AvailableSpace::Definite(100.0),
                    height: AvailableSpace::Definite(100.0),
                },
            );
        }
        (tree, view)
    }

    fn h_thumb(tree: &Tree, view: NodeId) -> crate::scrollbar::Thumb {
        tree.scroll_thumbs(view).unwrap()[ScrollAxis::Horizontal.index()]
            .expect("the horizontal bar shows")
    }

    #[test]
    fn the_horizontal_thumb_is_at_the_right_at_zero_in_rtl_and_mirrors_the_ltr_one() {
        let (mut rtl, rtl_view) = bar_view(Some(RTL));
        let (mut ltr, ltr_view) = bar_view(None);
        let at_zero = h_thumb(&rtl, rtl_view);
        let ltr_at_zero = h_thumb(&ltr, ltr_view);
        assert!(
            (at_zero.thumb.x1 - at_zero.lane.x1).abs() < 1e-9,
            "the end of the lane"
        );
        assert!(at_zero.thumb.x0 > 50.0, "at the right: {:?}", at_zero.thumb);
        assert!(
            ltr_at_zero.thumb.x0 < 50.0,
            "at the left: {:?}",
            ltr_at_zero.thumb
        );
        // Every offset: the rtl thumb is the ltr one at the mirrored offset.
        for offset in [0.0, 100.0, 450.0, 900.0] {
            rtl.scroll_axis_by(
                rtl_view,
                ScrollAxis::Horizontal,
                offset - offset_x(&rtl, rtl_view),
            );
            ltr.scroll_axis_by(
                ltr_view,
                ScrollAxis::Horizontal,
                (900.0 - offset) - offset_x(&ltr, ltr_view),
            );
            assert_eq!(
                h_thumb(&rtl, rtl_view),
                h_thumb(&ltr, ltr_view),
                "at {offset}"
            );
        }
    }

    fn pointer(tree: &mut Tree, root: NodeId, event: fn(Point) -> InputEvent, x: f64, y: f64) {
        tree.dispatch(root, event(Point::new(x, y)), std::time::Instant::now());
    }

    fn down(position: Point) -> InputEvent {
        InputEvent::PointerPressed {
            position,
            button: PointerButton::Primary,
        }
    }

    fn moved(position: Point) -> InputEvent {
        InputEvent::PointerMoved { position }
    }

    fn up(position: Point) -> InputEvent {
        InputEvent::PointerReleased {
            position,
            button: PointerButton::Primary,
        }
    }

    #[test]
    fn dragging_the_thumb_to_the_right_goes_toward_the_start_in_rtl() {
        for (direction, grows) in [(None, true), (Some(RTL), false)] {
            let (mut tree, view) = bar_view(direction);
            tree.scroll_axis_by(view, ScrollAxis::Horizontal, 450.0);
            let thumb = h_thumb(&tree, view);
            let (x, y) = (
                f64::midpoint(thumb.thumb.x0, thumb.thumb.x1),
                f64::midpoint(thumb.thumb.y0, thumb.thumb.y1),
            );
            pointer(&mut tree, view, down, x, y);
            pointer(&mut tree, view, moved, x + 5.0, y);
            let offset = offset_x(&tree, view);
            assert_eq!(offset > 450.0, grows, "{direction:?}: {offset}");
            assert_ne!(offset, 450.0);
            // The thumb itself followed the pointer to the right.
            let after = h_thumb(&tree, view);
            assert!(
                (after.thumb.x0 - (thumb.thumb.x0 + 5.0)).abs() < 1e-6,
                "{after:?}"
            );
            pointer(&mut tree, view, up, x + 5.0, y);
        }
    }

    #[test]
    fn a_press_on_the_lane_pages_toward_the_press_in_either_direction() {
        for direction in [None, Some(RTL)] {
            let (mut tree, view) = bar_view(direction);
            tree.scroll_axis_by(view, ScrollAxis::Horizontal, 450.0);
            let thumb = h_thumb(&tree, view);
            let y = f64::midpoint(thumb.thumb.y0, thumb.thumb.y1);
            // Left of the thumb: what is on the left of the view comes in.
            let before = tree
                .absolute_position(tree.get(view).unwrap().children[0])
                .0;
            pointer(&mut tree, view, down, thumb.thumb.x0 - 3.0, y);
            pointer(&mut tree, view, up, thumb.thumb.x0 - 3.0, y);
            let after = tree
                .absolute_position(tree.get(view).unwrap().children[0])
                .0;
            assert!(after > before, "{direction:?}: {before} -> {after}");
        }
    }

    #[test]
    fn a_snap_in_rtl_settles_on_the_box_nearest_the_right_edge_first() {
        let (mut tree, view, _, _) = strip_view(true, Some(RTL));
        if let Some(NodeKind::ScrollView(state)) = tree.get_mut(view).map(|n| &mut n.kind) {
            state.snap = Some(crate::node::SnapAlign::Start);
        }
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 90.0);
        // The nearest box edge: offset 90 from the right is 10 short of the next box's right
        // edge at 100.
        assert_eq!(tree.snap_target(view), Some(100.0));
    }
    fn text_node(tree: &mut Tree, parent: NodeId) -> NodeId {
        text_of(tree, parent, "123")
    }

    fn text_of(tree: &mut Tree, parent: NodeId, content: &str) -> NodeId {
        let id = tree.insert(
            NodeKind::Text(crate::node::TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 16.0,
                align: crate::node::TextAlign::Start,
                line_height: None,
                options: Default::default(),
            }),
            Style::default(),
            paint(),
        );
        tree.add_child(parent, id);
        id
    }

    fn text_direction(tree: &Tree, id: NodeId) -> Direction {
        match &tree.get(id).unwrap().kind {
            NodeKind::Text(state) => state.options.direction,
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_text_node_is_handed_its_resolved_direction() {
        let mut tree = Tree::new();
        let outer = row(&mut tree, 400.0);
        let before = text_node(&mut tree, outer);
        tree.set_direction(outer, Some(RTL.into()));
        let after = text_node(&mut tree, outer);
        assert_eq!(text_direction(&tree, before), RTL, "set after it was added");
        assert_eq!(
            text_direction(&tree, after),
            RTL,
            "added under an rtl parent"
        );
        tree.set_direction(after, Some(LTR.into()));
        assert_eq!(text_direction(&tree, after), LTR);
        tree.set_direction(outer, None);
        assert_eq!(text_direction(&tree, before), LTR);
    }
    const AUTO: Option<DirectionSetting> = Some(DirectionSetting::Auto);
    const HEBREW: &str = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    const ARABIC: &str = "\u{645}\u{631}\u{62d}\u{628}\u{627}";

    fn set_text(tree: &mut Tree, id: NodeId, content: &str) {
        match &mut tree.get_mut(id).unwrap().kind {
            NodeKind::Text(state) => state.content = content.to_string(),
            _ => unreachable!(),
        }
    }

    fn field_node(tree: &mut Tree, parent: NodeId, content: &str, placeholder: &str) -> NodeId {
        let mut state = crate::node::TextFieldState::new(content, "Roboto", 400.0, 16.0);
        state.placeholder = placeholder.to_string();
        let id = tree.insert(
            NodeKind::TextField(Box::new(state)),
            Style {
                size: Size {
                    width: length(120.0),
                    height: length(24.0),
                },
                ..Default::default()
            },
            paint(),
        );
        tree.add_child(parent, id);
        id
    }

    fn taffy_dirty(tree: &Tree, id: NodeId) -> bool {
        tree.taffy.dirty(tree.taffy_nodes[id]).unwrap()
    }

    /// An auto text node under a parent resolved to `parent`, holding `content`.
    fn auto_text_under(parent: Direction, content: &str) -> Direction {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        tree.set_direction(root, Some(parent.into()));
        let text = text_of(&mut tree, root, content);
        tree.set_direction(text, AUTO);
        tree.resolved_direction(text)
    }

    #[test]
    fn auto_follows_the_first_strong_character_of_a_text_node() {
        assert_eq!(auto_text_under(LTR, HEBREW), RTL);
        assert_eq!(auto_text_under(LTR, ARABIC), RTL);
        assert_eq!(auto_text_under(RTL, "hello"), LTR);
        assert_eq!(auto_text_under(LTR, "hello"), LTR);
        // Neutrals, digits and marks are skipped to the first letter.
        assert_eq!(auto_text_under(LTR, &format!("12 (-) {HEBREW} abc")), RTL);
        assert_eq!(auto_text_under(RTL, &format!("12 (-) abc {HEBREW}")), LTR);
    }

    #[test]
    fn auto_inherits_when_the_text_has_no_strong_character() {
        for parent in [LTR, RTL] {
            assert_eq!(auto_text_under(parent, "123 456"), parent, "digits");
            assert_eq!(auto_text_under(parent, ""), parent, "empty");
            assert_eq!(auto_text_under(parent, " - (!) "), parent, "punctuation");
        }
    }

    #[test]
    fn an_auto_input_reads_its_content_and_its_placeholder_only_while_empty() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let empty = field_node(&mut tree, root, "", HEBREW);
        let filled = field_node(&mut tree, root, "42", HEBREW);
        let latin = field_node(&mut tree, root, "", "name");
        for id in [empty, filled, latin] {
            tree.set_direction(id, AUTO);
        }
        assert_eq!(tree.resolved_direction(empty), RTL, "Hebrew placeholder");
        assert_eq!(
            tree.resolved_direction(filled),
            LTR,
            "digits inherit; the placeholder is not shown"
        );
        assert_eq!(tree.resolved_direction(latin), LTR);
        tree.set_direction(root, Some(RTL.into()));
        assert_eq!(tree.resolved_direction(filled), RTL, "inherited now");
        assert_eq!(
            tree.resolved_direction(latin),
            LTR,
            "its own placeholder wins"
        );
    }

    #[test]
    fn an_auto_container_takes_the_first_strong_text_below_it_in_tree_order() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let outer = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, outer);
        let inner = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(outer, inner);
        text_of(&mut tree, inner, "2024");
        text_of(&mut tree, inner, HEBREW);
        text_of(&mut tree, outer, "later latin");
        tree.set_direction(outer, AUTO);
        assert_eq!(tree.resolved_direction(outer), RTL);
        assert_eq!(
            tree.resolved_direction(inner),
            RTL,
            "inherited from the container"
        );

        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let outer = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, outer);
        text_of(&mut tree, outer, "123");
        tree.set_direction(root, Some(RTL.into()));
        tree.set_direction(outer, AUTO);
        assert_eq!(
            tree.resolved_direction(outer),
            RTL,
            "no strong character below: the parent's direction"
        );
    }

    #[test]
    fn an_explicit_direction_below_an_auto_node_is_kept() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let outer = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, outer);
        let hebrew = text_of(&mut tree, outer, HEBREW);
        let pinned = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(outer, pinned);
        let below = text_of(&mut tree, pinned, "123");
        tree.set_direction(pinned, Some(LTR.into()));
        tree.set_direction(outer, AUTO);
        assert_eq!(tree.resolved_direction(outer), RTL);
        assert_eq!(tree.resolved_direction(hebrew), RTL);
        assert_eq!(tree.resolved_direction(pinned), LTR);
        assert_eq!(tree.resolved_direction(below), LTR);
    }

    #[test]
    fn an_auto_row_mirrors_for_hebrew_and_not_for_latin() {
        let mut tree = Tree::new();
        let (plain, kids) = row_of_three(&mut tree);
        lay(&mut tree, plain);
        let default = xs(&tree, &kids);

        let (latin_row, latin_kids) = row_of_three(&mut tree);
        text_of(&mut tree, latin_row, "abc");
        tree.set_direction(latin_row, AUTO);
        lay(&mut tree, latin_row);
        assert_eq!(xs(&tree, &latin_kids), default, "left to right, as it was");

        let (hebrew_row, hebrew_kids) = row_of_three(&mut tree);
        text_of(&mut tree, hebrew_row, HEBREW);
        tree.set_direction(hebrew_row, AUTO);
        lay(&mut tree, hebrew_row);
        let mirrored: Vec<f32> = default.iter().map(|x| 300.0 - x).collect();
        assert_eq!(xs(&tree, &hebrew_kids), mirrored);
        assert_ne!(mirrored, default);
    }

    #[test]
    fn a_tree_with_no_auto_direction_records_nothing_for_it() {
        let mut tree = Tree::new();
        let (root, _) = row_of_three(&mut tree);
        tree.set_direction(root, Some(RTL.into()));
        let text = text_of(&mut tree, root, "abc");
        set_text(&mut tree, text, HEBREW);
        tree.settle_directions();
        assert!(!tree.nodes.directions_watched());
        assert_eq!(tree.resolved_direction(text), RTL);
    }

    #[test]
    fn changing_the_text_flips_an_auto_node_and_lays_out_again_only_when_it_flips() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let text = text_of(&mut tree, root, "abc");
        tree.set_direction(text, AUTO);
        lay(&mut tree, root);
        assert!(!taffy_dirty(&tree, text));

        set_text(&mut tree, text, HEBREW);
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(text), RTL);
        assert_eq!(
            text_direction(&tree, text),
            RTL,
            "the text is handed it too"
        );
        assert!(taffy_dirty(&tree, text), "the flip lays it out again");
        lay(&mut tree, root);
        assert!(!taffy_dirty(&tree, text));

        // Another Hebrew text, a digit-led one and a Latin tail: still right to left.
        for content in [ARABIC, "7 \u{5d0}", "\u{5d0}bc"] {
            set_text(&mut tree, text, content);
            tree.settle_directions();
            assert_eq!(tree.resolved_direction(text), RTL, "{content}");
            assert!(!taffy_dirty(&tree, text), "unchanged: nothing invalidated");
        }

        set_text(&mut tree, text, "latin");
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(text), LTR);
        assert!(taffy_dirty(&tree, text));
    }

    #[test]
    fn a_layout_pass_settles_text_written_since_the_last_one() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let text = text_of(&mut tree, root, "abc");
        tree.set_direction(text, AUTO);
        set_text(&mut tree, text, HEBREW);
        lay(&mut tree, root);
        assert_eq!(tree.resolved_direction(text), RTL);
    }

    #[test]
    fn typing_into_an_auto_input_flips_it_as_the_first_strong_character_arrives() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let field = field_node(&mut tree, root, "1", "");
        tree.set_direction(field, AUTO);
        tree.set_focus_to(field);
        assert_eq!(tree.resolved_direction(field), LTR);
        let type_text = |tree: &mut Tree, text: &str| {
            tree.dispatch(
                root,
                InputEvent::TextInput(text.to_string()),
                std::time::Instant::now(),
            );
        };
        type_text(&mut tree, "2");
        assert_eq!(tree.resolved_direction(field), LTR, "digits are neutral");
        type_text(&mut tree, "\u{5d0}");
        assert_eq!(tree.resolved_direction(field), RTL);
        type_text(&mut tree, "b");
        assert_eq!(
            tree.resolved_direction(field),
            RTL,
            "the first strong one decides"
        );
    }

    #[test]
    fn an_auto_container_follows_text_added_and_removed_below_it() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let outer = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, outer);
        tree.set_direction(outer, AUTO);
        assert_eq!(tree.resolved_direction(outer), LTR);

        let deep = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(outer, deep);
        let hebrew = text_of(&mut tree, deep, HEBREW);
        assert_eq!(tree.resolved_direction(outer), RTL, "text arrived below");

        tree.detach(deep, hebrew);
        assert_eq!(tree.resolved_direction(outer), LTR, "and left again");
        tree.add_child(deep, hebrew);
        assert_eq!(tree.resolved_direction(outer), RTL);
        tree.remove(hebrew);
        assert_eq!(tree.resolved_direction(outer), LTR, "removed");
    }

    #[test]
    fn an_auto_node_follows_its_parent_when_it_has_no_strong_text_and_when_it_is_moved() {
        let mut tree = Tree::new();
        let rtl_row = row(&mut tree, 400.0);
        tree.set_direction(rtl_row, Some(RTL.into()));
        let ltr_row = row(&mut tree, 400.0);
        let text = text_of(&mut tree, ltr_row, "123");
        tree.set_direction(text, AUTO);
        assert_eq!(tree.resolved_direction(text), LTR);
        tree.detach(ltr_row, text);
        tree.add_child(rtl_row, text);
        assert_eq!(tree.resolved_direction(text), RTL);
        tree.set_direction(rtl_row, None);
        assert_eq!(tree.resolved_direction(text), LTR, "an ancestor changed");
    }
    fn field_state(tree: &mut Tree, id: NodeId) -> &mut crate::node::TextFieldState {
        match &mut tree.get_mut(id).unwrap().kind {
            NodeKind::TextField(state) => state,
            _ => unreachable!(),
        }
    }

    fn masked_field(tree: &mut Tree, parent: NodeId, content: &str, secret: bool) -> NodeId {
        let id = field_node(tree, parent, content, "");
        let state = field_state(tree, id);
        if secret {
            state.secret = Some(Box::new(crate::secret::SecretField::new()));
        } else {
            state.obscured = true;
        }
        id
    }

    #[test]
    fn a_masked_input_never_lets_its_content_decide_the_direction() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let obscured = masked_field(&mut tree, root, HEBREW, false);
        let secret = masked_field(&mut tree, root, HEBREW, true);
        for id in [obscured, secret] {
            tree.set_direction(id, AUTO);
            assert_eq!(
                tree.resolved_direction(id),
                LTR,
                "hidden Hebrew is not read"
            );
        }
        // Its placeholder is shown, and read, only while it is empty.
        for id in [obscured, secret] {
            let state = field_state(&mut tree, id);
            state.placeholder = HEBREW.to_string();
            state.content.set("");
        }
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(obscured), RTL);
        assert_eq!(tree.resolved_direction(secret), RTL);
        for id in [obscured, secret] {
            field_state(&mut tree, id).content.set("\u{2022}\u{2022}");
        }
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(obscured), LTR);
        assert_eq!(tree.resolved_direction(secret), LTR);
    }

    #[test]
    fn a_masked_input_below_an_auto_container_does_not_contribute() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let outer = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, outer);
        masked_field(&mut tree, outer, HEBREW, false);
        masked_field(&mut tree, outer, HEBREW, true);
        let latin = text_of(&mut tree, outer, "abc");
        tree.set_direction(outer, AUTO);
        assert_eq!(
            tree.resolved_direction(outer),
            LTR,
            "Latin is the first readable text"
        );
        set_text(&mut tree, latin, HEBREW);
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(outer), RTL);
    }

    #[test]
    fn an_input_that_is_emptied_reads_its_placeholder_again() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let field = field_node(&mut tree, root, "abc", HEBREW);
        tree.set_direction(field, AUTO);
        assert_eq!(tree.resolved_direction(field), LTR);
        field_state(&mut tree, field).content.set("");
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(field), RTL, "placeholder shown");
        field_state(&mut tree, field).content.set("7");
        tree.settle_directions();
        assert_eq!(
            tree.resolved_direction(field),
            LTR,
            "digits inherit; placeholder hidden"
        );
    }

    #[test]
    fn undo_and_redo_flip_an_auto_input_with_the_text() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let field = field_node(&mut tree, root, "1", "");
        field_state(&mut tree, field).set_history(true);
        tree.set_direction(field, AUTO);
        tree.set_focus_to(field);
        tree.dispatch(
            root,
            InputEvent::TextInput("\u{5d0}".to_string()),
            std::time::Instant::now(),
        );
        assert_eq!(tree.resolved_direction(field), RTL);
        assert!(tree.undo_text_field(field));
        assert_eq!(tree.resolved_direction(field), LTR, "undone");
        assert!(tree.redo_text_field(field));
        assert_eq!(tree.resolved_direction(field), RTL, "redone");
    }

    #[test]
    fn touching_a_node_a_thousand_times_costs_one_look_and_no_resolution() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let text = text_of(&mut tree, root, HEBREW);
        tree.set_direction(root, AUTO);
        assert_eq!(tree.resolved_direction(root), RTL);
        // Seed what the text last gave the ancestors.
        set_text(&mut tree, text, ARABIC);
        tree.settle_directions();
        lay(&mut tree, root);
        let before = tree.nodes.direction_scans;
        let clean = !taffy_dirty(&tree, root);
        for _ in 0..1000 {
            let _ = tree.get_mut(text);
        }
        tree.settle_directions();
        assert_eq!(tree.nodes.direction_scans - before, 1);
        assert_eq!(clean, !taffy_dirty(&tree, root), "no style was pushed");
        assert_eq!(tree.resolved_direction(root), RTL);
    }
    #[test]
    fn a_text_taken_out_and_put_back_decides_by_its_place_in_tree_order() {
        let mut tree = Tree::new();
        let root = row(&mut tree, 400.0);
        let outer = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, outer);
        let hebrew = text_of(&mut tree, outer, HEBREW);
        text_of(&mut tree, outer, "abc");
        tree.set_direction(outer, AUTO);
        assert_eq!(tree.resolved_direction(outer), RTL);
        // Seed what the text gave the container, then take it out and put it back.
        tree.get_mut(hebrew);
        tree.settle_directions();
        tree.detach(outer, hebrew);
        assert_eq!(tree.resolved_direction(outer), LTR);
        tree.add_child(outer, hebrew);
        assert_eq!(
            tree.resolved_direction(outer),
            LTR,
            "now after the Latin text"
        );
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(outer), LTR);
        assert!(tree.insert_child(outer, 0, hebrew));
        assert_eq!(tree.resolved_direction(outer), RTL, "first again");
        tree.settle_directions();
        assert_eq!(tree.resolved_direction(outer), RTL);
    }

    #[test]
    fn text_direction_is_inherited_overridden_and_handed_to_text() {
        let mut tree = Tree::new();
        let outer = row(&mut tree, 400.0);
        let mid = row(&mut tree, 400.0);
        tree.add_child(outer, mid);
        let kid = text_of(&mut tree, mid, "12 ms");
        let base = |tree: &Tree, id| match &tree.get(id).unwrap().kind {
            NodeKind::Text(state) => state.options.base_direction,
            _ => unreachable!(),
        };
        assert_eq!(tree.resolved_text_direction(kid), TextDirection::Auto);
        tree.set_text_direction(outer, Some(TextDirection::Node));
        assert_eq!(tree.resolved_text_direction(mid), TextDirection::Node);
        assert_eq!(base(&tree, kid), TextDirection::Node);
        assert_eq!(tree.get(mid).unwrap().text_direction, None, "inherited");
        tree.set_text_direction(mid, Some(TextDirection::Fixed(RTL)));
        assert_eq!(tree.resolved_text_direction(outer), TextDirection::Node);
        assert_eq!(base(&tree, kid), TextDirection::Fixed(RTL));
        tree.set_text_direction(mid, None);
        assert_eq!(base(&tree, kid), TextDirection::Node);
        // A text node moved under another parent takes that parent's.
        let other = row(&mut tree, 400.0);
        tree.detach(mid, kid);
        assert_eq!(base(&tree, kid), TextDirection::Auto);
        tree.add_child(other, kid);
        assert_eq!(base(&tree, kid), TextDirection::Auto);
        tree.add_child(outer, other);
        assert_eq!(base(&tree, kid), TextDirection::Node);
    }
}
