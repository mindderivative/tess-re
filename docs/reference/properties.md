# Nodes and Properties

Every node comes from `window.create(kind, **props)`, and every property is read and
written through [`node.set`, `node.get`, and `node.animate`](node.md#set-get-and-focus).
This page lists them all. Paint, paths, shadows, and easing have their own page,
[Paint, Paths, and Animation](paint.md); events are in
[Events and Listeners](events.md).

## Kinds

| Kind | Required | What it is |
| --- | --- | --- |
| `"box"` | — | A layout container with an optional fill, stroke, corners, and shadows |
| `"text"` | `text` | Shaped, non-editable text |
| `"text_input"` | — | Editable text: selection, clipboard, IME, syntax spans, folding, obscuring |
| `"secret_input"` | — | A password field the engine edits itself: bullets, no readable text — see [Secret input](#secret-input) |
| `"image"` | `rgba`, `pixel_width`, `pixel_height` | Decoded RGBA8 pixels; video is repeated `set(rgba=..., ...)` |
| `"path"` | `data` | A vector path — see [Paths](paint.md#paths) |
| `"svg"` | `svg` | A whole SVG document — see [SVG documents](paint.md#svg-documents) |
| `"canvas"` | `draw` | Immediate-mode drawing through a [painter](painter.md) |
| `"scroll_view"` | — | Clips and scrolls one child |
| `"virtual_list"` | `item_count`, `materialize`, and `item_extent` or `size_hint` | Builds only the rows its viewport shows |
| `"terminal"` | `shell`, `cols`, `rows` | A PTY-backed terminal emulator |

```python
title = window.create("text", text="Inbox", font_size=22, font_weight=500)
field = window.create("text_input", placeholder="Search", width=240)
```

`create` makes a **detached** node: attach it with `add_child` or
`insert_child`. Until it's attached, it's freed once no handle points into it
(see [Lifetime](node.md#lifetime)). A text's and a text input's `fill` have no value of their own until set:
the window's [color scheme](../guide/painting.md#color-scheme-0611) gives them `on_surface` (`#1D1B20` in the
light scheme, `#E6E0E9` in the dark one); every other color defaults to transparent.

### Building many nodes (0.5.10)

`window.build(spec)` makes a whole detached subtree from one nested description and returns the root and
a dict of the nodes that have an `id`; `window.apply(changes)` changes properties on many nodes in one call.
Both check everything first, as `create` and `Node.set` do for one node: a bad description or entry raises
`ValueError` naming where, and nothing is made or changed. (A callback that raises while they run, such as a
canvas `draw`, is not a bad value: it keeps its own error, `build` frees what it had made, and `apply` stops where it was.)

```python
root, nodes = window.build({
    "kind": "box", "id": "row",
    "props": {"flex_direction": "horizontal", "gap": 8},
    "children": [
        {"kind": "text", "id": "battery", "props": {"text": "Battery 87%", "font_size": 14}},
        {"kind": "text", "props": {"text": "Charging"}},
    ],
})
parent.add_child(root)
window.apply([(nodes["battery"], {"text": "Battery 86%"}), (clock, {"text": "14:06"})])
```

A node is a dict with `kind` (required), `props` (what `create(kind, **props)` takes), `children` (a list
of nodes) and `id` (a unique non-empty `str`); any other key, a bad kind or property, a duplicate `id` or
nesting over 256 levels raises `ValueError` naming the path (`spec.children[2].props`). `build` parses
every node first and makes them only when all are valid, so a spec with a `draw` canvas and a typo later
calls no `draw` and starts no terminal shell (terminals are made last); a shell that cannot start raises the
`OSError` `create` raises and frees the rest. A call takes at most 1,000,000 nodes. At most one entry of an `apply`
may set `shader`. `apply` takes `(node, props)` pairs
and applies them in order once all are checked (the same node twice: the later wins). **Speed:** these save
Python-to-Rust calls, not time: layout already runs once per frame however many nodes change, and on a
3,100-node tree `build` took 5.3 ms against 4.9 ms of per-node calls, `apply` of 1,000 entries 0.33 ms
against 0.33 ms (`tools/bench_tree_build.py`; llvmpipe, medians). The reason to use them is the all-or-nothing check.
`set_children` is cheap for appends and removals; a reorder moves nodes one at a time and is not (2,000 reversed: 0.63 ms).
Appending a child no longer gets slower with every sibling already there: 0.12 µs a call at 20,000
siblings, 0.13 at 1,000 (it was 10.9 and 0.63).

### Defaults per kind (0.6.11)

A framework sets the baseline look once instead of passing the same properties to every `create`:

```python
app = App()
window = Window(...)
app.add_window(window)
app.set_defaults({"text": {"font_size": 14, "fill": ON_SURFACE}})      # every window of the app
window.set_defaults({
    "text_input": {"font_size": 14, "caret_color": PRIMARY},
    "scroll_view": {"scrollbar_fill": OUTLINE, "scrollbar_width": 6},
    "*": {"opacity": 1.0},                                               # every kind that has the property
})
label = window.create("text", text="Inbox")             # font_size 14 and the fill, from the defaults
big = window.create("text", text="Title", font_size=22)  # what create gets wins
```

| Call | Type | Default | Meaning |
| --- | --- | --- | --- |
| `Window.set_defaults(kind, **props)` / `App.set_defaults(kind, **props)` | `kind`: a node kind name, or `"*"`; props: any property `create` takes (layout ones too, and a terminal's `shell` and `scrollback_lines`) | none set: the engine's own defaults | Stores the defaults of `kind`; `None` removes one |
| `set_defaults({kind: {prop: value}})` | dict of kind to properties dict | | The same for a whole theme in one call |
| `get_defaults(kind=None)` | `{prop: value}` for a kind, `{kind: {...}}` for all | `{}` | A copy of this scope's own defaults (a window's does not include the app's) |
| `clear_defaults(kind=None)` | | | Removes one kind's defaults, or all |

- **Precedence, strongest first:** the props given to `create` (or a `build` node's `props`), the window's defaults for the
  kind, the window's `"*"`, the app's for the kind, the app's `"*"`, the engine's own default. Within one scope a kind's
  default beats `"*"`; a window's `"*"` beats the app's kind default.
- **At creation only.** A default is merged into the props before they are parsed, when `create` or `build` makes a node.
  A node that exists is never changed: `window.set_defaults` affects the nodes created after it. `build` applies the same
  defaults to every node it makes; every `create` check (required properties, value checks) applies to the merged props, so a
  default may supply a required one (`set_defaults("text", text="...")`).
- **`"*"` and validity.** A `"*"` property that a kind does not have is skipped for that kind (a `font_size` default
  leaves a `box` alone). A `"*"` property that no kind has, a kind-specific property the kind lacks, a bad value and an
  unknown kind all raise `ValueError` at `set_defaults` time (the message names the kind and lists the valid properties),
  and the whole call stores nothing.
- **An app's defaults reach a window from `App.add_window` on**, so add a window before it creates nodes. A window of
  several apps takes the last it was added to. Node values (`anchor`, `shader` inputs) belong to one window: set them
  with `Window.set_defaults`; `App.set_defaults` refuses a `Node`.
- Defaults are plain data, read at creation: nothing runs per frame.

## Size and position

Every node.

| Property | Value |
| --- | --- |
| `width`, `height` | A number of pixels, `"auto"`, or a percentage such as `"50%"`; (0.5.7) a percentage plus pixels such as `"calc(100% - 16)"` ([Mixed units](../guide/nodes-and-layout.md#flex-layout)); on a text node also `"fit-content"`, the size of its text |
| `min_width`, `min_height`, `max_width`, `max_height` | A number of pixels, `"auto"`, or a percentage such as `"50%"` |
| `aspect_ratio` | Width over height, or `None` |
| `position` | `"relative"` (in the flow) or `"absolute"` |
| `x`, `y` | The left and top offset: a number, a percentage, or `"auto"`/`None`. The same as `left` and `top` |
| `left`, `top`, `right`, `bottom` | (0.5.7) An inset from that edge of the parent: a number, a percentage, or `"auto"`/`None`. On an absolute node with both edges of an axis set and that side's size `auto`, the node is stretched between them. See [Absolute positioning](../guide/nodes-and-layout.md#absolute-positioning) |
| `inset` | (0.5.7) All four insets at once; reads back as one value, or `(top, right, bottom, left)` when they differ |
| `inset_start`, `inset_end` | The inset from the start or end edge of the node's `direction`: `left` and `right` in `"ltr"`, `right` and `left` in `"rtl"` |
| `anchor` | (0.5.7) A node of the same window to place this node against, or `None` (the default). While set the node is absolute and the tree places it after each layout. See [Anchored layout](../guide/nodes-and-layout.md#anchored-layout) |
| `placement` | (0.5.7) With an `anchor`: `"below"` (default), `"above"`, `"start"`, `"end"`, or a point of the anchor to center on: `"top_start"`, `"top_end"`, `"bottom_start"`, `"bottom_end"`, `"center"`. `"start"`, `"end"` and the start and end corners follow the anchor's resolved `direction` (right side for `"start"` in `"rtl"`; offset +x goes left); the physical `"left"`, `"right"`, `"top_left"`, `"top_right"`, `"bottom_left"`, `"bottom_right"` never do. Reads back `None` with no anchor |
| `offset` | (0.5.7) With an `anchor`: `(dx, dy)` moves the point the node attaches to, in the anchor's own coordinates |
| `anchor_align` | (new) With an `anchor`: which edge of the anchor the node lines up with along the anchor's side: `"start"` (default), `"center"`, `"end"` (logical: below or above the anchor, `"start"` is its right edge when the anchor resolves to `"rtl"`) or the physical `"left"`, `"right"`. Beside the anchor (`"start"`, `"end"`) it aligns vertically and `"left"`/`"right"` read as top/bottom. A point placement ignores it. Reads back `None` with no anchor |

## Flex layout

On a node with children:

| Property | Value |
| --- | --- |
| `flex_direction` | `"horizontal"` or `"vertical"` |
| `flex_wrap` | `"no_wrap"` or `"wrap"` |
| `align_items` | `"start"`, `"end"`, `"flex_start"`, `"flex_end"`, `"center"`, `"baseline"`, `"stretch"` |
| `justify_content` | `"start"`, `"end"`, `"flex_start"`, `"flex_end"`, `"center"`, `"stretch"`, `"space_between"`, `"space_around"`, `"space_evenly"` |
| `gap` | Between children: a number or a percentage |
| `padding`, `padding_top`, `padding_right`, `padding_bottom`, `padding_left` | A number or a percentage |
| `padding_start`, `padding_end` | The padding on the start or end side of the node's `direction`: the left and the right in `"ltr"`, the right and the left in `"rtl"` |
| `direction` | `"ltr"` (the default), `"rtl"` or `"auto"`, or `None` to inherit the parent's. Inherited by every descendant that does not set its own; the root is `"ltr"`. `"auto"` resolves to `"rtl"` or `"ltr"` from the first strong character of the node's own text (a `text` node's text, a `text_input`'s text, or its placeholder while it is empty (never the text of an `obscured` input or a `secret_input`); for any other node, the first of its descendants' texts that has one) and takes the parent's direction when there is none; it follows the text as it changes, so a field flips while the user types Hebrew. In `"rtl"` a `horizontal` flex row starts at the right and runs left, the cross axis of a `vertical` column and grid columns mirror too, and the scrollbar's `"end"` side is the left. Reads back as set (`"auto"` stays `"auto"`, `None` when inherited): read `resolved_direction` for what applies. See [Right-to-left layout](../guide/nodes-and-layout.md#right-to-left-layout) |
| `text_direction` | (new) `"auto"` (the default and what text always did: the first strong character of the text decides, else the node's `direction`), `"node"` (the node's resolved `direction`, whatever the text), `"ltr"` or `"rtl"`, or `None` to inherit the parent's. Inherited like `direction`. It chooses the paragraph direction of a `text` node or a `text_input`: which edge `text_align="start"` is, and where an input's text begins. It moves lines and does not reorder mixed text. Read `resolved_text_direction` for what applies. See [Text direction](../guide/nodes-and-layout.md#text-direction) |

As a flex child, any node:

| Property | Value |
| --- | --- |
| `flex_grow`, `flex_shrink` | Non-negative numbers |
| `flex_basis` | Like `width` |
| `align_self` | One of `align_items`' values, or `None` to follow the parent |
| `margin`, `margin_top`, `margin_right`, `margin_bottom`, `margin_left` | A number, a percentage, or `"auto"` |
| `margin_start`, `margin_end` | The margin on the start or end side of the node's `direction`: the left and the right in `"ltr"`, the right and the left in `"rtl"` |

`padding` and `margin` read back as one value while all four sides agree, and as
`(top, right, bottom, left)` once they don't. `padding_start`, `margin_start` and
`inset_start` (and the `_end` ones) read the side they stand for, whichever way
they were set.

## Grid layout

0.4.2. On a node with `display="grid"`:

| Property | Value |
| --- | --- |
| `display` | `"flex"` (the default) or `"grid"` |
| `grid_template_columns`, `grid_template_rows` | A track list, as a string or a list: pixels, a percentage, `"auto"`, `"1fr"`, `"min_content"`, `"max_content"`, `"minmax(min, max)"`, `"fit_content(limit)"`, and `"repeat(n, tracks)"` with `n` a count, `"auto_fill"`, or `"auto_fit"` -- e.g. `"200 1fr auto"`, `[120, "1fr"]`, or a bare number, one track of that many pixels (`96`, 0.4.3) |
| `grid_auto_columns`, `grid_auto_rows` | The size of tracks made for children placed past the template: a track list without `repeat`, or a bare number (`grid_auto_rows=96`, 0.4.3) |
| `grid_auto_flow` | `"row"` (the default), `"column"`, `"row dense"` (or `"dense"`), or `"column dense"` |
| `row_gap`, `column_gap` | Between rows or columns: a number or a percentage; `gap` sets both |
| `justify_items` | `align_items`' values, across each child's cell |
| `align_content` | `justify_content`'s values, for the rows as a whole when they don't fill the height |

As a grid child, any node:

| Property | Value |
| --- | --- |
| `grid_column`, `grid_row` | A line (`2`, or `-1` counting from the end), `"span 2"`, `"auto"`, or `"start / end"` such as `"1 / 3"` |
| `justify_self` | One of `align_items`' values, or `None` to follow the parent |

Track lists and placements read back as strings in this syntax. Named grid
lines and template areas aren't supported yet.

## Transform, visibility, and order

Every node.

| Property | Value |
| --- | --- |
| `translate_x`, `translate_y` | Pixels (animatable) |
| `scale` | A factor about `transform_origin` (animatable) |
| `rotation_deg` | Degrees clockwise about `transform_origin` (animatable) |
| `transform_origin` | (0.6.4) `(x, y)`, fractions of the box that `scale` and `rotation_deg` turn about; `(0.5, 0.5)`, the center, by default. Set, not animated; see [Painting](../guide/painting.md) |
| `visible` | `False` hides the node and its subtree: not painted, not hit, no layout space, not in the accessibility tree or tab order |
| `z_index` | Paint and hit order among siblings: higher is on top; equal values keep child order |
| `mirror_in_rtl` | `True` paints the node and its whole subtree flipped left to right about the node's own center while its `resolved_direction` is `"rtl"` (a back arrow, a chevron, an icon pointing the way text runs); default `False`. Nothing is laid out again: the box, the siblings and the focus order stay, and the pointer hits what is drawn. The glyphs of text inside flip too, so use it on icons, images and shapes, not on text. Not inherited; two nested mirrors cancel. See [Right-to-left layout](../guide/nodes-and-layout.md#right-to-left-layout) |
| `item_selectable` | (0.6.13) `False` marks the node, as a child of a box, container or scroll view with a `selection_mode`, as one that cannot be chosen (a disabled or heading item); default `True`. See [Selecting children](#selecting-the-children-of-a-box-container-or-scroll-view-0613) |
| `clip_children` | `True` clips children to the node's rounded box |
| `hit_path` | (0.6.4) SVG path data in the node's own pixels, or `None`: pointer events and an `input_region="auto"` follow that shape in place of the box (how a [shader](shader.md) node says where it is); see [Painting](../guide/painting.md) |
| `mask` | `None`, `"circle"`, `{"rounded": radius}`, or `{"path": data, "view_box": (x, y, w, h)}` (0.5.6) — clips the node and its subtree to the shape; see [Masks](paint.md#masks-056) |
| `sticky` | (0.5.4) a number of pixels, or `None`: holds that far from the start edge of the scroll view it is in ([Sticky headers](../guide/nodes-and-layout.md#sticky-headers)) |

Each transform part animates on its own, so easing one never disturbs another.

## State layers (0.6.11)

Every node. The engine already knows which node is hovered, pressed and focused; a toolkit declares the overlays once
and the engine draws them over the node's own fill and border (and text, image or other content), under its children,
clipped to its shape (`corner_radius`, `corner_radii`, `corner_style`), and fades them in and out. Nothing runs in
Python per frame, and a node with none set draws as before. The defaults are the Tesserae UX spec's (State Layers,
ADR-0009: hover 8 %, pressed 10 %, focus 10 %, fade `short2` = 100 ms on the `standard` easing); the engine paints
no color of its own, so say the color and its alpha, which *is* the layer's opacity.

| Property | Type | Default | Unit | Example |
| --- | --- | --- | --- | --- |
| `hover_layer` | color `(r, g, b, a)` or `None` | `None`: no hover layer | alpha 0-255 is the opacity | `button.set(hover_layer=(29, 27, 32, 20))` (`on_surface` at 8 %) |
| `pressed_layer` | color or `None` | `None` | alpha 0-255 | `button.set(pressed_layer=(29, 27, 32, 26))` (10 %) |
| `focus_layer` | color or `None` | `None` | alpha 0-255 | `button.set(focus_layer=(29, 27, 32, 26))` (10 %) |
| `focus_layer_any_modality` | `bool` | `False`: `focus_layer` shows only for keyboard (or assistive-technology) focus | | `field.set(focus_layer_any_modality=True)` |
| `state_layer_ms` | number `0`..one hour, or `None` | `100` (`None` resets): fade in and out, `0` is at once | milliseconds | `button.set(state_layer_ms=150)` |
| `state_layer_easing` | preset name or cubic bezier `(x1, y1, x2, y2)`, or `None` | `"standard"` (`None` resets) | see [Easings](#scrollbar-and-scroll-feel-0611) | `button.set(state_layer_easing="linear")` |
| `hover_layer_ms`, `pressed_layer_ms`, `focus_layer_ms` (0.6.12) | number `0`..one hour, or `None` | `None`: that state uses `state_layer_ms`; `0` is at once | milliseconds | `button.set(hover_layer_ms=15, pressed_layer_ms=105)` |
| `hover_layer_easing`, `pressed_layer_easing`, `focus_layer_easing` (0.6.12) | preset name or cubic bezier, or `None` | `None`: that state uses `state_layer_easing` | see [Easings](#scrollbar-and-scroll-feel-0611) | `button.set(hover_layer_easing="linear")` |
| `dragged_layer` (0.6.18) | color or `None` | `None` | alpha 0-255 | `row.set(dragged_layer=(29, 27, 32, 41))` (16 %): the row a [reorderable](#reordering-rows-0618) list is dragging |
| `dragged_layer_ms`, `dragged_layer_easing` (0.6.18) | as `hover_layer_ms` and `hover_layer_easing` | `None`: `state_layer_ms` and `state_layer_easing` | | `row.set(dragged_layer_ms=100)` |

```python
# A button that follows the UX spec: on_surface layers, no code per frame.
ON_SURFACE = (29, 27, 32)
button = window.create("box", fill=(231, 224, 236, 255), corner_radius=20, focusable=True, role="button",
                       hover_layer=(*ON_SURFACE, 20), pressed_layer=(*ON_SURFACE, 26),
                       focus_layer=(*ON_SURFACE, 26))
```

- **Which layer shows.** One at a time, by the spec's precedence: dragged (0.6.18), then pressed, then focus, then hover (a state with no color
  set passes to the next). The layer changes by fading the drawn color (alpha, and the color if two layers differ)
  from what shows now to the new target over `state_layer_ms`, on `state_layer_easing` (or the entered state's own, below); a change in mid-fade starts from
  where it is. The result color of a pixel is `fill * (1 - a) + layer * a`.
- **Per-state timings (0.6.12).** The UX spec's fades differ by state (State Layers: hover layer fade 15 ms linear;
  press fade-in 105 ms; release fade-out 375 ms linear; the Motion note's `short3`, 150 ms `standard`, for a color
  change of a control state), so each state may override the shared pair with `hover_layer_ms`, `pressed_layer_ms`,
  `focus_layer_ms` and `hover_layer_easing`, `pressed_layer_easing`, `focus_layer_easing`; `None` (the default) means
  `state_layer_ms` / `state_layer_easing`, so nothing changes unless one is set. **Which state's timing a fade uses:**
  the state being *entered* decides the duration and easing of a fade in, and of a change from one layer to another
  (hover to pressed takes `pressed_layer_ms`; pressed back to hover takes `hover_layer_ms`); the state being *left*
  decides a fade out to nothing (the pointer leaving a hovered node fades out over `hover_layer_ms`; releasing a
  press that is no longer hovered fades out over `pressed_layer_ms`). A change in mid-fade starts from where the
  color is, with the timing of the state it heads for. Reduced motion stays instant whatever is set. Values are
  checked as `state_layer_ms` is (`ValueError` for a negative, non-finite, boolean or over-an-hour number, or a bad
  easing). The spec's values, as a recipe: `hover_layer_ms=15, hover_layer_easing="linear", pressed_layer_ms=105,
  focus_layer_ms=150`.
- **Hover** applies to the node under the pointer and every ancestor of it (what `pointer_enter` is told about is the
  hit node; the layers follow the whole chain, as CSS `:hover` does), so a label inside a button hovers the button, and
  a panel and the button in it can both have a hover layer. The pointer leaving the window clears it.
- **Pressed** applies while a primary-button press is held, to the node the press lands on (a bare `text` label's press
  goes to the node around it, as for a click) and its ancestors. Releasing or leaving does not stick: it follows the
  engine's own press state.
- **Focus** applies to the node holding keyboard focus only (not its ancestors), when focus is visible: the same
  decision as `focus_visible` on the `focus` event, made when focus arrives (keyboard, assistive technology and
  programmatic focus after a key press show it; a pointer press that focuses does not). `focus_layer_any_modality=True`
  draws it for pointer focus too, as a text input does. The ring is yours to draw from `focus`/`unfocus`.
- **Disabled.** A node with `disabled=True` draws no layer, whatever else holds, and gets it back when enabled. Only the
  node's own flag counts, not an ancestor's.
- **Reduced motion** (`Window.set(reduced_motion=...)`, default the OS): the layer is there in the next frame, with no fade.
- **Dragged (0.6.18)** applies to the one row a [reorderable](#reordering-rows-0618) list is being dragged by the pointer,
  from the moment the drag starts until it ends (a drop, Escape or anything else); the spec's value is 16 %. Nothing else
  is dragged as far as the engine knows (a scrollbar thumb has its own `scrollbar_fill_drag`). The ripple stays an
  app recipe (`examples/ripple.py`).
- `get` returns what was set (`None`, the defaults for the rest); a bad color, a negative or non-numeric duration or an
  unknown easing raises `ValueError` and changes nothing. They are plain node properties, so `create()` and
  `set_defaults` take them like any other.
## Outline and focus ring (0.6.11)

Every node. A ring drawn **outside** the border box, with a gap between the box and the ring (UXREQ-008): the
focus ring of the Tesserae UX note "Focus Ring" is `outline_width=3, outline_offset=2` in the role `secondary`.
It never changes layout, hit testing or the accessibility tree. `stroke_color` and `stroke_width` draw inside the
box; a shadow with a spread cannot leave a transparent gap; the outline does both. Set, not animated.

| Property | Value | Default |
| --- | --- | --- |
| `outline_width` | Pixels, `>= 0`: the ring's thickness. `0` is no outline | `0` |
| `outline_offset` | Pixels, any sign: the gap between the border box and the ring's inner edge. Negative draws the ring inside the box (the "inward" ring: `outline_offset=-3` with `outline_width=3` hugs the inside of the edge) | `0` |
| `outline_color` | `(r, g, b, a)` or `None`: `None` is the window scheme's role `secondary` (`Window(scheme=...)`, `scheme_colors`), so an unthemed ring is the specification's | `None` |
| `outline_gap_color` | `(r, g, b, a)` or `None`: fills the gap between the box and the ring (for a ring on a patterned background, say the surface color); `None` leaves the gap transparent. Ignored when `outline_offset <= 0` | `None` |
| `outline_radius` | Pixels `>= 0` or `None`: the corner radius of the ring's **inner** edge (the outer edge is that plus `outline_width`). `None` follows the node: its `corner_radius` (or each of `corner_radii`) plus `outline_offset`, so the ring stays concentric with the box | `None` |
| `focus_outline_width`, `focus_outline_offset`, `focus_outline_color`, `focus_outline_gap_color`, `focus_outline_radius` | The same five, shown **instead of** the `outline_*` ones while the node has keyboard focus that is visible. A `focus_outline_width` of `0` leaves the `outline_*` ring in force, focused or not | `0`, `0`, `None`, `None`, `None` |

```python
# The spec's focus ring: 3 px, 2 px off the control, role `secondary`, shown for keyboard focus only.
button = window.create("box", width=120, height=40, fill=fill, corner_radius=8, focusable=True,
                        focus_outline_width=3, focus_outline_offset=2)
# A ring that is always there, 1 px inside the edge, in an own color, over a surface-colored gap.
tag.set(outline_width=2, outline_offset=1, outline_color=(0x67, 0x50, 0xA4, 255),
        outline_gap_color=(0xFE, 0xF7, 0xFF, 255))
```

Geometry, for a `w` by `h` box with corner radius `r`: the ring is the area between two rounded rectangles; the inner
one is the box grown by `outline_offset` on every side with radius `r + outline_offset` (never below 0), the outer
one is grown a further `outline_width` with radius `r + outline_offset + outline_width`. With `r = 8`, offset 2 and
width 3 the ring's inner edge is 2 px and its outer edge 5 px outside the box on every side, with corner radii 10 and
13. A square box (`r = 0`, `outline_offset = 0`) has a square ring; `corner_style="concave"` corners are drawn as
round ones.

When it shows: `focus_outline_*` applies while the node has keyboard focus and the last interaction was the keyboard
or an assistive technology (the same `focus_visible` a `focus` event reports, see
[Events](events.md)); a pointer press that focuses the node hides it, and the next key press shows it again. A
`text_input` shows it for pointer focus too (the UX specification: pointer users need to see where the caret is); a
toolkit that draws its own field indicator leaves `focus_outline_width` at 0 on it. The ring changes in the frame
that focus changes, with no animation.

What it paints over and under: after the node's own paint **and its children** (above both), inside the node's
`opacity` and `blur` (they act on the node and everything it draws, the ring included), after the node's `mask` and
its own `clip_children` (neither cuts it), and before the node's later siblings (a later sibling's box covers it).
`clip_children` of an **ancestor**, a `scroll_view` and a `virtual_list` clip it like any other paint: a focusable
child at the edge of such a container loses the part of its ring past that edge. There is no property to escape that
clip (UXREQ-008: "the clip of an ancestor still applies"): give the container content padding of at least
`outline_offset + outline_width` (5 px for the spec's ring) on the sides where a focusable child can reach its edge, or
use the inward ring (`focus_outline_offset=-3, focus_outline_width=3`) for a child that must touch the edge.

Cost: a node with an outline widens the area it repaints by the larger of its two rings (`max(offset + width)`,
whichever state it is in), so a partial redraw stays exact when focus or `outline_*` change; a node with none pays
nothing.

## Layer placement policy (0.6.12)

How a [layer](layers.md) (`show_layer`) is kept in the window is a set of properties, not a rule baked into
the engine. Spec: Tesserae UX "Anchored Placement" (flip: the preferred side has less free space than the
layer plus the gap and the opposite side has more; shift: the layer is moved along the other axis to keep the
viewport margin). The defaults are what layers always did (margin 0, slack 0, aligned to the anchor's start,
flip and shift on), so nothing changes unless you set one. The UX note's design choice is a viewport margin of
`8` (`space.3`): `window.set(layer_viewport_margin=8)` once, and every layer keeps 8 px from the window edge.

| Property | Where | Value | Default |
| --- | --- | --- | --- |
| `layer_viewport_margin` | `Window.set`/`get` | The distance a flipped or shifted layer keeps from each window edge, in layout pixels: a number (every side) or `(top, right, bottom, left)`, each zero or more. `None` sets 0. Reads as `(top, right, bottom, left)`. | `0` |
| `layer_flip_threshold` | `Window.set`/`get` | The free space beyond its own size (px, zero or more) the preferred side must have before the layer stays on it. `None` sets 0. | `0` |
| `ime_offset` | `Window.set`/`get` | `(dx, dy)` layout pixels added to the caret box the input method puts its candidate window at (`None` sets `(0, 0)`). | `(0, 0)` |

The same placement policy per layer, as `show_layer` arguments and, once the layer is shown, node properties
(`node.set(...)`/`node.get(...)`; a node that is not a shown layer raises `ValueError` on `set` and reads `None`):

| `show_layer` argument | Node property | Value | Default |
| --- | --- | --- | --- |
| `viewport_margin` | `layer_viewport_margin` | As the window's; `None` follows the window's. A read gives the value in force. | `None` |
| `flip_threshold` | `layer_flip_threshold` | As the window's; `None` follows the window's. | `None` |
| `align` | `layer_align` | `"start"`, `"center"` or `"end"`: which edge of the anchor a layer on one of its sides lines up with (left/right for `"below"`/`"above"`, top/bottom for `"start"`/`"end"`); logical, so `"start"` is the anchor's right edge when it resolves to `"rtl"`. `"left"` and `"right"` name the physical edges. A point placement ignores it. The same values as a style-anchored node's `anchor_align`. | `"start"` |
| `flip` | `layer_flip` | Whether the layer may go to the opposite side. | `True` |
| `shift` | `layer_shift` | Whether the layer is moved to stay inside the window less the margin. `shift=None` in `show_layer` follows `flip`, as `flip=False` always pinned the layer. | `True` (`flip` when not given) |

The room on a side is measured to the window edge **less the viewport margin on that side** (above and start:
the anchor's top or left less the margin), so a margin also makes a layer flip before it would have to be pushed
over its anchor. A layer then flips when the preferred side's room is below the layer's size plus
`flip_threshold` and the opposite side has more room than the preferred one. After the flip it is shifted
along both axes to keep the margin; a layer larger than the window less its margins sits at the top or left
margin. Changing the window's value or a layer's places the layers again at the next layout. `offset` is added
before the shift. Point placements (`top_start`, ..., `center`) never flip or shift. Invalid values raise
`ValueError`.

```python
window.set(layer_viewport_margin=8)                     # the UX spec's design choice, set once
window.show_layer(menu, anchor=button)                  # keeps 8 px from every window edge
window.show_layer(tip, anchor=icon, placement="above",
                  flip_threshold=4, align="center")     # centered on the icon, flips with 4 px to spare
menu.set(layer_viewport_margin=(8, 8, 16, 8))           # more room above a bottom bar
```

## Text

On `text` and `text_input` unless noted.

| Property | Value |
| --- | --- |
| `text` | The content. Setting it on a text input puts the caret at the end, and fires no `change` event: that's for edits the user makes |
| `font_family` | A family name — see [`register_font`](../api/python.md#module) |
| `font_weight` | 1–1000 |
| `font_size` | Pixels (also on a terminal) |
| `line_height` | A multiple of the font size, or `None` for the font's own (`text`; and `text_input` since 0.6.11) |
| `fill` | The glyph color, `(r, g, b, a)` or a `Gradient`. (0.6.11) `None` (the default for a node that was never given one) is the scheme's `on_surface`: `#1D1B20` light, `#E6E0E9` dark, resolved at paint time, so a window that switches scheme repaints it. `get("fill")` reads back the color in force (the scheme's, until set). A fill you set is never changed by the scheme |
| `text_align` | `"start"`, `"center"`, or `"end"` (`text` only). In an `rtl` node, text with no strong character (digits, punctuation) is aligned from the right: `"start"` is the right edge |
| `font_style` | `"normal"` or `"italic"` — slanted when the family has no italic face (`text` only) |
| `letter_spacing` | Extra pixels after each character, default `0` (`text`; and `text_input` since 0.6.11) |
| `tab_width` | New (TRE-9), `text` and `text_input`: the columns a tab character fills to, an int 1 to 32, default `8` ([Tab stops](../guide/text.md#tab-stops-new)) |
| `tab_stops` | New, `text` and `text_input`: a list of tab stop positions in logical pixels from the start of the line, strictly ascending, at most 256 numbers above 0 and at most 100000; default `[]`. Past the last stop `tab_width` counts again ([Tab stops](../guide/text.md#tab-stops-new)) |
| `font_features` | OpenType features: a dict `{"tnum": 1, "smcp": True, "liga": 0}` (4-character tag to an int `0`–`65535` or a bool) or a CSS-like string `"tnum, smcp, liga 0, ss01 2"`. Default `None` (the font's own defaults; `{}` and `""` mean the same). Read back as a dict sorted by tag, or `None`. A bad tag or value raises `ValueError` naming it. `text` and `text_input`; also a key of the `spans` and `style_spans` dicts. See [Font features and variations](../guide/text.md#font-features-and-variations) |
| `font_variations` | Variable-font axes: a dict `{"wght": 650, "wdth": 90.5}` (4-character tag to a finite number) or a CSS-like string `"'wght' 650, 'wdth' 90"`. Default `None`. Read back as a dict sorted by tag, or `None`. Only a variable font has axes: on a static one it changes nothing. An explicit `wght` here wins over `font_weight` for a variable font. `text` and `text_input`; also a key of the `spans` and `style_spans` dicts. See [Font features and variations](../guide/text.md#font-features-and-variations) |
| `vertical_align` | (0.6.11) Where the lines sit in the content box when it is taller than they are: `"start"`, `"center"` or `"end"`. `text`: default `"start"` (as before). `text_input`: `None` (default) is `"center"` for a single-line input and `"start"` for a multiline one; text in a 32 px field with padding 4 no longer sits high. Text taller than the box starts at the top. The caret, selection rectangles, `caret_rect()`, `text_rects()`, the IME's area and a click's caret position all follow the offset. Example: `field.set(vertical_align="start")` for the old look |
| `wrap` | `"word"` wraps within the node's width; `"none"` keeps each paragraph on one line. On a text input (0.6.6) it is for a multiline one: see [Text input](#text-input) |
| `max_lines` | The most lines shown, or `None` (`text` only) |
| `overflow` | `"clip"` cuts text past the box or the line limit; `"ellipsis"` ends each cut line with "…". On a text input (0.6.6) it is for a single-line one, and takes `"scroll"` too: see [Text input](#text-input) |
| `spans` | (0.5.4) `[(start, end, style), ...]`: UTF-8 byte ranges styled with a dict of `color`, `weight`, `italic`, `underline`, `underline_style` (`"solid"` default, `"wavy"`, `"dotted"`, `"dashed"`, `"double"`; on its own it turns the underline on, `underline=False` wins), `underline_color` (RGBA, default the glyph color), `strikethrough`, `font_size`, `font_family`, `link`, `font_features`, `font_variations` (`text` only; later spans win where they overlap) |
| `selectable` | (0.5.4) `True` lets a press and drag select the text and Copy take it (`text` only; default `False`) |
| `selection_fill` | (0.6.12 on `text`; a `text_input` had it from 0.5.6) The highlight behind selected text, `(r, g, b, a)`. Default `None`: the scheme's `primary` at 30% alpha while the text has no `fill` of its own, else the text color at 30% (the UX note "Text Selection": `primary` at 30%). Example: `label.set(selection_fill=(103, 80, 164, 77))` |
| `selection_foreground` | (0.6.12) The color of the glyphs inside the selection, `(r, g, b, a)`. Default `None`: each glyph keeps its own color (the UX note "Text Selection": selected text keeps its own color). A glyph is selected when its middle is inside the highlight; underline and strikethrough of a span keep the span's color. Example: `field.set(selection_foreground=(255, 255, 255, 255))` |
| `selection_radius` | (0.6.12) The corner radius of the highlight in pixels, a number from `0`. Default `0`: square, as before (the UX note "Text Selection" gives `shape.none`). One rectangle per selected line, each rounded on its own and never by more than half its shorter side. Example: `label.set(selection_radius=4)` |
| `fill` | The glyph color (animatable) |

A text node with no `width` or `height` is the size of its text (0.6.2, #263; `"auto"`
and `"fit-content"` mean the same). To size it by hand, give it a number; or use
[`window.measure_text`](window.md#measure_text), which lays text out exactly as
a text node with the same properties paints it, with no extra pixels:

```python
style = dict(font_size=14, max_lines=1, overflow="ellipsis")
width, height = window.measure_text("A long list item title", max_width=180, **style)
title = window.create("text", text="A long list item title", width=180, height=height, **style)
```

A text node's explicit `width`, `min_width` and `max_width` are laid out rounded
**up** to a whole pixel (0.5.3), so a width from `measure_text` always fits its
text; `get` reads back the value you set and `layout_width` the rounded one.

**`padding`** makes a content box, and a node's own content draws inside it
(0.5.1): a text node's text, a text input's text and caret, a terminal's cells,
an image (fitted into it), a path (its view box fitted into it), and a canvas
(whose painter coordinates start at the padding). The node's `width` and
`height` include the padding, as for a box, and text wraps in what's left. The
node's own background, border and rounded corners stay on its whole box, and
its children are laid out inside the padding, as before. Pointer events' `x`
and `y` stay relative to the node's own corner, so subtract the padding to
match a canvas's painter coordinates. Clicks and hit tests land on what is
painted.

## Text input

| Property | Value |
| --- | --- |
| `multiline` | `True` for several lines |
| `edit(edits, selection=None, group="new")` | Edits a text input's text by ranges, atomically: `edits` is one `(start, end, text)` or a list of them (UTF-8 byte offsets into the current text), one edit and one undo step. Raises `ValueError`, changing nothing, for a bad offset, overlapping edits, a bad `selection`, a `read_only` input or a result past `max_length`. See [Editing by range](../guide/text.md#editing-by-range-from-code) |
| `history`, `undo()`, `redo()`, `can_undo`, `can_redo`, `clear_history()` | `history=True` gives the input an undo and redo history of the engine's own edits (default `False`: nothing is recorded and Ctrl+Z is not bound, so an app that handles it keeps doing so). Ctrl+Z undoes, Ctrl+Shift+Z and Ctrl+Y redo; `node.undo()` and `node.redo()` do the same from Python and return whether anything changed. `can_undo`/`can_redo` are read with `get` (`False` with `history` off); `clear_history()` empties both stacks. `set(text=...)` with a different text clears the history (a new document; the same text again keeps it) and `set(history=False)` drops it. The selection comes back as it was before the undone edit (after it, for a redo). Folds and spans move with undo and redo as with any edit. See [Undo and redo](../guide/text.md#undo-and-redo) |
| `overwrite` | (0.6.7) `True` for overwrite mode: a typed character replaces the one after the caret. The Insert key toggles it and fires `overwrite_change`. Default `False`. See [Keys, rows and clicks](../guide/text.md#keys-rows-and-clicks-in-a-text-input-067) |
| `wrap` | (0.6.6) multiline: `"word"` breaks lines at the width, `"none"` keeps each whole and scrolls sideways, `None` (default) is as before: no wrap, and a monospace scroll. Means nothing to a single-line input |
| `overflow` | (0.6.6) single-line: `"scroll"` keeps the caret in view, `"ellipsis"` cuts a long line with "…" until the input is focused, `"clip"` cuts it at the box edge; any of them makes it one line. `None` (default) is as before: the line wraps by word. Means nothing to a multiline input. See [Long lines](../guide/text.md#long-lines-in-a-text-input-066) |
| `selection` | `(start, end)` byte offsets; `start == end` is a caret. Given with `text`, it selects in the new text |
| `show_whitespace` | Draws spaces and tabs as visible marks |
| `syntax_spans` | A list of `(start, end, color)` byte ranges. The engine moves this range itself when it edits the text (typing, Enter, Delete, cut, paste, an IME commit), so it stays on the same text until the app re-sets it after re-tokenizing; see [A code editor from a text input](../guide/text.md#a-code-editor-from-a-text-input). |
| `folded_ranges` | A list of `(start, end)` byte ranges drawn as an ellipsis. The engine moves this range itself when it edits the text (typing, Enter, Delete, cut, paste, an IME commit), so it stays on the same text until the app re-sets it after re-tokenizing; see [A code editor from a text input](../guide/text.md#a-code-editor-from-a-text-input). |
| `style_spans` | (0.6.17) a list of `(start, end, style)` byte ranges, `style` a dict with any of `color` (RGBA), `weight` (100 to 900), `italic`, `underline`, `underline_style`, `underline_color`, `strikethrough` (the two underline keys as in `spans`), `font_size` (pixels, above 0) and `font_family` (a family name; both as in `spans`, for a heading or a code word inside prose; a larger size makes its row taller) and `link` (a `str`: a Ctrl+click on it in an editable input, a plain click in a `read_only` one, fires `link` with it as `href`; it adds no styling). Default `[]`. Shaped in the same layout as the text, so a bold range's wider letters move the caret, the selection, clicks and the IME area with them. Composed with `syntax_spans`: where both color a byte, the `style_spans` color wins; for overlapping `style_spans`, the later one wins. `underline=False` and `strikethrough=False` are the same as leaving the key out (and are not read back). A range outside the text or inside a character is skipped when painting; a malformed list raises `TypeError`/`ValueError` and changes nothing. Offsets are remapped through `show_whitespace` and folds as `syntax_spans` are. Not drawn on a single-line `overflow="ellipsis"` input that is cut and unfocused. While an IME composition is in progress it goes in at the caret: a range that starts exactly at the caret starts after the composition (which it does not style), one that spans the caret styles it. The engine moves these ranges when it edits the text, as for `syntax_spans` |
| `current_line_fill` | (0.6.17) a color, or `None` (default: nothing drawn). While the input is **focused**, fills the whole logical line the caret is on -- every visual row of a wrapped line, the full width of the input -- behind the selection and the text, clipped to the box and its rounded corners, following scroll and folds |
| `line_fills` | (0.6.17) a list of `(line, color)`, `line` a 0-based logical line (as `line_rect` counts them). Default `[]`. Each named line is filled like `current_line_fill`, focused or not, under it; a line the text does not have, or a fold hides, is skipped |
| `fold_marker`, `fold_marker_color` | (0.6.17) what a folded range shows in place of its text, a non-empty one-line `str` (default `None`: "⋯"), and its color (default `None`: the text's; it wins over `syntax_spans` and `style_spans`). Caret, clicks and line metrics count the marker's own width |
| `inline_nodes` | (new) a list of `(offset, image, width, height, alt)` entries, one for each image in the text. `offset` is the byte offset of a U+FFFC (object replacement) character of the content; `image` is `(rgba, pixel_width, pixel_height)`, straight-alpha RGBA8 as for an `image` node, at least 1x1; `width` and `height` are the box in logical pixels, finite and above 0; `alt` is the `str` that stands for the image. Default `[]`. Entries are sorted by offset, one for each offset, and every offset is checked against the text (the `text` given in the same call, else the current one): a bad list raises `ValueError` and changes nothing. An edit moves the entries with their characters and drops one whose character it removes; the engine keeps no dropped entry, so after `undo` the app sets `inline_nodes` again. A different `text` keeps only the entries that still stand on a U+FFFC. Each entry is laid out as a box of its size among the text, the image's bottom on the baseline, behaving like a word: the row grows to hold it (with a quarter of the font size under it for descenders), it wraps whole, and in an input that wraps a box wider than the line is scaled to it, keeping its shape. A caret or a click goes to either side of it (`offset_at` gives the nearer). A single-line `overflow="ellipsis"` input with entries is cut without the ellipsis. The image is painted in the box, stretched to it, over the selection highlight and at the node's `opacity`, and is cut to the input's box and by the scrolling containers round it. An image more than 8192 pixels on a side is not drawn. A change of `inline_nodes` repaints the whole input. Copy and cut give the selected text with each image's character replaced by its `alt`; paste into a text input drops every U+FFFC. A screen reader gets an `image` child named by `alt`, where the image is painted. In right-to-left text, an entry whose character starts the text is placed at the left end of its line, not the right. A U+FFFC without an entry is ordinary text |
| `line_count`, `text_scroll`, `first_visible_line`, `last_visible_line` | (0.6.17) Read with `get`, read only (an `obscured` input shows every character, line feeds too, as a bullet, so it has no lines to measure: `line_rect` is `None` for every line, no fill is drawn, and both visible lines are 0): the number of logical lines (one more than the line feeds, so `"a\n"` has 2; an empty text has 1); `(x, y)`, how far the text is scrolled right and down, in pixels (positive is scrolled); and the first and last logical lines whose block shows in the content box (0 and 0 for an empty text; a line cut by the box counts, and lines a fold hides are skipped; with a box showing no line, both are the line nearest the top) |
| `scrollbar_show` and the other `scrollbar_*` | (0.6.13) A multiline input's own scrollbar. **Off by default:** `scrollbar_show` is `"never"`; `"overflow"` shows it while the text is taller (or, with no word wrap, wider) than the box, `"always"` and `"auto_hide"` as for a scroll view. It is the scroll view's spec bar (8 px thumb, 12 px hit strip, 2 px margin, 32 px minimum, 70/80/100 % opacity, page lane click), over the shaped text and the padding as content: a drag, a lane click, the arrows (`scrollbar_arrows`) and the page repeat move the input's own scroll, the caret-follow moves the thumb, and the caret and the text selection are untouched by a press on the bar. **A vertical bar** always; **a horizontal one** too when the lines are not wrapped (`wrap` other than `"word"`). The bar draws over the input's edge and reserves no space: pad the input on that side if the text must not run under it. Taken: every `scrollbar_*` except `_gutter` and `_gutter_reserve`, and `wheel_notch`, `page_fraction`, `page_repeat_delay_ms`, `page_repeat_ms`; not the key, smooth-scroll, snap, fling and edge ones (`ValueError`). The keys stay the caret's. **The wheel** scrolls the input while its bar is on (the notch is `wheel_notch`), passes on at the ends; with the bar off it is not the input's, as before. A single-line input takes and keeps the properties and shows no bar, so the order `multiline` and the bar are set in does not matter. With the bar on, the scroll follows the caret by the shaped text even without a `wrap`, so the thumb and the range are exact (see [Long lines](../guide/text.md#long-lines-in-a-text-input-066)). Example: `note.set(scrollbar_show="overflow", padding_right=12)` |

Plus the colors on [Paint, Paths, and Animation](paint.md#text-inputs-scroll-views-and-terminals). (0.6.11) A
text input's `fill` is its text color, and until it is set the window's
[color scheme](../guide/painting.md#color-scheme-0611) decides it, with the placeholder, caret and selection:
`on_surface`, `on_surface_variant` and `primary`. `set(fill=None)` gives a set fill back to the
scheme.

## Secret input

`window.create("secret_input", ...)`: a password field the engine edits itself (see [Locking the session](../guide/session-lock.md#the-password-field-secret_input)). It shows one `bullet` per typed character and takes characters only from a session-lock surface's keyboard (or `Window.simulate("secret_char", text=...)`). It has no text: `get("text")`, `get("value")` and every property that selects, sets or remembers text raise `ValueError`.

| Property | Meaning |
| --- | --- |
| `length` | Read only: the characters typed |
| `bullet` | The one character painted for each (default a bullet) |
| `submit_sink` | A socket's number; on Enter the engine writes `u32 length (LE)` and the bytes to a duplicate of it and wipes the field; `None` disarms; `get` says whether one is armed |
| `placeholder`, `disabled`, the font, caret and layout properties | As for a `text_input`; setting `disabled` wipes the field, and a disabled field ignores input |

`node.clear()` wipes the password. Events `input` and `submit` carry `e.length`; there is no `change`.

## Image

| Property | Value |
| --- | --- |
| `rgba`, `pixel_width`, `pixel_height` | Straight-alpha RGBA8 pixels and their size — always set together |
| `fit` | `"fill"`, `"contain"`, or `"cover"` |
| `image_sampling` | (0.6.12) how pixels are sampled when the image is scaled: `"linear"` (bilinear, the default, as every image was drawn), `"nearest"` (hard pixel edges, for pixel art) or `"cubic"` (bicubic, sharper when scaling down). `None` is `"linear"`. Image nodes only; an svg's embedded images and shader textures stay linear |

## Canvas

| Property | Value |
| --- | --- |
| `draw` | `draw(painter)`, called when the canvas is created, when `draw` is set, and on `node.redraw()` |

## Scroll view

| Property | Value |
| --- | --- |
| `orientation` | `"vertical"` (default), `"horizontal"` or (0.6.11) `"both"`. A `"vertical"` or `"horizontal"` view scrolls along one axis; `scroll_offset` on a vertical view is its vertical offset, and a sideways strip needs `orientation="horizontal"` (chosen on the scroll view, not by its content's `flex_direction`). A `"both"` view scrolls along both and has the scrollbar of the Tesserae UX spec "Scrollbar and Scroll Container" (see [Scrollbar](#scrollbar-and-scroll-feel-0611)); its `scroll_offset` stays the vertical offset |
| `scroll_snap` | (0.5.6) `"none"` (default), `"start"`, `"center"` or `"end"`: when the user stops scrolling, the view settles on the item nearest that alignment. See [Scrolling](../guide/nodes-and-layout.md#scrolling) |
| `scroll_offset` | Pixels scrolled; on a scroll view or (0.5.6) a virtual list; any other node raises `ValueError` (animatable, so a carousel can ease to a snap point). `set` and `animate` clamp it to the view's range at once — past the end reads back as the end (0.4.3); an offset given to `create`, before the content is attached, is clamped at the first layout. On a `"both"` view it is the vertical offset |
| `scroll_offset_x` | (0.6.11) Pixels scrolled to the right, on a scroll view; settable, readable and animatable like `scroll_offset`, and clamped the same way. Only a `"both"` view has a horizontal range: on a `"vertical"` or `"horizontal"` view it is always `0` (a horizontal view's offset is `scroll_offset`) |

### Scrollbar and scroll feel (0.6.11)

Every aspect of a scrollbar, and of how a scroll view feels, is a property of a `scroll_view` **and** of a
`virtual_list`: one implementation of the geometry, hit-testing, hover, drag and fade serves both (a list's bar used
to be fixed). The tree draws what you set; nothing is a callback. Each takes a value of the type below, or `None` for
the default, and `get` reads the value in force (a color or a side reads what was set, `None`: the default). Set one on
a node, or on a family of nodes from your own defaults table: every property is per node.

The defaults are the Tesserae UX note "Scrollbar and Scroll Container" for a `"both"` view. A `"vertical"` or
`"horizontal"` view and a virtual list keep the scrollbar they had before (the *one axis / list* column) so nothing
changes for them unless you set a property. A durations column is milliseconds; a number of pixels is a layout pixel.

**Measures and colors**

| Property | Type | Default, `"both"` | Default, one axis / list | Meaning, example |
| --- | --- | --- | --- | --- |
| `scrollbar_fill` | color `(r, g, b, a)` | `#CAC4D0` opaque (the role `on_surface_variant`) | `#CAC4D0` at 55% | The thumb's color; its own alpha is multiplied by the opacity below. `scrollbar_fill=(202, 196, 208, 255)` |
| `scrollbar_fill_hover` | color | = `scrollbar_fill` | = `scrollbar_fill` | The color with the pointer in the hit area (fades from the rest color). `scrollbar_fill_hover=(255, 255, 255, 255)` |
| `scrollbar_fill_drag` | color | = `scrollbar_fill` | = `scrollbar_fill` | The color while the thumb is dragged. `scrollbar_fill_drag=(103, 80, 164, 255)` |
| `scrollbar_width` | px, ≥ 0 | 8 | 4 | The thumb's thickness, across its axis. `scrollbar_width=6` |
| `scrollbar_radius` | px, ≥ 0 | 4 (a pill, the thickness ÷ 2) | 2 | The thumb's and the track's corner radius. `scrollbar_radius=0` is square |
| `scrollbar_hit_width` | px, ≥ 0 | 12 | the thickness plus 12 | The pointer strip across the axis, centered on the thumb: a press in it grabs the thumb, one along the lane outside the thumb is a lane click. `scrollbar_hit_width=24` |
| `scrollbar_margin` | px, ≥ 0 | 2 | 2 | Between the thumb and the view's edge, and the thumb's end and the lane's end. `scrollbar_margin=4` |
| `scrollbar_min_length` | px, ≥ 0 | 32 | 32 | The shortest the thumb gets along its axis. `scrollbar_min_length=24` |
| `scrollbar_corner` | px, ≥ 0 | 12 | 0 | How far each lane stops short of the end where the other axis has a bar, so the bars never meet. `scrollbar_corner=0` |
| `scrollbar_opacity` | 0 to 1 | 0.70 | 1.0 | The thumb's opacity at rest. `scrollbar_opacity=0.5` |
| `scrollbar_opacity_hover` | 0 to 1 | 0.80 | = rest | …with the pointer in the hit area. `scrollbar_opacity_hover=0.9` |
| `scrollbar_opacity_drag` | 0 to 1 | 1.0 | = rest | …while dragged. `scrollbar_opacity_drag=1.0` |
| `scrollbar_track_fill` | color | `None`: no track (the spec is track-less) | `None` | A track behind the thumb, as long as the lane and as thick as the thumb. `scrollbar_track_fill=(231, 224, 236, 255)` |
| `scrollbar_track_opacity` | 0 to 1 | 1.0 | 1.0 | Multiplies the track fill's alpha; nothing is painted until `scrollbar_track_fill` is set. `scrollbar_track_opacity=0.4` |

**Where, and when it shows**

| Property | Type | Default | Meaning, example |
| --- | --- | --- | --- |
| `scrollbar_side_v` | `"end"`, `"start"`, `"left"`, `"right"` | `"end"` | The edge of the vertical bar. `"end"` and `"start"` follow the node's resolved `direction`: `"end"` is the right edge and `"start"` the left in `"ltr"`, and the other way round in `"rtl"`; `"left"` and `"right"` never flip. `scrollbar_side_v="start"` |
| `scrollbar_side_h` | `"end"`, `"start"`, `"bottom"`, `"top"` | `"end"` | The edge of the horizontal bar: `"end"` and `"bottom"` are the bottom, `"start"` and `"top"` the top. `scrollbar_side_h="top"` |
| `scrollbar_show` | `"overflow"`, `"always"`, `"auto_hide"`, `"never"` | `"overflow"` | `"overflow"`: whenever the axis overflows (today's behavior). `"always"`: also without overflow, then a thumb as long as the lane (nothing to drag; no gutter is reserved). `"auto_hide"`: when it overflows, fading out `scrollbar_hide_delay_ms` after the last scroll, hover or drag, and back in on the next; the faded bar still takes the pointer, so hovering its edge shows it. `"never"`: no bar and no gutter; the view still scrolls. `scrollbar_show="auto_hide"` |
| `scrollbar_hide_delay_ms` | ms, 0 to an hour | 1000 | How long `"auto_hide"` waits. `scrollbar_hide_delay_ms=1500` |
| `scrollbar_fade_in_ms` | ms | 100 | The duration of a fade toward more emphasis or visibility (hover, drag, `"auto_hide"` showing). Replaces the engine's fixed 100 ms. `scrollbar_fade_in_ms=150` |
| `scrollbar_fade_out_ms` | ms | 100 | …toward less (leaving the hit area, `"auto_hide"` hiding). `scrollbar_fade_out_ms=300` |
| `scrollbar_hover_delay_ms` | ms | 0 | How long the pointer stays in the hit area before the hover emphasis starts. `scrollbar_hover_delay_ms=200` |
| `scrollbar_fade_easing` | preset name or `(x1, y1, x2, y2)` | `"standard"` | The curve of those fades. A [preset name](../guide/animation.md#easing) (`linear`, `standard`, `standard_decelerate`, `standard_accelerate`, `emphasized`, `emphasized_decelerate`, `emphasized_accelerate`, `ease`, `ease_in`, `ease_out`, `ease_in_out`) or a bezier `(x1, y1, x2, y2)` with `x1` and `x2` from 0 to 1 (CSS `cubic-bezier`); the same forms `animate` takes, minus the springs. `scrollbar_fade_easing="ease_out"` |
| `scrollbar_gutter` | px, ≥ 0 | 12 (`"both"`), 0 | The room an overflowing axis reserves at its bar's edge ([how](../guide/nodes-and-layout.md#two-axes-0611)). `scrollbar_gutter=16` |
| `scrollbar_gutter_reserve` | bool | `True` | `False`: no room is reserved and the thumb overlays the content. `scrollbar_gutter_reserve=False` |

**Buttons and lane clicks**

| Property | Type | Default | Meaning, example |
| --- | --- | --- | --- |
| `scrollbar_arrows` | `"none"`, `"both"` | `"none"` | `"both"`: a square arrow button, as thick as the thumb, at each end of the lane (the lane and so the thumb get 2 × thickness shorter). A press scrolls `scrollbar_arrow_step` and repeats while held (`page_repeat_delay_ms`, `page_repeat_ms`). The arrows are minimal: a triangle in the thumb's color, with no background, hover state or disabled look. `scrollbar_arrows="both"` |
| `scrollbar_arrow_step` | px, ≥ 0 | 40 | What one arrow press scrolls. `scrollbar_arrow_step=20` |
| `scrollbar_lane_click` | `"page"`, `"jump"`, `"none"` | `"page"` (`"both"`), `"none"` (one axis, list: a press beside the thumb has always gone to the content) | What a press on the lane beside the thumb does. `"page"`: one page (`page_fraction` of the viewport) toward it, repeating while held until the thumb reaches the press. `"jump"`: the thumb's middle goes to the press and the press goes on as a drag. `"none"`: nothing. `scrollbar_lane_click="jump"` |

**Scroll feel** (the wheel, the keys and the page; scroll views and virtual lists)

| Property | Type | Default | Meaning, example |
| --- | --- | --- | --- |
| `wheel_notch` | px, ≥ 0 | 40 | What one notch of a wheel that reports lines scrolls (pixel deltas, a trackpad or a touch pan, are taken as they come). `wheel_notch=60` |
| `key_line` | px, ≥ 0 | 40 | What an arrow key scrolls. `key_line=24` |
| `page_fraction` | 0.01 to 1 | 0.9 (a `"vertical"` or `"horizontal"` view keeps a whole viewport, 1.0) | The share of the viewport Page Up/Down and a lane click scroll. `page_fraction=0.75` |
| `scroll_smooth_ms` | ms | 0 (the spec: keys and wheel jump) | When above 0 the wheel and the keys ease over this long; a second notch goes on from where the first was heading. A drag, a lane or arrow press and `scroll_offset=` stay direct. `scroll_smooth_ms=150` |
| `scroll_easing` | preset name or bezier | `"standard"` | The curve of a smooth scroll. `scroll_easing="ease_out"` |
| `page_repeat_delay_ms` | ms | 400 | How long a held lane or arrow press waits before it repeats. `page_repeat_delay_ms=300` |
| `page_repeat_ms` | ms, 1 to an hour | 100 | The interval of the repeat. `page_repeat_ms=50` |

**Scroll snap and fling** (0.6.11; the engine's own timings, until now constants; scroll views and virtual lists)

| Property | Type | Default | Meaning, example |
| --- | --- | --- | --- |
| `scroll_snap_settle_ms` | ms, 0 to an hour | 120 | How long a view with `scroll_snap` waits after its last input (wheel, key, finger, fling) before it settles on a snap point. `scroll_snap_settle_ms=250` |
| `scroll_snap_duration_ms` | ms, 0 to an hour | 200 | How long the settling takes; 0 while reduced motion is on, whatever this says. `scroll_snap_duration_ms=300` |
| `scroll_snap_easing` | preset name or bezier | `"standard"` (0.2, 0, 0, 1) | The curve of the settle. `scroll_snap_easing="emphasized_decelerate"` |
| `fling_tau_ms` | ms, 1 to an hour | 350 | How quickly a touch flick slows: the time constant of its exponential decay (the speed is `v0 · e^(-t/τ)`). Larger coasts further and longer: the distance is about `v0 · τ`. `fling_tau_ms=700` |
| `fling_stop_speed` | px/s, 0.1 to 1 000 000 | 30 | The coast ends when its speed has fallen to this. A flick no faster than this does not coast. `fling_stop_speed=60` |
| `fling_min_speed` | px/s, 0 to 1 000 000 | 150 | A flick slower than this does not coast at all (the finger lifted too slowly). `fling_min_speed=400` |
| `edge_scroll` | bool | `False` | (0.6.12) Opt in to edge auto-scroll: while a gesture is held (a captured pointer, a scrollbar thumb drag, a [dock drag](../guide/docking.md)), a pointer within `edge_scroll_band` of this view's edge, or past it, scrolls it toward that edge. Stops the frame after the pointer leaves the band or the gesture ends (release, Escape, capture lost). `edge_scroll=True` |
| `edge_scroll_band` | dp, 0 or more | 24 | How far in from the edge the scrolling starts. `edge_scroll_band=40` |
| `edge_scroll_speed` | `(inner, edge)`, dp per frame at 60 Hz, each 0 to 1 000 000 | `(8, 32)` | The step at the band's inner edge and at the edge, rising linearly between; past the edge it is the edge's. Scaled by the frame's time (at most 0.1 s), so 120 Hz takes half steps. `edge_scroll_speed=(4, 48)` |

**Edge auto-scroll (0.6.12, UXREQ-007).** `edge_scroll`, `edge_scroll_band` and `edge_scroll_speed` work on a
`scroll_view` (both axes of a `both` view) and a `virtual_list`, and run in the engine's tick: no Python runs per frame.
The views tried are the ancestors of the node that holds the pointer capture (or was pressed), then of the node under
the pointer, innermost first; the first that can move wins. A thumb drag leaves its own view alone. After each step
hover (`pointer_enter`/`pointer_leave`) and the dock target are read again at the pointer, which has not moved; no
`pointer_move` is sent. The pointer leaving the window keeps scrolling at its last position until the gesture ends.

```python
# A design system's scrollbar: a thin pill that shows on hover or scroll, with arrows and a track.
view.set(scrollbar_width=6, scrollbar_show="auto_hide", scrollbar_fade_out_ms=250,
         scrollbar_track_fill=(231, 224, 236, 255), scrollbar_track_opacity=0.5,
         scrollbar_arrows="both", scrollbar_side_v="start", scroll_smooth_ms=120)
```

**Reduced motion.** `Window.set(reduced_motion=True)` (`None`, the default, follows the OS, the value
`window.get("reduced_motion")` and the `reduced_motion` event report) makes the fades, `scroll_smooth_ms` and the
scroll snap settle (`scroll_snap_duration_ms`) take no time. Any one scroller can still be given its own durations of `0`.
A touch fling is not changed by it: it is the finger's own momentum, not a transition, and carries on at the
speed the finger left it; set `fling_min_speed` very high (or listen to `reduced_motion` and set it) to end flings.

## Virtual list

```python
def row(index):
    return window.create("text", text=items[index])

rows = window.create("virtual_list", item_count=len(items), item_extent=32,
                     materialize=row, width=320, height=400)
```

| Property | Value |
| --- | --- |
| `item_count` | How many rows |
| `item_extent` | Every row's height, or `None` once `size_hint` is set |
| `size_hint` | `size_hint(index)` → that row's height, for rows of different heights |
| `materialize` | `materialize(index)` → a node this window made, for that row |
| `selection_mode` | (0.6.12) `"none"` (default: the engine chooses nothing and handles no selection input), `"single"` or `"multiple"` |
| `selection` | (0.6.12) The chosen rows' keys (a row's key is its index), ascending. Set: replaces the whole set; `ValueError` for a key outside `0..item_count`, an unselectable key, more than one key in a `"single"` list, or a key in a `"none"` list. `None` or `[]` chooses nothing |
| `selection_anchor` | (0.6.12) Read only: the row a range starts from, or `None` |
| `select_all_key` | (0.6.12) `True` lets Ctrl+A choose every selectable row while focus is in a `"multiple"` list and not in a text input. Default `False` |
| `select_on_focus` | (0.6.12) `True` makes Up, Down, Home, End, Page Up and Page Down also choose the row focus lands on. Default `False` |
| `unselectable_keys` | (0.6.12) Keys that no click, key, range or Ctrl+A chooses and that focus never lands on by a key; a list of keys, default `[]`. (0.6.13) Tab and a click do not focus such a row either |
| `selection_announce`, `selection_announce_ms` | (0.6.13) A text with `{count}` in it, or `None` (default: no announcement), and a delay in milliseconds, 0 to a minute (300). Not for changes made from code (`selection=`, ...): only clicks and keys are announced. See [Selecting children](#selecting-the-children-of-a-box-container-or-scroll-view-0613) |

Tesserae Engine keeps exactly the rows the viewport shows built: whenever layout runs —
each frame, `window.advance`, `window.simulate`, and any `layout_*` read — it
calls `materialize` for each newly visible row, gives the row the list's width
and its own height, and detaches rows scrolled away. A detached row is freed
unless you keep a handle to it to reuse. Changing `item_count`, `item_extent`,
`size_hint`, or `materialize` rebuilds every row.

A virtual list scrolls by wheel, thumb drag and (0.6.11) keys: Up and Down by 40
pixels, Page Up and Page Down by the viewport less 10 percent, Home and End to the
ends (the [keyboard scrolling](../guide/nodes-and-layout.md#keyboard-scrolling)
rules apply). `node.scroll_to_index(index, align="nearest")` scrolls to a row by
index, built or not; `scroll_into_view()` and focus reveal a built row by the least
distance; `scroll` fires for every change. A row holding focus is kept built when it
scrolls out of the window.

(0.6.12) A list with a `selection_mode` chooses its own rows by click and key and fires `selection_change`; the stored set
is ranges, so any range or select-all builds no row. The rules (Shift, Ctrl, the anchor, the drag rule and the keys) are in
[Selecting rows of a virtual list](../guide/nodes-and-layout.md#selecting-rows-of-a-virtual-list).

(0.6.11) A virtual list takes every [scrollbar and scroll-feel property](#scrollbar-and-scroll-feel-0611) a scroll
view does (`scrollbar_*`, `wheel_notch`, `key_line`, `page_fraction`, `scroll_smooth_ms`, `scroll_easing`,
`page_repeat_*`, `fling_*`; `scroll_snap_*` are accepted and read back but do nothing there, a list has no snap), and draws, hit-tests, hovers, drags and fades its bar with the same code. A list that sets none keeps
the bar it had (4 px, 2 px radius, no hover or drag emphasis, no lane click); the keys and the page (nine tenths of the
viewport) are the spec's.

### Selecting the children of a box, container or scroll view (0.6.13)

A `box`, `container` or `scroll_view` takes the properties of the list above with its children as the items
(`selection_mode` default `"none"`: nothing changes). A scroll view has one child, its content, so a scroll view's items
are the children of that content. A child's index among them is its key.

| Property | Value |
| --- | --- |
| `selection_mode`, `select_all_key`, `select_on_focus` | As on a virtual list |
| `selection` | The chosen child **nodes**, in order. Set: replaces the whole set; `ValueError` for a node that is not an item, one that cannot be chosen (`item_selectable` is `False`, or it is not `visible`), a node of another window, more than one in a `"single"` container, or any in a `"none"` one. `None` or `[]` chooses nothing |
| `selection_anchor` | Read only: the child node a range starts from, or `None` |
| `item_selectable` | On each child: `False` and no click, key, range, Ctrl+A or Tab chooses or focuses it; Up, Down, Home, End and the Page keys pass over it. A child that is not `visible` cannot be chosen either. Default `True` |
| `selection_announce`, `selection_announce_ms` | As on a virtual list |
| `unselectable_keys` | Not on a container: `ValueError` (mark the items with `item_selectable`) |

The clicks and keys are those of [Selecting rows of a virtual list](../guide/nodes-and-layout.md#selecting-rows-of-a-virtual-list).
A change of a child's `item_selectable` or `visible`, or the removal of a child, is read before the next input and each frame;
a chosen child that can no longer be chosen leaves the set and `selection_change` fires (source `"api"`). The engine keeps the
choice **by index only**: if the children are reordered or one is inserted, the same indices stay chosen, so set `selection`
again from the data. `selection_change` carries `event.selection` and `event.anchor` as child nodes (`event.ranges` stay
indices). The items say `selected` to assistive technology as the set says, and a `"multiple"` container is multiselectable
([Accessibility](../guide/accessibility.md#selection-0613)). Nothing is drawn: the framework styles the chosen children.

## Reordering rows (0.6.18)

A `box`, `container` or `scroll_view` whose rows the pointer and the keyboard can move. A scroll view has one child, its
content, so its rows are the children of that content (as for a selection). The engine never changes the tree: it says
where a row goes with `reorder_start`, `reorder` and `reorder_cancel` on the list, and the app moves its own rows. Not for
a `virtual_list`, and not by touch (a finger pans the list instead).

| Property | On | Value |
| --- | --- | --- |
| `reorderable` | the list | `bool`, default `False`: nothing here is looked at, and a tree with no reorderable node pays one test per press and key |
| `reorder_axis` | the list | `"auto"` (default: the flex direction of the rows' parent; a scroll view that scrolls sideways is horizontal), `"vertical"` or `"horizontal"`. A horizontal row may wrap: the gap is looked for in the line nearest the pointer |
| `reorder_items` | the list | `"all"` (default, `None` too) or `"marked"`: only the children with `reorder_row=True` are rows, the others (an indicator, a text field) stay out |
| `reorder_row` | a child | `bool`, default `False`; counts when the list's `reorder_items` is `"marked"` |
| `reorder_exempt` | a row | `bool`, default `False`: a press on it starts no drag (it has a drag of its own, `start_drag`); Alt plus an arrow still moves it |
| `reorder_handle` | a node in a row | `bool`, default `False`: once any node inside a row has it, only a press on such a node starts that row's drag |
| `reorder_line_color` | the list | color `(r, g, b, a)` or `None` (default: the scheme's `primary`): the drop line drawn at the gap a release would use |
| `reorder_line_thickness` | the list | number above 0 up to 100, default `2` (dp) |
| `reorder_ghost` | the list | `bool`, default `True`: a copy of the dragged row follows the pointer, above the tree, not hit-testable and not in the accessibility tree |
| `reorder_ghost_opacity` | the list | number `0`..`1`, default `0.92` |
| `reorder_announce` | the list | string, default `"Moved to position {position} of {count}"` (`{position}` from 1): spoken politely when a row moves, by the pointer or the keyboard; `""` says nothing; a string of your own translates it. See [Announcing the move](../guide/nodes-and-layout.md#announcing-the-move) |
| `dragged_layer`, `dragged_layer_ms`, `dragged_layer_easing` | the row | the [state layer](#state-layers-0611) of the row being dragged |

The line is hidden when a drop would leave the row where it is and when the pointer is outside the drop zone; the view
around the list scrolls while the pointer is within 24 dp of its edge (up to 16 dp per 16 ms). Both are described in
[What shows while a row is dragged](../guide/nodes-and-layout.md#what-shows-while-a-row-is-dragged) and
[Scrolling near the edge](../guide/nodes-and-layout.md#scrolling-near-the-edge).

A list property on a node that is not a box, container or scroll view raises `ValueError`, on `set` and on `get`; the
three row properties are on every node. See [Reordering rows](../guide/nodes-and-layout.md#reordering-rows) for the
behavior, the numbers and the events ([events](events.md)).

## Terminal

| Property | Value |
| --- | --- |
| `cols`, `rows` | The grid size, 1–1000 each; the terminal's box follows its grid and font |
| `selection` | `(start_row, start_col, end_row, end_col)`, or `None` |
| `shell`, `scrollback_lines` | Given to `create` only |
| `escape_chord` | (0.6.11) The chord that leaves a focused terminal without being sent to the shell, moving focus to the next focusable node: a string of `ctrl`/`shift`/`alt`/`meta` and one key joined by `+` (`"ctrl+shift+escape"`, `"ctrl+alt+tab"`; matched exactly), or `None` for none. Default `"ctrl+shift+escape"`. Reads back normalized. Fires `terminal_escape`. A malformed chord raises `ValueError` listing the format. See [Text](../guide/text.md#terminal) |
| `escape_chord_reverse` | (0.6.11) The same, moving focus to the previous focusable node. Default `None` |
| `text` | Read-only: the visible grid, one line per row, trailing blanks trimmed |
| `font_family` | (0.6.12) The monospace family, a non-empty `str`. Default the bundled `"Hack Nerd Font Mono"` (`tess_re.MONOSPACE_FONT_FAMILY`). The box follows the new cell width. Example: `term.set(font_family="JetBrains Mono")` after `register_font` |
| `line_height` | (0.6.12) A multiple of `font_size` for the height of a cell, a positive number, or `None` (default): the font's own line height. The glyphs stay centered in the cell and the box follows. Example: `term.set(line_height=1.3)` |
| `caret_shape` | (0.6.12) `"block"` (default, as it was), `"bar"` or `"underline"`: how the cursor is drawn. Note a text input's default is `"bar"` |
| `caret_width` | (0.6.12) The bar's width or the underline's thickness in pixels, from `0`. Default `1.5`; it means nothing to a block. Example: `term.set(caret_shape="bar", caret_width=2)` |
| `caret_blink` | (0.6.12) Milliseconds between the cursor going off and on, from `0` to an hour, or `None` (default): steady, as it was. A key press or click restarts it so it is solid while you type, and reduced motion keeps it steady (the UX note "Terminal": 530 ms is the spec's blink, and steady with reduced motion). Example: `term.set(caret_blink=530)` |
| `caret_unfocused` | (0.6.12) What a terminal without focus shows of its cursor: `"hidden"` (default, as it was) or `"outline"` (a one-pixel frame of a block, a bar or an underline as when focused; the UX note says "drawn hollow or hidden by the owner"). Example: `term.set(caret_unfocused="outline")` |
| `bold_weight` | (0.6.12) The weight (1 to 1000) of a bold cell's glyphs. Default `700`, as it was |
| `dim_opacity` | (0.6.12) The opacity (0 to 1) of a dim cell's glyphs. Default `0.6`, as it was |
| `underline_offset`, `underline_thickness` | (0.6.12) Where an underline starts, in pixels from the top of its cell, and how thick it is, from `0`. Default `None`: `0.85` of the cell's height and `0.06` of it (at least 1 px), as it was. Example: `term.set(underline_offset=15, underline_thickness=2)` |
| `selection_foreground`, `selection_radius` | (0.6.12) The color of the glyphs inside the selection (`None`, default: each cell's own) and the corner radius in pixels of the selection's rectangles, one per row (`0`, default: square). The highlight's color is `palette["selection"]`; `selection_fill` raises `ValueError` on a terminal |
| `scrollbar_show` and the other `scrollbar_*` | (0.6.12, UXREQ-006) The history scrollbar. **Off by default:** `scrollbar_show` is `"never"`; `"overflow"` shows it while there is history, `"always"` and `"auto_hide"` as for a scroll view. It is the `both` scroll view's bar (the spec's 8 px thumb, 12 px hit strip, 2 px margin, 32 px minimum, 70/80/100 % opacity, page lane click), over the screen and the history as content: a drag, a lane click, the arrows (`scrollbar_arrows`) and the page repeat move the view through the history, in lines, and the wheel still does too. It draws over the grid's right edge (nothing is reserved, so the box is as wide as before). Taken: every `scrollbar_*` except `_gutter`, `_gutter_reserve`, `_corner` and `_side_h` (one bar, no space reserved), and `page_fraction`, `page_repeat_delay_ms`, `page_repeat_ms`. The wheel, key, smooth-scroll, snap and fling properties and those four raise `ValueError` ("does not apply to a terminal"). Example: `term.set(scrollbar_show="overflow")` |

Plus `font_size` and the `palette` on
[Paint, Paths, and Animation](paint.md#text-inputs-scroll-views-and-terminals). (0.6.11) The palette's `foreground`,
`cursor` and `selection` read `None` until set, which is the window's
[color scheme](../guide/painting.md#color-scheme-0611): `on_surface`, `primary` at 50% alpha and `primary` at 30% (the selection).

## Accessibility (0.6.11)

Every node takes these; they change what assistive technology is told, not what is drawn. The full list of
accessibility properties (`role`, `label`, `checked`, ...) is on [Node](node.md#set-get-and-focus), the guide is
[Accessibility](../guide/accessibility.md#sets-mixed-orientation-and-modal-0611).

| Property | Type | Default | Unit | Example |
| --- | --- | --- | --- | --- |
| `set_size` | positive `int` or `None` | `None` (a `virtual_list` says its `item_count`) | items | `listbox.set(set_size=12)` |
| `pos_in_set` | positive `int` or `None` | `None` (a `virtual_list` row says its index plus one) | 1-based place | `item.set(pos_in_set=3)` |
| `active_descendant` | a `Node` of the same window, or `None` | `None` | | `field.set(active_descendant=rows[2])` (0.6.10): the node a screen reader reads as the current item while keyboard focus stays on `field`; see [Active descendant](../guide/accessibility.md#active-descendant) |
| `checked` | `True`, `False`, `"mixed"`, `None` | `None` | | `parent.set(checked="mixed")` |
| `a11y_orientation` | `"horizontal"`, `"vertical"`, `None` | `None` (the platform's default for the role) | | `slider.set(a11y_orientation="horizontal")` |
| `modal` | `bool` | `False` | | `dialog.set(role="dialog", modal=True)` |
| `haspopup` | `"menu"`, `"listbox"`, `"tree"`, `"grid"`, `"dialog"`, `True` (a menu), `False`/`None` | `None` | | `title.set(role="menuitem", haspopup="menu", expanded=False)` (0.6.14: a menu bar title opens a menu) |
| `role` | 45 names (0.6.14: `menubar`, `menuitemcheckbox`, `menuitemradio`; 0.6.11: 18 new: `status`, `spinbutton`, `radiogroup`, `option`, `listbox`, `toolbar`, `navigation`, `complementary`, `region`, `grid`, `row`, `gridcell`, `columnheader`, `rowheader`, `searchbox`, `combobox`, `tooltip`, `scrollbar` | `"none"`-like (unset) | | `box.set(role="status")` |

`status` is a polite live region and `alert` an assertive one unless `live` is set.

`pos_in_set` is the property name. The accessibility entry of [`Window.dump_tree`](../guide/inspector-data.md) calls the same number `position_in_set`.

## Read-only

| Property | Value |
| --- | --- |
| `kind` | The node's kind, by the name `create` takes — `"box"`, `"text"`, `"text_input"`, ... |
| `focused` | Whether the node has keyboard focus |
| `layer_placement` | A shown [layer](layers.md)'s side or point of its anchor — `"below"`, `"above"`, `"start"`, `"end"`, or (0.5.7) `"top_start"`, `"top_end"`, `"bottom_start"`, `"bottom_end"`, `"center"`, or a physical `"left"`, `"right"`, `"top_left"`, `"top_right"`, `"bottom_left"`, `"bottom_right"` — or `None` |
| `layer_viewport_margin`, `layer_flip_threshold`, `layer_align`, `layer_flip`, `layer_shift` | (0.6.12) A shown layer's placement policy as in force (also settable on the layer: [Layer placement policy](#layer-placement-policy-0612)); `None` on a node that is not a layer |
| `layout_x`, `layout_y` | The node's position in the window, as drawn — its own and its ancestors' transforms included |
| `layout_width`, `layout_height` | Its computed size, before any `scale` |
| `resolved_direction` | The direction the node is laid out in, `"ltr"` or `"rtl"` (never `"auto"`): its own `direction` (for `"auto"`, what its text gives), else its parent's, else `"ltr"` |
| `resolved_text_direction` | (new) The `text_direction` that applies to the node, `"auto"`, `"node"`, `"ltr"` or `"rtl"`: its own, else its parent's, else `"auto"` |

Reading a `layout_*` value runs any pending layout first, so it always matches
the tree as it is now. A detached subtree is laid out on its own, at its content
size — so you can measure one before attaching it.
