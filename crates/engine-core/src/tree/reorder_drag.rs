//! 0.6.18: moving the rows of a `reorderable` box, container or scroll view by the pointer and
//! the keyboard. The arithmetic is `crate::reorder`; this is the state machine around it: a press
//! on a row waits for the pointer to go far enough, the list then holds the pointer capture and
//! the row shows its `dragged_layer`, and the release says where the row goes.
//!
//! The tree is never changed here. What happens is queued as `ReorderEvent`s
//! (`take_reorder_events`) for the window to report to the app, which moves its own rows. The
//! rows of a scroll view are the children of its content, as for a selection.
//!
//! A tree with no `reorderable` node pays one emptiness test on a press and on a key, and a
//! `Option` test on a pointer move.

use super::*;
use crate::reorder::{
    AUTOSCROLL_MAX_PX, AUTOSCROLL_ZONE_PX, Axis, DRAG_START_PX, DROP_ZONE_PX, ReorderCancel,
    ReorderDrag, ReorderEvent, ReorderGhost, ReorderItems, ReorderPress, ReorderVisuals,
    ReorderWhat, contains, edge_step, exceeds, gap_at, inflate, key_step, move_target,
};
use crate::scrollbar::ScrollAxis;
use peniko::kurbo::Vec2;

impl Tree {
    /// Keeps `reorder_hosts` right about `id`, after a property of it changed: a box, container
    /// or scroll view is in it while it is `reorderable`. A drag in this list ends when it stops
    /// being one.
    pub fn refresh_reorder_host(&mut self, id: NodeId) {
        let on = self.nodes.get(id).is_some_and(|node| {
            Tree::holds_items(&node.kind) && node.reorder.as_deref().is_some_and(|r| r.enabled)
        });
        if on {
            self.reorder_hosts.insert(id);
            return;
        }
        self.reorder_hosts.remove(&id);
        if self.reorder_press.is_some_and(|p| p.list == id) {
            self.reorder_press = None;
        }
        if self.reorder_drag.is_some_and(|d| d.list == id) {
            self.reorder_abort(ReorderCancel::TreeChanged);
        }
    }

    /// What happened to `reorderable` lists since the last call, in order.
    pub fn take_reorder_events(&mut self) -> Vec<ReorderEvent> {
        std::mem::take(&mut self.reorder_events)
    }

    /// Whether the last key press was a row move (or an Alt+arrow at the end of a list, which
    /// moves nothing): it is not scrolled, typed or heard by anything else. Once.
    pub fn take_reorder_key(&mut self) -> bool {
        std::mem::take(&mut self.reorder_key_taken)
    }

    /// Whether a row of a list is being dragged by the pointer.
    pub fn reorder_dragging(&self) -> bool {
        self.reorder_drag.is_some()
    }

    /// What a drag in progress draws over the tree, window space: the line at the gap a release
    /// would use (not when that leaves the row where it is, or the pointer is out of the drop
    /// zone) and the ghost of the row. `None` when no drag by the pointer is on, which is what a
    /// tree with no `reorderable` node always answers, for the price of one test.
    pub fn reorder_visuals(&self) -> Option<ReorderVisuals> {
        let drag = self.reorder_drag?;
        let rows = self.reorder_valid(&drag)?;
        let pointer = self.pointer_at?;
        let options = self.nodes.get(drag.list)?.reorder.as_deref()?;
        let visible = self.reorder_visible(drag.list);
        let line = contains(inflate(visible, DROP_ZONE_PX), pointer)
            .then(|| {
                let rects: Vec<Rect> = rows.iter().map(|&row| self.reorder_bounds(row)).collect();
                let (axis, reversed) = self.reorder_axis(drag.list, &rows);
                let list = self.reorder_bounds(drag.list);
                let gap = gap_at(&rects, pointer, axis, reversed, (list.x0, list.width()));
                if move_target(drag.from, gap.slot) == drag.from {
                    return None;
                }
                let half = options.line_thickness / 2.0;
                let rect = match axis {
                    Axis::Vertical => {
                        Rect::new(gap.x, gap.y - half, gap.x + gap.length, gap.y + half)
                    }
                    Axis::Horizontal => {
                        Rect::new(gap.x - half, gap.y, gap.x + half, gap.y + gap.length)
                    }
                };
                let rect = rect.intersect(visible.inflate(half, half));
                let color = options
                    .line_color
                    .unwrap_or_else(|| self.scheme.get(crate::scheme::Role::Primary));
                (rect.width() > 0.0 && rect.height() > 0.0).then_some((rect, color))
            })
            .flatten();
        let ghost = options.ghost.then(|| {
            let row = self.reorder_bounds(drag.row);
            let at = Point::new(pointer.x - drag.grab.x, pointer.y - drag.grab.y);
            ReorderGhost {
                row: drag.row,
                parent: self.nodes[drag.row]
                    .parent
                    .map_or(Affine::IDENTITY, |parent| self.composed_transform(parent)),
                offset: Vec2::new(at.x - row.x0, at.y - row.y0),
                opacity: options.ghost_opacity,
                bounds: Rect::from_origin_size(at, row.size()),
            }
        });
        (line.is_some() || ghost.is_some()).then_some(ReorderVisuals { line, ghost })
    }

    /// Says a row went to place `to` of `count` rows, politely, as the list's `reorder_announce`
    /// has it (nothing when that is empty).
    fn reorder_announce(&mut self, list: NodeId, to: usize, count: usize) {
        let text = self
            .nodes
            .get(list)
            .and_then(|n| n.reorder.as_deref())
            .and_then(|r| r.announcement(to, count));
        if let Some(text) = text {
            self.announce(&text, false);
        }
    }

    /// Scrolls the nearest view around a list being dragged by the pointer along the list's axis
    /// (a wrapping row also vertically) while the pointer is in the 24 dp band at the edge of
    /// the view's visible part or past it: up to 16 dp per 16 ms, the faster the nearer the
    /// edge, by the time since the last tick (at most 0.1 s; the first tick counts as 16 ms).
    /// The drop place is read from the rows as they are when it is needed, so it follows the
    /// content. Whether a view moved, which keeps the frames coming.
    pub(super) fn reorder_autoscroll_tick(&mut self, now: Instant) -> bool {
        let Some(drag) = self.reorder_drag else {
            self.reorder_scroll_last = None;
            return false;
        };
        let dt = self.reorder_scroll_last.map_or(0.016, |last| {
            now.saturating_duration_since(last).as_secs_f64().min(0.1)
        });
        self.reorder_scroll_last = Some(now);
        let Some(pointer) = self.pointer_at else {
            return false;
        };
        let Some(rows) = self.reorder_valid(&drag) else {
            return false;
        };
        let (axis, _) = self.reorder_axis(drag.list, &rows);
        // Only a row that wraps has a second direction to scroll in.
        let wraps = self.item_parent(drag.list).is_some_and(|parent| {
            self.nodes[parent].layout_style.flex_wrap != taffy::style::FlexWrap::NoWrap
        });
        let along: &[ScrollAxis] = match axis {
            Axis::Vertical => &[ScrollAxis::Vertical],
            Axis::Horizontal if wraps => &[ScrollAxis::Horizontal, ScrollAxis::Vertical],
            Axis::Horizontal => &[ScrollAxis::Horizontal],
        };
        let chain: Vec<NodeId> = self.ancestors(drag.list).collect();
        let mut moved = false;
        for &scroll in along {
            // The nearest view along this axis that can go the way the edge asks: one at the end
            // of its range hands over to the next one out.
            for &view in &chain {
                let scrolls = self.nodes[view]
                    .kind
                    .scroller()
                    .is_some_and(|s| s.scroll_axes().contains(&scroll));
                if !scrolls {
                    continue;
                }
                let shown = self.reorder_visible(view);
                let (low, high, at) = match scroll {
                    ScrollAxis::Vertical => (shown.y0, shown.y1, pointer.y),
                    ScrollAxis::Horizontal => (shown.x0, shown.x1, pointer.x),
                };
                let step =
                    edge_step(at, low, high, AUTOSCROLL_ZONE_PX, AUTOSCROLL_MAX_PX) * dt / 0.016;
                let delta = step * self.physical_sign(view, scroll);
                if delta != 0.0 && self.can_scroll_axis(view, scroll, delta) {
                    self.scroll_axis_by(view, scroll, delta);
                    moved = true;
                    break;
                }
            }
        }
        moved
    }

    /// The rows of `host`, in order: the children of its content, or only the ones marked
    /// `reorder_row` when its `reorder_items` is `marked`.
    pub fn reorder_rows(&self, host: NodeId) -> Vec<NodeId> {
        let Some(parent) = self.item_parent(host) else {
            return Vec::new();
        };
        let marked = self.reorder_marked(host);
        self.content_children(parent)
            .iter()
            .copied()
            .filter(|&child| !marked || self.nodes[child].reorder_row.row)
            .collect()
    }

    fn reorder_marked(&self, host: NodeId) -> bool {
        self.nodes
            .get(host)
            .and_then(|n| n.reorder.as_deref())
            .is_some_and(|r| r.items == ReorderItems::Marked)
    }

    /// The `reorderable` list whose rows are the children of `parent`: `parent` itself, or the
    /// scroll view whose content `parent` is.
    fn reorder_host_of(&self, parent: NodeId) -> Option<NodeId> {
        let node = self.nodes.get(parent)?;
        if !matches!(node.kind, NodeKind::ScrollView(_)) && self.reorder_hosts.contains(&parent) {
            return Some(parent);
        }
        let view = node.parent?;
        (self.reorder_hosts.contains(&view)
            && matches!(self.nodes.get(view)?.kind, NodeKind::ScrollView(_))
            && self.item_parent(view) == Some(parent))
        .then_some(view)
    }

    /// The nearest row of a `reorderable` list that is or holds `node`, with its list.
    fn reorder_row_of(&self, node: NodeId) -> Option<(NodeId, NodeId)> {
        self.ancestors(node).find_map(|id| {
            let parent = self.nodes.get(id)?.parent?;
            let host = self.reorder_host_of(parent)?;
            let counts = !self.reorder_marked(host) || self.nodes[id].reorder_row.row;
            (counts && !self.is_overlay(id)).then_some((host, id))
        })
    }

    /// How `host`'s `rows` lie, and whether the first sits at the far end of that axis (a
    /// right-to-left row, a reversed flex direction, or both): read from where the rows are
    /// drawn, not from the flags that put them there.
    fn reorder_axis(&self, host: NodeId, rows: &[NodeId]) -> (Axis, bool) {
        let node = &self.nodes[host];
        let option = node.reorder.as_deref().map(|r| r.axis).unwrap_or_default();
        let parent = self.item_parent(host).unwrap_or(host);
        let axis = match option {
            crate::reorder::ReorderAxis::Vertical => Axis::Vertical,
            crate::reorder::ReorderAxis::Horizontal => Axis::Horizontal,
            crate::reorder::ReorderAxis::Auto => match &node.kind {
                NodeKind::ScrollView(state) if state.horizontal && !state.both => Axis::Horizontal,
                _ => match self.nodes[parent].layout_style.flex_direction {
                    taffy::style::FlexDirection::Row | taffy::style::FlexDirection::RowReverse => {
                        Axis::Horizontal
                    }
                    _ => Axis::Vertical,
                },
            },
        };
        (axis, self.reorder_reversed(axis, rows))
    }

    /// Whether the second row of the first two that share a line comes before the first along
    /// `axis` (rows with no layout yet, or fewer than two, are not reversed).
    fn reorder_reversed(&self, axis: Axis, rows: &[NodeId]) -> bool {
        let bounds = |id: NodeId| {
            let tn = *self.taffy_nodes.get(id)?;
            self.taffy.layout(tn).ok()?;
            Some(self.reorder_bounds(id))
        };
        for pair in rows.windows(2) {
            let (Some(a), Some(b)) = (bounds(pair[0]), bounds(pair[1])) else {
                return false;
            };
            return match axis {
                Axis::Vertical => (b.y0 + b.y1) < (a.y0 + a.y1),
                Axis::Horizontal => {
                    // A wrapped row's first two may be on different lines (one item a line).
                    if b.y0 >= a.y1 - 0.5 {
                        continue;
                    }
                    (b.x0 + b.x1) < (a.x0 + a.x1)
                }
            };
        }
        false
    }

    /// `id`'s box in window space (its bounding rectangle under its transform).
    fn reorder_bounds(&self, id: NodeId) -> Rect {
        let size = self.layout(id).size;
        self.composed_transform(id).transform_rect_bbox(Rect::new(
            0.0,
            0.0,
            f64::from(size.width),
            f64::from(size.height),
        ))
    }

    /// The part of `list` that shows: its box cut to the box of every ancestor that clips its
    /// children (a scroll view around it, or itself).
    fn reorder_visible(&self, list: NodeId) -> Rect {
        let mut shown = self.reorder_bounds(list);
        for ancestor in self.ancestors(list).skip(1) {
            if self.nodes[ancestor].clips_children() {
                shown = shown.intersect(self.reorder_bounds(ancestor));
            }
        }
        shown
    }

    /// A primary press landed on `node`: when it is on a row that a drag may start from, the
    /// press waits for the pointer to go far enough. The refusals: a press in a text input, on a
    /// disabled row, on a row that is `reorder_exempt`, off the handle of a row that has one, or
    /// with another node already holding the pointer.
    pub(super) fn reorder_press_begin(&mut self, node: NodeId, position: Point) {
        if self.reorder_hosts.is_empty() || self.pointer_capture.is_some() {
            return;
        }
        let Some((list, row)) = self.reorder_row_of(node) else {
            return;
        };
        if self.nodes[list].access.states.disabled || self.nodes[row].reorder_row.exempt {
            return;
        }
        let mut on_handle = false;
        for id in self.ancestors(node) {
            let held = &self.nodes[id];
            if held.access.states.disabled || matches!(held.kind, NodeKind::TextField(_)) {
                return;
            }
            if id == row {
                break;
            }
            on_handle |= held.reorder_row.handle;
        }
        if !on_handle && self.has_reorder_handle(row) {
            return;
        }
        self.reorder_press = Some(ReorderPress {
            list,
            row,
            origin: position,
        });
    }

    /// Whether a node inside `row` is its `reorder_handle`.
    fn has_reorder_handle(&self, row: NodeId) -> bool {
        self.nodes[row]
            .children
            .iter()
            .any(|&child| self.handle_below(child))
    }

    /// Whether `id` or a node below it is a handle, not looking into a nested `reorderable` list:
    /// the handles there are its rows'.
    fn handle_below(&self, id: NodeId) -> bool {
        let node = &self.nodes[id];
        node.reorder_row.handle
            || (!self.reorder_hosts.contains(&id)
                && node.children.iter().any(|&child| self.handle_below(child)))
    }

    /// The pointer moved: a waiting press that has gone far enough starts its drag (the window's
    /// `drag_start_px` when it is not 0, else 4 dp); a drag in progress is checked against the
    /// tree.
    pub(super) fn reorder_moved(&mut self, position: Point) {
        if let Some(press) = self.reorder_press {
            // The press ended (a window drag, the app's own drag) or another node took the
            // pointer: this is not going to be a row drag.
            if self.pressed.is_none() || self.pointer_capture.is_some() {
                self.reorder_press = None;
                return;
            }
            let start = if self.drag_start_px > 0.0 {
                self.drag_start_px
            } else {
                DRAG_START_PX
            };
            if exceeds(press.origin, position, start) {
                self.reorder_begin(press);
            }
        } else if let Some(drag) = self.reorder_drag
            && self.reorder_valid(&drag).is_none()
        {
            self.reorder_abort(ReorderCancel::TreeChanged);
        }
    }

    /// The press goes: the list holds the pointer, the row is lifted, `reorder_start` is queued.
    fn reorder_begin(&mut self, press: ReorderPress) {
        self.reorder_press = None;
        let rows = self.reorder_rows(press.list);
        let Some(from) = rows.iter().position(|&row| row == press.row) else {
            return;
        };
        self.list_press_cancel();
        // The press is the drag's now: the pressed row hears `pointer_cancel` and no click.
        let pressed = self.cancel_press();
        self.pointer_capture = Some(press.list);
        let bounds = self.reorder_bounds(press.row);
        self.reorder_drag = Some(ReorderDrag {
            list: press.list,
            row: press.row,
            from,
            grab: Vec2::new(press.origin.x - bounds.x0, press.origin.y - bounds.y0),
        });
        self.note_state_node(Some(press.row));
        self.dirty = true;
        self.reorder_events.push(ReorderEvent {
            list: press.list,
            row: press.row,
            from,
            what: ReorderWhat::Start { press: pressed },
        });
    }

    /// The rows of the list `drag` is in, when the dragged row is still the one it began on.
    fn reorder_valid(&self, drag: &ReorderDrag) -> Option<Vec<NodeId>> {
        if !self.reorder_hosts.contains(&drag.list) {
            return None;
        }
        // A list or row that was disabled under the drag ends it.
        if self.nodes[drag.list].access.states.disabled
            || self
                .nodes
                .get(drag.row)
                .is_none_or(|n| n.access.states.disabled)
        {
            return None;
        }
        let rows = self.reorder_rows(drag.list);
        (rows.get(drag.from) == Some(&drag.row)).then_some(rows)
    }

    /// The button went up. A drag ends: the row goes where the pointer let go, if that is in
    /// the list's drop zone and not where the row is. A press that never became a drag is
    /// forgotten and stays a click.
    pub(super) fn reorder_released(&mut self, position: Point, button: PointerButton) {
        if button != PointerButton::Primary {
            return;
        }
        self.reorder_press = None;
        let Some(drag) = self.reorder_drag.take() else {
            return;
        };
        if self.pointer_capture == Some(drag.list) {
            self.pointer_capture = None;
        }
        self.note_state_node(Some(drag.row));
        self.dirty = true;
        let event = |what| ReorderEvent {
            list: drag.list,
            row: drag.row,
            from: drag.from,
            what,
        };
        let Some(rows) = self.reorder_valid(&drag) else {
            self.reorder_events
                .push(event(ReorderWhat::Cancel(ReorderCancel::TreeChanged)));
            return;
        };
        let zone = inflate(self.reorder_visible(drag.list), DROP_ZONE_PX);
        if !contains(zone, position) {
            self.reorder_events
                .push(event(ReorderWhat::Cancel(ReorderCancel::DroppedOutside)));
            return;
        }
        let rects: Vec<Rect> = rows.iter().map(|&row| self.reorder_bounds(row)).collect();
        let (axis, reversed) = self.reorder_axis(drag.list, &rows);
        let list = self.reorder_bounds(drag.list);
        let gap = gap_at(&rects, position, axis, reversed, (list.x0, list.width()));
        let to = move_target(drag.from, gap.slot);
        if to != drag.from {
            self.reorder_events.push(event(ReorderWhat::Move {
                to,
                count: rows.len(),
                keyboard: false,
            }));
            self.reorder_announce(drag.list, to, rows.len());
        }
    }

    /// Ends the drag in progress, if any, with nothing moved; a press that is waiting is
    /// forgotten. The pointer capture is the caller's: it is already gone, or goes with the
    /// gesture.
    pub(super) fn reorder_end(&mut self, why: ReorderCancel) {
        self.reorder_press = None;
        if let Some(drag) = self.reorder_drag.take() {
            self.note_state_node(Some(drag.row));
            self.dirty = true;
            self.reorder_events.push(ReorderEvent {
                list: drag.list,
                row: drag.row,
                from: drag.from,
                what: ReorderWhat::Cancel(why),
            });
        }
    }

    /// `reorder_end`, and the list lets go of the pointer.
    pub(super) fn reorder_abort(&mut self, why: ReorderCancel) {
        if let Some(drag) = self.reorder_drag
            && self.pointer_capture == Some(drag.list)
        {
            self.pointer_capture = None;
        }
        self.reorder_end(why);
    }

    /// The pointer capture is about to be `now` (`None`: nobody's). A drag whose list does not
    /// hold it any more is over.
    pub(super) fn reorder_capture_moved(&mut self, now: Option<NodeId>) {
        if self.reorder_drag.is_some_and(|d| now != Some(d.list)) {
            self.reorder_end(ReorderCancel::CaptureLost);
        }
    }

    /// `id` and its subtree are leaving the tree, or the root it is under: a press or drag whose
    /// list or row is in it is over.
    pub(super) fn reorder_node_gone(&mut self, id: NodeId) {
        if self.reorder_press.is_none() && self.reorder_drag.is_none() {
            return;
        }
        let inside = |tree: &Self, node: NodeId| tree.ancestors(node).any(|a| a == id);
        if let Some(press) = self.reorder_press
            && (inside(self, press.list) || inside(self, press.row))
        {
            self.reorder_press = None;
        }
        if let Some(drag) = self.reorder_drag
            && (inside(self, drag.list) || inside(self, drag.row))
        {
            self.reorder_abort(ReorderCancel::TreeChanged);
        }
    }

    /// A key press: Alt and an arrow move the row that holds focus (or holds the node that
    /// does) one place in its `reorderable` list, along its axis; the nearest list that the key
    /// moves along takes it. Only Alt: Ctrl, Meta or Shift refuse it, and so does a text input
    /// holding focus, or a drag by the pointer in progress. A row at the end of its list stays
    /// where it is, and the key is taken all the same. Whether it was taken.
    pub(super) fn reorder_key(&mut self, key: Key, shift: bool) -> bool {
        if self.reorder_hosts.is_empty()
            || !matches!(
                key,
                Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
            )
        {
            return false;
        }
        let held = self.held;
        if !held.alt || held.ctrl || held.meta || held.shift || shift || self.reorder_drag.is_some()
        {
            return false;
        }
        let Some(focused) = self.focused else {
            return false;
        };
        if matches!(
            self.nodes.get(focused).map(|n| &n.kind),
            Some(NodeKind::TextField(_))
        ) {
            return false;
        }
        let chain: Vec<NodeId> = self.ancestors(focused).collect();
        for id in chain {
            let Some(parent) = self.nodes.get(id).and_then(|n| n.parent) else {
                break;
            };
            let Some(list) = self.reorder_host_of(parent) else {
                continue;
            };
            if self.reorder_marked(list) && !self.nodes[id].reorder_row.row {
                continue;
            }
            let rows = self.reorder_rows(list);
            let (axis, reversed) = self.reorder_axis(list, &rows);
            let Some(step) = key_step(axis, key, reversed) else {
                continue;
            };
            if self.nodes[list].access.states.disabled || self.nodes[id].access.states.disabled {
                return false;
            }
            self.reorder_key_taken = true;
            let Some(from) = rows.iter().position(|&row| row == id) else {
                return true;
            };
            let Some(to) = from.checked_add_signed(step).filter(|&to| to < rows.len()) else {
                return true;
            };
            self.reorder_events.push(ReorderEvent {
                list,
                row: id,
                from,
                what: ReorderWhat::Move {
                    to,
                    count: rows.len(),
                    keyboard: true,
                },
            });
            self.reorder_announce(list, to, rows.len());
            return true;
        }
        false
    }
}
