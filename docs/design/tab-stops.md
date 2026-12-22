# Tab stops: the design (TRE-9)

**Status: decided; built for `text_input` first (the implementation PR), `text` next.** Text tab stops for `text` and `text_input`: a tab character
(`"\t"`) advances to the next tab stop instead of being one ordinary-width character. Source: the
researcher's gap list (P3, size L, marked unverified); the editing mechanics here are generic (a
standalone code editor is planned), with no assumption about any file format.

## What exists today

* `text_input(multiline=True)` inserts `"\t"` on Tab (`tab_navigates=False`, the default) and keeps
  it in `content`; undo, copy, paste and selection treat it as one character.
* The renderer has no tab width anywhere (`engine-render/src/text.rs`, `whitespace_glyph`: "this
  codebase tracks no tab-stop width anywhere"). `parley` 0.11.1, the shaper, classifies `'\t'` as
  whitespace but has no tab-size style, so a tab is laid out with whatever advance the font gives
  that character. How wide that is on a given font was not measured here; either way it is not a
  stop at a column.
* Display substitutions exist (whitespace markers, password bullets, folds) and a map between the
  text the user edits (`content`) and the text that is shaped (`to_display_offset`,
  `from_display_offset`, `*_folded`). Caret, click, selection and the follow go through it.

So tab stops do not work today; this spec adds them.

## Behavior

A tab ends at the next multiple of `tab_width` **columns**, counted from the start of its line (the
character after the last `"\n"`). A column is one cell of a monospace grid: a character takes its `unicode-width` (2 for a wide East Asian character, 1 for most, 0 for a combining mark or a control; a sequence joined by a zero-width joiner counts each part); a tab itself takes the columns
from where it stands to the next stop (always at least one: a tab at a stop moves a whole
`tab_width`). `content`, `value`, copy, paste, undo and the events keep the single `"\t"`: the
expansion is paint and layout only.

**How it is laid out.** Before shaping, each tab in the text is replaced by that many no-break
spaces (U+00A0), through the same display map the folds use (one content character becomes `n`
shaped characters; the map already handles a replacement longer than the original). A no-break
space does not collapse at a row end and does not break, so a tab is never split across rows: when
it does not fit it moves to the next row whole, and one wider than the box overflows like a word
wider than the box.

**Exact in monospace, approximate otherwise.** The width of `n` spaces is `n` times the space
advance. In a monospace family (the code editor's case) that is exactly the column grid. In a
proportional family a stop is "this many spaces from where the tab starts", not an absolute pixel
column. The first version counts columns by characters, not by measured pixels, because the shaper
offers nothing finer; it is documented as a limit.

**Wrapping.** Columns are counted from the start of the *logical* line, not the row: a row that
continues a wrapped line keeps counting from the logical line's start, so a tab after a wrap point
stops where it would have without the wrap. (A hanging indent is not modeled.)

**Caret, click, selection.**

* A tab is one character: Left and Right move across it in one step; Backspace and Delete remove it
  whole; Shift+Arrow selects it whole.
* The caret is drawn at the tab's start or end, never inside. A click or drag inside the expanded
  width goes to the nearer end (the mapping from a shaped offset inside the run snaps to the
  nearest edge, like a click never lands inside a grapheme).
* A selection paints across the tab's whole width.
* `show_whitespace` draws the arrow in the tab's first cell and leaves the rest blank, so the arrow
  marks where the tab starts.

**Folds, composition, spans.** Columns are counted on the text as it is shown (after folding, with
a composition spliced in), because that is what the eye counts. `style_spans`, `syntax_spans`,
`folded_ranges` and the selection stay in `content` offsets, as now, and map through the same
function.

**Right-to-left.** Columns count from the start of the line in logical order, and the start is the
right in a right-to-left paragraph: the expansion happens before shaping, in logical order, so a
tab widens toward the visual left in an `"rtl"` line. The arrow keys keep going by what is on
screen (unchanged).

**Accessibility.** The node's text, selection offsets and the text-run structure are those of
`content`, unchanged, so a screen reader still reads a tab as a tab character (AccessKit measures
character widths from the layout, so the tab's character bounds are its expanded width). Nothing is
added to the tree.

**Single-line inputs.** The same rule everywhere: a tab in a `text_input` that is not `multiline`
(a pasted one; Tab itself moves focus there) expands like any other, and so does a tab in a static
`text` node.

## API

| Property | Nodes | Value | Default |
|---|---|---|---|
| `tab_width` | `text`, `text_input` | an integer number of columns, 1 to 32 | `8` |

* Python: `node.set(tab_width=4)`, `node.get("tab_width")`; an integer outside 1 to 32, a bool, a
  float or a string raises `ValueError`, changing nothing. `0` is refused (it would make a tab
  zero wide). `None` is not accepted (there is always a width); to go back, set `8`.
* Per node, not inherited, set at creation or with `set`, like `letter_spacing` on the same two
  nodes. A new property of an existing node: it needs the type stub, `docs/reference/properties.md`,
  the guide's text page (a "Tab stops" part) and the generated API pages.
* It is part of the layout memo key (`tab_width` changes the shaped text), and a change re-lays
  out the node and re-measures a fit-content one; nothing else changes.
* The default `8` is the terminal and editor tradition and, with a monospace font, gives the same
  alignment a terminal would. It changes how existing text with tabs looks (from "whatever the
  font's tab advance was" to eight columns), so the change is called out in the release notes as
  new behavior; a node with no tab is unchanged.

**Not in version one, on purpose:** `tab_stops` (a list of explicit columns, for tables and
rulers), pixel-exact stops in proportional fonts, `tab_width` on the terminal (it is a character
grid; the shell does its own tabs), tab leaders and alignment (decimal, right, center stops), and
vertical or other writing modes. `tab_stops` is the natural second step: the same expansion with a
list in place of a multiple, so the display map and the property plumbing are shared.

## Implementation plan

1. `engine-core`: `tab_width` on the text and text-input state. `engine-render`: an `expand_tabs(text, width)`
   function (pure: line start, columns by cell width, returns the shaped string and the map
   of boundaries) with unit tests for columns, a tab at a stop, tabs after a wrap point's logical
   line start, wide characters, combining marks, emoji, and an `rtl` line.
2. `engine-render`: apply `expand_tabs` where the whitespace and fold substitutions are built, extend
   `to_display_offset` and `from_display_offset` for the longer replacement and the snap-to-edge
   rule, add `tab_width` to the layout key, and paint the `show_whitespace` arrow in the first cell.
3. `engine-py`: the property (parse, validate, get, animate no), the stub and `docs/reference`.
4. Tests (headless, CPU): a golden with a monospace font and tabs at several columns, caret and
   click mapping across a tab, selection width, wrapping of a tab at the row end, undo and
   copy keep `"\t"`, `show_whitespace`, an `rtl` line, a folded line, the property's validation.
5. Guide: "Tab stops" in `docs/guide/text.md` with a doctest block; LOG entry; the limits above.

## Decisions (the Orchestrator, 2026-12-22)

1. The default `tab_width` is **8** (a terminal's; an editor sets its own with the property).
2. A tab is expanded in **single-line inputs too**: one rule for `text`, `text_input` and a
   multiline input.
3. **Wide characters count as two columns** (and a lone combining mark as none), by the
   `unicode-width` rules, so a column grid with CJK text lines up. `unicode-width` is already in the
   lockfile; `engine-render` takes it as a direct dependency. This replaces the earlier "one column per
   grapheme" limit; the other limits stand (stops are exact only in a monospace family).
