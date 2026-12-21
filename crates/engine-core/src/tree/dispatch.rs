//! Input dispatch: an `InputEvent` through hover, press, focus, keys, and scrolling to its outcome.

use super::*;

/// 0.5.6 (#165): what places a text field's caret: cursor, selection anchor,
/// and the text's length.
type CaretSnapshot = (usize, Option<usize>, usize);

impl Tree {
    /// M4 Phase 1 step 1's one real top-level entry point: `engine-
    /// platform` translates a raw `winit` event into `InputEvent` and
    /// calls this. Every *mechanical* consequence (hover, focus
    /// movement, text editing, scrolling, §2 Design Principle 6) happens
    /// here, inside `engine-core`; the *meaning-dependent* outcomes
    /// (`DispatchOutcome`) are left for the caller to interpret --
    /// `engine-py::dispatch.rs`'s `run_dispatch_outcome`, not a generic
    /// trait (`input.rs`'s own doc comment has the real correction) --
    /// `Tree` has no idea what activating a node means, only that it
    /// happened.
    pub fn dispatch(&mut self, root: NodeId, event: InputEvent, now: Instant) -> DispatchOutcome {
        self.clock = now;
        // 0.5.6 (#165): a keystroke or press restarts the caret's blink so it
        // is solid while you type; and what moved the focused field's caret is
        // noted for `caret_move`.
        let restart_blink = matches!(
            event,
            InputEvent::KeyPressed { .. }
                | InputEvent::TextInput(_)
                | InputEvent::ImePreedit(..)
                | InputEvent::PointerPressed { .. }
        );
        let before = self.focused_caret();
        // New: a text input with a history records what this event edits as one action.
        // An event that cannot edit text opens no action (it would end with nothing recorded
        // and change nothing), and so does not reach the input mutably: a pointer move over a
        // focused input must not count as a change of the tree.
        let recording = if matches!(
            event,
            InputEvent::PointerMoved { .. }
                | InputEvent::PointerLeft
                | InputEvent::PointerReleased { .. }
                | InputEvent::Scroll { .. }
        ) {
            None
        } else {
            self.begin_history_action(&event, now)
        };
        // Only a field with something to reset is reached mutably: a pointer move over a
        // focused input must not count as a change of the tree (hit tests and the damage
        // walk read that), and writing the values it already has would.
        let resets = |kind: Option<&NodeKind>| match kind {
            Some(NodeKind::TextField(state)) => {
                state.last_inserted.is_some()
                    || (restart_blink && (!state.caret_on || state.caret_epoch.is_some()))
            }
            Some(NodeKind::Terminal(state)) => {
                restart_blink && (!state.caret_on || state.caret_epoch.is_some())
            }
            _ => false,
        };
        if let Some(field) = self.focused
            && resets(self.nodes.get(field).map(|n| &n.kind))
        {
            match self.nodes.get_mut(field).map(|n| &mut n.kind) {
                Some(NodeKind::TextField(state)) => {
                    state.last_inserted = None;
                    if restart_blink {
                        state.caret_on = true;
                        state.caret_epoch = None;
                    }
                }
                // 0.6.12 (P8): and a terminal's cursor is solid while you type.
                Some(NodeKind::Terminal(state)) if restart_blink => {
                    state.caret_on = true;
                    state.caret_epoch = None;
                }
                _ => {}
            }
        }
        let outcome = self.dispatch_event(root, event, now);
        if let Some(field) = recording
            && let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        {
            state.history_end();
        }
        let after = self.focused_caret();
        if let (Some(before), Some(after)) = (&before, &after)
            && before.0 == after.0
            && before.1 != after.1
        {
            let inserted = match self.nodes.get(after.0).map(|n| &n.kind) {
                Some(NodeKind::TextField(state)) => state.last_inserted.clone(),
                _ => None,
            };
            self.caret_changes.push((after.0, inserted));
        } else if let (None, Some(after)) | (Some(_), Some(after)) = (&before, &after)
            && before.as_ref().is_none_or(|b| b.0 != after.0)
        {
            // Focus arrived in a field: the caret appeared, solid.
            self.caret_changes.push((after.0, None));
            if let Some(NodeKind::TextField(state)) =
                self.nodes.get_mut(after.0).map(|n| &mut n.kind)
            {
                state.caret_on = true;
                state.caret_epoch = None;
            }
        }
        // What the event typed may have changed which way an `auto` direction runs.
        self.settle_directions();
        outcome
    }

    /// 0.5.6 (#165): the focused text field's id and what places its caret.
    fn focused_caret(&self) -> Option<(NodeId, CaretSnapshot)> {
        let field = self.focused?;
        match &self.nodes.get(field)?.kind {
            NodeKind::TextField(state) => Some((
                field,
                (state.cursor, state.selection_anchor, state.content.len()),
            )),
            _ => None,
        }
    }

    /// 0.5.6 (#165): the text fields whose caret moved, or whose text changed,
    /// since the last call, each with the bytes the edit inserted, if it did.
    /// #288: the text inputs whose overwrite mode the user toggled since the last call, each
    /// with its new value.
    pub fn take_overwrite_changes(&mut self) -> Vec<(NodeId, bool)> {
        std::mem::take(&mut self.overwrite_changes)
    }

    /// #288: tells the tree which modifier keys are held; the window calls it before each event.
    pub fn set_held_modifiers(&mut self, held: crate::input::Modifiers) {
        self.held = held;
    }

    /// #288: installs what answers a text input's questions about its shaped rows.
    pub fn set_field_rows(&mut self, rows: FieldRows) {
        self.field_rows = Some(rows);
    }

    pub fn take_caret_changes(&mut self) -> Vec<(NodeId, Option<std::ops::Range<usize>>)> {
        std::mem::take(&mut self.caret_changes)
    }

    fn dispatch_event(&mut self, root: NodeId, event: InputEvent, now: Instant) -> DispatchOutcome {
        self.dirty = true;
        // A focused `secret_input` takes its own keys, and refuses typed text and the clipboard.
        if let Some(outcome) = self.dispatch_secret_event(&event, now) {
            return outcome;
        }
        match event {
            InputEvent::PointerMoved { position } => {
                self.pointer_at = Some(position);
                // M4 Phase 6 (§7.3): captured before `update_hover` runs
                // -- it mutates `self.hovered` internally and returns
                // only the new value, so the *old* value has to be read
                // here to report a real transition afterward.
                let old_hovered = self.hovered;
                let new_hovered = self.update_hover(root, position);
                // M4 Phase 3 (§11.5): live-follows-the-cursor while a
                // scrollbar-thumb drag is active -- a no-op otherwise.
                if self.dragging.is_some() {
                    self.update_drag(position, now);
                }
                // 0.6.11: the thumb under the pointer takes its hover opacity.
                self.update_scrollbar_hover(new_hovered, position, now);
                // 0.6.12: a press on a chosen list row may turn into the app's drag.
                self.list_press_moved(position);
                // 0.6.18: a press on a row of a `reorderable` list may turn into its drag.
                self.reorder_moved(position);
                if old_hovered != new_hovered {
                    DispatchOutcome::HoverChanged {
                        old: old_hovered,
                        new: new_hovered,
                    }
                } else {
                    DispatchOutcome::None
                }
            }
            InputEvent::PointerPressed { position, button } => {
                self.pointer_at = Some(position);
                // A press while a row drag is live means its release was lost.
                if self.reorder_drag.is_some() {
                    self.reorder_abort(crate::reorder::ReorderCancel::CaptureLost);
                }
                self.reorder_press = None;
                // M96: a press outside dismissible layers asks them to be
                // dismissed, and is consumed like a legacy outside press.
                if self.report_outside_press(position) {
                    self.set_pressed(None);
                    return DispatchOutcome::None;
                }
                // M10 Phase 1 (§11.3): a real press outside every open
                // dismiss_on_outside_click overlay's own subtree closes
                // it and consumes this press -- skips the normal hit/
                // press registration below entirely, matching
                // Android's own real "outside touch dismisses, doesn't
                // pass through" convention (`PLAN.md`).
                if self.dismiss_overlays_outside(position) {
                    self.set_pressed(None);
                    return DispatchOutcome::None;
                }
                // M30 Phase 4 Step 1 (§11.3): the real modal-blocking
                // half `dismiss_overlays_outside` alone can't express
                // -- a press outside a real modal overlay is consumed
                // here even when it doesn't also dismiss anything,
                // the same real "skip the normal hit/press
                // registration below entirely" outcome the dismiss
                // case already has.
                if self.press_blocked_by_modal_overlay(position) {
                    self.set_pressed(None);
                    return DispatchOutcome::None;
                }
                let hit = self.hit_test_input(root, position);
                // 0.6.11 (P2): a bare text label is hovered but is not the press target
                // (see `press_target`), so a button's label is part of the button.
                let hit = hit.map(|h| self.press_target(h));
                // M38 Phase 6 (§5, §7, §11.7): a real scrollbar-thumb
                // grab takes priority over the ordinary hit -- the
                // thumb is a paint-only overlay drawn *over* the real
                // scrolled content (`engine-render's paint walk`'s own
                // `NodeKind::ScrollView` arm, mirroring pyCopper's own
                // `paint_foreground` running after children), so a real
                // point-based `hit_test` resolves to whatever content
                // sits underneath, not the thumb itself -- the exact
                // real problem pyCopper's own module doc comment names
                // directly ("the press lands on whatever row is
                // underneath"; it solves this with real event capture,
                // an architecture this codebase doesn't have, so this
                // instead walks the hit node's own ancestor chain for a
                // real `ScrollView` whose thumb the press genuinely
                // grabs). A real grab starts the drag and consumes the
                // press entirely -- the content underneath must not
                // also register a click for the same real press.
                if button == PointerButton::Primary {
                    self.scrollbar_pressed = false;
                    let mut current = hit;
                    while let Some(id) = current {
                        if self.nodes[id].kind.scroller().is_some() {
                            if let Some(axis) = self.grabs_thumb(id, position) {
                                self.scrollbar_pressed = true;
                                let coord = axis.pick((position.x, position.y));
                                let scroller =
                                    self.nodes[id].kind.scroller_mut().expect("checked above");
                                let scroll = axis.pick(scroller.scroll_offsets());
                                let bar = scroller.bar_mut();
                                bar.drag_anchor = Some((coord, scroll));
                                bar.drag_axis = axis;
                                self.dragging = Some(id);
                                self.refresh_bar(id, now);
                                self.set_pressed(None);
                                return DispatchOutcome::None;
                            }
                            // 0.6.11: a press on an arrow button, or on the lane
                            // beside the thumb, pages or jumps.
                            if self.press_scrollbar(id, position, now) {
                                self.scrollbar_pressed = true;
                                self.set_pressed(None);
                                return DispatchOutcome::None;
                            }
                        }
                        current = self.nodes[id].parent;
                    }
                }
                // 0.6.12: a click chooses rows of a virtual list that has a `selection_mode`.
                match button {
                    PointerButton::Primary => self.list_press(hit, position),
                    PointerButton::Secondary => self.list_secondary_press(hit),
                    _ => {}
                }
                if let Some(node) = hit {
                    self.set_pressed(Some((button, node)));
                    if button == PointerButton::Primary {
                        self.reorder_press_begin(node, position);
                    }
                    // M18 Phase 1 (§8, §10): a real click-to-focus,
                    // scoped specifically to `TextField` -- before this,
                    // `PointerPressed` never touched `self.focused` at
                    // all anywhere (focus was Tab-driven, or explicit
                    // via `set_focus_to`'s own AT-SPI/test callers), a
                    // real, bigger-than-scoped finding surfaced while
                    // investigating this phase. Every real text field in
                    // every real desktop app focuses itself on click;
                    // this is not a generic click-to-focus for every
                    // node kind, which would be real, separate scope
                    // creep beyond what this phase needs. Reuses `set_
                    // focus_to` verbatim -- the real focus-ring
                    // transition it already drives is exactly correct
                    // here too, not a second mechanism.
                    //
                    // M30 Phase 9 Step 4 (§5, §8, §10): widened to
                    // `Terminal` too -- **a real, confirmed bug found
                    // live, not predicted in advance**: a real end-to-
                    // end empirical test (spawn a shell, click the
                    // terminal, type a command) found the click never
                    // actually focused it at all, so the typed command
                    // silently never reached the shell. Every real
                    // terminal emulator focuses itself on click, the
                    // identical real expectation `TextField`'s own
                    // finding already states for text input generally.
                    //
                    // M53 Phase 1 (§8, §10, §11.3): widened to `Pointer
                    // Button::Secondary` too -- a right-click that opens
                    // a context menu must focus the field first, or a
                    // Copy/Cut/Paste menu item would act on whatever
                    // was last *left*-clicked, not the field the user
                    // just right-clicked. Every real desktop text field
                    // focuses itself on right-click too, the identical
                    // real expectation this gate's own `Primary` case
                    // already establishes.
                    // M55 (§10, §16.2): captured so this real click-to-
                    // focus transition can become a real `Focus
                    // Changed` outcome below, instead of the prior
                    // unconditional `DispatchOutcome::None` silently
                    // discarding it.
                    //
                    // M94: widened to any node a framework marked
                    // `focusable` -- the press focuses the nearest such
                    // node, itself or an ancestor, the way a browser
                    // focuses the focusable element containing a click.
                    let focus_target =
                        if !matches!(button, PointerButton::Primary | PointerButton::Secondary) {
                            None
                        } else if matches!(
                            self.nodes.get(node).map(|n| &n.kind),
                            Some(NodeKind::TextField(_)) | Some(NodeKind::Terminal(_))
                        ) {
                            Some(node)
                        } else {
                            self.focusable_ancestor(node)
                        };
                    // 0.6.13: an item of a list or container that cannot be chosen takes no
                    // focus either (AC-SLT-5).
                    let focus_target =
                        focus_target.filter(|&target| !self.in_unselectable_item(target));
                    let focus_transition =
                        focus_target.and_then(|target| self.set_focus_to(target));
                    // A primary press that gave a text input the focus is about to put its
                    // caret under the pointer (the text interaction after this dispatch, which
                    // needs the text renderer). Until then the caret is where it was, and a
                    // listener of the focus that asks for the input's scroll must not see the
                    // text scrolled to it: it would move under the pointer, and the press would
                    // land on another line (`text_press_pending`).
                    if button == PointerButton::Primary
                        && let Some((_, Some(new))) = focus_transition
                        && matches!(
                            self.nodes.get(new).map(|n| &n.kind),
                            Some(NodeKind::TextField(_))
                        )
                    {
                        self.text_press = Some(new);
                    }
                    match focus_transition {
                        Some((old, new)) => DispatchOutcome::FocusChanged { old, new },
                        None => DispatchOutcome::None,
                    }
                } else {
                    self.set_pressed(None);
                    DispatchOutcome::None
                }
            }
            InputEvent::PointerReleased { position, button } => {
                // 0.6.18: the end of a row drag; a press that never became one is a click.
                self.reorder_released(position, button);
                let hit = self.hit_test_input(root, position);
                let hit = hit.map(|h| self.press_target(h));
                let outcome = match self.pressed {
                    // M4 Phase 7 (§11.3): a same-node press/release pair
                    // means something different per button -- Primary
                    // activates, Secondary is its own real outcome (a
                    // context menu, say), and Middle and (0.4.1) the side
                    // buttons have no outcome -- listeners still hear their
                    // pointer_down/pointer_up, so no `click`.
                    Some((pressed_button, pressed_node))
                        if pressed_button == button && Some(pressed_node) == hit =>
                    {
                        match button {
                            PointerButton::Primary => DispatchOutcome::Activated(pressed_node),
                            PointerButton::Secondary => {
                                DispatchOutcome::SecondaryActivated(pressed_node)
                            }
                            PointerButton::Middle
                            | PointerButton::Back
                            | PointerButton::Forward => DispatchOutcome::None,
                        }
                    }
                    _ => DispatchOutcome::None,
                };
                self.set_pressed(None);

                if button == PointerButton::Primary {
                    self.list_release(hit);
                    // M38 Phase 6 (§5, §7, §11.7): a real scrollbar
                    // thumb's own drag bookkeeping is genuinely per-
                    // gesture -- mirrors pyCopper's own real `on_
                    // pointer_up`, which pops the identical `drag_from`/
                    // `drag_scroll` state.
                    let dragged = self.dragging.and_then(|id| {
                        let bar = self.nodes[id].kind.scroller_mut()?.bar_mut();
                        bar.drag_anchor = None;
                        Some(id)
                    });
                    self.dragging = None;
                    // 0.6.11: a held lane or arrow press stops, and a dragged thumb
                    // eases back to hover or rest, by where the pointer is now.
                    self.page_repeat = None;
                    if let Some(view) = dragged {
                        let hit = self.hit_test_input(root, position);
                        self.update_scrollbar_hover(hit, position, now);
                        self.refresh_bar(view, now);
                    }
                }
                outcome
            }
            InputEvent::KeyPressed { key, shift } => {
                // 0.5.4 (#131): Shift+arrows, Home and End extend a selection
                // in static text, unless a text input has the keys.
                if shift
                    && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End)
                    && !self.focused.is_some_and(|f| {
                        matches!(
                            self.nodes.get(f).map(|n| &n.kind),
                            Some(NodeKind::TextField(_))
                        )
                    })
                    && self.extend_static_selection(key)
                {
                    return DispatchOutcome::None;
                }
                // M15 Phase 2 (§8, §10): a focused `TextField` gets
                // first refusal on most keys -- its own real "Enter"/
                // "Space" meaning (insert a character) is genuinely
                // different from the generic button-activation meaning
                // below, so this can't simply run after it. `Escape`
                // still falls through unchanged (`dispatch_text_field_
                // key` always returns `None` for it, meaning "not mine
                // to handle") -- a focused field must still dismiss
                // overlays on Escape, the same as any other focused
                // node. M31 Phase 2 (§8, §10): `Tab` used to be in that
                // same "always falls through" group too -- now only a
                // *single-line* field still loses focus on Tab; a
                // *multiline* field claims it first and inserts a real
                // `\t` instead (`dispatch_text_field_key`'s own doc
                // comment has the real reasoning).
                if let Some(field) = self.focused
                    && matches!(
                        self.nodes.get(field).map(|n| &n.kind),
                        Some(NodeKind::TextField(_))
                    )
                    && let Some(outcome) = self.dispatch_text_field_key(field, key, shift)
                {
                    // M38 Phase 7 (§5, §8): real caret-follow -- runs
                    // after every real key this field claimed
                    // (`dispatch_text_field_key` returning `Some` at
                    // all, regardless of which of its own many early-
                    // return arms produced it), the one chokepoint
                    // every real call reaches regardless of internal
                    // control flow, rather than auditing and touching
                    // each of that method's own ~15 individual arms.
                    // A true no-op key still calls this harmlessly (the
                    // caret hasn't moved, so there's nothing to scroll
                    // to).
                    self.scroll_text_field_caret_into_view(field);
                    return outcome;
                }
                // 0.6.18: Alt and an arrow move the row that holds focus in a `reorderable` list.
                if self.reorder_key(key, shift) {
                    return DispatchOutcome::None;
                }
                match key {
                    Key::Tab => {
                        let direction = if shift {
                            FocusDirection::Previous
                        } else {
                            FocusDirection::Next
                        };
                        // M55 (§10, §16.2): a real Tab/Shift-Tab focus
                        // transition now becomes a real `FocusChanged`
                        // outcome, instead of the prior unconditional
                        // `DispatchOutcome::None` silently discarding
                        // it -- mirrors the identical real fix at the
                        // `PointerPressed` click-to-focus site above.
                        match self.move_focus(root, direction) {
                            Some((old, new)) => DispatchOutcome::FocusChanged { old, new },
                            None => DispatchOutcome::None,
                        }
                    }
                    Key::Enter | Key::Space => match self.focused {
                        Some(node) => DispatchOutcome::Activated(node),
                        None => DispatchOutcome::None,
                    },
                    // M10 Phase 1 (§11.3): closes every real, currently-
                    // open dismiss_on_escape overlay -- a mechanical
                    // consequence handled entirely here, the same shape
                    // hover-update already uses, no new outcome variant.
                    Key::Escape => {
                        self.dismiss_escapable_overlays();
                        DispatchOutcome::None
                    }
                    // M15 Phase 2: real, but only ever meaningful when a
                    // `TextField` is focused -- handled above via `
                    // dispatch_text_field_key` in that case. Reaching
                    // here means none is focused, a true no-op.
                    // `ArrowUp`/`ArrowDown` (M30 Phase 9 Step 3, §10)
                    // join the same real "only meaningful when a
                    // TextField is focused" group -- also handled above
                    // via `dispatch_text_field_key` when one is.
                    Key::Backspace
                    | Key::Delete
                    | Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::Home
                    | Key::End
                    | Key::PageUp
                    | Key::PageDown
                    | Key::Insert => DispatchOutcome::None,
                }
            }
            InputEvent::KeyReleased { .. } => DispatchOutcome::None,
            // M15 Phase 2 (§8, §10): a real, produced character
            // keypress -- only meaningful when a `TextField` is
            // focused (a true no-op otherwise, the same "mechanism
            // only" shape every other real dispatch already follows).
            InputEvent::TextInput(text) => {
                let Some(field) = self.focused else {
                    return DispatchOutcome::None;
                };
                let NodeKind::TextField(state) = &mut self.nodes[field].kind else {
                    return DispatchOutcome::None;
                };
                // 0.5.6 (#162): a read-only field takes no text, and a field with a
                // limit takes what fits (a composition that was in progress ends).
                if state.read_only {
                    state.preedit = None;
                    return DispatchOutcome::None;
                }
                // #288: in overwrite mode each typed character replaces the one after the caret
                // (not a line break), so those are taken out first and the limit sees the room.
                let old_content = state.content.clone();
                let had_selection = state.selection_anchor.is_some_and(|a| a != state.cursor);
                let (replaced, saved) = if state.overwrite && !had_selection {
                    Self::take_overwritten(state, text.chars().count())
                } else {
                    (String::new(), None)
                };
                let text = state.fit(&text).to_string();
                if text.is_empty() {
                    state.undo_edit(state.cursor, &replaced, saved);
                    state.preedit = None;
                    return DispatchOutcome::None;
                }
                // M15 Phase 3 (§16.7): typing over a real, active
                // selection replaces it -- the same real desktop-editor
                // behavior `Backspace`/`Delete`/`Space` already apply,
                // via the identical shared helper.
                Self::delete_selection(state);
                state.last_inserted = Some(state.cursor..state.cursor + text.len());
                state.insert(state.cursor, &text);
                state.cursor += text.len();
                state.goal_column = None;
                state.goal_x = None;
                // M17 Phase 2 (§8): a real insertion -- whether from a
                // plain keypress or a real IME `Commit` (both reach
                // this same arm) -- always clears any stale preedit.
                // Defensive: `winit`'s own real behavior already keeps
                // plain `KeyboardInput`/`Ime` events mutually exclusive
                // during composition, so `preedit` should already be
                // `None` here in practice, but a real commit is exactly
                // the moment composition ends either way.
                state.preedit = None;
                self.scroll_text_field_caret_into_view(field);
                DispatchOutcome::Changed {
                    node: field,
                    old_value: ChangedValue::Text(old_content),
                }
            }
            // M4 Phase 8 (§11.7/§11.8 groundwork): a true no-op today,
            // deliberately -- wiring this to VirtualList's window
            // movement needs the still-open real scrollable-viewport
            // gap (clipping + scroll offset), not manufactured here
            // ahead of that need. Real translation from a genuine
            // winit::WindowEvent::MouseWheel already reaches this far
            // (engine-platform); this is where it stops for now.
            // M8 Phase 3 (§11.7): closes M4 Phase 8's own stated gap --
            // hit-tests at the event's own position (the same real
            // mechanism PointerPressed/PointerReleased already use),
            // walks up the hit node's own parent chain for the nearest
            // NodeKind::VirtualList (a scroll gesture can land on any
            // materialized child, not just the list's own root pixel --
            // real browser/OS scroll-bubbling behavior), and moves that
            // list's own real scroll offset. A mechanical consequence
            // handled entirely here, the same shape hover-update
            // already uses -- still DispatchOutcome::None, nothing for
            // the app layer to be told happened.
            InputEvent::Scroll { delta, position } => {
                // M96: winit's sign scrolls toward the start; every offset
                // below grows toward the end, so it flips once, here. (It
                // used to pass through unflipped, so a real wheel scrolled
                // backwards -- only synthetic input, which used the offset's
                // own sign, was ever tested.)
                let delta = match delta {
                    ScrollDelta::Lines(x, y) => ScrollDelta::Lines(-x, -y),
                    ScrollDelta::Pixels(x, y) => ScrollDelta::Pixels(-x, -y),
                };
                if let Some(hit) = self.hit_test_input(root, position) {
                    let mut current = Some(hit);
                    while let Some(id) = current {
                        let node = &self.nodes[id];
                        // 0.4.3 M17, 0.4.4 M21: a list or view the wheel
                        // can't move -- no part along its axis, nothing to
                        // scroll, or already at that end -- passes it on to
                        // the next one out (`can_scroll_axis`): a plain wheel
                        // over a carousel scrolls the page around it, and so
                        // does one over an inner list at its end, as in a
                        // browser. One that can move takes the whole wheel.
                        // 0.6.11: a scroll view or a virtual list takes the
                        // wheel's two parts, each on its axis (a sideways
                        // wheel, or Shift made one, moves a `both` view
                        // sideways), one notch being its `wheel_notch`;
                        // whatever it can move takes the wheel.
                        // A terminal's wheel is the session's history, not the bar's; a text
                        // input's is the bar's only while its bar is on.
                        if let Some(scroller) =
                            node.kind.scroller().filter(|_| node.kind.takes_wheel())
                        {
                            let notch = scroller.metrics().wheel_notch;
                            let axes = scroller.scroll_axes();
                            let wheel = match delta {
                                ScrollDelta::Lines(x, y) => (x * notch, y * notch),
                                ScrollDelta::Pixels(x, y) => (x, y),
                            };
                            let mut moved = false;
                            for &axis in axes {
                                // The wheel is visual: a right-to-left view's horizontal
                                // offset runs the other way (`physical_sign`).
                                let along = axis.pick(wheel) * self.physical_sign(id, axis);
                                if self.can_scroll_axis(id, axis, along) {
                                    self.scroll_input(id, axis, along, now);
                                    moved = true;
                                }
                            }
                            if moved {
                                break;
                            }
                        }
                        current = self.nodes[id].parent;
                    }
                }
                DispatchOutcome::None
            }
            // M7 Phase 3 (§7.1): plumbing only, see `InputEvent::
            // ThemeChanged`'s own doc comment -- `engine-py` reports
            // the raw event to window listeners.
            InputEvent::ThemeChanged { .. } => DispatchOutcome::None,
            // 0.5.4 (#113): touches and trackpad pinches are recognized and
            // delivered by the window (`engine-py`); the tree has nothing to do.
            InputEvent::Touch { .. } | InputEvent::TrackpadPinch { .. } => DispatchOutcome::None,
            // New: a tablet tool's report is routed and delivered by the window (`engine-py`,
            // with `TabletRouter`); the tree has nothing to do.
            InputEvent::Tablet { .. } => DispatchOutcome::None,
            // 0.5.4 (#115): OS preferences are reported by the window (`engine-py`);
            // 0.6.11: the tree keeps the motion one for the scrollbar's fades.
            InputEvent::ReducedMotionChanged { reduced } => {
                self.os_reduced_motion = reduced;
                DispatchOutcome::None
            }
            InputEvent::HighContrastChanged { .. } => DispatchOutcome::None,
            // 0.5.4 (#114): files are delivered by the window (`engine-py`).
            InputEvent::FileHovered { .. }
            | InputEvent::FileHoverCancelled
            | InputEvent::FileDropped { .. } => DispatchOutcome::None,
            // New: typed drags are delivered by the window (`engine-py`).
            InputEvent::DragEnter { .. }
            | InputEvent::DragOver { .. }
            | InputEvent::DragLeave { .. }
            | InputEvent::DragDrop { .. }
            | InputEvent::DragEnded { .. } => DispatchOutcome::None,
            // 0.5.0 M2: plumbing only, like `ThemeChanged`.
            InputEvent::Focused { .. }
            | InputEvent::Occluded { .. }
            | InputEvent::ActivationToken { .. } => DispatchOutcome::None,
            // M32 Phase 2 (§4, §5): unlike `ThemeChanged`, a real
            // mutation happens right here -- `root`'s own `layout_
            // style.size` is a pure taffy concern `engine-core` fully
            // owns (no platform knowledge needed), so there's no
            // reason to defer this to `engine-py` the way `ThemeChanged`
            // has to. `self.dirty` is already set unconditionally at
            // the top of this function, which is exactly what a real
            // resize needs: the next `compute_layout` call picks up
            // this new size and lays out fresh, the identical dirty-
            // tracking mechanism every other real mutation here already
            // rides for free. **Real bug this phase's own first test
            // caught, not predicted in advance:** an initial draft
            // mutated `node.layout_style` directly -- `Tree::layout`
            // still reported the stale size after a fresh `compute_
            // layout`, because taffy keeps its own internal copy of
            // every node's style (fed once at `insert` time) and never
            // reads `Node::layout_style` back out of the tree on its
            // own. Fixed by going through the real, existing `Tree::
            // set_layout_style` -- its own doc comment states plainly
            // that it's "the only place after `insert` that's allowed
            // to touch `layout_style`" for exactly this reason.
            InputEvent::Resized { width, height } => {
                if let Some(mut style) = self.get(root).map(|node| node.layout_style.clone()) {
                    style.size = Size {
                        width: length(width),
                        height: length(height),
                    };
                    self.set_layout_style(root, style);
                }
                DispatchOutcome::None
            }
            // M17 Phase 1 (§8): plumbing only, the identical shape --
            // `engine-core` has no clipboard access at all, so the real
            // work (reading `Tree::text_field_selected_text`/`cut_
            // text_field_selection` and the actual OS clipboard I/O)
            // happens in `engine-py`'s own raw-event handling, not here.
            InputEvent::Copy | InputEvent::Cut | InputEvent::PasteRequested => {
                DispatchOutcome::None
            }
            // M32 Phase 4 (§4, §8): the identical plumbing-only shape
            // just above -- `engine-core` has no PTY/terminal access at
            // all (§4), so deciding whether a focused `Terminal` exists
            // to send this letter's own real ASCII control byte to
            // happens in `engine-py`'s own raw-event handling.
            InputEvent::ControlChar(_) => DispatchOutcome::None,
            // M32 Phase 6 (§4, §5, §8): the identical plumbing-only
            // shape -- reading a focused `Terminal`'s own real selected
            // text (`Tree::terminal_selected_text`) and writing it to
            // the real OS clipboard both happen in `engine-py`'s own
            // raw-event handling.
            InputEvent::TerminalCopyRequested => DispatchOutcome::None,
            // M17 Phase 2 (§8): a real, mechanical mutation (unlike
            // Copy/Cut/PasteRequested above, this needs no OS access --
            // `engine-platform` already extracted the real preedit text
            // from `winit::event::Ime::Preedit` before this ever
            // reaches here), but never a `Change`: a composition
            // preview isn't committed content, nothing has actually
            // been typed yet.
            InputEvent::ImePreedit(text, cursor) => {
                if let Some(field) = self.focused
                    && let Some(NodeKind::TextField(state)) =
                        self.nodes.get_mut(field).map(|n| &mut n.kind)
                {
                    // 0.5.6 (#162): a read-only field takes no composition.
                    if state.read_only {
                        return DispatchOutcome::None;
                    }
                    let was = state.preedit.is_some();
                    let now_has = !text.is_empty();
                    state.preedit = if now_has { Some(text.clone()) } else { None };
                    state.preedit_cursor = now_has.then_some(cursor).flatten();
                    let phase = match (was, now_has) {
                        (false, true) => Some(crate::input::ComposePhase::Start),
                        (true, true) => Some(crate::input::ComposePhase::Update),
                        (true, false) => Some(crate::input::ComposePhase::End),
                        (false, false) => None,
                    };
                    if let Some(phase) = phase {
                        return DispatchOutcome::Composed {
                            node: field,
                            phase,
                            text,
                            cursor,
                        };
                    }
                }
                DispatchOutcome::None
            }
            // M94: plumbing only -- named keys, modifier changes, and
            // scale-factor changes mean nothing to the tree itself;
            // `engine-py` routes them to Python listeners.
            InputEvent::Key { .. }
            | InputEvent::ModifiersChanged(_)
            | InputEvent::ScaleFactorChanged { .. } => DispatchOutcome::None,
            // M94: the pointer left the window, so nothing is hovered --
            // the same transition `PointerMoved` reports when the pointer
            // moves off every node.
            InputEvent::PointerLeft => {
                let old_hovered = self.hovered;
                // A held lane or arrow press does not go on paging with the pointer gone.
                self.page_repeat = None;
                self.set_hovered(None);
                // 0.6.11: a thumb the pointer was over goes back to rest.
                if let Some((view, axis)) = self.scrollbar_hover.take() {
                    self.set_bar_hover(view, axis, false, now);
                }
                if old_hovered.is_some() {
                    DispatchOutcome::HoverChanged {
                        old: old_hovered,
                        new: None,
                    }
                } else {
                    DispatchOutcome::None
                }
            }
        }
    }
}
