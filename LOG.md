# LOG — Branch `0.5.x`: custom windowing to 0.5.8

## Status

**`anchor_align` and a logical `layer_align` (branch `feat/anchor-align`; PR A of `docs/design/text-direction-align.md`):** an anchored node (`anchor=`) takes `anchor_align` (`"start"` default, `"center"`, `"end"`, and the physical `"left"`, `"right"`), placed in the same layout pass as its anchor, so tess-ui's hand shift and 16 ms re-check go away. `layer_align` and `show_layer(align=)` take the same names and are now logical: below or above an anchor that resolves to `"rtl"`, `"start"` is its right edge (it was the left edge; `"left"` is the old behavior); beside an anchor the aligned axis is vertical and no direction moves it; a point placement ignores it; `"ltr"` is unchanged. `Align` gained `Left` and `Right`, `Anchored` a field `align`, `Placement::origin_aligned` a `rtl` argument. Tests: `overlay.rs` and `engine-core/tests/anchored.rs` (Rust), `tests/test_anchor_align.py`. Written without a local build or test run (owner rule): CI proves it. Not verified: tess-ui's strict expected-failure test for A (its repository is not visible to the bot); it flips in tess-ui's own PR.

**A design for text direction and alignment (branch `feat/text-direction-spec`; the tess-ui engine bundle; spec only):** `docs/design/text-direction-align.md`. Four tess-ui requests checked against `main` by reading (nothing run): (A) an anchored node has no `align` and `layer_align` is physical: confirmed; proposal `anchor_align` plus a logical `layer_align` (left and right for the physical edges). (B) a non-wrapping RTL `text_input` with Hebrew sits at the left edge: confirmed (`aligned_field` shifts only text with no strong character); wrapping inputs are fine. (C) a base direction for text: confirmed for text with a strong letter (neutral text is already handled, PR 453); proposal an inherited `text_direction` (`auto` default, `node`, `ltr`, `rtl`), alignment-only first, a vendored `parley` patch for a forced order later; the default is the one open decision for the owner. (D) 4 dp offset with a number between Hebrew words: not reproduced by reading, cause unknown; the plan starts with a measurement. Split into four implementation PRs, test plan with the strict xfail flips of tess-ui PRs 571 and 572 as CI proof. No code changed.

**Orca transcript steps for a text input's caret and selection and for announce (branch `feat/orca-transcripts`; TRE-7, PR c):** the manual `kwin-orca.yml` lane gained a `Notes` text input (`hello world`) and an `Announce` button in `tests/kwin_orca_app.py` and `text_cases()` in `tests/kwin_orca_ci.py`: Tab to Notes, Home, Right, Right (Orca must speak a character or the line), F5 (the app selects `hello`; Orca must say `hello` and `selected`), Tab to Announce and Return (`Window.announce("Saved all")` must be spoken). A group alternative that starts with `=` must be a whole utterance. Also the stale "sway 1.10 and later" docstring of `tests/test_toplevel_capture_live.py` (the sway shards are on the 26.04 image, sway 1.11). Written blind until the lane is dispatched; evidence, not a gate.

**A text input is read by character: runs, caret and selection reach AT-SPI (branch `feat/atspi-text-input`; TRE-7, PR b of `docs/design/text-input-access.md`):** a visible text input that is not a password field is an AccessKit text container: one `TextRun` per shaped row (`TextRenderer::field_access_lines`, over the layout the field already memoizes, kept until the text, layout or place changes; what is shown is mapped back to `content`: a tab is one character as wide as drawn, a folded character has no width, right-to-left stretches are marked), its caret and selection are the text selection, an empty input has one empty run, and `SetTextSelection` from a reader places the caret or selects through `Tree::set_text_field_selection`. So the vendored AT-SPI adapter now registers `Text` and `EditableText` for it and sends `text-caret-moved` and `text-selection-changed`. More than `FIELD_ACCESS_LINE_CAP` (5000) shaped rows: value only, with `LONG_TEXT_NOTE` in the description (`Tree::set_text_access_cut`). Obscured and secret inputs unchanged. Tests: `engine-render/tests/field_access_lines.rs` (14, run locally: 14 passed), the live-sway `tests/test_atspi_text_live.py` (the strict xfail of PR a is gone; text, extents, offset at point, caret and selection set from the bus, an empty and a password field, and `TextCaretMoved`/`TextSelectionChanged` when the app moves the caret). Not verified: the live-sway job result (CI), Orca, the IME composition (not in the runs).

**Docs: the window list is verified on sway 1.11, window capture is not (branch `fix/toplevel-docs-verified`; docs only):** read from PR 488's green CI run (image `tess-ci:26.04`, 2026-12-22; sway 1.11 = Ubuntu 1.11-3 with wlroots 0.19.2, found by running `sway --version` in the image, the logs do not print it): `test_the_window_list_on_a_private_sway[sway]` PASSED with no skip, so the window list host thread is **verified on a real compositor**. `test_a_window_is_captured_on_a_private_sway[sway]` SKIPPED ("this sway lacks the window-capture protocols"): sway 1.11 offers `ext_image_copy_capture_manager_v1` v1 and only `ext_output_image_capture_source_manager_v1`, no `ext_foreign_toplevel_image_capture_source_manager_v1`, so window capture is **still unproven on a real compositor** and needs one with the toplevel source (a sway newer than 1.11, release unchecked; KWin 6.7 has none). The earlier statements that sway 1.11 has what capture needs (the spec's registry table, the live-lane note) were wrong and are corrected in `docs/design/toplevel-capture.md` and `docs/guide/window-list.md`; the spec now says where the live capture test's skip reasons come from. The comment in `tests/test_toplevel_capture_live.py` (sway 1.10 and later) is not changed here (docs only).

**The sway live shards run on the 26.04 CI image (branch `fix/ci-sway-shards-2604`; CI only):** `live-sway` in `ci.yml` uses `localhost/tess-ci:26.04` (sway 1.11, libwayland 1.24, wlroots 0.19) with its own cache dirs `live-N-2604`; the window-list and capture protocols are there, so those live tests can take the full path. The v5 layer-shell tests stay skipped (they need sway 1.12). Everything else (Rust, clippy, MSRV, docs, Python extension) stays on 24.04: on 26.04 the Rust tests crash in lavapipe (SIGSEGV in `engine-render` tests, a different test each run, also with `LP_NUM_THREADS` set), so Rust is not run there. The shards build their own extension (`maturin develop`) and use no artifact of the Rust job. The libwayland 1.24 trace format is read by the tests since #482.

**An AT-SPI text-interface bus test, and the text-input decisions (branch `feat/atspi-text-live`; TRE-7, PR a of the plan in `docs/design/text-input-access.md`):** `tests/test_atspi_text_live.py` (live sway, private bus) reads a selectable `text` node through `GetText`, `CharacterCount`, `GetCharacterExtents`, `GetOffsetAtPoint`, `SetSelection` and `GetSelection`, for Latin text and for a Hebrew word inside Latin text (extents run right to left in the word; positions are compared with each other, never with a screen position), and pins the gap of a `text_input` (no `Text` interface) as a strict `xfail` that the engine change must flip. `tests/atspi_env.py` gained the `Text` helpers. The spec records the decisions: the 5000-line cap stays with a truncation note, and runs are built for unfocused fields too, lazily on the first AT-SPI access and cached until the text changes. Written blind: no sway, KWin or test run locally (owner rule); the live-sway job proves it.

**A design for text inputs and the screen reader (branch `feat/atspi-text-live`; TRE-7; spec only):** `docs/design/text-input-access.md`. A `text_input` is an AccessKit text input with a value and no text runs, so `accesskit_consumer`'s `supports_text_ranges()` is false for it and the vendored AT-SPI adapter registers no `Text` or `EditableText` interface and sends no caret or selection event for it (read from the code, inferred, not yet seen on a bus; consistent with the `kwin-orca.yml` run, where Orca echoed no typed character of a plain field either). The design gives a visible, non-obscured field one run per shaped line (the `text` node's `AccessLine`s and #430's right-to-left runs), its selection as the text selection and `SetTextSelection` from the reader, with no new public API; a password field stays as it is; more than 5000 shaped lines stays value only. Plan: a bus test of what exists plus a strict xfail for the field (tests only), the engine change that flips it, then Orca transcript steps. No code changed; nothing run.

**Undo and redo for a text input (branch `feat/edit-history`; edit-history design, part 1):** `history=True` (default `False`: nothing recorded, no key bound) gives a `text_input` an undo and redo history of the engine's own edits. `TextFieldState::splice` records each edit (`start`, removed and inserted text) into the open transaction; `Tree::dispatch` brackets each event as one action (`history_begin`/`history_end`: the selection before the key and after it, and the dispatch's `now`), and cut does the same. An edit joins the open transaction only if the kind matches and merges (typing, Backspace, Delete; paste, cut and programmatic edits never join), whitespace typing matches (a typed space, Tab or Enter is a step of its own, a run of it is one, and the word after starts another), the selection before it is the selection the transaction ended with (a key, the pointer or `set(selection=...)` since splits it), and under 400 ms passed by the engine clock; an undo or redo closes the transaction. Undo applies the inverse splices newest first through `splice` (so folds and spans shift as for any edit) and restores the selection from before; redo re-applies them and restores the selection from after; both clamp to the text and character boundaries, record nothing, and a new edit empties redo. At most 1000 transactions and 4 MiB of recorded text, the oldest dropped. Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y are bound in `dispatch::shortcuts` (the `ControlChar` letters, with the held Shift) on a focused input with a history (a focused terminal still takes them first); `node.undo()`/`redo()` (bool), `get('can_undo')`/`get('can_redo')` and `clear_history()` use the same path and fire `change` with the text before and after, and `caret_move`, but no `input`. `set(text=...)` with a different text clears the history, the same text keeps it (a two-way binding sets it after every keystroke); `set(history=False)` drops it. A refused overwrite-mode edit leaves no transaction. Tests: `history.rs` (pure rules), `engine-core` `tree/tests.rs` (real key path), `tests/test_text_input_history.py` (CI).

**A workflow lint in its own file (branch `ci/lint-workflows`):** an invalid workflow produces no jobs on Forgejo, so no check inside `ci.yml` can report a broken `ci.yml`. `.forgejo/workflows/lint-workflows.yml` (job "Workflow files are valid YAML", on pull requests and pushes to main, no path filters, a few seconds) runs `tools/check_workflows.py` over `.forgejo/workflows` and `.github/workflows`: valid YAML, a `jobs` mapping, `runs-on` on every job, every `needs` naming a job, every step with `run` or `uses`.

**CI cannot hide a failure behind a pipe (branch `ci/pipefail`; audit after tess-ui's false green):** the Forgejo steps run `bash -eo pipefail` (they had `bash -e`), and the sway shard step puts its file list in a variable first and stops if it is empty or its command failed (a failure inside `$(...)` was lost and pytest would run with no file arguments). Audit of `.forgejo/workflows/*.yml` and `.github/workflows/*.yml`: no step pipes a test, lint or build command; the only `continue-on-error` is the informational frame-time benchmark; no `|| true`; no path filters on the CI triggers; `tools/sway_live.sh` returns its command's exit status.

**Ctrl+Backspace and Ctrl+Delete delete a code token (branch `feat/word-delete-guide`; the owner's Code Editor standards, section 4):** the word delete is now token based and line aware. A token is a run of one `word_class` (word characters, spaces, other punctuation such as `===`). Ctrl+Backspace at the start of a line deletes only the line feed (the word before it stays); otherwise it deletes the spaces right before the caret and the token before them, never crossing a line break. Ctrl+Delete at a line end deletes the line feed, the next line's leading spaces and its first token; otherwise the spaces after the caret and the token after them, never crossing a line break. Before, both swallowed the neighboring spaces and went over line breaks (Ctrl+Delete took the word and the spaces after it). A selection is still deleted first; Shift+Backspace and Shift+Delete stay plain Backspace and Delete. The edits go through `TextFieldState::splice`, so folds and spans move with them. Ctrl+Left and Ctrl+Right are unchanged. New in `engine-core`: `word_delete_start` and `word_delete_end` with unit tests; `layer_keys::key_events` (the layer surface's key decision, moved out of `layer.rs` unchanged) with unit tests pinning that Ctrl+BackSpace, Ctrl+Delete and Ctrl+KP_Delete give a `KeyPressed` and no text, as the `winit` path does. Python: `tests/test_text_input_word_delete.py`; the range tests of the previous entry follow the new rules.

**The first click in an input that has not had the focus lands where it was pressed (branch `fix/first-click-after-load`; the owner's Editor kit E8e: after loading another file the first click in the editor put the caret on a seemingly random line and the document jumped there; once focused, clicking was right):** `set(text=...)` leaves the caret at the end of the new text and an unfocused input never follows its caret, so its scroll stays where the old text had it. The first click focuses the input in `Tree::dispatch`, and the `focus` listeners run before the text interaction has resolved the press (`text_interaction::process`, which needs the text renderer). The editor's line-number gutter reads `text_scroll`, `first_visible_line` and `line_rect` in its `focus` listener, and each of those runs `follow_fields`, which, the input being focused now, scrolled the text to the old caret (the end of the new text) under the pointer: the press was then resolved against the scrolled text, on another line, and followed. A primary press that gives a text input the focus now holds its caret follow (`Tree::text_press_pending`, set in `dispatch`, ended by `Tree::end_text_press` after the press has placed the caret, and by any change of focus), so the listener sees the text as painted, the press lands on the character under the pointer and the input follows the caret it gave it. Inputs that already have the focus, right-clicks, `focus()` and Tab behave as before. Tests: `tests/test_text_input_first_click.py` (multiline `wrap` word and none with the scrollbar on, a single-line `overflow="scroll"` input, with and without a gutter-like `focus` listener) and unit tests in `tree/tests.rs` and `text_interaction.rs`.

**Pointer hit testing respects an ancestor's clip (branch `fix/hit-test-clip`; the owner's Editor kit E9: rows scrolled sideways out of a Properties panel could still be hovered and clicked outside it):** `Tree::hit_test` walked into a node's children without asking whether the point was inside a clipping node's box, so a child overflowing a `clip_children` node, a scroll view or a virtual list was hit where paint hides it. Each clipping node (`Node::clips_children`, now the one answer painting, change tracking and hit testing share; it replaces `engine-render`'s `clips_children`) now passes the point to its children only when it is inside its own box, rounded by the uniform `corner_radius` as painted; the node itself still hits as before, nodes with no clipping ancestor keep their path and cost (the local point is computed once per visited node, no allocation), and nested clips and transforms compose because every clip is tested in its own space while the walk descends. Everything that picks a target (pointer down/up/move, enter/leave, click, wheel, cursor, hover, overlays' outside-press checks, text selection) goes through that hit test. `Tree::input_region` also cuts the shapes of a clipping node's descendants to its box (a rectangle, even with rounded corners). Unit tests in `tree/tests.rs` (the repro, nested clips, scroll view, rounded clip, input region) and `tests/test_hit_test_clip.py`. `Window.simulate(..., node=N)` without `x`/`y` now aims at the center of the part of `N` that clipping ancestors leave visible (`Tree::visible_center`; the whole box's center when none is shown), so it still lands on a node whose own center is scrolled or clipped away; explicit `x`/`y` are unchanged.

**An opt-in raw key log (branch `feat/raw-key-log`; the owner's Editor kit never saw Ctrl+Backspace as `backspace` with `ctrl`):** with `TESS_RE_KEYLOG=/path` set, `engine-platform` appends one flushed JSON line per raw `winit` keyboard event and per modifiers change: `mono` (`CLOCK_MONOTONIC`, the clock of `time.monotonic()`), the pressed/released state, `repeat`, the logical and physical key, the key's text, `text_with_all_modifiers`, `key_without_modifiers`, the window's modifiers at that moment, and `sent`, the kinds of input event the engine forwarded for the key (so a chord that becomes text or nothing shows). Unset, it costs one `Option` check per event and formats nothing; no key behavior changed. Layer surfaces (xkbcommon) are not logged. Documented in `docs/contributing.md` ("Raw key log"); the line formatting is unit tested.

**Real-key test for the ranges following edits (branch `test/ranges-real-keys`; Editor kit E12 follow-up):** `tests/test_text_input_ranges_real_keys.py` pins, through `Window.simulate("key_down", ...)` and `simulate("input", ...)` after a click gives the `text_input` the focus, that `folded_ranges`, `syntax_spans` and `style_spans` read back exactly shifted (and never empty or past the end) after Enter and Space and Tab before and at a fold's start, typing before, at the end of and inside a range, Backspace, Delete, Ctrl+Backspace and Ctrl+Delete next to and across ranges, a selection delete that covers a fold (dropped) or overlaps its start, typing over a selection and an IME commit (its preview moves nothing). It also pins that Ctrl+Backspace and Ctrl+Delete delete a word in a plain single- and multi-line input driven by `simulate(..., ctrl=True)`: `simulate` holds the modifiers for the event, so the engine side of the word delete works headless. No engine change: every real key path was already routed through `TextFieldState::splice`. Not run locally (owner rule: CI runs the Python tests).

**Shift+click extends the selection (branch `feat/shift-click`; the owner's Editor kit):** a primary press with Shift held in a `text_input` (focused or not) or in selectable static text moved the caret and collapsed the selection, as a plain click does. It now keeps the anchor (`selection_anchor`, or the caret if there is no selection) and moves the head to the clicked offset, as in other editors; a drag that follows with the button still down goes on from the same anchor. A Shift press is not part of a double or triple click (it does not select a word or line and does not count toward one). Without Shift nothing changes. Terminals are unchanged. Unit tests in `text_interaction.rs` and `tests/test_text_input_shift_click.py`.

**Frame timestamps (branch `feat/frame-timestamps`; for the owner's Editor kit monitor):** every frame dict (`frame_stats()['last']` and the `frame` event's `stats`) has `start` and `end` (when the frame began and when presenting returned) and `input` (when the oldest input event handled since the previous drawn frame reached the engine; `None` for a timer or animation frame), floats in seconds on `CLOCK_MONOTONIC`, the clock of Python's `time.monotonic()` on Linux, so an app can compute key-to-present as `end - input` and match frames by `frame`. `FrameRecord` gained `end` and `input`; `frame_stats::monotonic_seconds` anchors an `Instant` to one clock reading (`libc`, already locked through `engine-platform`, is now a direct dependency of `engine-py`). The live loop's input closure writes `Instant::now()` into `WindowHandles.input_at` for key, text, IME, pointer, wheel, touch and pinch events when it is empty (a `Cell` write per event), and the frame takes it. Tests: two unit tests in `frame_stats.rs`, and `tests/test_frame_timestamps_live.py` (needs a display, run in the sway lane).

**Byte ranges follow the engine's own edits (branch `feat/ranges-follow-edits`; the owner's Editor kit E12):** typing, Enter, Tab, Space, Backspace, Delete, Ctrl+Backspace/Delete, cut, paste and an IME commit left `folded_ranges`, `syntax_spans` and `style_spans` at their old offsets until Python set them again, so a fold expanded or jumped and spans colored the wrong bytes for the frames in between. Every engine-side edit of a text input's `content` now goes through `TextFieldState::splice` (and `insert`), which remaps the three range lists in the same step. For an edit replacing `a..b` with `n` bytes and a range `s..e`: `b <= s` (an insertion exactly at `s` too) shifts it by `n - (b - a)`; `a >= e` (an insertion exactly at `e` too) leaves it; `s < a && b < e` moves `e` by the same delta; an edit overlapping one end keeps the part outside it and none of the new text (`s..a`, or `a + n..e'`); a range the edit covers, or one left empty, is dropped (the hooks box goes with the last style span). A refused overwrite-mode edit puts the ranges back as they were (`take_ranges`/`undo_edit`); the caret is snapped out of a fold after a selection delete. A `set(text=...)` from Python still replaces the text and leaves the ranges alone. No cost for a field with no ranges. Tests: `engine-core` `tree/tests.rs` (typing before, at the start of, after and inside ranges, Enter before a fold, Backspace/Delete over a span end, selection deletes over and across a fold, a multi-byte character, cut and paste, a refused overwrite).

**A chord with Ctrl, Alt or Meta held types no text (branch `fix/ctrl-chord-no-text`; Editor kit E11: Ctrl+Shift+[ inserted a brace after its key event):** the platform layers (winit windows and layer surfaces) sent the produced character as `TextInput` for every key press that is not a Ctrl+letter shortcut, so a chord like Ctrl+Shift+`[` (which makes `{`) both fired the key event and typed the brace, and a Python key event cannot be canceled. `Modifiers::types_text()` is now false with Ctrl, Alt or Meta held (Shift alone and AltGr still type) and both paths skip the text then. The key event is unchanged, so an app's `key_down` listener still sees the chord. `window.simulate("input", text=)` is unaffected. Unit test `a_character_typed_with_ctrl_alt_or_meta_held_is_a_shortcut_not_text`.

**The pointer over a scrollbar thumb is the arrow (branch `fix/cursor-over-scrollbar`; the owner's Editor kit E3: the I-beam showed on the scrollbar handle):** a node's `cursor` applies over the whole node, so a text input set to `"text"` showed the I-beam over its own scrollbar thumb. `Tree::pointer_over_scrollbar` (over a thumb's hit area, or dragging one) now makes the window's cursor the default arrow, for any scroller (a scroll view with `cursor="grab"` also shows the arrow over its thumb). Unit test in `tree/tests.rs`.

**A dev-wheel workflow (branch `ci/dev-wheel`; owner rule: builds run on the server):** `.forgejo/workflows/dev-wheel.yml`, started by hand (`workflow_dispatch`, input `python`, default 3.14) on any branch: it sets the version to `<Cargo version>.dev<run number>` in `pyproject.toml` (not committed), builds the wheel with maturin and publishes it to the Forgejo PyPI registry (org tesserae) with the user secrets `PYPI_PUBLISH_USER`/`PYPI_PUBLISH_TOKEN`, for dependent projects to test an unreleased engine. A `.dev` version sorts below the release; GitHub and PyPI are not involved.

**A span the app sent can no longer panic the shaper (branch `fix/empty-style-run`; the owner's Editor kit crashed on a fold click):** `parley` asserts `start < end` for every style run, and `shape_text` pushed each `syntax_spans` run as given. A span inside a folded body maps to one display offset (the body is replaced by the marker), so it became an empty run (also an empty span from the app, or one past the text or inside a character). The panic crossed PyO3 as `PanicException` and ended the app. Every run now goes through `usable_range` (clamped to the text and to character boundaries, dropped if empty); `style_spans` already had the same guard. Test `syntax_spans_that_collapse_or_are_empty_never_reach_parley_as_empty_runs` (11 cases: empty, past the end, inside a character, inside/at the edges of/across a fold, with visible whitespace) reproduced the exact assertion before the fix.

**CI: the sway shards are balanced and a quick lint job runs first (branch `ci/shard-balance-lint`):** the 4 equal-count shards of the live-sway job took 4, 2, 2 and 12 minutes (one file, `test_layer_window_live.py`, is about 400 s). `tools/shard_tests.py` now deals files by weight (`tools/shard_weights.json`, seconds from run 319's logs; unlisted files count 1 s) to 3 shards of about 410 s each (fewer parallel containers: memory is the runner's limit). A `lint` job (cargo fmt --check, agent-docs and version checks, mypy --strict on the package, no build) runs first and the build jobs `needs:` it, so a formatting or type slip fails in about a minute.

**The live-sway CI job runs in 4 shards (branch `ci/shard-live-sway`; owner rule: tests run on the Forgejo server):** the 17-minute headless sway job is a matrix of 4, each with its own build cache, running a deterministic quarter of `tests/test_*.py` from `tools/shard_tests.py COUNT INDEX` (the slow window/compositor files are dealt round-robin first, then the rest; every file is in exactly one shard, a new file needs no list). A shard failing does not cancel the others.

**0.6.17 (2026-12-06, branch `release/0.6.17`; not tagged or released until the maintainer says so):** the code-editor hooks on `text_input` (#376: `style_spans`, `current_line_fill`, `line_fills`, `fold_marker`, `fold_marker_color`, `line_rect`, `line_count`, `text_scroll` and its event, `first_visible_line`/`last_visible_line`), requested for tess-ui's editor; the "New:" markers of #376 are now 0.6.17. Version 0.6.17 in `Cargo.toml`, `pyproject.toml` and the four `Cargo.lock` entries. Tested on #376 (render, core and Python tests, an independent read of the `text.rs` hunks). Unverified: the config app's editor on a real display, other GPUs; Windows and macOS are paused.

**Code-editor hooks on `text_input` (branch `feat/code-editor-hooks`, for 0.6.17; asked for tess-ui's editor):** all additive and default off, native paint, layout and events, nothing per frame in Python. `style_spans` (`[(start, end, {color, weight, italic, underline, strikethrough})]`) are pushed into the same shaped layout the text is painted, hit-tested and measured from (`build_field_layout` now takes the display-mapped spans), so a bold range's wider advances keep the caret, selection, click and IME area aligned; they compose with `syntax_spans` (a `style_spans` color wins, a later span wins over an earlier), are remapped through `show_whitespace` and folds, and a range outside the text or inside a character is skipped; the field glyph loop now slants an italic run with no italic face (as a text node does) and draws underline and strikethrough rules. `current_line_fill` fills the whole logical line of the caret (all rows of a wrapped line, full width, clipped to the box and its corners, under the selection and text) while focused; `line_fills` `[(line, color)]` fill named lines focused or not. `fold_marker` (a non-empty one-line `str`, default the old "⋯") and `fold_marker_color` thread the marker's own length through every offset map (`elide_folded_ranges`, `to_display_offset_folded`, `from_display_offset_folded`, the row maps), so caret, hit-test and line metrics stay aligned. Metrics: `node.line_rect(line)` `(y, height)` in node coordinates after padding, scroll, wrap and folds (`None` for a line a fold hides, `ValueError` outside `0..line_count`), `get("line_count")`, `get("text_scroll")`, `get("first_visible_line")`/`get("last_visible_line")`, all shaped fresh and kept per node in a `TextRenderer` cache keyed by what shapes the text (`lines_stamp`), so a gutter asking per visible line shapes once; fills and `line_rect` share that one measurement. New `text_scroll` node event (`x`, `y`, `old_value`/`new_value`), delivered with the scroll events, once per pass, only for a watched input (`Tree::watch_text_scroll`/`take_text_scroll_changes`, as `layout`). The hooks live in one boxed `TextFieldState::editor` so a field that sets none pays a pointer. Tests: `engine-render/tests/text_field_editor_hooks.rs`, `engine-core/tests/text_input_editor_hooks.rs`, `tests/test_text_input_editor_hooks.py`. Docs: properties, events, the text guide ("A code editor from a text input").

**0.6.16 (2026-12-04, branch `release/0.6.16`; not tagged or released until the maintainer says so):** a focused terminal scrolls its history on Shift+PageUp/PageDown (a page) and Shift+Home/End (the ends), which tess-shell's drop-down terminal lacked (#374); the shell no longer receives those chords. Version 0.6.16 in `Cargo.toml`, `pyproject.toml` and the four `Cargo.lock` entries. Checked on #374: terminal unit tests, the live terminal test in private sway. Unverified: the owner's real KWin drop-down; Windows and macOS are paused.

**Shift+PageUp/PageDown/Home/End scroll a terminal's history (branch `feat/terminal-shift-pageup`; for the next patch release; asked by the owner after a real KWin run of tess-shell's drop-down terminal):** in a focused terminal node the keyboard path handles them in `send_to_focused_terminal` (no per-frame Python): a page is the viewport's rows less one, Home/End go to the oldest/newest line, the shell does not see the chord; without Shift the keys still go to the shell. Unit test `shift_navigation_keys_scroll_...` and an extension of the live terminal test in `tests/test_terminal.py`.

**0.6.15 (2026-12-02, branch `release/0.6.15`; not tagged or released until the maintainer says so):** the shader-fill and image performance fix (#371, #369: shader textures, SVG bitmaps and whole images read `TextureRegion::Full`, `vello_gpu`'s native image path; 0.6.14's shader fill +17 to 23% GPU time is now about +10%, the rest being the `full_image_support` feature, which tre keeps for cubic sampling and cropped `cover`), the baseline script's mid-run quiet limit (#372, if merged), Linux-only CI, builds and docs (#368) and GitHub running only the release and docs workflows (#370). Pixel output unchanged. Version 0.6.15 in `Cargo.toml`, `pyproject.toml` and the four `Cargo.lock` entries. Unverified: a clean 10-repeat baseline on a quiet machine (the second run had 6 repeats at load about 0.9), other GPUs, a real screen reader, the owner's real KWin; Windows and macOS are paused.

**Shader fills and whole images take `vello_gpu`'s native image path (branch `perf/shader-fill-369`, for 0.6.15; #369):** 0.6.14's animated shader fill cost 17 to 23% more GPU time than 0.6.13. Cause, found by building the baseline with the three opt-in `vello_gpu` features toggled: (1) `vello_gpu` 0.4.0 draws an external texture with the GPU's own sampler (a "native image" paint) only when the paint's region is `TextureRegion::Full`; tre passed `TextureRegion::Rect` of the whole texture (the 0.3 API had only a rectangle), which takes the slower hand-written sampler; (2) enabling the `full_image_support` feature (needed for `image_sampling="cubic"` and for a cropped `content_fit="cover"` region) makes every image paint dearer, native ones too (not `gradient_sweep` or `blurred_rounded_rect`). Fixed (1): shader textures, SVG bitmaps and any image whose region is the whole image are `Full`. (2) stays: dropping the feature would remove `cubic` and cropping. Interleaved medians on a busy machine, RADV / lavapipe, `shader_fill_anim`: 0.6.13 0.425 / 3.34 ms, 0.6.14 0.505 / 4.03, this branch 0.470 / 3.66 (the `full_image_support` cost left: about +10%); `video_720p` lavapipe 5.22 / 5.90 / 5.24 (back); `shader_effect_anim` lavapipe 2.61 / 2.77 / 2.38.

**GitHub runs only the release and the docs (branch `chore/github-release-only`; owner rule 2026-12-02):** `.github/workflows/` is `wheels.yml` (tag push: Linux wheels, sdist, standalone `.so`, GitHub Release, `pypi` environment) and `docs.yml` (Pages). Removed `ci.yml` (CI is `.forgejo/workflows/ci.yml`) and `post-publish.yml` (its checks are `tools/check_published.sh X.Y.Z`, run by hand). `tools/ci_plan.py`'s full-tier file list now names the Forgejo workflow. A tag is created only after Forgejo CI is green on that commit.

**Linux only for now (branch `chore/linux-only`; owner decision 2026-12-02):** Windows and macOS are paused until tre and the UI frameworks are stable and mature. Removed: the `test-windows` and `test-macos` CI jobs (and from the `CI result` needs), the `macos` and `windows` jobs of `wheels.yml` (wheels are Linux manylinux + sdist + the standalone `.so`; publish and pypi depend on those), the macOS/Windows legs of `post-publish.yml` (smoke on Ubuntu; the report checks Linux wheels only), the pyproject macOS/Windows classifiers, and every cross-platform claim in README, installation, contributing, ARCHITECTURE and AGENTS. Not removed: the platform code (`#[cfg(target_os)]` in `engine-platform` such as `titlebar.rs` and `appearance.rs`, the macOS overlay title bar, the Windows double-click time and `undecorated_shadow`, accesskit's Windows/macOS backends, `portable-pty`'s Windows backend) and `tools/verify.sh --cross`: unsupported and untested, for the owner to decide on removal.

**0.6.14 (2026-12-01, branch `release/0.6.14`; not tagged or released until the maintainer says so):** the renderer comes from crates.io (`vello_gpu` `=0.4.0`, `vello_common` `=0.4.0`, `glifo` `=0.5.0`, exact pins; no git dependency left), key events on a `LayerWindow` carry the held modifiers (shift, ctrl, alt, meta were always false: tess-shell's chords never matched), `Window.outline_when_inactive` (opt-in, default as before), the `menubar`, `menuitemcheckbox` and `menuitemradio` roles and `haspopup`, and a docs note that a `key_down` listener on a row keeps the keys from list selection. Nothing changes for an app that does not use them. Verified: Linux headless pytest and engine tests, the engine-render pixel suite (419 passed, no reference changed), an 18-scene snapshot comparison against 0.6.13 (one pixel differs by 1 at scale 1.5), private sway and KWin live tests (37 + 37 for the renderer, 5 + 5 for the modifiers), CI full tier including Windows and macOS. Baseline of the new renderer against 0.6.13 (`tools/baseline_compare.sh run --repeats 10`, RADV and lavapipe, 2026-12-01): ordinary scenes within +-5% (all-cards-animating +0.6%, scrolling a 3000-row list +4.5%, 300 shadows 0%, one text changing +3.8%), encoding the scene is 4 to 41% faster, VRAM identical (window 31.0 -> 30.9 MiB, bar 18.4 -> 18.4); but an animated shader fill (`shader=`) costs 17 to 23% more GPU time on both adapters (reproduced) and a 720p video frame 12% more on lavapipe (RADV +0.4%). Not verified: a real screen reader on the menu bar, the owner's real KWin session, other GPUs.

**Layer-surface key events carry the modifiers; `Window.outline_when_inactive` (branch `fix/layer-key-modifiers`, for 0.6.14+; from tess-shell on a real KWin):** `wl_keyboard.modifiers` updated the xkb state but sent no `ModifiersChanged`, so every key event of a `LayerWindow` had `shift/ctrl/alt/meta` false; it now emits `ModifiersChanged` to the focused layer when the mask changes. Live test `tests/test_layer_key_modifiers_live.py` (a bar with exclusive keyboard, Shift/Ctrl/Ctrl+Shift/Alt chords; the `chord` helper of `live_compositor` for sway (`zwp_virtual_keyboard_v1.modifiers`) and KWin (modifier key events)): sway 5 passed, KWin(virtual) 5 passed; against the old code 4 of 5 failed on sway. And the opt-in `Window.outline_when_inactive` (default `True`: no change) hides a focused node's focus outline while the window is inactive, the spec's rule.

**Menu bar roles and `haspopup` (branch `feat/menubar-role`, for 0.6.14+; UXREQ-011):** `role` takes `menubar`, `menuitemcheckbox` and `menuitemradio` (AccessKit `MenuBar`, `MenuItemCheckBox`, `MenuItemRadio`; the two item roles offer `click` like `menuitem`), and a node takes `haspopup` (`menu`, `listbox`, `tree`, `grid`, `dialog`, `True` = menu, `None`) set as AccessKit `has_popup`; `expanded` and `checked` already existed. Tests: an engine-core access-tree unit test (bar, title with has_popup + expanded, check item toggled) and headless pytest additions. Not verified: an AT-SPI probe or a screen reader (Orca/NVDA) on the menu bar; TRE-REQ-023 `active_descendant` (AccessKit 0.25 moves the focused state between rows rather than ActiveDescendantChanged) was not tried with Orca/NVDA.

**The renderer comes from crates.io (branch `chore/vello-0.4`, for 0.6.14):** `vello_gpu` `=0.4.0`, `vello_common` `=0.4.0` and `glifo` `=0.5.0` replace the git pin (`b408cd00`); exact `=` pins so a bump stays deliberate, bumped together with the pixel tests re-run. 0.4.0 made the shader features opt-in, so `blurred_rounded_rect`, `full_image_support` and `gradient_sweep` are enabled on `vello_gpu` (what the commit always compiled; `wgpu_external_texture` is not). The migration is mechanical, all in `engine-render` plus two engine-py call sites: `Renderer::new` takes the queue and owns device and queue, `render` takes `RenderTarget` + `TextureBindings` + `RenderOptions` and reads the size from the target view, `external_texture` takes a `TextureRegion`, `fill_blurred_rounded_rect` lost its `invert` flag. Rust API: `SharedRenderer::new`/`for_format`, `FrameRenderer::new` and `WindowRenderer::new` take a `queue`; `FrameRenderer::render`/`render_into`/`render_over` lost device, queue and size. No Python API change, no behaviour change; no `reset_and_shrink`, no pipeline cache. engine-render: 419 passed, 0 failed with `TESS_RE_DAMAGE_VERIFY=1`; headless pytest of the rendering files 694 passed; a snapshot A/B against 0.6.13 of 18 scenes: identical but one pixel differing by 1 (scale 1.5). Live compositors, timings and VRAM are not measured here.

**0.6.13 (2026-11-22, branch `release/0.6.13`; not tagged or released until the maintainer says so):** container children as selectable items (`selection_mode`, `selection` as child nodes, `selection_anchor`, `select_all_key`, `select_on_focus`, `item_selectable`, `selection_change` with nodes in `selection` and `anchor`) on `box`, `container` and `scroll_view`, the selection accessibility (`multiselectable`, `selected` derived from the set for container children and built `virtual_list` rows) and the debounced polite `selection_announce` / `selection_announce_ms`, Tab and click-to-focus passing over unselectable items, the right-click rule; `scrollbar_*` on a multiline `text_input` (opt-in); the fix that the last step of a fade is drawn (a `hover_layer` with `hover_layer_ms` 15 to 30 was left faintly on a layer surface); `tools/pre_push_gates.sh` and the build-hazard rules in AGENTS.md. Nothing changes for an app that did not opt in (`selection_mode` `none`, `scrollbar_show` `never`); the per-feature paragraphs below are the details. Verified: Linux headless pytest and engine tests per feature, private sway and KWin live tests for the fade fix (9 passed each), CI full tier on the release PR. Not verified: screen readers (`multiselectable`, `selected`, the announcement), a real display for the text-input bar, KWin and sway live tests only for the fade fix, macOS and Windows hardware.

**A multiline text input's own scrollbar (branch `feat/text-input-scrollbar`, for 0.6.13):** `scrollbar_show` (default `"never"`: opt-in, no input changes) and the rest of the `scrollbar_*` properties, `wheel_notch`, `page_fraction`, `page_repeat_delay_ms` and `page_repeat_ms` now work on a multiline `text_input`, as they do on a scroll view, a virtual list and (0.6.12) a terminal. `TextFieldState` is a third `Scroller` (`Defaults::Field`, new `tree/field_bar.rs`) over the input's own `scroll_offset` and `horizontal_scroll_offset`: a vertical bar always, a horizontal one when the lines are not wrapped. The thumb is sized from the shaped text, which only the text renderer can measure (`TextRenderer::field_content_extent`, `Tree::set_text_field_extent`, run from `follow_fields` and, for a headless `simulate`, `measure_bars`). A press on the bar places no caret (`scrollbar_pressed`); the keys stay the caret's (`NodeKind::takes_scroll_keys`); the wheel is the bar's only while it is on (`takes_wheel`); a single-line input takes the properties and shows no bar. With the bar on, the scroll follows the caret by the shaped text even with no `wrap`; and `follow_stamp` no longer hashes the offsets, so a scroll moved away from the caret (the bar's) is not pulled back until the caret or the text changes. The UX note "Text Field" has the bar on by default; it is opt-in here, a deviation to keep every input as it was. Tests: `crates/engine-core/tests/text_input_bar.rs`, `crates/engine-render/tests/text_input_bar_paint.rs`, `tests/test_text_input_bar.py`.

**Container selection, selection accessibility and announcement (branch `feat/container-multiselect`, for 0.6.13; PR 2 of the multi-selection plan, UX note "Selection", AC-SLT-1 to 5, 8 and 9):** the virtual list's selection model now also chooses the children of a `box`, `container` or `scroll_view` (a scroll view's items are the children of its one content child, since a scroll view has exactly one real child): `Node.selection: Option<Box<SelectionState>>` and `Node.item_selectable` (engine-core), the children's indices are the keys, and `selection_mode`, `selection` (child nodes), `selection_anchor`, `select_all_key`, `select_on_focus`, `item_selectable` and the `selection_change` event (`selection`/`anchor` are nodes) take the list's click and key rules unchanged. New modules only: `engine-core/src/tree/container_selection.rs` (host accessors, the sync of the unselectable set from each child's `item_selectable` and `visible` before each press, key and report, page targets from the children's layout, focus into an item, the Tab block set; unit-tested), `tree/selection_announce.rs` and `engine-py/src/container_selection.rs`; `list_selection.rs` now works on either kind through `selection_ref`/`selection_mut`/`selecting_row` and `take_selection_changes` visits `Tree.selection_hosts` (kept by `refresh_selection_host` after a `selection_mode` change) plus the virtual lists, so a tree with no selection costs nothing. Accessibility (AC-SLT-8): `collect_access_nodes` sets `multiselectable` on a `"multiple"` list or container and derives `selected` for container children (passed down from the parent's loop, no O(n^2) index lookups) and for built virtual list rows from the set; a mode of `none` leaves the app's `selected` alone. Announcement (AC-SLT-9): `selection_announce` (text with `{count}`, `None` = off) and `selection_announce_ms` (300) on lists and containers; the debounce lives in the tree (`SelectionState::note_reported`, `Tree::tick_selection_announcements` from `tick_all`, which reports the window active while one is waiting) and calls `Tree::announce(text, false)`: ten changes inside the delay are one announcement (tested at the access-update level, the existing announcement hook). Follow-ups for both kinds: Tab passes over an unselectable item (`move_focus`), a click on one neither chooses nor focuses it (`in_unselectable_item` in the press path; a press on one no longer sets the list's active row), a secondary press on an unchosen item chooses it alone and on a chosen one keeps the set (`list_secondary_press`). `Event.selection`/`anchor` are `Py<PyAny>` (ints for a list, nodes for a container); a frame, `advance` and every `Node.set` report `selection_change` (a chosen child removed or hidden is reported by the next frame). `damage.rs` hashes neither new field (a chosen item is the toolkit's to draw). **Behaviour changes only where a `selection_mode` is set;** with the default `none` nothing changes. Tests: 14 new engine-core unit (container selection, scroll view items, accessibility, announcement) and 5 in `list_selection.rs`; new `tests/test_container_selection.py`; `tests/test_list_selection.py` adjusted for the properties now also applying to boxes. Not verified: live compositor (headless only), a real screen reader.

**A fade's last step is drawn (branch `fix/hover-layer-rest`, for 0.6.13):** `Tree::tick_all` marked the tree to be drawn only through `get_mut` or an active animation, so a fade that ended in a tick that walked every node (`started_new && all_reached`) left the frame before it on screen: a `hover_layer` with `hover_layer_ms` 15 to 30 stayed faintly at rest on a layer surface under sway (tess-shell's report). The tick after an animating one now sets the dirty flag. Tests: a core unit test of the pass-over-every-node case (failed before), a randomised enter/press/release/leave test of the layer state, an engine-render partial-vs-full test with 15 to 100 ms fades, and `tests/test_hover_layer_rest_live.py` (sway: 9 passed, KWin(virtual): 9 passed; sway failed on hover_layer_ms 30 before the fix).

**0.6.12 (2026-11-22, branch `release/0.6.12`; not tagged or released until the maintainer says so):** more of the engine's visual and input behaviour is a property, again with the Tesserae UX specification's value as its default (the paragraphs below are the per-feature details). New: row selection for `virtual_list` (`selection_mode`, `selection`, `selection_anchor`, `select_all_key`, `select_on_focus`, `unselectable_keys`, the `selection_change` event with `selection`, `ranges`, `count`, `anchor`, `selection_source`; AC-SLT-1 to 6 and 13); Escape ends a captured-pointer, scrollbar-thumb or dock drag (`pointer_cancel`, `dock_cancel`) and opt-in edge auto-scroll (`edge_scroll`, `edge_scroll_band`, `edge_scroll_speed`; UXREQ-007); `first_present` and `ready()` on `LayerWindow` and `PopupWindow`; per-state state-layer timings and easings (`hover_layer_ms` and the rest); path stroke style (`stroke_cap`, `stroke_join`, `stroke_miter_limit`, `stroke_dash`, `stroke_dash_offset`) and `image_sampling`; `selection_fill` on static text and `selection_foreground`, `selection_radius` on text, `text_input` and `terminal`; terminal appearance (`font_family`, `line_height`, cursor shape, width, blink and unfocused outline, bold, dim, underline) and an opt-in terminal history scrollbar (UXREQ-006); gesture, click and drag thresholds as window properties (`gesture_*`, `multi_click_*`, `drag_start_px`); window `titlebar_double_click`, `resize_cursors`, `undecorated_shadow`; layer placement policy (`layer_viewport_margin`, `layer_flip_threshold`, per-layer `viewport_margin`, `flip_threshold`, `align`, `shift`), `PopupWindow(edge_margin=)` and `ime_offset`. Fixed: a path node's shadows follow the path, holes included. Changed behaviour (see `docs/migrating-0.6.md`, `## 0.6.12`): Escape during a held gesture is consumed; path shadows follow the path; a popup whose parent closes is told `dismissed` first; a `virtual_list` with a `selection_mode` takes its movement keys and Space. Verified: Linux headless pytest, engine tests per feature, private-sway live tests (hidden window, resize cap, first present on windows and layer surfaces, popup placement and grab), and for the first time a local headless KWin lane (`tools/kwin_live.sh`; its findings are in `docs/contributing.md`); CI full tier on the release PR. Not verified: macOS and Windows hardware (#187, #188); the X11, macOS and Windows first-present hidden-create path (compile-checked only); real screen readers; real KWin for the new features (only the headless KWin lane); real touch, IME and uinput input; the Windows `undecorated_shadow` (cfg'd, not compiled here); other GPUs.

**Row selection for `virtual_list` (branch `feat/list-multiselect`, for 0.6.12; PR 1 of the multi-selection plan, UX note "Selection", AC-SLT-1 to 6 and 13):** `selection_mode` (`"none"` default, `"single"`, `"multiple"`), `selection` (get/set the keys; a row's key is its index), `selection_anchor` (read only), `select_all_key` (`False`), `select_on_focus` (`False`), `unselectable_keys` and the `selection_change` event (`selection`, `ranges`, `count`, `anchor`, `selection_source`; once per click, key press or `set`). The engine owns the set: `engine-core/src/selection.rs` is the pure model (`RangeSet` of sorted ranges, `SelectionState`: click, toggle, range, select all, unselectable rows, mode, clip; unit-tested, a hundred thousand rows are one range), `tree/list_selection.rs` feeds it clicks (`Tree::list_press`/`list_press_moved`/`list_release` from `dispatch`, Shift and Ctrl from the held modifiers, a press on a chosen row of several waits for its release and is a drag only past `drag_start_px`, set on the tree before each event) and keys (`Tree::list_selection_key`: Up/Down/Home/End/Page move focus to a selectable row, Shift extends from the anchor, Ctrl moves focus alone, Space/Ctrl+Space/Shift+Space, Enter chooses in a single list, `select_all_in_focused_list`), and moves focus to a row that is not built yet when it is (`focus_list_row`, `resolve_list_focus` after layout, so `node_callbacks::layout` now takes `completions` and fires the focus events). `engine-py/src/list_selection.rs` parses and reads the properties, hands `KeyPressed` to the tree unless a text input or a node with its own `key_down` listener is between the focused node and the list (then `keyboard_scroll` is skipped for a key the list took, and a Space it took is no `click`) and fires `selection_change`; Ctrl+A goes through `shortcuts`. A list with the default mode is not touched by any of it (no behaviour change). Not in this PR: container children as items, the `selected`/`multiselectable` accessibility flags from the set, the announcement (PR 2). Tests: 37 engine-core unit (`selection`, `tree::list_selection`), tests/test_list_selection.py (35: the AC-SLT sequences headless through `simulate`, 100 000 rows with at most the viewport plus 20 rows built). sway: not applicable (headless), KWin(virtual): not applicable.
**Window title-bar, resize and shadow behaviour are properties (branch `feat/window-hooks`, for 0.6.12; P11):** `titlebar_double_click` (`None` = OS on macOS / maximize elsewhere, `maximize`, `minimize`, `none`, `event`: fires the new `titlebar_double_click` window event), `resize_cursors` (eight directions to cursor names, `None` = stock map) and `undecorated_shadow` (default `True`, Windows `with_undecorated_shadow` at creation and `set_undecorated_shadow` live). New `engine-py/src/window_hooks.rs`; `dispatch.rs` double-click branch reads the setting, `app.rs` `border_cursor` removed for `ResizeCursors::for_direction`; `WindowOptions.undecorated_shadow`. Refused on `LayerWindow`/`PopupWindow`. No default changed. Tests: tests/test_window_hooks.py (simulated double-click for each action), Rust unit in window_hooks.rs. Skipped: corner hit size (one `resize_border`), double-click time/slop (OS value; P6 owns gesture timings).
**Gesture, click and drag thresholds are window properties (branch `feat/gesture-thresholds`, for 0.6.12; P6 of the visual-hooks audit):** `gesture_long_press_ms` (500), `gesture_tap_ms` (300), `gesture_double_tap_ms` (300), `gesture_double_tap_px` (30), `gesture_swipe_speed` (600), `gesture_swipe_px` (40), `gesture_rotate_slop` (0.12), `multi_click_ms` (500), `multi_click_px` (4) and `drag_start_px` (0, off) on `Window.set`/`get` (and so `LayerWindow`, `PopupWindow`), validated with `ValueError`, defaults unchanged. `GestureRecognizer::config`/`set_config` (engine-core) carry the touch ones; `engine-py/src/pointer_settings.rs` holds the mouse ones: `TextClicks` takes the multi-click time and distance (`configure`), the title-bar double click uses `multi_click_px`, and `drag_start_px` makes `process_input_inner` skip `pointer_move` listener delivery for a held primary press until the pointer is that far from it (no existing drag threshold existed: the audit's UNKNOWN is settled, there was none; tree hover, thumb and selection drags are untouched). Tests: Rust gesture and multi-click and `PointerSettings` units with changed thresholds, `tests/test_gesture_thresholds.py` (get/set/validation, simulated long press, double tap, swipe, multi-click, drag start). Docs: `reference/window.md`, `guide/events-and-input.md`, `architecture.md`, `migrating-0.6.md` ('## 0.6.12').
**Path stroke style, image sampling and shadows on every kind (branch `feat/paint-hooks`, for 0.6.12; P9 of the visual-hooks audit):** `engine_core::StrokeStyle` (cap, join, miter limit, dash, dash offset; default round/round/4/solid, so nothing changes) on `PathState`, painted by `draw_own` for the stroke and the path shadow, used by the painted hit shape (`painted_contains`, the input region) and by the damage extent (`StrokeStyle::reach`: square caps and miter tips reach past half the width) and fingerprint. `engine_core::ImageSampling` (`linear` = `ImageQuality::Medium`, `nearest` = `Low`, `cubic` = `High`; the vello GPU external-texture sampler supports all three) on `ImageState`, passed to `image_sampler` for image nodes only. Python: `stroke_cap`, `stroke_join`, `stroke_miter_limit`, `stroke_dash`, `stroke_dash_offset` (path) and `image_sampling` (image) in `node_kind_props.rs` (`None` = default, `ValueError` otherwise; so `create`/`set`/`set_defaults` take them). Shadows: tested on box, circle, ring, image, svg, canvas, terminal, path, scroll_view; all already cast their box (path its silhouette), no fix needed; no blur mode added (the Gaussian `blur / 2` is the only one). Tests: engine-render `paint_hooks.rs` (DAMAGE_VERIFY), `tests/test_paint_hooks.py`.

**Terminal appearance properties and the history scrollbar (branch `feat/terminal-hooks`, stacked on `feat/text-terminal-hooks`, for 0.6.12; P8 second part and UXREQ-006 second half):** a `terminal` takes `font_family`, `line_height`, `caret_shape` (default `"block"`), `caret_width`, `caret_blink` (steady under reduced motion, solid while typing: `caret.rs::update_blink` and the dispatch restart now cover terminals), `caret_unfocused` (`"hidden"`, `"outline"`), `bold_weight` (700), `dim_opacity` (0.6), `underline_offset`/`underline_thickness` (0.85 / 0.06 of the cell), `selection_foreground` and `selection_radius`; every default is what `draw_terminal_with` hardcoded. `TerminalState::cell_size` applies `line_height` to the measured cell (box, hit cell, damage extent, glyphs centred). Skipped, with the reason: the 256-colour cube and grey ramp (the xterm values, not a design choice), `terminal_*`-prefixed names (the unprefixed ones are the text input's). **History scrollbar (UXREQ-006):** `NodeKind::Terminal` is a `Scroller` (`Defaults::Terminal` = the spec measures, `scrollbar_show` default `"never"`: opt-in). The bar's offsets are in lines' pixels (`line_px` set with the box in `node_props.rs`); `TerminalState::{set_history, history_back_wanted}` carry the session's `(history_len, history_back)` in and the bar's wanted line out; `terminal.rs::drain_into` follows the bar before taking new output and `sync_state` reads the history length (`set_scrollback(MAX)` clamp). The wheel (session) and keys (shell) stay the terminal's: the tree's wheel/key scroller paths skip terminals; `Tree::scrollbar_pressed` keeps a press the bar took from starting a cell selection. Properties via `scrollbar_props.rs` (`ScrollProp::applies_to_terminal`: all `scrollbar_*` but gutter, gutter_reserve, corner, side_h, plus page_fraction/page_repeat_*; the rest raise). Tests: 10 engine-render paint (`terminal_appearance_paint.rs`, `TESS_RE_DAMAGE_VERIFY=1`), 7 engine-core (`terminal_history_bar.rs`: 500 lines in 24 rows, drag, lane click, wheel/keys stay the session's), `tests/test_terminal_appearance.py`, `tests/test_terminal_history_bar.py` (headless props and pixels; the real-shell run skips with no display). Not verified: macOS, Windows, KWin, a real compositor drag with a pointer (synthetic events only).
**`selection_fill` on `text`, `selection_foreground`, `selection_radius` (branch `feat/text-terminal-hooks`, for 0.6.12; P8 first part, UX note "Text Selection"):** the audit listed the static `text` selection colour (text colour at 30 %) as hardcoded and the vault note asks for a selection text colour and a highlight radius that no key reached. `TextOptions` (static text) gained `selection_fill`, `selection_foreground` and `selection_radius`, `TextFieldState` gained the last two (it had `selection_fill`); the properties live next to `selection_fill` in `engine-py/src/node_props.rs` (`Change::Selection*`), applicable to `text` and `text_input`. `engine-render/src/text.rs`: `draw_painted` and `draw_field_with` collect the highlight rectangles once (`selection_rects`), fill them through `fill_highlight` (square rectangle exactly as before at radius 0, a rounded rect clamped to half the shorter side otherwise) and, with a `selection_foreground`, draw the glyphs whose middle (`glyph_selected`) is in a rectangle of their line in that colour (a text with no foreground takes the old streaming path, no allocation); `damage.rs` fingerprints all three. Defaults are the spec's and what was painted: `None`, `None`, `0`; no default changed. `caret_width` was already settable on `text_input` (1.5 px). Tests: 7 engine-render paint (`selection_paint.rs`, `TESS_RE_DAMAGE_VERIFY=1`: default 30 %, fill, foreground splits at the highlight edge, radius corner, text input, caret width 1.5/4/9, partial redraw equals full draw), `tests/test_selection_props.py`. Not verified: macOS, Windows, other GPUs.
**Drag cancel by Escape and edge auto-scroll (UXREQ-007, branch `feat/drag-cancel-autoscroll`, for 0.6.12; acceptance AC-DND-7, AC-DNP-4, AC-DNP-9, AC-DCK-6):** Escape during a held gesture (pointer capture, scrollbar thumb drag, dock drag) is consumed in `process_input` before the terminal, text field, overlay dismissal and `key_down` (`dispatch.rs::cancel_gesture_on_escape`, the swallow of `terminal_escape` drops the rest of the key press): `Tree::cancel_gesture` clears capture/press/held lane press and restores a dragged thumb's start offset (the bar's `drag_anchor`), the capture holder (else the pressed node) gets one `pointer_cancel` and the release is swallowed (`press_cancelled`), `dock::cancel` leaves the panel in its zone, re-sends `dock_target` with no side and fires the new `dock_cancel` window event (never `dock_drop`). Edge auto-scroll: `edge_scroll` (False), `edge_scroll_band` (24), `edge_scroll_speed` ((8, 32), a new `Pair` kind in the scroller property table) on `scroll_view` and `virtual_list`; `Tree::edge_scroll_tick` runs in `tick_all` (ORed into `any_active`), only while `gesture_active` (capture, thumb drag, or `set_gesture_hold` from the dock drag), step scaled by dt (clamped 0.1 s), both axes, ancestors of the holder/pressed/hovered node innermost first, a thumb drag skips its own view; `follow_edge_scroll` re-reads hover and the dock target at the unmoved pointer. Docs: `capture_pointer` holders get no `key_down`. Tests: 6 engine-core unit (`edge_scroll`), `tests/test_drag_cancel.py`, `tests/test_edge_autoscroll.py`.
**Popup and layer placement policy are properties (branch `feat/placement-hooks`, for 0.6.12; P10 of the visual-hooks audit, UX notes "Anchored Placement" and "Popup Window"):** the flip-and-shift rule of `show_layer` had viewport margin 0 and slack 0 fixed. `engine_core::overlay::place` is now the one pure placement function (unit-tested), driven by `Window.set(layer_viewport_margin=, layer_flip_threshold=)` (defaults 0, 0) and per layer by `show_layer(viewport_margin=, flip_threshold=, align=, shift=)` and the node properties `layer_viewport_margin`, `layer_flip_threshold`, `layer_align`, `layer_flip`, `layer_shift` (`None` follows the window; changes place the layer again at the next layout). The margin also counts in the room that decides a flip. `OverlayMeta.pinned` became `no_flip` and `no_shift` (`flip=False` still pins both unless `shift` is given). `PopupWindow(edge_margin=)` (constructor only; number or `(top, right, bottom, left)`, default 0) grows the window geometry the compositor constrains by the margin as far as the surface has transparent room around `geometry` (`get("edge_margin_applied")`) and moves the anchor rectangle so the body attaches where it did (`PopupConfig::edge_fit`, unit-tested); `position` stays the body's. `Window.set(ime_offset=(dx, dy))` shifts the IME candidate window from the caret box (default `(0, 0)`). No default changes. Docs: `reference/properties.md` (Layer placement policy), `layers.md`, `layer-window.md` (Edge margin), `window.md`, `migrating-0.6.md`, `architecture.md`, `_core.pyi`.
**A local headless-KWin lane for the live tests (branch `ci/kwin-live-lane`, for 0.6.12; owner request):** the desktop runs KWin and the live tests ran only in a private sway. `tools/kwin_live.sh -- CMD` (`tests/kwin_sandbox.py`, standard library) runs CMD in a private `kwin_wayland --virtual` inside a private `dbus-run-session` with its own `XDG_RUNTIME_DIR`, `HOME` and `XDG_*`; it refuses to start when the bus or runtime directory is the real one, stops by process group and sweeps strays by runtime directory (never by name), uses no uinput. `TESS_RE_COMPOSITOR=kwin`, marker `live_kwin` (skips elsewhere, CI included), `compositor` fixture (`[sway]`/`[kwin]` variants, one test body), `tests/live_compositor.py` (pixels, windows, fullscreen/hide, pointer and keys: grim/swaymsg/wlroots virtual pointer+keyboard in sway; ScreenShot2, a KWin script and `org_kde_kwin_fake_input` in KWin; `jeepney` is the one extra library). Ported: first_present (window, layer, popup), popup geometry, popup grab and click-away, hidden-window, resize-present-cap, timer-animation, the pointer-driven `LayerWindow` tests; `test_window_controls`/`test_window_titlebar` pass in it unchanged. Found: a grabbing popup takes the keyboard on KWin and not on sway; a click away dismisses a *held* popup on sway and not on KWin; KWin centres a new toplevel at the size it asked for while sway tiles it; Escape does not dismiss a grabbing popup on either (the `PopupWindow` docs claim it does); no difference in first_present, popup placement or edge_margin. Docs: `docs/contributing.md` "Live tests in a private KWin". Rule (AGENTS.md): every PR body states `sway: x passed, KWin(virtual): y passed / not applicable`.
**A `path` node's shadows follow the path, holes included (branch `fix/path-shadow`, for 0.6.12; tess-shell report):** `draw_own` painted every node's `shadows` as a blurred rounded rect of its box, so a ring path's hole filled with shadow. A path node now builds its geometry once (shared with its own paint) and `paint_path_shadow` draws the silhouette (fill under the non-zero rule, and the trimmed stroke) offset by `(dx, dy)` into a clip-bounded layer with a vello blur filter of std `blur / 2`; positive `spread` adds a round-joined stroke of `2 * spread`, negative cuts that band out with a `DestOut` layer. `damage.rs` takes the shadow's base from the path's extent (`path_extent`, shared with the path's own bounds). No new property. The second observation (fill transparent at x 0..20) does not reproduce: without shadows the ring fills x 0..19 and 180..199 and leaves the hole. Tests: `engine-render/tests/path_shadow_paint.rs` (6), damage and partial-redraw cases, `tests/test_path_shadow.py`.
**Per-state state-layer timings (branch `feat/state-layer-timings`, for 0.6.12):** `hover_layer_ms`, `pressed_layer_ms`, `focus_layer_ms` and `hover_layer_easing`, `pressed_layer_easing`, `focus_layer_easing` on every node (`None` = `state_layer_ms` / `state_layer_easing`); UX State Layers gives hover 15 ms linear, press fade-in 105 ms, release 375 ms linear, Motion `short3` 150 ms for a control state colour. Rule: the state entered times a fade in (and a layer-to-layer change), the state left times a fade out to nothing; reduced motion stays instant. `engine-core/src/state_layer.rs` (`LayerState`, `StateLayer::{timing, active}`, `target`/`sync` carry the state), `engine-py/src/state_layer_props.rs`. Tests: 4 new engine-core unit, new tests/test_state_layers.py cases.
**`first_present` and `ready()` on `LayerWindow` and `PopupWindow` (feat/first-present-layers, for 0.6.12; follow-up to #334):** `Mode::require_immediate` is gone; `FirstPresent::configure` (constructor `first_present=` and the new `background=`) is shared by `Window`, `LayerWindow` and `PopupWindow`. No new gate: the layer thread acks every configure itself before the app hears of it and its role-setting commit has no buffer, so the existing hold in the `app.rs` frame closure (after layout, content settle and the auto input region, before anything is drawn) already keeps the surface unmapped; the `on_created` layer hook calls `opened_now` so a deadline counts from the first configure. `LayerState.update_early`, `keyboard`/`input_region` and later `set(...)` still go out as buffer-less commits. Defined, because it was unsafe before: a surface that closes now dismisses the popups hanging off it (`layer_loop.rs`: `PerLayer.parent`, `dismiss_popups_of`, called from close/Closed/Failed/max_frames): `closed` reason `"dismissed"`, GPU surface dropped and `wl_surface` destroyed before the parent's (a held popup was otherwise left holding a swapchain on a destroyed surface). Tests: `tests/test_first_present.py` (headless validation/ready), `tests/test_first_present_layers_live.py` (private sway: no non-nil attach before ready(), configure acked while held, keyboard/region applied, deadline two-sided, immediate unchanged, held popup maps after ready with and without a grab, popup of a closing parent dismissed). Docs: reference/window.md, reference/layer-window.md, migrating-0.6 `## 0.6.12`, `_core.pyi`.

**0.6.11 (2026-11-21, branch `release/0.6.11`; not tagged or released until the maintainer says so):** the engine is mechanism-only: every visual default and behaviour is a property with the Tesserae UX specification's value as its default (the paragraphs below are the per-feature details). New: two-axis `scroll_view` and `virtual_list` keys / `scroll_to_index` (UXREQ-001/002), every scrollbar aspect and the scroll feel as properties for scroll views and lists, `Window(scheme=)` and `scheme_colors` (the 49 UX colour roles as the engine's default colours), `Window/App.set_defaults`, named easings everywhere plus snap/fling timings, state layers (`hover_layer`, `pressed_layer`, `focus_layer`), `outline`/`focus_outline`, `hit_testable` on every node, `vertical_align` and `letter_spacing`/`line_height` on `text_input`, 18 more accessibility roles with `set_size`/`pos_in_set`, `checked="mixed"`, `a11y_orientation`, `modal`, terminal `escape_chord`, `Window(first_present=, background=)` with `window.ready()`, `Window.reduced_motion`; fixes: timers and `call_soon` run while every Wayland window is hidden (#247), a resizing window presents at most once per 4 ms (#248, the issue stays open for the maintainer's KWin hand check), a hidden layer window is named on AT-SPI, the TRE-REQ-024 click-away recipe is the transparent `LayerWindow`. Changed defaults (see `docs/migrating-0.6.md`, `## 0.6.11`): wheel notch 40 px, plain text is hovered, single-line `text_input` text is centred, default colours follow the scheme, `alert` is assertive, Ctrl+Shift+Escape leaves a terminal, a plain window is cleared to the scheme `surface`. Verified on Linux: targeted engine tests, headless pytest, private-sway live tests (hidden window, resize cap, first present, AT-SPI roles) and KWin runs for #248; CI full tier on the release PR. Not verified: macOS and Windows hardware (#187, #188), the X11/macOS/Windows first-present path (compile-checked only), real screen readers, KWin visuals of the new defaults, a real IME. New CI step: `docs/api/rust.md` is checked against rustdoc JSON.

**State layers: `hover_layer`, `pressed_layer`, `focus_layer` (P13, branch `feat/state-layers`, for 0.6.11; UX ADR-0009):** per-node opt-in properties (default `None`), plus `focus_layer_any_modality` (False), `state_layer_ms` (100), `state_layer_easing` (`"standard"`). Engine-core `state_layer.rs` + `tree/state_layers.rs` hold the level and fade in the tree tick (only nodes with layers carry state); engine-render paints it above fill/border, below children, clipped to the shape, with the level in the damage fingerprint. Precedence pressed > focus > hover. Tests: 16 engine-core unit, 5 engine-render paint (DAMAGE_VERIFY), tests/test_state_layers.py.

**`outline_*` and `focus_outline_*` (UXREQ-008, branch `feat/outline`, for 0.6.11; P14):** a ring drawn outside the border box on every node: `outline_width` (0 = none), `outline_offset`, `outline_color` (`None` = scheme role `secondary`, as the UX note "Focus Ring" says), `outline_gap_color`, `outline_radius` (`None` = corner radius + offset, concentric), and the same five as `focus_outline_*`, which replace them while the node has visible keyboard focus (`Tree` modality flag set by the host, as with reduced motion). Logic in `engine-core/src/outline.rs`, `engine-render/src/outline.rs`, `engine-py/src/outline_props.rs`; `damage.rs` painted rect includes the ring. `outline_escape_clip` is not built: the ring is clipped by an ancestor `clip_children` (documented; keep padding of offset + width or use a negative offset). Verified: Rust unit and engine-render pixel tests, pytest `tests/test_outline.py`.

**Named easings everywhere an easing is taken; snap and fling timings are properties (P7, branch `feat/easings`, for 0.6.11; from the mechanism-only audit):** one Python parser (`engine-py/src/easing.rs`, `parse_easing`, replacing the one in `node.rs`) now takes a preset name from `engine_core::EASINGS`, a bezier tuple or a spring in `Node.animate`, `animate_param`, `Shader.animate` and `LayerWindow.animate_margin` (so path trim/morph and layout animations too), and the preset-or-bezier subset (`parse_preset_or_bezier`) for the scroller properties; an unknown value raises `ValueError` listing every valid form. The table gained `emphasized_decelerate` (0.05, 0.7, 0.1, 1) and `emphasized_accelerate` (0.3, 0, 0.8, 0.15) from the UX note "Motion", and `emphasized` became that note's (0.2, 0, 0, 1) (was (0.3, 0, 0, 1), a value in no MD3 table; it equals `standard` and reads back as `"standard"`); the seven Motion curves are tested at x = 0.25/0.5/0.75 against the note's y column. New scroller properties (scroll view and virtual list, defaults unchanged): `scroll_snap_settle_ms` (120), `scroll_snap_duration_ms` (200, 0 under reduced motion), `scroll_snap_easing` (`"standard"`), `fling_tau_ms` (350), `fling_stop_speed` (30 px/s), `fling_min_speed` (150 px/s) (`SNAP_SETTLE`, `SNAP_DURATION`, `FLING_*` constants of `tree/scroll.rs` moved into `ScrollbarMetrics`; `fling_plan` takes the metrics; a stop speed at or above the flick no longer coasts). A touch fling is not changed by reduced motion (it never was: the finger's own momentum). No `Window.motion_scale`: durations start at many sites (Python calls, scrollbar fades, smooth scroll, snap), so a scale is not one multiply in the animation core. Tests: `engine-core` `easing::`, `tree::tests::momentum` (fling and snap properties), `tests/test_easings.py`.
**Terminal `escape_chord` (UXREQ-006, feat/terminal-chord, for 0.6.11):** a focused terminal claimed every key, a keyboard trap (WCAG 2.1.2). New `engine_core::KeyChord` (parse, exact-modifier `matches`, `name`), `TerminalState::escape_chord` (default `ctrl+shift+escape`) and `escape_chord_reverse` (default none), `terminal_escape` event. `engine-py/src/dispatch.rs::terminal_escape` runs on the `InputEvent::Key` before `send_to_focused_terminal`: it moves focus with a synthetic Tab (Shift for reverse; `process_input_inner(claim_terminal=false)`), sets keyboard modality, fires the event, and a thread-local swallow drops the same press's follow-up `KeyPressed`/`ControlChar` so the shell never sees it. The tree's Escape arm is not reached, so `dismiss_on_escape` overlays are not dismissed by the chord; a plain Escape with a non-terminal focus still dismisses. No terminal scrollbar added (later item). Tests: `chord_tests` in `engine-core/src/input.rs`, `tests/test_terminal_escape.py` (a shell script logs `cat -v` of its input: no `^[` after the chord). Unverified: live key delivery order of `Key`/`KeyPressed`/`TextInput` on real compositors (headless `simulate` only), KWin, macOS, Windows.
**`Window(first_present=..., background=...)` and `window.ready()` hold the first present until the app is ready (feat/first-present, for 0.6.11; P5, tess-ui finding #3, UX spec AC-TH-7/8):** `first_present` is `"immediate"` (default, unchanged), `"on_ready"` or an int of milliseconds (deadline from the OS window's creation); constructor only (`set` raises). The new `engine-py/src/first_present.rs` holds the state (`Rc<FirstPresent>` in `WindowHandles`, unit-tested `Mode`/`Hold`); the gate is in the frame closure in `app.rs` after layout and the occlusion check and before anything is drawn: a held pass draws and presents nothing, re-marks the tree dirty (so `ready()` needs no redraw request, only a loop wake), counts a skipped frame and, for a deadline, arms the window's alarm. After `queue.present` the first frame calls `finish()`, which shows a window that was kept hidden (`WindowOptions::start_hidden`, `engine-platform/src/lib.rs`; X11/macOS/Windows only, `set_visible` does nothing on Wayland). The occlusion pause is ignored while the first frame is awaited. `background` (`(r,g,b,a)` or `None`, settable live) is the colour every frame is cleared to: `FrameRenderer::set_backdrop` / `WindowRenderer::set_backdrop` in `engine-render` (the clear was a hard-coded transparent; a change resets the damage tracker); `None` resolves each frame to the scheme's `surface` for an opaque window and to transparent for a `transparent` window or a layer surface, **so an ordinary window with a transparent root now shows the scheme surface instead of black** (own bullet in `migrating-0.6.md`). `get` reads `first_present`, `background`, `first_presented`. `LayerWindow`/`PopupWindow(first_present=)` accept `None`/`"immediate"` and raise `ValueError` for the rest (holding a layer surface's first commit is not reconciled with the configure handshake). Verified: pytest `tests/test_first_present.py` (37, headless) and the private-sway live `tests/test_first_present_live.py` (7: no `wl_surface.attach` with a buffer on the toplevel and no window in sway's tree before `ready()`, the buffer after it; a 2000 ms deadline gives the first buffer 1.8-2.9 s after `get_xdg_surface` by the log's own clock; a 30 s deadline is beaten by `ready()`; `immediate` presents before 3 s and `ready()` changes nothing; a `grim` pixel is the `background` colour and, by default, the light `surface` `#FEF7FF`). Not verified: X11, macOS, Windows (hidden-then-shown path; whether a hidden window still gets redraw requests there), KWin, a real GPU.

**Window/App `scheme` selects the baseline colours of every engine default (feat/scheme-defaults, for 0.6.11; P4, tess-ui finding #5):** new `engine-core/src/scheme.rs` (the 49 roles of the UX note "Colour Roles", light and dark; `SchemeColors` held by each `Tree`, `set_scheme_colors` touches every node so the damage walk repaints) and `engine-py/src/scheme.rs` (per-window setting `light|dark|auto`, app default, OS flag from `ThemeChanged`/`color_scheme` simulate/open, per-role overrides). Unset states: `PaintProperties::scheme_fill` (text glyphs), `TextFieldState::tint_scheme` (Python-created inputs; `TextFieldState::new` stays explicit), `TerminalPalette` foreground/cursor/selection `Option`, `scrollbar_fill` `None`; resolved in `engine-render` at paint (`FieldColors`, `draw_field_with`, `draw_terminal_with`, `ResolvedPalette`). Python: `scheme`, `scheme_resolved`, `scheme_colors` on windows, `App(scheme)`/`set`/`get`, `tess_re.scheme_colors`, `fill=None`. Light defaults differ from the old constants (text `#1D1B20` not black; light thumb `#49454F` not `#CAC4D0`), so `test_kinds`, `test_text_input_events` (black fill so the caret reads as dark pixels), `test_scroll_two_axis` (dark window) and `scroll_two_axis.rs` (light role) were adjusted. The window draws no background (root fill stays the app's). Tests: `crates/engine-render/tests/scheme_paint.rs` (light/dark/override/explicit/runtime switch with damage verify), engine-core and engine-py unit tests, `tests/test_scheme.py`. Not verified: live OS appearance switching on a real session, macOS, Windows.

**`Window.set_defaults` / `App.set_defaults` (feat/set-defaults, for 0.6.11; P12 of the visual-hooks audit):** the baseline look of each node kind declared once, as plain data. `set_defaults(kind_or_dict, **props)` (`kind` a node kind or `"*"`; a dict of kind to properties for a whole theme), `get_defaults(kind=None)`, `clear_defaults(kind=None)` on `Window` (also `LayerWindow`/`PopupWindow`) and `App`; `None` removes a default. New `engine-py/src/defaults.rs`: the defaults merge into the props `prepare_node` parses (so `create` and every `build` node get them, with every existing check), precedence explicit > window kind > window `"*"` > app kind > app `"*"` > engine default, read at creation only (existing nodes never change). `"*"` skips a kind that lacks the property (decided once, at `set_defaults`, by parsing it for a blank node of each kind); a kind-specific bad name or value, an unknown kind, or a `"*"` property no kind has raises `ValueError` and stores nothing. A window gets its app's defaults at `App.add_window`. `prepare_node` now builds its blank node through `defaults::blank_kind` (same constructors). Tests: `tests/test_set_defaults.py`. Not verified: real windows (headless only).

**`hit_testable` on every node and `vertical_align` for `text` and `text_input` (feat/text-hit-valign, for 0.6.11; P2/P3 of the visual-hooks audit, tess-ui finding #4, UXREQ-005):** `Node.hit_testable` is `Option<bool>` (`None` = the kind's default, yes for all); a plain `text` now claims hits (`hit_test_at` no longer special-cases it), so a tooltip on a label gets `pointer_enter`/`leave`, while `click` still bubbles to a button around it once (Rust `a_press_and_release_on_a_label_...`, pytest `test_a_click_on_a_label_inside_a_button_fires_the_button_once`) and the layer `"auto"` input region still leaves a plain label out unless `hit_testable=True`. `VerticalAlign` (`engine-core/src/node.rs`) is `TextOptions.vertical_align` (default start) and `TextFieldState.vertical_align` (`None` = center single-line, start multiline); `TextPlacement.box_height` carries the content-box height so `draw_field`, `draw_painted`, `hit_test_position`, `field_unit_at`, `field_caret_rect`, `field_range_rects` and the static-text queries share one offset (`aligned` in `engine-render/src/text.rs`; the IME area and `caret_rect()` use the same placement). `text_input` gains `letter_spacing` and `line_height` (the field layout builder takes them, so paint and hit testing agree). One existing test moved legitimately: `test_ellipsis_cuts_the_line_until_the_input_is_edited` compares an input with a text node in a 120 px box and now asks the input for `vertical_align="start"`. Not verified: macOS, Windows, KWin, a real IME.
**Accessibility sets, mixed, orientation, modal and 18 roles (UXREQ-003, UXREQ-004, branch `feat/a11y-roles-setsize`, for 0.6.11):** new node properties `set_size`, `pos_in_set` (positive int or None), `a11y_orientation` (`orientation` is a `scroll_view`'s scroll axes, so the accessibility one has its own name) and `modal`; `checked` takes `"mixed"` (stored as AccessKit `Toggled`, `pressed` still wins); `ROLES` grows from 24 to 42 (`status`, `spinbutton`, `radiogroup`, `option`, `listbox`, `toolbar`, `navigation`, `complementary`, `region`, `grid`, `row`, `gridcell`, `columnheader`, `rowheader`, `searchbox`, `combobox`, `tooltip`, `scrollbar`; AccessKit 0.25 has all of them). Found while reading a private AT-SPI bus: AccessKit's `position_in_set` is zero-based (the tree builder subtracts one) and a reader takes the set size from the nearest ancestor that has `size_of_set`, never from the item, so a `virtual_list` says `item_count` on itself and its built rows say their index (an explicit value wins). `status` defaults to a polite live region and `alert` to an assertive one (AccessKit/AT-SPI derive none from the role; the alert default is a behaviour change). Tests: 5 Rust tree tests (`access_sets_0_6_11`), `tests/test_a11y_roles_setsize.py` (headless), `tests/test_a11y_roles_setsize_live.py` (private sway + private AT-SPI bus: roles, `posinset`/`setsize`, indeterminate, horizontal/vertical, modal); `tests/atspi_env.py` gained `states` and `attributes`. AT-SPI mapping seen: status bar, spin button, panel (radiogroup), list item (option), list box, tool bar, landmark (navigation, complementary, region), table/row/cell, column/row header, entry (searchbox), combo box, tool tip, scroll bar, notification (alert). Not verified: UIA, NSAccessibility, a real screen reader (Orca), politeness over the bus.

**Every scrollbar aspect is a property; `virtual_list` shares the scroll view scrollbar (P1, for 0.6.11, branch `feat/scrollbar-hooks`, stacked on `feat/two-axis-scroll`):** from the mechanism-only audit (`memory/visual-hooks-audit-2026-11-21.md`): a `virtual_list` ignored every `scrollbar_*` property and painted a fixed 4 px thumb. A scroll view and a list now share one `ScrollbarState` and one geometry, hit test, hover, drag, fade and painter (`engine_core::{Scroller, ScrollbarMetrics, ScrollProp}`), with 24 new properties on both: `scrollbar_radius`, `_track_fill`, `_track_opacity`, `_fill_hover`, `_fill_drag`, `_side_v`, `_side_h` (`"start"`/`"end"` resolve left-to-right in one place, `BarSide::edge`; a bar on the near edge takes the gutter there), `_show` (`overflow`/`always`/`auto_hide`/`never`), `_hide_delay_ms`, `_fade_in_ms`, `_fade_out_ms`, `_hover_delay_ms`, `_fade_easing` (named easings in one table, `engine_core::EASINGS`, for P7), `_gutter_reserve`, `_arrows`, `_arrow_step`, `_lane_click` (`page`/`jump`/`none`), and `wheel_notch`, `key_line`, `page_fraction`, `scroll_smooth_ms`, `scroll_easing`, `page_repeat_delay_ms`, `page_repeat_ms`; `Window.set(reduced_motion=)` (default: the OS) collapses the fades, the smooth scroll and the snap settle to 0. A list that sets nothing keeps its legacy bar; a one-axis scroll view keeps its look, a whole-viewport page and no lane click. Tests: `engine-core --lib scrollbar_hooks`, `engine-render --test scroll_bar_hooks`, `tests/test_scrollbar_hooks.py`; existing scroll tests pass. Unverified: macOS, Windows, KWin and a real OS reduced-motion change (the event path is headless-tested only). Arrows are minimal (a triangle in the thumb colour; no hover or disabled state).

**Hidden layer window on AT-SPI (branch `fix/hidden-layer-a11y`, for 0.6.11):** a `LayerWindow` whose root is `a11y_hidden` still published an empty, unnamed window node (found by tess-shell's AT-SPI test). Every layer surface has its own `accesskit_unix` adapter from creation and AccessKit has no way to unpublish a window while it lives, so tre now names the root after the surface namespace when it has no label (`Tree::build_access_update_titled`, Rust unit test). The node is still there: removing it would mean dropping and recreating the adapter when a root becomes hidden (not built; needs a decision). `active_descendant` over AT-SPI is `StateChanged(focused)` on the descendant, by AccessKit 0.25/atspi_common 0.20, now stated in `docs/guide/accessibility.md`. Not verified on a private AT-SPI bus here.
**`virtual_list` keys, `scroll_to_index` and `scroll_into_view` (feat/virtual-list-keys, for 0.6.11; from the UX spec notes "List" and "Scrollbar and Scroll Container", no TRE-REQ):** a focused virtual list, or a node in one, scrolls on Up/Down (40 dp), Page Up/Down (viewport less 10 percent), Home/End, with the scroll-view exclusions and chaining (`scroll_view_for_key`/`scroll_by_key` hooks; logic in the new `engine-core/src/tree/virtual_scroll.rs`); `Node.scroll_to_index(index, align="nearest")` (`nearest|start|center|end`, `ValueError` for a bad index, align or kind, exact offsets from `item_extent` or the resolved `size_hint` offsets); `scroll_into_view` and focus reveal a built row by the least distance; the row holding focus is kept built when it leaves the window (without it the first Down released the focused row and dropped focus); the `scroll` event now fires for virtual lists for every cause (the wheel and thumb drag did not fire it before). Verified headless on Linux: `engine-core --lib virtual_scroll` 12 passed, `tests/test_virtual_list_keys.py` 23 passed, existing virtual list and scroll view pytest files pass. Not verified: KWin, macOS, Windows, screen readers.
**Two-axis `scroll_view` with the spec scrollbar (UXREQ-001, for 0.6.11, branch `feat/two-axis-scroll`):** `orientation="both"` (opt-in; `"vertical"`/`"horizontal"` unchanged), `scroll_offset_x` (settable, readable, animatable; `scroll_offset` stays the vertical offset), two thumbs drawn only where an axis overflows (lanes stop 12 px short of the corner), the spec numbers as defaults (8 px thumb, 12 px hit strip, 2 margin, 32 min, 12 gutter, 0.60/0.80/1.0 opacity with a 100 ms fade), nine `scrollbar_*` properties, wheel notch 40 px for every scroll view and virtual list (was 20), Shift/sideways wheel per axis, keys per the spec table (Page by viewport minus 10%, Shift+Page sideways; one-axis views keep a whole viewport), lane click that pages and repeats 400/100 ms (engine tick, `Tree::repeat_pages`), per-axis thumb drag and `scroll_into_view`, `scroll` event `x`/`y`. Gutter: taffy's scrollbar gutter switched on for an overflowing axis (percent/inset content ends before the thumb; explicit-size content is the author's). Damage walk takes both thumbs (offsets are `(main, x)` pairs; the block copy still applies). Verified on Linux headless: engine-core 398 tests (22 new), engine-render `scroll_two_axis` (4) plus `scroll_blit`/`scroll_view`/`virtual_list_scroll`/`m95_paint` with `TESS_RE_DAMAGE_VERIFY=1`, pytest `test_scroll_two_axis.py` (29) and 11 existing scroll-related files (217). Not verified: macOS, Windows, KWin, a real pointer/GPU session, reduced motion for the fade (not wired), `docs/api/rust.md` (needs nightly rustdoc JSON; regenerate before release).

**TRE-REQ-024 correction (docs/req-024-kwin, for 0.6.11):** the 0.6.10 click-away recipe (a 1x1 `PopupWindow(grab=True)` under an exclusive-keyboard panel) is sway-only. On a private `kwin_wayland --virtual` the grab takes the keyboard from the panel: `active` False on the panel and True on the popup 9 ms after it is added, `wl_keyboard` enters the popup's surface; with `grab=False` the panel keeps the keyboard but nothing dismisses. By the protocol an `xdg_popup` grab owns the keyboard, so this is inherent; sway keeps focus on an exclusive layer surface. Docs now give an output-sized transparent `LayerWindow` (`keyboard="none"`) as the portable recipe (what tess-shell uses on KWin). No new API; an `outside_press` option or catcher helper would be a TRE-REQ candidate for the maintainer.

**0.6.10 (2026-11-20, branch `release/0.6.10`; not tagged or released until the maintainer says so):** everything merged since 0.6.9: TRE-REQ-022 (`LayerWindow` size `"content"`, `min_size`, `max_size`), 023 (`active_descendant`), 024 (`keyboard_leave` is the `active` event; click-away recipe with a popup grab; no `outside_press` option), 025 (licence notices in the wheel), 026 (`App.on("connection_lost")`, `supports("layer_shell", refresh=True)`), 027 (`Window.announce` keeps call order, one per accessibility update), 006 (gradient `repeat` and `spread`), 011 (`call_soon` queued before `App.run` runs at loop start), #247 and #248 below. Not verified: KWin, Orca/NVDA/VoiceOver, fractional scale, macOS, Windows (#187, #188).

**#247 (PR #318):** timers, `call_soon` and `on_complete` run while every Wayland window or layer surface is hidden. `LoopOptions::on_wake` now also runs for a wake that no window answered with a frame (checked in `about_to_wait`, after the pass's redraws; it ran only with nothing open before), so a callback that queues itself cannot starve the frames (first version ran it on every wake: `test_appearance::test_the_portal_answers_get_and_announces_changes`, whose `call_soon` re-queues itself, timed out 3 of 3); the host's hook drains `call_soon` and runs each window's due timers, animation ticks and completions without drawing (`run_without_drawing` in `engine-py/src/app.rs`). New live test `test_call_soon_and_timers_run_while_the_only_surface_is_covered` (a lone bar under a fullscreen window, private sway, lavapipe): on the old code 15 of 30 posts ran in 3 s covered, now at least 26 with lag under 0.5 s; idle CPU of a still window 0.003 s over 2 s; cross-window redraw, call_soon, thread-handle and timer tests pass. Not verified: KWin, macOS, Windows.
**#248 (PR #319, in 0.6.10; the issue stays open for the maintainer's KWin hand check):** a window with resize pacing (#155) presents at most once per 4 ms (`RESIZE_MIN_INTERVAL`, `ResizePacing::throttle`/`presented` in `engine-render/src/present.rs`; the gate is in the frame closure in `engine-py/src/app.rs`, which waits out the rest, GIL released; skipping the pass starved frames because the loop counts it against `max_frames`). Cause, measured on the real KWin 6.8 + RADV (probe window on HDMI-A-1): steady frames were 60/s windowed, fullscreen and back, but each fullscreen change was a 0.4 s burst of 3,798 (entering) and 4,589 (leaving) `wl_surface.commit` with 20 frame callbacks, about 10,000/s; the Mailbox present of resize pacing never waits and the frame callback is skipped while pacing. Private sway + RADV, new test `tests/test_resize_present_cap_live.py`: 4,821 commits in 0.5 s before, 103/104 after (enter/leave fullscreen). Rust unit test for the gate. Not verified: KWin after the fix, resize smoothness by hand, macOS, Windows.

**0.6.8 (2026-11-15, branch `0.6.8`; not tagged or released until the maintainer says so):** `Window.request_activation_token(callback, app_id=None)` on `Window` and `LayerWindow` (T-051) so a launcher can pass `XDG_ACTIVATION_TOKEN` to the app it starts;
`tab_navigates` on a multiline `text_input` (TRE-REQ-018) so Tab leaves it; fixes: `set(text=X)` with the text already held keeps the caret and selection (T-037), and a `PopupWindow` or `LayerWindow` closed before the compositor
made it now closes (TRE-REQ-019). The rest of the release is test and CI work (the `live-sway` job, the real-session guard, SHA-pinned workflows). Verified on Linux: `cargo test --workspace` 850/0, full pytest in a private
headless sway 1574 passed and 13 skipped (the hand-run set), the token round-trip and the deferred close in sway 1.12; CI full tier on the release PR. Not verified: KWin (does it focus a launched app; does the popup close),
the X11 token path, macOS, Windows (#187, #188), a real IME.

**0.6.7 released (2026-11-11, PR #289, tag `v0.6.7` on `8e57a6ab`, PyPI `tesserae-engine==0.6.7`; installed in a clean Linux venv: row keys, Ctrl+Shift+End, Insert overwrite with its event and a double click all work headless):** a text input's caret keys by visual row (multiline with a `wrap`), Ctrl word and edge keys,
the Insert key with an `overwrite` mode and `overwrite_change` event, and double and triple click selection (TRE-REQ-017). Behavior
changes in every text input: Ctrl+Left/Right/Backspace/Delete go by word, Ctrl+Home/End by the whole text, two quick clicks select a word.
No `wrap` keeps the 0.6.6 keys. Verified on Linux headless; no real compositor or IME. `wrap="char"` is not built.

**0.6.6 released (2026-11-10, PR #286, tag `v0.6.6` on `7327b52a`, PyPI `tesserae-engine==0.6.6`; installed in a clean Linux venv: `wrap` and `overflow` read back and work headless, bad values raise):** `wrap` and `overflow` on a `text_input` (TRE-REQ-016): a multiline input wraps by word
or scrolls sideways, a single-line one scrolls, cuts with an ellipsis or clips, and the scroll follows the caret by the shaped text.
Unset is exactly 0.6.5. Verified on Linux headless and in a private headless sway (pixman); not on a real compositor. Known limit:
in a wrapped multiline input the arrow keys and Home/End move by logical line.

**0.6.5 released (2026-11-07, PR #283, tag `v0.6.5` on `aecc334a`, PyPI `tesserae-engine==0.6.5`; installed in a clean Linux venv: `input_region` reads back and `set` works headless, bad values raise):** `PopupWindow(input_region=)` (TRE-REQ-014): a click in a popup's transparent shadow
margin reaches the window below. `None`, `[]`, rectangles or `"geometry"`; `popup.set(input_region=...)` changes it. Nothing else
changes. Verified on Linux headless and in a private headless sway (pixman); KWin is the maintainer's and the shell session's.
A margin click over the app's own window (the bar included) is that window's, not a dismissal: listen for it and call `close()`.

**0.6.4 released (2026-11-07, PR #279, tag `v0.6.4` on `82617bbe`, PyPI `tesserae-engine==0.6.4`; installed in a clean Linux venv: every new property and method reads back and works headless, `import tre` raises):** TRE-REQ-013, four ways to build a join that grows out of a
shape. `transform_origin` and `corner_style="concave"` (#269); `Shader.animate`, `hit_path`, the `sd_*` shader helpers and
`frame.scale` (#270); `morph="structure"|"strict"` on a path (#271); path templates with `params` and `animate_param`
(#272). Also fixed: an animation started by a timer drew no frames on a live window (found in #272, older than 0.6.4).
One breaking change: a shader may not declare a function named like a helper (`docs/migrating-0.6.md`, `## 0.6.4`).
Verified on Linux headless only (Window pixels, private headless sway frame counts); KWin, the real GPU and a 1.5 scale
on a compositor are the maintainer's and the shell session's. #269-#272 are Done.

**0.6.3 released (2026-11-06, PR #267, tag `v0.6.3` on `6747f257`, PyPI `tesserae-engine==0.6.3`):** `PopupWindow(geometry=)`,
the compositor places a popup's body and not its shadow margin (#266, TRE-REQ-007). Full-tier CI passed on Linux, Windows,
macOS, MSRV and docs; the owner approved the `pypi` gate. Installed from PyPI into a clean venv on Linux (Python 3.14):
`geometry` reads back, defaults to the whole surface, a geometry outside `size` raises `ValueError`, `import tre` raises. Not
run from the PyPI install: a compositor placement. Not verified: the flip on KWin by pixels, compositors that resize a
popup, macOS and Windows (no popups). #263, #264 and #266 are Done. Notes in `docs/migrating-0.6.md`.

**T-019..T-022 (CI and skips, 2026-11-13):** the three reason strings no longer say the tests run in CI (Linux CI has no display, so they never did). New CI job `live-sway`
runs the Python tests inside `tools/sway_live.sh` with lavapipe on every PR that runs Python tests, so the live tests run there instead of skipping. The three `uinput` tests
cannot run in a private sway: the virtual device is read by the real compositor, so a run there drove the maintainer's real pointer and keyboard (my mistake, T-021); they now
skip under `TESS_RE_PRIVATE_COMPOSITOR`. `tools/sway_live.sh` now also unsets `DISPLAY` and points the session bus at nothing: it passed the real X server and bus through, so the plain-`Window()` clipboard tests could reach the real clipboard (D-019). `docs/contributing.md` has "Tests that need hardware or KWin": the 13 skips, why, and one command per group, run by hand.

**T-024 (real-session guard, 2026-11-13):** `tests/conftest.py` removes `DISPLAY` and `WAYLAND_DISPLAY` for the whole run on Linux unless `TESS_RE_PRIVATE_COMPOSITOR=1`
(`tools/sway_live.sh`) or `TESS_RE_ALLOW_REAL_SESSION=1` (the maintainer's hand run), so window and clipboard tests skip instead of acting on the desktop. Finding: with the
real `DISPLAY` stripped 12 tests skipped (`needs an X display`): every earlier \"private sway\" run had run them on the real X server. `sway_live.sh` now starts a private
**TRE-REQ-006 (2026-11-20, branch `feat/req-006`, off `main`, not pushed):** repeating gradients. `engine_core::Gradient` gains `repeat` (f64, default 1) and `spread` (`Pad`/`Repeat`/`Reflect`) through `with_repeat` (`Gradient::new` is unchanged); `resolve` shrinks one pass to `1/repeat` of the span (the linear line, the radial radius, the sweep's turn) and sets peniko's `extend`. `Gradient.linear/radial/sweep(..., repeat=1.0, spread=None)` in Python: `spread=None` is `"repeat"` when `repeat != 1` and `"pad"` otherwise, so a gradient built the 0.6.9 way draws as before (checked pixel for pixel by test); `repeat` must be finite and > 0; `.repeat` and `.spread` getters; `repeat` is interpolated by `animate` (the `animates_to` rule is unchanged: same kind and stop count). vello draws the repeat extend for sweep and radial as well as linear (13 pixel tests in `tests/test_gradient_repeat.py`, headless). Not verified: a real GPU (llvmpipe/lavapipe only), the rounded-corner and stroke paths with `repeat` beyond the fill case in the tests.

**TRE-REQ-026 (2026-11-20, branch `feat/req-026`, off `main`, not pushed):** two additions. (1) `App.on("connection_lost", fn)`: before, a compositor killed mid-run made winit log "Error dispatching event loop", `run()` return and nothing else (checked on a private sway with a window, a layer surface and both: no `closed`, no signal; `run()` swallowed the error as "no display available"). Now `run()` tells a loop that failed after it started (and was not stopped) from one that never found a display: it calls the handler once, then each window and layer surface that was open hears `closed` with reason `"connection_lost"`, then `run()` returns normally. Layers are collected in the shutdown hook because it clears their surface ids first. (2) `supports("layer_shell", refresh=False)`: `layer::supported` was a `OnceLock`, so a "no" was permanent; it is a mutex-guarded cache now and `refresh=True` re-probes (and updates the cache `LayerWindow` creation reads). Test: `tests/test_connection_lost_live.py` kills the private sway under a window and a layer surface, reads one `lost` with the windows still open, then starts a second sway and sees `refresh=True` turn true. Not verified: KWin, GNOME, a compositor that crashes rather than exits, macOS/Windows (winit paths there are different and unchecked).

**TRE-REQ-025 (2026-11-19, branch `feat/req-025`, off `main`, not pushed):** the wheel now ships its third-party notices. `tools/gen_third_party_notices.py` writes `third_party/THIRD_PARTY_NOTICES.md` from `cargo metadata` (the 4xx crates `engine-py` links, licence expression, authors, licence files deduplicated by text; 64 crates ship no licence file and are listed as such) plus tables for the three fonts and the five `auditwheel` libraries; texts in `third_party/fonts/` and `third_party/system-libs/` (Roboto Apache-2.0 and Noto Sans Arabic OFL-1.1 added; the system-lib texts copied from the Arch packages). `pyproject.toml` `license-files` lists `third_party/**/*`. Checked: a local `maturin build` puts all 10 files under `dist-info/licenses/`. `tests/test_licence_notices.py` (3). Not done: `License-Expression` stays `MIT` (the engine's own code); an SPDX `AND` of ~20 identifiers would claim more than a notice file can; CI does not yet run `--check`. Not verified: a manylinux wheel from CI (the five libraries are the ones the 0.6.9 wheel's SBOM named).

**TRE-REQ-011 (2026-11-19, branch `fix/req-011`, off `main`, not pushed):** a `call_soon` made before `App.run(keep_alive=True)` with no window waited for something else to wake the loop (reproduced on 0.6.9: ran at 1.0 s with a later callback). Fix: `app.rs` wakes the loop once from `setup` when no window opens. After: ran at 0.006 s. Tests in `tests/test_call_soon_at_start.py` (2 of 3 fail without the fix; the third guards stop-before-run). Not run: the full suite.

Xwayland (rootless, as a client of the private sway) and gives the command that `DISPLAY`, and its own `XDG_RUNTIME_DIR`, so they run again, privately.

**TRE-REQ-024 (2026-11-18, branch `feat/req-024`, stacked on `feat/req-022`, not pushed):** no new API; the two alternatives, tested. KEYBOARD LEAVE already existed: a `LayerWindow`'s `active` event is `wl_keyboard` enter/leave (`True`, `False`, `True` as a second exclusive surface opened and closed). OUTSIDE PRESS: not built as an option. In a private sway a transparent 1x1 `PopupWindow(grab=True)` hung off an exclusive-keyboard panel is dismissed (`closed`, reason `dismissed`) by a click on ANOTHER APPLICATION's window, the panel keeps the keyboard, and the other application gets no press. A click on a second window of the same application is delivered normally and dismisses nothing (the grab belongs to the client: my first experiment had that wrong). Reasons it is not an option: Wayland gives a client no way to observe a press on another client's surface without taking it, so any catcher (popup grab or a full-output transparent surface) swallows the click, which the request's acceptance ("observed, not swallowed") cannot have; the grab is one-shot; it needs a recent input serial (sway accepted it with none; KWin not verified). `tests/test_layer_focus_live.py` pins both with a virtual keyboard (wtype) and a virtual pointer (`tests/wlr_pointer.py`, never uinput). Not verified: KWin.

**TRE-REQ-022 (2026-11-18, branch `feat/req-022`, stacked on `feat/req-023`, not pushed):** `LayerWindow(size=("content", ...), min_size=, max_size=)`. The root is `auto` on a content axis and laid out unbounded (or to `max_size`); after layout its outer size (padding included, 200x80 inside 16 is 232x112) is converted to surface pixels, rounded up and clamped, and asked of the compositor with a new platform command `LayerController::set_size` (size only, so a margin animation is untouched) when it differs from the last request: one request per change, none for steady content. The frame is held until the compositor's configure arrives (500 ms deadline), so no new content is drawn at the old size. Protocol trace in a private sway: `set_size(1,1)` placeholder, then 232x104, 128, 152, 176, 200 for 3 to 7 rows, once each; the first buffer attached is 232x104, after `configure(232,104)`; no buffer of a new size is attached before its configure. Screenshots taken while rows are added show whole frames (padding intact, whole rows). Found: wlroots lays the surface out at the requested size on the commit that carries `set_size`, one frame before the new buffer, so a centred surface's old content is half a step off centre for that frame (documented; settled it is exact). Not verified on KWin.

**TRE-REQ-023 (2026-11-18, branch `feat/req-023`, not pushed):** `active_descendant` on any node (a Node or `None`, readable and settable, focus does not move, a destroyed target reads `None`, a hidden one is left out of the accessibility update) mapped to AccessKit's active descendant. Probed on a real AT-SPI bus with a virtual keyboard: AccessKit does NOT send `ActiveDescendantChanged` for it; it moves the focused state, so a screen reader sees `StateChanged(focused)` go field -> row 1 -> row 2 -> field while tre's own focus stays on the field. The request's acceptance named `ActiveDescendantChanged`, which this AccessKit (0.25, atspi_common 0.20) only emits for window focus; the live test asserts the focused-state moves instead. Not tried with Orca, NVDA or VoiceOver.

**TRE-REQ-027 (2026-11-19, branch `fix/req-027`, off `main`, not pushed):** `Window.announce` calls made in one loop turn reached AT-SPI scrambled in 0.6.9 (reproduced: six calls gave `A4 A3 A2 A6 A1 A5`, `A2 A3 A1 A6 A4 A5`, `A1 A4 A5 A2 A3 A6` in three runs). Cause: tre put all queued messages in one `TreeUpdate`, and AccessKit keeps the nodes one update adds in a `HashSet` (`accesskit_consumer` `added_node_ids`, `accesskit_atspi_common` `added_nodes`), so the `Announcement` signals leave in hash order. Fix: each update carries the oldest waiting message, and the window keeps drawing frames (`has_pending_announcements` keeps the frame loop active) until the queue is empty. Three runs after: `A1..A6` in order each time. Ordering is per window; windows have separate trees and updates, so order across the windows of one app is not guaranteed.

**0.6.9 (2026-11-16, branch `0.6.9`; not tagged or released until the maintainer says so):** `Window.announce(text, politeness)` (also `LayerWindow`, `PopupWindow`) raises one live announcement through the accessibility tree with no node (TRE-REQ-021); fix: a `LayerWindow.set(...)` made before the compositor made the surface is now applied (TRE-REQ-020). Verified on Linux: `cargo test --workspace` 854/0, full pytest in a private headless sway 1587 passed and 13 skipped (the hand-run set), real AT-SPI `Announcement` signals on a private bus, the Wayland keyboard-mode request seen on the wire; CI full tier on the release PR. Not verified: Orca, NVDA, VoiceOver, KWin, macOS, Windows (#187, #188), a real IME.

**TRE-REQ-020 and TRE-REQ-021 (2026-11-16, branch `feat/req-020-021`, not pushed):** 020: a `LayerWindow.set(...)` made while the surface id was not known (right after `add_window`) was stored but never sent; the created hook now sends the stored configuration (`LayerState.update_early`). Reproduced first with `WAYLAND_DEBUG`: `get("keyboard")` said `exclusive` and the compositor only ever received mode 0 (3 of 3); now it also receives 1. `tests/test_update_before_surface.py` fails 3 of 3 without the fix (keyboard, input region, last of several). 021: `Window.announce(text, politeness)` (also `LayerWindow`, `PopupWindow`). AccessKit 0.25 has no announce call, so each message is an internal live `Group` node under the root, in exactly one update (a label's name comes from its value, so a `Label` was silent): found by probing the real AT-SPI bus. Heard: three `Announcement` signals for "Connected", "Connected", "Battery low" (polite, polite, assertive), with a hidden module present. Not tried with Orca, NVDA or VoiceOver; the vault's two requests are still drafts.

**TRE-REQ-018 and TRE-REQ-019 (2026-11-15, branch `feat/req-018-019`, not pushed):** 018: `tab_navigates` on a multiline `text_input` (default off) makes Tab and Shift+Tab leave it instead of typing a
tab; additive. Checked first: on 0.6.7 a multiline input types the tab and keeps focus, a single-line one lets Tab leave. 019: `PopupWindow.close()` (and `LayerWindow.close()`) before the compositor made the surface was ignored: the
popup was configured and stayed (9,600 red pixels = the 120x80 popup, in a screenshot after), with no `close_requested` or `closed`. The close is now remembered (`LayerState.close_early`) and made when the surface is created.
Verified in a private sway: 0 red pixels after, `close_requested` then `closed` reason `"app"`; `tests/test_close_before_placement.py` fails 3 of 3 without the fix. Not verified on KWin.

**CI/CD brought to the `gh-cicd` baseline (2026-11-15, branch `ci/baseline-pins`, not pushed):** every action in `ci.yml`, `docs.yml` and `wheels.yml` is pinned to a full commit SHA with its release in a comment (checkout v7.0.1, setup-python v7.1.0, upload-artifact v7.0.2, download-artifact v8.0.2, cache v6.1.0, pages v5, softprops v3.0.4, pypi-publish v1.14.3, maturin-action v1.51.0); `docs.yml` and `wheels.yml` run on `ubuntu-24.04` (not `ubuntu-latest`); every job has a `timeout-minutes`; every checkout has `persist-credentials: false`; wheel artifacts keep 7 days and fail if empty (the `pypi` approval can take days); the Pages deploy job alone holds `pages: write` and `id-token: write`; `wheels.yml`'s `publish` and `pypi` jobs need a tag, so a manual run is a rehearsal that builds everything and publishes nothing (it used to reach the `pypi` gate and be cancelled by hand); `.github/dependabot.yml` opens a weekly pull request for each action with a new release. Not changed: what is built or shipped, the CI tiers, the `CI result` job, the macOS and Windows wheel matrices. Not run: `docs.yml` and `wheels.yml` run only on a push to `main` or a tag, so their new pins are first exercised by that run, or by a manual `wheels.yml` run on the branch.

**Directive removed (2026-11-14, the maintainer's word):** the Tesserae Shell Directive is archived (`/home/phil/Projects/Tesserae-Shell-Directive.archived-2026-11-14.md`). `CLAUDE.md` imports only `AGENTS.md`, restored to its pre-directive text (no push without the maintainer's word, merge only on "merge", no full suites without his say-so), plus one rule: a test run must not reach the real session. The `live-sway` CI job, `tests/conftest.py` and `sway_live.sh` stay.

**T-051 (2026-11-13):** `Window.request_activation_token(callback, app_id=None)` on `Window` and `LayerWindow`: an `xdg_activation_v1` token (X11: startup id) for a launcher to pass to an app it starts as
`XDG_ACTIVATION_TOKEN`. No new dependency (sctk 0.19.2's activation module, already in the lock). A layer surface asks through the layer thread with the last input serial and the first seat; an
ordinary window through winit (`ActivationTokenDone`, new `InputEvent::ActivationToken`, answered in request order). `None` when nothing could be asked. Token round-trip tested in a private sway;
whether KWin focuses the launched window is the maintainer's hand check (`docs/contributing.md`).

**T-037 (2026-11-13):** `set(text=X)` on a `text_input` that already holds exactly X no longer moves the caret to the end or clears the selection (a two-way
binding echoing the text after each keystroke made typing in the middle jump to the end). A different text still puts the caret at its end. `docs/migrating-0.6.md`, "After 0.6.7".

**T-015 / T-016 (tests, 2026-11-13):** the tiling-sway tests (`test_a_live_maximize_and_restore_fire_maximized`, `test_live_decorations_and_inset`) skip when
`helpers.on_tiling_compositor()` (SWAYSOCK or a sway desktop), and `test_an_animating_window_is_paced_by_default` skips under a software adapter
(`helpers.software_adapter_pinned()`), each with the stated reason; they still run on KWin and on a real GPU. The IME preview flake was the test, not the
engine: the stand-in input method may only answer the `done` serial it last saw, the old test slept 8 s waiting for a `compose_update` that the first
preedit (a `compose_start`) never raises, so the child (16 s of life) could be gone on a loaded machine. It now waits for each `done`; 12 of 12 runs pass in 2.2 s (was 10.2 s).

**#273 (fixed in the tests, 2026-11-13):** `tests/test_gpu_shared_live.py`'s thirty-window test (0.88 vs 6.32 MiB, limit 1.5) was not a leak. With
partial redraw on (the default) a window whose swapchain can be copied from keeps its last frame: 128 KiB at 200 x 100 on RADV (80 KiB on
llvmpipe), so 29 extra windows add about 3.7 MiB of the 5.4. A headless sway cannot copy from its swapchain, so there no frame is kept and the
test passed by accident. Measured offscreen on RADV with a throwaway probe (no window; `MemoryUsage` hints, 200 x 100): with the kept frame each
extra window adds 267 KiB (a stand-in swapchain image of 133 KiB is the probe's own), without it about 6 KiB. The test now sets `partial_redraw=False`
on its windows so it measures what it claims (the shared renderer); the kept frame is `tests/test_gpu_memory_live.py`'s. Those VRAM tests now skip as
hardware-gated when a software adapter is pinned. Not run: the thirty-window test in an app on the real GPU (it opens windows on the desktop).

**0.6.2 released (2026-11-06, PR #265, tag `v0.6.2` on `84d28fd`, PyPI `tesserae-engine==0.6.2`):** an unsized text node
measures to its content, a fit width is the text plus 2 px (#263), and a change to another window made in a timer or
listener is drawn at once (#264, TRE-REQ-012). Full-tier CI passed on Linux, Windows, macOS, MSRV and docs; the owner
approved the `pypi` gate. Installed from PyPI into a clean venv on Linux (Python 3.14): an unsized text node has a size
(`get("width")` reads `"fit-content"`), `import tre` raises. Not run from the PyPI install: the cross-window draw. Not
verified: macOS, Windows, the shell's own panels. Notes in `docs/migrating-0.6.md`.
**0.6.1 released (2026-11-03, PR #261, tag `v0.6.1` on `f9afdf0`, PyPI `tesserae-engine==0.6.1`):** a `call_soon` callback that
queues itself no longer runs once the loop is exiting (#260, from Tesserae's macOS hang on 0.5.9 to 0.6.0). Full-tier CI passed
on Linux, Windows, macOS, MSRV and docs; the owner approved the `pypi` gate. Installed from PyPI into a clean venv on Linux
(Python 3.14): the callback ran 0 times after the window closed (2 on 0.6.0), `import tre` raises. NOT verified: macOS (the hang
does not reproduce on Linux, and winit's part of the cause is inference). #260 was closed and approved Done by the owner as
verified on Linux only; Tesserae stays on 0.6.0 (with its own stop-at-closed fix) and will not run its macOS test on 0.6.1 for now. Reopen if the hang is seen on macOS. Notes: `docs/migrating-0.6.md`.
**0.6.0 released (2026-11-03, PR #258, tag `v0.6.0` on `a7336bd`, PyPI `tesserae-engine==0.6.0`, repo `mindderivative/tess-re`):**
the Python package is `tess_re` (was `tre`) and the environment variables are `TESS_RE_*` (were `TRE_*`). Breaking, clean
cutover, no alias; the PyPI name stays `tesserae-engine`; notes in `docs/migrating-0.6.md`. The first CI run on the PR failed
on one test fixture the rename had lengthened (`"tre!!"`, fixed in `810d97a`); the second, full tier, passed on Linux,
Windows, macOS, MSRV and docs. The owner approved the `pypi` gate; the first upload under the new trusted-publisher binding
worked. Installed from PyPI into a clean venv on Linux (Python 3.14) and smoke-tested: `import tess_re` works, `import tre`
raises, `TESS_RE_FORBID_REMOVED=1` raises `RemovedError`, a bad shader raises `tess_re.ShaderError`, the default window title is
`tess_re v2`. The wheels for macOS and Windows were built and tested by CI, not run by hand. Known, older than this release:
`tests/test_keep_alive.py` is intermittent (see the #257 section). #257, #245 and #246 were approved Done by the owner.
**0.5.10 released (2026-11-03, tag `v0.5.10` on `4870d3d`, PyPI `tesserae-engine==0.5.10`; a first tag was withdrawn before PyPI to add #253):** batch and tree building (`Window.build`, `Window.apply`, `Node.set_children`, constant-time append, #253), SMIL animation in `svg` nodes (`svg_time`, `svg_duration`, #245) and
occlusion handling (a hidden Wayland window no longer freezes the app, `occluded`, `pause_when_occluded`, #246);
notes in `docs/migrating-0.5.md`. CI note: the Linux jobs are pinned to `ubuntu-24.04` (PR #251), not `ubuntu-latest`:
on 26.04 the `engine-render` GPU tests (llvmpipe) segfaulted and a restored cargo cache pinned pyo3 to the old
image's Python 3.12 (`-lpython3.12` link error), so main's CI was red from 2026-11-02 until then. `docs.yml` and
`wheels.yml` still use `ubuntu-latest` (no GPU tests there). Not verified: macOS, Windows hardware, X11/macOS `occluded`,
a real-GPU sway run. Installed from PyPI into a clean venv on Linux (Python 3.14) and smoke-tested: `build`, `apply`,
`set_children`, a bad spec raising with its path, `svg_duration`/`svg_time`, `occluded`/`pause_when_occluded`. The wheels
for macOS and Windows were built and tested by CI, not run by hand. Follow-ups: #247, #248.
**0.5.9 released (2026-10-27, PR #241, tag `v0.5.9`, PyPI `tesserae-engine==0.5.9`):** the shared GPU device
and renderer (#220, #235), the screen frame's pass-through clicks (`hit_shape`, #236) and
`keep_alive` / `stop()` for the shell (#238); notes in `docs/migrating-0.5.md`. Wheels: manylinux (3.12, 3.13,
3.14, 3.14t, 3.15, 3.15t), macOS arm64 and Windows (3.12 to 3.14), and the sdist. Installed from PyPI into a clean
venv on Linux (Python 3.14) and smoke-tested: version 0.5.9; `hit_shape="painted"` lets a click through a ring's
hole while `"box"` does not; `stop()` is `False` outside a run; `run()` still raises with no window; on a headless
sway a `run(keep_alive=True)` loop with no window ran a `call_soon`, and `stop()` ended it. The macOS and Windows
wheels were built (and the full CI tier built and tested them) but not run by hand.
0.5.8 was released (2026-10-25, PR #230, tag `v0.5.8`, PyPI `tesserae-engine==0.5.8`): LayerWindow for
Tesserae Shell and the GPU-memory work; the notes are in `docs/migrating-0.5.md`. Wheels: manylinux
(3.12, 3.13, 3.14, 3.14t, 3.15, 3.15t), macOS arm64 and Windows (3.12 to 3.14), and the sdist. Installed from
PyPI into a clean venv on Linux (Python 3.14) and smoke-tested headless: version 0.5.8, `LayerWindow`,
`PopupWindow`, `App.outputs`, a snapshot. The macOS and Windows wheels were built but not run.
0.5.7 was released 2026-10-17 (PR #185, tag `v0.5.7`, PyPI `tesserae-engine==0.5.7`);
0.5.6 on 2026-10-09 (PR #167, tag `v0.5.6`).
Tracking lives in the GitHub project Tesserae Rendering Engine (the old
`BUILD_TRACKER_ARCHIVE_*.md` files are the pre-GitHub trackers). Open
issues: #187, #188 (everything that needs Windows or Mac hardware), #189 (X11 file drop
position).

## 0.6.7 (released 2026-11-11)

### #288, caret movement by visual row, word keys, Insert and double click in a text input (TRE-REQ-017, 2026-11-11)

From the vault's `TRE-REQ-017 Caret Movement by Visual Row`, accepted by the maintainer as 0.6.7. **Checked first (headless, 0.6.6):**
Up/Down did nothing in a multiline input without newlines; Home/End went to the logical line; Page Up/Down were ignored; Ctrl+Left/
Right/Backspace/Delete acted on one character (Ctrl was never read: `KeyPressed` carries only Shift); there was no Insert key;
double and triple click only placed the caret. Backspace and Delete (selection, joining lines at a break) already worked.
**Design.** `engine-core` cannot shape text, so a window installs its shaper as `Tree::set_field_rows` (as for `set_text_measure`):
`RowQuery` (`Start`, `End`, `Vertical { down, page, goal_x }`) answered by `TextRenderer::field_rows` from the layout the input paints
(any font, wrapped rows, folds and whitespace/bullet glyphs mapped back). The key logic stays in `dispatch_text_field_key`, so
selection, anchors, `change` and `caret_move` flow as before. `Tree::held` (the window sets it before each event, from the modifiers
`engine-py` already tracks) lets core read Ctrl. **Rows**: `moves_by_rows()` = multiline with a `wrap` set (either value); no `wrap`
keeps the 0.6.6 keys exactly. Up/Down keep a pixel goal column (`goal_x`), the first row goes to the start and the last to the end;
Page keys move by `floor(box height / row height)` rows (`keyboard_scroll` no longer takes them for the scroll view in such an input);
End stops before the spaces a soft wrap fell on (a caret has no affinity here), before a line break on a hard row. **Ctrl keys** work in
every text input, by the existing static-text word rule. **Insert** is a new `Key::Insert` (winit, layer keys, `simulate`, terminal
escape), toggles `TextFieldState::overwrite` (property `overwrite`, event `overwrite_change`, block caret when the shape is the default bar),
overwrite replaces up to as many characters as typed, never a line break, and lets `max_length` through since the text does not grow.
**Clicks**: a double or triple click asks `field_unit_at` (the cluster under the pointer, the row's text) and `select_text_field_unit`
selects by the request's rules; neither starts a drag. **Existing test changed:** `test_multiline_input.py` clicked one input twice
at once and expected a caret; it now advances the clock between clicks. Tests: `tests/test_text_input_keys.py` (32: the acceptance
table, goal column, edges, Ctrl keys, overwrite, clicks, what does not change), 3 in `text_editing.rs`; lib tests of the four crates,
clippy and 264 related pytest pass; not run: a real compositor or an IME. **Not built / decisions:** `wrap="char"`; Ctrl+arrow word
uses tre's existing word (letters, digits and underscore; punctuation run; spaces) not the click's; Shift+Insert and Ctrl+Insert are left
alone; double click on a space or punctuation selects that run.

## 0.6.6 (released 2026-11-10)

### #285, `wrap` and `overflow` on a text input (TRE-REQ-016, 2026-11-10)

From the vault's `TRE-REQ-016 Text Input Wrap and Overflow`, approved by the maintainer. Checked against the code first (headless
snapshot): the request's table is right. A default single-line `text_input` wrapped by word onto six lines; a multiline one drew
one clipped line (`field_max_width` shaped it at `f32::MAX`), and its caret-follow is a monospace estimate in `engine-core`
(`scroll_text_field_caret_into_view`: `font_size * 0.6` a column), which put the caret 41 px left of the box at the End key in
Roboto. **Defaults.** The request asks that unset properties keep 0.6.5, yet also that a single-line input never wraps; those
conflict, so unset keeps today (a single-line input wraps by word), and `overflow` set makes it one line. **Built.**
`TextFieldState` gained `wrap: Option<bool>` and `overflow: Option<FieldOverflow>` (`scroll`, `ellipsis`, `clip`) with
`wraps()`, `clips()`, `follows_caret(focused)`; `field_max_width` shapes at the box width only when `wraps()`; the paint clips for
every input but a legacy single line. **The scroll** needs the shaped text, which `engine-core` cannot have, so
`TextRenderer::follow_caret` computes it from the layout the input paints from (any font, wrapped lines, sticky, clamped to the
text's extent plus a caret) and `engine-py`'s `follow_fields` applies it: after every input event (`text_interaction::process`),
after layout in a live frame and in `Window.snapshot`, and in `caret_rect` and `text_rects`. A hash stamp in the field
(`follow_stamp`) makes a settled input cost no shaping and no frame; a live headless-sway window drew 1 frame at focus and 0
idle. It follows only while focused; an unfocused single-line input shows its start (as a browser's does), a multiline one
keeps its place. `ellipsis` unfocused reuses the text node's cut (`TextOptions { wrap: false, ellipsis: true }`), pixel-equal to
a text node's (tested); it draws no selection over the cut. A multiline input with a `wrap` set uses the exact scroll too; with
none set it keeps the old monospace one. **Known limit.** In a wrapped multiline input the arrow keys and Home/End move by
logical line, not wrapped line (`engine-core` dispatches them without shaped text): a follow-up if wanted. `wrap="char"`
(the request's "later") is not built. Tests: `tests/test_text_input_wrap.py` (19, Window pixels and `caret_rect`),
4 in `node.rs`, 2 in `text.rs`; engine-core/-render/-py lib tests, clippy and 128 related pytest pass; not run: a real compositor.

## 0.6.5 (released 2026-11-07)

### #282, `PopupWindow(input_region=)` (TRE-REQ-014, 2026-11-07)

From the shell session's draft `tests/kwin/TRE-REQ-014-draft.md` (not yet in the vault's `80 Requests`), approved by the
maintainer: with `PopupWindow(geometry=)` (0.6.3) the compositor places the body, but the transparent shadow margin still
took clicks (30 to 40 px around the card on KWin 6.8.2). `input_region` is `None` (default, whole surface), `[]`, rectangles
in the popup's own logical pixels (at most 256, rounded outward as for a `LayerWindow`), or `"geometry"` (the body, or the
whole surface without one); not `"auto"`. It is the one popup setting `set` can change. Built on what a layer surface
already had: `Command::InputRegion` works on any surface of the layer thread, so `set` sends it; at creation
`PopupConfig::input_region` is applied with `set_region` before the first commit (`layer_request` fills it from the live
value, so a `set` made before the popup opened counts). Tests: headless `tests/test_popup_window.py` (5), 2 in
`layer_config.rs`, and three live in a private headless sway (pixman, llvmpipe): a margin click reaches the window below
and a body click reaches the popup (both `[rects]` and `"geometry"`), without a region the margin takes the click (the
control), and with `grab=True` a margin click still dismisses the popup (needs no window of the same app below: a click on
the app's own window is that window's, the protocol's rule for a grab). Not checked: KWin (the maintainer's, with the
shell), touch, a compositor that resizes the popup (the region is not moved or scaled; documented).

## 0.6.4 (released 2026-11-07)

### #269, `transform_origin` (TRE-REQ-013 step 1, part A, 2026-11-06)

From the Tesserae Shell vault's `TRE-REQ-013 Structure-Preserving Path Morph`, approved by the maintainer; filed as four
issues, #269 (transform origin and concave corners), #270 (shader joins), #271 (corner-preserving path morph), #272
(parametric path), built in that order. `NodeTransform::to_affine` always turned about the box centre. It now turns about
`NodeTransform::origin`, a pair of fractions of the box, default `(0.5, 0.5)`; `Node.set(transform_origin=(x, y))`, readable
with `get`, not animated, a bad value is a `ValueError`. The damage hash includes it. Tests: `tests/test_transform_origin.py`
(11, real Window pixels: default centre unchanged, scale about each corner, a quarter turn about a corner, a change after
creation, bad values); `engine-core` and `engine-render` lib tests pass. 
### #269, `corner_style` (TRE-REQ-013 step 1, part B, 2026-11-06)

A concave corner is the box with a quarter disc about its own corner cut away, so a small box with one concave corner is
the fillet between two shapes. `corner_style="round"|"concave"` or a 4-tuple (top-left first, as `corner_radius`) sets
`PaintProperties::corner_concave`; the radius is the corner's `corner_radius`, which animates as before. New
`engine_core::box_outline(w, h, radii, concave, inset)` builds the outline (arcs, not a polygon; the border's is inset and
its notch grows by the inset). It feeds the fill, the border, the clip of an image or shader (`box_path`), the hit test and
the input region (`region.rs`); `GeometryCache::concave_box` caches it and the damage hash includes the flags. An all-round
box still goes through `RoundedRect`, unchanged. A shadow still takes the rounded corners only (documented). Tests:
5 unit tests in `box_shape.rs`; `tests/test_corner_style.py` (13: pixels per corner, a fillet, animating the radius, a
click in the notch falling through, the border following the notch, bad values). Not checked: a 1.5 scale by pixels, a
concave corner on a layer window's input region on a real compositor.

Answers to the request's open questions, from the source: `MORPH_SAMPLES` is 96; the SMIL `d` morph (#245) interpolates the
numbers of equal command sequences, so an svg node keeps its arcs.

### #270, shader joins (TRE-REQ-013 step 2, 2026-11-06)

Branch `shader-joins-270`, off `transform-origin-269`. Three parts, as the request has them.
**A, `Shader.animate(name, to, duration_ms, easing)`.** The uniform animation lives on the `Shader` (shared by its
nodes), as a 0 to 1 `Animated<f64>` progress per uniform, so every easing, springs included, is the nodes' own. A shader
has no window and so no clock: the animation starts at the first `Tree::tick_all` after it was asked for, on that tick's
`now`. Each tree ticks the animations of the shaders it draws, on its own clock (a tree that does not draw
one never starts it). A process-wide registry (`ANIMATING`, weak) only says one is pending, and a counter (`EPOCH`) says a
value moved: a tree remembers the version of each shader it drew and marks itself dirty when one differs, whoever
moved it, so two windows sharing a shader both draw the last value (`two_trees_sharing_an_animating_shader_...`, and the
two-Window pytest; from a review note). `set_uniforms` stops them.
`CrossWindowWake` also wakes an idle window that draws a shader with an animation pending (a shader call touches no tree,
so nothing else would). **B, `hit_path`.** The request asked for `hit_shape="painted"` by alpha on a shader node; alpha
is on the GPU and reading it back each pointer move is no option, so a node takes a path (`PaintProperties::hit_outline`,
in its own pixels) that the hit test and the input region follow. Not animated: a join whose body slides must set it again.
**C, helpers.** `sd_circle`, `sd_box`, `sd_round_box`, `sd_round_union` (an exact circular fillet), `sd_smooth_union`,
`sd_coverage` in the prelude, their names taken (a shader with one of them is rejected: the one breaking change, in
`docs/migrating-0.6.md`). Also `frame.scale` (was the padding field of the `frame` block): `p.px` is physical pixels, so a
shape in logical pixels needs it to look the same at 1.5. `frame_block` gains a `scale` argument.
Tests: `tests/test_shader_animate.py` (13, including the acceptance join: radius 0 to 12, corner filled, circle middle
empty, notch open, and at scale 1.5), `tests/test_hit_path.py` (7), engine-core: tick/dirty/idle (2), a tree that does not
draw the shader is not woken, helpers (1), region (1). Not checked: a window on a real compositor going idle after the
animation (frames drawn 0), the cost per frame of a join shader, KWin.

### #271, `morph="structure"` (TRE-REQ-013 step 3, 2026-11-06)

Branch `path-morph-271`, off `shader-joins-270`. `PathData` gained a second field, `MorphMode` (`Resample`, the default,
`Structure`, `Strict`), which is how a morph *into* that data is made, so an animation's `to` carries it and
`Interpolate::interpolate` needs no context. `PathState::morph` (the `morph` property, path nodes only) is stamped on the
`to` by `Node.animate`. With equal command sequences (`std::mem::discriminant` per element; SVG arcs are already cubics)
`morph_structure` lerps every point, so an arc between two radii is exactly the arc of the lerped radius (a unit test
compares the radius 4 to 20 midpoint to a radius 12 rounded rectangle point for point). Different commands: `Structure`
resamples, `Strict` raises from `animate` before anything changes. Not paired beyond order: a different start point or
winding is the caller's. Tests: 2 in `path.rs`, `tests/test_path_morph_structure.py` (5). Not done: interpolation of the
SMIL `d` morph is unchanged (it was already structural); no morph between a structured and a resampled mid-frame.

### #272, parametric paths (TRE-REQ-013 step 4, 2026-11-06)

Branch `parametric-path-272`, off `path-morph-271`. `PathTemplate` (`path_template.rs`): path data whose numbers may be
`{expression}` holes (numbers, names, `+ - *`, signs, parentheses; nothing else). Evaluating substitutes the numbers into the
text and parses it with `PathData::from_svg`, so the result is exactly the same data written out (a hole is padded with
spaces so a negative value cannot fuse with its neighbour). `PathState` gained `template` and `params: Vec<(String,
Animated<f64>)>`; `PathState::tick` ticks the params and, if one moved or took its last step, `reevaluate`s and `set_now`s
`data`, so damage, hit testing and the input region need nothing. Python: `data` with a `{` is a template, `params` is a
dict (get and set), `Node.animate_param(name, to, duration_ms, easing)` (no `on_complete`), `animate("data")` on a template
raises, `set(data=plain)` ends it. `check_template_changes` runs in `prepare_set` and in `create`, over the state as it
will be after the call, so a missing name or unparsable result changes nothing. Tests: 5 in `path_template.rs`,
`tests/test_path_params.py` (16: values equal the plain path mid-animation and at the end, arcs stay four cubics, set
ends and stops, bad input).
**Bug found while measuring, fixed here:** on a live window, an animation started by a *timer* drew 0 frames. `app.rs` ticks
the animations, then runs the due timers, then reports `any_active` from the tick alone, so the platform did not
schedule the next frame; the animation sat still until another event. Plain `Node.animate` did the same (a rotation
from `Window.after`). It now also counts an animation started since the tick (`animations_started()`, now public). Live
regression test `tests/test_timer_animation_live.py`: 0 frames before the fix, 26 after, 0 idle either side. Not
checked: whether released versions before 0.6.4 had it (the code is older than this branch), KWin.

## 0.6.3 (released 2026-11-06)

### #266, a popup is placed by its body, not by its shadow margin (TRE-REQ-007, 2026-11-06)

From the Tesserae Shell vault's `TRE-REQ-007 Popup Body Geometry` (draft since 2026-10-28; the maintainer said on
2026-11-06 it is needed). A shadow is drawn in a transparent margin inside the popup's own surface, and tre set the
positioner size and `set_window_geometry` to the whole surface, so xdg-shell placed, flipped and slid the margin too.
New `PopupWindow(..., geometry=(x, y, width, height))`, the body in the popup's own pixels, inside `size` (default the
whole surface: nothing changes; a bad one raises `ValueError` naming `geometry`). `get("geometry")` reads it (the whole
surface when none). In `engine-platform` the positioner size and `set_window_geometry` take the body (in xdg-shell the
positioner size IS the window-geometry size), and `PopupHandler::configure` adds the margins back to the compositor's
size (it is the body's), re-sending the geometry for a body the compositor resized; `PopupConfig` gained `geometry` and
validation. `configure`'s `x`, `y` are the body's position; its `width`, `height` stay the surface's.

Checked on headless sway by a screenshot (grim) of a red body inside a 20 px transparent margin, bar at (40, 50), anchor
point (140, 82): with a geometry the body's corner is at (140, 82) and it is 120 by 60; without one it is at (160, 102),
a margin off (the old behaviour, so the harness tells them apart); and with a bar 94 px above the screen's bottom edge
and `flip_y` allowed, the 60 px body stays below the anchor while the same popup without a geometry is flipped above
the bar because the compositor judged the margin too. On this machine's KWin session: `configure` reports the body at
(100, 32) and the surface at 160 by 100 (no pixels read: KWin has no screencopy for grim). Tests:
`tests/test_popup_geometry_live.py` (3, sway with grim), `tests/test_popup_window.py` (headless: default, read-back,
bad geometries), `layer_config` unit test; the 43 existing popup and menu tests pass on sway. Not verified: the
flip on KWin by pixels, a compositor that resizes a popup (`resize_x`, `resize_y`: the margin arithmetic is by
reading), submenus with a geometry (a child's `anchor_rect` is in the parent's surface coordinates, so it includes the
parent's margin: the shell computes it), macOS and Windows (no popups).

## 0.6.2 (released 2026-11-06)

### #263, a text node with no size measures to its content (2026-11-03)

A text node had no size of its own: unset it was 0 by 0, so a centred label wrapped a word to a line and an effect
over it cropped the text (#176, #177), and `"fit-content"` (0.5.7) was the opt-in. Now a text node starts with both
sides fit, and `"auto"` means the same as `"fit-content"` on text (user decisions: both sides, `"auto"` = fit). A
number, a percentage or a calc turns a side off; `width=0` is the old zero. Other kinds are unchanged (a box already
fits its content), and `get` reads `"fit-content"` for a fitting text side, `"auto"` for a box. The default is set at
`Tree::insert` from the style: a side whose style already holds a length or a percentage starts off fit, so a node
made with an explicit size (a Rust caller, `Window.build`, a spec) cannot be both sized and fit.

Also (user): a fit width is the measured text plus 2 px, `FIT_CONTENT_SLACK` in `engine-core/src/tree/layout.rs`,
added before the clamp to the space the parent offers so a tight parent wraps instead of overflowing; the height is
exact; `window.measure_text` is unchanged. Changed: `Tree::insert` (text starts `FitContent { true, true }`),
`node_props.rs` `apply` (an `"auto"` side on a text node stays fit), `fit_size`.

Measured. Tests: of the 458 tests in the 28 pytest files that create text, 1 failed with width-only fit and 2 with
both (the second passed alone); the whole suite with the change: 12 failed of 1,429, 6 of them
`test_text_fit_content.py` (rewritten here). The other 6, each rerun 3 times alone on this branch and on `main`:
`test_gpu_shared_live`'s thirty-window memory test fails 3 of 3 on both (older, windows with no text, 6.3153 and
0.876 MiB); `test_keep_alive` fails in 1 or 2 of its 10 on both (the known two-thread JSON flake); the two
`test_gpu_memory_live` tests failed only because I forced the software adapter, and pass 3 of 3 on the real GPU; the
two corner-surface reservation tests pass 3 of 3 alone on this branch, so they were a failure of the long full run
(an earlier note here, that KWin does not reserve for a corner, was not shown by this and is withdrawn). Cost, 1,000
labels in a wrapping row: first layout 31 ms; one label edited 0.29 ms; **a parent resize, which re-measures every
label, 8.7 ms** against 8.8 ms for `main` with an explicit `"fit-content"` and 0.3 ms for `main` unsized. So the
default costs what the opt-in did, about half a 60 Hz frame per 1,000 labels on a resize, which is why it is worth
a per-node measure cache if a shell with many labels shows it; none was added. Slack: a one-line label boxed at the
measured width, rounded up, plus 0 to 4 px, compared with a very wide box for wrapping and lost ink: 798 combinations
(bundled and system fonts, fractional sizes, five scripts) gave 0 failures at every slack including 0. A negative
control then found the detector is not blind: at -1, -2 and -3 px, 319 to 321 of 400 labels clip. A wider run (two
families, both alignments, letter spacing 0.3 and 1.5) found 0 wraps at slack 0 and 2, and 73 ink differences at
both, all with `text_align="center"` (a centred label in a differently wide reference box lands on another subpixel
offset, so its ink count differs without anything being cut), none in the left or end aligned cases. So on Linux
headless the 2 px is a margin the user chose for other platforms and renderers, not a measured minimum; the tests pin
the literal 2 and use `FIT_CONTENT_SLACK`, so they fail if it is removed. Not verified: macOS, Windows, a fractional
display scale (the probe ran at 1.0), any renderer but this one. Docs: `docs/guide/text.md`, `nodes-and-layout.md`,
`shaders.md`, `reference/properties.md`, `reference/window.md`, the `FitContent` and `measure_text` comments, and a
0.6.2 section in `docs/migrating-0.6.md`. The owner said this is a patch release at most, so the stamps read 0.6.2
(0.6.1 is already on PyPI); the version files are not bumped, that is the release step. Tesserae's schema and tests
may expect `get("width")` to read `"auto"` for an unsized text node; it reads `"fit-content"` now.

### #264, a change to one window made in another window's callback is drawn (TRE-REQ-012, 2026-11-06)

From the `tess-shell` code session (mailbox, write-up and repro in its `tests/kwin/`): a node set in window B during a
timer or listener of window A was not drawn until something else woke the loop; its workaround was a queued no-op
`call_soon` after every change. Reproduced first on headless sway (llvmpipe) on unmodified `main`, with the shell's repro
and then with my own probe over 12 processes (a timer of A sets B's fill 8 times, 250 ms apart): **5 of 12 processes drew
none of the changes at once** (each waited for the next timer, 250 ms, the last 950 ms), the other 7 drew every one in
1 ms. One run of the shell's repro showed `1501, 1, 1, ...`: its first change sets a colour B already has (no change, no
frame), so that number is the script's, not the engine's; the failure is the per-process pattern above.

Cause: `run_layer_frames` draws each layer whose `needs_frame` is set, in `HashMap` order, which differs per process, and
clears the flag; a change made to B inside A's frame (a timer, a listener) sets nothing for B. If B was already handled in
that pass it waits for the next unrelated wake. `CallQueue::drain` already wakes the loop after it runs a `call_soon`, for
exactly this reason; timers and listeners had no such wake. Ordinary windows have the same hole. Fix: `Tree::is_dirty`
(a read that does not take the flag) and, in `engine-py`'s frame callback, a guard (`CrossWindowWake`) that at the end of
every window's frame wakes the loop once if another window's tree is dirty and no wake has been sent for it since it last
drew (`WindowRuntime::wake_sent`, cleared where a window really draws, after the occluded early return). Edge-triggered
on purpose: a window that is changed but cannot draw (occluded, or a surface the compositor withholds frame callbacks
from) stays dirty, and waking for it every frame would spin the loop.

Measured after: 16 of 16 processes drew all 8 changes in 1 to 2 ms (the same probe). A surface under a fullscreen window
changed 90 times in 3 s: 0 frames drawn, 0.01 s of CPU, the same as `main`. Two layers idle: 0.000 s of CPU in 3 s on
both. Test: `tests/test_cross_window_redraw_live.py` (6 processes, 5 changes each; fails on the old code, passes with the
fix) on headless sway and on this machine's KWin session (real RADV): on KWin the old code fails it and the fix passes.
Also run: the hidden-window and occlusion live tests, `test_thread_handle`, `test_exit_requeue`, `test_timers` (27 pass),
`engine-py` lib tests (62), `engine-core` tests, fmt, clippy `-D warnings`, and 24 window, layer, popup, timer, listener
and keep-alive test files under sway: 358 passed, 5 failed, none from this change: `test_window_controls` and
`test_window_titlebar` live (sway tiles the windows; they pass on KWin), and three `test_keep_alive` tests, which fail
2 to 3 of 10 in each of 3 runs on `main` as well, with a different set each time (the older two-thread JSON print
flake). Not run: the full suite, macOS, Windows, KWin with the shell's own panels (its test is the shell's). The shell
can drop its `SurfaceManager.wake` workaround once it has a build with this change.

## 0.6.1 (released 2026-11-03)

### #260, a callback that queues itself no longer outlives the last window (2026-11-03)

From Tesserae (its #297). On macOS `App.run()` did not return after the last window closed while a
`call_soon` callback queued itself again, on 0.5.9, 0.5.10 and 0.6.0 (0.5.8 returned). Tesserae bisected it on
GitHub's macOS runners and a `faulthandler` dump of the hung run showed the main thread inside its tick. The
mechanism, by reading the code: 0.5.9 (#238) runs the host's queued callbacks on every wake while no window is
open, and `CallQueue::drain` wakes the loop once more after running anything, so a callback that queues itself
makes a chain of wakes that goes on after `exit_if_empty` has asked the loop to exit. Fix: the `Wake` handler in
`engine-platform` does not run `on_wake` once `event_loop.exiting()` is true, so the chain cannot start. A
keep-alive loop with no window still runs its callbacks (it is not exiting).

Measured on Linux (llvmpipe, a probe that counts a self-queuing 5 ms callback): it ran 2 more times after the
window's `closed` event before, in 3 of 3 runs, and 0 times after, in 5 of 5; the same on 0.6.1 installed from
PyPI into a clean venv. Linux returned in both cases, so the hang itself is not reproduced. Not verified: macOS,
and that winit 0.30's macOS `exit()` really stalls while wakes keep arriving (the half of the cause that is
inference). Tesserae has stopped its own tick at `closed`, so it does not depend on this; it stays on 0.6.0 and will
not run its macOS test without that workaround on 0.6.1 soon. #260 was closed Done as verified on Linux only
(2026-11-03); reopen it if the hang is seen on macOS. Test: `tests/test_exit_requeue.py` (fails on the old code with
`2 == 0`). The existing `test_keep_alive.py` still has its intermittent two-thread JSON "Extra data" failure
(older, see #257).

## 0.6.0 (released 2026-11-03)

### #257, the namespace `tre` becomes `tess_re` (2026-11-03)

The Tesserae projects share one prefix so their names cannot collide: `tess_re` (this engine), `tess_ui`,
`tess_el`, `tess_dl`, `tess_shell`. Decisions (user): clean cutover in 0.6.0 (no alias, no fallback to the old
names), `TRE_*` to `TESS_RE_*`, thread names unchanged (`tre-gpu-wake`, `tre-timer-wake`, `tre-appearance`,
`tre-layer`), PyPI name unchanged. What changed: `python/tre/` is `python/tess_re/`; `module-name` is
`tess_re._core`; the exception module in `create_exception!` is `tess_re`; imports and names in tests, examples,
tools, docs and CI; 18 environment variables (`TRE_GPU_MEMORY` and the rest, listed in
`docs/migrating-0.6.md`); the engine's own message text and GPU debug labels say `tess_re`; the default window
title is `tess_re v2`. Version 0.6.0 in `Cargo.toml`, `pyproject.toml` and `Cargo.lock`. Left alone on purpose:
`archive/` (frozen v1), this file's history, the `BUILD_TRACKER_ARCHIVE_*` files, `docs/migrating-0.3.x` to `0.5`,
`AGENTS.md` and `.claude/` prose, and thread names. The repo URLs were updated after the owner renamed the GitHub repo
to `mindderivative/tess-re` (same day; `origin` now points there).
One wording change beyond the rename: `RemovedError` now says "is removed in 0.3.5" without the package name, because
the package had another name at 0.3.5. The 0.3.5 migration gate in `_removed.py` checks the module's own name, so it
cannot be copied into a project still on `tre`.

Checked: `maturin develop --release`; `import tess_re` works and `import tre` raises `ModuleNotFoundError`; a wheel
installed into a fresh venv imports from site-packages, `TESS_RE_FORBID_REMOVED=1` raises `RemovedError`, a bad shader
raises `tess_re.ShaderError`, `Window().get("title")` is `tess_re v2`; mypy strict and stubtest clean;
`mkdocs build --strict`; `cargo fmt --check` (after `cargo fmt`, the longer name moved a few lines), clippy
`-D warnings` on the four crates; `cargo test -p engine-core --lib shader` (13), `-p engine-py --lib` (62) and the
`engine-render` tests `shader_fill` and `hidpi`, `engine-core` `anchored` and `node_size`; pytest
`test_removed`, `test_tests_for`, `test_shader`, `test_keep_alive` on llvmpipe. Not run (standing rule): the full
suite and `tools/verify.sh`, CI does it on the PR. Not caused by the rename: `test_keep_alive` fails intermittently
with a JSON "Extra data" error (two JSON lines on one line, from its `log()` printing on two threads). It failed in
2 of 3 runs here and in 3 of 4 runs on `main` at 0.5.10 (built in a separate worktree), so it is older than this
change; not fixed here. Not verified: macOS, Windows, a real-GPU run.

## 0.5.10 (released 2026-11-03)

### #253, batch and tree building: `Window.build`, `Window.apply`, `Node.set_children`, O(1) append (2026-11-02)

From the shell's TRE-REQ-009. Measured first (medians, release, llvmpipe, detached): create 0.68 us, `set` 0.33 us,
`add_child` 0.63 / 2.76 / 10.93 us a call at 1k / 5k / 20k siblings: linear in the sibling count, so N appends were
quadratic (`content_len` walked every child, `try_add_child` scanned `contains`, `insert_child` walked again).
Stage 0 fixed it: `content_len` is the child count minus the open layers that are this parent's children (layers sit
last), no `contains` scan for a child with another parent: 0.13 / 0.09 / 0.12 us. The cycle check and `check_pair`
stay. Finding that shaped the rest: layout already runs once per frame, not once per `set` (1,000 sets + one frame
0.42 ms), so no `batch()` was built. `Window.create` was split into `prepare_node` (every check and parse, no side
effect) and `make_node` (spawn, insert, apply); `Node.set` into `prepare_set`/`run_set`. `build` (new
`window_build.rs`) reads the nested dict iteratively (depth cap 256), prepares every node, then makes them (terminals
last; a failing spawn or a canvas `draw` that raises destroys what was made) and attaches in spec order: a bad spec
makes nothing, spawns nothing, calls no `draw`. `apply` prepares every `(node, props)` pair, then applies in order.
`set_children` validates, detaches dropped children as `remove()` does, moves listed ones in place. **Honest speed:**
`build` of 3,100 nodes 5.3 ms against 4.9 ms per-node, `apply` of 1,000 entries 0.33 ms against 0.33 ms: they save
calls, not time; the reason to use them is the all-or-nothing check. `tools/bench_tree_build.py` is the by-hand
benchmark (no CI assertion). Tests: `tests/test_build.py`, additions to `tests/test_structure.py`, a Rust unit test
for the append. Example `examples/build_tree.py`. Not run: Windows, macOS, a terminal in `build` (the terminal path
is by reading).
Review fixes (independent reviewer agent): `apply` allows one `shader` entry (the cycle check reads the tree as it is,
two shaders in one batch could read each other); `set_children` moves the listed nodes before detaching dropped ones
(a dropped child holding a kept one was never collected), refuses open layers, checks liveness between detaches and is
no longer quadratic in its checks; `build` returns a phase-2 error as `create` raises it (a failed shell is an
`OSError`, a `draw` that raises keeps its type), caps a call at 1,000,000 nodes and builds error paths lazily. Not
fixed (older, not this issue): `add_child`/`insert_child` do not refuse a node that is an open layer.

### #245, SMIL animation in svg nodes: `svg_time` and `svg_duration` (2026-11-01)

From the shell's TRE-REQ-008 (animated Material Line Icons, 1,216 of 1,218 use SMIL). `usvg` ignores
`<animate>`/`<set>`/`<animateTransform>`, so an svg node drew one static frame. Built as a time-sampled render:
`engine-core/src/svg_smil.rs` reads the SMIL once (`roxmltree`, already in the lock through `usvg`; now a direct
dependency, so `Cargo.lock` changed and CI runs the full tier), and for a time `t` patches the evaluated
attribute values into a copy of the document text, which the existing `SvgDocument::parse_full` draws.
`SvgState` gained `timeline`, `time: Animated<f64>`, `fonts` and the last sample's text hash (an identical
sample is not parsed again). New node properties: `svg_time` (seconds, animatable with `animate`, set restarts
at 0 with a new `svg`) and read-only `svg_duration` (`None` for an indefinite repeat, `0.0` without animation).
`Tree::reparse_svgs` now takes the fonts instead of a closure. Subset: animate, set, animateTransform
(rotate/translate/scale); dur, begin clock offsets, to (from the parent attribute), values, keyTimes, repeatCount,
fill freeze/remove; stroke-dashoffset, opacity, fill-opacity, d (equal command sequences, else holds the first
value), r, cx, cy, x, y, stroke-width, transform (replaces). Everything else is ignored.
Measured: 30 looping icons re-sampled every frame, 0.22 ms per frame (CPU, release); an idle window 0.0% CPU;
one looping icon on headless sway + llvmpipe about 30% of a core (software drawing; no GPU run). A live grim
screenshot of `examples/svg_smil.py` on headless sway differed between two moments. tre has no occlusion
handling, so a hidden window keeps redrawing while `svg_time` animates. Correction to the issue text:
`Window.snapshot(time=)` is the shader clock, not the animation clock; tests use `window.advance(ms)`.
Tests: `tests/test_svg_smil.py` (8), 8 unit tests in `svg_smil.rs`, example `examples/svg_smil.py`.
Not run: Windows, macOS, a real GPU, the full suite (standing rule).

Overnight pass (2026-11-02): on KWin 6.8 (real session) with AMD RADV, a looping icon costs 4.0% of a core against 3.2%
for a plain rotation animation of the same node, 30 icons 6.8% against 5.2% (rotation), an idle window 0.0%: the
sampling adds about one percentage point, drawing the frames is the rest (`/tmp/req008/svg_cpu.py`). An independent reviewer
agent read the branch; fixed: `from` was ignored; a negative `begin` dropped the animation; a `<!DOCTYPE>` gave no
timeline (usvg reads one); a trailing `;` in `values`/`keyTimes` dropped it; `fill="freeze"` with 3 x 0.1 s showed the
first value (float error in `active / d`); arc flags in a `d` morph were interpolated and compact `011` flags mis-read;
`animateTransform` without `type` is `translate`; `svg_color`/`svg_images` restarted a running animation (now keeps
the time; only an explicit `svg` restarts); `svg_time` given with `svg` in one call was reset (now `late`); `svg_time`
rejects negatives and bools; a non-finite `svg_duration` is `None`; fonts refresh on timeline documents too.
Not fixed: a `style=` or CSS rule overriding the animated attribute, `href` targets, `%`/`em` base values.

### #246, occlusion: a hidden window no longer stalls the app, and an `occluded` state (2026-11-02)

Raised by #245 (a looping icon keeps drawing unseen), then measured on headless sway + llvmpipe before any
design: a window on another workspace costs 0 CPU (the vsync acquire/present blocks), but the blocked call holds
the one thread every window and the GIL: a second, visible window stopped animating (identical screenshots) and a
Python thread printed nothing for 50 s. `present_mode="low_latency"` avoids the block but spins every core
(~380%). A layer surface under a fullscreen window did the same (0 heartbeats in 3 s). Cause: tre never called
`Window::pre_present_notify()`, so on Wayland `winit` kept delivering redraws while the compositor withheld
frame callbacks. Fix: `pre_present_notify()` before `present` (winit then holds a window's next redraw until its frame
callback), the loop stays in `Wait` on Wayland instead of polling (`platform_name`), and for layer surfaces
(no winit window) `LayerController::request_frame/frame_pending` ask `wl_surface.frame` themselves, answered
in the layer thread's `CompositorHandler::frame` (`LayerEvent::FrameDone`), and `run_layer_frames` skips a layer
with a callback out. Measured after: hidden window 1 tick in 5 s, visible 94-129 per 4 s, back on screen as
before; the visible window and Python threads keep running; a covered bar keeps the app at full heartbeat.
New: window state/event `occluded` (winit `Occluded`, X11 and macOS only; a minimized window reads true, no
event) and `pause_when_occluded` (default True): an occluded window skips prepare/draw/present and returns
`false` from its frame, so animations are not ticked meanwhile (values follow the clock; `on_complete` runs on
return), and it redraws everything when shown. Changes `InputEvent::Occluded`, `WindowEventType::Occluded`,
`PlatformEvent`-side nothing. Tests: `tests/test_hidden_window_live.py` (2, sway; the first fails on main with 4
heartbeats of 12), `tests/test_occluded.py` (3). Ran: engine-core/platform lib tests, 129 headless layer/window
tests, the whole live layer suite on sway (50 passed, 3 skipped). Not run: KWin, a real GPU, macOS, Windows, real
X11 (the `occluded` path is unverified; XWayland under sway sends no Occluded), the full suite. The stage 3
fallback heuristic (no callback for N ms) was not needed on Wayland and was not built. Review follow-ups: one rule picks the poll/wait
decision for windows and layers (`PerWindow::polls`); an unoccluded window is marked dirty so it redraws whole; the
layer test also asserts the bar draws again after uncovering (grim) and a disabled/re-enabled output resumes. A
tried `clear_pending` on configure made a covered bar freeze the app again (any forced draw while hidden can
block on the full swapchain), so it was not kept; a configure waits for the callback like any frame. Both live
tests fail on a main build (4 and 0 heartbeats of 12). Layer live suite plus popup/layer/occluded: 149 passed, 3 skipped.

Overnight pass on KWin 6.8 (real session, AMD RADV, no compositor changes except switching to virtual desktop 2 and
back, and minimizing one probe window): the freeze is **not reproducible on KWin with main either** (heartbeats
8.6/s hidden vs 10/s with the fix, a Python thread never starves). Counted with `frame_stats()["frames"]` per
phase (an earlier note here, from CPU% alone, said KWin keeps drawing minimized windows: wrong): a **minimized
window drew 23 frames in 8 s with the fix against 255 on main**, and the visible second window ran at 60/s (498 in 8 s)
instead of 32/s (255), because the hidden one no longer competes for the vsync; a window on another virtual desktop
used 0.4-0.6% CPU against 3.1%. A bar under a fullscreen window keeps being shown by KWin and drawing (498 frames in
8 s, as visible). `restore()` cannot un-minimize on Wayland, so the probe window stayed minimized. Separate finding,
also on main: a fullscreen window counts about 480 frames/s on KWin (#248). Probes: /tmp/req008/kwin_run.py (phases visible/hidden/shown,
heartbeat thread + /proc ticks). An independent reviewer agent read the branch: its real findings were fixed
(`FrameDone` overwrote a held-back frame request: now `|=`; resize pacing skips the frame-callback gate so the
#155 low-latency resize is not slowed; docs corrected: `on_complete`/timers do run on frames that happen, a
minimized window reads occluded but does not pause). Known and documented, not fixed: with every Wayland window
hidden, timers and `call_soon` wait (they run in a window's frame); filed as a follow-up. The suspected
`call_soon`-loss on a static layer could not be reproduced by a test (it passed on the old code too), so no test
was kept for it.

### #243, clipboard read and write from a LayerWindow, proved on KWin (2026-10-28)

The `shell` session asked which data-control protocol tre binds and whether any test proves a `LayerWindow`'s
clipboard works on KWin, not only sway. Answered from the source: `wl-clipboard-rs` 0.9.4 (under arboard 3.6.1)
binds `ext_data_control_manager_v1` first and `zwlr_data_control_manager_v1` second; KWin 6.8.1 offers only the
ext one (checked with `wayland-info`), headless sway offers both, so the sway tests already exercised the ext path.
There was no KWin test. A one-shot by hand passed, then `tests/test_clipboard_layer_live.py` was built: one tre
process (a transparent, click-through 8 x 8 `LayerWindow`, no keyboard) writes and another reads, both with
`DISPLAY` unset and asserting it (arboard silently falls back to the X11 clipboard when Wayland setup fails, so a test
with `DISPLAY` set can pass without proving data-control). Three tests: a unique token, multi-line unicode text, and a
later write from a second process replacing the first. The previous clipboard text is saved in memory (never printed;
failures name lengths) and put back. It overwrites the real clipboard, so on a real desktop it needs
`TRE_LIVE_CLIPBOARD=1`; `tools/sway_live.sh` now exports `TRE_PRIVATE_COMPOSITOR=1` (a private compositor has its own
clipboard) and the test runs there unasked. Results: 3 pass on KWin 6.8.1 (the clipboard's hash was the same before and
after) and on a headless sway (RADV); 3 skip on the real session without the opt-in. Observed on KWin: after the writer
exits the text stays on the clipboard (a manager, presumably Klipper, takes it over); without one it would go with the
writer. Not covered: images, the primary selection, Ctrl+V into a focused field on KWin (no key injection there).

## 0.5.9 (released 2026-10-27)

### #238, keep-alive and LoopHandle.stop() (2026-10-26)

TRE-REQ-005 from the Tesserae Shell vault (written by the `shell` session, confirmed by the maintainer,
reviewed against the code first). The shell must stay up with no window and quit cleanly. Built:
`App.run(keep_alive=True)` (a `run()` argument, not an `App` option) and `LoopHandle.stop() -> bool`.
`engine-platform`: `LoopOptions { keep_alive, on_wake }` (a new last argument of `run_windowed_multi_with`),
`PlatformEvent::Stop` and `EventLoopWaker::stop`, and one `exit_if_empty` (moved from the Linux-only module to the
shared impl) for the eight places the loop could exit. `stop()` closes every window and layer surface without
asking, each hearing `closed` with the reason `"stopped"`, then the loop returns; it applies to a running loop only
(`False` before or after a run, and nothing is remembered). **Four things the request did not know**, found by
reading the loop and measuring: (1) `call_soon` did not run with zero windows: the queue is drained inside a window's
frame and `Wake` only requested redraws, so a hook (`on_wake`, used only when nothing is open) drains it. (2) The
idle loop busy-spun a core: it starts in `ControlFlow::Poll` and only a window's frame set `Wait`; `about_to_wait` now
sets `Wait` when nothing is open (measured 5.0 s of CPU in 5 s before, 0.01 s after). (3) `tre-gpu-wake` woke ten
times a second polling an in-flight counter even with no GPU work; it now sleeps on a condition variable until a
frame is submitted (`wait_while_idle`, `notify_flight`). (4) Python signal handlers do not run on an idle loop (a
handler ran 2 s late, when a `call_soon` gave the main thread Python), so a window-less shell cannot quit on
SIGTERM with `signal.signal` alone; the documented recipe is `signal.set_wakeup_fd` plus a watcher thread calling
`stop()` (tested). Remaining idle wake-ups: about two a second from the D-Bus library's worker thread
(`blocking-1`, behind the OS-preference watcher every tre app has); not chased, none from tre's own threads.
`examples/keep_alive.py` is the shell skeleton (a bar per output, quit on a real SIGTERM, run with a signal from outside to check). Tests: `tests/test_keep_alive.py` (10: raises without it; `stop()` outside a run; `call_soon` and `stop()` with no
window; a stop asked early does not end the next run; idle CPU and engine-thread wake-ups; SIGTERM recipe; `stop()`
with windows open and a vetoing listener; closing the last window with and without `keep_alive`; on a headless sway,
output hot-plug through the last output with a bar added from `output_added`), and `gpu_flight_wait.rs`. They pass
on a headless sway (three runs) and on KWin 6.8.1 (9 of 10; the hot-plug test needs a sway to unplug outputs). The
platform, engine-render (335) and 462 Python tests that open windows pass. Not tested: hot-plug on KWin; a real
unplug of a physical monitor; non-Linux (keep-alive is cross-platform code, run only on Linux).

### #236, pass-through clicks on the unfilled parts of a frame (2026-10-26)

For the shell's screen frame (a ring with convex outer corners, concave inner fillets and joins). Two
gaps, both fixed. (1) `Tree::input_region` could not represent a hole: `strip_extent` kept one
`[min, max]` x-span per polygon per band, so a ring's two sides became one span across its cut-out. It
is now `shape_spans`: a shape is a set of contours (a path's sub-paths, each its own contour); a band is
split at every vertex height, the edges across each slice are sorted and paired by the non-zero winding
rule, and a span runs from the left edge's furthest-left reach to the right edge's furthest-right reach over
the slice (exact, since the interval at each height varies continuously). Rounded outward as before, so
the region never loses a drawn pixel. Convex shapes give the same rectangles (all 321 old engine-core tests
pass unchanged). (2) A path node was hit and measured as its box. New `hit_shape` on a path, `"box"` (the
default, so nothing changes) or `"painted"`: the fill region (colour or gradient, non-zero rule) and the
stroke (half the width either side, round caps and joins, as painted), in the node's transform, view box
and padding, used by pointer events and by `input_region="auto"`. The fill and the stroke outline are
separate shapes so their windings cannot cancel; a path with neither takes no clicks. Decisions taken as
recommended in the issue: default `"box"`, `auto` follows `hit_shape`, svg and canvas-fill left out, the 2 px
band contract. Tests: 10 engine-core tests (ring, concave notch, stroke-only line, nothing painted,
transform, a shape thinner than a band, a rounded frame at caps of 256, 40 and 12 rectangles) and a randomized
check over 40 rounded rings that every pixel whose centre is painted is covered (also at a cap of 40),
8 Python tests (`tests/test_path_hit_shape.py`), and two live tests: a rounded frame on a layer window passes a
click outside a convex corner, in the interior and inside a concave fillet, and takes the ring and the
fillet's body (`test_a_painted_path_frame_passes_clicks_...`), and the same frame at `hit_shape="box"` takes
the interior as before. They pass on a headless sway (three runs) and on KWin 6.8.1 (`TRE_LIVE_INPUT=1`, which
moves the real pointer). Cost: a 400 x 400 rounded frame is a few dozen rectangles; the earlier estimate for
a 4K ring was 66. Not done: the cap fallback is tested (bands widen to 40 and 12 rectangles) but a frame with
many joins at 4K has not been measured on a real output; `svg` nodes; a fill-based canvas hit test.

### #235, windows share one renderer and the bundled fonts (2026-10-26)

Measured first, on top of #220 (`/tmp/scale.py`-style probes, RADV, private headless sway, 1, 10, 25, 50
windows): each window still cost 4.3 MiB of process memory, about 1.6 MiB of reported video memory and 9 to 12 ms,
and idle CPU was 0%. Text content made no difference. Taken apart with throwaway tests: `WindowRenderer` alone
4.2 MiB and 9 ms (`vello_gpu::Renderer` builds its pipelines, gradient cache and atlases per renderer, and
cannot share them), `TextRenderer::new` 3.2 MiB (it copied every bundled font with `to_vec`), everything else
nothing. Built: `SharedRenderer` (`engine-render`; the vello `Renderer` + `Resources` behind an `Rc<RefCell>`),
`FrameRenderer::sharing`, `WindowRenderer::sharing`; `gpu_share::renderer_for` hands the loop's windows one
renderer per shared device and surface format (thread-local, weak, freed with the last window);
`TRE_GPU_RENDERERS=per-window` opts out. `resources_mut` now returns a guard (36 call sites changed). The bundled
fonts are shared as `'static` data. Safe to share because a vello renderer follows the size it is asked to
render and writes its buffers when work is submitted, which each window's frame does before the next
starts. Result (medians of three, 200 x 100 windows with text): 50 windows hold 98 MiB of process memory
(310 before, 532 with a device each), device memory in use 5.0 MiB (15.1), a window adds 0.14 MiB (4.3);
10 windows draw in 257 ms (319). The 50-window open times were noisy. **Not explained:** the process's
reported video memory at 50 windows (107 MiB) did not change; the allocator holds 32 of it, the rest is
outside it, probably swapchain images. Tests: 3 pixel tests (`shared_renderer.rs`: two windows of different
sizes and content, drawn in turn through one renderer, byte for byte the same as with their own, text
included; holders; `new` shares nothing), the whole `engine-render` suite (334 tests, damage-verified), 2 live
tests (thirty windows use what one does; the variable brings the cost back), 579 Python tests on the
windows that open real surfaces on RADV, the live layer, popup and overlay tests, and the two window-manager
tests that fail on sway pass on KWin (they fail the same with sharing off). Not tested: other GPUs, windows
with different surface formats at once, Windows and macOS.

### #220, windows share one GPU device (2026-10-26)

`GpuState::new` used to make a `wgpu` instance, adapter, device and queue per window. Now `Opened::new`
(`crates/engine-py/src/app.rs`) takes the process's shared handles when there are any
(`gpu_share.rs`: a `Weak` registry, so the device goes when the last window closes, and a lost device
is never handed out again) and otherwise makes them and publishes them. A window whose surface the
shared adapter cannot present to (`Adapter::is_surface_supported`, a second GPU) gets a device of its own.
`TRE_GPU_DEVICES=per-window` restores one device per window. `wgpu` keeps one lost callback and one error
handler per device, so `GpuHub` (`engine-render/src/gpu_watch.rs`) installs them once and keeps a short
log; each window has a `GpuWatch` that reads it from where it joined and counts its own submissions
for the stall watchdog. Consequences: a GPU error is reported to every window on the device (once each;
`wgpu` cannot say which window's draw caused it), and when the device is lost every window on it hears
`gpu_lost` before the run ends (a first version delivered it only to the window that polled first; the
live test caught that). `frame_stats()["memory"]` is the device's, so windows read the same numbers, with
a new `shared_device` key.

Measured (`tools/vram_probe.py`, AMD RADV, a private headless sway, real VRAM from `/proc/self/fdinfo`):
1 window 31.0 MiB VRAM / 13.4 GTT; 2 windows 31.0 / 14.8; 5 windows 31.0 / 16.0. Before: 44.1 / 24.2 and
83.2 / 51.2; `TRE_GPU_DEVICES=per-window` reproduces those. Time until five windows have each drawn a
frame: about 285 ms against 334 ms (three runs each), so roughly 12 ms a window: the rest is each
window's own renderer (pipelines and caches), which is not shared and is the next step.

Tests: 3 new integration tests on a real device (a loss reaches every window's watch and a window that
joins later does not replay it; an error reaches each window once; submissions are counted per window), 2
unit tests of the log, one of the setting, and `tests/test_gpu_shared_live.py` (five windows hold about
what one does; the variable brings the old cost back; every window draws and reads the same device
memory; a lost shared device is heard by all three windows and ends the run). Also run on the private
sway with RADV and with llvmpipe: the memory, frame-stats, health, snapshot, popup, layer and
add-window tests, and the layer live tests that mix ordinary windows, bars, overlays and popups. Not
tested: a second GPU (the fallback to a device of its own is in the code, not exercised), NVIDIA and
Intel, Windows and macOS (this machine is Linux with AMD), and the stall watchdog with several windows.

## 0.5.8 (released 2026-10-25)

### CI tiers (2026-10-25)

`ci.yml` now has three tiers, picked by a `plan` job running `tools/ci_plan.py`: **docs** (only documentation
changed: `mkdocs build --strict`, the generated Python API page is current, agent-doc and version checks; CI never
built the site on a PR before, only `docs.yml` after the merge), **partial** (code changed: fmt, clippy and tests for
the changed crates and every crate that depends on them, dev-dependencies counted; then the extension build,
mypy, stubtest and the Python tests that cover the change, or the whole suite when a lower crate changed or a file
is named by no test; Linux only) and **full** (the workspace version moved, `Cargo.lock`, `rust-toolchain.toml`,
the root `Cargo.toml` or `ci.yml` changed, the `full-ci` label, or a manual run: the old jobs unchanged, on
Linux, Windows and macOS, plus MSRV, examples and the docs build). A partial run also runs the examples that relate to the change (they name what changed, or share a word with the
changed file's name) plus `showcase.py`, `layout.py` and `animation.py`; the full tier runs all of them and the docs
tier none. A `CI result` job passes when every job
that ran passed. Not asked for, so say if you disagree: the build-config files send a change to the full tier
(a dependency bump can break Windows or the MSRV without a line of Rust changing), a PR label can force full, and
a PR's older run is cancelled when it is pushed again. Tested: 35 planner tests (`tests/test_ci_plan.py`), the
planner on real history (a docs commit, the merge that touched `engine-render`, v0.5.7 to HEAD), the docs job's
commands and a partial run's pytest selection locally, `actionlint` on all three workflows. **Not tested until a
PR runs it:** the workflow on GitHub itself.

While wiring this up I found a bug I had introduced in `tools/tests_for.py` a few hours earlier: a refactor dropped
the loop that adds the tests a changed Rust source file names, so it printed no test suggestions for Rust
changes, although I had reported it working (I had checked the version before the refactor). Fixed, and
`tests/test_tests_for.py` pins it.

### Documentation gaps closed after the release (2026-10-25)

Found by checking each docs page for the new features after 0.5.8 shipped. Added: `examples/popup_menu.py`
(a menu and a submenu as `PopupWindow`s; headless-safe, and run on a private headless sway), listed in
`docs/examples.md` and linked from the menus guide in place of the old pointer to `tests/data`; an
`exclusive_edge` section in the bars guide; a note in `installation.md` on what layer surfaces need (a
Wayland compositor with the layer shell; the wheel loads `libwayland-client` and `libxkbcommon` at run
time, checked with `readelf` and `strings` on the PyPI wheel) and the wheel example now names 0.5.8; a
"Layer surfaces and popups" section in `architecture.md`; a line each in `README.md` and `docs/index.md`;
a "Helper scripts" table in `contributing.md`. Fixed a stale claim in the bars guide that margin animation
was not built. `tools/gen_rust_api.py` now also documents the public items of `engine-platform`'s `layer`,
`layer_config` and `outputs` modules (it listed only crate-root re-exports), and drops a type listed twice.
`docs/api/rust.md` regenerated. `mkdocs build --strict` passes.

### The release pass (2026-10-25)

The shell gaps the hand-off listed were closed where they could be: `PopupWindow` was run on KWin 6.8.1
(placement, outside-click dismissal, item click, submenu, and the flip above a bottom bar; that last
test needed `TRE_LIVE_BOTTOM_INSET=40` because the desktop's Plasma panel sits under a bottom bar), a
live test now covers a cancelled `close_requested` that slides the bar out and then closes it (KWin and
sway), and a headless test covers `reduced_motion` and `high_contrast` on a `LayerWindow`. Not
closable here, and written into the hand-off as untested: transparency and paste on KWin (their tools,
`grim` and `wtype`, are wlroots-only), Orca, a real input method, text crispness at 1.5x. The 143
"0.5.7" stamps on work that landed after the tag were re-stamped to 0.5.8 with
`tools/restamp_version.py` (134 lines changed; only lines naming an issue that was not in 0.5.7, or in
the docs and stub; PLAN.md and LOG.md untouched). The version moved to 0.5.8 in `Cargo.toml`,
`pyproject.toml` and the four `Cargo.lock` entries; the 0.5.8 section of `docs/migrating-0.5.md` and the
hand-off were brought up to date.

## After 0.5.7, in order (now 0.5.8)

### Helper tools for the agent (2026-10-25)

Instructions moved to `AGENTS.md` (`CLAUDE.md` is `@AGENTS.md`). New in `tools/`: `check_agent_docs.py`
(keeps `CLAUDE.md` an import; run by `verify.sh`), `graphify_agents.py` (applies `graphify claude
install` to `AGENTS.md` and the hooks, after a graphify upgrade), `board.py` (board status, and card
moves with a guard on Done), `check_version.py` (the version agrees in `Cargo.toml`, `pyproject.toml`
and the four `Cargo.lock` entries; `--pypi` checks the version is free), and `status.sh` (one-screen
state, now with the branch chain). Later the same day: `branches.py` (local branches as a tree: commits over the parent, merged,
pushed) and `tests_for.py` (the clippy, cargo and pytest commands that cover the changed files, picked by
name match; prints only), and `tools/generate_tracker_artifact.py` was removed as a duplicate of the
`build-tracker` skill's copy. Tested against the real repo and board, and against broken fixtures; `board.py --comment`
was not exercised, since it posts publicly.

### More helper tools (2026-10-25)

Added to `tools/`: `with_adapter.sh` (pin RADV, llvmpipe or the wgpu fallback adapter for a command),
`sway_live.sh` (a private headless sway for the live tests: starts it, exports `WAYLAND_DISPLAY` and
`SWAYSOCK`, runs the command, exits sway by pid), `pr_chain.py` (status of a branch stack and its PRs;
push, open, retarget with close/reopen for CI, wait, merge, cleanup, all dry-run unless `--yes`),
`wrapup.py` (what LOG.md, docs, the board and the memory entity are behind on, plus a draft memory
line), and `graphify_refresh.sh` (runs `graphify update .` only when a source file is newer than the
graph; registered as a `Stop` hook in `.claude/settings.json`). `board.py` gained `create` (an issue into
Backlog or Ready). Checked: `sway_live.sh` ran two real live tests on sway with `with_adapter.sh lvp`
and left no sway behind; `pr_chain.py status` and every dry run against the real repo; `wrapup.py` on
this branch; the hook's check and rebuild by hand. Not run: `pr_chain.py` with `--yes`, and `board.py
create` without `--dry-run`, because both would write to the public repo. The `Stop` hook itself has not
yet been seen to fire in a session.

### Project skills reviewed and revised (2026-10-25)

The three skills added in `71adab8` (`pixel-test-triage`, `release-checklist`, `perf-profiling`)
were reviewed and revised. `perf-profiling` now lists the live measurements (`frame_stats()` stages
and `memory`, `profile_nodes`, `start_trace`), `TRE_GPU_MEMORY=performance` as a comparison setting,
and that `acquire_ms` under vsync is waiting, not work. `pixel-test-triage` sizes flaky re-runs by
failure rate (about 20 for a 1-in-6 flake) and says to report a test, branch or version that does not
exist. `release-checklist` pre-flight asks when the named branch or version is missing.

### KWin corner reservation re-checked (2026-10-25)

The Tesserae Shell ADR/request note listed "KWin shows no reservation for a corner surface" as
unresolved, with a late-measurement candidate. Re-run on the real KWin 6.8.1 session: a
`("top","right")` 120x28 surface with `exclusive_zone=28` and `exclusive_edge="top"` shortens a
maximised window from 1012 to 984 px, the same at 1, 3 and 6 s after the surface maps; the
`"right"` edge and no-edge cases of `test_a_corner_surface_reserves_space_on_the_edge_it_names`
also pass. The KWin skip is removed from that test, and the reference and hand-off no longer say
KWin lacks it. Cause of the first reading not found.

### Hand-off corrected (2026-10-25)

`docs/design/layer-window-shell-handoff.md` now says `PopupWindow` (#223) and small GPU memory
blocks (#219) exist, that the overlay menu is kept but is not the efficient route, and that
`PopupWindow` was not run on KWin.

### #223, `PopupWindow` (2026-10-25)

A window whose role is `xdg_popup`, parented to a `LayerWindow` (through
`zwlr_layer_surface_v1.get_popup`) or to another `PopupWindow`. The layer thread's `Role` enum is
`Layer | Popup{parent}`; the popup's `xdg_positioner` takes size, anchor rect, anchor, gravity,
constraint adjustment and offset; `grab` uses the serial of the last press/key/touch. `configure`
carries `x`, `y` (the compositor's placement after any flip), a dismissed popup closes with reason
`"dismissed"`, a missing or closed parent with `"failed"`. sctk's `delegate_xdg_shell!` wants a
`WindowHandler`, so `XdgWmBase` and the decoration manager have manual `Dispatch` impls.

Found while testing: the grab dismisses on a click outside the *client*, not on another surface of
the same client (that is the protocol), so a headless test that clicks on the app's own backdrop
window sees no `popup_done`. The live tests click the bare desktop. Verified on headless sway
(placement, flip above a bottom bar, outside-click dismissal, item click, submenu); not yet on KWin.

### #219, small GPU memory blocks by default (2026-10-25)

A window's device (and the headless snapshot device) now asks `wgpu` for `MemoryHints::MemoryUsage`
(blocks of 8 to 64 MiB) instead of the default 128 MiB blocks: `gpu_memory.rs`.
`TRE_GPU_MEMORY=performance` restores the old reservation. On the measured machine a small window
went from 211 to 31 MiB of video memory. Tests run for this change only: the unit test of the
mapping, two live tests that read a window's own memory from `/proc/self/fdinfo` (default under
100 MiB; the variable brings back more than 100 MiB extra), and the snapshot tests (they use the
other device site).

### #221, no kept frame for a window that redraws in full (2026-10-25)

`GpuState::new` takes the window's `partial_redraw` and makes the persistent target only when it is
on and the surface can be copied into (`copyable`, now kept on `GpuState`). `WindowRenderer::set_persistent`
makes or drops it live; each frame checks the setting, and `window.set(partial_redraw=...)` now marks the
tree dirty so an idle window makes the change. Measured: a 2400 x 1400 window 54.4 MiB with the
kept frame, 38.4 MiB without. Dropping it live did not lower the driver's count (AMD, 4 s). Tests: a
Rust pixel test (give back, draw in full, make again, partial exact) and a live fdinfo test.
`partial_redraw_active` now means "the surface allows it and the setting is on".

### #222, allocator totals in `frame_stats()` (2026-10-25)

`frame_stats()["memory"]` (and `StatsHandle.read()`) reports `allocated_bytes`, `reserved_bytes`,
`blocks` and the five `largest` allocations, from the window's `wgpu` allocator report. `FrameStats`
keeps a clone of the window's `Device` (set where the window's `GpuState` is made, for windows and
layer windows alike) and builds the report when the stats are read, so a frame costs nothing extra.
`None` before the window opens or on a backend without an allocator report. Tests: the empty
case, and a live window.

### #207, why a small window holds about 210 MB of VRAM (research, 2026-10-25)

Measured per process from `/proc/<pid>/fdinfo`: a 200 x 100 window 211 MiB VRAM and 73 MiB GTT, each
extra window about 193 MiB more. tre allocates under 1 MiB of it; the rest is `wgpu`'s allocator,
which on `request_device` reserves 192 MiB (device blocks of at least 128 MiB, host-visible ones
of 64 MiB; `MemoryHints::Performance`, the default) and tre makes a device per window. With
`MemoryHints::MemoryUsage` the same window is 31 MiB (a bar 18, two windows 44, a 4K overlay 177)
and a 900-box animated scene's frame time is unchanged (15.2 to 15.3 ms mean over three runs each).
At 4K the part that scales with pixels is the driver's four swapchain images plus tre's
persistent target (about 19 bytes a pixel); `desired_maximum_frame_latency` and the present modes
do not change it. One GPU (an AMD integrated GPU, RADV); other hardware unmeasured. Throwaway edits
and the probe program were reverted; kept: `tools/vram_probe.py` and `docs/design/vram-per-window.md`.
Findings are filed as Backlog issues; nothing built.

### #195 closed; the hand-off for Tesserae Shell (2026-10-25)

All six phases of #195 and the follow-ups #199, #200 and #201 are done and on `main`.
`docs/design/layer-window-shell-handoff.md` is the hand-off for the shell side: what shipped,
how each of the request's acceptance criteria stands (met, replaced, not tested), what differs
from the request, the compositor facts (KWin 6.8.1 does not reserve space for a corner surface),
the costs, and what was never tested. It also adds a live hot-plug test (`output_added`,
`output_updated` and `output_removed` fire on sway).

### #200, AccessKit tree for layer surfaces (2026-10-25)

A layer surface is now published to screen readers. `accesskit_winit` needs a `winit` window, so
each layer surface gets an `accesskit_unix::Adapter` of its own (Linux-only dependency, already in
the lock through `winit`, same features); the spike's question, whether the adapter assumes a
toplevel, is answered: it does not, and a bar appears as one more window of the application. The
adapter's handlers run on another thread, so they only post a `PlatformEvent::LayerAccess` and the
loop thread answers: `request_initial_tree` returns `None` and the loop calls `update_if_active`
with `build_access_update` (the closure windows use, keyed by the layer's minted id; held back
until the surface is open), the tree is refreshed after each layer frame, an `ActionRequest` goes
to `on_access_action` and asks for a frame, and the layer thread's keyboard focus event feeds
`update_window_focus_state`. Verified through AT-SPI with no change to the desktop's accessibility
settings: `tests/atspi_env.py` builds a private environment (two throwaway `dbus-daemon`s with no
service directories, a stand-in `org.a11y.Bus` made with `dbus-fast`, the real `at-spi2-registryd`)
and `busctl` plays the screen reader: the application, the bar's window and a `Save` push button
(role 43) appear, a `DoAction` click reaches the app, and a changed label shows up. Passes on sway
and KWin. Not tested: the window-focus state (a headless sway has no keyboard focus without a
virtual keyboard), a real screen reader (Orca), and screen positions (Wayland gives an application
none). The bar's window node has no name yet.

### #199, input-method (IME) preedit on layer surfaces (2026-10-24)

A `LayerWindow`'s text input now works with an input method. The layer thread binds
`zwp_text_input_manager_v3` (optional) and makes one text input for the seat (at start, not when
a keyboard appears: a headless compositor has no devices). The compositor's `enter` / `leave` say
which surface has the text-input focus; the frame pass sends the focused field's caret box
(logical px) and password flag through a new `LayerController::set_ime`, and the thread `enable`s,
sets the content type (password: `sensitive_data` and `password`), the cursor rectangle, and
`commit`s, or `disable`s. `preedit_string`, `commit_string` and `delete_surrounding_text` are held
until `done` (`layer_ime.rs`, a pure state machine, unit tested) and then become
`InputEvent::ImePreedit` and `TextInput`, as the winit path does: the old preview cleared, the
commit, the new preview. No input method is installed here and wiring one into KDE would change
the desktop's input settings, so the live tests use a **stand-in input method on a headless sway**
(`tests/wlr_input_method.py`, `pywayland`, bindings generated from the vendored input-method v2
XML; it also keeps a virtual keyboard, because a sway with no keyboard device gives no window the
keyboard focus): activation on focus, a preview shown, replaced and cleared, a commit landing as
text, and the password and plain content types all pass. Not run: a real input method (fcitx5,
ibus), KWin's path (its text-input needs a virtual-keyboard input method configured in KDE),
surrounding text (not reported; `delete_surrounding_text` is ignored).

### #201, exclusive_edge: tre binds the layer shell itself (2026-10-24)

`LayerWindow(exclusive_edge=...)` and `set(exclusive_edge=...)` now work: a corner-anchored surface
reserves its `exclusive_zone` on the edge it names (a clock at the top right with
`exclusive_edge="top"` shortens a maximised window; `"right"` narrows it). Option (a): tre binds
`zwlr_layer_shell_v1` at version 5 itself and makes its own `zwlr_layer_surface_v1`
(`layer_surface.rs`, on the `wayland-protocols-wlr` 0.3.12 already in the lock), replacing the
toolkit's `LayerShell`, `LayerSurface`, `LayerShellHandler` and `delegate_layer!` (the toolkit
shared with `winit` binds only up to 4): the bind, the `set_*` requests, the `ack_configure`
before the app hears of a `configure`, destroy on drop. A v4 compositor still opens the surface
and a `warning` event says the edge is ignored. The protocol cannot clear an edge, so
`set(exclusive_edge=None)` on a surface that has one raises. Live: sway (32 passed, 3 skipped,
the corner reserves on the named edge and nothing without one) and KWin (26 passed, 9 skipped).
**(Corrected 2026-10-25: KWin 6.8.1 does reserve for a corner surface, see the entry below; the
"no reservation" reading made here was wrong.)**

### KWin versions of the region, drag and menu live tests (2026-10-24)

The `input_region`, `drag_margin` and overlay-menu live tests now also run on KWin, through
`/dev/uinput` (`TRE_LIVE_INPUT=1`, moves the real pointer): `tests/uinput_device.py` has a
`Pointer` with the same interface as `wlr_pointer.Pointer` (and Escape), the tests pick the
backend by compositor, the window below is maximised (KWin floats a new window small), and the
drag targets are computed from the output's size. 12 of the 14 ran green on the first KWin run;
`[]` click-through failed once and passed on every rerun (the window below was not ready; the
test now waits a second). Real bug found: **a `drag_margin` drag did nothing on KWin**, because
an absolute pointer (a tablet, a VM's, a remote desktop's, a uinput absolute device) sends no
relative motion, and the drag only listened to it when the protocol exists. The drag now uses the
surface-local position until relative motion actually arrives. Still sway-only (they read pixels
with `grim` or need its output commands): transparent pixels, paste, unplug, 1.5x scale, margin
animation, the bottom-bar flip.

### #206, popups: the overlay route (6a, 2026-10-23)

Phase 6 of #195, stage 6a: a menu for a bar's button on a transparent full-screen overlay
`LayerWindow` (`input_region="auto"`, `keyboard="exclusive"`) with `show_layer` menus, mapped
only while the menu is open. No new API; one engine change: while a dismissible or modal layer
is open `input_region="auto"` takes the whole surface, since otherwise the outside click that
dismisses a menu fell through to the window below and the menu never closed
(`Tree::has_input_grab`). Live on headless sway (virtual pointer, `wtype`): dismiss on outside
click (consumed, not passed on), on Escape, item click, flip above a bottom bar, a submenu, a
click reaching the window below when no menu is open, and an open menu draws 0 idle frames.
Measured: about 212 MB VRAM per mapped window on a 720p output and about 333 MB on 4K (about
210 MB is a fixed per-window cost, the rest scales with pixels), released on close; the menu is on
screen about 140 ms after the click on 4K. Verdict: the overlay route works and `PopupWindow` is
not needed yet, if the overlay is created on demand. Guide: `docs/guide/menus-from-a-bar.md`;
example: `examples/layer_menu.py`.

### #205, margin animation and `drag_margin` (2026-10-20)

Phase 5 of #195: stage 5a, margin animation; stage 5b below.

Stage 5a: `LayerWindow.animate("margin_top" | "margin_right" |
"margin_bottom" | "margin_left", to, duration_ms, easing, on_complete)`. The four margins are
`Animated<f64>` values ticked in the window's frame pass; a changed rounded margin goes to the
layer thread as a margin-only command (one cheap commit, no other property re-sent). The loop
is woken by its alarm every 8 ms while a margin moves (no spinning, no buffer drawn). Same
easing and `on_complete` as `Node.animate`, `animation_end` on the root, retargeting from the
current value, `set(margin=...)` cancels and snaps, `advance(ms)` runs it headless. Frame passes
now tick to the instant the loop turn began (`engine_platform::turn_instant`), so windows
animating together read one time. Live on headless sway (read back with `grim`): a 0 to 300 px
slide in 800 ms is smooth (about 6 px per 16 ms), monotonic, and `on_complete` lands on time.

Stage 5b, `window_region="drag_margin"`: a primary press on such a node of a `LayerWindow` (same
exclusions as `"drag"`) tells the layer thread to follow the pointer. The deltas come from
`zwp_relative_pointer_v1` (exact however the surface lags; sctk already has the binding), or
from the surface-local position when the compositor lacks it (can overshoot a little). The
anchored edges' margins change, clamped to the output, one margin-only commit per input
frame, no Python; on release `moved` carries the final `margin` and the window's own margin
record and animation state follow it. A running margin animation stops where it is when a drag
starts. `drag_margin` raises on an ordinary window; `"drag"` still raises on a layer window.
Live on headless sway with a virtual pointer: the margins follow a drag exactly, and stop at the
far and near output edges. The surface-local fallback is not run live (sway has the protocol).

### #204, `LayerWindow.input_region` (2026-10-20)

Phase 4 of #195. `input_region` (constructor and `set()`): `None` (whole surface), `[]`
(nothing, so clicks fall through), rectangles in logical pixels (rounded outward, at most 256),
or `"auto"` (the shapes of drawn, hit-testable nodes). `click_through=True` is `input_region=[]`
on a `LayerWindow`; the two disagreeing raises. The layer thread builds a `wl_region` and
commits it at once, so an idle surface needs no frame; `"auto"` is recomputed after each
layout, only grows while something animates, and snaps exact when it ends. **Behaviour change
for every window:** hit testing now follows `corner_radius` / `corner_radii` (a click in a
clipped-away corner no longer hits the node; masks and `clip_children` are still ignored), so
what the compositor passes and what tre accepts agree. New: `Tree::input_region` (bands of 2 px
or more, at most 256 rectangles, never less than drawn). Tests: pure region and hit tests in
engine-core, headless Python tests; live click routing on sway needs `wlrctl` (not yet run).

### #203, live checks on KWin and sway (2026-10-20)

Ran the live LayerWindow suite on KWin and on a headless sway 1.12 (`WLR_BACKENDS=headless`,
wlroots). Found and fixed on sway: `configure` fired twice for one size (sway re-sends it;
now it fires only on a change); a bar's `closed` after an unplugged output said `compositor`
(the compositor closes the surface before it removes the output; the reason is now settled
after a roundtrip, so it says `output_removed`); `LayerWindow.get("scale_factor")` was 1.0
at any scale (now the surface's scale). `output=None` now picks the output at (0, 0), else the
first by name, instead of the compositor's alternating choice. New live tests: `output=None`
lands on the origin output, unplug, 1.5x scale, transparent pixels (`grim`), and paste (`wtype`, `wl-copy`),
all sway only. Paste was a real gap: the clipboard went through XWayland only, so on a session with
no X server a paste into any window did nothing (`read_clipboard()` was `None`); `arboard`'s
`wayland-data-control` feature now reads and writes it through the compositor (KWin and wlroots offer
it). Not yet run: touch, other GPUs, labwc, the fullscreen frame-callback check.

### #202, outputs as objects (2026-10-19)

Phase 3 of #195. `tre.Output` (frozen: name, description, x, y, width, height, scale_factor,
transform; equal and hashable by name), `App.outputs()`, and the events `output_added`,
`output_removed`, `output_updated` through `App.on` / `App.off`. Position and size are logical;
`scale_factor` is the effective mode-over-logical ratio. `outputs()` takes a fresh short-lived
connection each call (not a live list). Output events come from the layer thread, so they need
a compositor with the layer shell; outputs present at start are not "added". `App.simulate`
drives the handlers headless. `examples/outputs.py` runs on both a real session and headless.
Verified: `tools/verify.sh --cross` passes (1219 tests); live on KWin (HDMI-A-1, DP-1).

### #198, `LayerWindow` (2026-10-19)

Phase 2 of #195 (TRE-REQ-001 from Tesserae Shell), built on the spike's verdict (go on I2):
`tre.LayerWindow`, a `Window` whose Wayland role is a layer surface, for bars, panels, docks
and OSDs. Design in `docs/design/layer-window.md` ("As built" lists the differences), reference
in `docs/reference/layer-window.md`, guide in `docs/guide/bars-and-panels.md`, example
`examples/layer_bar.py`.

- *Platform* (`engine-platform`): `layer_config.rs` (the settings and the protocol's rules,
  validated with no compositor, 7 tests), `layer.rs` (the layer thread: a second event queue on
  `winit`'s `wl_display`; pointer, touch, keyboard, cursor shape, fractional scale, outputs by
  name), `layer_keys.rs` (the keymap through `xkbcommon-dl`, 3 tests), `layer_loop.rs` (the
  surfaces inside the loop, with ids minted from `WindowId::from(u64)`), `LayerHooks` for the
  host.
- *Python* (`engine-py`): `LayerWindow(namespace, *, layer, anchor, size, exclusive_zone, margin,
  keyboard, output)` extending `Window` (which gained `subclass`), `set`/`get`/`close`, the
  refused window keys, `UnsupportedPlatform`, `tre.supports("layer_shell")`, events `configure`,
  `output_changed`, `warning` and `closed` with a reason; the surface is made from raw
  handles (`GpuState` takes a `SurfaceSource`), drawn by `WindowRenderer` unchanged.
- *Checked on KDE Plasma 6.8 (RADV)*: a bar maps and a maximised window is exactly its
  `exclusive_zone` shorter; two bars (one per output) and an ordinary window run in one app; a
  bar added to a running app and closed; an idle bar draws 0 frames and uses 0.0% of a core; an
  unknown output raises from `run()` listing the real ones; with real pointer, scroll and keys
  (a virtual `uinput` device, `TRE_LIVE_INPUT=1`): enter, click, wheel, key and leave reach a
  node, `keyboard="none"` gets no keys, and a bar moved off the screen by a negative margin
  gets no pointer events.
- *Found on the way*: a first version crashed at exit because `winit` destroys its Wayland
  connection when the loop returns (shutdown now runs from `exiting`); and a layer frame
  asked for as "the OS requested it" never skipped an unchanged frame (52 frames in 5 idle
  seconds; now 0).
- *Tests*: `tests/test_layer_window.py` (35, headless), `tests/test_layer_window_live.py` (8;
  5 run on any Wayland session with the layer shell, 3 need `TRE_LIVE_INPUT=1` and
  `/dev/uinput`); `tools/verify.sh --cross` passes.
- *Not done*: `exclusive_edge` (protocol v5, the toolkit binds v4), IME and AccessKit on layer
  surfaces (follow-ups), `input_region`, outputs as objects, margin animation and drag, popups
  (phases 3 to 6 of #195), a 1.5x output, and a compositor without the layer shell (X11 and
  headless raise or build as documented).

### #196, the layer surface spike (2026-10-18 to 19)

Phase 1 of #195 (TRE-REQ-001 from Tesserae Shell). Verdict: **go, on I2**: layer
surfaces on a second event queue of the `wl_display` `winit` already owns. The full
findings are in `docs/design/layer-surface-spike.md`; the prototypes stay on the
unmerged branch `layer-surface-spike` (`spikes/layer-surface/`). Short version: a
layer surface maps and keeps its exclusive zone; `WindowRenderer` already draws on any
surface and drew a real tre scene on it; real pointer, scroll and keyboard events
reached `Tree::dispatch`; a `winit` window and a layer surface shared one connection
with no deadlock, both seats delivering every surface's events, so each side must
filter by surface; negative margins, a 1 px reserver and a `-1` painter behave as the
request needs on KDE Plasma 6.8. Not shown: touch, IME, cursor shape, AccessKit, a 1.5x
output and output removal.

### #132, touch: rotation, swipe, the slops (2026-10-18)

Built and tested with simulated fingers (as #113 was), the recognizer's arithmetic in
`engine-core/src/gesture.rs` (6 new unit tests) and the events in
`tests/test_touch_extras.py` (13).

- *Momentum:* nothing to add. A pan that lifts mid-flick already coasts the scroller
  under it (0.5.4: an exponential decay from the release velocity), and an app that
  takes the pan gets `velocity_x`/`velocity_y` on `ended` to do its own.
- *Rotation:* a `rotate` event (`rotation`, `rotation_delta` in radians, positive
  clockwise on the screen) from the same two fingers a pinch uses, once the line
  between them has turned past 0.12 rad (about 7 degrees); the first event carries
  the whole turn so far so the steps add up. A turn across the +/- pi branch cut is a
  small step. It comes with the pinch; a pure pinch sends none.
- *Swipe:* a `swipe` event (`direction` by the larger axis, `velocity_x`/`y`,
  `total_x`/`y`) right after a pan's `ended` when it lifted at 600 px/s or more after
  40 px or more. `GestureConfig` holds the three thresholds.
- *Slop:* `window.set(touch_slop=...)` (get too; default 10) sets the tap/long-press
  wander in layout pixels. Layout pixels are already device-independent (a scale
  factor of 2 does not shrink them), so the issue's "physical size" is only
  reachable with a monitor size, which winit 0.30 does not give; the setting is the
  app's lever for dense screens. Documented as a limit.
- *Touch-target slop:* `window.set(touch_target_slop=...)` (default 0, off). A touch
  that lands off every listening node (`click`, `pointer_down`, `tap`, `long_press`,
  `pan`, `swipe`, `pinch`, `rotate`, `touch_start`) goes to the nearest listening
  node whose layout box is within the slop; its touch events and the pointer press
  that stands in for the finger go there (the press at the nearest point of its box,
  while the finger stays within the slop), so a near miss clicks. A touch on a
  listening node is never pulled to another. The box is the layout box, before any
  transform. Off by default so nothing changes for existing apps.
- *Not run:* a real touch screen (none on the dev machine); Windows touch and the
  macOS trackpad pinch are #187 and #188.

### #133, OS file drag and drop on X11 (2026-10-18)

`tools/xdnd_source.py` is a scripted XDND (version 5) drag source over libX11 and
ctypes: a separate X client that drags files onto a named window the way a file
manager does, so the path is exercised with nobody holding the mouse. Against a live
tre window on XWayland (KDE Plasma, CachyOS):

- *Hover, cancel, drop:* a drag of two files is one `file_hover` with both paths, an
  abandoned drag (XdndLeave) is one `file_hover_cancel`, a drop is one `file_drop`
  with both paths; moving the drag over three points does not repeat the hover.
- *Position:* none. winit 0.30's X11 backend reads the XdndPosition messages itself
  and does not surface them, and the pointer does not move during a drag, so tre's
  position for a file event is the pointer's last, wherever it was before. A drop
  pointed at a node's middle reached the window's listener and not the node's.
  Documented in the events guide (window-level listeners are the way on X11); a fix
  needs the drag's own coordinates from winit or a raw XDND handler (filed as #189, a
  Backlog issue).
- *Tests:* `tests/test_file_drop_x11.py` (3; need an X display, skip without) covers
  the multi-file hover and drop as one event each, the cancel, and pins the position
  limit so it fails when it is fixed.
- Not run: Wayland (winit 0.30 delivers no file events there), and Windows and
  macOS, which are #187 and #188.

### #134, the OS reduced-motion and contrast preferences on Linux (2026-10-18)

KDE Plasma 6.8's portal (`xdg-desktop-portal-kde` 6.8.0, settings portal version 2)
publishes `org.freedesktop.appearance` `contrast` and `reduced-motion` (both 0 here,
and `window.get` agrees). Found by writing the test: the watcher listened only to the
appearance namespace, so on a portal older than those keys (GNOME's
`enable-animations` and `high-contrast`) the reads fell back but a live change never
arrived. It now watches every `SettingChanged`, and the GNOME keys count only where
the newer ones are absent, as in the reads.

`tests/test_os_preferences_live.py` drives a real window through a stand-in portal
(`tests/fake_portal.py`, PyGObject) on a throwaway `dbus-daemon`, so no desktop
setting is touched: the reads from a new-key portal, from a GNOME-only portal and
with no portal (`None`); live events from the new keys (an unchanged value says
nothing); live events from the GNOME keys (fails on the old watcher); and the GNOME
keys not overriding a portal that has the new ones. The event cases need a display,
the rest only the bus; all skip without `dbus-daemon` or PyGObject.

Not done: flipping the real setting in System Settings, which changes the
maintainer's desktop. The manual check is `python examples/accessibility_preferences.py
--watch`, then change the setting and watch the card; Windows and macOS are #187
and #188.

### #91, the shader check under X11 on the real GPU (2026-10-18)

Same machine as the Wayland checks (AMD Radeon 890M, RADV, Mesa 26.2.4, KDE Plasma
on CachyOS; llvmpipe the software adapter), run in an XWayland window
(`env -u WAYLAND_DISPLAY DISPLAY=:0`, the process maps libvulkan_radeon and the
xcb/X11 libraries). A native Plasma X11 session was not tried; XWayland is the X11
path Mesa uses here. `tools/check_shaders_live.py` is the new live script.

- *Pixel tests:* `shader_fill` 28/28 on RADV and on llvmpipe (offscreen, so the
  window system does not enter it).
- *The examples, RADV against llvmpipe under X11:* `shader_panel` 36.2% of pixels
  by one level, `shader_shine` 0.14%, nothing larger: the same as under Wayland.
  Both examples run live on RADV under X11 and exit clean.
- *Video input:* an `image` node whose pixels are replaced 30 times (the video
  case, see the painting guide) feeds a shader; every frame's snapshot shows that
  frame's colour (30 of 30).
- *Effect over children across resizes (X11):* equal to a direct draw (0 differing
  pixels) at 560x400, 700x460 and 820x520, forced by raising the minimum size.
- *CPU:* a still shader and an empty window idle at 0.0 to 0.2% of a core with no
  frames drawn; an animated one 3.3 to 3.9% at 60 frames a second, the same on X11
  and Wayland. (`App.run(max_frames=...)` runs flat out, so an idle measurement must
  not use it: it read 99% until that was removed.)
- *Banding:* the checklist wording does not fit the Julia example. Its colour steps
  are the shader's own integer escape count; `julia.wgsl` now says so.
- Not run: a real `gpu_stalled` or `gpu_lost` (can freeze the compositor), and a
  native X11 session. Windows (DX12) and macOS (Metal) are #187 and #188.

### #158: the burst of `wp_fifo_v1` barriers after a resize (2026-10-18)

Finding: not a bug. `RUST_LOG=engine_py=debug` now logs `resize pacing began`
(with the size) and `resize pacing settled`. A sweep of real size requests on KDE
Wayland (RADV, Mesa 26.2.4; the window's minimum size raised every 16 ms for 1.5 s,
traced with `WAYLAND_DEBUG=1`) showed one `began`, one `settled` 0.4 s after the
last resize, and one swapchain reconfigure at the restore. During the sweep there
were 0 barriers (Mailbox); at the restore three `set_barrier`/`wait_barrier`
commits landed 0.2 ms apart, then one every 16.7 ms: the new vsync swapchain's
images being presented as fast as the loop could fill them, until the fifo
throttles. That is the swapchain's frame depth, not the restore flipping back and
forth. The 12 in the Tesserae run is the same effect on a deeper queue or a busier
frame. A test pins that each sweep ends in exactly one restore and a resumed sweep
starts a fresh cycle. Not run: an interactive compositor-driven resize (no way to
inject pointer drags on Wayland here).

## 0.5.7 (released 2026-10-17)

Milestone 0.5.7: #168, #169, #175 to #179 and the Linux half of #91. It was built
as 0.5.6.1 and then 0.5.6.2, small releases with a fourth number, until it held
five features; it ships as 0.5.7 and the working labels were renamed (98 uses).
The `0.5.6 (#NNN)` stamps in the code are 0.5.6's own and were left alone.

**#169, step 1 (2026-10-10).** The fullscreen-ordering theory in the scope was
wrong: on COSMIC Wayland a plain window does not grow to a larger minimum
either, because winit's Wayland `request_inner_size` only resizes when the
compositor's last configure is not maximized, fullscreen or tiled, and
otherwise answers `Some(current size)`. `grow_to_minimum` took that `Some` for
"applied" and reported a resize, whose `Resized` ran it again: about 60 calls a
second while the window stayed below its minimum (0.05 s of CPU in 2 s,
against 0.00 with the fix). It now reports only when the size changed.

**#169, steps 2-4 (2026-10-10).** Why winit declined, decoded off the Wayland
socket: COSMIC's `xdg_toplevel.configure` for the window carries
`tiled_left, tiled_right, tiled_top, tiled_bottom` (then `activated`) even with
auto-tiling off, and winit never resizes a tiled window. COSMIC also did not
answer `set_min_size(400, 300)` with a larger configure, so on COSMIC a minimum
above the window's size is never reached. X11 (via XWayland) differs: a plain
window does grow to the minimum, and leaving fullscreen keeps the fullscreen
size (1920x1080) rather than restoring 300x200. So the live test's exact
`400x300` was wrong on two counts. It now asserts "at least the minimum", and
skips (a probe in a fresh interpreter) where the compositor holds the size.
The contract is written down in `docs/reference/window.md`. Passes on X11;
skips on COSMIC Wayland; KDE Wayland is untested (not available here).

## Releases

| Version | Date | What |
|---|---|---|
| 0.5.0 | 2026-09-30 | Custom windowing (#28): undecorated windows, window controls and state events, drag and resize regions, the window menu, macOS's overlay title bar, the Custom Title Bars guide |
| 0.5.0.1 | 2026-09-30 | A real click in a text field no longer panics (#51) |
| 0.5.1 | 2026-10-01 | WGSL shaders (fill, effect, sampling, animated; `tre.Shader`), `padding` on every kind, GPU health reporting, idle windows release the GIL (#92) |
| 0.5.2 | 2026-10-02 | Python 3.12 is the floor (wheels for 3.9-3.11 and PyPy dropped); docs reorganised, Rust and Python API pages |
| 0.5.3 | 2026-10-02 | A text node's explicit width is laid out rounded up (#98) |
| 0.5.4 | 2026-10-05 | The performance baseline and a round of speed work (damage walk, glyph cache, scroll reuse); transparent windows, blur, click-through; SVG nodes; gradients; spring easing; sticky positioning; custom cursors; selectable and linked text with accessibility runs |
| 0.5.5 | 2026-10-06 | A window being resized presents without a vsync barrier (#155); `configure_ms` frame stat |
| 0.5.6 | 2026-10-09 | Text input options and IME (#162, #165); animatable layout properties and `animation_end` (#161); `mask` (#164); accessibility states (#160); `Window.after`/`every` timers (#163); more `Window.set` keys, `center()`, and `add_window` while running (#159); `scroll_snap` and `snap_align` (#166); set-up from a fresh machine (`requirements-dev.txt`, `tools/verify.sh`, contributing guide), the project's Claude Code skills, and the intake routine write-up |

## 0.5.0 history (custom windowing, 2026-09-30)

Branch `0.5.0` off `main` at `a6f1853`. winit 0.30.13 was surveyed first:
decorations off everywhere; `drag_window` everywhere (right after a press);
`drag_resize_window` not on macOS; Windows undecorated shadow;
`show_window_menu`. M1 decided the design page (`d734290`); tracking then
moved to the GitHub project (milestone `0.5.0`, #31-#36, phases #37-#41).
M2 (#32, #37): undecorated windows, minimize/maximize/restore/close,
fullscreen, minimum size (grown to after every resize, for Wayland), icon,
platform, live-checked on KDE Wayland. M3 (#33, #38): drag regions, the
resize border, a double-click on the title bar, an opt-in window menu. M4
(#34, #39): macOS's overlay title bar. M5 (#35, #40): the example, docs and
upgrade page. M6 (#36, #41): the release. The step-by-step trail is in git
history for this file and in `BUILD_TRACKER_ARCHIVE_0.5.md`.

## 0.5.7, continued: the features

The rest of the 0.5.7 work: the features, and the repeat of the Linux GPU check
(#91). The fixes are in the first block, above; the Releases and 0.5.0 history
sections ended up between the two.

**#175, bitmap colour emoji (2026-10-11).** #168 left a bitmap emoji (CBDT on
Linux, `sbix` on macOS) drawing nothing, with three ways forward listed. None
was needed. glifo has two bitmap paths: the uncached one gives `vello_gpu` an
`ImageSource::Pixmap`, which it panics on (still so on upstream `main`,
2026-10-09); the atlas one (`atlas_cache(true)`) gives it an `OpaqueId`, which
it supports. #168 had tried glifo's `png` feature only without the atlas. With
`png` on and the glyph cache on, the CBDT emoji drew in colour (511 coloured
pixels of 683) in the first try; with the cache off it still panicked.

The fix: `png` on, `skrifa` as a direct dependency (the version glifo already
pulls in), and `atlas_for` in `text.rs`: a glyph run whose font has bitmap
strikes always draws through the atlas, at all four `fill_glyphs` sites (labels,
both text-field paths, the terminal); every other font follows `set_glyph_cache`
as before, so outline and COLR text is pixel-identical. The text-field sites had
no atlas call at all, so with `png` on an emoji typed into a field would have
panicked, not drawn nothing: they are covered by the test.

`colour_emoji_bitmap.rs` was the "draws nothing" pin; it now asserts colour with
the cache off (the case that panicked), the same pixels with it on, colour at
2x, colour in a plain and a selected text field, and that Latin text is
unchanged by registering the bitmap font. On this machine's real Noto Color
Emoji the `system_fonts` ink went from `emoji 184/0` to `184/937`. `sbix` is the
same code path but is unchecked without a Mac.

**#176 and #177, text that fits its content (2026-10-14).** The two issues had
one cause. A text node has no size of its own (`docs/guide/text.md` said so):
`compute_layout` ran taffy with no measure function, so an unsized text node is a
leaf of zero content size. #177's centred label was 0 wide and painted one word to
a line; #176's text with `padding=12` was a 24 px box, and an effect shader's
texture is the node's box, so it cropped 1003 bright pixels to 126 (with an
explicit size the effect pass handled padding correctly: 1003 against 1003). With
no padding the box is 0 wide and the effect is skipped, which hid it.

The decision was opt-in, so no existing layout moves: `width="fit-content"` and
`height="fit-content"` on a text node. It has to be a new value: an unset size
already reads back as `"auto"`, so "auto means fit" could not be told from "never
set". `engine-core`: `Node.fit_content` (`FitContent { width, height }`),
`Tree::set_text_measure` and `set_fit_content`, and `run_taffy`, which runs taffy
with a measure function (text leaves carry their own `NodeId` as taffy's node
context). A fit width is the text on one line, narrowed to the offered space when
it wraps (min-content is the longest word); a fit height is the wrapped text's,
at the width the node got; both rounded up as #98 does. `engine-py` installs
`window.measure_text`'s shaper as the measure, parses the value (any other value
clears it) and lays the node out again when its text, font or wrapping changes.
Stretch still fills the box, as in CSS, so #177's `stretch` row is 440 wide, one
line; centre and flex-start are the text's 299.

Tests: `engine-core/tests/fit_content.rs` (a stand-in measure: the three
alignments, wrapping, no-wrap, the legacy zero, a text change) and
`tests/test_text_fit_content.py` (against `measure_text`, a passthrough effect over
padding 0, 12 and 30 equal to a direct draw). `shader_shine.py` and
`shader_panel.py` use it and now assert their layout, so CI would catch this.
Not done: #176's second note (a passthrough effect over a box with children
differs by about 0.4% of pixels at 300x140), which this does not explain.

**#178, insets, mixed-unit sizes and a layout event (2026-10-14), from Tesserae
0.5.0.8 (#261).** All three of what it asked, none deferred.

*Insets.* `left`, `top`, `right`, `bottom` and `inset` on a node (`x` and `y` are
`left` and `top`). A taffy-level probe showed the engine already did the work: an
absolute child with `left 8, right 8` and a `auto` width is 284 in a 300 parent
(x=8), margins shrink it (276), percentages work (`10%`/`10%` is 240), a width
that is not `auto` beats the second inset (`100%` stays 300), and the insets are
from the parent's edge, not its padding. A relative node with `right` is offset
left, as in CSS. Only the property names were missing.

*Mixed units.* `width`/`height` take `"calc(100% - 16)"`, `"100% - 16"`, `"33% +
10"`. taffy 0.14 has a `calc` feature but `TaffyTree::resolve_calc_value` is a
stub that returns 0.0, so a calc size would silently be 0; the tree resolves it
itself (`Node.calc_size`, `Tree::set_calc_size`): the side starts `auto`, and
after taffy lays out the parent `settle_calc_sizes` writes
`percent x base + px` into the style and lays out again, up to 4 times. The base
is taffy's own for a plain percentage, measured: the parent's content box for a
node in the flow (280 inside `padding=10`), its padding box for an absolute one
(300). A side still changing after 4 passes has no fixed point (a row as wide as a
child that is the row less 16): it goes back to `auto` with a warning and is
listed by `take_calc_conflicts`, so it cannot drift every frame as Tesserae
feared. Reads back as `"calc(100% - 16px)"`; a lone percentage or pixel count is
the plain size. Not for `min_*`/`max_*`; in a grid it is taken of the container.
engine-core gains a `tracing` edge (already in the lock through engine-render).

*Layout event.* `node.on("layout", ...)`: `Tree::watch_layout` and
`take_layout_changes` compare a watched node's last computed size with the last
reported, as `take_scroll_changes` does, so any cause is seen (a `set`, a parent
resize, a calc size resolving once at its final size, new text). A node waits
until it has a computed layout (taffy hands out a zero placeholder otherwise,
which reported a bogus 0x0 in the first test run). `event.width`/`height`,
`old_value` (`None` first) and `new_value`; fired after layout in `advance` and
the frame loop, not from the `layout_x` getter; does not bubble.

Tests: `engine-core/tests/calc_size.rs` (10), `layout_watch.rs` (6),
`tests/test_layout_insets.py` (29), `test_calc_size.py` (24),
`test_layout_event.py` (11).

**#179, anchored layout (2026-10-15), from Tesserae 0.5.0.8 (#262).** Option 3
of the scope: the layer and an ordinary node share one placement model.

*Findings.* Layers already did what an in-tree node needs: `place_layers` runs
after layout, reads the anchor's window position, writes the layer's `inset` and
lays out again. An absolute node does not change its anchor's layout, so there is
no cycle with it and the same pass can place an ordinary node; positions go
through `composed_transform` (scroll offsets, scale and rotation included), so the
arithmetic stays right under a scrolling or transformed ancestor, which was
Tesserae's worry about doing it from Python.

*Model.* `Placement` gains `TopStart`, `TopEnd`, `BottomStart`, `BottomEnd` and
`Center`, which name a *point* of the anchor and put the node's centre there; the
four sides are as before. `Placement::origin` is the one piece of placement
arithmetic, and an `AnchorBox` is the bounds of the anchor's laid-out box through
its transform. `offset` moves the attachment point **in the anchor's own
coordinates** (a scaled anchor scales it): the user's reading, which I had first
described as a shift of the result; for an untransformed anchor they agree. A
point is never flipped or shifted to fit; `OverlayMeta.pinned` (`flip=False`)
stops a side doing it too. The default is unchanged, so every existing layer test
passed untouched.

*Layers.* `show_layer(..., offset=(dx, dy), flip=True)` and the five new names.

*In-tree.* `Node.anchored` (`Anchored { anchor, placement, offset }`),
`Tree::set_anchor` (makes the node absolute; `None` puts it back in the flow),
`anchor_cycle` (an anchor that is the node or inside it is refused), and a
`settle_anchored` pass beside the calc settle in `compute_layout`: it runs every
call, not only after a taffy pass, because an anchor moves with a scroll or a
transform without any layout; at most 4 passes (a chain needs one a link); two
nodes anchored to each other have no fixed point, so they are put back in the flow
with a warning (`take_anchor_conflicts`). The window-space target is mapped into
the parent's space with the inverse of its composed transform, less the node's own
scroll shift. Python: `anchor`, `placement` and `offset` properties (a node, a
layer-placement name, a pair); `check_anchor_changes` validates a `set` and a
`create` alike (the first version only checked `set`, which a test caught).
Deliberate gap from the proposal: an in-tree node has no `flip`, since it has no
bounding region to flip within; layers cover menus.

Tests: `engine-core/tests/anchored.rs` (9), `tests/test_layer_points.py` (12),
`tests/test_anchored_layout.py` (25).

**#91, the Linux real-GPU check, repeated on the CachyOS install (2026-10-16).**
The 2026-10-10 check (Pop!_OS, COSMIC) was done on the same hardware; this one is
on KDE Plasma Wayland with newer drivers: **AMD Radeon 890M (RADV STRIX1), Mesa
26.2.4**, kernel 7.2.10; the software adapter is llvmpipe (LLVM 23.1.1). The test
support code now names the adapter once per process and
`TRE_TEST_FORCE_FALLBACK=1` selects the software one (carried over from the
`gpu-check-91` branch, which also holds the first run's notes); from Python,
`VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/radeon_icd.json` (or `lvp_icd.json`)
pins the adapter.

- *Pixel tests:* the whole `engine-render` suite, 324 passed, 0 failed, 12
  ignored, on RADV **and** on llvmpipe; `shader_fill` 28/28 on both. (#168's emoji
  failure of the first run is gone.)
- *The examples, RADV against llvmpipe, offscreen:* no pixel differs by more than
  one level (`shader_panel` 34 to 36% of pixels by one level, `shader_shine` 0.1
  to 0.2%). The fractal fills the rounded panel, clipped at the corners, with its
  label on one line; `shader_shine` shows its text (#176, #177). Both run live on
  RADV and exit clean.
- *The shine band crosses glyphs only where there is text:* measured against the
  same scene with no shader at eight clock times, 0 background pixels change at
  any of them, and glyph pixels brighten (2631 at t=1.0, 6038 at 1.5, 4566 at 2.0,
  326 at 2.5, 0 at 3.0, 3669 at 4.0).
- *Banding:* the fractal's flat colour steps are the shader's own integer
  escape-count colouring (`julia.wgsl`: `m = steps / 80.0`), the same on both
  adapters; the checklist's "no banding" does not fit it as written.
- *Inputs and effects, in a live window on RADV:* an image input shows the image;
  replacing its pixels repaints it; a shader reading another shader's output shows
  it and repaints too. An effect over a node with children, through 420x240,
  600x320, 300x180, 800x480 and back, matches a direct draw (0.00% of pixels, max
  difference 0) and is identical to its first render when the size returns. (#176's
  second note, 0.4% of pixels, did not reproduce in this scene.)
- *Idle (5 s, start-up included):* no shader 1.0% of a core and one frame; a still
  shader the same; an animated one 7.8% at 60 frames a second.
- *GPU health (#65):* `simulate("gpu_error")` and `simulate("gpu_lost")` reach
  their listeners, which is all the simulation promises. A real stall or device
  loss was **not** run: it can freeze the compositor. The kernel's GPU hang timeout
  here is amdgpu's default (10 s, recovery automatic).

Left under #91: Windows (DX12) and macOS (Metal); a video node as an input
(nothing here to feed one); and the real stall and loss checks.

## Verify on a fresh machine (2026-10-10)

`tools/verify.sh` was run on a new Pop!_OS 24.04 box (Wayland, Rust 1.98.0,
Python 3.12) after installing rustup and the system packages. rustfmt,
clippy, maturin, the generated `docs/api/python.md`, stubtest, mypy
`--strict` and `mkdocs --strict` pass. Rust tests: 704 passed, 14 ignored,
1 failed. pytest: 1021 passed, 1 skipped, 1 failed. Both failures are in
paths CI skips (it has no emoji font and no display), and neither comes from
0.5.6:

- **#168:** `engine-render` `system_fonts` — with Noto Color Emoji installed
  the emoji render with ink but no colour (`system_fonts.rs:113`).
- **#169:** `test_live_fullscreen_and_a_minimum_larger_than_the_window` —
  the minimum comes out 300x200, expected 400x300, on Wayland.

Both are in the Backlog. One set-up gap (#171): the guide's apt line
(`docs/contributing.md`) lacked `python3-dev`, without which the `engine-py`
tests fail to link (`unable to find library -lpython3.12`). Fixed on branch
`docs-python3-dev-171`; CI's package list needs no change, since its runners
ship the Python headers.

**#168, found (2026-10-10, 0.5.7).** The scope read the test's `off/on`
output backwards: with system fonts on, the emoji draws *nothing* (0 inked
pixels; 184 with them off is the missing-glyph box). The machine's Noto Color
Emoji is a CBDT bitmap font, and at the pinned Vello revision (`b408cd00`) a
bitmap glyph cannot be drawn on the GPU: glifo decodes bitmap glyphs only with
its `png` feature, and with it on `vello_gpu` panics ("pixmap image sources
are not supported by Vello GPU", `wgpu/mod.rs:705`), so the feature stays off
and the glyph is skipped. COLR emoji do draw in colour (new
`colour_emoji_colr.rs`, with a registered 5.6 KB subset, passes). A new
`colour_emoji_bitmap.rs` pins the bitmap limit (no colour, no panic) so it
cannot change silently. `system_fonts.rs` now checks emoji colour only where
the machine's font draws, and `docs/guide/text.md` no longer claims bitmap
emoji draw in colour (it said so; that was wrong) and says to register a COLR
font. macOS's sbix is a bitmap format too: expected blank, not checked. The
real fix is upstream (a bitmap-glyph path in `vello_gpu`) or our own drawing of
the strike as an image: left out then, and done as #175 (above).

## Cancelable key hooks (branch `feat/key-hooks`; New, not yet released)

**`prevent_default()` on `key_down`, and a cancelable `before_input` (code-editor design, part "cancellable key hooks").**
`event.prevent_default()` (new; `cancel()` is the same call, `event.default_prevented` reads it) on a `key_down`
press heard while a **text input** has focus makes the engine skip that key altogether: no typing, deletion, word
delete, caret or selection move, Ctrl+A, Ctrl+Z/Y, paste or cut, Tab, Enter submit; text, selection and focus stay as
they were, and no `input`, `change` or `caret_move` follows. How: a key press reaches the pipeline as the named `Key`
event first (`key_down` is routed from it, before the engine acts) and then as one narrow event (`KeyPressed`, a
Ctrl shortcut, or `TextInput`); a prevented press sets the existing `KEY_SWALLOW` flag (renamed from the terminal's
`ESCAPE_SWALLOW`) and the narrow event is dropped by `terminal_escape`'s swallow arm. Winit windows, layer surfaces
(`layer_keys::key_events`, same order, pinned by a new test) and `Window.simulate` share `process_input`, so one
mechanism serves all three. One layer-path difference is fixed: Ctrl+letter on a layer surface made a control character
that `key_name` refused to name, so no `key_down` fired for Ctrl+Z, Ctrl+V and the like (a window's winit path names them
`z`, `v`); `layer_keys::key_name` now names such a key by its own character, so the hook can see and prevent them.
Behavior change: a layer surface's `key_down` now fires for Ctrl+letter chords, so a handler that tests only
`e.key == "c"` without `e.ctrl` fires on Ctrl+C there (as on a window). The name is the keysym's character (Caps Lock:
`"C"` with `shift` false); a non-ASCII keysym under Ctrl still fires none. A press the listener prevented only swallows
the next engine event if focus is still on that input and the key is not a modifier or lock key. What a `key_down` listener sees was already the state before the engine's handling, and is
unchanged. `key_up`, and a `key_down` for a node that is not a text input, are not affected (`prevent_default()` on a
`key_up` raises `ValueError`; on a `key_down` elsewhere it does nothing).

`before_input` (new node event, does not bubble, only worked out when the input has a listener) fires before any engine
edit of a text input's text: typing, Space, Enter/Tab in a multiline input, an input method's commit (`"typing"`), a
paste (`"paste"`), a cut (`"cut"`), Backspace, Delete and their Ctrl word forms (`"delete"`), Ctrl+Z (`"undo"`) and
Ctrl+Y/Ctrl+Shift+Z (`"redo"`). Payload: `text` (what is inserted, `""` for a deletion), `start`/`end` (the range of
the current text it replaces, UTF-8 **bytes**, the unit of `selection`), `origin`, `selection` (`(anchor, caret)`
before). `prevent_default()` cancels the edit entirely: nothing changes, nothing is recorded for undo, no `change`; a
cancelled cut copies nothing either. Undo and redo report the net change of the history step as the smallest differing
span (`TextFieldState::replay_preview`). The edit is worked out by new `Tree::pending_edit`, `pending_cut` and
`pending_replay` (engine-core), which mirror the edit's own rules (selection, overwrite mode, `max_length`, read-only,
word delete) and are tested against the real edits (`text_input_pending_edit.rs`); a refused edit is simply not
dispatched. Not fired for `node.set(text=...)` or the `undo()`/`redo()` calls. Tests: `tests/test_text_input_key_hooks.py`
(every case on a `Window` and a headless `LayerWindow`). Docs: `docs/guide/text.md` ("Cancelable key and edit hooks"),
`docs/reference/events.md`, stub and `docs/api/python.md`.

**History review follow-ups (branch `test/history-gaps`; tests only, plus one doc line):** layer-surface parity for Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y (`layer_keys::key_events` gives the window path's `ControlChar`, no text, nothing on release); an IME preedit is not recorded and its commit is one transaction that undo takes back with the selection; undo and redo over emoji, combining marks and CRLF keep a selection on character boundaries (and `restore_selection` clamps any offset); a successful overwrite keystroke (two edits) is one undo step; and the 1000-transaction and 4 MiB caps hold through `Tree::dispatch`. The guide says the engine's undo shortcut runs after app key listeners and cannot be vetoed by one yet.

**The layouts a click, the caret and the follow ask for are shared (branch `perf/field-layout-memo`; the owner's real KWin run: a selection drag in a 364-line `text_input` lagged, about 3.6 ms per move headless):** `hit_test_position`, the caret and range geometry (`field_caret_rect`, `field_range_rects`, the line blocks), `follow_caret` and the row queries each shaped the whole text again on every call; painting was cached per node, these were not. A drag asked for a full shape on every pointer move, and a `caret_move` listener and the scroll follow added two more on a move that changed the caret. `TextRenderer::field_layout` now keeps the last 8 layouts (an `Arc`, most recent first) keyed by every argument of `build_field_layout`: the shaped text (compared, not hashed), family, weight, size, letter spacing, line height, the width it breaks at and the styled spans, and the font registry's generation (the memo is also cleared when fonts are registered, as the other shaping caches are). What `build_field_layout` does not take is fixed in it (scale 1.0, start alignment, no tab width). Folds, shown whitespace, bullets and a composition are in the shaped text the callers pass, and the styled and fold-marker spans in its spans. A hit is the layout a fresh build would give; a change of any of those shapes again. Memory is bounded by 8 entries and by 8 MiB (an estimate of 65 bytes per text byte plus the key's copy; the least recently used go first, and a layout over the cap on its own is returned but not kept). `line_rect`, `first_visible_line`, the extent, the ranges, the caret (and so the input method's area) and the rows all shape through it; `line_rect` also keeps its per-node line blocks, so 40 calls on unchanged text shape once. Tests count the real shapings (`field_shapes`, test only) and change one input at a time (each input of the key, each state the callers derive from, the registry generation), and the byte cap.

**Toggling `wrap` keeps a multiline input's view (branch `fix/wrap-toggle-scroll`).** `node.set(wrap=...)` on a scrolled multiline `text_input` used to reset the scroll to the top and let the caret-follow scroll just far enough to show the caret, so a view at the end of a long text jumped to the caret's line. A `wrap` (or `overflow`) change now leaves a `TextFieldState::scroll_anchor` (the old offsets and the old wrap and overflow); the window's text renderer, at the next layout pass (`follow_fields` -> `keep_view`), shapes the text as it was (`TextRenderer::field_top_row`: the byte where the row at the top of the viewport starts, and whether the caret was in view), then scrolls the new layout to the row holding that byte (`field_scroll_to_row`, clamped to the text, sideways back at 0). The caret is followed afterwards only when it was in view before and the new layout moved it out (the least scroll, as before); a caret the user had scrolled away from is not chased, and the view is then settled until the caret or the text moves. `follow_caret` shares its offsets maths with it (`follow_in`). A single-line input is unchanged (reset to the start). Tests: five `engine-render` unit tests (first line kept both ways, a pushed-out caret followed minimally, an out-of-view caret not chased, clamping at the end), an `engine-core` one (anchor ends on `set_text_field_scroll`), and `tests/test_text_input_wrap_scroll.py` (CI only).

**Pointer moves are coalesced (branch `perf/pointer-coalesce`; the owner's real KWin run: a fast selection drag in a 364-line `text_input` lagged and caught up seconds later):** every winit `CursorMoved` was its own `PointerMoved` dispatch (about 3.6 ms headless: hit test, selection extension, Python delivery) and a 500-1000 Hz mouse delivered hundreds a second, so the loop spent its turns in input and frames starved. A window now keeps only the latest move (`PendingMove` in `engine-platform`) and dispatches it once per batch: before any other event of that window (a press sees the final position of the move before it), before a frame is drawn, and in `about_to_wait`; positions in between are dropped. The layer-surface thread does the same (its `emit` holds the latest move and sends it before any other event and when a Wayland dispatch batch ends). Touch events, `simulate("pointer_move")` and the gesture recognizer (touch only, timestamps per event) are untouched. Guide and events reference say so.

**CI: every PR and main build in a cache directory of their own (branch `ci/per-pr-cache`; found by homelab-architect, task 3052 against 3037):** the jobs of one type shared one fixed target directory (`/cache/target-rust`, `-python`, `-live-N`, `-msrv`, `-docs`, `-devwheel`), so concurrent runs of different PRs saw each other's newer artifacts (cargo's mtime freshness) and linked or tested another tree's code: a Rust job failed with "unresolved import engine_core::Edit" while the code defines it, and live-sway shards ran a binary without the new feature; a green could be false too. `tools/ci_cache_dir.sh <name> [key]` now points `target/` at `/cache/target-<name>-<key>`, key `pr<N>` for a pull request, `main` otherwise (the dev-wheel workflow: `dev-<version>`), seeded by a reflink copy (`cp -a --reflink=always`, a copy-on-write clone: seconds, no extra disk) of `target-<name>-main`, itself seeded from the old shared directory; keys are restricted to `[A-Za-z0-9._-]`; directories untouched for a week are pruned. `CARGO_HOME` stays shared. Checked: `yaml.safe_load` and `tools/check_workflows.py` on every workflow, `sh -n`, and the script run against a temporary cache on a reflink-capable filesystem (two PR keys, a bad key refused); the first CI run of this PR is the real test.

**An AT-SPI conformance test for the flat tree and lists, and no announcement for a selection set from code (branch `test/tree-list-atspi`):** `tests/test_tree_list_atspi_live.py` reads, over the private AT-SPI bus of `tests/atspi_env.py`, what a screen reader sees of a flat tree (ADR-0028: rows are direct children of a `tree` with role `treeitem` and their own `posinset`, a closed branch's children absent; `level`, expanded states and per-row `setsize` are asserted as strict `xfail`, see the platform gap below), of a single- and a multiselect tree and list (`SELECTABLE`, `SELECTED`, `MULTISELECTABLE`), of a listbox with option rows and a plain list, of a 100000-row virtual list (at most viewport + 20 rows, each with its `posinset` and `setsize` 100000), and of the announcements (a burst of clicks announces "4 selected" once, politely; one selection change announces nothing extra and flips `selected` on the two rows). Every assertion message prints the role, the states by name, the attributes and the children the bus reported, so a first CI run shows a wrong role number or attribute name at once. **Platform gap found (accesskit_atspi_common 0.20, read from its source):** the Unix adapter exposes no `level` attribute, no EXPANDABLE/EXPANDED state and no expanded StateChanged, and takes `setsize` from the nearest ancestor that has one, never from the row. So ADR-0028 / AC-TRE-10 (level, expanded, per-sibling-set size) is not met on the wire: the test pins today's reality in normal tests (rows report no `setsize` under a container without one, leaves and the closed branch are not EXPANDED) and holds one strict `xfail` test per missing property (`level`, EXPANDABLE, EXPANDED, a row's own `setsize`), each printing what the bus reported, so the day upstream or a patch of ours delivers it the XPASS fails the run and the marker goes. `docs/guide/accessibility.md` says so. The test file has weight 8 in `tools/shard_weights.json`, and the live-sway step sets `TESS_RE_CI=1`: with it the live AT-SPI tests fail instead of skipping when the CI image lacks `dbus-daemon`, `busctl`, `at-spi2-registryd` or `dbus-fast`. Engine fix found while planning it (AC-SLT-9, "a selection set from code gives no announcement"): `SelectionState::note_reported` now takes the change's `SelectionSource` and schedules `selection_announce` only for `Pointer` and `Keyboard`; a change from code (`selection=`, `selection_mode`, `unselectable_keys`, a shrinking `item_count`) is still reported as `selection_change` with source `"api"` but announces nothing, and it neither cancels nor delays an announcement a user's change already scheduled. Tests: `selection.rs` (`only_what_the_user_did_schedules_the_announcement`), `container_selection.rs` (`a_selection_set_from_code_is_not_announced`), `tests/test_list_selection.py` (the change is still reported as `api`). Docs: `docs/guide/accessibility.md`, `docs/guide/nodes-and-layout.md`, `docs/reference/properties.md`, `docs/migrating-0.6.md`, the stub text and `docs/api/rust.md`.

**The docs site is also published on the local git-pages server (branch `ci/pages`; owner decision 2026-12-08):** `.forgejo/workflows/pages.yml` (its own file, so a broken `ci.yml` cannot block it) builds the mkdocs site with `--strict` from `mkdocs-pages.yml` (`mkdocs.yml` plus `theme.font: false`: no web fonts from the internet on a LAN copy; the built site is checked for font and GitHub Pages hosts) and uploads it with the pinned, checksum-verified `git-pages-cli` using the workflow token (no secret): `main` to `http://phil.pages.home.arpa/tess-re/`, a pull request to a preview at `http://phil.preview.pages.home.arpa/tess-re@<N>/` that expires after 7 days. `mkdocs.yml`'s `site_url` reads `PAGES_SITE_URL` and falls back to the GitHub Pages URL, so the GitHub deploy (`docs.yml` on GitHub) builds exactly what it did and the Forgejo site gets canonical links, search and assets for its own base path; a step fails the job if the built site links to the GitHub Pages host. Public docs only. Checked locally: `yaml.safe_load` and `tools/check_workflows.py` on every workflow, and `mkdocs build --strict` with the preview URL: canonical `http://phil.preview.pages.home.arpa/tess-re@9/`, no link to the GitHub Pages host. Not checked: the publish itself (needs the runner and the server): its first run is the test.

**`node.edit(edits, selection=None, group='new')` (branch `feat/node-edit`; the last piece of the edit design):** a text input's text is edited by ranges, atomically. `engine-core/src/edit.rs` holds the pure part: `normalize` checks a list of `(start, end, text)` (UTF-8 byte offsets of the current text: `start <= end <= len`, character boundaries, no overlap; sorted by `(start, end)`, stable, so insertions at one offset keep their order) and names the bad edit by its index in the app's list; `map_offset` moves a selection end through the edits (at or before a start stays, at or after an end moves, inside goes after the new text). `TextFieldState::edit` validates everything first (read-only, `max_length` in characters, a `selection` in the new text), then splices from the last edit to the first through `splice`, so folds and spans move as for typing, and sets the selection; `Tree::edit_text_field` adds the fold snap, the caret into view and the `caret_move` note. With `history` on the call is one `Programmatic` transaction (`History::begin_merging`): `group='new'` always opens one, `group='merge'` joins the newest if it is `Programmatic`, open, with the selection where it left it and under 400 ms. The Python method raises `ValueError` for any refusal and changes nothing; it fires `change` (if the text changed) and `caret_move`, not `before_input` or `input`. Tests: `edit.rs` unit tests, `engine-core` `tree/tests.rs`, `tests/test_text_input_edit.py` (CI).

**The Linux AT-SPI adapter now exposes `expanded`, `level` and a row's own `set_size` (branch `feat/atspi-vendor`):** `accesskit_atspi_common` 0.20 dropped all three, although tre already sets them on its AccessKit nodes. A small, upstream-shaped patch of that crate is vendored in `third_party/accesskit_atspi_common/` (see its `PATCHED.md`; upstream's MIT/Apache-2.0 licence texts are included), wired in with `[patch.crates-io]` in the root `Cargo.toml` and excluded from the workspace so workspace-wide test and clippy runs do not build it. Expandable and expanded states (with StateChanged on expand and collapse), the `level` attribute and a row's own `setsize` now reach a screen reader; to be dropped once upstream has them. The patched adapter adds one to AccessKit's zero-based level for AT-SPI's one-based attribute, so the engine now passes `level - 1`; the `level` property stays one-based like aria-level (documented in `docs/reference/node.md` and `docs/guide/accessibility.md`). `tests/test_tree_list_atspi_live.py` asserts the new behavior instead of strict `xfail`s and adds an expand/collapse test (StateChanged expanded 1 then 0, no announcement).

**A clearer "no GPU adapter available" error, and a software-adapter warning (branch `fix/no-gpu-message`):** the `RuntimeError` from `App.run()` (and the snapshot path) keeps its "no GPU adapter available" start and the wgpu error, then says what tess_re needs (a Vulkan driver, or Mesa lavapipe without a GPU), how to check (`vulkaninfo --summary`), the package names for Debian/Ubuntu, Fedora, Arch and and the `VK_ICD_FILENAMES`/`VK_DRIVER_FILES`/`WGPU_BACKEND` hints, tailored to whether driver files exist or an override points to a missing file (`crates/engine-py/src/gpu_message.rs`, pure formatter with unit tests). When the adapter is a CPU one, `App.run()` prints one warning line per process; `TESS_RE_QUIET_SOFTWARE_ADAPTER=1` silences it (set in the CI workflow). Docs: installation troubleshooting, `App.run` reference.

**`app.clipboard` and the `clipboard_changed` event (branch `feat/clipboard`; the approved design in `memory/clipboard-design-2026-12-08.md`; TRE-REQ-029, plus the image and multi-format write the Screenshot module needs):** an App-level clipboard over the compositor's data-control protocol, in any format, for the clipboard and the primary selection, with no keyboard focus. `engine-platform/src/clipboard.rs` holds the rules (pure, unit-tested): the write allowlist (`image/png`, `text/plain;charset=utf-8`, `text/plain`, `text/uri-list`, `x-kde-passwordManagerHint`, case-insensitive, sent in the allowlisted spelling), at most 8 formats and 64 MiB per write and per read, the caps on an offer heard (64 formats, 255 bytes a name), `ClipboardChange` (formats and two flags, **no data field**), a `Payload` whose `Debug` shows types and sizes only, and the `OwnTracker` that tells our own write's echo from another client's selection. `engine-platform/src/clipboard_host.rs` (Linux) is a thread with a Wayland connection of its own: `ext_data_control_manager_v1` (new `wayland-protocols` dependency, `staging` feature, already in the lock; `Cargo.lock` gains the edge) else `zwlr_data_control_manager_v1`, the first seat only, one `data_control_device`, a `data_offer` per selection with its formats, a `data_source` per write whose `send` is served by a writer thread (stall 2 s, budget 60 s, 8 at once, `SIGPIPE` blocked) and whose `cancelled` drops the bytes. A read asks the compositor to `receive` into a pipe and the **caller's** thread polls it against the deadline (default 0.5 s, at most 30 s; 64 MiB), so the clipboard thread never waits on a client and a source that never answers costs the caller its timeout only. `engine-py/src/clipboard.rs`: `Clipboard` (`supported`, `mimes`, `read`, `write`, `clear`; the GIL is released while waiting; runtime conditions return `None`/`False`, `ValueError` only for a `write` argument that is not a dict of `str` to `bytes`) and `ClipboardEvent` (`mimes`, `primary`, `own`); `App.on("clipboard_changed", fn)` registers the handler and starts the thread (which otherwise starts on first use of `app.clipboard`, never at import), and the loop thread delivers changes the clipboard thread queued (bounded at 16, the thread wakes the loop and never touches Python). `app.simulate("clipboard_changed", mimes=..., primary=..., own=...)` is the headless path. `Window.read_clipboard`/`write_clipboard` are unchanged; the plan replaces their text path only after the live tests pass in CI and a KWin machine check. Tests: unit tests for the policy, the pipe read and write helpers (timeout, cap, trickling writer, stalled and closed receivers) and the writer limit; `tests/test_clipboard_app.py` (headless: event shape, no data attribute, handler arities, argument checks); `tests/test_clipboard_live.py` (sway: a second Wayland client on `zwlr_data_control_v1`, bindings generated by pywayland from a vendored XML). Docs: `docs/guide/clipboard.md`, `docs/reference/app.md`, stubs and `tools/gen_python_api.py`.

**Clipboard: the independent security review's fixes (same branch `feat/clipboard`):** (F1) every change of a selection gets a serial (`ClipboardChange.serial`, `ClipboardEvent.serial`, `Clipboard.serial(primary=False)`), and `Clipboard.read(..., serial=None)` is refused (`None`) when the serial is not the selection's at the moment the clipboard thread resolves the offer, so a password-hint check made on an event's formats holds for the data read (the guide's example now passes `serial=event.serial` and `primary=event.primary` and explains the race; `serial_matches` is pure and unit-tested). (F2) `write` and `clear` retire the old offer at once and a read of our own selection is served from the stored payload (`ReadPlan::Local`, whose copy is made on the caller's thread after the cap check: F7). (F3) every write, clear and read command carries an `abandoned` flag the caller sets when its two-second wait ends; the thread skips an abandoned command. (F4) the clipboard thread ignores `WouldBlock` from `read`, polls `POLLOUT` when a flush would block, and ends on `POLLERR`/`POLLHUP`/`POLLNVAL` instead of spinning. (F5) a replacing `write` destroys the old source and drops its payload at once; a writer thread holds only the one format it serves (`Payload` shares each format as an `Arc`), the write budget is 20 s, and the guide's lifetime sentence and the process-wide limit of 8 writers are stated. (F6) `own` is documented as "this app called `write` or `clear`", and an unmatched clear expectation ends at the next announcement that is not its echo. (F8) format names with control characters are dropped and documented as untrusted text; the host asks the owner only for a name its offer listed (comment and a live test with a hostile offer). (F9) `set_nonblocking` is checked (a writer fails if it cannot be set) and a `poll` failure other than `EINTR` ends the wait; the `TypeError` for a non-`str` `mime` stays and is documented. Tests: unit tests for serials, control-character names, the clear expectation and per-format sharing; headless and live tests for serial refusals, read-after-write and read-after-clear, a request for an unoffered type, and a hostile offer.

**US English sweep (branch `chore/us-english`; owner rule: US English everywhere):** British spellings (colour, centre, grey, behaviour, neighbour, licence, labelled, -ise forms, and inflections) became US spellings in code comments, docs, docstrings, user-visible strings, private identifiers and test names; `LOG.md`, `third_party/`, `archive/` and the vendored font files stay as they were. Public names were not renamed: `ScrollbarSettings::colour`, `Kind::Colour`, `Value::Colour`, `PropKind::Colour` and `PropValue::Colour` keep their spelling (a rename needs the Orchestrator). Test files renamed: `color_emoji_bitmap.rs`, `color_emoji_colr.rs`, `test_license_notices.py`. `tests/test_us_english.py` guards the rule; "cancelled" is accepted usage. Tests that use a British spelling as a deliberately unknown name are on its allowlist.

Public Rust items renamed too (the owner rule covers code identifiers, Orchestrator decision): `ScrollbarSettings::colour()` -> `color()`, `Kind::Colour`/`Value::Colour` -> `Color` (engine-core), `PropKind::Colour`/`PropValue::Colour` -> `Color` (engine-py, internal enums); no alias kept. Python-visible names and the property names (`scrollbar_fill`, ...) are unchanged; every workspace crate is internal (none is published separately).

**A counter-based editor benchmark and a manual Bench workflow (branch `ci/bench`):** `TextRenderer::counters()` (always on; `TextCounters`: paint shapes, field-layout memo misses and hits, every `build_field_layout`, bytes shaped, glyphs `draw_field` emitted, syntax-span offsets mapped) replaces the test-only `field_shapes`. `crates/engine-render/tests/editor_bench.rs` (`#[ignore]`d, needs a GPU adapter, skips with a message without one) runs a 400-line multiline input through `WindowRenderer` in three scenarios (`editor_keystroke`, `editor_blink`, `editor_scroll`) and prints `BENCH <scenario> <metric> <value>` lines (shapes, memo hits, glyphs, damage area per frame): deterministic, no wall-clock. `.forgejo/workflows/bench.yml` is `workflow_dispatch` only and prints the lines in the log; see "Counter benchmarks" in `docs/contributing.md`.

**Clipboard: second independent review (branch `fix/clipboard-review2`):** an announcement counts as the echo of our own write only if it is the first one after the write and lists the types just offered; it consumes the expectation either way, so a second or non-matching announcement is another client's. Our source's `cancelled` is definitive: it ends the expectation and, if no foreign announcement was told since the write (the other client's offer was taken for the echo), tells one now with a new serial. A read of our own bytes needs `own_current` and a source that was not cancelled (`read_is_local`). New `Clipboard.read_event(event, mime, timeout=0.5)` always binds `event.serial` and `event.primary` (`TypeError` for a non-event); the guide and stubs use it in handlers. `x-kde-passwordManagerHint` must be exactly `b"secret"` or the write returns `False`; the read buffer grows with `try_reserve`. Limits documented: process-wide writer cap, cached start failure, secret bytes not zeroized in a stalled writer, unselected offers kept.

**Visible-line culling and a display-span fast path (branch `perf/field-culling`):** `draw_field_clipped` (`draw_field_with` is it with no clip) takes the clip's top and bottom, which the renderer passes as the node's box for a field it clips, and does not put in the scene the glyphs, decorations and selection highlight of a line wholly outside it; a line's own height is the margin on each side (`span_is_visible`, pure and unit-tested), and an unknown or non-finite range paints everything. Selection foreground, the caret, the preedit underline and `glyphs_emitted` (now only emitted glyphs) are unchanged. With no folds, no whitespace or bullet display and no composition, `DisplayMap` is the identity without building anything, the slow fold functions return at once for no folds, and the syntax spans are shaped by reference instead of copied (`display_span_maps` counts only spans actually mapped). Expected counters in `docs/contributing.md`. `tests/text_field_cull.rs` paints a 16-line input with lines cut 5 px at the box's top and bottom edge, culled and unculled, and asserts byte-identical images (caret, selection with its own text color, IME underline, underline and strikethrough spans, fold markers, a line just inside and just past the margin); the cut lines and the glyph counts are asserted so the cases cannot pass vacuously.

**Caret blink damages the caret, not the input (branch `perf/field-overlay-damage`; renderer audit F4):** a blink hashed `caret_on` with the rest of the input's pixels, so every toggle damaged the node's whole painted rect (the whole window in the editor bench: `editor_blink` `damage_area_fraction_per_frame` 1.0). `damage.rs` now keeps the blink phase apart: `node_fingerprint_with` takes an optional overlay out-parameter (`Record::overlay`, 1 or 2 for an input, 0 for every other node) and `Record::base` is the fingerprint without it (`fingerprint` is both; the effect and backdrop users of `node_fingerprint` still hash `caret_on` in). A change whose `base`, painted rect and z index are equal and only `overlay` differs gets `Change::overlay`, the caret's window rect (rounded out with the usual 2 px margin), which `change_rects` uses in place of the painted rect. The caret's rect comes from the paint itself: `draw_field_clipped` now computes it in both phases of the blink for a focused input that shows its caret and keeps it (`TextRenderer::caret_paints`, node coordinates, so bar, block, underline, overwrite and width are the paint code's own) with the stamp the damage walk noted for the node before the frame (`note_field_stamp`, the record's `base`); `caret_paint(id, base)` returns it only when the stamp equals the record's `base`, i.e. the last paint was of this very state. Whole-input damage remains for: any other change in the same frame, a caret not painted yet or painted in another state, a composition, a selection, an unfocused or `caret_visible = false` input, a caret rect not inside the input's recorded painted rect, a scroll shift plan (it uses painted rects). Tests: 6 CPU unit tests in `damage.rs` (blink rect, both phases equal, content/cursor/scroll still whole, selection/composition/other change/unknown caret/unfocused fall back), and `tests/caret_blink_partial.rs` (GPU, skips without an adapter: six blinks per caret shape and for a single-line input, partial equals full pixel for pixel, damage is `Rects` under an eighth of the input). Scrollbar fades are not split out (they still damage the input). `docs/contributing.md` has the new expected bench number.

**Pointer hit testing asks the tree once per event, and counts its work (branch `perf/hit-test-pruning`; renderer audit F5):** one `PointerMoved` ran up to four hit-test walks (the listener target before `Tree::dispatch`, hover inside it, `text_cursor_at`, `cursor_at`), each entering nodes in the whole tree. `Tree::hit_test_local` (and so `hit_test`, `hit_test_input`) now keeps the answers of its last four walks (one per root and point) for as long as nothing they read has changed: the stamp is `(Nodes::revision, layout_epoch)`. `Nodes::revision` counts every mutable access, insertion and removal of a node (the same chokepoints as the damage tracker's touched list, so a write that skips it cannot compile), and layout is only computed by `compute_layout`, which bumps `layout_epoch`; any write, even of the value already there, drops the answers, so a kept answer is never stale. `Tree::dispatch` no longer reaches a focused text input or terminal mutably when it has nothing to reset (a pointer move over a focused input used to write `last_inserted = None` and re-write the solid caret, which would have dropped every kept answer), and `begin_history_action` no longer does for an input with no history. An event that cannot edit (`PointerMoved`, `PointerLeft`, `PointerReleased`, `Scroll`) opens no history action at all in `Tree::dispatch` (it would end with nothing recorded and leave `action` `None`, as before), so the one-walk figure also holds for an input with undo history on (review of #414: it was 3 walks there; `editor_pointer` now runs with history on). In the walk itself (`hit_test_at`): a clipping node (`clips_children`: scroll views, virtual lists, `clip_children`) whose box excludes the point is entered but not its children (already the #389 semantics for the result; the new tests count the visits), a node that does not clip is never skipped by its own bounds (its children may overflow), the transform is inverted at most once per node and only when the clip test or the node's own test needs it (a node with `hit_testable=False` that does not clip needs neither), and a pure translation is undone by a subtraction (the same two numbers the inverse gives). `Tree::hit_test_visits()`, `hit_test_walks()` and `hit_test_reused()` are always-on counters (a `Cell` add per node entered); `editor_bench` gains `editor_pointer` (100 moves over the input, plus a background tree of about 2000 nodes; prints `hit_tests_per_move`, `hit_reused_per_move`, `hit_visits_per_move`). Tests (`tree/hit_tests.rs`): on 40 random scenes of clips (rounded too), overflowing and overlapping children, z-indexes, hidden and `hit_testable` nodes, rotated, scaled and translated boxes and scrolled views, the walk and the kept answer equal the unpruned `hit_test_reference` (exact node and local point) at 300 points each; any mutation and any layout drops the kept answer; counted visits (4 for a miss between two 900-box panels instead of 1,804; 904 for the first box of one panel, none of the other's); a pointer move over a focused input, with history on or off, runs one walk for the four asks; a layout that writes no node (only the available space changes) still drops the kept answer (`layout_epoch` half of the stamp); virtual lists, sticky nodes, canvas custom hit shapes, painted paths, rounded clips, eviction past the four slots and add/detach/refocus agree with the unpruned walk. What is not shared: a press (`hit_test_input` after `press_blocked_by_modal_overlay` and the overlay checks, which test other roots or the same root after the dismissal may have changed nodes) simply asks again when something was written between, and the stricter filters (`press_target`, the text-only `link_under`) still run on the one answer.

**One shaped layout for a text input's paint and its geometry, shared by the window renderer and the extension's shaper (branch `perf/shared-layout-memo`; renderer audit):** a keystroke shaped the edited text twice per frame (`editor_keystroke` `shapes_per_frame` 2.0: `paint_shapes` 1, `field_builds` 1), once for the geometry the follow step asks (the caret, the content extent, the IME's rect, a click) through the interactive memo (`TextRenderer::field_layout`), and once for the paint in the per-node cache (`shaped_layout`); and the app shaped it a third time, since the geometry the Python side asks for runs on a second, thread-local `TextRenderer` (`shaper::with`). The two shapes are the same function of the same inputs for a text input that is not cut for an ellipsis (`shape_text` + `break_and_align` and `build_field_layout` push the same family stack, weight, size, line height, letter spacing, syntax colors and spans, break at the same width and align to the start; checked by a test that compares every glyph's id, place and color), so `draw_field_clipped` now takes its layout from `field_layout` (`Brushes::Exactly`: a layout whose glyph runs carry exactly the paint's syntax colors) and the geometry paths take any layout of the same shaping (`Brushes::Any`, with the colors the paint would give it to build with when there is none, so geometry first and paint first both shape once; a color is no shaping input, `parley` neither splits a run nor picks a font by it). `build_field_layout` takes the syntax colors (display offsets) and pushes them like `shape_text`. The memo is now a `SharedFieldMemo` (`Arc<Mutex<Vec<entry>>>`, public, `Clone`) that a renderer can be given (`TextRenderer::share_field_memo`): `engine-py` gives the process-wide one (`shaper::field_memo`) to every thread's shaper and to each window's `WindowRenderer::text()`. Entries are keyed by every shaping input as before plus the font set of the renderer that made them: the registry generation the renderer had synced to (not the global one, so a renderer that has not synced yet never stores a stale layout under a newer key) and a tag of its collection (bundled faces by address and length, and whether it reads system fonts), so a renderer takes only what its own fonts would have made; `sync_registered_fonts` drops the entries of older generations. The memo is locked only to look up and to insert, never while shaping (a race may shape the same text once on each side). The memo keeps 64 layouts instead of 8 (every input on screen is now asked for by its paint each frame, and the per-node cache that did not evict is gone for them), still bounded by 8 MiB (`field_memo_bytes` counts the colors too); a text too big for the memo, and a line cut with an ellipsis, keep the per-node `shaped_layout`. `TextCounters` is unchanged: `editor_keystroke` `shapes_per_frame` 2.0 -> 1.0 (`paint_shapes_per_frame` 1 -> 0, `field_builds_per_frame` 1, `memo_hits` 150); blink and scroll stay at 0 shapes. Tests (`text.rs`): paint and geometry shape once, in both orders, plain and with colors, folds, shown whitespace, wrapping, an edit and a composition; the memoized layout equals the paint's own shaping glyph for glyph and color; a paint needs its colors and the geometry takes any; text over the memo's cap is painted from the node cache; two renderers (and a thread) sharing a memo shape once and a renderer with other bundled faces does not take the layout. The generated `docs/api/rust.md` lists the new public items (`SharedFieldMemo`, `TextRenderer::share_field_memo`): expect one red `Python extension` job whose logged diff is applied.

**Shared layout memo, review follow-up (same branch):** the paint no longer depends on the bounded memo: a node keeps (pins, `TextRenderer::field_pins`, dropped with the node in `evict_stale_layouts` and when fonts are registered) the `Arc<FieldLayoutEntry>` it last painted from and each frame compares that entry's own key (the same checks and colors as before, `FieldLayoutEntry::matches`), asking the memo only when its own is stale, and then the memo may serve what the geometry just made. A screen with more inputs than the memo's 64 entries, or a few big editors past its 8 MiB estimate, painted every frame in the same order would have missed every time (least recently used on a cycle) and shaped all of them each frame, which the old per-node cache never did; the memo is now only the sharing and geometry cache, and a text over its cap is pinned by its node (no more `shaped_layout` fallback for it; only a line cut with an ellipsis still uses that). Entries are `Arc`ed and shared between memo and pins, so the key is not copied twice. `field_entry` builds the entry (the copies of the text, spans and colors) before taking the lock, and after shaping looks once more for an equal key under the lock and returns that one instead of inserting a duplicate (two renderers racing on the same text). The retention is documented (`SharedFieldMemo`, `docs/guide/text.md`): up to 8 MiB of recent text, the text of closed inputs included, stays in the process until newer layouts push it out; an obscured input keeps only its bullets. Tests: 65 inputs painted for 3 frames shape 65 times in total, none after the first frame; a frame that changes only a syntax color paints the new color; the paint's layout equals its own shaping for the placeholder, obscured text, no wrapping, a composition with colors and folds with shown whitespace; two renderers at different font generations never share (and syncing drops only the older entries); one renderer's insertions evict another's entries; a text over the cap is shaped once and kept by its node. The Bench numbers were measured before the pin (a local run); the CI Bench run is the proof, `memo_hits` of unchanged-text frames no longer includes the paint's.

**Counters for the three unmeasured audit items (branch `perf/bench-layout-counters`; renderer audit F6, F7, F8; no behavior change):** `DamageTracker::stats()` (`DamageStats`: `full_walks`, `incremental_walks`, `nodes_fingerprinted`, also `WindowRenderer::damage_stats`), `Tree::sweep_stats()` (`SweepStats`: `shaped_fields_calls`, `shaped_fields_nodes_visited`) and three more `TextCounters` (`stamp_hash_bytes`, `measure_calls`, `measure_shapes`), all plain integers. `editor_bench.rs` gains `editor_resize`, `editor_events` and `editor_labels` (see `docs/contributing.md`) and its follow step now asks `Tree::shaped_fields` as the window does. Before numbers on lavapipe: `editor_resize` 1,418 nodes fingerprinted and 1.0 full walks per frame; `editor_events` 2,005 nodes visited by `shaped_fields` and about 59,100 stamp bytes hashed per event; `editor_labels` 990 measure shapes per layout.

**The display-span counter counted twice (branch `fix/span-map-counter`):** `TextCounters::display_span_maps` documents "two offsets per span when a mapping actually runs", and the bench showed 0 after the F3 fast path (run 1292), but on `main` a second unconditional `+= 2 * display_spans.len()` was left in `draw_field_clipped`, so `editor_*` read 7876 per frame again although no mapping runs. The stray line is removed; counter only, no behavior change.

**A scrollbar's fade damages the bar, not the node (branch `perf/scrollbar-fade-damage`; renderer audit F4):** while a bar faded in or out (or its thumb's hover or drag emphasis changed) the fade was hashed into the node's fingerprint, so every frame of it damaged the whole painted rect of the scroll view, list, text input or terminal. `damage.rs` now keeps the fades apart with the caret's blink phase: `node_fingerprint_with` takes an `Overlay { caret, bar }` out-parameter, `Record::bar` is the hash of `bar.level` and `bar.shown` (0 for a node without a bar), and `base` is the fingerprint without either part (`bar_fade` is called for scroll views, virtual lists, terminals and text inputs whose bar is on; `node_fingerprint` still hashes it in for the effect and backdrop users). `Change::overlay` is now a list of rects: a change whose `base`, painted rect and z index are equal and only the caret phase and/or `bar` differ is damaged as the caret's rect (as before) and/or the bar's rects (`bar_rects`: for each axis whose bar shows, the box of the track, thumb and arrows from `Tree::scroll_thumbs`, the geometry the paint reads, inflated by `MARGIN` and rounded out to pixels), united when both changed. Everything else falls back to the node's whole painted rect: a changed scroll offset, content extent, size or bar setting (all in `base`, so a moving thumb is content), a bar reaching outside what the node is recorded as painting, no thumb to show, a shader, blur, backdrop blur, blend mode or mask on the node or an ancestor, a caret that is not eligible or not known. All four node kinds that paint a bar are converted, the terminal's history bar included. Tests: `damage.rs` unit tests (a fade and a hover or drag step damage only the bar, a scroll offset change damages the whole node, a fade and a blink unite, the fallbacks), the GPU test `tests/scroll_bar_fade_partial.rs` (a partial redraw equals a full redraw over seven fade steps of a scroll view with and without a track and of a text input) and the `editor_bar_fade` bench scenario (`docs/contributing.md`).

**A layout pass that moves nothing no longer forces a full damage walk (branch `perf/incremental-damage-after-layout`; renderer audit F6):** `Tree::layout_epoch` used to count every pass that ran taffy, so a window-size change that moved no node (the `editor_resize` bench: 20 changes of the size layout is asked for, the root's own size fixed) made the damage tracker walk, fingerprint and compare all of the tree's nodes (1,418 of 2,005 in the bench). It now counts only the passes whose result differs: `compute_layout` notes whether any of its taffy runs happened (including the scroll-view, virtual-list, calc-size, anchored and layer re-runs, which `settle_calc_sizes` and `settle_anchored` now report), and then `publish_layouts` compares every node's computed `taffy::Layout` (location, size, content size, scrollbar size, border, padding, margin, order: everything `Tree::layout` hands out) with the copy it kept after the last such pass (`Tree::layout_shadow`) and bumps the epoch once if any differs or a node has none yet (a new node). One struct compare per node, no hashing. A removed node alone is not a change (its parent was written to, and the siblings' layouts are compared). The epoch's two readers stay sound: the damage tracker's incremental walk (a node's pixels follow from its own state, which the touched list records, and its place, which is the layouts) and the hit-test kept answers (they read the node map and layouts only). Tests: `damage.rs` unit tests (`layout_epoch`: a no-move layout keeps the walk incremental with 0 nodes fingerprinted; a written node during one is still damaged; a moved percent-sized child, a flex child's size, a scroll view's content, a text's measured size, an anchored node's placement each count and are cross-checked against the full walk by `DamageTracker::with_verification`; a random-edit test checks on every frame that the epoch moved exactly when some node's layout differs from the pass before, and the damage against the full walk), and an engine-core hit-test test (a layout that moves nothing keeps the kept answer). Expected `editor_resize` numbers are in `docs/contributing.md`; the CI Bench run is the proof.

**`TextRenderer::measure` answers from a memo instead of shaping again (branch `perf/measure-cache`; renderer audit F8):** a fit-content text node asks the shaper for its size up to three times a layout pass (the longest line with no width, the longest word with a width of zero, and the wrapped height at the final width), and every ask built a parley layout. New `measure_cache.rs` keeps the answers, `(width, height)`, in a bounded memo (4,096 entries and 2 MiB by estimate, the least recently used half dropped when over) with one entry per text and styling and up to 8 widths each. The key is exact, not a hash: the text and every input that decides the size are stored and compared (`memcmp` of the text, floats by their bits; the hash only picks the bucket): family, weight, size, line height, and of `TextOptions` the italic flag, letter spacing, wrap, line limit, ellipsis and the styled spans; the selection, `selectable`, the vertical alignment and the selection paint are not read by a measurement, and the destructuring in `measure` stops compiling when a `TextOptions` field is added. The fonts are part of it too: the memo is emptied when the process-wide font registry's generation or the renderer's own moves (`sync_registered_fonts`, the system-fonts setting). Two exact shortcuts on the width: a text with neither `wrap` nor `ellipsis` is measured at one width whatever is asked (`build_text_layout` never reads it), and a text with `wrap` and no `ellipsis` that a layout showed fits whole (no line broken for the width, none wider than it, no cluster with a negative advance: `fitting_advance`, proved in its doc comment from parley's line breaker) has the same size at every width from its widest line's advance (trailing space included) up, so the final width `fit_size` asks (the longest line, rounded up, plus the slack) is answered by the probe before it. Checked against the uncached path on 110 random texts (words, spaces, newlines, right-to-left, ligatures, characters the font lacks) with random fonts, options, spans and widths in random order, and at the fitting width and a float either side of it for twenty tricky texts under nine option variants. `TextCounters` gains `measure_hits` (`measure_calls` is `measure_shapes` plus it; `measure_shapes` now counts real shapings); `editor_bench` prints `editor_labels measure_hits_per_layout`. The `editor_labels` setup, run as a CPU unit test: the first layout 1,800 calls, 600 shapes, then 10 layouts of 9,900 calls with 0 shapes (before 990 shapes a layout); `docs/api/rust.md` takes the new `measure_hits` field and the reworded `measure_shapes` text from the CI diff.

**The per-event sweeps visit the text inputs, and an input's text is hashed once per change (branch `perf/event-sweeps`; renderer audit F7):** `Tree::shaped_fields` (and `bar_fields`) walked every node of the tree on each call whenever the tree held a text input, which the window does after every input event and every changed frame. `Tree` now keeps `text_fields`, the set of its text inputs, updated at the two places a node is made or removed (`insert`, `remove`, the same places that keep `image_ids`; it replaces `text_field_count`); the per-input conditions are evaluated exactly as before, over that set. A node's kind is never replaced after it is made (nothing does it), and a debug build asserts that the set matches the tree's text inputs. `SweepStats::shaped_fields_nodes_visited` now counts the inputs looked at. `follow_stamp`, `extent_stamp` and `lines_stamp` hashed the whole text with SipHash on every check, changed or not. `TextFieldState::content` is now a `FieldText`: it reads as a `String` (`Deref`), carries a kept 64-bit hash of the text (`FieldText::hash64`), and every way to change it (`DerefMut`, `set`) forgets that hash, so a stale hash cannot be written by any path: a `&mut` counts as a change, and `content.clone()` is still a `String`. The three stamps hash that 64-bit value, not the bytes, so the text is read once after each change; `TextCounters::stamp_hash_bytes` counts only the text actually hashed. The Python-visible behavior is unchanged. New tests: every edit path (typing, paste, delete, cut, overwrite, IME commit, undo, redo, `edit()`, `set`, splice) forgets the hash; events that edit nothing (pointer, keys, a composition, selection, scroll, the follow step's setters) keep it; the stamps change with the caret and the text as they must; `shaped_fields` visits only the inputs, also after inputs are added and removed (alone and in subtrees). Expected `editor_events` numbers are in `docs/contributing.md`.

**Counters and scenarios for the select-all and terminal audit items (branch `bench/terminal-selection`; renderer audit F9, F10; no behavior change):** `TextCounters::selection_rect_tests` (rectangles the per-glyph `glyph_selected` check looked at, in `draw_field` and `draw_painted`), `TerminalCounters` (`run_strings`: `String`s built for a terminal run's text; `color_lookups`: calls of `terminal_cell_effective_colors`; `TextRenderer::terminal_counters`, exported from `engine_render`) and `DamageStats::terminal_cells_hashed` (cells of terminals the damage tracker hashed: it counts where `nodes_fingerprinted` does, so the two recorders now hold `&mut DamageStats` instead of `&mut u64`). `tests/editor_bench.rs` gets `editor_select_all` (all of the 400-line input selected with `selection_foreground`, 20 frames: `selection_rect_tests_per_frame`, `glyphs_emitted_per_frame`) and `terminal_output` / `terminal_idle` (a 120 x 40 terminal, 200 frames of one scrolled row of output each, then 50 frames of cursor blink only: `run_strings_per_frame`, `cells_hashed_per_frame`, `color_lookups_per_frame`, `shapes_per_frame`, `damage_area_fraction_per_frame`). Documented in `docs/contributing.md` with expected numbers read from the code, not measured: they need a CI Bench run on the branch.

**The clipboard on a real KWin and Klipper in CI (branch `ci/kwin-clipboard`):** new manual workflow `.forgejo/workflows/kwin-clipboard.yml` (`fj actions dispatch kwin-clipboard.yml <branch>`). Job `wheel` builds the branch's release wheel in the normal CI image into `/cache/kwin-wheel/<run id>/` on the shared host volume; job `kwin` (image `localhost/tess-ci-kwin:arch`, concurrency group `kwin-session`, volume read-only, no secrets, no registry) installs it, starts a throwaway session with `tools/ci/kwin/kwin-session.sh` (kit copied unchanged from the server's helper kit) and runs `tests/kwin_clipboard_ci.py`: data-control protocol named, a `wl-copy` raises `clipboard_changed` (own false, no data attribute, `read` returns the bytes, an unoffered format reads `None`), an app write of text and a PNG is byte-exact for `wl-paste` and raises one own event, the serial binding refuses a read after another copy, and with Klipper running: a normal write reaches Klipper's history, a write with `x-kde-passwordManagerHint` is not kept in it, and `clear()` empties the selection (or Klipper's "prevent empty clipboard" refills it, reported). It prints formats, lengths and booleans, never content. The wheel is for one CPython minor: the job stops with both versions named when the image's `python3` is not the wheel's. Not run yet; it needs the Orchestrator's all-clear.

**A smoke test for every wheel before it is published (branch `ci/wheel-smoke`):** `tools/wheel_smoke.py` runs with the python of an empty venv that has only the installed `tesserae-engine` wheel, no display and no GPU needed beyond the software Vulkan driver: it checks the version, that the public surface a release is judged by is really in the binary (the App clipboard methods, `Node.undo/redo/edit/clear_history`, the line and caret geometry queries) and drives a headless window (`edit()`, `undo()`/`redo()`, a cancelable `before_input`, a `key_down` `prevent_default()`), exiting 1 on the first miss and naming it. `dev-wheel.yml` runs it on the built wheel BEFORE `uv publish` (`--expect-version`); `.github/workflows/wheels.yml` gets a `smoke` job (the manylinux wheel for the runner's Python, mesa lavapipe from apt) that `pypi` now needs. Checked: the script against the published dev6 wheel (29 checks pass), `yaml.safe_load` and `tools/check_workflows.py`; the two workflow steps run for the first time in CI.

**The per-glyph selected check looks at its own line only (branch `perf/selection-scan`; renderer audit F9):** with `selection_foreground` set, `draw_painted` and `draw_field` asked `glyph_selected` for every glyph, which scanned the selection's rectangles (one per laid-out line) from the first until one held the glyph: a glyph on line L cost L + 1 tests, 921,844 a frame for 2,429 glyphs in the `editor_select_all` bench (CI Bench run 1532, about 380 a visible glyph). The rectangles are now indexed by line once a paint (`SelectionIndex`, a counting sort into one `Vec<Rect>` with a start offset per line, built only when `selection_foreground` is set) and a glyph is tested against the rectangles of its own line only; the predicate is unchanged (the glyph's middle `x + advance / 2` in `x0..x1`, any rectangle of the line), so the same glyphs are selected. `selection_rect_tests` counts the rectangles really tested, now about one a glyph. Tests: the index is compared with the old linear scan (kept as a `#[cfg(test)]` reference) on random rectangle sets (several per line, split ones, lines with no glyphs, unsorted, empty and zero-width) and random glyphs, the predicate's edges, and one test a glyph for one rectangle a line. Expected CI numbers are in `docs/contributing.md`.

**The text clipboard path goes through the App clipboard (branch `feat/clipboard-legacy-path`):** `Window.read_clipboard`, `Window.write_clipboard`, and the text inputs' and terminals' copy, cut and paste (all of which already shared `dispatch::read_clipboard` / `write_clipboard`) now use the data-control host of `app.clipboard` when the newest live `App` has one running, and `arboard` only when it has none (no `App`, no Wayland display, no data-control protocol, the connection gone). The decision is in `clipboard.rs` (`text_read`, `text_write` over a small `Selection` trait; unit tests with a fake): the fallback is chosen by the host being unavailable only, so a refused or unanswered write is `False` and is never repeated on `arboard` (one write, one serial bump). A write offers `text/plain;charset=utf-8` plus `text/plain` and no password hint (an `obscured` input never copies, as before); a read takes the first of `text/plain;charset=utf-8`, `text/plain`, `UTF8_STRING`, bound to the serial seen with the formats, and gives `None` for non-UTF-8 text and over 64 MiB. Differences from `arboard`: text over about 32 MiB is refused on a write (two formats), a read waits at most 0.5 s for the owner, and the connection is the newest live `App`'s (a window with no `App` alive uses `arboard`). `tests/kwin_clipboard_ci.py` gains a check of `Window.write_clipboard` / `read_clipboard` against a real KWin and Klipper. `docs/api/rust.md` may drift (new `pub(crate)` items only; none are `pub`, so probably not).


**Terminal paint: no string for a cached run, one color lookup per change of style, a revision instead of hashing the cells, and a blink that damages one cell (branch `perf/terminal-paint`; renderer audit F10):** `draw_terminal_with` built a `String` for every run of every row on every paint (blank runs and cache hits included) before the run cache was asked, and resolved each cell's effective colors three or more times (twice in the background loop, once in the glyph loop). The run cache (`shaped_terminal_run`) is now asked with the run's cells and compares them with the cached text character by character, so the `String` is built, and `TerminalCounters::run_strings` counts it, only for a run that has to be shaped; a blank run builds none. Each row's colors are resolved once into a buffer that both loops read, and a cell alike the one before it in `fg`, `bg` and `inverse` takes its colors (`color_lookups` counts the calls of `terminal_cell_effective_colors`). `terminal_fingerprint` hashed every cell on every damage wake. `TerminalState::cells` is now a `TerminalCells` (new, exported from `engine_core`): it reads as a `Vec<TerminalCell>` and its only ways to write, `DerefMut` and `set`, take a fresh `revision` from one process-wide counter, so a revision names one content for good and no writer (the Python session, `resize_grid`, a test's `cells[i] = ...`) can leave it stale; a `Clone` has its original's revision. The fingerprint hashes the revision in place of the cells (everything else it hashed, it still does), and the Python session's `sync_state` leaves the cells alone when the screen is the same, so a cursor-only change keeps the revision. `DamageStats::terminal_cells_hashed` is removed (nothing hashes a cell any more; it was 4,800 a frame in `terminal_output`), and so is its `cells_hashed_per_frame` bench line. A terminal's cursor blink is now an overlay like a text input's caret (PR #413): for a focused terminal whose cursor is shown inside the grid, the blink phase is kept out of the node's base fingerprint, the paint records the cursor's rect (every shape, and the outline) in either phase with the damage stamp (`note_field_stamp` is now also called for terminals), and a change of only the phase damages that rect (`caret_paint`), falling back to the whole terminal when the stamp does not match, the rect is unknown or outside what the node paints, anything else changed, or the view is scrolled into the history. A selection does not make it ineligible: the cursor is painted last, over whatever is there. An unfocused terminal, and one whose cursor is hidden or outside the grid, no longer count the phase at all (nothing is drawn from it), so such a flip damages nothing. Python-visible behavior is unchanged. New tests: `TerminalCells` revisions for every write path, the fingerprint changes with every painted field and every cell write and with nothing else (`damage::terminal_tests`, with the damage verification on), the blink cases (both phases the same rect, each shape, with a selection, fallbacks), the run-string, color-lookup and cursor-rect paint tests in `text.rs`, and the GPU test `tests/terminal_blink_partial.rs` (partial redraw equals full redraw byte for byte over blinks, for each shape, over a selection, after writes and cursor moves, in the history and unfocused; CI). Expected `terminal_output` / `terminal_idle` numbers are in `docs/contributing.md`; the CI Bench run is the proof. Not done: an idle blink still builds the whole terminal's scene (800 color lookups a frame), because a node meeting the damage is painted whole and the scene is clipped; skipping rows outside the damage rects is the next step.

**What Orca speaks for a tre window, on a headless KWin (branch `ci/kwin-orca`, experiment):** new manual workflow `.forgejo/workflows/kwin-orca.yml` (`fj actions dispatch kwin-orca.yml <branch>`), built like `kwin-clipboard.yml` (job `wheel` into the shared `/cache` volume, job `kwin` in `localhost/tess-ci-kwin:arch`). The kwin job starts the private session and Orca (`tools/ci/kwin/screenreader.sh`, `atspi-focus.py`, copied unchanged from the server's kit), then `tests/kwin_orca_ci.py` launches `tests/kwin_orca_app.py` (a button `Save`, a checkbox `Subscribe`, a text input `Name`, a list of three items, a tree with an expandable `Fruit`) on lavapipe (`VK_ICD_FILENAMES`, `WGPU_BACKEND=vulkan`), prints the app's output and the AT-SPI tree first (so a window that does not open leaves a readable log, exit 2), then drives Tab/space/Return with `kwin-input` and checks substrings of what Orca spoke (role, name, checked, `n of 3`, expanded/collapsed; the table is in the script's docstring). Whether a tre window opens at all in that image (no GPU) is unverified; nothing was run when this was written.

**A window is a window to a screen reader (branch `feat/a11y-window-role`, New, not yet released):** the real-KWin Orca run (`ci/kwin-orca`) found a tre window open, active in KWin, taking keys and moving focus, with correct roles for its children, yet Orca kept `Active window is [frame: Clipboard]` and spoke nothing: the app's top-level node had AT-SPI role `unknown` (and a root `dialog` gave no `window:create` either, because the vendored `accesskit_atspi_common` announces a created window only for a root with `Role::Window`). `Tree::build_access_update_titled` now takes `top_level` and makes the root `Role::Window` (AT-SPI `frame`) when it is a normal window whose root has no role of its own, named after the window title (new shared `WindowHandles::title`, so `window.set(title=...)` renames it and marks the tree dirty). A `LayerWindow` and a `PopupWindow` (both have `handles.layer`) keep their root, named after the namespace as before; an app-chosen root role wins. Window focus state already reached AT-SPI for both kinds (`accesskit_winit` `process_event` for `WindowEvent::Focused`; `layer_loop.rs` calls `update_window_focus_state`), so no platform change. Rust test `the_root_of_a_normal_window_is_a_window_and_a_surface_or_chosen_role_is_kept`; the existing titled-root test passes `top_level: false`. The CI driver bug was not the parser: `tools/ci/kwin/kwin-session.sh` did not export `KWIN_CI_DIR`, so `tests/kwin_orca_ci.py` read `/tmp/kwin.log` and `/tmp/orca-debug.log` (the log tail printed later by the workflow showed the `js: TRE_OUT <id> <json>` lines). The script now exports it, the driver falls back to the directory of `SR_SPEECH`, activates by caption substring, makes one attempt, and `tests/kwin_orca_app.py` no longer sets a root role or label. Not run: KWin, Orca and the GUI tests are CI-only for this work.

**Why Orca does not follow focus into a tre window: diagnostics (branch `feat/a11y-window-role`, same experiment):** run 1694 showed the window is a `frame`, active, Orca's locus of focus is the frame, tre gets keys and moves focus, yet Orca never moves to a child. A read of the whole path found no engine bug: `Tree::build_access_update` puts `focused` (else the root) in `TreeUpdate::focus` on every build and the node is in the update (new CPU test `every_access_update_says_which_node_has_the_focus`: Tab, `set_focus_to` and `clear_focus` each change it); a key, click or focus request always asks for a redraw, and the redraw always ends in `update_if_active` whether or not anything was drawn; `accesskit_unix` keeps the window's focus state while the tree is not yet active and builds the tree with it, so the order of `WINDOW_FOCUS` and the first update does not lose a focus; `accesskit_consumer` calls `focus_moved` on any change of the focused id while the host is focused, and the vendored `accesskit_atspi_common` then emits `StateChanged(Focused)` on the new node and `false` on the old. What is left on Orca's side (its source, `event_manager._ignore` and `default._on_focused_changed`): a focus event is dropped silently when the source's state set lacks `focused`, or when `can_be_active_window(frame)` fails (the frame must be `active`, `showing`, not iconified, and its application known to the AT-SPI desktop), or when the source has no parent chain up to the frame. The job now prints the evidence for each: a standalone AT-SPI event listener (`tools/ci/kwin/atspi-events.py`, started before the app) with every focused/active/window event any client gets; `atspi-focus.py --states` with the state set and parent chain of the windows and of the focused or named nodes, before any focus request, after the first key and at the end; every Orca debug line that says why an event was ignored or a window refused, and the focus events of the app's widgets with their following lines; the app's frame count with each key. New opt-in `TESS_RE_A11Y_LOG=1` (`docs/contributing.md`, "Accessibility update log") prints one `A11Y_UPDATE ... focus=<role>:<label> moved=<yes|no>` line per update the engine hands to AT-SPI, so a missing update after a key is visible. The driver also stopped asking for a `push button` (tre's role name is `button`, so the AT-SPI request for Save found nothing) and expects Save's speech from the click or that request, since Tab then goes on to Subscribe. Not run: KWin and Orca are CI-only.

**Accessibility updates no longer wait for the compositor's frame callback (branch `feat/a11y-window-role`, found by run 1698):** the headless KWin of the Orca experiment never sends a Wayland frame callback, so a tre window drew its first frame (`frames=1` after every key) and never again, and `RedrawRequested` stayed withheld by winit (`wayland/event_loop/mod.rs`: `FrameCallbackState::Requested` returns no redraw; tre calls `pre_present_notify` in `crates/engine-py/src/app.rs` before presenting). The accessibility update was only built in the `RedrawRequested` arm of `crates/engine-platform/src/lib.rs` (`update_if_active`), so a focus move, a toggled checkbox or a renamed label reached AT-SPI never: the `A11Y_UPDATE` log showed the four start-up lines and nothing after a key, while tre's own `FOCUS`/`CLICK` handlers ran (they run on input, not on a frame). Not an update that was dropped, an unchanged focus snapshot, or a dirty-flag gate: the closure was simply not called. Fix (`engine-platform`): `PerWindow::request_redraw` records since when a redraw has gone unanswered (`redraw_wanted_since`, cleared when the frame runs); `about_to_wait` (`flush_stalled_access`) sends the tree for a window whose redraw is still unanswered after `ACCESS_STALL` (100 ms) and arms a `WaitUntil` for one still inside it (a deadline already reached is taken back to `Wait`). A window whose frames come at the usual pace answers its redraw within a frame and never reaches the stall, so it builds no extra update and no repaint is forced. Test: `a_redraw_that_waits_past_the_stall_sends_the_accessibility_tree_alone` (`stalled_access`); live: `tests/test_a11y_focus_live.py` (a `Window` with two buttons: a focus the app moves, and the real Tab key through `wtype`, must reach the private AT-SPI bus as `StateChanged(focused)` on the node). `tests/kwin_orca_ci.py` now says, per key, whether an `A11Y_UPDATE` followed it. Layer surfaces keep their own pacing (`frame_pending`): the same stall is possible there and is not handled. Not run: KWin, sway, GUI tests.

## Layout direction, part 1 (branch `feat/direction`; New, not yet released)

**`direction`, logical edges and the scrollbar side (design note: layout direction, PR 1 of 4):** a node property `direction` (`"ltr"` default, `"rtl"`, or `None` to inherit; read-only `resolved_direction`) inherited down the tree. `engine-core` `direction.rs` holds `Direction` (moved out of `scrollbar_props.rs`, where `LAYOUT_DIRECTION` is deleted), `LogicalEdges` (`padding`, `margin`, `inset`, each `[start, end]`) and `PhysicalEdges`; `Node` gains `direction`, `resolved_direction` and `logical_edges` (boxed, usually `None`). `Tree::set_direction` resolves the node and the descendants that inherit it (a subtree is only walked when a node's resolved value changes; `attach_at` and `unlink` refresh the moved child, so a left-to-right tree costs one comparison per attach), hands taffy `Style::direction` through `laid_out_style` (taffy 0.14 mirrors flex rows, the cross axis of columns and grid columns itself) and writes the resolved value into the node's scrollbar (`ScrollbarState::direction`, read by `ScrollbarMetrics::resolve`, which replaces the constant in `BarSide::edge`'s one call). The logical names `padding_start`/`_end`, `margin_start`/`_end` and `inset_start`/`_end` are stored apart from the physical `layout_style` and laid over a copy of it when the style is pushed to taffy, so a change of direction rewrites nothing; `get` of any of the physical or logical names reads the effective value. A physical write (`padding`, `padding_left`, `x`, `left`, `right`, `inset`, `margin*`) takes over the slot on its side in the direction in force at that point of the `set` (the later `set` wins); the border has no layout width in tre (`stroke_width` is paint), so there are no `border_start/end`. The default stays left to right: `Style::direction` is taffy's own default and no logical edge is stored, so every existing layout is unchanged. Not in this part: a horizontal scroll view still starts at its left edge in `rtl`, `text_align`, parley's base direction, arrow keys and the accessibility text direction (parts 2 to 4). Tests: `direction::tests` and `tree::layout_direction::tests` (CPU layout: mirrored row, inheritance, override, reparenting, logical padding and margin, the bar edge) and `tests/test_direction.py` (Python surface; written, not run here). The damage fingerprint ignores the three new fields: a direction change reaches paint as the box (layout) and the bar's edge, which is hashed.

## `mirror_in_rtl` (branch `feat/mirror-in-rtl`; New, not yet released)

**`mirror_in_rtl`, a paint flip for icons under a right-to-left direction (design note: layout direction, mirroring):** a node property `mirror_in_rtl` (`bool`, default `False`, not inherited; reads back as set). The engine already had one transform path every reader shares (`PaintProperties::local_transform`: paint through `composed_transform`, the damage tracker, hit testing, `absolute_position` for `layout_x`/anchors, region collection), so the flip is a term of that path, not a second one: `PaintProperties` gains `mirror_in_rtl` (the setting) and `mirrored` (setting and `resolved_direction.is_rtl()`, written by `Tree::set_mirror_in_rtl` and by `refresh_direction`, so an attach, a detach, an inherited change and an own `direction` all keep it right), and `local_transform` appends `Affine::new([-1, 0, 0, 1, w, 0])` (x -> w - x, about the box center) innermost, before `scale`/`rotation_deg`/`translate`, so a rotation still turns clockwise. A node that is not `mirrored` takes the old branch unchanged (same affine, same fingerprint: the damage fingerprint hashes `mirrored` only while it is true). Runtime change: `mirrored` is in the paint fingerprint, so a toggle or a direction change repaints exactly the node's bounds and lays nothing out again (`set_mirror_in_rtl` does not touch taffy); a scroll view under a mirrored ancestor is never scroll-blitted (the blit already requires a positive scale). **What flips:** the node's fill, border, shadow (its x offset too), gradient, image, path and its whole subtree, text glyphs included (the transform cannot tell, documented: use it on icons, images, shapes, small groups, not on text containers, text inputs, scroll views or terminals). **Hit testing:** the pointer is mapped through the inverse of the same composed transform, so a child of a mirrored group is hit where it is drawn and `hit_test_local` gives its flipped local point; the mirrored node's own box is symmetric, so its hit area does not move. `absolute_position` (hence `layout_x`/`layout_y`) used to return the image of the local origin, which a flip sends to the right edge; it now uses the local right edge when the composed determinant is negative (only a flip makes it so), so a mirrored box reads as where it is drawn and every other transform is unchanged. **Gaps:** accessibility bounds come from layout boxes and ignore every paint transform (`scale`, `rotation_deg` too), so a child inside a mirrored group has unflipped AT-SPI bounds; code that maps window to local coordinates by `absolute_position` plus an offset (scroll views, caret and IME placement, anchored layers) is not flip-aware, so do not mirror a group that holds them. Two nested mirrors cancel (the determinant is positive again). Tests: `layout_direction.rs` (flip matrix ltr/rtl x off/on, a non-mirrored node keeps its transform, inheritance, own direction, attach and detach, no relayout, hit test and `absolute_position` under a mirrored row, nested cancel), `engine-render/tests/damage.rs` (a toggle damages nothing in ltr and the node's bounds in rtl), `engine-render/tests/mirror_in_rtl.rs` (GPU: a right-pointing triangle path in rtl with `mirror_in_rtl` equals the left-pointing one drawn by hand; default, rtl alone and ltr-with-the-property are the plain frame), `tests/test_mirror_in_rtl.py`. Docs: guide RTL section (Mirroring an icon), properties table, `python.md` row (`gen_python_api.py`), `_core.pyi`, `rust.md` rows by hand (not regenerated), migrating-0.6.

## Layout direction, part 2 (branch `feat/direction-2`; New, not yet released)

**Left and Right go by what is on screen in right-to-left text, and accessibility runs have a direction (design note: layout direction, PR 2 of 4):** in a `text_input` whose text has a right-to-left character, ArrowLeft/ArrowRight (with Shift: extend; with Ctrl: by word) are no longer `char_indices` byte moves but parley `Cursor::previous_visual`/`next_visual` (`_word`), asked of the shaper through the existing `Tree::set_field_rows` callback (new `RowQuery::Visual { right, word, extend }`, answered in `TextRenderer::field_rows` from the same shaped layout the field paints from, with the folded and obscured text mapped back to content offsets); no second mechanism. The left-to-right fast path is `FieldText::has_rtl()`: a cached flag (like the text's hash: forgotten on `set`/`DerefMut`, one scan of the text after each change, a superset test `may_be_rtl` for the Hebrew/Arabic/Syriac/Thaana/N'Ko blocks, presentation forms, supplementary right-to-left blocks and the bidi controls), so a field without such a character keeps the old byte math untouched and never calls the shaper (a CPU test drives 400 random Left/Right/Shift presses over ASCII, emoji, ZWJ and combining text against the old math and counts zero shaper calls). The shaped cluster is not always a grapheme (parley splits a base letter and its combining mark here), so a visual step goes on until the caret is on a `unicode-segmentation` grapheme boundary (new dependency of `engine-render`, already in the lock through parley). A plain press over a selection goes to its edge on screen (same row: smaller or larger x; across rows: earlier or later row), which for left-to-right text is the old min/max. Home/End stay logical. One offset at a run boundary is two places on screen, so `TextFieldState` gets `caret_upstream: Option<usize>` (`Some(cursor)`: the caret is on the upstream side of its offset; any other value or an edit/click/drag is the downstream side that was always drawn); the visual step stores parley's affinity there, `draw_field`, `field_caret_rect` and `follow_in` paint with it, and the damage fingerprint hashes it. Measured by the CPU tests, not assumed: `abc שלום def` Right visits 1 2 3 4 10 8 6 4 13 14 15 16 (the two 4s are the upstream side after the space and the downstream side at the Hebrew's right end), Left from the end 15 14 13 12 6 8 10 12 3 2 1 0, the caret's x strictly increasing (decreasing) at each press. Accessibility: `AccessLine` has `rtl` (byte ranges of right-to-left runs, from the shaped glyph runs; empty for text with none, so left-to-right text builds the same runs) and the characters of a right-to-left cluster are placed leftward; `text_pieces` cuts a line at each change of direction, `text_access` sets `TextDirection` per run (it was `LeftToRight` for all) and measures a right-to-left run's `character_positions` from its right edge. The layer surface needs no separate test: `layer_keys.rs` and the winit path both produce `InputEvent::KeyPressed` for `dispatch.rs`, and the arrows are handled below that in shared `Tree` code (Ctrl comes from the same `set_held_modifiers` as Ctrl+Backspace). Not done: a horizontal scroll view in `rtl` still starts at its left edge (offset 0, scrollbar, keys, wheel, `scroll_into_view` and virtual lists all assume it; a mirrored origin touches each of them and is not small), static-text Shift+Arrow selection and terminals still move through the text order, and a caret right after typing at a bidi boundary is drawn downstream until a key moves it. Tests: CPU `bidi_caret` unit tests in `engine-core` (`has_rtl`, query and affinity plumbing with a fake shaper, a layout that cannot answer, run directions and positions from hand-made lines) and `engine-render` (the walks above, Arabic and Hebrew, Shift, collapse, Ctrl words, cluster boundaries, left-to-right parity, access lines from the real shaper), and `tests/test_text_input_rtl_arrows.py` (headless `key_down`). Docs: `docs/guide/text.md`, `accessibility.md`, `nodes-and-layout.md`, `migrating-0.6.md`.

**Typed drop events and `Window.simulate` for them (branch `feat/typed-drop-events`, PR 1 of 5 of the drag-and-drop design; New, headless only):** nodes get `drag_enter`, `drag_over`, `drag_leave` and `drop` with `mimes` (at most 64, names at most 255 bytes, control-character names dropped), `actions`, the pointer as `window_x`/`window_y` (the `simulate` input stays `position=(x, y)`), `event.accept(mime, action)` (in `drag_over`; the answer is kept on the window, readable as `Window.drag_accepted`, for the platform layer to send later) and `event.read(mime, timeout=0.5) -> bytes | None` (in `drop`; timeout 0 to 30 s, all reads of one drop at most 64 MiB). They go to the node under the pointer by hit test; moving to another node sends `drag_leave` to the old and `drag_enter` to the new before `drag_over`. `simulate("drag_enter" | "drag_over" | "drag_leave" | "drop", mimes=, data={mime: bytes}, position=(x, y), actions=)` feeds them; a bad name, count, size or action raises `ValueError`. A drop whose payload has `text/uri-list` also fires the existing `file_hover` (on enter), `file_hover_cancel` (on leave) and `file_drop` (after `drop`) with the parsed `file:` paths, so existing apps are unchanged. `engine-core` `dnd.rs` holds the rules and `DragOffer` (unit-tested); `engine-py` `dnd.rs` the routing. **On Wayland, winit has no data-device support, so `file_drop`/`file_hover` NEVER fire in a Wayland session today (only X11 and `simulate`): PR 2 fixes it; this PR adds the typed events and `simulate` only. Nothing reaches the OS yet, and there is no `start_drag`.** Tests: `cargo test -p engine-core -p engine-py --lib dnd`, `tests/test_typed_drop.py`.

**Typed drop events, review fixes (same branch):** MIME names must be ASCII `type/subtype` with optional `;parameters` (no spaces, control, format or separator characters; bidi overrides and zero-width marks are refused), and are compared ignoring case and kept lowercase (`accept`, `read`, `data` keys, the `text/uri-list` lookup). `text/uri-list` parsing skips entries with NUL or invalid UTF-8 after decoding, cuts a raw `?`/`#`, accepts `file:/path` and `file://localhost/path`, ignores comment and blank lines, reads at most 4096 entries, and is parsed once per drag. The payload is dropped when the drop's handlers return, on `drag_leave` and when another drag replaces it (`read` then raises `ValueError`; only the accepted `(mime, action)` stays); `accept` is scoped to its own `drag_over` event; a nested `simulate` that replaces the drag is not overwritten by the outer step.

## Font features and variations (branch `feat/font-features`; New, not yet released)

**`font_features` and `font_variations` (gap TRE-6, part A):** new text properties on `text` and `text_input`, and keys of the `spans` and `style_spans` dicts, plus `Window.measure_text` kwargs. `engine-core` `font_settings.rs` holds `FontSettings { features, variations }` (tags are `[u8; 4]`, features `u16`, axes finite `f32`; sorted by tag, one entry per tag, last wins; hashed by value with `-0.0` folded) and the parsers for the dict and CSS-like string forms, with errors that name the tag or problem. `TextOptions`, `TextFieldState`, `TextSpan` and `FieldSpan` carry a `FontSettings`; the default is two empty vectors, nothing pushed to parley and nothing allocated. Applied in `engine-render` `text.rs` through `StyleProperty::FontFeatures`/`FontVariations` as builder defaults (`shape_text`, `build_field_layout`) and per range (`push_span_styles`: a kind a span has replaces the node's list for the range, a kind it lacks keeps it). Every key that decides shaping includes them: the text node's per-node cache (`TextOptions::same_layout`), the measure memo (`MeasureKey`/`Entry`, hash, equality, bytes), the field layout memo (`FieldKey`, `FieldLayoutEntry`), the input's `follow_stamp`, `extent_stamp`, `lines_stamp` and `hash_style_shapes`, and the damage fingerprints of text (`options_fingerprint`, its spans) and of a text input (`field_fingerprint`, its `style_spans`). No bundled font is variable, so axes are plumbing-tested only; Roboto has `tnum`, `pnum`, `smcp` and others, and its default figures are tabular, so `pnum` is the measurable feature. Tests: `engine-core` `font_settings` unit tests; `engine-render` key tests (`every_input_of_the_key_separates_entries`, `each_input_of_a_field_layout_is_part_of_its_key`), shaping tests (`font_features_change_the_measure_and_the_measure_memo_keeps_them_apart`, `a_spans_font_features_shape_its_range_over_the_nodes`, `font_features_change_a_field_layout`) and damage tests (text and input); `tests/test_font_features.py` (headless). Docs: `docs/guide/text.md`, `reference/properties.md`, `api/python.md` (regenerated), `migrating-0.6.md`, stubs.

## Wayland drop target (branch `feat/wayland-drop-target`; PR 2 of 5 of the drag-and-drop design; New, not yet released)

**Wayland drops reach windows (fixes: `file_drop` never fired on Wayland):** `winit` 0.30 never binds `wl_data_device_manager`, so on a Wayland session nothing dropped on a window arrived, files included (the guide said so; X11 and `simulate` worked). New `engine-platform` `dnd_wayland.rs` (Linux): a thread (`tre-dnd`) on a second event queue of `winit`'s `wl_display` (as `layer.rs` does), `smithay-client-toolkit`'s data-device state (a `wl_data_device` per seat, version <= 3), started with the first window or layer surface. Its `enter`/`motion`/`leave`/`drop` become `PlatformEvent::Dnd`; the loop finds the surface by the address of its `wl_surface` proxy (a window's raw handle, a layer surface's `Created` pointer; a decoration subsurface finds nothing and is never answered), scales the position by the surface's scale and calls `on_input` with new `InputEvent::DragEnter`/`DragOver`/`DragLeave`/`DragDrop` (each with an `OfferRef`). `engine-py` `dnd::from_platform` runs them through the same `dnd::run` as `simulate` (an enter is also the first `drag_over`).

**Thread hand-off.** The app's answer lives in the shared `DragOffer`: the Wayland thread reads `DragOffer::settled_answer` every 10 ms while a drag is over a window (never while a `drag_over` is half-handled, so no reject flicker between the old answer and the new) and sends `wl_data_offer.set_actions` + `accept` when it changed; unanswered means rejected. Motions are coalesced to one `DragOver` per dispatch batch. The drop cannot wait for the handler's thread, so the bytes are read eagerly on a worker (`tre-dnd-drop`): `receive(mime, fd)` per type through a pipe, the clipboard's `drain` (64 MiB cap, 10 s in all), the accepted type first, then `text/uri-list`, then offered types the clipboard allowlist knows, at most 8; `DragOffer::fill` puts them in hand, `finish` is sent, the offer destroyed, and only then is `DragDrop` delivered. A failed read of the accepted type means no `finish` (the source sees the drag cancelled and keeps its data) and `DragLeave` instead of the drop. Nothing is read before the drop; offered names go through `sanitize_offered` and keep the source's spelling for the wire; an offer of more than 256 names, or none usable, is ignored (never accepted); no payload is logged.

**Legacy `file_drop` apps** never call `accept`: a `drag_over` that ends unanswered on an offer listing `text/uri-list`, with a `file_drop` listener on the window or any node, is answered `text/uri-list` with `copy` (else the first action the source allows), on `simulate` too. `file_hover` cannot fire on Wayland (paths are unknown before the drop). Not covered: the drag source (PR 3), the `ask` action, Wayland has no `link`. Tests: Rust unit tests for names, actions, replies, the eager plan, the payload collector with a fake reader, positions and the surface map; `tests/test_typed_drop.py` for the file-listener answer; `tests/test_wayland_drop_live.py` (a pywayland drag source client, driven by the compositor's virtual pointer) for sway and, unrun, KWin.

**Wayland drop target, review fixes (security review of PR 2):** the `tre-dnd-drop` workers are counted in a `Life` shared with `DndHost`; every libwayland request of a worker (`receive`, `finish`, `destroy`, `flush`, `is_alive`) runs through `Life::wayland`, a gate `DndHost::drop` takes to stop, so none runs or is in flight once the host is gone (before `winit` closes the display), the blocked read has a cancel (`clipboard_host::drain_cancel`, polled every 50 ms) and the host waits up to 2 s for the workers. Every `enter` bumps a generation (the toolkit destroys the previous, dropped offer then): a worker overtaken by it, or whose offer is no longer alive, delivers `DragLeave` and never `finish`es, and an empty read of a dead offer is `Failed`, not an empty payload. `engine-py` `from_platform` ignores a `DragOver` or `DragDrop` whose offer is not the window's current drag (only an enter starts one). `read_one` asks nothing once the budget or the byte cap is spent and collection stops after the first timeout or overflow; a dropped offer that was ignored or untracked is destroyed; `DndHost::start` waits at most 5 s for the thread; the clipboard's selection offers are destroyed at once (the toolkit still appends every `offer` name with no limit, so that much memory is held transiently per selection or drag; it cannot be capped without replacing the toolkit's offer dispatch). `docs/reference/events.md` names `window_x`/`window_y`, not `position`.

## Underline style and color (branch `feat/underline-style`; New, not yet released)

**`underline_style` and `underline_color` on `spans` and `style_spans` (gap TRE-6, part B):** `TextSpan` and `FieldSpan` gained `underline_style` (`UnderlineStyle`: solid default, wavy, dotted, dashed, double) and `underline_color`. The color goes to parley's `UnderlineBrush`, so the solid line is the same rect in the same code path as before; the other styles are pure geometry (`engine-render/src/underline.rs`: a sine polyline stroked at the underline thickness, amplitude 1.5 and period 6 thicknesses; round dots with pitch 3; dashes 3 long with pitch 5; two rules) anchored at the left of each styled glyph run and filled or stroked in the underline's brush, with nothing past the run's width. The style travels beside the shaped layout: a table from parley style index to style, built from the spans only when one asks for a non-solid style. Layout and measure are untouched. Both keys are hashed in the text and text input fingerprints. In Python `underline_style` alone turns the underline on and `underline=False` wins; a bad name raises `ValueError` listing the valid ones. Terminals are unchanged.

## Right-to-left horizontal scrolling (branch `feat/rtl-scroll-origin`; New, not yet released)

**A horizontal scroll view that resolves to `rtl` starts at its right edge:** `scroll_offset` (`"horizontal"`) and `scroll_offset_x` (`"both"`) stay non-negative and count from the start edge, the right one in `rtl`, so the same app code works in both directions; `0` shows the content's right end, `max_scroll` its left end. One choke point turns an offset into a position: `Tree::physical_offsets` (the horizontal offset becomes `max - x` for such a view), read by `Tree::scroll_shift` (child translation: paint, clipping, hit testing, `layout_x`, focus rectangles, accessibility bounds), `Tree::scroll_thumbs_at` (the thumb, so painting, hit areas, damage and the scrollbar hooks) and the sticky shift; the damage fingerprint of a bar hashes its direction so a mirrored thumb repaints. Every input that speaks a physical direction goes through `Tree::physical_sign` (-1 for the horizontal axis of an rtl scroll view, else 1): the wheel and touch pan, a fling, edge auto-scroll, Left/Right, the thumb drag, jump and lane paging, the scrollbar arrows; Home, End, Page Up/Down, `scroll_into_view`'s clamping, the `scroll` event and the range stay logical. A change of `direction` keeps the offset from the start. `scroll_snap` aligns `start` to an item's right edge in `rtl`. A text input's own scroll, the vertical axis and virtual lists are unchanged. Tests: `tree::layout_direction::tests` (CPU) and `tests/test_rtl_scroll.py`.

## Inspector data (branch `feat/inspector-data`; New, not yet released)

**Data for a developer inspector (gap UI-6, tre side only):** `Window.dump_tree(root, max_depth, include, max_nodes)` returns the node tree as nested dicts of plain Python values (`id`, `kind`, `rect` in window coordinates, `visible`, `focused`, `focusable`, `enabled`, `children`; `include` adds `props` (what differs from the engine's default for the kind, read from a scratch tree so the window's tree is untouched), `layout`, `a11y` and `state`), capped by depth (64 by default, 512 at most) and node count (50000 by default) with `truncated` flags. `Window.pick(x, y, all=False)` returns the node input at a point reaches (or the chain to the root), through `Tree::hit_test_input`, so clips, transforms, `mirror_in_rtl` and modal layers count as for a pointer event, and changes nothing. `Node.id` is a read-only `int`. `frame_stats()` gained `last_damage` and `last_damage_kind` (`FrameStats::set_damage` refills one `Vec` in place per frame). In `engine-core`, `tree/inspect.rs` holds `Tree::window_rect` (the bounding box of the composed transform: the path `absolute_position` uses), `Tree::pressed`, `Tree::pick_chain` and `Tree::access_summaries`, which runs `collect_access_nodes`, the accessibility builder itself, and reads the result, so the dump cannot disagree with what a screen reader hears. Guide: `docs/guide/inspector-data.md`.

## Wayland drag source (branch `feat/wayland-drag-source`; PR 3 of 5 of the drag-and-drop design; New, not yet released)

**`Window.start_drag` and `drag_end` (drag out of a window, Wayland):** `start_drag(payload, actions=None, image=None, hotspot=None) -> bool` starts a drag carrying a `{mime: bytes}` payload; the window hears `drag_end` (`e.action` `"copy"`, `"move"` or `"none"`) once it ends. Callable only from a `pointer_down` / `pointer_move` handler with the button held (`engine-py` `drag_out.rs`: a per-window scope flag around `route_input`; elsewhere, headless, X11 and `LayerWindow` give `False`). A drag that starts ends the press like a window move (`pointer_cancel`, no `pointer_up`/`click`, no `window_drag` on the same press). `ValueError` for arguments of the wrong shape (payload not a dict of str to bytes, empty/unknown `actions`, `"link"`, bad `image` or `hotspot`); `False` for what the clipboard's rules refuse (types outside `WRITE_ALLOWLIST`, over 8 types or 64 MiB, a repeat, none; the password-manager hint is refused too). New `engine-platform/src/dnd_source.rs` holds every rule that needs no compositor and is unit-tested: `DragSpec` (checked arguments through the clipboard's `Payload`), `DragIcon` (at most 256 by 256, exactly 4 bytes a pixel, `argb8888()` premultiplied B,G,R,A), `ButtonLog` (which press may start a drag: still held, on this window's surface, at most 5 s old, one drag per press), `SourceMachine` (dragging, dropped, ended; `drag_end` exactly once, a late `cancelled` after `dnd_finished` ignored as sway sends it; bytes are never served after the end; a dropped drag nobody finishes ends as cancelled after 60 s) and `Ticket` (the caller's wait).

**The serial.** `winit` hides button serials, so the `tre-dnd` thread binds a `wl_pointer` of its own on each seat (a second pointer object on a seat gets the same events), keeps the surface under it (`enter`) and the latest `button` press with its serial and which buttons are down; a `leave` or `enter` forgets the held buttons. `wl_data_device.start_drag(source, origin, icon, serial)` takes that serial and the origin `wl_surface` of the press, which must be the window's own (matched by the proxy address, like drop targets). **Thread hand-off:** the loop thread (inside the Python handler) sends a `Request` over a channel to the dnd thread, writes its wake socket and waits on a `Ticket` (1 s, plus 2 s once the thread took it) for a truthful answer; the thread first dispatches its queue (the press is already in it: both queues were filled by the one socket read), retries once after a roundtrip if it found no press, makes the `wl_data_source` (`offer` per type, `set_actions`), starts the drag and does one more roundtrip, so a `start_drag` the compositor refuses (`cancelled` at once) returns `False` and reports no `drag_end`. A caller that gave up meanwhile has its drag ended by the thread. One drag at a time; a second `start_drag` returns `False`.

**Serving and ending.** `send(mime, fd)` goes to the clipboard's bounded writer threads (`clipboard_host::serve_cancelable`: the same `MAX_WRITERS`, `STALL` and `WRITE_BUDGET`, and `write_all_cancel`, which stops within 50 ms when the drag's cancel flag is set at `cancelled`/`dnd_finished`/host drop; `SIGPIPE` is blocked on the writer thread, so a receiver that closed its end is an error). `action`, `dnd_drop_performed`, `dnd_finished` and `cancelled` step the machine; its one end becomes `DndKind::SourceEnd` -> `InputEvent::DragEnded` -> the window's `drag_end`. The icon is a `wl_surface` with a `wl_shm` `ARGB8888` buffer from a memfd (scale 1; hotspot through `attach` offsets, or `wl_surface.offset` for version 5); a compositor without `wl_shm` still drags with its default icon. Needs `wl_data_device_manager` version 3.

**Tests:** Rust unit tests for the rules and the machine (`dnd_source`, `dnd_wayland::tests::dnd_*`, `clipboard_host::tests::dnd_*` for the cancelable writer); `tests/test_drag_out.py` (headless: refusals, `ValueError`s, `drag_end` through `simulate`); `tests/test_wayland_drag_out_live.py` with `tests/wl_drag_target.py` (a pywayland drop target; the compositor's virtual pointer presses on a tre window, which starts the drag): copy with exact bytes and none before the drop, move, an icon, a refusing target, a drop on the app's own window, a drag outside a handler, a type outside the allowlist, a second drag. Written for sway and KWin, run on neither here (no compositor allowed): unverified.

**Wayland drag source, review fixes (security review of PR 3):** (1) `drag_end("move"/"copy")` is no longer reported after a short transfer: `serve_cancelable` takes a `cut` flag that its writer sets when it ends for any reason but the drag's own cancel (a reader that left, a stall, the budget), `send_request` sets it for every refused `send` (before the drop, after the end, a type not offered, no free writer, no thread), and `SourceMachine::finished` ends as `none` when it is set. The drag writers' limits are now generous (30 s without progress, 120 s in all; a dead reader is seen at once by `EPIPE` and the drag's end sets the cancel flag), since giving up early now only costs the drag its result. (2) A `start_drag` the compositor silently ignores no longer leaves a phantom live drag: the machine looks at the thread's own `wl_pointer`: until a `leave`, a `target` or an `action` shows the grab is real, a release of the starting button (any time) or a motion after the start roundtrip (`arm`, so motion the compositor sent before it handled the request does not count) ends it as `none`; a drag still carried after 10 minutes (`DRAG_LIMIT`) ends as `none`, and the thread polls every second while a drag is live. A start that is ended during its own roundtrip returns `False`. [INFERENCE] a compositor that kept sending pointer motion to the origin client during a real grab, without a `leave`, would have its drag cancelled by this: sway and KWin clear the pointer focus at `start_drag`; unverified. (3) `may_serve` now requires `Phase::Dropped`: a `send` before the drop gets a closed pipe and nothing; the docs say the types are announced to every window the pointer passes over and the bytes are sent only after the drop. (4) `hotspot` is checked with a range (no `abs` overflow on `i32::MIN`); a wake write failure abandons the ticket; `drag_out.rs` sums the payload sizes and checks the icon shape (`dnd_source::icon_shape_ok`) on the borrowed bytes before copying; the thread's own pointers are `release()`d at exit. Tests: state machine and writer unit tests, `tests/test_drag_out.py` (extreme hotspots, size cap), and a live case with a target that reads while hovering (`tests/test_wayland_drag_out_live.py`, `prefetch=True` in `wl_drag_target.py`; unrun).

## X11 drag source (branch `feat/x11-drag-source`; PR 5 of 5 of the drag-and-drop design; New, not yet released)

**`Window.start_drag` and `drag_end` on X11 (XDND source):** the Wayland API now also works in an X11 session. `winit`'s X11 backend answers `XdndEnter`/`Position`/`Drop` for its own windows and never starts a drag, so the engine runs the source on a **second X connection** (`x11rb::RustConnection`, a direct dependency now at the version already in the lock, no feature added) on a `tre-xdnd` thread: `xdnd_x11.rs` makes the calls, `xdnd.rs` holds everything that needs no server (message layout, version negotiation, proposed action, when a position is due, which selection request may be answered, and the `Session` state machine over the shared `SourceMachine`), unit-tested (`cargo test -p engine-platform --lib xdnd`, 38 tests).

**Flow.** `start_drag` (loop thread) hands a `Request` to the thread over a channel and waits on the existing `Ticket`; the thread connects, checks that a button is held with the pointer inside the window (`QueryPointer`, `TranslateCoordinates`), refuses a payload type over one `ChangeProperty` request (`maximum_request_bytes`, INCR is not spoken), makes a 1x1 `InputOnly` source window, owns `XdndSelection` with it and sets `XdndTypeList` for more than three types (UTF-8 text is also offered as `UTF8_STRING`). Each 8 ms tick it drains events (`XdndStatus`, `XdndFinished`, `SelectionRequest`, `SelectionClear`), asks the pointer's position and buttons, finds the first `XdndAware` window under it by walking `QueryPointer`'s `child` from the root (honoring a verified `XdndProxy`, versions below 3 skipped) and sends `XdndEnter`/`Position`/`Leave`/`Drop` at version `min(5, target's)`. Positions wait for the status, skip the target's quiet rectangle, and are resent when Shift changes the proposed action. The drag ends with the `XdndFinished` action (or the action it accepted, for a target older than 5, after it has been quiet for 2 s), as one `drag_end`; a cut transfer ends `none`.

**No grab.** The press's implicit pointer grab is the window connection's and a second client cannot take it, so the source polls (`QueryPointer` for position, modifiers and the starting button; `QueryKeymap` for the Escape bit only, while dragging). Consequences, documented: no icon or drag cursor (`image`/`hotspot` ignored), the window keeps getting `pointer_move`/`pointer_up`.

**Security (X11 cannot keep the payload from other local X clients).** From `XdndDrop` until the drag ends **any local X client can read the payload**, as with the X clipboard: the server cannot say who sent a `ConvertSelection` (the requestor window is whatever the sender names) and `SendEvent` can forge a `SelectionRequest`. Nothing can authenticate a requestor; do not put a secret in an X11 drag payload. What the source does is a sanity filter, from the review of PR 5: bytes only after `XdndDrop` was sent (an offered type before it gets property `None`); requests carrying the `send_event` flag are refused; the request `time` must be `CurrentTime` (the drop's own timestamp is `CurrentTime`: a target that converts with a real server timestamp is refused, which would show as a failed read); the requestor must look like a window of the target's client (`plausibly_same_client`, resource-id base) and not be the source; the property must not be a predefined atom or `WM_*`/`_NET_*`/`Xdnd*`/Motif/GTK/XSETTINGS/XKB/KDE named, and a request without a property only goes to the drop's own target window; each type is served at most twice, never after `XdndFinished` or the end; a version 5 target that read and does not finish within 5 s ends the drag as `none`; the data write is confirmed with `check()` (a failed write is a cut transfer). `XdndStatus` counts only while a position is awaiting; `XdndFinished` is believed only after a type was really served (an `accepted=0` one ends `none` any time), and the action reported is the one of the last status, never the one the finish names. Escape is read globally (any app's Escape cancels; that app sees it too). One drag at a time; a lost `XdndSelection` ends `none`; the connection closes per drag. A window destroyed during the target walk (`BadWindow`) keeps the previous target instead of ending the drag; polling of the pointer and keymap stops after the drop.

**Tests:** the Rust unit tests above; `tools/xdnd_target.py` (a ctypes XDND target: accepts or refuses, asks for data early or after the drop, reads `TARGETS`, says `XdndFinished`, prints JSON) and `tests/test_x11_drag_out_live.py` (the tre window as source, the tool as target, XTest through libXtst moving the pointer and pressing Escape; skips without `DISPLAY`/libXtst or when XTest does not move the pointer; **written without an X session and not run yet**). Docs: the guide's "Dragging data out of a window" X11 notes, `docs/reference/window.md`, the stub and `docs/migrating-0.6.md`.

## Session lock, protocol layer (branch `feat/session-lock-protocol`; PR 1 of the session-lock design; New, not yet released)

**The rules of an `ext_session_lock_v1` lock, with no app API yet** (`engine-platform` `session_lock_state.rs`, `session_lock.rs`, `session_lock_tests.rs`; `docs/design/session-lock.md`). A type-state machine (`Pending`, `Locked`, `Unlocked`, `Ended`, `Refused`, `UnlockUnconfirmed`) behind a `LockSink` trait: `unlock_and_destroy` is sent only through a `SendUnlock` token that only `LockedSession::unlock` makes, and a `LockedSession` exists only after `locked` from a pending lock; `finished` after `locked` sends nothing (`Ended`), `finished` before it sends `destroy` (`Refused`); events that do not fit are ignored and logged. Outputs are keyed by registry global name (one surface per name, destroyed on removal, global re-checked at send time); each surface has a recorder (the dispatcher side, `Send`) and a single acker that acks the newest serial once; there is no commit function in the lock role and `commit_size` gives the exact buffer size (none before the first ack). `guard_lock_thread` ends the process with status 70 (`_exit`, no destructors) if the lock thread panics or returns while a session may be locked. No `Drop` impl in the lock code sends a request; `smithay-client-toolkit`'s `session_lock` (which destroys on drop) is not used.

**Tests and checks:** unit tests against a fake compositor that encodes the protocol's error rules (every order of up to five events, 20000 random orders of forty, adversarial cases for each rule, the guard and the exit status); `tools/check_session_lock_unlock.py` in the CI quick checks. Nothing runs against a real compositor yet: unverified.

**Session lock, review hardening (PR 1):** (1) `locked`/`finished` reach the machine only as a sealed `WireEvent` that only the dispatch handler can make (`session_lock_state.rs` is now a private child module of `session_lock`; its constructors are `pub(super)`), tagged with a per-lock `LockGeneration`, so a stale or made-up event cannot build a `LockedSession`. (2) `unlock()` returns a `#[must_use] UnlockSent` and the state stays `UnlockSent` (may hold a lock; a thread that ends there is abandoned) until `confirm_unlock(sent, sync_ok)` turns it into `Unlocked` or `UnlockUnconfirmed`; the real sink treats a full socket (`WouldBlock`) as queued and retries the flush a bounded number of times, and removes a surface it could not flush. (3) The CI script reads whole files, catches wrapped or path-form `destroy`, `UnlockAndDestroy`, braced token literals, a wrapped `Drop` header and any `#[cfg(test)]` other than the explicit test mount; the docs say it is a lint and the type-state is the boundary. (4) `log` ignores a failing stderr. (5) A failed ack leaves the surface unusable (no commit size); `ProcessExit::exit_now() -> !`. (6) `output_added(name, proxy)` / `output_removed` own the sink's proxy registration order.

## Obscured field accessibility leak (branch `fix/obscured-a11y`; Fixed, not yet released)

**An `obscured` text input put its plaintext into the accessibility tree:** `collect_access_nodes` (`engine-core/src/tree/access.rs`) set the access node's value to `state.content` for every `TextField` with no look at `obscured`, so the AccessKit tree (the `TreeUpdate` every adapter gets; UIA and AX read a text input's value, the AT-SPI adapter here exposes no string value for a node without text runs, so on Linux it was in the update but not reached by Orca: not tested) held the password, and `Window.dump_tree(include="a11y")` showed it too. Fix: an obscured field is built with the role `PasswordInput` (when its role is `TextInput`, `MultilineTextInput` or `SearchInput`; the vendored `accesskit_atspi_common` maps it to `password text`) and NO value (`clear_value()`: no text and no length, not one bullet per character; an app-set `value` or `value_text` cannot bring it back). The renderer takes its bullet from `engine_core::OBSCURED_GLYPH`. A text input makes no text runs, so there are none to filter. `AccessSummary` has `password`; `dump_tree` shows role `"password"` with no `value` and redacts the `text`, `value` and `value_text` props of an obscured input to the marker `"[hidden]"` (an empty field reads the same, so the dump says no length either). Toggling `obscured` goes through `Tree::get_mut` (dirty), and the update is built whole each frame, so it follows. Checked and clean: `TESS_RE_A11Y_LOG` prints focus role and label only; the keylog prints event kinds only; the IME gets no surrounding text and `ImePurpose::Password`; copy and cut of an obscured field already return nothing.

**Tests:** Rust `cargo test -p engine-core --lib obscured` (6: role, no value, every string of the update, app-set value, custom role kept, unchanged normal field, runtime toggle, inspector summary); `tests/test_obscured_a11y.py` (headless, through `dump_tree`) and `tests/test_obscured_a11y_live.py` (private AT-SPI bus: password-text role, no `hunter2` in names, descriptions, attributes or the text interface). The Python tests are not run here.

## Drag icon from a node (branch `feat/dnd-kwin-icon`; PR 4 of 5 of the drag-and-drop design; New, not yet released)

New: `window.start_drag(..., image=<Node>)` renders a node of the window offscreen (`Window.snapshot`'s path at scale 1, factored into `PyWindow::render_snapshot`; needs a GPU adapter, a software one will do), crops its box (`Tree::window_rect`, rounded outward, clipped to the window) and box-filters it down (alpha weighted, aspect kept) when over 256 by 256 (`drag_out::fit_icon`; nothing is refused for size). `hotspot` is then in the node's pixels, scaled with the icon, and defaults to the pointer's place inside the node (`DragOut` now remembers the pointer position of the running handler). `DragSpec::set_icon` lets the icon be added after the drag is known to be allowed, so a refused call renders nothing. A node of another window, a destroyed one or one with no area in the window is a `ValueError`; the `(width, height, rgba)` form is unchanged. Rust unit tests cover the downscale, crop and hotspot rules; the headless Python test is `tests/test_drag_out.py` (not run here).

`.forgejo/workflows/kwin-dnd.yml` (manual: wheel job + kwin job like `kwin-orca.yml`) runs `tests/kwin_dnd_ci.py` with `tests/kwin_dnd_app.py` (`source`/`target`) on a real KWin: a KWin script places the two windows side by side, `kwin-input press`/`release` drives a real drag (copy drop with exact bytes, release over empty space, a Node icon, `start_drag` outside a handler). An explicit `hotspot` is moved from the node's own pixels into the (possibly clipped) crop before scaling. The job was written without running it.

## Idle watch (branch `feat/idle-notify`; gap TRE-4 part 1; New, not yet released)

**`App.idle_watch` and `IdleWatch`:** `ext_idle_notifier_v1` for apps with no window (the shell's idle, lock and screen-off handling). `engine-platform/src/idle_host.rs` is a thread with a Wayland connection of its own (`Connection::connect_to_env`, like `clipboard_host.rs`, not winit's: nothing here needs a window or the `Life` gate; one `ext_idle_notification_v1` per watch on the first seat, `get_idle_notification` for `respect_inhibitors=True`, `get_input_idle_notification` (v2, else the v1 request) for `False`), stop flag as a wake socket, `START_TIMEOUT`, `ACK_TIMEOUT` for `add`, and the pure rules in `idle.rs` (`timeout_ms`: finite, above 0, at most 24 days, rounded up to whole ms; `WatchSet`: at most 8, duplicate `idled`/`resumed` ignored, `remove` idempotent). Events reach Python the way `clipboard_changed` does: the thread pushes an `IdleChange` onto a bounded queue and wakes the loop; `engine-py/src/idle.rs` delivers it at the top of the next frame (and from `on_wake`) to the watch's handler (watch or no argument). The app keeps each open watch until `close()`. `App.simulate_idle_watch` and `App.simulate("idle" | "resume", watch=w)` serve headless tests. Tests: `engine_platform::idle::tests::idle_*` (state machine, limits, timeout rules), `tests/test_idle_watch.py` (headless), `tests/test_idle_notify_live.py` (sway lane: skips when the compositor lacks the global). Unverified: the live path against a compositor, the Python tests (not run: no maturin here), a KWin case (follow-up).


## Spike: does the wgpu present path attach a NULL buffer?

`tests/test_wsi_null_attach_live.py` runs a `LayerWindow` and a `Window` on the private sway with `WAYLAND_DEBUG=1`, resizes twice, closes, and records the `wl_surface.attach(nil, ...)` requests in the child's trace per phase (steady, resize, teardown) as a `SPIKE_RESULT` line. It asserts only that a trace and a buffer attach+commit exist; the counts inform the session-lock design (a lock surface must never commit without a buffer).

## Session lock, lock surfaces and the lock thread (branch `feat/session-lock-surfaces`; PR 2a of the session-lock design, `engine-platform` only; New, not yet released)

**The layer thread drives the session lock and draws a lock surface on every output through the normal wgpu present path** (`session_lock.rs`, `layer.rs`, `layer_loop.rs`, `lib.rs`; `docs/design/session-lock.md`, "Lock surfaces"). No Python API (PR 2b); `EventLoopWaker::lock_session()` and `LoopOptions.lock: Option<LockHooks>` are the Rust entry. The layer shell is optional (a lock-only process binds `ext_session_lock_manager_v1` and the required `wp_viewporter`; no viewporter: `LockRefusal::NoViewporter`, nothing sent, status 64). The machine is owned by the layer thread (`LockDriver`); the dispatch handler of a lock surface only records a `configure`. The loop thread is the sole committer and runs, per frame with a configure waiting: reconfigure the swapchain (`LockHooks.on_resize`, no present in flight), `LockAck` (acks the newest configure only if it has that size, sets the viewport destination, replies; a newer size answers `Stale` and the swapchain follows it first), present. New `Role::Lock` on the layer thread: the lock `wl_surface` is made with sctk's `SurfaceData` (scale, enter/leave and frame callbacks now reach it), owns a viewport and a fractional-scale object, and is destroyed only by the machine (lock surface first, the `wl_surface` retired until the loop dropped its wgpu surface). Bufferless commits are impossible for it: `announce` skips it, `Update`/`Size`/`Margin`/`apply_drag` go through `Role::layer()`, `InputRegion` is guarded by `may_commit_bare()`, popups on it are refused, the lock files commit nothing.

**Exit and teardown:** the layer thread's body runs inside `guard_lock_thread`; `LayerHost::drop`, `exiting()` and a guard in `run_windowed_multi_with` (also on unwind) call `exit_if_lock_held()` first: `_exit(70)` while a lock may be held, `_exit(0)` after a confirmed unlock (sticky), nothing sent, nothing destroyed. `stop_layers`/`close_layer`/the thread's final surface loop skip lock surfaces; the loop does not end for lack of windows while locked, and no other window opens. Exit statuses `0`/`64`/`65`/`70` (`lock_exit_status()`). `LockHandle::unlock()` sends `unlock_and_destroy` (still only through PR 1's type-state), runs a `wl_display.sync` with a 2 s deadline on the layer thread's own queue, and reports `Confirmed`/`Unconfirmed`/`NotLocked`; the caller waits 3 s; an unconfirmed unlock makes the status 70 for good.

**Tests and checks:** CPU unit tests against the fake compositor (frame sequence with one and two configures queued, stale ack never sent, failed ack/resize, exit-status table, unlock outcome to status, commit-site count: `cargo test -p engine-platform --lib session_lock`, 45 pass); `tools/check_session_lock_unlock.py` extended (the module path may be named by `lib.rs`, `layer.rs`, `layer_loop.rs`; viewport/fractional destroys; the commit sites of `layer.rs` are pinned). `crates/engine-platform/examples/session_lock_probe.rs` (a Rust locker: solid color through wgpu, stdin `unlock`/`stop`) and `tests/test_session_lock_live.py` (own sway per scenario via `tools/sway_live.sh`: lock and unlock, SIGKILL, SIGTERM, stop while locked, the protocol-trace rules, two back-to-back resizes; the live-sway job builds the probe) **were written without a compositor and are not run**. `engine-py` gets one line (`..LoopOptions::default()`) so it still builds; its compile was not checked here.

**Session lock PR 2a, review hardening (uncommitted on `feat/session-lock-surfaces`):** the lock commands of `LayerController` are `pub(crate)` and `lock_surface` rejects an id already in use; `LockRefusal::exit_status()` follows the process's lock phase (`AlreadyRequested` while a lock may be held is 70) and hosts leave through the new `lock_exit_now` (the probe did `std::process::exit`); output removal tells the loop `Closed` first and the sink keeps the lock surface, viewport and `wl_surface` alive until the loop's `Destroy` (a new surface for that output waits: `RetiredSurfaces::blocks`); surface handles carry the lock generation; `LayerSurfaceInfo.lock`; `LockHandle::unlock` returns `WrongThread` off the loop thread; the unlock sync deadline is 5 s and the caller's wait 7 s; `tools/check_session_lock_unlock.py` pins the crate-level unlock chain and the three destroy guards of `layer.rs`; CI builds the probe only in the shard that runs its test. Not run: anything on sway.

## Session lock, Python API (branch `feat/session-lock-python`; PR 2b of the session-lock design; New, not yet released)

**`App.lock_session(make_window, recover=False)`, `LockWindow`, `SessionLock`** (`engine-py` `lock_api.rs`, `app_lock.rs`, `app.rs`; `python/tess_re`; `docs/guide/session-lock.md`, `docs/design/session-lock.md` "The Python API"). The lock windows are layer-path windows with a `lock` flag: tree, `simulate`, `advance` and `snapshot` work headless, layer settings and popups are refused, and the clipboard, drag-out and file drops are refused on them. `lock_session` raises before sending anything (`UnsupportedPlatform` off Wayland or without the lock protocol, `LockError` with windows in the app or no `wp_viewporter`, through the new `engine_platform::lock_available`); `add_window` raises while the lock is pending or held. The factory runs on the loop thread per output (a factory that raises leaves the output blank); `GpuState::reconfigure_idle` is the present contract of `LockHooks::on_resize` (device idle, then reconfigure) and a frame is drawn only while the lock is pending or held. `SessionLock.unlock()` is the one caller of `LockHandle::unlock` (loop thread only, GIL released, `LockStateError` / `UnlockUnconfirmed`); `finished` and an unlock end the loop, and the process leaves with the lock's sysexits status (`tess_re.lock_exit`, `lock_exit_status`; an `atexit` guard turns a Python shutdown while locked into status 70). Recovery mode retries a refusal 0.2 s doubling for about 5 s (`recovery_schedule`, unit tested). `examples/tess_lock.py` is a locker template for a private test compositor (hardening, one window per output; it refuses to lock unless `TESS_RE_PRIVATE_COMPOSITOR=1` or `TESS_LOCK_ALLOW_REAL_SESSION=1`, and auto-unlocks after 30 s; no authentication until the PAM helper); `tests/tess_lock_test_locker.py` adds stdin commands for the live test and refuses to run without `TESS_LOCK_ALLOW_TEST_UNLOCK=1`.

**Tests and checks:** `tests/test_session_lock_api.py` (headless: lock window, refused settings, refusals of `lock_session` and `add_window`, error types, clipboard refusal), Rust unit tests in `lock_api.rs` (recovery schedule, state names), nine Python scenarios in `tests/test_session_lock_live.py` (a private sway: lock and unlock through the Python API with the protocol-trace rules, SIGKILL, SIGTERM, stop, interpreter shutdown, raising callbacks, unlock off-thread, second locker refused, recovery retries), `tools/check_session_lock_unlock.py` extended to the bindings (one `unlock` call, the places that end the process, the one `atexit`, no `Drop`/`__del__`; mutation-tested). Not run: anything on sway, pytest, wheels, clippy, stubtest, `mypy`; `docs/api/rust.md` has one hand-added row for `lock_available`.


## Session lock, the secret input (branch `feat/secret-input`; PR 3a of the session-lock design; New, not yet released)

**`secret_input`, a password field the engine edits itself, and a lock surface's key path that never makes text** (`engine-core` `secret.rs`, `tree/secret_input.rs`, `TextFieldState::secret`; `engine-platform` `layer.rs`, `layer_keys.rs`, `layer_loop.rs`; `engine-py` `secret_props.rs`, `dispatch.rs`, `app_lock.rs`, `window_events.rs`; `docs/guide/session-lock.md`). From the independent design review of PR 3: (1) on a lock surface the layer thread reports named keys and the fixed name `character` only, never `Key{name = the character}` and never `TextInput`; the character is written by xkb straight into a `SecretText` (eight bytes, wiped on drop, not `Clone`, `Debug` is `<secret>`) sent as `LayerEvent::SecretChar` to the focused `secret_input` and dropped otherwise; key repeat re-emits through it; text input (the input method) is never enabled on a lock surface and its preedit and commit are ignored; the raw key log and the accessibility log are not reachable from the lock role. (2) The node: a `TextFieldState` with `secret` set, whose `content` is only bullets, so nothing the renderer hashes, shapes or stamps depends on the password; the password is a `SecretBuf` (1024 bytes reserved, `mlock`, no `Hash`/`Clone`/`PartialEq`/`Display`/`Serialize`) wiped on `clear()`, Escape, Enter, idle, lost focus, `disabled`, destroy and the end of the lock; `submit_sink` is a socket the engine duplicates and writes `u32 length + bytes` to on Enter with `MSG_NOSIGNAL | MSG_DONTWAIT`, failing at once (and closing its end) on a short write, `EAGAIN` or `EPIPE`. `get("text")`, `get("value")` and every text-editing property raise; events carry `length`; the accessibility node is a password input with no value; `dump_tree` uses an allow-list. No `zeroize` crate is in the lock, so the volatile wipe is a few lines in `secret.rs`. Nothing in this PR spawns a helper or touches an unlock path.

**Tests and checks:** `engine-core` unit tests (carrier, cap, wipe through a raw pointer, framing, partial write, `EAGAIN`, `EPIPE`, every clock) and `tests/secret_input.rs` (the tree: keys, refused text, disabled, clocks, a11y, no printed password), `engine-render` `tests/secret_input_paint.rs` (two passwords of one length damage nothing), `layer_keys` unit tests (a lock surface never hears text, for every keysym), `tests/test_secret_input.py` (headless API, handlers hear no character, the socket frame, a captured log, traceback and repr never hold the sentinel), the live sway scenario `py_secret_input` (a sentinel typed on a virtual keyboard arrives as exactly one frame, no repeat duplicates, no handler heard a character) and rules in `tools/check_session_lock_unlock.py`. Not run locally (owner rule): pytest, the live lane, clippy.

## Session lock, the PAM helper and the locker's authentication (branch `feat/lock-auth`; PR 3b of the session-lock design; New, not yet released)

**`tess-lock-auth`, `tess_re.lockauth`, `examples/tess_lock.py --auth` and `--verify`** (new crate `crates/lock-auth`; `python/tess_re/lockauth.py`; `examples/tess_lock.py`; `packaging/tess-lock/`; `tools/lock_takeover.py`; `docs/guide/session-lock.md`, "Authenticating the user"; `docs/design/session-lock.md`). From the independent design review of PR 3: the helper takes no argument but `--selftest` and no environment input, loads libpam with `dlopen` (no build-time dependency), reads one framed password from descriptor 3 (a socket) and answers with exactly one byte `0xA5` and exit 0 on descriptor 4 (a pipe), or no byte and status 1 (refused) or 2 (could not tell); the conversation answers only the first password prompt, discards info and error messages and refuses every other prompt; success needs `pam_authenticate` and `pam_acct_mgmt` (`PAM_NEW_AUTHTOK_REQD` accepted). **`no_new_privs` is gone** from the template (it stops `unix_chkpwd`), `--selftest` fails when it is set. The locker spawns the helper with `posix_spawn` and `DUP2` file actions by one absolute path with an empty environment, waits on a pidfd off the loop thread (20 s from `submit`), and `ok` needs the byte and status 0. A compose state (`xkbcommon-dl`) gives the lock surface's secret carrier dead keys and compose sequences; a `secret_input` in an ordinary window takes platform text (for `--verify`). The shipped PAM file is self-contained with its own `pam_faillock` directory.

**Tests and checks:** `lock-auth` unit tests (framing and limits, every conversation case, the verdict for every PAM code class, the byte written once and wiped passwords, the self-test) and `tests/confdir.rs` (the real libpam with a throwaway stack of stock modules, `cargo test -p lock-auth --features confdir-tests`; skips without libpam, fails with `TESS_RE_CI`), `layer_keys` compose unit test (a hand-written keymap and `XCOMPOSEFILE`), `tests/test_lockauth.py` (fake helpers: ok, denied, status/byte/extra-byte/odd-byte/killed/timeout/closed, descriptors, no leaks, abort, single shot, the install check, the throttle), `tests/test_tess_lock_template.py` (the authenticator against a recorder), live sway scenarios `py_auth_ok`, `py_auth_denied_and_forged` (a TEST helper at the monkeypatched path records the exact bytes) and `py_takeover`, and `tools/check_lock_auth.py` (one `pam_authenticate`, the byte written once in the success arm, no environment or argument input, `pam_start_confdir` only under the feature, no helper override in shipped Python, one `unlock()` in `release`) with `tests/test_check_lock_auth.py` mutating each rule. Run by the author: `cargo fmt --all`, one `cargo check --all-targets` of `engine-core`, `engine-platform`, `engine-py` and `lock-auth` (with `confdir-tests`), `cargo test -p lock-auth --features confdir-tests` (44 unit tests pass; the real-libpam tests passed 8 of 9: the ninth, a trailing-space password, failed because the test's own `sh` checker trimmed it, so the checker is now `IFS= read -r`, and that was confirmed against the same stack outside cargo, not by a second cargo run), `cargo test -p engine-platform` for the compose test, `check_session_lock_unlock.py`, `check_lock_auth.py` (and its mutations, by a small runner, not pytest), `check_workflows.py`, `check_version.py`, `check_agent_docs.py`, `gen_python_api.py` (no change). Not run: pytest, wheels, clippy, mypy, sway, the live scenarios, the helper against the system's real PAM stack (only the owner's attended kit does that).

**Review round for PR 3b (independent security review; uncommitted):** `lockauth.check_install` now also requires the tally directory `/var/lib/tess-lock/faillock` to be a real directory owned by the locker's user, mode 0700, below root-owned directories (a broken one made every password "unavailable" and the self-test cannot see it, so the locker exits 64 before locking); the helper's `--selftest` prints what it did not check; the helper refuses to run (status 2) when its environment is not empty, before `dlopen`, and the comment that claimed `clearenv` kept `LD_*` out is corrected; a queued outcome is dropped when `abort()` ran first; `Attempt` skips a field that refuses the socket and `Authenticator` drops screens of unplugged outputs; `tools/check_lock_auth.py` also rejects production code after the first test module, the value 165 however spelled, `async` functions and `getattr(.., "unlock")` or a stored `.unlock` in the template (38 mutation cases); `install.sh` has `--destdir` and a fixed `PATH`, `tools/check_install_layout.py` (CI lint job) checks the layout and each refusal of `check_install` with a fake-root predicate and says it cannot prove root ownership or the real PAM stack; the guide's same-user row no longer claims the counter bounds a same-user process.

## X11 drag source: the last message is no longer lost when the drag thread hangs up (branch `test/x11-drag-leave-flake`; `engine-platform` only; fix, not yet released)

**The drag thread makes one round trip before it closes its X connection** (`xdnd_x11.rs`, `Drop for Drag`). An X server closes a client whose socket reports a hang-up *without reading what the client sent last* (`ClientReady` in Xorg's `os/connection.c`; Xwayland shares it), so on a busy server the final `XdndLeave` of a refused or cancelled drag was thrown away together with the source window and the target never heard the pointer leave (the live-sway flake of `test_a_target_that_refuses_ends_the_drag_as_none_and_gets_no_bytes`). A `GetInputFocus` round trip first makes the server handle everything sent so far, as `XCloseDisplay` does; `drag_end` is reported after it, as before. **Tests:** `xdnd_x11::tests` (a stand-in X server on a socket pair records the requests: the leave, the round trip, then the hang-up; it sees the hang-up right after the leave without the fix); in `tests/test_x11_drag_out_live.py` the refused-drag and Escape tests wait for the leave as an event and a failure prints one timeline of the app, the target and the test; `tools/xdnd_target.py` prints an X error instead of exiting on it.


## Logical overlay placement (branch `feat/logical-placement`; engine-core, engine-py; RTL only, not yet released)

**`Start`, `End` and the four start/end corners of `Placement` follow the anchor's resolved direction** (`Placement::physical`, `PlaceInput::rtl`, set from `resolved_direction(anchor)` in `place_layers` and `place_anchored`). In `rtl` the layer opens on the anchor's right for `Start`, the offset's +x is mirrored, flip and shift apply to the physical side and `placed` reports the logical name; ltr takes exactly the old path (`Start` = `Left`). New physical variants `Left`, `Right`, `TopLeft`, `TopRight`, `BottomLeft`, `BottomRight` (Python `"left"` ... `"bottom_right"`) ignore the direction and the offset mirror. Unchanged on purpose: `Align`, layer windows' anchors, dock sides. **Arrow keys:** read and decided not to change: engine-core handles Left/Right only for scroll views (already visual), text carets (visual) and the secret input; there are no tree, tab, radio, slider or stepper controls in the engine (examples are Python), so nothing to mirror; documented in `nodes-and-layout.md`. **Tests:** `overlay::tests` (ltr equals physical, rtl mirrors each of the four with offset, flip/shift near edges, physical names) and `tests/test_overlay_direction.py` (not run locally).

## Text follows the node's direction (branch `feat/text-follows-direction`; New, not yet released)

**Neutral text in an `rtl` node sits on the right.** `parley` takes a paragraph's base direction from its first strong character and has no setter, so digits, punctuation and an empty input were aligned and had their caret placed left to right in a `direction="rtl"` node. The tree now gives a text node its resolved direction (`TextOptions::direction`, set by `refresh_direction`; a text input reads its scrollbar's `direction`, which the tree already kept). `engine-render/src/text.rs`: `effective_align` swaps `Start` and `End` for a static text with no strong character (class L, R or AL, by `icu_properties`' `BidiClass`, the crate and compiled data `parley` already uses, now a direct dependency of `engine-render`) in a right-to-left node, so the layout cache (which keys on the alignment) reshapes when `direction` toggles; `aligned_field` moves a text input's neutral text to the right edge while it fits the box, leaving room for the caret bar, in paint, caret (and so the IME area), selection and hit tests. `damage.rs` hashes the direction of both so a toggle repaints. The measure memo is untouched: alignment moves lines and sizes none. Limit: neutral text keeps its left-to-right visual order. Tests: `engine-render/tests/text_direction.rs`, `tree::layout_direction::tests::a_text_node_is_handed_its_resolved_direction`, `tests/test_text_direction.py`. Docs: `docs/guide/text.md`, `docs/reference/properties.md`, `docs/migrating-0.6.md`.

## `direction="auto"` (branch `feat/direction-auto`; New, not yet released)

**`direction` takes `"auto"`: the direction from the first strong character of the node's text.** `engine-core/src/direction.rs`: `DirectionSetting` (`Fixed(Direction)` or `Auto`; `Node::direction` is now `Option<DirectionSetting>`, `Tree::set_direction` takes it) and `first_strong_direction(&str)` (bidi class L, R or AL by `icu_properties`, which moved from `engine-render` to `engine-core`; `engine-render`'s `has_strong_char` calls it). `tree/layout_direction.rs`: `refresh_direction` resolves an `Auto` node from `Tree::first_strong_direction` (a text node's content; a text input's content, or its placeholder while empty; any other node: the first descendant in tree order that has one) and inherits the parent's direction when there is none; the resolved direction then flows down like an explicit one (taffy, scrollbar, `mirror_in_rtl`, text alignment). **Re-resolution without scanning per frame:** the node store records mutable accesses for direction only after the first `Auto` is set (`Nodes::watch_directions`; a tree that never uses `auto` pays one `bool` test per access); `Tree::settle_directions` looks only at the text nodes and inputs written to since the last call and resolves again the `Auto` nodes at or above them, at the start of `compute_layout` and at the end of `dispatch`, and `add_child`, `detach` and `remove` do the same for the parent chain. `refresh_direction` returns at once when the resolved direction is unchanged, so typing that keeps the direction pushes no style and lays nothing out. `engine-py`: `direction` accepts `"ltr"`, `"rtl"`, `"auto"` or `None` (others: `ValueError` listing `ltr, rtl, auto`), reads back as set; `get("resolved_direction")` settles first and is never `"auto"`.

**Tests and checks:** `layout_direction` unit tests (Hebrew and Arabic to rtl, Latin to ltr, digits and punctuation and empty inherit either parent direction, a placeholder only while the input is empty, a container takes the first strong descendant and falls back to its parent, an explicit direction below an auto node, a mirrored auto row against the default, no recording in a tree without `auto`, a text change that flips lays out once and one that does not invalidates nothing, a layout pass settles text, typing into an auto input, text added, detached and removed below an auto container, reparenting) and `tests/test_direction.py` (read-back, rejection, mirrored row, inherit, flipping with `set(text=...)`, placeholder, typing through `simulate`). CI runs them; locally only `cargo check` and the `layout_direction` unit tests ran.

**Review round for `direction="auto"` (uncommitted).** A masked input (`obscured`, `secret_input`) no longer lets its content decide the direction (only its placeholder, while empty). `settle_directions` looks at each touched text node once (sorted and deduplicated) and walks to its `auto` ancestors only when the node's own first strong direction differs from what it gave them last (`Nodes::direction_seen`, dropped whenever an `auto` node resolves outside a settle); `undo_text_field`/`redo_text_field` settle too. New unit tests: masked inputs and containers, a placeholder re-read when an input is emptied, undo and redo, and a thousand touches costing one look and no resolution; new Python tests for removing the only Hebrew child, masked inputs and undo. Documented: preedit text does not flip the direction until it is committed.


## `reorderable` containers, part 1 (branch `feat/reorderable-core`; New, not yet released)

**Moving the rows of a box, container or scroll view by the pointer and the keyboard, as events; the engine never changes the tree.** `engine-core/src/reorder.rs`: the pure arithmetic ported from tess-ui (`slot_at`, `move_target`, `flow_lines`, `gap_at` with a mirror for right-to-left rows, `edge_step` for part 2, `key_step`, the drop zone) and the types (`ReorderList` on `Node::reorder`, `ReorderRow` on `Node::reorder_row`, `ReorderEvent`). `tree/reorder_drag.rs`: the state machine inside `Tree::dispatch`. A primary press on a row waits for a straight-line move of 4 dp (`drag_start_px` wins when not 0); the drag then cancels the press (the row hears `pointer_cancel`, so no click), the list takes the pointer capture and the row is noted for its `dragged_layer`. The release reports `reorder` (`to_index = slot - 1` past the row, else the slot; nothing when it is the row's own place), `reorder_cancel` `dropped_outside` (the zone is the list's box cut to every clipping ancestor, plus 24 dp) or `tree_changed` (checked at each pointer event, and at once when the row or list is removed or detached). Escape goes through `cancel_gesture`, and a capture that is released or given away through `set_pointer_capture` and `cancel_press`. Refusals: text input, disabled row or list, other buttons, `reorder_exempt`, off the `reorder_handle`, another node holding the pointer. Rows are the children of the list (a scroll view's content's, as for a selection); nodes have no name, so `reorder_items="marked"` with `reorder_row=True` replaces tess-ui's `Reorder_Items`. Alt plus an arrow in `Tree::dispatch` (it reads the held modifiers, which `process_input_inner` sets for the window's winit path and a layer surface alike): Alt only, not in a text input, not during a pointer drag, mirrored in rtl, clamped at the ends, the key taken. `StateLayer::dragged` with `dragged_ms` and `dragged_easing` is the lifted row (it wins over pressed, focus and hover). `engine-py/src/reorder.rs`: the six properties, the events `reorder_start`, `reorder`, `reorder_cancel` (not bubbling; `from_index`, `to_index`, `item`, `reason`, `count` on `Event`), drained after input, after Escape, after Python calls that can end a drag and each frame. A tree with no reorderable node pays one emptiness test per press and key.

**Tests:** `engine-core` unit tests for the arithmetic (to_index, wrap, rtl, reverse, edge step, the zone) and `tree/reorder_tests.rs` through `Tree::dispatch` (the threshold and `drag_start_px`, click stays a click, the press is taken, drops, same place, outside, Escape, lost capture, removed row or list, a row the app moved, refusals, handle, marked rows, scroll view, nested lists, keys with every modifier, rtl, the dragged layer); `layer_keys` checks that a layer surface sends Alt plus an arrow as the named key and `KeyPressed`, which is what the tree reads. `tests/test_reorderable.py` (headless) and the guide's doctests. Not run locally: pytest, the doctests, clippy. Not in this part: ghost, line, autoscroll, announcement (part 2).

## Static text selection follows the screen in right-to-left text (branch `feat/static-text-rtl-selection`; New, not yet released)

**Shift+Left/Right (Ctrl: by word) in a selectable static `text` go by what is on screen when the text has a right-to-left character.** The same mechanism as a text input's caret: `Tree::extend_static_selection_by` asks `FieldRows` a `RowQuery::Visual { extend: true }` about a new `RowSubject::Static { node, text, focus, upstream }` (`FieldRows` now takes a `RowSubject`; `TextRenderer::rows` dispatches to `field_rows` or the new `static_rows`, which shapes with `static_layout`, the layout the node paints, effective alignment included). The cluster/grapheme stepping moved out of `field_rows` into `visual_step`, shared by both. The moving end's side at a run boundary is kept in `StaticSelection::focus_upstream`, valid only while the focus is still that very place. When the visual step does not move (the screen end of the text) the selection goes on into the neighboring selectable text in text order. Text with no right-to-left character (`may_be_rtl`, one scan per key, early exit) keeps the byte moves and never asks; a layout that cannot answer leaves them too. Home and End stay logical; a terminal still moves through the text order.

**Tests:** engine-core tests with fake callbacks (no query for left-to-right text, query shape and side kept, Home/End logical, a refusing layout, the neighbor at a visual end); engine-render tests over real shaped layouts (Hebrew only, the mixed run-boundary walk, by word, no shaper asks for left-to-right text, an `rtl` node with neutral and strong text and each alignment); `tests/test_static_text_rtl_selection.py` for CI. Not run locally: the Python test.

## `reorderable` containers, part 2 (branch `feat/reorderable-visuals`; New, not yet released)

**What shows while a row is dragged, autoscroll and the announcement.** `ReorderList` gained `reorder_line_color`, `reorder_line_thickness` (2), `reorder_ghost` (True), `reorder_ghost_opacity` (0.92) and `reorder_announce` (`"Moved to position {position} of {count}"`; no longer `Copy`). `Tree::reorder_visuals()` works the drop line out of the same `gap_at` a release uses (hidden when `move_target == from` or the pointer is out of the zone) and the ghost from the grab offset kept in `ReorderDrag::grab`. **The ghost is not a snapshot:** the renderer (`Painter::paint_reorder`, after the main walk, inside the damage clip) walks the dragged row's own subtree again under `translate(offset) * parent transform` inside an opacity layer, so it costs no GPU readback and no new renderer machinery (`walk::descend` became `pub(crate)`); the line is one `fill_rect`. `DamageTracker` adds the rects of both to the frame that draws them and to the next one (so a ghost or line pixel is never left behind) and blocks the scroll-copy shortcut while they are up; the ghost is assumed to reach 24 dp past its box (`GHOST_REACH`) for what a row paints outside it. Autoscroll is `Tree::reorder_autoscroll_tick` inside `tick_all`: the nearest ancestor (or the list) scrolling along the axis, `edge_step` over its visible rect (24 dp band, 16 dp per 16 ms scaled by the time since the last tick, at most 0.1 s, the first tick counts as 16 ms), at once through `scroll_axis_by`; `edge_scroll_tick` stands aside during a row drag. The announcement is made where the `Move` event is queued (`Tree::announce`, polite), for the pointer and the keyboard, not for a drop that leaves the row. Python: five new list properties (`reorder_line_color`, `reorder_line_thickness`, `reorder_ghost`, `reorder_ghost_opacity`, `reorder_announce`), stubs and docs (guide sections and the pinned-launchers recipe as doctests, properties, events).

**Tests:** `tree/reorder_tests.rs` (line for column, horizontal, wrapped and right-to-left rows, hidden for a stay and outside the zone, color and thickness, the ghost's grab offset and `reorder_ghost` off, autoscroll with an advanced clock in both directions with the gap following the content and stopping on release, a press that never became a drag scrolls nothing, announcement once per move by pointer and keyboard and never for a stay, a custom and an empty template); `engine-render/tests/partial_redraw.rs` (GPU: every step of a drag, partial redraw equals full redraw); `tests/test_reorderable.py` (properties, validation, defaults). Not run locally: pytest, the doctests, GPU tests, clippy.

## Tablet and stylus events, part 1 (branch `feat/tablet-events`; New, not yet released)

**The model.** `InputEvent::Tablet { position, pressure, tilt_x, tilt_y, distance, twist, tool, buttons, phase }` in `engine-core` (new `tablet.rs`: `TabletTool`, `TabletPhase`, `TabletButtons`, and `TabletRouter`, the pure rule for which node a tool's events go to). A hovering tool goes to the node under it; `Down` captures the node under it for that kind of tool until `Up` (one capture per tool kind, a gone node means the rest of the stroke reaches nothing); a `proximity_out`, `proximity_in` or second `down` while a stroke is open delivers an `up` to the old capture first (`TabletRoute::lift`); a tool is aimed with `hit_test_input`, so an open modal layer blocks the page beneath, while a stroke captured before the layer opened keeps its capture; the router sets `tip` in `buttons` from the contact state whatever the source said. `engine-py` (`tablet.rs`, wired like touch in `process_input_inner`) delivers a bubbling node event `tablet` with `phase`, `tool`, `pressure`, `tilt_x`, `tilt_y`, `distance`, `twist`, `buttons` (new `Event` fields; `phase` is shared with pan and pinch) and `window_x`/`window_y`, modifiers stamped; values from the platform are clamped. `Window.simulate("tablet", phase=, tool=, pressure=, tilt_x=, tilt_y=, distance=, twist=, buttons=, node/x/y)` drives it; `scale::to_logical` divides the position; the event counts as input for `frame_stats()['input']`.

**Decisions.** Nothing is emulated from a tablet event (apps opt in). The emulated pointer events a compositor sends beside a pen are not deduplicated here: real dedup belongs to the Wayland part, which is the only place that can tell them apart. No platform code (winit, Wayland) is touched; `Tree::dispatch` has an arm that does nothing.

**Tests:** `tablet.rs` unit tests (names, button set, hover, capture, pen and eraser apart, gone node, lift first, stale capture, a second down), a `scale.rs` test, `tests/test_tablet.py` and a doctest block in the guide's "Tablet and stylus" section; written blind, run on CI.

## Tablet and stylus events, part 2 (branch `feat/tablet-wayland`; New, not yet released)

**Real tablets on Wayland.** `engine-platform` gets `tablet.rs` (the `want()` switch), `tablet_translate.rs` (pure) and `tablet_wayland.rs` (thread). `Node.on("tablet", ...)` calls `engine_platform::tablet::want()`; the loop starts `TabletHost` in `about_to_wait` once it is set and the display is Wayland. The thread `tre-tablet` is on `winit`'s `wl_display` like the drop target (`Backend::from_foreign_display`, own queue): it binds `zwp_tablet_manager_v2` (stable `wp::tablet::zv2` of `wayland-protocols` 0.32.13, no feature or dependency change), a tablet seat per `wl_seat` (seats that come later through the registry handler), and one `ToolTranslator` per tool object. The pad objects the compositor creates (with their groups, rings, strips, dials) are bound and ignored; they need `event_created_child` entries or the library panics. A compositor without the manager starts nothing and says nothing.

**Translator.** `ToolTranslator::feed(ToolEvent) -> Vec<Report>`: nothing before `frame`; at `frame` one report per transition: `proximity_in`, each tip change (`down`/`up` from the protocol's requests and from `BTN_TOUCH`, deduplicated against the tip state), `move` only if no transition carried the new values, and on `proximity_out` or `removed` an `up` (if the tip was down) before `proximity_out`. A first report waits for a position. Pressure and distance /65535 clamped; pressure 0 while the tip is up and distance 0 while it is down; tilt clamped to +-90; rotation `rem_euclid(360)`; `BTN_STYLUS` is `barrel`, `BTN_STYLUS2` `barrel2`, the tip button the tip; slider and wheel unread; unknown tool types leave the type unchanged. An enter on another surface while one is open closes the old one first.

**Decisions.** (1) *Dedup, which turned out not to be one:* sway (`wlr_surface_accepts_tablet_v2` in `cursor.c`, read from source: the pointer is simulated only for surfaces whose client has not bound a tablet seat, or while the floating modifier is held) sends a client either tablet events or emulated pointer events. KWin (`input.cpp`, also read from source and not run: `isClientSupported` checks, emulation only behind `KWIN_WAYLAND_EMULATE_TABLET=1`) may not emulate a pen as a pointer by default for a client without a tablet seat. So the engine does not bind the protocol for an app that never listens; it binds from the first `tablet` listener on and stays bound until exit. For a listening app whether its pen still sends `pointer_*`, `click` or scroll depends on the compositor (not on sway) and was not exercised on any device; the engine still emulates nothing (a pointer fallback for nodes that do not listen is a possible follow-up). Real mouse input is never touched. (2) *Coordinates:* the protocol's surface-local logical coordinates leave the Wayland thread unscaled; the loop thread multiplies by the surface's scale (`window_position`, as for drops) and `engine-py` divides it by the same scale, as for a pointer. (3) *Layer surfaces:* covered with no extra work: the layer thread's surfaces are on the same display and are matched by proxy address like drops (`PerLayer::surface`, `PerLayer::scale`); session-lock surfaces are in neither table and get nothing. (4) The tool cursor is not set (documented). (5) A frame with two transitions delivers both events, in order, instead of one: a tool arriving with its tip down gives `proximity_in` then `down`, so every stroke starts with a `down` and ends with an `up`.

**Tests:** `tablet_translate.rs` unit tests (nothing before the first frame, an unchanged frame, phases and one event per frame, down/up from both sources, arriving touching, scaling and clamping, hover values, tool and button mapping, leaving while touching, removal mid-stroke, two tools, an enter on another surface, a tool that never entered, scaling by the surface's scale) and `tablet_wayland.rs` (the mapping of raw protocol events; `proximity_in` needs a real `wl_surface` proxy and is not constructed). No protocol-level fake compositor exists in the tree, so nothing drives the Wayland dispatch itself. **Not exercised: any real device or compositor** (the owner's rules allow none; the private sway has no input devices and uinput is forbidden). Checked locally: `cargo check` of the four crates (all targets) and the 15 `tablet` unit tests; the live Wayland lanes are expected unaffected because the thread starts only for an app that listens [inference].


## A click never lands inside a grapheme (branch `fix/click-snaps-to-grapheme`; New, not yet released)

**Pointer lookups return offsets on grapheme boundaries only.** `parley`'s `Cursor::from_point` stops at every character of a multi-character shaping cluster (it splits the cluster's advance equally among them), so a click or a drag could end between a letter and its combining mark, inside a ZWJ emoji sequence or a skin tone pair, or inside pointed Hebrew, a Devanagari conjunct or a Thai stack, and a typed character then split the sequence. Keyboard caret moves already stepped over whole graphemes. One helper in `engine-render` `text.rs` (`click_offset`, built on `snap_to_grapheme` and the same `is_grapheme_boundary` the keyboard path uses) now answers `hit_test_text` (selectable static text: press and drag), `hit_test_position` (text input click and drag) and the vertical caret move's goal-x lookup. A hit offset that is already a boundary (all plain text) costs one test, with an ASCII fast path and no allocation; an offset inside a grapheme goes to the start or the end of that grapheme, whichever caret is nearer the click on screen (the carets are read from the layout, so right-to-left runs, where the start is on the right, need no special case). `text_offset_under` (link hit test) and `field_unit_at` (double and triple click) report the start of the grapheme when the cluster under the point begins at a combining mark; `text_range_at` (word and line selection) already returns word and line edges, which are boundaries.

**Tests:** the two `text_shaping_goldens` cases that pinned this gap are no longer ignored; new cases cover pointed Hebrew in both directions (the carets are exactly the grapheme boundaries), Arabic marks and a marked lam-alef, Devanagari syllables, a drag end that never goes backwards, a text input click, and plain ASCII unchanged (left half before, right half after). The Devanagari sweep case now expects the syllable, not its second character, under the pointer.

**Known limit:** an obscured (password) field shows one bullet per character, so a click between two bullets can still map to a content offset inside a grapheme of the hidden text; nothing leaks (only offsets move) and this is unchanged from before.

## Session lock: system test with real root and real PAM in CI (branch `ci/lock-system-test`; New, not yet released)

**What.** `tools/ci_lock_system_test.py` replaces the owner's attended kit (checks 0, 1/2, 7, 8 and 12) with machine proof. It runs as root inside the CI container, with a throwaway account (random password, never printed or logged), against the release helper (`cargo build --release -p lock-auth`, default features; it also checks the binary carries no PAM test hook). Phases: `install` (the real `install.sh` without `--destdir`: root ownership and modes, tally directory owned by the account, `check_install` passing as the account on the real paths, a second install refusing, `--force` keeping `.bak-` copies), `negative` (15 ways to break the install, each refused by `check_install` with its reason, the install restored exactly afterwards), `template` (the real `examples/tess_lock.py --lock --auth` exits 64 with "install check failed, nothing was locked" when the PAM file is missing or group-writable), `hostile` (a hostile environment or argument vector gives exit 2 and no byte; the helper runs unprivileged, without `no_new_privs`, not dumpable), `kill` (the helper killed while armed, mid-frame and, if PAM's failure delay leaves a window, inside PAM is `unavailable`; a silent helper times out and is reaped; a later right password works; no child left) and `pam` (the packaged PAM file with the real `pam_unix` as an ordinary user: the right password is exactly byte 0xA5 and exit 0, a wrong one writes nothing, failures are counted in `/var/lib/tess-lock/faillock` and the system counter stays 0, the right password works after four wrong ones, five wrong ones lock the account for the documented 120 s until `unlock_time` runs out or root runs `faillock --reset`).

**Wiring.** Each job's root step is its last one (`shell: bash`, `HOME=/root`, `TESS_RE_CI_SYSTEM=1`, `PYTHONDONTWRITEBYTECODE=1`, skipped for pull requests from forks, and it hands the workspace back to the unprivileged user afterwards). Rust job: a release build of the helper, then the script. Python job: the same build and `--phases install,template --python .venv/bin/python`, because only that job has the extension the template needs. Guards (`guard_problems`, each tested in `tests/test_ci_lock_system_test.py`, all failures printed): `TESS_RE_CI_SYSTEM=1`; `CI=true`, an Actions variable `true` and the repository inside `GITHUB_WORKSPACE`; euid 0; `/run/.containerenv` or `/.dockerenv`; at least two independent signs of a container; a `/proc/self/uid_map` that is not the identity map (CI runs rootless); no toolbox or distrobox; `/` an overlay and no mount point at or above an install path; and no name starting with `/etc/pam.d/tess-lock`, `/usr/lib/tess-lock` or `/var/lib/tess-lock`, and no account. Cleanup runs in `finally` (also on SIGTERM and SIGINT) and removes exact names only. If the container cannot run `unix_chkpwd` for an ordinary user (`NoNewPrivs`, a `nosuid` mount, an unmapped group, no setid bit) the script prints a loud SKIP of the whole test and exits 3; only `TESS_RE_CI_SYSTEM_ALLOW_SKIP=1`, which the workflow does not set, makes that 0.

**Docs.** The texts that said "only the owner's kit" (`tools/check_install_layout.py`, `install.sh`, `docs/guide/session-lock.md`, `docs/contributing.md`, the template and unit file comments) now name this test and say what stays with the owner: the real machine's PAM stack and account, the keyboard layout and dead keys, a compositor session, suspend and resume.

**Not exercised.** The script was written blind and has not run anywhere: no root, PAM or account changes were made while writing it (owner rule). Checked locally only: compile, the guards refusing on this workstation, the pure helpers, `tools/check_workflows.py`, `cargo fmt --check`. Unknown until the first CI round: whether the runner's container allows `unix_chkpwd` (setgid `shadow`) for a non-root user, the exact `faillock` output format when no tty or remote host is set, and whether PAM's failure delay leaves a window for the mid-PAM kill.

## Session lock: typing, dead keys, compose and the screen reader in CI (branch `test/lock-typing-orca`; New, not yet released)

**What.** The machine-provable rest of the owner's attended lock kit (checks 3 and 4) is CI now. Live sway scenarios `py_secret_dead_keys` (layout `us(intl)`) and `py_secret_compose_key` (`compose:ralt`) type raw evdev keys on a virtual keyboard with that keymap into a lock window's `secret_input` and assert that the socket the engine writes to gets exactly the UTF-8 bytes of the composed characters, that the field's `input` lengths count characters and not key presses, that no handler saw a character, and the rules libxkbcommon applies: a dead key then a key with no sequence types nothing (the sequence is cancelled and the breaking key swallowed), and a dead key left half-typed by Enter does not leak into the next password. `SwayInput` takes a layout, variant and options (default `us`, unchanged for every other test) and `press_codes` for raw key codes. The compose table is the system's `en_US.UTF-8` file through `LC_ALL` set for the locker only, or a small file through `XCOMPOSEFILE` on an image that has none.

**Screen reader.** The manual `kwin-orca.yml` lane gained two password fields in `tests/kwin_orca_app.py` (a `secret_input` and an `obscured` text input) and a case in `tests/kwin_orca_ci.py`: a sentinel typed with `kwin-input key` must not be spoken by Orca as a character or the word it spells, the keys must have reached the window (else the case fails instead of proving nothing), and a plain text input typed the same way is a printed control.

**Assertion floor.** `tools/ci_lock_system_test.py` counts the passed assertions per phase and fails the run when a phase ran fewer than its floor (`PHASE_FLOORS`, a little below a full run), so a degraded or partly skipped run cannot stay green. The floor logic is a pure function tested in `tests/test_ci_lock_system_test.py`.

**Docs.** `docs/guide/session-lock.md` and `docs/contributing.md` now say the dead-key, compose and screen-reader proof is CI; what stays with the owner is the owner's own keymap and a real GPU and multi-monitor session lock.

**Not exercised.** Written blind: no sway, KWin, Orca or test run locally (owner rule). Checked locally only: compile, the pure floor function, `tools/check_workflows.py`.

## Session-lock attended kit: replaced by machine proof

The owner's attended session-lock kit (a nested sway on his desktop, 13 checks) was retired. Its checks are covered as far as CI can: the real root install, the packaged PAM stack with `pam_unix`, the private faillock, helper kills and install breakages by `tools/ci_lock_system_test.py` (88 and 31 assertions, with a per-phase floor); dead keys and compose through the layer path, exact bytes and character counts by two live-sway scenarios; Orca silence for a `secret_input` by the manual `kwin-orca.yml` run (weak evidence, see the guide). Not covered and left for a later small kit when tess-shell enables the lock: the owner's own keymap, real password and PAM stack, and a real GPU or multi-monitor session lock. The development timer and the real-session guard stay until that kit passes.

**Bench trend (branch `ci/bench-trend`):** `tools/bench_trend.py` (stdlib only) parses the `BENCH <scenario> <metric> <value>` lines into JSON, compares them with the committed `docs/bench-baseline.json` (table with delta and percent, a regression is a rise of more than 5 percent or any rise from 0) and can rewrite the baseline (`update`) or append a history line. `.forgejo/workflows/bench.yml` runs the comparison after the benchmark and prints the JSON in the log (no artifact upload is used in these workflows); it never gates. The baseline starts as `{}` (every counter shows as new) until a Bench run on `main` fills it. `tests/test_bench_trend.py` covers the pure logic. Not exercised: the workflow and the new tests ran nowhere yet (owner rule: CI only); checked locally: `py_compile`, `tools/check_workflows.py`, one inline compare.

## System fonts: Thai text drew as boxes when the system's pick was a bitmap font (branch `fix/thai-fallback`; fix, not yet released)

**What.** With system fonts on and a Latin family such as Roboto, Thai text drew as one `.notdef` box per character on a machine that has both a TrueType Thai font and the X11 misc bitmap fonts, although the Thai font worked when named as the family. The system fallback for a script is one family, the best fontconfig match to a sample of the script; for Thai that match is a bitmap font (`7x13.pcf.gz`) ranked level with Noto Sans Thai. The renderer cannot read it, so the script had no usable fallback at all and nothing tried the next font.

**Fix.** Before text is first shaped in a script, the renderer now checks the system's fallback for it once (`engine-render/src/script_fallback.rs`). When no family in the list has outlines for at least half of the script's sample characters, the list is replaced by the families of a short per-script preference list (Noto first; Thai, Hebrew, Arabic, the Indic scripts, Lao, Khmer, Myanmar, Georgian, Armenian, Ethiopic) that do have them. A pick that works is left alone, as is a script the list does not know, and nothing is checked with system fonts off. The check reads one font file per candidate family, once per script and collection.

**Tests.** The shaping golden `thai_falls_back_to_an_installed_thai_font` runs again (it was ignored with this bug as the reason). Unit tests in `script_fallback.rs` cover an empty collection, a script with no fallback, an unreadable or non-covering pick being replaced, a working pick kept, and the once-per-script rule.

**Not exercised.** Machines without the bitmap fonts take the unchanged path: the system's pick is usable and is kept.

## Tablet and stylus events, part 3 (branch `feat/tre-8-tablet-layer-kit`; New, not yet released)

**Layer surfaces.** Part 2 already delivered tablet events to layer surfaces (`tablet_event` finds a surface by `wl_surface` with the drop thread's `surface_target`, which includes opened layer surfaces and never a lock surface). This part pins it: `layer.rs` takes its logical-to-physical conversion into one function, `physical_position`, that the pointer and touch path use, and a test module `tablet_parity_tests` checks that `Report::into_input` gives the same position at scales 1 to 3 and that `find_target` picks a layer surface by key and nothing for a lock surface or an unopened one. No behavior changed.

**Attended kit.** `tools/tablet_kit.py` (owner only: `TESS_RE_ALLOW_REAL_SESSION=1 TESS_RE_TABLET_KIT=1`) opens a layer surface on HDMI-A-1 only (and an ordinary window with `--window`), has no quit key (a timer, 90 s default, 300 s at most), sends no input, and logs every `tablet` event and a summary as JSON lines. The checklist is in `docs/contributing.md` ("Tablet kit"); results are to be written down before the kit is deleted. Not run by anyone yet.

**Not done (follow-up).** A pointer fallback for nodes that do not listen: it needs the engine to know which events the compositor still sends as pointer events, which was not observed on any device; left out as not clearly safe.

## Tab stops for a text input (TRE-9; branch `feat/tre-9-tab-stops-impl`, on the spec PR; New, not yet released)

**`tab_width` on `text_input`** (int 1 to 32, default 8; `ValueError` for anything else, bool and `None` included; settable at creation, readable). A tab ends at the next multiple of it from its line's start; columns by `unicode-width` per character (wide = 2, combining mark = 0, a line break resets). Paint and layout only: `content` keeps `"\t"`. In `engine-render/src/text.rs` `Glyphs` gets `tab` (the width while the text has a tab and is not obscured, else 0) and the one-for-one substitution becomes `Columns`/`Shown`: a tab is shaped as that many no-break spaces (the first the arrow when `show_whitespace` is on), so it never splits across rows. `substitute`, `to_display_offset`, `from_display_offset` and the `DisplayMap` sums go through it; a click inside a tab's width goes to the nearer end (the first on a tie). `tab_width` is in the layout stamps and the damage fingerprint. `unicode-width` 0.2.2 (already in the lock) is a direct dependency of `engine-render`.

**Not done:** `text` nodes (the spec's other target: their selection and hit-test have no display map yet), `tab_stops`, the terminal; while an input method composes the tabs show unexpanded (the composition path shapes raw text, as it does for `show_whitespace`); a proportional font gets "this many spaces", not pixel stops.

**Tests:** six `text.rs` unit tests (columns, a tab at a stop, a line break, wide and combining characters, the arrow, offsets and the snap, the display map, obscured and no-tab text), `tests/test_tab_stops.py` (default, validation, `text` refuses it, the caret moves with the width, Right and Backspace take a tab whole, stops per line) and a guide doctest block; the CI runs them. Only the Rust unit tests were run locally.

## RTL sticky edges (branch `feat/rtl-sticky-edges`; New, not yet released)

**A sticky node in a sideways `"rtl"` scroll view holds the right edge**, its start, `inset` pixels in from it, and is pushed out by its parent's left end; before, it held the left edge whatever the direction ("sticky has no logical side yet"). `Tree::sticky_shift` (`engine-core/src/tree/layout.rs`) takes the viewport's right edge in content coordinates (the physical offset plus the view's width) when `physical_sign(view, Horizontal)` is negative and clamps the node's right side to it, no further left than its parent's left edge. Left-to-right views, vertical scrolling and virtual lists are unchanged (an existing test pins the left-to-right case); paint, hit testing, window coordinates and accessibility bounds follow because they all read `scroll_shift`. Guide: "Right-to-left layout" and "Sticky headers" no longer say sticky is left-only. **Tests:** three new `sticky` tests in `tree/tests.rs` (right edge held, inset from the right, left-to-right unchanged), run locally.

## Window lists and previews for a shell: the spec (TRE-4; branch `feat/tre-4-protocol-spec`; docs only)

`docs/design/toplevel-capture.md` (spec only, no code): `ext-foreign-toplevel-list-v1`, `wlr-foreign-toplevel-management-unstable-v1` and `ext-image-copy-capture-v1` with `ext-image-capture-source-v1`, for the shell's task list and window previews. **Finding: the wayland.app registry lists KWin 6.7 with none of the four**, and KWin master's `src/wayland/` has no handler file for them (it has `plasmawindowmanagement.h` and `screencast_v1.h`); so the shell's own desktop is not covered, and a KWin backend (plasma window management, `zkde_screencast`, PipeWire) is left as an optional last PR for the owner to decide. The page states which facts are unverified (the KWin evidence is a file list, nothing ran on a compositor, sway's headless capture is unchecked), a proposed Python API (`app.toplevels()`, `Toplevel`, `capture()`), the security and accessibility notes, a CI-only test plan, and a split into five PRs. The ext and wlr handles cannot be joined by any protocol field, which the API accounts for.

## Tab stops for static text (TRE-9; branch `feat/tre-9-static-text`; New, not yet released)

**`tab_width` on a `text` node** (same property, validation and default 8 as on `text_input`; `TextOptions::tab_width`, a layout input: in `same_layout` and the damage fingerprint). Static text keeps its selection and spans in content bytes, so every query runs on a shown copy and maps back (`engine-render/src/text.rs`): `tabbed(state)` is `None` for text with no tab (one scan, no other cost) and else the content with tabs expanded and its spans and selection moved; `text_extent`, `draw_painted`, `hit_test_text` (a click inside a tab: the nearer end), `text_offset_under` (the tab), `text_range_at` (a double click takes the whole tab), `move_focus_lines`, `static_rows` (a step crosses the tab whole) and `access_lines` (a tab's cells are one entry: its first place, their summed width; `start`, `end` and `rtl` in content bytes) go through it. `TextRenderer::measure` expands before its memo, so a content-sized node is as wide as its tabs make it and the memo key needs no new field. `Window.measure_text` has no `tab_width` argument and measures with 8.

**Not done:** a `tab_width` argument for `measure_text`, `tab_stops`, the terminal.

**Tests:** three `text.rs` unit tests (the shown copy and the snap, the measure, accessibility lines and the point queries), five more in `tests/test_tab_stops.py` for `text`; CI runs them. Only the Rust unit tests were run locally.

## Counters for audit items F1, F4 and F6 (branch `feat/audit-counters`; tests and docs only)

`editor_bench` (`crates/engine-render/tests/editor_bench.rs`, run by the manual Bench workflow, never gating) gets three scenarios: `editor_line_blink` (a blink on a one-line input: damage area, F4), `editor_drag` (`hit_test_position`, `field_unit_at` and `field_rows` per step in the 400-line input: layouts built and memo hits, F1) and `editor_list_scroll` (wheel over the 600-row scroll view in the 2,000-node window: damage walks, F6). `report_resize` became `report_walks` with the scenario's name. The keystroke, blink, resize and terminal scenarios (F1, F4, F6, F10) already existed with a committed baseline. No engine code changed, and nothing is asserted; `docs/bench-baseline.json` gets the new scenarios after the first Bench run.

## Window list host, PR 1 of the TRE-4 plan (branch `feat/toplevel-capture-1`; `engine-platform` only, no Python, New, not yet released)

`engine_platform::toplevel` (all platforms, no Wayland): `Window` (`id`, `title`, `app_id`, `state: Option<WindowState>`, `control`), `ToplevelChange` (`Opened`, `Changed`, `Closed`), `ToplevelError` and the `Model` state machine: properties apply at `done`; the ext list is the list and its identifier the id; a `zwlr_foreign_toplevel_handle_v1` is joined to a window for state and control only when its `(app_id, title)` pair is unique in both lists, else not at all (no guess). Titles are cut at 4096 bytes, an identifier that is not 1 to 32 printable ASCII bytes is not listed, the table holds 512 windows. `ToplevelHost` (Linux, `toplevel_host.rs`, same shape as `IdleHost`): a thread with its own connection that binds the ext list (required), the wlr manager and a seat (optional); `windows()`, `activate`, `close` and `set_minimized` (a request is sent only for a joined window; `false` otherwise), and the start's windows are asked for, not announced. Teardown is `stop`, one round trip, handles, then the list.

**Not done (later PRs of the plan):** the Python API and `supports()` (PR 2), capture (PRs 3 and 4), `outputs` (needs `wl_output` names) and `set_rectangle` (needs a surface). **Tests:** 12 model unit tests, run locally; the thread has no test of its own in this PR (it needs a compositor: the live-sway list test comes with PR 2, as the plan says).


## Window list in Python, PR 2 of the TRE-4 plan (branch `feat/toplevel-capture-2`; New, not yet released)

`app.toplevels(*, on_open, on_change, on_close)` returns a `ToplevelWatch` (`windows`, `on`/`off`, `close`, `closed`; four per app) of `Toplevel` objects (`id`, `title`, `app_id`, `state` as a frozenset or `None`, `control`, `outputs` (always empty), `alive`; `activate()`, `close()`, `set_minimized(on)`, which raise `UnsupportedPlatform` without `control`). `tess_re.supports("toplevel_list")` and `"toplevel_control"` come from `engine_platform::toplevel_available` (a registry probe, remembered like `lock_available`). The host thread delivers through a bounded queue (2,048 changes; on overflow the watches resync from a snapshot) at the top of the frame and on wake, like the idle watch. `app.simulate_toplevels()` and `simulate("toplevel_open"|"toplevel_change"|"toplevel_close", watch=, id=, ...)` make it testable with no display. Guide: `docs/guide/window-list.md`.

**Not done:** `outputs`, `set_rectangle`, capture (PRs 3 and 4), a KWin backend. **Tests:** `tests/test_toplevels.py` (headless) and `tests/test_toplevels_live.py` (a private sway, CI `live-sway` only: the CI sway may be too old for the ext list, in which case the test checks the unsupported path on a real connection instead of the window events). Only clippy and `cargo fmt` were run locally.

## Capture sessions in the host, PR 3 of the TRE-4 plan (branch `feat/toplevel-capture-3`; `engine-platform` only, no Python, New, not yet released)

`engine_platform::capture` (all platforms, no Wayland): `Session`, the state machine of one `ext_image_copy_capture_session_v1` (constraint batches ending in `done`, the best shm format of `argb8888`, `abgr8888`, `xrgb8888`, `xbgr8888`; dmabuf only or a size over 256 MiB ends the session as `Unsupported` or `BadSize`; one frame in flight, a second request is `Busy` and dropped; `failed(buffer_constraints)` waits for the next batch; `stopped` ends), `to_rgba` (stride aware, bounds checked, never reads past the data) and `upright` (undoes the `transform` the compositor applied). `ToplevelHost` gains `capture_supported`, `capture_start(window, paint_cursors, on_event)`, `capture_frame(id)` and `capture_stop(id)`: memfd shm buffers, source made and destroyed per session, frame destroyed after each `ready`/`failed`, all captures destroyed before the list on teardown, 8 sessions at most. `toplevel_available` also reports `capture`. `Model::ext_key` finds the ext handle of a listed window.

**Not done:** Python (`Toplevel.capture`, `Capture`, `supports("window_capture")`, `app.captures`, the opt-in `App(allow_window_capture=True)`) is PR 4, with the live capture test. **Tests:** 18 `capture.rs` unit tests and one more in `toplevel.rs`, run locally (clippy `-D warnings` and `cargo fmt` clean too). **Unverified:** the thread's capture code against a real compositor (no live test in this PR: it has no Python entry to drive it); the `transform` direction (taken as counter-clockwise rotation after a vertical-axis mirror, as `wl_output.transform` is defined; sway sends normal for windows as far as known).

## Window capture in Python, PR 4 of the TRE-4 plan (branch `feat/toplevel-capture-4`; New, not yet released)

`App(allow_window_capture=True)` (off by default; without it `Toplevel.capture` raises `PermissionError`), `Toplevel.capture(*, on_frame, on_error=None, max_fps=5.0, max_size=None, cursor=False)` -> `Capture` (`window`, `closed`, `max_fps`, `max_size`, `cursor`, `frames`, `dropped`, `close()`), `CaptureFrame` (`width`, `height`, `size`, `rgba`), `App.captures`, `tess_re.supports("window_capture")`. Frames: host thread converts to RGBA and queues (newest wins, replaced ones counted in `dropped`), the loop hands them to the handler at the top of its next frame, the next request goes out after the rest of `1 / max_fps` (`ToplevelHost::capture_frame_in`); a request made before the first constraints arrive is taken when they do. `max_size` scales down by averaging (`engine_platform::capture::fit`). Errors: `"unsupported"`, `"stopped"` (capture over), `"failed"` (one frame). `simulate("capture_frame"|"capture_failed"|"capture_stopped", capture=, ...)` for tests with no display. Eight captures per app. Guide: the "Window previews" section of `docs/guide/window-list.md`.

**Unproven:** the full-protocol path (list host thread and capture, on a real compositor) has not run anywhere: the CI sway is 1.9 and lacks both protocols. `tests/test_toplevel_capture_live.py` skips with that reason on sway older than 1.10 (and on a compositor without the protocols); it needs a CI image with sway 1.10 or later to prove anything, and may then show that the headless backend does not composite windows for capture. **Not done:** `frame.damage`/`frame.time`, session sharing between captures of one window, dmabuf, `outputs`, `set_rectangle`, KWin. **Counters** (the spec's "counter bench"): `Capture.frames` and `Capture.dropped`, asserted in `tests/test_toplevel_capture.py` and in Rust unit tests of the queue; no timing bench. **Tests:** `tests/test_toplevel_capture.py` (headless), 3 queue unit tests and 3 `fit` unit tests, the live test (skips in CI). Local: fmt, clippy `-D warnings`, the `capture::` unit tests.
