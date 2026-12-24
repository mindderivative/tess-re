# Tab stops: the design (TRE-9)

**Status: `tab_width` and `tab_stops` (the last section) are built for `text_input` and `text`.** Text tab stops for `text` and `text_input`: a tab character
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

## `tab_stops`: explicit stop positions

**Status: approved and built (gap R12, first part).** A list of positions a tab advances to, for tables and rulers.
Hyphenation and vertical writing are separate items.

### API

| Property | Nodes | Value | Default |
|---|---|---|---|
| `tab_stops` | `text`, `text_input` | a list (or tuple) of positions in logical pixels, strictly ascending | `[]` |

```python
table = window.create("text", text="Name\tQty\tPrice", tab_stops=[160, 220.5])
table.get("tab_stops")        # [160.0, 220.5], a new list each time
table.set(tab_stops=[])       # no stops: tab_width alone, as before
```

* **Unit: logical pixels**, like `letter_spacing` and the rest of the layout, so the window scale applies as it does to
  everything else. Not `em`: stops in `em` would have to follow each span's font size, and an app that wants them can
  write `[n * font_size for n in (8, 12)]`.
* **Position:** the distance from the start of the line to where the text after the tab begins. "Start" is the left
  edge of a row of a left-to-right paragraph and the right edge in a right-to-left one. With `text_align` `"center"` or
  `"end"` it is measured from where the row's text starts, not from the box. Padding and scrolling move the whole text,
  stops with it.
* **Which stop:** a tab goes to the first stop that is at least half a space beyond where the tab starts (CSS
  `tab-size` uses the same threshold), so text that runs past a stop sends the tab on to the next one.
* **After the last stop:** `tab_width` again. The tab goes to the next multiple of `tab_width × (space advance +
  letter_spacing)`, counted from the start of the line, that is at least half a space away; if that step is not
  positive (a large negative `letter_spacing`) the tab is one space. A word processor resumes its default stops the
  same way. Repeating the last gap was the other choice: it gives `[160]` a meaning nobody asked for (160, 320, 480)
  and leaves a one-item list and a two-item list with different rules.
* **With `tab_width`:** an empty list (the default) is today's column rule, unchanged to the pixel. A non-empty list
  switches the node to pixel positions, and `tab_width` then only rules the part after the last stop. Both may be set in
  any order.
* Per node, not inherited, set at creation or with `set`, not animatable. A change re-shapes the node and re-measures a
  fit-content one.
* `Window.measure_text` takes no `tab_stops` in this step (it already measures with `tab_width` 8).

### Validation

`set` and creation check the whole value first and change nothing on an error. `ValueError` through the same helper as
`tab_width`, with the expectation: `a list of at most 256 finite numbers above 0 and at most 100000, strictly
ascending`.

Refused: `None` (use `[]`), a number or string instead of a list, a set, a dict or a generator (no order, or unbounded),
an item that is a bool or not a number, NaN, an infinity, `0` or a negative, equal or descending neighbors, an item above
100000, more than 256 items. The length is checked before the items are read, so a huge list costs nothing. An `int` item
is taken as a float.

### Layout

`tab_width` expands a tab into no-break spaces, one per column. Columns cannot express a pixel position in a
proportional font, so with `tab_stops` **each tab is one no-break space whose `letter_spacing` (that range only) is set
to fill the gap**: `stop - x - advance of the space`, which may be negative. It replaces the node's `letter_spacing` on
that character.

* `x`, where the tab starts, is the advance of the logical line's text before it, measured by shaping each
  tab-separated piece with the node's font, its spans, folds and inline nodes, and adding the earlier tabs' widths.
  Only lines that hold a tab are measured, and the result is part of the layout memo, so a frame with no change
  shapes nothing extra.
* One content character is still one shaped character, which is simpler than the column expansion: the display map
  needs no snap-to-edge rule. It stays a no-break space, so the break behavior is today's: a tab never splits, and
  there is no break between it and its neighbors.
* `show_whitespace` draws the arrow at the start side of the tab; the arrow's own advance is what `letter_spacing`
  is computed against.
* `tab_stops` joins `tab_width` in the layout memo key and the damage hash.

An inline box (what `inline_nodes` uses) was the other way to get an exact width. It is not proposed: it changes how
rows break around a tab and how bidi orders it, and would need its own offset mapping. It is the fallback if
`parley`'s per-range letter spacing does not give the exact advance (the first implementation step checks that).

**Wrapping.** `x` counts along the unwrapped logical line, as `tab_width`'s columns do, so a tab after a wrap point
does not restart at the row's edge, and stops do not line up on continued rows. Restarting per row would need the
widths while the rows are being broken, which the shaper does not offer. A table should use `wrap="none"` or lines
that fit.

**Right-to-left.** Positions add up in logical order from the start edge. That is what is on screen for a line of one
direction. In a **mixed-direction** line a stop is not guaranteed: reordering moves pieces, and a no-break space does
not separate bidi segments the way a real tab does. `tab_width` has the same limit today; the guide will state it.

### Caret, selection, hit testing

As for `tab_width`: a tab is one step for Left and Right, deleted and selected whole; the caret is at its start or end;
a click or drag inside goes to the nearer end; a selection, `text_rects`, `caret_rect` and `offset_at` cover its full
width. These come from the shaped layout, so no new geometry code is expected, only tests.

**Unaffected:** `text`, `value`, copy, paste, undo and events keep the single `"\t"`, and every offset stays a content
offset. AT-SPI text and offsets are the content's; only the tab's character bounds are wider or narrower. While an
input method is composing, tabs show unexpanded, as today.

### Plumbing

`engine-core`: the list, with `tab_width`, in each node's `FontSettings` (`tabs`), so that every layout key holds it.
`engine-render`: stop choice as a pure function
(positions, grid, `x`, space advance) and the per-tab spacing. `engine-py`: parse, validate, get; `_core.pyi`
(the `set`/`get` docstrings and, if `get` overloads list it, `list[float]`); `docs/reference/properties.md`, the
guide's "Tab stops" part with a doctest, the generated API pages, LOG.

### Test plan (headless, CI)

* Stop choice: before, on and past a stop; the half-space threshold; after the last stop; negative `letter_spacing`.
* Positions, through `text_rects` and `offset_at`, in a proportional and a monospace font: text after each tab starts
  at its stop within 0.5 px; consecutive tabs; a bold span before a tab; a fold and an inline node before a tab.
* Caret and selection rectangles across a tab, click to the nearer end, arrows and Backspace.
* A right-to-left line: stops measured from the right edge.
* Wrapping: the tab moves to the next row whole; `x` keeps counting; fit-content width.
* `[]` renders identically to before (golden); set, change and clear re-lay out; static text and both input kinds.
* Every refused value above, each leaving the old list; 256 accepted, 257 refused.
* `content`, copy and undo keep `"\t"`; the AT-SPI text is unchanged.

### Decisions (the Orchestrator, 2026-12-24)

1. **Pixels only** (logical pixels), no `em` for now. An `em` form can be added later without breaking the list of
   numbers. (`tab_width` itself counts columns, not pixels.)
2. After the last stop **`tab_width` resumes**; the last gap is not repeated.
3. `(position, kind)` items are the accepted later path for right, center and decimal stops. The setter takes numbers
   only and refuses such an item with an error that names that form.
