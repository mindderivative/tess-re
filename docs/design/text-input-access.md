# Text inputs and the screen reader: the design (TRE-7)

**Status: built (TRE-7 PR b), with the Orca transcripts (PR c) in the manual `kwin-orca.yml` lane. Orca speaks the caret
steps, a selection made with the keyboard or the pointer, and the caret and selection of a right-to-left field; it does
not announce a selection made by code, so for that step the lane asserts the AT-SPI events. Not covered: input method
composition (the CI image has no input method) and a listening pass on a real desktop.** No public API changes: no new property, event or Python name. A screen reader
gets more from a `text_input` than it does today. Source: the TRE-7 verification of 2026-12-22 (a real Orca on
a headless KWin, the `kwin-orca.yml` lane).

## What exists today

A `text_input` reaches AccessKit as a node with the role `TextInput` (`MultilineTextInput`, `SearchInput`) and a
**value** (its `content`), with a label, a description and the `Focus` action (`collect_access_nodes`,
`engine-core/src/tree/access.rs`). It has **no text runs**: no child node holds its text, its lines or its
character positions, and it carries no text selection. Only a `text` node that is `selectable`, has a selection or
has a `link` gets runs (`text_access`, "Text, selection and links" in the accessibility guide).

AccessKit's consumer offers the text interface only for a node that has runs: `supports_text_ranges()` is
`(is_text_input() || Label | Document | Terminal) && text_runs().next().is_some()`
(`accesskit_consumer` 0.39, `text.rs`). The vendored AT-SPI adapter builds on that:

* `Interface::Text` and `Interface::EditableText` are registered only when `supports_text_ranges()` holds
  (`third_party/accesskit_atspi_common/src/node.rs`, `supports_text`, `supports_editable_text`).
* `emit_text_selection_change` returns at once for a node without it (`adapter.rs`), so `object:text-caret-moved`
  and `object:text-selection-changed` are never sent for a text field.

So, **inferred from that code and not yet seen on a bus**: a tre text field has no AT-SPI `Text` interface. A
screen reader cannot ask it for `GetText`, `GetCaretOffset`, `GetCharacterExtents`, `GetOffsetAtPoint` or
`GetSelection`, is never told that the caret moved, and cannot move the caret (`SetCaretOffset`, `SetSelection`,
the `SetTextSelection` action). The first live test of the plan below turns the inference into a fact before
anything is built.

Why it matters: Orca follows the caret and echoes what is typed, what is deleted and what the caret passes over,
through exactly those events and calls. The manual `kwin-orca.yml` run recorded that Orca spoke no typed
character of a plain text input either (the session-lock guide calls its password check "weak evidence" for
that reason). A text field that a screen reader user cannot edit with feedback is the largest accessibility gap
left on Linux. It also means the `text_direction` and character positions of #430 reach a screen reader for
static text and for nothing a user types into.

## Behavior

A visible, non-obscured text field is exposed as a text container, built like a selectable `text` node:

* **Runs.** One `TextRun` per shaped line of the field (the same `AccessLine`s as a `text` node: byte range,
  box, per-character left edge and advance, the right-to-left stretches of #430), over `content` as the user typed
  it. Text hidden by a fold has no characters; a whitespace marker or a password bullet is a drawing, not
  content, so neither is in a run. A single-line field has one run per row it is shaped on, a multiline one a run
  per wrapped line. Characters scrolled out of the box keep their positions (outside the field's own bounds), as
  AccessKit allows.
* **Selection.** The field's selection is the text selection: anchor and focus are the field's selection start
  and caret, as a (run, character index) pair, rebuilt with every accessibility update. A caret with no selection
  is a degenerate selection, which is how AT-SPI says "caret at offset n". The IME composition (pre-edit text) is
  not in the runs and the caret is where the composition starts.
* **Setting it.** `SetTextSelection` from the reader selects or places the caret in the field, as a click would,
  through `set_text_selection_from_access` (extended to a field's runs). A read-only field accepts it too; it
  changes nothing but the selection. No other editing action is offered (see Out of scope).
* **Keeps working.** The `value` stays, so a reader or a test that reads the value keeps reading it. The role,
  label, description, `Focus` action, `invalid`, `required` and the like are unchanged.
* **Obscured fields.** Unchanged: the role `PasswordInput`, no value, no length, no runs, so no text interface and
  no caret offset (a caret offset is a length). Silence for a password stays a CI check.
* **Large text (decided).** A field of more than 5000 shaped lines is exposed as today (value only, no runs), with
  a truncation note, so an editor with a very long file cannot make every update build a tree that large and a
  reader is told the text is not fully exposed. The cap is 5000; the live test with a 100000-line field checks
  the cost.
* **Which fields (decided).** Every visible, non-obscured field, focused or not, because a screen reader reads
  fields it has no focus on (flat review, browse). The runs are built lazily, on the first AT-SPI access to the
  field, and cached until its text, layout or placement changes, so an application with no screen reader connected
  pays nothing.

**Cost.** The runs use the shaped layout the field already memoizes for hit tests and the caret (#401), and
are made again only when the field's layout, placement or text changed, the rule `text` nodes follow (#153). A
caret move changes only the selection of the container, not its runs. A field that is not visible, is
`a11y_hidden` or has `visible=False` makes none.

**Events.** AccessKit's adapter derives them: `object:text-caret-moved` (with the offset in characters) and
`object:text-selection-changed` when the selection of the focused field changes; `object:text-changed:insert` and
`:delete` come from the change of the runs' text, when the vendored adapter sends them (to be checked by the
test, not assumed).

## Out of scope

* **Editing from the reader** (`EditableText.InsertText`, `DeleteText`, `SetTextContents`, the `ReplaceSelectedText`
  and `SetValue` actions). A reader's own typing goes through the keyboard like anyone's. A voice-control or
  switch user who needs it is a separate request, with its own rules for `read_only`, `max_length` and `obscured`.
* **Style attributes** (`GetAttributes`, `GetDefaultAttributes`: font, color, spelling). Only the text direction
  of #430 is set.
* **A terminal** (`Role::Terminal` has its own cell grid). Nothing here changes it.
* **Windows and macOS.** Not built, not claimed (owner rule of 2026-12-02); the runs are platform independent, as
  the `text` node's are.

## Plan, in order (each is one PR; the first is tests only)

1. **A bus test of the text interface, for what exists** (`tests/test_atspi_text_live.py`, in the required
   `live-sway` job, on the private bus of `tests/atspi_env.py`): for a selectable `text` node, with an Arabic or
   Hebrew line, `GetText`, `GetCharacterCount`, `GetCharacterExtents` (extents run right to left for the
   right-to-left stretch), `GetOffsetAtPoint`, `GetSelection`, `SetSelection`, and `text-selection-changed` after a
   `SetSelection`. For a `text_input`: a **strict `xfail`** that the node has the `Text` interface, so today's
   behavior is pinned as a fact (the way #404 pinned `expanded` and `level`). Changes no source; proves the gap.
2. **The engine change**: runs and selection for a text field, as above, with Rust unit tests in `engine-core`
   (a field's runs, selection offsets with multi-byte characters, a password field has none, a long field has
   none) and in `engine-render` (a field's `AccessLine`s from its cached layout). It flips the xfails of 1 and adds
   `text-caret-moved` on a typed character and on Left and Right, `text-selection-changed` on Shift+Right,
   `SetCaretOffset` placing the caret, a right-to-left field's extents, and the 100000-line field. The
   accessibility guide moves the sentence "it has not been tried with Orca" to what was and was not tried.
3. **Orca transcripts** for a text field (the character under the caret on Left and Right, the typed-character
   echo, the selection) as new steps of the manual `kwin-orca.yml` lane. Evidence, not a gate. The owner's listening
   pass on a real desktop stays the only judge of how it sounds.

CI proves 1 and 2 (the `live-sway` job and the Rust job); 3 only by a manual dispatch.

## Decisions

* The 5000-line cap stays, with a truncation note past it (owner and Orchestrator, 2026-12-22).
* Runs are built for unfocused fields too, lazily and cached (same date).
