//! Undo and redo for a text input, opt in (`TextFieldState::history`).
//!
//! The pure part -- transactions and the rules that decide which edits share one -- has no tree
//! and no clock of its own, so it is tested alone; `impl TextFieldState` at the end applies a
//! transaction to a field. Every engine-side edit of a field's text is `TextFieldState::splice`,
//! which records into the open [`Transaction`] while a [`History`] exists.
//!
//! A transaction is the unit of undo: the edits one stretch of typing (or one delete run, paste,
//! cut...) made, with the selection before the first and after the last.
//!
//! # When an edit joins the open transaction
//!
//! An action (a key press, a text input, a cut) is one or more edits (typing over a selection
//! deletes, then inserts). The first edit of an action joins the newest transaction only if all of
//! these hold; else it opens a new one:
//!
//! 1. the newest transaction is still open (an undo or redo, `clear` or a limit closes it);
//! 2. the action is of the same [`EditKind`], and the kind merges (`Typing`, `Backspace`,
//!    `Delete`; a `Paste` and a `Cut` are always their own, and so is a `Programmatic` edit
//!    unless it asked to merge, `node.edit(..., group="merge")`, with a `Programmatic` one);
//! 3. both are whitespace typing or neither is: a typed space, tab or line feed starts a
//!    transaction of its own (a run of typed whitespace shares one), and the word typed after it
//!    starts another. Backspace and Delete have no whitespace rule;
//! 4. the selection right before the action is the selection the transaction ended with: a caret
//!    or selection moved by a key, the pointer or `set(selection=...)` since splits it;
//! 5. less than [`MERGE_WINDOW`] has passed since the transaction's last edit (the caller's
//!    clock, so `Window.advance` drives it in tests).
//!
//! Every later edit of the same action joins the transaction the first one joined or opened. A new
//! edit empties the redo stack. At most [`MAX_TRANSACTIONS`] transactions and [`MAX_BYTES`] of
//! recorded text are kept (both stacks together): the oldest go first.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::input::{InputEvent, Key};
use crate::node::TextFieldState;

/// How long a pause ends a transaction.
pub const MERGE_WINDOW: Duration = Duration::from_millis(400);
/// The most transactions kept, undo and redo together.
pub const MAX_TRANSACTIONS: usize = 1000;
/// The most recorded text kept (what edits removed and inserted), undo and redo together.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// What made an edit: transactions of one kind that merge are told apart from the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// A typed character, Enter, Tab or Space.
    Typing,
    Backspace,
    Delete,
    /// Several characters at once: a paste, or an input method's commit.
    Paste,
    Cut,
    /// A change of the text with no key behind it.
    Programmatic,
}

impl EditKind {
    fn merges(self) -> bool {
        matches!(self, Self::Typing | Self::Backspace | Self::Delete)
    }
}

/// A selection: where it started and where the caret is (equal for a caret).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

/// One splice: at `start`, `removed` was replaced by `inserted`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub removed: String,
    pub inserted: String,
}

impl Edit {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

/// The edits of one undo step, in the order they were made.
#[derive(Clone, Debug)]
pub struct Transaction {
    pub kind: EditKind,
    pub edits: Vec<Edit>,
    /// The selection before the first edit.
    pub before: Sel,
    /// The selection after the last.
    pub after: Sel,
    last_at: Instant,
    whitespace: bool,
    bytes: usize,
}

/// The action being recorded: what the tree knew when it began.
struct Action {
    kind: EditKind,
    whitespace: bool,
    now: Instant,
    before: Sel,
    /// Whether an edit of it has been recorded.
    started: bool,
    /// Whether the first edit opened a transaction (rather than joining one).
    opened: bool,
    /// The redo stack that first edit emptied, to give back if the edit is taken back.
    stash: Vec<Transaction>,
    /// A `Programmatic` action that may join the newest transaction if it is one too (the same
    /// rules as typing but for the kind and whitespace): `node.edit(..., group="merge")`.
    merge: bool,
}

/// A text input's undo and redo stacks.
#[derive(Default)]
pub struct History {
    undo: VecDeque<Transaction>,
    redo: Vec<Transaction>,
    /// Recorded text in both stacks.
    bytes: usize,
    /// Whether the newest undo transaction may take more edits.
    open: bool,
    action: Option<Action>,
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Empties both stacks.
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.bytes = 0;
        self.open = false;
        self.action = None;
    }

    /// How many transactions are kept: `(undo, redo)`.
    pub fn len(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    /// Starts an action of `kind` at `now`, with the selection `before` it. `whitespace`: it types
    /// whitespace (a typed space, tab or line feed).
    pub fn begin(&mut self, kind: EditKind, whitespace: bool, now: Instant, before: Sel) {
        self.begin_merging(kind, now, before, false);
        if let Some(action) = self.action.as_mut() {
            action.whitespace = whitespace;
        }
    }

    /// Starts an action of `kind` that is not whitespace typing; with `merge` a `Programmatic`
    /// one may join the newest transaction (rules 1, 4 and 5 of the module docs, and that it is
    /// `Programmatic` too), which no other kind of action but typing and deleting does.
    pub fn begin_merging(&mut self, kind: EditKind, now: Instant, before: Sel, merge: bool) {
        self.action = Some(Action {
            kind,
            whitespace: false,
            now,
            before,
            started: false,
            opened: false,
            stash: Vec::new(),
            merge,
        });
    }

    /// Ends the action with the selection `after` it.
    pub fn end(&mut self, after: Sel) {
        let Some(action) = self.action.take() else {
            return;
        };
        if !action.started {
            return;
        }
        self.bytes -= action.stash.iter().map(|t| t.bytes).sum::<usize>();
        if let Some(top) = self.undo.back_mut() {
            top.after = after;
            top.last_at = action.now;
        }
        self.trim();
    }

    /// Records `edit`. `current` is the selection at this moment, for an edit made outside an
    /// action (it is then a transaction of its own, ending with the caret after the insertion).
    pub fn record(&mut self, edit: Edit, current: Sel) {
        let implicit = self.action.is_none();
        if implicit {
            self.begin(EditKind::Programmatic, false, Instant::now(), current);
        }
        let after = Sel {
            anchor: edit.start + edit.inserted.len(),
            head: edit.start + edit.inserted.len(),
        };
        let joins = {
            let action = self.action.as_ref().expect("an action is open");
            !action.started && self.joins(action)
        };
        let action = self.action.as_mut().expect("an action is open");
        if !action.started {
            action.started = true;
            action.stash = std::mem::take(&mut self.redo);
            if !joins {
                action.opened = true;
                self.undo.push_back(Transaction {
                    kind: action.kind,
                    edits: Vec::new(),
                    before: action.before,
                    after: action.before,
                    last_at: action.now,
                    whitespace: action.whitespace,
                    bytes: 0,
                });
            }
            self.open = true;
        }
        let top = self.undo.back_mut().expect("a transaction is open");
        top.bytes += edit.bytes();
        self.bytes += edit.bytes();
        top.edits.push(edit);
        if implicit {
            self.end(after);
        }
    }

    /// Whether `action`'s first edit joins the newest transaction (rules 1 to 5 above).
    fn joins(&self, action: &Action) -> bool {
        let Some(top) = self.undo.back() else {
            return false;
        };
        self.open
            && (action.kind.merges() || (action.merge && action.kind == EditKind::Programmatic))
            && top.kind == action.kind
            && top.whitespace == action.whitespace
            && top.after == action.before
            && action.now.saturating_duration_since(top.last_at) < MERGE_WINDOW
    }

    /// Takes back the newest recorded edit of the open action (the caller put the text back; the
    /// edit was `edit_bytes` of recorded text), and with it the transaction it opened and the redo
    /// stack it emptied.
    pub fn forget_last(&mut self, edit_bytes: usize) {
        let Some(action) = self.action.as_mut() else {
            return;
        };
        if !action.started {
            return;
        }
        let Some(top) = self.undo.back_mut() else {
            return;
        };
        if top.edits.pop().is_none() {
            return;
        }
        top.bytes -= edit_bytes;
        self.bytes -= edit_bytes;
        if top.edits.is_empty() && action.opened {
            self.undo.pop_back();
            self.redo = std::mem::take(&mut action.stash);
            action.started = false;
            action.opened = false;
            self.open = !self.undo.is_empty();
        }
    }

    /// Takes the newest transaction off the undo stack, to be applied backwards; give it to
    /// `finish_undo` after.
    pub fn pop_undo(&mut self) -> Option<Transaction> {
        self.action = None;
        self.open = false;
        self.undo.pop_back()
    }

    /// Puts a transaction `pop_undo` gave, now undone, on the redo stack.
    pub fn finish_undo(&mut self, t: Transaction) {
        self.redo.push(t);
    }

    /// Takes the newest transaction off the redo stack, to be applied again.
    pub fn pop_redo(&mut self) -> Option<Transaction> {
        self.action = None;
        self.open = false;
        self.redo.pop()
    }

    /// Puts a transaction `pop_redo` gave, now redone, back on the undo stack.
    pub fn finish_redo(&mut self, t: Transaction) {
        self.undo.push_back(t);
    }

    /// The transaction `undo` would apply next, without taking it.
    pub fn peek_undo(&self) -> Option<&Transaction> {
        self.undo.back()
    }

    /// The transaction `redo` would apply next, without taking it.
    pub fn peek_redo(&self) -> Option<&Transaction> {
        self.redo.last()
    }

    /// Drops the oldest transactions past the limits.
    fn trim(&mut self) {
        while self.undo.len() + self.redo.len() > MAX_TRANSACTIONS || self.bytes > MAX_BYTES {
            if let Some(oldest) = self.undo.pop_front() {
                self.bytes -= oldest.bytes;
            } else if !self.redo.is_empty() {
                let oldest = self.redo.remove(0);
                self.bytes -= oldest.bytes;
            } else {
                break;
            }
        }
        self.open = self.open && !self.undo.is_empty();
    }
}

/// What kind of edit `event` makes if it edits a text input, and whether it types whitespace.
pub fn action_for(event: &InputEvent) -> (EditKind, bool) {
    match event {
        InputEvent::KeyPressed {
            key: Key::Backspace,
            ..
        } => (EditKind::Backspace, false),
        InputEvent::KeyPressed {
            key: Key::Delete, ..
        } => (EditKind::Delete, false),
        InputEvent::KeyPressed {
            key: Key::Enter | Key::Tab | Key::Space,
            ..
        } => (EditKind::Typing, true),
        InputEvent::TextInput(text) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => (EditKind::Typing, c.is_whitespace()),
                _ => (EditKind::Paste, false),
            }
        }
        _ => (EditKind::Typing, false),
    }
}

impl TextFieldState {
    /// The selection as the history records it.
    pub fn sel(&self) -> Sel {
        Sel {
            anchor: self.selection_anchor.unwrap_or(self.cursor),
            head: self.cursor,
        }
    }

    /// Turns undo and redo on (an empty history) or off (dropping it).
    pub fn set_history(&mut self, on: bool) {
        if on {
            self.history.get_or_insert_with(Default::default);
        } else {
            self.history = None;
        }
    }

    /// Whether there is an edit to undo.
    pub fn can_undo(&self) -> bool {
        self.history.as_deref().is_some_and(History::can_undo)
    }

    /// Whether there is an undone edit to redo.
    pub fn can_redo(&self) -> bool {
        self.history.as_deref().is_some_and(History::can_redo)
    }

    /// Empties the history, if there is one.
    pub fn clear_history(&mut self) {
        if let Some(history) = self.history.as_deref_mut() {
            history.clear();
        }
    }

    /// Starts recording an action (see `History::begin`); nothing without a history.
    pub fn history_begin(&mut self, kind: EditKind, whitespace: bool, now: Instant) {
        let before = self.sel();
        if let Some(history) = self.history.as_deref_mut() {
            history.begin(kind, whitespace, now, before);
        }
    }

    /// Ends the action, with the selection as it is now.
    pub fn history_end(&mut self) {
        let after = self.sel();
        if let Some(history) = self.history.as_deref_mut() {
            history.end(after);
        }
    }

    /// Puts the selection to `sel`, clamped to the text and to character boundaries.
    fn restore_selection(&mut self, sel: Sel) {
        let clamp = |mut at: usize| {
            at = at.min(self.content.len());
            while !self.content.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let (anchor, head) = (clamp(sel.anchor), clamp(sel.head));
        self.cursor = head;
        self.selection_anchor = (anchor != head).then_some(anchor);
        self.goal_column = None;
        self.goal_x = None;
        self.preedit = None;
        self.last_inserted = None;
    }

    /// Whether every edit of `t` fits the text as it is: a transaction that does not means the
    /// history is out of step with the text. The edits are undone newest first and redone oldest
    /// first, each against the text the one before left.
    fn fits(&self, t: &Transaction, forward: bool) -> bool {
        let mut len = self.content.len();
        let mut step = |e: &Edit| {
            let (old, new) = if forward {
                (e.removed.len(), e.inserted.len())
            } else {
                (e.inserted.len(), e.removed.len())
            };
            let fits = e.start + old <= len;
            len = len.saturating_sub(old) + new;
            fits
        };
        if forward {
            t.edits.iter().all(&mut step)
        } else {
            t.edits.iter().rev().all(&mut step)
        }
    }

    /// Undoes the newest transaction: its edits backwards through `splice` (so the folds and
    /// spans move as for any edit), then the selection from before it. `false`, changing nothing,
    /// with no history, nothing to undo, or a read-only input.
    pub fn undo(&mut self) -> bool {
        self.replay(false)
    }

    /// Redoes the newest undone transaction, then restores the selection from after it.
    pub fn redo(&mut self) -> bool {
        self.replay(true)
    }

    fn replay(&mut self, forward: bool) -> bool {
        if self.read_only {
            return false;
        }
        // Taken out, so the splices below record nothing.
        let Some(mut history) = self.history.take() else {
            return false;
        };
        let popped = if forward {
            history.pop_redo()
        } else {
            history.pop_undo()
        };
        let done = match popped {
            Some(t) if self.fits(&t, forward) => {
                if forward {
                    for e in &t.edits {
                        self.splice(e.start..e.start + e.removed.len(), &e.inserted);
                    }
                    self.restore_selection(t.after);
                    history.finish_redo(t);
                } else {
                    for e in t.edits.iter().rev() {
                        self.splice(e.start..e.start + e.inserted.len(), &e.removed);
                    }
                    self.restore_selection(t.before);
                    history.finish_undo(t);
                }
                true
            }
            // Out of step with the text (it was changed some way the history did not see): it
            // cannot be replayed, and nothing else can be trusted either.
            Some(_) => {
                history.clear();
                false
            }
            None => false,
        };
        self.history = Some(history);
        done
    }

    /// Takes back the newest recorded edit of the open action, for an edit that was refused after
    /// it was made (see `undo_edit`).
    pub(crate) fn history_forget_last(&mut self, edit_bytes: usize) {
        if let Some(history) = self.history.as_deref_mut() {
            history.forget_last(edit_bytes);
        }
    }

    /// New: the net change `undo` (or, `forward`, `redo`) would make to the text, without making
    /// it, as the smallest differing span: bytes `start..start + removed.len()` of the text now
    /// are replaced by `inserted`. `None` where `undo`/`redo` would change nothing: no history,
    /// nothing to replay, a read-only input, or a history out of step with the text. A transaction
    /// whose edits cancel out is `Some` with both texts empty.
    pub fn replay_preview(&self, forward: bool) -> Option<Edit> {
        if self.read_only {
            return None;
        }
        let history = self.history.as_deref()?;
        let t = if forward {
            history.peek_redo()
        } else {
            history.peek_undo()
        }?;
        if !self.fits(t, forward) {
            return None;
        }
        let mut new = self.content.clone();
        let mut apply = |start: usize, old_len: usize, text: &str| -> Option<()> {
            let end = start.checked_add(old_len)?;
            (new.is_char_boundary(start) && new.is_char_boundary(end))
                .then(|| new.replace_range(start..end, text))
        };
        if forward {
            for e in &t.edits {
                apply(e.start, e.removed.len(), &e.inserted)?;
            }
        } else {
            for e in t.edits.iter().rev() {
                apply(e.start, e.inserted.len(), &e.removed)?;
            }
        }
        let old = &self.content;
        let prefix: usize = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let suffix: usize = old[prefix..]
            .chars()
            .rev()
            .zip(new[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        Some(Edit {
            start: prefix,
            removed: old[prefix..old.len() - suffix].to_string(),
            inserted: new[prefix..new.len() - suffix].to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64, base: Instant) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn caret(n: usize) -> Sel {
        Sel { anchor: n, head: n }
    }

    fn ins(start: usize, text: &str) -> Edit {
        Edit {
            start,
            removed: String::new(),
            inserted: text.to_string(),
        }
    }

    /// One typed character at `start`, as an action, `ms` after `base`.
    fn type_char(h: &mut History, base: Instant, ms: u64, start: usize, c: &str, ws: bool) {
        h.begin(EditKind::Typing, ws, at(ms, base), caret(start));
        h.record(ins(start, c), caret(start));
        h.end(caret(start + c.len()));
    }

    fn sizes(h: &History) -> Vec<usize> {
        h.undo.iter().map(|t| t.edits.len()).collect()
    }

    #[test]
    fn continuous_typing_is_one_transaction() {
        let (mut h, t0) = (History::default(), Instant::now());
        for (i, c) in "hello".chars().enumerate() {
            type_char(&mut h, t0, i as u64 * 50, i, &c.to_string(), false);
        }
        assert_eq!(h.len(), (1, 0));
        let t = h.pop_undo().unwrap();
        assert_eq!(t.edits.len(), 5);
        assert_eq!((t.before, t.after), (caret(0), caret(5)));
    }

    #[test]
    fn whitespace_is_a_transaction_of_its_own_and_so_is_the_word_after() {
        let (mut h, t0) = (History::default(), Instant::now());
        for (i, c) in "hello world".chars().enumerate() {
            type_char(&mut h, t0, i as u64 * 30, i, &c.to_string(), c == ' ');
        }
        assert_eq!(sizes(&h), [5, 1, 5], "hello | ' ' | world");
        // A run of typed whitespace shares one transaction.
        let mut h = History::default();
        for (i, c) in "a  \n b".chars().enumerate() {
            type_char(
                &mut h,
                t0,
                i as u64 * 10,
                i,
                &c.to_string(),
                c.is_whitespace(),
            );
        }
        assert_eq!(
            sizes(&h),
            [1, 4, 1],
            "a | two spaces, a line feed and a space | b"
        );
    }

    #[test]
    fn kinds_that_differ_and_kinds_that_never_merge_start_new_transactions() {
        let (mut h, t0) = (History::default(), Instant::now());
        // Backspace, Backspace, Delete: the direction switch is a new transaction.
        for (i, kind) in [EditKind::Backspace, EditKind::Backspace, EditKind::Delete]
            .into_iter()
            .enumerate()
        {
            h.begin(kind, false, at(i as u64, t0), caret(10));
            h.record(
                Edit {
                    start: 9,
                    removed: "x".into(),
                    inserted: String::new(),
                },
                caret(10),
            );
            h.end(caret(10));
        }
        assert_eq!(sizes(&h), [2, 1]);
        // Two pastes never merge.
        let mut h = History::default();
        for i in 0..2usize {
            h.begin(EditKind::Paste, false, at(i as u64, t0), caret(i * 3));
            h.record(ins(i * 3, "abc"), caret(0));
            h.end(caret(i * 3 + 3));
        }
        assert_eq!(h.len(), (2, 0));
    }

    #[test]
    fn a_pause_of_400_ms_or_a_moved_caret_starts_a_new_transaction() {
        let (mut h, t0) = (History::default(), Instant::now());
        type_char(&mut h, t0, 0, 0, "a", false);
        type_char(&mut h, t0, 399, 1, "b", false);
        assert_eq!(h.len(), (1, 0), "399 ms after the last edit joins");
        type_char(&mut h, t0, 399 + 400, 2, "c", false);
        assert_eq!(h.len(), (2, 0), "400 ms after it does not");
        // The caret was moved to 0 since the last edit (which ended at 3).
        type_char(&mut h, t0, 800, 0, "d", false);
        assert_eq!(h.len(), (3, 0));
        // A selection that differs only by its anchor is a move too.
        h.begin(
            EditKind::Typing,
            false,
            at(810, t0),
            Sel { anchor: 0, head: 1 },
        );
        h.record(ins(1, "e"), caret(1));
        h.end(caret(2));
        assert_eq!(h.len(), (4, 0));
    }

    #[test]
    fn a_new_edit_empties_the_redo_stack_and_a_taken_back_edit_gives_it_back() {
        let (mut h, t0) = (History::default(), Instant::now());
        type_char(&mut h, t0, 0, 0, "a", false);
        let t = h.pop_undo().unwrap();
        h.finish_undo(t);
        assert_eq!(h.len(), (0, 1));
        // An edit is recorded, then refused: the redo comes back.
        h.begin(EditKind::Typing, false, at(500, t0), caret(0));
        h.record(ins(0, "z"), caret(0));
        assert_eq!(h.len(), (1, 0));
        h.forget_last(1);
        h.end(caret(0));
        assert_eq!(h.len(), (0, 1));
        assert_eq!(h.bytes, 1);
        // An edit that stands empties it.
        type_char(&mut h, t0, 900, 0, "y", false);
        assert_eq!(h.len(), (1, 0));
        assert_eq!(h.bytes, 1);
    }

    #[test]
    fn an_undo_closes_the_transaction_for_the_next_edit() {
        let (mut h, t0) = (History::default(), Instant::now());
        type_char(&mut h, t0, 0, 0, "a", false);
        type_char(&mut h, t0, 10, 1, "b", false);
        let t = h.pop_undo().unwrap();
        h.finish_undo(t);
        let t = h.pop_redo().unwrap();
        h.finish_redo(t);
        // Right after a redo, with the same caret and time: still a new transaction.
        type_char(&mut h, t0, 20, 2, "c", false);
        assert_eq!(h.len(), (2, 0));
    }

    #[test]
    fn the_limits_drop_the_oldest() {
        let (mut h, t0) = (History::default(), Instant::now());
        for _ in 0..MAX_TRANSACTIONS + 10 {
            h.begin(EditKind::Paste, false, t0, caret(0));
            h.record(ins(0, "x"), caret(0));
            h.end(caret(1));
        }
        assert_eq!(h.len(), (MAX_TRANSACTIONS, 0));
        assert_eq!(h.bytes, MAX_TRANSACTIONS);
        // By bytes: three pastes of 2 MiB keep the newest two.
        let mut h = History::default();
        for _ in 0..3 {
            h.begin(EditKind::Paste, false, t0, caret(0));
            h.record(ins(0, &"y".repeat(2 * 1024 * 1024)), caret(0));
            h.end(caret(0));
        }
        assert_eq!(h.len(), (2, 0));
        assert_eq!(h.bytes, 4 * 1024 * 1024);
    }

    #[test]
    fn an_edit_outside_any_action_is_a_transaction_of_its_own() {
        let mut h = History::default();
        h.record(ins(2, "ab"), caret(2));
        h.record(ins(4, "cd"), caret(4));
        assert_eq!(h.len(), (2, 0));
        let t = h.pop_undo().unwrap();
        assert_eq!(
            (t.kind, t.before, t.after),
            (EditKind::Programmatic, caret(4), caret(6))
        );
    }

    #[test]
    fn a_restored_selection_is_clamped_to_the_text_and_to_character_boundaries() {
        // "a", an emoji (4 bytes), "e" and a combining acute (2 bytes), CR LF.
        let mut state = TextFieldState::new("a\u{1f600}e\u{301}\r\n", "Roboto", 400.0, 14.0);
        let len = state.content.len();
        state.restore_selection(Sel {
            anchor: 2,
            head: 100,
        }); // inside the emoji, past the end
        assert_eq!((state.selection_anchor, state.cursor), (Some(1), len));
        state.restore_selection(Sel { anchor: 7, head: 7 }); // inside the combining mark
        assert_eq!((state.selection_anchor, state.cursor), (None, 6));
        for anchor in 0..=len + 2 {
            for head in 0..=len + 2 {
                state.restore_selection(Sel { anchor, head });
                assert!(state.content.is_char_boundary(state.cursor));
                assert!(
                    state
                        .selection_anchor
                        .is_none_or(|a| state.content.is_char_boundary(a))
                );
            }
        }
    }

    #[test]
    fn events_map_to_their_kinds() {
        let key = |key| InputEvent::KeyPressed { key, shift: false };
        assert_eq!(
            action_for(&key(Key::Backspace)),
            (EditKind::Backspace, false)
        );
        assert_eq!(action_for(&key(Key::Delete)), (EditKind::Delete, false));
        assert_eq!(action_for(&key(Key::Enter)), (EditKind::Typing, true));
        assert_eq!(action_for(&key(Key::Space)), (EditKind::Typing, true));
        let text = |t: &str| action_for(&InputEvent::TextInput(t.to_string()));
        assert_eq!(text("a"), (EditKind::Typing, false));
        assert_eq!(text(" "), (EditKind::Typing, true));
        assert_eq!(text("ab"), (EditKind::Paste, false));
        assert_eq!(text("\u{4f60}\u{597d}").0, EditKind::Paste);
    }
}
