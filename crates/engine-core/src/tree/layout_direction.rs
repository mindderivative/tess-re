//! Layout direction on the tree: a node's `direction` resolved down its subtree, handed to
//! taffy (which mirrors flex rows, the cross axis of flex columns and grid columns with it),
//! and to the scrollbar (which side `start` and `end` name). See `crate::direction`.

use super::*;
use crate::direction::{Direction, LogicalEdges};

impl Tree {
    /// The direction `id` is laid out in: its own `direction`, else its parent's resolved
    /// one, else left to right.
    pub fn resolved_direction(&self, id: NodeId) -> Direction {
        self.nodes
            .get(id)
            .expect("resolved_direction: NodeId not found in this Tree")
            .resolved_direction
    }

    /// Gives `id` a `direction` (`None` inherits its parent's) and resolves it for the node
    /// and the descendants that inherit it.
    pub fn set_direction(&mut self, id: NodeId, direction: Option<Direction>) {
        self.nodes
            .get_mut(id)
            .expect("set_direction: NodeId not found in this Tree")
            .direction = direction;
        self.refresh_direction(id);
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

    /// Brings `id`'s resolved direction in line with its own `direction` and its parent's
    /// resolved one; when it changed, hands the new direction to taffy and the node's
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
        let resolved = node.direction.unwrap_or(inherited);
        if resolved == node.resolved_direction {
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
        tree.set_direction(root, Some(RTL));
        lay(&mut tree, root);
        assert_eq!(xs(&tree, &kids), [300.0, 200.0, 100.0]);
        // Setting it back puts the row where it was.
        tree.set_direction(root, Some(LTR));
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
        tree.set_direction(outer, Some(RTL));
        assert_eq!(tree.resolved_direction(mid), RTL);
        assert_eq!(
            tree.get(mid).unwrap().direction,
            None,
            "inherited, not copied"
        );
        lay(&mut tree, outer);
        assert_eq!(xs(&tree, &kids), [300.0, 200.0, 100.0]);

        tree.set_direction(mid, Some(LTR));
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
        tree.set_direction(rtl_root, Some(RTL));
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
        tree.set_direction(root, Some(RTL));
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
        tree.set_direction(root, Some(RTL));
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
        tree.set_direction(root, Some(RTL));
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
            tree.set_direction(view, Some(RTL));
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
            tree.set_direction(node, Some(direction));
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
        tree.set_direction(node, Some(RTL));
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

        tree.set_direction(outer, Some(RTL));
        assert!(flipped(&tree, inner), "inherited rtl");
        assert!(!flipped(&tree, outer), "the parent never asked");

        tree.set_direction(inner, Some(LTR));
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
        tree.set_direction(root, Some(RTL));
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
        tree.set_direction(root, Some(RTL));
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
        tree.set_direction(root, Some(RTL));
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
        tree.set_direction(strip, Some(LTR));
        let boxes = [(); 4].map(|()| boxed(&mut tree, strip));
        if direction.is_some() {
            tree.set_direction(view, direction);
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
        tree.set_direction(view, Some(RTL));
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
            tree.set_direction(view, direction);
            strips.push(strip);
        }
        tree.set_direction(root, Some(RTL));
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
        tree.set_direction(view, direction);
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
        let id = tree.insert(
            NodeKind::Text(crate::node::TextState {
                content: "123".to_string(),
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
        tree.set_direction(outer, Some(RTL));
        let after = text_node(&mut tree, outer);
        assert_eq!(text_direction(&tree, before), RTL, "set after it was added");
        assert_eq!(
            text_direction(&tree, after),
            RTL,
            "added under an rtl parent"
        );
        tree.set_direction(after, Some(LTR));
        assert_eq!(text_direction(&tree, after), LTR);
        tree.set_direction(outer, None);
        assert_eq!(text_direction(&tree, before), LTR);
    }
}
