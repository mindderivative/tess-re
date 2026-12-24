# Text

<!-- doctest-setup
import tess_re
from tess_re import Window

window = Window(width=640, height=480)
window.root.set(padding=0, gap=0)
source = "def f(x): pass\n" * 3
long_text = "word " * 200
BLUE = (0x1D, 0x4E, 0xD8, 0xFF)
help_text = window.create("text", text="Some help text the user can select")
window.root.add_child(help_text)
numbers = [window.create("text", text="-") for _ in range(30)]

def validate(value):
    pass

def open_page(href):
    pass
-->

Text is shaped with [parley](https://github.com/linebender/parley):
ligatures, kerning, bidirectional text, and fallback between faces are
handled for you. Three kinds show it: `"text"` for labels,
`"text_input"` for editing, and `"terminal"` for a shell.

## Text nodes

```python
title = window.create("text", text="Quarterly report", font_size=22,
                      font_weight=500, fill=(0x1D, 0x1B, 0x20, 0xFF),
                      width=280, height=28)
```

The styling properties are `font_family`, `font_size` (pixels),
`font_weight` (1–1000), `font_style` (`"normal"` or `"italic"`),
`letter_spacing`, `line_height` (a multiple of the size), and `text_align`
(`"start"`, `"center"`, `"end"`). `vertical_align` (0.6.11: `"start"`, `"center"`, `"end"`) places
the lines in a box taller than they are; `letter_spacing`, `line_height`, `vertical_align`,
`font_features` and `font_variations` ([below](#font-features-and-variations))
work on a `text_input` too, which centers a single line by default:

<!-- doctest -->
```python
field = window.create("text_input", height=32, padding=4)            # text in the middle
label = window.create("text", text="Name", height=32, vertical_align="center")
assert label.get("vertical_align") == "center"
```

Text wraps at word boundaries within the
node's width; `wrap="none"` keeps each paragraph on one line, `max_lines`
caps the lines shown, and `overflow="ellipsis"` ends a cut line with "…".

## Sizing text to its content

**Default (0.6.2, #263).** A text node with no `width` or `height` is the size of
its text, wherever it sits. `"auto"` and `"fit-content"` (0.5.7) mean the same
thing on a text node, so these three labels are alike:

```python
label = window.create("text", text="Julia set, drawn by a fill shader", font_size=22)
label = window.create("text", text="Julia set, drawn by a fill shader", font_size=22,
                      width="auto", height="auto")
label = window.create("text", text="Julia set, drawn by a fill shader", font_size=22,
                      width="fit-content", height="fit-content")
```

The width is the text on one line plus 2 pixels, narrowed to the space the parent
offers when the text wraps (so a long label wraps instead of overflowing, and
`height` is then the wrapped height). The 2 pixels are there because a box
exactly as wide as the measured text can cut it off or wrap its last word; the
height is exact. In a box that centers or start-aligns its children the label is
as wide as the text; a stretched child still fills the box, as in CSS. It is
measured by the same shaper as `measure_text`, rounded up to a whole pixel, and
laid out again when the text, font size, family, weight or wrapping changes.
Either side can be set on its own: any value other than `"auto"` or
`"fit-content"` (a number such as `80` or `0`, `"50%"`, `"calc(100% - 16)"`)
takes that side off fit, and `get("width")` reads `"fit-content"` back for a
side that fits. On a box or any other node `"auto"` stays `"auto"`, since those
already fit their content.

Before 0.6.2 an unsized text node was zero wide and zero tall, and
`"fit-content"` was the opt-in: the box an effect shader paints into was only as
big as the padding, so an effect over unsized text cropped it. Now the box is the
text. To size text by hand, give it a number, or use
`window.measure_text`, which lays the text out exactly as a text node with the
same properties paints it and returns exact numbers, with no extra pixels:

<!-- doctest -->
```python
style = dict(font_size=14, max_lines=1, overflow="ellipsis")
width, height = window.measure_text("A long list item title", max_width=180, **style)
label = window.create("text", text="A long list item title",
                      width=min(width, 180), height=height, **style)
assert 0 < width <= 180 and height > 0
```

That's how a button hugs its label, or a chip fits its text.

Layout rounds every box to whole pixels, so a text node's explicit `width`
(and `min_width`, `max_width`) is laid out **rounded up**: a width the text fits
in still fits. Given the `66.43` that `measure_text` returned, the node is 67
wide and the text stays on one line; rounded down to 66, it would have wrapped.
`get("width")` still reads back what you set, and `layout_width` is the whole
pixel above it. Percentage and `auto` widths, and every other kind of node
(boxes included), are rounded as before.

## Fonts

Tesserae Engine bundles Roboto (regular and medium), Noto Sans Arabic, and Hack Nerd
Font Mono, and by default never loads system fonts, so text renders the same on every
machine. `tess_re.MONOSPACE_FONT_FAMILY` names the monospace face, which
terminals use — use it for anything that must line up with one, such as an
editor's line numbers.

Any other font is bytes you load and register:

```python
from pathlib import Path
import tess_re

families = tess_re.register_font(Path("fonts/Inter-Regular.ttf").read_bytes())
# ["Inter"] -- the name to use as font_family
```

Registration is for the whole process: every window sees the font, and one
already running picks it up on its next frame. Until a family is registered,
a `font_family` naming it falls back to a bundled face.

## Other languages and emoji

The bundled fonts cover Latin, Cyrillic, Greek and Arabic. Hebrew, CJK, Indic
scripts, Thai, color emoji and the rest have no bundled font, so text in them
draws as missing-glyph boxes or nothing. There are two ways to supply them.

**Use the machine's fonts (0.5.4).** One switch lets text fall back to whatever
is installed, for exactly the glyphs the bundled and registered fonts lack:

```python
tess_re.set_system_fonts(True)     # for every window in this process, live
```

A node whose text mixes scripts then needs no special handling: with
`font_family="Roboto"`, Latin comes from Roboto and the rest from a system font
chosen for its script, so `"Hello 漢字 😀 שלום"` shows all of it. A right-to-left
paragraph (Arabic, Hebrew) lays out right to left and aligns its start on the
right. The system's pick for a script is checked once: when it is a font the
renderer cannot draw (an X11 bitmap font can rank level with the real ones), an
installed outline font of that script, a Noto family for example, is used
instead. The switch is off by default because it makes text depend on the machine:
the same app shows different pixels where different fonts are installed, and
where no installed font has a script it still shows boxes. Text the bundled
fonts cover is unaffected either way, and turning the switch off again returns
to the exact same frames.

**Color emoji (0.5.7).** Color emoji draw in color from a font in the COLR
format (Windows' Segoe UI Emoji, a Noto Color Emoji COLR build) and from a
bitmap font: the CBDT format of the Noto Color Emoji package most Linux
distributions install, and macOS's Apple Color Emoji (`sbix`). Before 0.5.7 a
bitmap emoji drew nothing. A bitmap emoji is a picture, so it is drawn from the
glyph cache whatever `set_glyph_cache` says, and it scales from the nearest
size the font ships rather than from an outline: a large emoji is a magnified
bitmap. The `sbix` path is the same code as CBDT but has not been checked on a
Mac. For the same emoji on every machine, register a COLR emoji font you ship
(subset it to the emoji you use, as above).

**Ship the fonts with the app.** For the same pixels everywhere, register
font files you bundle, such as subsets of [Noto](https://fonts.google.com/noto):

```python
from importlib.resources import files
import tess_re

for name in ("NotoSansJP-Regular.otf", "NotoSansHebrew-Regular.ttf", "NotoEmoji-Regular.ttf"):
    tess_re.register_font(files("myapp.fonts").joinpath(name).read_bytes())
```

Registered fonts take part in fallback too: a glyph that `font_family` lacks is
taken from any registered font that has it, so one call per script is enough and
no node needs to name them. Subset a font to the glyphs you need
(`pyftsubset`) to keep an app small; a full CJK font is many megabytes.

## Font features and variations

Two properties reach into the font itself, on a `text` and a `text_input`, and as keys of
their `spans` (and a text input's `style_spans`) dicts.

`font_features` turns OpenType features on and off: a dict of four-character tags to an
integer or a bool, or a CSS-like string. `font_variations` sets the axes of a variable font:
a dict of tags to numbers, or a string.

<!-- doctest -->
```python
price = window.create("text", text="1,111.00", font_features={"tnum": 1})      # tabular figures
title = window.create("text", text="Contents", font_features="smcp, liga 0")   # small caps, no ligatures
axis = window.create("text", text="Variable", font_variations={"wght": 650, "wdth": 90.5})
axis.set(font_variations="'wght' 700, 'wdth' 85")                                # a CSS-like string

# A range of a text, and of a text input, can have its own.
label = window.create("text", text="Costs 1,111 total", spans=[
    (0, 5, {"font_features": "smcp"}),
    (10, 15, {"font_features": "pnum"}),
])
editor = window.create("text_input", style_spans=[(0, 4, {"font_features": {"ss01": 1}})])
assert price.get("font_features") == {"tnum": 1}
assert title.get("font_features") == {"liga": 0, "smcp": 1}
assert axis.get("font_variations") == {"wdth": 85.0, "wght": 700.0}
```

- A feature value is `0` (off), `1` (on, `True`) or a larger number for an alternate
  (`"ss01 2"`), up to 65535. A string entry is a tag (quotes optional) and an optional
  value: `on`, `off` or an integer, `1` when it is left out. An axis value is any finite
  number. A tag is exactly four printable ASCII characters. Anything else raises
  `ValueError` that names the tag or the problem, and changes nothing.
- Settings are stored sorted by tag, one entry per tag, the last one given winning, so
  `"tnum, liga 0"` and `{"liga": 0, "tnum": 1}` are the same setting and read back the same:
  a dict sorted by tag. `None`, `{}` and `""` are the default, no settings, and read back as
  `None`. The default shapes exactly as text did before these properties existed.
- A span's `font_features` replaces the node's whole list of features for its range, and its
  `font_variations` the node's list of axes; a kind a span leaves out keeps the node's. To
  keep the node's features in a range and add one, repeat them in the span.
- A feature does something only if the font has it: Roboto, bundled, has `tnum` and `pnum`
  (tabular and proportional figures; its default figures are tabular), `onum`, `lnum`,
  `smcp`, `c2sc`, `frac`, `liga`, `dlig` and `ss01` to `ss07`. An unknown tag is accepted and
  does nothing. No bundled font is variable, so `font_variations` needs a variable font you
  register (see [Fonts](#fonts)); on a static font it changes nothing.
- `font_variations` and `font_weight`: `font_weight` selects among a family's faces and, in a
  variable font, sets its `wght` axis. An explicit `wght` in `font_variations` beats that, for a
  variable font only; nothing else interprets the two together.
- They change the shaped text, so they change its size: `window.measure_text(..., font_features=...,
  font_variations=...)` measures with them, a text node's box follows them, and a change
  repaints the node. The caret, selection and clicks of a text input follow them like any
  other style.

## Rich text and selectable text

One text node can mix styles. `spans` styles ranges of its content (0.5.4),
given as UTF-8 byte offsets, as a text input's `selection` and `syntax_spans`
are:

<!-- doctest -->
```python
label = window.create("text", text="Sale: $12 $9, ends Friday", font_size=18, width=300)
label.set(spans=[
    (0, 5, {"weight": 500}),                              # "Sale:"
    (6, 9, {"strikethrough": True}),                       # "$12"
    (10, 12, {"color": (0xB3, 0x26, 0x1E, 0xFF), "weight": 500}),
    (20, 26, {"italic": True, "underline": True}),
])
```

A style may set any of `color`, `weight` (an OpenType weight, 1 to 1000),
`italic`, `underline`, `underline_style`, `underline_color`, `strikethrough`,
`font_size` (pixels), `font_family` and `link`; what it leaves out stays the node's
own, and a later span wins where two overlap. Offsets past the text, or inside a
multi-byte character, are clamped, so a span survives a shorter `text`. Spans
change the shape of the text (a heavier weight is wider), so the node's width
is yours to size, as it is for any text. Underline and strikethrough follow the
text's own font metrics and are drawn in the span's color.

`underline_style` is `"solid"` (the default), `"wavy"` (a spell-check
squiggle), `"dotted"`, `"dashed"` or `"double"`, and `underline_color` is an
RGBA color for the line (default: the glyph color). A style by itself turns the
underline on, as `{"underline_style": "wavy"}`; `underline=False` in the same
span wins and draws nothing. Reading `spans` back returns `underline_style` (unless it is solid) and `underline_color` as set, and `underline` only when it is on. A color alone draws no line. The extra shapes are
painted analytically, never change the text's size, and start their pattern at
the left edge of each styled run, so it holds still while the text scrolls.
`text_input`'s `style_spans` take the same two keys (and a `weight` of 100 to 900). Terminals are unchanged.

`selectable=True` lets the user select the text with the pointer and copy it
(0.5.4):

<!-- doctest -->
```python
help_text.set(selectable=True)          # press and drag selects; Ctrl+C copies
help_text.get("selection")              # (start, end) or None; equal ends are a caret
help_text.set(selection=(0, 5))         # select from code; None clears
assert help_text.get("selection") == (0, 5)
```

**Links** (0.5.4). A span with a `link` makes its range clickable. A click (press
and release on it, with no selection made between) fires a `link` event on the
text node, which bubbles, and `event.href` is the span's `link` string. tess_re opens
nothing and styles nothing: color and underline the span yourself, and decide
in the listener what `href` means. The pointer shows as a hand over a link
(unless the node sets its own `cursor`), and text with a link takes pointer
events, as selectable text does.

<!-- doctest -->
```python
label.set(spans=[(10, 14, {"link": "docs", "color": BLUE, "underline": True})])
label.on("link", lambda event: open_page(event.href))
```

A span's `font_size` makes its line taller when it is larger than the rest, and
`font_family` picks another face for the range.

Selected text shows the text color at 30% behind it (the scheme's `primary` at 30% while
the text has no `fill` of its own; see [Selection appearance](#selection-appearance-0612)). Double-click selects a
word and triple-click a line. With a selection showing, Ctrl+A selects all of
that text, and Shift+Left, Shift+Right, Shift+Home and Shift+End move the end
of the selection a character, or to the start or end of the text. Ctrl+Shift+Left
and Ctrl+Shift+Right move it a word (a run of letters and digits, a run of
punctuation, then the spaces after it), and Shift+Up and Shift+Down a line, keeping
the column. Moving past the start or end of a text goes on into the neighboring
selectable text, and Shift+Up on the first line goes to the start of the text, as
Shift+Down on the last goes to its end, before they do. While a selection in static
text exists these keys belong to it: a scroll view does not also scroll for Shift+Up
and Shift+Down, and Ctrl+Shift+Left and Right are consumed by the selection, so no
`key_down` listener hears them (the other Shift keys still reach `key_down`
listeners). The pointer
is an I-beam over selectable text, unless the node sets a `cursor`. A press anywhere else
clears the selection.

A drag that starts in one selectable text and moves on into others (0.5.4) selects
across them, so a document with a text node per paragraph selects like one text:
the start text from the press to its end, every selectable text between whole, and
the last text up to the pointer. Copy joins the pieces with a newline, and each
node's own range reads back from `node.get("selection")`. The drag follows the
pointer only while it is over selectable text; over anything else it keeps what it
had, and it does not scroll the view. Setting `selection` from code selects within
that one text and clears the rest. Ctrl+A and the Shift keys act on the text the
selection started in. A selectable text
claims the pointer events over its box, which plain text never does (so a label
inside a button doesn't swallow the button's clicks): turn it on for text that
stands alone. A text input's own selection is separate, and Copy takes the
focused input's selection first. A screen reader sees the selection (see
[Text, selection and links](accessibility.md#text-selection-and-links)).

### Selection appearance (0.6.12)

How a selection is painted is three properties, on a static `text` and on a `text_input`
(a terminal's selection is its `palette["selection"]`):

<!-- doctest -->
```python
label.set(
    selectable=True,
    selection_fill=(103, 80, 164, 77),             # the highlight behind the glyphs
    selection_foreground=(255, 255, 255, 255),     # the glyphs inside it
    selection_radius=4,                            # its corners, in pixels
)
assert label.get("selection_radius") == 4
```

| Property | Default | Meaning |
| --- | --- | --- |
| `selection_fill` | `None`: the scheme's `primary` at 30% (the text color at 30% when the node has its own `fill`) | The highlight's color. A `text` had no way to set it before 0.6.12; a `text_input` did |
| `selection_foreground` | `None`: every glyph keeps its own color | The color of the glyphs the selection covers. A ligature or a glyph the highlight's edge cuts goes by where its middle is |
| `selection_radius` | `0`: square | The highlight's corner radius. Each selected line is one rectangle, rounded alone, never by more than half its shorter side |

The defaults paint exactly what 0.6.11 painted. The UX note "Text Selection" gives the highlight as
`primary` at 30% with the selected text keeping its color and a square corner (`shape.none`): those
are the defaults, so a project sets these only to depart from the spec. `None` returns a property to
its default; `Window.set_defaults("text", selection_radius=4)` sets one for every text created
afterwards.

## Text input

A `"text_input"` is editable text with a caret, selection, clipboard, and
input-method support. Its `fill` is the text color, so it paints no background
of its own — put it in a `"box"` for a field's background (its own
`stroke_color`, `stroke_width`, and `corner_radius` draw and round a border, and
its own `padding` insets its text, 0.5.1).
Of the styling properties above it takes `font_family`, `font_size`, `font_weight`, `letter_spacing`,
`line_height`, `vertical_align`, `font_features` and `font_variations`; `font_style`, `text_align`, `max_lines`,
`spans` and `selectable` are for text nodes only:

<!-- doctest -->
```python
field_box = window.create("box", width=240, height=40, padding=8,
                          corner_radius=4, stroke_color=(0x79, 0x74, 0x7E, 0xFF),
                          stroke_width=1)
field = window.create("text_input", placeholder="Email", width=224, height=24)
field_box.add_child(field)
field.on("change", lambda e: validate(e.new_value))
```

| Property | Does |
| --- | --- |
| `text` | the content; setting it fires no `change` |
| `placeholder`, `placeholder_fill` | the hint shown while it's empty |
| `multiline` | Enter inserts a newline, and Tab a tab character |
| `tab_width` | New: the columns a tab character fills to, 1 to 32, default 8. See [Tab stops](#tab-stops-new) |
| `tab_navigates` | (0.6.8) a multiline input: `True` makes Tab and Shift+Tab move focus out of it, typing nothing, as they do from a single-line input; `False` (the default) keeps Tab as indentation. A keyboard user is otherwise held in the field, with Escape the only way out |
| `wrap` | (0.6.6) a multiline input: `"word"` breaks lines at its width, `"none"` keeps each line whole and scrolls sideways; `None` (the default) is as before. See [Long lines](#long-lines-in-a-text-input-066) |
| `overflow` | (0.6.6) a single-line input: `"scroll"`, `"ellipsis"` or `"clip"` for a line longer than the box, which then stays one line; `None` (the default) is as before |
| `selection` | `(start, end)` as UTF-8 byte offsets; equal ends are a caret |
| `obscured` | a password field: bullets, and no copy or cut |
| `selection_start`, `selection_end` | the ends of the selection in order (0.5.6); set one and the other moves along if it would cross |
| `max_length` | (0.5.6) the most **characters** it holds, or `None`. Typing, paste and an IME commit are cut short at it, and a rejected edit fires no `change`. Text already longer is kept and can be deleted |
| `read_only` | (0.5.6) it can be focused, selected and copied but not edited; Enter still `submit`s |
| `input_mode` | (0.5.6) `"text"`, `"numeric"`, `"decimal"`, `"email"`, `"phone"`, `"url"` or `"search"`: kept for a keyboard that can adapt. A desktop window has no use for it yet; `obscured` is passed to the IME as a password |
| `caret_color`, `selection_fill` | the caret and selection colors; `caret_color` animates (0.5.6) |
| `selection_foreground`, `selection_radius` | (0.6.12) the color of the selected glyphs (`None`: each keeps its own) and the highlight's corner radius in pixels (`0`: square); see [Selection appearance](#selection-appearance-0612) |
| `caret_visible`, `caret_width`, `caret_shape` | (0.5.6) draw the caret or leave it to you, its width in pixels (an underline's thickness; default `1.5`), and `"bar"`, `"block"` or `"underline"` |
| `caret_blink` | (0.5.6) milliseconds between the caret going off and on, or `None` for steady. A keystroke or click restarts it, so it is solid while you type, and an idle field wakes only at each edge |
| `syntax_spans` | `[(start, end, color), ...]` byte ranges to color |
| `style_spans` | (0.6.17) `[(start, end, style), ...]`: bold, italic, underline, strikethrough, color, `font_size` and `font_family` for byte ranges; see [A code editor from a text input](#a-code-editor-from-a-text-input) |
| `current_line_fill`, `line_fills` | (0.6.17) a fill behind the caret's line (while focused) and behind named lines |
| `fold_marker`, `fold_marker_color` | (0.6.17) what a folded range shows (default "⋯") and its color |
| `line_count`, `text_scroll`, `first_visible_line`, `last_visible_line` | (0.6.17) read only: the logical lines, the scroll in pixels and the lines that show; and `line_rect(line)` below |
| `folded_ranges` | `[(start, end), ...]` byte ranges drawn as "…" |
| `show_whitespace` | draw spaces and tabs as marks |

A shaped input is kept in memory so that measuring and painting it share one layout. The layout
cache keeps the text of up to 64 recent inputs (at most about 8 MiB), in the process only, until
newer text pushes it out; the text of an input that was closed stays there for that time. An
`obscured` input keeps only its bullets.

### Long lines in a text input (0.6.6)

A text input chooses what a line longer than its box does with `wrap` (a multiline input)
or `overflow` (a single-line one). Left unset, both are as they were: a single-line input
wraps its text by word onto further lines, and a multiline one keeps each line whole.

| Input | Setting | What it does |
| --- | --- | --- |
| multiline | `wrap="word"` | lines break at the box width, at spaces; the box scrolls down to the caret |
| multiline | `wrap="none"` | each line whole; the box scrolls sideways and down to the caret |
| single line | `overflow="scroll"` | one line high; the text scrolls sideways to keep the caret in view |
| single line | `overflow="ellipsis"` | one line; a long line is cut and ended with "…" until the input has the focus, then it scrolls |
| single line | `overflow="clip"` | one line, cut at the box edge; it never scrolls, so the caret can sit past the edge |

<!-- doctest -->
```python
note = window.create("text_input", width=240, height=80, multiline=True, wrap="word", text=long_text)
name = window.create("text_input", width=160, height=28, overflow="ellipsis", text="A long file name.txt")
assert name.get("overflow") == "ellipsis" and note.get("wrap") == "word"
```

- Setting `overflow` on a single-line input makes it one line; **`wrap` means nothing to a
  single-line input**, and `overflow` means nothing to a multiline one. Set neither and a
  single-line input still wraps, which is how it was before 0.6.6.
- The scroll follows the caret by the shaped text, so it is exact for any font. It moves
  only as far as the caret needs, comes back when the caret does, and a wider box brings
  scrolled text back. It follows only **while the input has the focus**: a single-line input
  that loses it shows its start again, and a multiline one keeps its place.
- A multiline input with **no** `wrap` keeps the old scroll, which assumes a monospace face
  (a code editor's) and is out by a few pixels in a proportional one. Set `wrap` to `"none"`
  to have the exact one.
- The caret keys of a multiline input with a `wrap` go by the **rows you see** (0.6.7): see
  [Keys, rows and clicks](#keys-rows-and-clicks-in-a-text-input-067). With no `wrap` they are
  as before.
- `"ellipsis"` shows no selection while it is cut (an unfocused input), and a click in it
  focuses it and shows the whole line. Clearing a property with `None` gives back the old
  behavior; changing either starts the scroll from the top left.
- `caret_rect()` and `text_rects()` read the scroll as it is, so they are right straight
  after you set `selection` or `text`.

### Tab stops (new)

A tab character, in a `text` or a `text_input`, ends at the next **tab stop**: the next multiple of `tab_width` columns, counted from the
start of its line (`tab_width` is an int from 1 to 32, default 8, as a terminal's). A tab already at a stop
moves a whole `tab_width`. Only what is drawn and where the caret goes changes: `text`, copy, paste, undo and the
events keep the single `"\t"`.

<!-- doctest -->
```python
code = window.create("text_input", multiline=True, text="a\tb\n\tc")
assert code.get("tab_width") == 8
code.set(tab_width=4)
assert code.get("tab_width") == 4
assert code.get("text") == "a\tb\n\tc"          # the text is untouched
for bad in (0, 33, 2.5, True, "4", None):
    try:
        code.set(tab_width=bad)
    except ValueError:
        pass
    else:
        raise AssertionError(bad)
assert code.get("tab_width") == 4                  # a refused value changes nothing
```

A column is one cell of a monospace grid: a wide East Asian character takes two, a combining mark none (a
sequence joined by a zero-width joiner counts each part), and a line break starts the count again. A tab is
laid out as no-break spaces, so it never splits across rows when the line wraps: it moves to the next row whole.
It is one character for the caret, selection and Backspace; a click inside its width goes to the nearer end;
with `show_whitespace` the arrow is drawn at the start of it.

A static `text` node takes `tab_width` the same way, and a tab in it is one character for a selection, a click
(inside its width: the nearer end), a double click (which takes the whole tab) and the arrow keys. A node sized by
its content is as wide as the tabs make it. `Window.measure_text` measures with the default width, 8.

Limits: the stops are exact in a monospace font; in a proportional one they are "this many spaces from where
the tab starts", counted in characters. While an input method has text in composition the tabs show unexpanded
until it is committed. A terminal is not covered.

#### Explicit stops (`tab_stops`)

For tables and rulers, `tab_stops` names the positions, in logical pixels from the start of the line (the left edge of a
left-to-right line, the right edge of a right-to-left one). A tab goes to the first stop at least half a space beyond
where it starts; past the last stop, the next multiple of `tab_width` spaces from the line's start. The default `[]` is
the column rule above.

<!-- doctest -->
```python
table = window.create("text", text="Name\tQty\tPrice", tab_stops=[160, 220.5])
assert table.get("tab_stops") == [160.0, 220.5]
for bad in ([0], [-1], [20, 10], [float("nan")], [(10, "right")], "160", None):
    try:
        table.set(tab_stops=bad)
    except ValueError:
        pass
    else:
        raise AssertionError(bad)
assert table.get("tab_stops") == [160.0, 220.5]   # a refused value changes nothing
table.set(tab_stops=[])                            # no stops: tab_width alone
```

The list takes at most 256 numbers, each above 0 and at most 100000, strictly ascending. Only left stops are supported:
a `(position, kind)` item, for right, center or decimal stops, is refused for now.

Limits: positions add up along the unwrapped line, so on a row that continues a wrapped line the stops do not line up
(use `wrap="none"`, or lines that fit, for a table). In a line that mixes right-to-left and left-to-right text a stop is
not guaranteed, because reordering moves the pieces. `Window.measure_text` takes no `tab_stops`.

### A scrollbar on a multiline input (0.6.13)

A multiline input scrolls its text by its own offsets (the caret-follow above); a scrollbar over them is opt-in, so
an input that never asked for one draws none and behaves as it did:

<!-- doctest -->
```python
note = window.create("text_input", width=240, height=120, multiline=True, wrap="word",
                     padding_right=12, scrollbar_show="overflow")   # the bar shows while the text overflows
assert note.get("scrollbar_show") == "overflow"
```

It is the scroll view's bar, so `scrollbar_width`, `scrollbar_fill`, `scrollbar_opacity`, `scrollbar_arrows`,
`scrollbar_lane_click`, `scrollbar_show="auto_hide"` and the rest apply, with the spec's defaults (an 8 px thumb 2 px
from the edge, at least 32 px long, 70 % opaque and 80 % hovered). Its content is the shaped text and the input's
padding, so ten screens of text is a thumb of a tenth of the lane (32 px if that is less).

- **Drag, lane click, arrows.** Dragging the thumb, pressing the lane (a page of `page_fraction` of the box,
  repeating while held) or an arrow scrolls the input; a press on the bar places no caret and selects nothing. The
  caret does not move, and the scroll is **not pulled back** to it until the caret moves or the text changes (typing
  shows the caret again, as in any editor).
- **The caret-follow moves the thumb.** An edit, a caret key or a click that scrolls the text to the caret moves the
  thumb with it. With the bar on the scroll follows the caret by the shaped text **even with no `wrap`** (the
  monospace estimate of the old scroll cannot size a thumb); the keys themselves still go by logical line unless a
  `wrap` is set.
- **Axes.** A vertical bar always. A horizontal one too when the lines are not wrapped (`wrap` other than
  `"word"`), which is the multiline input's default; `scrollbar_corner` keeps the two lanes apart.
- **Keys and wheel.** The keys stay the caret's (the bar adds none). The wheel scrolls the input while its bar is on
  (`wheel_notch` a notch; Shift turns it sideways) and passes to the scroll view around it at the ends; with the bar
  off the wheel is not the input's, as before.
- **Single-line inputs** take the properties and read them back, and show no bar; set `multiline` and it appears, in
  either order.
- The properties that make no sense on an input (`scrollbar_gutter`, `scrollbar_gutter_reserve`, `key_line`,
  `scroll_smooth_ms`, `scroll_easing`, the snap, fling and edge-scroll ones) raise `ValueError`.
- The Tesserae UX note "Text Field" says a multiline field shows this bar when its content exceeds the box;
  here it is **opt-in** (`scrollbar_show="never"` by default) so that no existing input changes. Set
  `scrollbar_show="overflow"` for the spec's behavior.
- The bar draws over the input's right (and bottom) edge and reserves no space: give the input padding on that
  side if the last column matters.

### Keys, rows and clicks in a text input (0.6.7)

| Key | In any text input | In a multiline input with a `wrap` (`"word"` or `"none"`) |
| --- | --- | --- |
| Up, Down | (a single-line input: nothing) | one visual row, keeping the column; on the first row to the start of the text, on the last to its end |
| Home, End | the start and end of the text | the start and end of the **row** (End stops before the spaces a wrap fell on) |
| Page Up, Page Down | left to the scroll view around it | as many rows as the box shows, keeping the column; at the first or last row to the start or end |
| Ctrl+Home, Ctrl+End | the start and end of the whole text | the same |
| Ctrl+Left, Ctrl+Right | by word (a run of letters and digits, or of punctuation, then the spaces after it) | the same |
| Ctrl+Backspace, Ctrl+Delete | delete a token back or forward, never past a line break except as below; see "Deleting a word" below | the same |
| Shift with any of these | extends the selection from its fixed end: it shrinks when the direction reverses and, past the end, selects on the other side | the same, by row |
| Insert | toggles overwrite mode (below) | the same |

**Left and Right in right-to-left text.** In text that has a right-to-left character (Hebrew, Arabic and the
other right-to-left scripts, or a bidirectional control), Left and Right go by what is on **screen**, as in other
desktop editors: Left moves the caret one step to the left, which in a right-to-left run is the next character in
the text. The same holds with Shift (the selection's moving end goes the same way), with Ctrl (by word), and for a
plain press over a selection, which goes to the selection's left (or right) edge on screen (on one row; on
several rows, to the end of the earlier or later row). The caret stops between characters as the shaped text
has them, never inside a grapheme (a letter and its combining mark). Where a left-to-right and a right-to-left run
meet, one offset is two places on screen (after the space before a Hebrew word, and at the Hebrew's right end):
the caret keeps the one the key took it to, so the next press goes on from there. Home, End, Ctrl+Home and
Ctrl+End stay the logical start and end of the line or text, and Up and Down are unchanged. The node's
`direction` does not change any of this: visual is visual. Text with no right-to-left character moves by
characters exactly as above, without asking the shaped text, so a left-to-right input costs what it did.
`selection` is still a range of the text order, so a selection extended across a run boundary can cover more than
its two caret places show on screen. The same holds for a static `text` node: Shift+Left and Shift+Right (with
Ctrl, by word) move the selection's moving end by what is on screen when its text has a right-to-left character,
asked of the layout the node paints, and the end keeps its side of an offset at a run boundary. Home and End stay
logical, and so does text with no right-to-left character. A terminal still moves through the text order.

In a node whose `direction` is `"rtl"`, text with no strong character (digits, punctuation, an empty
`text_input`) is placed on the right: `text_align="start"` is the right edge, `"end"` the left, and an
empty input's caret waits at the right edge. The shaper takes a paragraph's direction from its first strong
letter and has no setting for it, so such text is still *laid out* left to right: digits keep their order
(which is right for them), but a neutral mark between them does not reorder as it would in a forced
right-to-left paragraph. A forced base direction needs a patch to the shaper and is not done. Text that has a
strong character (Latin or Arabic first) is exactly what it was, and a left-to-right node never changes. In a
`text_input` the text moves as one block to the right edge while it fits the box (a line that scrolls does not
move), and the placeholder follows it.

The direction a text's paragraph runs is `text_direction`: the first strong character by default, or the node's
`direction`, or a fixed one; see [Text direction](nodes-and-layout.md#text-direction).

A `text_input` whose text is right to left starts it at the right edge whatever the node's `direction`, and
whether or not it wraps: Hebrew or Arabic in a field that does not wrap (a single line with `overflow`, a multiline
with `wrap="none"`) used to start at the left edge of the box, with the caret at the start of the text a few
letters in from the left. Now the caret at the start of the text, a click at the right edge and the
text itself are at the right edge, as in an input that wraps. A text whose first strong character is
left to right (Latin) stays at the left, in a right-to-left node too, until the node's base direction can be
chosen (see the [design](../design/text-direction-align.md)).

To let the text decide the node's direction instead, set `direction="auto"`: the first strong character of a `text` or
`text_input` (its placeholder while it is empty) makes the node `"rtl"` or `"ltr"`, and a text with no strong character
takes the parent's direction. A `text_input` flips as the user types: the first Hebrew or Arabic letter makes it
`"rtl"`, and its alignment, caret side and scrollbar side follow. See
[Direction from the text](nodes-and-layout.md#direction-from-the-text-auto).

Backspace and Delete remove one character before and after the caret, or the selection; at the
start of a row they remove the last character of the row above (the space a wrap fell on, or the line
break, which joins two lines), and nothing at the very start or end of the text.

**Deleting a word.** Ctrl+Backspace and Ctrl+Delete delete to the next token boundary, as a code editor
does. A token is a run of one kind of character: letters, digits and the underscore; spaces; or any other
characters (`===`, `.`, `->`). A selection is deleted instead, as with Backspace.

- *Ctrl+Backspace*: at the start of a line, only the line feed before it (the line joins the one above and
  the word before it stays). Otherwise the spaces right before the caret and then the token before them, never
  past the start of the line; if only spaces are before the caret on the line, those.
- *Ctrl+Delete*: at the end of a line (the next character is a line feed), the line feed, the spaces that begin
  the next line and its first token, so one press does not leave a dangling join (an empty next line is just
  the line feed). Otherwise the spaces after the caret and then the token after them, never past the end of
  the line; if only spaces are left on the line, those.

A single-line input has no line breaks, so it deletes a space run and a token each time. Shift changes
nothing here: Shift+Backspace and Shift+Delete are plain Backspace and Delete. The `folded_ranges`,
`syntax_spans` and `style_spans` move with the edit like with any other. A layer surface sends the same events
as a window does.

**The column is held** across a run of Up, Down, Page Up and Page Down, so passing a short row
does not lose it. **A `wrap` of either value** gives the multiline input these exact row keys
(with `"none"` a row is a logical line); with no `wrap` set it keeps the 0.6.6 keys, which go by
logical line and count characters, not pixels. A single-line input has one row.

**Overwrite mode.** `text_input.get("overwrite")` and `set(overwrite=True)`; the Insert key toggles it
and fires `overwrite_change` (`old_value`, `new_value`; not for `set`). Off by default. With it on, each
character you type, a space and an IME-committed character included, replaces the one after the
caret and the caret moves on; at the end of the text, or before a line break, it is added instead, so a
break is never eaten. Typing over a selection replaces just the selection in both modes, and a paste is
always inserted. A `caret_shape` of `"bar"` (the default) is drawn as a block while overwrite is on;
`"block"` and `"underline"` stay as you set them. `max_length` lets a replacement through, since the
text does not grow.

**Double and triple click** (0.6.7). A double click selects the *word* under the pointer: letters, digits
and the underscore, Unicode ones too, so a double click on `well` in `well-known` selects `well`. On a
space or on punctuation it selects that run of spaces or of punctuation. A triple click selects the
**string** around it up to the spaces, special characters included: `well-known`. Both stop at the edge
of the **visual row**, so a string that wraps is selected one row at a time, and neither
starts a drag; click, hold and drag selects by character as before.

**Shift+click.** A click with Shift held keeps the selection's anchor (where it began: the caret if nothing
is selected) and moves its other end to the click, in a text input and in selectable text. A drag that follows,
with the button still down, goes on from the same anchor. A Shift click is never part of a double or triple click.

### Submit, composition and the caret (0.5.6)

- **`submit`** fires on Enter in a single-line input (a multiline one inserts a newline).
  It doesn't bubble.
- **IME composition** fires `compose_start`, `compose_update` and `compose_end` on the
  input. `event.text` is the preedit text (not on `compose_end`) and `event.preedit_cursor`
  the IME's cursor range inside it, in bytes. Nothing is in `text` until the IME commits:
  the commit arrives as ordinary `input` and `change`, after `compose_end`. Typing over a
  selection replaces it at the commit. The OS's candidate window is placed at the caret,
  and a password input tells the IME not to learn from it. A read-only input takes no
  composition.
- **`caret_move`** fires after a key, click or drag moves the caret or changes the text of
  an input, once per input event. `event.caret` is the caret's rectangle `(x, y, width,
  height)` in the node's coordinates and `event.inserted` the `(start, end)` bytes an edit
  inserted (`None` for a plain move). It doesn't fire for `set(text=...)` or `set(selection=...)`,
  as `change` doesn't.
- **`node.caret_rect()`** gives the caret's rectangle at any time, shaped fresh so it is
  right straight after an edit, and **`node.text_rects(start, end)`** the rectangles
  covering a byte range, one per line. **`node.offset_at(x, y)`** goes the other way: the byte
  offset a click at that point would put the caret at (folds, wrapped rows, scrolling, mixed
  sizes and right-to-left text agree with the click). All three are in the node's coordinates, with padding and
  scrolling in them: put an overlay of your own at the character just typed, or glide a
  caret of your own (with `caret_visible=False`) to the next position.
- A shader on the input still sees only its pixels, not where a character is; the rectangles
  above can drive its uniforms.

```python
field.set(caret_visible=False)                       # we draw our own caret
my_caret = window.create("box", width=2, height=16, position="absolute")
flash = window.create("box", position="absolute", fill=(255, 220, 0, 90))
def moved(event):
    x, y, w, h = event.caret
    my_caret.animate("translate_x", x, 90)
    if event.inserted:                               # flash the text just inserted
        rx, ry, rw, rh = field.text_rects(*event.inserted)[0]
        flash.set(x=rx, y=ry, width=rw, height=rh)
field.on("caret_move", moved)
```

In tests, `window.simulate("ime_preedit", text="ni", cursor=(0, 2))` sends a composition
preview (empty `text` ends it), then `simulate("input", text="你")` commits.

A code editor is a multiline input in the monospace face, with syntax spans
from your highlighter:

<!-- doctest -->
```python
editor = window.create("text_input", text=source, multiline=True,
                       font_family=tess_re.MONOSPACE_FONT_FAMILY, font_size=13,
                       width=600, height=400)
editor.set(syntax_spans=[(0, 3, (0xB5, 0x3F, 0x8C, 0xFF))])  # "def"
```

Its events — `input` and `change` — are on
[Events and Input](events-and-input.md#text-input).

### A code editor from a text input

(0.6.17) a text input has the hooks an editor needs, all native (nothing runs per frame in Python) and all
off until set. Your tokenizer sets the spans; the engine shapes, paints and measures them.

<!-- doctest -->
```python
editor = window.create("text_input", text=source, multiline=True, wrap="none",
                       font_family=tess_re.MONOSPACE_FONT_FAMILY, font_size=13,
                       width=600, height=400)

# Tokens: color from the highlighter, weight/italic/underline for the rest.
editor.set(
    syntax_spans=[(0, 3, (0xB5, 0x3F, 0x8C, 0xFF))],         # color only
    style_spans=[(0, 3, {"weight": 700}),                    # "def" in bold
                 (4, 7, {"color": (0x1F, 0x6F, 0xEB, 0xFF), "italic": True}),
                 (9, 12, {"underline": True})],
    current_line_fill=(0x00, 0x00, 0x00, 0x10),              # the caret's line
    line_fills=[(41, (0xE5, 0x39, 0x35, 0x30))],             # e.g. an error line
    fold_marker=" … ", fold_marker_color=(0x80, 0x80, 0x80, 0xFF),
)
assert editor.get("fold_marker") == " … "
```

- **Spans** are in the same shaped layout as the text, so a bold span, which changes the letters'
  widths, keeps the caret, the selection, clicks and the IME's area exactly where the text is
  painted. Where `style_spans` and `syntax_spans` both color a byte, `style_spans` wins; for
  overlapping `style_spans` the later one does. Offsets are UTF-8 bytes; a range outside the text
  or inside a character is skipped when painting, never an error. Spans follow the text through
  `show_whitespace` and folds. While an IME composition is in progress, a range that starts exactly
  at the caret starts after the composition and does not style it.
- **Size and family.** A span's style also takes `font_size` (pixels, above 0) and `font_family`,
  as the `spans` of a `text` do. A row grows to its largest span, so `line_rect`, `text_rects` and
  `caret_rect` follow it, a click lands on the right character in a row of mixed sizes, and the
  spans move with typing, `node.edit` and undo like every other style.
  `style_spans=[(0, 5, {"font_size": 32, "weight": 700})]` makes a heading's first word.
- **Links.** A style may also carry `link`, a string, as a `text` span does. It adds no styling:
  color and underline it yourself. A **Ctrl+click** on a link in an editable input fires a `link`
  event (`event.href`) on the input, and the caret goes where it was clicked, so the text stays
  editable; a plain click only places the caret. In a `read_only` input a plain click fires it.
  A press that turned into a drag selecting text is not a click, and the pointer is a hand over
  a link where a click would fire it. The character is the one under the pointer, or the nearest
  on its row. A screen reader gets link nodes for these spans, as for a `text`.
- **The current line** is the whole logical line the caret is on: all the rows of a wrapped line,
  from the box's left edge to its right edge, under the selection and the text. It is drawn
  **only while the input is focused**; `line_fills` are drawn focused or not, over it.
- **Edits move the ranges.** When the engine edits the text itself (typing, Enter, Backspace,
  Delete, cut, paste, an IME commit), it moves `folded_ranges`, `syntax_spans` and `style_spans`
  with it, so a fold stays collapsed and a span stays on its token until you re-tokenize and set
  them again (a `set(text=...)` replaces the text and leaves the ranges as they are: set them
  too). For an edit replacing bytes `a..b` with `n` bytes: a range the edit lies wholly before
  (including an insertion exactly at its start, so Enter at the end of the line above a fold
  shifts the fold) moves by `n - (b - a)`; one wholly before the edit (including an insertion
  exactly at its end) is unchanged; an edit strictly inside a range resizes it; an edit that
  overlaps one end keeps the part outside it and none of the new text; a range the edit covers
  completely is dropped, and so is any range left empty.
- **Folds** keep `folded_ranges`: set the ranges, and `fold_marker` (a non-empty one-line string)
  replaces the default "⋯", measured by the caret, clicks and `line_rect` like any text.

**A gutter** is a column of numbers beside the input that follows its scroll. The input measures
its own lines, so nothing here estimates a font:

<!-- doctest -->
```python
def draw_gutter(*_):
    first, last = editor.get("first_visible_line"), editor.get("last_visible_line")
    for line in range(first, last + 1):
        rect = editor.line_rect(line)              # (y, height) in the editor's coordinates
        if rect is not None:                       # None: a fold hides this line
            numbers[line % len(numbers)].set(text=str(line + 1), y=rect[0], height=rect[1])
editor.on("text_scroll", draw_gutter)              # x, y: the new offsets in pixels
editor.on("change", draw_gutter)

window.root.add_child(editor)
window.advance(16)
draw_gutter()
assert [numbers[i].get("text") for i in range(3)] == ["1", "2", "3"]
```

| | |
| --- | --- |
| `editor.line_rect(line)` | `(y, height)` of logical line `line` (0-based) in the node's own coordinates, with padding, scroll and `vertical_align` in it. A line that wraps is the whole block of its rows. A fold moves later lines up; a line a fold hides (the fold swallows the line feed before it) is `None`. An `obscured` (password) input has no lines to measure: `None` for every line. A `line` outside `0` to `line_count - 1` raises `ValueError`. Right straight after `set(text=...)`, with no frame in between |
| `get("line_count")` | The logical lines: one more than the line feeds, so `"a\n"` has 2 and an empty text 1 |
| `get("text_scroll")` | `(x, y)` pixels the text is scrolled right and down |
| `get("first_visible_line")`, `get("last_visible_line")` | The first and last logical lines whose block intersects the content box, hidden lines skipped; a half-visible line counts. `0` and `0` for an empty text; if no block intersects the box, both are the line nearest its top |
| `on("text_scroll", fn)` | Fires when the text's offsets change from any cause (wheel, caret following, `set`, a scrollbar drag, an edit); `event.x`, `event.y` are the new offsets, `event.old_value`/`event.new_value` the `(x, y)` before and after. At most once a frame or call, and not when nothing moved |

`line_rect` and the visible lines share one measurement that is kept until the text, the font, the
spans' weights, the folds or the width change, so a gutter asking for every visible line shapes
the text once.

### Inline nodes

`inline_nodes` gives characters of a text input's content an image. Put the object replacement
character, U+FFFC, where the image goes, and list one entry for each:

```python
text = "a \ufffc b"
offset = len(text[: text.index("\ufffc")].encode())  # a byte offset
image = (bytes([255, 0, 0, 255]) * 16, 4, 4)  # rgba, pixel width, pixel height
field.set(text=text, inline_nodes=[(offset, image, 24, 24, "a red square")])
```

The entries move with the text as `style_spans` do. Deleting the character drops its entry, and
`undo` brings back the character but not the entry, so set `inline_nodes` again after it (the
`change` event is a good place). Each image takes a box of its size in the text, its bottom on the
baseline, and wraps like a word; the caret and clicks go to either side of it. The image is
painted in its box, cut to the input, and a selection shows behind it.

Copy and cut put the selected text on the clipboard with each image's character replaced by its
`alt` (an empty `alt` leaves nothing), and a cut removes the entries with their characters. Paste
into a text input drops every U+FFFC, so pasted text never holds a character with no image; give
your images again with `inline_nodes` if you paste them yourself. `undo` and `redo` restore the
text, not the entries: set `inline_nodes` again. A screen reader finds an image named by its `alt`
(see the Accessibility guide). See the Properties reference for the checks and the rest.

### Undo and redo

`history=True` gives a text input an undo history of the edits the engine makes (typing, Enter, Tab,
Space, Backspace, Delete, Ctrl+Backspace and Ctrl+Delete, paste, cut, an input method's commit, and
overwrite mode). It is off by default, and while it is off nothing is recorded and Ctrl+Z is not bound,
so an app with its own undo is unaffected.

<!-- doctest -->
```python
editor = window.create("text_input", multiline=True, history=True, width=600, height=400)
# Ctrl+Z undoes, Ctrl+Shift+Z and Ctrl+Y redo; from code:
if editor.get("can_undo"):
    editor.undo()           # True if something was undone; `change` fires as for any edit
editor.redo()
editor.clear_history()      # e.g. after loading a file; set(text=...) of a different text does it too

window.root.add_child(editor)
editor.edit((0, 0, "hi"))
assert editor.get("can_undo") is True
assert editor.undo() is True and editor.get("text") == ""
assert editor.redo() is True and editor.get("text") == "hi"
```

**What one undo takes back.** An edit joins the one before it (so a run of typing is one undo step) unless:

- it is of a different kind: typing, Backspace, Delete, a paste (or any commit of more than one
  character) and a cut are kinds, and a paste and a cut never join anything; Backspace followed by Delete
  (or the reverse) is a new step;
- it types whitespace (a space, Tab or Enter) and the one before did not, or the other way round: so typing
  `hello world` undoes as `world`, then the space, then `hello`; a run of typed whitespace is one step;
- the caret or the selection is not where the last edit left it: an arrow key, Home, End, a click, a drag,
  Shift+click or `set(selection=...)` since then ends the step;
- 400 ms or more passed since the last edit (the window's clock, so `window.advance` drives it in tests);
- an undo or redo happened since: the next edit always starts a new step.

A new edit empties the redo stack. Undo and redo are not themselves recorded. Undo puts back the text
**and the selection as it was before the step's first edit** (so undoing a typed-over selection selects it
again); redo puts back the selection from after its last edit, clamped to the text and to character
boundaries. `folded_ranges`, `syntax_spans` and `style_spans` move with undo and redo exactly as they do with
any edit, so a range that lay wholly inside text an edit deleted stays dropped when that deletion is undone
(re-set the ranges from the app, as after any edit). A `read_only` input takes no undo.
The history keeps at most 1000 steps and 4 MiB of edited text,
dropping the oldest.

Undo and redo fire `change` (the text before and after) and `caret_move`; they fire no `input`, which is for
typed text.

### Cancelable key and edit hooks

Two ways to take a key or an edit away from a text input before the engine acts on it, with no other
change for an input that uses neither.

**`key_down` + `prevent_default()`.** A `key_down` listener (on the input, or on any ancestor it bubbles to)
that calls `event.prevent_default()` keeps the engine from handling that key press in a focused text input: no
character typed, no Backspace, Delete or word delete, no caret or selection move, no Home/End, no Ctrl+A,
Ctrl+Z, Ctrl+Y, Ctrl+V or Ctrl+X, no Tab inserted in a multiline input or moving focus from a single-line one,
no Enter submit. The focus, the text and the caret stay as they were. Nothing fires after it that the key would
have: no `input`, `change` or `caret_move`.

The listener runs **before** the engine handles the key (the engine's own handling follows the named key event),
so inside it `node.get("text")` and `node.get("selection")` read the state from before the key. A key that no
listener prevents is handled as it always was. Only a press can be prevented (`key_up` raises `ValueError`),
and only in a focused `text_input`: for any other focused node `prevent_default()` does nothing. A `LayerWindow`
behaves the same, and so does `Window.simulate("key_down", ...)`.

**`before_input`.** Fires on a text input before the engine makes any edit of its text, whatever caused it, with
the edit worked out in advance:

| Field | Meaning |
| --- | --- |
| `text` | what the edit inserts; `""` for a pure deletion |
| `start`, `end` | the **UTF-8 byte** range of the current text it replaces (`start == end` for an insertion): the same units as `selection`, `inserted` and `syntax_spans` |
| `origin` | `"typing"` (a character, Space, Enter, Tab, an input method's commit), `"paste"`, `"cut"`, `"delete"` (Backspace, Delete, Ctrl+Backspace, Ctrl+Delete), `"undo"` or `"redo"` |
| `selection` | the `(anchor, caret)` before the edit |

<!-- doctest -->
```python
def guard(e):
    # keep digits only
    if e.origin in ("typing", "paste") and not e.text.isdigit():
        e.prevent_default()      # the text, the caret and the history stay as they were

field.on("before_input", guard)

window.root.add_child(field_box)
field.focus()
field.set(text="")
window.simulate("input", text="a")
assert field.get("text") == ""                   # not a digit: the edit is refused
window.simulate("input", text="7")
assert field.get("text") == "7"
```

`prevent_default()` cancels the edit entirely: the text, the selection, the undo history and the caret stay as
they were, and no `input`, `change` or `caret_move` fires. What a cancelled edit means per origin: a typed
character, Space, Enter or Tab is not inserted (a selection is not replaced); a paste inserts nothing; a **cut
copies nothing and removes nothing** (the clipboard is untouched); a delete deletes nothing; a refused undo or
redo leaves the history where it was (the step stays on its stack). A refused input method commit leaves the
text alone and ends any composition still showing.

Which edits fire it: only ones that would change something. Not a Backspace at the start of the text, Enter in
a single-line input (that is `submit`), a read-only input (it takes no edit), or typing a `max_length` has no
room for. When a `max_length` cuts the text, `text` is the part that fits. Overwrite mode counts the characters
it replaces in `start`..`end`. A cut fires it only with a selection (and not in a read-only or password input,
which cut nothing). For undo and redo the event describes the **net change of the step** as the smallest
differing span: `start`..`end` of the current text becomes `text`, so a step whose edits cancel out reports an
empty range and no text. A step is a whole run of typing, so `text` can be several characters. `before_input`
does not bubble. It costs nothing on an input with no `before_input` listener. It does not fire for
`set(text=...)`, nor for `node.undo()` and `node.redo()`, nor for `node.edit(...)`, nor for any other call from code
that changes the text: those are the app's own edits, not input. `start` and `end` are worked
out before the listener runs, so a listener that changes the same input's text itself (`set(text=...)`) leaves
them stale: it should prevent the edit if it replaces it with its own.

**On a layer surface** `key_down` also fires for Ctrl+letter chords, which a `LayerWindow` used to leave unnamed
(so an earlier handler that tests only `e.key == "c"` without `e.ctrl` now also fires on Ctrl+C). The key is named by
its keysym, as on a window: Ctrl+Z is `"z"`, Ctrl+Shift+Z is `"Z"`, and with Caps Lock on Ctrl+C reports `"C"` with
`shift` false. A key whose keysym is not ASCII under Ctrl (a non-Latin layout) still fires no `key_down` there.

Order for one key press: `key_down`, then `before_input`, then the edit, then `input`, `change` and
`caret_move`.

### Editing by range from code

`node.edit(edits, selection=None, group="new")` changes a text input's text by ranges, as one atomic edit.
It is for an app's own edits (a formatter, a completion, a rename, a block indent) that should shift folds and
spans, undo as one step and keep the selection sensible, which `set(text=...)` (a new document: it replaces the
text, clears the history and leaves your ranges alone) does not.

<!-- doctest -->
```python
editor.set(text="def old(x):\n    pass\n")                    # a text to edit
editor.edit((4, 7, "name"))                                   # replace bytes 4..7
editor.edit([(0, 0, "    "), (13, 13, "    ")], selection=(4, 4))  # indent two lines at once
assert editor.get("text") == "    def name(x):\n        pass\n"
```

- **Offsets** are UTF-8 byte offsets into the text **as it is when you call**, the unit of `selection`,
  `before_input` and the byte-range properties, whatever order you list the edits in: they are sorted, and
  applied from the last to the first, so no edit has to know about another.
- **Checked first.** `start <= end <= len(text)` on character boundaries, and no two edits overlap (they may
  touch, and insertions at one offset go in the order given; an insertion at the start of a replaced range goes
  before it). A bad call raises `ValueError` naming the edit (`edit 1: offset 99 is past the end of the text`)
  and leaves the text, the selection, the ranges and the history untouched. A `read_only` input raises
  `ValueError("edit(): text_input is read_only")`, as it takes no edit, and a result longer than `max_length`
  characters raises too: the limit is never applied by cutting your text silently.
- **Ranges.** The edits go through the same splice as typing, so `folded_ranges`, `syntax_spans` and
  `style_spans` move the way they do for typing (see above); the caret is kept out of a fold.
- **Selection.** `selection=(start, end)` is the selection afterwards, in offsets of the **new** text
  (validated). Without it, the old selection is moved through the edits: an end at or before an edit's start stays,
  one at or after its end moves with the edit, one inside a replaced range goes after the new text there.
- **History.** With `history=True` the whole call is one undo step (a "programmatic" one) that undo
  undoes in one go, restoring the selection from before the call; redo restores the one after it. `group="new"`
  (the default) always starts a new step and never joins typing. `group="merge"` joins the newest step when that
  was an `edit` call too, no undo or redo has happened since, the caret is where that call left it and under
  400 ms of the window's clock passed (the closing rules above): for a stream of small related edits.
- **Events.** `change` fires with the text before and after (if it changed), and `caret_move` if the caret
  moved. `before_input` and `input` do not fire: this is code, not input. The call returns `None`.

## Terminal

A `"terminal"` runs a shell on a pseudo-terminal and emulates its screen:

```python
term = window.create("terminal", shell="/bin/bash", cols=80, rows=24,
                     scrollback_lines=5000, font_size=13)
```

Its box follows its grid and font. While focused it takes every key: text
and named keys go to the shell, and Ctrl+*letter* sends that control byte, so
Ctrl+C interrupts. Ctrl+Shift+C copies its selection, the wheel scrolls its
history, and `set(cols=, rows=)` resizes the grid and tells the shell.
`get("text")` reads the visible grid, one line per row, and `selection` is
`(start_row, start_col, end_row, end_col)`.

**Leaving a terminal from the keyboard (0.6.11, UXREQ-006).** Because the terminal takes every key, a keyboard user
could never leave it (WCAG 2.1.2). The chord `escape_chord`, default `"ctrl+shift+escape"`, is checked first: it is
not sent to the shell, focus moves to the next focusable node in tab order, and `terminal_escape` fires on the
terminal (`event.key` is the chord, `event.related_target` the node that took focus). `escape_chord_reverse`
(default `None`) does the same toward the previous node. A chord is modifiers (`ctrl`, `shift`, `alt`, `meta`) and one
key joined by `+`, matched exactly: Ctrl+Escape and Ctrl+Shift+Alt+Escape do not fire it and reach the shell.
`None` turns the chord off; a malformed chord raises `ValueError` listing the format and the keys.

```python
term.on("terminal_escape", lambda e: print("left with", e.key))
term.set(escape_chord="ctrl+alt+tab", escape_chord_reverse="ctrl+alt+shift+tab")
print(term.get("escape_chord"))      # "ctrl+alt+tab"
```

**Scrolling the history with the keyboard.** In a focused terminal Shift+PageUp and Shift+PageDown scroll the
history by a page (the rows less one), Shift+Home and Shift+End jump to the oldest and the newest line, as in other terminal
emulators; the shell does not see these chords. The same keys without Shift still go to the shell.

**A scrollbar over the history (0.6.12, UXREQ-006).** The wheel scrolls a terminal's history; a scrollbar over it is
opt-in, so a terminal that never asked for one draws none:

```python
term.set(scrollbar_show="overflow")     # the bar shows while there is history
```

It is the scroll view's bar, so `scrollbar_width`, `scrollbar_fill`, `scrollbar_opacity`, `scrollbar_arrows`,
`scrollbar_lane_click` and the rest apply, with the spec's defaults (an 8 px thumb 2 px from the edge, at least 32 px
long, 70 % opaque and 80 % hovered). Its content is the history and the screen: 500 lines of history under 24 visible
rows is a thumb of 24/524 of the lane (32 px if that is less). Dragging the thumb, pressing the lane (a page, repeating
while held) or an arrow moves the view through the history one line at a time, and what the shell prints while you are
scrolled back keeps the view on its line and moves the thumb. The wheel and the keys stay the terminal's own: the
bar adds no key to it (the Shift keys above work with or without a bar). The bar draws over the grid's right edge and reserves no space, so give the box room if the
last column matters. See [Terminal properties](../reference/properties.md#terminal).

### Terminal appearance (0.6.12)

How a terminal draws is properties too, each with the value it always had as its default:

```python
term.set(
    font_family="JetBrains Mono", line_height=1.3,           # the cell
    caret_shape="bar", caret_width=2, caret_blink=530,       # the cursor (blink: steady under reduced motion)
    caret_unfocused="outline",                               # hollow when the terminal has no focus
    bold_weight=600, dim_opacity=0.5,                        # SGR 1 and 2
    underline_offset=15, underline_thickness=2,              # SGR 4
    selection_foreground=(255, 255, 255, 255), selection_radius=2,
)
```

The box follows `font_family` and `line_height`; the glyphs stay centered in a taller or shorter cell. The
selection's color is `palette["selection"]`. The 256-color cube and gray ramp are the xterm values, not a design
choice, and stay fixed; the 16 ANSI colors are in `palette`.

The `palette` recolors it — any of
`ansi` (16 colors), `foreground`, `background`, `cursor`, and `selection`:

```python
term.set(palette={"background": (0x1E, 0x1E, 0x1E, 0xFF),
                  "foreground": (0xD4, 0xD4, 0xD4, 0xFF)})
```
