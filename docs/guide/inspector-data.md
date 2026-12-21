# Inspector Data

<!-- doctest-setup
from tess_re import Window

window = Window(width=400, height=300)
window.root.set(padding=0, gap=0)
panel = window.create("box", width=200, height=100)
window.root.add_child(panel)
window.advance(16)
x, y = 10, 10          # a point inside the panel
-->

A developer inspector (a tree panel, a "pick this element" tool, a damage overlay) is a
framework's job to draw. The engine supplies the data: a snapshot of the node tree, the node
under a point, and what the last frame redrew. Everything here is read only. None of it
changes a property, hover, focus, pressed state, or what is drawn, and none of it fires an
event.

## `Node.id`

`node.id` is an `int` that names the node: every handle to the same node gives the same
number, and a dump carries it, so a dump entry can be matched to a live `Node`:

<!-- doctest -->
```python
by_id = {n.id: n for n in window.root.children()}
assert set(by_id) == {panel.id}
```

It is stable while the node lives; a removed node's number is not given to another node of the
window.

## `Window.dump_tree`

**`dump_tree(root=None, max_depth=None, include=(), max_nodes=50000)`** returns the tree
under `root` (a `Node` of this window; the window's root by default) as nested dicts of plain
Python values (`bool`, `int`, `float`, `str`, `None`, `list`, `tuple`, `dict`; a color is the
tuple `get` returns; a node-valued property is that node's `id`). It lays the window out first,
as a frame would, so the rects are current.

Every node dict has:

| Key | Value |
| --- | --- |
| `id` | `node.id` |
| `kind` | the kind name `create` takes |
| `rect` | `(x, y, w, h)` in window coordinates after layout, scrolling and transforms. For a rotated or `mirror_in_rtl` node it is the bounding box of where the node is drawn, the same composition painting and hit testing use |
| `visible`, `focused`, `focusable`, `enabled` | `bool` (`enabled` is `not disabled`) |
| `children` | a list of node dicts, in order (open layers are not among them) |

`include` is a name or a sequence of names that add keys:

| Name | Adds | Contents |
| --- | --- | --- |
| `"props"` | `props` | the properties (those `set` takes, kind-specific ones, state layers, outline, layer policy) whose value differs from the **engine's default for the node's kind**, as `get` returns them. The baseline is a blank node of the kind in a private scratch tree (so it is the engine default, never your `set_defaults`, and nothing is added to or changed in the window's tree), and it has no required property (`text`, `data`, `item_count`...) set, so those read as their blank value and are listed when you set them. Layout properties are in `layout`, not here; callbacks (`draw`, ...) and properties of other kinds are left out; a NaN equals a NaN; values with no plain form are skipped |
| `"layout"` | `layout` | every effective layout property (`width`, `padding_left`, `flex_grow`, ...) as `get` returns it, with the direction resolved |
| `"a11y"` | `a11y` | `role`, `name`, `description`, `value`, `numeric_value`, `states` (a list of `disabled`, `hidden`, `modal`, `busy`, `invalid`, `multiselectable`, `checked`, `unchecked`, `mixed`, `selected`, `expanded`, `collapsed`), `set_size`, `position_in_set` and `level` (one-based, as the properties are), computed by the accessibility tree builder itself, so a derived `virtual_list` size or row index is there. `None` for a node the accessibility tree leaves out (an invisible one, or under one). An `obscured` text input says role `"password"` and has no `value`, and its `text`, `value` and `value_text` props read `"[hidden]"`: a dump holds neither a password nor its length |
| `"state"` | `state` | `hovered` (the pointer's node), `hover_within` (it or a descendant), `pressed`, `press_within`, `captured` (it holds the pointer capture) |

In the `a11y` group `position_in_set` is the number the `pos_in_set` property sets: the dump uses the accessibility tree's name for it, the property keeps the shorter one.

The top dict also has `truncated` (`bool`) and `node_count` (nodes in the dump). A dump stops
at `max_depth` levels below `root` (64 if not given, never more than 512, so the result can be `json.dumps`ed or `deepcopy`d) and at `max_nodes` nodes, so a huge
virtual tree cannot blow memory. A node cut short has `truncated: True` and `child_count` (how
many children it has); one cut by the node cap also has `children_shown`.

<!-- doctest -->
```python
tree = window.dump_tree(include=("a11y", "state"), max_depth=8)
if tree["truncated"]:
    print("deeper or wider than the cap")
assert tree["node_count"] == 2 and not tree["truncated"]     # the root and the panel
```

`include` names an unknown group: `ValueError`. A `root` from another window: `ValueError`.
Reading `"props"` builds one scratch node per kind in a tree of its own, so it costs more than the other groups but leaves the window's tree, its frame scheduling and its node ids alone.

## `Window.pick`

**`pick(x, y, all=False)`** returns the node input at the window point `(x, y)` reaches, found
the way pointer events find it: topmost in paint order, inside clips and rounded corners,
through transforms and mirroring, skipping `hit_testable=False` and invisible nodes, with an
open modal layer blocking what is beneath it. `None` when nothing is hit. With `all=True` it
returns the list from that node up to the window's root, empty when nothing is hit.

<!-- doctest -->
```python
node = window.pick(x, y)
assert node == panel
if node is not None:
    entry = window.dump_tree(node, max_depth=0, include=("props",))
    assert entry["id"] == panel.id
```

## `frame_stats()['last_damage']`

[`frame_stats()`](../reference/window.md#frame_stats) has two more keys: `last_damage_kind`
(`"none"`, `"rects"` or `"full"` for the last presented frame; `None` before the first), and
`last_damage`, the list of `(x, y, w, h)` damage rects in logical window coordinates, the space of `rect` and `pick` (the renderer's physical pixels over the scale factor; empty unless the kind
is `"rects"`). The engine refills one list in place each frame, so keeping it costs a short
copy and no allocation once it has grown. See also `show_damage`, which paints the same rects.
