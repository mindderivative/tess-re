//! Pointer-move coalescing (P-coalesce).
//!
//! A fast mouse delivers hundreds of motion events a second, and each used to be its own
//! `PointerMoved` dispatch (hit test, hover, drag follow, Python delivery). The loop spent
//! its whole turn in input handling and frames starved. Browsers coalesce `pointermove`
//! for the same reason: only the latest position of a batch matters, because the engine's
//! gestures read positions, never the path.
//!
//! The rule that keeps this lossless in *order*: a pending move is flushed (dispatched with
//! its latest position) before any other event of the same window is handled, so a press
//! sees the final position of the move that preceded it. It is also flushed at the end of
//! the loop's batch (`about_to_wait`, the end of a Wayland dispatch) and before a frame is
//! drawn. Intermediate positions inside one batch are dropped.

use peniko::kurbo::Point;

/// The latest not-yet-dispatched pointer position of one window.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PendingMove {
    latest: Option<Point>,
}

impl PendingMove {
    /// Records a move; an earlier pending position is replaced.
    pub fn push(&mut self, position: Point) {
        self.latest = Some(position);
    }

    /// Takes the pending position, leaving nothing pending.
    pub fn take(&mut self) -> Option<Point> {
        self.latest.take()
    }

    /// The ordering rule: the position to dispatch before handling an event. A move
    /// (`event_is_move`) just replaces the pending one, so nothing is due; any other event
    /// takes the pending move out first.
    pub fn due_before(&mut self, event_is_move: bool) -> Option<Point> {
        if event_is_move { None } else { self.take() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_returns_the_last_push() {
        let mut p = PendingMove::default();
        p.push(Point::new(1.0, 1.0));
        p.push(Point::new(2.0, 3.0));
        p.push(Point::new(9.0, 8.0));
        assert_eq!(p.take(), Some(Point::new(9.0, 8.0)));
    }

    #[test]
    fn take_empties_it() {
        let mut p = PendingMove::default();
        assert_eq!(p.take(), None);
        p.push(Point::new(4.0, 4.0));
        assert!(p.take().is_some());
        assert_eq!(p.take(), None);
    }

    #[test]
    fn another_event_flushes_the_pending_move_first() {
        let mut p = PendingMove::default();
        p.push(Point::new(5.0, 6.0));
        // A press arrives: the move is dispatched first, with the latest position.
        assert_eq!(p.due_before(false), Some(Point::new(5.0, 6.0)));
        assert_eq!(p.due_before(false), None);
    }

    #[test]
    fn a_move_never_flushes_itself() {
        let mut p = PendingMove::default();
        p.push(Point::new(1.0, 2.0));
        assert_eq!(p.due_before(true), None);
        p.push(Point::new(3.0, 4.0));
        assert_eq!(p.due_before(true), None);
        assert_eq!(p.take(), Some(Point::new(3.0, 4.0)));
    }

    #[test]
    fn a_batch_of_moves_then_a_press_then_moves_keeps_the_order() {
        // move, move, press, move  =>  dispatch: move(latest before press), press, move.
        let mut p = PendingMove::default();
        let mut log = Vec::new();
        let events: [(&str, Point); 4] = [
            ("move", Point::new(1.0, 1.0)),
            ("move", Point::new(2.0, 2.0)),
            ("press", Point::new(2.0, 2.0)),
            ("move", Point::new(3.0, 3.0)),
        ];
        for (kind, at) in events {
            if let Some(due) = p.due_before(kind == "move") {
                log.push(("move", due));
            }
            if kind == "move" {
                p.push(at);
            } else {
                log.push((kind, at));
            }
        }
        if let Some(due) = p.take() {
            log.push(("move", due));
        }
        assert_eq!(
            log,
            vec![
                ("move", Point::new(2.0, 2.0)),
                ("press", Point::new(2.0, 2.0)),
                ("move", Point::new(3.0, 3.0)),
            ]
        );
    }
}
