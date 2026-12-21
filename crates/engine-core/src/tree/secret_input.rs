//! A `secret_input`'s share of the tree: the keys it takes, the carrier a typed character arrives
//! in, and the wipes that are not caused by a key (idle, lost focus, `clear()`, the lock ending).
//!
//! A `secret_input` is a `TextField` whose `secret` is set. Its `content` is only bullets; the
//! password is in the field's `SecretField` and changes only here. Every other way of editing a
//! text input (typed text, an IME, paste, cut, undo, a drop, the primary selection) either is
//! refused in `dispatch_secret_event` or reaches `TextFieldState::splice`, which does nothing for
//! such a field.

use std::time::Instant;

use super::*;
use crate::secret::{SecretField, SecretText, Submit};

/// What `Tree::tick_secrets` did.
#[derive(Debug, Default)]
pub struct SecretTick {
    /// The secret inputs whose password was just wiped by a clock.
    pub wiped: Vec<NodeId>,
    /// When the next clock runs out (a wake-up to ask for), if any password is held.
    pub next: Option<Instant>,
}

impl Tree {
    /// The node holding focus, if it is a `secret_input`.
    fn focused_secret(&self) -> Option<NodeId> {
        let id = self.focused?;
        match &self.nodes.get(id)?.kind {
            NodeKind::TextField(state) if state.secret.is_some() => Some(id),
            _ => None,
        }
    }

    /// Whether `event` must not reach anything while a `secret_input` has focus: typed text, an
    /// IME's text, the clipboard and select-all shortcuts, and a key named with the character it
    /// types. The caller drops the event whole: no listener hears it, nothing is edited. (A lock
    /// surface sends none of these, only named keys and the secret carrier; this is for any other
    /// window a `secret_input` is in.)
    pub fn focused_secret_swallows(&self, event: &InputEvent) -> bool {
        if self.focused_secret().is_none() {
            return false;
        }
        match event {
            InputEvent::TextInput(_)
            | InputEvent::ImePreedit(..)
            | InputEvent::Copy
            | InputEvent::Cut
            | InputEvent::PasteRequested
            | InputEvent::ControlChar(_)
            | InputEvent::TerminalCopyRequested => true,
            InputEvent::Key { name, .. } => name.chars().count() == 1,
            _ => false,
        }
    }

    /// Tells the secret inputs losing and gaining focus, with the tree's own time (the last event or
    /// `set_clock`), so the 15 s clock starts at the loss and not at the next frame.
    pub(super) fn note_secret_focus(&mut self, old: Option<NodeId>, new: Option<NodeId>) {
        if !self.has_secret {
            return;
        }
        let now = self.clock;
        if let Some(old) = old
            && let Some((state, _)) = self.secret_field_mut(old)
        {
            state
                .secret
                .as_deref_mut()
                .expect("a secret input")
                .focus_lost(now);
        }
        if let Some(new) = new
            && let Some((state, _)) = self.secret_field_mut(new)
        {
            state
                .secret
                .as_deref_mut()
                .expect("a secret input")
                .focus_gained();
        }
    }

    /// Tells the tree what time it is, for a change of focus an API call makes (an event sets it
    /// itself).
    pub fn set_clock(&mut self, now: Instant) {
        self.clock = now;
    }

    fn secret_field_mut(&mut self, id: NodeId) -> Option<(&mut TextFieldState, bool)> {
        let node = self.nodes.get_mut(id)?;
        let disabled = node.access.states.disabled;
        match &mut node.kind {
            NodeKind::TextField(state) if state.secret.is_some() => Some((&mut **state, disabled)),
            _ => None,
        }
    }

    /// Runs `edit` on the password of `id` with the caret where the node says it is (a click may
    /// have moved it), shows the result as bullets and reports a changed length. A disabled field
    /// ignores `edit` and is wiped.
    fn edit_secret(
        &mut self,
        id: NodeId,
        edit: impl FnOnce(&mut SecretField) -> bool,
    ) -> DispatchOutcome {
        self.dirty = true;
        let Some((state, disabled)) = self.secret_field_mut(id) else {
            return DispatchOutcome::None;
        };
        let secret = state.secret.as_deref_mut().expect("a secret input");
        let width = secret.bullet().len_utf8();
        secret.set_caret(state.cursor / width);
        let changed = if disabled {
            secret.clear()
        } else {
            edit(secret)
        };
        let length = secret.length();
        state.sync_secret();
        state.caret_on = true;
        state.caret_epoch = None;
        self.scroll_text_field_caret_into_view(id);
        if changed {
            DispatchOutcome::SecretEdited { node: id, length }
        } else {
            DispatchOutcome::None
        }
    }

    /// A character typed on a lock surface, in the carrier that never was a `String`. It goes to
    /// the focused `secret_input` and nowhere else: with no such focus it is dropped (and wiped by
    /// its destructor).
    pub fn secret_text(&mut self, text: SecretText, now: Instant) -> DispatchOutcome {
        self.clock = now;
        let Some(id) = self.focused_secret() else {
            return DispatchOutcome::None;
        };
        self.edit_secret(id, |secret| secret.type_text(&text, now))
    }

    /// The keys and events a focused `secret_input` takes itself. `None`: not for it, the
    /// ordinary dispatch goes on (Tab, Escape on an empty field, pointer and focus events).
    pub(super) fn dispatch_secret_event(
        &mut self,
        event: &InputEvent,
        now: Instant,
    ) -> Option<DispatchOutcome> {
        let id = self.focused_secret()?;
        let ctrl = self.held.ctrl;
        match event {
            InputEvent::KeyPressed { key, .. } => match key {
                // Focus moves as for any node.
                Key::Tab => None,
                Key::Escape => {
                    let empty = matches!(
                        &self.nodes.get(id)?.kind,
                        NodeKind::TextField(state)
                            if state.secret.as_deref().is_some_and(|s| s.length() == 0)
                    );
                    (!empty).then(|| self.edit_secret(id, SecretField::clear))
                }
                Key::Backspace if ctrl => Some(self.edit_secret(id, SecretField::clear)),
                Key::Backspace => Some(self.edit_secret(id, |s| s.backspace(now))),
                Key::Delete => Some(self.edit_secret(id, |s| s.delete(now))),
                Key::ArrowLeft => Some(self.edit_secret(id, |s| {
                    s.set_caret(s.caret().saturating_sub(1));
                    false
                })),
                Key::ArrowRight => Some(self.edit_secret(id, |s| {
                    s.set_caret(s.caret() + 1);
                    false
                })),
                Key::Home => Some(self.edit_secret(id, |s| {
                    s.set_caret(0);
                    false
                })),
                Key::End => Some(self.edit_secret(id, |s| {
                    s.set_caret(usize::MAX);
                    false
                })),
                Key::Enter => Some(self.submit_secret(id)),
                // Space, the vertical keys and Insert do nothing here: text comes through the
                // carrier, and there is one line.
                _ => Some(self.edit_secret(id, |_| false)),
            },
            InputEvent::TextInput(_)
            | InputEvent::ImePreedit(..)
            | InputEvent::Copy
            | InputEvent::Cut
            | InputEvent::PasteRequested
            | InputEvent::ControlChar(_)
            | InputEvent::TerminalCopyRequested => Some(self.edit_secret(id, |_| false)),
            _ => None,
        }
    }

    fn submit_secret(&mut self, id: NodeId) -> DispatchOutcome {
        self.dirty = true;
        let Some((state, disabled)) = self.secret_field_mut(id) else {
            return DispatchOutcome::None;
        };
        let secret = state.secret.as_deref_mut().expect("a secret input");
        let submitted = if disabled {
            secret.clear();
            Submit::Nothing
        } else {
            secret.submit()
        };
        state.sync_secret();
        match submitted {
            Submit::Nothing => DispatchOutcome::None,
            Submit::Attempted { length, .. } => {
                DispatchOutcome::SecretSubmitted { node: id, length }
            }
        }
    }

    /// `clear()` of the node: wipes the password. The outcome is `SecretEdited` when there was
    /// one.
    pub fn clear_secret(&mut self, id: NodeId) -> DispatchOutcome {
        self.edit_secret(id, SecretField::clear)
    }

    /// The clocks of every `secret_input`: wipes what has been idle (focused) or unfocused too
    /// long, and says when to look again. Reads the nodes without touching them when none holds
    /// a password, so an idle window is not redrawn for this.
    pub fn tick_secrets(&mut self, now: Instant) -> SecretTick {
        let mut tick = SecretTick::default();
        if !self.has_secret {
            return tick;
        }
        let holding: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(_, node)| {
                matches!(
                    &node.kind,
                    NodeKind::TextField(state)
                        if state.secret.as_deref().is_some_and(|s| s.length() > 0)
                )
            })
            .map(|(id, _)| id)
            .collect();
        let focused = self.focused;
        for id in holding {
            let is_focused = focused == Some(id);
            let Some((state, _)) = self.secret_field_mut(id) else {
                continue;
            };
            let secret = state.secret.as_deref_mut().expect("a secret input");
            if secret.tick(is_focused, now) {
                state.sync_secret();
                tick.wiped.push(id);
            } else if let Some(at) = secret.next_deadline(is_focused, now) {
                tick.next = Some(tick.next.map_or(at, |first| first.min(at)));
            }
        }
        if !tick.wiped.is_empty() {
            self.dirty = true;
        }
        tick
    }

    /// Wipes every `secret_input` (the lock ended, the window is going): the ones that held a
    /// password.
    pub fn wipe_secrets(&mut self) -> Vec<NodeId> {
        let mut wiped = Vec::new();
        if !self.has_secret {
            return wiped;
        }
        let ids: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(_, node)| {
                matches!(&node.kind, NodeKind::TextField(state) if state.secret.is_some())
            })
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            if let Some((state, _)) = self.secret_field_mut(id) {
                let secret = state.secret.as_deref_mut().expect("a secret input");
                if secret.clear() {
                    wiped.push(id);
                }
                state.sync_secret();
            }
        }
        if !wiped.is_empty() {
            self.dirty = true;
        }
        wiped
    }

    /// The characters a `secret_input` holds; `None` for any other node.
    pub fn secret_length(&self, id: NodeId) -> Option<usize> {
        match &self.nodes.get(id)?.kind {
            NodeKind::TextField(state) => state.secret.as_deref().map(SecretField::length),
            _ => None,
        }
    }
}
