//! 0.6.18: `reorderable` containers -- the arithmetic and the types of moving a row of a box,
//! container or scroll view by the pointer and the keyboard. The state machine that drives them
//! is `tree/reorder.rs`; everything here is pure: where a gap is, which place a row ends up in,
//! which keys step.
//!
//! The engine never changes the tree: a move is an event (`reorder`) that says which row goes to
//! which place, and the app changes its own list. The rules and numbers are tess-ui's
//! (`reorder.py`, `drag.py`), which this replaces.

use std::ops::Range;

use peniko::Color;
use peniko::kurbo::{Affine, Point, Rect, Vec2};

use crate::input::Key;
use crate::node::NodeId;

/// How far a press must travel, in a straight line, before it is a drag, dp. A window's own
/// `drag_start_px`, when it is not zero, wins.
pub const DRAG_START_PX: f64 = 4.0;

/// How far past the list's visible rectangle a release still drops in it, dp.
pub const DROP_ZONE_PX: f64 = 24.0;

/// How near an edge, dp, the pointer starts scrolling the view under a drag.
pub const AUTOSCROLL_ZONE_PX: f64 = 24.0;

/// The fastest scroll step, dp per 16 ms tick, at the edge and past it.
pub const AUTOSCROLL_MAX_PX: f64 = 16.0;

/// The way a list's rows lie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReorderAxis {
    /// The container's flex direction; a scroll view that scrolls sideways is horizontal.
    #[default]
    Auto,
    Vertical,
    Horizontal,
}

impl ReorderAxis {
    /// The names `reorder_axis` takes.
    pub const ALL: [(&'static str, ReorderAxis); 3] = [
        ("auto", ReorderAxis::Auto),
        ("vertical", ReorderAxis::Vertical),
        ("horizontal", ReorderAxis::Horizontal),
    ];
}

/// Which children of a list are its rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReorderItems {
    /// Every child.
    #[default]
    All,
    /// Only the children marked `reorder_row`; the others (an indicator, a text field) stay out of
    /// it.
    Marked,
}

impl ReorderItems {
    /// The names `reorder_items` takes.
    pub const ALL: [(&'static str, ReorderItems); 2] =
        [("all", ReorderItems::All), ("marked", ReorderItems::Marked)];
}

/// What a box, container or scroll view says about being reordered. Boxed on the node: most
/// have none.
#[derive(Clone, Debug, PartialEq)]
pub struct ReorderList {
    /// `reorderable`.
    pub enabled: bool,
    /// `reorder_axis`.
    pub axis: ReorderAxis,
    /// `reorder_items`.
    pub items: ReorderItems,
    /// `reorder_line_color`: the drop line's color; `None` is the scheme's `primary`.
    pub line_color: Option<Color>,
    /// `reorder_line_thickness`, dp.
    pub line_thickness: f64,
    /// `reorder_ghost`: a copy of the row follows the pointer.
    pub ghost: bool,
    /// `reorder_ghost_opacity`, 0 to 1.
    pub ghost_opacity: f64,
    /// `reorder_announce`: what is announced when a row moves (`{position}`, `{count}`); empty
    /// announces nothing.
    pub announce: String,
}

/// The default of `reorder_line_thickness`, dp.
pub const LINE_THICKNESS: f64 = 2.0;

/// The default of `reorder_ghost_opacity`.
pub const GHOST_OPACITY: f64 = 0.92;

/// The default of `reorder_announce`.
pub const ANNOUNCE: &str = "Moved to position {position} of {count}";

impl Default for ReorderList {
    fn default() -> Self {
        Self {
            enabled: false,
            axis: ReorderAxis::default(),
            items: ReorderItems::default(),
            line_color: None,
            line_thickness: LINE_THICKNESS,
            ghost: true,
            ghost_opacity: GHOST_OPACITY,
            announce: ANNOUNCE.to_string(),
        }
    }
}

impl ReorderList {
    /// What is announced when a row goes to place `to` (0-based) of `count`: the template with
    /// `{position}` (1-based) and `{count}` filled in; `None` when the template is empty.
    pub fn announcement(&self, to: usize, count: usize) -> Option<String> {
        (!self.announce.trim().is_empty()).then(|| {
            self.announce
                .replace("{position}", &(to + 1).to_string())
                .replace("{count}", &count.to_string())
        })
    }
}

/// What any node says about being a row of a reorderable list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReorderRow {
    /// `reorder_row`: counts as a row when the list's `reorder_items` is `marked`.
    pub row: bool,
    /// `reorder_exempt`: a press on the row does not start a drag (it has its own). The keys
    /// still move it.
    pub exempt: bool,
    /// `reorder_handle`: marks a node inside a row that alone starts the row's drag, once any
    /// node in the row has it.
    pub handle: bool,
}

/// The axis a list's rows lie along, resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

/// Why a drag ended with nothing moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReorderCancel {
    /// Escape.
    Escape,
    /// The pointer capture went to another node, or was released.
    CaptureLost,
    /// The dragged row or the list left the tree, or the row is no longer where it was.
    TreeChanged,
    /// The pointer was let go outside the drop zone.
    DroppedOutside,
}

impl ReorderCancel {
    /// The `reason` of a `reorder_cancel` event.
    pub fn name(self) -> &'static str {
        match self {
            Self::Escape => "escape",
            Self::CaptureLost => "capture_lost",
            Self::TreeChanged => "tree_changed",
            Self::DroppedOutside => "dropped_outside",
        }
    }
}

/// What happened to a list, for the window to report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReorderWhat {
    /// A drag began. `press` is the node whose press it took (it hears `pointer_cancel`).
    Start { press: Option<NodeId> },
    /// Row `from` goes to place `to` (its index once it is taken out and put back).
    Move {
        to: usize,
        count: usize,
        keyboard: bool,
    },
    /// The drag ended with nothing moved.
    Cancel(ReorderCancel),
}

/// One thing that happened to a `reorderable` list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReorderEvent {
    pub list: NodeId,
    pub row: NodeId,
    /// The row's index among the list's rows when the drag began (or the key was pressed).
    pub from: usize,
    pub what: ReorderWhat,
}

/// A press that may become a drag.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReorderPress {
    pub list: NodeId,
    pub row: NodeId,
    pub origin: Point,
}

/// A drag in progress.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReorderDrag {
    pub list: NodeId,
    pub row: NodeId,
    pub from: usize,
    /// Where the pointer took the row, from the row's top left corner (window space): the ghost
    /// keeps it.
    pub grab: Vec2,
}

/// What a drag in progress draws over the tree: the line that marks the gap a drop would use and
/// a copy of the dragged row. Window space, logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct ReorderVisuals {
    /// The drop line and its color, cut to the list's visible part; `None` when the drop would
    /// not move the row or the pointer is outside the drop zone.
    pub line: Option<(Rect, Color)>,
    /// The copy of the row, when the list asks for one.
    pub ghost: Option<ReorderGhost>,
}

/// The copy of the dragged row that follows the pointer: the row's subtree drawn again, moved by
/// `offset`, at `opacity`, over everything.
#[derive(Clone, Debug, PartialEq)]
pub struct ReorderGhost {
    pub row: NodeId,
    /// The transform of the row's parent: the copy is walked from the row under it.
    pub parent: Affine,
    /// How far the copy is from the row.
    pub offset: Vec2,
    pub opacity: f64,
    /// Where the copy is.
    pub bounds: Rect,
}

/// How far past its box a row's paint is assumed to reach (shadows) when nothing better is
/// known, dp.
pub const GHOST_REACH: f64 = 24.0;

/// `rect` grown by `by` on every side.
pub fn inflate(rect: Rect, by: f64) -> Rect {
    rect.inflate(by, by)
}

/// Whether `point` is in `rect`, its edges included.
pub fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x0 && point.x <= rect.x1 && point.y >= rect.y0 && point.y <= rect.y1
}

/// Whether the pointer is `threshold` or more from `origin`: a straight line, not by axis.
pub fn exceeds(origin: Point, now: Point, threshold: f64) -> bool {
    (now - origin).hypot() >= threshold
}

/// The gap of a column of rows the pointer is nearest, as the index of the row after the gap
/// (`spans.len()` is the gap after the last): a row is passed once the pointer is beyond its
/// middle. `spans` are the rows' `(start, extent)` from the first to the last.
pub fn slot_at(spans: &[(f64, f64)], pointer: f64) -> usize {
    spans
        .iter()
        .filter(|&&(start, extent)| pointer > start + extent / 2.0)
        .count()
}

/// The index row `source` has once it is taken out and put into gap `slot` (as `slot_at` counts
/// them): the same as `source` when the gap is right before or after it, so nothing moves.
pub fn move_target(source: usize, slot: usize) -> usize {
    if slot > source { slot - 1 } else { slot }
}

/// The lines a row of items that may wrap is laid out in, as index ranges from the first item to
/// the last: an item starts a new line when its top is at or below the bottom of the line so far.
/// A row that does not wrap is one line.
pub fn flow_lines(rects: &[Rect]) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let (mut first, mut bottom) = (0, 0.0_f64);
    for (i, rect) in rects.iter().enumerate() {
        if i > 0 && rect.y0 >= bottom - 0.5 {
            lines.push(first..i);
            first = i;
            bottom = rect.y1;
        } else if i == 0 {
            bottom = rect.y1;
        } else {
            bottom = bottom.max(rect.y1);
        }
    }
    if !rects.is_empty() {
        lines.push(first..rects.len());
    }
    lines
}

/// Where a drop would go: the gap and the line that marks it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    /// The index of the row after the gap (`rects.len()`: after the last); `move_target` turns it
    /// into the row's new index.
    pub slot: usize,
    /// Where the line that marks the gap starts, and how long it is: across the column (a
    /// horizontal line) on a vertical axis, along the height of the line of rows the gap is in
    /// (a vertical line) on a horizontal one.
    pub x: f64,
    pub y: f64,
    pub length: f64,
}

/// `rects` mirrored along `axis`, for rows whose order runs against their coordinates.
fn mirrored(rects: &[Rect], axis: Axis) -> Vec<Rect> {
    rects
        .iter()
        .map(|r| match axis {
            Axis::Horizontal => Rect::new(-r.x1, r.y0, -r.x0, r.y1),
            Axis::Vertical => Rect::new(r.x0, -r.y1, r.x1, -r.y0),
        })
        .collect()
}

/// The gap among rows the pointer at `pos` is nearest. `reversed` is for rows whose first sits
/// at the far end of the axis (a right-to-left row): a row is then passed once the pointer is
/// before its middle. A horizontal row may wrap: the line nearest the pointer's height is the
/// one chosen. `across` is the list's `(left, width)`, the extent of a line on a vertical axis.
pub fn gap_at(rects: &[Rect], pos: Point, axis: Axis, reversed: bool, across: (f64, f64)) -> Gap {
    if reversed {
        let flipped = Point::new(
            if axis == Axis::Horizontal {
                -pos.x
            } else {
                pos.x
            },
            if axis == Axis::Vertical {
                -pos.y
            } else {
                pos.y
            },
        );
        let mut gap = gap_at(&mirrored(rects, axis), flipped, axis, false, across);
        match axis {
            Axis::Horizontal => gap.x = -gap.x,
            Axis::Vertical => gap.y = -gap.y,
        }
        return gap;
    }
    if axis == Axis::Vertical {
        let spans: Vec<(f64, f64)> = rects.iter().map(|r| (r.y0, r.y1 - r.y0)).collect();
        let slot = slot_at(&spans, pos.y);
        let y = match (rects.get(slot), rects.last()) {
            (Some(row), _) => row.y0,
            (None, Some(last)) => last.y1,
            (None, None) => 0.0,
        };
        return Gap {
            slot,
            x: across.0,
            y,
            length: across.1,
        };
    }
    let lines = flow_lines(rects);
    let reach = |line: &Range<usize>| {
        let (top, bottom) = line_span(&rects[line.clone()]);
        (top - pos.y).max(pos.y - bottom).max(0.0)
    };
    let Some(line) = lines
        .iter()
        .min_by(|a, b| reach(a).total_cmp(&reach(b)))
        .cloned()
    else {
        return Gap {
            slot: 0,
            x: across.0,
            y: 0.0,
            length: 0.0,
        };
    };
    let (first, stop) = (line.start, line.end);
    let slot = first
        + rects[first..stop]
            .iter()
            .filter(|r| pos.x > (r.x0 + r.x1) / 2.0)
            .count();
    let x = if slot >= stop {
        rects[stop - 1].x1
    } else if slot == first {
        rects[slot].x0
    } else {
        (rects[slot - 1].x1 + rects[slot].x0) / 2.0
    };
    let (top, bottom) = line_span(&rects[first..stop]);
    Gap {
        slot,
        x,
        y: top,
        length: bottom - top,
    }
}

/// The top and bottom of a line of rows.
fn line_span(line: &[Rect]) -> (f64, f64) {
    line.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(t, b), r| {
            (t.min(r.y0), b.max(r.y1))
        })
}

/// How far to scroll for a pointer at `pointer` in a viewport from `low` to `high`: 0 further
/// than `zone` from both edges, growing to `top_speed` at the edge and past it; negative near
/// `low` (scroll back), positive near `high`. A viewport smaller than two zones scrolls by the
/// nearer edge.
pub fn edge_step(pointer: f64, low: f64, high: f64, zone: f64, top_speed: f64) -> f64 {
    if zone <= 0.0 {
        return 0.0;
    }
    let (from_low, from_high) = (pointer - low, high - pointer);
    if from_low < zone && from_low <= from_high {
        return -top_speed * ((zone - from_low) / zone).min(1.0);
    }
    if from_high < zone {
        return top_speed * ((zone - from_high) / zone).min(1.0);
    }
    0.0
}

/// How many places `key` moves a row of a list whose rows lie along `axis`, with Alt held:
/// Up and Down on a vertical axis (-1, +1), Left and Right on a horizontal one. `reversed` is for
/// rows whose first sits at the far end (a right-to-left row), where Left goes to a later row.
pub fn key_step(axis: Axis, key: Key, reversed: bool) -> Option<isize> {
    let step = match (axis, key) {
        (Axis::Vertical, Key::ArrowUp) | (Axis::Horizontal, Key::ArrowLeft) => -1,
        (Axis::Vertical, Key::ArrowDown) | (Axis::Horizontal, Key::ArrowRight) => 1,
        _ => return None,
    };
    Some(if reversed { -step } else { step })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(x, y, x + w, y + h)
    }

    /// Three 100x20 rows in a column, 10 apart: tops 0, 30, 60.
    fn column() -> Vec<Rect> {
        (0..3)
            .map(|i| rect(0.0, f64::from(i) * 30.0, 100.0, 20.0))
            .collect()
    }

    /// Four 40x20 chips on one line, 10 apart.
    fn line() -> Vec<Rect> {
        (0..4)
            .map(|i| rect(f64::from(i) * 50.0, 0.0, 40.0, 20.0))
            .collect()
    }

    #[test]
    fn a_row_is_passed_once_the_pointer_is_beyond_its_middle() {
        let spans = [(0.0, 20.0), (30.0, 20.0), (60.0, 20.0)];
        assert_eq!(slot_at(&spans, -5.0), 0);
        assert_eq!(slot_at(&spans, 10.0), 0, "on the middle is not past it");
        assert_eq!(slot_at(&spans, 10.5), 1);
        assert_eq!(slot_at(&spans, 55.0), 2);
        assert_eq!(slot_at(&spans, 500.0), 3);
        assert_eq!(slot_at(&[], 5.0), 0);
    }

    #[test]
    fn to_index_is_the_place_after_the_row_is_taken_out_and_put_back() {
        // Moving row 1 of 4: the gaps are 0..=4.
        let targets: Vec<usize> = (0..=4).map(|slot| move_target(1, slot)).collect();
        assert_eq!(targets, [0, 1, 1, 2, 3]);
        // Right before or after the row itself is no move.
        assert_eq!(move_target(1, 1), 1);
        assert_eq!(move_target(1, 2), 1);
        assert_eq!(move_target(0, 1), 0);
        assert_eq!(move_target(0, 2), 1);
        assert_eq!(move_target(3, 4), 3);
        assert_eq!(move_target(3, 0), 0);
    }

    #[test]
    fn a_column_gap_is_a_line_across_at_the_top_of_the_row_after_it() {
        let rows = column();
        let gap = gap_at(
            &rows,
            Point::new(50.0, 35.0),
            Axis::Vertical,
            false,
            (5.0, 100.0),
        );
        assert_eq!(
            gap,
            Gap {
                slot: 1,
                x: 5.0,
                y: 30.0,
                length: 100.0
            }
        );
        // Past the last row's middle: the bottom of the last row.
        let end = gap_at(
            &rows,
            Point::new(50.0, 75.0),
            Axis::Vertical,
            false,
            (5.0, 100.0),
        );
        assert_eq!((end.slot, end.y), (3, 80.0));
        // No rows: slot 0.
        assert_eq!(
            gap_at(&[], Point::ORIGIN, Axis::Vertical, false, (0.0, 9.0)).slot,
            0
        );
    }

    #[test]
    fn a_reversed_column_counts_from_the_bottom() {
        // Column-reverse: child 0 at the bottom (y 60), child 2 at the top.
        let rows = vec![
            rect(0.0, 60.0, 100.0, 20.0),
            rect(0.0, 30.0, 100.0, 20.0),
            rect(0.0, 0.0, 100.0, 20.0),
        ];
        let at = |y: f64| {
            gap_at(
                &rows,
                Point::new(50.0, y),
                Axis::Vertical,
                true,
                (0.0, 100.0),
            )
        };
        // Row 0's middle is 70, row 1's 40: the pointer at 35 is above both, so it has passed
        // both, and the gap is next to row 2, at its bottom edge.
        assert_eq!((at(35.0).slot, at(35.0).y), (2, 20.0));
        // Below row 0's middle nothing is passed: the gap is at row 0's bottom edge.
        assert_eq!((at(75.0).slot, at(75.0).y), (0, 80.0));
        // Above everything: after the last child, at the top of the column.
        assert_eq!((at(-4.0).slot, at(-4.0).y), (3, 0.0));
    }

    #[test]
    fn a_row_of_chips_finds_the_gap_by_their_middles() {
        let chips = line();
        // Middles at 20, 70, 120, 170.
        let gap = gap_at(
            &chips,
            Point::new(75.0, 10.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!(gap.slot, 2);
        assert_eq!(
            (gap.x, gap.y, gap.length),
            (95.0, 0.0, 20.0),
            "the mean of the gap"
        );
        let start = gap_at(
            &chips,
            Point::new(3.0, 10.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!(
            (start.slot, start.x),
            (0, 0.0),
            "the left edge of the first"
        );
        let end = gap_at(
            &chips,
            Point::new(900.0, 10.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!((end.slot, end.x), (4, 190.0), "the right edge of the last");
    }

    #[test]
    fn a_right_to_left_row_passes_chips_from_the_right() {
        // Child 0 at the right end (x 150..190), child 3 at the left; middles 170, 120, 70, 20.
        let chips: Vec<Rect> = line().into_iter().rev().collect();
        let at = |x: f64| {
            gap_at(
                &chips,
                Point::new(x, 10.0),
                Axis::Horizontal,
                true,
                (0.0, 0.0),
            )
        };
        // Right of child 0's middle is before it: the gap at its right edge.
        assert_eq!((at(175.0).slot, at(175.0).x), (0, 190.0));
        // Left of that middle it is passed: the gap between child 0 and child 1.
        assert_eq!((at(165.0).slot, at(165.0).x), (1, 145.0));
        // Left of every middle: after the last child, at the left edge of the row.
        assert_eq!((at(-50.0).slot, at(-50.0).x), (4, 0.0));
    }

    /// Chips that wrap: two lines of three (tops 0 and 30).
    fn wrapped() -> Vec<Rect> {
        (0..6)
            .map(|i| rect(f64::from(i % 3) * 50.0, f64::from(i / 3) * 30.0, 40.0, 20.0))
            .collect()
    }

    #[test]
    fn flow_lines_start_a_new_line_when_a_top_reaches_the_bottom_so_far() {
        assert_eq!(flow_lines(&wrapped()), [0..3, 3..6]);
        let lines = flow_lines(&line());
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0], 0..4);
        assert!(flow_lines(&[]).is_empty());
        // Half a pixel of overlap still starts a line (the rule's tolerance).
        let touching = [rect(0.0, 0.0, 10.0, 20.0), rect(0.0, 19.6, 10.0, 20.0)];
        assert_eq!(flow_lines(&touching), [0..1, 1..2]);
        // Items of different heights share a line until one starts below the tallest.
        let uneven = [
            rect(0.0, 0.0, 10.0, 20.0),
            rect(20.0, 0.0, 10.0, 40.0),
            rect(40.0, 30.0, 10.0, 10.0),
            rect(60.0, 45.0, 10.0, 10.0),
        ];
        assert_eq!(flow_lines(&uneven), [0..3, 3..4]);
    }

    #[test]
    fn a_wrapped_row_looks_for_the_gap_in_the_nearest_line() {
        let chips = wrapped();
        // Between the lines but nearer the second: the pointer at y 26 is 4 below line one's
        // bottom (20) and 4 above line two's top (30); a tie goes to the first line.
        let tie = gap_at(
            &chips,
            Point::new(75.0, 25.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!(tie.slot, 2);
        let second = gap_at(
            &chips,
            Point::new(75.0, 28.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!(
            second.slot, 5,
            "line two starts at 3; 75 is past the middle at 70"
        );
        assert_eq!((second.y, second.length), (30.0, 20.0));
        // The end of line one is the slot that starts line two: the gap after chip 2.
        let end_one = gap_at(
            &chips,
            Point::new(400.0, 10.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!((end_one.slot, end_one.x), (3, 140.0));
        // The start of line two.
        let start_two = gap_at(
            &chips,
            Point::new(0.0, 40.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!((start_two.slot, start_two.x), (3, 0.0));
        // Far below the last line is still the last line.
        let below = gap_at(
            &chips,
            Point::new(400.0, 900.0),
            Axis::Horizontal,
            false,
            (0.0, 0.0),
        );
        assert_eq!(below.slot, 6);
    }

    #[test]
    fn the_edge_step_grows_toward_the_edge_and_the_nearer_edge_wins() {
        let step = |p| edge_step(p, 0.0, 400.0, 24.0, 16.0);
        assert_eq!(step(200.0), 0.0);
        assert_eq!(step(24.0), 0.0);
        assert_eq!(step(12.0), -8.0);
        assert_eq!(step(0.0), -16.0);
        assert_eq!(step(-50.0), -16.0);
        assert_eq!(step(388.0), 8.0);
        assert_eq!(step(500.0), 16.0);
        // A viewport under two zones: the nearer edge.
        assert!(edge_step(10.0, 0.0, 30.0, 24.0, 16.0) < 0.0);
        assert!(edge_step(20.0, 0.0, 30.0, 24.0, 16.0) > 0.0);
        assert_eq!(edge_step(5.0, 0.0, 400.0, 0.0, 16.0), 0.0);
    }

    #[test]
    fn a_threshold_is_a_straight_line() {
        let origin = Point::new(10.0, 10.0);
        assert!(!exceeds(origin, Point::new(12.9, 10.0), 4.0));
        assert!(exceeds(origin, Point::new(14.0, 10.0), 4.0));
        assert!(
            !exceeds(origin, Point::new(12.0, 12.0), 4.0),
            "2.83 along the diagonal"
        );
        assert!(
            exceeds(origin, Point::new(13.0, 13.0), 4.0),
            "4.24 along it"
        );
    }

    #[test]
    fn keys_step_along_the_axis_and_mirror_when_the_row_runs_backwards() {
        assert_eq!(key_step(Axis::Vertical, Key::ArrowUp, false), Some(-1));
        assert_eq!(key_step(Axis::Vertical, Key::ArrowDown, false), Some(1));
        assert_eq!(key_step(Axis::Vertical, Key::ArrowLeft, false), None);
        assert_eq!(key_step(Axis::Horizontal, Key::ArrowLeft, false), Some(-1));
        assert_eq!(key_step(Axis::Horizontal, Key::ArrowRight, false), Some(1));
        assert_eq!(key_step(Axis::Horizontal, Key::ArrowUp, false), None);
        assert_eq!(key_step(Axis::Horizontal, Key::ArrowLeft, true), Some(1));
        assert_eq!(key_step(Axis::Horizontal, Key::ArrowRight, true), Some(-1));
        assert_eq!(key_step(Axis::Horizontal, Key::Home, false), None);
    }

    #[test]
    fn the_drop_zone_is_the_visible_rectangle_grown_by_24() {
        let zone = inflate(Rect::new(10.0, 10.0, 110.0, 60.0), DROP_ZONE_PX);
        assert!(contains(zone, Point::new(-14.0, 10.0)));
        assert!(!contains(zone, Point::new(-14.5, 10.0)));
        assert!(contains(zone, Point::new(134.0, 84.0)));
        assert!(!contains(zone, Point::new(134.0, 84.5)));
    }
}
