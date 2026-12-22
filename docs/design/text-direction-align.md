# Text direction and alignment: the design (tess-ui engine bundle)

**Status: proposal, nothing built.** Spec only. It answers four requests from tess-ui, each with a strict
expected-failure test in tess-ui PRs 571 and 572 that must flip when the engine is fixed. It builds on
[right-to-left layout](../guide/nodes-and-layout.md#right-to-left-layout) (PRs 429, 430, 453, 454, 455, 473: all on `main`, none
in a tag yet, so a change to their RTL behavior is not a break for a released version).

How to read it: "verified" means read in the code of `main` (`d86e7ab3`) with file and function; nothing was
run (owner rule: no local test suites; CI only). "Unverified" is listed at the end and again where it matters.

## The four requests, checked against `main`

| | Request | Verdict | Where |
|---|---|---|---|
| A | Anchored node (`anchor=`) has no `align`; `layer_align` is physical and only for shown layers | **Confirmed** | `Tree::place_anchored` (`tree/layout.rs`) calls `Placement::origin`, which is `origin_aligned(.., Align::Start)`; `Align::along` (`overlay.rs`) is physical (`Start` = left or top). `layer_align` is a `show_layer` meta (`layer_policy.rs`; `node_props.rs` gives a non-layer node a `ValueError`). The guide says so: "the layer's `align` ... is still physical" (`nodes-and-layout.md`, Anchored placement) |
| B | A `text_input` in an RTL node lays its text from the node's left edge | **Confirmed for a field that does not wrap; not for one that wraps** | `build_field_layout` breaks at `field_max_width` = `f32::MAX` when `!TextFieldState::wraps()` (single line with `overflow` set, multiline with `wrap` not `"word"`), and `parley` aligns a line to the widest line, so a Hebrew line is flush right of *its own width*: x 0 to 61 in a 300 dp box, caret at its start on the right of the text (x 61). `aligned_field` moves the block to the right edge only when the text has **no** strong character. A wrapping input breaks at the box width and `parley` aligns to it, so its Hebrew starts at the right edge already. The input has no `text_align` (not in `node_props.rs` for `text_input`) |
| C | A `text` node is aligned by the first strong letter of its own text, in both layouts | **Confirmed, except text with no strong letter, which `main` already handles** | `parley` takes the paragraph's base direction from the first strong character and has no setter (`analysis/mod.rs:539-546`: `bidi.resolve(.., None)`). `effective_align` (`engine-render/src/text.rs`, PR 453) swaps Start/End only when the node is RTL and the text has *no* strong character, so `"123"` already sits right in RTL. `"12 ms"` or `"3 files"` has a strong letter (Latin), so its paragraph is LTR and `Start` is the left edge in an RTL node. Documented as intended today ("Text that has a strong character ... is exactly what it was", `text.md`). Same cause the other way: Hebrew in an explicit `ltr` node sits right |
| D | Hebrew with a number between words starts 4 dp left of a field edge | **Not reproduced by reading; cause unknown** | No code path adds a 4 dp offset by name. Candidates, none proven: `parley`'s RTL alignment uses `line_width - advance + trailing_whitespace` and hangs trailing whitespace (`layout/alignment.rs:95-130`), and 4 dp is about one space at 14 px; the digit run is a level-2 run inside the RTL paragraph and a space next to it may count as trailing; or the caret room (`caret_width`) reserved by `aligned_field`. The plan starts with a measurement, not a guess |

tess-ui's own tests are in a repository this task could not read (it is not on the Forgejo instance the bot can see), so
what they assert is taken from the request text. The first implementation PR of each item reads them.

## Decisions (what this spec proposes)

### A. `align` for an anchored node, and logical `align` everywhere

* **New property `anchor_align`** on a node with an `anchor`: `"start"` (default), `"center"`, `"end"`, and the
  physical `"left"`, `"right"`. Set in the same call as `anchor=` or later (like `placement` and `offset`: it
  needs an `anchor`, else `ValueError`).
* **`layer_align` gets the same values.** Today's three names keep their spelling and become **logical**:
  on a `"below"` or `"above"` placement (the horizontal axis) `"start"` is the anchor's **start edge**: left in
  `ltr`, right in `rtl`, by the **anchor's resolved direction** (the rule `placement` and `offset` already follow).
  `"left"`/`"right"` are the physical spellings. On a side placement (`"start"`, `"end"`, `"left"`, `"right"`)
  the aligned axis is vertical: `"start"` is top, `"end"` bottom (there is no vertical direction), and
  `"left"`/`"right"` read as `"start"`/`"end"` there. A point placement (`"top_end"`, `"center"`, ...) ignores
  it, as now.
* **Compatibility.** `ltr`: byte-identical, every existing frame. `rtl`: `layer_align="start"` changes from
  the left edge to the right edge. That is the point of the request and is not in a tag; it needs a line in the
  migration notes, and the guide sentence "is still physical" is replaced. Anyone who wants the old physical
  behavior writes `"left"`.
* **Mechanism.** One function resolves `Align` to a physical alignment given `rtl`; `overlay::place` and
  `place_anchored` both call `origin_aligned` with it. The anchored node's meta (`Copy`) gains `align`. The
  anchor's resolved direction is already read in both places (`rtl`), so there is no new walk.
* **No timer.** `place_anchored` runs inside the layout pass and writes the insets before the frame, so the
  node is exact in the first frame after the anchor's layout (`nodes-and-layout.md`: "in the same pass ... no
  lag"). tess-ui's manual shift and its 16 ms re-check go away.
* Interactions: **offset** applies after the alignment, mirrored in RTL as now. **Flip and shift** work on the
  aligned box as now (an anchored node is never flipped or shifted). **Scroll, transforms**: unchanged (the
  anchor's box is already composed). **Animation**: the inset is rewritten each layout, so an animated anchor
  carries the node along. **Hit test, caret, selection, accessibility**: nothing changes (geometry only; the
  accessibility tree takes the node's laid-out rectangle).

### B. A text input's text starts at its start edge

* The placement of a text input's text block (`aligned_field`, which paint, caret, selection, hit tests, the IME
  area and the accessibility runs already share, so they cannot disagree) is decided from the **paragraph
  direction** `P` of the field's text (section C), not from "has no strong character":
  * `P` is RTL and the layout was aligned to its own width (the field does not wrap, `f32::MAX`) or `parley`
    laid it out LTR (no strong letter): the block moves to the right edge when it is narrower than the box,
    leaving room for the caret bar as the neutral case does today (`room = max_width - layout_width -
    caret_width`, at least 0). A field whose text fills the box (it scrolls) is not moved.
  * `P` is RTL, the field wraps and the text has a strong RTL letter: no move (`parley` already aligns each
    line to the box width).
  * `P` is LTR: no move. If `parley` laid it out RTL (an RTL first letter with `text_direction="ltr"`, PR 3),
    move it back to the left edge by the same rule.
* The caret at the start of an empty or Hebrew field therefore sits on the right edge; `field_caret_rect`,
  selection rectangles, offset-at-point and the AT-SPI character extents use the same offset, so a click at the
  right edge lands at the start.
* **`text_align` for a text input** (optional, recommended): `"start"` (default, today), `"center"`, `"end"`,
  with a text node's meaning, by the same offset (`start` is the `P`-start edge, `center` the middle, `end` the
  opposite edge). The default is unchanged for `ltr`. It needs only a factor in `aligned_field` and is in PR 2
  unless the owner says no.
* Multi-line input: lines inside the block keep `parley`'s per-line alignment; the block as a whole is moved.
  **Unverified**: whether `parley` gives one base direction to a layout with several `\n` paragraphs or one per
  paragraph (a single `base_level` is kept on the layout: `builder.rs:310`); the plan tests a two-paragraph field.
* A field that scrolls is unchanged. `text_scroll` and the caret-follow code read the same placement, so
  following the caret in an RTL field scrolls as before. **Unverified**: the scroll origin of an RTL input.

### C. A base direction for text, with `auto` as an option

* **New inherited property `text_direction`** on `text` and `text_input` (and any container, which only passes
  it down; `None` inherits, the root is `"auto"`): the **paragraph direction** `P`.
  * `"auto"` (default; **today's behavior, nothing changes**): the first strong character decides; text with no
    strong character takes the node's resolved `direction` (PR 453).
  * `"node"`: the node's resolved `direction`, always. An RTL node's Latin text becomes an RTL paragraph; an LTR
    node's Hebrew an LTR paragraph. This is what tess-ui asks for.
  * `"ltr"`, `"rtl"`: that, whatever the node's direction and text.

  `get("text_direction")` reads the setting, `get("resolved_text_direction")` the `"ltr"` or `"rtl"` that applies.
  For a node with `direction="auto"` the two coincide (its direction is its text's first strong one).
* **Default.** The task text reads as if "following the node direction" were the default. This spec recommends
  **`"auto"` as the default**, because `"node"` as default changes every existing LTR frame that shows Hebrew or
  Arabic text under an unconfigured (`ltr`) root: it would left-align user content. tess-ui sets
  `window.root.set(direction="rtl", text_direction="node")` once. **This is the one decision for the owner**:
  if the default should be `"node"`, it is a two-line change plus a migration note.
* **What `P` does**, in two stages:
  1. *Alignment only, no patch (PR 3).* `Start`/`End` follow `P`: when `P` differs from the direction `parley`
     resolved (first strong letter, else LTR), the alignment swaps, as `effective_align` does for neutral text
     today (that function becomes the general rule). The swap changes no shaping, so offsets, caret positions,
     hit tests and the accessibility runs are unchanged and consistent (they come from the same layout). Limit:
     the *order* of mixed text stays `parley`'s: Latin text in an `rtl` paragraph is right aligned, but a trailing
     full stop still sits at the Latin end of the line, as an LTR paragraph puts it, not at the left as a forced
     RTL paragraph would. For a label, or a number with a unit, the right edge and the digits' order are what
     matter, and this is exact.
  2. *Forced base direction (PR 4, only on the owner's go).* A vendored `parley` patch (`third_party/parley-0.11.1`
     with a `PATCHED.md`, like `accesskit_atspi_common`) lets the builder pass `base_level` into `bidi.resolve`
     (`bidi.rs:65-90` already takes an `Option<u8>`) and forces bidi analysis for text with no RTL character.
     Rejected: a U+200F prefix, which shifts every byte offset (caret, selection, AT-SPI). Upstreaming an option
     is welcome but not waited for.
* **Wrap.** Alignment is per line against the wrap width (`parley`'s `line_width`), so a swapped `Start` right
  aligns every wrapped line; stage 2 also reorders each line.
* **Caret, selection, hit test.** Positions come from the shaped layout in both stages; arrow keys are already
  visual (PR 430), so they need no change. Home and End stay logical; with a forced RTL paragraph (stage 2) the
  logical start of the line is on the right. Tested, not assumed.
* **Accessibility.** AccessKit `TextDirection` is set per run from `parley`'s run direction (PR 430). Stage 1: no
  change (runs are as shaped). Stage 2: runs of a forced paragraph report their real direction, and the
  reversed character-position order follows.
* **Python.** `text_direction: str | None` in the node property table (`docs/api/python.md`, generated) and in
  `_core.pyi` (the stub default equals the runtime: `None`); `resolved_text_direction` read only; an unknown
  value is a `ValueError` naming the four. The names `text_direction`, `resolved_text_direction` and
  `anchor_align` are checked against `_removed.py` and `LAYOUT_PROPS` in PR 1 and PR 3.

### D. Hebrew with a number between words

No fix is specified, because the cause is not known (see the table). The plan:

1. *Measure first.* In `engine-render/tests/text_direction.rs` (headless, CPU, the bundled
   `NotoSansArabic-Regular.ttf`, which has the same class structure; a Hebrew font only if one is bundled): the
   ink's right edge against the box edge for the same text with no number, a number between words, a number at
   the end, and a trailing space; as a wrapping `text` node and as a non-wrapping `text_input`; at two font
   sizes. The first offset that is 0 in one variant and about 4 in another names the cause (trailing whitespace
   hang, caret room, or the digit run).
2. *Then fix it* in PR 2, with the failing measurement as the regression test. If the cause is inside `parley`
   (`layout/alignment.rs`, hanging whitespace), the fix is an engine-side correction using
   `LineMetrics::trailing_whitespace`, or a patch listed with PR 4; this spec is updated before either.
3. If the 4 dp is not in the engine (tess-ui adds padding or caret room), the measurement shows 0 and D is closed
   with that evidence.

## Test plan, with the CI proof

Headless only. Live compositor: **not applicable** (no live test touches the change), unless PR 4 touches the
AT-SPI runs, when the `live-sway` Hebrew case (`test_atspi_text_live.py`) must still pass. Rust tests sit in the
crate that owns the code; Python tests run in CI only.

| PR | Rust | Python (`tests/`) | Proof |
|---|---|---|---|
| 1 (A) | `engine-core` `overlay.rs`: `Align` resolved with `rtl` (both directions, all values, physical left/right, vertical axis, point placements ignore it); `engine-core/tests/anchored.rs`: an anchored node below its anchor with `anchor_align` start and end in `ltr` and `rtl` | `test_anchor_align.py`: the same through `window.create(anchor=...)`; `layer_align` logical in `rtl`, physical names; `ValueError` without an anchor; the position in the first frame after layout | CI green. tess-ui's strict xfail for A then passes unexpectedly, which strict mode reports as a failure; tess-ui removes the marker and the timer in its own PR, and that run is the evidence, linked in the PR body |
| 2 (B, D) | `text_direction.rs`: a Hebrew non-wrapping input has its ink at the right edge and its caret at the start edge; a wrapping one is unchanged; an LTR input is not moved; selection rectangles and offset-at-point agree with the paint; the D measurement | `test_text_direction.py`: `caret_rect()` of a Hebrew input; `text_align` of an input | same, for B; D closed by the measurement |
| 3 (C, stage 1) | `text_direction.rs`: `"12 ms"` right aligned in `rtl` with `"node"`, unchanged with `"auto"`; Hebrew in `ltr` with `"node"` left; `"ltr"`/`"rtl"` forced; wrapped lines | `test_text_direction.py`: the property, inheritance, `resolved_text_direction`, `ValueError`, `None` | same, for C |
| 4 (C, stage 2) | a Latin sentence with a full stop in a forced RTL paragraph puts the stop at the left; byte offsets unchanged; arrows, selection and `AccessLine::rtl` | `live-sway` Hebrew case unchanged | CI green |

Every PR also keeps `ltr` frames identical (with `direction` unset the existing text and layout tests pass
unchanged), and the pre-push gates (`stubtest`, `mypy --strict`, `check_agent_docs`, regenerated
`python.md`/`rust.md`, `check_version`) pass in CI.

## Split into implementation PRs (one open at a time)

1. **A: `anchor_align` and logical `layer_align`**: `overlay.rs`, `tree/layout.rs` (`place_anchored`),
   `tree/layers.rs`, `engine-py` (`layer_policy.rs`, `node_props.rs`), stubs, guide (`layers.md`,
   `nodes-and-layout.md`), properties reference, migration note. Smallest and independent.
2. **B and D: the text input block placement** (`aligned_field`, optional `text_align` for `text_input`), the D
   measurement and its fix. Needs no new property.
3. **C, stage 1: `text_direction`** with the alignment-only rule (`effective_align` generalized; the field
   placement of PR 2 reads `P`). Default `"auto"` unless the owner decides otherwise.
4. **C, stage 2: forced base direction** (vendored `parley`), only if tess-ui needs order and punctuation as well
   as alignment, and the owner says go.

PR 3 follows PR 2 because both edit `aligned_field`; PR 1 is independent of both.

## Unverified

* tess-ui's tests (PRs 571 and 572): not read; their inputs and thresholds are taken from the request.
* The cause of D, and whether it is in the engine at all.
* Whether `parley` gives one base direction to a multi-paragraph layout, or one per `\n` paragraph (a
  multi-line field and a multi-line text node).
* How an RTL `text_input` that scrolls sideways picks its scroll origin.
* That `parley` 0.11.1 aligns a wrapped line to the wrap width when the layout's widest line is narrower (read
  from `layout/alignment.rs`, `inline_max_coord`; not run). "Wrapping fields are fine" in B rests on it.
* Any behavior on a GPU or on another platform: nothing here was run (Linux only; headless).
