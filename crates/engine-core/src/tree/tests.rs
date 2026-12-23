#![allow(clippy::single_range_in_vec_init)] // a fold or a span is one `Range`, as the field stores it

use super::*;
use crate::animation::MotionCurve;
use crate::node::ScrollViewState;
use crate::overlay::Placement;
use peniko::Color;
use std::time::Duration;
use taffy::prelude::{FlexDirection, length};

fn leaf(width: f32, height: f32) -> (NodeKind, Style, PaintProperties) {
    (
        NodeKind::Rect,
        Style {
            size: Size {
                width: length(width),
                height: length(height),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(255, 0, 0, 255), 0.0, 1.0),
    )
}

/// M29 Phase 1 (§5, §6): real regression coverage for the
/// centralized dirty flag -- `take_dirty()` must report `true` after
/// each real category of mutation (structural, paint-property via
/// the `get_mut` chokepoint, animation-tick) and
/// `false` on a `Tree` touched only by read-only calls in between.
#[test]
fn take_dirty_reports_true_after_each_real_mutation_category_and_false_between() {
    let mut tree = Tree::new();
    assert!(
        tree.take_dirty(),
        "a brand new Tree must report dirty once, so the very first frame always paints"
    );
    assert!(
        !tree.take_dirty(),
        "a second read with no mutation in between must report clean"
    );

    // Structural: insert.
    let (kind, style, paint) = leaf(10.0, 10.0);
    let id = tree.insert(kind, style, paint);
    assert!(tree.take_dirty(), "insert must mark the tree dirty");
    assert!(!tree.take_dirty(), "a plain read must not");
    let _ = tree.get(id);
    let _ = tree.focused();
    assert!(
        !tree.take_dirty(),
        "read-only accessors must never mark the tree dirty"
    );

    // Paint-property, via the get_mut chokepoint every raw Node
    // mutation (`animate`, `node.set`, etc.) goes through.
    tree.get_mut(id).unwrap().paint.opacity.current = 0.5;
    assert!(tree.take_dirty(), "get_mut must mark the tree dirty");
    assert!(!tree.take_dirty());

    // Animation-tick: a real mid-flight animation must report dirty
    // via tick_all's own already-computed `any_active`, without a
    // fresh mutation happening inside tick_all's own caller code.
    tree.get_mut(id).unwrap().paint.opacity.animate_to(
        0.0,
        Duration::from_millis(100),
        MotionCurve::Linear,
        Instant::now(),
    );
    tree.take_dirty(); // consume the dirty bit the animate_to's own get_mut just set
    let (any_active, _) = tree.tick_all(Instant::now() + Duration::from_millis(50));
    assert!(
        any_active,
        "the animation must genuinely still be mid-flight"
    );
    assert!(
        tree.take_dirty(),
        "a mid-flight tick_all must mark the tree dirty"
    );

    let (any_active, _) = tree.tick_all(Instant::now() + Duration::from_millis(500));
    assert!(!any_active, "the animation must have completed by now");
    // 0.6.13: the tick that ends an animation sets its final value, which the frame after the
    // last mid-flight one must show: it marks the tree dirty (a hover layer was left faintly on
    // screen when this tick was not drawn).
    assert!(
        tree.take_dirty(),
        "the tick that ends an animation must mark the tree dirty"
    );

    // Then nothing is active: a tick changes nothing and must not mark the tree dirty.
    let (any_active, _) = tree.tick_all(Instant::now() + Duration::from_millis(600));
    assert!(!any_active);
    assert!(
        !tree.take_dirty(),
        "tick_all with nothing active must not mark the tree dirty"
    );
}

#[test]
fn insert_creates_a_parentless_node() {
    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(10.0, 10.0);
    let id = tree.insert(kind, style, paint);

    let node = tree.get(id).expect("just-inserted node must be present");
    assert_eq!(node.id, id);
    assert_eq!(node.parent, None);
    assert!(node.children.is_empty());
}

#[test]
fn remove_drops_a_whole_subtree_and_detaches_from_its_parent() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let root = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);
    tree.add_child(root, child);
    let (k, s, p) = leaf(5.0, 5.0);
    let grandchild = tree.insert(k, s, p);
    tree.add_child(child, grandchild);

    // A sibling that must survive the removal, to prove this isn't
    // just clearing the whole tree.
    let (k, s, p) = leaf(10.0, 10.0);
    let sibling = tree.insert(k, s, p);
    tree.add_child(root, sibling);

    let removed = tree.remove(child);
    assert!(removed, "remove must report true for a real, present id");

    assert!(
        tree.get(child).is_none(),
        "the removed node itself must be gone"
    );
    assert!(
        tree.get(grandchild).is_none(),
        "the whole subtree must be gone, not just its root"
    );
    assert!(
        tree.get(sibling).is_some(),
        "an unrelated sibling must survive"
    );
    assert_eq!(
        tree.get(root).unwrap().children,
        vec![sibling],
        "the parent's own children list must no longer mention the removed node"
    );
}

/// M6 Phase 1 (§8): the trivial cycle case -- a node can't become
/// its own child.
/// Issue #14: `add_child` of a node attached elsewhere moves it --
/// one parent, in both `children` lists and taffy -- rather than
/// leaving it under two parents.
#[test]
fn add_child_moves_an_already_attached_child() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let first = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let second = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);

    tree.add_child(first, child);
    tree.add_child(second, child);
    assert_eq!(tree.get(child).unwrap().parent, Some(second));
    assert!(tree.get(first).unwrap().children.is_empty());
    assert_eq!(tree.get(second).unwrap().children, vec![child]);
    let taffy_children = |tree: &Tree, id| tree.taffy.children(tree.taffy_nodes[id]).unwrap();
    assert!(taffy_children(&tree, first).is_empty());
    assert_eq!(taffy_children(&tree, second).len(), 1);

    tree.add_child(second, child); // onto its own parent: no duplicate
    assert_eq!(tree.get(second).unwrap().children, vec![child]);
}

#[test]
fn try_add_child_rejects_a_node_as_its_own_child() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let a = tree.insert(k, s, p);

    assert!(
        !tree.try_add_child(a, a),
        "attaching a node under itself must be rejected"
    );
    assert_eq!(
        tree.get(a).unwrap().children,
        Vec::<NodeId>::new(),
        "a rejected attach must leave the tree completely untouched"
    );
}

/// The real, multi-level case: attaching an ancestor as a child of
/// its own descendant would corrupt the tree into a cycle no
/// traversal could ever terminate on.
#[test]
fn try_add_child_rejects_an_ancestor_as_a_descendants_child() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let grandparent = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let parent = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);
    tree.add_child(grandparent, parent);
    tree.add_child(parent, child);

    assert!(
        !tree.try_add_child(child, grandparent),
        "attaching grandparent as child's own child must be rejected -- grandparent is \
         already child's ancestor"
    );
    assert_eq!(
        tree.get(child).unwrap().children,
        Vec::<NodeId>::new(),
        "a rejected attach must leave the tree completely untouched"
    );
    assert_eq!(
        tree.get(grandparent).unwrap().parent,
        None,
        "grandparent's own real parent (none) must be unchanged"
    );
}

/// The real, closely-related corruption risk found by reading
/// `add_child` closely (PLAN.md): re-parenting an already-attached
/// node must move it, not duplicate its parent pointer -- the same
/// "`add_child` has no dedup" bug class M4 Phase 7/9 each already
/// found once, now guarded against for `try_add_child`'s own
/// general-purpose reparenting.
#[test]
fn try_add_child_moves_an_already_attached_node_instead_of_duplicating_it() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let old_parent = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let new_parent = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);
    tree.add_child(old_parent, child);

    assert!(tree.try_add_child(new_parent, child));

    assert_eq!(
        tree.get(old_parent).unwrap().children,
        Vec::<NodeId>::new(),
        "the old parent must no longer list the moved child"
    );
    assert_eq!(
        tree.get(new_parent).unwrap().children,
        vec![child],
        "the new parent must list the moved child exactly once"
    );
    assert_eq!(
        tree.get(child).unwrap().parent,
        Some(new_parent),
        "the child's own parent pointer must point at its new parent"
    );
}

/// 0.5.10 (#253): a plain append lands after the content and before the open layers whatever
/// the sibling count, and the content length counts only a parent's own layers.
#[test]
fn appending_counts_content_without_the_open_layers_and_moves_a_present_child_correctly() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let root = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let other = tree.insert(k, s, p);
    let mut content = Vec::new();
    for _ in 0..50 {
        let (k, s, p) = leaf(1.0, 1.0);
        let id = tree.insert(k, s, p);
        tree.add_child(root, id);
        content.push(id);
    }
    // A layer on `root` and one on another parent: only the first is subtracted for `root`.
    for host in [root, other] {
        let (k, s, p) = leaf(5.0, 5.0);
        let layer = tree.insert(k, s, p);
        assert!(tree.show_layer(host, layer, OverlayMeta::default()));
    }
    assert_eq!(tree.content_children(root), &content[..]);
    assert_eq!(tree.content_children(other).len(), 0);
    // An append goes after the content and before the layer.
    let (k, s, p) = leaf(1.0, 1.0);
    let late = tree.insert(k, s, p);
    tree.add_child(root, late);
    content.push(late);
    assert_eq!(tree.content_children(root), &content[..]);
    assert_eq!(tree.get(root).unwrap().children.len(), content.len() + 1);
    // Appending a child that is already there moves it to the end.
    tree.add_child(root, content[0]);
    content.rotate_left(1);
    assert_eq!(tree.content_children(root), &content[..]);
    // And one from another parent is taken from it.
    tree.add_child(other, content[1]);
    assert_eq!(tree.content_children(other), &[content[1]]);
    assert!(!tree.content_children(root).contains(&content[1]));
}

/// M96: `insert_child` reorders siblings by final index, and a move
/// within one tree keeps the node's identity and focus.
#[test]
fn insert_child_reorders_and_keeps_focus_within_a_tree() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let parent = tree.insert(k, s, p);
    let kids: Vec<NodeId> = (0..3)
        .map(|_| {
            let (k, s, p) = leaf(10.0, 10.0);
            let id = tree.insert(k, s, p);
            tree.add_child(parent, id);
            id
        })
        .collect();
    tree.focused = Some(kids[0]);

    assert!(tree.insert_child(parent, 2, kids[0]));
    assert_eq!(
        tree.get(parent).unwrap().children,
        vec![kids[1], kids[2], kids[0]]
    );
    assert!(tree.insert_child(parent, 0, kids[2]));
    assert_eq!(
        tree.get(parent).unwrap().children,
        vec![kids[2], kids[1], kids[0]]
    );
    assert_eq!(
        tree.focused,
        Some(kids[0]),
        "a move within one tree keeps focus"
    );
    let taffy_order: Vec<taffy::NodeId> = tree.taffy.children(tree.taffy_nodes[parent]).unwrap();
    let expected: Vec<taffy::NodeId> = [kids[2], kids[1], kids[0]]
        .iter()
        .map(|&id| tree.taffy_nodes[id])
        .collect();
    assert_eq!(
        taffy_order, expected,
        "taffy's child order follows the tree's"
    );
}

/// M96: moving a subtree into a different, detached tree clears focus
/// held inside it, since it's no longer reachable where it was.
#[test]
fn insert_child_into_another_root_forgets_focus() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let root = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let detached = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);
    tree.add_child(root, child);
    tree.focused = Some(child);

    assert!(tree.insert_child(detached, 0, child));
    assert_eq!(tree.focused, None);
    assert_eq!(tree.root_of(child), detached);
    assert!(
        !tree.insert_child(child, 0, detached),
        "an ancestor can't become a child"
    );
}

/// M96: a collectible subtree lives while anything references any node
/// in it, and is freed once nothing does.
#[test]
fn a_collectible_subtree_is_freed_once_unreferenced() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let root = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);
    tree.add_child(root, child);

    tree.detach_collectible(root);
    assert!(tree.collect_unreferenced(root, |id| id == child).is_empty());
    let freed = tree.collect_unreferenced(child, |_| false);
    assert_eq!(freed.len(), 2);
    assert!(tree.get(root).is_none() && tree.get(child).is_none());
}

/// M96: attaching a collectible root makes it ordinary again, and a
/// node detached the legacy way is never collected.
#[test]
fn attached_and_legacy_detached_nodes_are_never_collected() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let root = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let made = tree.insert(k, s, p);
    tree.detach_collectible(made);
    assert!(tree.try_add_child(root, made));
    assert!(tree.collect_unreferenced(made, |_| false).is_empty());
    assert!(tree.get(made).is_some(), "attached: kept");

    let (k, s, p) = leaf(10.0, 10.0);
    let legacy = tree.insert(k, s, p);
    tree.add_child(root, legacy);
    tree.detach(root, legacy);
    assert!(tree.collect_unreferenced(legacy, |_| false).is_empty());
    assert!(tree.get(legacy).is_some(), "legacy-detached: kept");
}

/// M96: a virtual list shows exactly the rows its viewport meets, adopts
/// a caller-built row, and releases rows scrolled away without freeing
/// them.
#[test]
fn a_virtual_list_adopts_visible_rows_and_releases_the_rest() {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(100, ItemExtent::Fixed(10.0))),
        Style {
            size: Size {
                width: length(50.0),
                height: length(35.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let available = Size {
        width: AvailableSpace::Definite(50.0),
        height: AvailableSpace::Definite(35.0),
    };
    tree.compute_layout(list, available);
    assert_eq!(tree.virtual_list_visible(list), 0..4, "rows 0-3 meet 0..35");

    let rows: Vec<NodeId> = (0..4)
        .map(|idx| {
            let (k, s, p) = leaf(1.0, 1.0);
            let row = tree.insert(k, s, p);
            assert!(tree.virtual_list_adopt(list, idx, row));
            row
        })
        .collect();
    tree.compute_layout(list, available);
    assert_eq!(tree.layout(rows[3]).location.y, 30.0);
    assert_eq!(tree.layout(rows[3]).size.width, 50.0, "full width");

    tree.scroll_virtual_list_by(list, 25.0);
    let visible = tree.virtual_list_visible(list);
    assert_eq!(visible, 2..6);
    let released = tree.virtual_list_release_outside(list, visible);
    assert_eq!(released, vec![rows[0], rows[1]]);
    assert!(
        tree.get(rows[0]).is_some_and(|n| n.parent.is_none()),
        "detached, alive"
    );
}

/// M96: content added while a layer is open goes beneath it, and an
/// anchored layer with no room on its preferred side flips, then shifts
/// to stay inside the root.
#[test]
fn layers_stay_on_top_and_flip_and_shift_to_fit() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(200.0, 100.0);
    let root = tree.insert(k, s, p);
    let (k, mut s, p) = leaf(20.0, 10.0);
    s.position = Position::Absolute;
    s.inset = TaffyRect {
        left: length(190.0),
        top: length(85.0),
        right: auto(),
        bottom: auto(),
    };
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    let (k, s, p) = leaf(50.0, 40.0);
    let layer = tree.insert(k, s, p);
    let meta = OverlayMeta {
        anchor: Some(anchor),
        placement: Some(Placement::Below),
        ..Default::default()
    };
    assert!(tree.show_layer(root, layer, meta));
    let (k, s, p) = leaf(5.0, 5.0);
    let later = tree.insert(k, s, p);
    tree.add_child(root, later);
    assert_eq!(tree.get(root).unwrap().children, vec![anchor, later, layer]);
    assert_eq!(tree.content_children(root), &[anchor, later]);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    assert_eq!(
        tree.overlay_meta(layer).unwrap().placed,
        Some(Placement::Above)
    );
    let at = tree.layout(layer).location;
    assert_eq!(
        (at.x, at.y),
        (150.0, 45.0),
        "above the anchor, shifted inside"
    );
}

#[test]
fn remove_of_an_unknown_id_is_a_harmless_no_op() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let real = tree.insert(k, s, p);
    tree.remove(real); // consume the only real id so it's now stale

    assert!(
        !tree.remove(real),
        "removing an already-removed id must report false, not panic"
    );
}

#[test]
fn absolute_position_accumulates_through_nested_parents() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        padding: taffy::prelude::Rect {
            left: length(5.0),
            top: length(5.0),
            right: length(5.0),
            bottom: length(5.0),
        },
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let inner_style = Style {
        display: taffy::Display::Flex,
        flex_direction: FlexDirection::Row,
        size: Size {
            width: length(200.0),
            height: length(200.0),
        },
        ..Default::default()
    };
    let (_, _, inner_paint) = leaf(0.0, 0.0);
    let inner = tree.insert(NodeKind::Container, inner_style, inner_paint);
    tree.add_child(root, inner);

    // A spacer sibling before the real target, so the target's own
    // parent-relative x is nonzero -- proving real accumulation
    // through two levels, not a coincidence of both being at (0,0).
    let (k, s, p) = leaf(40.0, 40.0);
    let spacer = tree.insert(k, s, p);
    tree.add_child(inner, spacer);
    let (k, s, p) = leaf(40.0, 40.0);
    let target = tree.insert(k, s, p);
    tree.add_child(inner, target);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    // root padding (5,5) + inner's own location (0,0 within root's
    // content box) + spacer's width (40) = target's absolute x.
    let (x, y) = tree.absolute_position(target);
    assert_eq!(x, 5.0 + 40.0);
    assert_eq!(y, 5.0);
}

/// M6 Phase 4 (§8): the real, post-M5-review gap this phase closes --
/// `absolute_position` must report a node's *actual* transformed
/// canvas position, not its plain untransformed layout position, for
/// a node inside an ancestor with a real `transform` -- the same
/// claim `hit_test`/`draw_own` already correctly make (M5 Phase
/// 1/2), now true here too.
#[test]
fn absolute_position_follows_an_ancestor_transform() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(200.0),
            height: length(200.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (_, camera_style, camera_paint) = leaf(200.0, 200.0);
    let camera = tree.insert(NodeKind::Container, camera_style, camera_paint);
    tree.add_child(root, camera);

    let (k, s, p) = leaf(40.0, 40.0);
    let chip = tree.insert(k, s, p);
    tree.add_child(camera, chip);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(200.0),
        },
    );

    // Before any transform: chip sits at its plain local (0,0) --
    // default block layout places the sole child at its parent's
    // origin, matching every other transform test's own established
    // baseline (M5 Phase 1/2).
    assert_eq!(tree.absolute_position(chip), (0.0, 0.0));

    // camera's own transform: scale(2.0) about the origin, then
    // translate by (20, 20) -- chip's local (0,0) maps to canvas
    // (20, 20), not (0, 0).
    tree.get_mut(camera).unwrap().paint.transform.current =
        Affine::translate((20.0, 20.0)) * Affine::scale(2.0);

    assert_eq!(
        tree.absolute_position(chip),
        (20.0, 20.0),
        "absolute_position must report chip's real, transformed canvas position, not \
         its plain untransformed layout position"
    );
}

#[test]
fn open_overlay_positions_below_its_anchor_and_appends_to_root() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (k, s, p) = leaf(80.0, 20.0); // the trigger button, e.g. a menu bar item
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    let (anchor_x, anchor_y) = tree.absolute_position(anchor);
    assert_eq!((anchor_x, anchor_y), (0.0, 0.0));

    let (k, s, p) = leaf(120.0, 60.0); // the dropdown menu surface
    let menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );

    // A second compute_layout is required after open_overlay, per
    // its own doc comment, for the new absolutely-positioned child
    // to actually resolve.
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let menu_layout = tree.layout(menu);
    assert_eq!(
        (menu_layout.location.x, menu_layout.location.y),
        (anchor_x as f32, anchor_y as f32 + 20.0),
        "the menu must land directly below the anchor's own bottom edge"
    );

    assert_eq!(
        tree.get(root).unwrap().children,
        vec![anchor, menu],
        "the overlay must be appended to root's children, after the anchor"
    );

    let meta = tree
        .overlay_meta(menu)
        .expect("the overlay's metadata must be stored, keyed by its own NodeId");
    assert_eq!(meta.anchor, Some(anchor));
    assert!(meta.dismiss_on_outside_click);
    assert!(meta.dismiss_on_escape);
}

#[test]
fn position_overlay_over_covers_an_arbitrary_rect_independent_of_any_anchor() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    // A dock zone's own container -- some arbitrary rect nowhere
    // near the origin, proving this isn't secretly anchor-relative.
    let (k, s, p) = leaf(120.0, 80.0);
    let highlight = tree.insert(k, s, p);
    tree.position_overlay_over(highlight, Rect::new(140.0, 60.0, 260.0, 140.0));

    // Not attached anywhere -- `position_overlay_over` only sets
    // layout_style, matching its own doc comment ("deliberately
    // does not attach content anywhere").
    assert!(tree.get(highlight).unwrap().parent.is_none());

    tree.add_child(root, highlight);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (x, y) = tree.absolute_position(highlight);
    let size = tree.layout(highlight).size;
    assert_eq!(
        (x, y),
        (140.0, 60.0),
        "must land exactly at the rect's own origin"
    );
    assert_eq!(
        (size.width, size.height),
        (120.0, 80.0),
        "must be resized to exactly cover the rect, not keep its own prior size"
    );
}

#[test]
fn close_overlay_detaches_the_node_and_drops_its_metadata() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let (k, s, p) = leaf(80.0, 20.0);
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );

    assert!(tree.close_overlay(menu));
    assert!(
        tree.get(menu).is_some(),
        "M10 Phase 1: the overlay node itself must survive closing -- detached, not \
         destroyed, so `set_context_menu`'s own registered content can be reopened"
    );
    assert!(
        tree.get(menu).unwrap().parent.is_none(),
        "a closed overlay must be genuinely detached from its former parent"
    );
    assert!(
        tree.overlay_meta(menu).is_none(),
        "its metadata must be gone too"
    );
    assert_eq!(
        tree.get(root).unwrap().children,
        vec![anchor],
        "root's children must no longer mention the closed overlay"
    );
    assert!(
        !tree.close_overlay(menu),
        "closing an already-closed overlay must report false"
    );
}

#[test]
fn remove_drops_overlay_metadata_for_removed_overlay_content() {
    // Real regression coverage for the review-found gap: unlike
    // `close_overlay`, `Tree::remove` never cleared `self.overlays`
    // for a removed node that happened to be open overlay content.
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let (k, s, p) = leaf(80.0, 20.0);
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );
    assert!(tree.overlay_meta(menu).is_some());

    assert!(tree.remove(menu));
    assert!(
        tree.overlay_meta(menu).is_none(),
        "removing overlay content directly (not through close_overlay) must still drop \
         its metadata, or a future NodeId reusing that slot would inherit stale overlay \
         bookkeeping"
    );

    // Same real gap, one level up: removing an *ancestor* of open
    // overlay content must reach it too, since `remove` recurses
    // into `root`'s own children first.
    let (k, s, p) = leaf(120.0, 60.0);
    let menu2 = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu2,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );
    assert!(tree.overlay_meta(menu2).is_some());

    assert!(tree.remove(root));
    assert!(
        tree.overlay_meta(menu2).is_none(),
        "removing an ancestor of open overlay content must drop its metadata too"
    );
}

/// M10 Phase 1 (§11.3): a root + anchor (0,0)-(80,20) + a real open
/// overlay `menu`, positioned by `open_overlay` itself directly
/// below the anchor -- (0,20)-(120,80) -- with both `dismiss_on_*`
/// flags set as given, ready for a real dispatch.
fn overlay_scene(
    dismiss_on_outside_click: bool,
    dismiss_on_escape: bool,
) -> (Tree, NodeId, NodeId, NodeId) {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let (k, s, p) = leaf(80.0, 20.0);
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click,
            dismiss_on_escape,
            modal: false,
            ..Default::default()
        },
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    (tree, root, anchor, menu)
}

/// M94: a root with one 50x50 child at (20, 30), laid out.
fn one_child_scene() -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(200.0, 200.0);
    let root = tree.insert(k, s, p);
    let (k, mut s, p) = leaf(50.0, 50.0);
    s.position = taffy::style::Position::Absolute;
    s.inset = taffy::geometry::Rect {
        left: taffy::style::LengthPercentageAuto::length(20.0),
        top: taffy::style::LengthPercentageAuto::length(30.0),
        right: taffy::style::LengthPercentageAuto::auto(),
        bottom: taffy::style::LengthPercentageAuto::auto(),
    };
    let child = tree.insert(k, s, p);
    tree.add_child(root, child);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(200.0),
        },
    );
    (tree, root, child)
}

#[test]
fn window_to_local_and_local_to_window_are_inverses() {
    let (tree, _, child) = one_child_scene();
    let local = tree.window_to_local(child, Point::new(25.0, 40.0));
    assert!((local.x - 5.0).abs() < 1e-9 && (local.y - 10.0).abs() < 1e-9);
    let back = tree.local_to_window(child, local);
    assert!((back.x - 25.0).abs() < 1e-9 && (back.y - 40.0).abs() < 1e-9);
}

#[test]
fn pointer_capture_is_released_when_its_node_is_removed() {
    let (mut tree, _, child) = one_child_scene();
    tree.set_pointer_capture(Some(child));
    assert_eq!(tree.pointer_capture(), Some(child));
    tree.remove(child);
    assert_eq!(tree.pointer_capture(), None);
    // A stale id can't take capture.
    tree.set_pointer_capture(Some(child));
    assert_eq!(tree.pointer_capture(), None);
}

#[test]
fn pointer_left_clears_hover_with_a_hover_changed_outcome() {
    let (mut tree, root, child) = one_child_scene();
    tree.dispatch(
        root,
        InputEvent::PointerMoved {
            position: Point::new(25.0, 40.0),
        },
        Instant::now(),
    );
    let outcome = tree.dispatch(root, InputEvent::PointerLeft, Instant::now());
    assert_eq!(
        outcome,
        DispatchOutcome::HoverChanged {
            old: Some(child),
            new: None,
        }
    );
    // Nothing hovered any more, so a second leave reports nothing.
    let outcome = tree.dispatch(root, InputEvent::PointerLeft, Instant::now());
    assert_eq!(outcome, DispatchOutcome::None);
}

#[test]
fn named_keys_modifiers_and_scale_changes_are_plumbing_only() {
    let (mut tree, root, _) = one_child_scene();
    for event in [
        InputEvent::Key {
            name: "f5".into(),
            pressed: true,
            repeat: false,
        },
        InputEvent::ModifiersChanged(crate::Modifiers {
            shift: true,
            ..Default::default()
        }),
        InputEvent::ScaleFactorChanged { scale_factor: 2.0 },
    ] {
        assert_eq!(
            tree.dispatch(root, event, Instant::now()),
            DispatchOutcome::None
        );
    }
}

/// M94: three 40x40 focusable children of a root, laid out.
fn three_focusable() -> (Tree, NodeId, [NodeId; 3]) {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(300.0, 300.0);
    let root = tree.insert(k, s, p);
    let mut ids = Vec::new();
    for _ in 0..3 {
        let (k, s, p) = leaf(40.0, 40.0);
        let id = tree.insert(k, s, p);
        tree.get_mut(id).unwrap().access.focusable = Some(true);
        tree.add_child(root, id);
        ids.push(id);
    }
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    (tree, root, [ids[0], ids[1], ids[2]])
}

#[test]
fn tab_index_orders_positive_first_then_tree_order_and_skips_negative() {
    let (mut tree, root, [a, b, c]) = three_focusable();
    tree.get_mut(c).unwrap().access.tab_index = 1;
    tree.get_mut(b).unwrap().access.tab_index = -1;
    let mut visited = Vec::new();
    for _ in 0..3 {
        tree.move_focus(root, FocusDirection::Next);
        visited.push(tree.focused().unwrap());
    }
    assert_eq!(visited, vec![c, a, c]);
}

#[test]
fn a_press_focuses_the_nearest_focusable_ancestor() {
    let (mut tree, root, [a, ..]) = three_focusable();
    let (k, s, p) = leaf(10.0, 10.0);
    let inner = tree.insert(k, s, p);
    tree.add_child(a, inner);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    let (x, y) = tree.absolute_position(inner);
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(x + 5.0, y + 5.0),
            button: PointerButton::Primary,
        },
        Instant::now(),
    );
    assert_eq!(
        outcome,
        DispatchOutcome::FocusChanged {
            old: None,
            new: Some(a),
        }
    );
}

#[test]
fn the_app_level_is_passed_to_accesskit_zero_based() {
    let (mut tree, root, [a, ..]) = three_focusable();
    for (app, access_kit) in [(1, 0), (3, 2)] {
        tree.get_mut(a).unwrap().access.level = Some(app);
        let update = tree.build_access_update(root);
        let (_, node) = update
            .nodes
            .iter()
            .find(|(id, _)| *id == to_access_id(a))
            .unwrap();
        assert_eq!(node.level(), Some(access_kit));
    }
}

#[test]
fn explicit_accessibility_fields_reach_the_access_tree() {
    use crate::access::{AccessValue, Action, Live, Role};
    let (mut tree, root, [a, ..]) = three_focusable();
    {
        let access = &mut tree.get_mut(a).unwrap().access;
        access.role = Role::Slider;
        access.value = Some(AccessValue::Number(3.0));
        access.value_min = Some(0.0);
        access.value_max = Some(10.0);
        access.value_step = Some(1.0);
        access.expanded = Some(false);
        access.level = Some(2);
        access.live = Some(Live::Polite);
        access.hidden = true;
    }
    let update = tree.build_access_update(root);
    let (_, node) = update
        .nodes
        .iter()
        .find(|(id, _)| *id == to_access_id(a))
        .unwrap();
    assert_eq!(node.numeric_value(), Some(3.0));
    assert_eq!(node.min_numeric_value(), Some(0.0));
    assert_eq!(node.max_numeric_value(), Some(10.0));
    assert_eq!(node.numeric_value_step(), Some(1.0));
    assert_eq!(node.is_expanded(), Some(false));
    assert_eq!(
        node.level(),
        Some(1),
        "AccessKit's level is zero-based, the app's is one-based"
    );
    assert_eq!(node.live(), Some(Live::Polite));
    assert!(node.is_hidden());
    for action in [
        Action::Focus,
        Action::Increment,
        Action::Decrement,
        Action::SetValue,
        Action::Expand,
        Action::Collapse,
    ] {
        assert!(node.supports_action(action), "{action:?} offered");
    }
}

#[test]
fn button_roles_offer_click_and_focusable_offers_focus() {
    use crate::access::{AccessNodeData, Action, Role};
    let mut access = AccessNodeData::new(Role::Button);
    assert_eq!(access.offered_actions(), vec![Action::Click]);
    access.focusable = Some(true);
    assert!(access.offered_actions().contains(&Action::Focus));
    assert!(access.in_tab_order());
    access.tab_index = -1;
    assert!(!access.in_tab_order());
    let group = AccessNodeData::new(Role::Group);
    assert!(group.offered_actions().is_empty());
    assert!(!group.in_tab_order());
}

#[test]
fn clear_focus_reports_the_transition_once() {
    let (mut tree, _, child) = one_child_scene();
    tree.set_focus_to(child);
    assert_eq!(tree.clear_focus(), Some((Some(child), None)));
    assert_eq!(tree.clear_focus(), None);
}

/// A screen reader follows the `focus` of each update (AccessKit tells it a node gained the focus
/// when that field changes), so it must name the node Tab moved the focus to, the root when
/// nothing has it, and name a node the same update carries.
#[test]
fn every_access_update_says_which_node_has_the_focus() {
    use crate::access::{Action, Role};
    let mut tree = Tree::new();
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(100.0),
            height: length(50.0),
        },
        ..Default::default()
    };
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let mut buttons = Vec::new();
    for _ in 0..2 {
        let (k, s, p) = leaf(40.0, 40.0);
        let button = tree.insert(k, s, p);
        tree.set_access(
            button,
            AccessNodeData::new(Role::Button).with_action(Action::Click),
        );
        tree.add_child(root, button);
        buttons.push(button);
    }
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(50.0),
        },
    );
    let focus_of = |tree: &Tree| {
        let update = tree.build_access_update(root);
        assert!(
            update.nodes.iter().any(|(id, _)| *id == update.focus),
            "the focus is a node of the same update"
        );
        update.focus
    };
    assert_eq!(
        focus_of(&tree),
        to_access_id(root),
        "nothing focused: the root"
    );
    let tab = |tree: &mut Tree| {
        tree.dispatch(
            root,
            InputEvent::KeyPressed {
                key: Key::Tab,
                shift: false,
            },
            Instant::now(),
        )
    };
    tab(&mut tree);
    assert_eq!(focus_of(&tree), to_access_id(buttons[0]));
    tab(&mut tree);
    assert_eq!(focus_of(&tree), to_access_id(buttons[1]));
    tree.set_focus_to(buttons[0]);
    assert_eq!(focus_of(&tree), to_access_id(buttons[0]));
    tree.clear_focus();
    assert_eq!(
        focus_of(&tree),
        to_access_id(root),
        "focus cleared: the root again"
    );
}

#[test]
fn a_real_press_outside_a_dismiss_on_outside_click_overlay_closes_it() {
    let (mut tree, root, _, menu) = overlay_scene(true, true);
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(250.0, 250.0), // well outside the menu's own (0,20)-(120,80)
            button: PointerButton::Primary,
        },
        Instant::now(),
    );
    assert_eq!(outcome, DispatchOutcome::None);
    assert!(
        tree.overlay_meta(menu).is_none(),
        "a real outside press must genuinely close the overlay, not just hide it"
    );
    assert!(
        !tree.get(root).unwrap().children.contains(&menu),
        "the closed overlay must no longer be displayed, detached from root"
    );
}

#[test]
fn a_real_press_inside_the_overlay_leaves_it_open_and_dispatches_normally() {
    let (mut tree, root, _, menu) = overlay_scene(true, true);
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(50.0, 50.0), // inside the menu's own (0,20)-(120,80)
            button: PointerButton::Primary,
        },
        Instant::now(),
    );
    assert_eq!(outcome, DispatchOutcome::None);
    assert!(
        tree.get(menu).is_some(),
        "a press genuinely inside the overlay must never dismiss it"
    );
    assert_eq!(
        tree.pressed,
        Some((PointerButton::Primary, menu)),
        "an in-bounds press must still register normally -- dismissal must not swallow it"
    );
}

#[test]
fn a_real_press_back_on_the_anchor_does_not_dismiss_its_own_overlay() {
    // A real regression found while verifying Phase 1 end to end
    // (Python's own `test_right_clicking_the_same_anchor_twice_
    // does_not_crash`): right-clicking the same anchor a second
    // time must not have its own press treated as an "outside
    // click" against the overlay it's about to (safely, no-op)
    // reopen -- the anchor itself is genuinely excluded.
    let (mut tree, root, anchor, menu) = overlay_scene(true, true);
    let anchor_center = {
        let (x, y) = tree.absolute_position(anchor);
        let layout = tree.layout(anchor);
        Point::new(
            x + f64::from(layout.size.width) / 2.0,
            y + f64::from(layout.size.height) / 2.0,
        )
    };
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: anchor_center,
            button: PointerButton::Secondary,
        },
        Instant::now(),
    );
    assert!(
        tree.get(menu).is_some(),
        "a press back on the overlay's own anchor must not dismiss it"
    );
}

#[test]
fn dismiss_on_outside_click_false_survives_a_real_outside_press() {
    let (mut tree, root, _, menu) = overlay_scene(false, true);
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(250.0, 250.0),
            button: PointerButton::Primary,
        },
        Instant::now(),
    );
    assert!(
        tree.get(menu).is_some(),
        "dismiss_on_outside_click: false must never be dismissed by an outside press"
    );
}

/// M30 Phase 4 Step 1 (§11.3): the real, confirmed gap this
/// milestone's own scoping text named, now proven fixed -- before
/// `OverlayMeta.modal` existed, `dismiss_on_outside_click: false`
/// meant an outside press fell all the way through to `hit_test`
/// on the background, exactly like no overlay were open at all.
/// A real modal dialog needs the opposite: never dismiss on an
/// outside press, but never let it reach the background either.
#[test]
fn a_press_outside_a_modal_overlay_is_consumed_without_dismissing_it() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    // A real background button, positioned squarely at the point
    // this test presses -- if the press reached it, `tree.pressed`
    // would be `Some((_, background))`, the real, observable proof
    // a modal overlay failed to block it.
    let (k, s, p) = leaf(40.0, 40.0);
    let background = tree.insert(k, s, p);
    tree.add_child(root, background);

    let (k, s, p) = leaf(80.0, 20.0);
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let dialog = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        dialog,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: false,
            dismiss_on_escape: true,
            modal: true,
            ..Default::default()
        },
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    // The background button's own real center -- well outside the
    // dialog's own real bounds (anchored near the top-left).
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(20.0, 20.0),
            button: PointerButton::Primary,
        },
        Instant::now(),
    );

    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a press outside a modal overlay must report no outcome, not reach the background"
    );
    assert!(
        tree.pressed.is_none(),
        "a press outside a modal overlay must never register as a real press on the \
         background node underneath it"
    );
    assert!(
        tree.overlay_meta(dialog).is_some(),
        "modal: true with dismiss_on_outside_click: false must not dismiss the overlay"
    );
}

/// `modal`'s own real no-op default, proven directly -- every
/// overlay before this step (context menus, dropdown menus,
/// tooltips) must keep letting an outside press reach the
/// background exactly as it always did, when `dismiss_on_outside_
/// click` is also `false`.
#[test]
fn modal_false_still_lets_an_outside_press_reach_the_background() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (k, s, p) = leaf(40.0, 40.0);
    let background = tree.insert(k, s, p);
    tree.add_child(root, background);

    let (k, s, p) = leaf(80.0, 20.0);
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: false,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(20.0, 20.0),
            button: PointerButton::Primary,
        },
        Instant::now(),
    );

    assert_eq!(
        tree.pressed,
        Some((PointerButton::Primary, background)),
        "modal: false must still let an outside press reach the real background node, \
         the exact real behavior every overlay had before this step"
    );
}

#[test]
fn a_real_escape_dispatch_closes_every_dismiss_on_escape_overlay() {
    let (mut tree, root, _, menu) = overlay_scene(true, true);
    let outcome = tree.dispatch(
        root,
        InputEvent::KeyPressed {
            key: Key::Escape,
            shift: false,
        },
        Instant::now(),
    );
    assert_eq!(outcome, DispatchOutcome::None);
    assert!(
        tree.overlay_meta(menu).is_none(),
        "a real Escape dispatch must genuinely close a dismiss_on_escape overlay"
    );
    assert!(
        !tree.get(root).unwrap().children.contains(&menu),
        "the closed overlay must no longer be displayed, detached from root"
    );
}

#[test]
fn dismiss_on_escape_false_survives_a_real_escape_dispatch() {
    let (mut tree, root, _, menu) = overlay_scene(true, false);
    tree.dispatch(
        root,
        InputEvent::KeyPressed {
            key: Key::Escape,
            shift: false,
        },
        Instant::now(),
    );
    assert!(
        tree.get(menu).is_some(),
        "dismiss_on_escape: false must never be dismissed by an Escape dispatch"
    );
}

/// M10 Phase 1 (§11.3): the exact real scenario that motivated
/// `close_overlay`'s own detach-not-destroy fix -- close an
/// overlay via a real Escape dispatch, then reopen the *same*
/// content node again via `open_overlay`. Must not panic (a
/// destroyed content `NodeId` would make `open_overlay`'s own
/// `self.get(content).expect(...)` fail), and the reopened overlay
/// must be for real (attached to root again).
#[test]
fn a_dismissed_overlays_own_content_can_be_reopened() {
    let (mut tree, root, anchor, menu) = overlay_scene(true, true);
    tree.dispatch(
        root,
        InputEvent::KeyPressed {
            key: Key::Escape,
            shift: false,
        },
        Instant::now(),
    );
    assert!(
        tree.overlay_meta(menu).is_none(),
        "sanity: must be closed first"
    );

    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );

    assert!(
        tree.overlay_meta(menu).is_some(),
        "the same content NodeId must be reopenable after a real dismissal"
    );
    assert!(
        tree.get(root).unwrap().children.contains(&menu),
        "the reopened overlay must be genuinely attached to root again"
    );
}

/// M30 Phase 8 Step 6 (§11.3): direct, dedicated coverage for the
/// real, confirmed bug this step's own `Main Menu` submenus found
/// live (not assumed in advance, via a genuinely failing example
/// run) -- `open_overlay` always positions content anchor-relative-
/// *below*, so a submenu anchored to an item inside an already-open
/// parent menu genuinely sits outside the parent menu's own bounds.
/// Before the fix, `dismiss_overlays_outside`'s own filter only
/// checked a *candidate* overlay's own bounds, so a press genuinely
/// inside the submenu (but outside the parent menu) was wrongly
/// treated as "outside" the parent menu -- dismissing it and
/// consuming the press via `dispatch`'s own early-return, before the
/// submenu's own content ever got a chance to register the press.
///
/// Builds a two-overlay scene deliberately, not reusing
/// `overlay_scene` (which only ever opens one overlay): a
/// `trigger` (0,0)-(80,20) anchors `parent_menu` (0,20)-(120,40);
/// `parent_item`, a real child of `parent_menu` sized to fill it
/// exactly, anchors `submenu` (0,40)-(120,100) -- so `submenu`
/// genuinely starts exactly where `parent_menu` ends, definitively
/// outside it. A press at `submenu`'s own center (60,70) is inside
/// `submenu` but outside `parent_menu`'s own (0,20)-(120,40) bounds.
#[test]
fn a_press_inside_a_nested_submenu_does_not_dismiss_its_own_parent_menu() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let (k, s, p) = leaf(80.0, 20.0);
    let trigger = tree.insert(k, s, p);
    tree.add_child(root, trigger);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 20.0);
    let parent_menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        trigger,
        parent_menu,
        OverlayMeta {
            anchor: Some(trigger),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    // A real child of parent_menu, sized to fill it exactly, the
    // way a menu item fills its menu -- its own resolved absolute
    // position is therefore identical to parent_menu's, (0,20).
    let (k, s, p) = leaf(120.0, 20.0);
    let parent_item = tree.insert(k, s, p);
    tree.add_child(parent_menu, parent_item);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let submenu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        parent_item,
        submenu,
        OverlayMeta {
            anchor: Some(parent_item),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(60.0, 70.0), // inside submenu's (0,40)-(120,100), outside parent_menu's (0,20)-(120,40)
            button: PointerButton::Primary,
        },
        Instant::now(),
    );

    assert_eq!(outcome, DispatchOutcome::None);
    assert!(
        tree.overlay_meta(parent_menu).is_some(),
        "a real press inside a nested submenu must never dismiss its own parent menu, \
         even though the submenu itself sits outside the parent menu's own bounds"
    );
    assert!(
        tree.overlay_meta(submenu).is_some(),
        "a real press genuinely inside the submenu must never dismiss the submenu itself"
    );
    assert_eq!(
        tree.pressed,
        Some((PointerButton::Primary, submenu)),
        "the press must reach the submenu's own content, not be swallowed by a wrongful \
         dismissal of the parent menu"
    );
}

#[test]
fn add_child_links_both_structures() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let parent = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);

    tree.add_child(parent, child);

    assert_eq!(tree.get(parent).unwrap().children, vec![child]);
    assert_eq!(tree.get(child).unwrap().parent, Some(parent));
}

#[test]
fn detach_removes_attachment_without_deleting_the_node() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let parent = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let child = tree.insert(k, s, p);
    tree.add_child(parent, child);

    tree.detach(parent, child);

    assert_eq!(
        tree.get(parent).unwrap().children,
        Vec::<NodeId>::new(),
        "the parent must no longer list the detached child"
    );
    assert_eq!(
        tree.get(child).unwrap().parent,
        None,
        "the detached child must no longer point back at its old parent"
    );
    assert!(
        tree.get(child).is_some(),
        "unlike remove(), the child node itself must still exist"
    );

    // A detached, reparented node must still work with every
    // ordinary Tree operation -- proving it's a real, live node,
    // not a half-removed one.
    let (k, s, p) = leaf(10.0, 10.0);
    let new_parent = tree.insert(k, s, p);
    tree.add_child(new_parent, child);
    assert_eq!(tree.get(child).unwrap().parent, Some(new_parent));
}

#[test]
fn apply_active_tab_attaches_exactly_one_panel_at_a_time() {
    use crate::dock::DockZone;

    let mut tree = Tree::new();
    let (k, s, p) = leaf(100.0, 100.0);
    let container = tree.insert(k, s, p);

    let (k, s, p) = leaf(50.0, 50.0);
    let tab_a = tree.insert(k, s, p);
    let (k, s, p) = leaf(50.0, 50.0);
    let tab_b = tree.insert(k, s, p);
    let (k, s, p) = leaf(50.0, 50.0);
    let tab_c = tree.insert(k, s, p);

    let mut zone = DockZone::new(100.0);
    zone.panels = smallvec::smallvec![tab_a, tab_b, tab_c];
    zone.active_tab = 0;

    tree.apply_active_tab(container, &zone);
    assert_eq!(
        tree.get(container).unwrap().children,
        vec![tab_a],
        "only the active tab should be attached"
    );

    zone.active_tab = 2;
    tree.apply_active_tab(container, &zone);
    assert_eq!(
        tree.get(container).unwrap().children,
        vec![tab_c],
        "switching tabs must detach the old one and attach the new one"
    );
    assert!(
        tree.get(tab_a).is_some(),
        "a detached (not removed) tab must still exist, ready to be switched back to"
    );

    zone.active_tab = 0;
    tree.apply_active_tab(container, &zone);
    assert_eq!(
        tree.get(container).unwrap().children,
        vec![tab_a],
        "switching back to a previously-detached tab must reattach the same node"
    );
}

fn virtual_list_materializer(idx: usize) -> (NodeKind, Style, PaintProperties) {
    (
        NodeKind::Rect,
        Style {
            size: Size {
                width: length(200.0),
                height: length(20.0),
            },
            ..Default::default()
        },
        // Encode the logical index into the color so a rendering
        // test elsewhere could tell items apart -- not exercised by
        // these engine-core unit tests, which only check `NodeId`/
        // position bookkeeping, not paint.
        PaintProperties::new(Color::from_rgba8((idx % 256) as u8, 0, 0, 255), 0.0, 1.0),
    )
}

#[test]
fn set_virtual_list_window_only_ever_materializes_the_requested_range() {
    // §11.7's own claim: a 100,000-row list never needs 100,000 real
    // `Node`s -- this is the concrete, provable version of that,
    // not just an architectural assertion.
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(100_000, ItemExtent::Fixed(20.0))),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );

    tree.set_virtual_list_window(list, 0..5, virtual_list_materializer);

    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.materialized.keys().copied().collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4],
        "only the requested window should be materialized, not item_count"
    );
    assert_eq!(
        tree.get(list).unwrap().children.len(),
        5,
        "materialized nodes must be real children of the list, not tracked separately"
    );

    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(400.0),
        },
    );
    for idx in 0..5 {
        let id = state_materialized_id(&tree, list, idx);
        let (_, y) = tree.absolute_position(id);
        assert_eq!(
            y,
            idx as f64 * 20.0,
            "item {idx} must be positioned at its own logical offset, index * item_extent"
        );
    }
}

fn state_materialized_id(tree: &Tree, list: NodeId, idx: usize) -> NodeId {
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    *state
        .materialized
        .get(&idx)
        .unwrap_or_else(|| panic!("index {idx} expected to be materialized"))
}

#[test]
fn set_virtual_list_window_recycles_scrolled_out_indices_and_invalidates_their_old_node_ids() {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(100_000, ItemExtent::Fixed(20.0))),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );

    tree.set_virtual_list_window(list, 0..5, virtual_list_materializer);
    let scrolled_away_ids: Vec<NodeId> = (0..3)
        .map(|idx| state_materialized_id(&tree, list, idx))
        .collect();

    // Scroll down: 0..5 -> 3..8. Indices 0,1,2 leave the window,
    // indices 5,6,7 newly enter it.
    tree.set_virtual_list_window(list, 3..8, virtual_list_materializer);

    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.materialized.keys().copied().collect::<Vec<_>>(),
        vec![3, 4, 5, 6, 7],
        "the window must shift to exactly the newly-visible range"
    );
    assert_eq!(
        tree.get(list).unwrap().children.len(),
        5,
        "still only 5 real children after scrolling, never growing with item_count"
    );

    // The real generational-safety claim (§5, §11.7): a stray
    // reference to a scrolled-away item's old `NodeId` must fail
    // safely, not silently resolve to whatever a reused slot now
    // holds.
    for old_id in scrolled_away_ids {
        assert!(
            tree.get(old_id).is_none(),
            "a scrolled-away item's old NodeId must no longer resolve to anything"
        );
    }
}

/// A list with a real, definite viewport height, much shorter than
/// its own real content extent (`item_extent * item_count`) -- the
/// exact shape `scroll_virtual_list_by`'s own clamping needs to be
/// real, not vacuous (`Style::default()`'s own auto-sizing, used by
/// this module's other `VirtualList` tests, doesn't give a
/// meaningful "viewport" to clamp against).
fn scrollable_list(item_count: usize) -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(item_count, ItemExtent::Fixed(20.0))),
        Style {
            size: Size {
                width: length(200.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (tree, list)
}

#[test]
fn scroll_virtual_list_by_moves_and_clamps_the_offset_at_both_ends() {
    // 20 items * 20px = 400px of real content, in a 100px-tall
    // viewport -- max_offset = 400 - 100 = 300.0.
    let (mut tree, list) = scrollable_list(20);

    tree.scroll_virtual_list_by(list, 50.0);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(state.scroll_offset.current, 50.0);

    // Past the real upper bound -- must clamp to max_offset, not
    // overshoot into content that doesn't exist.
    tree.scroll_virtual_list_by(list, 1000.0);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.scroll_offset.current, 300.0,
        "must clamp to the real max_offset (content_extent - viewport_height), not overshoot"
    );

    // Past the real lower bound -- must clamp to 0.0, not go
    // negative.
    tree.scroll_virtual_list_by(list, -10_000.0);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.scroll_offset.current, 0.0,
        "must clamp to 0.0, not go negative"
    );
}

#[test]
fn scroll_virtual_list_by_cannot_scroll_a_list_shorter_than_its_own_viewport() {
    // 3 items * 20px = 60px of real content, in a 100px-tall
    // viewport -- there's nothing to reveal, so max_offset must be
    // 0.0, not negative.
    let (mut tree, list) = scrollable_list(3);
    tree.scroll_virtual_list_by(list, 50.0);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.scroll_offset.current, 0.0,
        "a list shorter than its own viewport must not be scrollable at all"
    );
}

/// M12 Phase 1 (§11.7): a real, non-uniform set of resolved offsets
/// -- rows of height 10, 30, 15, 25, matching neither a uniform
/// spacing nor a simple arithmetic sequence, so a test passing here
/// can't be an accident of `Fixed`-shaped math still secretly being
/// used underneath.
fn variable_offsets() -> Vec<(usize, f64)> {
    // Heights: [10, 30, 15, 25] -> cumulative offsets [0, 10, 40, 55],
    // total extent (index 4, one past the last item) = 80.
    vec![(0, 0.0), (1, 10.0), (2, 40.0), (3, 55.0), (4, 80.0)]
}

#[test]
fn offset_of_and_total_extent_match_the_uniform_formula_for_fixed() {
    let state = VirtualListState::new(10, ItemExtent::Fixed(20.0));
    for idx in 0..10 {
        assert_eq!(
            state.offset_of(idx),
            idx as f64 * 20.0,
            "Fixed must keep computing idx * item_extent exactly as before this phase"
        );
    }
    assert_eq!(
        state.total_extent(),
        200.0,
        "Fixed must keep computing item_count * item_extent exactly as before this phase"
    );
}

#[test]
fn offset_of_and_total_extent_use_real_resolved_offsets_for_variable() {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(4, ItemExtent::Variable)),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.set_virtual_list_resolved_offsets(list, variable_offsets());

    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(state.offset_of(0), 0.0);
    assert_eq!(state.offset_of(1), 10.0);
    assert_eq!(state.offset_of(2), 40.0);
    assert_eq!(
        state.offset_of(3),
        55.0,
        "must reflect the real, non-uniform spacing"
    );
    assert_eq!(
        state.total_extent(),
        80.0,
        "total_extent must be the real resolved offset one past the last item, not \
         item_count * some average extent"
    );
}

#[test]
fn an_unresolved_variable_list_has_no_extent_and_does_not_panic() {
    let state = VirtualListState::new(4, ItemExtent::Variable);
    // Nothing resolved yet (no layout, or a raising size_hint): every
    // row sits at 0 and the list has no extent to scroll.
    assert_eq!(state.offset_of(2), 0.0);
    assert_eq!(state.total_extent(), 0.0);
}

#[test]
fn set_virtual_list_window_positions_items_at_their_real_non_uniform_offsets() {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(4, ItemExtent::Variable)),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.set_virtual_list_resolved_offsets(list, variable_offsets());

    tree.set_virtual_list_window(list, 0..4, virtual_list_materializer);
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(400.0),
        },
    );

    let expected = [0.0, 10.0, 40.0, 55.0];
    for (idx, &expected_y) in expected.iter().enumerate() {
        let id = state_materialized_id(&tree, list, idx);
        let (_, y) = tree.absolute_position(id);
        assert_eq!(
            y, expected_y,
            "item {idx} must be positioned at its own real, non-uniform resolved offset, \
             not idx * some uniform extent"
        );
    }
}

#[test]
fn scroll_virtual_list_by_clamps_against_the_real_non_uniform_total_extent() {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(4, ItemExtent::Variable)),
        Style {
            size: Size {
                width: length(200.0),
                height: length(30.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(30.0),
        },
    );
    tree.set_virtual_list_resolved_offsets(list, variable_offsets());

    // Real content extent 80.0, viewport 30.0 -> max_offset = 50.0,
    // not the wrong 4 * some uniform guess a Fixed-shaped formula
    // would produce.
    tree.scroll_virtual_list_by(list, 1000.0);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.scroll_offset.current, 50.0,
        "must clamp to the real non-uniform total_extent minus viewport height"
    );
}

// -----------------------------------------------------------------
// M47 (§5, §7, §11.7): VirtualList's own real scrollbar thumb --
// mirrors the ScrollView thumb test cluster above (M38 Phase 6),
// reusing the identical `scrollable_list` fixture (200x100
// viewport, Fixed(20.0) item extent) the scroll-clamping tests
// above already use, so the real numbers match exactly: 20 items *
// 20px = 400px content in a 100px-tall viewport.
// -----------------------------------------------------------------

#[test]
fn virtual_list_thumb_geometry_computes_the_real_track_thumb_and_along_values() {
    // track = 100 - 2*2 (margin) = 96. thumb = max(96*(100/400),
    // 32 (min length)) = max(24, 32) = 32 -- the identical real
    // numbers ScrollView's own equivalent test already proves,
    // confirming VirtualList's `total_extent()`-based geometry
    // agrees with the measured-child-based one for the same shape.
    let (tree, list) = scrollable_list(20);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.thumb_geometry(100.0),
        (96.0, 32.0, 2.0),
        "at scroll 0, `along` must sit at the real starting margin"
    );
}

#[test]
fn virtual_list_thumb_geometry_along_tracks_real_scroll_progress() {
    let (mut tree, list) = scrollable_list(20);
    tree.scroll_virtual_list_by(list, 150.0); // half of max_scroll (300)
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    let (track, thumb, along) = state.thumb_geometry(100.0);
    assert_eq!(
        (track, thumb),
        (96.0, 32.0),
        "track/thumb don't depend on scroll position"
    );
    assert!(
        (along - 34.0).abs() < 0.001,
        "at half scroll, `along` must sit halfway across the real (track - thumb) = 64px \
         of travel (2 + 64*0.5 = 34), got {along}"
    );
}

#[test]
fn grabs_virtual_list_thumb_is_true_only_within_the_real_thumb_plus_slop() {
    // 200px-wide viewport: thumb sits on the right edge, x in
    // [200-4-2, 200-2] = [194, 198], y in [2, 34] at scroll 0 (the
    // proof above).
    let (tree, list) = scrollable_list(20);
    assert!(
        tree.grabs_thumb(list, Point::new(196.0, 18.0)).is_some(),
        "a point squarely inside the real thumb rect must grab it"
    );
    assert!(
        tree.grabs_thumb(list, Point::new(194.0 - 5.0, 18.0))
            .is_some(),
        "a point just within the real SCROLLBAR_GRAB_SLOP tolerance must still grab it"
    );
    assert!(
        tree.grabs_thumb(list, Point::new(10.0, 10.0)).is_none(),
        "a point nowhere near the real thumb (e.g. over the scrolled content) must not grab it"
    );
}

#[test]
fn virtual_list_thumb_does_not_grab_when_theres_nothing_to_scroll() {
    // 3 items * 20px = 60px of content in a 100px-tall viewport --
    // the identical real "nothing to scroll" shape `scroll_virtual_
    // list_by_cannot_scroll_a_list_shorter_than_its_own_viewport`
    // already proves for wheel scrolling; the thumb must agree.
    let (tree, list) = scrollable_list(3);
    assert!(
        tree.grabs_thumb(list, Point::new(196.0, 18.0)).is_none(),
        "no thumb exists to grab when total_extent() <= viewport"
    );
}

#[test]
fn update_virtual_list_thumb_drag_moves_the_scroll_offset_proportionally_to_pointer_travel() {
    let (mut tree, list) = scrollable_list(20);
    // Start a real drag exactly the way `PointerPressed`'s own
    // dispatch arm does: anchor the current pointer coordinate and
    // scroll offset, then mark the list as the live drag target.
    let NodeKind::VirtualList(state) = &mut tree.get_mut(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    state.bar.drag_anchor = Some((18.0, 0.0));
    tree.dragging = Some(list);

    // track - thumb = 96 - 32 = 64px of real thumb travel maps to
    // the real 300px of max_scroll -- moving the pointer down by
    // 32px (half the real travel) must move scroll by half of
    // max_scroll (150).
    tree.update_thumb_drag(list, Point::new(0.0, 50.0));
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert!(
        (state.scroll_offset.current - 150.0).abs() < 0.001,
        "half the real thumb travel must move scroll by half of max_scroll, got {}",
        state.scroll_offset.current
    );
}

#[test]
fn update_virtual_list_thumb_drag_uses_the_real_non_uniform_total_extent_for_variable() {
    // Real proof `total_extent()`, not a Fixed-shaped formula, is
    // what the thumb drag clamps against for a Variable-extent
    // list. Rows of height 40/60/50/50 (non-uniform, cumulative
    // offsets [0, 40, 100, 150], total_extent 200) in a 100px-tall
    // viewport -- deliberately *not* `scroll_virtual_list_by_
    // clamps_against_the_real_non_uniform_total_extent`'s own
    // tiny 30px-viewport fixture: that one leaves zero real thumb
    // travel (`SCROLLBAR_MIN_LENGTH` fills the whole track), a
    // real, correct no-op for *drag* that this test needs to avoid
    // to actually exercise the drag math.
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(4, ItemExtent::Variable)),
        Style {
            size: Size {
                width: length(200.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    tree.set_virtual_list_resolved_offsets(
        list,
        vec![(0, 0.0), (1, 40.0), (2, 100.0), (3, 150.0), (4, 200.0)],
    );

    let NodeKind::VirtualList(state) = &mut tree.get_mut(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    state.bar.drag_anchor = Some((0.0, 0.0));
    tree.dragging = Some(list);

    // track = 100 - 4 = 96, thumb = max(96*(100/200), 32) = 48,
    // travel = 48 -- real room to drag, unlike the tiny-viewport
    // fixture above. A drag far past that travel must clamp to the
    // real max_scroll (200 - 100 = 100.0), not the wrong value a
    // Fixed-shaped formula (4 * some uniform guess) would produce.
    tree.update_thumb_drag(list, Point::new(0.0, 10_000.0));
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.scroll_offset.current, 100.0,
        "must clamp to the real non-uniform total_extent minus viewport height"
    );
}

#[test]
fn dispatch_scroll_over_a_virtual_lists_child_updates_its_real_scroll_offset() {
    let (mut tree, list) = scrollable_list(20);
    tree.set_virtual_list_window(list, 0..5, virtual_list_materializer);
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    // Item 1's own real slot (y in [20, 40)) -- a real scroll
    // gesture over a materialized *child*, not the list's own root
    // pixel, must still bubble up to the list's own scroll offset.
    let outcome = tree.dispatch(
        list,
        InputEvent::Scroll {
            delta: ScrollDelta::Lines(0.0, -2.0),
            position: Point::new(100.0, 30.0),
        },
        Instant::now(),
    );

    assert_eq!(outcome, DispatchOutcome::None);
    let NodeKind::VirtualList(state) = &tree.get(list).unwrap().kind else {
        panic!("expected a VirtualList");
    };
    assert_eq!(
        state.scroll_offset.current, 80.0,
        "2.0 lines * the engine's 40px wheel notch == 80.0px"
    );
}

/// M37 (§5, §7, §11.7): the real, decisive regression proof this
/// whole fix exists for -- a real point-based hit-test at a
/// materialized item's own genuine post-scroll screen position
/// must now resolve to that exact item, not a stale, wrong one.
/// Mirrors the exact scratch investigation M36's own scoping ran
/// (removed after use there): a real 20-item `VirtualList`,
/// `set_virtual_list_window(0..5, ...)`, scrolled by 40px (two
/// full item-slots) -- item index 2's own real content-relative
/// slot (y 40..60) now paints at real screen y 0..20, and item
/// index 4's own real content-relative slot (y 80..100) now paints
/// at real screen y 40..60. Before this fix, hit-testing still
/// used each item's stale, un-adjusted `layout_style` position, so
/// a real point at item 2's own genuine post-scroll screen
/// position (y=10) would have resolved to item 4 (whose own real,
/// stale, un-adjusted slot -- 80..100 -- has no overlap with y=10
/// at all, so it would actually have resolved to *nothing*, an
/// even more direct proof of the real bug this closes).
#[test]
fn hit_test_after_a_real_scroll_resolves_the_materialized_items_own_genuine_post_scroll_position() {
    let (mut tree, list) = scrollable_list(20);
    tree.set_virtual_list_window(list, 0..5, virtual_list_materializer);
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    tree.scroll_virtual_list_by(list, 40.0);
    tree.compute_layout(
        list,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    let item2 = match &tree.get(list).unwrap().kind {
        NodeKind::VirtualList(state) => *state.materialized.get(&2).unwrap(),
        _ => panic!("expected VirtualList"),
    };
    let hit = tree.hit_test(list, Point::new(100.0, 10.0));
    assert_eq!(
        hit,
        Some(item2),
        "a real point at item 2's own genuine post-scroll screen position must hit it, \
         not a stale item or nothing at all"
    );
}

#[test]
fn dispatch_scroll_that_hits_nothing_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(50.0, 50.0);
    let root = tree.insert(kind, style, paint);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(50.0),
            height: AvailableSpace::Definite(50.0),
        },
    );

    // Hits `root` itself (a plain Rect, no VirtualList ancestor at
    // all) -- must not panic, and there's nothing real to assert
    // changed, since nothing in this tree can scroll.
    let outcome = tree.dispatch(
        root,
        InputEvent::Scroll {
            delta: ScrollDelta::Lines(0.0, -2.0),
            position: Point::new(25.0, 25.0),
        },
        Instant::now(),
    );
    assert_eq!(outcome, DispatchOutcome::None);
}

/// Three fixed-size children in a row, via `FlexDirection::Row` with
/// no gap -- a deterministic layout with a known, hand-computable
/// answer, so this proves `taffy`'s layout output is actually wired
/// through `Tree`, not just that it doesn't panic.
#[test]
fn compute_layout_positions_row_children_left_to_right() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        flex_direction: FlexDirection::Row,
        size: Size {
            width: length(300.0),
            height: length(100.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let mut children = Vec::new();
    for _ in 0..3 {
        let (kind, style, paint) = leaf(100.0, 100.0);
        let child = tree.insert(kind, style, paint);
        tree.add_child(root, child);
        children.push(child);
    }

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    for (i, &child) in children.iter().enumerate() {
        let layout = tree.layout(child);
        assert_eq!(layout.size.width, 100.0);
        assert_eq!(layout.size.height, 100.0);
        assert_eq!(layout.location.x, i as f32 * 100.0);
        assert_eq!(layout.location.y, 0.0);
    }
}

#[test]
fn tick_all_reports_active_and_advances_every_node() {
    use std::time::Duration;

    let mut tree = Tree::new();
    let (kind, style, mut paint) = leaf(10.0, 10.0);
    let start = Instant::now();
    paint.opacity.animate_to(
        0.0,
        Duration::from_secs(1),
        crate::animation::MotionCurve::Linear,
        start,
    );
    let id = tree.insert(kind, style, paint);

    let (still_active, _completed) = tree.tick_all(start + Duration::from_millis(500));
    assert!(still_active);
    let node = tree.get(id).unwrap();
    assert!((node.paint.opacity.current - 0.5).abs() < 0.01);

    let (still_active, _completed) = tree.tick_all(start + Duration::from_secs(2));
    assert!(!still_active);
    assert_eq!(tree.get(id).unwrap().paint.opacity.current, 0.0);
}

/// M7 Phase 3 (§7.1): `ThemeChanged` is plumbing only, the identical
/// "true no-op" contract `Scroll` already established -- `engine-py`
/// handles the real color-resolution/tint-push side effect directly
/// on the raw event, not through `Tree::dispatch`'s own return value.
#[test]
fn theme_changed_dispatches_to_a_true_no_op() {
    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(10.0, 10.0);
    let root = tree.insert(kind, style, paint);

    let outcome = tree.dispatch(
        root,
        InputEvent::ThemeChanged { dark: true },
        Instant::now(),
    );

    assert_eq!(outcome, DispatchOutcome::None);
}

/// M32 Phase 2 (§4, §5): the real gap this phase closes -- "nothing
/// resizes any node's box when its window resizes." Unlike
/// `ThemeChanged`, `Tree::dispatch` genuinely mutates `root`'s own
/// `layout_style.size` here (a pure taffy concern `engine-core`
/// fully owns), and a subsequent `compute_layout` call must
/// actually reflect it -- not just that the style field changed,
/// but that a real fresh layout pass produces the new real size.
#[test]
fn resized_grows_the_roots_own_layout_box_and_a_fresh_layout_reflects_it() {
    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(100.0, 100.0);
    let root = tree.insert(kind, style, paint);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    assert_eq!(tree.layout(root).size.width, 100.0);
    assert_eq!(tree.layout(root).size.height, 100.0);

    let outcome = tree.dispatch(
        root,
        InputEvent::Resized {
            width: 300.0,
            height: 250.0,
        },
        Instant::now(),
    );
    assert_eq!(outcome, DispatchOutcome::None);
    assert_eq!(
        tree.get(root).unwrap().layout_style.size.width,
        length(300.0)
    );

    // The real point: a fresh `compute_layout` after the resize
    // must genuinely produce the new size, not the stale one --
    // proving the mutation is real taffy `Style`, not a field
    // `compute_layout` itself ignores.
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(250.0),
        },
    );
    assert_eq!(tree.layout(root).size.width, 300.0);
    assert_eq!(tree.layout(root).size.height, 250.0);
}

/// A 100x100 root with two overlapping 60x60 children at the same
/// position -- `second` is added later, so it's `first`'s topmost
/// sibling per §6's own children-list-order-is-paint-order rule, and
/// `hit_test` must pick it.
fn overlapping_siblings() -> (Tree, NodeId, NodeId, NodeId) {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(100.0),
            height: length(100.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let zero_inset = TaffyRect {
        left: length(0.0),
        top: length(0.0),
        right: auto(),
        bottom: auto(),
    };

    let (k, s, p) = leaf(60.0, 60.0);
    let mut absolute = s;
    absolute.position = Position::Absolute;
    absolute.inset = zero_inset;
    let first = tree.insert(k, absolute, p);
    tree.add_child(root, first);

    let (k, s, p) = leaf(60.0, 60.0);
    let mut absolute = s;
    absolute.position = Position::Absolute;
    absolute.inset = zero_inset;
    let second = tree.insert(k, absolute, p);
    tree.add_child(root, second);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (tree, root, first, second)
}

#[test]
fn hit_test_reaches_the_topmost_of_two_overlapping_siblings() {
    let (tree, root, _first, second) = overlapping_siblings();
    let hit = tree.hit_test(root, Point::new(30.0, 30.0));
    assert_eq!(
        hit,
        Some(second),
        "the later (topmost-painted) sibling must win a point both overlap"
    );
}

#[test]
fn hit_test_misses_entirely_outside_every_nodes_bounds() {
    let (tree, root, _first, _second) = overlapping_siblings();
    // root itself spans exactly [0,100)x[0,100) (it's a real,
    // hit-testable node too, by design -- every node is a valid hit
    // target by its own bounds, matching §11.10's own text), so the
    // only genuinely-outside point is beyond root's own extent.
    assert_eq!(tree.hit_test(root, Point::new(150.0, 150.0)), None);
}

#[test]
fn hit_test_reaches_an_appended_overlay_over_background_content() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(300.0),
            height: length(300.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    // Background content covering the whole canvas.
    let (k, s, p) = leaf(300.0, 300.0);
    let background = tree.insert(k, s, p);
    tree.add_child(root, background);

    // A small anchor button sitting on top of the background, at
    // the canvas's own top-left -- an ordinary toolbar-button shape,
    // not something that itself covers the whole canvas (unlike
    // `background`), so `open_overlay`'s own "below the anchor's
    // bottom edge" placement lands the menu somewhere still on
    // screen and still overlapping `background`.
    let zero_inset = TaffyRect {
        left: length(0.0),
        top: length(0.0),
        right: auto(),
        bottom: auto(),
    };
    let (k, s, p) = leaf(80.0, 20.0);
    let mut anchor_style = s;
    anchor_style.position = Position::Absolute;
    anchor_style.inset = zero_inset;
    let anchor = tree.insert(k, anchor_style, p);
    tree.add_child(root, anchor);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    let (k, s, p) = leaf(120.0, 60.0);
    let menu = tree.insert(k, s, p);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            anchor: Some(anchor),
            dismiss_on_outside_click: true,
            dismiss_on_escape: true,
            modal: false,
            ..Default::default()
        },
    );
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(300.0),
            height: AvailableSpace::Definite(300.0),
        },
    );

    // (10, 25) sits inside both the full-canvas background AND the
    // overlay menu (positioned just below the anchor button's
    // bottom edge, at y=20, per `open_overlay`) -- the point this
    // test exists to prove: the overlay wins, not the background
    // it's stacked above.
    let hit = tree.hit_test(root, Point::new(10.0, 25.0));
    assert_eq!(
        hit,
        Some(menu),
        "an appended overlay must win hit-testing over the background it covers, \
         the same append-order-is-paint-order convention step 13 already proved for paint"
    );
}

/// M5 Phase 2 (§11.10): a real, non-identity ancestor `transform`
/// must shift where its child is actually hit -- the same claim
/// M5 Phase 1's `engine-render` pixel test proved for painting, one
/// layer down. Uses a pure-translate transform, not scale, so the
/// expected hit point is exact integer arithmetic, not an
/// approximation.
#[test]
fn hit_test_follows_an_ancestor_translate_transform() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(200.0),
            height: length(200.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (_, camera_style, camera_paint) = leaf(200.0, 200.0);
    let camera = tree.insert(NodeKind::Container, camera_style, camera_paint);
    tree.add_child(root, camera);

    let (k, s, p) = leaf(50.0, 50.0);
    let chip = tree.insert(k, s, p);
    tree.add_child(camera, chip);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(200.0),
        },
    );

    // Before any transform: `chip` occupies local/canvas (0,0)-(50,50)
    // (default block layout places the sole child at its parent's
    // origin) -- (25,25) hits it. `camera` itself is a real,
    // full-canvas (200x200) hit-testable node too (every node is a
    // valid hit target by its own bounds, matching the existing
    // `hit_test_misses_entirely_outside_every_nodes_bounds` test's
    // own comment) -- (150,150) misses `chip` but still lands on
    // `camera`'s own bounds, not `None`.
    assert_eq!(tree.hit_test(root, Point::new(25.0, 25.0)), Some(chip));
    assert_eq!(tree.hit_test(root, Point::new(150.0, 150.0)), Some(camera));

    // `camera`'s own transform translates by (100, 100) -- this
    // moves `camera` itself as well as `chip` (§11.9's own "exactly
    // like nested <g transform> in SVG": a node's own transform
    // applies to itself, not just its descendants, proven at the
    // paint level by M5 Phase 1). `chip` now occupies canvas
    // (100,100)-(150,150); `camera`'s own footprint is now entirely
    // off the original (0,0)-(200,200) canvas on its near edges.
    tree.get_mut(camera).unwrap().paint.transform.current = Affine::translate((100.0, 100.0));

    assert_eq!(
        tree.hit_test(root, Point::new(25.0, 25.0)),
        Some(root),
        "chip's and camera's old, untransformed footprint must no longer hit either of \
         them -- the point now falls through to root's own untransformed full-canvas \
         bounds, the real background beneath"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(125.0, 125.0)),
        Some(chip),
        "chip's new, transformed position must hit it"
    );
}

/// The scale half of the same claim: a non-uniform composed
/// transform (translate * scale) must also grow/shrink the
/// hit-testable area, not just move it.
#[test]
fn hit_test_follows_an_ancestor_scale_and_translate_transform() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(200.0),
            height: length(200.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (_, camera_style, camera_paint) = leaf(200.0, 200.0);
    let camera = tree.insert(NodeKind::Container, camera_style, camera_paint);
    tree.add_child(root, camera);

    let (k, s, p) = leaf(40.0, 40.0);
    let chip = tree.insert(k, s, p);
    tree.add_child(camera, chip);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(200.0),
        },
    );

    // scale(2.0) about the origin, then translate by (20, 20):
    // chip's local (0,0)-(40,40) box maps to canvas (20,20)-(100,100).
    // This same transform also moves `camera`'s own 200x200 bounds
    // to canvas (20,20)-(420,420) -- larger and shifted, not the
    // original (0,0)-(200,200) -- so a point that misses both now
    // falls through to `root`'s own untransformed full-canvas
    // bounds, not `None` (mirroring the translate-only test above).
    tree.get_mut(camera).unwrap().paint.transform.current =
        Affine::translate((20.0, 20.0)) * Affine::scale(2.0);

    assert_eq!(
        tree.hit_test(root, Point::new(60.0, 60.0)),
        Some(chip),
        "a point inside the scaled-up transformed box must hit chip"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(10.0, 10.0)),
        Some(root),
        "a point outside both chip's and camera's new transformed footprint (though \
         inside their old untransformed one) must fall through to root's own \
         untransformed bounds, not silently miss"
    );
}

/// M5 Phase 3 (§11.10): a `Canvas` node's `CustomHitTest::Circle`
/// genuinely overrides the default rect test, not just narrows it --
/// a point inside the node's own 100x100 rect but outside the
/// circle must miss entirely (the canvas is this tree's only node,
/// so there's nothing else for it to fall through to).
#[test]
fn canvas_custom_circle_hit_test_overrides_the_default_rect() {
    let mut tree = Tree::new();
    let mut state = CanvasState::new();
    state.hit_test = Some(CustomHitTest::Circle {
        cx: 50.0,
        cy: 50.0,
        radius: 10.0,
    });
    let canvas = tree.insert(
        NodeKind::Canvas(state),
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        canvas,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    assert_eq!(
        tree.hit_test(canvas, Point::new(50.0, 50.0)),
        Some(canvas),
        "the circle's own center must hit"
    );
    assert_eq!(
        tree.hit_test(canvas, Point::new(5.0, 5.0)),
        None,
        "a point well inside the node's 100x100 rect but far outside the 10px-radius \
         circle must miss -- the rect default must not apply as a fallback"
    );
}

/// 0.5.1 (#53): a canvas's painter coordinates start at its padding, so a
/// custom hit shape is in those coordinates: a circle at painter (10, 10) in
/// a canvas padded 30 left and 20 top is at the node's local (40, 30).
#[test]
fn canvas_custom_hit_shape_is_in_painter_coordinates_inside_the_padding() {
    let mut tree = Tree::new();
    let mut state = CanvasState::new();
    state.hit_test = Some(CustomHitTest::Circle {
        cx: 10.0,
        cy: 10.0,
        radius: 5.0,
    });
    let canvas = tree.insert(
        NodeKind::Canvas(state),
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            padding: taffy::geometry::Rect {
                left: length(30.0),
                top: length(20.0),
                right: length(0.0),
                bottom: length(0.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        canvas,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    assert_eq!(
        tree.hit_test(canvas, Point::new(40.0, 30.0)),
        Some(canvas),
        "the circle's center, in the content box"
    );
    assert_eq!(
        tree.hit_test(canvas, Point::new(10.0, 10.0)),
        None,
        "the node's corner is not painter (10, 10)"
    );
}

/// The path half of the same claim (§11.10's own "a bezier curve
/// within N pixels of the point" example) -- a straight diagonal
/// `BezPath` (a degenerate, zero-curvature case of the same real
/// `ParamCurveNearest` math a true bezier would use) with a 5px
/// tolerance.
#[test]
fn canvas_custom_path_hit_test_uses_real_distance_to_path() {
    let mut tree = Tree::new();
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((100.0, 100.0));

    let mut state = CanvasState::new();
    state.hit_test = Some(CustomHitTest::Path {
        path,
        tolerance: 5.0,
    });
    let canvas = tree.insert(
        NodeKind::Canvas(state),
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        canvas,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    // Distance from (50, 52) to the line y=x is |50-52|/sqrt(2) ~= 1.41px.
    assert_eq!(
        tree.hit_test(canvas, Point::new(50.0, 52.0)),
        Some(canvas),
        "a point ~1.4px from the diagonal, within the 5px tolerance, must hit"
    );
    // Distance from (10, 90) to the line y=x is |10-90|/sqrt(2) ~= 56.6px.
    assert_eq!(
        tree.hit_test(canvas, Point::new(10.0, 90.0)),
        None,
        "a point ~56.6px from the diagonal, well outside the 5px tolerance (though \
         still inside the node's own rect), must miss"
    );
}

/// M11 Phase 1 (§11.10, §11.11): the non-degenerate case the test
/// above's own doc comment names but doesn't exercise -- a real
/// `quad_to` curve, not a straight line. `move_to(0,0)`, `quad_to`
/// control `(50,100)`, end `(100,0)` bulges to a true midpoint of
/// `(50,50)` (the standard quadratic-bezier weighted-control-point
/// formula), far from the naive chord's own midpoint `(50,0)`.
#[test]
fn canvas_custom_path_hit_test_uses_the_real_curve_not_the_straight_chord_between_its_endpoints() {
    let mut tree = Tree::new();
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.quad_to((50.0, 100.0), (100.0, 0.0));

    let mut state = CanvasState::new();
    state.hit_test = Some(CustomHitTest::Path {
        path,
        tolerance: 5.0,
    });
    let canvas = tree.insert(
        NodeKind::Canvas(state),
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.compute_layout(
        canvas,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    // (50, 50) sits right on the true curve's own real midpoint --
    // 50px from the naive straight chord (0,0)-(100,0), so this
    // would wrongly MISS if hit-testing only ever saw a straight
    // line between the curve's endpoints.
    assert_eq!(
        tree.hit_test(canvas, Point::new(50.0, 50.0)),
        Some(canvas),
        "a point on the real curve's own midpoint, far from the straight chord between \
         its endpoints, must hit -- proving this is real curve-aware distance, not a \
         straight-line approximation"
    );
    // (50, 2) sits ~2px from the naive straight chord -- it would
    // wrongly HIT under a chord-only distance, but the real curve
    // passes through (50, 50) here, ~48px away, well outside the
    // 5px tolerance.
    assert_eq!(
        tree.hit_test(canvas, Point::new(50.0, 2.0)),
        None,
        "a point near the straight chord but far from the real curve must miss -- the \
         adversarial case a chord-only (not curve-aware) distance would get wrong"
    );
}

#[test]
fn move_focus_cycles_only_through_interactive_nodes_in_tree_order_wrapping_at_both_ends() {
    use crate::access::{AccessNodeData, Action, Role};

    let mut tree = Tree::new();
    let (k, s, p) = leaf(0.0, 0.0);
    let root = tree.insert(k, s, p);

    let (k, s, p) = leaf(10.0, 10.0);
    let button_a = tree.insert(k, s, p);
    tree.set_access(
        button_a,
        AccessNodeData::new(Role::Button).with_action(Action::Click),
    );
    tree.add_child(root, button_a);

    // A plain, non-interactive node in between -- must be skipped
    // entirely by Tab, not just left unfocused.
    let (k, s, p) = leaf(10.0, 10.0);
    let decoration = tree.insert(k, s, p);
    tree.add_child(root, decoration);

    let (k, s, p) = leaf(10.0, 10.0);
    let button_b = tree.insert(k, s, p);
    tree.set_access(
        button_b,
        AccessNodeData::new(Role::Button).with_action(Action::Click),
    );
    tree.add_child(root, button_b);

    assert_eq!(tree.focused(), None);

    tree.move_focus(root, FocusDirection::Next);
    assert_eq!(
        tree.focused(),
        Some(button_a),
        "Tab from nothing focused lands on the first interactive node"
    );

    tree.move_focus(root, FocusDirection::Next);
    assert_eq!(
        tree.focused(),
        Some(button_b),
        "Tab skips the non-interactive decoration node entirely"
    );

    tree.move_focus(root, FocusDirection::Next);
    assert_eq!(
        tree.focused(),
        Some(button_a),
        "Tab wraps back to the first interactive node at the end"
    );

    tree.move_focus(root, FocusDirection::Previous);
    assert_eq!(
        tree.focused(),
        Some(button_b),
        "Shift-Tab wraps backward past the first node to the last"
    );
}

#[test]
fn dispatch_activates_only_a_same_node_primary_press_and_release_pair() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(100.0),
            height: length(50.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (k, s, p) = leaf(50.0, 50.0);
    let a = tree.insert(k, s, p);
    tree.add_child(root, a);
    let (k, s, p) = leaf(50.0, 50.0);
    let b = tree.insert(k, s, p);
    tree.add_child(root, b);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(50.0),
        },
    );

    let now = Instant::now();

    // Press and release over the same node (A) -- a real click.
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Primary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a press alone never activates"
    );
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerReleased {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Primary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::Activated(a),
        "press and release over the same node with the primary button must activate it"
    );

    // Press over A, release over B -- a drag-off, not a click.
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Primary,
        },
        now,
    );
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerReleased {
            position: Point::new(75.0, 25.0),
            button: PointerButton::Primary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "releasing over a different node than was pressed must not activate anything"
    );

    // M4 Phase 7 (§11.3): press and release over the same node with
    // the secondary button now produces its own real outcome --
    // this section used to assert `None` here with a comment
    // predicting "reserved for a future context-menu mechanism,"
    // which this phase is.
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Secondary,
        },
        now,
    );
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerReleased {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Secondary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::SecondaryActivated(a),
        "a same-node secondary-button press/release pair must produce SecondaryActivated"
    );

    // Middle-button press/release still has no real meaning --
    // unlike Secondary (this phase), nothing in this codebase names
    // a real use for Middle yet.
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Middle,
        },
        now,
    );
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerReleased {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Middle,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a same-node middle-button press/release pair must still produce no real outcome"
    );

    // 0.4.1 (issue #21): the side buttons, like the middle one, have no
    // outcome of their own -- their listeners hear the press and release.
    for button in [PointerButton::Back, PointerButton::Forward] {
        tree.dispatch(
            root,
            InputEvent::PointerPressed {
                position: Point::new(25.0, 25.0),
                button,
            },
            now,
        );
        let outcome = tree.dispatch(
            root,
            InputEvent::PointerReleased {
                position: Point::new(25.0, 25.0),
                button,
            },
            now,
        );
        assert_eq!(
            outcome,
            DispatchOutcome::None,
            "a {button:?} press/release pair activates nothing"
        );
    }

    // Enter/Space on the currently-focused node also activates it.
    tree.set_focus_to(b);
    let outcome = tree.dispatch(
        root,
        InputEvent::KeyPressed {
            key: Key::Enter,
            shift: false,
        },
        now,
    );
    assert_eq!(outcome, DispatchOutcome::Activated(b));
}

#[test]
fn dispatch_reports_hover_changed_only_on_a_real_transition() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(100.0),
            height: length(50.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (k, s, p) = leaf(50.0, 50.0);
    let a = tree.insert(k, s, p);
    tree.add_child(root, a);
    let (k, s, p) = leaf(50.0, 50.0);
    let b = tree.insert(k, s, p);
    tree.add_child(root, b);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(50.0),
        },
    );

    let now = Instant::now();

    // Moving onto A for the first time: None -> Some(a).
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerMoved {
            position: Point::new(25.0, 25.0),
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::HoverChanged {
            old: None,
            new: Some(a)
        },
        "hitting a node for the first time must report a real transition"
    );

    // Moving again within A: no transition, no outcome.
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerMoved {
            position: Point::new(30.0, 30.0),
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a repeated move within the same already-hovered node must not report a transition"
    );

    // Moving from A to B: Some(a) -> Some(b).
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerMoved {
            position: Point::new(75.0, 25.0),
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::HoverChanged {
            old: Some(a),
            new: Some(b)
        },
        "moving directly from one hovered node to another must report both halves"
    );

    // Moving off every node: Some(b) -> None.
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerMoved {
            position: Point::new(500.0, 500.0),
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::HoverChanged {
            old: Some(b),
            new: None
        },
        "leaving every hit-testable node must still report the exit half"
    );
}

/// M55 (§10, §16.2): `HoverChanged`'s own real precedent, mirrored
/// for a real click-to-focus transition -- before this, the
/// `PointerPressed` arm that calls `set_focus_to` (M18/M30/M53)
/// always returned `DispatchOutcome::None`, silently discarding
/// the real transition.
#[test]
fn dispatch_reports_focus_changed_on_a_real_click_to_focus_transition() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(120.0),
            height: length(24.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
        Style {
            size: Size {
                width: length(120.0),
                height: length(24.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(120.0),
            height: AvailableSpace::Definite(24.0),
        },
    );

    let now = Instant::now();

    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::FocusChanged {
            old: None,
            new: Some(field)
        },
        "a real click-to-focus on a previously-unfocused TextField must report the transition"
    );

    // Pressing the already-focused field again: no real transition.
    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "pressing an already-focused field again must not report a stale transition"
    );
}

/// `dispatch_reports_focus_changed_on_a_real_click_to_focus_
/// transition`'s own real Tab-navigation sibling.
#[test]
fn dispatch_reports_focus_changed_on_real_tab_navigation() {
    use crate::access::{Action, Role};

    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(100.0),
            height: length(50.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (k, s, p) = leaf(50.0, 50.0);
    let a = tree.insert(k, s, p);
    tree.set_access(
        a,
        AccessNodeData::new(Role::Button).with_action(Action::Click),
    );
    tree.add_child(root, a);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(50.0),
        },
    );

    let now = Instant::now();

    let outcome = tree.dispatch(
        root,
        InputEvent::KeyPressed {
            key: Key::Tab,
            shift: false,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::FocusChanged {
            old: None,
            new: Some(a)
        },
        "a real Tab press onto the one interactive node must report the transition"
    );
}

/// A real `PointerPressed` that never touches `self.focused` at all
/// (a plain, non-`TextField`/`Terminal` node) must not fabricate a
/// `FocusChanged` -- the same "no real fact, no outcome" contract
/// `HoverChanged`'s own no-transition case already established.
#[test]
fn dispatch_does_not_report_focus_changed_for_a_non_focusable_click() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(50.0),
            height: length(50.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let (k, s, p) = leaf(50.0, 50.0);
    let rect = tree.insert(k, s, p);
    tree.add_child(root, rect);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(50.0),
            height: AvailableSpace::Definite(50.0),
        },
    );

    let now = Instant::now();

    let outcome = tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(25.0, 25.0),
            button: PointerButton::Primary,
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "clicking a plain Rect must not fabricate a focus transition"
    );
    assert_eq!(tree.focused(), None);
}

#[test]
fn dispatch_scroll_is_a_true_no_op() {
    let mut tree = Tree::new();
    let root_style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(100.0),
            height: length(50.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let (k, s, p) = leaf(50.0, 50.0);
    let a = tree.insert(k, s, p);
    tree.add_child(root, a);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(50.0),
        },
    );

    let now = Instant::now();

    // M4 Phase 8 (§11.7/§11.8 groundwork): real translation reaches
    // Tree::dispatch, but a Scroll event must be a genuine no-op --
    // no outcome, and no side effect on any other tracked state --
    // matching this phase's own explicit "plumbing only" scope.
    let before_hovered = tree.hovered;
    let outcome = tree.dispatch(
        root,
        InputEvent::Scroll {
            delta: ScrollDelta::Lines(0.0, -3.0),
            position: Point::new(25.0, 25.0),
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a Scroll event must produce no real outcome yet"
    );
    assert_eq!(
        tree.hovered, before_hovered,
        "a Scroll event must not touch hover state as a side effect"
    );

    let outcome = tree.dispatch(
        root,
        InputEvent::Scroll {
            delta: ScrollDelta::Pixels(0.0, 40.0),
            position: Point::new(25.0, 25.0),
        },
        now,
    );
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a pixel-delta Scroll event must also produce no real outcome yet"
    );
}

#[test]
fn access_id_round_trips_through_to_access_id_and_from_access_id() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let node = tree.insert(k, s, p);

    let access_id = to_access_id(node);
    let round_tripped = from_access_id(access_id);
    assert_eq!(
        round_tripped, node,
        "KeyData::as_ffi/from_ffi's own documented guarantee: round-tripping \
         through the opaque accesskit::NodeId must return an equal key"
    );
}

#[test]
fn from_access_id_on_a_stale_or_foreign_id_fails_safely_not_silently() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let node = tree.insert(k, s, p);
    let access_id = to_access_id(node);

    tree.remove(node);

    // The real generational-safety claim (§5), applied to an
    // accessibility-client-supplied id: a stale accesskit::NodeId
    // for a since-removed node must not resolve to whatever now
    // occupies that slot.
    let stale = from_access_id(access_id);
    assert!(
        tree.get(stale).is_none(),
        "a stale accesskit::NodeId must round-trip to a NodeId that fails \
         this Tree's own generation check, not one that silently resolves"
    );
}

#[test]
fn activate_produces_activated_for_a_real_node_and_none_for_an_unknown_one() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let node = tree.insert(k, s, p);

    assert_eq!(tree.activate(node), DispatchOutcome::Activated(node));

    tree.remove(node);
    assert_eq!(
        tree.activate(node),
        DispatchOutcome::None,
        "activating a NodeId no longer in this Tree must be a safe no-op, \
         not a panic or a stale Activated outcome"
    );
}

#[test]
fn set_focus_to_jumps_directly_to_the_named_node() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let a = tree.insert(k, s, p);
    let (k, s, p) = leaf(10.0, 10.0);
    let b = tree.insert(k, s, p);

    // Unlike move_focus, set_focus_to doesn't need `a`/`b` to have
    // any access.actions at all -- it's a direct target, the same
    // way a mouse click names its target regardless of that node's
    // own access.actions.
    assert_eq!(tree.set_focus_to(a), Some((None, Some(a))));
    assert_eq!(tree.focused(), Some(a));
    assert_eq!(tree.set_focus_to(b), Some((Some(a), Some(b))));
    assert_eq!(
        tree.focused(),
        Some(b),
        "set_focus_to must jump straight to the named node, not compute a \
         tab-order neighbor"
    );
}

#[test]
fn set_focus_to_an_unknown_node_is_a_safe_no_op() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let real = tree.insert(k, s, p);
    tree.set_focus_to(real);
    let (k, s, p) = leaf(10.0, 10.0);
    let ghost = tree.insert(k, s, p);
    tree.remove(ghost);

    tree.set_focus_to(ghost);
    assert_eq!(
        tree.focused(),
        Some(real),
        "focusing an unknown NodeId must leave the real current focus untouched"
    );
}

#[test]
fn build_access_update_exposes_a_button_with_the_right_role_label_and_bounds() {
    use crate::access::AccessNodeData;
    use crate::access::{Action, Role};

    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(120.0, 40.0);
    let button = tree.insert(kind, style, paint);
    tree.set_access(
        button,
        AccessNodeData::new(Role::Button)
            .with_label("Save")
            .with_action(Action::Click),
    );
    tree.compute_layout(
        button,
        Size {
            width: AvailableSpace::Definite(120.0),
            height: AvailableSpace::Definite(40.0),
        },
    );

    let update = tree.build_access_update(button);
    assert_eq!(
        update.nodes.len(),
        1,
        "expected exactly the one button node"
    );
    let (id, node) = &update.nodes[0];
    assert_eq!(*id, to_access_id(button));
    assert_eq!(node.role(), Role::Button);
    assert_eq!(node.label(), Some("Save"));
    assert!(
        node.supports_action(Action::Click),
        "expected the button's Click action to be reported"
    );
    let bounds = node.bounds().expect("a laid-out node must report bounds");
    assert_eq!(
        (bounds.x0, bounds.y0, bounds.x1, bounds.y1),
        (0.0, 0.0, 120.0, 40.0)
    );

    // `focus` must be a valid value even though nothing was
    // explicitly focused -- §10: "if no specific node has keyboard
    // focus, this must be set to the root."
    assert_eq!(update.focus, to_access_id(button));
    assert_eq!(update.tree_id, accesskit::TreeId::ROOT);
}

/// M15 Phase 1 (§5, §16.7): `TextFieldState::new`'s own real
/// contract -- `cursor` seeds at `content`'s own real end, a real
/// text field's own expected initial-cursor-at-end convention, not
/// `0`.
#[test]
fn text_field_state_new_seeds_the_cursor_at_the_end_of_the_initial_content() {
    let state = TextFieldState::new("hello", "Roboto", 400.0, 16.0);
    assert_eq!(state.content, "hello");
    assert_eq!(
        state.cursor, 5,
        "cursor must start at content's own real end (byte offset 5 for \"hello\")"
    );
    assert_eq!(state.selection_anchor, None);
}

/// A `TextField`'s own real, automatic accessibility derivation:
/// reads `content` directly from `NodeKind::TextField`, not a
/// second, separately-set copy.
#[test]
fn build_access_update_reports_the_real_value_role_and_focus_action_for_a_text_field() {
    use crate::access::{Action, Role};

    let mut tree = Tree::new();
    let (_, style, paint) = leaf(120.0, 32.0);
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new(
            "hello", "Roboto", 400.0, 16.0,
        ))),
        style,
        paint,
    );
    tree.set_access(
        field,
        AccessNodeData::new(Role::TextInput).with_action(Action::Focus),
    );
    tree.compute_layout(
        field,
        Size {
            width: AvailableSpace::Definite(120.0),
            height: AvailableSpace::Definite(32.0),
        },
    );

    let update = tree.build_access_update(field);
    let (_, node) = &update.nodes[0];
    assert_eq!(node.role(), Role::TextInput);
    assert_eq!(
        node.value(),
        Some("hello"),
        "a TextField's own real content must reach the accessibility tree's value, \
         not a stale or missing one"
    );
    assert!(
        node.supports_action(Action::Focus),
        "a TextField must be a real Focus target for Tab/screen-reader reachability"
    );
}

/// A text field with `content` and the access data of a Python `text_input`, laid out.
fn access_field(content: &str, obscured: bool) -> (Tree, NodeId) {
    use crate::access::{Action, Role};

    let mut tree = Tree::new();
    let (_, style, paint) = leaf(120.0, 32.0);
    let mut state = TextFieldState::new(content, "Roboto", 400.0, 16.0);
    state.obscured = obscured;
    let field = tree.insert(NodeKind::TextField(Box::new(state)), style, paint);
    tree.set_access(
        field,
        AccessNodeData::new(Role::TextInput).with_action(Action::Focus),
    );
    tree.compute_layout(
        field,
        Size {
            width: AvailableSpace::Definite(120.0),
            height: AvailableSpace::Definite(32.0),
        },
    );
    (tree, field)
}

/// Every string the update carries, in one: a node's `Debug` lists its label, description, value
/// and children, so a secret anywhere in the update is in this text.
fn everything_said(update: &accesskit::TreeUpdate) -> String {
    format!("{update:?}")
}

/// An obscured (password) field is a password input with no value (no text, no length), anywhere in
/// the update.
#[test]
fn an_obscured_field_exposes_no_plaintext_and_is_a_password_input() {
    use crate::access::Role;

    let (tree, field) = access_field("hunter2", true);
    let update = tree.build_access_update(field);
    let (_, node) = &update.nodes[0];
    assert_eq!(node.role(), Role::PasswordInput);
    assert_eq!(node.value(), None, "no value, so no length either");
    assert!(
        node.supports_action(crate::access::Action::Focus),
        "an obscured field stays a Focus target"
    );
    let said = everything_said(&update);
    assert!(!said.contains("hunter2"), "plaintext in the update: {said}");
}

/// What an app set as the node's `value` or `value_text` cannot put the text back.
#[test]
fn an_obscured_field_keeps_an_app_set_value_out_of_the_update() {
    use crate::access::{AccessExtra, AccessValue};

    let (mut tree, field) = access_field("hunter2", true);
    let mut access = tree.get(field).unwrap().access.clone();
    access.value = Some(AccessValue::Text("hunter2".into()));
    access.extra = Some(Box::new(AccessExtra {
        value_text: Some("hunter2".into()),
        ..AccessExtra::default()
    }));
    tree.set_access(field, access);
    let update = tree.build_access_update(field);
    assert_eq!(update.nodes[0].1.value(), None);
    let said = everything_said(&update);
    assert!(!said.contains("hunter2"), "plaintext in the update: {said}");
}

/// A role the app chose that is not a plain text input is kept; the value is still hidden.
#[test]
fn an_obscured_field_keeps_a_role_that_is_not_a_text_input() {
    use crate::access::Role;

    let (mut tree, field) = access_field("hunter2", true);
    tree.set_access(field, AccessNodeData::new(Role::ComboBox));
    let update = tree.build_access_update(field);
    assert_eq!(update.nodes[0].1.role(), Role::ComboBox);
    assert!(!everything_said(&update).contains("hunter2"));
}

/// A field that is not obscured is as it was: a text input with its real value.
#[test]
fn a_field_that_is_not_obscured_still_says_its_text_and_is_a_text_input() {
    use crate::access::Role;

    let (tree, field) = access_field("hunter2", false);
    let update = tree.build_access_update(field);
    assert_eq!(update.nodes[0].1.role(), Role::TextInput);
    assert_eq!(update.nodes[0].1.value(), Some("hunter2"));
    assert!(
        everything_said(&update).contains("hunter2"),
        "the leak check sees a value when there is one"
    );
}

/// Turning `obscured` on or off changes the next update: the role and the value follow it.
#[test]
fn toggling_obscured_at_runtime_changes_the_next_access_update() {
    use crate::access::Role;

    let (mut tree, field) = access_field("hunter2", false);
    assert_eq!(
        tree.build_access_update(field).nodes[0].1.value(),
        Some("hunter2")
    );
    let _ = tree.take_dirty();
    let set = |tree: &mut Tree, on: bool| {
        let Some(node) = tree.get_mut(field) else {
            unreachable!("the field is in the tree")
        };
        let NodeKind::TextField(state) = &mut node.kind else {
            unreachable!("the node is a text field")
        };
        state.obscured = on;
    };
    set(&mut tree, true);
    assert!(
        tree.take_dirty(),
        "the change owes a frame, and so an update"
    );
    let update = tree.build_access_update(field);
    assert_eq!(update.nodes[0].1.role(), Role::PasswordInput);
    assert!(!everything_said(&update).contains("hunter2"));
    set(&mut tree, false);
    let update = tree.build_access_update(field);
    assert_eq!(update.nodes[0].1.role(), Role::TextInput);
    assert_eq!(update.nodes[0].1.value(), Some("hunter2"));
}

/// M15 Phase 2 (§8, §10): a real `TextField`, already the `Tree`'s own real focused node
/// (every real editing test needs that, so seeding it here avoids
/// repeating a `set_focus_to` call in every single test below).
fn text_field_scene(content: &str) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let (_, root_style, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new(
            content, "Roboto", 400.0, 16.0,
        ))),
        Style {
            size: Size {
                width: length(120.0),
                height: length(24.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.set_focus_to(field);
    (tree, root, field)
}

fn field_state(tree: &Tree, field: NodeId) -> &TextFieldState {
    let NodeKind::TextField(state) = &tree.get(field).unwrap().kind else {
        panic!("expected a TextField node");
    };
    state
}

fn dispatch_key(tree: &mut Tree, root: NodeId, key: Key) -> DispatchOutcome {
    tree.dispatch(
        root,
        InputEvent::KeyPressed { key, shift: false },
        Instant::now(),
    )
}

/// M15 Phase 3 (§16.7): `dispatch_key`'s own real `shift`-held
/// sibling, for selection-extension tests.
fn dispatch_shift_key(tree: &mut Tree, root: NodeId, key: Key) -> DispatchOutcome {
    tree.dispatch(
        root,
        InputEvent::KeyPressed { key, shift: true },
        Instant::now(),
    )
}

/// A `wrap` change leaves a `scroll_anchor` for the text renderer: the field is one it must shape
/// for whether or not it has the focus, and setting its scroll ends the anchor.
#[test]
fn a_scroll_anchor_makes_a_field_shaped_and_set_text_field_scroll_ends_it() {
    let (mut tree, _root, field) = text_field_scene("a\nb");
    tree.clear_focus();
    assert!(tree.shaped_fields().is_empty(), "nothing to shape for");
    let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
        panic!("expected a TextField node");
    };
    state.scroll_anchor = Some(crate::ScrollAnchor {
        horizontal: 0.0,
        vertical: 40.0,
        wrap: Some(false),
        overflow: None,
    });
    assert_eq!(tree.shaped_fields(), vec![field]);
    // The same offsets and stamp as it has: the anchor still ends.
    tree.set_text_field_scroll(field, 0.0, 0.0, 0);
    assert!(field_state(&tree, field).scroll_anchor.is_none());
    assert!(tree.shaped_fields().is_empty());
}

#[test]
fn text_input_with_no_focused_field_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (_, root_style, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let outcome = tree.dispatch(root, InputEvent::TextInput("a".to_string()), Instant::now());
    assert_eq!(outcome, DispatchOutcome::None);
}

#[test]
fn text_input_inserts_at_the_real_cursor_and_advances_it() {
    let (mut tree, root, field) = text_field_scene("hllo");
    // Real cursor starts at content's own end (`TextFieldState::
    // new`'s own contract) -- move it to byte offset 1 (after "h")
    // first via a real ArrowLeft x3 from the end, so the insert
    // below lands in the middle, not just appended.
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_key(&mut tree, root, Key::ArrowRight);

    let outcome = tree.dispatch(root, InputEvent::TextInput("e".to_string()), Instant::now());
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("hllo".to_string()),
        }
    );
    let state = field_state(&tree, field);
    assert_eq!(state.content, "hello");
    assert_eq!(
        state.cursor, 2,
        "cursor must advance past the real inserted text"
    );
}

#[test]
fn backspace_removes_the_real_char_before_the_cursor() {
    let (mut tree, root, field) = text_field_scene("hello");
    let outcome = dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("hello".to_string()),
        }
    );
    let state = field_state(&tree, field);
    assert_eq!(state.content, "hell");
    assert_eq!(state.cursor, 4);
}

#[test]
fn backspace_at_the_real_start_is_a_genuine_no_op() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    let outcome = dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "no real edit happened, so this must not report Changed"
    );
    assert_eq!(field_state(&tree, field).content, "hello");
}

#[test]
fn delete_removes_the_real_char_after_the_cursor() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    let outcome = dispatch_key(&mut tree, root, Key::Delete);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("hello".to_string()),
        }
    );
    let state = field_state(&tree, field);
    assert_eq!(state.content, "ello");
    assert_eq!(state.cursor, 0);
}

#[test]
fn delete_at_the_real_end_is_a_genuine_no_op() {
    let (mut tree, root, field) = text_field_scene("hello");
    let outcome = dispatch_key(&mut tree, root, Key::Delete);
    assert_eq!(outcome, DispatchOutcome::None);
    assert_eq!(field_state(&tree, field).content, "hello");
}

#[test]
fn arrow_keys_move_the_real_cursor_without_reporting_changed() {
    let (mut tree, root, field) = text_field_scene("hi");
    assert_eq!(field_state(&tree, field).cursor, 2);

    let outcome = dispatch_key(&mut tree, root, Key::ArrowLeft);
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "pure cursor movement is not a bound-value change"
    );
    assert_eq!(field_state(&tree, field).cursor, 1);

    dispatch_key(&mut tree, root, Key::ArrowRight);
    assert_eq!(field_state(&tree, field).cursor, 2);
}

#[test]
fn home_and_end_jump_the_real_cursor_to_the_real_edges() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    assert_eq!(field_state(&tree, field).cursor, 0);
    dispatch_key(&mut tree, root, Key::End);
    assert_eq!(field_state(&tree, field).cursor, 5);
}

#[test]
fn a_focused_text_field_inserts_a_real_space_instead_of_activating() {
    let (mut tree, root, field) = text_field_scene("ab");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_key(&mut tree, root, Key::ArrowRight);
    let outcome = dispatch_key(&mut tree, root, Key::Space);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("ab".to_string()),
        },
        "Space on a focused TextField must be a real inserted character, not Activated"
    );
    assert_eq!(field_state(&tree, field).content, "a b");
}

#[test]
fn enter_on_a_focused_text_field_is_consumed_without_inserting_or_activating() {
    let (mut tree, root, field) = text_field_scene("hi");
    let outcome = dispatch_key(&mut tree, root, Key::Enter);
    assert_eq!(
        outcome,
        DispatchOutcome::Submitted(field),
        "a single-line TextField submits on Enter (0.5.6), and never activates or inserts"
    );
    assert_eq!(
        field_state(&tree, field).content,
        "hi",
        "Enter must not insert a newline into a single-line field either"
    );
}

#[test]
fn tab_still_moves_focus_away_from_a_focused_text_field() {
    let (mut tree, root, field) = text_field_scene("hi");
    assert_eq!(tree.focused(), Some(field));
    dispatch_key(&mut tree, root, Key::Tab);
    assert_ne!(
        tree.focused(),
        Some(field),
        "Tab must still move focus away from a focused TextField"
    );
}

#[test]
fn backspace_removes_a_real_multi_byte_utf8_character_whole() {
    // "café" -- "é" is a real 2-byte UTF-8 scalar; a naive
    // byte-at-a-time backspace would corrupt it into invalid UTF-8.
    let (mut tree, root, field) = text_field_scene("café");
    let outcome = dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("café".to_string()),
        }
    );
    assert_eq!(field_state(&tree, field).content, "caf");
}

/// M30 Phase 9 Step 3 (§8, §10): `text_field_scene`'s own real
/// `multiline: true` sibling -- `Code Editor`'s own real scene,
/// every multiline test below builds on this.
fn multiline_field_scene(content: &str) -> (Tree, NodeId, NodeId) {
    let (mut tree, root, field) = text_field_scene(content);
    let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
        panic!("expected a TextField node");
    };
    state.multiline = true;
    (tree, root, field)
}

#[test]
fn enter_on_a_multiline_field_inserts_a_real_newline() {
    let (mut tree, root, field) = multiline_field_scene("ab");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_key(&mut tree, root, Key::ArrowRight);
    let outcome = dispatch_key(&mut tree, root, Key::Enter);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("ab".to_string()),
        },
        "Enter on a multiline TextField must be a real inserted newline, not consumed"
    );
    assert_eq!(field_state(&tree, field).content, "a\nb");
}

/// M31 Phase 2 (§8, §10): the real, new capability this phase adds
/// -- a focused *multiline* field claims `Tab` first and inserts a
/// real `\t`, rather than falling through to focus traversal the
/// way `tab_still_moves_focus_away_from_a_focused_text_field`'s own
/// single-line scene still does (unchanged, proven separately).
#[test]
fn tab_on_a_multiline_field_inserts_a_real_tab_character_instead_of_moving_focus() {
    let (mut tree, root, field) = multiline_field_scene("ab");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_key(&mut tree, root, Key::ArrowRight);
    let outcome = dispatch_key(&mut tree, root, Key::Tab);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("ab".to_string()),
        },
        "Tab on a multiline TextField must be a real inserted \\t, not consumed as a no-op"
    );
    assert_eq!(field_state(&tree, field).content, "a\tb");
    assert_eq!(
        tree.focused(),
        Some(field),
        "a multiline field claiming Tab for indentation must never lose focus over it"
    );
}

/// T-018 (TRE-REQ-018): with `tab_navigates` a multiline field does not claim `Tab`: nothing is
/// typed, the field is not reported as changed, and focus traversal takes the key.
#[test]
fn tab_on_a_multiline_field_with_tab_navigates_types_nothing() {
    let (mut tree, root, field) = multiline_field_scene("ab");
    let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
        panic!("expected a TextField node");
    };
    state.tab_navigates = true;
    let outcome = dispatch_key(&mut tree, root, Key::Tab);
    assert!(
        !matches!(outcome, DispatchOutcome::Changed { .. }),
        "Tab must not edit a field that asked to be left: {outcome:?}"
    );
    assert_eq!(field_state(&tree, field).content, "ab");
}

#[test]
fn tab_on_a_multiline_field_with_a_real_selection_replaces_it_instead_of_inserting_beside_it() {
    // The same real `delete_selection`-then-insert shape `Space`/
    // `Enter` already have for an active selection -- Tab is a
    // real inserted character too, not a special case.
    let (mut tree, root, field) = multiline_field_scene("abcd");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "ab" (0..2)
    let outcome = dispatch_key(&mut tree, root, Key::Tab);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("abcd".to_string()),
        }
    );
    assert_eq!(
        field_state(&tree, field).content,
        "\tcd",
        "Tab must replace a real active selection, not insert beside it"
    );
}

#[test]
fn home_and_end_on_a_multiline_field_jump_to_the_current_line_not_the_whole_buffer() {
    let (mut tree, root, field) = multiline_field_scene("one\ntwo\nthree");
    // Real cursor starts at content's own end (inside "three") --
    // Home/End here must only ever reach "three"'s own real start/
    // end, never byte 0 or the whole buffer's own real end.
    dispatch_key(&mut tree, root, Key::Home);
    assert_eq!(
        field_state(&tree, field).cursor,
        8,
        "Home on a multiline field must land at the current line's own start (after the \
         second '\\n'), not the whole buffer's start"
    );
    dispatch_key(&mut tree, root, Key::End);
    assert_eq!(
        field_state(&tree, field).cursor,
        13,
        "End on a multiline field must land at the current line's own end (content.len(), \
         since 'three' is the last line), matching the whole-buffer case here by coincidence"
    );
}

#[test]
fn home_on_the_first_line_of_a_multiline_field_still_lands_at_byte_zero() {
    let (mut tree, root, field) = multiline_field_scene("one\ntwo");
    // Move the cursor into the first line explicitly, since a
    // fresh field starts at content's own end (inside "two").
    for _ in 0..4 {
        dispatch_key(&mut tree, root, Key::ArrowLeft);
    }
    assert_eq!(
        field_state(&tree, field).cursor,
        3,
        "sanity: cursor now right after \"one\""
    );
    dispatch_key(&mut tree, root, Key::Home);
    assert_eq!(field_state(&tree, field).cursor, 0);
}

#[test]
fn arrow_up_and_down_move_the_cursor_by_line_preserving_its_own_real_column() {
    let (mut tree, root, field) = multiline_field_scene("hello\nhi\nworld");
    // Cursor starts at content's own end -- inside "world", column 5.
    dispatch_key(&mut tree, root, Key::ArrowUp);
    assert_eq!(
        field_state(&tree, field).cursor,
        8,
        "ArrowUp must land on \"hi\"'s own end (column 5 clamped to its real length 2), \
         byte offset 6 (line start after first '\\n') + 2 = 8"
    );
    dispatch_key(&mut tree, root, Key::ArrowDown);
    assert_eq!(
        field_state(&tree, field).cursor,
        14,
        "ArrowDown must move back down to \"world\", recalling the real goal column 5 \
         remembered from before the ArrowUp (M38 Phase 2) -- landing exactly back at \
         the original starting position, not \"hi\"'s own clamped column 2"
    );
}

#[test]
fn arrow_up_and_down_remember_a_real_goal_column_through_a_shorter_line() {
    // M38 Phase 2 (§5, §8): real goal-column memory -- a
    // consecutive run of ArrowUp/ArrowDown must keep landing at
    // the *original* column even after an intermediate shorter
    // line clamps the real cursor to something smaller, not
    // silently adopt that clamped column as the new goal.
    let (mut tree, root, field) = multiline_field_scene("alphabet\nhi\nbanana");
    // Cursor starts at content's own end -- inside "banana", real
    // column 6 ("banana".chars().count()).
    let start = field_state(&tree, field).cursor;
    assert_eq!(start, 18, "sanity: cursor starts at content's own end");

    dispatch_key(&mut tree, root, Key::ArrowUp);
    assert_eq!(
        field_state(&tree, field).cursor,
        11,
        "ArrowUp must land on \"hi\"'s own end (column 6 clamped to its real length 2)"
    );
    dispatch_key(&mut tree, root, Key::ArrowUp);
    assert_eq!(
        field_state(&tree, field).cursor,
        6,
        "a second, consecutive ArrowUp must recall the real *original* goal column 6 \
         from \"banana\" -- landing on \"alphabet\"'s own real column 6 ('e') -- not \
         \"hi\"'s own clamped column 2 (which would land on 'p', byte 2, instead)"
    );
    dispatch_key(&mut tree, root, Key::ArrowDown);
    assert_eq!(
        field_state(&tree, field).cursor,
        11,
        "ArrowDown must move back down to \"hi\"'s own end (the remembered goal 6 still \
         clamps to \"hi\"'s own real length 2)"
    );
    dispatch_key(&mut tree, root, Key::ArrowDown);
    assert_eq!(
        field_state(&tree, field).cursor,
        start,
        "a second, consecutive ArrowDown must recall the same real goal column 6 and \
         land exactly back on the original starting position in \"banana\" -- a full \
         up-up-down-down round trip through a shorter line returns to where it began"
    );
}

#[test]
fn a_non_vertical_move_resets_the_remembered_goal_column() {
    // M38 Phase 2 (§5, §8): only a genuinely *consecutive* run of
    // ArrowUp/ArrowDown remembers a goal column -- any other
    // cursor-moving key in between must reset it, so the next
    // vertical move derives a fresh goal from wherever the cursor
    // now really sits, not a stale one from before the interrupt.
    let (mut tree, root, field) = multiline_field_scene("alphabet\nhi\nbanana");
    dispatch_key(&mut tree, root, Key::ArrowUp);
    assert_eq!(
        field_state(&tree, field).cursor,
        11,
        "sanity: first ArrowUp lands on \"hi\"'s own end, same as the memory test above"
    );
    // A single ArrowLeft is an ordinary horizontal move -- it must
    // reset the goal column even though it doesn't leave "hi".
    dispatch_key(&mut tree, root, Key::ArrowLeft);
    assert_eq!(
        field_state(&tree, field).cursor,
        10,
        "sanity: now between 'h' and 'i' in \"hi\", real column 1"
    );
    dispatch_key(&mut tree, root, Key::ArrowUp);
    assert_eq!(
        field_state(&tree, field).cursor,
        1,
        "ArrowUp after an intervening ArrowLeft must derive a *fresh* goal column (1, \
         \"hi\"'s own real column after the ArrowLeft) rather than recalling \"banana\"'s \
         own stale column 6 from before the interrupt -- landing on 'l' in \"alphabet\" \
         (byte 1), not 'e' (byte 6)"
    );
}

/// M38 Phase 3 (§5, §8) test scene helper: a real fold, set directly
/// on `field`'s own `TextFieldState.folded_ranges` (this file's own
/// private-field access, visible to `mod tests` as a child module of
/// the module that declares `Tree.nodes` -- the same real access
/// every other direct-state test setup in this file already uses).
fn set_folded_ranges(tree: &mut Tree, field: NodeId, range: std::ops::Range<usize>) {
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.folded_ranges = vec![range];
    }
}

#[test]
fn arrow_down_snaps_the_cursor_out_of_a_folded_range_it_would_otherwise_land_inside() {
    // "one\ntwo\nthree\nfour", folded 4..15 ("two\nthree\nfo",
    // deliberately not real-line-aligned -- folds are arbitrary
    // app-supplied byte ranges, §31 Phase 5's own real "no code-
    // structure awareness" contract, so this is a real case this
    // codebase must handle correctly, not just the tidy aligned one).
    let (mut tree, root, field) = multiline_field_scene("one\ntwo\nthree\nfour");
    set_folded_ranges(&mut tree, field, 4..15);
    // Position the cursor inside "one" at real column 2 (byte 2,
    // between 'n' and 'e') so ArrowDown's own natural per-real-line
    // landing computes byte 6 -- strictly inside the fold.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 2;
    }
    dispatch_key(&mut tree, root, Key::ArrowDown);
    assert_eq!(
        field_state(&tree, field).cursor,
        15,
        "ArrowDown's own natural landing (byte 6, real column 2 into \"two\") sits \
         strictly inside the fold 4..15 -- the cursor must snap forward to byte 15, \
         right after the fold's own real marker, not land somewhere genuinely invisible"
    );
}

#[test]
fn home_and_end_also_snap_the_cursor_out_of_a_folded_range() {
    let (mut tree, root, field) = multiline_field_scene("one\ntwo\nthree\nfour");
    set_folded_ranges(&mut tree, field, 4..15);
    // Cursor inside "three" (byte 10), itself already inside the
    // fold -- Home's own natural per-real-line landing (byte 8,
    // "three"'s own real start) is also strictly inside 4..15.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 10;
    }
    dispatch_key(&mut tree, root, Key::Home);
    assert_eq!(
        field_state(&tree, field).cursor,
        15,
        "Home's own natural landing (byte 8, \"three\"'s own real line start) sits \
         strictly inside the fold -- must snap forward to byte 15"
    );
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 10;
    }
    dispatch_key(&mut tree, root, Key::End);
    assert_eq!(
        field_state(&tree, field).cursor,
        15,
        "End's own natural landing (byte 13, \"three\"'s own real line end) also sits \
         strictly inside the fold -- must snap forward to byte 15 too"
    );
}

#[test]
fn landing_exactly_at_a_folds_own_boundary_is_left_alone() {
    // A narrower fold, real-line-aligned this time (4..7, just
    // "two") -- ArrowDown's own natural landing at real column 0
    // lands exactly on the fold's own start (byte 4), a real,
    // visible boundary position (right where the "⋯" marker itself
    // sits), not hidden content. Must NOT be force-moved elsewhere.
    let (mut tree, root, field) = multiline_field_scene("one\ntwo\nthree\nfour");
    set_folded_ranges(&mut tree, field, 4..7);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 0;
    }
    dispatch_key(&mut tree, root, Key::ArrowDown);
    assert_eq!(
        field_state(&tree, field).cursor,
        4,
        "landing exactly at a fold's own start boundary is a real, visible position -- \
         must be left alone, not snapped forward to the fold's own end"
    );
}

#[test]
fn arrow_down_at_the_last_line_is_a_true_no_op() {
    // A fresh field's own real cursor already starts at content's
    // own end (`TextFieldState::new`'s own contract) -- already on
    // the last line, no extra navigation needed to set this up.
    let (mut tree, root, field) = multiline_field_scene("one\ntwo");
    dispatch_key(&mut tree, root, Key::ArrowDown);
    assert_eq!(
        field_state(&tree, field).cursor,
        7,
        "ArrowDown at the buffer's own last line must be a true no-op"
    );
}

#[test]
fn arrow_up_at_the_first_line_is_a_true_no_op() {
    let (mut tree, root, field) = multiline_field_scene("one\ntwo");
    // Walk the real cursor all the way back to byte 0 via plain
    // ArrowLeft (already proven correct, clamps at 0) -- genuinely
    // on the first line, not `Home`, which (correctly, for
    // multiline) only ever jumps to the *current* line's own
    // start, still "two"'s own, not "one"'s.
    for _ in 0.."one\ntwo".len() {
        dispatch_key(&mut tree, root, Key::ArrowLeft);
    }
    assert_eq!(
        field_state(&tree, field).cursor,
        0,
        "sanity: cursor now at byte 0"
    );
    dispatch_key(&mut tree, root, Key::ArrowUp);
    assert_eq!(
        field_state(&tree, field).cursor,
        0,
        "ArrowUp at the buffer's own first line must be a true no-op"
    );
}

#[test]
fn arrow_up_down_home_end_and_enter_are_true_no_ops_for_a_non_multiline_field() {
    // The real backward-compatibility claim: every existing,
    // already-real `TextField` (multiline defaults to `false`)
    // must stay byte-for-byte unchanged by this step.
    let (mut tree, root, field) = text_field_scene("one\ntwo");
    let before = field_state(&tree, field).cursor;
    assert_eq!(
        dispatch_key(&mut tree, root, Key::ArrowUp),
        DispatchOutcome::None
    );
    assert_eq!(
        dispatch_key(&mut tree, root, Key::ArrowDown),
        DispatchOutcome::None
    );
    assert_eq!(
        field_state(&tree, field).cursor,
        before,
        "ArrowUp/ArrowDown must be true no-ops on a single-line field"
    );
    let outcome = dispatch_key(&mut tree, root, Key::Enter);
    assert_eq!(outcome, DispatchOutcome::Submitted(field));
    assert_eq!(
        field_state(&tree, field).content,
        "one\ntwo",
        "Enter must still never insert a newline into a single-line field"
    );
}

#[test]
fn shift_arrow_extends_a_real_selection_from_the_cursor() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home); // cursor -> 0

    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);

    let state = field_state(&tree, field);
    assert_eq!(
        state.selection_anchor,
        Some(0),
        "the anchor must stay at the real position the selection started from"
    );
    assert_eq!(
        state.cursor, 2,
        "the cursor is the selection's own real focus end"
    );
}

#[test]
fn a_bare_arrow_after_a_real_selection_collapses_to_its_near_edge() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "he" (0..2)

    // A bare (non-shift) Left must collapse to the selection's own
    // real left edge (0), not move one more char left from the
    // focus end -- real desktop-editor behavior.
    dispatch_key(&mut tree, root, Key::ArrowLeft);
    let state = field_state(&tree, field);
    assert_eq!(state.cursor, 0);
    assert_eq!(
        state.selection_anchor, None,
        "collapsing must clear the selection"
    );
}

#[test]
fn a_bare_arrow_after_a_real_selection_collapses_to_its_far_edge_when_moving_right() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "he" (0..2)

    dispatch_key(&mut tree, root, Key::ArrowRight);
    let state = field_state(&tree, field);
    assert_eq!(state.cursor, 2);
    assert_eq!(state.selection_anchor, None);
}

#[test]
fn shift_home_and_shift_end_extend_the_real_selection_to_the_real_edges() {
    let (mut tree, root, field) = text_field_scene("hello");
    // cursor starts at content's own end (5).
    dispatch_shift_key(&mut tree, root, Key::Home);
    let state = field_state(&tree, field);
    assert_eq!(state.selection_anchor, Some(5));
    assert_eq!(state.cursor, 0);

    dispatch_key(&mut tree, root, Key::End); // collapse, cursor -> end, clears selection
    dispatch_shift_key(&mut tree, root, Key::Home);
    assert_eq!(field_state(&tree, field).selection_anchor, Some(5));
}

#[test]
fn backspace_deletes_a_real_active_selection_instead_of_one_char() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "he"

    let outcome = dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("hello".to_string()),
        }
    );
    let state = field_state(&tree, field);
    assert_eq!(state.content, "llo");
    assert_eq!(state.cursor, 0);
    assert_eq!(state.selection_anchor, None);
}

#[test]
fn delete_deletes_a_real_active_selection_instead_of_one_char() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "he"

    let outcome = dispatch_key(&mut tree, root, Key::Delete);
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("hello".to_string()),
        }
    );
    assert_eq!(field_state(&tree, field).content, "llo");
}

#[test]
fn typing_over_a_real_selection_replaces_it() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "he"

    let outcome = tree.dispatch(
        root,
        InputEvent::TextInput("HI".to_string()),
        Instant::now(),
    );
    assert_eq!(
        outcome,
        DispatchOutcome::Changed {
            node: field,
            old_value: ChangedValue::Text("hello".to_string()),
        }
    );
    let state = field_state(&tree, field);
    assert_eq!(state.content, "HIllo");
    assert_eq!(state.cursor, 2);
}

#[test]
fn space_over_a_real_selection_replaces_it() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight); // selects "he"

    dispatch_key(&mut tree, root, Key::Space);
    assert_eq!(field_state(&tree, field).content, " llo");
}

#[test]
fn a_collapsed_zero_width_selection_is_not_treated_as_real() {
    // Shift+Right then Shift+Left back to the same spot leaves a
    // real selection_anchor set, but anchor == cursor -- a real
    // editor treats this as "no selection," not an empty delete.
    let (mut tree, root, field) = text_field_scene("hi");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowLeft);
    assert_eq!(field_state(&tree, field).cursor, 0);

    let outcome = dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(
        outcome,
        DispatchOutcome::None,
        "a zero-width selection at the real start must still be a genuine no-op"
    );
    assert_eq!(field_state(&tree, field).content, "hi");
}

#[test]
fn text_field_selected_text_reads_the_real_selected_range() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);

    assert_eq!(tree.text_field_selected_text(field), Some("he".to_string()));
    assert_eq!(
        field_state(&tree, field).content,
        "hello",
        "a pure read must never mutate the field's own real content"
    );
}

#[test]
fn text_field_selected_text_is_none_with_no_real_selection() {
    let (tree, _root, field) = text_field_scene("hello");
    assert_eq!(
        tree.text_field_selected_text(field),
        None,
        "a freshly created field has no real selection at all"
    );
}

#[test]
fn text_field_selected_text_is_none_for_a_non_text_field_node() {
    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(10.0, 10.0);
    let rect = tree.insert(kind, style, paint);
    assert_eq!(tree.text_field_selected_text(rect), None);
}

#[test]
fn cut_text_field_selection_reads_and_deletes_the_real_selection() {
    let (mut tree, root, field) = text_field_scene("hello");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);
    dispatch_shift_key(&mut tree, root, Key::ArrowRight);

    let cut = tree.cut_text_field_selection(field);
    assert_eq!(cut, Some("he".to_string()));
    let state = field_state(&tree, field);
    assert_eq!(
        state.content, "llo",
        "the real selected range must actually be removed, not just read"
    );
    assert_eq!(state.cursor, 0);
    assert_eq!(state.selection_anchor, None);
}

#[test]
fn cut_text_field_selection_with_no_real_selection_is_a_true_no_op() {
    let (mut tree, _root, field) = text_field_scene("hello");
    assert_eq!(tree.cut_text_field_selection(field), None);
    assert_eq!(field_state(&tree, field).content, "hello");
}

fn dispatch_ime_preedit(tree: &mut Tree, root: NodeId, text: &str) -> DispatchOutcome {
    tree.dispatch(
        root,
        InputEvent::ImePreedit(text.to_string(), None),
        Instant::now(),
    )
}

#[test]
fn ime_preedit_sets_the_real_focused_fields_own_preview_without_touching_content() {
    let (mut tree, root, field) = text_field_scene("hi");
    let outcome = dispatch_ime_preedit(&mut tree, root, "n");
    assert_eq!(
        outcome,
        DispatchOutcome::Composed {
            node: field,
            phase: crate::input::ComposePhase::Start,
            text: "n".to_string(),
            cursor: None,
        },
        "a composition preview is a Composed outcome (0.5.6), never a content change"
    );
    let state = field_state(&tree, field);
    assert_eq!(state.preedit, Some("n".to_string()));
    assert_eq!(
        state.content, "hi",
        "a real preedit must never touch committed content"
    );
}

#[test]
fn ime_preedit_with_an_empty_string_clears_a_real_active_preview() {
    let (mut tree, root, field) = text_field_scene("hi");
    dispatch_ime_preedit(&mut tree, root, "n");
    assert_eq!(field_state(&tree, field).preedit, Some("n".to_string()));

    dispatch_ime_preedit(&mut tree, root, "");
    assert_eq!(
        field_state(&tree, field).preedit,
        None,
        "an empty preedit string is winit's own real 'cleared' convention"
    );
}

#[test]
fn ime_preedit_with_no_focused_field_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (_, root_style, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let outcome = dispatch_ime_preedit(&mut tree, root, "n");
    assert_eq!(outcome, DispatchOutcome::None);
}

#[test]
fn a_real_text_input_commit_clears_a_stale_preedit() {
    let (mut tree, root, field) = text_field_scene("hi");
    dispatch_ime_preedit(&mut tree, root, "n");
    assert_eq!(field_state(&tree, field).preedit, Some("n".to_string()));

    tree.dispatch(
        root,
        InputEvent::TextInput("\u{5462}".to_string()),
        Instant::now(),
    );
    let state = field_state(&tree, field);
    assert_eq!(state.content, "hi\u{5462}");
    assert_eq!(
        state.preedit, None,
        "a real Commit (reaching TextInput) must clear the stale preview"
    );
}

/// M18 Phase 1 (§8, §10): a real click-to-focus, scoped to
/// `TextField` -- `text_field_scene` is deliberately NOT reused here
/// (it pre-focuses via `set_focus_to`), since this test's own claim
/// is that a plain `PointerPressed` genuinely does the focusing.
#[test]
fn pointer_press_on_a_text_field_moves_focus_there() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(120.0),
            height: length(24.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
        Style {
            size: Size {
                width: length(120.0),
                height: length(24.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(120.0),
            height: AvailableSpace::Definite(24.0),
        },
    );
    assert_eq!(tree.focused(), None, "must start genuinely unfocused");

    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        Instant::now(),
    );
    assert_eq!(
        tree.focused(),
        Some(field),
        "a real click on a TextField must move real focus there, the same as every real \
         desktop text field"
    );
}

/// M53 Phase 1 (§8, §10, §11.3): the real gap found while scoping
/// context menus for `TextField`/`CodeEditor` -- a right-click must
/// focus the field too, or a Copy/Cut/Paste context-menu item would
/// act on whatever was last left-clicked, not the field the user
/// just right-clicked.
#[test]
fn pointer_right_click_on_a_text_field_also_moves_focus_there() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(120.0),
            height: length(24.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
        Style {
            size: Size {
                width: length(120.0),
                height: length(24.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(120.0),
            height: AvailableSpace::Definite(24.0),
        },
    );
    assert_eq!(tree.focused(), None, "must start genuinely unfocused");

    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(10.0, 10.0),
            button: PointerButton::Secondary,
        },
        Instant::now(),
    );
    assert_eq!(
        tree.focused(),
        Some(field),
        "a real right-click on a TextField must move real focus there too, so a context \
         menu opened by the same right-click acts on the correct field"
    );
}

/// A primary press that gives a text input the focus leaves it waiting for the caret the press
/// places (`text_press_pending`), so what runs between the two (a `focus` listener asking for
/// the input's scroll) does not scroll the text to the old caret under the pointer.
#[test]
fn a_primary_press_that_focuses_a_text_input_holds_its_caret_follow_until_the_press_ends() {
    fn scene() -> (Tree, NodeId, NodeId) {
        let mut tree = Tree::new();
        let size = Style {
            size: Size {
                width: length(120.0),
                height: length(24.0),
            },
            ..Default::default()
        };
        let (_, _, root_paint) = leaf(0.0, 0.0);
        let root = tree.insert(NodeKind::Container, size.clone(), root_paint);
        let field = tree.insert(
            NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
            size,
            PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
        );
        tree.add_child(root, field);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(120.0),
                height: AvailableSpace::Definite(24.0),
            },
        );
        (tree, root, field)
    }
    let press = |button| InputEvent::PointerPressed {
        position: Point::new(10.0, 10.0),
        button,
    };

    let (mut tree, root, field) = scene();
    assert!(!tree.text_press_pending(field));
    tree.dispatch(root, press(PointerButton::Primary), Instant::now());
    assert_eq!(tree.focused(), Some(field));
    assert!(
        tree.text_press_pending(field),
        "the press has not placed its caret yet"
    );
    tree.end_text_press();
    assert!(!tree.text_press_pending(field));

    // Already focused: nothing to wait for.
    tree.dispatch(root, press(PointerButton::Primary), Instant::now());
    assert!(!tree.text_press_pending(field));

    // A right-click focuses it but places no caret: no wait.
    let (mut tree, root, field) = scene();
    tree.dispatch(root, press(PointerButton::Secondary), Instant::now());
    assert_eq!(tree.focused(), Some(field));
    assert!(!tree.text_press_pending(field));

    // Focus moving on ends the wait.
    let (mut tree, root, field) = scene();
    tree.dispatch(root, press(PointerButton::Primary), Instant::now());
    assert!(tree.text_press_pending(field));
    tree.clear_focus();
    assert!(!tree.text_press_pending(field));
}

#[test]
fn pointer_press_on_a_non_text_field_does_not_move_focus() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(100.0, 100.0);
    let root = tree.insert(k, s, p);
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        },
        Instant::now(),
    );
    assert_eq!(
        tree.focused(),
        None,
        "clicking an ordinary Rect must never move focus -- this is scoped to TextField, \
         not a generic click-to-focus for every node kind"
    );
}

/// M18 Phase 1 (§8, §11.9, §11.10): `hit_test_local`'s own real
/// claim -- it must report the SAME local point `draw_own`
/// painted into, under a real ancestor transform, not just the same
/// hit `NodeId` `hit_test` already proved (`hit_test_follows_an_
/// ancestor_translate_transform`, above).
#[test]
fn hit_test_local_reports_the_click_in_the_hit_nodes_own_local_space() {
    let mut tree = Tree::new();
    let root_style = Style {
        size: Size {
            width: length(200.0),
            height: length(200.0),
        },
        ..Default::default()
    };
    let (_, _, root_paint) = leaf(0.0, 0.0);
    let root = tree.insert(NodeKind::Container, root_style, root_paint);

    let (_, camera_style, camera_paint) = leaf(200.0, 200.0);
    let camera = tree.insert(NodeKind::Container, camera_style, camera_paint);
    tree.add_child(root, camera);

    let (k, s, p) = leaf(50.0, 50.0);
    let chip = tree.insert(k, s, p);
    tree.add_child(camera, chip);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(200.0),
        },
    );

    assert_eq!(
        tree.hit_test_local(root, Point::new(25.0, 25.0)),
        Some((chip, Point::new(25.0, 25.0))),
        "with no transform applied, the local point must equal the canvas point"
    );

    // Same real (100, 100) translate `hit_test_follows_an_ancestor_
    // translate_transform` already proves moves `chip` to canvas
    // (100,100)-(150,150) -- a click at canvas (125, 125) must
    // report chip's own LOCAL point as (25, 25), the inverse-
    // transformed coordinate `draw_own` itself painted at, not
    // the raw canvas point.
    tree.get_mut(camera).unwrap().paint.transform.current = Affine::translate((100.0, 100.0));
    assert_eq!(
        tree.hit_test_local(root, Point::new(125.0, 125.0)),
        Some((chip, Point::new(25.0, 25.0))),
    );
}

#[test]
fn set_text_field_cursor_moves_the_cursor_and_clears_a_selection() {
    let (mut tree, _root, field) = text_field_scene("hello");
    {
        let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
            panic!("expected a TextField node");
        };
        state.selection_anchor = Some(0);
        state.cursor = 5;
    }
    let moved = tree.set_text_field_cursor(field, 2);
    assert!(moved);
    let state = field_state(&tree, field);
    assert_eq!(state.cursor, 2);
    assert_eq!(
        state.selection_anchor, None,
        "a plain click-driven cursor move must collapse any active selection"
    );
}

#[test]
fn set_text_field_cursor_clamps_beyond_content_length() {
    let (mut tree, _root, field) = text_field_scene("hi");
    assert!(tree.set_text_field_cursor(field, 999));
    assert_eq!(field_state(&tree, field).cursor, 2);
}

/// M38 Phase 7 (§5, §8) test scene: a real, laid-out, focused
/// multiline field with 20 real lines ("line0".."line19"), each
/// exactly 6 real bytes ("lineN\n") so a target line's own real
/// byte offset is simply `line_index * 6` -- a real, bounded
/// 200x100 viewport, `font_size = 14.0` matching `Tree::CODE_
/// EDITOR_LINE_HEIGHT_RATIO`'s own real 1.35 multiplier for a
/// real, hand-verifiable `line_height = 18.9`.
///
/// M39 Phase 1 (§5, §8): the field is its own real `compute_
/// layout` root now -- real debugging while writing this phase's
/// own new horizontal scene found a real, latent bug in the
/// original wrapping-`Container`-root pattern this helper used to
/// have: `leaf(0.0, 0.0)`'s own explicit zero-width root style
/// puts the field inside a real, explicit *zero-width* flex-row
/// parent, and taffy's own default `flex_shrink: 1.0` genuinely
/// shrinks the field's own main-axis (width) size to fit that
/// zero available space -- real, silently wrong `layout(field).
/// size.width`, invisible only because no test here ever read it
/// (height survives, since it's the cross axis, where an explicit
/// size is honored directly rather than stretched). Mirrors
/// `scrollable_view`'s own already-correct pattern (`tree/tests.rs`, M38
/// Phase 6).
fn caret_follow_scene() -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let content = (0..20)
        .map(|i| format!("line{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut state = TextFieldState::new(content, "Monospace", 400.0, 14.0);
    state.multiline = true;
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        Style {
            size: Size {
                width: length(200.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.compute_layout(
        field,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    tree.set_focus_to(field);
    (tree, field, field)
}

#[test]
fn scroll_text_field_caret_into_view_scrolls_down_to_reveal_a_caret_below_the_viewport() {
    let (mut tree, _root, field) = caret_follow_scene();
    // Line 5's own real start: 5 lines * 6 real bytes ("lineN\n")
    // each = byte 30. caret_top = 5 * 18.9 = 94.5, caret_bottom =
    // 113.4 -- past the real 100px viewport (scroll starts at 0),
    // so this must scroll down to `caret_bottom - viewport_height`
    // = 113.4 - 100 = 13.4.
    tree.set_text_field_cursor(field, 30);
    let scroll = field_state(&tree, field).scroll_offset.current;
    assert!(
        (scroll - 13.4).abs() < 0.01,
        "must scroll down exactly enough to reveal line 5's own real bottom edge, got {scroll}"
    );
}

/// 0.5.1 (#53): the viewport the caret must stay in is the content box, not
/// the border box -- a field padded 20 top and bottom shows 60 of its 100.
#[test]
fn scroll_text_field_caret_into_view_uses_the_content_box_of_a_padded_field() {
    let mut tree = Tree::new();
    let content = (0..20)
        .map(|i| format!("line{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut state = TextFieldState::new(content, "Monospace", 400.0, 14.0);
    state.multiline = true;
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        Style {
            size: Size {
                width: length(200.0),
                height: length(100.0),
            },
            padding: taffy::geometry::Rect {
                left: length(0.0),
                top: length(20.0),
                right: length(0.0),
                bottom: length(20.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.compute_layout(
        field,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    tree.set_focus_to(field);
    // Line 5's bottom edge is at 113.4. A 100px viewport scrolls to 13.4
    // (the unpadded test above); the 60px content box scrolls to 53.4.
    tree.set_text_field_cursor(field, 30);
    let scroll = field_state(&tree, field).scroll_offset.current;
    assert!(
        (scroll - 53.4).abs() < 0.01,
        "must reveal the caret within the 60px content box, got {scroll}"
    );
}

#[test]
fn scroll_text_field_caret_into_view_scrolls_back_up_to_reveal_a_caret_above_the_viewport() {
    let (mut tree, _root, field) = caret_follow_scene();
    // First scroll down to a real, deep position (line 15).
    tree.set_text_field_cursor(field, 90);
    assert!(
        field_state(&tree, field).scroll_offset.current > 0.0,
        "sanity: scrolled down for line 15"
    );
    // Then jump the cursor back to the real content start (line 0)
    // -- caret_top = 0.0, below any positive scroll, so this must
    // scroll all the way back to exactly 0.0.
    tree.set_text_field_cursor(field, 0);
    let scroll = field_state(&tree, field).scroll_offset.current;
    assert_eq!(
        scroll, 0.0,
        "must scroll all the way back up to reveal line 0, got {scroll}"
    );
}

#[test]
fn scroll_text_field_caret_into_view_is_a_true_no_op_for_a_single_line_field() {
    // A single-line field never scrolls at all, regardless of how
    // long its own real content is or where the cursor lands --
    // `Tree::scroll_text_field_caret_into_view`'s own real
    // `!state.multiline` guard.
    let (mut tree, root, field) = text_field_scene("a very long single line of real text");
    dispatch_key(&mut tree, root, Key::Home);
    dispatch_key(&mut tree, root, Key::End);
    assert_eq!(
        field_state(&tree, field).scroll_offset.current,
        0.0,
        "a single-line field's own scroll_offset must never move"
    );
}

/// M39 Phase 1 (§5, §8) test scene: a real, laid-out, focused
/// multiline field with three real lines -- "short", 30 real
/// ASCII 'a' characters (genuinely wider than the real 100px
/// viewport at `font_size = 14.0`, `char_width = 14.0 * 0.6 =
/// 8.4`, so 30 chars = 252px), and "short2". Line 1 (the long
/// one) starts at real byte 6 ("short\n" is 6 bytes), so column
/// `N` on it sits at byte `6 + N` (every char is single-byte
/// ASCII).
fn horizontal_caret_follow_scene() -> (Tree, NodeId, NodeId) {
    // The field is its own real `compute_layout` root -- the
    // identical real pattern `scrollable_view` already proves
    // (`tree/tests.rs`'s own M38 Phase 6 scene helper): a wrapping
    // `Container` root with an explicit `leaf(0.0, 0.0)` style
    // (every *vertical* caret-follow scene's own pattern) puts the
    // field inside a real, explicit *zero-width* flex-row parent
    // -- real, found by direct debugging before writing this fix,
    // not assumed -- so taffy's own default `flex_shrink: 1.0`
    // genuinely shrinks the field's own main-axis (width) size
    // down to fit that zero available space, even though its own
    // `Style` asks for a real 100px. Height survives only because
    // it's the cross axis, where an explicit (non-`Auto`) size is
    // honored directly rather than stretched. Skipping the wrapper
    // root avoids the whole issue: an `Auto`-or-explicit-sized
    // top-level `compute_layout` root takes its own real size
    // straight from the available-space argument, no flex
    // algorithm involved.
    let mut tree = Tree::new();
    let content = format!("short\n{}\nshort2", "a".repeat(30));
    let mut state = TextFieldState::new(content, "Monospace", 400.0, 14.0);
    state.multiline = true;
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0xEE, 0xEE, 0xEE, 0xFF), 0.0, 1.0),
    );
    tree.compute_layout(
        field,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    tree.set_focus_to(field);
    (tree, field, field)
}

#[test]
fn scroll_text_field_caret_into_view_scrolls_right_to_reveal_a_caret_past_the_viewport() {
    let (mut tree, _root, field) = horizontal_caret_follow_scene();
    // Column 20 on the long line: caret_left = 20 * 8.4 = 168.0,
    // caret_right = 176.4 -- past the real 100px viewport (h-
    // scroll starts at 0), so this must scroll right exactly
    // enough to reveal it: 176.4 - 100 = 76.4.
    tree.set_text_field_cursor(field, 26);
    let h_scroll = field_state(&tree, field).horizontal_scroll_offset.current;
    assert!(
        (h_scroll - 76.4).abs() < 0.01,
        "must scroll right exactly enough to reveal column 20's own real right edge, got \
         {h_scroll}"
    );
}

#[test]
fn scroll_text_field_caret_into_view_scrolls_back_left_to_reveal_a_caret_before_the_viewport() {
    let (mut tree, _root, field) = horizontal_caret_follow_scene();
    // First scroll right to a real, deep column (column 25).
    tree.set_text_field_cursor(field, 31);
    assert!(
        field_state(&tree, field).horizontal_scroll_offset.current > 0.0,
        "sanity: scrolled right for column 25"
    );
    // Then jump the cursor back to the real line start (column 0,
    // byte 6) -- caret_left = 0.0, below any positive h-scroll, so
    // this must scroll all the way back to exactly 0.0.
    tree.set_text_field_cursor(field, 6);
    let h_scroll = field_state(&tree, field).horizontal_scroll_offset.current;
    assert_eq!(
        h_scroll, 0.0,
        "must scroll all the way back left to reveal column 0, got {h_scroll}"
    );
}

#[test]
fn set_text_field_cursor_snaps_to_a_real_char_boundary() {
    // "h" + a 3-byte character -- byte offset 2 lands inside it.
    let (mut tree, _root, field) = text_field_scene("h\u{5462}");
    assert!(tree.set_text_field_cursor(field, 2));
    let cursor = field_state(&tree, field).cursor;
    assert!(
        field_state(&tree, field).content.is_char_boundary(cursor),
        "a mid-character offset must snap back to a real char boundary, not corrupt state"
    );
    assert_eq!(
        cursor, 1,
        "must snap DOWN to the boundary before the requested offset"
    );
}

#[test]
fn set_text_field_cursor_on_a_non_text_field_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(100.0, 100.0);
    let root = tree.insert(k, s, p);
    assert!(!tree.set_text_field_cursor(root, 0));
}

#[test]
fn extend_text_field_selection_seeds_the_anchor_at_the_current_cursor_on_first_move() {
    let (mut tree, _root, field) = text_field_scene("hello");
    tree.set_text_field_cursor(field, 2);
    assert_eq!(field_state(&tree, field).selection_anchor, None);

    let extended = tree.extend_text_field_selection(field, 5);
    assert!(extended);
    let state = field_state(&tree, field);
    assert_eq!(
        state.selection_anchor,
        Some(2),
        "the anchor must seed at wherever the cursor already was, the real click position"
    );
    assert_eq!(state.cursor, 5);
}

#[test]
fn extend_text_field_selection_keeps_growing_without_moving_the_anchor() {
    let (mut tree, _root, field) = text_field_scene("hello world");
    tree.set_text_field_cursor(field, 0);
    tree.extend_text_field_selection(field, 3);
    tree.extend_text_field_selection(field, 7);
    tree.extend_text_field_selection(field, 11);
    let state = field_state(&tree, field);
    assert_eq!(
        state.selection_anchor,
        Some(0),
        "repeated drag-move calls must never re-seed or move the anchor"
    );
    assert_eq!(state.cursor, 11);
}

#[test]
fn extend_text_field_selection_clamps_beyond_content_length() {
    let (mut tree, _root, field) = text_field_scene("hi");
    tree.set_text_field_cursor(field, 0);
    assert!(tree.extend_text_field_selection(field, 999));
    assert_eq!(field_state(&tree, field).cursor, 2);
}

#[test]
fn extend_text_field_selection_on_a_non_text_field_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(100.0, 100.0);
    let root = tree.insert(k, s, p);
    assert!(!tree.extend_text_field_selection(root, 0));
}

/// M53 Phase 1 (§8, §10, §11.3): `select_all_text_field` -- real,
/// exact-value proof of the "Select All" convention (anchor at the
/// real start, cursor lands at the real end, matching every real
/// desktop text field's own Ctrl+A behavior).
#[test]
fn select_all_text_field_selects_from_start_to_end() {
    let (mut tree, _root, field) = text_field_scene("hello world");
    tree.set_text_field_cursor(field, 3);
    assert!(tree.select_all_text_field(field));
    let state = field_state(&tree, field);
    assert_eq!(state.selection_anchor, Some(0));
    assert_eq!(state.cursor, 11);
}

#[test]
fn select_all_text_field_on_empty_content_selects_an_empty_range() {
    let (mut tree, _root, field) = text_field_scene("");
    assert!(tree.select_all_text_field(field));
    let state = field_state(&tree, field);
    assert_eq!(state.selection_anchor, Some(0));
    assert_eq!(state.cursor, 0);
}

#[test]
fn select_all_text_field_lands_on_a_real_char_boundary_for_multi_byte_content() {
    // Three 3-byte real characters -- content.len() is a real char
    // boundary already (the end of the string always is), but this
    // proves the cursor lands at the genuine byte length, not a
    // truncated/miscounted one, for real multi-byte UTF-8 content.
    let (mut tree, _root, field) = text_field_scene("\u{5462}\u{5462}\u{5462}");
    assert!(tree.select_all_text_field(field));
    let state = field_state(&tree, field);
    assert_eq!(state.selection_anchor, Some(0));
    assert_eq!(
        state.cursor, 9,
        "three 3-byte chars must select through all 9 real bytes"
    );
    assert!(state.content.is_char_boundary(state.cursor));
}

#[test]
fn select_all_text_field_on_a_non_text_field_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(100.0, 100.0);
    let root = tree.insert(k, s, p);
    assert!(!tree.select_all_text_field(root));
}

/// M32 Phase 6 (§4, §5, §8): a real 3-row terminal seeded with
/// distinct real per-row content ("hello"/"world"/"tre!!"), padded
/// to `cols` with real blank cells -- mirrors `text_field_scene`'s
/// own role for the new `Terminal` selection tests below.
fn terminal_scene(rows: &[&str]) -> (Tree, NodeId) {
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0) as u16;
    let mut tree = Tree::new();
    let mut state = TerminalState::new(cols, rows.len() as u16, "Roboto", 14.0);
    for (row_idx, row) in rows.iter().enumerate() {
        for (col_idx, ch) in row.chars().enumerate() {
            let idx = row_idx * usize::from(cols) + col_idx;
            state.cells[idx].ch = ch;
        }
    }
    let terminal = tree.insert(
        NodeKind::Terminal(Box::new(state)),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0xFF), 0.0, 1.0),
    );
    (tree, terminal)
}

#[test]
fn set_terminal_selection_start_seeds_a_collapsed_selection_at_the_real_cell() {
    let (mut tree, term) = terminal_scene(&["hello"]);
    assert!(tree.set_terminal_selection_start(term, 0, 2));
    let NodeKind::Terminal(state) = &tree.get(term).unwrap().kind else {
        unreachable!()
    };
    assert_eq!(state.selection_start, Some((0, 2)));
    assert_eq!(
        state.selection_end,
        Some((0, 2)),
        "a plain press with no drag yet must leave a collapsed (start == end) selection"
    );
}

#[test]
fn set_terminal_selection_start_on_a_non_terminal_is_a_true_no_op() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(100.0, 100.0);
    let root = tree.insert(k, s, p);
    assert!(!tree.set_terminal_selection_start(root, 0, 0));
}

#[test]
fn extend_terminal_selection_grows_the_real_end_without_moving_the_start() {
    let (mut tree, term) = terminal_scene(&["hello"]);
    tree.set_terminal_selection_start(term, 0, 1);
    assert!(tree.extend_terminal_selection(term, 0, 3));
    let NodeKind::Terminal(state) = &tree.get(term).unwrap().kind else {
        unreachable!()
    };
    assert_eq!(
        state.selection_start,
        Some((0, 1)),
        "the real anchor must not move"
    );
    assert_eq!(state.selection_end, Some((0, 3)));
}

#[test]
fn extend_terminal_selection_seeds_the_start_if_none_was_set_yet() {
    // Real, defensive parity with `extend_text_field_selection`'s
    // own `get_or_insert`-at-first-move shape, even though every
    // real caller (`app.rs`'s own PointerMoved handling) only ever
    // extends after a real press already set the anchor.
    let (mut tree, term) = terminal_scene(&["hello"]);
    assert!(tree.extend_terminal_selection(term, 0, 3));
    let NodeKind::Terminal(state) = &tree.get(term).unwrap().kind else {
        unreachable!()
    };
    assert_eq!(state.selection_start, Some((0, 3)));
}

#[test]
fn terminal_selected_text_reads_a_real_single_row_range() {
    let (mut tree, term) = terminal_scene(&["hello"]);
    tree.set_terminal_selection_start(term, 0, 0);
    tree.extend_terminal_selection(term, 0, 3);
    assert_eq!(tree.terminal_selected_text(term), Some("hel".to_string()));
}

#[test]
fn terminal_selected_text_reads_real_linear_selection_across_multiple_rows() {
    let (mut tree, term) = terminal_scene(&["hello", "world", "tre!!"]);
    tree.set_terminal_selection_start(term, 0, 3);
    tree.extend_terminal_selection(term, 2, 2);
    assert_eq!(
        tree.terminal_selected_text(term),
        Some("lo\nworld\ntr".to_string()),
        "real linear (reading-order) selection: the rest of row 0 from col 3, all of row \
         1, row 2 up to (not including) col 2"
    );
}

#[test]
fn terminal_selected_text_normalizes_a_real_selection_dragged_backward() {
    // A real drag from bottom-right back up to top-left must read
    // identically to the same real range selected forward --
    // `text_field_selected_text`'s own `anchor`/`cursor` ordering
    // establishes the identical real precedent.
    let (mut tree, term) = terminal_scene(&["hello", "world"]);
    tree.set_terminal_selection_start(term, 1, 2);
    tree.extend_terminal_selection(term, 0, 1);
    assert_eq!(
        tree.terminal_selected_text(term),
        Some("ello\nwo".to_string())
    );
}

#[test]
fn terminal_selected_text_is_none_for_a_collapsed_or_absent_selection() {
    let (mut tree, term) = terminal_scene(&["hello"]);
    assert_eq!(
        tree.terminal_selected_text(term),
        None,
        "a freshly created terminal has no real selection at all"
    );
    tree.set_terminal_selection_start(term, 0, 2);
    assert_eq!(
        tree.terminal_selected_text(term),
        None,
        "a collapsed (start == end) selection reads as no real selection, the identical \
         real convention text_field_selected_text already established"
    );
}

/// M39 Phase 4 (§5, §7): a real blank cell's own four new
/// attribute fields must default `false` -- `TerminalCell::blank`
/// is the real value every never-written grid cell starts as
/// (`TerminalState::new`'s own `vec![TerminalCell::blank(); ...]`),
/// so a stray `true` default here would falsely style an entire
/// freshly-constructed terminal.
#[test]
fn terminal_cell_blank_defaults_every_new_attribute_to_false() {
    let cell = TerminalCell::blank();
    assert!(!cell.bold);
    assert!(!cell.dim);
    assert!(!cell.italic);
    assert!(!cell.underline);
    assert!(!cell.inverse);
}

#[test]
fn terminal_selected_text_is_none_for_a_non_terminal_node() {
    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    let rect = tree.insert(k, s, p);
    assert_eq!(tree.terminal_selected_text(rect), None);
}

#[test]
fn terminal_selected_text_trims_real_trailing_blank_cells_per_row() {
    // "hello" seeded into a 10-wide grid pads columns 5-9 with real
    // blank space cells -- selecting the whole row must not
    // include that real, never-actually-there padding.
    let mut tree = Tree::new();
    let mut state = TerminalState::new(10, 1, "Roboto", 14.0);
    for (col, ch) in "hello".chars().enumerate() {
        state.cells[col].ch = ch;
    }
    let term = tree.insert(
        NodeKind::Terminal(Box::new(state)),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0xFF), 0.0, 1.0),
    );
    tree.set_terminal_selection_start(term, 0, 0);
    tree.extend_terminal_selection(term, 0, 10);
    assert_eq!(tree.terminal_selected_text(term), Some("hello".to_string()));
}

/// M22 Phase 1 (§5): `NodeKind::Image` round-trips through
/// `Tree::insert`/`Tree::get` exactly like every other kind -- no
/// special-cased storage, the same "common core + per-kind payload"
/// shape §1 Locked Decisions already establishes.
#[test]
fn nodekind_image_round_trips_through_insert_and_get() {
    let mut tree = Tree::new();
    let image_data = peniko::ImageData {
        data: peniko::Blob::from(vec![0xFFu8, 0x00, 0x00, 0xFF]),
        format: peniko::ImageFormat::Rgba8,
        alpha_type: peniko::ImageAlphaType::Alpha,
        width: 1,
        height: 1,
    };
    let (_, style, paint) = leaf(10.0, 10.0);
    let id = tree.insert(
        NodeKind::Image(ImageState::new(image_data.clone())),
        style,
        paint,
    );

    let NodeKind::Image(state) = &tree.get(id).unwrap().kind else {
        panic!("expected an Image node");
    };
    assert_eq!(state.image, image_data);
}

/// M30 Phase 5 Step 1 (§5, §7): real, direct coverage of the new
/// `Node.hit_testable` opt-out -- proves it actually changes what
/// `hit_test` returns, not just that it compiles. First asserts
/// the real bug this step found (a decorative inner `Rect`
/// permanently steals a hit from its own ancestor), then that
/// `set_hit_testable(id, false)` fixes exactly that.
#[test]
fn hit_testable_false_makes_a_node_defer_to_its_own_ancestor() {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );

    let (kind, mut outer_style, paint) = leaf(100.0, 100.0);
    outer_style.position = Position::Absolute;
    outer_style.inset = TaffyRect {
        left: length(0.0),
        top: length(0.0),
        right: auto(),
        bottom: auto(),
    };
    let outer = tree.insert(kind, outer_style, paint);
    tree.add_child(root, outer);

    // A decorative inner Rect, absolutely positioned to overlap
    // `outer`'s own center point (50, 50).
    let (inner_kind, mut inner_style, inner_paint) = leaf(20.0, 20.0);
    inner_style.position = Position::Absolute;
    inner_style.inset = TaffyRect {
        left: length(40.0),
        top: length(40.0),
        right: auto(),
        bottom: auto(),
    };
    let inner = tree.insert(inner_kind, inner_style, inner_paint);
    tree.add_child(outer, inner);

    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    let point = Point::new(50.0, 50.0);
    assert_eq!(
        tree.hit_test(root, point),
        Some(inner),
        "before opting out, the decorative inner Rect must claim the hit -- the real bug \
         this step found"
    );

    tree.set_hit_testable(inner, Some(false));
    assert_eq!(
        tree.hit_test(root, point),
        Some(outer),
        "after opting out, the same point must resolve to the ancestor instead"
    );
}

// --- M65 (§5, §6): the real per-kind existence counters
// `compute_layout`'s own sync_*_layouts functions consult instead
// of scanning. ------------------------------------------------

#[test]
fn existence_counters_track_insert_and_remove_for_every_real_kind() {
    let mut tree = Tree::new();
    assert_eq!(tree.scroll_view_count, 0);
    assert_eq!(tree.virtual_list_count, 0);

    let scroll_view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    assert_eq!(tree.scroll_view_count, 1);

    let virtual_list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(10, ItemExtent::Fixed(20.0))),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    assert_eq!(tree.virtual_list_count, 1);

    // Inserting an ordinary node of no tracked kind must not move
    // any counter -- the real "only what's actually relevant"
    // contract every counter above depends on.
    let plain = tree.insert(
        NodeKind::Container,
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    assert_eq!(tree.scroll_view_count, 1);
    assert_eq!(tree.virtual_list_count, 1);

    tree.remove(scroll_view);
    assert_eq!(tree.scroll_view_count, 0);
    tree.remove(virtual_list);
    assert_eq!(tree.virtual_list_count, 0);
    tree.remove(plain);
}

/// An ancestor's removal recursively removes a `ScrollView` several
/// levels below it -- each recursive `Tree::remove` call must
/// decrement the counter for its own child, not just the top-level
/// call.
#[test]
fn existence_counters_decrement_correctly_through_recursive_removal() {
    let mut tree = Tree::new();
    let paint = || PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0);
    let root = tree.insert(NodeKind::Container, Style::default(), paint());
    let middle = tree.insert(NodeKind::Container, Style::default(), paint());
    let scroll_view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style::default(),
        paint(),
    );
    tree.add_child(root, middle);
    tree.add_child(middle, scroll_view);
    assert_eq!(tree.scroll_view_count, 1);

    tree.remove(root);
    assert_eq!(
        tree.scroll_view_count, 0,
        "a ScrollView removed only as a side effect of an ancestor's own removal must still \
         decrement the real counter, not leave it stale"
    );
}

/// M36 Phase 1 (§5, §7, §11.7): a real `ScrollView` (100px viewport)
/// with a single 400px-tall child whose content height the caller
/// supplies explicitly.
fn scrollable_view(horizontal: bool) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let (view_w, view_h) = if horizontal {
        (100.0, 50.0)
    } else {
        (100.0, 100.0)
    };
    let view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(horizontal)),
        Style {
            size: Size {
                width: length(view_w),
                height: length(view_h),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let (content_w, content_h) = if horizontal {
        (400.0, 50.0)
    } else {
        (100.0, 400.0)
    };
    let (k, s, p) = leaf(content_w, content_h);
    let content = tree.insert(k, s, p);
    tree.add_child(view, content);
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(view_w),
            height: AvailableSpace::Definite(view_h),
        },
    );
    (tree, view, content)
}

#[test]
fn scroll_scroll_view_by_moves_and_clamps_the_offset_at_both_ends() {
    // 400px of real content in a 100px viewport -- max_scroll =
    // 400 - 100 = 300.0, the identical real clamp math
    // `scroll_virtual_list_by`'s own sibling test already proves.
    let (mut tree, view, _content) = scrollable_view(false);

    tree.scroll_scroll_view_by(view, 50.0);
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert_eq!(state.scroll.current, 50.0);

    tree.scroll_scroll_view_by(view, 1000.0);
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert_eq!(
        state.scroll.current, 300.0,
        "must clamp to the real content-extent-minus-viewport max, not overshoot"
    );

    tree.scroll_scroll_view_by(view, -10_000.0);
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert_eq!(
        state.scroll.current, 0.0,
        "must clamp at the real lower bound too, not go negative"
    );
}

#[test]
fn thumb_geometry_computes_the_real_track_thumb_and_along_values() {
    // M38 Phase 6 (§5, §7, §11.7): 100px viewport, 400px content --
    // pyCopper's own real `thumb_geometry` math, ported directly.
    // track = 100 - 2*2 (margin) = 96. thumb = max(96*(100/400),
    // 32 (min length)) = max(24, 32) = 32.
    let (mut tree, view, _content) = scrollable_view(false);
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert_eq!(
        state.thumb_geometry(100.0, 400.0),
        (96.0, 32.0, 2.0),
        "at scroll 0, `along` must sit at the real starting margin"
    );

    tree.scroll_scroll_view_by(view, 150.0); // half of max_scroll (300)
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    let (track, thumb, along) = state.thumb_geometry(100.0, 400.0);
    assert_eq!(
        (track, thumb),
        (96.0, 32.0),
        "track/thumb don't depend on scroll position"
    );
    assert!(
        (along - 34.0).abs() < 0.001,
        "at half scroll, `along` must sit halfway across the real (track - thumb) = 64px \
         of travel (2 + 64*0.5 = 34), got {along}"
    );
}

#[test]
fn grabs_scroll_view_thumb_is_true_only_within_the_real_thumb_plus_slop() {
    // Vertical view: thumb sits on the right edge, x in
    // [100-4-2, 100-2] = [94, 98], y in [2, 34] at scroll 0
    // (`thumb_geometry_computes_the_real_track_thumb_and_along_
    // values`'s own proof above).
    let (tree, view, _content) = scrollable_view(false);
    assert!(
        tree.grabs_thumb(view, Point::new(96.0, 18.0)).is_some(),
        "a point squarely inside the real thumb rect must grab it"
    );
    assert!(
        tree.grabs_thumb(view, Point::new(94.0 - 5.0, 18.0))
            .is_some(),
        "a point just within the real SCROLLBAR_GRAB_SLOP tolerance must still grab it"
    );
    assert!(
        tree.grabs_thumb(view, Point::new(10.0, 10.0)).is_none(),
        "a point nowhere near the real thumb (e.g. over the scrolled content) must not grab it"
    );
}

#[test]
fn update_scroll_view_thumb_drag_moves_the_scroll_offset_proportionally_to_pointer_travel() {
    let (mut tree, view, _content) = scrollable_view(false);
    // Start a real drag exactly the way `PointerPressed`'s own
    // dispatch arm does: anchor the current pointer coordinate and
    // scroll offset, then mark the view as the live drag target.
    let NodeKind::ScrollView(state) = &mut tree.get_mut(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    state.bar.drag_anchor = Some((18.0, 0.0));
    tree.dragging = Some(view);

    // track - thumb = 96 - 32 = 64px of real thumb travel maps to
    // the real 300px of max_scroll -- moving the pointer down by
    // 32px (half the real travel) must move scroll by half of
    // max_scroll (150).
    tree.update_thumb_drag(view, Point::new(0.0, 50.0));
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert!(
        (state.scroll.current - 150.0).abs() < 0.001,
        "half the real thumb travel must move scroll by half of max_scroll, got {}",
        state.scroll.current
    );
}

#[test]
fn a_scroll_view_shorter_than_its_own_content_has_zero_max_scroll_content_extent_only_this_deep() {
    let mut tree = Tree::new();
    let view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(500.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let (k, s, p) = leaf(100.0, 200.0);
    let content = tree.insert(k, s, p);
    tree.add_child(view, content);
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(500.0),
        },
    );

    tree.scroll_scroll_view_by(view, 50.0);
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert_eq!(
        state.scroll.current, 0.0,
        "content shorter than its own viewport can't scroll at all, correctly"
    );
}

#[test]
fn dispatch_scroll_over_a_scroll_views_child_updates_its_real_scroll_offset() {
    let (mut tree, view, content) = scrollable_view(false);
    let _ = content;
    // A real wheel notch over the scrolled content itself (not the
    // view's own root pixel) must still bubble up to the view's own
    // scroll offset, the identical real proof `VirtualList`'s own
    // sibling test already establishes.
    let outcome = tree.dispatch(
        view,
        InputEvent::Scroll {
            delta: ScrollDelta::Lines(0.0, -2.0),
            position: Point::new(50.0, 50.0),
        },
        Instant::now(),
    );
    assert_eq!(outcome, DispatchOutcome::None);
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    assert_eq!(
        state.scroll.current, 80.0,
        "2.0 lines * the engine's 40px wheel notch == 80.0px"
    );
}

/// M36 Phase 1 (§5, §7, §11.7): the real, decisive proof this whole
/// phase's own design choice exists for -- unlike `VirtualList`
/// (this phase's own investigation found a real, previously
/// undiscovered hit-test-after-scroll bug there), a real, specific
/// grandchild inside a `ScrollView`'s scrolled content must
/// resolve correctly to a point at its own current, post-scroll
/// screen position, and *not* to a point at its own stale,
/// pre-scroll position -- a genuinely decisive proof (unlike
/// testing the single content child alone, whose own full 400px
/// local extent would trivially contain almost any in-viewport
/// point regardless of whether scroll were ever subtracted at
/// all).
#[test]
fn hit_test_after_a_real_scroll_resolves_a_real_grandchild_at_its_own_post_scroll_position() {
    let (mut tree, view, content) = scrollable_view(false);
    // A real, narrow marker grandchild at content-local y 200..220
    // -- the identical real `Position::Absolute` + `inset`
    // technique every other precisely-positioned node in this
    // codebase already uses.
    let (k, s, p) = leaf(100.0, 20.0);
    let marker = tree.insert(k, s, p);
    let mut marker_style = tree.get(marker).unwrap().layout_style.clone();
    marker_style.position = Position::Absolute;
    marker_style.inset = TaffyRect {
        left: length(0.0),
        top: length(200.0),
        right: auto(),
        bottom: auto(),
    };
    tree.set_layout_style(marker, marker_style);
    tree.add_child(content, marker);

    tree.scroll_scroll_view_by(view, 150.0);
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );

    // After scrolling by 150, the marker's own real content-local
    // slot (200..220) now sits at real screen y (200-150)..(220-150)
    // = 50..70 -- a point there must hit the marker specifically.
    let hit_post_scroll = tree.hit_test(view, Point::new(50.0, 60.0));
    assert_eq!(
        hit_post_scroll,
        Some(marker),
        "a real point at the marker's own genuine post-scroll screen position must hit it"
    );

    // The marker's own *stale*, pre-scroll screen position (as if
    // scroll had never been subtracted, real screen y 200..220) is
    // now entirely past the real 100px viewport -- `VirtualList`'s
    // own real gap would have kept resolving there; this design
    // must not.
    let hit_stale = tree.hit_test(view, Point::new(50.0, 210.0));
    assert_ne!(
        hit_stale,
        Some(marker),
        "a real point at the marker's own stale, pre-scroll position must not still \
         resolve to it -- that's the exact real bug this phase's own design avoids"
    );
    let _ = content;
}

// --- 0.4.3 M18: the scroll core added in 0.4.2 M12 and 0.4.3 M15 -----------

fn offset_of(tree: &Tree, view: NodeId) -> f64 {
    let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
        panic!("expected a ScrollView");
    };
    state.scroll.current
}

/// A vertical 100x100 view over a 100x400 column holding a box of each
/// height in `heights`, top to bottom, laid out.
fn view_over_boxes(heights: &[f32]) -> (Tree, NodeId, Vec<NodeId>) {
    let mut tree = Tree::new();
    let view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(100.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let content = tree.insert(
        NodeKind::Rect,
        Style {
            size: Size {
                width: length(100.0),
                height: length(400.0),
            },
            flex_direction: FlexDirection::Column,
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    tree.add_child(view, content);
    let boxes = heights
        .iter()
        .map(|&h| {
            let (k, s, p) = leaf(100.0, h);
            let id = tree.insert(k, s, p);
            tree.add_child(content, id);
            id
        })
        .collect();
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (tree, view, boxes)
}

#[test]
fn max_scroll_is_the_content_past_the_viewport_along_the_views_axis() {
    let (tree, view, _) = scrollable_view(false);
    assert_eq!(
        tree.max_scroll(view),
        Some(300.0),
        "400 of content, 100 of view"
    );
    let (tree, view, _) = scrollable_view(true);
    assert_eq!(
        tree.max_scroll(view),
        Some(300.0),
        "measured across, not down"
    );
}

#[test]
fn max_scroll_is_zero_when_content_fits_and_none_without_content() {
    let mut tree = Tree::new();
    let empty = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style::default(),
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    assert_eq!(tree.max_scroll(empty), None, "no content yet");
    let (k, s, p) = leaf(10.0, 10.0);
    let plain = tree.insert(k, s, p);
    assert_eq!(tree.max_scroll(plain), None, "not a scroll view");

    let mut tree = Tree::new();
    let view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(500.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let (k, s, p) = leaf(100.0, 200.0);
    let content = tree.insert(k, s, p);
    tree.add_child(view, content);
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(500.0),
        },
    );
    assert_eq!(
        tree.max_scroll(view),
        Some(0.0),
        "content that fits has no travel"
    );
}

#[test]
fn scroll_view_for_key_finds_the_nearest_view_along_the_keys_axis() {
    // 0.4.4 M21: one that can move the key's way, too.
    let (mut tree, view, content) = scrollable_view(false);
    for key in [Key::ArrowDown, Key::PageDown, Key::End] {
        assert_eq!(
            tree.scroll_view_for_key(content, key),
            Some(view),
            "{key:?}"
        );
    }
    for key in [Key::ArrowUp, Key::PageUp, Key::Home] {
        assert_eq!(
            tree.scroll_view_for_key(content, key),
            None,
            "{key:?} at the top"
        );
    }
    for key in [Key::ArrowLeft, Key::ArrowRight] {
        assert_eq!(
            tree.scroll_view_for_key(content, key),
            None,
            "{key:?} is across"
        );
    }
    tree.scroll_scroll_view_by(view, 100.0);
    for key in [
        Key::ArrowUp,
        Key::ArrowDown,
        Key::PageUp,
        Key::PageDown,
        Key::Home,
        Key::End,
    ] {
        assert_eq!(
            tree.scroll_view_for_key(content, key),
            Some(view),
            "{key:?} mid-way"
        );
    }

    let (tree, view, content) = scrollable_view(true);
    for key in [Key::ArrowRight, Key::End] {
        assert_eq!(
            tree.scroll_view_for_key(content, key),
            Some(view),
            "{key:?}"
        );
    }
    for key in [Key::ArrowLeft, Key::Home, Key::PageDown] {
        assert_eq!(tree.scroll_view_for_key(content, key), None, "{key:?}");
    }
    assert_eq!(
        tree.scroll_view_for_key(view, Key::ArrowRight),
        Some(view),
        "itself"
    );
}

#[test]
fn scroll_view_for_key_passes_a_carousel_for_the_page_around_it() {
    // A 100x50 carousel over 400, at the top of a page with 300 of travel.
    let (mut tree, page, boxes) = view_over_boxes(&[50.0]);
    let carousel = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(true)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let (k, s, p) = leaf(400.0, 50.0);
    let item = tree.insert(k, s, p);
    tree.add_child(carousel, item);
    tree.add_child(boxes[0], carousel);
    tree.compute_layout(
        page,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    assert_eq!(
        tree.scroll_view_for_key(item, Key::ArrowRight),
        Some(carousel)
    );
    assert_eq!(
        tree.scroll_view_for_key(item, Key::ArrowDown),
        Some(page),
        "across it"
    );
    assert_eq!(
        tree.scroll_view_for_key(item, Key::End),
        Some(carousel),
        "nearest"
    );
    tree.scroll_scroll_view_by(carousel, 1000.0);
    assert_eq!(
        tree.scroll_view_for_key(item, Key::End),
        Some(page),
        "0.4.4 M21: at the carousel's end, End chains to the page"
    );
    assert_eq!(tree.scroll_view_for_key(item, Key::Home), Some(carousel));
    assert_eq!(
        tree.scroll_view_for_key(item, Key::ArrowRight),
        None,
        "nothing can"
    );
}

#[test]
fn scroll_by_key_moves_a_line_a_page_or_to_an_end_clamped() {
    let (mut tree, view, _) = scrollable_view(false);
    tree.take_dirty();
    assert!(tree.scroll_by_key(view, Key::ArrowDown));
    assert_eq!(offset_of(&tree, view), KEY_SCROLL_LINE);
    assert!(tree.take_dirty(), "a key scroll repaints");
    assert!(tree.scroll_by_key(view, Key::PageDown));
    assert_eq!(
        offset_of(&tree, view),
        KEY_SCROLL_LINE + 100.0,
        "one viewport"
    );
    assert!(tree.scroll_by_key(view, Key::End));
    assert_eq!(offset_of(&tree, view), 300.0);
    assert!(
        !tree.scroll_by_key(view, Key::PageDown),
        "clamped at the end"
    );
    assert_eq!(offset_of(&tree, view), 300.0);
    assert!(tree.scroll_by_key(view, Key::Home));
    assert_eq!(offset_of(&tree, view), 0.0);
    tree.take_dirty();
    assert!(
        !tree.scroll_by_key(view, Key::ArrowUp),
        "already at the top"
    );
    assert!(!tree.take_dirty(), "nothing moved, nothing to repaint");
}

#[test]
fn scroll_into_view_moves_the_least_that_shows_the_node() {
    // Boxes at 0..20, 20..250 (a spacer), and 250..270.
    let (mut tree, view, boxes) = view_over_boxes(&[20.0, 230.0, 20.0]);
    assert!(!tree.scroll_into_view(boxes[0]), "already visible");
    assert_eq!(offset_of(&tree, view), 0.0);
    assert!(tree.scroll_into_view(boxes[2]));
    assert_eq!(
        offset_of(&tree, view),
        170.0,
        "its bottom at the view's bottom"
    );
}

#[test]
fn scroll_into_view_aligns_a_node_longer_than_its_view_to_its_start() {
    // A 150-tall box at 250, in a 100-tall view.
    let (mut tree, view, boxes) = view_over_boxes(&[250.0, 150.0]);
    assert!(tree.scroll_into_view(boxes[1]));
    assert_eq!(offset_of(&tree, view), 250.0);
}

/// 0.5.4 (review): asking for scroll changes, and laying out, must not count a
/// scroll view that did not move as touched -- it sent the damage tracker down
/// its full walk on every frame of any tree that has one.
#[test]
fn an_idle_scroll_view_is_not_touched_by_scroll_changes_or_layout() {
    let (mut tree, view, _) = scrollable_view(false);
    tree.take_touched();
    assert!(tree.take_scroll_changes().is_empty());
    let touched = tree.take_touched();
    assert!(
        !touched.all && touched.ids.is_empty(),
        "a quiet check touches nothing"
    );
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    tree.take_touched();
    tree.compute_layout(
        view,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    let touched = tree.take_touched();
    assert!(
        !touched.all,
        "a repeated layout of an unmoved view is not a full re-walk"
    );
    // A move is still reported, and then the node is touched.
    tree.scroll_by_key(view, Key::ArrowDown);
    tree.take_touched();
    assert_eq!(tree.take_scroll_changes().len(), 1);
    assert!(tree.take_touched().ids.contains(&view));
}

#[test]
fn take_scroll_changes_reports_each_move_once() {
    let (mut tree, view, _) = scrollable_view(false);
    assert!(tree.take_scroll_changes().is_empty(), "nothing moved yet");
    tree.scroll_by_key(view, Key::ArrowDown);
    tree.scroll_by_key(view, Key::ArrowDown);
    let moves = |changes: Vec<ScrollChange>| -> Vec<(NodeId, f64, f64)> {
        changes.iter().map(|c| (c.view, c.old, c.new)).collect()
    };
    assert_eq!(
        moves(tree.take_scroll_changes()),
        vec![(view, 0.0, 2.0 * KEY_SCROLL_LINE)]
    );
    assert!(
        tree.take_scroll_changes().is_empty(),
        "reported, then quiet"
    );
    tree.scroll_by_key(view, Key::Home);
    assert_eq!(
        moves(tree.take_scroll_changes()),
        vec![(view, 2.0 * KEY_SCROLL_LINE, 0.0)]
    );

    let mut tree = Tree::new();
    let (k, s, p) = leaf(10.0, 10.0);
    tree.insert(k, s, p);
    assert!(
        tree.take_scroll_changes().is_empty(),
        "no scroll views at all"
    );
}

#[test]
fn a_wheel_over_a_carousel_it_cannot_move_scrolls_the_page_around_it() {
    // 0.4.3 M17: a 100x50 horizontal carousel (over 400) at the top of the
    // page; a vertical wheel there has no part along the carousel's axis.
    let (mut tree, page, boxes) = view_over_boxes(&[50.0]);
    let carousel = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(true)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let (k, s, p) = leaf(400.0, 50.0);
    let strip = tree.insert(k, s, p);
    tree.add_child(carousel, strip);
    tree.add_child(boxes[0], carousel);
    tree.compute_layout(
        page,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    let wheel_at = |x: f64, y: f64, at_y: f64| InputEvent::Scroll {
        delta: ScrollDelta::Lines(x, y),
        position: Point::new(50.0, at_y),
    };
    tree.dispatch(page, wheel_at(0.0, -1.0, 25.0), Instant::now());
    assert_eq!(
        (offset_of(&tree, page), offset_of(&tree, carousel)),
        (40.0, 0.0)
    );
    // The page scrolled 40, so the carousel now spans y -40..10.
    tree.dispatch(page, wheel_at(-1.0, 0.0, 5.0), Instant::now());
    assert_eq!(
        (offset_of(&tree, page), offset_of(&tree, carousel)),
        (40.0, 40.0)
    );
}

/// A vertical 100x50 inner view over `content` of height, at the top of a
/// `view_over_boxes` page (100x100 over 400), laid out.
fn page_with_inner_view(content: f32) -> (Tree, NodeId, NodeId) {
    let (mut tree, page, boxes) = view_over_boxes(&[50.0]);
    let inner = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        Style {
            size: Size {
                width: length(100.0),
                height: length(50.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
    );
    let (k, s, p) = leaf(100.0, content);
    let inner_content = tree.insert(k, s, p);
    tree.add_child(inner, inner_content);
    tree.add_child(boxes[0], inner);
    tree.compute_layout(
        page,
        Size {
            width: AvailableSpace::Definite(100.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (tree, page, inner)
}

#[test]
fn a_wheel_chains_past_a_view_that_cannot_move_its_way() {
    // 0.4.4 M21: over the inner view, whose 200 of content gives 150 of
    // travel. A wheel line down is a 40px notch; `Lines(0, -1)` is one line down.
    let down = InputEvent::Scroll {
        delta: ScrollDelta::Lines(0.0, -1.0),
        position: Point::new(50.0, 25.0),
    };
    let up = InputEvent::Scroll {
        delta: ScrollDelta::Lines(0.0, 1.0),
        position: Point::new(50.0, 25.0),
    };
    let (mut tree, page, inner) = page_with_inner_view(200.0);
    assert!(!tree.can_scroll(inner, -1.0), "at the top: can't go up");
    assert!(tree.can_scroll(inner, 1.0));
    tree.dispatch(page, down.clone(), Instant::now());
    assert_eq!(
        (offset_of(&tree, page), offset_of(&tree, inner)),
        (0.0, 40.0),
        "mid-way, the inner view takes it"
    );
    tree.dispatch(page, up.clone(), Instant::now());
    tree.dispatch(page, up, Instant::now());
    assert_eq!(
        (offset_of(&tree, page), offset_of(&tree, inner)),
        (0.0, 0.0),
        "back at its top, and the page is too: nothing moves"
    );
    tree.scroll_scroll_view_by(inner, 1000.0);
    assert_eq!(offset_of(&tree, inner), 150.0);
    assert!(!tree.can_scroll(inner, 1.0), "at its end");
    tree.dispatch(page, down.clone(), Instant::now());
    assert_eq!(
        (offset_of(&tree, page), offset_of(&tree, inner)),
        (40.0, 150.0),
        "at its end, the wheel goes to the page"
    );

    let (mut tree, page, inner) = page_with_inner_view(30.0);
    assert!(!tree.can_scroll(inner, 1.0) && !tree.can_scroll(inner, -1.0));
    tree.dispatch(page, down, Instant::now());
    assert_eq!(
        offset_of(&tree, page),
        40.0,
        "content that fits has nothing to scroll: the page takes it"
    );
}

// --- 0.5.3 (#98): a text node's explicit width is rounded up, not down ----------

fn text_node(tree: &mut Tree, style: Style) -> NodeId {
    tree.insert(
        NodeKind::Text(crate::node::TextState {
            content: "Add a task".to_string(),
            font_family: "Roboto".to_string(),
            font_weight: 500.0,
            font_size: 14.0,
            align: crate::node::TextAlign::Start,
            line_height: None,
            options: Default::default(),
        }),
        style,
        PaintProperties::new(Color::from_rgba8(255, 255, 255, 255), 0.0, 1.0),
    )
}

/// Lays `child` out as the only child of a wide root and returns its width.
fn laid_out_width(kind_text: bool, style: Style) -> (f32, Style) {
    let mut tree = Tree::new();
    let (k, root_style, paint) = leaf(400.0, 100.0);
    let root = tree.insert(k, root_style, paint);
    let child = if kind_text {
        text_node(&mut tree, style)
    } else {
        let (k, _, paint) = leaf(0.0, 0.0);
        tree.insert(k, style, paint)
    };
    tree.add_child(root, child);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (
        tree.layout(child).size.width,
        tree.get(child).unwrap().layout_style.clone(),
    )
}

fn width_style(width: f32) -> Style {
    Style {
        size: Size {
            width: length(width),
            height: length(20.0),
        },
        ..Default::default()
    }
}

#[test]
fn a_text_nodes_explicit_width_is_laid_out_rounded_up() {
    for (set, laid_out) in [
        (66.43, 67.0),
        (66.0, 66.0),
        (66.01, 67.0),
        (66.99, 67.0),
        (0.5, 1.0),
    ] {
        let (width, _) = laid_out_width(true, width_style(set));
        assert_eq!(width, laid_out, "width {set}");
    }
}

#[test]
fn a_boxes_width_is_still_rounded_as_before() {
    let (width, _) = laid_out_width(false, width_style(66.43));
    assert_eq!(width, 66.0, "only text gets the round-up");
}

#[test]
fn the_node_keeps_the_width_that_was_set() {
    let (_, style) = laid_out_width(true, width_style(66.43));
    assert_eq!(
        style.size.width,
        length(66.43),
        "get() reads back exactly what was set"
    );
}

#[test]
fn a_text_nodes_min_and_max_width_are_rounded_up_too() {
    let mut style = width_style(10.0);
    style.min_size.width = length(66.43);
    let (width, _) = laid_out_width(true, style);
    assert_eq!(
        width, 67.0,
        "a minimum the text needs is not rounded below it"
    );
    let mut style = Style {
        size: Size {
            width: taffy::style::Dimension::auto(),
            height: length(20.0),
        },
        ..Default::default()
    };
    style.max_size.width = length(66.43);
    style.flex_grow = 1.0;
    let (width, _) = laid_out_width(true, style);
    assert_eq!(
        width, 67.0,
        "a cap the text fits in is not rounded below it"
    );
}

#[test]
fn a_text_nodes_percent_and_auto_widths_are_untouched() {
    let style = Style {
        size: Size {
            width: taffy::style::Dimension::percent(0.5),
            height: length(20.0),
        },
        ..Default::default()
    };
    let (width, _) = laid_out_width(true, style);
    assert_eq!(width, 200.0);
}

#[test]
fn a_text_nodes_width_set_after_creation_is_rounded_up_too() {
    let mut tree = Tree::new();
    let (k, root_style, paint) = leaf(400.0, 100.0);
    let root = tree.insert(k, root_style, paint);
    let child = text_node(&mut tree, width_style(50.0));
    tree.add_child(root, child);
    tree.set_layout_style(child, width_style(66.43));
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    assert_eq!(tree.layout(child).size.width, 67.0);
    assert_eq!(
        tree.get(child).unwrap().layout_style.size.width,
        length(66.43)
    );
}

/// 0.5.4 (#103): `tick_all` ticks only known-animating nodes between full
/// scans; an animation started anywhere, on any value, must still be seen.
mod active_ticking {
    use super::*;
    use crate::animation::MotionCurve;
    use std::time::Duration;

    const SECOND: Duration = Duration::from_secs(1);

    fn many(tree: &mut Tree, n: usize) -> Vec<NodeId> {
        (0..n)
            .map(|_| {
                let (kind, style, paint) = leaf(5.0, 5.0);
                tree.insert(kind, style, paint)
            })
            .collect()
    }

    #[test]
    fn an_animation_started_after_a_scan_is_still_ticked() {
        let mut tree = Tree::new();
        let ids = many(&mut tree, 50);
        let t0 = Instant::now();
        // A first tick with nothing running settles the scan.
        assert!(!tree.tick_all(t0).0);
        // Later starts on two different nodes, with ticks in between.
        tree.get_mut(ids[7]).unwrap().paint.opacity.animate_to(
            0.0,
            SECOND,
            MotionCurve::Linear,
            t0,
        );
        let (active, _) = tree.tick_all(t0 + SECOND / 2);
        assert!(active);
        tree.get_mut(ids[41]).unwrap().paint.opacity.animate_to(
            0.0,
            SECOND,
            MotionCurve::Linear,
            t0 + SECOND / 2,
        );
        assert!(tree.tick_all(t0 + SECOND * 3 / 4).0);
        let a = tree.get(ids[7]).unwrap().paint.opacity.current;
        let b = tree.get(ids[41]).unwrap().paint.opacity.current;
        assert!((a - 0.25).abs() < 0.01, "first keeps running: {a}");
        assert!((b - 0.75).abs() < 0.01, "second runs from its start: {b}");
        // Both finish, then the tree is idle.
        let (active, _) = tree.tick_all(t0 + SECOND * 5);
        assert!(!active);
        assert_eq!(tree.get(ids[7]).unwrap().paint.opacity.current, 0.0);
        assert_eq!(tree.get(ids[41]).unwrap().paint.opacity.current, 0.0);
        assert!(!tree.tick_all(t0 + SECOND * 6).0);
    }

    /// 0.5.4 (review): a new animation used to be found by a pass over every
    /// node, which counted every node as touched and sent the damage walk
    /// down its full path for that frame.
    #[test]
    fn starting_an_animation_touches_only_the_nodes_it_could_have_started_on() {
        let mut tree = Tree::new();
        let ids = many(&mut tree, 400);
        let t0 = Instant::now();
        assert!(!tree.tick_all(t0).0, "a first tick settles the scan");
        tree.take_touched();
        tree.get_mut(ids[123]).unwrap().paint.opacity.animate_to(
            0.0,
            SECOND,
            MotionCurve::Linear,
            t0,
        );
        tree.take_touched();
        let (active, _) = tree.tick_all(t0 + SECOND / 2);
        assert!(active);
        let touched = tree.take_touched();
        assert!(!touched.all, "no pass over the whole tree");
        assert_eq!(touched.ids, vec![ids[123]], "only the animating node");
        let o = tree.get(ids[123]).unwrap().paint.opacity.current;
        assert!((o - 0.5).abs() < 0.01, "and it advanced: {o}");
        // A tick with nothing new touches only what still animates.
        tree.take_touched();
        tree.tick_all(t0 + SECOND * 3 / 4);
        assert_eq!(tree.take_touched().ids, vec![ids[123]]);
        // Once it has finished, ticks touch nothing at all.
        tree.tick_all(t0 + SECOND * 2);
        tree.take_touched();
        assert!(!tree.tick_all(t0 + SECOND * 3).0);
        let touched = tree.take_touched();
        assert!(!touched.all && touched.ids.is_empty());
    }

    /// A node animating through two different nodes' starts in one frame, and
    /// a start on a node inserted after the last scan, are both found.
    #[test]
    fn nodes_inserted_and_animated_between_ticks_are_found() {
        let mut tree = Tree::new();
        let _ = many(&mut tree, 20);
        let t0 = Instant::now();
        tree.tick_all(t0);
        let fresh = many(&mut tree, 2);
        for id in &fresh {
            tree.get_mut(*id).unwrap().paint.opacity.animate_to(
                0.0,
                SECOND,
                MotionCurve::Linear,
                t0,
            );
        }
        assert!(tree.tick_all(t0 + SECOND / 2).0);
        for id in &fresh {
            let o = tree.get(*id).unwrap().paint.opacity.current;
            assert!((o - 0.5).abs() < 0.01, "{o}");
        }
        assert!(!tree.tick_all(t0 + SECOND * 2).0);
    }

    #[test]
    fn a_finished_animation_is_not_ticked_again() {
        let mut tree = Tree::new();
        let ids = many(&mut tree, 3);
        let t0 = Instant::now();
        tree.get_mut(ids[1]).unwrap().paint.opacity.animate_to(
            0.0,
            SECOND,
            MotionCurve::Linear,
            t0,
        );
        assert!(!tree.tick_all(t0 + SECOND * 2).0);
        // A value set directly after it finished stays put.
        tree.get_mut(ids[1]).unwrap().paint.opacity.current = 0.9;
        assert!(!tree.tick_all(t0 + SECOND * 3).0);
        assert_eq!(tree.get(ids[1]).unwrap().paint.opacity.current, 0.9);
    }

    #[test]
    fn a_removed_animating_node_is_skipped() {
        let mut tree = Tree::new();
        let ids = many(&mut tree, 3);
        let t0 = Instant::now();
        tree.get_mut(ids[0]).unwrap().paint.opacity.animate_to(
            0.0,
            SECOND,
            MotionCurve::Linear,
            t0,
        );
        assert!(tree.tick_all(t0 + SECOND / 2).0);
        tree.remove(ids[0]);
        assert!(!tree.tick_all(t0 + SECOND * 3 / 4).0);
    }

    #[test]
    fn a_text_fields_tint_and_a_scroll_views_offset_are_ticked() {
        let mut tree = Tree::new();
        let (_, style, paint) = leaf(5.0, 5.0);
        let field = tree.insert(
            NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
            style,
            paint,
        );
        let (_, style, paint) = leaf(5.0, 5.0);
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(false)),
            style,
            paint,
        );
        let t0 = Instant::now();
        assert!(!tree.tick_all(t0).0);
        if let NodeKind::TextField(s) = &mut tree.get_mut(field).unwrap().kind {
            s.text_tint.animate_to(
                Color::from_rgba8(0, 0, 255, 255),
                SECOND,
                MotionCurve::Linear,
                t0,
            );
        }
        if let NodeKind::ScrollView(s) = &mut tree.get_mut(view).unwrap().kind {
            s.scroll.animate_to(40.0, SECOND, MotionCurve::Linear, t0);
        }
        assert!(tree.tick_all(t0 + SECOND / 2).0);
        assert!(!tree.tick_all(t0 + SECOND * 2).0);
        let NodeKind::ScrollView(s) = &tree.get(view).unwrap().kind else {
            unreachable!()
        };
        assert_eq!(s.scroll.current, 40.0);
    }
}

/// 0.5.4 (#103): `cargo test -p engine-core --release tick_cost -- --ignored --nocapture`
#[test]
#[ignore = "timing, not correctness"]
fn tick_cost_with_one_animating_node_in_9216() {
    use crate::animation::MotionCurve;
    use std::time::Duration;
    let mut tree = Tree::new();
    let ids: Vec<NodeId> = (0..9216)
        .map(|_| {
            let (kind, style, paint) = leaf(5.0, 5.0);
            tree.insert(kind, style, paint)
        })
        .collect();
    let t0 = Instant::now();
    tree.get_mut(ids[100]).unwrap().paint.opacity.animate_to(
        0.0,
        Duration::from_secs(3600),
        MotionCurve::Linear,
        t0,
    );
    tree.tick_all(t0);
    let runs = 2000;
    let start = Instant::now();
    for i in 0..runs {
        tree.tick_all(t0 + Duration::from_millis(i));
    }
    println!("tick_all: {:?} per frame", start.elapsed() / runs as u32);
}

/// 0.5.4 (#105): a scroll offset moves what is painted and hit, and changes
/// no layout.
mod scroll_without_layout {
    use super::*;

    fn relayout(tree: &mut Tree, view: NodeId) {
        tree.compute_layout(
            view,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            },
        );
    }

    #[test]
    fn scrolling_a_view_moves_its_content_and_not_its_layout() {
        let (mut tree, view, boxes) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        let content = tree.get(view).unwrap().children[0];
        let before = tree.layout(content).location;
        assert_eq!(tree.absolute_position(boxes[2]), (0.0, 200.0));

        tree.scroll_scroll_view_by(view, 150.0);
        relayout(&mut tree, view);

        assert_eq!(
            tree.layout(content).location,
            before,
            "layout is unchanged by a scroll"
        );
        assert_eq!(tree.scroll_shift(content), (0.0, -150.0));
        assert_eq!(tree.scroll_shift(view), (0.0, 0.0));
        assert_eq!(tree.absolute_position(boxes[2]), (0.0, 50.0));
        // A point where box 2 now is hits box 2; its old place hits box 0/1.
        let hit = tree.hit_test_at(view, Point::new(10.0, 60.0), Affine::IDENTITY);
        assert_eq!(hit.map(|(id, _)| id), Some(boxes[2]));
    }

    #[test]
    fn a_view_scroll_leaves_taffy_with_nothing_to_redo() {
        let (mut tree, view, _boxes) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        tree.scroll_scroll_view_by(view, 50.0);
        relayout(&mut tree, view);
        // The sync passes found nothing to change: no second layout pass.
        assert!(!tree.sync_scroll_view_layouts());
        assert!(!tree.sync_virtual_list_layouts());
    }

    #[test]
    fn a_horizontal_view_shifts_sideways() {
        let mut tree = Tree::new();
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(true)),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(50.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let (k, s, p) = leaf(400.0, 50.0);
        let strip = tree.insert(k, s, p);
        tree.add_child(view, strip);
        relayout(&mut tree, view);
        tree.scroll_scroll_view_by(view, 120.0);
        relayout(&mut tree, view);
        assert_eq!(tree.scroll_shift(strip), (-120.0, 0.0));
        assert_eq!(tree.absolute_position(strip), (-120.0, 0.0));
    }

    #[test]
    fn a_node_outside_a_scroller_is_not_shifted() {
        let (tree, view, boxes) = view_over_boxes(&[100.0]);
        assert_eq!(tree.scroll_shift(boxes[0]), (0.0, 0.0));
        assert_eq!(tree.scroll_shift(view), (0.0, 0.0));
    }
}

/// 0.5.4 (#112): selection in static text.
mod static_selection {
    use super::*;

    fn text(tree: &mut Tree, content: &str) -> NodeId {
        let (_, style, paint) = leaf(100.0, 20.0);
        tree.insert(
            NodeKind::Text(crate::TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 16.0,
                align: crate::TextAlign::Start,
                line_height: None,
                options: Default::default(),
            }),
            style,
            paint,
        )
    }

    #[test]
    fn a_selection_selects_clamps_and_copies() {
        let mut tree = Tree::new();
        let id = text(&mut tree, "héllo world");
        assert!(tree.set_text_selection(id, 0, 6));
        assert_eq!(tree.static_selected_text().as_deref(), Some("héllo"));
        // Either order, and inside the two-byte 'é' (bytes 1..3) snaps back.
        assert!(tree.set_text_selection(id, 6, 2));
        assert_eq!(tree.static_selected_text().as_deref(), Some("éllo"));
        // Past the end is clamped; an empty selection copies nothing.
        assert!(tree.set_text_selection(id, 8, 400));
        assert_eq!(tree.static_selected_text().as_deref(), Some("orld"));
        tree.set_text_selection(id, 3, 3);
        assert_eq!(tree.static_selected_text(), None);
    }

    #[test]
    fn extending_keeps_the_anchor() {
        let mut tree = Tree::new();
        let id = text(&mut tree, "abcdef");
        tree.set_text_selection(id, 2, 2);
        tree.extend_text_selection(id, 5);
        tree.extend_text_selection(id, 4);
        assert_eq!(tree.static_selected_text().as_deref(), Some("cd"));
    }

    #[test]
    fn one_node_owns_the_selection_at_a_time() {
        let mut tree = Tree::new();
        let (a, b) = (text(&mut tree, "first"), text(&mut tree, "second"));
        tree.set_text_selection(a, 0, 5);
        tree.set_text_selection(b, 0, 3);
        assert_eq!(tree.static_selected_text().as_deref(), Some("sec"));
        assert_eq!(tree.text_selected_text(a), None, "the first was cleared");
        tree.clear_text_selection();
        assert_eq!(tree.static_selected_text(), None);
    }

    #[test]
    fn select_all_takes_the_whole_text_of_the_selected_node() {
        let mut tree = Tree::new();
        let id = text(&mut tree, "héllo world");
        assert!(!tree.select_all_static_text(), "nothing is selected yet");
        tree.set_text_selection(id, 2, 2);
        assert!(tree.select_all_static_text());
        assert_eq!(tree.static_selected_text().as_deref(), Some("héllo world"));
    }

    #[test]
    fn shift_arrows_home_and_end_move_the_focus_end_by_character() {
        use crate::Key;
        let mut tree = Tree::new();
        let id = text(&mut tree, "aéb");
        tree.set_text_selection(id, 1, 1);
        assert!(tree.extend_static_selection(Key::ArrowRight));
        assert_eq!(
            tree.static_selected_text().as_deref(),
            Some("é"),
            "a two-byte char at once"
        );
        assert!(tree.extend_static_selection(Key::ArrowRight));
        assert_eq!(tree.static_selected_text().as_deref(), Some("éb"));
        assert!(
            tree.extend_static_selection(Key::ArrowRight),
            "at the end it stays"
        );
        assert_eq!(tree.static_selected_text().as_deref(), Some("éb"));
        assert!(tree.extend_static_selection(Key::ArrowLeft));
        assert!(tree.extend_static_selection(Key::ArrowLeft));
        assert_eq!(tree.static_selected_text(), None, "back to the anchor");
        tree.extend_static_selection(Key::ArrowLeft);
        assert_eq!(
            tree.static_selected_text().as_deref(),
            Some("a"),
            "past it, the other way"
        );
        tree.extend_static_selection(Key::End);
        assert_eq!(tree.static_selected_text().as_deref(), Some("éb"));
        tree.extend_static_selection(Key::Home);
        assert_eq!(tree.static_selected_text().as_deref(), Some("a"));
        assert!(
            !tree.extend_static_selection(Key::ArrowUp),
            "other keys are not ours"
        );
    }

    #[test]
    fn a_shifted_arrow_key_event_extends_the_selection_unless_an_input_is_focused() {
        use crate::{InputEvent, Key};
        let mut tree = Tree::new();
        let id = text(&mut tree, "abcdef");
        tree.set_text_selection(id, 2, 2);
        let key = |tree: &mut Tree, shift| {
            tree.dispatch(
                id,
                InputEvent::KeyPressed {
                    key: Key::ArrowRight,
                    shift,
                },
                Instant::now(),
            )
        };
        key(&mut tree, false);
        assert_eq!(tree.static_selected_text(), None, "no shift, no extension");
        key(&mut tree, true);
        key(&mut tree, true);
        assert_eq!(tree.static_selected_text().as_deref(), Some("cd"));
    }

    #[test]
    fn a_link_is_found_by_offset_and_the_last_overlapping_one_wins() {
        let mut tree = Tree::new();
        let id = text(&mut tree, "Visit the docs now");
        let link = |start, end, href: &str| crate::TextSpan {
            start,
            end,
            link: Some(href.to_string()),
            ..Default::default()
        };
        if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
            state.options.spans = vec![
                link(0, 14, "outer"),
                link(10, 14, "inner"),
                crate::TextSpan {
                    start: 5,
                    end: 8,
                    ..Default::default()
                },
            ];
        }
        assert_eq!(tree.text_link_at(id, 2), Some("outer"));
        assert_eq!(tree.text_link_at(id, 10), Some("inner"));
        assert_eq!(tree.text_link_at(id, 13), Some("inner"));
        assert_eq!(tree.text_link_at(id, 14), None, "the end is exclusive");
        assert_eq!(
            tree.text_link_at(id, 6),
            Some("outer"),
            "a styling span adds no link of its own"
        );
    }

    #[test]
    fn text_with_a_link_takes_hits_and_plain_text_does_too_unless_opted_out() {
        let mut tree = Tree::new();
        let root = tree.insert(
            NodeKind::Container,
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(60.0),
                },
                flex_direction: taffy::FlexDirection::Column,
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
        );
        let (linked, plain) = (text(&mut tree, "link"), text(&mut tree, "plain"));
        tree.add_child(root, linked);
        tree.add_child(root, plain);
        if let NodeKind::Text(state) = &mut tree.get_mut(linked).unwrap().kind {
            state.options.spans = vec![crate::TextSpan {
                start: 0,
                end: 4,
                link: Some("x".into()),
                ..Default::default()
            }];
        }
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(60.0),
            },
        );
        assert_eq!(tree.hit_test(root, Point::new(5.0, 5.0)), Some(linked));
        assert_eq!(
            tree.hit_test(root, Point::new(5.0, 25.0)),
            Some(plain),
            "0.6.11: plain text takes hits, so a tooltip on a label works"
        );
        tree.set_hit_testable(plain, Some(false));
        assert_eq!(
            tree.hit_test(root, Point::new(5.0, 25.0)),
            Some(root),
            "hit_testable=False makes it decoration again"
        );
        tree.set_hit_testable(plain, Some(true));
        assert_eq!(tree.hit_test(root, Point::new(5.0, 25.0)), Some(plain));
    }

    #[test]
    fn a_label_is_hovered_but_a_press_on_it_is_its_buttons_unless_it_opts_in() {
        // The Python layer bubbles `click` from the label to the button around it, and hover
        // is per subtree; here: the label is the target, and a `hit_testable=False` label
        // hands the same press to the button.
        let mut tree = Tree::new();
        let (kind, style, paint) = leaf(100.0, 40.0);
        let button = tree.insert(kind, style, paint);
        let label = text(&mut tree, "OK");
        tree.add_child(button, label);
        tree.compute_layout(
            button,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(40.0),
            },
        );
        let at = Point::new(5.0, 5.0);
        let click = |tree: &mut Tree| {
            let now = Instant::now();
            tree.dispatch(
                button,
                InputEvent::PointerPressed {
                    position: at,
                    button: PointerButton::Primary,
                },
                now,
            );
            tree.dispatch(
                button,
                InputEvent::PointerReleased {
                    position: at,
                    button: PointerButton::Primary,
                },
                now,
            )
        };
        // The label is hovered, but a press on it is the button's (as before 0.6.11).
        assert!(matches!(click(&mut tree), DispatchOutcome::Activated(n) if n == button));
        assert_eq!(tree.update_hover(button, at), Some(label));
        // A press on the label that ends elsewhere on the button is still one click.
        let now = Instant::now();
        tree.dispatch(
            button,
            InputEvent::PointerPressed {
                position: at,
                button: PointerButton::Primary,
            },
            now,
        );
        let out = tree.dispatch(
            button,
            InputEvent::PointerReleased {
                position: Point::new(95.0, 35.0),
                button: PointerButton::Primary,
            },
            now,
        );
        assert!(matches!(out, DispatchOutcome::Activated(n) if n == button));
        // Opted in, the label is its own press target.
        tree.set_hit_testable(label, Some(true));
        assert!(matches!(click(&mut tree), DispatchOutcome::Activated(n) if n == label));
        tree.set_hit_testable(label, Some(false));
        assert!(matches!(click(&mut tree), DispatchOutcome::Activated(n) if n == button));
    }

    #[test]
    fn a_box_with_no_listeners_can_opt_in_and_any_kind_can_opt_out() {
        let mut tree = Tree::new();
        let (kind, style, paint) = leaf(50.0, 50.0);
        let root = tree.insert(kind, style, paint);
        let (kind, style, paint) = leaf(20.0, 20.0);
        let inner = tree.insert(kind, style, paint);
        tree.add_child(root, inner);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(50.0),
                height: AvailableSpace::Definite(50.0),
            },
        );
        let at = Point::new(5.0, 5.0);
        tree.set_hit_testable(inner, Some(true));
        assert_eq!(tree.hit_test(root, at), Some(inner));
        tree.set_hit_testable(inner, Some(false));
        assert_eq!(tree.hit_test(root, at), Some(root));
        tree.set_hit_testable(inner, None);
        assert_eq!(
            tree.hit_test(root, at),
            Some(inner),
            "None is the kind's default"
        );
    }

    #[test]
    fn ctrl_arrows_move_the_selection_by_word() {
        use crate::Key;
        let mut tree = Tree::new();
        let id = text(&mut tree, "one  two, three");
        tree.set_text_selection(id, 0, 0);
        let word = |tree: &mut Tree, key| {
            tree.extend_static_selection_by(key, true);
            tree.static_selection_ends().unwrap().1.1
        };
        assert_eq!(
            word(&mut tree, Key::ArrowRight),
            5,
            "past 'one' and its spaces, to 'two'"
        );
        assert_eq!(
            word(&mut tree, Key::ArrowRight),
            8,
            "the comma is its own word"
        );
        assert_eq!(word(&mut tree, Key::ArrowRight), 10, "then 'three'");
        assert_eq!(word(&mut tree, Key::ArrowRight), 15, "to the end");
        assert_eq!(word(&mut tree, Key::ArrowLeft), 10);
        assert_eq!(word(&mut tree, Key::ArrowLeft), 8);
        assert_eq!(word(&mut tree, Key::ArrowLeft), 5);
        assert_eq!(word(&mut tree, Key::ArrowLeft), 0);
        assert_eq!(word(&mut tree, Key::ArrowLeft), 0, "stays at the start");
    }

    #[test]
    fn a_horizontal_move_at_the_end_of_a_text_goes_on_into_the_next() {
        use crate::Key;
        let mut tree = Tree::new();
        let (_, [a, b, c]) = paragraphs(&mut tree);
        tree.set_text_selection(a, 3, 3);
        tree.extend_static_selection(Key::End);
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(tree.static_selection_ends().unwrap().1, (b, 0));
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(tree.static_selected_text().as_deref(), Some("ha\nb"));
        tree.extend_static_selection_by(Key::ArrowRight, true);
        assert_eq!(range_of(&tree, b), Some((0, 5)));
        tree.extend_static_selection(Key::End);
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(tree.static_selection_ends().unwrap().1, (c, 0));
        // And back, over the boundary.
        tree.extend_static_selection(Key::ArrowLeft);
        assert_eq!(tree.static_selection_ends().unwrap().1, (b, 5));
        // The first text's start has nowhere to go: it stays.
        tree.set_text_selection(a, 0, 0);
        assert!(tree.extend_static_selection(Key::ArrowLeft));
        assert_eq!(tree.static_selection_ends().unwrap().1, (a, 0));
    }

    #[test]
    fn with_no_line_to_move_to_the_vertical_edge_is_the_text_edge_then_the_next_text() {
        let mut tree = Tree::new();
        let (_, [a, b, _]) = paragraphs(&mut tree);
        tree.set_text_selection(a, 2, 2);
        assert_eq!(tree.static_selection_vertical_edge(false), Some((a, 0)));
        assert_eq!(tree.static_selection_vertical_edge(true), Some((a, 5)));
        tree.set_text_selection(a, 0, 5);
        assert_eq!(
            tree.static_selection_vertical_edge(true),
            Some((b, 5)),
            "already at the end"
        );
        tree.set_text_selection(b, 0, 0);
        assert_eq!(tree.static_selection_vertical_edge(false), Some((a, 0)));
        tree.clear_text_selection();
        assert_eq!(tree.static_selection_vertical_edge(true), None);
    }

    /// A selectable "Visit the docs now" with "docs" (10..14) a link.
    fn linked(tree: &mut Tree) -> NodeId {
        let id = text(tree, "Visit the docs now");
        if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
            state.options.selectable = true;
            state.options.spans = vec![crate::TextSpan {
                start: 10,
                end: 14,
                link: Some("https://example.com/docs".into()),
                ..Default::default()
            }];
        }
        tree.compute_layout(
            id,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(20.0),
            },
        );
        id
    }

    fn node_of(update: &accesskit::TreeUpdate, id: accesskit::NodeId) -> &accesskit::Node {
        &update
            .nodes
            .iter()
            .find(|(i, _)| *i == id)
            .expect("in the update")
            .1
    }

    #[test]
    fn plain_text_makes_no_text_runs_and_keeps_its_role() {
        let mut tree = Tree::new();
        let id = text(&mut tree, "plain");
        tree.compute_layout(
            id,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(20.0),
            },
        );
        let update = tree.build_access_update(id);
        assert_eq!(update.nodes.len(), 1);
        assert_eq!(
            node_of(&update, to_access_id(id)).role(),
            accesskit::Role::Unknown
        );
    }

    #[test]
    fn linked_text_is_a_label_of_runs_and_a_link_with_its_url() {
        let mut tree = Tree::new();
        let id = linked(&mut tree);
        let update = tree.build_access_update(id);
        let container = node_of(&update, to_access_id(id));
        assert_eq!(container.role(), accesskit::Role::Label);
        let kids = container.children().to_vec();
        assert_eq!(kids.len(), 3, "before, the link, after");
        let roles: Vec<_> = kids.iter().map(|k| node_of(&update, *k).role()).collect();
        assert_eq!(
            roles,
            [
                accesskit::Role::TextRun,
                accesskit::Role::Link,
                accesskit::Role::TextRun
            ]
        );
        let link = node_of(&update, kids[1]);
        assert_eq!(link.url(), Some("https://example.com/docs"));
        assert!(link.supports_action(accesskit::Action::Click));
        assert_eq!(link.label(), Some("docs"));
        let inner = node_of(&update, link.children()[0]);
        assert_eq!(inner.value(), Some("docs"));
        assert_eq!(inner.character_lengths(), &[1u8, 1, 1, 1]);
        // The runs cover the content.
        let all: String = kids
            .iter()
            .map(|k| {
                let n = node_of(&update, *k);
                let run = if n.role() == accesskit::Role::Link {
                    node_of(&update, n.children()[0])
                } else {
                    n
                };
                run.value().unwrap().to_string()
            })
            .collect();
        assert_eq!(all, "Visit the docs now");
    }

    #[test]
    fn a_selection_is_reported_as_run_positions_and_multibyte_text_counts_characters() {
        let mut tree = Tree::new();
        let id = text(&mut tree, "héllo wörld");
        tree.set_text_selection(id, 0, 0);
        if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
            state.options.selectable = true;
        }
        // "héllo" is 6 bytes, 5 characters; select through the space.
        tree.set_text_selection(id, 1, 7);
        tree.compute_layout(
            id,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(20.0),
            },
        );
        let update = tree.build_access_update(id);
        let selection = *node_of(&update, to_access_id(id))
            .text_selection()
            .expect("a selection");
        assert_eq!(selection.anchor.character_index, 1);
        assert_eq!(
            selection.focus.character_index, 6,
            "byte 7 is the 7th character boundary after 'é'"
        );
        assert_eq!(selection.anchor.node, selection.focus.node);
        let run = node_of(&update, selection.anchor.node);
        assert_eq!(run.value(), Some("héllo wörld"));
        assert_eq!(run.character_lengths()[1], 2, "é is two bytes");
        assert!(
            node_of(&update, to_access_id(id)).supports_action(accesskit::Action::SetTextSelection)
        );
    }

    /// The tree as AccessKit's own consumer (what the platform adapters use)
    /// reads it: positions must resolve or it panics.
    #[test]
    fn the_consumer_reads_the_selected_text_back() {
        let mut tree = Tree::new();
        let id = linked(&mut tree);
        tree.set_text_selection(id, 6, 16);
        tree.compute_layout(
            id,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(20.0),
            },
        );
        let consumer = accesskit_consumer::Tree::new(tree.build_access_update(id), true);
        let root = consumer.state().root();
        let range = root.text_selection().expect("a selection");
        // Across a link, from the plain run, through the link's, into the next.
        assert_eq!(range.text(), "the docs n");
        assert_eq!(root.document_range().text(), "Visit the docs now");
    }

    #[test]
    fn the_ids_of_runs_and_links_resolve_and_real_ids_do_not() {
        let mut tree = Tree::new();
        let id = linked(&mut tree);
        let update = tree.build_access_update(id);
        let kids = node_of(&update, to_access_id(id)).children().to_vec();
        assert_eq!(
            tree.resolve_text_part(kids[1]),
            Some(crate::TextPart::Link {
                owner: id,
                href: "https://example.com/docs".into(),
                start: 10,
                end: 14,
            })
        );
        assert_eq!(
            tree.resolve_text_part(kids[2]),
            Some(crate::TextPart::Run {
                owner: id,
                start: 14,
                end: 18
            })
        );
        assert_eq!(
            tree.resolve_text_part(to_access_id(id)),
            None,
            "a real node is not a part"
        );
        // Ids are unique across the update.
        let mut ids: Vec<_> = update.nodes.iter().map(|(i, _)| *i).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    #[test]
    fn a_screen_readers_text_selection_selects_the_text() {
        let mut tree = Tree::new();
        let id = linked(&mut tree);
        let update = tree.build_access_update(id);
        let kids = node_of(&update, to_access_id(id)).children().to_vec();
        let link_run = node_of(&update, kids[1]).children()[0];
        let position = |node, character_index| accesskit::TextPosition {
            node,
            character_index,
        };
        // From the third character of "docs" to the first of " now".
        let selection = accesskit::TextSelection {
            anchor: position(link_run, 2),
            focus: position(kids[2], 1),
        };
        assert!(tree.set_text_selection_from_access(&selection));
        assert_eq!(tree.static_selected_text().as_deref(), Some("cs "));
        // A position in no text node refuses and changes nothing.
        let bogus = accesskit::TextSelection {
            anchor: position(to_access_id(id), 0),
            focus: position(kids[2], 1),
        };
        assert!(!tree.set_text_selection_from_access(&bogus));
        assert_eq!(tree.static_selected_text().as_deref(), Some("cs "));
    }

    /// A column holding paragraphs "alpha", "bravo", "charlie", all selectable.
    fn paragraphs(tree: &mut Tree) -> (NodeId, [NodeId; 3]) {
        let root = tree.insert(
            NodeKind::Container,
            Style {
                flex_direction: taffy::FlexDirection::Column,
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
        );
        let ids = ["alpha", "bravo", "charlie"].map(|content| {
            let id = text(tree, content);
            if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
                state.options.selectable = true;
            }
            tree.add_child(root, id);
            id
        });
        (root, ids)
    }

    fn range_of(tree: &Tree, id: NodeId) -> Option<(usize, usize)> {
        match &tree.get(id).unwrap().kind {
            NodeKind::Text(state) => state.options.selection,
            _ => None,
        }
    }

    #[test]
    fn a_selection_runs_from_one_text_into_another_taking_what_lies_between() {
        let mut tree = Tree::new();
        let (_, [a, b, c]) = paragraphs(&mut tree);
        assert!(tree.select_across((a, 2), (c, 3)));
        assert_eq!(
            range_of(&tree, a),
            Some((2, 5)),
            "from the anchor to the end"
        );
        assert_eq!(range_of(&tree, b), Some((0, 5)), "the middle whole");
        assert_eq!(range_of(&tree, c), Some((0, 3)), "the start to the focus");
        assert_eq!(
            tree.static_selected_text().as_deref(),
            Some("pha\nbravo\ncha")
        );
    }

    #[test]
    fn a_backwards_selection_covers_the_same_text() {
        let mut tree = Tree::new();
        let (_, [a, _, c]) = paragraphs(&mut tree);
        assert!(tree.select_across((c, 3), (a, 2)));
        assert_eq!(
            tree.static_selected_text().as_deref(),
            Some("pha\nbravo\ncha")
        );
    }

    #[test]
    fn extending_a_drag_into_other_texts_and_back_selects_and_releases_them() {
        let mut tree = Tree::new();
        let (_, [a, b, c]) = paragraphs(&mut tree);
        tree.set_text_selection(a, 1, 1);
        tree.extend_text_selection(a, 3);
        assert_eq!(range_of(&tree, b), None);
        tree.extend_text_selection(c, 2);
        assert_eq!(range_of(&tree, b), Some((0, 5)));
        assert_eq!(range_of(&tree, c), Some((0, 2)));
        tree.extend_text_selection(b, 2);
        assert_eq!(range_of(&tree, c), None, "the third is let go");
        assert_eq!(range_of(&tree, b), Some((0, 2)));
        assert_eq!(tree.static_selected_text().as_deref(), Some("lpha\nbr"));
        tree.extend_text_selection(a, 3);
        assert_eq!(range_of(&tree, b), None);
        assert_eq!(tree.static_selected_text().as_deref(), Some("lp"));
    }

    #[test]
    fn texts_that_are_not_selectable_or_not_visible_are_skipped_between() {
        let mut tree = Tree::new();
        let (root, [a, b, c]) = paragraphs(&mut tree);
        if let NodeKind::Text(state) = &mut tree.get_mut(b).unwrap().kind {
            state.options.selectable = false;
        }
        let d = text(&mut tree, "delta");
        if let NodeKind::Text(state) = &mut tree.get_mut(d).unwrap().kind {
            state.options.selectable = true;
        }
        tree.add_child(root, d);
        tree.get_mut(c).unwrap().visible = false;
        assert!(tree.select_across((a, 0), (d, 5)));
        assert_eq!(range_of(&tree, b), None);
        assert_eq!(range_of(&tree, c), None);
        assert_eq!(tree.static_selected_text().as_deref(), Some("alpha\ndelta"));
    }

    #[test]
    fn a_new_selection_or_a_clear_releases_every_text_and_other_trees_are_refused() {
        let mut tree = Tree::new();
        let (_, [a, b, c]) = paragraphs(&mut tree);
        tree.select_across((a, 0), (c, 7));
        tree.set_text_selection(b, 1, 3);
        assert_eq!((range_of(&tree, a), range_of(&tree, c)), (None, None));
        assert_eq!(tree.static_selected_text().as_deref(), Some("ra"));
        tree.select_across((a, 0), (c, 7));
        tree.clear_text_selection();
        assert!([a, b, c].iter().all(|id| range_of(&tree, *id).is_none()));
        assert_eq!(tree.static_selected_text(), None);
        let (_, [other, ..]) = paragraphs(&mut tree);
        assert!(
            !tree.select_across((a, 0), (other, 1)),
            "two separate trees"
        );
    }

    #[test]
    fn a_screen_reader_can_select_from_one_text_to_another() {
        let mut tree = Tree::new();
        let (root, [a, _, c]) = paragraphs(&mut tree);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(60.0),
            },
        );
        let update = tree.build_access_update(root);
        let run_of = |id: NodeId| node_of(&update, to_access_id(id)).children()[0];
        let at = |node, character_index| accesskit::TextPosition {
            node,
            character_index,
        };
        let selection = accesskit::TextSelection {
            anchor: at(run_of(a), 3),
            focus: at(run_of(c), 2),
        };
        assert!(tree.set_text_selection_from_access(&selection));
        assert_eq!(
            tree.static_selected_text().as_deref(),
            Some("ha\nbravo\nch")
        );
    }

    #[test]
    fn removing_a_selected_text_releases_the_selection_and_its_lines() {
        let mut tree = Tree::new();
        let (_, [a, b, c]) = paragraphs(&mut tree);
        tree.select_across((a, 1), (c, 2));
        tree.remove(a);
        assert_eq!(tree.static_selected_text(), None, "the start node is gone");
        assert!(tree.static_selection_ends().is_none());
        assert_eq!((range_of(&tree, b), range_of(&tree, c)), (None, None));
        // Removing an unrelated node leaves a selection alone.
        tree.select_across((b, 0), (c, 2));
        let (_, [other, ..]) = paragraphs(&mut tree);
        tree.remove(other);
        assert_eq!(tree.static_selected_text().as_deref(), Some("bravo\nch"));
    }

    #[test]
    fn word_starts_past_255_characters_are_left_out_not_wrapped() {
        let mut tree = Tree::new();
        let words = "ab ".repeat(150);
        let id = text(&mut tree, &words);
        if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
            state.options.selectable = true;
        }
        tree.compute_layout(
            id,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(20.0),
            },
        );
        let update = tree.build_access_update(id);
        let run = update
            .nodes
            .iter()
            .find(|(_, n)| n.role() == accesskit::Role::TextRun)
            .unwrap();
        let starts = run.1.word_starts();
        assert!(!starts.is_empty());
        assert!(
            starts.windows(2).all(|w| w[0] < w[1]),
            "still sorted, nothing wrapped: {starts:?}"
        );
        assert_eq!(
            *starts.last().unwrap(),
            255,
            "the last word that fits in a u8"
        );
    }

    #[test]
    fn a_drag_within_one_text_touches_only_that_text_and_matches_a_fresh_selection() {
        let mut tree = Tree::new();
        let (_, [a, b, c]) = paragraphs(&mut tree);
        tree.set_text_selection(a, 1, 1);
        tree.extend_text_selection(c, 2);
        tree.take_touched();
        // Moving the end within the last text: only it changes.
        tree.extend_text_selection(c, 4);
        let touched = tree.take_touched();
        assert!(!touched.all, "no whole-tree touch");
        assert_eq!(touched.ids, vec![c], "only the text the end moved in");
        // The same position again changes nothing at all.
        tree.extend_text_selection(c, 4);
        let touched = tree.take_touched();
        assert!(!touched.all && touched.ids.is_empty(), "{:?}", touched.ids);
        assert_eq!(range_of(&tree, b), Some((0, 5)));

        // A long wandering drag across the three texts, forwards and back,
        // agrees at every step with selecting the same ends from scratch.
        let mut seed = 7u32;
        let mut next = move |n: usize| {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            ((seed >> 16) as usize) % n
        };
        let nodes = [a, b, c];
        let lens = [5usize, 5, 7];
        tree.set_text_selection(b, 2, 2);
        for _ in 0..200 {
            let k = next(3);
            let offset = next(lens[k] + 1);
            tree.extend_text_selection(nodes[k], offset);
            let mut fresh = Tree::new();
            let (_, f) = paragraphs(&mut fresh);
            fresh.select_across((f[1], 2), (f[k], offset));
            for i in 0..3 {
                assert_eq!(
                    range_of(&tree, nodes[i]),
                    range_of(&fresh, f[i]),
                    "step to ({k}, {offset}), text {i}"
                );
            }
            assert_eq!(tree.static_selected_text(), fresh.static_selected_text());
        }
    }

    #[test]
    fn a_non_text_node_is_refused_and_a_selection_set_directly_can_be_adopted() {
        let mut tree = Tree::new();
        let (kind, style, paint) = leaf(10.0, 10.0);
        let rect = tree.insert(kind, style, paint);
        assert!(!tree.set_text_selection(rect, 0, 1));
        let id = text(&mut tree, "abc");
        if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
            state.options.selection = Some((0, 2));
        }
        assert_eq!(tree.static_selected_text(), None, "not the owner yet");
        tree.adopt_text_selection(id);
        assert_eq!(tree.static_selected_text().as_deref(), Some("ab"));
    }
}

/// 0.5.4 (#136): momentum scrolling.
mod momentum {
    use super::*;
    use crate::Easing;
    use crate::scrollbar::{Defaults, ScrollbarMetrics};
    use crate::scrollbar_props::{Overrides, Prop, Value};
    use crate::tree::scroll::fling_plan as plan_with;
    use std::time::Duration;

    fn fling_plan(speed: f64, at: f64, max: f64) -> Option<(f64, Duration, f64)> {
        let m = ScrollbarMetrics::resolve(
            &Overrides::default(),
            Defaults::Spec,
            crate::Direction::default(),
        );
        plan_with(speed, at, max, &m)
    }

    fn relayout(tree: &mut Tree, view: NodeId) {
        tree.compute_layout(
            view,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            },
        );
    }

    #[test]
    fn a_plan_starts_at_the_flick_speed_and_ends_at_rest() {
        let (distance, duration, k) = fling_plan(1000.0, 0.0, 1e9).expect("a fast flick coasts");
        assert!(distance > 0.0);
        // Initial speed of distance * f(x) with f(x) = (1 - e^-kx)/(1 - e^-k):
        // f'(0) = k / (1 - e^-k), per second: / duration.
        let initial = distance * (k / (1.0 - (-k).exp())) / duration.as_secs_f64();
        assert!(
            (initial - 1000.0).abs() < 1.0,
            "starts at the flick speed: {initial}"
        );
        // Ends at the stop speed.
        let end = distance * (k * (-k).exp() / (1.0 - (-k).exp())) / duration.as_secs_f64();
        assert!((end - 30.0).abs() < 1.0, "ends at the stop speed: {end}");
        assert!(duration > Duration::from_millis(500) && duration < Duration::from_secs(3));
        // A faster flick goes further and lasts longer; direction is the sign.
        let (faster, longer, _) = fling_plan(3000.0, 0.0, 1e9).unwrap();
        assert!(faster > distance && longer > duration);
        let (back, ..) = fling_plan(-1000.0, 5000.0, 1e9).unwrap();
        assert_eq!(back, -distance);
    }

    #[test]
    fn a_slow_flick_or_one_with_no_room_does_not_coast() {
        assert!(
            fling_plan(100.0, 0.0, 1000.0).is_none(),
            "below the minimum"
        );
        assert!(fling_plan(f64::NAN, 0.0, 1000.0).is_none());
        assert!(
            fling_plan(1000.0, 500.0, 500.0).is_none(),
            "already at the end"
        );
        assert!(
            fling_plan(-1000.0, 0.0, 500.0).is_none(),
            "already at the start"
        );
    }

    #[test]
    fn a_coast_that_would_pass_the_end_stops_there_sooner() {
        let free = fling_plan(1000.0, 0.0, 1e9).unwrap();
        let (distance, duration, _) = fling_plan(1000.0, 0.0, 100.0).unwrap();
        assert!((distance - 100.0).abs() < 1e-9, "only the room there is");
        assert!(duration < free.1, "and in less time");
    }

    #[test]
    fn a_fling_animates_a_scroll_view_and_it_comes_to_rest_at_the_target() {
        let (mut tree, view, _) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        let content = tree.get(view).unwrap().children[0];
        let t0 = Instant::now();
        // The finger moves up at 800 px/s: the content follows, toward the end.
        assert!(tree.fling_scroll(content, peniko::kurbo::Vec2::new(0.0, -800.0), t0));
        let offset = |tree: &Tree| match &tree.get(view).unwrap().kind {
            NodeKind::ScrollView(state) => state.scroll.current,
            _ => unreachable!(),
        };
        assert_eq!(offset(&tree), 0.0, "it has not moved yet");
        tree.tick_all(t0 + Duration::from_millis(100));
        let early = offset(&tree);
        assert!(early > 20.0, "fast at first: {early}");
        tree.tick_all(t0 + Duration::from_millis(300));
        let later = offset(&tree);
        assert!(later > early);
        let (still, _) = tree.tick_all(t0 + Duration::from_secs(10));
        assert!(!still, "it stops");
        let rest = offset(&tree);
        assert!(
            rest > later && rest <= 300.0,
            "at rest within the content: {rest}"
        );
    }

    #[test]
    fn a_fling_slows_down() {
        let (mut tree, view, _) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        let content = tree.get(view).unwrap().children[0];
        let t0 = Instant::now();
        tree.fling_scroll(content, peniko::kurbo::Vec2::new(0.0, -1500.0), t0);
        let at = |tree: &mut Tree, ms| {
            tree.tick_all(t0 + Duration::from_millis(ms));
            match &tree.get(view).unwrap().kind {
                NodeKind::ScrollView(state) => state.scroll.current,
                _ => unreachable!(),
            }
        };
        let (a, b, c) = (at(&mut tree, 50), at(&mut tree, 100), at(&mut tree, 150));
        assert!(b - a > c - b, "each step covers less than the one before");
    }

    #[test]
    fn a_hand_on_the_content_stops_a_fling_where_it_is() {
        let (mut tree, view, _) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        let content = tree.get(view).unwrap().children[0];
        let t0 = Instant::now();
        tree.fling_scroll(content, peniko::kurbo::Vec2::new(0.0, -1500.0), t0);
        tree.tick_all(t0 + Duration::from_millis(100));
        let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
            unreachable!()
        };
        let caught = state.scroll.current;
        tree.stop_scroll_animation(content);
        let (active, _) = tree.tick_all(t0 + Duration::from_millis(400));
        assert!(!active);
        let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
            unreachable!()
        };
        assert_eq!(
            state.scroll.current, caught,
            "it stayed where it was caught"
        );

        // A manual scroll also stops one in flight.
        tree.fling_scroll(
            content,
            peniko::kurbo::Vec2::new(0.0, -1500.0),
            t0 + Duration::from_secs(1),
        );
        tree.scroll_scroll_view_by(view, 5.0);
        assert!(!tree.tick_all(t0 + Duration::from_secs(5)).0);
    }

    #[test]
    fn nothing_scrolls_when_nothing_can_and_a_flick_toward_a_blocked_end_is_refused() {
        let (mut tree, view, boxes) = view_over_boxes(&[100.0]);
        let t0 = Instant::now();
        // At the start, a finger moving down (content toward the start) can't scroll.
        assert!(!tree.fling_scroll(boxes[0], peniko::kurbo::Vec2::new(0.0, 900.0), t0));
        // A node that is in no scroller.
        let (kind, style, paint) = leaf(10.0, 10.0);
        let lone = tree.insert(kind, style, paint);
        assert!(!tree.fling_scroll(lone, peniko::kurbo::Vec2::new(0.0, -900.0), t0));
        relayout(&mut tree, view);
    }
    fn set_prop(tree: &mut Tree, view: NodeId, prop: Prop, value: Value) {
        let NodeKind::ScrollView(state) = &mut tree.get_mut(view).unwrap().kind else {
            unreachable!()
        };
        assert!(state.bar.settings.set(prop, Some(value)), "{prop:?}");
    }

    fn view_offset(tree: &Tree, view: NodeId) -> f64 {
        match &tree.get(view).unwrap().kind {
            NodeKind::ScrollView(state) => state.scroll.current,
            _ => unreachable!(),
        }
    }

    /// 0.6.11: a flick's time constant, stop speed and minimum speed are properties.
    #[test]
    fn the_fling_constants_are_properties_with_the_old_values_as_defaults() {
        let m = ScrollbarMetrics::resolve(
            &Overrides::default(),
            Defaults::Spec,
            crate::Direction::default(),
        );
        assert_eq!(
            (m.fling_tau_ms, m.fling_stop_speed, m.fling_min_speed),
            (350.0, 30.0, 150.0)
        );
        let slow = ScrollbarMetrics::resolve(
            &{
                let mut o = Overrides::default();
                assert!(o.set_number(Prop::FlingTau, Some(700.0)));
                o
            },
            Defaults::Spec,
            crate::Direction::default(),
        );
        let (d, t, k) = plan_with(1000.0, 0.0, 1e9, &m).unwrap();
        let (d2, t2, k2) = plan_with(1000.0, 0.0, 1e9, &slow).unwrap();
        assert!(
            (t2.as_secs_f64() / t.as_secs_f64() - 2.0).abs() < 1e-9,
            "twice the time"
        );
        assert!((d2 / d - 2.0).abs() < 1e-9, "twice the distance");
        assert!((k - k2).abs() < 1e-9, "the same curve");
        // A higher stop speed ends the coast sooner; a minimum above the flick refuses it.
        let mut o = Overrides::default();
        assert!(o.set_number(Prop::FlingStop, Some(300.0)));
        let stops_early =
            ScrollbarMetrics::resolve(&o, Defaults::Spec, crate::Direction::default());
        assert!(plan_with(1000.0, 0.0, 1e9, &stops_early).unwrap().1 < t);
        let mut o = Overrides::default();
        assert!(o.set_number(Prop::FlingMin, Some(2000.0)));
        let picky = ScrollbarMetrics::resolve(&o, Defaults::Spec, crate::Direction::default());
        assert!(plan_with(1000.0, 0.0, 1e9, &picky).is_none());
        // A stop speed at or above the flick leaves nothing to coast.
        let mut o = Overrides::default();
        assert!(o.set_number(Prop::FlingStop, Some(1000.0)));
        o.set_number(Prop::FlingMin, Some(0.0));
        let all_stop = ScrollbarMetrics::resolve(&o, Defaults::Spec, crate::Direction::default());
        assert!(plan_with(1000.0, 0.0, 1e9, &all_stop).is_none());
    }

    #[test]
    fn a_view_with_a_short_fling_tau_coasts_a_short_way() {
        let rest = |tau: Option<f64>| {
            let (mut tree, view, _) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
            if let Some(tau) = tau {
                set_prop(&mut tree, view, Prop::FlingTau, Value::Number(tau));
            }
            let content = tree.get(view).unwrap().children[0];
            let t0 = Instant::now();
            assert!(tree.fling_scroll(content, peniko::kurbo::Vec2::new(0.0, -1500.0), t0));
            tree.tick_all(t0 + Duration::from_secs(30));
            view_offset(&tree, view)
        };
        // 1500 px/s with tau 5 ms covers about 1500 * 0.005 = 7.5 px; the default
        // coasts to the end of the 300 px of content.
        let short = rest(Some(5.0));
        assert!(short > 5.0 && short < 8.0, "{short}");
        assert_eq!(rest(None), 300.0);
    }

    #[test]
    fn a_fling_below_fling_min_speed_does_not_start() {
        let (mut tree, view, _) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        let content = tree.get(view).unwrap().children[0];
        set_prop(&mut tree, view, Prop::FlingMin, Value::Number(2000.0));
        let t0 = Instant::now();
        assert!(!tree.fling_scroll(content, peniko::kurbo::Vec2::new(0.0, -1500.0), t0));
        set_prop(&mut tree, view, Prop::FlingMin, Value::Number(100.0));
        assert!(tree.fling_scroll(content, peniko::kurbo::Vec2::new(0.0, -1500.0), t0));
    }

    fn snapping_view(settings: &[(Prop, Value)]) -> (Tree, NodeId) {
        let (mut tree, view, _) = view_over_boxes(&[100.0, 100.0, 100.0, 100.0]);
        let NodeKind::ScrollView(state) = &mut tree.get_mut(view).unwrap().kind else {
            unreachable!()
        };
        state.snap = Some(crate::SnapAlign::Start);
        for (prop, value) in settings {
            assert!(state.bar.settings.set(*prop, Some(*value)), "{prop:?}");
        }
        (tree, view)
    }

    #[test]
    fn a_snap_settles_after_120_ms_over_200_ms_by_default() {
        let t0 = Instant::now();
        let (mut tree, view) = snapping_view(&[]);
        tree.scroll_scroll_view_by(view, 140.0);
        tree.tick_all(t0);
        tree.tick_all(t0 + Duration::from_millis(119));
        assert_eq!(view_offset(&tree, view), 140.0, "still waiting");
        tree.tick_all(t0 + Duration::from_millis(120));
        tree.tick_all(t0 + Duration::from_millis(220));
        let mid = view_offset(&tree, view);
        assert!(mid < 140.0 && mid > 100.0, "settling: {mid}");
        tree.tick_all(t0 + Duration::from_millis(320));
        assert_eq!(view_offset(&tree, view), 100.0, "on the snap point");
    }

    #[test]
    fn the_snap_settle_duration_and_easing_are_properties() {
        let t0 = Instant::now();
        let (mut tree, view) = snapping_view(&[
            (Prop::SnapSettle, Value::Number(500.0)),
            (Prop::SnapDuration, Value::Number(1000.0)),
            (Prop::SnapEasing, Value::Easing(Easing::Linear)),
        ]);
        tree.scroll_scroll_view_by(view, 140.0);
        tree.tick_all(t0);
        tree.tick_all(t0 + Duration::from_millis(499));
        assert_eq!(view_offset(&tree, view), 140.0, "the settle waits 500 ms");
        tree.tick_all(t0 + Duration::from_millis(500));
        tree.tick_all(t0 + Duration::from_millis(1000));
        assert!(
            (view_offset(&tree, view) - 120.0).abs() < 1e-9,
            "half way, linearly, after 500 of 1000 ms"
        );
        tree.tick_all(t0 + Duration::from_millis(1500));
        assert_eq!(view_offset(&tree, view), 100.0);
        // Reduced motion still takes no time, whatever the duration.
        let (mut tree, view) = snapping_view(&[(Prop::SnapDuration, Value::Number(1000.0))]);
        tree.set_reduced_motion_override(Some(true));
        tree.scroll_scroll_view_by(view, 140.0);
        tree.tick_all(t0);
        tree.tick_all(t0 + Duration::from_millis(120));
        tree.tick_all(t0 + Duration::from_millis(121));
        assert_eq!(view_offset(&tree, view), 100.0);
    }
}

/// 0.5.4 (#139): sticky positioning.
mod sticky {
    use super::*;

    /// A 100 px tall vertical scroll view over four 100 px sections, each with
    /// a 20 px sticky header at its top and a body under it.
    fn sections() -> (Tree, NodeId, Vec<NodeId>) {
        let mut tree = Tree::new();
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(false)),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(100.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let content = tree.insert(
            NodeKind::Container,
            Style {
                flex_direction: FlexDirection::Column,
                size: Size {
                    width: length(100.0),
                    height: length(400.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        tree.add_child(view, content);
        let mut headers = Vec::new();
        for _ in 0..4 {
            let section = tree.insert(
                NodeKind::Container,
                Style {
                    flex_direction: FlexDirection::Column,
                    flex_shrink: 0.0,
                    size: Size {
                        width: length(100.0),
                        height: length(100.0),
                    },
                    ..Default::default()
                },
                PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
            );
            tree.add_child(content, section);
            let (k, mut s, p) = leaf(100.0, 20.0);
            s.flex_shrink = 0.0;
            let header = tree.insert(k, s, p);
            tree.add_child(section, header);
            tree.set_sticky(header, Some(0.0));
            headers.push(header);
            let (k, mut s, p) = leaf(100.0, 80.0);
            s.flex_shrink = 0.0;
            let body = tree.insert(k, s, p);
            tree.add_child(section, body);
        }
        tree.compute_layout(
            view,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            },
        );
        (tree, view, headers)
    }

    fn scroll_to(tree: &mut Tree, view: NodeId, offset: f64) {
        tree.scroll_scroll_view_by(view, -1000.0);
        tree.scroll_scroll_view_by(view, offset);
    }

    /// Where `id` is on screen, vertically.
    fn y(tree: &Tree, id: NodeId) -> f64 {
        tree.absolute_position(id).1
    }

    #[test]
    fn a_header_holds_the_edge_while_the_next_has_not_arrived() {
        let (mut tree, view, headers) = sections();
        scroll_to(&mut tree, view, 0.0);
        assert_eq!((y(&tree, headers[0]), y(&tree, headers[1])), (0.0, 100.0));
        // Scrolled 60: the first header would be at -60; it sticks at 0. The
        // second is at 100 - 60 = 40, not there yet.
        scroll_to(&mut tree, view, 60.0);
        assert_eq!(y(&tree, headers[0]), 0.0);
        assert_eq!(y(&tree, headers[1]), 40.0);
    }

    #[test]
    fn a_stuck_header_leaves_with_its_section() {
        let (mut tree, view, headers) = sections();
        // At 90 the section ends at 10 on screen: its header (20 tall) can be
        // no lower than touching that, so it is at -10, pushed up; the next
        // header is at 10.
        scroll_to(&mut tree, view, 90.0);
        assert_eq!(y(&tree, headers[0]), -10.0);
        assert_eq!(y(&tree, headers[1]), 10.0);
        // At 150 the first is long gone and the second holds the edge.
        scroll_to(&mut tree, view, 150.0);
        assert_eq!(y(&tree, headers[0]), -70.0);
        assert_eq!(y(&tree, headers[1]), 0.0);
        // At the end, the last header is at the edge.
        scroll_to(&mut tree, view, 300.0);
        assert_eq!(y(&tree, headers[3]), 0.0);
    }

    #[test]
    fn an_inset_holds_it_that_far_from_the_edge() {
        let (mut tree, view, headers) = sections();
        tree.set_sticky(headers[0], Some(12.0));
        scroll_to(&mut tree, view, 40.0);
        assert_eq!(y(&tree, headers[0]), 12.0);
        // Even barely scrolled, the first header (natural 0) is already inside
        // the inset, so it is pushed down to hold it.
        scroll_to(&mut tree, view, 5.0);
        assert_eq!(y(&tree, headers[0]), 12.0);
        // The second (natural 100) only reaches the inset at a scroll of 88.
        scroll_to(&mut tree, view, 50.0);
        assert_eq!(y(&tree, headers[1]), 50.0);
        tree.set_sticky(headers[1], Some(12.0));
        scroll_to(&mut tree, view, 88.0);
        assert_eq!(y(&tree, headers[1]), 12.0);
    }

    #[test]
    fn a_pointer_over_the_stuck_header_hits_it() {
        let (mut tree, view, headers) = sections();
        scroll_to(&mut tree, view, 60.0);
        // As in CSS, content that paints later covers a stuck header unless the
        // header is above it: give it a z_index.
        let covered = tree.hit_test_local(view, Point::new(10.0, 5.0));
        assert_ne!(
            covered.map(|(id, _)| id),
            Some(headers[0]),
            "the body paints over it"
        );
        tree.get_mut(headers[0]).unwrap().z_index = 1;
        let hit = tree.hit_test_local(view, Point::new(10.0, 5.0));
        assert_eq!(hit.map(|(id, _)| id), Some(headers[0]));
        // Where the header was before it stuck is the body under the edge now.
        let below = tree.hit_test_local(view, Point::new(10.0, 30.0));
        assert_ne!(below.map(|(id, _)| id), Some(headers[0]));
    }

    #[test]
    fn making_it_ordinary_again_scrolls_it_with_the_content() {
        let (mut tree, view, headers) = sections();
        tree.set_sticky(headers[0], None);
        scroll_to(&mut tree, view, 60.0);
        assert_eq!(y(&tree, headers[0]), -60.0);
    }

    #[test]
    fn a_direct_child_of_the_scroller_or_a_node_outside_one_does_not_stick() {
        let (mut tree, view, _) = sections();
        let content = tree.get(view).unwrap().children[0];
        tree.set_sticky(content, Some(0.0));
        scroll_to(&mut tree, view, 60.0);
        assert_eq!(y(&tree, content), -60.0, "it IS the content");

        let (k, s, p) = leaf(10.0, 10.0);
        let lone = tree.insert(k, s, p);
        tree.set_sticky(lone, Some(0.0));
        assert_eq!(tree.scroll_shift(lone), (0.0, 0.0));
    }

    #[test]
    fn a_horizontal_scroller_sticks_along_x() {
        let mut tree = Tree::new();
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(true)),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(50.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let (k, mut s, p) = leaf(400.0, 50.0);
        s.flex_direction = FlexDirection::Row;
        let strip = tree.insert(k, s, p);
        tree.add_child(view, strip);
        let (k, s, p) = leaf(30.0, 50.0);
        let label = tree.insert(k, s, p);
        tree.add_child(strip, label);
        tree.set_sticky(label, Some(0.0));
        tree.compute_layout(
            view,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(50.0),
            },
        );
        tree.scroll_scroll_view_by(view, 120.0);
        // Natural x 0; scrolled 120 it would be at -120; it sticks at 0 -- but is
        // bounded by its parent (the 400 px strip): 400 - 30 = 370 room.
        assert_eq!(tree.absolute_position(label).0, 0.0);
    }

    /// A 100 px wide horizontal scroll view over a 400 px strip, `rtl` or not, with a 30 px sticky
    /// label that is the strip's first child (at the start edge: the left, or the right in rtl).
    fn strip(rtl: bool, inset: f64) -> (Tree, NodeId, NodeId) {
        let mut tree = Tree::new();
        let view = tree.insert(
            NodeKind::ScrollView(ScrollViewState::new(true)),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(50.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let (k, mut s, p) = leaf(400.0, 50.0);
        s.flex_direction = FlexDirection::Row;
        s.flex_shrink = 0.0;
        let strip = tree.insert(k, s, p);
        tree.add_child(view, strip);
        let (k, mut s, p) = leaf(30.0, 50.0);
        s.flex_shrink = 0.0;
        let label = tree.insert(k, s, p);
        tree.add_child(strip, label);
        tree.set_sticky(label, Some(inset));
        if rtl {
            tree.set_direction(view, Some(crate::direction::Direction::RightToLeft.into()));
        }
        tree.compute_layout(
            view,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(50.0),
            },
        );
        (tree, view, label)
    }

    #[test]
    fn in_a_right_to_left_scroller_sticky_holds_the_right_edge() {
        let (mut tree, view, label) = strip(true, 0.0);
        // At the start (scrolled 0) the right end of the strip shows, and the label, which starts
        // there, is where layout put it.
        let at_start = tree.absolute_position(label).0;
        assert_eq!(
            at_start, 70.0,
            "30 wide at the right edge of a 100 wide view"
        );
        // Scrolled toward the end (the left): the label would leave to the right; it holds the
        // right edge instead, until its parent's left edge is reached.
        tree.scroll_scroll_view_by(view, 100.0);
        assert_eq!(tree.absolute_position(label).0, 70.0);
        tree.scroll_scroll_view_by(view, 150.0);
        assert_eq!(tree.absolute_position(label).0, 70.0);
    }

    #[test]
    fn an_rtl_sticky_inset_is_from_the_right_edge() {
        let (mut tree, view, label) = strip(true, 12.0);
        tree.scroll_scroll_view_by(view, 150.0);
        // 12 px in from the right edge of the view: right side at 88, so the left at 58.
        assert_eq!(tree.absolute_position(label).0, 58.0);
    }

    #[test]
    fn a_left_to_right_scroller_is_as_before_and_does_not_hold_the_right() {
        let (mut tree, view, label) = strip(false, 0.0);
        tree.scroll_scroll_view_by(view, 150.0);
        assert_eq!(
            tree.absolute_position(label).0,
            0.0,
            "pinned to the left edge"
        );
    }
}

/// 0.5.4 (#150): `has_images`/`has_svgs` let a per-frame consumer skip a scan,
/// so they must follow insertions and removals, including a removed subtree's.
#[test]
fn image_and_svg_counters_follow_insert_and_remove() {
    let paint = || PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0);
    let mut tree = Tree::new();
    assert!(!tree.has_images() && !tree.has_svgs());
    let parent = tree.insert(NodeKind::Container, Style::default(), paint());
    let image = tree.insert(
        NodeKind::Image(ImageState::blank()),
        Style::default(),
        paint(),
    );
    let svg = tree.insert(
        NodeKind::Svg(crate::SvgState::empty()),
        Style::default(),
        paint(),
    );
    tree.add_child(parent, image);
    tree.add_child(parent, svg);
    assert!(tree.has_images() && tree.has_svgs());
    // The sets the per-frame sync walks hold exactly those nodes, among many.
    for _ in 0..500 {
        tree.insert(NodeKind::Rect, Style::default(), paint());
    }
    let more = tree.insert(
        NodeKind::Image(ImageState::blank()),
        Style::default(),
        paint(),
    );
    let ids: Vec<NodeId> = tree.image_nodes().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&image) && ids.contains(&more));
    tree.remove(more);
    assert_eq!(tree.image_nodes().count(), 1);
    // Removing the parent removes both, counted once each.
    tree.remove(parent);
    assert!(!tree.has_images() && !tree.has_svgs());
    assert_eq!((tree.image_count, tree.svg_count), (0, 0));
    assert_eq!(tree.image_nodes().count(), 0);
    assert!(tree.svg_bitmaps().is_empty());
    assert!(tree.image_ids.is_empty() && tree.svg_ids.is_empty());
}

mod access_states_0_5_6 {
    use super::*;
    use crate::access::{AccessNodeData, AriaCurrent, Role, Toggled};

    fn scene() -> (Tree, NodeId, NodeId, NodeId, NodeId) {
        let mut tree = Tree::new();
        let (kind, style, paint) = leaf(100.0, 100.0);
        let root = tree.insert(kind, style, paint);
        let child = |tree: &mut Tree| {
            let (kind, style, paint) = leaf(20.0, 20.0);
            let id = tree.insert(kind, style, paint);
            tree.add_child(root, id);
            id
        };
        let button = child(&mut tree);
        let hint = child(&mut tree);
        let panel = child(&mut tree);
        let gone = child(&mut tree);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            },
        );
        (tree, button, hint, panel, gone)
    }

    fn node(update: &accesskit::TreeUpdate, id: NodeId) -> &accesskit::Node {
        let want = to_access_id(id);
        &update
            .nodes
            .iter()
            .find(|(candidate, _)| *candidate == want)
            .expect("node in update")
            .1
    }

    #[test]
    fn states_and_relations_reach_the_update() {
        let (mut tree, button, hint, panel, gone) = scene();
        let mut access = AccessNodeData::new(Role::Button);
        access.pressed = Some(Toggled::Mixed);
        access.invalid = true;
        access.busy = true;
        access.current = Some(AriaCurrent::Page);
        access.edit_extra(|x| {
            x.value_text = Some("3 of 5".into());
            x.described_by = vec![hint];
            x.controls = vec![panel, gone];
        });
        tree.set_access(button, access);
        tree.get_mut(gone).expect("node").visible = false;
        let update =
            tree.build_access_update(tree.get(button).and_then(|n| n.parent).expect("root"));
        let button = node(&update, button);
        assert_eq!(button.toggled(), Some(Toggled::Mixed));
        assert_eq!(button.invalid(), Some(accesskit::Invalid::True));
        assert!(button.is_busy());
        assert_eq!(button.aria_current(), Some(AriaCurrent::Page));
        assert_eq!(button.value(), Some("3 of 5"));
        assert_eq!(button.described_by(), &[to_access_id(hint)]);
        // An invisible node is not in the update, so it is not pointed at.
        assert_eq!(button.controls(), &[to_access_id(panel)]);
    }

    #[test]
    fn pressed_wins_over_checked_and_unset_states_stay_off() {
        let (mut tree, button, ..) = scene();
        let mut access = AccessNodeData::new(Role::Button);
        access.checked = Some(Toggled::True);
        access.pressed = Some(Toggled::False);
        tree.set_access(button, access);
        let root = tree.get(button).and_then(|n| n.parent).expect("root");
        let update = tree.build_access_update(root);
        let button = node(&update, button);
        assert_eq!(button.toggled(), Some(Toggled::False));
        assert_eq!(button.invalid(), None);
        assert!(!button.is_busy());
        assert_eq!(button.aria_current(), None);
        assert!(button.described_by().is_empty());
    }

    #[test]
    fn a_node_never_points_at_itself_or_at_a_destroyed_node() {
        let (mut tree, button, hint, ..) = scene();
        let mut access = AccessNodeData::new(Role::Button);
        access.edit_extra(|x| x.described_by = vec![button, hint]);
        tree.set_access(button, access);
        tree.remove(hint);
        let root = tree.get(button).and_then(|n| n.parent).expect("root");
        let update = tree.build_access_update(root);
        assert!(node(&update, button).described_by().is_empty());
    }
}

// ---- 0.5.8 (#204): hit testing follows corner_radius, and the input region ----

/// A root `size` x `size`, with no paint (alpha 0), holding the boxes `placed` adds.
fn region_scene(size: f32) -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let style = Style {
        display: taffy::Display::Flex,
        size: Size {
            width: length(size),
            height: length(size),
        },
        ..Default::default()
    };
    let paint = PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0);
    let root = tree.insert(NodeKind::Container, style, paint);
    (tree, root)
}

fn placed(tree: &mut Tree, root: NodeId, x: f32, y: f32, w: f32, h: f32, radius: f64) -> NodeId {
    let (kind, mut style, mut paint) = leaf(w, h);
    style.position = Position::Absolute;
    style.inset = TaffyRect {
        left: length(x),
        top: length(y),
        right: auto(),
        bottom: auto(),
    };
    paint.corner_radius = crate::animation::Animated::new(radius);
    let id = tree.insert(kind, style, paint);
    tree.add_child(root, id);
    id
}

fn laid_out(tree: &mut Tree, root: NodeId, size: f32) {
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(size),
            height: AvailableSpace::Definite(size),
        },
    );
}

fn covered(rects: &[(i32, i32, i32, i32)], x: i32, y: i32) -> bool {
    rects
        .iter()
        .any(|&(rx, ry, w, h)| x >= rx && x < rx + w && y >= ry && y < ry + h)
}

#[test]
fn a_rounded_box_does_not_hit_in_its_clipped_corner() {
    let (mut tree, root) = region_scene(200.0);
    let circle = placed(&mut tree, root, 50.0, 50.0, 100.0, 100.0, 50.0);
    laid_out(&mut tree, root, 200.0);
    // The middle and the middle of an edge are in; the box's corner is not.
    assert_eq!(tree.hit_test(root, Point::new(100.0, 100.0)), Some(circle));
    assert_eq!(tree.hit_test(root, Point::new(100.0, 52.0)), Some(circle));
    assert_eq!(tree.hit_test(root, Point::new(52.0, 52.0)), Some(root));
}

#[test]
fn an_unrounded_box_hits_to_its_corner_as_before() {
    let (mut tree, root) = region_scene(200.0);
    let square = placed(&mut tree, root, 50.0, 50.0, 100.0, 100.0, 0.0);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(tree.hit_test(root, Point::new(50.5, 50.5)), Some(square));
}

#[test]
fn the_region_of_a_plain_box_is_that_box_and_an_undrawn_root_adds_nothing() {
    let (mut tree, root) = region_scene(200.0);
    placed(&mut tree, root, 10.0, 20.0, 60.0, 30.0, 0.0);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.input_region(root, (200.0, 200.0), 256),
        vec![(10, 20, 60, 30)]
    );
}

#[test]
fn the_region_of_a_circle_leaves_the_corners_and_covers_every_inside_pixel() {
    let (mut tree, root) = region_scene(200.0);
    placed(&mut tree, root, 50.0, 50.0, 100.0, 100.0, 50.0);
    laid_out(&mut tree, root, 200.0);
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    assert!(
        !rects.is_empty() && rects.len() <= 256,
        "{} rects",
        rects.len()
    );
    assert!(
        !covered(&rects, 51, 51),
        "the box's corner is outside the circle"
    );
    for y in 50..150 {
        for x in 50..150 {
            let (dx, dy) = (f64::from(x) + 0.5 - 100.0, f64::from(y) + 0.5 - 100.0);
            if dx.hypot(dy) <= 49.0 {
                assert!(covered(&rects, x, y), "({x}, {y}) is inside the circle");
            }
        }
    }
}

#[test]
fn the_region_skips_hidden_non_hit_testable_and_see_through_nodes() {
    let (mut tree, root) = region_scene(200.0);
    let hidden = placed(&mut tree, root, 0.0, 0.0, 20.0, 20.0, 0.0);
    tree.get_mut(hidden).unwrap().visible = false;
    let opted_out = placed(&mut tree, root, 30.0, 0.0, 20.0, 20.0, 0.0);
    tree.set_hit_testable(opted_out, Some(false));
    let clear = placed(&mut tree, root, 60.0, 0.0, 20.0, 20.0, 0.0);
    tree.get_mut(clear).unwrap().paint.background.current = Color::from_rgba8(0, 0, 0, 0);
    placed(&mut tree, root, 90.0, 0.0, 20.0, 20.0, 0.0);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.input_region(root, (200.0, 200.0), 256),
        vec![(90, 0, 20, 20)]
    );
}

#[test]
fn the_region_stays_within_the_cap_and_the_surface() {
    let (mut tree, root) = region_scene(2000.0);
    for i in 0..300 {
        placed(
            &mut tree,
            root,
            (i % 7) as f32 * 40.0,
            i as f32 * 6.0,
            20.0,
            3.0,
            0.0,
        );
    }
    placed(&mut tree, root, 1900.0, 1900.0, 300.0, 300.0, 0.0);
    laid_out(&mut tree, root, 2000.0);
    let rects = tree.input_region(root, (2000.0, 2000.0), 256);
    assert!(rects.len() <= 256, "{} rects", rects.len());
    assert!(
        rects
            .iter()
            .all(|&(x, y, w, h)| x >= 0 && y >= 0 && x + w <= 2000 && y + h <= 2000)
    );
    assert!(
        covered(&rects, 1950, 1950),
        "a cut coarser still covers what was drawn"
    );
}

#[test]
fn an_open_dismissible_layer_takes_the_whole_surface_and_a_tooltip_does_not() {
    let (mut tree, root) = region_scene(200.0);
    let anchor = placed(&mut tree, root, 10.0, 10.0, 40.0, 20.0, 0.0);
    laid_out(&mut tree, root, 200.0);
    let before = tree.input_region(root, (200.0, 200.0), 256);
    assert_eq!(before, vec![(10, 10, 40, 20)]);

    let (kind, style, paint) = leaf(60.0, 40.0);
    let menu = tree.insert(kind, style, paint);
    tree.open_overlay(
        root,
        anchor,
        menu,
        OverlayMeta {
            dismissible: true,
            dismiss_on_outside_click: true,
            ..Default::default()
        },
    );
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.input_region(root, (200.0, 200.0), 256),
        vec![(0, 0, 200, 200)]
    );

    tree.close_overlay(menu);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(tree.input_region(root, (200.0, 200.0), 256), before);

    // A tooltip that nothing dismisses leaves the region to its own shape.
    let (kind, style, paint) = leaf(30.0, 10.0);
    let tip = tree.insert(kind, style, paint);
    tree.open_overlay(root, anchor, tip, OverlayMeta::default());
    laid_out(&mut tree, root, 200.0);
    let region = tree.input_region(root, (200.0, 200.0), 256);
    assert_ne!(region, vec![(0, 0, 200, 200)]);
    assert!(region.len() >= 2, "the anchor and the tooltip");
}

// ---- 0.5.9 (#236): shapes with holes, and a path hit by what it paints ----

/// A path node `w` x `h` at (`x`, `y`) in a `region_scene`, with the view box off (the data is in
/// node pixels), `fill` (alpha 0 = no fill) and a stroke of `stroke_width` in opaque white.
fn path_node(
    tree: &mut Tree,
    root: NodeId,
    data: &str,
    (x, y, w, h): (f32, f32, f32, f32),
    (fill, stroke_width): (Color, f64),
) -> NodeId {
    let (_, mut style, mut paint) = leaf(w, h);
    style.position = Position::Absolute;
    style.inset = TaffyRect {
        left: length(x),
        top: length(y),
        right: auto(),
        bottom: auto(),
    };
    paint.background = crate::animation::Animated::new(fill);
    paint.border_width = crate::animation::Animated::new(stroke_width);
    paint.border_color = crate::animation::Animated::new(Color::from_rgba8(255, 255, 255, 255));
    let kind = NodeKind::Path(crate::PathState::new(
        crate::PathData::from_svg(data).expect("test path data"),
    ));
    let id = tree.insert(kind, style, paint);
    tree.add_child(root, id);
    id
}

fn set_painted(tree: &mut Tree, id: NodeId) {
    if let NodeKind::Path(state) = &mut tree.get_mut(id).unwrap().kind {
        state.hit_shape = crate::HitShape::Painted;
    }
}

const RED: Color = Color::from_rgba8(255, 0, 0, 255);
const NONE: Color = Color::from_rgba8(0, 0, 0, 0);

/// A 100 x 100 frame: the outer square minus the inner one (wound the opposite way, so the
/// non-zero rule leaves a hole).
const RING: &str = "M0,0 H100 V100 H0 Z M25,25 V75 H75 V25 Z";

#[test]
fn a_path_hit_by_its_box_is_hit_in_its_hole_as_before() {
    let (mut tree, root) = region_scene(200.0);
    let ring = path_node(
        &mut tree,
        root,
        RING,
        (50.0, 50.0, 100.0, 100.0),
        (RED, 0.0),
    );
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.hit_test(root, Point::new(100.0, 100.0)),
        Some(ring),
        "the default is the box"
    );
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    assert!(covered(&rects, 100, 100), "and so is the region");
}

#[test]
fn a_painted_ring_is_hit_on_the_ring_and_passes_clicks_in_its_hole() {
    let (mut tree, root) = region_scene(200.0);
    let ring = path_node(
        &mut tree,
        root,
        RING,
        (50.0, 50.0, 100.0, 100.0),
        (RED, 0.0),
    );
    set_painted(&mut tree, ring);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.hit_test(root, Point::new(55.0, 100.0)),
        Some(ring),
        "the left side"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(100.0, 55.0)),
        Some(ring),
        "the top side"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(100.0, 100.0)),
        Some(root),
        "the hole passes"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(80.0, 80.0)),
        Some(root),
        "inside the hole"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(10.0, 10.0)),
        Some(root),
        "outside the node"
    );
}

#[test]
fn the_region_of_a_painted_ring_has_a_hole_and_covers_every_painted_pixel() {
    let (mut tree, root) = region_scene(200.0);
    let ring = path_node(
        &mut tree,
        root,
        RING,
        (50.0, 50.0, 100.0, 100.0),
        (RED, 0.0),
    );
    set_painted(&mut tree, ring);
    laid_out(&mut tree, root, 200.0);
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    // Never less than painted: every pixel of the frame's four sides.
    for (x, y) in [
        (50, 50),
        (149, 149),
        (50, 149),
        (149, 50),
        (60, 100),
        (140, 100),
        (100, 60),
        (100, 140),
    ] {
        assert!(covered(&rects, x, y), "painted pixel ({x}, {y}) lost");
    }
    // The hole is open, a few pixels in from its edge (the contract allows a band of slack).
    for (x, y) in [(100, 100), (80, 80), (120, 120), (80, 120)] {
        assert!(!covered(&rects, x, y), "hole pixel ({x}, {y}) is covered");
    }
    assert!(rects.len() <= 8, "{} rects for a square ring", rects.len());
}

#[test]
fn a_concave_notch_stays_a_notch() {
    let (mut tree, root) = region_scene(200.0);
    // An L: the 100 x 100 square without its bottom-right quarter.
    let l = path_node(
        &mut tree,
        root,
        "M0,0 H100 V50 H50 V100 H0 Z",
        (50.0, 50.0, 100.0, 100.0),
        (RED, 0.0),
    );
    set_painted(&mut tree, l);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.hit_test(root, Point::new(60.0, 140.0)),
        Some(l),
        "the long arm"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(140.0, 60.0)),
        Some(l),
        "the top arm"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(130.0, 130.0)),
        Some(root),
        "the notch passes"
    );
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    assert!(covered(&rects, 60, 140) && covered(&rects, 140, 60) && covered(&rects, 60, 60));
    assert!(
        !covered(&rects, 130, 130) && !covered(&rects, 145, 145),
        "the notch is open"
    );
}

/// #270: a box given a `hit_outline` is hit, and holds a layer window's input region, inside
/// that shape only.
#[test]
fn a_hit_outline_is_what_a_box_is_hit_by_and_the_input_region_follows_it() {
    let (mut tree, root) = region_scene(200.0);
    let (kind, mut style, mut paint) = leaf(100.0, 100.0);
    style.position = Position::Absolute;
    style.inset = TaffyRect {
        left: length(50.0),
        top: length(50.0),
        right: auto(),
        bottom: auto(),
    };
    paint.background = crate::animation::Animated::new(RED);
    let boxed = tree.insert(kind, style, paint);
    tree.add_child(root, boxed);
    let l = crate::PathData::from_svg("M0,0 H100 V50 H50 V100 H0 Z").unwrap();
    tree.get_mut(boxed).unwrap().paint.hit_outline = Some(std::sync::Arc::new(l.0));
    laid_out(&mut tree, root, 200.0);
    assert_eq!(tree.hit_test(root, Point::new(60.0, 140.0)), Some(boxed));
    assert_eq!(tree.hit_test(root, Point::new(140.0, 60.0)), Some(boxed));
    assert_eq!(tree.hit_test(root, Point::new(130.0, 130.0)), Some(root));
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    assert!(covered(&rects, 60, 140) && covered(&rects, 140, 60));
    assert!(!covered(&rects, 130, 130) && !covered(&rects, 145, 145));
}

#[test]
fn a_stroke_only_path_is_hit_on_the_line_and_the_region_follows_it() {
    let (mut tree, root) = region_scene(200.0);
    // A diagonal line, 6 px wide, no fill: only the line is hit.
    let line = path_node(
        &mut tree,
        root,
        "M10,10 L90,90",
        (50.0, 50.0, 100.0, 100.0),
        (NONE, 6.0),
    );
    set_painted(&mut tree, line);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(
        tree.hit_test(root, Point::new(100.0, 100.0)),
        Some(line),
        "on the line"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(102.0, 98.0)),
        Some(line),
        "within half the width"
    );
    assert_eq!(
        tree.hit_test(root, Point::new(120.0, 80.0)),
        Some(root),
        "off the line, inside the box"
    );
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    assert!(covered(&rects, 100, 100) && covered(&rects, 70, 70) && covered(&rects, 130, 130));
    assert!(
        !covered(&rects, 140, 70) && !covered(&rects, 70, 140),
        "the box's other corners are open"
    );
}

#[test]
fn a_painted_path_with_nothing_painted_claims_nothing() {
    let (mut tree, root) = region_scene(200.0);
    let ghost = path_node(
        &mut tree,
        root,
        RING,
        (50.0, 50.0, 100.0, 100.0),
        (NONE, 0.0),
    );
    set_painted(&mut tree, ghost);
    laid_out(&mut tree, root, 200.0);
    assert_eq!(tree.hit_test(root, Point::new(55.0, 100.0)), Some(root));
    assert!(tree.input_region(root, (200.0, 200.0), 256).is_empty());
}

#[test]
fn a_painted_path_follows_its_transform() {
    let (mut tree, root) = region_scene(300.0);
    let ring = path_node(
        &mut tree,
        root,
        RING,
        (50.0, 50.0, 100.0, 100.0),
        (RED, 0.0),
    );
    set_painted(&mut tree, ring);
    tree.get_mut(ring).unwrap().paint.node_transform.translate_x =
        crate::animation::Animated::new(100.0);
    laid_out(&mut tree, root, 300.0);
    // Moved 100 right: the old left side is empty, the new one is on the ring, the hole moved too.
    assert_eq!(tree.hit_test(root, Point::new(55.0, 100.0)), Some(root));
    assert_eq!(tree.hit_test(root, Point::new(155.0, 100.0)), Some(ring));
    assert_eq!(
        tree.hit_test(root, Point::new(200.0, 100.0)),
        Some(root),
        "the hole moved with it"
    );
    let rects = tree.input_region(root, (300.0, 300.0), 256);
    assert!(covered(&rects, 155, 100) && !covered(&rects, 200, 100) && !covered(&rects, 55, 100));
}

#[test]
fn the_region_never_loses_a_pixel_of_a_shape_thinner_than_a_band() {
    let (mut tree, root) = region_scene(200.0);
    // A 1 px wide vertical line, 40 px long, and a thin sliver slanting across many bands.
    let line = path_node(
        &mut tree,
        root,
        "M0.5,0 V40",
        (20.0, 20.0, 10.0, 40.0),
        (NONE, 1.0),
    );
    let sliver = path_node(
        &mut tree,
        root,
        "M0,0 L80,60 L80,62 L0,2 Z",
        (60.0, 100.0, 80.0, 62.0),
        (RED, 0.0),
    );
    set_painted(&mut tree, line);
    set_painted(&mut tree, sliver);
    laid_out(&mut tree, root, 200.0);
    let rects = tree.input_region(root, (200.0, 200.0), 256);
    for y in 20..60 {
        assert!(covered(&rects, 20, y), "line pixel row {y} lost");
    }
    // Every sampled point on the sliver's center line is covered, however steep the band.
    for step in 0..40 {
        // Strictly inside: t = 1 is the shape's right edge, where pixel 140 begins outside it.
        let t = f64::from(step) / 40.0;
        let (x, y) = (60.0 + 80.0 * t, 100.0 + 61.0 * t);
        assert!(
            covered(&rects, x.floor() as i32, y.floor() as i32),
            "sliver at t={t}"
        );
    }
}

#[test]
fn a_ring_of_many_curves_stays_within_the_rectangle_cap_and_never_loses_a_pixel() {
    let (mut tree, root) = region_scene(400.0);
    // A rounded-corner frame (outer radius 40, inner radius 24) as arcs, wound to leave a hole.
    let data = "M40,0 H360 A40,40 0 0 1 400,40 V360 A40,40 0 0 1 360,400 H40 A40,40 0 0 1 0,360 V40 A40,40 0 0 1 40,0 Z \
                M40,24 A16,16 0 0 0 24,40 V360 A16,16 0 0 0 40,376 H360 A16,16 0 0 0 376,360 V40 A16,16 0 0 0 360,24 Z";
    let frame = path_node(&mut tree, root, data, (0.0, 0.0, 400.0, 400.0), (RED, 0.0));
    set_painted(&mut tree, frame);
    laid_out(&mut tree, root, 400.0);
    for cap in [256, 40, 12] {
        let rects = tree.input_region(root, (400.0, 400.0), cap);
        assert!(
            rects.len() <= cap,
            "{} rects over a cap of {cap}",
            rects.len()
        );
        for (x, y) in [
            (200, 5),
            (200, 395),
            (5, 200),
            (395, 200),
            (20, 20),
            (380, 380),
            (3, 3),
        ] {
            let inside = !(x < 14 && y < 14 && (x, y) == (3, 3)); // (3, 3) is outside the rounded corner
            if inside {
                assert!(
                    covered(&rects, x, y),
                    "painted ({x}, {y}) lost at cap {cap}"
                );
            }
        }
    }
    let exact = tree.input_region(root, (400.0, 400.0), 256);
    assert!(!covered(&exact, 200, 200), "the middle is open");
    assert!(
        !covered(&exact, 3, 3),
        "outside the rounded outer corner passes"
    );
}

#[test]
fn over_many_random_rounded_rings_the_region_never_loses_a_painted_pixel() {
    use peniko::kurbo::{Affine, BezPath, RoundedRect, Shape};
    // A small deterministic generator, so a failure names its ring.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |lo: f64, hi: f64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        lo + (hi - lo) * ((state >> 33) as f64 / (1u64 << 31) as f64)
    };
    for ring in 0..40 {
        let (w, h) = (next(80.0, 220.0), next(80.0, 220.0));
        let thickness = next(4.0, 30.0).min(w.min(h) / 2.0 - 4.0);
        let outer_radius = next(0.0, 50.0).min(w.min(h) / 2.0);
        let inner_radius = next(0.0, 40.0).min((w.min(h) / 2.0 - thickness).max(0.0));
        let outer = RoundedRect::new(0.0, 0.0, w, h, outer_radius).to_path(0.1);
        let inner: BezPath = Affine::new([
            1.0,
            0.0,
            0.0,
            -1.0,
            0.0,
            2.0 * thickness + (h - 2.0 * thickness),
        ]) * RoundedRect::new(
            thickness,
            thickness,
            w - thickness,
            h - thickness,
            inner_radius,
        )
        .to_path(0.1);
        let mut both = outer.clone();
        both.extend(inner.elements().iter().copied());

        let (mut tree, root) = region_scene(260.0);
        let node = path_node(
            &mut tree,
            root,
            "M0,0 H1 V1 Z",
            (10.0, 10.0, w as f32, h as f32),
            (RED, 0.0),
        );
        if let NodeKind::Path(state) = &mut tree.get_mut(node).unwrap().kind {
            state.data = crate::animation::Animated::new(crate::PathData(
                both.clone(),
                crate::MorphMode::Resample,
            ));
        }
        set_painted(&mut tree, node);
        laid_out(&mut tree, root, 260.0);
        let cap = if ring % 3 == 0 { 40 } else { 256 };
        let rects = tree.input_region(root, (260.0, 260.0), cap);
        assert!(
            rects.len() <= cap,
            "ring {ring}: {} rects over {cap}",
            rects.len()
        );
        let (mut lost, mut open) = (0, 0);
        for py in 10..(10.0 + h).ceil() as i32 {
            for px in 10..(10.0 + w).ceil() as i32 {
                let center = Point::new(f64::from(px) + 0.5 - 10.0, f64::from(py) + 0.5 - 10.0);
                let painted = both.contains(center);
                let hit_here = covered(&rects, px, py);
                if painted && !hit_here {
                    lost += 1;
                }
                if !painted && !hit_here {
                    open += 1;
                }
            }
        }
        assert_eq!(
            lost, 0,
            "ring {ring} (w {w:.0}, h {h:.0}, t {thickness:.0}, cap {cap}): {lost} painted pixels lost"
        );
        assert!(open > 0, "ring {ring} has no open pixels at all");
    }
}

/// #270: a shader's uniform animation runs on the tree's tick, keeps the tree active and dirty
/// while it runs, draws its last frame, and leaves the tree idle afterwards.
#[test]
fn a_shader_uniform_animation_keeps_the_tree_active_until_it_ends() {
    use crate::{Shader, ShaderMode, UniformValue};
    let source =
        "fn shade(p: Pixel) -> vec4<f32> {\n    return vec4<f32>(u.level, 0.0, 0.0, 1.0);\n}\n";
    let shader = Shader::new(
        source.into(),
        vec![("level".into(), UniformValue::F32(0.0))],
        vec![],
        ShaderMode::Fill,
        false,
    )
    .unwrap();
    let mut tree = Tree::new();
    let (kind, style, paint) = leaf(10.0, 10.0);
    let id = tree.insert(kind, style, paint);
    tree.get_mut(id).unwrap().shader = Some(shader.clone());
    let _ = tree.tick_all(Instant::now());
    let _ = tree.take_dirty();
    shader
        .animate_uniform(
            "level",
            UniformValue::F32(1.0),
            Duration::from_millis(100),
            MotionCurve::Linear,
        )
        .unwrap();
    assert!(crate::shader_animations_pending());

    let t0 = Instant::now();
    let (active, _) = tree.tick_all(t0);
    assert!(active && tree.take_dirty(), "it starts on this tick");
    let (active, _) = tree.tick_all(t0 + Duration::from_millis(50));
    assert!(active && tree.take_dirty());
    let UniformValue::F32(mid) = shader.uniforms()[0].1 else {
        panic!("a number")
    };
    assert!((0.2..0.8).contains(&mid), "{mid}");

    let (active, _) = tree.tick_all(t0 + Duration::from_millis(300));
    assert!(!active, "finished: nothing more to schedule");
    assert!(
        tree.take_dirty(),
        "but the last value still needs its frame"
    );
    assert_eq!(shader.uniforms()[0].1, UniformValue::F32(1.0));

    let (active, _) = tree.tick_all(t0 + Duration::from_millis(400));
    assert!(!active && !tree.take_dirty(), "idle again: no frames");
}

/// #270: a tree that does not draw the shader is not kept awake by its animation.
#[test]
fn a_shader_animation_does_not_wake_a_tree_that_does_not_draw_it() {
    use crate::{Shader, ShaderMode, UniformValue};
    let source =
        "fn shade(p: Pixel) -> vec4<f32> {\n    return vec4<f32>(u.level, 0.0, 0.0, 1.0);\n}\n";
    let shader = Shader::new(
        source.into(),
        vec![("level".into(), UniformValue::F32(0.0))],
        vec![],
        ShaderMode::Fill,
        false,
    )
    .unwrap();
    let mut other = Tree::new();
    let (kind, style, paint) = leaf(10.0, 10.0);
    other.insert(kind, style, paint);
    let _ = other.tick_all(Instant::now());
    let _ = other.take_dirty();
    shader
        .animate_uniform(
            "level",
            UniformValue::F32(1.0),
            Duration::from_millis(100),
            MotionCurve::Linear,
        )
        .unwrap();
    let (active, _) = other.tick_all(Instant::now());
    assert!(!active && !other.take_dirty());
}

/// #270: two trees draw one shader. Whichever ticks the last step first, the other still sees the
/// shader moved and draws its last value, and a tree that does not draw it never drives it.
#[test]
fn two_trees_sharing_an_animating_shader_both_draw_the_last_value() {
    use crate::{Shader, ShaderMode, UniformValue};
    let source =
        "fn shade(p: Pixel) -> vec4<f32> {\n    return vec4<f32>(u.level, 0.0, 0.0, 1.0);\n}\n";
    let shader = Shader::new(
        source.into(),
        vec![("level".into(), UniformValue::F32(0.0))],
        vec![],
        ShaderMode::Fill,
        false,
    )
    .unwrap();
    let draws = |shader: &std::sync::Arc<Shader>| {
        let mut tree = Tree::new();
        let (kind, style, paint) = leaf(10.0, 10.0);
        let id = tree.insert(kind, style, paint);
        tree.get_mut(id).unwrap().shader = Some(shader.clone());
        let _ = tree.tick_all(Instant::now());
        let _ = tree.take_dirty();
        tree
    };
    let mut a = draws(&shader);
    let mut b = draws(&shader);
    let mut bystander = Tree::new();
    let _ = bystander.tick_all(Instant::now());
    let _ = bystander.take_dirty();

    shader
        .animate_uniform(
            "level",
            UniformValue::F32(1.0),
            Duration::from_millis(100),
            MotionCurve::Linear,
        )
        .unwrap();
    let t0 = Instant::now();
    let (bystander_active, _) = bystander.tick_all(t0);
    assert!(!bystander_active && !bystander.take_dirty());
    assert!(
        shader.is_animating(),
        "a tree that does not draw it cannot start it"
    );

    assert!(a.tick_all(t0).0 && b.tick_all(t0).0);
    let _ = (a.take_dirty(), b.take_dirty());
    // A takes the last step. B has not ticked since, and must still draw it.
    let (a_active, _) = a.tick_all(t0 + Duration::from_millis(300));
    assert!(!a_active && a.take_dirty());
    assert!(!shader.is_animating());
    assert!(
        b.shader_frame_owed(),
        "B is owed a frame it did nothing to ask for"
    );
    let (b_active, _) = b.tick_all(t0 + Duration::from_millis(310));
    assert!(!b_active);
    assert!(b.take_dirty(), "B draws the last value");
    assert!(!b.shader_frame_owed());
    assert!(!b.tick_all(t0 + Duration::from_millis(400)).0 && !b.take_dirty());
}

// ---- TRE-REQ-021: `Tree::announce` ------------------------------------------------------------

type Announced = (accesskit::NodeId, String, accesskit::Live);

fn announcement_nodes(update: &accesskit::TreeUpdate) -> Vec<Announced> {
    update
        .nodes
        .iter()
        .filter(|(id, _)| id.0 & (1 << 62) != 0)
        .map(|(id, node)| {
            (
                *id,
                node.label().unwrap_or_default().to_string(),
                node.live().unwrap(),
            )
        })
        .collect()
}

fn announce_scene() -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let (_, style, paint) = leaf(200.0, 100.0);
    let root = tree.insert(NodeKind::Container, style, paint);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (tree, root)
}

#[test]
fn an_announcement_is_one_live_node_under_the_root_in_exactly_one_update() {
    let (mut tree, root) = announce_scene();
    tree.announce("Connected", false);
    assert!(tree.has_pending_announcements());
    let first = tree.build_access_update(root);
    let made = announcement_nodes(&first);
    assert_eq!(made.len(), 1);
    assert_eq!(
        (made[0].1.as_str(), made[0].2),
        ("Connected", accesskit::Live::Polite)
    );
    let (_, root_node) = first
        .nodes
        .iter()
        .find(|(id, _)| *id == to_access_id(root))
        .unwrap();
    assert!(
        root_node.children().contains(&made[0].0),
        "it hangs off the root"
    );
    assert!(
        !tree.has_pending_announcements(),
        "carried: nothing is waiting any more"
    );
    // The next update does not have it: AccessKit removes the node, so it is said once.
    assert!(announcement_nodes(&tree.build_access_update(root)).is_empty());
}

#[test]
fn the_same_text_twice_is_two_nodes_and_assertive_is_kept() {
    let (mut tree, root) = announce_scene();
    tree.announce("Connected", false);
    let first = announcement_nodes(&tree.build_access_update(root));
    tree.announce("Connected", false);
    tree.announce("Battery low", true);
    // One message per update, oldest first: the repeat, then the assertive one.
    let second = announcement_nodes(&tree.build_access_update(root));
    let third = announcement_nodes(&tree.build_access_update(root));
    assert_eq!((second.len(), third.len()), (1, 1));
    assert_ne!(
        first[0].0, second[0].0,
        "a repeated text is a new node, so it is heard again"
    );
    assert_eq!(second[0].1, "Connected");
    assert_eq!(
        (third[0].1.as_str(), third[0].2),
        ("Battery low", accesskit::Live::Assertive)
    );
}

/// TRE-REQ-027: AccessKit announces the nodes one update adds in hash order, so each update carries
/// one, the oldest, and calls are heard in the order they were made.
#[test]
fn announcements_leave_one_per_update_in_call_order() {
    let (mut tree, root) = announce_scene();
    for i in 1..=6 {
        tree.announce(&format!("A{i}"), false);
    }
    let mut heard = Vec::new();
    while tree.has_pending_announcements() {
        let made = announcement_nodes(&tree.build_access_update(root));
        assert_eq!(made.len(), 1, "never two in one update");
        heard.push(made[0].1.clone());
    }
    assert_eq!(heard, ["A1", "A2", "A3", "A4", "A5", "A6"]);
    assert!(announcement_nodes(&tree.build_access_update(root)).is_empty());
}

#[test]
fn an_announcement_does_not_need_any_module_to_be_visible() {
    let (mut tree, root) = announce_scene();
    let (_, style, paint) = leaf(10.0, 10.0);
    let module = tree.insert(NodeKind::Container, style, paint);
    tree.add_child(root, module);
    tree.get_mut(module).unwrap().visible = false;
    tree.announce("The last window closed", false);
    assert_eq!(announcement_nodes(&tree.build_access_update(root)).len(), 1);
}

#[test]
fn a_reader_that_never_connects_cannot_grow_the_queue_without_bound() {
    let (mut tree, root) = announce_scene();
    for i in 0..100 {
        tree.announce(&format!("message {i}"), false);
    }
    let mut heard = Vec::new();
    while tree.has_pending_announcements() {
        heard.extend(announcement_nodes(&tree.build_access_update(root)));
    }
    assert_eq!(heard.len(), 16);
    assert_eq!(heard.first().unwrap().1, "message 84");
    assert_eq!(
        heard.last().unwrap().1,
        "message 99",
        "the newest are the ones kept, in order"
    );
}

// ---- TRE-REQ-023: `active_descendant` ---------------------------------------------------------

fn active_descendant_scene() -> (Tree, NodeId, NodeId, NodeId) {
    let mut tree = Tree::new();
    let (_, style, paint) = leaf(200.0, 100.0);
    let root = tree.insert(NodeKind::Container, style, paint);
    let (_, style, paint) = leaf(100.0, 20.0);
    let field = tree.insert(NodeKind::Container, style, paint);
    let (_, style, paint) = leaf(100.0, 20.0);
    let row = tree.insert(NodeKind::Container, style, paint);
    tree.add_child(root, field);
    tree.add_child(root, row);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    (tree, root, field, row)
}

fn active_of(update: &accesskit::TreeUpdate, node: NodeId) -> Option<accesskit::NodeId> {
    update
        .nodes
        .iter()
        .find(|(id, _)| *id == to_access_id(node))
        .and_then(|(_, n)| n.active_descendant())
}

#[test]
fn an_active_descendant_reaches_the_access_update_and_leaves_with_its_target() {
    let (mut tree, root, field, row) = active_descendant_scene();
    assert_eq!(active_of(&tree.build_access_update(root), field), None);
    tree.get_mut(field)
        .unwrap()
        .access
        .edit_extra(|x| x.active_descendant = Some(row));
    assert_eq!(
        active_of(&tree.build_access_update(root), field),
        Some(to_access_id(row))
    );
    // Hidden, the target is not in the update, so the relation is left out, not dangling.
    tree.get_mut(row).unwrap().visible = false;
    assert_eq!(active_of(&tree.build_access_update(root), field), None);
    tree.get_mut(row).unwrap().visible = true;
    assert_eq!(
        active_of(&tree.build_access_update(root), field),
        Some(to_access_id(row))
    );
}

#[test]
fn a_node_is_never_its_own_active_descendant_and_focus_stays_put() {
    let (mut tree, root, field, row) = active_descendant_scene();
    tree.set_focus_to(field);
    tree.get_mut(field)
        .unwrap()
        .access
        .edit_extra(|x| x.active_descendant = Some(field));
    assert_eq!(active_of(&tree.build_access_update(root), field), None);
    tree.get_mut(field)
        .unwrap()
        .access
        .edit_extra(|x| x.active_descendant = Some(row));
    let update = tree.build_access_update(root);
    assert_eq!(
        update.focus,
        to_access_id(field),
        "tre's focus is still the field"
    );
    assert_eq!(tree.focused(), Some(field));
}

#[test]
fn an_unlabeled_root_is_named_after_the_surface_and_a_labeled_one_keeps_its_label() {
    let (mut tree, root) = announce_scene();
    let label_of = |update: &accesskit::TreeUpdate| {
        let id = to_access_id(root);
        update
            .nodes
            .iter()
            .find(|(n, _)| *n == id)
            .and_then(|(_, node)| node.label().map(str::to_string))
    };
    let update = tree.build_access_update_titled(root, 1.0, "click-away", false);
    assert_eq!(label_of(&update).as_deref(), Some("click-away"));
    assert_eq!(
        label_of(&tree.build_access_update_titled(root, 1.0, "", false)),
        None
    );
    tree.get_mut(root).unwrap().access.label = Some("Launcher".into());
    let update = tree.build_access_update_titled(root, 1.0, "click-away", false);
    assert_eq!(label_of(&update).as_deref(), Some("Launcher"));
}

#[test]
fn the_root_of_a_normal_window_is_a_window_and_a_surface_or_chosen_role_is_kept() {
    let (mut tree, root) = announce_scene();
    let root_of = |tree: &Tree, top_level: bool| {
        let id = to_access_id(root);
        tree.build_access_update_titled(root, 1.0, "Editor", top_level)
            .nodes
            .into_iter()
            .find(|(n, _)| *n == id)
            .map(|(_, node)| (node.role(), node.label().map(str::to_string)))
            .expect("the root is in the update")
    };
    // A normal window: a window, named after its title.
    assert_eq!(
        root_of(&tree, true),
        (accesskit::Role::Window, Some("Editor".to_string()))
    );
    // A layer surface or popup keeps the default (unknown) role.
    assert_eq!(root_of(&tree, false).0, accesskit::Role::Unknown);
    // A role the app chose for the root wins on a window too.
    tree.get_mut(root).unwrap().access.role = accesskit::Role::Dialog;
    assert_eq!(root_of(&tree, true).0, accesskit::Role::Dialog);
}

/// 0.6.11 (UXREQ-001): a scroll view of `orientation="both"` with the scrollbar of the
/// Tesserae UX note "Scrollbar and Scroll Container".
mod two_axis_scroll {
    use super::*;
    use crate::input::Modifiers;
    use crate::scrollbar::{ScrollAxis, ScrollOrientation, Thumb};
    use peniko::kurbo::Rect;

    fn paint() -> PaintProperties {
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0)
    }

    /// A `both` view of `view` (width, height) over a box of `content`, laid out.
    fn both_view(view: (f32, f32), content: (f32, f32)) -> (Tree, NodeId, NodeId) {
        let mut state = ScrollViewState::new(false);
        state.set_orientation(ScrollOrientation::Both);
        let mut tree = Tree::new();
        let view_id = tree.insert(
            NodeKind::ScrollView(state),
            Style {
                size: Size {
                    width: length(view.0),
                    height: length(view.1),
                },
                ..Default::default()
            },
            paint(),
        );
        let (k, s, p) = leaf(content.0, content.1);
        let content_id = tree.insert(k, s, p);
        tree.add_child(view_id, content_id);
        layout(&mut tree, view_id, view);
        (tree, view_id, content_id)
    }

    fn layout(tree: &mut Tree, root: NodeId, size: (f32, f32)) {
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(size.0),
                height: AvailableSpace::Definite(size.1),
            },
        );
    }

    fn state(tree: &Tree, view: NodeId) -> &ScrollViewState {
        let NodeKind::ScrollView(state) = &tree.get(view).unwrap().kind else {
            panic!("expected a ScrollView");
        };
        state
    }

    /// `(x, y)`: how far the view is scrolled right and down.
    fn at(tree: &Tree, view: NodeId) -> (f64, f64) {
        state(tree, view).offsets()
    }

    fn thumbs(tree: &Tree, view: NodeId) -> (Option<Thumb>, Option<Thumb>) {
        let [v, h] = tree
            .scroll_thumbs(view)
            .expect("a scroll view with content");
        (v, h)
    }

    fn press(tree: &mut Tree, root: NodeId, x: f64, y: f64, now: Instant) {
        tree.dispatch(
            root,
            InputEvent::PointerPressed {
                position: Point::new(x, y),
                button: PointerButton::Primary,
            },
            now,
        );
    }

    fn release(tree: &mut Tree, root: NodeId, x: f64, y: f64, now: Instant) {
        tree.dispatch(
            root,
            InputEvent::PointerReleased {
                position: Point::new(x, y),
                button: PointerButton::Primary,
            },
            now,
        );
    }

    fn move_to(tree: &mut Tree, root: NodeId, x: f64, y: f64, now: Instant) {
        tree.dispatch(
            root,
            InputEvent::PointerMoved {
                position: Point::new(x, y),
            },
            now,
        );
    }

    fn wheel(tree: &mut Tree, root: NodeId, delta: ScrollDelta, at: (f64, f64)) {
        tree.dispatch(
            root,
            InputEvent::Scroll {
                delta,
                position: Point::new(at.0, at.1),
            },
            Instant::now(),
        );
    }

    fn area(r: Rect) -> f64 {
        r.width().max(0.0) * r.height().max(0.0)
    }

    #[test]
    fn the_spec_numbers_are_the_defaults_of_a_both_view() {
        let (tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let m = state(&tree, view).metrics();
        assert_eq!(
            (
                m.thickness,
                m.hit,
                m.margin,
                m.min_length,
                m.gutter,
                m.corner
            ),
            (8.0, 12.0, 2.0, 32.0, 12.0, 12.0)
        );
        assert_eq!(
            (m.opacity_rest, m.opacity_hover, m.opacity_drag),
            (0.70, 0.80, 1.0)
        );
        assert_eq!(KEY_SCROLL_LINE, 40.0);
        // A one-axis view keeps the scrollbar it always had.
        let one = ScrollViewState::new(false).metrics();
        assert_eq!(
            (one.thickness, one.hit, one.margin, one.along_slop),
            (4.0, 16.0, 2.0, 6.0)
        );
        assert_eq!(
            (one.opacity_rest, one.opacity_hover, one.opacity_drag),
            (1.0, 1.0, 1.0)
        );
    }

    #[test]
    fn two_overflowing_axes_get_two_thumbs_whose_lanes_stop_short_of_the_corner() {
        let (tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let (v, h) = thumbs(&tree, view);
        let (v, h) = (v.expect("vertical"), h.expect("horizontal"));
        // Vertical lane: 100 - 2*2 - 12 (corner) = 84; the thumb is the 32 minimum.
        assert_eq!(v.thumb, Rect::new(190.0, 2.0, 198.0, 34.0));
        assert_eq!(v.lane, Rect::new(188.0, 2.0, 200.0, 86.0));
        // Horizontal lane: 200 - 2*2 - 12 = 184; 184 * 200 / 800 = 46.
        assert_eq!(h.thumb, Rect::new(2.0, 90.0, 48.0, 98.0));
        assert_eq!(h.lane, Rect::new(2.0, 88.0, 186.0, 100.0));
        assert_eq!(area(v.thumb.intersect(h.thumb)), 0.0);
        assert_eq!(area(v.hit.intersect(h.hit)), 0.0);
        // The 12 x 12 corner is nobody's.
        let corner = Rect::new(188.0, 88.0, 200.0, 100.0);
        for rect in [v.thumb, v.lane, h.thumb, h.lane] {
            assert_eq!(area(rect.intersect(corner)), 0.0, "{rect:?}");
        }
        // At the far end of both axes the thumbs still stop at the lane ends.
        let (mut tree, view, _) = (tree, view, ());
        tree.scroll_axis_by(view, ScrollAxis::Vertical, 10_000.0);
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 10_000.0);
        let (v, h) = thumbs(&tree, view);
        assert_eq!(v.unwrap().thumb.y1, 86.0 - 0.0);
        assert_eq!(h.unwrap().thumb.x1, 186.0);
    }

    #[test]
    fn a_lane_is_the_full_length_when_only_one_axis_overflows() {
        let (tree, view, _) = both_view((200.0, 100.0), (200.0, 400.0));
        let (v, h) = thumbs(&tree, view);
        assert!(h.is_none(), "the content fits across: no horizontal thumb");
        let v = v.unwrap();
        assert_eq!(
            v.lane,
            Rect::new(188.0, 2.0, 200.0, 98.0),
            "no corner to leave"
        );
        assert_eq!(v.thumb, Rect::new(190.0, 2.0, 198.0, 34.0));

        let (tree, view, _) = both_view((200.0, 100.0), (800.0, 100.0));
        let (v, h) = thumbs(&tree, view);
        assert!(v.is_none());
        assert_eq!(h.unwrap().lane, Rect::new(2.0, 88.0, 198.0, 100.0));
    }

    #[test]
    fn each_axis_shows_a_thumb_exactly_when_its_content_is_longer_than_its_viewport() {
        // Ten sizes around the boundary, on each axis, independently of the other.
        for delta in -5..5 {
            let extent = 100.0 + delta as f32;
            let (tree, view, _) = both_view((100.0, 100.0), (extent, 100.0));
            let (v, h) = thumbs(&tree, view);
            assert_eq!(
                (v.is_some(), h.is_some()),
                (false, extent > 100.0),
                "width {extent}"
            );
            let (tree, view, _) = both_view((100.0, 100.0), (100.0, extent));
            let (v, h) = thumbs(&tree, view);
            assert_eq!(
                (v.is_some(), h.is_some()),
                (extent > 100.0, false),
                "height {extent}"
            );
        }
    }

    #[test]
    fn a_thumb_is_the_lane_times_the_viewport_over_the_content_but_not_under_32() {
        for (content, expect) in [
            (404.0, 396.0 * 400.0 / 404.0),
            (800.0, 198.0),
            (4_000.0, 39.6),
            (400_000.0, 32.0),
        ] {
            let (tree, view, _) = both_view((400.0, 400.0), (400.0, content));
            let thumb = thumbs(&tree, view).0.unwrap();
            assert!(
                (thumb.thumb.height() - expect).abs() < 1.0,
                "content {content}: {} vs {expect}",
                thumb.thumb.height()
            );
        }
    }

    #[test]
    fn a_press_within_six_of_the_thumb_across_grabs_it_and_eight_does_not() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let t0 = Instant::now();
        // The vertical thumb is centered on x = 194.
        press(&mut tree, view, 194.0 - 6.0, 18.0, t0);
        assert_eq!(tree.dragging, Some(view));
        release(&mut tree, view, 188.0, 18.0, t0);
        assert_eq!(tree.dragging, None);
        press(&mut tree, view, 194.0 - 8.0, 18.0, t0);
        assert_eq!(tree.dragging, None, "8 across is outside the 12 hit strip");
        release(&mut tree, view, 186.0, 18.0, t0);
        // Along the lane the hit area is the thumb itself: past its end is the lane.
        press(&mut tree, view, 194.0, 34.5, t0);
        assert_eq!(tree.dragging, None);
        release(&mut tree, view, 194.0, 34.5, t0);
    }

    #[test]
    fn dragging_a_thumb_moves_its_offset_linearly_and_on_past_the_gutter() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let t0 = Instant::now();
        // Vertical: the lane less the thumb is 84 - 32 = 52 for 300 of content.
        press(&mut tree, view, 194.0, 18.0, t0);
        move_to(&mut tree, view, 194.0, 18.0 + 42.0, t0);
        let want = 42.0 * 300.0 / 52.0;
        assert!(
            (at(&tree, view).1 - want).abs() < 1e-6,
            "{:?}",
            at(&tree, view)
        );
        // The pointer leaving the gutter sideways changes nothing about the mapping.
        move_to(&mut tree, view, -500.0, 18.0 + 20.0, t0);
        assert!((at(&tree, view).1 - 20.0 * 300.0 / 52.0).abs() < 1e-6);
        assert_eq!(at(&tree, view).0, 0.0, "the other axis stays");
        release(&mut tree, view, -500.0, 38.0, t0);

        // Horizontal: 184 - 46 = 138 for 600 of content.
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        press(&mut tree, view, 20.0, 94.0, t0);
        move_to(&mut tree, view, 20.0 + 46.0, 400.0, t0);
        assert!((at(&tree, view).0 - 46.0 * 600.0 / 138.0).abs() < 1e-6);
        assert_eq!(at(&tree, view).1, 0.0);
    }

    #[test]
    fn the_wheel_scrolls_vertically_and_sideways_by_40_a_notch() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        wheel(&mut tree, view, ScrollDelta::Lines(0.0, -1.0), (50.0, 50.0));
        assert_eq!(at(&tree, view), (0.0, 40.0));
        // What Shift+wheel arrives as, a wheel with a horizontal part.
        wheel(&mut tree, view, ScrollDelta::Lines(-1.0, 0.0), (50.0, 50.0));
        assert_eq!(at(&tree, view), (40.0, 40.0));
        // Pixel deltas are taken as they come.
        wheel(
            &mut tree,
            view,
            ScrollDelta::Pixels(-15.0, -7.0),
            (50.0, 50.0),
        );
        assert_eq!(at(&tree, view), (55.0, 47.0));
        wheel(&mut tree, view, ScrollDelta::Lines(1.0, 1.0), (50.0, 50.0));
        assert_eq!(at(&tree, view), (15.0, 7.0));
    }

    #[test]
    fn a_wheel_a_both_view_cannot_use_goes_to_the_view_around_it() {
        // An outer 200x100 view over 400x400, holding an inner 100x50 both view over 200x200.
        let (mut tree, outer, content) = both_view((200.0, 100.0), (400.0, 400.0));
        let mut inner_state = ScrollViewState::new(false);
        inner_state.set_orientation(ScrollOrientation::Both);
        let inner = tree.insert(
            NodeKind::ScrollView(inner_state),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(50.0),
                },
                ..Default::default()
            },
            paint(),
        );
        let (k, s, p) = leaf(200.0, 200.0);
        let inner_content = tree.insert(k, s, p);
        tree.add_child(inner, inner_content);
        tree.add_child(content, inner);
        layout(&mut tree, outer, (200.0, 100.0));

        // Over the inner view: it takes a vertical notch; sideways too.
        wheel(
            &mut tree,
            outer,
            ScrollDelta::Lines(0.0, -1.0),
            (20.0, 20.0),
        );
        assert_eq!(
            (at(&tree, inner), at(&tree, outer)),
            ((0.0, 40.0), (0.0, 0.0))
        );
        // At its vertical end (150) it passes the vertical wheel out, and keeps the sideways.
        tree.scroll_axis_by(inner, ScrollAxis::Vertical, 10_000.0);
        wheel(
            &mut tree,
            outer,
            ScrollDelta::Lines(0.0, -1.0),
            (20.0, 20.0),
        );
        assert_eq!((at(&tree, inner).1, at(&tree, outer).1), (150.0, 40.0));
        // (The outer view scrolled 40 up, so the inner one now spans y -40..10.)
        wheel(&mut tree, outer, ScrollDelta::Lines(-1.0, 0.0), (20.0, 5.0));
        assert_eq!((at(&tree, inner).0, at(&tree, outer).0), (40.0, 0.0));
        // At the end of both it passes both out.
        tree.scroll_axis_by(inner, ScrollAxis::Horizontal, 10_000.0);
        wheel(&mut tree, outer, ScrollDelta::Lines(-1.0, 0.0), (20.0, 5.0));
        assert_eq!(at(&tree, outer).0, 40.0);
    }

    #[test]
    fn keys_scroll_each_axis_by_the_spec_table() {
        let (mut tree, view, content) = both_view((200.0, 100.0), (800.0, 1000.0));
        tree.get_mut(content).unwrap().access.focusable = Some(true);
        tree.set_focus_to(content);
        let key = |tree: &mut Tree, key: Key| {
            let target = tree.scroll_view_for_key(content, key);
            if let Some(target) = target {
                assert_eq!(target, view);
                tree.scroll_by_key(target, key);
            }
            target.is_some()
        };
        assert!(key(&mut tree, Key::ArrowDown));
        assert_eq!(at(&tree, view), (0.0, 40.0));
        assert!(key(&mut tree, Key::ArrowRight));
        assert_eq!(at(&tree, view), (40.0, 40.0));
        // A page is the viewport less 10 percent: 90 down...
        assert!(key(&mut tree, Key::PageDown));
        assert_eq!(at(&tree, view), (40.0, 130.0));
        assert!(key(&mut tree, Key::ArrowLeft));
        assert!(key(&mut tree, Key::ArrowUp));
        assert_eq!(at(&tree, view), (0.0, 90.0));
        // ...and with Shift, 180 (90% of 200) along.
        tree.set_held_modifiers(Modifiers {
            shift: true,
            ..Default::default()
        });
        assert!(key(&mut tree, Key::PageDown));
        assert_eq!(at(&tree, view), (180.0, 90.0));
        assert!(key(&mut tree, Key::PageUp));
        assert_eq!(at(&tree, view), (0.0, 90.0));
        tree.set_held_modifiers(Modifiers::default());
        // Home and End are the main (vertical) axis'.
        assert!(key(&mut tree, Key::End));
        assert_eq!(at(&tree, view), (0.0, 900.0));
        assert!(!key(&mut tree, Key::PageDown), "at the end");
        assert!(key(&mut tree, Key::Home));
        assert_eq!(at(&tree, view), (0.0, 0.0));
    }

    #[test]
    fn a_key_across_the_only_axis_of_a_vertical_view_scrolls_nothing() {
        let (tree, view, _) = scrollable_view(false);
        assert_eq!(tree.scroll_view_for_key(view, Key::ArrowRight), None);
        // And a plain view's Page Down is still the whole viewport.
        let (mut tree, view, _) = scrollable_view(false);
        tree.scroll_by_key(view, Key::PageDown);
        assert_eq!(offset_of(&tree, view), 100.0);
    }

    #[test]
    fn a_press_on_the_lane_pages_toward_it_and_keeps_paging_while_held() {
        // 100x100 over 200x1000: only the vertical axis overflows; the thumb is 32 long.
        let (mut tree, view, _) = both_view((100.0, 100.0), (100.0, 1000.0));
        let x = 100.0 - 2.0 - 4.0;
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        // Below the thumb (y 2..34): one page, the viewport less a tenth, at once.
        press(&mut tree, view, x, 60.0, t0);
        assert_eq!(at(&tree, view).1, 90.0);
        assert_eq!(tree.dragging, None, "a lane press is not a thumb drag");
        tree.tick_all(t0 + ms(399));
        assert_eq!(at(&tree, view).1, 90.0, "400 ms before it repeats");
        tree.tick_all(t0 + ms(400));
        assert_eq!(at(&tree, view).1, 180.0);
        tree.tick_all(t0 + ms(500));
        assert_eq!(at(&tree, view).1, 270.0, "then every 100 ms");
        tree.tick_all(t0 + ms(600));
        tree.tick_all(t0 + ms(700));
        // The thumb is at 2 + 64 * 450 / 900 = 34 .. 66, holding the press at y = 60.
        assert_eq!(at(&tree, view).1, 450.0);
        let (_, thumb) = (0, thumbs(&tree, view).0.unwrap().thumb);
        assert!(thumb.y0 <= 60.0 && 60.0 <= thumb.y1, "{thumb:?}");
        tree.tick_all(t0 + ms(800));
        tree.tick_all(t0 + ms(900));
        assert_eq!(
            at(&tree, view).1,
            450.0,
            "it stopped where the thumb reached the press"
        );
        assert!(tree.page_repeat.is_none());
    }

    #[test]
    fn a_page_press_goes_back_toward_the_start_and_stops_on_release() {
        let (mut tree, view, _) = both_view((100.0, 100.0), (100.0, 1000.0));
        let x = 100.0 - 2.0 - 4.0;
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        tree.scroll_axis_by(view, ScrollAxis::Vertical, 900.0);
        // The thumb is at the bottom (66..98); a press above it pages up.
        press(&mut tree, view, x, 10.0, t0);
        assert_eq!(at(&tree, view).1, 810.0);
        release(&mut tree, view, x, 10.0, t0 + ms(100));
        tree.tick_all(t0 + ms(2_000));
        assert_eq!(at(&tree, view).1, 810.0, "released: no more pages");
    }

    #[test]
    fn a_horizontal_lane_pages_sideways() {
        let (mut tree, view, _) = both_view((100.0, 100.0), (1000.0, 100.0));
        let t0 = Instant::now();
        press(&mut tree, view, 80.0, 100.0 - 2.0 - 4.0, t0);
        assert_eq!(at(&tree, view), (90.0, 0.0));
    }

    #[test]
    fn scroll_into_view_moves_each_axis_by_the_least_that_shows_the_node() {
        let (mut tree, view, content) = both_view((200.0, 100.0), (800.0, 400.0));
        let (k, mut s, p) = leaf(50.0, 20.0);
        s.position = taffy::prelude::Position::Absolute;
        s.inset = taffy::prelude::Rect {
            left: length(500.0),
            top: length(250.0),
            right: taffy::prelude::auto(),
            bottom: taffy::prelude::auto(),
        };
        let target = tree.insert(k, s, p);
        tree.add_child(content, target);
        layout(&mut tree, view, (200.0, 100.0));
        assert!(tree.scroll_into_view(target));
        // Its far edges (550, 270) end at the viewport's, short of the 12 px gutter the
        // other axis' thumb holds there (AC-SCB-15).
        assert_eq!(at(&tree, view), (362.0, 182.0));
        assert!(!tree.scroll_into_view(target), "already in view");
        // From past it, the near edges are the viewport's.
        tree.scroll_axis_by(view, ScrollAxis::Horizontal, 250.0);
        tree.scroll_axis_by(view, ScrollAxis::Vertical, 130.0);
        assert_eq!(at(&tree, view), (600.0, 300.0));
        assert!(tree.scroll_into_view(target));
        assert_eq!(at(&tree, view), (500.0, 250.0));
    }

    #[test]
    fn a_scroll_change_reports_both_offsets() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        assert!(tree.take_scroll_changes().is_empty());
        // Only the horizontal offset moves: still a change.
        wheel(&mut tree, view, ScrollDelta::Lines(-1.0, 0.0), (50.0, 50.0));
        let changes = tree.take_scroll_changes();
        assert_eq!(
            changes,
            vec![ScrollChange {
                view,
                old: 0.0,
                new: 0.0,
                x: 40.0,
                y: 0.0
            }]
        );
        wheel(&mut tree, view, ScrollDelta::Lines(0.0, -1.0), (50.0, 50.0));
        assert_eq!(
            tree.take_scroll_changes(),
            vec![ScrollChange {
                view,
                old: 0.0,
                new: 40.0,
                x: 40.0,
                y: 40.0
            }]
        );
        assert!(tree.take_scroll_changes().is_empty());
    }

    #[test]
    fn both_offsets_are_clamped_by_layout_and_a_one_axis_view_has_no_x() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let NodeKind::ScrollView(s) = &mut tree.get_mut(view).unwrap().kind else {
            unreachable!()
        };
        s.scroll.current = 5_000.0;
        s.scroll_x.current = 5_000.0;
        layout(&mut tree, view, (200.0, 100.0));
        assert_eq!(at(&tree, view), (600.0, 300.0));

        let (mut tree, view, _) = scrollable_view(false);
        let NodeKind::ScrollView(s) = &mut tree.get_mut(view).unwrap().kind else {
            unreachable!()
        };
        s.scroll_x.current = 30.0;
        layout(&mut tree, view, (100.0, 100.0));
        assert_eq!(
            at(&tree, view),
            (0.0, 0.0),
            "no horizontal range: layout puts it back"
        );
    }

    #[test]
    fn a_thumb_fades_to_hover_then_drag_opacity_over_100_ms_and_back() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let opacity = |tree: &Tree| state(tree, view).thumb_opacity(ScrollAxis::Vertical);
        assert!((opacity(&tree) - 0.70).abs() < 1e-9, "rest");
        // The other thumb has its own state.
        let other = |tree: &Tree| state(tree, view).thumb_opacity(ScrollAxis::Horizontal);

        move_to(&mut tree, view, 194.0, 18.0, t0);
        assert_eq!(tree.scrollbar_hover, Some((view, ScrollAxis::Vertical)));
        tree.tick_all(t0 + ms(50));
        let mid = opacity(&tree);
        assert!(mid > 0.70 && mid < 0.80, "mid-fade {mid}");
        tree.tick_all(t0 + ms(120));
        assert!((opacity(&tree) - 0.80).abs() < 1e-9, "hover");
        assert!((other(&tree) - 0.70).abs() < 1e-9);

        press(&mut tree, view, 194.0, 18.0, t0 + ms(200));
        tree.tick_all(t0 + ms(240));
        tree.tick_all(t0 + ms(400));
        assert!((opacity(&tree) - 1.0).abs() < 1e-9, "dragged");
        // Released with the pointer still over it: back to hover.
        release(&mut tree, view, 194.0, 18.0, t0 + ms(500));
        tree.tick_all(t0 + ms(700));
        assert!((opacity(&tree) - 0.80).abs() < 1e-9);
        // The pointer leaves its hit area: rest.
        move_to(&mut tree, view, 50.0, 50.0, t0 + ms(800));
        tree.tick_all(t0 + ms(1_000));
        assert!((opacity(&tree) - 0.70).abs() < 1e-9, "rest again");
        // A drag that ends away from the thumb rests too.
        press(&mut tree, view, 194.0, 18.0, t0 + ms(1_100));
        move_to(&mut tree, view, 50.0, 60.0, t0 + ms(1_150));
        release(&mut tree, view, 50.0, 60.0, t0 + ms(1_200));
        tree.tick_all(t0 + ms(1_400));
        assert!((opacity(&tree) - 0.70).abs() < 1e-9);
    }

    #[test]
    fn the_pointer_is_over_a_scrollbar_on_its_thumb_and_through_a_drag_of_it() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        move_to(&mut tree, view, 50.0, 50.0, t0);
        assert!(!tree.pointer_over_scrollbar(), "over the content");
        move_to(&mut tree, view, 194.0, 18.0, t0 + ms(10));
        assert!(tree.pointer_over_scrollbar(), "over the thumb");
        press(&mut tree, view, 194.0, 18.0, t0 + ms(20));
        move_to(&mut tree, view, 60.0, 60.0, t0 + ms(30));
        assert!(
            tree.pointer_over_scrollbar(),
            "a drag that has left the thumb is still the bar's"
        );
        release(&mut tree, view, 60.0, 60.0, t0 + ms(40));
        assert!(!tree.pointer_over_scrollbar(), "released away from it");
    }

    #[test]
    fn a_thumb_with_no_other_to_fade_keeps_the_ticker_busy_only_while_it_moves() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let t0 = Instant::now();
        move_to(&mut tree, view, 194.0, 18.0, t0);
        assert!(tree.tick_all(t0 + Duration::from_millis(10)).0, "fading");
        assert!(!tree.tick_all(t0 + Duration::from_millis(500)).0, "settled");
    }

    #[test]
    fn what_is_laid_out_in_the_view_stays_clear_of_the_gutter_of_an_overflowing_axis() {
        // Content as wide as the view (100%) and 400 tall: the vertical thumb takes 12 at the right.
        let mut state = ScrollViewState::new(false);
        state.set_orientation(ScrollOrientation::Both);
        let mut tree = Tree::new();
        let view = tree.insert(
            NodeKind::ScrollView(state),
            Style {
                size: Size {
                    width: length(100.0),
                    height: length(100.0),
                },
                ..Default::default()
            },
            paint(),
        );
        let content = tree.insert(
            NodeKind::Rect,
            Style {
                size: Size {
                    width: taffy::prelude::percent(1.0),
                    height: length(400.0),
                },
                ..Default::default()
            },
            paint(),
        );
        tree.add_child(view, content);
        layout(&mut tree, view, (100.0, 100.0));
        assert_eq!(tree.layout(content).size.width, 88.0);
        assert_eq!(tree.layout(content).size.height, 400.0);
        // The gutter goes with the overflow: shorter content gives it back.
        tree.get_mut(content).unwrap().layout_style.size.height = length(80.0);
        let style = tree.get(content).unwrap().layout_style.clone();
        tree.set_layout_style(content, style);
        layout(&mut tree, view, (100.0, 100.0));
        layout(&mut tree, view, (100.0, 100.0));
        assert_eq!(tree.layout(content).size.width, 100.0);
    }

    #[test]
    fn a_one_axis_view_reserves_no_gutter_and_keeps_its_old_hit_area() {
        let (tree, view, content) = scrollable_view(false);
        assert_eq!(tree.layout(content).size.width, 100.0);
        assert_eq!(tree.get(view).unwrap().layout_style.scrollbar_width, 0.0);
        let thumb = thumbs(&tree, view).0.unwrap();
        assert_eq!(thumb.thumb, Rect::new(94.0, 2.0, 98.0, 34.0));
        // 6 px of slop on every side of the thumb, along it too.
        assert_eq!(thumb.hit, Rect::new(88.0, -4.0, 104.0, 40.0));
        assert!(tree.scroll_thumbs(view).unwrap()[1].is_none());
    }

    #[test]
    fn a_fling_coasts_on_each_axis_of_a_both_view() {
        let (mut tree, view, _) = both_view((200.0, 100.0), (800.0, 400.0));
        let t0 = Instant::now();
        // A finger moving up and left scrolls toward the end on both axes.
        assert!(tree.fling_scroll(view, peniko::kurbo::Vec2::new(-1_500.0, -1_500.0), t0));
        tree.tick_all(t0 + Duration::from_secs(5));
        let (x, y) = at(&tree, view);
        assert!(x > 0.0 && y > 0.0, "{x} {y}");
    }

    #[test]
    fn the_thumbs_are_paint_and_add_nothing_to_the_accessibility_tree() {
        let (tree, view, content) = both_view((200.0, 100.0), (800.0, 400.0));
        assert!(
            tree.scroll_thumbs(view)
                .unwrap()
                .iter()
                .all(Option::is_some)
        );
        let update = tree.build_access_update(view);
        let ids: Vec<_> = update.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids.len(), 2, "the view and its content, no thumb node");
        assert!(ids.contains(&to_access_id(view)) && ids.contains(&to_access_id(content)));
    }
}

/// P1: every aspect of the scrollbar and the scroll feel is a property of a scroll view
/// and of a virtual list, with the spec as the default.
mod scrollbar_hooks {
    use super::*;
    use crate::easing::Easing;
    use crate::input::{Modifiers, ScrollDelta};
    use crate::scrollbar::{ScrollAxis, ScrollOrientation, Scroller};
    use crate::scrollbar_props::{Prop, Value};
    use peniko::kurbo::Rect;

    fn paint() -> PaintProperties {
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0)
    }

    fn layout(tree: &mut Tree, root: NodeId, size: (f32, f32)) {
        for _ in 0..2 {
            tree.compute_layout(
                root,
                Size {
                    width: AvailableSpace::Definite(size.0),
                    height: AvailableSpace::Definite(size.1),
                },
            );
        }
    }

    type Settings<'a> = &'a [(Prop, Value)];

    fn choice(prop: Prop, name: &str) -> (Prop, Value) {
        let index = prop
            .choices()
            .unwrap()
            .iter()
            .position(|n| *n == name)
            .unwrap();
        (prop, Value::Choice(index as u8))
    }

    fn num(prop: Prop, n: f64) -> (Prop, Value) {
        (prop, Value::Number(n))
    }

    fn apply(scroller: &mut dyn Scroller, settings: Settings<'_>) {
        for (prop, value) in settings {
            assert!(
                scroller.bar_mut().settings.set(*prop, Some(*value)),
                "{prop:?}"
            );
        }
    }

    /// A scroll view of `orientation`, `view` over a box of `content`, laid out.
    fn view_of(
        orientation: ScrollOrientation,
        view: (f32, f32),
        content: (f32, f32),
        settings: Settings<'_>,
    ) -> (Tree, NodeId, NodeId) {
        let mut state = ScrollViewState::new(false);
        state.set_orientation(orientation);
        apply(&mut state, settings);
        let mut tree = Tree::new();
        let id = tree.insert(
            NodeKind::ScrollView(state),
            Style {
                size: Size {
                    width: length(view.0),
                    height: length(view.1),
                },
                ..Default::default()
            },
            paint(),
        );
        let (k, s, p) = leaf(content.0, content.1);
        let child = tree.insert(k, s, p);
        tree.add_child(id, child);
        layout(&mut tree, id, view);
        (tree, id, child)
    }

    fn both(settings: Settings<'_>) -> (Tree, NodeId, NodeId) {
        view_of(
            ScrollOrientation::Both,
            (200.0, 100.0),
            (800.0, 400.0),
            settings,
        )
    }

    /// A list of 20 rows of 20 over a viewport of 200 by 100: 400 of content.
    fn list(settings: Settings<'_>) -> (Tree, NodeId) {
        let mut state = VirtualListState::new(20, ItemExtent::Fixed(20.0));
        apply(&mut state, settings);
        let mut tree = Tree::new();
        let id = tree.insert(
            NodeKind::VirtualList(state),
            Style {
                size: Size {
                    width: length(200.0),
                    height: length(100.0),
                },
                ..Default::default()
            },
            paint(),
        );
        layout(&mut tree, id, (200.0, 100.0));
        (tree, id)
    }

    fn state(tree: &Tree, view: NodeId) -> &dyn Scroller {
        tree.get(view).unwrap().kind.scroller().unwrap()
    }

    fn offsets(tree: &Tree, view: NodeId) -> (f64, f64) {
        state(tree, view).scroll_offsets()
    }

    fn thumbs(tree: &Tree, view: NodeId) -> [Option<crate::Thumb>; 2] {
        tree.scroll_thumbs(view).unwrap()
    }

    fn press(tree: &mut Tree, root: NodeId, x: f64, y: f64, now: Instant) {
        tree.dispatch(
            root,
            InputEvent::PointerPressed {
                position: Point::new(x, y),
                button: PointerButton::Primary,
            },
            now,
        );
    }

    fn release(tree: &mut Tree, root: NodeId, x: f64, y: f64, now: Instant) {
        tree.dispatch(
            root,
            InputEvent::PointerReleased {
                position: Point::new(x, y),
                button: PointerButton::Primary,
            },
            now,
        );
    }

    fn move_to(tree: &mut Tree, root: NodeId, x: f64, y: f64, now: Instant) {
        tree.dispatch(
            root,
            InputEvent::PointerMoved {
                position: Point::new(x, y),
            },
            now,
        );
    }

    fn wheel(tree: &mut Tree, root: NodeId, lines: (f64, f64), now: Instant) {
        tree.dispatch(
            root,
            InputEvent::Scroll {
                delta: ScrollDelta::Lines(lines.0, lines.1),
                position: Point::new(20.0, 20.0),
            },
            now,
        );
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn every_default_is_the_spec_for_a_both_view_and_the_legacy_bar_for_the_rest() {
        let spec = ScrollViewState::new(false);
        let mut both = ScrollViewState::new(false);
        both.set_orientation(ScrollOrientation::Both);
        let list = VirtualListState::new(1, ItemExtent::Fixed(1.0));
        let m = both.metrics();
        assert_eq!((m.radius, m.track_opacity), (4.0, 1.0));
        assert_eq!(m.edges, [crate::Edge::Far; 2]);
        assert_eq!(m.show, crate::Show::Overflow);
        assert_eq!(
            (m.hide_delay_ms, m.fade_in_ms, m.fade_out_ms),
            (1000.0, 100.0, 100.0)
        );
        assert_eq!(m.hover_delay_ms, 0.0);
        assert_eq!(m.fade_easing, Easing::from_name("standard").unwrap());
        assert!(m.gutter_reserve);
        assert_eq!((m.arrows, m.arrow_step), (crate::Arrows::None, 40.0));
        assert_eq!(m.lane_click, crate::LaneClick::Page);
        assert_eq!(
            (m.wheel_notch, m.key_line, m.page_fraction),
            (40.0, 40.0, 0.9)
        );
        assert_eq!(
            (m.smooth_ms, m.page_delay_ms, m.page_repeat_ms),
            (0.0, 400.0, 100.0)
        );
        assert_eq!(m.scroll_easing, Easing::from_name("standard").unwrap());
        // The one-axis view and the list keep their bar: a 2 px radius, no lane click.
        for m in [spec.metrics(), list.metrics()] {
            assert_eq!((m.radius, m.thickness, m.hit), (2.0, 4.0, 16.0));
            assert_eq!(m.lane_click, crate::LaneClick::None);
            assert_eq!(m.opacity_rest, 1.0);
        }
        // A page is the whole viewport for a one-axis view (it always was), nine tenths elsewhere.
        assert_eq!(spec.metrics().page_fraction, 1.0);
        assert_eq!(list.metrics().page_fraction, 0.9);
    }

    #[test]
    fn a_vertical_bar_on_the_left_leaves_the_corner_at_the_start_of_the_horizontal_lane() {
        let (tree, view, _) = both(&[choice(Prop::SideV, "start")]);
        let [v, h] = thumbs(&tree, view);
        let (v, h) = (v.unwrap(), h.unwrap());
        assert_eq!(v.thumb, Rect::new(2.0, 2.0, 10.0, 34.0));
        assert_eq!(v.hit, Rect::new(0.0, 2.0, 12.0, 34.0));
        assert_eq!(v.lane, Rect::new(0.0, 2.0, 12.0, 86.0));
        // The horizontal lane starts after the corner and runs to the far edge.
        assert_eq!(h.lane, Rect::new(14.0, 88.0, 198.0, 100.0));
        // (The content is 12 wider, for the gutter at its start: 184 * 200 / 812.)
        assert_eq!(
            h.thumb,
            Rect::new(14.0, 90.0, 14.0 + 184.0 * 200.0 / 812.0, 98.0)
        );
        // `left` is the same edge, said physically.
        let (other, view, _) = both(&[choice(Prop::SideV, "left")]);
        assert_eq!(thumbs(&other, view)[0].unwrap().thumb, v.thumb);
    }

    #[test]
    fn a_horizontal_bar_on_top_leaves_the_corner_at_the_start_of_the_vertical_lane() {
        let (tree, view, _) = both(&[choice(Prop::SideH, "start")]);
        let [v, h] = thumbs(&tree, view);
        let (v, h) = (v.unwrap(), h.unwrap());
        assert_eq!(h.thumb, Rect::new(2.0, 2.0, 48.0, 10.0));
        assert_eq!(h.lane, Rect::new(2.0, 0.0, 186.0, 12.0));
        assert_eq!(v.lane, Rect::new(188.0, 14.0, 200.0, 98.0));
        assert_eq!(v.thumb, Rect::new(190.0, 14.0, 198.0, 46.0));
        let (other, view, _) = both(&[choice(Prop::SideH, "top")]);
        assert_eq!(thumbs(&other, view)[1].unwrap().thumb, h.thumb);
        // `bottom` and `end` are the default edge.
        let (other, view, _) = both(&[choice(Prop::SideH, "bottom")]);
        assert_eq!(
            thumbs(&other, view)[1].unwrap().thumb,
            Rect::new(2.0, 90.0, 48.0, 98.0)
        );
    }

    #[test]
    fn a_bar_on_the_near_edge_has_its_gutter_there_and_the_content_starts_in() {
        let (tree, view, content) = both(&[choice(Prop::SideV, "start")]);
        assert_eq!(tree.layout(content).location.x, 12.0);
        assert_eq!(tree.layout(content).location.y, 0.0);
        // The content as wide as it is plus the gutter at its start: 612 of range.
        assert_eq!(
            tree.max_scroll_axis(view, ScrollAxis::Horizontal),
            Some(612.0)
        );
        let (tree, view, content) = both(&[]);
        assert_eq!(tree.layout(content).location.x, 0.0);
        assert_eq!(
            tree.max_scroll_axis(view, ScrollAxis::Horizontal),
            Some(600.0)
        );
    }

    #[test]
    fn without_a_reserved_gutter_the_thumb_overlays_the_content() {
        let (tree, view, _) = both(&[(Prop::GutterReserve, Value::Flag(false))]);
        assert_eq!(tree.get(view).unwrap().layout_style.scrollbar_width, 0.0);
        let (tree, view, _) = both(&[]);
        assert_eq!(tree.get(view).unwrap().layout_style.scrollbar_width, 12.0);
        // A bar that never shows reserves nothing either.
        let (tree, view, _) = both(&[choice(Prop::Show, "never")]);
        assert_eq!(tree.get(view).unwrap().layout_style.scrollbar_width, 0.0);
    }

    #[test]
    fn the_show_policy_decides_when_a_bar_exists_and_a_hidden_one_still_scrolls() {
        let (mut tree, view, _) = both(&[choice(Prop::Show, "never")]);
        assert!(thumbs(&tree, view).iter().all(Option::is_none));
        wheel(&mut tree, view, (0.0, -1.0), Instant::now());
        assert_eq!(
            offsets(&tree, view),
            (0.0, 40.0),
            "never hides the bar, not the scroll"
        );
        // No overflow: no bar by default...
        let fits = |settings| {
            view_of(
                ScrollOrientation::Both,
                (200.0, 100.0),
                (100.0, 50.0),
                settings,
            )
        };
        let (tree, view, _) = fits(&[]);
        assert!(thumbs(&tree, view).iter().all(Option::is_none));
        // ...and `always` shows a thumb as long as its lane, which has nothing to travel.
        let (tree, view, _) = fits(&[choice(Prop::Show, "always")]);
        let [v, h] = thumbs(&tree, view);
        let (v, h) = (v.unwrap(), h.unwrap());
        assert_eq!((v.length, h.length), (v.track, h.track));
        assert_eq!((v.max_scroll, v.travel()), (0.0, 0.0));
        assert_eq!(v.thumb, Rect::new(190.0, 2.0, 198.0, 86.0));
    }

    #[test]
    fn auto_hide_fades_the_bar_out_after_the_delay_and_back_in_on_scroll_and_hover() {
        let (mut tree, view, _) = both(&[choice(Prop::Show, "auto_hide")]);
        let shown = |tree: &Tree| state(tree, view).bar().shown.current;
        let t0 = Instant::now();
        assert!(
            tree.tick_all(t0).0,
            "waiting out the delay keeps the loop ticking"
        );
        assert_eq!(shown(&tree), 1.0);
        tree.tick_all(t0 + ms(900));
        assert_eq!(shown(&tree), 1.0, "not yet");
        // The delay passed: the fade out takes the default 100 ms.
        tree.tick_all(t0 + ms(1_010));
        tree.tick_all(t0 + ms(1_060));
        let mid = shown(&tree);
        assert!(mid > 0.0 && mid < 1.0, "{mid}");
        assert!(!tree.tick_all(t0 + ms(1_200)).0, "hidden and idle");
        assert_eq!(shown(&tree), 0.0);
        // The geometry is still there to hover or grab.
        assert!(thumbs(&tree, view)[0].is_some());
        // A scroll shows it again.
        tree.scroll_axis_by(view, ScrollAxis::Vertical, 10.0);
        tree.tick_all(t0 + ms(2_000));
        tree.tick_all(t0 + ms(2_200));
        assert_eq!(shown(&tree), 1.0);
        // It hides again, unless the pointer is on it.
        move_to(&mut tree, view, 194.0, 18.0, t0 + ms(2_300));
        tree.tick_all(t0 + ms(2_300));
        tree.tick_all(t0 + ms(3_900));
        assert_eq!(shown(&tree), 1.0, "hovered");
        move_to(&mut tree, view, 50.0, 50.0, t0 + ms(4_000));
        tree.tick_all(t0 + ms(4_000));
        tree.tick_all(t0 + ms(5_100));
        tree.tick_all(t0 + ms(5_300));
        assert_eq!(shown(&tree), 0.0);
    }

    #[test]
    fn a_held_lane_press_stops_paging_when_the_pointer_leaves_the_window() {
        let (mut tree, view, _) = both(&[]);
        let t0 = Instant::now();
        press(&mut tree, view, 194.0, 80.0, t0);
        let before = offsets(&tree, view).1;
        assert!(before > 0.0, "the first page");
        tree.dispatch(view, InputEvent::PointerLeft, t0 + ms(10));
        tree.tick_all(t0 + ms(2_000));
        assert_eq!(
            offsets(&tree, view).1,
            before,
            "no repeat with the pointer gone"
        );
    }

    #[test]
    fn an_auto_hide_bar_under_the_pointer_lets_the_loop_sleep_and_hides_after_it_leaves() {
        let (mut tree, view, _) = both(&[choice(Prop::Show, "auto_hide")]);
        let t0 = Instant::now();
        tree.tick_all(t0);
        move_to(&mut tree, view, 194.0, 18.0, t0 + ms(10));
        tree.tick_all(t0 + ms(10));
        tree.tick_all(t0 + ms(300));
        assert!(
            !tree.tick_all(t0 + ms(2_000)).0,
            "hovered and settled: nothing to wait for, the loop may sleep"
        );
        assert_eq!(state(&tree, view).bar().shown.current, 1.0);
        move_to(&mut tree, view, 50.0, 50.0, t0 + ms(3_000));
        assert!(tree.tick_all(t0 + ms(3_000)).0, "the hide delay is running");
        tree.tick_all(t0 + ms(3_900));
        assert_eq!(state(&tree, view).bar().shown.current, 1.0, "not yet");
        tree.tick_all(t0 + ms(4_010));
        tree.tick_all(t0 + ms(4_200));
        assert_eq!(state(&tree, view).bar().shown.current, 0.0);
        assert!(!tree.tick_all(t0 + ms(4_300)).0);
    }

    #[test]
    fn a_fade_takes_its_own_durations_and_hover_waits_its_delay() {
        let (mut tree, view, _) = both(&[
            num(Prop::FadeIn, 200.0),
            num(Prop::FadeOut, 50.0),
            num(Prop::HoverDelay, 300.0),
            (Prop::FadeEasing, Value::Easing(Easing::Linear)),
        ]);
        let t0 = Instant::now();
        let level = |tree: &Tree| state(tree, view).bar().level[0].current;
        move_to(&mut tree, view, 194.0, 18.0, t0);
        tree.tick_all(t0 + ms(100));
        assert_eq!(level(&tree), 0.0, "still waiting out the 300 ms");
        assert!(
            tree.tick_all(t0 + ms(200)).0,
            "the wait keeps the loop ticking"
        );
        tree.tick_all(t0 + ms(300));
        tree.tick_all(t0 + ms(400));
        // Linear over 200 ms from 300: halfway at 400.
        assert!((level(&tree) - 0.5).abs() < 1e-9, "{}", level(&tree));
        tree.tick_all(t0 + ms(600));
        assert_eq!(level(&tree), 1.0);
        move_to(&mut tree, view, 50.0, 50.0, t0 + ms(700));
        tree.tick_all(t0 + ms(725));
        assert!(
            (level(&tree) - 0.5).abs() < 1e-9,
            "50 ms out: {}",
            level(&tree)
        );
        tree.tick_all(t0 + ms(800));
        assert_eq!(level(&tree), 0.0);
    }

    #[test]
    fn the_thumb_has_a_color_per_state_and_the_rest_follow_the_fill() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let green = Color::from_rgba8(0, 255, 0, 255);
        let blue = Color::from_rgba8(0, 0, 255, 255);
        let (mut tree, view, _) = both(&[
            (Prop::Fill, Value::Color(red)),
            (Prop::FillHover, Value::Color(green)),
            (Prop::FillDrag, Value::Color(blue)),
        ]);
        let color = |tree: &Tree, level: f64| {
            let s = state(tree, view);
            let (m, bar) = (s.metrics(), s.bar());
            let _ = level;
            bar.thumb_color(&m, ScrollAxis::Vertical, Color::WHITE)
        };
        let rgba = |c: Color| c.to_rgba8().to_u8_array();
        assert_eq!(rgba(color(&tree, 0.0)), [255, 0, 0, 179]);
        let set_level = |tree: &mut Tree, level: f64| {
            let NodeKind::ScrollView(s) = &mut tree.get_mut(view).unwrap().kind else {
                unreachable!()
            };
            s.bar.level[0].current = level;
        };
        set_level(&mut tree, 1.0);
        assert_eq!(rgba(color(&tree, 1.0)), [0, 255, 0, 204]);
        set_level(&mut tree, 2.0);
        assert_eq!(rgba(color(&tree, 2.0)), [0, 0, 255, 255]);
        // Only a fill set: hover and drag keep it, at their opacities.
        let (mut tree, view, _) = both(&[(Prop::Fill, Value::Color(red))]);
        let NodeKind::ScrollView(s) = &mut tree.get_mut(view).unwrap().kind else {
            unreachable!()
        };
        s.bar.level[0].current = 1.0;
        assert_eq!(rgba(color(&tree, 1.0)), [255, 0, 0, 204]);
        // The track is none until a fill is set, then at its opacity.
        let s = state(&tree, view);
        assert!(s.bar().track_color(&s.metrics()).is_none());
        let (tree, view, _) = both(&[
            (Prop::TrackFill, Value::Color(green)),
            num(Prop::TrackOpacity, 0.5),
        ]);
        let s = state(&tree, view);
        assert_eq!(
            rgba(s.bar().track_color(&s.metrics()).unwrap()),
            [0, 255, 0, 128]
        );
    }

    #[test]
    fn arrows_shorten_the_lane_and_a_held_press_on_one_scrolls_a_step_at_a_time() {
        let (mut tree, view, _) = both(&[choice(Prop::Arrows, "both")]);
        let v = thumbs(&tree, view)[0].unwrap();
        // 100 - 2*2 - 12 (corner) - 2*8 (arrows) = 68; the thumb is the 32 minimum.
        assert_eq!(v.lane, Rect::new(188.0, 10.0, 200.0, 78.0));
        assert_eq!(v.thumb, Rect::new(190.0, 10.0, 198.0, 42.0));
        let [start, end] = v.arrows.unwrap();
        assert_eq!(start.rect, Rect::new(190.0, 2.0, 198.0, 10.0));
        assert_eq!(end.rect, Rect::new(190.0, 78.0, 198.0, 86.0));
        assert_eq!(end.hit, Rect::new(188.0, 78.0, 200.0, 86.0));
        let t0 = Instant::now();
        press(&mut tree, view, 194.0, 80.0, t0);
        assert_eq!(
            offsets(&tree, view),
            (0.0, 40.0),
            "a step: scrollbar_arrow_step"
        );
        assert_eq!(tree.dragging, None);
        // Held: again after 400 ms, then every 100.
        tree.tick_all(t0 + ms(450));
        assert_eq!(offsets(&tree, view).1, 80.0);
        tree.tick_all(t0 + ms(650));
        assert_eq!(offsets(&tree, view).1, 160.0);
        release(&mut tree, view, 194.0, 80.0, t0 + ms(700));
        tree.tick_all(t0 + ms(900));
        assert_eq!(offsets(&tree, view).1, 160.0);
        press(&mut tree, view, 194.0, 5.0, t0 + ms(1_000));
        assert_eq!(offsets(&tree, view).1, 120.0);
    }

    #[test]
    fn a_step_and_the_arrows_take_their_own_numbers() {
        let (mut tree, view, _) = both(&[
            choice(Prop::Arrows, "both"),
            num(Prop::ArrowStep, 15.0),
            num(Prop::PageRepeatDelay, 50.0),
            num(Prop::PageRepeat, 10.0),
        ]);
        let t0 = Instant::now();
        press(&mut tree, view, 194.0, 80.0, t0);
        assert_eq!(offsets(&tree, view).1, 15.0);
        tree.tick_all(t0 + ms(80));
        // Owed at 50, 60, 70, 80.
        assert_eq!(offsets(&tree, view).1, 75.0);
    }

    #[test]
    fn a_lane_click_pages_by_default_and_jumps_when_asked() {
        let t0 = Instant::now();
        let (mut tree, view, _) = both(&[]);
        press(&mut tree, view, 194.0, 70.0, t0);
        assert_eq!(offsets(&tree, view).1, 90.0, "a page: 90 percent of 100");
        assert_eq!(tree.dragging, None);

        // Jump: the thumb's middle goes to the press (44 - 16 - 2 = 26 of 52 of travel).
        let (mut tree, view, _) = both(&[choice(Prop::LaneClick, "jump")]);
        press(&mut tree, view, 194.0, 44.0, t0);
        assert_eq!(offsets(&tree, view).1, 150.0);
        assert_eq!(tree.dragging, Some(view), "and carries on as a drag");
        move_to(&mut tree, view, 194.0, 44.0 + 13.0, t0);
        assert_eq!(offsets(&tree, view).1, 150.0 + 13.0 * 300.0 / 52.0);
        release(&mut tree, view, 194.0, 57.0, t0);
        // Before the first and past the last: the ends.
        let (mut tree, view, _) = both(&[choice(Prop::LaneClick, "jump")]);
        press(&mut tree, view, 194.0, 85.0, t0);
        assert_eq!(offsets(&tree, view).1, 300.0);

        // None: the press goes to what is under the lane.
        let (mut tree, view, _) = both(&[choice(Prop::LaneClick, "none")]);
        press(&mut tree, view, 194.0, 70.0, t0);
        assert_eq!(offsets(&tree, view).1, 0.0);
    }

    #[test]
    fn a_one_axis_view_has_no_lane_click_until_it_is_asked_for() {
        let t0 = Instant::now();
        let one = |settings| {
            view_of(
                ScrollOrientation::Vertical,
                (100.0, 100.0),
                (100.0, 400.0),
                settings,
            )
        };
        let (mut tree, view, _) = one(&[]);
        press(&mut tree, view, 96.0, 70.0, t0);
        assert_eq!(offsets(&tree, view).1, 0.0);
        // Asked for, it pages by its own page: the whole viewport.
        let (mut tree, view, _) = one(&[choice(Prop::LaneClick, "page")]);
        press(&mut tree, view, 96.0, 70.0, t0);
        assert_eq!(offsets(&tree, view).1, 100.0);
    }

    #[test]
    fn the_feel_properties_set_the_wheel_the_keys_and_the_page_of_a_view_and_of_a_list() {
        let feel = [
            num(Prop::WheelNotch, 10.0),
            num(Prop::KeyLine, 25.0),
            num(Prop::PageFraction, 0.5),
        ];
        let t0 = Instant::now();
        let (mut tree, view, _) = both(&feel);
        wheel(&mut tree, view, (0.0, -1.0), t0);
        assert_eq!(offsets(&tree, view), (0.0, 10.0));
        tree.scroll_by_key(view, Key::ArrowDown);
        assert_eq!(offsets(&tree, view).1, 35.0);
        tree.scroll_by_key(view, Key::PageDown);
        assert_eq!(offsets(&tree, view).1, 85.0);

        let (mut tree, list) = list(&feel);
        wheel(&mut tree, list, (0.0, -1.0), t0);
        assert_eq!(offsets(&tree, list), (0.0, 10.0));
        tree.scroll_by_key(list, Key::ArrowDown);
        assert_eq!(offsets(&tree, list).1, 35.0);
        tree.scroll_by_key(list, Key::PageDown);
        assert_eq!(offsets(&tree, list).1, 85.0);
        // Shift moves a page along on a `both` view, by the same fraction.
        let (mut tree, view, _) = both(&feel);
        tree.set_held_modifiers(Modifiers {
            shift: true,
            ..Default::default()
        });
        tree.scroll_by_key(view, Key::PageDown);
        assert_eq!(offsets(&tree, view), (100.0, 0.0));
    }

    #[test]
    fn smooth_scrolling_eases_the_wheel_and_the_keys_and_notches_add_up() {
        let t0 = Instant::now();
        let (mut tree, view, _) = both(&[
            num(Prop::ScrollSmooth, 200.0),
            (Prop::ScrollEasing, Value::Easing(Easing::Linear)),
        ]);
        wheel(&mut tree, view, (0.0, -1.0), t0);
        assert_eq!(offsets(&tree, view).1, 0.0, "not at once");
        tree.tick_all(t0 + ms(100));
        assert!((offsets(&tree, view).1 - 20.0).abs() < 1e-9);
        // A second notch goes on from where the first was heading.
        wheel(&mut tree, view, (0.0, -1.0), t0 + ms(100));
        tree.tick_all(t0 + ms(400));
        assert_eq!(offsets(&tree, view).1, 80.0);
        // A key eases too (from the tree's own clock).
        tree.scroll_by_key(view, Key::ArrowDown);
        assert_eq!(offsets(&tree, view).1, 80.0);
        tree.tick_all(t0 + ms(500));
        assert!((offsets(&tree, view).1 - 100.0).abs() < 1e-9);
        tree.tick_all(t0 + ms(700));
        assert_eq!(offsets(&tree, view).1, 120.0);
        // A list the same.
        let (mut tree, list) = list(&[num(Prop::ScrollSmooth, 100.0)]);
        wheel(&mut tree, list, (0.0, -1.0), t0);
        assert_eq!(offsets(&tree, list).1, 0.0);
        tree.tick_all(t0 + ms(150));
        assert_eq!(offsets(&tree, list).1, 40.0);
    }

    #[test]
    fn reduced_motion_collapses_the_fades_the_smooth_scroll_and_the_snap_settle() {
        let t0 = Instant::now();
        assert!(!Tree::new().reduced_motion());
        let mut tree = Tree::new();
        tree.set_os_reduced_motion(true);
        assert!(tree.reduced_motion());
        tree.set_reduced_motion_override(Some(false));
        assert!(!tree.reduced_motion(), "the window's own say wins");
        tree.set_reduced_motion_override(None);
        assert!(tree.reduced_motion());
        tree.set_os_reduced_motion(false);
        // The OS says so by event.
        let root = tree.insert(NodeKind::Rect, Style::default(), paint());
        tree.dispatch(root, InputEvent::ReducedMotionChanged { reduced: true }, t0);
        assert!(tree.reduced_motion());

        let (mut tree, view, _) = both(&[num(Prop::ScrollSmooth, 200.0)]);
        tree.set_reduced_motion_override(Some(true));
        wheel(&mut tree, view, (0.0, -1.0), t0);
        assert_eq!(offsets(&tree, view).1, 40.0, "at once");
        // The hover emphasis takes no time either.
        move_to(&mut tree, view, 194.0, 18.0, t0);
        assert_eq!(state(&tree, view).bar().level[0].current, 1.0);
        // And an auto-hide fade out.
        let (mut tree, view, _) = both(&[choice(Prop::Show, "auto_hide")]);
        tree.set_reduced_motion_override(Some(true));
        tree.tick_all(t0);
        tree.tick_all(t0 + ms(1_001));
        assert_eq!(state(&tree, view).bar().shown.current, 0.0);
    }

    #[test]
    fn a_virtual_list_has_the_same_thumbs_as_a_scroll_view_of_the_same_extents() {
        let settings: &[(Prop, Value)] = &[
            num(Prop::Width, 10.0),
            num(Prop::Margin, 3.0),
            choice(Prop::SideV, "start"),
            choice(Prop::Arrows, "both"),
            num(Prop::MinLength, 20.0),
        ];
        for settings in [&[][..], settings] {
            let (tree, list) = list(settings);
            let (other, view, _) = view_of(
                ScrollOrientation::Vertical,
                (200.0, 100.0),
                (200.0, 400.0),
                settings,
            );
            assert_eq!(thumbs(&tree, list), thumbs(&other, view));
        }
        // By default that is the legacy bar: 4 wide, 6 of slop.
        let (tree, list) = list(&[]);
        let v = thumbs(&tree, list)[0].unwrap();
        assert_eq!(v.thumb, Rect::new(194.0, 2.0, 198.0, 34.0));
        assert_eq!(v.hit, Rect::new(188.0, -4.0, 204.0, 40.0));
    }

    #[test]
    fn a_virtual_list_takes_every_scrollbar_property_hover_lane_arrows_and_drag() {
        let t0 = Instant::now();
        let (mut tree, list) = list(&[
            num(Prop::OpacityHover, 0.5),
            num(Prop::OpacityDrag, 0.25),
            choice(Prop::LaneClick, "page"),
            choice(Prop::Arrows, "both"),
        ]);
        let opacity = |tree: &Tree| {
            let s = state(tree, list);
            s.metrics().opacity(s.bar().level[0].current)
        };
        // Arrows: 100 - 2*2 - 2*4 = 88 lane; the thumb 88*100/400 = 22 -> the 32 minimum.
        let v = thumbs(&tree, list)[0].unwrap();
        assert_eq!(v.thumb, Rect::new(194.0, 6.0, 198.0, 38.0));
        move_to(&mut tree, list, 196.0, 20.0, t0);
        tree.tick_all(t0 + ms(200));
        assert_eq!(opacity(&tree), 0.5);
        press(&mut tree, list, 196.0, 20.0, t0 + ms(300));
        tree.tick_all(t0 + ms(500));
        assert_eq!(opacity(&tree), 0.25);
        move_to(&mut tree, list, 196.0, 20.0 + 26.0, t0 + ms(600));
        // 26 of the 56 of travel over the 300 of range.
        assert!((offsets(&tree, list).1 - 26.0 * 300.0 / 56.0).abs() < 1e-9);
        release(&mut tree, list, 196.0, 46.0, t0 + ms(700));
        // The lane pages, the arrow steps.
        let (mut tree, list) = {
            let (t, l) = list_with_page();
            (t, l)
        };
        press(&mut tree, list, 196.0, 80.0, t0);
        assert_eq!(offsets(&tree, list).1, 90.0);
        release(&mut tree, list, 196.0, 80.0, t0);
        press(&mut tree, list, 196.0, 96.0, t0);
        assert_eq!(
            offsets(&tree, list).1,
            130.0,
            "an arrow: scrollbar_arrow_step"
        );
    }

    fn list_with_page() -> (Tree, NodeId) {
        list(&[
            choice(Prop::LaneClick, "page"),
            choice(Prop::Arrows, "both"),
        ])
    }

    #[test]
    fn what_a_property_reads_is_the_value_in_force() {
        let (tree, view, _) = both(&[num(Prop::Radius, 1.5), choice(Prop::Show, "always")]);
        let s = state(&tree, view);
        let get = |prop| s.bar().get(prop, s.defaults());
        assert_eq!(get(Prop::Radius), Some(Value::Number(1.5)));
        assert_eq!(get(Prop::Width), Some(Value::Number(8.0)));
        assert_eq!(get(Prop::Show), Some(Value::Choice(1)));
        assert_eq!(get(Prop::SideV), Some(Value::Choice(0)), "end, the default");
        assert_eq!(get(Prop::Fill), None, "a color reads what was set");
        assert_eq!(
            get(Prop::FadeEasing),
            Some(Value::Easing(Easing::from_name("standard").unwrap()))
        );
    }
}

/// 0.6.11 (UXREQ-003, UXREQ-004): set size and position, mixed, orientation, modal, live defaults.
mod access_sets_0_6_11 {
    use super::*;
    use crate::access::{AccessNodeData, Orientation, Role, Toggled};

    fn built(tree: &Tree, root: NodeId) -> accesskit::TreeUpdate {
        tree.build_access_update(root)
    }

    fn node(update: &accesskit::TreeUpdate, id: NodeId) -> &accesskit::Node {
        let want = to_access_id(id);
        &update
            .nodes
            .iter()
            .find(|(c, _)| *c == want)
            .expect("node in update")
            .1
    }

    /// A list of `count` items with rows `first..first + 3` built, and its root.
    fn list_with_rows(count: usize, first: usize) -> (Tree, NodeId, Vec<NodeId>) {
        let mut tree = Tree::new();
        let list = tree.insert(
            NodeKind::VirtualList(VirtualListState::new(count, ItemExtent::Fixed(10.0))),
            Style {
                size: Size {
                    width: length(50.0),
                    height: length(30.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let rows = (first..first + 3)
            .map(|idx| {
                let (k, s, p) = leaf(1.0, 1.0);
                let row = tree.insert(k, s, p);
                assert!(tree.virtual_list_adopt(list, idx, row));
                row
            })
            .collect();
        tree.compute_layout(
            list,
            Size {
                width: AvailableSpace::Definite(50.0),
                height: AvailableSpace::Definite(30.0),
            },
        );
        (tree, list, rows)
    }

    #[test]
    fn virtual_list_rows_get_their_position_and_the_list_the_item_count() {
        let (tree, list, rows) = list_with_rows(100_000, 500);
        let update = built(&tree, list);
        for (i, row) in rows.iter().enumerate() {
            let n = node(&update, *row);
            // AccessKit's position is zero-based: the row's index; a reader says 501.
            assert_eq!(n.position_in_set(), Some(500 + i));
            assert_eq!(n.size_of_set(), None, "the size is the container's");
        }
        let list_node = node(&update, list);
        assert_eq!(
            list_node.size_of_set(),
            Some(100_000),
            "unbuilt rows count too"
        );
        assert_eq!(
            list_node.position_in_set(),
            None,
            "the list itself is not a row"
        );
    }

    #[test]
    fn an_explicit_value_wins_over_the_derived_one() {
        let (mut tree, list, rows) = list_with_rows(50, 0);
        let mut access = AccessNodeData::new(Role::ListItem);
        access.pos_in_set = Some(7);
        tree.set_access(rows[1], access);
        let mut access = AccessNodeData::new(Role::ListBox);
        access.set_size = Some(9);
        tree.set_access(list, access);
        let update = built(&tree, list);
        assert_eq!(
            node(&update, rows[1]).position_in_set(),
            Some(6),
            "1-based 7"
        );
        assert_eq!(node(&update, rows[2]).position_in_set(), Some(2));
        assert_eq!(node(&update, list).size_of_set(), Some(9));
    }

    #[test]
    fn a_plain_node_has_no_set_unless_given_one() {
        let mut tree = Tree::new();
        let (k, s, p) = leaf(10.0, 10.0);
        let root = tree.insert(k, s, p);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(10.0),
                height: AvailableSpace::Definite(10.0),
            },
        );
        let update = built(&tree, root);
        assert_eq!(node(&update, root).position_in_set(), None);
        let mut access = AccessNodeData::new(Role::ListBoxOption);
        access.pos_in_set = Some(2);
        tree.set_access(root, access);
        let update = built(&tree, root);
        let n = node(&update, root);
        assert_eq!(
            (n.role(), n.position_in_set(), n.size_of_set()),
            (Role::ListBoxOption, Some(1), None)
        );
    }

    #[test]
    fn mixed_orientation_and_modal_reach_the_node() {
        let mut tree = Tree::new();
        let (k, s, p) = leaf(10.0, 10.0);
        let root = tree.insert(k, s, p);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(10.0),
                height: AvailableSpace::Definite(10.0),
            },
        );
        let mut access = AccessNodeData::new(Role::CheckBox);
        access.checked = Some(Toggled::Mixed);
        access.orientation = Some(Orientation::Horizontal);
        access.modal = true;
        tree.set_access(root, access);
        let update = built(&tree, root);
        let n = node(&update, root);
        assert_eq!(n.toggled(), Some(Toggled::Mixed));
        assert_eq!(n.orientation(), Some(Orientation::Horizontal));
        assert!(n.is_modal());

        // `pressed` still wins over `checked`.
        let mut access = AccessNodeData::new(Role::Button);
        access.checked = Some(Toggled::Mixed);
        access.pressed = Some(Toggled::True);
        tree.set_access(root, access);
        let update = built(&tree, root);
        let n = node(&update, root);
        assert_eq!(n.toggled(), Some(Toggled::True));
        assert_eq!((n.orientation(), n.is_modal()), (None, false));
    }

    #[test]
    fn status_is_polite_and_alert_assertive_unless_set() {
        let mut tree = Tree::new();
        let (k, s, p) = leaf(10.0, 10.0);
        let root = tree.insert(k, s, p);
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(10.0),
                height: AvailableSpace::Definite(10.0),
            },
        );
        let live_of = |tree: &mut Tree, role: Role, live| {
            let mut access = AccessNodeData::new(role);
            access.live = live;
            tree.set_access(root, access);
            let update = tree.build_access_update(root);
            node(&update, root).live()
        };
        assert_eq!(
            live_of(&mut tree, Role::Status, None),
            Some(accesskit::Live::Polite)
        );
        assert_eq!(
            live_of(&mut tree, Role::Alert, None),
            Some(accesskit::Live::Assertive)
        );
        assert_eq!(
            live_of(&mut tree, Role::Status, Some(accesskit::Live::Off)),
            Some(accesskit::Live::Off)
        );
        assert_eq!(live_of(&mut tree, Role::Group, None), None);
    }
}

/// 0.6.12 (UXREQ-007): edge auto-scroll and cancelling a gesture.
mod edge_scroll {
    use super::*;
    use crate::scrollbar::Scroller;
    use crate::scrollbar_props::{Prop, Value};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A 200 x 100 scroll view over 1000 of content; `on` turns `edge_scroll` on.
    fn view(on: bool) -> (Tree, NodeId) {
        let mut state = ScrollViewState::new(false);
        if on {
            assert!(
                state
                    .bar_mut()
                    .settings
                    .set(Prop::EdgeScroll, Some(Value::Flag(true)))
            );
        }
        let mut tree = Tree::new();
        let id = tree.insert(
            NodeKind::ScrollView(state),
            Style {
                size: Size {
                    width: length(200.0),
                    height: length(100.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        let (k, s, p) = leaf(200.0, 1000.0);
        let child = tree.insert(k, s, p);
        tree.add_child(id, child);
        for _ in 0..2 {
            tree.compute_layout(
                id,
                Size {
                    width: AvailableSpace::Definite(200.0),
                    height: AvailableSpace::Definite(100.0),
                },
            );
        }
        (tree, id)
    }

    fn offset(tree: &Tree, view: NodeId) -> f64 {
        tree.get(view)
            .unwrap()
            .kind
            .scroller()
            .unwrap()
            .scroll_offsets()
            .1
    }

    fn point_at(tree: &mut Tree, view: NodeId, y: f64, now: Instant) {
        tree.dispatch(
            view,
            InputEvent::PointerMoved {
                position: Point::new(50.0, y),
            },
            now,
        );
    }

    /// Holds the pointer at `y` with the capture on `view` and ticks once at `t0`
    /// (the first step, a frame at 60 Hz), then once `gap` later; the second step's size.
    fn second_step(y: f64, gap: Duration) -> f64 {
        let (mut tree, v) = view(true);
        let t0 = Instant::now();
        tree.set_pointer_capture(Some(v));
        point_at(&mut tree, v, y, t0);
        tree.tick_all(t0);
        let before = offset(&tree, v);
        tree.tick_all(t0 + gap);
        (offset(&tree, v) - before).abs()
    }

    #[test]
    fn the_step_rises_from_the_inner_edge_of_the_band_to_the_edge() {
        let frame = Duration::from_secs_f64(1.0 / 60.0);
        // 10 dp from the bottom: t = 14/24, 8 + 24 * 14/24 = 22 dp.
        assert!((second_step(90.0, frame) - 22.0).abs() < 0.01);
        assert!((second_step(100.0, frame) - 32.0).abs() < 0.01);
        assert!(
            (second_step(120.0, frame) - 32.0).abs() < 0.01,
            "past the edge"
        );
        assert!((second_step(76.5, frame) - 8.5).abs() < 0.01);
        assert_eq!(
            second_step(76.0, frame),
            0.0,
            "the inner edge itself is outside"
        );
        assert_eq!(second_step(70.0, frame), 0.0, "outside the band");
        assert_eq!(second_step(50.0, frame), 0.0);
    }

    #[test]
    fn the_start_edge_scrolls_back() {
        let (mut tree, v) = view(true);
        let t0 = Instant::now();
        tree.scroll_scroll_view_by(v, 300.0);
        tree.set_pointer_capture(Some(v));
        point_at(&mut tree, v, 10.0, t0);
        tree.tick_all(t0);
        assert!((offset(&tree, v) - (300.0 - 22.0)).abs() < 0.01);
    }

    #[test]
    fn the_step_scales_with_the_time_since_the_last_one_and_is_capped() {
        let frame = Duration::from_secs_f64(1.0 / 60.0);
        assert!((second_step(90.0, frame * 2) - 44.0).abs() < 0.01, "30 Hz");
        // A stall of a second counts as 0.1 s: six frames.
        assert!((second_step(90.0, ms(1_000)) - 132.0).abs() < 0.01);
    }

    #[test]
    fn it_is_opt_in_and_needs_a_gesture() {
        let (mut tree, v) = view(false);
        let t0 = Instant::now();
        tree.set_pointer_capture(Some(v));
        point_at(&mut tree, v, 95.0, t0);
        assert!(!tree.tick_all(t0).0);
        assert_eq!(offset(&tree, v), 0.0);

        let (mut tree, v) = view(true);
        point_at(&mut tree, v, 95.0, t0);
        tree.tick_all(t0);
        assert_eq!(offset(&tree, v), 0.0, "no capture, no scrolling");
        // A gesture the tree cannot see (a dock drag) counts too, and ends with it.
        tree.set_gesture_hold(true);
        let (active, _) = tree.tick_all(t0 + ms(16));
        assert!(active);
        assert!(offset(&tree, v) > 0.0);
        tree.set_gesture_hold(false);
        let at = offset(&tree, v);
        let (active, _) = tree.tick_all(t0 + ms(33));
        assert!(!active);
        assert_eq!(offset(&tree, v), at);
    }

    #[test]
    fn it_stops_at_the_end_the_tick_after_the_pointer_leaves_and_when_the_gesture_ends() {
        let (mut tree, v) = view(true);
        let t0 = Instant::now();
        tree.set_pointer_capture(Some(v));
        point_at(&mut tree, v, 95.0, t0);
        assert!(tree.tick_all(t0).0, "scrolling keeps the loop ticking");
        point_at(&mut tree, v, 50.0, t0 + ms(10));
        let at = offset(&tree, v);
        assert!(!tree.tick_all(t0 + ms(17)).0);
        assert_eq!(
            offset(&tree, v),
            at,
            "zero one frame after it leaves the band"
        );
        // The pointer leaving the window keeps the last position.
        point_at(&mut tree, v, 99.0, t0 + ms(20));
        tree.dispatch(v, InputEvent::PointerLeft, t0 + ms(21));
        assert!(tree.tick_all(t0 + ms(37)).0);
        // The release ends it.
        tree.set_pointer_capture(None);
        assert!(!tree.tick_all(t0 + ms(54)).0);
        // And the end of the content stops it.
        tree.set_pointer_capture(Some(v));
        for i in 0..200 {
            tree.tick_all(t0 + ms(100 + i * 17));
        }
        assert_eq!(offset(&tree, v), 900.0, "clamped at the end");
        assert!(!tree.tick_all(t0 + ms(10_000)).0);
    }

    #[test]
    fn cancelling_a_gesture_releases_the_capture_and_the_press() {
        let (mut tree, v) = view(true);
        let t0 = Instant::now();
        tree.set_pointer_capture(Some(v));
        point_at(&mut tree, v, 95.0, t0);
        assert!(tree.gesture_active());
        let cancelled = tree.cancel_gesture(t0);
        assert_eq!(cancelled.holder, Some(v));
        assert!(!tree.gesture_active());
        assert_eq!(tree.pointer_capture(), None);
        assert!(!tree.tick_all(t0 + ms(17)).0);
    }
}

/// 0.6.12 (P10): a layer's viewport margin, flip threshold and alignment come from its own meta,
/// else the tree's `layer_defaults`, and changing either places the layer again.
#[test]
fn layer_placement_policy_is_a_default_a_layer_may_override() {
    use crate::overlay::{Align, Edges, LayerDefaults};
    let mut tree = Tree::new();
    let (k, s, p) = leaf(200.0, 100.0);
    let root = tree.insert(k, s, p);
    let (k, mut s, p) = leaf(20.0, 10.0);
    s.position = Position::Absolute;
    s.inset = TaffyRect {
        left: length(190.0),
        top: length(10.0),
        right: auto(),
        bottom: auto(),
    };
    let anchor = tree.insert(k, s, p);
    tree.add_child(root, anchor);
    let (k, s, p) = leaf(50.0, 40.0);
    let layer = tree.insert(k, s, p);
    let meta = OverlayMeta {
        anchor: Some(anchor),
        placement: Some(Placement::Below),
        ..Default::default()
    };
    assert!(tree.show_layer(root, layer, meta));
    let size = Size {
        width: AvailableSpace::Definite(200.0),
        height: AvailableSpace::Definite(100.0),
    };
    let at = |tree: &Tree| {
        let at = tree.layout(layer).location;
        (at.x, at.y)
    };
    tree.compute_layout(root, size);
    assert_eq!(at(&tree), (150.0, 20.0), "no margin: against the edge");

    tree.set_layer_defaults(LayerDefaults {
        viewport_margin: Edges::all(8.0),
        flip_threshold: 0.0,
    });
    tree.compute_layout(root, size);
    assert_eq!(at(&tree), (142.0, 20.0), "the window's margin applies");

    // The layer's own margin wins over the window's; `None` follows it again.
    assert!(tree.update_layer(layer, |m| m.viewport_margin = Some(Edges::all(2.0))));
    tree.compute_layout(root, size);
    assert_eq!(at(&tree), (148.0, 20.0));
    assert!(tree.update_layer(layer, |m| m.viewport_margin = None));
    tree.compute_layout(root, size);
    assert_eq!(at(&tree), (142.0, 20.0));

    // A threshold large enough flips it above the anchor? Nothing above (10 < 40): stays below.
    tree.set_layer_defaults(LayerDefaults {
        viewport_margin: Edges::default(),
        flip_threshold: 100.0,
    });
    tree.compute_layout(root, size);
    assert_eq!(
        tree.overlay_meta(layer).unwrap().placed,
        Some(Placement::Below)
    );

    // Alignment to the anchor's end edge.
    tree.set_layer_defaults(LayerDefaults::default());
    assert!(tree.update_layer(layer, |m| {
        m.align = Align::End;
        m.no_shift = true;
    }));
    tree.compute_layout(root, size);
    assert_eq!(at(&tree), (160.0, 20.0), "end edges line up, not shifted");
    assert!(!tree.update_layer(anchor, |_| {}), "not a layer");
}

/// 0.6.14 (UXREQ-011): a menu bar, its titles (`has_popup`, `expanded`) and a check menu item (`checked`) reach the
/// AccessKit tree with the platform menu roles.
#[test]
fn a_menu_bar_its_titles_and_check_items_reach_the_access_tree() {
    use crate::access::{AccessNodeData, HasPopup, Role, Toggled};
    let mut tree = Tree::new();
    let (k, s, p) = leaf(200.0, 24.0);
    let bar = tree.insert(k, s, p);
    let (k, s, p) = leaf(60.0, 24.0);
    let title = tree.insert(k, s, p);
    let (k, s, p) = leaf(60.0, 24.0);
    let check = tree.insert(k, s, p);
    tree.add_child(bar, title);
    tree.add_child(bar, check);
    tree.set_access(bar, AccessNodeData::new(Role::MenuBar).with_label("Main"));
    let mut data = AccessNodeData::new(Role::MenuItem).with_label("File");
    data.has_popup = Some(HasPopup::Menu);
    data.expanded = Some(false);
    tree.set_access(title, data);
    let mut data = AccessNodeData::new(Role::MenuItemCheckBox).with_label("Show grid");
    data.checked = Some(Toggled::True);
    tree.set_access(check, data);
    tree.compute_layout(
        bar,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(24.0),
        },
    );
    let update = tree.build_access_update(bar);
    let node = |id: NodeId| {
        let want = to_access_id(id);
        &update.nodes.iter().find(|(n, _)| *n == want).unwrap().1
    };
    assert_eq!(node(bar).role(), Role::MenuBar);
    assert_eq!(node(title).role(), Role::MenuItem);
    assert_eq!(node(title).has_popup(), Some(HasPopup::Menu));
    assert_eq!(node(title).is_expanded(), Some(false));
    assert_eq!(node(check).role(), Role::MenuItemCheckBox);
    assert_eq!(node(check).toggled(), Some(Toggled::True));
}

// --- the app's byte ranges follow the engine's own edits ---------------------------------------

fn color(r: u8) -> Color {
    Color::from_rgba8(r, 0, 0, 0xFF)
}

/// A multiline field of `content` with the cursor at `cursor`, a fold, a syntax span and a style
/// span on the given ranges.
fn ranged_scene(
    content: &str,
    cursor: usize,
    fold: std::ops::Range<usize>,
    syntax: std::ops::Range<usize>,
    style: std::ops::Range<usize>,
) -> (Tree, NodeId, NodeId) {
    let (mut tree, root, field) = multiline_field_scene(content);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = cursor;
        state.folded_ranges = vec![fold];
        state.syntax_spans = vec![(syntax, color(1))];
        state.edit_hooks(|h| {
            h.style_spans = vec![crate::FieldSpan {
                range: style,
                underline: true,
                ..Default::default()
            }]
        });
    }
    (tree, root, field)
}

type Ranges = Vec<std::ops::Range<usize>>;

fn ranges(tree: &Tree, field: NodeId) -> (Ranges, Ranges, Ranges) {
    let s = field_state(tree, field);
    (
        s.folded_ranges.clone(),
        s.syntax_spans.iter().map(|(r, _)| r.clone()).collect(),
        s.style_spans().iter().map(|sp| sp.range.clone()).collect(),
    )
}

fn type_text(tree: &mut Tree, root: NodeId, text: &str) {
    tree.dispatch(
        root,
        InputEvent::TextInput(text.to_string()),
        Instant::now(),
    );
}

#[test]
fn typing_before_a_fold_and_its_spans_moves_them_all_together() {
    // "ab" + fold "cdef" 3..7 after a newline; spans on the same bytes.
    let (mut tree, root, field) = ranged_scene("ab\ncdef\ngh", 1, 3..7, 3..7, 4..6);
    type_text(&mut tree, root, "XYZ");
    assert_eq!(field_state(&tree, field).content, "aXYZb\ncdef\ngh");
    assert_eq!(ranges(&tree, field), (vec![6..10], vec![6..10], vec![7..9]));
    assert_eq!(field_state(&tree, field).cursor, 4);
}

#[test]
fn enter_at_the_end_of_the_line_before_a_fold_shifts_the_whole_fold() {
    // The fold starts right after the "\n" at byte 2; Enter at the end of line 0 inserts at 2.
    let (mut tree, root, field) = ranged_scene("ab\ncdef", 2, 3..7, 3..7, 3..5);
    dispatch_key(&mut tree, root, Key::Enter);
    assert_eq!(field_state(&tree, field).content, "ab\n\ncdef");
    assert_eq!(ranges(&tree, field), (vec![4..8], vec![4..8], vec![4..6]));
    // An insertion exactly at the fold's start (3, after the line feed) shifts it too.
    let (mut tree, root, field) = ranged_scene("ab\ncdef", 3, 3..7, 3..7, 3..5);
    type_text(&mut tree, root, "Q");
    assert_eq!(ranges(&tree, field), (vec![4..8], vec![4..8], vec![4..6]));
}

#[test]
fn typing_after_a_range_leaves_it_alone_even_at_its_exact_end() {
    let (mut tree, root, field) = ranged_scene("abcdef", 4, 0..2, 1..4, 1..4);
    type_text(&mut tree, root, "Q"); // exactly at the end of 1..4
    assert_eq!(field_state(&tree, field).content, "abcdQef");
    assert_eq!(ranges(&tree, field), (vec![0..2], vec![1..4], vec![1..4]));
    type_text(&mut tree, root, "R"); // well after
    assert_eq!(ranges(&tree, field), (vec![0..2], vec![1..4], vec![1..4]));
}

#[test]
fn typing_inside_a_span_grows_it_and_a_multi_byte_character_counts_its_bytes() {
    let (mut tree, root, field) = ranged_scene("abcdef", 3, 0..1, 1..5, 2..5);
    type_text(&mut tree, root, "\u{e9}"); // two bytes, strictly inside both spans
    assert_eq!(field_state(&tree, field).content, "abc\u{e9}def");
    assert_eq!(ranges(&tree, field), (vec![0..1], vec![1..7], vec![2..7]));
    assert_eq!(field_state(&tree, field).cursor, 5);
}

#[test]
fn backspace_and_delete_across_a_span_end_keep_only_what_is_outside_the_edit() {
    // Backspace at 4 removes byte 3: the end of span 1..4 is cut back to 3, a span 2..3 is gone.
    let (mut tree, root, field) = ranged_scene("abcdef", 4, 0..1, 1..4, 3..4);
    dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(field_state(&tree, field).content, "abcef");
    assert_eq!(ranges(&tree, field), (vec![0..1], vec![1..3], vec![]));
    // Delete at 3 removes byte 3 ("e"): a span 1..4 shrinks to 1..3, one starting at 3 moves to 3..
    let (mut tree, root, field) = ranged_scene("abcdef", 3, 0..1, 1..4, 3..6);
    dispatch_key(&mut tree, root, Key::Delete);
    assert_eq!(field_state(&tree, field).content, "abcef");
    assert_eq!(ranges(&tree, field), (vec![0..1], vec![1..3], vec![3..5]));
}

#[test]
fn deleting_a_selection_that_covers_a_fold_drops_it_and_one_that_overlaps_its_start_cuts_it() {
    // Selection 2..8 covers the fold 3..7 and the spans inside it.
    let (mut tree, root, field) = ranged_scene("abcdefghij", 8, 3..7, 4..6, 3..7);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(2);
    }
    dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(field_state(&tree, field).content, "abij");
    assert_eq!(ranges(&tree, field), (vec![], vec![], vec![]));
    assert_eq!(field_state(&tree, field).cursor, 2);
    // Selection 1..5 overlaps the start of fold/spans 3..8: they keep 5..8, which becomes 1..4.
    let (mut tree, root, field) = ranged_scene("abcdefghij", 5, 3..8, 3..8, 4..9);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(1);
    }
    dispatch_key(&mut tree, root, Key::Delete);
    assert_eq!(field_state(&tree, field).content, "afghij");
    assert_eq!(ranges(&tree, field), (vec![1..4], vec![1..4], vec![1..5]));
}

#[test]
fn typing_over_a_selection_inside_a_fold_boundary_keeps_the_outside_and_none_of_the_new_text() {
    // Select 5..9 and type "XY": the span 3..7 keeps 3..5 (the new text is not in it); the span
    // 7..12 keeps 9..12, which starts after the new text.
    let (mut tree, root, field) = ranged_scene("abcdefghijkl", 9, 3..7, 7..12, 0..12);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(5);
    }
    type_text(&mut tree, root, "XY");
    assert_eq!(field_state(&tree, field).content, "abcdeXYjkl");
    assert_eq!(ranges(&tree, field), (vec![3..5], vec![7..10], vec![0..10]));
}

#[test]
fn cut_and_paste_move_the_ranges_like_a_delete_and_an_insert() {
    let (mut tree, root, field) = ranged_scene("abcdefgh", 4, 5..8, 5..8, 6..8);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(1);
    }
    assert_eq!(
        tree.cut_text_field_selection(field),
        Some("bcd".to_string())
    );
    assert_eq!(field_state(&tree, field).content, "aefgh");
    assert_eq!(ranges(&tree, field), (vec![2..5], vec![2..5], vec![3..5]));
    // A paste is a text input at the caret (1): everything after it moves again.
    type_text(&mut tree, root, "bcd");
    assert_eq!(field_state(&tree, field).content, "abcdefgh");
    assert_eq!(ranges(&tree, field), (vec![5..8], vec![5..8], vec![6..8]));
}

#[test]
fn a_range_an_edit_leaves_empty_is_dropped_and_a_field_with_no_ranges_stays_that_way() {
    let (mut tree, root, field) = ranged_scene("abcdef", 3, 1..3, 1..3, 1..3);
    // Cursor 3, selection 1..3 backward: delete exactly the ranges' bytes.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(1);
    }
    dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(ranges(&tree, field), (vec![], vec![], vec![]));
    assert!(
        field_state(&tree, field).editor.is_none(),
        "the hooks box is dropped with its last span"
    );

    let (mut tree, root, field) = text_field_scene("ab");
    type_text(&mut tree, root, "c");
    dispatch_key(&mut tree, root, Key::Backspace);
    let s = field_state(&tree, field);
    assert!(s.folded_ranges.is_empty() && s.syntax_spans.is_empty() && s.editor.is_none());
}

#[test]
fn a_refused_overwrite_edit_gives_the_text_and_the_ranges_back_as_they_were() {
    let (mut tree, root, field) = ranged_scene("abcdef", 2, 2..4, 2..4, 1..3);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.overwrite = true;
        // Over its limit already: taking "c" out leaves no room for "Z", so the edit is refused.
        state.max_length = Some(5);
    }
    type_text(&mut tree, root, "Z");
    assert_eq!(field_state(&tree, field).content, "abcdef");
    assert_eq!(ranges(&tree, field), (vec![2..4], vec![2..4], vec![1..3]));
}

#[test]
fn set_text_from_the_app_replaces_the_text_and_leaves_its_ranges_alone() {
    // The app's own `set(text=...)` writes `content` directly: no shifting, it re-sets them.
    let (mut tree, _root, field) = ranged_scene("abcdef", 0, 1..3, 1..3, 1..3);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.content.set("xyz");
    }
    assert_eq!(ranges(&tree, field), (vec![1..3], vec![1..3], vec![1..3]));
}

// --- Hit testing respects an ancestor's clip --------------------------------

/// The 400x400 scene with `child` overflowing `clip` on the left: the clip box is
/// `x 100..200, y 0..100`, the child `x 20..170, y 10..40` in window space.
fn clip_scene(clip_children: bool) -> (Tree, NodeId, NodeId, NodeId) {
    let (mut tree, root) = region_scene(400.0);
    let clip = placed(&mut tree, root, 100.0, 0.0, 100.0, 100.0, 0.0);
    tree.nodes[clip].paint.clip_children = clip_children;
    let child = placed(&mut tree, clip, -80.0, 10.0, 150.0, 30.0, 0.0);
    laid_out(&mut tree, root, 400.0);
    (tree, root, clip, child)
}

#[test]
fn a_child_overflowing_a_clipping_parent_is_not_hit_outside_the_clip() {
    let (tree, root, clip, child) = clip_scene(true);
    // Outside the clip box, where the child is not painted.
    assert_eq!(tree.hit_test(root, Point::new(60.0, 20.0)), Some(root));
    assert_eq!(
        tree.hit_test_local(root, Point::new(60.0, 20.0))
            .map(|h| h.0),
        Some(root)
    );
    // Inside: the child's visible part is hit, the clip box below it hits the clip itself.
    assert_eq!(tree.hit_test(root, Point::new(150.0, 20.0)), Some(child));
    assert_eq!(tree.hit_test(root, Point::new(100.5, 20.0)), Some(child));
    assert_eq!(tree.hit_test(root, Point::new(150.0, 60.0)), Some(clip));
    // The child's own box past the clip's right edge is clipped too (it ends at 170 here).
    assert_eq!(tree.hit_test(root, Point::new(99.5, 20.0)), Some(root));
}

#[test]
fn a_child_overflowing_an_unclipped_parent_is_still_hit_outside_it() {
    let (tree, root, clip, child) = clip_scene(false);
    assert_eq!(tree.hit_test(root, Point::new(60.0, 20.0)), Some(child));
    assert_eq!(tree.hit_test(root, Point::new(150.0, 60.0)), Some(clip));
}

#[test]
fn nested_clips_each_cut_their_descendants() {
    let (mut tree, root) = region_scene(400.0);
    let outer = placed(&mut tree, root, 0.0, 0.0, 100.0, 100.0, 0.0);
    tree.nodes[outer].paint.clip_children = true;
    // Window x 50..150: half of it is outside the outer clip.
    let inner = placed(&mut tree, outer, 50.0, 0.0, 100.0, 100.0, 0.0);
    tree.nodes[inner].paint.clip_children = true;
    // Overflows the inner clip to the right (window x 50..250).
    let leaf_node = placed(&mut tree, inner, 0.0, 10.0, 200.0, 20.0, 0.0);
    laid_out(&mut tree, root, 400.0);
    assert_eq!(tree.hit_test(root, Point::new(70.0, 20.0)), Some(leaf_node));
    // Inside the outer clip, left of the inner one.
    assert_eq!(tree.hit_test(root, Point::new(30.0, 20.0)), Some(outer));
    // Past the outer clip, still inside the inner one's own box.
    assert_eq!(tree.hit_test(root, Point::new(120.0, 20.0)), Some(root));
    // Past the inner clip's box, where the leaf overflows.
    assert_eq!(tree.hit_test(root, Point::new(200.0, 20.0)), Some(root));
}

#[test]
fn a_scroll_view_does_not_hit_its_content_outside_its_viewport() {
    let (mut tree, root) = region_scene(400.0);
    let (_, mut style, paint) = leaf(100.0, 100.0);
    style.position = Position::Absolute;
    style.inset = TaffyRect {
        left: length(50.0),
        top: length(50.0),
        right: auto(),
        bottom: auto(),
    };
    let view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        style,
        paint,
    );
    tree.add_child(root, view);
    let (k, s, p) = leaf(100.0, 400.0);
    let content = tree.insert(k, s, p);
    tree.add_child(view, content);
    laid_out(&mut tree, root, 400.0);
    // The content runs to y 450; the viewport ends at 150.
    assert_eq!(tree.hit_test(root, Point::new(80.0, 100.0)), Some(content));
    assert_eq!(tree.hit_test(root, Point::new(80.0, 200.0)), Some(root));
    tree.scroll_scroll_view_by(view, 150.0);
    laid_out(&mut tree, root, 400.0);
    assert_eq!(tree.hit_test(root, Point::new(80.0, 100.0)), Some(content));
    assert_eq!(tree.hit_test(root, Point::new(80.0, 300.0)), Some(root));
}

#[test]
fn a_clip_with_rounded_corners_does_not_show_a_child_in_its_corner() {
    let (mut tree, root) = region_scene(400.0);
    let clip = placed(&mut tree, root, 100.0, 100.0, 100.0, 100.0, 50.0);
    tree.nodes[clip].paint.clip_children = true;
    let child = placed(&mut tree, clip, 0.0, 0.0, 100.0, 100.0, 0.0);
    laid_out(&mut tree, root, 400.0);
    assert_eq!(tree.hit_test(root, Point::new(150.0, 150.0)), Some(child));
    assert_eq!(tree.hit_test(root, Point::new(102.0, 102.0)), Some(root));
}

#[test]
fn the_input_region_cuts_what_overflows_a_clipping_node() {
    let (tree, root, _clip, _child) = clip_scene(true);
    let rects = tree.input_region(root, (400.0, 400.0), 256);
    assert!(!covered(&rects, 60, 20), "{rects:?}");
    assert!(covered(&rects, 150, 20), "{rects:?}");
    assert!(covered(&rects, 150, 60), "{rects:?}");
    let (tree, root, _clip, _child) = clip_scene(false);
    let rects = tree.input_region(root, (400.0, 400.0), 256);
    assert!(covered(&rects, 60, 20), "{rects:?}");
}

#[test]
fn visible_center_is_the_middle_of_what_clipping_ancestors_leave() {
    let (tree, _root, clip, child) = clip_scene(true);
    // The child spans x 20..170, y 10..40; the clip box starts at x 100: shown x 100..170.
    assert_eq!(tree.visible_center(child), Point::new(135.0, 25.0));
    // The clipping node itself is not cut by its own box.
    assert_eq!(tree.visible_center(clip), Point::new(150.0, 50.0));
    // Unclipped, the whole box.
    let (tree, _root, _clip, child) = clip_scene(false);
    assert_eq!(tree.visible_center(child), Point::new(95.0, 25.0));
}

#[test]
fn visible_center_of_a_fully_clipped_node_is_its_whole_box_center() {
    let (mut tree, root) = region_scene(400.0);
    let clip = placed(&mut tree, root, 100.0, 0.0, 100.0, 100.0, 0.0);
    tree.nodes[clip].paint.clip_children = true;
    let hidden = placed(&mut tree, clip, -90.0, 10.0, 50.0, 30.0, 0.0);
    laid_out(&mut tree, root, 400.0);
    assert_eq!(tree.visible_center(hidden), Point::new(35.0, 25.0));
    assert_eq!(tree.hit_test(root, tree.visible_center(hidden)), Some(root));
}

// --- undo and redo ------------------------------------------------------------------------------

/// A focused multiline field of `content` with `history` on and the caret at its end.
fn history_scene(content: &str) -> (Tree, NodeId, NodeId) {
    let (mut tree, root, field) = multiline_field_scene(content);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.set_history(true);
    }
    (tree, root, field)
}

fn ms(t0: Instant, n: u64) -> Instant {
    t0 + std::time::Duration::from_millis(n)
}

/// Types each character of `text` as its own `TextInput`, 50 ms apart from `*clock`.
fn type_run(tree: &mut Tree, root: NodeId, t0: Instant, clock: &mut u64, text: &str) {
    for c in text.chars() {
        *clock += 50;
        tree.dispatch(root, InputEvent::TextInput(c.to_string()), ms(t0, *clock));
    }
}

fn press(tree: &mut Tree, root: NodeId, t0: Instant, clock: &mut u64, key: Key) {
    *clock += 50;
    tree.dispatch(
        root,
        InputEvent::KeyPressed { key, shift: false },
        ms(t0, *clock),
    );
}

fn text_and_caret(tree: &Tree, field: NodeId) -> (String, usize, Option<usize>) {
    let s = field_state(tree, field);
    (s.content.clone(), s.cursor, s.selection_anchor)
}

#[test]
fn history_is_inert_while_it_is_off() {
    let (mut tree, root, field) = multiline_field_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "abc");
    assert!(field_state(&tree, field).history.is_none());
    assert!(!field_state(&tree, field).can_undo() && !field_state(&tree, field).can_redo());
    assert!(!tree.undo_text_field(field) && !tree.redo_text_field(field));
    assert_eq!(field_state(&tree, field).content, "abc");
}

#[test]
fn typing_hello_is_one_undo_and_world_after_a_space_is_two_more() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "hello");
    assert!(tree.undo_text_field(field));
    assert_eq!(text_and_caret(&tree, field), (String::new(), 0, None));
    assert!(!tree.undo_text_field(field), "nothing left");
    assert!(tree.redo_text_field(field));
    assert_eq!(text_and_caret(&tree, field), ("hello".to_string(), 5, None));

    // "hello world": undo takes "world", then the space, then "hello".
    let (mut tree, root, field) = history_scene("");
    let mut clock = 0;
    type_run(&mut tree, root, t0, &mut clock, "hello");
    press(&mut tree, root, t0, &mut clock, Key::Space);
    type_run(&mut tree, root, t0, &mut clock, "world");
    assert_eq!(field_state(&tree, field).content, "hello world");
    for expected in ["hello ", "hello", ""] {
        assert!(tree.undo_text_field(field));
        assert_eq!(field_state(&tree, field).content, expected);
    }
    assert!(!field_state(&tree, field).can_undo());
}

#[test]
fn enter_and_tab_are_whitespace_transactions_too() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    press(&mut tree, root, t0, &mut clock, Key::Enter);
    press(&mut tree, root, t0, &mut clock, Key::Tab);
    type_run(&mut tree, root, t0, &mut clock, "cd");
    assert_eq!(field_state(&tree, field).content, "ab\n\tcd");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "ab\n\t");
    tree.undo_text_field(field);
    assert_eq!(
        field_state(&tree, field).content,
        "ab",
        "Enter and Tab are one run"
    );
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "");
}

#[test]
fn a_direction_switch_between_backspace_and_delete_is_a_new_transaction() {
    let (mut tree, root, field) = history_scene("abcdef");
    let (t0, mut clock) = (Instant::now(), 0);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 3;
    }
    press(&mut tree, root, t0, &mut clock, Key::Backspace); // "abdef", caret 2
    press(&mut tree, root, t0, &mut clock, Key::Backspace); // "adef", caret 1
    press(&mut tree, root, t0, &mut clock, Key::Delete); // "aef"
    assert_eq!(text_and_caret(&tree, field), ("aef".to_string(), 1, None));
    tree.undo_text_field(field);
    assert_eq!(text_and_caret(&tree, field), ("adef".to_string(), 1, None));
    tree.undo_text_field(field);
    assert_eq!(
        text_and_caret(&tree, field),
        ("abcdef".to_string(), 3, None)
    );
    assert!(!field_state(&tree, field).can_undo());
}

#[test]
fn a_pause_of_400_ms_by_the_dispatch_clock_starts_a_new_transaction() {
    let (mut tree, root, field) = history_scene("");
    let t0 = Instant::now();
    tree.dispatch(root, InputEvent::TextInput("a".into()), ms(t0, 0));
    tree.dispatch(root, InputEvent::TextInput("b".into()), ms(t0, 399));
    tree.dispatch(root, InputEvent::TextInput("c".into()), ms(t0, 799)); // 400 ms after "b"
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "ab");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "");
}

#[test]
fn moving_the_caret_between_edits_splits_the_transaction() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    press(&mut tree, root, t0, &mut clock, Key::ArrowLeft);
    press(&mut tree, root, t0, &mut clock, Key::ArrowRight);
    type_run(&mut tree, root, t0, &mut clock, "cd");
    // The caret came back to where it was, but a key moved it: still the same selection, so the
    // typing joins (the rule compares the selection, not the keys).
    assert_eq!(field_state(&tree, field).content, "abcd");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "");

    let (mut tree, root, field) = history_scene("");
    let mut clock = 0;
    type_run(&mut tree, root, t0, &mut clock, "ab");
    press(&mut tree, root, t0, &mut clock, Key::Home);
    type_run(&mut tree, root, t0, &mut clock, "X");
    // A set(selection)-style move through the field's own state splits too.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 3;
    }
    type_run(&mut tree, root, t0, &mut clock, "Y");
    assert_eq!(field_state(&tree, field).content, "XabY");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "Xab");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "ab");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "");
}

#[test]
fn undo_restores_the_selection_from_before_and_redo_the_one_from_after() {
    let (mut tree, root, field) = history_scene("hello world");
    let t0 = Instant::now();
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(6);
        state.cursor = 11; // "world" selected
    }
    // Typing over the selection: a delete and an insert, one transaction.
    tree.dispatch(root, InputEvent::TextInput("X".into()), ms(t0, 0));
    assert_eq!(
        text_and_caret(&tree, field),
        ("hello X".to_string(), 7, None)
    );
    assert!(tree.undo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("hello world".to_string(), 11, Some(6)),
        "the selection from before the edit"
    );
    assert!(tree.redo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("hello X".to_string(), 7, None)
    );

    // A backward selection comes back backward.
    let (mut tree, root, field) = history_scene("abcdef");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(4);
        state.cursor = 1;
    }
    tree.dispatch(
        root,
        InputEvent::KeyPressed {
            key: Key::Backspace,
            shift: false,
        },
        ms(t0, 0),
    );
    assert_eq!(field_state(&tree, field).content, "aef");
    tree.undo_text_field(field);
    assert_eq!(
        text_and_caret(&tree, field),
        ("abcdef".to_string(), 1, Some(4))
    );
}

#[test]
fn a_new_edit_clears_the_redo_stack() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    tree.undo_text_field(field);
    assert!(field_state(&tree, field).can_redo());
    clock += 1000;
    type_run(&mut tree, root, t0, &mut clock, "z");
    assert!(!field_state(&tree, field).can_redo());
    assert!(!tree.redo_text_field(field));
    assert_eq!(field_state(&tree, field).content, "z");
}

#[test]
fn typing_after_an_undo_is_a_new_transaction() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "abc");
    press(&mut tree, root, t0, &mut clock, Key::Backspace);
    tree.undo_text_field(field); // "abc" again
    type_run(&mut tree, root, t0, &mut clock, "d");
    assert_eq!(field_state(&tree, field).content, "abcd");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "abc", "the \"d\" alone");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "");
}

#[test]
fn paste_and_cut_are_transactions_of_their_own() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    clock += 50;
    tree.dispatch(root, InputEvent::TextInput("PASTED".into()), ms(t0, clock));
    clock += 50;
    tree.dispatch(root, InputEvent::TextInput("MORE".into()), ms(t0, clock));
    assert_eq!(field_state(&tree, field).content, "abPASTEDMORE");
    // Select "PASTED" and cut it.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(2);
        state.cursor = 8;
    }
    assert_eq!(
        tree.cut_text_field_selection(field),
        Some("PASTED".to_string())
    );
    assert_eq!(field_state(&tree, field).content, "abMORE");
    tree.undo_text_field(field); // the cut
    assert_eq!(
        text_and_caret(&tree, field),
        ("abPASTEDMORE".to_string(), 8, Some(2))
    );
    tree.undo_text_field(field); // the second paste
    assert_eq!(field_state(&tree, field).content, "abPASTED");
    tree.undo_text_field(field); // the first
    assert_eq!(field_state(&tree, field).content, "ab");
    tree.undo_text_field(field); // the typing
    assert_eq!(field_state(&tree, field).content, "");
}

#[test]
fn a_multi_byte_character_undoes_by_its_bytes() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "a\u{e9}\u{1f600}");
    assert_eq!(field_state(&tree, field).cursor, 7);
    tree.undo_text_field(field);
    assert_eq!(text_and_caret(&tree, field), (String::new(), 0, None));
    tree.redo_text_field(field);
    assert_eq!(
        text_and_caret(&tree, field),
        ("a\u{e9}\u{1f600}".to_string(), 7, None)
    );
}

#[test]
fn undo_and_redo_move_folds_and_spans_like_any_edit() {
    let (mut tree, root, field) = history_scene("ab\ncdef");
    let t0 = Instant::now();
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 1;
        state.folded_ranges = vec![3..7];
        state.syntax_spans = vec![(3..7, color(1))];
    }
    tree.dispatch(root, InputEvent::TextInput("XYZ".into()), ms(t0, 0));
    assert_eq!(field_state(&tree, field).folded_ranges, vec![6..10]);
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "ab\ncdef");
    assert_eq!(field_state(&tree, field).folded_ranges, vec![3..7]);
    assert_eq!(field_state(&tree, field).syntax_spans[0].0, 3..7);
    tree.redo_text_field(field);
    assert_eq!(field_state(&tree, field).folded_ranges, vec![6..10]);
    assert_eq!(field_state(&tree, field).syntax_spans[0].0, 6..10);
}

#[test]
fn undo_and_redo_record_nothing_and_a_read_only_input_takes_no_undo() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    tree.undo_text_field(field);
    tree.redo_text_field(field);
    tree.undo_text_field(field);
    let (undo, redo) = field_state(&tree, field).history.as_ref().unwrap().len();
    assert_eq!((undo, redo), (0, 1));
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.read_only = true;
    }
    assert!(!tree.redo_text_field(field));
    assert!(field_state(&tree, field).can_redo(), "nothing was consumed");
}

#[test]
fn clearing_the_history_and_turning_it_off_drop_it() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    assert!(field_state(&tree, field).can_undo());
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.clear_history();
    }
    assert!(!field_state(&tree, field).can_undo());
    assert!(
        field_state(&tree, field).history.is_some(),
        "clearing keeps it on"
    );
    clock += 1000;
    type_run(&mut tree, root, t0, &mut clock, "c");
    assert!(field_state(&tree, field).can_undo());
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.set_history(false);
    }
    assert!(field_state(&tree, field).history.is_none());
    assert!(!tree.undo_text_field(field));
}

#[test]
fn a_refused_overwrite_edit_leaves_no_transaction() {
    let (mut tree, root, field) = history_scene("abcdef");
    let t0 = Instant::now();
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 2;
        state.overwrite = true;
        state.max_length = Some(5); // over its limit: "Z" does not fit even after taking "c"
    }
    tree.dispatch(root, InputEvent::TextInput("Z".into()), ms(t0, 0));
    assert_eq!(field_state(&tree, field).content, "abcdef");
    assert!(
        !field_state(&tree, field).can_undo(),
        "the refused edit is not in the history"
    );
}

#[test]
fn an_edit_outside_the_key_path_still_undoes_as_its_own_transaction() {
    let (mut tree, _root, field) = history_scene("abc");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 3;
        state.insert(1, "XX");
    }
    assert_eq!(field_state(&tree, field).content, "aXXbc");
    assert!(tree.undo_text_field(field));
    assert_eq!(field_state(&tree, field).content, "abc");
    assert_eq!(
        field_state(&tree, field).cursor,
        3,
        "the selection from before it"
    );
}

// --- undo and redo: review follow-ups ------------------------------------------------------------

#[test]
fn an_ime_preedit_is_not_recorded_and_its_commit_is_one_edit_that_undo_takes_back() {
    let (mut tree, root, field) = history_scene("hello world");
    let t0 = Instant::now();
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(6);
        state.cursor = 11; // "world" selected
    }
    for (i, preedit) in ["n", "ni", "nih"].into_iter().enumerate() {
        dispatch_ime_preedit(&mut tree, root, preedit);
        assert!(
            !field_state(&tree, field).can_undo(),
            "preedit {i} is not an edit"
        );
    }
    assert_eq!(field_state(&tree, field).content, "hello world");
    // The commit ends the composition and types over the selection: one edit (a delete and an
    // insert), one transaction.
    tree.dispatch(root, InputEvent::TextInput("\u{4f60}".into()), ms(t0, 0));
    assert_eq!(field_state(&tree, field).content, "hello \u{4f60}");
    assert_eq!(field_state(&tree, field).preedit, None);
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (1, 0)
    );
    assert!(tree.undo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("hello world".to_string(), 11, Some(6)),
        "the commit is gone and the selection is back"
    );
    assert!(!field_state(&tree, field).can_undo());
    assert!(tree.redo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("hello \u{4f60}".to_string(), 9, None)
    );
}

#[test]
fn a_multi_character_ime_commit_is_a_paste_transaction() {
    let (mut tree, root, field) = history_scene("");
    let t0 = Instant::now();
    dispatch_ime_preedit(&mut tree, root, "nihao");
    tree.dispatch(
        root,
        InputEvent::TextInput("\u{4f60}\u{597d}".into()),
        ms(t0, 0),
    );
    tree.dispatch(
        root,
        InputEvent::TextInput("\u{4e16}\u{754c}".into()),
        ms(t0, 10),
    );
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (2, 0)
    );
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "\u{4f60}\u{597d}");
}

/// Every undo and redo leaves a valid selection on character boundaries, whatever the text holds.
fn assert_valid_selection(tree: &Tree, field: NodeId) {
    let s = field_state(tree, field);
    assert!(s.content.is_char_boundary(s.cursor), "cursor {}", s.cursor);
    if let Some(a) = s.selection_anchor {
        assert!(s.content.is_char_boundary(a), "anchor {a}");
    }
}

#[test]
fn undo_and_redo_with_emoji_combining_marks_and_crlf_keep_a_valid_selection() {
    let text = "a\u{1f600}b e\u{301}x\r\ny";
    let (mut tree, root, field) = history_scene(text);
    let t0 = Instant::now();
    let mut clock = 0;
    let len = text.len();
    // Select the emoji and the "b" (bytes 1..6) and type over them.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(1);
        state.cursor = 6;
    }
    clock += 1000;
    tree.dispatch(root, InputEvent::TextInput("Q".into()), ms(t0, clock));
    assert_valid_selection(&tree, field);
    // Backspace over the combining mark, then over the line feed of the CRLF (leaving the CR).
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = state.content.find('x').unwrap();
        state.selection_anchor = None;
    }
    clock += 1000;
    press(&mut tree, root, t0, &mut clock, Key::Backspace);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = state.content.find('y').unwrap();
    }
    clock += 1000;
    press(&mut tree, root, t0, &mut clock, Key::Backspace);
    assert!(field_state(&tree, field).content.contains('\r'));
    assert!(!field_state(&tree, field).content.contains('\n'));
    assert_valid_selection(&tree, field);
    // A typed emoji and a pasted CRLF block.
    clock += 1000;
    tree.dispatch(
        root,
        InputEvent::TextInput("\u{1f600}".into()),
        ms(t0, clock),
    );
    clock += 1000;
    tree.dispatch(
        root,
        InputEvent::TextInput("\r\n\u{1f468}\u{200d}\u{1f469}".into()),
        ms(t0, clock),
    );
    let edited = field_state(&tree, field).content.clone();
    let mut states = Vec::new();
    while tree.undo_text_field(field) {
        assert_valid_selection(&tree, field);
        states.push(text_and_caret(&tree, field));
    }
    assert_eq!(states.len(), 5);
    // The oldest step's "before": the emoji and the "b" selected.
    assert_eq!(text_and_caret(&tree, field), (text.to_string(), 6, Some(1)));
    assert_eq!(field_state(&tree, field).content.len(), len);
    while tree.redo_text_field(field) {
        assert_valid_selection(&tree, field);
    }
    assert_eq!(field_state(&tree, field).content, edited);
}

#[test]
fn a_successful_overwrite_keystroke_is_one_undo_step() {
    let (mut tree, root, field) = history_scene("abcdef");
    let t0 = Instant::now();
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 1;
        state.overwrite = true;
    }
    tree.dispatch(root, InputEvent::TextInput("X".into()), ms(t0, 0));
    assert_eq!(
        text_and_caret(&tree, field),
        ("aXcdef".to_string(), 2, None)
    );
    // It took "b" out and put "X" in: two edits in one transaction.
    let (undo, _) = field_state(&tree, field).history.as_ref().unwrap().len();
    assert_eq!(undo, 1);
    assert!(tree.undo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("abcdef".to_string(), 1, None)
    );
    assert!(
        !field_state(&tree, field).can_undo(),
        "one step took back both edits"
    );
    assert!(tree.redo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("aXcdef".to_string(), 2, None)
    );

    // A Space in overwrite mode too, and two keystrokes in a row are one typing run.
    let (mut tree, root, field) = history_scene("abcdef");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 1;
        state.overwrite = true;
    }
    tree.dispatch(root, InputEvent::TextInput("X".into()), ms(t0, 0));
    tree.dispatch(root, InputEvent::TextInput("Y".into()), ms(t0, 50));
    assert_eq!(field_state(&tree, field).content, "aXYdef");
    tree.undo_text_field(field);
    assert_eq!(
        text_and_caret(&tree, field),
        ("abcdef".to_string(), 1, None)
    );
    let mut clock = 100;
    press(&mut tree, root, t0, &mut clock, Key::Space);
    assert_eq!(field_state(&tree, field).content, "a cdef");
    tree.undo_text_field(field);
    assert_eq!(field_state(&tree, field).content, "abcdef");
}

#[test]
fn more_than_a_thousand_transactions_through_dispatch_drop_the_oldest() {
    let (mut tree, root, field) = history_scene("");
    let t0 = Instant::now();
    // Every character 500 ms after the last: each is its own transaction.
    let text: String = (0..1100)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    for (i, c) in text.chars().enumerate() {
        tree.dispatch(
            root,
            InputEvent::TextInput(c.to_string()),
            ms(t0, i as u64 * 500),
        );
    }
    assert_eq!(field_state(&tree, field).content, text);
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (1000, 0)
    );
    let mut undone = 0;
    while tree.undo_text_field(field) {
        undone += 1;
    }
    assert_eq!(undone, 1000);
    // The 100 oldest edits are not undoable: they stay.
    assert_eq!(field_state(&tree, field).content, text[..100]);
    assert!(!field_state(&tree, field).can_undo());
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (0, 1000)
    );
}

#[test]
fn more_than_four_mib_of_recorded_text_through_dispatch_drops_the_oldest() {
    let (mut tree, root, field) = history_scene("");
    let t0 = Instant::now();
    let mib = |c: char| c.to_string().repeat(1024 * 1024);
    // Four pastes of 1 MiB are exactly the cap; the fifth pushes the first out.
    for (i, c) in ['a', 'b', 'c', 'd'].into_iter().enumerate() {
        tree.dispatch(root, InputEvent::TextInput(mib(c)), ms(t0, i as u64 * 10));
        assert_eq!(
            field_state(&tree, field).history.as_ref().unwrap().len().0,
            i + 1
        );
    }
    tree.dispatch(root, InputEvent::TextInput(mib('e')), ms(t0, 100));
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (4, 0),
        "the oldest paste was dropped"
    );
    assert_eq!(field_state(&tree, field).content.len(), 5 * 1024 * 1024);
    let mut undone = 0;
    while tree.undo_text_field(field) {
        undone += 1;
    }
    assert_eq!(undone, 4);
    assert_eq!(
        field_state(&tree, field).content,
        mib('a'),
        "the dropped paste cannot be undone"
    );
}

// --- the range-edit API (`node.edit`) ---------------------------------------------------------

fn ed(start: usize, end: usize, text: &str) -> (usize, usize, String) {
    (start, end, text.to_string())
}

#[test]
fn an_edit_call_applies_every_range_at_once_and_moves_the_selection_through_them() {
    let (mut tree, _root, field) = history_scene("hello world");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(6);
        state.cursor = 11; // "world" selected
    }
    let changed = tree
        .edit_text_field(field, &[ed(6, 11, "there"), ed(0, 5, "HOWDY")], None, false)
        .unwrap();
    assert!(changed);
    // The selection covered the second edit's range: its ends map to the start and the end of the
    // new text there.
    assert_eq!(
        text_and_caret(&tree, field),
        ("HOWDY there".to_string(), 11, Some(6))
    );
    // An explicit selection is in the new text.
    tree.edit_text_field(field, &[ed(0, 5, "")], Some((1, 3)), false)
        .unwrap();
    assert_eq!(
        text_and_caret(&tree, field),
        (" there".to_string(), 3, Some(1))
    );
}

#[test]
fn an_edit_call_shifts_folds_and_spans_as_typing_does() {
    let (mut tree, _root, field) = ranged_scene("ab\ncdef\ngh", 0, 3..7, 3..7, 4..6);
    tree.edit_text_field(field, &[ed(1, 1, "XYZ"), ed(8, 10, "")], None, false)
        .unwrap();
    assert_eq!(field_state(&tree, field).content, "aXYZb\ncdef\n");
    assert_eq!(ranges(&tree, field), (vec![6..10], vec![6..10], vec![7..9]));
}

#[test]
fn an_edit_call_is_one_undo_step_that_restores_text_and_selection() {
    let (mut tree, _root, field) = history_scene("hello world");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.selection_anchor = Some(2);
        state.cursor = 4;
    }
    tree.edit_text_field(
        field,
        &[ed(0, 5, "HELLO"), ed(6, 11, "WORLD"), ed(5, 5, ",")],
        Some((12, 12)),
        false,
    )
    .unwrap();
    assert_eq!(
        text_and_caret(&tree, field),
        ("HELLO, WORLD".to_string(), 12, None)
    );
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (1, 0)
    );
    assert!(tree.undo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("hello world".to_string(), 4, Some(2)),
        "all three edits and the selection from before the call"
    );
    assert!(!field_state(&tree, field).can_undo());
    assert!(tree.redo_text_field(field));
    assert_eq!(
        text_and_caret(&tree, field),
        ("HELLO, WORLD".to_string(), 12, None)
    );
}

#[test]
fn an_edit_call_never_merges_with_typing_and_group_merge_joins_only_another_edit_call() {
    let (mut tree, root, field) = history_scene("");
    let (t0, mut clock) = (Instant::now(), 0);
    type_run(&mut tree, root, t0, &mut clock, "ab");
    // Right after typing, still a step of its own.
    tree.edit_text_field(field, &[ed(2, 2, "!")], None, true)
        .unwrap();
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (2, 0)
    );
    // The same group joins: same clock, the caret where the last one left it.
    tree.edit_text_field(field, &[ed(3, 3, "?")], None, true)
        .unwrap();
    assert_eq!(field_state(&tree, field).content, "ab!?");
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (2, 0)
    );
    // group "new" never joins.
    tree.edit_text_field(field, &[ed(4, 4, "#")], None, false)
        .unwrap();
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (3, 0)
    );
    // A caret move splits a merge, and so does a pause of 400 ms.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = 0;
    }
    tree.edit_text_field(field, &[ed(0, 0, "1")], None, true)
        .unwrap();
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (4, 0)
    );
    tree.dispatch(root, InputEvent::PointerLeft, ms(t0, clock + 500));
    tree.edit_text_field(field, &[ed(0, 0, "2")], None, true)
        .unwrap();
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (5, 0)
    );
    // Typing right after a merged edit does not join it either.
    tree.dispatch(root, InputEvent::TextInput("t".into()), ms(t0, clock + 510));
    assert_eq!(
        field_state(&tree, field).history.as_ref().unwrap().len(),
        (6, 0)
    );
    // One undo takes back the joined pair at once.
    let (mut tree, _root, field) = history_scene("");
    tree.edit_text_field(field, &[ed(0, 0, "a")], None, true)
        .unwrap();
    tree.edit_text_field(field, &[ed(1, 1, "b")], None, true)
        .unwrap();
    assert!(tree.undo_text_field(field));
    assert_eq!(text_and_caret(&tree, field), (String::new(), 0, None));
}

#[test]
fn a_read_only_input_refuses_an_edit_call_and_so_does_a_too_long_result() {
    let (mut tree, _root, field) = history_scene("abc");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.read_only = true;
    }
    let err = tree
        .edit_text_field(field, &[ed(0, 0, "x")], None, false)
        .unwrap_err();
    assert_eq!(err.to_string(), "text_input is read_only");
    assert_eq!(field_state(&tree, field).content, "abc");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.read_only = false;
        state.max_length = Some(4);
    }
    // Four characters fit, five do not; characters, not bytes.
    tree.edit_text_field(field, &[ed(0, 0, "\u{e9}")], None, false)
        .unwrap();
    let err = tree
        .edit_text_field(field, &[ed(0, 0, "x")], None, false)
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "the edit would make the text 5 characters long, past max_length 4"
    );
    assert_eq!(field_state(&tree, field).content, "\u{e9}abc");
    // A replacement that does not grow it is fine.
    tree.edit_text_field(field, &[ed(2, 3, "xy"), ed(0, 2, "")], None, false)
        .unwrap();
    assert_eq!(field_state(&tree, field).content, "xybc");
}

#[test]
#[allow(clippy::type_complexity)]
fn a_refused_edit_call_leaves_the_text_the_selection_the_ranges_and_the_history_alone() {
    let (mut tree, _root, field) = ranged_scene("ab\u{e9}cd", 2, 0..2, 0..2, 0..2);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.set_history(true);
        state.selection_anchor = Some(1);
    }
    let bad: [(Vec<(usize, usize, String)>, Option<(usize, usize)>); 6] = [
        (vec![ed(0, 1, "x"), ed(0, 99, "y")], None),
        (vec![ed(0, 1, "x"), ed(3, 4, "y")], None),
        (vec![ed(0, 3, "x"), ed(2, 4, "y")], None),
        (vec![ed(3, 2, "x")], None),
        (vec![ed(0, 1, "x")], Some((0, 99))),
        (vec![ed(0, 1, "\u{e9}")], Some((1, 2))), // inside the new two-byte character
    ];
    for (edits, selection) in bad {
        assert!(
            tree.edit_text_field(field, &edits, selection, false)
                .is_err(),
            "{edits:?}"
        );
        assert_eq!(
            text_and_caret(&tree, field),
            ("ab\u{e9}cd".to_string(), 2, Some(1))
        );
        assert_eq!(ranges(&tree, field), (vec![0..2], vec![0..2], vec![0..2]));
        assert!(!field_state(&tree, field).can_undo());
    }
}

#[test]
fn an_edit_call_with_no_edits_only_sets_the_selection_and_records_nothing() {
    let (mut tree, _root, field) = history_scene("abc");
    let changed = tree
        .edit_text_field(field, &[], Some((1, 2)), false)
        .unwrap();
    assert!(!changed);
    assert_eq!(
        text_and_caret(&tree, field),
        ("abc".to_string(), 2, Some(1))
    );
    assert!(!field_state(&tree, field).can_undo());
    // An empty insertion is not an edit either.
    tree.edit_text_field(field, &[ed(1, 1, "")], None, false)
        .unwrap();
    assert!(!field_state(&tree, field).can_undo());
}

#[test]
fn an_edit_call_notes_the_caret_move_and_works_without_a_history() {
    let (mut tree, _root, field) = multiline_field_scene("abc");
    tree.take_caret_changes();
    tree.edit_text_field(field, &[ed(0, 0, "XY")], None, false)
        .unwrap();
    assert_eq!(text_and_caret(&tree, field), ("XYabc".to_string(), 5, None));
    assert_eq!(tree.take_caret_changes().len(), 1);
    assert!(field_state(&tree, field).history.is_none());
}

/// Perf (F7): what the window's per-event steps ask the tree about its text inputs looks at the
/// text inputs, not at every node, and the text of an input is hashed once per change.
mod event_sweeps {
    use super::*;
    use std::hash::{Hash, Hasher};

    fn paint() -> PaintProperties {
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0)
    }

    fn rects(tree: &mut Tree, parent: NodeId, n: usize) {
        for _ in 0..n {
            let rect = tree.insert(NodeKind::Rect, Style::default(), paint());
            tree.add_child(parent, rect);
        }
    }

    fn input(tree: &mut Tree, parent: NodeId, content: &str) -> NodeId {
        let kind = NodeKind::TextField(Box::new(TextFieldState::new(
            content, "Roboto", 400.0, 16.0,
        )));
        let id = tree.insert(kind, Style::default(), paint());
        tree.add_child(parent, id);
        id
    }

    /// Makes `shaped_fields` list input `id` (or not): a `wrap` change waiting for the renderer.
    fn wanted(tree: &mut Tree, id: NodeId, on: bool) {
        let NodeKind::TextField(state) = &mut tree.get_mut(id).unwrap().kind else {
            panic!("expected a TextField node");
        };
        state.scroll_anchor = on.then_some(crate::ScrollAnchor {
            horizontal: 0.0,
            vertical: 0.0,
            wrap: Some(false),
            overflow: None,
        });
    }

    /// One `shaped_fields` call: the inputs it lists (sorted: the order of a set of ids is not
    /// the point), and how many nodes it looked at.
    fn listed(tree: &Tree) -> (Vec<NodeId>, u64) {
        let before = tree.sweep_stats();
        let mut ids = tree.shaped_fields();
        let after = tree.sweep_stats();
        assert_eq!(after.shaped_fields_calls - before.shaped_fields_calls, 1);
        ids.sort();
        (
            ids,
            after.shaped_fields_nodes_visited - before.shaped_fields_nodes_visited,
        )
    }

    fn sorted(mut ids: Vec<NodeId>) -> Vec<NodeId> {
        ids.sort();
        ids
    }

    #[test]
    fn shaped_fields_looks_at_the_text_inputs_and_not_at_the_other_nodes() {
        let mut tree = Tree::new();
        let root = tree.insert(NodeKind::Container, Style::default(), paint());
        rects(&mut tree, root, 500);
        assert_eq!(listed(&tree), (vec![], 0), "no input: nothing to look at");

        let a = input(&mut tree, root, "a");
        rects(&mut tree, root, 100);
        let b = input(&mut tree, root, "b");
        assert!(tree.node_count() > 600);
        // Two inputs, neither wants shaping: both are looked at, and only they.
        assert_eq!(listed(&tree), (vec![], 2));
        wanted(&mut tree, b, true);
        assert_eq!(listed(&tree), (vec![b], 2));
        wanted(&mut tree, a, true);
        assert_eq!(listed(&tree), (sorted(vec![a, b]), 2));
        // The condition is the one it was: an anchor ending takes the input out of the list.
        wanted(&mut tree, a, false);
        assert_eq!(listed(&tree), (vec![b], 2));
    }

    #[test]
    fn the_text_inputs_follow_adding_and_removing_them_and_whole_subtrees() {
        let mut tree = Tree::new();
        let root = tree.insert(NodeKind::Container, Style::default(), paint());
        rects(&mut tree, root, 50);
        let a = input(&mut tree, root, "a");
        let b = input(&mut tree, root, "b");
        wanted(&mut tree, a, true);
        wanted(&mut tree, b, true);
        assert_eq!(listed(&tree), (sorted(vec![a, b]), 2));

        // A removed input leaves the set, and a new one made in its slot does not inherit it.
        assert!(tree.remove(a));
        assert_eq!(listed(&tree), (vec![b], 1));
        let c = input(&mut tree, root, "c");
        assert_ne!(a, c, "a new id for the reused slot");
        wanted(&mut tree, c, true);
        assert_eq!(listed(&tree), (sorted(vec![b, c]), 2));

        // Removing a parent removes the inputs under it, however deep.
        let group = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(root, group);
        let inner = tree.insert(NodeKind::Container, Style::default(), paint());
        tree.add_child(group, inner);
        let (d, e) = (input(&mut tree, group, "d"), input(&mut tree, inner, "e"));
        wanted(&mut tree, d, true);
        wanted(&mut tree, e, true);
        assert_eq!(listed(&tree), (sorted(vec![b, c, d, e]), 4));
        assert!(tree.remove(group));
        assert_eq!(listed(&tree), (sorted(vec![b, c]), 2));

        // Detaching is not removing: the input stays in the tree, and in the list.
        tree.detach(root, b);
        assert_eq!(listed(&tree), (sorted(vec![b, c]), 2));
        assert!(tree.remove(b) && tree.remove(c));
        assert_eq!(listed(&tree), (vec![], 0));
    }

    #[test]
    fn bar_fields_looks_at_the_text_inputs_too() {
        use crate::scrollbar_props::{Prop, Show, Value};
        let mut tree = Tree::new();
        let root = tree.insert(NodeKind::Container, Style::default(), paint());
        rects(&mut tree, root, 200);
        assert!(tree.bar_fields().is_empty());
        let (plain, barred) = (
            input(&mut tree, root, "plain"),
            input(&mut tree, root, "barred"),
        );
        let NodeKind::TextField(state) = &mut tree.get_mut(barred).unwrap().kind else {
            panic!("expected a TextField node");
        };
        state.multiline = true;
        assert!(
            state
                .bar
                .settings
                .set(Prop::Show, Some(Value::Choice(Show::Always.index())))
        );
        assert_eq!(tree.bar_fields(), vec![barred]);
        assert!(tree.remove(barred));
        assert!(tree.bar_fields().is_empty());
        assert!(tree.remove(plain));
    }

    /// The set is kept at insertion and removal, as `image_ids` is: a node whose kind is replaced
    /// afterwards would be missed or listed stale. Nothing replaces a kind, and a debug build says
    /// so if something does.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a node's kind was changed")]
    fn a_node_that_becomes_a_text_input_after_it_was_made_is_caught_in_a_debug_build() {
        let mut tree = Tree::new();
        let root = tree.insert(NodeKind::Container, Style::default(), paint());
        input(&mut tree, root, "a");
        let rect = tree.insert(NodeKind::Rect, Style::default(), paint());
        tree.add_child(root, rect);
        tree.get_mut(rect).unwrap().kind =
            NodeKind::TextField(Box::new(TextFieldState::new("", "Roboto", 400.0, 16.0)));
        tree.shaped_fields();
    }

    /// What `FieldText::hash64` must say about `text`, worked out apart from it.
    fn hash_of(text: &str) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        h.finish() | 1
    }

    /// Takes the hash of the input's text (as the text renderer's stamps do), runs `change`, and
    /// checks that the text changed, the hash kept was forgotten, and the next is the new text's.
    fn forgets(
        name: &str,
        scene: (Tree, NodeId, NodeId),
        change: impl FnOnce(&mut Tree, NodeId, NodeId),
    ) {
        let (mut tree, root, field) = scene;
        let before = field_state(&tree, field).content.clone();
        let kept = field_state(&tree, field).content.hash64();
        assert_eq!(kept, hash_of(&before), "{name}: the hash is the text's");
        assert!(!field_state(&tree, field).content.hash_pending(), "{name}");
        change(&mut tree, root, field);
        let state = field_state(&tree, field);
        assert_ne!(state.content, before, "{name}: the text changed");
        assert!(
            state.content.hash_pending(),
            "{name}: the change must forget the hash kept for the old text"
        );
        assert_eq!(
            state.content.hash64(),
            hash_of(&state.content),
            "{name}: the new hash is the new text's"
        );
        assert_ne!(state.content.hash64(), kept, "{name}");
    }

    fn text_input(tree: &mut Tree, root: NodeId, text: &str) {
        tree.dispatch(
            root,
            InputEvent::TextInput(text.to_string()),
            Instant::now(),
        );
    }

    fn typed(text: &str) -> (Tree, NodeId, NodeId) {
        let (mut tree, root, field) = history_scene("");
        let (t0, mut clock) = (Instant::now(), 0);
        type_run(&mut tree, root, t0, &mut clock, text);
        (tree, root, field)
    }

    #[test]
    fn every_way_the_text_of_an_input_changes_forgets_the_hash_kept_for_it() {
        let scene = || multiline_field_scene("hello world");
        forgets("typing", scene(), |t, root, _| text_input(t, root, "x"));
        forgets("paste", scene(), |t, root, _| {
            t.dispatch(root, InputEvent::PasteRequested, Instant::now());
            text_input(t, root, "pasted\ntext");
        });
        forgets("backspace", scene(), |t, root, _| {
            dispatch_key(t, root, Key::Backspace);
        });
        forgets("delete", scene(), |t, root, _| {
            dispatch_key(t, root, Key::Home);
            dispatch_key(t, root, Key::Delete);
        });
        forgets("space", scene(), |t, root, _| {
            dispatch_key(t, root, Key::Space);
        });
        forgets("enter", scene(), |t, root, _| {
            dispatch_key(t, root, Key::Enter);
        });
        forgets("tab", scene(), |t, root, _| {
            dispatch_key(t, root, Key::Tab);
        });
        forgets("cut", scene(), |t, _, field| {
            assert!(t.select_all_text_field(field));
            assert_eq!(
                t.cut_text_field_selection(field).as_deref(),
                Some("hello world")
            );
        });
        forgets("typing over a selection", scene(), |t, root, field| {
            assert!(t.select_all_text_field(field));
            text_input(t, root, "z");
        });
        forgets("overwrite", scene(), |t, root, field| {
            let NodeKind::TextField(state) = &mut t.get_mut(field).unwrap().kind else {
                panic!("expected a TextField node");
            };
            state.overwrite = true;
            dispatch_key(t, root, Key::Home);
            text_input(t, root, "J");
        });
        forgets("an IME commit", scene(), |t, root, _| {
            t.dispatch(
                root,
                InputEvent::ImePreedit("にほん".to_string(), None),
                Instant::now(),
            );
            t.dispatch(
                root,
                InputEvent::ImePreedit(String::new(), None),
                Instant::now(),
            );
            text_input(t, root, "日本");
        });
        forgets("undo", typed("abc"), |t, _, field| {
            assert!(t.undo_text_field(field));
        });
        let mut undone = typed("abc");
        assert!(undone.0.undo_text_field(undone.2));
        forgets("redo", undone, |t, _, field| {
            assert!(t.redo_text_field(field));
        });
        forgets("edit()", scene(), |t, _, field| {
            assert!(
                t.edit_text_field(field, &[ed(0, 5, "HELLO"), ed(6, 6, ">")], None, false)
                    .unwrap()
            );
        });
        // The state's own ways to change the text, and the `String` the field derefs to.
        let through = |change: fn(&mut TextFieldState)| {
            move |t: &mut Tree, _: NodeId, field: NodeId| {
                let NodeKind::TextField(state) = &mut t.get_mut(field).unwrap().kind else {
                    panic!("expected a TextField node");
                };
                change(state);
            }
        };
        forgets(
            "set the text",
            scene(),
            through(|s| s.content.set("another")),
        );
        forgets("splice", scene(), through(|s| s.splice(0..5, "J")));
        forgets("insert", scene(), through(|s| s.insert(0, "x")));
        forgets("undo_edit", scene(), through(|s| s.undo_edit(0, "x", None)));
        forgets("push", scene(), through(|s| s.content.push('!')));
        forgets("clear", scene(), through(|s| s.content.clear()));
        forgets(
            "replace_range of the same length",
            scene(),
            through(|s| s.content.replace_range(0..1, "J")),
        );
        forgets(
            "replacing the whole field text",
            scene(),
            through(|s| s.content = "another".into()),
        );
    }

    #[test]
    fn events_that_edit_nothing_keep_the_hash_of_the_text() {
        let (mut tree, root, field) = multiline_field_scene("hello world\nsecond line\nthird");
        {
            let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
                panic!("expected a TextField node");
            };
            state.set_history(true);
        }
        tree.compute_layout(
            root,
            Size {
                width: AvailableSpace::Definite(400.0),
                height: AvailableSpace::Definite(300.0),
            },
        );
        let kept = field_state(&tree, field).content.hash64();
        let still = |tree: &Tree, what: &str| {
            let content = &field_state(tree, field).content;
            assert!(!content.hash_pending(), "{what} forgot the hash");
            assert_eq!(content.hash64(), kept, "{what}");
        };
        let at = |x: f64, y: f64| Point::new(x, y);
        for (what, event) in [
            (
                "a pointer move",
                InputEvent::PointerMoved {
                    position: at(30.0, 10.0),
                },
            ),
            (
                "a pointer move away",
                InputEvent::PointerMoved {
                    position: at(900.0, 900.0),
                },
            ),
            (
                "ArrowLeft",
                InputEvent::KeyPressed {
                    key: Key::ArrowLeft,
                    shift: false,
                },
            ),
            (
                "ArrowUp",
                InputEvent::KeyPressed {
                    key: Key::ArrowUp,
                    shift: false,
                },
            ),
            (
                "Home",
                InputEvent::KeyPressed {
                    key: Key::Home,
                    shift: false,
                },
            ),
            (
                "End",
                InputEvent::KeyPressed {
                    key: Key::End,
                    shift: false,
                },
            ),
            (
                "Shift+ArrowRight",
                InputEvent::KeyPressed {
                    key: Key::ArrowRight,
                    shift: true,
                },
            ),
            (
                "Insert",
                InputEvent::KeyPressed {
                    key: Key::Insert,
                    shift: false,
                },
            ),
            (
                "a composition",
                InputEvent::ImePreedit("に".to_string(), Some((0, 3))),
            ),
            (
                "the composition ending",
                InputEvent::ImePreedit(String::new(), None),
            ),
            ("Copy", InputEvent::Copy),
            (
                "a wheel step",
                InputEvent::Scroll {
                    delta: ScrollDelta::Pixels(0.0, -40.0),
                    position: at(30.0, 10.0),
                },
            ),
        ] {
            tree.dispatch(root, event, Instant::now());
            still(&tree, what);
        }
        assert!(tree.set_text_field_cursor(field, 3));
        still(&tree, "set_text_field_cursor");
        assert!(tree.select_all_text_field(field));
        still(&tree, "select_all_text_field");
        assert!(tree.extend_text_field_selection(field, 2));
        still(&tree, "extend_text_field_selection");
        assert_eq!(tree.text_field_selected_text(field).as_deref(), Some("he"));
        still(&tree, "reading the selection");
        tree.set_text_field_scroll(field, 3.0, 4.0, 5);
        still(&tree, "set_text_field_scroll");
        tree.set_text_field_extent(field, (10.0, 20.0), 6);
        still(&tree, "set_text_field_extent");
        tree.shaped_fields();
        tree.bar_fields();
        still(&tree, "the sweeps");
    }
}

/// Direction PR 2: visual caret keys in text with a right-to-left character, and the
/// accessibility runs' text direction.
mod bidi_caret {
    use super::*;
    use crate::input::Modifiers;
    use std::sync::{Arc, Mutex};

    const HEBREW: &str = "\u{5E9}\u{5DC}\u{5D5}\u{5DD}";

    #[test]
    fn bidi_caret_field_text_knows_whether_it_has_a_right_to_left_character() {
        let mut text = crate::FieldText::new("abc");
        assert!(!text.has_rtl());
        text.push('\u{5D0}');
        assert!(text.has_rtl(), "a change through DerefMut is seen");
        text.set("plain");
        assert!(!text.has_rtl(), "so is a set");
        for c in [
            '\u{627}',
            '\u{200F}',
            '\u{202E}',
            '\u{2067}',
            '\u{FB1D}',
            '\u{10800}',
        ] {
            text.set(c.to_string());
            assert!(text.has_rtl(), "{c:?}");
        }
        text.set("日本語 émoji 😀 e\u{301} \u{200D}");
        assert!(!text.has_rtl());
    }

    type Log = Arc<Mutex<Vec<RowQuery>>>;

    /// A focused field with `content`, caret at `cursor`, and a `FieldRows` that records each
    /// query and answers `answer`.
    fn rig(content: &str, cursor: usize, answer: Option<RowAnswer>) -> (Tree, NodeId, NodeId, Log) {
        let (mut tree, root, field) = text_field_scene(content);
        let log: Log = Arc::default();
        let seen = log.clone();
        tree.set_field_rows(Box::new(move |_, _, query| {
            seen.lock().unwrap().push(query);
            answer
        }));
        let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
            unreachable!()
        };
        state.cursor = cursor;
        (tree, root, field, log)
    }

    fn answer(offset: usize, upstream: bool) -> Option<RowAnswer> {
        Some(RowAnswer {
            offset,
            goal_x: 0.0,
            moved: true,
            upstream,
        })
    }

    #[test]
    fn bidi_caret_left_to_right_text_never_asks_the_layout() {
        let (mut tree, root, field, log) = rig("abc \u{1F600} e\u{301}", 0, answer(9, false));
        for _ in 0..3 {
            dispatch_key(&mut tree, root, Key::ArrowRight);
        }
        dispatch_shift_key(&mut tree, root, Key::ArrowRight);
        dispatch_key(&mut tree, root, Key::ArrowLeft);
        assert!(log.lock().unwrap().is_empty());
        assert_eq!(field_state(&tree, field).cursor, 3);
    }

    #[test]
    fn bidi_caret_arrows_in_text_with_rtl_ask_the_layout_and_keep_its_affinity() {
        let content = format!("ab{HEBREW}");
        let (mut tree, root, field, log) = rig(&content, 0, answer(4, true));
        dispatch_key(&mut tree, root, Key::ArrowRight);
        let state = field_state(&tree, field);
        assert_eq!((state.cursor, state.selection_anchor), (4, None));
        assert_eq!(state.caret_upstream, Some(4));

        dispatch_shift_key(&mut tree, root, Key::ArrowLeft);
        let state = field_state(&tree, field);
        assert_eq!(state.selection_anchor, Some(4), "Shift keeps the anchor");

        tree.set_held_modifiers(Modifiers {
            ctrl: true,
            ..Modifiers::default()
        });
        dispatch_key(&mut tree, root, Key::ArrowRight);
        tree.set_held_modifiers(Modifiers::default());
        let state = field_state(&tree, field);
        assert_eq!(
            state.selection_anchor, None,
            "no Shift: the selection is gone"
        );
        assert_eq!(
            *log.lock().unwrap(),
            [
                RowQuery::Visual {
                    right: true,
                    word: false,
                    extend: false
                },
                RowQuery::Visual {
                    right: false,
                    word: false,
                    extend: true
                },
                RowQuery::Visual {
                    right: true,
                    word: true,
                    extend: false
                },
            ]
        );
    }

    #[test]
    fn bidi_caret_a_caret_put_elsewhere_forgets_its_affinity() {
        let content = format!("ab{HEBREW}");
        let (mut tree, root, field, _) = rig(&content, 0, answer(4, true));
        dispatch_key(&mut tree, root, Key::ArrowRight);
        assert!(tree.set_text_field_cursor(field, 2));
        let state = field_state(&tree, field);
        assert_ne!(state.caret_upstream, Some(state.cursor));
        assert!(tree.set_text_field_cursor(field, 4));
        assert_eq!(field_state(&tree, field).caret_upstream, None, "a click");
        let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
            unreachable!()
        };
        state.caret_upstream = Some(state.cursor);
        state.splice(0..1, "x");
        assert_eq!(state.caret_upstream, None, "an edit forgets it");
    }

    #[test]
    fn bidi_caret_a_layout_that_cannot_answer_leaves_the_byte_move() {
        let content = format!("a{HEBREW}b");
        let (mut tree, root, field, log) = rig(&content, 1, None);
        dispatch_key(&mut tree, root, Key::ArrowRight);
        assert_eq!(field_state(&tree, field).cursor, 3, "one character on");
        dispatch_key(&mut tree, root, Key::ArrowLeft);
        assert_eq!(field_state(&tree, field).cursor, 1);
        assert_eq!(log.lock().unwrap().len(), 2, "it was asked both times");
    }

    fn text(tree: &mut Tree, content: &str) -> NodeId {
        tree.insert(
            NodeKind::Text(crate::TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 16.0,
                align: crate::TextAlign::Start,
                line_height: None,
                options: Default::default(),
            }),
            Style::default(),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
        )
    }

    /// Selectable static `content`, selection at 0, with a `FieldRows` that records each query
    /// and answers `answer`.
    fn static_rig(content: &str, answer: Option<RowAnswer>) -> (Tree, NodeId, Log) {
        let mut tree = Tree::new();
        let id = text(&mut tree, content);
        if let NodeKind::Text(state) = &mut tree.get_mut(id).unwrap().kind {
            state.options.selectable = true;
        }
        let log: Log = Arc::default();
        let seen = log.clone();
        tree.set_field_rows(Box::new(move |subject, _, query| {
            assert!(matches!(subject, RowSubject::Static { .. }));
            seen.lock().unwrap().push(query);
            answer
        }));
        assert!(tree.set_text_selection(id, 0, 0));
        (tree, id, log)
    }

    #[test]
    fn bidi_static_selection_left_to_right_text_never_asks_the_layout() {
        let (mut tree, _, log) = static_rig("abc \u{1F600} e\u{301}", answer(9, false));
        for _ in 0..3 {
            tree.extend_static_selection(Key::ArrowRight);
        }
        tree.extend_static_selection_by(Key::ArrowRight, true);
        tree.extend_static_selection(Key::ArrowLeft);
        assert!(log.lock().unwrap().is_empty());
        assert_eq!(tree.static_selection_ends().unwrap().1.1, 3);
    }

    #[test]
    fn bidi_static_selection_in_text_with_rtl_takes_the_layouts_place_and_side() {
        let content = format!("ab{HEBREW}");
        let (mut tree, id, log) = static_rig(&content, answer(4, true));
        assert!(tree.extend_static_selection(Key::ArrowRight));
        assert_eq!(tree.static_selection_ends().unwrap(), ((id, 0), (id, 4)));
        assert_eq!(tree.static_selection.focus_upstream, Some((id, 4)));
        assert_eq!(tree.static_selected_text().as_deref(), Some("ab\u{5E9}"));
        assert!(tree.extend_static_selection_by(Key::ArrowLeft, true));
        assert_eq!(
            *log.lock().unwrap(),
            [
                RowQuery::Visual {
                    right: true,
                    word: false,
                    extend: true
                },
                RowQuery::Visual {
                    right: false,
                    word: true,
                    extend: true
                },
            ]
        );
        // Home and End stay logical, and a selection put elsewhere forgets the side.
        assert!(tree.extend_static_selection(Key::Home));
        assert_eq!(tree.static_selection_ends().unwrap().1, (id, 0));
        assert_eq!(log.lock().unwrap().len(), 2);
        assert!(tree.set_text_selection(id, 0, 4));
        assert_ne!(tree.static_selection.focus_upstream, Some((id, 4)));
    }

    #[test]
    fn bidi_static_selection_a_layout_that_cannot_answer_leaves_the_byte_move() {
        let content = format!("a{HEBREW}b");
        let (mut tree, id, log) = static_rig(&content, None);
        assert!(tree.set_text_selection(id, 0, 1));
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(tree.static_selection_ends().unwrap().1.1, 3);
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    /// Two selectable texts, `first` then `second`, the callback saying it cannot move.
    fn pair(first: &str, second: &str, upstream: bool) -> (Tree, NodeId, NodeId) {
        let (mut tree, a, _) = static_rig(
            first,
            Some(RowAnswer {
                offset: 0,
                goal_x: 0.0,
                moved: false,
                upstream,
            }),
        );
        let b = text(&mut tree, second);
        if let NodeKind::Text(state) = &mut tree.get_mut(b).unwrap().kind {
            state.options.selectable = true;
        }
        let root = tree.insert(
            NodeKind::Container,
            Style::default(),
            PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0),
        );
        tree.add_child(root, a);
        tree.add_child(root, b);
        (tree, a, b)
    }

    #[test]
    fn bidi_static_selection_at_a_visual_end_continues_by_the_logical_end() {
        // The Hebrew text is second: its logical start is its visual right edge.
        let (mut tree, a, b) = pair("first", HEBREW, false);
        assert!(tree.set_text_selection(b, 0, 0));
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(
            tree.static_selection_ends().unwrap().1,
            (a, 5),
            "Right at the logical start goes back into the previous text"
        );
        // And at its logical end (the visual left edge), Left goes on into the next text.
        let (mut tree, a, b) = pair(HEBREW, "next", false);
        let end = HEBREW.len();
        assert!(tree.set_text_selection(a, end, end));
        tree.extend_static_selection(Key::ArrowLeft);
        assert_eq!(tree.static_selection_ends().unwrap().1, (b, 0));
        // In the middle of the text, or with no neighbor, it stays.
        let (mut tree, a, _) = pair(HEBREW, "next", false);
        assert!(tree.set_text_selection(a, 2, 2));
        tree.extend_static_selection(Key::ArrowLeft);
        assert_eq!(tree.static_selection_ends().unwrap().1, (a, 2));
        assert!(tree.set_text_selection(a, 0, 0));
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(tree.static_selection_ends().unwrap().1, (a, 0));
    }

    #[test]
    fn bidi_static_selection_a_blocked_press_keeps_the_side() {
        let (mut tree, a, _) = pair(HEBREW, "next", false);
        // The moving end sits on the upstream side of offset 0, with nowhere to go.
        assert!(tree.set_text_selection(a, 0, 0));
        tree.static_selection.focus_upstream = Some((a, 0));
        tree.extend_static_selection(Key::ArrowRight);
        assert_eq!(tree.static_selection.focus_upstream, Some((a, 0)));
    }

    /// A line of 12 characters, 10 wide each: `abc ` left to right, the four Hebrew letters
    /// (logical order ש ל ו ם) drawn right to left over x 40..80, then ` def`.
    fn mixed_line() -> AccessLine {
        let mut chars = vec![(0.0, 10.0), (10.0, 10.0), (20.0, 10.0), (30.0, 10.0)];
        chars.extend([(70.0, 10.0), (60.0, 10.0), (50.0, 10.0), (40.0, 10.0)]);
        chars.extend([(80.0, 10.0), (90.0, 10.0), (100.0, 10.0), (110.0, 10.0)]);
        AccessLine {
            start: 0,
            end: 16,
            x0: 0.0,
            y0: 0.0,
            x1: 120.0,
            y1: 20.0,
            chars,
            rtl: vec![4..12],
        }
    }

    fn text_node(content: &str) -> (Tree, NodeId) {
        let mut tree = Tree::new();
        let id = tree.insert(
            NodeKind::Text(crate::TextState {
                content: content.to_string(),
                font_family: "Roboto".to_string(),
                font_weight: 400.0,
                font_size: 20.0,
                align: crate::TextAlign::Start,
                line_height: None,
                options: crate::TextOptions {
                    selectable: true,
                    ..Default::default()
                },
            }),
            Style {
                size: Size {
                    width: length(200.0),
                    height: length(40.0),
                },
                ..Default::default()
            },
            PaintProperties::new(Color::from_rgba8(255, 255, 255, 255), 0.0, 1.0),
        );
        tree.compute_layout(
            id,
            Size {
                width: taffy::prelude::AvailableSpace::Definite(200.0),
                height: taffy::prelude::AvailableSpace::Definite(40.0),
            },
        );
        (tree, id)
    }

    fn runs(tree: &Tree, id: NodeId) -> Vec<accesskit::Node> {
        tree.build_access_update(id)
            .nodes
            .into_iter()
            .filter(|(_, n)| n.role() == accesskit::Role::TextRun)
            .map(|(_, n)| n)
            .collect()
    }

    #[test]
    fn bidi_caret_a_line_with_a_right_to_left_stretch_is_three_runs_with_their_own_direction() {
        let content = format!("abc {HEBREW} def");
        let (mut tree, id) = text_node(&content);
        tree.set_text_access_lines(std::collections::HashMap::from([(id, vec![mixed_line()])]));
        let runs = runs(&tree, id);
        let shown: Vec<_> = runs
            .iter()
            .map(|r| (r.value().unwrap().to_string(), r.text_direction().unwrap()))
            .collect();
        assert_eq!(
            shown,
            [
                ("abc ".to_string(), accesskit::TextDirection::LeftToRight),
                (HEBREW.to_string(), accesskit::TextDirection::RightToLeft),
                (" def".to_string(), accesskit::TextDirection::LeftToRight),
            ]
        );
        // Left to right: positions from the left edge. Right to left: from the right edge, so
        // the first letter in the text (the rightmost) is at 0 and the next 10 further left.
        assert_eq!(
            runs[0].character_positions().unwrap(),
            [0.0, 10.0, 20.0, 30.0]
        );
        assert_eq!(
            runs[1].character_positions().unwrap(),
            [0.0, 10.0, 20.0, 30.0]
        );
        assert_eq!(runs[1].character_widths().unwrap(), [10.0; 4]);
        assert_eq!(
            runs[2].character_positions().unwrap(),
            [0.0, 10.0, 20.0, 30.0]
        );
        let (a, b, c) = (
            runs[0].bounds().unwrap(),
            runs[1].bounds().unwrap(),
            runs[2].bounds().unwrap(),
        );
        assert_eq!((a.x0, a.x1), (0.0, 40.0));
        assert_eq!((b.x0, b.x1), (40.0, 80.0), "the Hebrew run's own box");
        assert_eq!((c.x0, c.x1), (80.0, 120.0));
    }

    #[test]
    fn bidi_caret_only_a_visual_key_leaves_the_caret_side_set() {
        let content = format!("ab{HEBREW}cd");
        for key in [
            Key::Home,
            Key::End,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::PageUp,
            Key::PageDown,
        ] {
            let (mut tree, root, field, _) = rig(&content, 0, answer(4, true));
            dispatch_key(&mut tree, root, Key::ArrowRight);
            assert_eq!(field_state(&tree, field).caret_upstream, Some(4));
            dispatch_key(&mut tree, root, key);
            assert_eq!(field_state(&tree, field).caret_upstream, None, "{key:?}");
        }
        // A byte move (a layout that cannot answer, or text with no right-to-left character
        // left) and a Ctrl+Home are not visual either.
        let (mut tree, root, field, _) = rig(&content, 0, answer(4, true));
        dispatch_key(&mut tree, root, Key::ArrowRight);
        let NodeKind::TextField(state) = &mut tree.get_mut(field).unwrap().kind else {
            unreachable!()
        };
        state.content.set("abcd");
        state.cursor = 2;
        state.caret_upstream = Some(2);
        dispatch_key(&mut tree, root, Key::ArrowLeft);
        let state = field_state(&tree, field);
        assert_eq!((state.cursor, state.caret_upstream), (1, None));
    }

    #[test]
    fn bidi_caret_a_zero_width_character_does_not_stretch_a_right_to_left_run() {
        let content = format!("{HEBREW}\n");
        let (mut tree, id) = text_node(&content);
        let mut chars = vec![(70.0, 10.0), (60.0, 10.0), (50.0, 10.0), (40.0, 10.0)];
        // The line break no cluster placed: at the line's end, no width.
        chars.push((120.0, 0.0));
        let line = AccessLine {
            start: 0,
            end: 9,
            x0: 0.0,
            y0: 0.0,
            x1: 120.0,
            y1: 20.0,
            chars,
            rtl: vec![0..9],
        };
        tree.set_text_access_lines(std::collections::HashMap::from([(id, vec![line])]));
        let runs = runs(&tree, id);
        assert_eq!(runs.len(), 1);
        let bounds = runs[0].bounds().unwrap();
        assert_eq!((bounds.x0, bounds.x1), (40.0, 80.0));
        let positions = runs[0].character_positions().unwrap();
        assert_eq!(&positions[..4], [0.0, 10.0, 20.0, 30.0]);
        assert!(
            positions.iter().all(|p| (0.0..=40.0).contains(p)),
            "{positions:?}"
        );
    }

    #[test]
    fn bidi_caret_a_line_with_no_right_to_left_stretch_is_one_left_to_right_run() {
        let (mut tree, id) = text_node("abcd");
        let line = AccessLine {
            start: 0,
            end: 4,
            x0: 0.0,
            y0: 0.0,
            x1: 40.0,
            y1: 20.0,
            chars: vec![(0.0, 10.0), (10.0, 10.0), (20.0, 10.0), (30.0, 10.0)],
            rtl: Vec::new(),
        };
        tree.set_text_access_lines(std::collections::HashMap::from([(id, vec![line])]));
        let runs = runs(&tree, id);
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0].text_direction(),
            Some(accesskit::TextDirection::LeftToRight)
        );
    }
}

/// "ab", an inline node, "cd" and another one, the cursor at `cursor`.
fn inline_scene(cursor: usize) -> (Tree, NodeId, NodeId) {
    let (mut tree, root, field) = multiline_field_scene("ab\u{FFFC}cd\u{FFFC}");
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.cursor = cursor;
        state.history = Some(Box::default());
        state.edit_hooks(|h| h.inline_nodes = vec![inline_node(2), inline_node(7)]);
    }
    (tree, root, field)
}

fn inline_node(offset: usize) -> crate::InlineNode {
    crate::InlineNode {
        offset,
        image: crate::ImageState::blank().image,
        width: 10.0,
        height: 10.0,
        alt: "a".to_string(),
    }
}

fn inline_offsets(tree: &Tree, field: NodeId) -> Vec<usize> {
    let state = field_state(tree, field);
    state.inline_nodes().iter().map(|n| n.offset).collect()
}

#[test]
fn an_edit_moves_inline_nodes_with_their_characters() {
    // Typing before the first one, and exactly at its offset, moves both.
    let (mut tree, root, field) = inline_scene(0);
    type_text(&mut tree, root, "xy");
    assert_eq!(inline_offsets(&tree, field), vec![4, 9]);
    let (mut tree, root, field) = inline_scene(2);
    type_text(&mut tree, root, "Q");
    assert_eq!(inline_offsets(&tree, field), vec![3, 8]);
    // Typing right after one leaves it and moves the later one.
    let (mut tree, root, field) = inline_scene(5);
    type_text(&mut tree, root, "Q");
    assert_eq!(inline_offsets(&tree, field), vec![2, 8]);
}

#[test]
fn deleting_an_inline_nodes_character_drops_it_and_undo_does_not_bring_it_back() {
    let (mut tree, root, field) = inline_scene(5);
    dispatch_key(&mut tree, root, Key::Backspace);
    assert_eq!(field_state(&tree, field).content, "abcd\u{FFFC}");
    assert_eq!(inline_offsets(&tree, field), vec![4]);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        assert!(state.undo());
    }
    assert_eq!(field_state(&tree, field).content, "ab\u{FFFC}cd\u{FFFC}");
    assert_eq!(inline_offsets(&tree, field), vec![7]);
}

#[test]
fn an_edit_over_every_inline_node_drops_the_hooks() {
    let (mut tree, _root, field) = inline_scene(0);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.splice(0..state.content.len(), "");
        assert!(state.editor.is_none());
    }
}

#[test]
fn a_replaced_content_keeps_only_the_inline_nodes_still_on_their_character() {
    let (mut tree, _root, field) = inline_scene(0);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.content.set("ab\u{FFFC}");
        state.drop_stale_inline_nodes();
    }
    assert_eq!(inline_offsets(&tree, field), vec![2]);
}

#[test]
fn an_inline_nodes_character_is_shaped_as_a_word_joiner_of_the_same_length() {
    let (mut tree, _root, field) = inline_scene(0);
    let state = field_state(&tree, field);
    assert_eq!(state.shown_content(), "ab\u{2060}cd\u{2060}");
    assert_eq!(state.shown_content().len(), state.content.len());
    // A U+FFFC with no entry is ordinary text.
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.edit_hooks(|h| h.inline_nodes = vec![inline_node(7)]);
        assert_eq!(state.shown_content(), "ab\u{FFFC}cd\u{2060}");
        state.edit_hooks(|h| h.inline_nodes.clear());
        assert!(matches!(
            state.shown_content(),
            std::borrow::Cow::Borrowed(_)
        ));
    }
}

/// The accessibility nodes of `field`'s children, in order: `(role, label, bounds)`.
fn field_children(
    tree: &Tree,
    root: NodeId,
    field: NodeId,
) -> Vec<(accesskit::Role, Option<String>, Option<accesskit::Rect>)> {
    let update = tree.build_access_update(root);
    let node = |id| {
        &update
            .nodes
            .iter()
            .find(|(n, _)| *n == id)
            .expect("in the update")
            .1
    };
    node(to_access_id(field))
        .children()
        .iter()
        .map(|&child| {
            let child = node(child);
            (
                child.role(),
                child.label().map(str::to_owned),
                child.bounds(),
            )
        })
        .collect()
}

#[test]
fn each_inline_node_is_an_image_child_with_its_alt_and_where_it_is_painted() {
    use accesskit::Role;
    use peniko::kurbo::Rect;

    let (mut tree, root, field) = inline_scene(0);
    let (_, style, _) = leaf(120.0, 32.0);
    tree.set_layout_style(field, style);
    let (_, style, _) = leaf(200.0, 100.0);
    tree.set_layout_style(root, style);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
    let bounds = field_children(&tree, root, field);
    // No renderer: no runs (the input is read by its value), and each image has the input's box.
    let roles: Vec<Role> = bounds.iter().map(|c| c.0).collect();
    assert_eq!(roles, [Role::Image, Role::Image]);
    let own = bounds[0].2.expect("bounds");
    assert_eq!(bounds[0].1.as_deref(), Some("a"));
    assert_eq!(bounds[0].2, bounds[1].2);

    // As painted, one inside the input and one scrolled past its top.
    tree.set_inline_access_rects(
        [(
            field,
            vec![
                (2, Rect::new(5.0, 2.0, 15.0, 12.0)),
                (7, Rect::new(5.0, -40.0, 15.0, -30.0)),
            ],
        )]
        .into(),
    );
    let children = field_children(&tree, root, field);
    let first = children[0].2.expect("bounds");
    assert_eq!(
        (first.x0, first.y0, first.x1, first.y1),
        (own.x0 + 5.0, own.y0 + 2.0, own.x0 + 15.0, own.y0 + 12.0)
    );
    let second = children[1].2.expect("bounds");
    assert_eq!((second.y0, second.y1), (own.y0, own.y0), "cut to the input");

    // One with no rectangle (a fold hides it) is left out.
    tree.set_inline_access_rects([(field, vec![(7, Rect::new(0.0, 0.0, 1.0, 1.0))])].into());
    assert_eq!(field_children(&tree, root, field).len(), 1);
}

#[test]
fn an_image_follows_the_row_its_character_is_in() {
    use accesskit::Role;

    let (mut tree, root, field) = inline_scene(0);
    let row = |start: usize, end: usize| AccessLine {
        start,
        end,
        x0: 0.0,
        y0: 0.0,
        x1: 1.0,
        y1: 1.0,
        chars: vec![
            (0.0, 1.0);
            field_state(&tree, field).content[start..end]
                .chars()
                .count()
        ],
        rtl: Vec::new(),
    };
    let lines = vec![row(0, 7), row(7, 10)];
    tree.set_text_access_lines([(field, lines)].into());
    let roles: Vec<Role> = field_children(&tree, root, field)
        .iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(
        roles,
        [Role::TextRun, Role::Image, Role::TextRun, Role::Image]
    );
}

#[test]
fn copy_gives_each_inline_nodes_alt_and_cut_removes_the_entries() {
    let (mut tree, _root, field) = inline_scene(0);
    let select = |tree: &mut Tree, anchor: usize, cursor: usize| {
        if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
            state.selection_anchor = Some(anchor);
            state.cursor = cursor;
        }
    };
    select(&mut tree, 10, 1);
    assert_eq!(tree.text_field_copy_text(field).as_deref(), Some("bacda"));
    assert_eq!(
        tree.text_field_selected_text(field).as_deref(),
        Some("b\u{FFFC}cd\u{FFFC}"),
        "the text itself is the content's"
    );
    select(&mut tree, 5, 2);
    if let NodeKind::TextField(state) = &mut tree.nodes[field].kind {
        state.edit_hooks(|h| h.inline_nodes[0].alt.clear());
    }
    assert_eq!(tree.text_field_copy_text(field).as_deref(), Some(""));
    select(&mut tree, 1, 6);
    tree.cut_text_field_selection(field);
    assert_eq!(field_state(&tree, field).content, "ad\u{FFFC}");
    assert_eq!(inline_offsets(&tree, field), vec![2]);
}

#[test]
fn paste_into_a_text_input_drops_every_object_replacement_character() {
    let (mut tree, _root, field) = inline_scene(0);
    tree.focused = None;
    assert_eq!(tree.pasted_text("x\u{FFFC}y"), "x\u{FFFC}y", "no input");
    tree.focused = Some(field);
    assert_eq!(tree.pasted_text("x\u{FFFC}y\u{FFFC}"), "xy");
    assert_eq!(tree.pasted_text("\u{FFFC}"), "");
}
