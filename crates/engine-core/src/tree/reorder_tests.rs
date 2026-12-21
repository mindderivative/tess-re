//! 0.6.18: `reorderable` lists through the tree's own input entry (`Tree::dispatch`), which both
//! the window's winit path and the layer-surface path reach: the threshold, the refusals, the
//! drop rules, the cancel reasons, the keys, right to left, and the lifted row's layer.

use super::*;
use crate::DirectionSetting;
use crate::input::Modifiers;
use crate::reorder::{ReorderEvent, ReorderItems, ReorderList, ReorderWhat};
use peniko::Color;
use std::time::Duration;

fn paint() -> PaintProperties {
    PaintProperties::new(Color::from_rgba8(0, 0, 0, 0), 0.0, 1.0)
}

fn style(width: f32, height: f32, direction: taffy::FlexDirection) -> Style {
    Style {
        size: Size {
            width: length(width),
            height: length(height),
        },
        flex_shrink: 0.0,
        flex_direction: direction,
        ..Default::default()
    }
}

fn lay_out(tree: &mut Tree, root: NodeId) {
    tree.compute_layout(
        root,
        Size {
            // The roots are 200x100: a right-to-left root fills exactly this, not a wider space
            // it would sit at the end of.
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        },
    );
}

fn reorderable(tree: &mut Tree, list: NodeId, options: ReorderList) {
    tree.get_mut(list).unwrap().reorder = Some(Box::new(ReorderList {
        enabled: true,
        ..options
    }));
    tree.refresh_reorder_host(list);
}

/// A reorderable 200x100 column of `count` focusable 200x20 rows (tops 0, 20, ...); the list is
/// the root.
fn column(count: usize) -> (Tree, NodeId, Vec<NodeId>) {
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::Rect,
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    let rows: Vec<NodeId> = (0..count)
        .map(|_| {
            let row = tree.insert(
                NodeKind::Rect,
                style(200.0, 20.0, taffy::FlexDirection::Column),
                paint(),
            );
            tree.get_mut(row).unwrap().access.focusable = Some(true);
            tree.add_child(list, row);
            row
        })
        .collect();
    reorderable(&mut tree, list, ReorderList::default());
    lay_out(&mut tree, list);
    (tree, list, rows)
}

/// A reorderable row of `count` focusable 60x20 chips in a 200 wide, wrapping list.
fn chips(count: usize, wrap: bool) -> (Tree, NodeId, Vec<NodeId>) {
    let mut tree = Tree::new();
    let mut list_style = style(200.0, 100.0, taffy::FlexDirection::Row);
    if wrap {
        list_style.flex_wrap = taffy::FlexWrap::Wrap;
        list_style.align_content = Some(taffy::AlignContent::FLEX_START);
    }
    let list = tree.insert(NodeKind::Rect, list_style, paint());
    let rows: Vec<NodeId> = (0..count)
        .map(|_| {
            let chip = tree.insert(
                NodeKind::Rect,
                style(60.0, 20.0, taffy::FlexDirection::Column),
                paint(),
            );
            tree.get_mut(chip).unwrap().access.focusable = Some(true);
            tree.add_child(list, chip);
            chip
        })
        .collect();
    reorderable(&mut tree, list, ReorderList::default());
    lay_out(&mut tree, list);
    (tree, list, rows)
}

fn at(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn down(tree: &mut Tree, root: NodeId, x: f64, y: f64) {
    down_with(tree, root, x, y, PointerButton::Primary);
}

fn down_with(tree: &mut Tree, root: NodeId, x: f64, y: f64, button: PointerButton) {
    tree.dispatch(
        root,
        InputEvent::PointerPressed {
            position: at(x, y),
            button,
        },
        Instant::now(),
    );
}

fn moved(tree: &mut Tree, root: NodeId, x: f64, y: f64) {
    tree.dispatch(
        root,
        InputEvent::PointerMoved { position: at(x, y) },
        Instant::now(),
    );
}

fn up(tree: &mut Tree, root: NodeId, x: f64, y: f64) -> DispatchOutcome {
    tree.dispatch(
        root,
        InputEvent::PointerReleased {
            position: at(x, y),
            button: PointerButton::Primary,
        },
        Instant::now(),
    )
}

/// A press on row at `(x, y)`, then the pointer moved by `dy` down.
fn start(tree: &mut Tree, root: NodeId, x: f64, y: f64, dy: f64) {
    down(tree, root, x, y);
    moved(tree, root, x, y + dy);
}

fn whats(events: &[ReorderEvent]) -> Vec<ReorderWhat> {
    events.iter().map(|e| e.what).collect()
}

/// The events as short lines (a start's press is not part of it).
fn shapes(events: &[ReorderEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| match e.what {
            ReorderWhat::Start { .. } => format!("start {}", e.from),
            ReorderWhat::Move {
                to,
                count,
                keyboard,
            } => format!(
                "move {}->{to} of {count} {}",
                e.from,
                if keyboard { "keyboard" } else { "pointer" }
            ),
            ReorderWhat::Cancel(why) => format!("cancel {} {}", e.from, why.name()),
        })
        .collect()
}

fn held(tree: &mut Tree, alt: bool, ctrl: bool, meta: bool, shift: bool) {
    tree.set_held_modifiers(Modifiers {
        shift,
        ctrl,
        alt,
        meta,
    });
}

fn alt_key(tree: &mut Tree, root: NodeId, key: Key) -> bool {
    held(tree, true, false, false, false);
    tree.dispatch(
        root,
        InputEvent::KeyPressed { key, shift: false },
        Instant::now(),
    );
    tree.take_reorder_key()
}

#[test]
fn a_press_goes_four_dp_before_it_is_a_drag() {
    let (mut tree, list, rows) = column(4);
    down(&mut tree, list, 10.0, 10.0);
    moved(&mut tree, list, 10.0, 13.0);
    assert!(
        tree.take_reorder_events().is_empty(),
        "3 dp is still a press"
    );
    assert_eq!(tree.pointer_capture(), None);
    // 5 dp from where it landed: the drag starts, once.
    moved(&mut tree, list, 10.0, 15.0);
    moved(&mut tree, list, 10.0, 17.0);
    let events = tree.take_reorder_events();
    assert_eq!(shapes(&events), ["start 0"]);
    assert_eq!((events[0].list, events[0].row), (list, rows[0]));
    assert_eq!(tree.pointer_capture(), Some(list));
    assert!(tree.reorder_dragging());
    assert!(tree.gesture_active());
}

#[test]
fn the_threshold_is_a_straight_line_and_the_window_setting_wins() {
    let (mut tree, list, _) = column(4);
    down(&mut tree, list, 10.0, 10.0);
    moved(&mut tree, list, 12.0, 12.0);
    assert!(
        tree.take_reorder_events().is_empty(),
        "2.8 dp along a diagonal"
    );
    moved(&mut tree, list, 13.0, 13.0);
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 0"], "4.2 dp");

    // `drag_start_px` replaces 4 dp when it is not 0, in either direction.
    for (px, enough, short) in [(10.0, 11.0, 9.0), (2.0, 3.0, 1.5)] {
        let (mut tree, list, _) = column(4);
        tree.set_drag_start_px(px);
        down(&mut tree, list, 10.0, 10.0);
        moved(&mut tree, list, 10.0, 10.0 + short);
        assert!(tree.take_reorder_events().is_empty(), "{px}");
        moved(&mut tree, list, 10.0, 10.0 + enough);
        assert_eq!(shapes(&tree.take_reorder_events()), ["start 0"], "{px}");
    }
}

#[test]
fn a_press_that_never_goes_far_enough_is_still_a_click() {
    let (mut tree, list, rows) = column(4);
    down(&mut tree, list, 10.0, 10.0);
    moved(&mut tree, list, 10.0, 13.0);
    let outcome = up(&mut tree, list, 10.0, 13.0);
    assert_eq!(outcome, DispatchOutcome::Activated(rows[0]));
    assert!(tree.take_reorder_events().is_empty());
    // And the next press is a fresh one: moving without a press starts nothing.
    moved(&mut tree, list, 10.0, 30.0);
    assert!(tree.take_reorder_events().is_empty());
}

#[test]
fn a_drag_takes_the_press_from_the_row_so_there_is_no_click() {
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    let events = tree.take_reorder_events();
    // The pressed row is told its press is over (it hears `pointer_cancel`).
    assert_eq!(
        events[0].what,
        ReorderWhat::Start {
            press: Some(rows[0])
        }
    );
    assert_eq!(tree.pointer_capture(), Some(list));
    let outcome = up(&mut tree, list, 10.0, 40.0);
    assert_eq!(outcome, DispatchOutcome::None, "the release is no click");
    assert_eq!(tree.pointer_capture(), None, "and the pointer is let go");
}

#[test]
fn letting_go_past_the_next_middle_moves_the_row_one_place() {
    let (mut tree, list, _) = column(4);
    // Middles at 10, 30, 50, 70. Press on row 0; let go at 35: past 10 and 30.
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 35.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->1 of 4 pointer"]
    );
    // Before the next middle (30): the same place.
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 29.0);
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 0"]);
    // To the end, and back to the start.
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 70.0, 6.0);
    up(&mut tree, list, 10.0, 2.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 3", "move 3->0 of 4 pointer"]
    );
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 95.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->3 of 4 pointer"]
    );
}

#[test]
fn letting_go_in_the_same_place_ends_the_drag_with_no_event() {
    let (mut tree, list, _) = column(4);
    // Row 1 let go within its own band: right before or after it is no move.
    for y in [15.0, 25.0, 49.0] {
        down(&mut tree, list, 10.0, 30.0);
        moved(&mut tree, list, 10.0, y);
        if y == 25.0 {
            moved(&mut tree, list, 10.0, 36.0);
        }
        up(&mut tree, list, 10.0, y);
        let events = tree.take_reorder_events();
        assert!(
            !whats(&events)
                .iter()
                .any(|w| matches!(w, ReorderWhat::Move { .. } | ReorderWhat::Cancel(_))),
            "{y}: {:?}",
            shapes(&events)
        );
        assert!(!tree.reorder_dragging());
        assert_eq!(tree.pointer_capture(), None);
    }
}

#[test]
fn letting_go_outside_the_drop_zone_cancels() {
    let (mut tree, list, _) = column(4);
    // The list is 0..200 by 0..100; the zone is 24 dp wider on every side.
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 125.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 dropped_outside"]
    );
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 123.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->3 of 4 pointer"],
        "within 24 dp means the nearest end"
    );
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 400.0, 30.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 dropped_outside"]
    );
    assert!(!tree.reorder_dragging());
    assert_eq!(tree.pointer_capture(), None);
}

#[test]
fn escape_cancels_and_the_capture_holder_is_the_list() {
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    let cancelled = tree.cancel_gesture(Instant::now());
    assert_eq!(
        cancelled.holder,
        Some(list),
        "the list hears `pointer_cancel`"
    );
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 escape"]
    );
    assert_eq!(tree.pointer_capture(), None);
    // The release that comes later moves nothing.
    up(&mut tree, list, 10.0, 60.0);
    assert!(tree.take_reorder_events().is_empty());
    // Escape before the pointer went far enough ends nothing it did not start.
    let (mut tree, list, _) = column(4);
    down(&mut tree, list, 10.0, 10.0);
    tree.cancel_gesture(Instant::now());
    moved(&mut tree, list, 10.0, 60.0);
    assert!(tree.take_reorder_events().is_empty());
}

#[test]
fn losing_the_capture_cancels() {
    for how in ["release", "another node", "press ended"] {
        let (mut tree, list, rows) = column(4);
        start(&mut tree, list, 10.0, 10.0, 30.0);
        match how {
            "release" => tree.set_pointer_capture(None),
            "another node" => tree.set_pointer_capture(Some(rows[2])),
            _ => {
                tree.cancel_press();
            }
        }
        assert_eq!(
            shapes(&tree.take_reorder_events()),
            ["start 0", "cancel 0 capture_lost"],
            "{how}"
        );
        assert!(!tree.reorder_dragging(), "{how}");
        up(&mut tree, list, 10.0, 60.0);
        assert!(tree.take_reorder_events().is_empty(), "{how}");
    }
    // Capturing the list again is not losing it.
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.set_pointer_capture(Some(list));
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 0"]);
    assert!(tree.reorder_dragging());
}

#[test]
fn a_press_another_node_took_is_not_a_drag() {
    let (mut tree, list, rows) = column(4);
    down(&mut tree, list, 10.0, 10.0);
    // A `pointer_down` listener took the pointer after the tree saw the press.
    tree.set_pointer_capture(Some(rows[0]));
    moved(&mut tree, list, 10.0, 60.0);
    assert!(tree.take_reorder_events().is_empty());
    assert_eq!(tree.pointer_capture(), Some(rows[0]));
}

#[test]
fn removing_the_row_or_the_list_cancels_with_tree_changed() {
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.remove(rows[0]);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 tree_changed"]
    );
    assert_eq!(tree.pointer_capture(), None);

    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.remove(list);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 tree_changed"]
    );

    // A row taken out of the list (detached) too.
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.detach(list, rows[0]);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 tree_changed"]
    );
}

#[test]
fn a_row_the_app_moved_under_the_drag_cancels_at_the_next_pointer_event() {
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.take_reorder_events();
    // The app reorders by itself while the row is held.
    tree.insert_child(list, 2, rows[0]);
    lay_out(&mut tree, list);
    moved(&mut tree, list, 10.0, 50.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["cancel 0 tree_changed"]
    );
    assert_eq!(tree.pointer_capture(), None);
    // Another row moved so that the dragged one shifted: same.
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 30.0, 10.0);
    tree.take_reorder_events();
    tree.insert_child(list, 0, rows[3]);
    lay_out(&mut tree, list);
    up(&mut tree, list, 10.0, 90.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["cancel 1 tree_changed"]
    );
}

#[test]
fn turning_reorderable_off_mid_drag_ends_it() {
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.get_mut(list).unwrap().reorder = Some(Box::new(ReorderList::default()));
    tree.refresh_reorder_host(list);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 tree_changed"]
    );
    assert_eq!(tree.pointer_capture(), None);
}

#[test]
fn a_press_that_is_refused_never_starts() {
    // A secondary button.
    let (mut tree, list, _) = column(4);
    down_with(&mut tree, list, 10.0, 10.0, PointerButton::Secondary);
    moved(&mut tree, list, 10.0, 60.0);
    assert!(tree.take_reorder_events().is_empty(), "secondary");
    // A disabled row.
    let (mut tree, list, rows) = column(4);
    tree.get_mut(rows[0]).unwrap().access.states.disabled = true;
    start(&mut tree, list, 10.0, 10.0, 30.0);
    assert!(tree.take_reorder_events().is_empty(), "disabled row");
    // A disabled list.
    let (mut tree, list, _) = column(4);
    tree.get_mut(list).unwrap().access.states.disabled = true;
    start(&mut tree, list, 10.0, 10.0, 30.0);
    assert!(tree.take_reorder_events().is_empty(), "disabled list");
    // A row that has its own drag.
    let (mut tree, list, rows) = column(4);
    tree.get_mut(rows[0]).unwrap().reorder_row.exempt = true;
    start(&mut tree, list, 10.0, 10.0, 30.0);
    assert!(tree.take_reorder_events().is_empty(), "exempt row");
    // ... but its neighbors go on.
    start(&mut tree, list, 10.0, 30.0, 6.0);
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 1"]);
    // A list that is not reorderable.
    let (mut tree, list, _) = column(4);
    tree.get_mut(list).unwrap().reorder = None;
    tree.refresh_reorder_host(list);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    assert!(tree.take_reorder_events().is_empty(), "not reorderable");
    assert_eq!(tree.pointer_capture(), None);
}

#[test]
fn a_press_in_a_text_input_starts_nothing() {
    let (mut tree, list, rows) = column(4);
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
        style(100.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(rows[1], field);
    lay_out(&mut tree, list);
    // The row's 20 dp are the input's: a press there is the input's.
    start(&mut tree, list, 10.0, 30.0, 30.0);
    assert!(tree.take_reorder_events().is_empty());
    // The part of the row beside the input still drags.
    start(&mut tree, list, 150.0, 30.0, 6.0);
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 1"]);
}

#[test]
fn a_handle_alone_starts_the_drag_of_a_row_that_has_one() {
    let (mut tree, list, rows) = column(4);
    let handle = tree.insert(
        NodeKind::Rect,
        style(20.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.get_mut(handle).unwrap().reorder_row.handle = true;
    tree.add_child(rows[1], handle);
    lay_out(&mut tree, list);
    // Row 1 has a handle at its left: the body of the row does nothing ...
    start(&mut tree, list, 100.0, 30.0, 6.0);
    assert!(tree.take_reorder_events().is_empty(), "off the handle");
    // ... and the handle starts it.
    start(&mut tree, list, 10.0, 30.0, 6.0);
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 1"]);
    // A row with no handle is dragged by any part.
    up(&mut tree, list, 10.0, 30.0);
    tree.take_reorder_events();
    start(&mut tree, list, 100.0, 50.0, 6.0);
    assert_eq!(shapes(&tree.take_reorder_events()), ["start 2"]);
}

#[test]
fn only_the_rows_a_list_counts_take_part() {
    let (mut tree, list, rows) = column(3);
    // A fourth child that is no row (an indicator), at the end.
    let marker = tree.insert(
        NodeKind::Rect,
        style(200.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(list, marker);
    for &row in &rows {
        tree.get_mut(row).unwrap().reorder_row.row = true;
    }
    reorderable(
        &mut tree,
        list,
        ReorderList {
            items: ReorderItems::Marked,
            ..Default::default()
        },
    );
    lay_out(&mut tree, list);
    assert_eq!(tree.reorder_rows(list), rows);
    // The marker starts no drag.
    start(&mut tree, list, 10.0, 70.0, 6.0);
    assert!(tree.take_reorder_events().is_empty());
    // Dragging row 0 to the end of the list is the end of the rows, not of the children.
    up(&mut tree, list, 10.0, 70.0);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 90.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->2 of 3 pointer"]
    );
    // With every child a row, the marker counts too.
    reorderable(&mut tree, list, ReorderList::default());
    assert_eq!(tree.reorder_rows(list).len(), 4);
}

#[test]
fn a_tree_with_nothing_reorderable_has_no_drag_and_no_key() {
    // No state, no events: the press is a plain press.
    let mut tree = Tree::new();
    let list = tree.insert(
        NodeKind::Rect,
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    let row = tree.insert(
        NodeKind::Rect,
        style(200.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(list, row);
    lay_out(&mut tree, list);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    assert!(tree.take_reorder_events().is_empty());
    assert!(!tree.reorder_dragging());
    assert_eq!(
        up(&mut tree, list, 10.0, 40.0),
        DispatchOutcome::None,
        "released off the row it pressed"
    );
    assert!(!alt_key(&mut tree, list, Key::ArrowDown));
}

#[test]
fn a_wrapped_row_of_chips_looks_in_the_nearest_line() {
    // 60 dp chips in 200: three on a line, so chips 0..3 at y 0 and 3..5 at y 20.
    let (mut tree, list, rows) = chips(5, true);
    assert_eq!(tree.layout(rows[3]).location.y, 20.0);
    // Chip 0 to the second line: let go at (70, 30), past chip 3's middle (30).
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 70.0, 30.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->3 of 5 pointer"]
    );
    // Let go before chip 3's middle: the gap at the start of line two, which is right
    // after the end of line one: slot 3, still 0->2.
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 30.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->2 of 5 pointer"]
    );
    // Chip 4 to the very start of line one.
    start(&mut tree, list, 80.0, 30.0, 6.0);
    up(&mut tree, list, 2.0, 10.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 4", "move 4->0 of 5 pointer"]
    );
}

#[test]
fn a_horizontal_row_follows_the_x_middles_and_a_right_to_left_one_the_other_way() {
    let (mut tree, list, _) = chips(3, false);
    // Chips at x 0..60, 60..120, 120..180: middles 30, 90, 150.
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 100.0, 12.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->1 of 3 pointer"]
    );

    // Right to left: chip 0 is drawn at the right end (x 140..200), chip 2 at 20..80.
    let (mut tree, list, rows) = chips(3, false);
    tree.set_direction(
        list,
        Some(DirectionSetting::Fixed(crate::Direction::RightToLeft)),
    );
    lay_out(&mut tree, list);
    assert_eq!(tree.layout(rows[0]).location.x, 140.0);
    start(&mut tree, list, 170.0, 10.0, 6.0);
    // Chip 0 to the left past the middles at 170 and 110: now between chips 1 and 2.
    up(&mut tree, list, 100.0, 12.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->1 of 3 pointer"]
    );
    // And to the left end: the last place.
    start(&mut tree, list, 170.0, 10.0, 6.0);
    up(&mut tree, list, 5.0, 12.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->2 of 3 pointer"]
    );
    // Chip 1 to the right end is the first place.
    start(&mut tree, list, 110.0, 10.0, 6.0);
    up(&mut tree, list, 190.0, 12.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 1", "move 1->0 of 3 pointer"]
    );
}

/// A reorderable scroll view 200x100 whose content holds `count` 200x40 rows.
fn scroller(count: usize) -> (Tree, NodeId, Vec<NodeId>) {
    let mut tree = Tree::new();
    let view = tree.insert(
        NodeKind::ScrollView(crate::ScrollViewState::new(false)),
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    let content = tree.insert(
        NodeKind::Rect,
        style(200.0, 40.0 * count as f32, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(view, content);
    let rows: Vec<NodeId> = (0..count)
        .map(|_| {
            let row = tree.insert(
                NodeKind::Rect,
                style(200.0, 40.0, taffy::FlexDirection::Column),
                paint(),
            );
            tree.get_mut(row).unwrap().access.focusable = Some(true);
            tree.add_child(content, row);
            row
        })
        .collect();
    reorderable(&mut tree, view, ReorderList::default());
    lay_out(&mut tree, view);
    (tree, view, rows)
}

#[test]
fn the_rows_of_a_scroll_view_are_its_contents_children_and_the_zone_is_its_viewport() {
    let (mut tree, view, rows) = scroller(5);
    assert_eq!(tree.reorder_rows(view), rows);
    // Row 0 to the last visible place: middles at 20, 60, 100, 140, 180.
    start(&mut tree, view, 10.0, 10.0, 6.0);
    up(&mut tree, view, 10.0, 105.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "move 0->2 of 5 pointer"]
    );
    // The viewport is 100 high: 24 dp past it is still the list, farther is not.
    start(&mut tree, view, 10.0, 10.0, 6.0);
    up(&mut tree, view, 10.0, 125.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 dropped_outside"]
    );
    // Scrolled: the row under the press is the scrolled one.
    let (mut tree, view, _) = scroller(5);
    if let NodeKind::ScrollView(state) = &mut tree.get_mut(view).unwrap().kind {
        state.scroll.set_now(60.0);
    }
    lay_out(&mut tree, view);
    start(&mut tree, view, 10.0, 10.0, 6.0);
    up(&mut tree, view, 10.0, 70.0);
    let shapes = shapes(&tree.take_reorder_events());
    assert_eq!(shapes[0], "start 1", "the content is 60 up: y 10 is row 1");
}

#[test]
fn a_list_in_a_scroll_view_drops_where_the_view_shows_it() {
    // A tall reorderable list (5 x 40) in a 100 dp viewport.
    let mut tree = Tree::new();
    let view = tree.insert(
        NodeKind::ScrollView(crate::ScrollViewState::new(false)),
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    let list = tree.insert(
        NodeKind::Rect,
        style(200.0, 200.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(view, list);
    for _ in 0..5 {
        let row = tree.insert(
            NodeKind::Rect,
            style(200.0, 40.0, taffy::FlexDirection::Column),
            paint(),
        );
        tree.add_child(list, row);
    }
    reorderable(&mut tree, list, ReorderList::default());
    lay_out(&mut tree, view);
    start(&mut tree, view, 10.0, 10.0, 6.0);
    // 150 is inside the list's box (0..200) but past the viewport's 100 + 24.
    up(&mut tree, view, 10.0, 150.0);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["start 0", "cancel 0 dropped_outside"]
    );
}

#[test]
fn nested_lists_give_the_press_to_the_nearer_one() {
    let (mut tree, outer, rows) = column(2);
    // Row 0 of the outer list holds an inner reorderable row of two chips.
    let inner = tree.insert(
        NodeKind::Rect,
        style(200.0, 20.0, taffy::FlexDirection::Row),
        paint(),
    );
    tree.add_child(rows[0], inner);
    let chips: Vec<NodeId> = (0..2)
        .map(|_| {
            let chip = tree.insert(
                NodeKind::Rect,
                style(40.0, 20.0, taffy::FlexDirection::Column),
                paint(),
            );
            tree.add_child(inner, chip);
            chip
        })
        .collect();
    reorderable(&mut tree, inner, ReorderList::default());
    lay_out(&mut tree, outer);
    start(&mut tree, outer, 10.0, 10.0, 6.0);
    let events = tree.take_reorder_events();
    assert_eq!((events[0].list, events[0].row), (inner, chips[0]));
    up(&mut tree, outer, 10.0, 10.0);
    // Beside the chips it is the outer row's.
    start(&mut tree, outer, 150.0, 10.0, 6.0);
    let events = tree.take_reorder_events();
    assert_eq!((events[0].list, events[0].row), (outer, rows[0]));
}

#[test]
fn alt_and_an_arrow_move_the_focused_row_one_place() {
    let (mut tree, list, rows) = column(4);
    tree.set_focus_to(rows[1]);
    assert!(alt_key(&mut tree, list, Key::ArrowDown), "the key is taken");
    assert!(alt_key(&mut tree, list, Key::ArrowUp));
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["move 1->2 of 4 keyboard", "move 1->0 of 4 keyboard"]
    );
    // The row holding the focused node counts, not only the focused node.
    let inner = tree.insert(
        NodeKind::Rect,
        style(20.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.get_mut(inner).unwrap().access.focusable = Some(true);
    tree.add_child(rows[2], inner);
    tree.set_focus_to(inner);
    alt_key(&mut tree, list, Key::ArrowDown);
    let events = tree.take_reorder_events();
    assert_eq!(shapes(&events), ["move 2->3 of 4 keyboard"]);
    assert_eq!(events[0].row, rows[2]);
    // A horizontal key on a vertical list is nobody's.
    assert!(!alt_key(&mut tree, list, Key::ArrowLeft));
    assert!(tree.take_reorder_events().is_empty());
}

#[test]
fn a_row_at_the_end_stays_where_it_is_and_the_key_is_still_taken() {
    let (mut tree, list, rows) = column(3);
    tree.set_focus_to(rows[0]);
    assert!(alt_key(&mut tree, list, Key::ArrowUp));
    tree.set_focus_to(rows[2]);
    assert!(alt_key(&mut tree, list, Key::ArrowDown));
    assert!(tree.take_reorder_events().is_empty());
}

#[test]
fn only_alt_moves_a_row() {
    let (mut tree, list, rows) = column(4);
    tree.set_focus_to(rows[1]);
    for (alt, ctrl, meta, shift, name) in [
        (false, false, false, false, "no modifier"),
        (true, true, false, false, "ctrl"),
        (true, false, true, false, "meta"),
        (true, false, false, true, "shift held"),
        (false, true, false, false, "ctrl alone"),
    ] {
        held(&mut tree, alt, ctrl, meta, shift);
        tree.dispatch(
            list,
            InputEvent::KeyPressed {
                key: Key::ArrowDown,
                shift,
            },
            Instant::now(),
        );
        assert!(!tree.take_reorder_key(), "{name}");
        assert!(tree.take_reorder_events().is_empty(), "{name}");
    }
    // Shift carried by the event alone (the layer path) refuses too.
    held(&mut tree, true, false, false, false);
    tree.dispatch(
        list,
        InputEvent::KeyPressed {
            key: Key::ArrowDown,
            shift: true,
        },
        Instant::now(),
    );
    assert!(tree.take_reorder_events().is_empty(), "shift on the event");
}

#[test]
fn keys_are_ignored_for_a_text_input_a_disabled_row_and_a_drag() {
    let (mut tree, list, rows) = column(4);
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new("hi", "Roboto", 400.0, 16.0))),
        style(100.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(rows[1], field);
    lay_out(&mut tree, list);
    tree.set_focus_to(field);
    assert!(!alt_key(&mut tree, list, Key::ArrowDown));
    assert!(tree.take_reorder_events().is_empty());

    let (mut tree, list, rows) = column(4);
    tree.get_mut(rows[1]).unwrap().access.states.disabled = true;
    tree.set_focus_to(rows[1]);
    assert!(!alt_key(&mut tree, list, Key::ArrowDown));
    assert!(tree.take_reorder_events().is_empty());

    let (mut tree, list, rows) = column(4);
    tree.set_focus_to(rows[1]);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.take_reorder_events();
    assert!(!alt_key(&mut tree, list, Key::ArrowDown), "while dragging");
    assert!(tree.take_reorder_events().is_empty());
    // With nothing focused there is no row.
    let (mut tree, list, _) = column(4);
    assert!(!alt_key(&mut tree, list, Key::ArrowDown));
}

#[test]
fn a_horizontal_list_takes_left_and_right_and_mirrors_them_under_rtl() {
    let (mut tree, list, rows) = chips(3, false);
    tree.set_focus_to(rows[1]);
    alt_key(&mut tree, list, Key::ArrowRight);
    alt_key(&mut tree, list, Key::ArrowLeft);
    assert!(!alt_key(&mut tree, list, Key::ArrowDown), "not this axis");
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["move 1->2 of 3 keyboard", "move 1->0 of 3 keyboard"]
    );
    // Right to left: the next row is to the left, so Left goes later.
    tree.set_direction(
        list,
        Some(DirectionSetting::Fixed(crate::Direction::RightToLeft)),
    );
    lay_out(&mut tree, list);
    alt_key(&mut tree, list, Key::ArrowLeft);
    alt_key(&mut tree, list, Key::ArrowRight);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["move 1->2 of 3 keyboard", "move 1->0 of 3 keyboard"]
    );
    // An explicit axis beats the flex direction: a vertical list that lays out as a row.
    let (mut tree, list, rows) = chips(3, false);
    reorderable(
        &mut tree,
        list,
        ReorderList {
            axis: crate::ReorderAxis::Vertical,
            ..Default::default()
        },
    );
    tree.set_focus_to(rows[1]);
    assert!(!alt_key(&mut tree, list, Key::ArrowRight));
    alt_key(&mut tree, list, Key::ArrowDown);
    assert_eq!(
        shapes(&tree.take_reorder_events()),
        ["move 1->2 of 3 keyboard"]
    );
}

#[test]
fn the_nearer_list_that_the_key_moves_along_takes_it() {
    // A horizontal strip of chips in a vertical column's row: Alt+Left moves the chip,
    // Alt+Down the outer row.
    let (mut tree, outer, rows) = column(2);
    let strip = tree.insert(
        NodeKind::Rect,
        style(200.0, 20.0, taffy::FlexDirection::Row),
        paint(),
    );
    tree.add_child(rows[0], strip);
    let chips: Vec<NodeId> = (0..2)
        .map(|_| {
            let chip = tree.insert(
                NodeKind::Rect,
                style(40.0, 20.0, taffy::FlexDirection::Column),
                paint(),
            );
            tree.get_mut(chip).unwrap().access.focusable = Some(true);
            tree.add_child(strip, chip);
            chip
        })
        .collect();
    reorderable(&mut tree, strip, ReorderList::default());
    lay_out(&mut tree, outer);
    tree.set_focus_to(chips[0]);
    alt_key(&mut tree, outer, Key::ArrowRight);
    alt_key(&mut tree, outer, Key::ArrowDown);
    let events = tree.take_reorder_events();
    assert_eq!(
        shapes(&events),
        ["move 0->1 of 2 keyboard", "move 0->1 of 2 keyboard"]
    );
    assert_eq!((events[0].list, events[1].list), (strip, outer));
}

#[test]
fn the_dragged_row_shows_its_dragged_layer_until_the_drag_ends() {
    let (mut tree, list, rows) = column(4);
    let lift = Color::from_rgba8(0, 0, 0, 40);
    tree.edit_state_layer(rows[0], |layer| {
        layer.dragged = Some(lift);
        layer.pressed = Some(Color::from_rgba8(0, 0, 0, 20));
        layer.ms = 0.0;
    });
    let shown = |tree: &Tree| {
        tree.get(rows[0])
            .and_then(|n| n.paint.state_layer.as_deref())
            .and_then(crate::StateLayer::visible)
    };
    let now = Instant::now();
    down(&mut tree, list, 10.0, 10.0);
    tree.sync_state_layers(now);
    assert_eq!(
        shown(&tree),
        Some(Color::from_rgba8(0, 0, 0, 20)),
        "pressed while the press waits"
    );
    moved(&mut tree, list, 10.0, 30.0);
    tree.sync_state_layers(now + Duration::from_millis(1));
    assert_eq!(shown(&tree), Some(lift), "dragged once it starts");
    // The other rows are not lifted.
    assert!(tree.get(rows[1]).unwrap().paint.state_layer.is_none());
    up(&mut tree, list, 10.0, 30.0);
    tree.sync_state_layers(now + Duration::from_millis(2));
    assert_eq!(shown(&tree), None, "and put down again");
}

#[test]
fn escape_puts_the_row_down_too() {
    let (mut tree, list, rows) = column(4);
    let lift = Color::from_rgba8(0, 0, 0, 40);
    tree.edit_state_layer(rows[0], |layer| {
        layer.dragged = Some(lift);
        layer.ms = 0.0;
    });
    let now = Instant::now();
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.sync_state_layers(now);
    let visible = |tree: &Tree| {
        tree.get(rows[0])
            .and_then(|n| n.paint.state_layer.as_deref())
            .and_then(crate::StateLayer::visible)
    };
    assert_eq!(visible(&tree), Some(lift));
    tree.cancel_gesture(now);
    tree.sync_state_layers(now);
    assert_eq!(visible(&tree), None);
}

/// A reorderable 200x100 list laid out as `direction` (in `rtl` when asked) of `count` focusable
/// rows: 60x20 chips for a row, 200x20 rows for a column.
fn directed(
    direction: taffy::FlexDirection,
    count: usize,
    rtl: bool,
) -> (Tree, NodeId, Vec<NodeId>) {
    let mut tree = Tree::new();
    let list = tree.insert(NodeKind::Rect, style(200.0, 100.0, direction), paint());
    let horizontal = matches!(
        direction,
        taffy::FlexDirection::Row | taffy::FlexDirection::RowReverse
    );
    let rows: Vec<NodeId> = (0..count)
        .map(|_| {
            let (w, h) = if horizontal {
                (60.0, 20.0)
            } else {
                (200.0, 20.0)
            };
            let row = tree.insert(
                NodeKind::Rect,
                style(w, h, taffy::FlexDirection::Column),
                paint(),
            );
            tree.get_mut(row).unwrap().access.focusable = Some(true);
            tree.add_child(list, row);
            row
        })
        .collect();
    reorderable(&mut tree, list, ReorderList::default());
    if rtl {
        tree.set_direction(
            list,
            Some(DirectionSetting::Fixed(crate::Direction::RightToLeft)),
        );
    }
    lay_out(&mut tree, list);
    (tree, list, rows)
}

#[test]
fn reversed_flex_directions_follow_where_the_rows_are_drawn() {
    use taffy::FlexDirection::{Column, ColumnReverse, Row, RowReverse};
    // (direction, rtl, press on row 0, release for 0->1, key for +1)
    let cases = [
        (
            RowReverse,
            false,
            (170.0, 10.0),
            (100.0, 12.0),
            Key::ArrowLeft,
        ),
        (Row, true, (170.0, 10.0), (100.0, 12.0), Key::ArrowLeft),
        // Reversed twice, it is drawn left to right again.
        (
            RowReverse,
            true,
            (10.0, 10.0),
            (100.0, 12.0),
            Key::ArrowRight,
        ),
        (Row, false, (10.0, 10.0), (100.0, 12.0), Key::ArrowRight),
        (
            ColumnReverse,
            false,
            (10.0, 90.0),
            (10.0, 45.0),
            Key::ArrowUp,
        ),
        (Column, false, (10.0, 10.0), (10.0, 35.0), Key::ArrowDown),
    ];
    for (direction, rtl, press, release, plus) in cases {
        let name = format!("{direction:?} rtl {rtl}");
        let (mut tree, list, rows) = directed(
            direction,
            3.max(4 * usize::from(!matches!(direction, Row | RowReverse))),
            rtl,
        );
        let count = rows.len();
        start(&mut tree, list, press.0, press.1, 6.0);
        // The press moved 6 dp down: aim the release from there.
        up(&mut tree, list, release.0, release.1);
        let shapes = shapes(&tree.take_reorder_events());
        let want = if count == 4 && matches!(direction, ColumnReverse) {
            2
        } else {
            1
        };
        assert_eq!(
            shapes,
            [
                "start 0".to_string(),
                format!("move 0->{want} of {count} pointer")
            ],
            "{name}"
        );
        tree.set_focus_to(rows[1]);
        assert!(alt_key(&mut tree, list, plus), "{name}");
        assert_eq!(
            shapes_of(&mut tree),
            [format!("move 1->2 of {count} keyboard")],
            "{name}: the key that points to the next drawn row"
        );
    }
}

fn shapes_of(tree: &mut Tree) -> Vec<String> {
    shapes(&tree.take_reorder_events())
}

#[test]
fn a_press_while_a_drag_is_live_ends_the_stale_one() {
    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    // The release was lost: the next press starts clean.
    down(&mut tree, list, 10.0, 50.0);
    assert_eq!(shapes_of(&mut tree), ["start 0", "cancel 0 capture_lost"]);
    assert_eq!(tree.pointer_capture(), None);
    moved(&mut tree, list, 10.0, 60.0);
    assert_eq!(shapes_of(&mut tree), ["start 2"]);
}

#[test]
fn handles_of_a_nested_list_are_not_the_outer_rows() {
    let (mut tree, outer, rows) = column(2);
    let inner = tree.insert(
        NodeKind::Rect,
        style(80.0, 20.0, taffy::FlexDirection::Row),
        paint(),
    );
    tree.add_child(rows[0], inner);
    let chip = tree.insert(
        NodeKind::Rect,
        style(40.0, 20.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.get_mut(chip).unwrap().reorder_row.handle = true;
    tree.add_child(inner, chip);
    reorderable(&mut tree, inner, ReorderList::default());
    lay_out(&mut tree, outer);
    // Beside the inner list the outer row drags: its handles are not this row's.
    start(&mut tree, outer, 150.0, 10.0, 6.0);
    let events = tree.take_reorder_events();
    assert_eq!((events[0].list, events[0].row), (outer, rows[0]));
}

#[test]
fn disabling_the_list_or_the_dragged_row_ends_the_drag() {
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.get_mut(rows[0]).unwrap().access.states.disabled = true;
    moved(&mut tree, list, 10.0, 50.0);
    assert_eq!(shapes_of(&mut tree), ["start 0", "cancel 0 tree_changed"]);
    assert_eq!(tree.pointer_capture(), None);

    let (mut tree, list, _) = column(4);
    start(&mut tree, list, 10.0, 10.0, 30.0);
    tree.get_mut(list).unwrap().access.states.disabled = true;
    up(&mut tree, list, 10.0, 50.0);
    assert_eq!(shapes_of(&mut tree), ["start 0", "cancel 0 tree_changed"]);
}

// --- the drop line, the ghost, autoscroll and the announcement (part 2) ----------------------

fn line_of(tree: &Tree) -> Option<Rect> {
    tree.reorder_visuals()
        .and_then(|visuals| visuals.line)
        .map(|(rect, _)| rect)
}

fn announced(tree: &Tree) -> Vec<String> {
    tree.pending_announcements()
        .into_iter()
        .map(|(text, assertive)| {
            assert!(!assertive, "a move is announced politely");
            text
        })
        .collect()
}

#[test]
fn the_line_marks_the_gap_a_release_would_use_and_hides_when_the_row_would_stay() {
    let (mut tree, list, _) = column(4);
    assert_eq!(tree.reorder_visuals(), None, "no drag, nothing to draw");
    start(&mut tree, list, 10.0, 10.0, 6.0);
    // Past row 0's middle and not row 1's: the gap right after the row, where it already is.
    assert_eq!(line_of(&tree), None);
    moved(&mut tree, list, 10.0, 2.0);
    assert_eq!(line_of(&tree), None, "before itself is the same place");
    // Past rows 0 and 1: the gap before row 2, a 2 dp line across the column.
    moved(&mut tree, list, 10.0, 45.0);
    let (rect, color) = tree.reorder_visuals().unwrap().line.unwrap();
    assert_eq!(rect, Rect::new(0.0, 39.0, 200.0, 41.0));
    assert_eq!(color, tree.scheme_colors().get(crate::SchemeRole::Primary));
    // Below the last row.
    moved(&mut tree, list, 10.0, 95.0);
    assert_eq!(line_of(&tree), Some(Rect::new(0.0, 79.0, 200.0, 81.0)));
    // Out of the drop zone (the list's box and 24 dp): no line, the ghost stays.
    moved(&mut tree, list, 10.0, 200.0);
    let visuals = tree.reorder_visuals().unwrap();
    assert_eq!(visuals.line, None);
    assert!(visuals.ghost.is_some());
    // A release ends it all.
    moved(&mut tree, list, 10.0, 45.0);
    up(&mut tree, list, 10.0, 45.0);
    assert_eq!(tree.reorder_visuals(), None);
}

#[test]
fn the_line_takes_its_color_and_thickness_from_the_list() {
    let (mut tree, list, _) = column(4);
    let red = Color::from_rgba8(200, 0, 0, 255);
    let options = tree.get_mut(list).unwrap().reorder.as_mut().unwrap();
    options.line_color = Some(red);
    options.line_thickness = 4.0;
    start(&mut tree, list, 10.0, 10.0, 6.0);
    moved(&mut tree, list, 10.0, 45.0);
    let (rect, color) = tree.reorder_visuals().unwrap().line.unwrap();
    assert_eq!(rect, Rect::new(0.0, 38.0, 200.0, 42.0));
    assert_eq!(color, red);
}

#[test]
fn a_horizontal_row_and_a_wrapped_one_draw_a_vertical_line_in_the_right_line() {
    let (mut tree, list, _) = chips(3, false);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    // Past chips 0 and 1 (middles 30 and 90): between chip 1 and chip 2, at x 120.
    moved(&mut tree, list, 100.0, 12.0);
    assert_eq!(line_of(&tree), Some(Rect::new(119.0, 0.0, 121.0, 20.0)));

    // Wrapped: chip 0 over the second line, past chip 3's middle and not chip 4's: x 60, y 20..40.
    let (mut tree, list, _) = chips(5, true);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    moved(&mut tree, list, 70.0, 30.0);
    assert_eq!(line_of(&tree), Some(Rect::new(59.0, 20.0, 61.0, 40.0)));

    // Right to left: chip 0 is at the right end, and the gap past chips 0 and 1 is at x 80.
    let (mut tree, list, _) = chips(3, false);
    tree.set_direction(
        list,
        Some(DirectionSetting::Fixed(crate::Direction::RightToLeft)),
    );
    lay_out(&mut tree, list);
    start(&mut tree, list, 170.0, 10.0, 6.0);
    moved(&mut tree, list, 100.0, 12.0);
    assert_eq!(line_of(&tree), Some(Rect::new(79.0, 0.0, 81.0, 20.0)));
}

#[test]
fn the_ghost_keeps_the_grab_offset_and_follows_the_pointer() {
    let (mut tree, list, rows) = column(4);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    moved(&mut tree, list, 40.0, 55.0);
    let ghost = tree.reorder_visuals().unwrap().ghost.unwrap();
    assert_eq!(ghost.row, rows[0]);
    // Taken 10 dp from the row's corner both ways: the copy's corner is 10 dp from the pointer.
    assert_eq!(ghost.bounds, Rect::new(30.0, 45.0, 230.0, 65.0));
    assert_eq!(ghost.offset, peniko::kurbo::Vec2::new(30.0, 45.0));
    assert_eq!(ghost.opacity, 0.92);
    // `reorder_ghost` off: the line stays, the copy goes.
    let options = tree.get_mut(list).unwrap().reorder.as_mut().unwrap();
    options.ghost = false;
    let visuals = tree.reorder_visuals().unwrap();
    assert!(visuals.ghost.is_none() && visuals.line.is_some());
    // And with both gone nothing is drawn.
    moved(&mut tree, list, 10.0, 2.0);
    assert_eq!(tree.reorder_visuals(), None);
}

fn scrolled_by(tree: &Tree, view: NodeId) -> f64 {
    tree.get(view)
        .unwrap()
        .kind
        .scroller()
        .unwrap()
        .scroll_offsets()
        .1
}

#[test]
fn the_view_scrolls_near_its_edge_while_a_row_is_dragged_and_the_gap_follows() {
    let (mut tree, view, _) = scroller(5);
    let t0 = Instant::now();
    start(&mut tree, view, 10.0, 10.0, 6.0);
    // 5 dp from the bottom edge of the 100 dp view: 19/24 of 16 dp per 16 ms tick.
    moved(&mut tree, view, 10.0, 95.0);
    assert_eq!(line_of(&tree), Some(Rect::new(0.0, 79.0, 200.0, 81.0)));
    let (active, _) = tree.tick_all(t0);
    assert!(active, "the frames go on while the view moves");
    let step = 16.0 * 19.0 / 24.0;
    assert!((scrolled_by(&tree, view) - step).abs() < 1e-6);
    // 32 ms later: two ticks' worth.
    tree.tick_all(t0 + Duration::from_millis(32));
    assert!((scrolled_by(&tree, view) - 3.0 * step).abs() < 1e-6);
    // The rows moved up 38 dp under the pointer: the gap is now before row 3 (top 82).
    let line = line_of(&tree).unwrap();
    assert!((line.y0 - 81.0).abs() < 1e-3, "{line:?}");
    // Away from the edges: still.
    moved(&mut tree, view, 10.0, 50.0);
    let before = scrolled_by(&tree, view);
    tree.tick_all(t0 + Duration::from_millis(48));
    assert_eq!(scrolled_by(&tree, view), before);
    // Near the top edge: back, by 21/24 of 16 dp.
    moved(&mut tree, view, 10.0, 3.0);
    tree.tick_all(t0 + Duration::from_millis(64));
    assert!((scrolled_by(&tree, view) - (before - 14.0)).abs() < 1e-6);
    // The release ends it.
    up(&mut tree, view, 10.0, 3.0);
    let held = scrolled_by(&tree, view);
    tree.tick_all(t0 + Duration::from_millis(80));
    tree.tick_all(t0 + Duration::from_millis(96));
    assert_eq!(scrolled_by(&tree, view), held);
}

#[test]
fn a_press_that_is_not_a_drag_scrolls_nothing() {
    let (mut tree, view, _) = scroller(5);
    down(&mut tree, view, 10.0, 95.0);
    // The press focuses the row, which scrolls it into view once: that is not the drag's doing,
    // and nothing goes on scrolling after it.
    let t0 = Instant::now();
    tree.tick_all(t0);
    let settled = scrolled_by(&tree, view);
    tree.tick_all(t0 + Duration::from_millis(32));
    tree.tick_all(t0 + Duration::from_millis(64));
    assert_eq!(scrolled_by(&tree, view), settled);
}

#[test]
fn a_move_is_announced_once_by_the_pointer_and_by_the_keyboard_and_a_stay_is_not() {
    let (mut tree, list, rows) = column(4);
    // The same place, and a drop outside: nothing to say.
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 12.0);
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 300.0);
    assert!(announced(&tree).is_empty());
    // Row 0 goes to the second place.
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 45.0);
    assert_eq!(announced(&tree), ["Moved to position 2 of 4"]);
    // Alt+Down on row 1: the third place.
    tree.set_focus_to(rows[1]);
    assert!(alt_key(&mut tree, list, Key::ArrowDown));
    assert_eq!(
        announced(&tree),
        ["Moved to position 2 of 4", "Moved to position 3 of 4"]
    );
    // Alt+Up on the first row moves nothing, so says nothing.
    tree.set_focus_to(rows[0]);
    assert!(alt_key(&mut tree, list, Key::ArrowUp));
    assert_eq!(announced(&tree).len(), 2);
}

#[test]
fn the_announcement_is_the_apps_template_and_empty_means_none() {
    let (mut tree, list, _) = column(4);
    tree.get_mut(list)
        .unwrap()
        .reorder
        .as_mut()
        .unwrap()
        .announce = "{position}/{count}".into();
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 75.0);
    assert_eq!(announced(&tree), ["4/4"]);

    let (mut tree, list, _) = column(4);
    tree.get_mut(list)
        .unwrap()
        .reorder
        .as_mut()
        .unwrap()
        .announce = String::new();
    start(&mut tree, list, 10.0, 10.0, 6.0);
    up(&mut tree, list, 10.0, 75.0);
    assert_eq!(shapes_of(&mut tree), ["start 0", "move 0->3 of 4 pointer"]);
    assert!(announced(&tree).is_empty());
}

/// A vertical scroll view (200x100) around a 200x200 reorderable list of three 60x20 chips in a
/// row, wrapping or not.
fn chips_in_view(wrap: bool) -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let view = tree.insert(
        NodeKind::ScrollView(crate::ScrollViewState::new(false)),
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    let mut list_style = style(200.0, 200.0, taffy::FlexDirection::Row);
    if wrap {
        list_style.flex_wrap = taffy::FlexWrap::Wrap;
        list_style.align_content = Some(taffy::AlignContent::FLEX_START);
    }
    let list = tree.insert(NodeKind::Rect, list_style, paint());
    tree.add_child(view, list);
    for _ in 0..3 {
        let chip = tree.insert(
            NodeKind::Rect,
            style(60.0, 20.0, taffy::FlexDirection::Column),
            paint(),
        );
        tree.add_child(list, chip);
    }
    reorderable(&mut tree, list, ReorderList::default());
    lay_out(&mut tree, view);
    (tree, view)
}

#[test]
fn only_a_wrapping_row_scrolls_its_view_the_other_way() {
    let t0 = Instant::now();
    for (wrap, scrolls) in [(false, false), (true, true)] {
        let (mut tree, view) = chips_in_view(wrap);
        start(&mut tree, view, 10.0, 10.0, 6.0);
        moved(&mut tree, view, 10.0, 95.0);
        tree.tick_all(t0);
        tree.tick_all(t0 + Duration::from_millis(16));
        assert_eq!(scrolled_by(&tree, view) > 0.0, scrolls, "wrap {wrap}");
    }
}

#[test]
fn a_view_at_the_end_of_its_range_hands_over_to_the_next_one_out() {
    // Outer view -> 300 tall content -> inner reorderable view (200x100) holding two 40 rows,
    // which it shows whole and so cannot scroll.
    let mut tree = Tree::new();
    let outer = tree.insert(
        NodeKind::ScrollView(crate::ScrollViewState::new(false)),
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    let content = tree.insert(
        NodeKind::Rect,
        style(200.0, 300.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(outer, content);
    let inner = tree.insert(
        NodeKind::ScrollView(crate::ScrollViewState::new(false)),
        style(200.0, 100.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(content, inner);
    let inner_content = tree.insert(
        NodeKind::Rect,
        style(200.0, 80.0, taffy::FlexDirection::Column),
        paint(),
    );
    tree.add_child(inner, inner_content);
    for _ in 0..2 {
        let row = tree.insert(
            NodeKind::Rect,
            style(200.0, 40.0, taffy::FlexDirection::Column),
            paint(),
        );
        tree.add_child(inner_content, row);
    }
    reorderable(&mut tree, inner, ReorderList::default());
    lay_out(&mut tree, outer);
    start(&mut tree, outer, 10.0, 10.0, 6.0);
    moved(&mut tree, outer, 10.0, 95.0);
    let t0 = Instant::now();
    tree.tick_all(t0);
    assert_eq!(scrolled_by(&tree, inner), 0.0);
    assert!(scrolled_by(&tree, outer) > 0.0, "the outer view took it");
}
