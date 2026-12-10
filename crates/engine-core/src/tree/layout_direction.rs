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
        if let Some(scroller) = node.kind.scroller_mut() {
            scroller.bar_mut().direction = resolved;
        }
        self.push_style(id);
        for index in 0..self.nodes[id].children.len() {
            let child = self.nodes[id].children[index];
            self.refresh_direction(child);
        }
    }

    /// Hands taffy `id`'s style again, as `laid_out_style` makes it from the node's own.
    fn push_style(&mut self, id: NodeId) {
        self.dirty = true;
        let taffy_node = *self
            .taffy_nodes
            .get(id)
            .expect("push_style: NodeId not found in this Tree");
        let node = &self.nodes[id];
        let style = layout::laid_out_style(
            &node.kind,
            &node.layout_style,
            node.logical_edges.as_deref(),
            node.resolved_direction,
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
        let effective = node.effective_layout_style();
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
}
