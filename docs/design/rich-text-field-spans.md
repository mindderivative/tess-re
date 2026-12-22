# Rich text in a text input: the design (UI-11, tess-ui's request list)

**Status: proposed (spec only; nothing built).** Source: tess-ui's UI-11 report (a rich-text editor
on top of `text_input`), checked against `origin/main`. This page records what the engine already
has, what is missing, and the order to build the missing parts. Each step that changes the public
API gets its own implementation PR after this one.

## What exists on main

* `style_spans` on `text_input` (`color`, `weight`, `italic`, `underline`, `underline_style`,
  `underline_color`, `strikethrough`, `font_features`, `font_variations`), and spans, folds and
  `syntax_spans` move with every edit the engine makes (`TextFieldState::splice`, `shifted`;
  tests: `tests/test_text_input_ranges_real_keys.py`, `tests/test_text_input_edit.py`).
* `node.edit(edits, selection, group)`: atomic range edits from code, one undo step, spans move as
  for typing. `node.undo()`/`redo()`, Ctrl+Z, `history=True`.
* `before_input` (cancelable; `start`, `end`, `text`, `origin`, `selection`) says what an edit is
  about to replace; `caret_move` carries `inserted`.
* Geometry: `caret_rect`, `text_rects(start, end)`, `line_rect(line)`.
* `text` nodes already take `font_size`, `font_family` and `link` in `spans`, and a click on a link
  span fires `link` (`crates/engine-py/src/text_interaction.rs`, `link_under`).
* AccessKit: a `text_input` exposes one `TextRun` per shaped row with the caret and selection
  (`docs/design/text-input-access.md`); link nodes are made for `text` only.

Some of these are newer than the 0.6.17 tag (span shifting, `edit`, `undo`, `before_input`): an app
pinned to that release does not have them.

## The request list, checked

| # | Request | Status on main | Evidence |
|---|---------|----------------|----------|
| 1 | Spans move with edits | exists (unreleased) | `splice`, `shifted`; `test_a_real_key_moves_the_ranges_with_the_edit`, `test_folds_and_spans_move_as_for_typing` |
| 2 | Edit event with the removed range | partial | `before_input` has `start`, `end`, `text`, `origin`; `change` and `caret_move` do not (only `inserted`) |
| 3 | Typing attributes at the caret | missing | no property or event |
| 4 | Offset at a point; link events in a field | missing | no `offset_at`; `FieldSpan` has no `link`; the `link` event is wired for `text` only |
| 5 | Per-line paragraph styles | missing | `text_align`, `line_height`, `tab_width` are whole-field; `line_fills` is paint only |
| 6 | Rich clipboard flavor | app side | `app.clipboard.write` takes any MIME; the field's own copy and paste are plain text |
| 7 | One-step range replacement, undo | exists (unreleased) | `node.edit(...)`, `test_the_whole_call_is_one_undo_step_restoring_the_selection` |
| 8 | AccessKit attributes for styled runs | missing | runs carry text, positions, direction only: no bold, italic, size, link |
| + | `font_size`, `font_family`, `link` in `style_spans` | missing | the parser refuses them; `FieldSpan` has no such fields |

The addendum matters most: headings need `font_size`, and links need `link`. The shaper already
supports both (`TextSpan.font_size`, `TextSpan.link`, a larger size makes its line taller);
`field_text_spans` builds each field span with `..TextSpan::default()`, so the two are dropped
there.

## Step 1: `font_size` and `font_family` in `style_spans`

`style_spans` styles accept `font_size` (pixels, a finite number above 0, as for `text` spans) and
`font_family` (a family name). `FieldSpan` gains both; `field_text_spans` passes them on;
`hash_style_shapes` includes them, because they change the width of the text. Rows grow with the
largest size on them (as for `text`), so `line_rect`, `text_rects` and `caret_rect` follow the
shaped rows. Spans move with edits like every other style. An invalid value raises `ValueError`
naming it, like the other keys.

Tests: parser (accepts, refuses 0, negative, NaN, a non-str family), shaping (a larger span makes
its row taller and the text wider; `line_rect` and `caret_rect` agree), spans shift on typing,
`get("style_spans")` reads them back.

## Step 2: `link` in `style_spans`

`FieldSpan` gains `link: Option<String>`. A `link` span adds no styling (as for `text`). A click
without a drag on a link span fires `link` with `href` on the `text_input`, and does not change what
the click otherwise does (the caret goes where it was clicked, so the text stays editable). A
selection drag across a link does not click it; a press taken from the pointer does not click it
(the rules of `text_interaction.rs` for `text`). The pointer shows the link cursor over a link.
Keyboard activation is the app's (it knows the caret offset). AccessKit: a text input with link
spans gets link nodes like a `text` node.

Open decision, owner or Orchestrator: whether a plain click in an editable field should activate a
link, or only a click with Ctrl held (the convention in word processors). Proposal: a plain click
fires `link` only when the field is `read_only`; when editable, only Ctrl+click does. The app can
also read the offset (step 3) and decide.

## Step 3: `offset_at(x, y)`

`node.offset_at(x, y)` on a `text_input`: the byte offset of the character boundary nearest the
point (node coordinates, the same as `caret_rect`), through the same hit test a click uses, so folds
and wrapped rows agree. `None` if there is no layout yet. Read only, no event.

## Not planned in this series

* Typing attributes (3), per-line paragraph styles (5), the rich clipboard flavor (6) and AccessKit
  text attributes (8) each need their own design; they come after the steps above, in that order of
  value. Typing attributes can be emulated by an app with `before_input` plus `edit` today.
* An event carrying the removed text (2): the app has `before_input` and the text as it was. Adding
  `start`/`end` to `change` is small and can follow if the emulation proves awkward.

## Order

1. Step 1 (small, no new behavior beyond the parser and the shaper input).
2. Step 2 (medium: events, cursor, access).
3. Step 3 (small).
