//! Read-only views of the tree for a developer inspector: where a node is in the window, what
//! the accessibility builder makes of it, and which node a point reaches. None of them changes
//! the tree (hit testing keeps its answer cache, as it always does, and nothing else).

use super::*;
use std::collections::HashMap;

/// What the accessibility builder computes for one node, in the app's own terms: sizes and
/// positions are one-based like the `set_size`, `pos_in_set` and `level` properties.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessSummary {
    pub label: Option<String>,
    pub description: Option<String>,
    pub value: Option<String>,
    pub numeric_value: Option<f64>,
    /// The state flags that are on, by name: `disabled`, `hidden`, `modal`, `busy`, `invalid`,
    /// `multiselectable`, and `checked`, `unchecked`, `mixed`, `selected`, `expanded`,
    /// `collapsed` where the node has the state.
    pub states: Vec<&'static str>,
    pub set_size: Option<usize>,
    pub position_in_set: Option<usize>,
    pub level: Option<usize>,
    /// The node is exposed as a password input (an obscured `text_input`), whatever role the app
    /// set: the one role the app's `role` property cannot say.
    pub password: bool,
}

impl Tree {
    /// `id`'s box in window coordinates as the bounding box of where it is drawn: layout,
    /// scrolling and every transform of it and its ancestors (a `mirror_in_rtl` flip, a
    /// rotation) applied, the composition hit testing and painting use. `(x, y, width,
    /// height)`; for a node with no transform, the layout box shifted by its ancestors.
    pub fn window_rect(&self, id: NodeId) -> (f64, f64, f64, f64) {
        let layout = self.layout(id);
        let (w, h) = (f64::from(layout.size.width), f64::from(layout.size.height));
        let composed = self.composed_transform(id);
        let bounds = composed.transform_rect_bbox(Rect::new(0.0, 0.0, w, h));
        (bounds.x0, bounds.y0, bounds.width(), bounds.height())
    }

    /// The node being pressed, while a pointer button is down on one.
    pub fn pressed(&self) -> Option<NodeId> {
        self.pressed.map(|(_, id)| id)
    }

    /// The nodes input at `point` reaches, topmost first, then each ancestor up to the root:
    /// the node `hit_test_input` finds (so an open modal layer blocks what is beneath it) and
    /// its ancestors. Empty when the point hits nothing.
    pub fn pick_chain(&self, root: NodeId, point: Point) -> Vec<NodeId> {
        match self.hit_test_input(root, point) {
            Some(hit) => self.ancestors(hit).collect(),
            None => Vec::new(),
        }
    }

    /// What the accessibility builder computes for each node of `root`'s subtree that an
    /// update reaches (visible, with every ancestor up to `root` visible). It is the builder
    /// itself that runs, so the summary cannot disagree with what a screen reader is told.
    pub fn access_summaries(&self, root: NodeId) -> HashMap<NodeId, AccessSummary> {
        if !self.in_access_tree(root) {
            return HashMap::new();
        }
        let mut nodes = Vec::new();
        self.collect_access_nodes(root, 0.0, 0.0, None, &mut nodes);
        nodes
            .into_iter()
            .filter(|(id, _)| id.0 & access::TEXT_PART == 0)
            .map(|(id, node)| (from_access_id(id), summarize(&node)))
            .collect()
    }
}

fn summarize(node: &accesskit::Node) -> AccessSummary {
    use accesskit::Toggled;
    let mut states = Vec::new();
    let mut flag = |on: bool, name: &'static str| {
        if on {
            states.push(name);
        }
    };
    flag(node.is_disabled(), "disabled");
    flag(node.is_hidden(), "hidden");
    flag(node.is_modal(), "modal");
    flag(node.is_busy(), "busy");
    flag(node.invalid().is_some(), "invalid");
    flag(node.is_multiselectable(), "multiselectable");
    match node.toggled() {
        Some(Toggled::True) => states.push("checked"),
        Some(Toggled::False) => states.push("unchecked"),
        Some(Toggled::Mixed) => states.push("mixed"),
        None => {}
    }
    if node.is_selected() == Some(true) {
        states.push("selected");
    }
    match node.is_expanded() {
        Some(true) => states.push("expanded"),
        Some(false) => states.push("collapsed"),
        None => {}
    }
    AccessSummary {
        label: node.label().map(str::to_owned),
        description: node.description().map(str::to_owned),
        value: node.value().map(str::to_owned),
        numeric_value: node.numeric_value(),
        states,
        set_size: node.size_of_set(),
        position_in_set: node.position_in_set().map(|p| p + 1),
        level: node.level().map(|l| l + 1),
        password: node.role() == accesskit::Role::PasswordInput,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{AccessNodeData, Role};
    use peniko::Color;
    use taffy::prelude::{AvailableSpace, Size, auto, length};
    use taffy::style::{Position, Style};

    fn placed(x: f32, y: f32, w: f32, h: f32) -> Style {
        Style {
            position: Position::Absolute,
            inset: taffy::geometry::Rect {
                left: length(x),
                top: length(y),
                right: auto(),
                bottom: auto(),
            },
            size: Size {
                width: length(w),
                height: length(h),
            },
            ..Default::default()
        }
    }

    fn rect_node(tree: &mut Tree, parent: NodeId, style: Style) -> NodeId {
        let id = tree.insert(
            NodeKind::Rect,
            style,
            PaintProperties::new(Color::from_rgba8(9, 9, 9, 255), 0.0, 1.0),
        );
        tree.add_child(parent, id);
        id
    }

    fn scene() -> (Tree, NodeId) {
        let mut tree = Tree::new();
        let root = tree.insert(
            NodeKind::Container,
            placed(0.0, 0.0, 200.0, 200.0),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        (tree, root)
    }

    fn lay_out(tree: &mut Tree, root: NodeId) {
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(200.0),
                height: AvailableSpace::Definite(200.0),
            },
        );
    }

    #[test]
    fn window_rect_is_the_layout_box_shifted_by_ancestors() {
        let (mut tree, root) = scene();
        let outer = rect_node(&mut tree, root, placed(10.0, 20.0, 100.0, 100.0));
        let inner = rect_node(&mut tree, outer, placed(5.0, 7.0, 30.0, 40.0));
        lay_out(&mut tree, root);
        assert_eq!(tree.window_rect(outer), (10.0, 20.0, 100.0, 100.0));
        assert_eq!(tree.window_rect(inner), (15.0, 27.0, 30.0, 40.0));
        let (x, y) = tree.absolute_position(inner);
        assert_eq!((x, y), (15.0, 27.0), "the same path as absolute_position");
    }

    #[test]
    fn window_rect_follows_a_mirror_flip() {
        let (mut tree, root) = scene();
        let flipped = rect_node(&mut tree, root, placed(10.0, 20.0, 100.0, 50.0));
        tree.set_direction(root, Some(crate::direction::Direction::RightToLeft.into()));
        tree.set_mirror_in_rtl(flipped, true);
        lay_out(&mut tree, root);
        let (x, y, w, h) = tree.window_rect(flipped);
        assert_eq!((w, h), (100.0, 50.0));
        assert_eq!(y, 20.0);
        assert_eq!(
            x,
            tree.absolute_position(flipped).0,
            "left edge of the image"
        );
    }

    #[test]
    fn pick_chain_runs_from_the_topmost_node_to_the_root() {
        let (mut tree, root) = scene();
        let below = rect_node(&mut tree, root, placed(0.0, 0.0, 100.0, 100.0));
        let above = rect_node(&mut tree, root, placed(50.0, 50.0, 100.0, 100.0));
        lay_out(&mut tree, root);
        let hovered = tree.hovered();
        assert_eq!(
            tree.pick_chain(root, Point::new(60.0, 60.0)),
            vec![above, root]
        );
        assert_eq!(
            tree.pick_chain(root, Point::new(10.0, 10.0)),
            vec![below, root]
        );
        assert!(tree.pick_chain(root, Point::new(500.0, 500.0)).is_empty());
        assert_eq!(tree.hovered(), hovered, "picking leaves hover alone");
    }

    #[test]
    fn pick_chain_does_not_see_through_a_clip() {
        let (mut tree, root) = scene();
        let clip = rect_node(&mut tree, root, placed(0.0, 0.0, 50.0, 50.0));
        tree.get_mut(clip).unwrap().paint.clip_children = true;
        let overflow = rect_node(&mut tree, clip, placed(40.0, 40.0, 100.0, 100.0));
        lay_out(&mut tree, root);
        // Inside the overflowing child but outside the clip: the clip hides it.
        assert_eq!(tree.pick_chain(root, Point::new(80.0, 80.0)), vec![root]);
        assert_eq!(
            tree.pick_chain(root, Point::new(45.0, 45.0)),
            vec![overflow, clip, root]
        );
    }

    #[test]
    fn a_quarter_turn_swaps_the_rect_and_moves_the_pick() {
        let (mut tree, root) = scene();
        let turned = rect_node(&mut tree, root, placed(50.0, 50.0, 100.0, 20.0));
        tree.get_mut(turned)
            .unwrap()
            .paint
            .node_transform
            .rotation_deg
            .current = 90.0;
        lay_out(&mut tree, root);
        let (x, y, w, h) = tree.window_rect(turned);
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(close(x, 90.0) && close(y, 10.0) && close(w, 20.0) && close(h, 100.0));
        // The unturned box covers (60, 60) only through its old, wide shape.
        assert_eq!(
            tree.pick_chain(root, Point::new(100.0, 20.0)),
            vec![turned, root]
        );
        assert_eq!(tree.pick_chain(root, Point::new(60.0, 60.0)), vec![root]);
    }

    #[test]
    fn an_invisible_root_or_ancestor_leaves_nothing_in_the_update() {
        let (mut tree, root) = scene();
        let outer = rect_node(&mut tree, root, placed(0.0, 0.0, 50.0, 50.0));
        let inner = rect_node(&mut tree, outer, placed(0.0, 0.0, 10.0, 10.0));
        lay_out(&mut tree, root);
        tree.get_mut(outer).unwrap().visible = false;
        assert!(tree.access_summaries(outer).is_empty());
        assert!(tree.access_summaries(inner).is_empty());
        assert!(tree.access_summaries(root).contains_key(&root));
    }

    #[test]
    fn an_obscured_field_summary_is_a_password_without_a_value() {
        use crate::TextFieldState;
        let (mut tree, root) = scene();
        let mut state = TextFieldState::new("hunter2", "Roboto", 400.0, 16.0);
        state.obscured = true;
        let field = tree.insert(
            NodeKind::TextField(Box::new(state)),
            placed(0.0, 0.0, 20.0, 20.0),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        tree.add_child(root, field);
        tree.set_access(field, AccessNodeData::new(Role::TextInput));
        lay_out(&mut tree, root);
        let s = &tree.access_summaries(root)[&field];
        assert!(s.password);
        assert_eq!(s.value, None);
    }

    #[test]
    fn access_summaries_come_from_the_builder() {
        let (mut tree, root) = scene();
        let button = rect_node(&mut tree, root, placed(0.0, 0.0, 20.0, 20.0));
        let hidden = rect_node(&mut tree, root, placed(0.0, 0.0, 20.0, 20.0));
        let mut access = AccessNodeData::new(Role::Button);
        access.label = Some("Save".into());
        access.description = Some("writes the file".into());
        access.set_size = Some(4);
        access.pos_in_set = Some(2);
        access.states.disabled = true;
        tree.set_access(button, access);
        tree.get_mut(hidden).unwrap().visible = false;
        lay_out(&mut tree, root);
        let summaries = tree.access_summaries(root);
        let s = &summaries[&button];
        assert_eq!(s.label.as_deref(), Some("Save"));
        assert_eq!(s.description.as_deref(), Some("writes the file"));
        assert_eq!((s.set_size, s.position_in_set), (Some(4), Some(2)));
        assert_eq!(s.states, vec!["disabled"]);
        assert!(
            !summaries.contains_key(&hidden),
            "an invisible node is not in the update"
        );
    }
}
