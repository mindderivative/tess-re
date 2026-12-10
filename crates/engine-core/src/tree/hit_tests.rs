//! Hit testing's cost: the walk skips what a clip hides, one pointer event asks the tree once,
//! and neither changes which node is hit -- compared, on random scenes, with a walk that
//! prunes nothing and keeps nothing.

use super::*;
use crate::ScrollViewState;
use peniko::Color;

impl Tree {
    /// The unpruned walk, kept to check the real one against: every node of every visible
    /// subtree is entered, a clipping node that excludes the point marks all that it
    /// holds as hidden instead of skipping it, and the transform is always inverted.
    fn hit_test_reference(
        &self,
        id: NodeId,
        point: Point,
        parent_transform: Affine,
        hidden: bool,
    ) -> Option<(NodeId, Point)> {
        let node = self.nodes.get(id)?;
        if !node.visible {
            return None;
        }
        let layout = self.layout(id);
        let (sx, sy) = self.scroll_shift(id);
        let composed = parent_transform
            * Affine::translate((
                f64::from(layout.location.x) + sx,
                f64::from(layout.location.y) + sy,
            ))
            * node
                .paint
                .local_transform(f64::from(layout.size.width), f64::from(layout.size.height));
        let local_point = composed.inverse() * point;
        let shows_children =
            !node.clips_children() || region::clip_contains(node, layout, local_point);
        let mut found = None;
        for &child in self.children_in_paint_order(id).iter().rev() {
            let hit = self.hit_test_reference(child, point, composed, hidden || !shows_children);
            if found.is_none() {
                found = hit;
            }
        }
        if found.is_some() {
            return found;
        }
        if hidden || node.hit_testable == Some(false) {
            return None;
        }
        self.claims_point(node, layout, local_point)
            .then_some((id, local_point))
    }

    fn reference(&self, root: NodeId, point: Point) -> Option<(NodeId, Point)> {
        self.hit_test_reference(root, point, Affine::IDENTITY, false)
    }
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (self.next() % 10_000) as f64 / 10_000.0 * (high - low)
    }
}

/// A node placed absolutely at `(x, y)` with a `w` x `h` box.
fn placed(x: f32, y: f32, w: f32, h: f32) -> Style {
    Style {
        position: Position::Absolute,
        inset: TaffyRect {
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

/// A `w` x `h` box in the flow.
fn placed_flow(w: f32, h: f32) -> Style {
    Style {
        size: Size {
            width: length(w),
            height: length(h),
        },
        ..Default::default()
    }
}

fn paint(radius: f64) -> PaintProperties {
    PaintProperties::new(Color::from_rgba8(90, 120, 200, 255), radius, 1.0)
}

fn layout(tree: &mut Tree, root: NodeId, width: f32, height: f32) {
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(width),
            height: AvailableSpace::Definite(height),
        },
    );
}

/// Adds up to a few children to `parent`, and their children down to `depth` 3: boxes that
/// overflow their parent, overlap, clip (some rounded), scroll, carry a transform, sit at a
/// z-index, are hidden, or opt out of hits.
fn grow(tree: &mut Tree, rng: &mut Rng, parent: NodeId, depth: u32, all: &mut Vec<NodeId>) {
    let count = if depth >= 3 {
        0
    } else {
        rng.below(4) + if depth == 0 { 2 } else { 0 }
    };
    for _ in 0..count {
        let (w, h) = (rng.range(10.0, 160.0), rng.range(10.0, 160.0));
        let (x, y) = (rng.range(-40.0, 260.0), rng.range(-40.0, 260.0));
        let kind = match rng.below(6) {
            0 => NodeKind::ScrollView(ScrollViewState::new(rng.below(2) == 0)),
            1 => NodeKind::Container,
            _ => NodeKind::Rect,
        };
        let radius = if rng.below(4) == 0 {
            rng.range(2.0, 30.0)
        } else {
            0.0
        };
        let mut look = paint(radius);
        look.clip_children = rng.below(3) == 0;
        let center = Point::new(w / 2.0, h / 2.0);
        match rng.below(6) {
            0 => look.transform.current = Affine::rotate_about(rng.range(-1.2, 1.2), center),
            1 => look.transform.current = Affine::scale(rng.range(0.5, 2.0)),
            2 => {
                look.transform.current = Affine::translate((rng.range(-30.0, 30.0), 12.5));
            }
            _ => {}
        }
        let id = tree.insert(kind, placed(x as f32, y as f32, w as f32, h as f32), look);
        tree.add_child(parent, id);
        let node = tree.get_mut(id).unwrap();
        node.z_index = rng.below(3) as i32 - 1;
        node.visible = rng.below(12) != 0;
        node.hit_testable = match rng.below(6) {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        all.push(id);
        grow(tree, rng, id, depth + 1, all);
    }
}

fn random_scene(seed: u64) -> (Tree, NodeId, Vec<NodeId>, Rng) {
    let mut rng = Rng(seed.wrapping_mul(7919).wrapping_add(17));
    let mut tree = Tree::new();
    let mut look = paint(0.0);
    look.clip_children = seed.is_multiple_of(3);
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(300.0),
                height: length(300.0),
            },
            ..Default::default()
        },
        look,
    );
    let mut all = Vec::new();
    grow(&mut tree, &mut rng, root, 0, &mut all);
    layout(&mut tree, root, 300.0, 300.0);
    // A scrolled view moves what it holds under the pointer.
    for &id in &all {
        if let Some(NodeKind::ScrollView(state)) = tree.get_mut(id).map(|n| &mut n.kind) {
            state.scroll.current = rng.range(0.0, 60.0);
            state.scroll_x.current = rng.range(0.0, 60.0);
        }
    }
    (tree, root, all, rng)
}

fn random_point(rng: &mut Rng) -> Point {
    Point::new(rng.range(-60.0, 360.0), rng.range(-60.0, 360.0))
}

#[test]
fn the_pruned_walk_and_the_kept_answer_hit_what_the_unpruned_walk_hits() {
    let mut hits = 0;
    let mut deep = 0;
    let mut misses = 0;
    for seed in 0..40 {
        let (tree, root, _all, mut rng) = random_scene(seed);
        for _ in 0..300 {
            let point = random_point(&mut rng);
            let want = tree.reference(root, point);
            assert_eq!(
                tree.hit_test_at(root, point, Affine::IDENTITY),
                want,
                "seed {seed}, point {point:?}: the walk"
            );
            // The first call walks, the second is answered from it.
            assert_eq!(tree.hit_test_local(root, point), want, "seed {seed}: kept");
            assert_eq!(
                tree.hit_test_local(root, point),
                want,
                "seed {seed}: reused"
            );
            assert_eq!(tree.hit_test(root, point), want.map(|(id, _)| id));
            if want.is_some() {
                hits += 1;
                deep += i32::from(want.is_some_and(|(id, _)| id != root));
            } else {
                misses += 1;
            }
        }
    }
    // The scenes are busy enough for both outcomes to be well represented.
    assert!(
        hits > 2000 && deep > 500 && misses > 100,
        "hits {hits}, below the root {deep}, misses {misses}"
    );
}

#[test]
fn a_change_to_any_node_drops_the_kept_answer() {
    for seed in 0..40 {
        let (mut tree, root, all, mut rng) = random_scene(seed);
        for round in 0..20 {
            let point = random_point(&mut rng);
            let before = tree.hit_test_local(root, point);
            if let Some((hit, _)) = before {
                // The node that was hit is hidden: the same question must not be answered
                // with it again.
                tree.get_mut(hit).unwrap().visible = false;
                let after = tree.hit_test_local(root, point);
                assert_ne!(after.map(|h| h.0), Some(hit), "seed {seed} round {round}");
                assert_eq!(after, tree.reference(root, point));
            }
            // Any other change: the answer is what a fresh walk finds.
            let id = all[rng.below(all.len() as u64) as usize];
            {
                let node = tree.get_mut(id).unwrap();
                match rng.below(5) {
                    0 => node.visible = !node.visible,
                    1 => node.hit_testable = Some(rng.below(2) == 0),
                    2 => node.paint.clip_children = !node.paint.clip_children,
                    3 => node.z_index = rng.below(3) as i32 - 1,
                    _ => {
                        node.paint.transform.current =
                            Affine::translate((rng.range(-40.0, 40.0), 0.0))
                    }
                }
            }
            for _ in 0..10 {
                let point = random_point(&mut rng);
                assert_eq!(
                    tree.hit_test_local(root, point),
                    tree.reference(root, point),
                    "seed {seed} round {round}"
                );
            }
        }
    }
}

#[test]
fn a_new_layout_drops_the_kept_answer() {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        placed(0.0, 0.0, 200.0, 200.0),
        paint(0.0),
    );
    let card = tree.insert(NodeKind::Rect, placed(10.0, 10.0, 50.0, 50.0), paint(0.0));
    tree.add_child(root, card);
    layout(&mut tree, root, 200.0, 200.0);
    let over_card = Point::new(30.0, 30.0);
    assert_eq!(tree.hit_test(root, over_card), Some(card));
    // `set_layout_style` also reaches the node, so lay out first, then look again: what is
    // under test is that the answer follows the layout, whatever dropped it.
    tree.set_layout_style(card, placed(120.0, 120.0, 50.0, 50.0));
    layout(&mut tree, root, 200.0, 200.0);
    assert_eq!(tree.hit_test(root, over_card), Some(root));
    assert_eq!(tree.hit_test(root, Point::new(140.0, 140.0)), Some(card));
}

/// A 300 x 400 window: two clipping panels of 900 small boxes each, the second beside the first,
/// and a `target` below them, painted last (so it is tested first). Returns
/// `(tree, root, panel_a, panel_b, target, first box of panel a, last box of panel a)`.
fn panels() -> (Tree, NodeId, NodeId, NodeId, NodeId, NodeId, NodeId) {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        placed(0.0, 0.0, 300.0, 400.0),
        paint(0.0),
    );
    let panel = |tree: &mut Tree, x: f32| {
        let mut look = paint(0.0);
        look.clip_children = true;
        let panel = tree.insert(NodeKind::Container, placed(x, 0.0, 90.0, 90.0), look);
        tree.add_child(root, panel);
        let mut first = None;
        let mut last = None;
        for i in 0..900_u32 {
            let cell = tree.insert(
                NodeKind::Rect,
                placed((i % 30 * 3) as f32, (i / 30 * 3) as f32, 3.0, 3.0),
                paint(0.0),
            );
            tree.add_child(panel, cell);
            first.get_or_insert(cell);
            last = Some(cell);
        }
        (panel, first.unwrap(), last.unwrap())
    };
    let (panel_a, first, last) = panel(&mut tree, 0.0);
    let (panel_b, _, _) = panel(&mut tree, 200.0);
    let target = tree.insert(NodeKind::Rect, placed(0.0, 200.0, 100.0, 100.0), paint(0.0));
    tree.add_child(root, target);
    layout(&mut tree, root, 300.0, 400.0);
    (tree, root, panel_a, panel_b, target, first, last)
}

#[test]
fn a_clipping_panel_that_excludes_the_point_is_not_entered() {
    let (tree, root, _a, _b, target, _first, _last) = panels();
    assert_eq!(tree.node_count(), 1 + 2 * 901 + 1);

    // On the target, painted last: the root and the target.
    let before = tree.hit_test_visits();
    assert_eq!(tree.hit_test(root, Point::new(50.0, 250.0)), Some(target));
    assert_eq!(tree.hit_test_visits() - before, 2);

    // On nothing but the root: the root, the target, and each panel once, though the
    // panels hold 1800 boxes between them.
    let before = tree.hit_test_visits();
    assert_eq!(tree.hit_test(root, Point::new(150.0, 150.0)), Some(root));
    assert_eq!(tree.hit_test_visits() - before, 4);
}

#[test]
fn a_point_in_a_clipping_panel_enters_only_that_panel() {
    let (tree, root, _a, _b, _target, first, last) = panels();

    // The last box is tested first: the root, the target, the other panel (not entered
    // further), this panel, and the box.
    let before = tree.hit_test_visits();
    assert_eq!(tree.hit_test(root, Point::new(88.5, 88.5)), Some(last));
    assert_eq!(tree.hit_test_visits() - before, 5);

    // The first box is tested last: all 900 boxes of this panel, none of the other's.
    let before = tree.hit_test_visits();
    assert_eq!(tree.hit_test(root, Point::new(1.5, 1.5)), Some(first));
    let visits = tree.hit_test_visits() - before;
    assert_eq!(visits, 4 + 900);
    assert!(visits < 1000, "the other panel's 900 boxes are not entered");
}

#[test]
fn a_node_that_does_not_clip_is_never_skipped_by_its_own_bounds() {
    // A small container with a child that overflows it far: the child is still hit.
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        placed(0.0, 0.0, 300.0, 300.0),
        paint(0.0),
    );
    let small = tree.insert(
        NodeKind::Container,
        placed(0.0, 0.0, 10.0, 10.0),
        paint(0.0),
    );
    let big = tree.insert(NodeKind::Rect, placed(0.0, 0.0, 200.0, 200.0), paint(0.0));
    tree.add_child(root, small);
    tree.add_child(small, big);
    layout(&mut tree, root, 300.0, 300.0);
    assert_eq!(tree.hit_test(root, Point::new(150.0, 150.0)), Some(big));
    // The same container, clipping: the child is cut off outside the 10 x 10 box.
    tree.get_mut(small).unwrap().paint.clip_children = true;
    assert_eq!(tree.hit_test(root, Point::new(150.0, 150.0)), Some(root));
    assert_eq!(tree.hit_test(root, Point::new(5.0, 5.0)), Some(big));
}

#[test]
fn an_answer_is_kept_until_something_changes_and_counted() {
    let (mut tree, root, _a, _b, target, _first, _last) = panels();
    let point = Point::new(50.0, 250.0);
    let (walks, reused, visits) = (
        tree.hit_test_walks(),
        tree.hit_test_reused(),
        tree.hit_test_visits(),
    );
    assert_eq!(tree.hit_test(root, point), Some(target));
    assert_eq!(tree.hit_test_local(root, point).map(|h| h.0), Some(target));
    assert_eq!(tree.hit_test_walks() - walks, 1);
    assert_eq!(tree.hit_test_reused() - reused, 1);
    assert_eq!(
        tree.hit_test_visits() - visits,
        2,
        "the second asks no node"
    );

    // Another point, and another root, are other questions; both are kept at once.
    let other = Point::new(150.0, 150.0);
    tree.hit_test(root, other);
    tree.hit_test(target, point);
    let walks = tree.hit_test_walks();
    tree.hit_test(root, point);
    tree.hit_test(root, other);
    tree.hit_test(target, point);
    assert_eq!(tree.hit_test_walks(), walks);

    // Reaching a node mutably, even to write what it already holds, asks again.
    tree.get_mut(target).unwrap().visible = true;
    tree.hit_test(root, point);
    assert_eq!(tree.hit_test_walks(), walks + 1);
}

/// A 300 x 300 window with a focused text input at (10, 10), `history` on or off.
fn focused_input(history: bool) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        placed(0.0, 0.0, 300.0, 300.0),
        paint(0.0),
    );
    let mut state = TextFieldState::new("hello", "Roboto", 400.0, 16.0);
    state.set_history(history);
    let field = tree.insert(
        NodeKind::TextField(Box::new(state)),
        placed(10.0, 10.0, 200.0, 100.0),
        paint(0.0),
    );
    tree.add_child(root, field);
    layout(&mut tree, root, 300.0, 300.0);
    tree.set_focus_to(field);
    (tree, root, field)
}

fn one_walk_per_pointer_move(history: bool) {
    let (mut tree, root, _field) = focused_input(history);
    let now = Instant::now();
    for (i, position) in [
        Point::new(50.0, 50.0),
        Point::new(60.0, 55.0),
        Point::new(250.0, 250.0),
    ]
    .into_iter()
    .enumerate()
    {
        let (walks, reused) = (tree.hit_test_walks(), tree.hit_test_reused());
        // What a window asks around `Tree::dispatch`: the listener target before it, hover
        // inside it, the text cursor and the pointer shape after it.
        let target = tree.hit_test_input(root, position);
        tree.dispatch(root, InputEvent::PointerMoved { position }, now);
        let text_cursor = tree.hit_test_local(root, position).map(|h| h.0);
        let shape = tree.hit_test(root, position);
        assert_eq!(text_cursor, target, "move {i}");
        assert_eq!(shape, target, "move {i}");
        assert_eq!(tree.hovered(), target, "move {i}");
        assert_eq!(tree.hit_test_walks() - walks, 1, "move {i}: one walk");
        assert_eq!(tree.hit_test_reused() - reused, 3, "move {i}: three reuses");
    }
}

#[test]
fn a_pointer_move_over_a_focused_input_runs_one_walk() {
    one_walk_per_pointer_move(false);
}

#[test]
fn a_pointer_move_over_a_focused_input_with_history_runs_one_walk() {
    one_walk_per_pointer_move(true);
}

#[test]
fn events_that_cannot_edit_leave_the_input_untouched_and_typing_still_records() {
    let (mut tree, root, field) = focused_input(true);
    let now = Instant::now();
    let position = Point::new(50.0, 50.0);
    for event in [
        InputEvent::PointerMoved { position },
        InputEvent::PointerMoved {
            position: Point::new(60.0, 60.0),
        },
        InputEvent::PointerLeft,
    ] {
        tree.take_touched();
        tree.dispatch(root, event, now);
        assert!(
            tree.take_touched().ids.iter().all(|&id| id != field),
            "the input was reached mutably"
        );
    }
    // Typing still opens and ends its action: one undo step, and the text is as typed.
    tree.dispatch(root, InputEvent::TextInput("x".into()), now);
    let Some(NodeKind::TextField(state)) = tree.get(field).map(|n| &n.kind) else {
        unreachable!()
    };
    assert_eq!(state.content, "hellox");
    assert!(
        state
            .history
            .as_deref()
            .is_some_and(|history| history.peek_undo().is_some()),
        "the keystroke is on the undo stack"
    );
}

#[test]
fn a_layout_that_writes_no_node_still_drops_the_kept_answer() {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: taffy::prelude::percent(1.0),
                height: taffy::prelude::percent(1.0),
            },
            ..Default::default()
        },
        paint(0.0),
    );
    let card = tree.insert(
        NodeKind::Rect,
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: auto(),
                top: length(10.0),
                right: length(10.0),
                bottom: auto(),
            },
            size: Size {
                width: length(50.0),
                height: length(50.0),
            },
            ..Default::default()
        },
        paint(0.0),
    );
    tree.add_child(root, card);
    layout(&mut tree, root, 200.0, 200.0);
    let old_x = tree.layout(card).location.x;
    let over_old = Point::new(160.0, 30.0);
    let over_new = Point::new(360.0, 30.0);
    assert_eq!(tree.hit_test(root, over_old), Some(card));
    assert_eq!(tree.hit_test(root, over_new), None);

    // Only the available space changes: no node is reached mutably, but the card moves.
    let (revision, epoch) = (tree.nodes.revision(), tree.layout_epoch());
    layout(&mut tree, root, 400.0, 400.0);
    assert_eq!(tree.nodes.revision(), revision, "no node was written");
    assert_ne!(tree.layout_epoch(), epoch);
    assert_ne!(tree.layout(card).location.x, old_x, "the card moved");

    let (walks, reused) = (tree.hit_test_walks(), tree.hit_test_reused());
    assert_eq!(tree.hit_test(root, over_old), Some(root));
    assert_eq!(tree.hit_test(root, over_new), Some(card));
    assert_eq!(tree.hit_test_walks() - walks, 2);
    assert_eq!(tree.hit_test_reused(), reused);
    assert_eq!(
        tree.hit_test_local(root, over_new),
        tree.reference(root, over_new)
    );
}

/// A layout pass that runs taffy but leaves every node's box as it was (only the available
/// space changes, and the root's size is fixed) does not count in `layout_epoch`, so the kept
/// answers stay valid: they read nothing the pass changed.
#[test]
fn a_layout_that_moves_nothing_keeps_the_kept_answer() {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(200.0),
                height: length(200.0),
            },
            ..Default::default()
        },
        paint(0.0),
    );
    let card = tree.insert(
        NodeKind::Rect,
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: auto(),
                top: length(10.0),
                right: length(10.0),
                bottom: auto(),
            },
            size: Size {
                width: length(50.0),
                height: length(50.0),
            },
            ..Default::default()
        },
        paint(0.0),
    );
    tree.add_child(root, card);
    layout(&mut tree, root, 200.0, 200.0);
    let over_card = Point::new(160.0, 30.0);
    assert_eq!(tree.hit_test(root, over_card), Some(card));

    let (revision, epoch) = (tree.nodes.revision(), tree.layout_epoch());
    let (walks, reused) = (tree.hit_test_walks(), tree.hit_test_reused());
    layout(&mut tree, root, 400.0, 400.0);
    assert_eq!(tree.nodes.revision(), revision, "no node was written");
    assert_eq!(tree.layout_epoch(), epoch, "no box changed");
    assert_eq!(tree.hit_test(root, over_card), Some(card));
    assert_eq!(tree.hit_test_walks(), walks, "the kept answer was reused");
    assert_eq!(tree.hit_test_reused() - reused, 1);

    // A node that moves ends it.
    tree.set_layout_style(
        card,
        Style {
            position: Position::Absolute,
            inset: TaffyRect {
                left: length(0.0),
                top: length(0.0),
                right: auto(),
                bottom: auto(),
            },
            size: Size {
                width: length(50.0),
                height: length(50.0),
            },
            ..Default::default()
        },
    );
    layout(&mut tree, root, 400.0, 400.0);
    assert_ne!(tree.layout_epoch(), epoch, "the card moved");
    assert_eq!(tree.hit_test(root, over_card), Some(root));
    assert_eq!(tree.hit_test(root, Point::new(10.0, 10.0)), Some(card));
}

/// Every point of a grid over (and around) a 300 x 300 window gets the unpruned walk's
/// answer, asked cold and again from the kept answer.
fn agree(tree: &Tree, root: NodeId) {
    let mut y = -20.0;
    while y < 330.0 {
        let mut x = -20.0;
        while x < 330.0 {
            let point = Point::new(x, y);
            let want = tree.reference(root, point);
            assert_eq!(tree.hit_test_local(root, point), want, "{point:?}");
            assert_eq!(tree.hit_test_local(root, point), want, "{point:?}, reused");
            x += 7.0;
        }
        y += 7.0;
    }
}

fn window() -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let root = tree.insert(
        NodeKind::Container,
        placed(0.0, 0.0, 300.0, 300.0),
        paint(0.0),
    );
    (tree, root)
}

#[test]
fn a_virtual_list_scrolled_is_hit_like_the_unpruned_walk_hits_it() {
    let (mut tree, root) = window();
    let list = tree.insert(
        NodeKind::VirtualList(VirtualListState::new(100, ItemExtent::Fixed(20.0))),
        placed(10.0, 10.0, 200.0, 200.0),
        paint(0.0),
    );
    tree.add_child(root, list);
    tree.set_virtual_list_window(list, 0..14, |_| {
        (NodeKind::Rect, placed_flow(200.0, 20.0), paint(0.0))
    });
    layout(&mut tree, root, 300.0, 300.0);
    agree(&tree, root);
    if let NodeKind::VirtualList(state) = &mut tree.get_mut(list).unwrap().kind {
        state.scroll_offset.current = 35.0;
    }
    agree(&tree, root);
    let row = tree.hit_test(root, Point::new(50.0, 25.0)).unwrap();
    assert_ne!(row, list);
    assert_ne!(row, root);
    // Rows past the list's own box are cut off by it, however far they reach.
    assert_eq!(tree.hit_test(root, Point::new(50.0, 250.0)), Some(root));
}

#[test]
fn a_sticky_node_is_hit_where_it_sticks() {
    let (mut tree, root) = window();
    let view = tree.insert(
        NodeKind::ScrollView(ScrollViewState::new(false)),
        placed(0.0, 0.0, 100.0, 100.0),
        paint(0.0),
    );
    tree.add_child(root, view);
    let content = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(100.0),
                height: length(400.0),
            },
            ..Default::default()
        },
        paint(0.0),
    );
    tree.add_child(view, content);
    let header = tree.insert(NodeKind::Rect, placed(0.0, 0.0, 100.0, 20.0), paint(0.0));
    let row = tree.insert(NodeKind::Rect, placed(0.0, 200.0, 100.0, 50.0), paint(0.0));
    tree.add_child(content, header);
    tree.add_child(content, row);
    tree.set_sticky(header, Some(0.0));
    layout(&mut tree, root, 300.0, 300.0);
    if let NodeKind::ScrollView(state) = &mut tree.get_mut(view).unwrap().kind {
        state.scroll.current = 50.0;
    }
    agree(&tree, root);
    assert_eq!(tree.hit_test(root, Point::new(10.0, 5.0)), Some(header));
}

#[test]
fn custom_and_painted_hit_shapes_are_hit_like_the_unpruned_walk_hits_them() {
    let (mut tree, root) = window();
    let mut circle = crate::canvas::CanvasState::new();
    circle.hit_test = Some(CustomHitTest::Circle {
        cx: 50.0,
        cy: 50.0,
        radius: 20.0,
    });
    let circle = tree.insert(
        NodeKind::Canvas(circle),
        placed(10.0, 10.0, 100.0, 100.0),
        paint(0.0),
    );
    let mut line = crate::canvas::CanvasState::new();
    let mut path = BezPath::new();
    path.move_to((10.0, 50.0));
    path.line_to((90.0, 50.0));
    line.hit_test = Some(CustomHitTest::Path {
        path,
        tolerance: 5.0,
    });
    let line = tree.insert(
        NodeKind::Canvas(line),
        placed(150.0, 10.0, 100.0, 100.0),
        paint(0.0),
    );
    let mut ring = crate::PathState::new(
        crate::PathData::from_svg("M0,0 H100 V100 H0 Z M25,25 V75 H75 V25 Z").unwrap(),
    );
    ring.hit_shape = crate::HitShape::Painted;
    let ring = tree.insert(
        NodeKind::Path(ring),
        placed(10.0, 150.0, 100.0, 100.0),
        paint(0.0),
    );
    for id in [circle, line, ring] {
        tree.add_child(root, id);
    }
    layout(&mut tree, root, 300.0, 300.0);
    agree(&tree, root);
    assert_eq!(tree.hit_test(root, Point::new(60.0, 60.0)), Some(circle));
    assert_eq!(tree.hit_test(root, Point::new(15.0, 15.0)), Some(root));
    assert_eq!(tree.hit_test(root, Point::new(200.0, 60.0)), Some(line));
    assert_eq!(tree.hit_test(root, Point::new(200.0, 90.0)), Some(root));
    assert_eq!(tree.hit_test(root, Point::new(15.0, 155.0)), Some(ring));
    assert_eq!(tree.hit_test(root, Point::new(60.0, 200.0)), Some(root));
}

#[test]
fn a_rounded_clip_cuts_its_corners_off_its_children() {
    let (mut tree, root) = window();
    let mut look = paint(30.0);
    look.clip_children = true;
    let frame = tree.insert(NodeKind::Container, placed(50.0, 50.0, 100.0, 100.0), look);
    let fill = tree.insert(
        NodeKind::Rect,
        placed(-20.0, -20.0, 140.0, 140.0),
        paint(0.0),
    );
    tree.add_child(root, frame);
    tree.add_child(frame, fill);
    layout(&mut tree, root, 300.0, 300.0);
    agree(&tree, root);
    assert_eq!(tree.hit_test(root, Point::new(100.0, 100.0)), Some(fill));
    // In the frame's box, outside its rounded corner: the child is hidden.
    assert_ne!(tree.hit_test(root, Point::new(52.0, 52.0)), Some(fill));
    let _ = frame;
}

#[test]
fn more_asks_than_slots_evict_the_oldest_and_stay_right() {
    let (tree, root, _a, _b, _target, _first, _last) = panels();
    let points: Vec<Point> = (0..6)
        .map(|i| Point::new(5.0 + 40.0 * i as f64, 150.0))
        .collect();
    for &point in &points {
        tree.hit_test_local(root, point);
    }
    // The last four are kept; the first is not.
    let walks = tree.hit_test_walks();
    for &point in &points[2..] {
        assert_eq!(
            tree.hit_test_local(root, point),
            tree.reference(root, point)
        );
    }
    assert_eq!(tree.hit_test_walks(), walks, "the newest four are kept");
    assert_eq!(
        tree.hit_test_local(root, points[0]),
        tree.reference(root, points[0])
    );
    assert_eq!(tree.hit_test_walks(), walks + 1, "the first was evicted");
}

#[test]
fn adding_detaching_and_refocusing_change_what_the_next_ask_finds() {
    let (mut tree, root, field) = focused_input(false);
    let point = Point::new(50.0, 50.0);
    assert_eq!(tree.hit_test(root, point), Some(field));

    // A node added over the input is hit first.
    let cover = tree.insert(NodeKind::Rect, placed(0.0, 0.0, 100.0, 100.0), paint(0.0));
    tree.add_child(root, cover);
    layout(&mut tree, root, 300.0, 300.0);
    let walks = tree.hit_test_walks();
    assert_eq!(tree.hit_test(root, point), Some(cover));
    assert_eq!(tree.hit_test_walks(), walks + 1);

    // Detached, it is not.
    assert_eq!(tree.hit_test(root, point), Some(cover));
    tree.detach(root, cover);
    assert_eq!(tree.hit_test(root, point), Some(field));
    assert_eq!(
        tree.hit_test_local(root, point),
        tree.reference(root, point)
    );

    // Moving focus changes no hit.
    tree.clear_focus();
    assert_eq!(tree.hit_test(root, point), Some(field));
    tree.set_focus_to(field);
    assert_eq!(
        tree.hit_test_local(root, point),
        tree.reference(root, point)
    );
}
