//! Text fields' and terminals' editing and selection.

use super::*;

/// 0.6.17: a watched text input's scroll offsets changed (`Tree::take_text_scroll_changes`):
/// `(input, old, new)`, each offset `(x, y)` in pixels.
pub type TextScrollChange = (NodeId, (f64, f64), (f64, f64));

/// #288: a question about the rows a text input's shaped text shows, which `engine-core`
/// (with no font) puts to whatever the window installed (`Tree::set_field_rows`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowQuery {
    /// The start of the row the caret is in.
    Start,
    /// The end of that row: after its last character that is not a space or a line break.
    End,
    /// The caret one row up or down (`page`: as many rows as the box shows), at the x `goal_x`
    /// (`None`: where the caret is now).
    Vertical {
        down: bool,
        page: bool,
        goal_x: Option<f32>,
    },
    /// New: the caret one step left or right *on screen* (`right`), by character (cluster) or,
    /// `word`, by word; `extend` (Shift) keeps the selection's anchor, so without it a selection
    /// collapses to its visual left or right edge instead. In right-to-left text a step to the
    /// right goes to the previous character in the text.
    Visual {
        right: bool,
        word: bool,
        extend: bool,
    },
}

/// #288: the answer to a [`RowQuery`]: a byte offset in `content`, the x the caret was held at
/// (for the next vertical move), and whether it moved to another row (`false` at the first row
/// going up, or the last going down: the offset is then the start or end of the whole text).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowAnswer {
    pub offset: usize,
    pub goal_x: f32,
    pub moved: bool,
    /// Which of the two places on screen `offset` is, where a left-to-right and a right-to-left
    /// run meet (`TextFieldState::caret_upstream`); `false` for every query but `Visual`.
    pub upstream: bool,
}

/// What a [`RowQuery`] is about: a text input, or the moving end of a selection in static text.
#[derive(Clone, Copy)]
pub enum RowSubject<'a> {
    /// A text input: the caret and the text are its state's.
    Field(&'a TextFieldState),
    /// New: static text `text` (node `node`), asked about its selection's moving end at byte
    /// `focus` (`upstream`: its side where a left-to-right and a right-to-left run meet). Only
    /// `RowQuery::Visual` is asked of it.
    Static {
        node: NodeId,
        text: &'a crate::TextState,
        focus: usize,
        upstream: bool,
    },
}

/// #288: answers a [`RowQuery`] for a text input whose content box is `viewport` (width, height),
/// or (New) for the selection in a static text; `None` when it cannot (a composition is in
/// progress), and the key falls back to the old move.
pub type FieldRows =
    Box<dyn FnMut(RowSubject<'_>, (f32, f32), RowQuery) -> Option<RowAnswer> + Send>;

impl Tree {
    /// M38 Phase 7 (§5, §8): real caret-follow -- if `field`'s own real
    /// caret would currently sit outside its own visible viewport
    /// (given its current `scroll_offset`), scrolls just enough to
    /// bring it back in, the same real "the editor auto-scrolls to
    /// keep the cursor visible" behavior every real code editor
    /// already has. A true no-op for a single-line field (never
    /// scrolls at all, `scroll_offset` stays `0.0` forever) or one
    /// whose real content already fits its own viewport.
    ///
    /// **Real, honest v1 approximation, stated directly:** the real
    /// per-line pixel height used here (`Self::CODE_EDITOR_LINE_
    /// HEIGHT_RATIO * state.font_size`) is an estimate, not an exact
    /// measured value -- `engine-core` cannot load a real font to
    /// measure one (§4). This can leave the caret slightly closer to
    /// (or further from) the real viewport edge than an exactly-
    /// measured line height would land it -- a real, acceptable
    /// imprecision in a heuristic, not a correctness bug: whatever
    /// `scroll_offset` this computes is applied identically to both
    /// the real clip and the real glyph positions at paint time
    /// (`engine-render::draw_field`), so the actually-*painted* result
    /// stays internally consistent regardless of how precisely this
    /// guessed the ideal scroll target.
    pub(super) fn scroll_text_field_caret_into_view(&mut self, field: NodeId) {
        let Some(node) = self.nodes.get(field) else {
            return;
        };
        let NodeKind::TextField(state) = &node.kind else {
            return;
        };
        // #285: an input with a `wrap` follows its caret by the shaped layout (`follow_caret`),
        // which this monospace estimate would fight; so does one with its scrollbar on (0.6.13).
        if !state.multiline || state.shaped_scroll() {
            return;
        }
        // 0.5.1 (#53): the viewport is the content box, inside the padding.
        let layout = self.layout(field);
        let pad = layout.padding;
        let viewport_height = f64::from(layout.size.height - pad.top - pad.bottom).max(0.0);
        let viewport_width = f64::from(layout.size.width - pad.left - pad.right).max(0.0);
        let NodeKind::TextField(state) = &self.nodes[field].kind else {
            unreachable!("checked above")
        };
        let line_height = f64::from(state.font_size) * Self::CODE_EDITOR_LINE_HEIGHT_RATIO;
        if line_height <= 0.0 {
            return;
        }
        let caret_line = state.content[..state.cursor].matches('\n').count() as f64;
        let total_lines = state.content.matches('\n').count() as f64 + 1.0;
        let max_scroll = (total_lines * line_height - viewport_height).max(0.0);
        let caret_top = caret_line * line_height;
        let caret_bottom = caret_top + line_height;

        let mut scroll = state.scroll_offset.current;
        if caret_top < scroll {
            scroll = caret_top;
        } else if caret_bottom > scroll + viewport_height {
            scroll = caret_bottom - viewport_height;
        }
        let scroll = scroll.clamp(0.0, max_scroll);

        // M39 Phase 1 (§5, §8): the identical real "scroll just enough
        // to reveal the caret" logic as the vertical case just above,
        // along the horizontal axis instead -- `engine-render::text::
        // field_max_width` never wraps a `multiline` field's own real
        // lines, so a long line can overflow the box horizontally the
        // same way tall content overflows it vertically.
        let char_width = f64::from(state.font_size) * Self::CODE_EDITOR_CHAR_WIDTH_RATIO;
        let h_scroll = if char_width <= 0.0 {
            0.0
        } else {
            let caret_column = Self::real_column(&state.content, state.cursor) as f64;
            let longest_line = state
                .content
                .split('\n')
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0) as f64;
            let max_h_scroll = (longest_line * char_width - viewport_width).max(0.0);
            let caret_left = caret_column * char_width;
            let caret_right = caret_left + char_width;

            let mut h_scroll = state.horizontal_scroll_offset.current;
            if caret_left < h_scroll {
                h_scroll = caret_left;
            } else if caret_right > h_scroll + viewport_width {
                h_scroll = caret_right - viewport_width;
            }
            h_scroll.clamp(0.0, max_h_scroll)
        };

        let NodeKind::TextField(state) = &mut self.nodes[field].kind else {
            unreachable!("checked above")
        };
        state.scroll_offset.current = scroll;
        state.horizontal_scroll_offset.current = h_scroll;
    }

    /// How much work the whole-tree sweeps have done, in total (`SweepStats`). For benchmarks,
    /// which subtract two readings around an event.
    pub fn sweep_stats(&self) -> super::SweepStats {
        self.sweeps.get()
    }

    /// The text inputs of the tree, in the order of their nodes, from the set the tree keeps
    /// (`Tree::text_fields`): no walk over the other nodes.
    pub(super) fn text_field_nodes(&self) -> impl Iterator<Item = (NodeId, &TextFieldState)> {
        // Only a tree with text inputs is checked: one without has nothing to list or to cost.
        debug_assert!(
            self.text_fields.is_empty()
                || self.text_fields.len()
                    == self
                        .nodes
                        .values()
                        .filter(|n| matches!(n.kind, NodeKind::TextField(_)))
                        .count(),
            "a node's kind was changed after it was made: the tree lists its text inputs"
        );
        self.text_fields
            .iter()
            .filter_map(|&id| match &self.nodes.get(id)?.kind {
                NodeKind::TextField(state) => Some((id, &**state)),
                _ => None,
            })
    }

    /// #285: the text inputs the window's text renderer must shape to work something out for,
    /// which `engine-core` cannot do (no font): those whose scroll follows the caret by the
    /// shaped layout (see `TextFieldState::follows_caret`), and (0.6.13) those whose scrollbar is
    /// on, whose thumb is sized from the shaped text (`set_text_field_extent`). Empty without any
    /// text input in the tree; looks at the text inputs only, however many other nodes there are.
    pub fn shaped_fields(&self) -> Vec<NodeId> {
        let mut sweeps = self.sweeps.get();
        sweeps.shaped_fields_calls += 1;
        sweeps.shaped_fields_nodes_visited += self.text_fields.len() as u64;
        self.sweeps.set(sweeps);
        let focused = self.focused();
        self.text_field_nodes()
            .filter(|(id, state)| {
                state.follows_caret(focused == Some(*id))
                    || state.bar_on()
                    // A `wrap` change waiting for the renderer to keep the view's top.
                    || state.scroll_anchor.is_some()
                    // A single-line input that lost the focus goes back to its start.
                    || (state.resets_when_unfocused()
                        && (state.horizontal_scroll_offset.current != 0.0
                            || state.scroll_offset.current != 0.0))
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// #285: sets text input `id`'s scroll offsets (and the stamp of what they were worked out
    /// from) and ends its `scroll_anchor`. Touches the node only when the offsets changed, so a
    /// settled field costs no frame.
    pub fn set_text_field_scroll(
        &mut self,
        id: NodeId,
        horizontal: f64,
        vertical: f64,
        stamp: u64,
    ) {
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(id).map(|n| &mut n.kind) else {
            return;
        };
        // Whatever the anchor was for is done with, whether or not the offsets move.
        state.scroll_anchor = None;
        if state.horizontal_scroll_offset.current == horizontal
            && state.scroll_offset.current == vertical
            && state.follow_stamp == stamp
        {
            return;
        }
        let moved = state.horizontal_scroll_offset.current != horizontal
            || state.scroll_offset.current != vertical;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(id).map(|n| &mut n.kind) else {
            return;
        };
        state.horizontal_scroll_offset.current = horizontal;
        state.scroll_offset.current = vertical;
        state.follow_stamp = stamp;
        if moved {
            self.dirty = true;
        }
    }

    /// 0.6.17: starts (or, with `false`, stops) reporting text input `id`'s scroll offsets through
    /// `take_text_scroll_changes`. A node that is not a text input is not watched. Watching a
    /// node again keeps what was last reported for it.
    pub fn watch_text_scroll(&mut self, id: NodeId, on: bool) {
        if !on {
            self.text_scroll_watch.remove(&id);
        } else if let Some(NodeKind::TextField(state)) = self.nodes.get(id).map(|n| &n.kind) {
            let offsets = (
                state.horizontal_scroll_offset.current,
                state.scroll_offset.current,
            );
            self.text_scroll_watch.entry(id).or_insert(offsets);
        }
    }

    /// 0.6.17: every watched text input whose scroll offsets changed since this was last asked, as
    /// `(input, old, new)`, each `(x, y)` -- by comparison, as `take_scroll_changes` does, so no cause is missed: the
    /// wheel, the caret following, `set`, a thumb drag, an edit. Inputs since removed are dropped.
    pub fn take_text_scroll_changes(&mut self) -> Vec<TextScrollChange> {
        let mut changes = Vec::new();
        if self.text_scroll_watch.is_empty() {
            return changes;
        }
        self.text_scroll_watch.retain(|&id, _| {
            matches!(
                self.nodes.get(id).map(|n| &n.kind),
                Some(NodeKind::TextField(_))
            )
        });
        let mut watched: Vec<NodeId> = self.text_scroll_watch.keys().copied().collect();
        // A fixed order, so two inputs that moved together report the same way every time.
        watched.sort_by_key(|&id| node_id_as_u64(id));
        for id in watched {
            let Some(NodeKind::TextField(state)) = self.nodes.get(id).map(|n| &n.kind) else {
                continue;
            };
            let now = (
                state.horizontal_scroll_offset.current,
                state.scroll_offset.current,
            );
            if let Some(reported) = self.text_scroll_watch.get_mut(&id)
                && *reported != now
            {
                changes.push((id, *reported, now));
                *reported = now;
            }
        }
        changes
    }

    pub(super) fn dispatch_text_field_key(
        &mut self,
        field: NodeId,
        key: Key,
        shift: bool,
    ) -> Option<DispatchOutcome> {
        // #288: the content box, for the questions about rows.
        let viewport = {
            let layout = self.layout(field);
            let pad = layout.padding;
            (
                (layout.size.width - pad.left - pad.right).max(0.0),
                (layout.size.height - pad.top - pad.bottom).max(0.0),
            )
        };
        let ctrl = self.held.ctrl && !self.held.alt;
        let NodeKind::TextField(state) = &mut self.nodes[field].kind else {
            return None;
        };
        // M38 Phase 2 (§5, §8): every key except `ArrowUp`/`ArrowDown`
        // itself ends a real goal-column sequence -- those two arms
        // manage `goal_column` themselves (seed it on the first hop,
        // leave it alone on every further one), matching real desktop-
        // editor behavior: only a *consecutive* run of vertical moves
        // remembers the original column. #288: Page Up and Page Down belong to the
        // run, and `goal_x` is its pixel twin.
        if !matches!(key, Key::ArrowUp | Key::ArrowDown) {
            state.goal_column = None;
        }
        if !matches!(
            key,
            Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown
        ) {
            state.goal_x = None;
        }
        // 0.5.6 (#162): a read-only field takes no edit. Tab in a multiline
        // one is focus traversal again, as in a single-line field.
        let edits = matches!(key, Key::Backspace | Key::Delete | Key::Space)
            || (state.multiline && matches!(key, Key::Enter | Key::Tab));
        if state.read_only && edits {
            return if key == Key::Tab {
                None
            } else {
                Some(DispatchOutcome::None)
            };
        }
        state.last_inserted = None;
        // #288: Insert toggles overwrite mode (with Shift or Ctrl it is paste or copy, not ours).
        if key == Key::Insert {
            if self.held.shift || self.held.ctrl || shift {
                return None;
            }
            state.overwrite = !state.overwrite;
            let now = state.overwrite;
            self.overwrite_changes.push((field, now));
            self.dirty = true;
            return Some(DispatchOutcome::None);
        }
        // New: Left and Right (with Shift: extend; with Ctrl: by word) go by what is on screen in
        // text that has a right-to-left character, asked of the shaped layout. Text with none keeps
        // the byte moves below, and so does a layout that cannot answer (a composition is shown).
        // The caret's side of its offset (`caret_upstream`) is the visual keys' alone: every
        // other key, and an arrow that goes by the byte moves, puts the caret where it lands.
        if matches!(key, Key::ArrowLeft | Key::ArrowRight) {
            if state.content.has_rtl()
                && let Some(rows) = self.field_rows.as_mut()
                && let Some(outcome) = Self::visual_key(state, rows, viewport, key, ctrl, shift)
            {
                return Some(outcome);
            }
            state.caret_upstream = None;
        } else {
            state.caret_upstream = None;
        }
        // #288: Ctrl with a caret key goes by word or to the ends of the text, and Ctrl+Backspace
        // and Ctrl+Delete delete a word.
        if ctrl && let Some(outcome) = Self::ctrl_key(state, field, key, shift) {
            return Some(outcome);
        }
        // #288: in a multiline input that has a `wrap`, the caret keys go by the rows shown.
        if state.moves_by_rows()
            && matches!(
                key,
                Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown | Key::Home | Key::End
            )
            && let Some(rows) = self.field_rows.as_mut()
            && let Some(outcome) = Self::row_key(state, rows, viewport, key, shift)
        {
            return Some(outcome);
        }
        match key {
            Key::Backspace => {
                // M54 Phase 1 (§8, §16.2): the real pre-edit content,
                // snapshotted before either real mutation path below --
                // `DispatchOutcome::Changed`'s own `old_value` needs it
                // captured here, the one real place it's still whole.
                let old_content = state.content.clone();
                if Self::delete_selection(state) {
                    return Some(DispatchOutcome::Changed {
                        node: field,
                        old_value: ChangedValue::Text(old_content),
                    });
                }
                if state.cursor == 0 {
                    return Some(DispatchOutcome::None);
                }
                let prev = state.content[..state.cursor]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(i, _)| i);
                state.splice(prev..state.cursor, "");
                state.cursor = prev;
                Some(DispatchOutcome::Changed {
                    node: field,
                    old_value: ChangedValue::Text(old_content),
                })
            }
            Key::Delete => {
                let old_content = state.content.clone();
                if Self::delete_selection(state) {
                    return Some(DispatchOutcome::Changed {
                        node: field,
                        old_value: ChangedValue::Text(old_content),
                    });
                }
                if state.cursor >= state.content.len() {
                    return Some(DispatchOutcome::None);
                }
                let next = state.content[state.cursor..]
                    .char_indices()
                    .nth(1)
                    .map_or(state.content.len(), |(i, _)| state.cursor + i);
                state.splice(state.cursor..next, "");
                Some(DispatchOutcome::Changed {
                    node: field,
                    old_value: ChangedValue::Text(old_content),
                })
            }
            Key::ArrowLeft => {
                if !shift && let Some(anchor) = state.selection_anchor.take() {
                    state.cursor = state.cursor.min(anchor);
                    return Some(DispatchOutcome::None);
                }
                if shift {
                    state.selection_anchor.get_or_insert(state.cursor);
                }
                if state.cursor > 0 {
                    state.cursor = state.content[..state.cursor]
                        .char_indices()
                        .next_back()
                        .map_or(0, |(i, _)| i);
                }
                Some(DispatchOutcome::None)
            }
            Key::ArrowRight => {
                if !shift && let Some(anchor) = state.selection_anchor.take() {
                    state.cursor = state.cursor.max(anchor);
                    return Some(DispatchOutcome::None);
                }
                if shift {
                    state.selection_anchor.get_or_insert(state.cursor);
                }
                if state.cursor < state.content.len() {
                    state.cursor = state.content[state.cursor..]
                        .char_indices()
                        .nth(1)
                        .map_or(state.content.len(), |(i, _)| state.cursor + i);
                }
                Some(DispatchOutcome::None)
            }
            // M30 Phase 9 Step 3 (§8, §10): `Home`/`End` jump to the
            // whole buffer's own start/end for a single-line field
            // (real, unchanged, byte-for-byte), but to the *current
            // line's* own start/end for `Code Editor`'s real multiline
            // mode -- the real, expected desktop-editor convention, not
            // "jump to the file's own start" every keystroke.
            Key::Home => {
                if shift {
                    state.selection_anchor.get_or_insert(state.cursor);
                } else {
                    state.selection_anchor = None;
                }
                let target = if state.multiline {
                    Self::line_start(&state.content, state.cursor)
                } else {
                    0
                };
                state.cursor = Self::snap_out_of_fold(target, &state.content, &state.folded_ranges);
                Some(DispatchOutcome::None)
            }
            Key::End => {
                if shift {
                    state.selection_anchor.get_or_insert(state.cursor);
                } else {
                    state.selection_anchor = None;
                }
                let target = if state.multiline {
                    Self::line_end(&state.content, state.cursor)
                } else {
                    state.content.len()
                };
                state.cursor = Self::snap_out_of_fold(target, &state.content, &state.folded_ranges);
                Some(DispatchOutcome::None)
            }
            // M30 Phase 9 Step 3 (§8, §10): a true no-op for a single-
            // line field (consumed, matching `Enter`'s own established
            // "consumed but no-op" precedent just below) -- `Code
            // Editor`'s own real, load-bearing need: move by line,
            // preserving the caret's own real *character* column
            // (`Self::move_to_line`), the correct, expected behavior
            // for a genuinely monospace editor, not a pixel-accurate
            // approximation (this codebase has no bundled monospace
            // font yet, a real, separate, stated gap -- `add_code_
            // editor`'s own doc comment). Mirrors `ArrowLeft`/`Right`'s
            // own established "collapse an active selection, don't
            // also move further" convention for consistency, not a
            // second, differently-shaped rule.
            Key::ArrowUp => {
                if !state.multiline {
                    return Some(DispatchOutcome::None);
                }
                if !shift && let Some(anchor) = state.selection_anchor.take() {
                    state.cursor = state.cursor.min(anchor);
                    state.goal_column = None;
                    return Some(DispatchOutcome::None);
                }
                if shift {
                    state.selection_anchor.get_or_insert(state.cursor);
                }
                let goal = *state
                    .goal_column
                    .get_or_insert_with(|| Self::real_column(&state.content, state.cursor));
                if let Some(target) = Self::move_to_line(&state.content, state.cursor, true, goal) {
                    state.cursor =
                        Self::snap_out_of_fold(target, &state.content, &state.folded_ranges);
                }
                Some(DispatchOutcome::None)
            }
            Key::ArrowDown => {
                if !state.multiline {
                    return Some(DispatchOutcome::None);
                }
                if !shift && let Some(anchor) = state.selection_anchor.take() {
                    state.cursor = state.cursor.max(anchor);
                    state.goal_column = None;
                    return Some(DispatchOutcome::None);
                }
                if shift {
                    state.selection_anchor.get_or_insert(state.cursor);
                }
                let goal = *state
                    .goal_column
                    .get_or_insert_with(|| Self::real_column(&state.content, state.cursor));
                if let Some(target) = Self::move_to_line(&state.content, state.cursor, false, goal)
                {
                    state.cursor =
                        Self::snap_out_of_fold(target, &state.content, &state.folded_ranges);
                }
                Some(DispatchOutcome::None)
            }
            // A real space keypress reaches `KeyPressed` (`Key::Space`,
            // matched by `translate_key` before `TextInput` would ever
            // fire for it, §8) rather than `TextInput` -- so a focused
            // `TextField` must claim it here as a real inserted space,
            // not fall through to `Key::Enter | Key::Space =>
            // Activated`'s own generic button-activation meaning.
            Key::Space => {
                let old_content = state.content.clone();
                // #288: in overwrite mode a space replaces the character after the caret.
                let had_selection = state.selection_anchor.is_some_and(|a| a != state.cursor);
                let (replaced, saved) = if state.overwrite && !had_selection {
                    Self::take_overwritten(state, 1)
                } else {
                    (String::new(), None)
                };
                if state.fit(" ").is_empty() {
                    state.undo_edit(state.cursor, &replaced, saved);
                    return Some(DispatchOutcome::None);
                }
                Self::delete_selection(state);
                state.last_inserted = Some(state.cursor..state.cursor + 1);
                state.insert(state.cursor, " ");
                state.cursor += 1;
                Some(DispatchOutcome::Changed {
                    node: field,
                    old_value: ChangedValue::Text(old_content),
                })
            }
            // A single-line field: `Enter` is consumed (no activation,
            // matching `Space`'s own reasoning above) but deliberately
            // doesn't insert a newline either -- real, stated,
            // single-line scope, not a general multiline text area.
            // M30 Phase 9 Step 3 (§8, §10): `Code Editor`'s own real
            // multiline mode inserts a genuine `\n` instead, the same
            // real `delete_selection`-then-insert shape `Space` above
            // already establishes.
            Key::Enter => {
                if state.multiline {
                    if state.fit("\n").is_empty() {
                        return Some(DispatchOutcome::None);
                    }
                    let old_content = state.content.clone();
                    Self::delete_selection(state);
                    state.last_inserted = Some(state.cursor..state.cursor + 1);
                    state.insert(state.cursor, "\n");
                    state.cursor += 1;
                    Some(DispatchOutcome::Changed {
                        node: field,
                        old_value: ChangedValue::Text(old_content),
                    })
                } else {
                    // 0.5.6 (#162): Enter in a single-line field submits it.
                    Some(DispatchOutcome::Submitted(field))
                }
            }
            // M31 Phase 2 (§8, §10): a focused *multiline* field claims
            // `Tab` first -- the identical real "first refusal, `None`
            // means not mine" contract every other key in this method
            // already establishes, not a second, differently-shaped
            // mechanism. Inserts a literal `\t`, not N spaces:
            // tabs-vs-spaces is real app-level policy (Design Principle
            // 6), not engine-core's to decide. A single-line field
            // still returns `None` here, byte-for-byte its own prior
            // real behavior -- `Tab` on a single-line `TextField`
            // remains ordinary focus traversal, matching real desktop
            // form convention (a single-line input was never a place a
            // real indentation character belongs). `Escape` stays the
            // real, unconditional way out of a focused field either
            // way, mirroring pyCopper's own real "Escape still
            // defocuses before per-element delivery" precedent, so Tab
            // capture never traps the keyboard.
            Key::Tab => {
                // `tab_navigates` (T-018): Tab leaves a multi-line input too, so a keyboard user
                // is not held in the field. `None` is "not mine": focus traversal takes it.
                if state.multiline && !state.tab_navigates {
                    if state.fit("\t").is_empty() {
                        return Some(DispatchOutcome::None);
                    }
                    let old_content = state.content.clone();
                    Self::delete_selection(state);
                    state.last_inserted = Some(state.cursor..state.cursor + 1);
                    state.insert(state.cursor, "\t");
                    state.cursor += 1;
                    Some(DispatchOutcome::Changed {
                        node: field,
                        old_value: ChangedValue::Text(old_content),
                    })
                } else {
                    None
                }
            }
            Key::Escape => None,
            // 0.4.2 M12: a text field doesn't page; the scroll view around
            // it does.
            Key::PageUp | Key::PageDown => None,
            Key::Insert => None,
        }
    }

    /// #288: removes, for overwrite mode, up to `count` characters after the caret, stopping at a
    /// line break (a typed character does not eat the break) and at the end of the text, and
    /// returns what it removed, with the app's ranges as they were, so a refused edit can put it
    /// back (`TextFieldState::undo_edit`).
    pub(super) fn take_overwritten(
        state: &mut TextFieldState,
        count: usize,
    ) -> (String, Option<crate::FieldRanges>) {
        let saved = state.take_ranges();
        let end = Self::overwritten_len(state, count);
        let removed = state.content[state.cursor..state.cursor + end].to_string();
        let start = state.cursor;
        state.splice(start..start + end, "");
        (removed, Some(saved))
    }

    /// #288: how many bytes after the caret overwrite mode takes out for `count` typed characters
    /// (`take_overwritten`'s own rule).
    fn overwritten_len(state: &TextFieldState, count: usize) -> usize {
        let rest = &state.content[state.cursor..];
        let mut end = 0;
        for (taken, (i, c)) in rest.char_indices().enumerate() {
            if taken == count || c == '\n' || c == '\r' {
                break;
            }
            end = i + c.len_utf8();
        }
        end
    }

    /// New: the text edit `event` is about to make to text input `field`, worked out without
    /// making it, by the rules the edit itself follows: `Edit { start, removed, inserted }` replaces
    /// bytes `start..start + removed.len()`. `event` is a `TextInput` (typing, a paste, an input
    /// method's commit) or a `KeyPressed` that edits: Space, and Enter or Tab in a multiline input
    /// that takes them, insert; Backspace and Delete (with Ctrl, a word) delete. `None` for any other
    /// event, a node that is not a text input, a read-only input, and an edit that would change
    /// nothing (a Backspace at the start, text a `max_length` leaves no room for). Held modifiers are
    /// the tree's (`set_held_modifiers`), as for the edit itself.
    pub fn pending_edit(&self, field: NodeId, event: &InputEvent) -> Option<crate::history::Edit> {
        let NodeKind::TextField(state) = &self.nodes.get(field)?.kind else {
            return None;
        };
        if state.read_only {
            return None;
        }
        let ctrl = self.held.ctrl && !self.held.alt;
        match event {
            InputEvent::TextInput(text) => Self::pending_insert(state, text, true),
            InputEvent::KeyPressed { key, .. } => match key {
                Key::Space => Self::pending_insert(state, " ", true),
                Key::Enter if state.multiline => Self::pending_insert(state, "\n", false),
                Key::Tab if state.multiline && !state.tab_navigates => {
                    Self::pending_insert(state, "\t", false)
                }
                Key::Backspace | Key::Delete => Self::pending_delete(state, *key, ctrl),
                _ => None,
            },
            _ => None,
        }
    }

    /// New: `pending_edit` for the Cut of the selected text of `field`: the selection, removed.
    /// `None` with no selection, in an obscured input (it cuts nothing) and in a read-only one
    /// (it only copies).
    pub fn pending_cut(&self, field: NodeId) -> Option<crate::history::Edit> {
        let NodeKind::TextField(state) = &self.nodes.get(field)?.kind else {
            return None;
        };
        if state.read_only {
            return None;
        }
        let removed = self.text_field_selected_text(field)?;
        let start = state.selection_anchor?.min(state.cursor);
        Some(crate::history::Edit {
            start,
            removed,
            inserted: String::new(),
        })
    }

    /// New: `pending_edit` for undo (or, `forward`, redo) of `field`'s history: the net change of
    /// the transaction as the smallest differing span (`TextFieldState::replay_preview`).
    pub fn pending_replay(&self, field: NodeId, forward: bool) -> Option<crate::history::Edit> {
        let NodeKind::TextField(state) = &self.nodes.get(field)?.kind else {
            return None;
        };
        state.replay_preview(forward)
    }

    /// `pending_edit` for inserting `text`: over the selection if there is one, else (`overwrite`
    /// and the input is in overwrite mode) over the characters after the caret it takes out.
    fn pending_insert(
        state: &TextFieldState,
        text: &str,
        overwrite: bool,
    ) -> Option<crate::history::Edit> {
        let selection = state
            .selection_anchor
            .filter(|&anchor| anchor != state.cursor)
            .map(|anchor| (anchor.min(state.cursor), anchor.max(state.cursor)));
        let taken = if overwrite && state.overwrite && selection.is_none() {
            Self::overwritten_len(state, text.chars().count())
        } else {
            0
        };
        let (start, end) = selection.unwrap_or((state.cursor, state.cursor + taken));
        let taken_chars = state.content[state.cursor..state.cursor + taken]
            .chars()
            .count();
        let inserted = state.fit_after_removing(text, taken_chars);
        if inserted.is_empty() {
            return None;
        }
        Some(crate::history::Edit {
            start,
            removed: state.content[start..end].to_string(),
            inserted: inserted.to_string(),
        })
    }

    /// `pending_edit` for Backspace or Delete: the selection, else a character or (`ctrl`) a word.
    fn pending_delete(
        state: &TextFieldState,
        key: Key,
        ctrl: bool,
    ) -> Option<crate::history::Edit> {
        let content = &state.content;
        let (start, end) = match state.selection_anchor.filter(|&a| a != state.cursor) {
            Some(anchor) => (anchor.min(state.cursor), anchor.max(state.cursor)),
            None if ctrl && key == Key::Backspace => {
                (word_delete_start(content, state.cursor), state.cursor)
            }
            None if ctrl => (state.cursor, word_delete_end(content, state.cursor)),
            None if key == Key::Backspace => (
                content[..state.cursor]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(i, _)| i),
                state.cursor,
            ),
            None => (
                state.cursor,
                content[state.cursor..]
                    .char_indices()
                    .nth(1)
                    .map_or(content.len(), |(i, _)| state.cursor + i),
            ),
        };
        (start < end).then(|| crate::history::Edit {
            start,
            removed: content[start..end].to_string(),
            inserted: String::new(),
        })
    }

    /// #288: a caret key with Ctrl held, in any text input: by word, to the ends of the text, or
    /// a word deleted. `None` for a key Ctrl does not change.
    fn ctrl_key(
        state: &mut TextFieldState,
        field: NodeId,
        key: Key,
        shift: bool,
    ) -> Option<DispatchOutcome> {
        let target = match key {
            Key::ArrowLeft => word_start_before(&state.content, state.cursor),
            Key::ArrowRight => word_start_after(&state.content, state.cursor),
            Key::Home => 0,
            Key::End => state.content.len(),
            Key::Backspace | Key::Delete => {
                let old_content = state.content.clone();
                if Self::delete_selection(state) {
                    return Some(DispatchOutcome::Changed {
                        node: field,
                        old_value: ChangedValue::Text(old_content),
                    });
                }
                let (start, end) = if key == Key::Backspace {
                    (
                        word_delete_start(&state.content, state.cursor),
                        state.cursor,
                    )
                } else {
                    (state.cursor, word_delete_end(&state.content, state.cursor))
                };
                if start == end {
                    return Some(DispatchOutcome::None);
                }
                state.splice(start..end, "");
                state.cursor = start;
                return Some(DispatchOutcome::Changed {
                    node: field,
                    old_value: ChangedValue::Text(old_content),
                });
            }
            _ => return None,
        };
        if shift {
            state.selection_anchor.get_or_insert(state.cursor);
        } else {
            state.selection_anchor = None;
        }
        state.cursor = Self::snap_out_of_fold(target, &state.content, &state.folded_ranges);
        Some(DispatchOutcome::None)
    }

    /// #288: Up, Down, Page Up, Page Down, Home and End by the rows the shaped text shows (see
    /// `RowQuery`). `None`, having changed nothing, when the rows cannot be worked out.
    fn row_key(
        state: &mut TextFieldState,
        rows: &mut FieldRows,
        viewport: (f32, f32),
        key: Key,
        shift: bool,
    ) -> Option<DispatchOutcome> {
        let vertical = matches!(
            key,
            Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown
        );
        let page = matches!(key, Key::PageUp | Key::PageDown);
        let down = matches!(key, Key::ArrowDown | Key::PageDown);
        // A plain Up or Down over a selection collapses it to its edge, as Left and Right do.
        if vertical
            && !page
            && !shift
            && let Some(anchor) = state.selection_anchor.take()
        {
            state.cursor = if down {
                state.cursor.max(anchor)
            } else {
                state.cursor.min(anchor)
            };
            state.goal_x = None;
            return Some(DispatchOutcome::None);
        }
        let query = match key {
            Key::Home => RowQuery::Start,
            Key::End => RowQuery::End,
            _ => RowQuery::Vertical {
                down,
                page,
                goal_x: state.goal_x,
            },
        };
        let answer = rows(RowSubject::Field(state), viewport, query)?;
        if shift {
            state.selection_anchor.get_or_insert(state.cursor);
        } else {
            state.selection_anchor = None;
        }
        state.cursor = Self::char_boundary(&state.content, answer.offset);
        if vertical {
            state.goal_x = Some(answer.goal_x);
        }
        Some(DispatchOutcome::None)
    }

    /// New: Left or Right by what is on screen, asked of the shaped layout (`RowQuery::Visual`).
    /// `None`, having changed nothing, when the layout cannot answer.
    fn visual_key(
        state: &mut TextFieldState,
        rows: &mut FieldRows,
        viewport: (f32, f32),
        key: Key,
        word: bool,
        shift: bool,
    ) -> Option<DispatchOutcome> {
        let query = RowQuery::Visual {
            right: key == Key::ArrowRight,
            word,
            extend: shift,
        };
        let answer = rows(RowSubject::Field(state), viewport, query)?;
        if shift {
            state.selection_anchor.get_or_insert(state.cursor);
        } else {
            state.selection_anchor = None;
        }
        let cursor = Self::char_boundary(&state.content, answer.offset);
        state.cursor = Self::snap_out_of_fold(cursor, &state.content, &state.folded_ranges);
        state.caret_upstream = (answer.upstream && state.cursor == cursor).then_some(cursor);
        Some(DispatchOutcome::None)
    }

    /// #288: a double or triple click in a text input selects around the character the pointer is
    /// on, inside the visual row `row_start..row_end` (the row's text, without trailing
    /// spaces and its line break): a double click a *word* (letters, digits and underscore), or the
    /// run of spaces or of other characters if it is on one; a triple click the string up to
    /// the spaces on either side, special characters included. `character` is the byte offset of
    /// the character under the pointer. `false` if `field` is not a text input.
    pub fn select_text_field_unit(
        &mut self,
        field: NodeId,
        character: usize,
        row_start: usize,
        row_end: usize,
        triple: bool,
    ) -> bool {
        let before = self.caret_of(field);
        self.dirty = true;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return false;
        };
        let (start, end) = unit_range(&state.content, character, row_start, row_end, triple);
        state.selection_anchor = Some(start);
        state.cursor = end;
        state.goal_column = None;
        state.goal_x = None;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        true
    }

    /// TRE-7: a screen reader's selection in text input `field`: `anchor` and `focus` are byte
    /// offsets of `content` (moved to a character boundary). Equal ends place the caret. Done as a
    /// click or a drag does it: the caret is kept in view and the caret change noted. `false` if
    /// `field` is not a text input.
    pub fn set_text_field_selection(&mut self, field: NodeId, anchor: usize, focus: usize) -> bool {
        let before = self.caret_of(field);
        self.dirty = true;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return false;
        };
        let len = state.content.len();
        let anchor = Self::char_boundary(&state.content, anchor.min(len));
        let focus = Self::char_boundary(&state.content, focus.min(len));
        state.selection_anchor = (anchor != focus).then_some(anchor);
        state.cursor = focus;
        state.caret_upstream = None;
        state.goal_column = None;
        state.goal_x = None;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        true
    }

    /// M15 Phase 3 (§16.7): deletes a real, active selection (`anchor
    /// != cursor`) and leaves `cursor` at the deleted range's own
    /// start -- returns `true` if it did, `false` (a true no-op) if no
    /// real selection was active. Shared by every real edit that must
    /// replace a selection rather than naively act at a bare cursor.
    pub(super) fn delete_selection(state: &mut TextFieldState) -> bool {
        let Some(anchor) = state.selection_anchor else {
            return false;
        };
        if anchor == state.cursor {
            state.selection_anchor = None;
            return false;
        }
        let (start, end) = if anchor < state.cursor {
            (anchor, state.cursor)
        } else {
            (state.cursor, anchor)
        };
        state.splice(start..end, "");
        state.cursor = Self::snap_out_of_fold(start, &state.content, &state.folded_ranges);
        state.selection_anchor = None;
        state.goal_column = None;
        state.goal_x = None;
        true
    }

    /// M30 Phase 9 Step 3 (§8, §10): the byte offset of `cursor`'s own
    /// current line's start -- just past the nearest `\n` before it,
    /// or `0` at the buffer's own real start. Shared by `Key::Home`'s
    /// own multiline arm and `move_to_line` below.
    pub(super) fn line_start(content: &str, cursor: usize) -> usize {
        content[..cursor].rfind('\n').map_or(0, |i| i + 1)
    }

    /// `line_start`'s own real end-of-line sibling -- the nearest
    /// `\n`'s own byte offset at or after `cursor`, or `content.len()`
    /// at the buffer's own real end.
    pub(super) fn line_end(content: &str, cursor: usize) -> usize {
        content[cursor..]
            .find('\n')
            .map_or(content.len(), |i| cursor + i)
    }

    /// M38 Phase 3 (§5, §8): a real cursor position, after `Home`/
    /// `End`/`ArrowUp`/`ArrowDown` compute where it would land,
    /// snapped out of any real folded range it would otherwise land
    /// strictly inside -- mirrors `engine-render::text::to_display_
    /// offset_folded`'s own identical "resolves to right after that
    /// fold's own real marker" convention (its own doc comment), so
    /// cursor navigation and paint now agree on what landing inside a
    /// genuinely hidden region really means, closing the real,
    /// previously-stated v1 gap `TextFieldState.folded_ranges`'s own
    /// doc comment named directly. A position exactly *at* a fold's
    /// own `start` or `end` is left alone -- both are real, visible
    /// boundaries, not hidden content. Malformed ranges (out of
    /// order, overlapping, out of `content`'s own bounds) are skipped,
    /// the same real defensive normalization `engine-render`'s own
    /// `fold_segments` already applies -- `engine-core` never
    /// validates `folded_ranges` itself.
    pub(super) fn snap_out_of_fold(
        cursor: usize,
        content: &str,
        folded: &[std::ops::Range<usize>],
    ) -> usize {
        let content_len = content.len();
        let mut result = cursor;
        let mut consumed = 0;
        for range in folded {
            if range.start < consumed || range.end <= range.start || range.end > content_len {
                continue;
            }
            if range.start < result && result < range.end {
                result = range.end;
            }
            consumed = range.end;
        }
        result
    }

    /// A cursor's own real *character* column (not byte offset) on
    /// whatever line it currently sits on -- the fresh-each-call
    /// computation `move_to_line` used before M38 Phase 2, now also
    /// used to *seed* `TextFieldState::goal_column` the first time a
    /// real `ArrowUp`/`ArrowDown` sequence begins.
    pub(super) fn real_column(content: &str, cursor: usize) -> usize {
        let line_start = Self::line_start(content, cursor);
        content[line_start..cursor].chars().count()
    }

    /// `Key::ArrowUp`/`ArrowDown`'s own real line-navigation logic:
    /// moves `cursor` to the adjacent line (`up`, or the next one),
    /// landing at `goal_column` (a real *character* column, UTF-8-safe
    /// the same way `ArrowLeft`/`ArrowRight`'s own `char_indices`
    /// stepping already is), clamped to the target line's own real
    /// length if it's shorter -- the same real "land at end of a
    /// shorter line" convention every desktop text editor already has.
    /// M38 Phase 2 (§5, §8): `goal_column` is the caller's own real
    /// "goal column" memory (`TextFieldState::goal_column`), not
    /// necessarily `cursor`'s own current column -- a consecutive
    /// `ArrowUp`/`ArrowDown` sequence keeps landing at the *original*
    /// column even after an intermediate shorter line clamped the
    /// real cursor to something smaller, the real behavior a fuller
    /// desktop editor already has and this v1 didn't track before.
    /// Returns `None` (a true no-op) at the buffer's own first/last
    /// line, where there's genuinely nowhere to go.
    pub(super) fn move_to_line(
        content: &str,
        cursor: usize,
        up: bool,
        goal_column: usize,
    ) -> Option<usize> {
        let line_start = Self::line_start(content, cursor);
        let (target_start, target_end) = if up {
            if line_start == 0 {
                return None;
            }
            let prev_end = line_start - 1;
            (Self::line_start(content, prev_end), prev_end)
        } else {
            let line_end = Self::line_end(content, cursor);
            if line_end == content.len() {
                return None;
            }
            let next_start = line_end + 1;
            (next_start, Self::line_end(content, next_start))
        };
        Some(
            content[target_start..target_end]
                .char_indices()
                .nth(goal_column)
                .map_or(target_end, |(i, _)| target_start + i),
        )
    }

    /// M17 Phase 1 (§8): a pure, real read of a `TextField`'s own
    /// currently selected text -- `None` if `field` isn't a real,
    /// present `TextField`, or its selection is empty/collapsed
    /// (`anchor == cursor`), the same "not a real selection"
    /// definition `delete_selection` already uses. Never touches a
    /// real OS clipboard itself -- `engine-core` has no platform
    /// access at all (§4's crate-boundary rule); the real, external
    /// clipboard write is `engine-py`'s own job, this only ever
    /// answers "what text a real copy would grab."
    pub fn text_field_selected_text(&self, field: NodeId) -> Option<String> {
        let NodeKind::TextField(state) = &self.nodes.get(field)?.kind else {
            return None;
        };
        // M95: an obscured (password) field's text never leaves it --
        // copy and cut both read through here.
        if state.password() {
            return None;
        }
        let anchor = state.selection_anchor?;
        if anchor == state.cursor {
            return None;
        }
        let (start, end) = if anchor < state.cursor {
            (anchor, state.cursor)
        } else {
            (state.cursor, anchor)
        };
        Some(state.content[start..end].to_string())
    }

    /// New: what Copy and Cut put on the clipboard for `field`'s selection: the selected text,
    /// each inline node replaced by its `alt` (`TextFieldState::plain_text`). `None` where
    /// `text_field_selected_text` is.
    pub fn text_field_copy_text(&self, field: NodeId) -> Option<String> {
        self.text_field_selected_text(field)?;
        let NodeKind::TextField(state) = &self.nodes.get(field)?.kind else {
            return None;
        };
        let anchor = state.selection_anchor?;
        Some(state.plain_text(anchor.min(state.cursor)..anchor.max(state.cursor)))
    }

    /// New: `text` as Paste inserts it into the focused node: a text input drops every U+FFFC,
    /// which pasted text has no image for. Anything else takes `text` as it is.
    pub fn pasted_text<'t>(&self, text: &'t str) -> std::borrow::Cow<'t, str> {
        let into_field = self
            .focused
            .and_then(|field| self.nodes.get(field))
            .is_some_and(|node| matches!(node.kind, NodeKind::TextField(_)));
        if into_field && text.contains(crate::INLINE_NODE_CHAR) {
            text.replace(crate::INLINE_NODE_CHAR, "").into()
        } else {
            text.into()
        }
    }

    /// M17 Phase 1 (§8): `text_field_selected_text`'s own real cut
    /// counterpart -- reads the same real selected text, then deletes
    /// it via the identical shared `delete_selection` helper `Backspace`
    /// /`Delete`/`Space`/`TextInput` already use (M15 Phase 3), so a
    /// real cut is genuinely indistinguishable from "select text, read
    /// it, then delete it" -- not a second, parallel selection-removal
    /// mechanism.
    pub fn cut_text_field_selection(&mut self, field: NodeId) -> Option<String> {
        self.dirty = true;
        let text = self.text_field_selected_text(field)?;
        let clock = self.clock;
        let NodeKind::TextField(state) = &mut self.nodes[field].kind else {
            return None;
        };
        // 0.5.6 (#162): a read-only field copies and does not delete.
        if !state.read_only {
            state.history_begin(crate::history::EditKind::Cut, false, clock);
            Self::delete_selection(state);
            state.history_end();
        }
        Some(text)
    }

    /// New: starts recording `event` as one action of the focused text input's history, if it
    /// has one: the selection before the event is what undo restores. The input's id, for
    /// `history_end` after the event.
    pub(super) fn begin_history_action(
        &mut self,
        event: &InputEvent,
        now: Instant,
    ) -> Option<NodeId> {
        let field = self.focused?;
        // A field with no history is not reached mutably (see `Tree::dispatch`).
        let Some(NodeKind::TextField(state)) = self.nodes.get(field).map(|n| &n.kind) else {
            return None;
        };
        state.history.as_ref()?;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return None;
        };
        let (kind, whitespace) = crate::history::action_for(event);
        state.history_begin(kind, whitespace, now);
        Some(field)
    }

    /// New: `TextFieldState::edit` on text input `field`, with the tree's own work after it: the
    /// caret is kept out of a fold and in view, its move is noted for `caret_move`, and the input
    /// is drawn again. `merge` is `group="merge"`; the time is the tree's clock (that of the last
    /// dispatch or tick). A refusal changes nothing. Returns whether the text changed.
    pub fn edit_text_field(
        &mut self,
        field: NodeId,
        edits: &[(usize, usize, String)],
        selection: Option<(usize, usize)>,
        merge: bool,
    ) -> Result<bool, crate::edit::EditRefused> {
        let (before, now) = (self.caret_of(field), self.clock);
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return Ok(false);
        };
        let changed = state.edit(edits, selection, merge, now)?;
        // The caret is never left inside a fold the edits left.
        state.cursor = Self::snap_out_of_fold(state.cursor, &state.content, &state.folded_ranges);
        self.dirty = true;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        Ok(changed)
    }

    /// New: undoes the newest edit of text input `field`'s history (see `TextFieldState::undo`),
    /// scrolls the caret into view and notes the caret's move. Whether anything was undone.
    pub fn undo_text_field(&mut self, field: NodeId) -> bool {
        self.replay_text_field(field, false)
    }

    /// New: redoes what `undo_text_field` undid.
    pub fn redo_text_field(&mut self, field: NodeId) -> bool {
        self.replay_text_field(field, true)
    }

    fn replay_text_field(&mut self, field: NodeId, forward: bool) -> bool {
        let before = self.caret_of(field);
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return false;
        };
        let done = if forward { state.redo() } else { state.undo() };
        if !done {
            return false;
        }
        // The restored caret is never inside a fold the edits left.
        state.cursor = Self::snap_out_of_fold(state.cursor, &state.content, &state.folded_ranges);
        self.dirty = true;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        // The restored text may start with another script.
        self.settle_directions();
        true
    }

    /// M18 Phase 1 (§8, §10, §11.9, §11.10): the real, pure `engine-core`
    /// half of click-to-position -- `engine-render`'s `TextRenderer::
    /// hit_test_position` (the real per-glyph shaping `engine-core` has
    /// no visibility into, §4) computes *which byte offset* a click
    /// landed on; this method is the plain mutation that applies it,
    /// the identical "engine-core owns the real mutation" split
    /// `dispatch_text_field_key` already established.
    /// A plain click always collapses any active selection -- real
    /// desktop-editor behavior, matching every non-shift cursor movement
    /// `dispatch_text_field_key` already has (M15 Phase 2/3).
    ///
    /// `offset` is clamped to a real UTF-8 char boundary within `0..=
    /// content.len()` -- defensive: `parley::editing::Cursor::from_point`
    /// 's own result should already land on one, but this method must
    /// stay correct even if a future caller doesn't go through it.
    /// Returns whether `field` was actually a real `TextField` -- a
    /// no-op on any other kind or a stale/missing `NodeId`, mirroring
    /// `dock::start_drag`'s own "press on the wrong thing, nothing
    /// happens" precedent.
    pub fn set_text_field_cursor(&mut self, field: NodeId, offset: usize) -> bool {
        let before = self.caret_of(field);
        self.dirty = true;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return false;
        };
        state.cursor = Self::char_boundary(&state.content, offset);
        state.caret_upstream = None;
        state.selection_anchor = None;
        state.goal_column = None;
        state.goal_x = None;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        true
    }

    /// Shared by `set_text_field_cursor` and `extend_text_field_
    /// selection` (M18 Phase 1/2): clamps a raw byte offset to
    /// `0..=content.len()` and snaps down to the nearest real UTF-8
    /// char boundary -- defensive in both callers (`parley::editing::
    /// Cursor::from_point`'s own result should already land on one),
    /// factored out once a second real caller needed it, not
    /// duplicated.
    pub(super) fn char_boundary(content: &str, offset: usize) -> usize {
        let clamped = offset.min(content.len());
        (0..=clamped)
            .rev()
            .find(|&i| content.is_char_boundary(i))
            .unwrap_or(0)
    }

    /// 0.5.6 (#165): where a text field's caret and selection are.
    fn caret_of(&self, field: NodeId) -> Option<(usize, Option<usize>)> {
        match &self.nodes.get(field)?.kind {
            NodeKind::TextField(state) => Some((state.cursor, state.selection_anchor)),
            _ => None,
        }
    }

    /// 0.5.6 (#165): notes that `field`'s caret moved, if it did since `before`,
    /// and restarts its blink so the caret is solid where it landed.
    fn note_caret(&mut self, field: NodeId, before: Option<(usize, Option<usize>)>) {
        let after = self.caret_of(field);
        if after != before && after.is_some() {
            self.caret_changes.push((field, None));
            if let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
            {
                state.caret_on = true;
                state.caret_epoch = None;
            }
        }
    }

    /// M18 Phase 2 (§8, §10): `set_text_field_cursor`'s own real drag-
    /// extend sibling -- a genuinely different operation, not the same
    /// method with a flag (the same "two distinct real behaviors, two
    /// methods" shape `text_field_selected_text`/`cut_text_field_
    /// selection` already established). Seeds `selection_anchor` at the
    /// *current* `cursor` only if one isn't already active -- the
    /// identical `get_or_insert`-at-first-move pattern shift-arrow
    /// selection already uses (M15 Phase 3) -- then moves `cursor`,
    /// growing the real selection instead of repeatedly collapsing it
    /// the way `set_text_field_cursor` deliberately does for a plain
    /// click.
    pub fn extend_text_field_selection(&mut self, field: NodeId, offset: usize) -> bool {
        let before = self.caret_of(field);
        self.dirty = true;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return false;
        };
        if state.selection_anchor.is_none() {
            state.selection_anchor = Some(state.cursor);
        }
        state.cursor = Self::char_boundary(&state.content, offset);
        state.caret_upstream = None;
        state.goal_column = None;
        state.goal_x = None;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        true
    }

    /// M53 Phase 1 (§8, §10, §11.3): a real "Select All" (Ctrl+A).
    /// `selection_anchor` at the real start (`0`, always a char
    /// boundary), `cursor` at the real end (`content.len()`, likewise) --
    /// matching every real desktop text field's own Ctrl+A convention:
    /// the whole content becomes selected, cursor lands at the end, not
    /// the start. Returns whether `field` was actually a real
    /// `TextField` -- a no-op on any other kind or a stale/missing
    /// `NodeId`, the same real contract every sibling method here
    /// already has.
    pub fn select_all_text_field(&mut self, field: NodeId) -> bool {
        let before = self.caret_of(field);
        self.dirty = true;
        let Some(NodeKind::TextField(state)) = self.nodes.get_mut(field).map(|n| &mut n.kind)
        else {
            return false;
        };
        state.selection_anchor = Some(0);
        state.cursor = state.content.len();
        state.goal_column = None;
        state.goal_x = None;
        self.scroll_text_field_caret_into_view(field);
        self.note_caret(field, before);
        true
    }

    /// M32 Phase 6 (§4, §5, §8): a real press on a `Terminal`'s own
    /// cell grid -- sets both `selection_start`/`selection_end` to the
    /// same real `(row, col)`, the identical "a plain click collapses
    /// any active selection" real semantics `set_text_field_cursor`
    /// already established (a collapsed `start == end` is treated as
    /// "no real selection" by `terminal_selected_text` below, mirroring
    /// `text_field_selected_text`'s own `anchor == cursor -> None`).
    /// Whether this turns into a real drag-selection depends entirely
    /// on a genuine `PointerMoved` to a different cell following before
    /// release, the identical real shape `TextField`'s own drag-select
    /// already has. Returns whether `id` was actually a real `Terminal`
    /// -- a no-op on any other kind or a stale/missing `NodeId`.
    pub fn set_terminal_selection_start(&mut self, id: NodeId, row: u16, col: u16) -> bool {
        self.dirty = true;
        let Some(NodeKind::Terminal(state)) = self.nodes.get_mut(id).map(|n| &mut n.kind) else {
            return false;
        };
        state.selection_start = Some((row, col));
        state.selection_end = Some((row, col));
        true
    }

    /// `set_terminal_selection_start`'s own real drag-extend sibling --
    /// moves only `selection_end`, growing the real selection instead
    /// of collapsing it, the identical real split `extend_text_field_
    /// selection` already has from `set_text_field_cursor`.
    pub fn extend_terminal_selection(&mut self, id: NodeId, row: u16, col: u16) -> bool {
        self.dirty = true;
        let Some(NodeKind::Terminal(state)) = self.nodes.get_mut(id).map(|n| &mut n.kind) else {
            return false;
        };
        if state.selection_start.is_none() {
            state.selection_start = Some((row, col));
        }
        state.selection_end = Some((row, col));
        true
    }

    /// M32 Phase 6 (§4, §5, §8): a pure, real read of a `Terminal`'s
    /// own currently selected text -- `None` if `id` isn't a real,
    /// present `Terminal`, or its selection is empty/collapsed (`start
    /// == end`), the identical "not a real selection" definition
    /// `text_field_selected_text` already uses. Never touches a real OS
    /// clipboard itself (`engine-core` has no platform access at all,
    /// §4) -- this only ever answers "what text a real copy would
    /// grab." Real *linear* selection (reading order: row by row, left
    /// to right within each row), the same real default every terminal
    /// emulator uses, not a rectangular block-select. Each real row's
    /// own trailing whitespace is trimmed, joined by `"\n"` (a real
    /// fixed-width grid pads every row with blanks that were never
    /// really "selected" text).
    pub fn terminal_selected_text(&self, id: NodeId) -> Option<String> {
        let NodeKind::Terminal(state) = &self.nodes.get(id)?.kind else {
            return None;
        };
        let start = state.selection_start?;
        let end = state.selection_end?;
        if start == end {
            return None;
        }
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let (start_row, start_col) = start;
        let (end_row, end_col) = end;

        let mut lines = Vec::with_capacity(usize::from(end_row - start_row) + 1);
        for row in start_row..=end_row {
            let col_start = if row == start_row { start_col } else { 0 };
            let col_end = if row == end_row { end_col } else { state.cols };
            let line: String = (col_start..col_end)
                .map(|col| state.cell(row, col).ch)
                .collect();
            lines.push(line.trim_end().to_string());
        }
        Some(lines.join("\n"))
    }
}

/// 0.5.4 (#112, #152): the selection in static text. Each selected text node
/// holds its own range in `TextOptions::selection` (what paints and what a
/// screen reader reads); this is what ties them into one selection, which can
/// run from a point in one text to a point in another.
#[derive(Clone, Debug, Default)]
pub(super) struct StaticSelection {
    /// Where the selection started, and where its moving end is.
    anchor: Option<(NodeId, usize)>,
    focus: Option<(NodeId, usize)>,
    /// The moving end sits on the upstream side of its offset (a visual arrow key put it there
    /// at a run boundary); only while `focus` is still that very place.
    pub(super) focus_upstream: Option<(NodeId, usize)>,
    /// The nodes holding a range of it, in document order.
    nodes: Vec<NodeId>,
}

impl StaticSelection {
    /// Whether `id` is an end of the selection or holds a range of it.
    pub(super) fn involves(&self, id: NodeId) -> bool {
        self.nodes.contains(&id)
            || self.anchor.is_some_and(|(n, _)| n == id)
            || self.focus.is_some_and(|(n, _)| n == id)
    }
}

/// 0.5.4 (#112): selection in static text (`TextOptions::selectable`).
impl Tree {
    fn text_len(&self, id: NodeId) -> Option<usize> {
        match &self.nodes.get(id)?.kind {
            NodeKind::Text(state) => Some(state.content.len()),
            _ => None,
        }
    }

    /// Selectable, visible text nodes under `root` in document order, plus the
    /// `extra` nodes whatever their `selectable`.
    fn selectable_texts(&self, root: NodeId, extra: [NodeId; 2]) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            if !node.visible {
                continue;
            }
            if let NodeKind::Text(state) = &node.kind
                && (state.options.selectable || extra.contains(&id))
            {
                out.push(id);
            }
            stack.extend(node.children.iter().rev());
        }
        out
    }

    /// Selects `anchor..focus` (bytes, either order, clamped to character
    /// boundaries) in a text node, clearing any other selection first.
    /// `false`, changing nothing, if `id` isn't a text node.
    pub fn set_text_selection(&mut self, id: NodeId, anchor: usize, focus: usize) -> bool {
        self.select_across((id, anchor), (id, focus))
    }

    /// Selects from `anchor` to `focus`, each a text node and a byte offset
    /// (clamped to a character boundary). When they are in different nodes,
    /// every selectable text between them in document order is selected whole,
    /// and the two ends from their offset to the node's end, or its start to the
    /// offset. `false`, changing nothing, unless both are text nodes of one tree.
    pub fn select_across(&mut self, anchor: (NodeId, usize), focus: (NodeId, usize)) -> bool {
        let snap = |tree: &Self, (id, offset): (NodeId, usize)| match &tree.nodes.get(id)?.kind {
            NodeKind::Text(state) => Some((id, Self::char_boundary(&state.content, offset))),
            _ => None,
        };
        let (Some(anchor), Some(focus)) = (snap(self, anchor), snap(self, focus)) else {
            return false;
        };
        let root = self.root_of(anchor.0);
        if self.root_of(focus.0) != root {
            return false;
        }
        // A drag usually moves within the node it is already in: only that
        // node's range changes, so the walk to find the order is not needed.
        let ranges = match self.moved_focus_only(anchor, focus) {
            Some(ranges) => ranges,
            None => {
                let order = self.selectable_texts(root, [anchor.0, focus.0]);
                let position = |id: NodeId| order.iter().position(|n| *n == id);
                let (Some(ia), Some(ifo)) = (position(anchor.0), position(focus.0)) else {
                    return false;
                };
                let mut ranges: Vec<(NodeId, (usize, usize))> = Vec::new();
                if anchor.0 == focus.0 {
                    ranges.push((anchor.0, (anchor.1, focus.1)));
                } else {
                    let (first, last) = if ia < ifo {
                        (anchor, focus)
                    } else {
                        (focus, anchor)
                    };
                    for &id in &order[ia.min(ifo)..=ia.max(ifo)] {
                        let len = self.text_len(id).unwrap_or(0);
                        let range = if id == first.0 {
                            (first.1, len)
                        } else if id == last.0 {
                            (0, last.1)
                        } else {
                            (0, len)
                        };
                        ranges.push((id, range));
                    }
                }
                ranges
            }
        };
        let keep: std::collections::HashSet<NodeId> = ranges.iter().map(|(id, _)| *id).collect();
        // Write only the ranges that differ: a write through `get_mut` counts
        // the node as touched, so the unchanged ones stay quiet.
        let mut changed = false;
        let previous = std::mem::take(&mut self.static_selection.nodes);
        for id in previous.into_iter().filter(|id| !keep.contains(id)) {
            if let Some(NodeKind::Text(state)) = self.nodes.get_mut(id).map(|n| &mut n.kind) {
                state.options.selection = None;
                changed = true;
            }
        }
        for (id, range) in &ranges {
            let current = match self.nodes.get(*id).map(|n| &n.kind) {
                Some(NodeKind::Text(state)) => state.options.selection,
                _ => continue,
            };
            if current != Some(*range)
                && let Some(NodeKind::Text(state)) = self.nodes.get_mut(*id).map(|n| &mut n.kind)
            {
                state.options.selection = Some(*range);
                changed = true;
            }
        }
        self.static_selection = StaticSelection {
            anchor: Some(anchor),
            focus: Some(focus),
            focus_upstream: None,
            nodes: ranges.iter().map(|(id, _)| *id).collect(),
        };
        if changed {
            self.dirty = true;
        }
        true
    }

    /// The ranges after only the moving end changed within the node it was
    /// already in (same anchor, same focus node, same nodes selected): the
    /// previous ranges with that node's own range updated. `None` when anything
    /// else changed, so the caller works out the whole selection.
    fn moved_focus_only(
        &self,
        anchor: (NodeId, usize),
        focus: (NodeId, usize),
    ) -> Option<Vec<(NodeId, (usize, usize))>> {
        let StaticSelection {
            anchor: Some(old_anchor),
            focus: Some(old_focus),
            nodes,
            ..
        } = &self.static_selection
        else {
            return None;
        };
        if *old_anchor != anchor || old_focus.0 != focus.0 || nodes.is_empty() {
            return None;
        }
        let (&first, &last) = (nodes.first()?, nodes.last()?);
        let current = |id: NodeId| match &self.nodes.get(id)?.kind {
            NodeKind::Text(state) => state.options.selection,
            _ => None,
        };
        let len = self.text_len(focus.0)?;
        // The focus node's new range, from where it sits in the selection.
        let new = if nodes.len() == 1 {
            (anchor.1, focus.1)
        } else if focus.0 == last && anchor.0 == first {
            (0, focus.1)
        } else if focus.0 == first && anchor.0 == last {
            (focus.1, len)
        } else {
            return None;
        };
        nodes
            .iter()
            .map(|&id| {
                let range = if id == focus.0 { new } else { current(id)? };
                Some((id, range))
            })
            .collect()
    }

    /// Moves the focus end of the selection to `focus` in text node `id`,
    /// keeping its anchor (a drag), even if that is another text node; starts
    /// a selection at `focus` if there is none.
    pub fn extend_text_selection(&mut self, id: NodeId, focus: usize) -> bool {
        match self.static_selection.anchor {
            Some(anchor) if self.text_len(anchor.0).is_some() => {
                self.select_across(anchor, (id, focus))
            }
            _ => self.set_text_selection(id, focus, focus),
        }
    }

    /// Makes text node `id` the owner of the static selection if it has one,
    /// or releases it if it was the owner and has none: for code that sets
    /// `TextOptions::selection` directly on the node.
    pub fn adopt_text_selection(&mut self, id: NodeId) {
        let selection = match self.nodes.get(id).map(|n| &n.kind) {
            Some(NodeKind::Text(state)) => state.options.selection,
            _ => None,
        };
        match selection {
            Some((a, f)) => {
                // Sets exactly this node's range, clearing the rest.
                let previous = std::mem::take(&mut self.static_selection.nodes);
                for other in previous.into_iter().filter(|n| *n != id) {
                    if let Some(NodeKind::Text(state)) =
                        self.nodes.get_mut(other).map(|n| &mut n.kind)
                    {
                        state.options.selection = None;
                    }
                }
                self.static_selection = StaticSelection {
                    anchor: Some((id, a)),
                    focus: Some((id, f)),
                    focus_upstream: None,
                    nodes: vec![id],
                };
            }
            None if self.static_selection.nodes.contains(&id) => self.clear_text_selection(),
            None => {}
        }
    }

    /// Clears the selection in static text, wherever it is.
    pub fn clear_text_selection(&mut self) {
        let StaticSelection { nodes, .. } = std::mem::take(&mut self.static_selection);
        if nodes.is_empty() {
            return;
        }
        for id in nodes {
            if let Some(NodeKind::Text(state)) = self.nodes.get_mut(id).map(|n| &mut n.kind) {
                state.options.selection = None;
            }
        }
        self.dirty = true;
    }

    /// 0.5.4 (#131): the link at byte `offset` of text node `id` (the last
    /// span covering it that has one), if any.
    pub fn text_link_at(&self, id: NodeId, offset: usize) -> Option<&str> {
        let NodeKind::Text(state) = &self.nodes.get(id)?.kind else {
            return None;
        };
        state
            .options
            .spans
            .iter()
            .rev()
            .find(|s| s.link.is_some() && s.start <= offset && offset < s.end)
            .and_then(|s| s.link.as_deref())
    }

    /// 0.5.4 (#131): Ctrl+A in static text: selects all of the text node the
    /// selection started in. `false` if there is no selection.
    pub fn select_all_static_text(&mut self) -> bool {
        let Some((owner, _)) = self.static_selection.anchor else {
            return false;
        };
        let Some(len) = self.text_len(owner) else {
            return false;
        };
        self.set_text_selection(owner, 0, len)
    }

    /// The selection's anchor and its moving end: a text node and a byte offset
    /// each. `None` with no selection.
    pub fn static_selection_ends(&self) -> Option<((NodeId, usize), (NodeId, usize))> {
        Some((self.static_selection.anchor?, self.static_selection.focus?))
    }

    /// The selectable text before (`forward == false`) or after `id` in
    /// document order.
    fn adjacent_selectable_text(&self, id: NodeId, forward: bool) -> Option<NodeId> {
        let order = self.selectable_texts(self.root_of(id), [id, id]);
        let at = order.iter().position(|n| *n == id)?;
        if forward {
            order.get(at + 1).copied()
        } else {
            at.checked_sub(1).and_then(|i| order.get(i).copied())
        }
    }

    /// 0.5.4 (#131, #154): Shift+Left, Shift+Right, Shift+Home or Shift+End in
    /// static text (`by_word`: with Ctrl, Left and Right move a word): moves the
    /// selection's focus end, keeping its anchor. At the start or end of a text
    /// it goes on into the neighboring selectable text. `false` if there is no
    /// selection or the key is not one of these.
    pub fn extend_static_selection_by(&mut self, key: crate::Key, by_word: bool) -> bool {
        let (Some(anchor), Some((owner, focus))) =
            (self.static_selection.anchor, self.static_selection.focus)
        else {
            return false;
        };
        let Some(NodeKind::Text(state)) = self.nodes.get(owner).map(|n| &n.kind) else {
            return false;
        };
        let focus = Self::char_boundary(&state.content, focus);
        // The content box, for the question about the layout.
        let viewport = {
            let layout = self.layout(owner);
            let pad = layout.padding;
            (
                (layout.size.width - pad.left - pad.right).max(0.0),
                (layout.size.height - pad.top - pad.bottom).max(0.0),
            )
        };
        // New: in text with a right-to-left character Left and Right go by what is on screen,
        // asked of the layout the node paints (`RowQuery::Visual`, as for a text input). Text
        // with none keeps the byte moves below, and so does a layout that cannot answer.
        if matches!(key, crate::Key::ArrowLeft | crate::Key::ArrowRight)
            && state.content.chars().any(crate::node::may_be_rtl)
            && let Some(rows) = self.field_rows.as_mut()
        {
            let upstream = self.static_selection.focus_upstream == Some((owner, focus));
            let right = key == crate::Key::ArrowRight;
            if let Some(answer) = rows(
                RowSubject::Static {
                    node: owner,
                    text: state,
                    focus,
                    upstream,
                },
                viewport,
                RowQuery::Visual {
                    right,
                    word: by_word,
                    extend: true,
                },
            ) {
                let target = if answer.moved {
                    (owner, Self::char_boundary(&state.content, answer.offset))
                } else {
                    // The visual end of the text: on into the neighboring text by which logical
                    // end the focus is at (as the byte moves do), whatever the key's direction.
                    if focus == 0 {
                        match self.adjacent_selectable_text(owner, false) {
                            Some(prev) => (prev, self.text_len(prev).unwrap_or(0)),
                            None => (owner, focus),
                        }
                    } else if focus == state.content.len() {
                        match self.adjacent_selectable_text(owner, true) {
                            Some(next) => (next, 0),
                            None => (owner, focus),
                        }
                    } else {
                        (owner, focus)
                    }
                };
                // A press that goes nowhere leaves the selection, and the side, as they are.
                if target == (owner, focus) {
                    return true;
                }
                let done = self.select_across(anchor, target);
                if done {
                    self.static_selection.focus_upstream =
                        (answer.moved && answer.upstream).then_some(target);
                }
                return done;
            }
        }
        let content = &state.content;
        let target = match key {
            crate::Key::ArrowLeft if focus == 0 => {
                match self.adjacent_selectable_text(owner, false) {
                    Some(prev) => (prev, self.text_len(prev).unwrap_or(0)),
                    None => (owner, 0),
                }
            }
            crate::Key::ArrowRight if focus == content.len() => {
                match self.adjacent_selectable_text(owner, true) {
                    Some(next) => (next, 0),
                    None => (owner, focus),
                }
            }
            crate::Key::ArrowLeft if by_word => (owner, word_start_before(content, focus)),
            crate::Key::ArrowRight if by_word => (owner, word_start_after(content, focus)),
            crate::Key::ArrowLeft => (
                owner,
                content[..focus]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(i, _)| i),
            ),
            crate::Key::ArrowRight => (
                owner,
                content[focus..]
                    .chars()
                    .next()
                    .map_or(focus, |c| focus + c.len_utf8()),
            ),
            crate::Key::Home => (owner, 0),
            crate::Key::End => (owner, content.len()),
            _ => return false,
        };
        self.select_across(anchor, target)
    }

    /// [`extend_static_selection_by`](Self::extend_static_selection_by) by one
    /// character.
    pub fn extend_static_selection(&mut self, key: crate::Key) -> bool {
        self.extend_static_selection_by(key, false)
    }

    /// 0.5.4 (#154): where Shift+Up (`forward == false`) or Shift+Down goes when
    /// the text has no line to move to: the start or end of the text, and from
    /// there into the neighboring selectable text. `None` with no selection.
    pub fn static_selection_vertical_edge(&self, forward: bool) -> Option<(NodeId, usize)> {
        let (owner, focus) = self.static_selection.focus?;
        let len = self.text_len(owner)?;
        Some(match (forward, focus) {
            (false, 0) => match self.adjacent_selectable_text(owner, false) {
                Some(prev) => (prev, 0),
                None => (owner, 0),
            },
            (false, _) => (owner, 0),
            (true, f) if f >= len => match self.adjacent_selectable_text(owner, true) {
                Some(next) => (next, self.text_len(next).unwrap_or(0)),
                None => (owner, len),
            },
            (true, _) => (owner, len),
        })
    }

    /// The text a Copy of the static selection would take, the nodes' pieces
    /// joined by newlines: `None` for no selection or an empty one.
    pub fn static_selected_text(&self) -> Option<String> {
        let pieces: Vec<String> = self
            .static_selection
            .nodes
            .iter()
            .filter_map(|id| self.text_selected_text(*id))
            .collect();
        (!pieces.is_empty()).then(|| pieces.join("\n"))
    }

    /// The selected text of text node `id`, if any is selected.
    pub fn text_selected_text(&self, id: NodeId) -> Option<String> {
        let NodeKind::Text(state) = &self.nodes.get(id)?.kind else {
            return None;
        };
        let (a, b) = state.options.selection?;
        let (start, end) = (a.min(b), a.max(b));
        let start = Self::char_boundary(&state.content, start);
        let end = Self::char_boundary(&state.content, end);
        (start < end).then(|| state.content[start..end].to_string())
    }
}

/// A character's kind for word moves: letters and digits run together,
/// punctuation runs together, and whitespace is its own.
fn word_class(c: char) -> u8 {
    if c.is_alphanumeric() || c == '_' {
        0
    } else if c.is_whitespace() {
        1
    } else {
        2
    }
}

/// Ctrl+Right: past the rest of this word, then the whitespace after it, to
/// the start of the next (or the end of the text).
fn word_start_after(content: &str, from: usize) -> usize {
    let mut chars = content[from..].char_indices().peekable();
    let Some(&(_, first)) = chars.peek() else {
        return from;
    };
    let class = word_class(first);
    if class != 1 {
        while chars.next_if(|&(_, c)| word_class(c) == class).is_some() {}
    }
    while chars.next_if(|&(_, c)| word_class(c) == 1).is_some() {}
    chars.peek().map_or(content.len(), |&(i, _)| from + i)
}

/// Ctrl+Left: back over whitespace, then to the start of the word before it
/// (or the start of the text).
fn word_start_before(content: &str, from: usize) -> usize {
    let mut chars = content[..from].char_indices().rev().peekable();
    while chars.next_if(|&(_, c)| word_class(c) == 1).is_some() {}
    let Some(&(_, last)) = chars.peek() else {
        return 0;
    };
    let class = word_class(last);
    let mut start = 0;
    while let Some((i, _)) = chars.next_if(|&(_, c)| word_class(c) == class) {
        start = i;
    }
    start
}

/// Whitespace that is not a line break: what a word delete skips without leaving the line.
fn inline_space(c: char) -> bool {
    c != '\n' && word_class(c) == 1
}

/// Ctrl+Backspace: where the deletion from `from` back starts. At the start of a line, only the
/// line feed before it (the line joins the one above); otherwise the spaces right before the
/// caret and then the token before them -- a run of word characters or a run of other
/// punctuation -- never past the start of the line. Only spaces before the caret up to the line
/// start: those go. A token is a run of one `word_class`.
fn word_delete_start(content: &str, from: usize) -> usize {
    let before = &content[..from];
    if before.ends_with('\n') {
        return from - 1;
    }
    let mut chars = before.char_indices().rev().peekable();
    let mut start = from;
    while let Some((i, _)) = chars.next_if(|&(_, c)| inline_space(c)) {
        start = i;
    }
    let Some(&(_, last)) = chars.peek() else {
        return start;
    };
    if last == '\n' {
        return start;
    }
    let class = word_class(last);
    while let Some((i, _)) = chars.next_if(|&(_, c)| word_class(c) == class) {
        start = i;
    }
    start
}

/// Ctrl+Delete: where the deletion from `from` forward ends. At the end of a line (the next
/// character is a line feed): the line feed, the spaces that start the next line and its first
/// token, so one press never leaves a dangling join. Otherwise the spaces after the caret and
/// then the token after them, never past the end of the line; with only spaces left, those.
fn word_delete_end(content: &str, from: usize) -> usize {
    let rest = &content[from..];
    let mut chars = rest.char_indices().peekable();
    if chars.next_if(|&(_, c)| c == '\n').is_some() && chars.peek().is_none() {
        return from + 1;
    }
    while chars.next_if(|&(_, c)| inline_space(c)).is_some() {}
    if let Some(&(_, first)) = chars.peek()
        && first != '\n'
    {
        let class = word_class(first);
        while chars.next_if(|&(_, c)| word_class(c) == class).is_some() {}
    }
    chars.peek().map_or(content.len(), |&(i, _)| from + i)
}

/// #288: the kind of a character for a double click: a word character (letters, digits, the
/// underscore: Unicode ones too), a space, or any other ("special").
fn click_class(c: char) -> u8 {
    word_class(c)
}

/// #288: what a double or triple click selects, see `Tree::select_text_field_unit`. A click past the
/// end of the row's text counts as on its last character; an empty row selects nothing.
pub(crate) fn unit_range(
    content: &str,
    character: usize,
    row_start: usize,
    row_end: usize,
    triple: bool,
) -> (usize, usize) {
    let row_end = row_end.min(content.len());
    let row_start = row_start.min(row_end);
    let row = &content[row_start..row_end];
    let Some(last) = row.char_indices().next_back() else {
        return (row_start, row_start);
    };
    let at = character.clamp(row_start, row_end);
    // The character at `at` is under the pointer; at the row's end it is the last one.
    let pivot = if at >= row_end {
        row_start + last.0
    } else {
        at
    };
    let pivot = (0..=pivot)
        .rev()
        .find(|i| content.is_char_boundary(*i) && *i >= row_start)
        .unwrap_or(row_start);
    let Some(under) = content[pivot..row_end].chars().next() else {
        return (row_start, row_start);
    };
    let class = click_class(under);
    // A triple click takes every character that is not a space; on a space, the run of spaces.
    let same = |c: char| {
        if triple && class != 1 {
            click_class(c) != 1
        } else {
            click_class(c) == class
        }
    };
    let mut start = pivot;
    for (i, c) in content[row_start..pivot].char_indices().rev() {
        if !same(c) {
            break;
        }
        start = row_start + i;
    }
    let mut end = pivot + under.len_utf8();
    for (i, c) in content[end..row_end].char_indices() {
        if !same(c) {
            end += i;
            return (start, end);
        }
    }
    (start, row_end)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_double_click_takes_a_word_a_triple_click_the_string_between_spaces() {
        let text = "well-known stuff";
        assert_eq!(unit_range(text, 1, 0, text.len(), false), (0, 4), "well");
        assert_eq!(
            unit_range(text, 4, 0, text.len(), false),
            (4, 5),
            "the hyphen"
        );
        assert_eq!(unit_range(text, 6, 0, text.len(), false), (5, 10), "known");
        assert_eq!(
            unit_range(text, 1, 0, text.len(), true),
            (0, 10),
            "well-known"
        );
        assert_eq!(unit_range(text, 12, 0, text.len(), true), (11, 16), "stuff");
        assert_eq!(
            unit_range(text, 10, 0, text.len(), true),
            (10, 11),
            "the space"
        );
    }

    #[test]
    fn a_click_selection_stays_inside_its_row_and_a_click_past_the_end_is_on_the_last_character() {
        let text = "aaaa bbbb cccc";
        assert_eq!(unit_range(text, 7, 5, 9, true), (5, 9), "the row is bbbb");
        assert_eq!(
            unit_range(text, 12, 5, 9, false),
            (5, 9),
            "past the row: its last word"
        );
        assert_eq!(unit_range("", 0, 0, 0, false), (0, 0));
        assert_eq!(
            unit_range("foo_bar2 x", 2, 0, 10, false),
            (0, 8),
            "underscore and digits"
        );
        assert_eq!(
            unit_range("na\u{ef}ve+x", 1, 0, 8, false),
            (0, 6),
            "Unicode letters"
        );
    }

    #[test]
    fn overwrite_takes_characters_after_the_caret_but_not_a_line_break() {
        let mut state = TextFieldState::new("ab\ncd", "Roboto", 400.0, 14.0);
        state.cursor = 1;
        assert_eq!(Tree::take_overwritten(&mut state, 5).0, "b");
        assert_eq!(state.content, "a\ncd");
        state.cursor = 2;
        assert_eq!(Tree::take_overwritten(&mut state, 1).0, "c");
        state.cursor = state.content.len();
        assert_eq!(Tree::take_overwritten(&mut state, 3).0, "");
        let mut wide = TextFieldState::new("\u{e9}\u{1f600}x", "Roboto", 400.0, 14.0);
        wide.cursor = 0;
        assert_eq!(
            Tree::take_overwritten(&mut wide, 2).0,
            "\u{e9}\u{1f600}",
            "by character"
        );
    }

    #[test]
    fn ctrl_backspace_deletes_the_spaces_and_the_token_before_the_caret_inside_a_line() {
        let back = |text: &str, at: usize| word_delete_start(text, at);
        assert_eq!(back("hello world", 11), 6, "mid-text, after a word");
        assert_eq!(back("hello wor", 9), 6);
        assert_eq!(back("hello world", 8), 6, "inside a word");
        assert_eq!(
            back("hello world", 6),
            0,
            "after a space: the space and the word"
        );
        assert_eq!(
            back("hello   world", 8),
            0,
            "a run of spaces and the word before"
        );
        assert_eq!(back("a === b", 5), 2, "a run of punctuation is one token");
        assert_eq!(back("a === b", 6), 2, "spaces, then the punctuation run");
        assert_eq!(
            back("foo_bar9", 8),
            0,
            "underscore and digits are word characters"
        );
        assert_eq!(back("foo.bar", 4), 3, "punctuation before a word");
        assert_eq!(back("foo.bar", 3), 0);
        assert_eq!(back("x", 0), 0);
        assert_eq!(back("", 0), 0);
        // Multibyte: by character, on boundaries.
        let text = "na\u{ef}ve \u{4f60}\u{597d}";
        assert_eq!(
            back(text, text.len()),
            7,
            "two three-byte letters, one word"
        );
        assert_eq!(
            back("\u{1f600}\u{1f600}", 8),
            0,
            "emoji are one punctuation run"
        );
    }

    #[test]
    fn ctrl_backspace_at_a_line_start_deletes_only_the_line_feed_and_never_crosses_one() {
        let back = |text: &str, at: usize| word_delete_start(text, at);
        assert_eq!(back("foo\nbar", 4), 3, "the line feed only");
        assert_eq!(back("foo bar\n", 8), 7);
        assert_eq!(back("foo\n\nbar", 5), 4, "an empty line goes alone");
        assert_eq!(
            back("foo\n  bar", 6),
            4,
            "spaces to the line start, not the line feed"
        );
        assert_eq!(
            back("foo\n  bar", 9),
            6,
            "the word, not past the spaces before it"
        );
        assert_eq!(back("foo\nbar", 7), 4, "the word on its own line");
        assert_eq!(back("foo  \n  ", 8), 6, "only spaces up to the line start");
    }

    #[test]
    fn ctrl_delete_deletes_the_spaces_and_the_token_after_the_caret_inside_a_line() {
        let fwd = |text: &str, at: usize| word_delete_end(text, at);
        assert_eq!(fwd("hello world", 0), 5, "the word, not the space after it");
        assert_eq!(fwd("hello world", 2), 5, "inside a word: the rest of it");
        assert_eq!(fwd("hello world", 5), 11, "the space and the next word");
        assert_eq!(fwd("hello   world foo", 5), 13);
        assert_eq!(fwd("a === b", 1), 5, "spaces, then the punctuation run");
        assert_eq!(fwd("a === b", 2), 5);
        assert_eq!(fwd("foo.bar", 3), 4);
        assert_eq!(fwd("foo   ", 3), 6, "only spaces left: they go");
        assert_eq!(fwd("foo", 3), 3, "at the end: nothing");
        assert_eq!(fwd("", 0), 0);
        let text = "\u{4f60}\u{597d} na\u{ef}ve";
        assert_eq!(fwd(text, 0), 6);
        assert_eq!(fwd(text, 6), text.len());
        assert_eq!(fwd("foo  \nbar", 3), 5, "stops at the line end");
    }

    #[test]
    fn ctrl_delete_at_a_line_end_takes_the_line_feed_the_next_lines_spaces_and_its_first_token() {
        let fwd = |text: &str, at: usize| word_delete_end(text, at);
        assert_eq!(
            fwd("foo\nbar baz", 3),
            7,
            "the line feed and the first token"
        );
        assert_eq!(
            fwd("foo\n    bar baz", 3),
            11,
            "the next line's indentation too"
        );
        assert_eq!(
            fwd("foo\n\nbar", 3),
            4,
            "an empty next line: only the line feed"
        );
        assert_eq!(
            fwd("foo\n  \nbar", 3),
            6,
            "a blank next line: its spaces, not its line feed"
        );
        assert_eq!(fwd("foo\n", 3), 4, "a last empty line");
        assert_eq!(fwd("foo\n== x", 3), 6, "a punctuation run is the token");
        assert_eq!(fwd("foo\nbar\nbaz", 3), 7);
    }
}
