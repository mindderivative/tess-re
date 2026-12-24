"""Type stubs for `tess_re._core`, the compiled pyo3 extension module.

M30 Phase 0 (§5, §7, §8): pyo3 extension modules ship no type
information of their own -- an IDE or `mypy`/`pyright` sees only an
opaque `.so`, so every real class/method here is invisible to static
analysis without a hand-written `.pyi`. This file is the one, single
source of truth for that surface; keep it in exact sync with the real
`#[pyo3(signature = ...)]` attributes in `crates/engine-py/src/*.rs`
when either side changes -- a stub that drifts from the real signature
is worse than no stub, since it tells an IDE something false with full
confidence.

Scope: every class `crates/engine-py/src/lib.rs`'s own `#[pymodule]`
function registers via `m.add_class::<...>()` (`App`, `Window`, `Node`,
`Painter`, `Event`, `LoopHandle`) and `register_font`, including methods on components that predate
this stub file -- Phase 0's own explicit charge is the *current* real
API surface, not just what M30's later phases add. Each later phase
extends this file with its own new components in the same phase that
adds them, per this milestone's own stated convention -- never a
separate, deferred stub-writing pass.

A color is always a `(r, g, b, a)` byte tuple (`Color`, this file's own
local alias) -- `engine-py` exposes no dedicated Python `Color` type. A
listener registered with `on(...)` may take no arguments or one, the
`Event`; `draw`, `materialize`, `size_hint`, and `on_complete` callbacks
take what their own docs say.
"""

from __future__ import annotations

from collections.abc import Callable, Mapping, Sequence
from typing import Any, Literal, NoReturn, final, overload

from typing_extensions import disjoint_base

__all__ = [
    "App",
    "Window",
    "IdleWatch",
    "Toplevel",
    "ToplevelWatch",
    "Capture",
    "CaptureFrame",
    "LayerWindow",
    "LockWindow",
    "SessionLock",
    "PopupWindow",
    "Output",
    "Clipboard",
    "ClipboardEvent",
    "Node",
    "Painter",
    "Event",
    "CursorImage",
    "Gradient",
    "LoopHandle",
    "StatsHandle",
    "TimerHandle",
    "Shader",
    "ShaderError",
    "UnsupportedPlatform",
    "LockError",
    "LockStateError",
    "UnlockUnconfirmed",
    "lock_exit",
    "lock_exit_status",
    "register_font",
    "scheme_colors",
    "set_system_fonts",
    "supports",
    "system_fonts",
]

Color = tuple[int, int, int, int]
"""An `(r, g, b, a)` byte tuple, 0-255 per channel, straight alpha."""

@final
class Event:
    """What a `node.on(...)` or `window.on(...)` listener receives when it
    declares one parameter -- never constructed directly. A field is
    `None` when the event has nothing to say about it (never fabricated).
    M100 removed the legacy `kind`, `source`, `node`, and `position`:
    `type` and `target` replace the first and third. (0.6.12) `selection_source` is new, for
    `selection_change` only.
    """

    button: str | None
    """Pointer events: `"primary"`, `"secondary"`, `"middle"`, or (0.4.1)
    the mouse's side buttons, `"back"` and `"forward"`. Only the primary
    button's press and release make a `click`."""
    old_value: Any | None
    """`"change"`: a text input's text immediately before the edit.
    `"scroll"` (0.4.2): the scroll view's offset before the change -- its
    own axis' or, for `orientation="both"` (0.6.11), the vertical one.
    `"text_scroll"` (new): the text input's `(x, y)` offsets before the change."""
    new_value: Any | None
    """`"change"`: the text immediately after the edit. `"scroll"`: the
    offset after it (the main axis', see `old_value`). `"text_scroll"` (new):
    the `(x, y)` offsets after it."""

    # M94: the M93 target-API fields. Every field but `type` is `None`
    # unless the event has something to say about it.
    type: str
    """The event's name, e.g. `"click"`, `"pointer_down"`, `"resize"`."""
    target: Node | None
    """The node the event is about -- where it happened. `None` for a
    window event."""
    current: Node | None
    """The node whose listener is running: `target` itself, or an
    ancestor it bubbled to."""
    x: float | None
    """Pointer and wheel events: the pointer's position, local to
    `current`. `"scroll"` (0.6.11): how far the content is scrolled right
    (`x`) and down (`y`) after the change, on either axis. `"text_scroll"` (new): the
    same for a text input's text, in pixels."""
    y: float | None
    window_x: float | None
    """Pointer and wheel events: the pointer's position in the window."""
    window_y: float | None
    delta_x: float | None
    """`wheel`: pixels, positive scrolling right."""
    delta_y: float | None
    """`wheel`: pixels, positive scrolling down."""
    key: str | None
    """`key_down`/`key_up`: a snake_case key name (`"enter"`,
    `"arrow_left"`, `"f5"`) or the character a character key produces
    (`"a"`, `"A"` with Shift)."""
    repeat: bool | None
    """`key_down`: whether this is an auto-repeat of a held key."""
    shift: bool | None
    """Pointer, wheel, key, and click events: modifier keys held."""
    ctrl: bool | None
    alt: bool | None
    meta: bool | None
    text: str | None
    """`input`: the committed text. `before_input` (new): the text the edit inserts (`""` for a
    deletion)."""
    action: str | None
    """`a11y_action`: the requested action. `drag_end` (new): what the target did, `"copy"`, `"move"`
    or `"none"`."""
    value: Any | None
    """`a11y_action` with action `"set_value"`: the requested value."""
    width: float | None
    """`resize`: the window's new width."""
    height: float | None
    dark: bool | None
    stats: dict[str, Any] | None
    """`frame`: the frame's costs, as `Window.frame_stats()`'s `last`."""
    reduced_motion: bool | None
    """`reduced_motion`: whether the OS now asks for less motion."""
    high_contrast: bool | None
    """`high_contrast`: whether the OS now asks for more contrast."""
    """`color_scheme`: whether the OS switched to dark mode."""
    maximized: bool | None
    """(0.5.0) `maximized`: whether the window is now maximized."""
    active: bool | None
    """(0.5.0) `active`: whether the window now has the OS's focus."""
    occluded: bool | None
    """(0.5.10) `occluded`: whether the window is now completely hidden."""
    titlebar_inset: tuple[float, float] | None
    """(0.5.0) `titlebar_inset`: the new `(height, width)` the OS's window
    controls take over the content."""
    reason: str | None
    """(0.5.1) `gpu_lost`: `"unknown"` for a GPU fault, `"destroyed"` for a
    destroyed device. (0.6.18) `reorder`: `"pointer"` or `"keyboard"`; `reorder_cancel`: `"escape"`,
    `"capture_lost"`, `"tree_changed"` or `"dropped_outside"`."""
    message: str | None
    """(0.5.1) `gpu_lost`: what the driver reported (empty for a destroyed
    device); `gpu_error`: the GPU error."""
    seconds: float | None
    """(0.5.1) `gpu_stalled`: how long the submitted frame has run."""
    scale_factor: float | None
    """`scale_factor`: the window's new scale factor."""
    related_target: Node | None
    """`focus`/`unfocus`: the node on the other side of the move -- the one
    losing focus for `focus`, the one gaining it for `unfocus`. `None` when
    focus comes from, or goes to, nowhere in the window."""
    focus_visible: bool | None
    """`focus`: `True` when focus arrived by keyboard or an assistive
    technology (or programmatically, after keyboard input), `False` after
    a pointer press -- whether to show a focus indicator."""
    side: str | None
    path: str | None
    """`file_hover`/`file_drop`: the first dragged file's path."""
    paths: list[str] | None
    """`file_hover`/`file_drop`: every dragged file's path."""
    mimes: list[str] | None
    """`drag_enter`/`drag_over`/`drag_leave`/`drop` (new): the MIME types the drag offers: at most 64, each
    at most 255 bytes, lowercase; names that are not ASCII `type/subtype` are dropped."""
    actions: list[str] | None
    """`drag_*`/`drop` (new): what the source allows: `"copy"`, `"move"`, `"link"`. The pointer is
    `window_x`/`window_y`."""
    href: str | None
    """`link`: the `link` string of the clicked text span."""
    preedit_cursor: tuple[int, int] | None
    """`compose_start`/`compose_update`: the IME's cursor range inside the
    preedit text (`text`), in bytes, if it gave one."""
    caret: tuple[float, float, float, float] | None
    """`caret_move`: the caret's rectangle `(x, y, width, height)` in the
    node's own coordinates."""
    inserted: tuple[int, int] | None
    """`caret_move`: the byte range an edit inserted, or `None` for a move."""
    property: str | None
    """`animation_end`: the animated property."""
    finished: bool | None
    """`animation_end`: `True` if the animation ran to its end, `False` if it
    was replaced by another or stopped."""
    pointer_id: int | None
    """`touch_start`/`touch_move`/`touch_end`/`touch_cancel`: which finger."""
    phase: str | None
    """`pan` and `pinch`: `"began"`, `"changed"`, `"ended"` or `"cancelled"`. `tablet` (new): `"proximity_in"`,
    `"down"`, `"move"`, `"up"` or `"proximity_out"`."""
    tool: str | None
    """`tablet` (new): `"pen"`, `"eraser"`, `"brush"`, `"pencil"`, `"airbrush"`, `"finger"`, `"mouse"` or `"lens"`."""
    pressure: float | None
    """`tablet` (new): how hard the tool presses, 0 to 1."""
    tilt_x: float | None
    """`tablet` (new): how far the tool leans to the right, degrees from vertical, -90 to 90 (0 when the tablet
    does not sense it)."""
    tilt_y: float | None
    """`tablet` (new): how far the tool leans toward the user, degrees from vertical, -90 to 90."""
    distance: float | None
    """`tablet` (new): how far the tool hovers above the surface, 0 (touching) to 1."""
    twist: float | None
    """`tablet` (new): the tool's turn about its own axis, degrees, 0 or more and under 360."""
    buttons: list[str] | None
    """`tablet` (new): the buttons held, from `"tip"`, `"barrel"` and `"barrel2"`, in that order. The engine sets
    `"tip"` while the tool touches."""
    count: int | None
    """`tap`: 1, or 2 for a double tap. `selection_change` (0.6.12): how many rows are chosen. `reorder`
    (0.6.18): how many rows the list has."""
    selection: list[int] | list[Node] | tuple[int, int] | None
    """`selection_change` (0.6.12): the keys of the chosen rows, ascending; the whole set. (0.6.13)
    On a box, container or scroll view: the chosen child nodes, in order. `before_input` (new): the
    text input's `(anchor, caret)` byte offsets before the edit."""
    ranges: list[tuple[int, int]] | None
    """`selection_change` (0.6.12): the same set as half-open `(start, end)` ranges, ascending
    (0.6.13: of the children's indices on a container)."""
    anchor: int | Node | None
    """`selection_change` (0.6.12): the row a range starts from, or `None`. (0.6.13) On a box,
    container or scroll view: that child node."""
    start: int | None
    """`before_input` (new): the UTF-8 byte offset in the text now where the edit starts replacing."""
    end: int | None
    """`before_input` (new): where it stops (`start == end` for a plain insertion)."""
    origin: str | None
    """`before_input` (new): what made the edit: `"typing"` (a character, Space, Enter, Tab, an input
    method's commit), `"paste"`, `"cut"`, `"delete"` (Backspace, Delete, a word delete), `"undo"` or
    `"redo"`."""
    length: int | None
    """A `secret_input`'s `input` and `submit` (new): how many characters it holds (for `submit`, held when
    Enter sent them), the only thing an event says about the password; 0 after a wipe. `None` on every
    other event."""
    selection_source: str | None
    """`selection_change` (0.6.12): what changed the set: `"pointer"`, `"keyboard"` or `"api"`."""
    from_index: int | None
    """`reorder_start`, `reorder` and `reorder_cancel` (0.6.18): the row's index among the list's rows
    when the move began (or the key was pressed)."""
    to_index: int | None
    """`reorder` (0.6.18): the row's index once it is taken out and put back, so `insert_child(to_index, item)`
    puts it there. Never equal to `from_index`."""
    item: Node | None
    """`reorder_start`, `reorder` and `reorder_cancel` (0.6.18): the row."""
    scale: float | None
    """`pinch`: the distance between fingers over what it was at the start."""
    scale_delta: float | None
    """`pinch`: `scale` over the previous event's -- the step to apply."""
    rotation: float | None
    """`rotate`: the angle the fingers have turned, in radians, positive clockwise."""
    rotation_delta: float | None
    """`rotate`: the turn since the last event, in radians."""
    direction: str | None
    """`swipe`: `"left"`, `"right"`, `"up"` or `"down"`."""
    output: str | None
    """`output_changed`: the output's connector name. (`closed` on a `LayerWindow` sets
    `reason`: `"compositor"`, `"output_removed"` or `"app"`; `warning` sets `key`, the
    setting, and `message`.)"""
    margin: tuple[int, int, int, int] | None
    """`moved` on a `LayerWindow`: the final `(top, right, bottom, left)` after a
    `window_region="drag_margin"` drag."""
    total_x: float | None
    """`pan`, `pinch`: how far the gesture has moved in all."""
    total_y: float | None
    velocity_x: float | None
    """`pan` ending: the speed the finger lifted at, pixels a second."""
    velocity_y: float | None
    """`dock_target`/`dock_drop`: the dock zone under the pointer
    (`"left"`, `"right"`, `"top"`, `"bottom"`, `"center"`), or `None`
    when it's over no zone."""
    panel: Node | None
    """`dock_drop`, `dock_cancel` (0.6.12): the panel that was dragged."""
    def stop(self) -> None:
        """Ends propagation: no listener on a further ancestor runs."""
        ...
    def prevent_default(self) -> None:
        """Prevents a cancelable event's default: the window's `close_requested`
        leaves the window open; a `key_down` press heard while a text input has
        focus is not handled by the engine at all (no typing, deletion, caret
        move, shortcut or Tab; it does nothing for another focused node);
        `before_input` cancels the edit. Raises `ValueError` for any other
        event, and for a `key_up`. (new)"""
        ...
    def cancel(self) -> None:
        """The same as `prevent_default()`."""
        ...
    def accept(self, mime: str, action: str = "copy") -> None:
        """`drag_over` (new): takes the drag for `mime` with `action`; the last call in the
        handlers stands, and each new `drag_over` starts unanswered. Recorded on the window
        (`Window.drag_accepted`) and, on Wayland, sent to the compositor (nothing is accepted until
        the app answers). `ValueError` for a type or action the
        drag does not offer, and outside a `drag_over` handler."""
        ...
    def read(self, mime: str, timeout: float = 0.5) -> bytes | None:
        """`drop` (new): the bytes of `mime`, or `None` if the drag did not offer it. `timeout` is
        seconds to wait, 0 to 30. All reads of one drop together return at most 64 MiB. `ValueError`
        for a bad name or timeout, an over-budget read, on any event but `drop`, and after the drop has
        ended (the payload is dropped once its handlers return)."""
        ...
    default_prevented: bool
    """Whether a listener has called `prevent_default()` on this event. (new)"""

@final
class Node:
    """A handle to one real node in a `Window`'s tree.
    Never constructed directly -- always returned by a `Window`
    (`create`, `root`) or another `Node`. Handles compare and hash equal
    when they name the same node.
    """

    @property
    def id(self) -> int:
        """(New) A number naming this node, equal on every handle to it. `Window.dump_tree` carries it
        as each node's `id`."""
        ...
    def animate(
        self,
        property: str,
        to: float | Color | Gradient | Sequence[float] | Sequence[Any] | str,
        duration_ms: int = 0,
        easing: str | tuple[float, float, float, float] | tuple[str, float] | None = None,
        on_complete: Callable[[], object] | None = None,
    ) -> None:
        """Starts (or retargets) an animation on one property, from its
        current value. Returns immediately -- never blocks.
        `duration_ms=0` snaps instantly on the next tick rather than
        easing. `easing` is `"linear"` (the default), (0.6.11) a preset name --
        `"standard"`, `"standard_decelerate"`, `"standard_accelerate"`, `"emphasized"`,
        `"emphasized_decelerate"`, `"emphasized_accelerate"`, `"ease"`, `"ease_in"`,
        `"ease_out"` or `"ease_in_out"` -- or a cubic bezier
        `(x1, y1, x2, y2)` as CSS `cubic-bezier()` takes it, or (0.5.4) a
        spring: `"spring"` or `("spring", bounce)`, `bounce` from -1 to 1
        (exclusive) -- `duration_ms` is its period and it lasts until it settles,
        carrying the speed of a number's animation it interrupts. Animatable:
        `fill`, `stroke_color`, `stroke_width`, `opacity`, `blur`, `backdrop_blur`,
        `corner_radius` (a number or a 4-tuple), `shadows`, the transform
        parts `translate_x`/`translate_y`/`scale`/`rotation_deg` (about `transform_origin`), a
        scroll view's `scroll_offset` and (0.6.11) `scroll_offset_x`, a path's `data`/`trim_start`/
        `trim_end`, an svg's `svg_time` (0.5.10), and (0.5.6) the layout properties that hold a length:
        `width`, `height`, `min_*`, `max_*`, `x`, `y`, `padding*`, `margin*`,
        `gap`/`row_gap`/`column_gap` and `flex_basis`, to a number of pixels
        (`"auto"` and percentages can't be animated to); any other name
        raises `ValueError`. Every animation ends with an `animation_end`
        event on the node.
        `on_complete`, when given, is called with no arguments exactly
        once, the real frame this specific animation finishes; an
        animation replaced or stopped before then never calls it.
        """
        ...
    def caret_rect(self) -> tuple[float, float, float, float]:
        """(0.5.6) A text input's caret as `(x, y, width, height)` in the node's
        coordinates, padding and scrolling included; at the end of the
        composition while an IME composes, and shifted by the input's
        `vertical_align` (0.6.11). Shaped fresh, so it is right straight
        after an edit. Raises `ValueError` for any other node."""
        ...
    def undo(self) -> bool:
        """(new) Undoes the newest edit of a text input that has `history=True`: its text and the
        selection from before the edit come back, `change` fires (with the text before and after)
        and so does `caret_move`. Ctrl+Z does the same on a focused input. Returns whether
        anything was undone: `False` with `history` off, nothing to undo, or `read_only`. Raises
        `ValueError` for any other node."""
        ...
    def redo(self) -> bool:
        """(new) Redoes what `undo` undid, restoring the selection from after the edit (Ctrl+Shift+Z
        and Ctrl+Y on a focused input). As `undo`."""
        ...
    def edit(
        self,
        edits: tuple[int, int, str] | list[tuple[int, int, str]],
        selection: tuple[int, int] | None = None,
        group: Literal["new", "merge"] = "new",
    ) -> None:
        """(new) Edits a text input's text by ranges, atomically. `edits` is one `(start, end, text)`
        or a list of them: UTF-8 byte offsets into the text as it is when called, in any order
        (they are sorted; edits may touch, and insertions at one offset keep the order given),
        applied as ONE edit: one undo step with `history` on (kind programmatic, with the
        selection from before the call restored by undo), and `folded_ranges`, `syntax_spans` and
        `style_spans` move exactly as for typing. Everything is checked first, and a bad call
        raises `ValueError` naming the edit (an offset past the end or inside a character,
        `start` after `end`, two edits that overlap, a `selection` outside the new text or not on
        a boundary) and changes nothing; so does a `read_only` input, and a result longer than
        `max_length` characters (never cut silently). `selection=(start, end)` is the selection
        afterwards, in offsets of the NEW text; without it the old selection is moved through the
        edits (an end at or before an edit's start stays, one at or after its end moves with it,
        one inside a replaced range goes after the new text there). `group="new"` always starts
        a new undo step, never joining typing; `group="merge"` joins the newest step if that was
        an `edit` call too, is still open (no undo or redo since), the selection is where it left
        it and under 400 ms passed. Fires `change` (if the text changed) and `caret_move`, but
        not `before_input`, which is for the user's input, nor `input`. Returns `None`."""
        ...
    def clear(self) -> None:
        """(new) A `secret_input`: wipes its password now (every byte of the buffer, not only the used
        ones) and puts the caret home. Fires no event: you asked for it. Raises `ValueError` for any
        other node."""
        ...
    def clear_history(self) -> None:
        """(new) Empties a text input's undo and redo stacks; it keeps recording. Nothing with
        `history` off. Raises `ValueError` for any other node."""
        ...
    def line_rect(self, line: int) -> tuple[float, float] | None:
        """(new) Where logical line `line` (0-based: the text split at line feeds, so a text
        ending in a line feed has an empty last line) of a text input sits, as `(y, height)` in
        the node's coordinates, padding and scrolling included, and shifted by the input's
        `vertical_align`. A line that wraps is the whole block of its visual lines; a fold
        moves the lines after it up and `None` is returned for a line it hides (a fold that
        swallows the line feed before a line hides it, and an `obscured` input, which shows every
        character as a bullet, has no lines: `None` for every line). Raises `ValueError` for a `line`
        outside `0` to `get("line_count") - 1` and for any other kind of node. Shaped fresh, so
        it is right straight after `set(text=...)` or an edit. For a gutter: draw each shown
        line's number at `line_rect(line)`'s `y`."""
        ...
    def text_rects(self, start: int, end: int) -> list[tuple[float, float, float, float]]:
        """(0.5.6) The rectangles covering bytes `start..end` of a text input's
        text, one per line, as `(x, y, width, height)` in the node's
        coordinates. Offsets are UTF-8 byte offsets on character boundaries."""
        ...
    def offset_at(self, x: float, y: float) -> int:
        """(new) The UTF-8 byte offset of the caret position nearest the point `(x, y)` in a text input's
        own coordinates (the ones `text_rects` and `caret_rect` use): where a click there would put the
        caret, found the same way, so folds, wrapped rows, scrolling, mixed font sizes and right-to-left
        text agree. A point outside the text gives the nearest end of the nearest row; an empty text gives
        0. Raises `ValueError` for a point that is not finite or a node that is not a text input."""
        ...
    def animate_param(
        self,
        name: str,
        to: float,
        duration_ms: int = 0,
        easing: str | tuple[float, float, float, float] | tuple[str, float] | None = None,
    ) -> None:
        """(0.6.4) Moves one parameter of a path's template to a number over `duration_ms`, from
        where it is now, like `animate`; `easing` as `animate` takes it. The path is filled in
        again by the engine's own tick, so there is no Python per frame. Asking again
        retargets; `set(params=...)` stops it. A parameter `params` does not have, or a node
        that is not a path, raises `ValueError`. There is no `on_complete`."""
        ...
    def get_target(self, name: str) -> Any:
        """M95: the value `name`'s running animation is heading to --
        the same as `get(name)` when nothing is animating it."""
        ...
    def stop_animation(self, name: str) -> None:
        """M95: stops `name`'s running animation where it is."""
        ...
    def get(self, name: str) -> Any:
        """Reads one property: any property `set` accepts -- an animating
        one at its current, mid-animation value -- plus the read-only
        `kind` (by the name `create` takes), `focused`, `layer_placement`,
        (New) `resolved_direction` (`"ltr"` or `"rtl"`, never `"auto"`: the direction the node is laid out in),
        and `layout_x`/`layout_y`/`layout_width`/`layout_height`, which
        run any pending layout first. (0.6.17) A text input also reads, read only,
        `line_count` (its logical lines, at least 1), `text_scroll` (`(x, y)`: how far its
        text is scrolled right and down, in pixels) and `first_visible_line`/
        `last_visible_line` (the first and last logical lines whose block shows in its content box;
        both 0 for an empty text; lines a fold hides are skipped); the last three run any pending
        layout first. Its editor hooks read as set: `style_spans` and `line_fills` (`[]`),
        `current_line_fill`, `fold_marker` and `fold_marker_color` (`None`). (New) A text input also
        reads `history` (as set, default `False`) and, read only, `can_undo` and `can_redo` (`False`
        while `history` is off). (0.6.12) A shown layer also reads
        `layer_viewport_margin`, `layer_flip_threshold`, `layer_align`, `layer_flip`
        and `layer_shift` (the values in force, `None` on a node that is not a layer). (New) A node
        placed with `anchor` also reads `anchor_align`, `"start"` by default (`None` with no anchor).
        Raises `ValueError` for an unknown name.
        """
        ...
    def set(self, **props: Any) -> None:
        """Sets properties atomically: every value is checked first, and a
        bad one raises `ValueError` without changing anything. Optional
        properties take `None` to clear. Every node has the layout,
        paint, transform, visibility, interaction, and accessibility
        properties; each kind adds its own (text, text input, image,
        path, canvas, scroll view, virtual list, terminal). An unknown
        name lists the valid ones. See the Properties reference.

        (New) `direction` (`"ltr"`, `"rtl"`, `"auto"`, or `None` to inherit the parent's; the
        root is `"ltr"`) is inherited down the tree. `"auto"` takes the direction from the
        first strong character of the node's text (a `text` node's text, a `text_input`'s text
        or its placeholder while it is empty, for any other node the first text below it in
        tree order that has one): `"rtl"` for Hebrew or Arabic, `"ltr"` for Latin, and the
        parent's direction when there is none; it follows the text as it changes.
        In `"rtl"` a horizontal flex row
        starts at the right and runs left, and the scrollbar side `"end"` is the left
        edge. `padding_start`/`padding_end`, `margin_start`/`margin_end` and
        `inset_start`/`inset_end` are the left and right sides in `"ltr"` and the
        right and left in `"rtl"`; a later physical write (`padding_left`, ...) to
        a side takes it back. `get("resolved_direction")` reads what applies.

        (New) `text_direction` (`"auto"`, `"node"`, `"ltr"`, `"rtl"`, or `None` to inherit the
        parent's; the root is `"auto"`) is inherited down the tree and says which way a `text`
        node's or `text_input`'s paragraph runs, and so which edge `text_align="start"` means and
        where an input's text begins. `"auto"` (what text always did): the first strong
        character of the text, else the node's `direction`. `"node"`: the node's resolved
        `direction`, whatever the text, so a number with a unit sits on the right in a right-to-left
        node. `"ltr"` and `"rtl"` fix it. It moves lines and sizes none, and does not reorder
        mixed text (that needs the shaper); `get("resolved_text_direction")` reads what applies.

        (New) `mirror_in_rtl` (`bool`, default `False`) paints the node and its whole
        subtree flipped left to right about the node's own center while its
        resolved direction is `"rtl"`: for a back arrow, a chevron or an icon that
        points the way the text runs. Layout does not change; paint, pointer hits
        and `layout_x` follow the flip, and the glyphs of text inside flip too, so
        use it on icons, images and shapes, not on text. Two nested mirrors cancel.

        (0.6.11) State layers, on every node: `hover_layer`, `pressed_layer`
        and `focus_layer` (default `None`: nothing drawn; or a color whose
        alpha is the layer's opacity, e.g. `(29, 27, 32, 20)` for 8 %) are
        drawn over the node's fill and border, under its children, clipped
        to its shape. Hover applies to the hovered node and its ancestors; the
        focus layer only on visible focus unless `focus_layer_any_modality`
        (default `False`). One layer at a time: pressed, focus, hover. The
        fade is `state_layer_ms` (default `100`) on `state_layer_easing`
        (default `"standard"`; a preset or a bezier), instant under reduced
        motion; a disabled node draws none. (0.6.12) `hover_layer_ms`,
        `pressed_layer_ms`, `focus_layer_ms` (a number of milliseconds or
        `None`, the default: use `state_layer_ms`) and `hover_layer_easing`,
        `pressed_layer_easing`, `focus_layer_easing` (preset, bezier or
        `None`: use `state_layer_easing`) set one state's fade. The state
        being entered decides a fade in (hover to pressed uses pressed's);
        the state being left decides a fade out to nothing.

        (0.6.11) `hit_testable` is `True`, `False` or `None` (the default:
        every kind takes pointer events, a plain `text` label included;
        `False` lets them fall to the node underneath). `vertical_align`
        (`"start"`, `"center"`, `"end"`; `text` and `text_input`) places the
        lines in a taller content box: `text` defaults to `"start"`, a
        `text_input` to `None`, which is `"center"` single-line and `"start"`
        multiline. `letter_spacing` and `line_height` work on a `text_input`
        too. (New) `tab_width` on a `text` or `text_input` (an int 1 to 32, default 8) is
        the columns a tab character fills to, counted from its line's start;
        see the text guide's "Tab stops". (New) `tab_stops` on the same two nodes is a list of
        stop positions in logical pixels from the start of the line (at most 256 numbers above
        0 and at most 100000, strictly ascending; default `[]`); past the last one `tab_width`
        counts again.

        (New) A `text_input` takes `inline_nodes`: a list of
        `(offset, (rgba, pixel_width, pixel_height), width, height, alt)`, one for each image,
        sorted by offset, each offset (bytes) that of a U+FFFC in the text (`text` of the same
        call, else the current one), sizes finite and above 0; a bad list raises `ValueError`
        and changes nothing. Edits move the entries and drop one whose character goes; `undo`
        does not bring a dropped one back, so set them again. Each entry is laid out as a box of its
        size, its bottom on the baseline, wrapping like a word (scaled to the line in an input that
        wraps); each image is painted in its box, and is an `image` child named `alt` to a screen
        reader. Copy and cut replace its character with `alt`; paste drops every U+FFFC. See the
        Properties reference.

        (New) A `text_input`'s `style_spans` styles also take `font_size` (pixels, above 0) and
        `font_family`, as a `text`'s `spans` do: a row grows to its largest span, and the spans
        move with edits and undo like the other styles, and `link` makes a range a link: a Ctrl+click on
        it in an editable input (a plain click in a `read_only` one) fires `link`.

        OpenType features and variable-font axes shape text, on a `text` and
        a `text_input` and as keys of their span dicts (`spans`,
        `style_spans`): `font_features` takes a dict of 4-character tags to
        an int (0 to 65535) or bool (`{"tnum": 1, "smcp": True}`) or a
        CSS-like string (`"tnum, smcp, liga 0, ss01 2"`); `font_variations`
        takes a dict of tags to finite numbers (`{"wght": 650}`) or a string
        (`"'wght' 650, 'wdth' 90"`). Both are stored sorted by tag and read
        back as a dict, or `None` for none (the default, which shapes as
        before). A bad tag or value raises `ValueError` naming it. A span's
        setting replaces the node's list of that kind for its range. Axes
        change a variable font only, and an explicit `wght` beats
        `font_weight` there.

        (0.6.10) `active_descendant` (a `Node` of the same window, or `None`, the default) names the
        node a screen reader treats as the current item while keyboard focus stays on this one,
        such as the row chosen in a list under a search field. Focus does not move and no `focus`
        or `unfocus` event fires; `get` reads it back (a destroyed target reads `None`). See the
        accessibility guide, "Active descendant".

        (0.6.12) A path node takes `stroke_cap` (`"round"` by default, `"butt"`,
        `"square"`), `stroke_join` (`"round"` by default, `"miter"`, `"bevel"`),
        `stroke_miter_limit` (at least 1, default `4`), `stroke_dash` (a list of
        on/off lengths in pixels, `None` or `[]` is solid) and `stroke_dash_offset`
        (pixels, default `0`); `None` sets any of them back to its default. An image
        takes `image_sampling` (`"linear"` by default, `"nearest"`, `"cubic"`).
        `shadows` works on every kind.

        (0.6.12) How a selection paints, on a `text` and a `text_input`:
        `selection_fill` (a color; default `None`: the scheme's `primary` at
        30 %, the text color at 30 % with a `fill` of its own; a `text` took
        none before), `selection_foreground` (the color of the selected
        glyphs; default `None`: each keeps its own) and `selection_radius`
        (the highlight's corner radius in pixels, from `0`, the default:
        square). `caret_width` (pixels, default `1.5`) is a `text_input`'s.

        (0.6.12) A `terminal` takes `font_family` and `line_height` (a multiple of
        `font_size`, `None`: the font's), `caret_shape` (`"block"` default),
        `caret_width` (1.5), `caret_blink` (`None`: steady; steady under reduced
        motion), `caret_unfocused` (`"hidden"` or `"outline"`), `bold_weight`
        (700), `dim_opacity` (0.6), `underline_offset` and `underline_thickness`
        (`None`: 0.85 and 0.06 of the cell), `selection_foreground` and
        `selection_radius`; and the history scrollbar: the `scrollbar_*`
        properties below (not `_gutter`, `_gutter_reserve`, `_corner`, `_side_h`)
        and `page_fraction`, `page_repeat_delay_ms`, `page_repeat_ms`, with
        `scrollbar_show` defaulting to `"never"` (opt-in; `"overflow"` shows it).

        (0.6.13) A multiline `text_input` takes the same `scrollbar_*` properties
        for its own scrollbar (not `_gutter`, `_gutter_reserve`) and `wheel_notch`,
        `page_fraction`, `page_repeat_delay_ms`, `page_repeat_ms`, with
        `scrollbar_show` defaulting to `"never"` (opt-in). A drag, a lane click, the
        arrows and, while the bar is on, the wheel scroll the input; the caret-follow
        moves the thumb; the keys stay the caret's. A single-line input keeps the
        properties and shows no bar.

        (0.6.11) A scroll view and a virtual list take the scrollbar and scroll-feel
        properties -- `scrollbar_width`, `_hit_width`, `_margin`, `_min_length`,
        `_gutter`, `_corner`, `_radius`, `_opacity`, `_opacity_hover`, `_opacity_drag`,
        `_fill`, `_fill_hover`, `_fill_drag`, `_track_fill`, `_track_opacity`,
        `_side_v`, `_side_h`, `_show`, `_hide_delay_ms`, `_fade_in_ms`, `_fade_out_ms`,
        `_hover_delay_ms`, `_fade_easing`, `_gutter_reserve`, `_arrows`, `_arrow_step`,
        `_lane_click` (each `scrollbar_*`), and `wheel_notch`, `key_line`,
        `page_fraction`, `scroll_smooth_ms`, `scroll_easing`, `page_repeat_delay_ms`,
        `page_repeat_ms`, and the engine's snap and fling timings (0.6.11):
        `scroll_snap_settle_ms` (120), `scroll_snap_duration_ms` (200),
        `scroll_snap_easing` (`"standard"`; a list has no snap), `fling_tau_ms` (350),
        `fling_stop_speed` (30 px/s) and `fling_min_speed` (150 px/s), and (0.6.12)
        edge auto-scroll while a gesture is held: `edge_scroll` (bool, `False`),
        `edge_scroll_band` (dp, 24) and `edge_scroll_speed` (`(inner, edge)` dp per frame
        at 60 Hz, `(8, 32)`). Each is a number, a bool, a color `(r, g, b, a)`, a name or an
        easing (a preset name or a cubic bezier `(x1, y1, x2, y2)`); `None` is the
        default, and `get` reads the value in force.

        (0.6.12) A virtual list chooses its own rows when `selection_mode` is `"single"` or
        `"multiple"` (default `"none"`: the engine chooses nothing and no key or click
        changes): `selection` (get: the chosen rows' keys -- a row's key is its index --
        ascending; set: replaces the whole set, `ValueError` for a key outside
        `0..item_count`, an unselectable one, or more than one in a single list),
        `selection_anchor` (get only), `select_all_key` (bool, `False`: Ctrl+A chooses every
        selectable row while focus is in the list and not in a text input),
        `select_on_focus` (bool, `False`: Up, Down, Home, End, Page Up and Page Down also
        choose the row focus lands on) and `unselectable_keys` (a list of keys that no
        click, key or range chooses and that focus never lands on by a key). The set is
        stored as ranges, so a range or select-all over any number of rows builds no row.
        See the guide "Selecting rows of a virtual list".

        (0.6.13) A box, container or scroll view takes the same properties with its children
        as the items (a scroll view's items are the children of its one content child);
        `selection` is then a list of child nodes (`ValueError` for a node that is not an
        item, one that cannot be chosen, or a node of another window), `selection_anchor` a
        child node or `None`, and a child is marked unselectable by setting `item_selectable`
        (bool, `True`) on it -- an invisible child cannot be chosen either; `unselectable_keys`
        is the virtual list's. A child's index is its key: moving or removing children keeps the
        choice by index only. Click, Shift, Ctrl, key and Ctrl+A rules are the list's; a right click
        chooses an unchosen item alone and keeps the set of a chosen one. Tab and a click skip an
        unselectable item of a list or container (they neither choose nor focus it). The items
        say `selected` to assistive technology as the set says (a box, container or scroll view
        with a `selection_mode`, and the built rows of a list with one), and a `"multiple"` one is
        multiselectable. `selection_announce` (a text with `{count}`, default `None`: no
        announcement) and `selection_announce_ms` (300) on a list or container make one polite
        announcement once the set has stopped changing for that long: ten changes within it are
        announced once, with the count at that time. A set assigned from code is not announced.
        See the guide "Selecting rows".

        (0.6.18) Reordering: a box, container or scroll view with `reorderable=True` (default
        `False`) lets the pointer and the keyboard move its rows -- its children, or a scroll view's
        content's children -- and says where each goes with `reorder_start`, `reorder` and
        `reorder_cancel` on the list; the engine never changes the tree, the app does
        (`insert_child(event.to_index, event.item)`). `reorder_axis` (`"auto"`, the default: the
        flex direction of the rows' parent, horizontal for a scroll view that scrolls sideways;
        `"vertical"`; `"horizontal"`) says how the rows lie (a wrapping row finds the gap in the
        nearest line), and `reorder_items` (`"all"`, the default, or `"marked"`: only the children
        with `reorder_row=True`) which children are rows. On a row (any node): `reorder_row`
        (bool, `False`), `reorder_exempt` (bool, `False`: a press on it starts no drag, it has its
        own; the keys still move it) and `reorder_handle` (bool, `False`: once any node in a row has
        it, only a press on such a node starts that row's drag). A list property on a node that is
        not a box, container or scroll view raises `ValueError`. `dragged_layer`,
        `dragged_layer_ms` and `dragged_layer_easing` are the state-layer properties of the row
        being dragged (it wins over pressed, focus and hover). A primary-button press on a row
        that moves 4 dp (the window's `drag_start_px` when it is not 0) starts the drag; Alt
        and an arrow (Up and Down on a vertical list, Left and Right on a horizontal one,
        mirrored in `"rtl"`) moves the focused row one place. While the pointer drags a row the
        engine draws, over the tree, a line at the gap a release would use (`reorder_line_color`,
        a color or `None` for the scheme's `primary`; `reorder_line_thickness`, default `2` dp; hidden
        when the drop would not move the row or the pointer is outside the list's drop zone) and a
        ghost, a copy of the row that follows the pointer (`reorder_ghost`, bool, default `True`;
        `reorder_ghost_opacity`, `0`..`1`, default `0.92`); the view around the list scrolls while
        the pointer is within 24 dp of its edge. `reorder_announce` (string, default
        `"Moved to position {position} of {count}"`, `{position}` counted from 1; `""` says nothing)
        is spoken politely whenever a row moves, by the pointer or the keyboard. See the guide
        "Reordering rows".
        """
        ...
    def redraw(self) -> None:
        """M96: runs this canvas's `draw` callback now, replacing what it
        shows with what the callback draws. Raises `ValueError` for any
        other kind."""
        ...
    def focus(self) -> None:
        """M94: moves keyboard focus to this node, firing `unfocus`/`focus`.
        (0.4.2) Scroll views around it scroll to show it, as they do for any
        focus change."""
        ...
    def scroll_into_view(self) -> None:
        """0.4.2: scrolls every scroll view around this node just enough to
        show it, innermost first, at once. The `scroll_into_view`
        accessibility action does the same, after any `a11y_action`
        listener. (0.6.11) A virtual list around the node scrolls too."""
        ...
    def scroll_to_index(self, index: int, align: str = "nearest") -> bool:
        """0.6.11: scrolls this virtual list so row `index` shows, whether or
        not it is built, at once. `align` is `"nearest"` (the least scroll
        that shows it), `"start"`, `"center"` or `"end"`; the offset is
        clamped to the list's range. Offsets are exact (`index *
        item_extent`, or the sum of the `size_hint` of earlier rows).
        Returns whether the offset changed. Raises `ValueError` for another
        kind of node, an unknown `align`, or an `index` outside
        `0..item_count`."""
        ...
    def on(self, event: str, handler: Callable[..., object], *, claim_axis: Literal["both", "x", "y", "none"] = "both") -> None:
        """M94: registers `handler` for `event`, replacing any earlier
        listener for it. Events: `pointer_enter`, `pointer_leave`,
        `pointer_down`, `pointer_move`, `pointer_up`, `click`,
        `secondary_click`, `wheel`, `key_down`, `key_up`, `input`,
        `focus`, `unfocus`, `change`, `a11y_action`, `dismiss` (a layer
        asked to close), `scroll`, and (0.5.0) `pointer_cancel` -- the press
        was taken to move or resize the window, and no `pointer_up` or
        `click` will follow it. (0.5.4) Also `touch_start`, `touch_move`,
        `touch_end`, `touch_cancel`, `tap`, `long_press`, `pan`, `pinch`,
        `file_hover`, `file_hover_cancel`, `file_drop` and `link` (a click on
        a text span's link); see the events reference for each one's fields.
        (new) Also the typed drag events `drag_enter`, `drag_over`, `drag_leave` and `drop` (`event.mimes`,
        `event.actions`, `event.window_x`/`event.window_y`; `event.accept(mime, action)` in `drag_over`,
        `event.read(mime)` in `drop`). `simulate` fires them, and so does a Wayland session
        (a drop from another app; X11 only reports `file_drop`).
        `drag_enter` and `drag_leave` do not bubble.
        (0.5.6) Also `animation_end` (an animation on the node ended, with
        `event.property` and `event.finished`), `submit` (Enter in a single-line
        text input), `compose_start`/`compose_update`/`compose_end` (an IME
        composition) and `caret_move` (a text input's caret moved).
        (new) Also `before_input` (a text input is about to edit its text; cancelable with
        `event.prevent_default()`: `event.text`, `event.start`, `event.end` (UTF-8 bytes),
        `event.origin`, `event.selection`; it does not bubble), and `key_down` can now be prevented in
        a focused text input.
        (0.6.17) Also `text_scroll` (a text input's text scrolled, from any cause: `event.x`,
        `event.y` the new offsets in pixels, `event.old_value`/`event.new_value` the `(x, y)`
        before and after; at most once per frame or call, and not when nothing moved; only an
        input with a listener is watched).
        (0.6.11) Also `terminal_escape` (a focused terminal's `escape_chord` was
        pressed; `event.key` is the chord, `event.related_target` the node
        focus moved to).
        (0.6.12) Also `selection_change` (the chosen rows of a `virtual_list` with a
        `selection_mode` changed: `event.selection`, `event.ranges`, `event.count`,
        `event.anchor`, `event.selection_source`; once for a key press, click or `set`).
        (0.6.13) The same on a box, container or scroll view with a `selection_mode`, where
        `event.selection` and `event.anchor` are child nodes.
        (0.6.18) Also `reorder_start` (a drag of a row of a `reorderable` list began: `event.from_index`,
        `event.item`), `reorder` (a row goes to a new place: `event.from_index`, `event.to_index`,
        `event.item`, `event.count`, `event.reason`, `"pointer"` or `"keyboard"`) and `reorder_cancel`
        (a drag ended with nothing moved: `event.from_index`, `event.item`, `event.reason`,
        `"escape"`, `"capture_lost"`, `"tree_changed"` or `"dropped_outside"`); none of the three bubbles.
        (new) Also `tablet` (a tablet tool, such as a pen, came near, touched, moved, lifted or left range:
        `event.phase`, `event.tool`, `event.pressure`, `event.tilt_x`, `event.tilt_y`, `event.distance`,
        `event.twist`, `event.buttons`, and `event.window_x`/`event.window_y`); a hovering tool reports to the
        node under it and a touching one to the node it touched down on until it lifts; it bubbles. `simulate`
        fires it; nothing real does yet.
        (0.6.7) Also `overwrite_change` (the user toggled a text input's overwrite
        mode with Insert; `event.old_value` and `event.new_value`).
        (0.5.7) Also `layout` (the node's laid-out size changed, or it was
        first laid out: `event.width`, `event.height`, and `event.old_value` /
        `event.new_value` as `(width, height)`; only a node with a listener is
        watched).
        All but `pointer_enter`/`pointer_leave`/
        `change`/`before_input`/`dismiss`/`scroll`/`animation_end`/`layout`/`selection_change`/`text_scroll`/
        `reorder_start`/`reorder`/`reorder_cancel` bubble to ancestors
        until a listener calls `event.stop()`. `handler` receives an
        `Event`, or nothing if it takes no parameters. Raises
        `ValueError` for an unknown event.
        (new) `claim_axis`, for `pan` only, says which pans the listener takes: `"both"`
        (the default), `"x"`, `"y"` or `"none"`. The direction is read once, when the touch
        passes the slop, from the larger part of its travel on the screen (a tie is
        horizontal; right-to-left does not mirror it). The nearest listener that takes it
        owns the pan: nothing scrolls, and with `"x"` or `"y"` the other part of `delta`,
        `total` and `velocity` is zero. A listener that does not take it gets one `pan` with
        `event.phase` `"cancelled"` and no other for that pan; if none takes it, the scroll
        view or virtual list under the finger scrolls. `swipe` is not affected. Any other
        value, or a value other than `"both"` with another event, raises `ValueError`.
        """
        ...
    def off(self, event: str) -> None:
        """M94: removes this node's listener for `event`, if any."""
        ...
    def capture_pointer(self) -> None:
        """M94: routes every later pointer event to this node until the
        button is released or `release_pointer()` is called."""
        ...
    def release_pointer(self) -> None:
        """M94: ends this node's pointer capture, if it holds it."""
        ...
    def __eq__(self, other: object, /) -> bool:
        """M94: equal when both handles name the same node."""
        ...
    def __hash__(self) -> int: ...
    def add_child(self, child: Node) -> None:
        """Appends `child` under this node, moving it if it's attached
        elsewhere. Raises if `child` would become its own ancestor (a
        cycle), or already belongs to a different `Window`.
        """
        ...
    def insert_child(self, index: int, child: Node) -> None:
        """M96: attaches `child` so that afterwards `children()[index] ==
        child`, moving it if it's already attached anywhere -- the
        keyed-reorder primitive. A moved node keeps its identity,
        listeners, focus, and running animations. `index` counts the
        children once `child` has left its old place; past the end raises
        `IndexError`."""
        ...
    def set_children(self, children: Sequence[Node]) -> None:
        """(0.5.10) Makes `children` this node's whole content, in that order, in one call. A
        listed node that is elsewhere moves here; a child no longer listed is detached as
        `remove()` detaches it. Open layers stay last. A node of another window, a duplicate,
        this node itself or one of its ancestors raises `ValueError` and changes nothing."""
        ...
    def children(self) -> list[Node]:
        """M96: this node's children, in order."""
        ...
    def parent(self) -> Node | None:
        """M96: this node's parent, or `None` for the root or a detached
        node."""
        ...
    def remove(self) -> None:
        """M96 (R5): detaches this node from its parent. It stays alive,
        and can be attached again, while any handle to it or to anything
        under it exists; then it's freed automatically. Focus inside it
        gets `unfocus` first and isn't moved anywhere; everything else --
        scroll offsets, text and selection, running animations -- is kept."""
        ...
    def destroy(self) -> None:
        """M96: frees this node and its whole subtree now, with their
        listeners; focus inside it gets `unfocus` first. Using a handle to a
        freed node raises `ValueError`."""
        ...

@disjoint_base
class Window:
    """One real OS window and the node tree painted into it. Add one or
    more to an `App`, then call `App.run()`.
    """

    def __new__(
        cls,
        width: int = 480,
        height: int = 200,
        title: str = "tess_re v2",
        decorations: bool = True,
        scheme: Literal["light", "dark", "auto"] | None = None,
        first_present: Literal["immediate", "on_ready"] | int | None = None,
        background: tuple[int, int, int, int] | None = None,
    ) -> Window:
        """Raises `ValueError` for a zero width or height. (0.5.0)
        `decorations=False` opens the window without the OS's title bar and
        borders, for the framework to draw its own. (0.6.11) `scheme` is the
        window's color scheme (see `set`); `None` follows the `App`'s.
        (0.6.11) `first_present` is when the first frame is presented:
        `"immediate"` (the default, `None`) as soon as it is drawn; `"on_ready"` not
        until `ready()` is called; an `int` of milliseconds (1 to 600000) is
        `"on_ready"` with a deadline, that long after the OS window was made.
        While it is held nothing is drawn or committed (so no unfinished frame, and no
        OS default background on macOS and Windows). Fixed at construction.
        `background` is the `(r, g, b, a)` every frame is cleared to before the scene
        paints; `None` is the scheme's `surface` role (nothing, for a `transparent` window).
        A bad `first_present` or `background` raises `ValueError`."""
        ...
    def ready(self) -> None:
        """(0.6.11) Tells a window made with `first_present="on_ready"` (or a deadline) that
        its first frame is complete: it is presented, and the window shown, now. Callable from
        a listener, a timer or `LoopHandle.call_soon`, before or after the window opens. A
        no-op on a window that presents immediately, on one already presented, and on
        every call after the first."""
        ...
    def build(self, spec: dict[str, Any]) -> tuple[Node, dict[str, Node]]:
        """(0.5.10) Makes a whole detached subtree from one nested description and returns
        `(root, nodes)`: the root and a dict of every node that has an `id`. A node is a dict
        with `kind` (required), `props` (what `create(kind, **props)` takes), `children` (a
        list of nodes) and `id` (a unique non-empty `str`). Everything is checked first, as
        `create` and `Node.set` check: a bad kind, property, key or id, or nesting over 256
        levels, raises `ValueError` naming the path (`spec.children[2].props`) and nothing is
        made. Attach the root with `add_child`."""
        ...
    def apply(self, changes: Sequence[tuple[Node, dict[str, Any]]]) -> None:
        """(0.5.10) Changes properties on many nodes in one call: a sequence of `(node, props)`
        pairs, each `props` what `node.set(**props)` takes. Every entry is checked first (a node
        of another window, a bad property): a bad one raises `ValueError` naming its index and
        changes nothing; then they apply in order, the later of two for one node winning."""
        ...
    def create(self, kind: str, **props: Any) -> Node:
        """M96: makes a detached node of `kind` -- `"box"`, `"text"`,
        `"text_input"`, (new) `"secret_input"`, `"image"`, `"path"`, `"svg"`, `"canvas"`,
        `"scroll_view"`, `"virtual_list"`, or `"terminal"` -- and applies `props`
        atomically, as `Node.set` does. Required: `text` for a text,
        `rgba`/`pixel_width`/`pixel_height` for an image, `data` for a
        path, `svg` (a `str` or `bytes` document) for an svg, `draw` for a
        canvas, `item_count`, `materialize`, and one of
        `item_extent`/`size_hint` for a virtual list, and `shell`, `cols`,
        `rows` for a terminal (which also takes `scrollback_lines`, at
        creation only, and (0.6.11) `escape_chord`, default
        `"ctrl+shift+escape"`, and `escape_chord_reverse`, default `None`:
        the chords that leave a focused terminal without sending the key to
        the shell). An svg also takes `svg_color` (what `currentColor`
        is) and `svg_images` (`{href: (rgba, width, height)}`, the raster
        pictures the document refers to: the framework decodes them, the
        engine never does). (0.5.10) `svg_time` is the seconds into the
        document's SMIL animation it is drawn at, animatable; `svg_duration`
        reads how long that runs (`None` when it loops for ever). Attach it with `add_child`; until it's attached it
        is freed once no handle points into it. Raises `ValueError` for an
        unknown kind or a bad property, creating nothing. See the
        Properties reference for every property.
        """
        ...
    def set_defaults(self, kind: str | Mapping[str, Mapping[str, Any]], **props: Any) -> None:
        """(0.6.11) Declares the baseline look of the nodes this window creates afterwards, once,
        so `create` and `build` need not repeat it. `kind` is a node kind (`"box"`, `"text"`,
        `"text_input"`, `"secret_input"`, `"image"`, `"path"`, `"svg"`, `"canvas"`, `"scroll_view"`,
        `"virtual_list"`, `"terminal"`) with its properties as keywords, or `"*"` for every kind
        (a `"*"` property a kind does not have is skipped for that kind), or a dict of kind to
        properties dict for a whole theme in one call: `set_defaults({"text": {...}, "*": {...}})`.
        Any property `create` takes works, layout ones included, and a terminal's
        `scrollback_lines`. A property a kind-specific default names must exist for that kind with
        a good value, or `ValueError` is raised and nothing is stored; `None` removes a default.
        A default is read when a node is created (`create`, and each node of `build`): nodes
        that already exist keep their properties. Strongest first: what `create` gets, this
        window's defaults for the kind, this window's `"*"`, the app's for the kind (`App.set_defaults`),
        the app's `"*"`, the engine's own."""
        ...
    def get_defaults(self, kind: str | None = None) -> dict[str, Any]:
        """(0.6.11) This window's own defaults (not its app's): `{property: value}` for `kind`
        (empty when none), or `{kind: {property: value}}` for all. A copy."""
        ...
    def clear_defaults(self, kind: str | None = None) -> None:
        """(0.6.11) Removes this window's defaults for `kind`, or all of them."""
        ...
    @property
    def root(self) -> Node:
        """M94: the window's root node -- a flex row with 16px padding and
        gaps, sized to the window."""
        ...
    def on(self, event: str, handler: Callable[..., object]) -> None:
        """M94: registers `handler` for a window event -- `resize`,
        `color_scheme`, `scale_factor`, `close_requested` (cancellable
        with `event.cancel()`), `closed`, (M99) the docking drag's
        `dock_target`/`dock_drop`/`dock_cancel` (0.6.12: Escape ended the drag), or (0.5.0) `maximized` and `active`,
        fired when the window is maximized or restored and when it gains
        or loses focus, and `titlebar_inset`, fired when the area the OS's
        window controls take over the content changes (macOS) -- and (0.5.1)
        `gpu_lost` (`reason`, `message`: the GPU was lost, and the run ends
        right after), `gpu_error` (`message`: the GPU reported an error,
        once per distinct message, and the draw was skipped) and
        `gpu_stalled` (`seconds`: a submitted frame hasn't completed, with
        `gpu_watchdog` on) -- replacing any earlier one.
        Raises `ValueError` for an unknown event.
        """
        ...
    def off(self, event: str) -> None:
        """M94: removes the window's listener for `event`, if any."""
        ...
    def after(self, ms: float, fn: Callable[[], object]) -> TimerHandle:
        """(0.5.6) Calls `fn` once, `ms` milliseconds from now, on the loop's
        thread. The window's clock runs it, so `advance(ms)` moves it, and it
        fires on the first frame at or after its time. An idle window sleeps
        until then instead of redrawing. A timer set before `App.run()` counts
        from when the window opens; one set on a window that closes is dropped."""
        ...
    def every(self, ms: float, fn: Callable[[], object]) -> TimerHandle:
        """(0.5.6) Calls `fn` every `ms` milliseconds (at least 1) until the
        handle is cancelled. It keeps its own beat, so it does not drift; a
        tick missed because the loop was busy is skipped, not replayed. An
        exception in `fn` is logged and the timer goes on."""
        ...
    def request_activation_token(
        self, callback: Callable[[str | None], object], app_id: str | None = None
    ) -> None:
        """(0.6.8) Asks the system for an activation token (`xdg_activation_v1` on
        Wayland, a startup-notification id on X11) and calls `callback(token)` on the loop's
        thread when it comes: `callback(None)` when there is none to give (no such protocol,
        the window not open, not Linux, or the request failed). Start the app you launch with
        `XDG_ACTIVATION_TOKEN` set to the token and the compositor can focus its window. Ask
        from the handler of the click or key that launches: the token names the last input of
        this app and a compositor ignores a stale one. `app_id` names the app being launched
        (a `LayerWindow` only). Works on a `Window` and a `LayerWindow`."""
        ...
    def export_handle(self) -> str | None:
        """The string an XDG portal takes as `parent_window`, so that its dialog is
        shown over this window: `"x11:<xid in hex>"` on X11, `"wayland:<handle>"` on Wayland
        (exported with `zxdg_exporter_v2`). `None` while the window is not open, for a
        `LayerWindow`, off Linux, and where the compositor has no `xdg_foreign`. The handle is made
        on the first call and kept: every call gives the same string until
        `release_export_handle` or the window's close, which revoke it on Wayland. Call it from
        the thread that runs the app. Feature-detect with `hasattr(window, "export_handle")`."""
        ...
    def release_export_handle(self) -> bool:
        """Revokes the handle `export_handle` made: on Wayland the compositor forgets
        it, and a dialog that had it as a parent loses the parent; the next `export_handle`
        makes a new one. `True` if there was one."""
        ...
    def activate(self, token: str) -> bool:
        """Asks the compositor to focus and raise this window for an XDG activation
        `token` (a notification's `activation-token`, a second launch's `XDG_ACTIVATION_TOKEN`
        or `DESKTOP_STARTUP_ID`): `xdg_activation_v1.activate` on Wayland, `_NET_STARTUP_ID` and
        `_NET_ACTIVE_WINDOW` on X11. `True` means the request was sent; the compositor decides
        whether to raise the window (a stale token only marks it as wanting attention). `False`
        when nothing was sent: the window is not open, it is a `LayerWindow`, the token is empty
        or over 1024 bytes, or the compositor has no `xdg_activation_v1`. Feature-detect with
        `hasattr(window, "activate")`."""
        ...
    def announce(self, text: str, politeness: str = "polite") -> None:
        """(0.6.9, TRE-REQ-021) Raises one live announcement for this window through the accessibility
        tree, with no node of yours: a screen reader reads `text`. `politeness` is `"polite"` (waits for the
        reader to finish) or `"assertive"` (interrupts). It works for a hidden module and for the same
        message twice running, which a live node cannot do (its name does not change); each call is
        one announcement, and removing duplicates is the caller's job. Nothing is heard unless a screen
        reader is connected. Also on `LayerWindow` and `PopupWindow`. Raises `ValueError` for an empty
        text or another politeness."""
        ...
    def minimize(self) -> None:
        """(0.5.0) Minimizes the window -- or, before `App.run()`, opens it
        minimized."""
        ...
    def center(self) -> bool:
        """(0.5.6) Centers the open window on its monitor. Returns `False`
        when it can't: not open yet, or the system doesn't let apps place
        windows (Wayland)."""
        ...
    def maximize(self) -> None:
        """(0.5.0) Maximizes the window -- or opens it maximized."""
        ...
    def restore(self) -> None:
        """(0.5.0) Restores a minimized or maximized window to its normal
        size; before `App.run()`, undoes `minimize()`/`maximize()`."""
        ...
    def close(self) -> None:
        """(0.5.0) Closes the window as if the user had: `close_requested`
        fires first, and a listener that cancels it keeps the window open.
        It happens on the loop's next turn, not during the call; a window
        that isn't open has nothing to close."""
        ...
    def set(
        self,
        *,
        title: str = ...,
        partial_redraw: bool = ...,
        show_damage: bool = ...,
        profile_nodes: bool = ...,
        glyph_cache: bool = ...,
        decorations: bool = ...,
        fullscreen: bool = ...,
        min_width: float = ...,
        min_height: float = ...,
        icon: tuple[bytes, int, int] | None = ...,
        resize_border: float = ...,
        system_menu: bool = ...,
        outline_when_inactive: bool = ...,
        titlebar_double_click: Literal["maximize", "minimize", "none", "event"] | None = ...,
        resize_cursors: dict[str, str] | None = ...,
        undecorated_shadow: bool = ...,
        gpu_watchdog: float | None = ...,
        present_mode: str = ...,
        dpi_scaling: bool = ...,
        transparent: bool = ...,
        blur_behind: bool = ...,
        click_through: bool = ...,
        x: float = ...,
        y: float = ...,
        always_on_top: bool = ...,
        resizable: bool = ...,
        skip_taskbar: bool = ...,
        touch_slop: float = ...,
        touch_target_slop: float = ...,
        gesture_long_press_ms: float = ...,
        gesture_tap_ms: float = ...,
        gesture_double_tap_ms: float = ...,
        gesture_double_tap_px: float = ...,
        gesture_swipe_speed: float = ...,
        gesture_swipe_px: float = ...,
        gesture_rotate_slop: float = ...,
        multi_click_ms: float = ...,
        multi_click_px: float = ...,
        drag_start_px: float = ...,
        pause_when_occluded: bool = ...,
        reduced_motion: bool | None = ...,
        scheme: Literal["light", "dark", "auto"] | None = ...,
        scheme_colors: dict[str, tuple[int, int, int, int]] | None = ...,
        background: tuple[int, int, int, int] | None = ...,
        layer_viewport_margin: float | tuple[float, float, float, float] | None = ...,
        layer_flip_threshold: float | None = ...,
        ime_offset: tuple[float, float] | None = ...,
    ) -> None:
        """M94: sets window properties -- `title`, and (0.4.0 M5)
        `partial_redraw`: `True` (the default) redraws only what changed
        each frame, `False` redraws the whole window every frame. A window
        whose surface can't be copied into always redraws in full, with a
        warning logged, whatever this says. (0.5.8) `False` also keeps no
        copy of the last frame, which is a window's worth of video memory
        (about 16 MiB for a 2400 x 1400 window, 32 MiB at 4K): set it before
        `App.run()` for a window that redraws all of itself anyway. (0.4.1) `show_damage`: `True`
        tints what each presented frame redrew -- its damage rects in
        magenta, a full redraw outlined in orange -- over the image, never
        the kept frame; off by default. (0.5.4) `profile_nodes`: `True` times each
        node the paint walk reaches, so `frame_stats()['profile']` can say where
        the scene-building time went; off by default (it costs two clock reads a
        node). (0.6.12) `layer_viewport_margin` (a number, or `(top, right, bottom, left)`; default 0) and
        `layer_flip_threshold` (pixels; default 0): the distance a flipped or shifted `show_layer` layer
        keeps from the window's edge and the extra room its preferred side needs, for every layer that sets
        none of its own (`None` sets 0). `ime_offset`: `(dx, dy)` layout pixels added to the caret box the
        input method places its candidate window at (default `(0, 0)`). (0.5.8) `touch_slop`: how far, in layout pixels, a finger may wander and still be
        a tap or a long press (default 10); `touch_target_slop`: how far from a node that
        listens for touches a touch still counts as on it (default 0, off). (0.6.12) The other
        thresholds, each defaulting to the value it always had: `gesture_long_press_ms` (500, more
        than 0), `gesture_tap_ms` (300, more than 0), `gesture_double_tap_ms` (300) and
        `gesture_double_tap_px` (30), `gesture_swipe_speed` (600 px/s) and `gesture_swipe_px` (40),
        `gesture_rotate_slop` (0.12 radians, 0 to pi); `multi_click_ms` (500) and `multi_click_px` (4):
        how quick and near presses make a double or triple click in text (the px is also the
        distance of a title-bar double click); `drag_start_px` (0, off): while the primary button is
        held, `pointer_move` listeners hear nothing until the pointer is that many pixels from the
        press. Milliseconds run to 3600000, distances to 1e6; anything else raises `ValueError`. (0.5.10)
        `pause_when_occluded`: whether a window the OS reports completely hidden
        (`get("occluded")`, X11 and macOS) draws nothing until it shows again (default
        `True`). (0.5.4)
        `glyph_cache`: `True` draws text from a cache of rendered glyph
        images instead of each glyph's outline: about four times cheaper to build, but
        the images are rasterized once and then placed, so edge pixels differ slightly
        from the default (the text is in the same place); off by default. (0.5.0) `decorations`: whether the
        OS draws the title bar and borders, live on an open window;
        `fullscreen`: borderless on the window's monitor; `min_width` and
        `min_height`: the smallest size the user can resize it to, 0 for
        none; `icon`: `(rgba, width, height)` -- straight-alpha RGBA8 bytes,
        `width * height * 4` of them -- or `None`, for the taskbar and
        window switcher on Windows and X11 (Wayland and macOS take the app's
        icon from its desktop file or bundle). Each applies live to an open
        window, or when `App.run()` opens it. `resize_border`: how many
        pixels along each edge of an undecorated window resize it -- a
        primary press there starts the resize and reaches no node, and the
        pointer shows a resize cursor; off while maximized or fullscreen,
        0 (the default) for none. `system_menu`: whether a secondary press
        on a `window_region="drag"` node (and, on Windows, Alt+Space on an
        undecorated window) opens the OS's window menu -- off by default,
        an opt-in on every platform for a framework that doesn't show its
        own. (0.6.12) `titlebar_double_click`: what a double-click on a
        `window_region="drag"` node does -- `None` (the default: the user's
        setting on macOS, maximize elsewhere), `"maximize"`, `"minimize"`,
        `"none"`, or `"event"` (nothing; the window fires `titlebar_double_click`
        with `x`, `y`). `resize_cursors`: a dict of `north`, `south`, `east`,
        `west`, `north_west`, `north_east`, `south_west`, `south_east` to a cursor
        name for the `resize_border` zones (left-out ones keep the stock
        `ns_resize`/`ew_resize`/`nwse_resize`/`nesw_resize`), or `None` for the
        stock map. `undecorated_shadow`: a `bool`, default `True`: whether an
        undecorated window keeps the OS's shadow (Windows only; stored and ignored
        elsewhere). `gpu_watchdog`: (0.5.1) seconds, greater than 0, after which a
        submitted frame that hasn't completed fires `gpu_stalled` -- once, and
        it only reports, since stuck GPU work can't be cancelled; `None`, the
        default, is off. `present_mode`: (0.5.4) `"vsync"` (the default) paces
        frames to the display; `"low_latency"` shows the newest frame at once
        where the surface allows (`Mailbox`), at the cost of rendering as fast
        as possible while something animates. Takes effect live. `dpi_scaling`:
        (0.5.4) `True` lays the window out in logical pixels and draws it at the
        display's `scale_factor`, so an app written at 1x looks the same size
        and crisp on a HiDPI screen; `width`, `height` and every pointer
        position are then logical. `False`, the default, leaves everything in
        physical pixels, for a framework that multiplies by `scale_factor`
        itself. Takes effect live. `transparent`: (0.5.4) `True` opens the window
        see-through -- the OS gives it an alpha channel, so a root `fill` with
        alpha below 255 (or `(0, 0, 0, 0)`) shows the desktop through it, for
        rounded or shaped frameless windows; only before `App.run()` (the OS
        fixes it when the window is made), a `ValueError` after. Read
        `get("transparent_active")` once open: `False` where the surface can't
        blend with the desktop and the window stays opaque. `blur_behind`:
        (0.5.4) asks the compositor to blur what is behind the window, where it
        can (Wayland with KDE's blur protocol, macOS; ignored elsewhere); live.
        `click_through`: (0.5.4) `True` makes the whole window ignore the pointer,
        so clicks, scrolls and hover reach what is behind it; live, and a
        `ValueError` where the platform can't. `x`, `y`: (0.5.6) the window's
        place on the desktop in logical pixels (not on Wayland), `always_on_top`,
        `resizable`, and `skip_taskbar` (Windows only); live, or at open.
        (0.6.11) `reduced_motion`: `True` or `False` makes the engine's own
        animations take no time or their normal time -- the scrollbar's fades,
        smooth scrolling (`scroll_smooth_ms`) and the scroll snap settle -- whatever
        the OS says; `None` (the default) follows the OS. `get("reduced_motion")`
        reads the window's own say, else the OS's.

        (0.6.11) `scheme`: the color scheme the engine's own defaults paint in --
        `"light"`, `"dark"`, or `"auto"` (follow the OS appearance flag `get("dark")`,
        light while it is unknown); `None` follows the `App`'s (`App(scheme=...)`), whose
        default is `"auto"`. It selects the baseline color of every default the engine
        draws for a node that sets no color of its own: a text's glyphs, a text input's
        text, placeholder, caret and selection, a scroll view's thumb, a terminal's
        foreground, cursor and selection. Live: a window that switches repaints. A node
        that sets a color is never changed. `get("scheme")` is what the window follows,
        `get("scheme_resolved")` is `"light"` or `"dark"`, `get("dark")` is still the OS
        flag. `scheme_colors`: `{role: (r, g, b, a)}` overrides of individual roles of
        the baseline (`tess_re.scheme_colors("light")` lists them), replacing the window's
        earlier overrides; `None` or `{}` clears them. An unknown role raises `ValueError`
        listing the valid ones; `get("scheme_colors")` is the whole resolved table.

        (0.6.11) `background`: the `(r, g, b, a)` every frame is cleared to before the scene
        paints over it, or `None` for the scheme's `surface` role (nothing, for a
        `transparent` window); live. `first_present` cannot be set (`ValueError`): it is
        given to the constructor."""
        ...
    @overload
    def get(self, name: Literal["first_present"]) -> Literal["immediate", "on_ready"] | int: ...
    @overload
    def get(self, name: Literal["first_presented"]) -> bool: ...
    @overload
    def get(self, name: Literal["background"]) -> tuple[int, int, int, int] | None: ...
    @overload
    def get(self, name: Literal["scheme"]) -> Literal["light", "dark", "auto"]: ...
    @overload
    def get(self, name: Literal["scheme_resolved"]) -> Literal["light", "dark"]: ...
    @overload
    def get(self, name: Literal["scheme_colors"]) -> dict[str, tuple[int, int, int, int]]: ...
    @overload
    def get(
        self,
        name: Literal[
            "width",
            "height",
            "scale_factor",
            "touch_slop",
            "touch_target_slop",
            "gesture_long_press_ms",
            "gesture_tap_ms",
            "gesture_double_tap_ms",
            "gesture_double_tap_px",
            "gesture_swipe_speed",
            "gesture_swipe_px",
            "gesture_rotate_slop",
            "multi_click_ms",
            "multi_click_px",
            "drag_start_px",
        ],
    ) -> float: ...
    @overload
    def get(self, name: Literal["layer_viewport_margin"]) -> tuple[float, float, float, float]: ...
    @overload
    def get(self, name: Literal["layer_flip_threshold"]) -> float: ...
    @overload
    def get(self, name: Literal["ime_offset"]) -> tuple[float, float]: ...
    @overload
    def get(self, name: Literal["title"]) -> str: ...
    @overload
    def get(self, name: Literal["partial_redraw"]) -> bool: ...
    @overload
    def get(self, name: Literal["partial_redraw_active"]) -> bool | None: ...
    @overload
    def get(self, name: Literal["dark", "reduced_motion", "high_contrast"]) -> bool | None: ...
    @overload
    def get(
        self,
        name: Literal[
            "show_damage",
            "profile_nodes",
            "glyph_cache",
            "decorations",
            "maximized",
            "minimized",
            "active",
            "occluded",
            "pause_when_occluded",
            "fullscreen",
            "system_menu",
            "outline_when_inactive",
            "undecorated_shadow",
            "native_controls",
        ],
    ) -> bool: ...
    @overload
    def get(self, name: Literal["titlebar_inset"]) -> tuple[float, float]: ...
    @overload
    def get(
        self, name: Literal["titlebar_double_click"]
    ) -> Literal["maximize", "minimize", "none", "event"] | None: ...
    @overload
    def get(self, name: Literal["resize_cursors"]) -> dict[str, str]: ...
    @overload
    def get(self, name: Literal["gpu_watchdog"]) -> float | None: ...
    @overload
    def get(self, name: Literal["present_mode"]) -> str: ...
    @overload
    def get(
        self,
        name: Literal[
            "dpi_scaling", "transparent", "blur_behind", "click_through", "always_on_top", "resizable", "skip_taskbar"
        ],
    ) -> bool: ...
    @overload
    def get(self, name: Literal["x", "y"]) -> float | None: ...
    @overload
    def get(self, name: Literal["transparent_active"]) -> bool | None: ...
    @overload
    def get(self, name: Literal["min_width", "min_height", "resize_border"]) -> float: ...
    @overload
    def get(self, name: Literal["platform"]) -> str: ...
    @overload
    def get(self, name: str) -> Any:
        """M94: reads `width`, `height`, `title`, `scale_factor` (`1.0`
        until `App.run()` opens the window), (M106) `dark`: the OS's
        current appearance, `True` for dark, `False` for light, or `None`
        where the platform can't say -- Linux reads it from the XDG
        settings portal, before `App.run()` too; macOS and Windows answer
        once the window is open -- `partial_redraw`, or (0.4.0)
        `partial_redraw_active`: whether the open window really redraws
        only what changed -- the setting, and a surface that allows it --
        `None` until `App.run()` opens the window -- (0.4.1)
        `show_damage`, or (0.5.0) `decorations`, `maximized`, `minimized`,
        and `active` (whether the window has focus) -- the open window's
        own answer, or before `App.run()` what it opens as -- `fullscreen`,
        `min_width`, `min_height`, `resize_border`, and `platform`: `"wayland"`, `"x11"`,
        `"windows"`, or `"macos"` (on Linux, the open window's own answer;
        before, the backend `winit` would pick) -- and `titlebar_inset`:
        `(height, width)`, the top-left area the OS's window controls take
        over the content, non-zero only for an undecorated macOS window
        outside fullscreen, and `native_controls`: whether those controls
        are shown (so the framework hides its own) -- and `gpu_watchdog`: the
        stall watchdog's limit in seconds, or `None` when it is off."""
        ...
    def show_layer(
        self,
        node: Node,
        anchor: Node | None = None,
        placement: str = "below",
        modal: bool = False,
        dismissible: bool = True,
        offset: tuple[float, float] = ...,
        flip: bool = True,
        viewport_margin: float | tuple[float, float, float, float] | None = None,
        flip_threshold: float | None = None,
        align: Literal["start", "center", "end", "left", "right"] | None = None,
        shift: bool | None = None,
    ) -> None:
        """M96: shows `node` over the window's content, above every layer
        already open. With `anchor`, it's placed against that node on the
        `placement` side (`"below"`, `"above"`, `"start"`, `"end"`),
        flipped or shifted to fit at every layout; without one it sits at
        its own `x`/`y`. (0.5.7) `placement` also takes `"top_start"`,
        `"top_end"`, `"bottom_start"`, `"bottom_end"` and `"center"`: the
        layer's center on that point of the anchor, never flipped or shifted.
        `offset=(dx, dy)` moves the point it attaches to, in the anchor's own
        coordinates (a scaled anchor scales it); `flip=False` keeps a side
        placement from flipping or shifting too. `"start"`, `"end"` and the start and end
        corners follow the anchor's resolved `direction` (in right to left, `"start"` is its right side and
        +x of `offset` goes left); `"left"`, `"right"`, `"top_left"`, `"top_right"`, `"bottom_left"` and
        `"bottom_right"` are the physical names. (0.6.12) `viewport_margin` (a number of pixels, or
        `(top, right, bottom, left)`) is the distance a flipped or shifted layer keeps from the window's
        edges and `flip_threshold` the free space beyond its size the preferred side needs to keep it;
        `None` (the default) follows `Window.set(layer_viewport_margin=, layer_flip_threshold=)` (both 0).
        `align` lines the layer up with the anchor's `"start"`, `"center"` or `"end"` edge (logical: below or
        above the anchor `"start"` is its right edge when the anchor resolves to right to left; (new) `"left"`
        and `"right"` are the physical edges), and `shift=False`
        stops it being moved inside the window (`None` follows `flip`). Once shown, `node.set`/`get` take
        `layer_viewport_margin`, `layer_flip_threshold`, `layer_align`, `layer_flip` and `layer_shift`.
        `modal` blocks input beneath it and moves focus
        into it; `dismissible` delivers `dismiss` to it on an outside press
        (which it consumes) or Escape (the topmost dismissible layer only).
        Events inside a layer stop at it, and it's its own Tab scope."""
        ...
    def hide_layer(self, node: Node) -> None:
        """M96: hides the layer `node`, detaching it (alive while held), and
        returns focus inside it to the node that held focus when it
        opened."""
        ...
    def measure_text(
        self,
        text: str,
        font_family: str = "Roboto",
        font_size: float = 16.0,
        font_weight: float = 400.0,
        font_style: str = "normal",
        letter_spacing: float = 0.0,
        line_height: float | None = None,
        max_width: float | None = None,
        wrap: str = "word",
        max_lines: int | None = None,
        overflow: str = "clip",
        font_features: dict[str, int | bool] | str | None = None,
        font_variations: dict[str, float] | str | None = None,
    ) -> tuple[float, float]:
        """M96: the `(width, height)` `text` takes, laid out exactly as a
        text node with these properties paints it -- wrapped within
        `max_width` when given, cut to `max_lines`, ended with "…" for
        `overflow="ellipsis"`. `font_features` and `font_variations` are as
        on a text node (a dict or a CSS-like string; `None` is none). For
        sizing a widget to its content."""
        ...
    def advance(self, ms: float) -> None:
        """M96: moves this window's time forward by exactly `ms`
        milliseconds, then runs animations, their `on_complete` callbacks,
        and layout at the new time -- headless tests, where `App.run()`
        renders no frames. The first call pins the window's clock at the
        real current time; `App.run()` returns it to the real clock."""
        ...
    def frame_stats(self, reset: bool = False) -> dict[str, Any]:
        """(0.5.4) What this window's frames cost, as a dict: `frames` (drawn
        since the window opened), `skipped` (passes that found nothing to draw),
        `last` (the last frame's stages, redraw kind and node count, or `None`)
        and `recent` (the last 240 frames: `fps`, `total_ms` and `cpu_ms` as
        `mean`/`p95`/`max`, `stage_ms` per stage -- `tick`, `layout`, `configure`,
        `prepare`, `acquire`, `draw`, `present` -- and how many `redraws` were `nothing`,
        `full` or `partial`). A frame dict (`last`, and the `frame` event's `stats`) also has (new)
        `start` and `end` (when the frame began and when presenting returned) and `input` (when the
        oldest input event since the previous drawn frame reached the engine, `None` if none did),
        in seconds on `time.monotonic()`'s clock (`CLOCK_MONOTONIC`): key-to-present is
        `end - input`. `acquire` and `present` are where the loop waits
        for the display; `cpu_ms` is a frame without them. `reset=True` clears
        the history after reading it. Nothing is recorded before `App.run()`
        opens the window. Also (0.5.4): `gpu_timing` (whether the adapter can time
        the GPU), a frame's `gpu_ms` (measured on one frame in sixteen and read back a few
        frames later, so `None` for the rest) and `recent["gpu_ms"]` (their mean), and `profile`: with
        `window.set(profile_nodes=True)`, the last frame's scene-building time by
        node kind and its slowest nodes (else `None`). (0.5.8) `memory`: the device's
        video memory, from the allocator when this is called -- `allocated_bytes`,
        `reserved_bytes`, `blocks` and `largest` (the five biggest allocations as
        `{"name", "bytes"}`) and `shared_device` (windows share one GPU device, so the numbers cover
        all of them); `None` before the window opens or where the backend cannot say.
        (New) `last_damage` and `last_damage_kind`: what the last presented frame redrew, as
        `"none"`, `"rects"` (`last_damage` is the list of `(x, y, w, h)` rects, in logical window coordinates like `dump_tree`'s `rect`) or
        `"full"` (the list is empty); `last_damage_kind` is `None` before the first frame."""
        ...
    def dump_tree(
        self,
        root: Node | None = None,
        max_depth: int | None = None,
        include: str | Sequence[str] | None = None,
        max_nodes: int = ...,
    ) -> dict[str, Any]:
        """(New) The node tree under `root` (default the window's root) as nested dicts of plain
        Python values, for a developer inspector. Each node has `id` (`Node.id`), `kind`, `rect`
        (`(x, y, w, h)` in window coordinates after layout, scroll and transforms), `visible`,
        `focused`, `focusable`, `enabled` and `children`. `max_nodes` defaults to 50000. `include` (default none) adds `"props"` (the properties that
        differ from a fresh node of the kind), `"layout"` (the effective layout style),
        `"a11y"` (`role`, `name`, `description`, `value`, `states`, `set_size`, `position_in_set`,
        `level`, from the accessibility tree builder; `None` for a node it leaves out) and
        `"state"` (`hovered`, `hover_within`, `pressed`, `press_within`, `captured`). The top
        dict has `truncated` and `node_count`; a node cut by `max_depth` or `max_nodes` has
        `truncated: True` and `child_count`. Lays out first, like a frame; changes no property."""
        ...
    def pick(self, x: float, y: float, all: bool = False) -> Node | list[Node] | None:
        """(New) The node input at window point `(x, y)` reaches, found as a pointer event finds it,
        or `None`; with `all=True` the list from that node up to the root (empty when none).
        Changes nothing: no hover, no events."""
        ...
    def stats_handle(self) -> StatsHandle:
        """(0.5.4) A handle any thread can use to read this window's frame
        statistics (`handle.read()`) without waiting for the event loop. Make
        it on the loop's thread, then pass it on."""
        ...
    def start_trace(self, path: str) -> None:
        """(0.5.4) Writes every frame this window draws from now on to `path` as a
        Chrome / Perfetto trace (open it at ui.perfetto.dev or `chrome://tracing`):
        a slice for each frame with its stages inside, and the GPU's time on a
        second track once it is read back. Raises `OSError` if the file can't be
        created and `ValueError` if a trace is already running."""
        ...
    def stop_trace(self) -> int:
        """(0.5.4) Closes the trace `start_trace` opened and returns how many frames
        it holds (`0` if none is running). Raises `OSError` if writing failed."""
        ...
    def snapshot(
        self,
        width: float | None = None,
        height: float | None = None,
        scale: float | None = None,
        time: float = 0.0,
        node: Node | None = None,
    ) -> tuple[bytes, int, int]:
        """(0.5.4) What the window draws, as `(rgba, width, height)`:
        straight-alpha RGBA8 bytes, `width * height * 4` of them, top row first.
        Rendered offscreen from the window's tree, so it works before
        `App.run()` and with no display. `width` and `height` are logical
        pixels and default to the window's; `scale` (default the window's,
        `1.0` before it opens or with `dpi_scaling` off) multiplies them into
        the pixels returned; `time` is the clock an animated shader sees as
        `frame.time`. Animations are drawn at their current values. Save it
        with `tess_re.write_png`. Raises `ValueError` for a size or scale that
        isn't greater than 0, and `RuntimeError` with no GPU or for a size
        the GPU can't render. It can be called from a listener, a timer or any
        other callback; only from inside a snapshot of this window (a virtual
        list's `materialize` or a listener it fires) does it raise `RuntimeError`,
        as does `snapshot_pages`.

        (new) With `node`, that node alone is drawn, as if it were the whole window: at its own
        size however tall, with what its ancestors clip or scroll left out, so a document taller
        than the window is in one image. The window is laid out at `width` first, if given;
        `height` is a `ValueError` with `node`. A node taller than one GPU texture is drawn in
        tiles and stitched; more than 1 GiB of pixels is a `RuntimeError` (use `snapshot_pages`).
        A backdrop blur inside the node is not drawn."""
        ...
    def snapshot_pages(
        self,
        node: Node,
        page_height: float,
        width: float | None = None,
        scale: float | None = None,
        time: float = 0.0,
    ) -> list[tuple[bytes, int, int]]:
        """(new) `node` cut into pages of `page_height` logical pixels, as a list of
        `(rgba, width, height)` like `snapshot`, top page first; every page is `page_height *
        scale` pixels tall and the node's width, and a page that ends early is clear below its
        content. A page ends between blocks (where a descendant of the node, down to six levels,
        ends or begins) so a paragraph or a card is not sliced through, as late as fits, if
        that leaves the page at least a quarter full; a block that fits a page moves whole to
        the next, one taller than a page is cut between its own children, and where there is no
        such place the page ends at its last row. Each page is drawn as `snapshot(node=...)`
        draws a node, and `width`, `scale` and `time` mean what they do there. Save the list
        with `tess_re.write_pdf`. Raises `ValueError` for a `page_height` that isn't greater than
        0 or a node of another window, and `RuntimeError` for no GPU, a node with no area, or
        more than 1 GiB of pixels."""
        ...
    def simulate(self, event: str, node: Node | None = None, **fields: Any) -> None:
        """M94: delivers a synthetic event exactly as real input would,
        for headless tests. Pointer events (`pointer_down`, `pointer_up`,
        `pointer_move`, `pointer_enter`, `click`, `secondary_click`,
        `wheel`) aim at `node`'s center, at `x`/`y` local to `node`, or at
        window-space `x`/`y`; `button` and `delta_x`/`delta_y` where they
        apply. `pointer_leave` moves the pointer out of the window.
        `key_down`/`key_up` take `key` and `repeat`; `input` takes `text`;
        (0.5.6) `ime_preedit` takes `text` (empty ends it) and `cursor`;
        (new) `secret_char` takes `text` and types each of its characters the way a session-lock
        surface's keyboard does: a key press named `character`, the character in the engine's own
        carrier to the focused `secret_input` (dropped if none has focus), the key release. A listener
        hears the keys and an `input` with `length`, never a character;
        `focus`/`unfocus` take `node`; `a11y_action` takes `node`, `action`
        (`increment`, `decrement`, `expand`, `collapse`,
        `scroll_into_view`, `set_value`), and `value`. `shift`/`ctrl`/`alt`/`meta` hold
        modifiers. Window events: `resize` (`width`, `height`),
        `color_scheme` (`dark`), `scale_factor` (`scale_factor`),
        `close_requested`, `closed`, and (0.5.0) `maximized` (`maximized`)
        and `active` (`active`), which set the window's state and fire only
        when it changes, as the live window does -- and before `App.run()`,
        `maximize()`, `restore()`, and `minimize()` change it with no event,
        so simulating the state you are already in fires nothing -- and
        `titlebar_inset` (`height`, `width`), likewise -- and (0.5.1)
        `gpu_lost` (`reason`, `message`), `gpu_error` (`message`) and
        `gpu_stalled` (`seconds`), which deliver the event to its listener
        with no GPU involved. (new) The typed drag events `drag_enter`, `drag_over`, `drag_leave`
        and `drop` take `mimes` (list of MIME `str`), `data` (`{mime: bytes}`, bytes only, 64 MiB in
        all), `actions` (default `("copy",)`) and `position=(x, y)` in window coordinates (or `node`/`x`/`y`
        as for a pointer): a drag starts with the first event that names `mimes` or `data`, and the
        rest of it needs none. A drop whose payload holds a `text/uri-list` also fires `file_hover`
        / `file_drop` with its `file:` paths. A bad name, count (64), size or action raises
        `ValueError`. (new) `drag_end` takes `action` (`"copy"`, `"move"` or `"none"`) and fires the
        window's `drag_end` as a finished `start_drag` does. (new) `tablet` takes `phase` (required:
        `"proximity_in"`, `"down"`, `"move"`, `"up"` or `"proximity_out"`), `tool` (default `"pen"`),
        `pressure`, `tilt_x`, `tilt_y`, `distance` and `twist` (default 0), `buttons` (a list of `"tip"`,
        `"barrel"`, `"barrel2"`) and `node`/`x`/`y` for the position as for a pointer; a value out of range,
        an unknown name or a missing `phase` raises `ValueError`. Unknown events or fields raise `ValueError`.
        """
        ...
    @property
    def modal_passes_upper_layers(self) -> bool:
        """Always `True`: a layer shown after a `modal` one gets presses, as it gets all
        other input. Only what is under the modal layer is blocked. Feature-detect with `hasattr(window, "modal_passes_upper_layers")`."""
        ...
    @property
    def drag_accepted(self) -> tuple[str, str] | None:
        """(new) The `(mime, action)` the app last accepted with `event.accept(...)` in a `drag_over`
        handler, or `None`: nothing accepted since the last `drag_over`, or no drag. It survives a
        `drop`. On Wayland this is what the engine answers the compositor with."""
        ...
    def start_drag(
        self,
        payload: Mapping[str, bytes],
        actions: Sequence[str] | None = None,
        image: tuple[int, int, bytes] | Node | None = None,
        hotspot: tuple[int, int] | None = None,
    ) -> bool:
        """(new) Starts dragging `payload` (a dict of MIME type to `bytes`) out of this window, so
        another app can take it; `True` once the compositor has taken the drag. Only from inside a
        `pointer_down` or `pointer_move` handler, while the pointer button is held (on Wayland,
        with a data device manager of version 3; on X11 an XDND source, see below): anywhere else, in a
        headless window and in a `LayerWindow` it returns `False`, and so it does for a payload the clipboard's rules
        refuse (a type outside `image/png`, `text/plain;charset=utf-8`, `text/plain` and
        `text/uri-list`, more than 8 types or 64 MiB, a repeated type, no type) and while another
        drag started here is still running. `actions` is a list of `"copy"` and/or `"move"` (default
        `("copy",)`); `image` is `(width, height, rgba_bytes)`, at most 256 by 256 and exactly
        `4 * width * height` bytes, drawn at the pointer with the pixel `hotspot` (default
        `(0, 0)`) under it (the compositor's own icon without one; **on X11 `image` and `hotspot`
        are ignored**, and a payload type over what one X request carries, about 16 MiB, makes it
        return `False`; the window keeps hearing the pointer's moves during an X11 drag).
        `image` may instead be a `Node` of this window: its box is rendered offscreen at scale 1 (the
        `Window.snapshot` path, so it needs a GPU adapter, a software one will do), cut out of the window
        and, if over 256 by 256, shrunk to fit with a box filter, the aspect kept (nothing is refused for
        size; not drawn on X11). With a node, `hotspot` is in the node's own pixels (scaled with the icon; a
        rotated or mirrored node is its bounding box, counted from that corner) and defaults to where the
        pointer is inside the node; what other nodes cover or clip is part of the image.
        **On X11 the payload is readable by any local X client from the drop until the drag ends**
        (the X server cannot tell who asks; same as the X clipboard): never put a secret in it. `ValueError` for arguments of
        the wrong shape: a `payload` that is not a dict of `str` to `bytes`, a bad or empty
        `actions` (or `"link"`: Wayland has none), a bad `image` (or a node of another window, or one with no area in the window) or `hotspot`. A drag that starts takes
        the press: the pressed node hears `pointer_cancel`, and the release reaches no listener.
        The types are announced to every window the pointer passes over; the bytes are sent only
        after the drop (a target that reads while hovering gets nothing), so do not put a secret in
        a payload. The window then hears `drag_end` once; its `event.action` is `"copy"` or `"move"`
        (a `"move"` only reports that the target asked for the data to be moved: **the app deletes
        its own data**, and it is no guarantee of delivery beyond this: a transfer that was cut
        short or refused ends `"none"`) or `"none"` for a drag that was cancelled, dropped where
        nothing took it, never taken by the compositor, or refused."""
        ...
    # -- size and clipboard ----------------------------------------------
    def resize(self, width: int, height: int) -> None:
        """Sets the window's size from code; the root's layout box
        follows. Fires no `resize` event (`simulate("resize", ...)` does).
        A live OS resize updates the same size."""
        ...
    def read_clipboard(self) -> str | None:
        """M100: the OS clipboard's text, or `None` when it holds no text or
        can't be reached (a headless environment may have no clipboard
        service; logged, never raised)."""
        ...
    def write_clipboard(self, text: str) -> bool:
        """M100: puts `text` on the OS clipboard; `False` when it can't be
        reached (logged, never raised)."""
        ...

    # -- docking ----------------------------------------------------------
    def add_dock_zone(self, side: str, container: Node, size: float) -> None:
        """`side` is one of `"left"`, `"right"`, `"top"`, `"bottom"`,
        `"center"`.
        """
        ...
    def dock_panel(self, side: str, panel: Node) -> None:
        """Docks `panel` into `side`'s zone and shows it. A panel docked in
        another zone moves, as a drag would move it: its old zone stops
        listing it and shows another of its panels."""
        ...
    def set_active_panel(self, side: str, index: int) -> None:
        """M99: shows the `index`th panel docked in `side`'s zone (was
        `set_active_tab`). Raises `ValueError` for an index out of range.
        """
        ...
    def start_panel_drag(self, panel: Node) -> None:
        """M99: starts dragging `panel`, a docked panel -- call it from the
        framework's own drag handle's `pointer_down`. While the pointer
        moves, the `dock_target` window event reports the zone under it;
        the primary button's release moves the panel there and reports
        `dock_drop`. Escape cancels the drag (0.6.12): the panel stays, and
        `dock_cancel` fires. Raises `ValueError` if `panel` isn't docked.
        """
        ...
    def undock_panel(self, panel: Node) -> None:
        """M105: takes `panel` out of docking -- out of its zone's panels,
        whose later indexes shift down, and off the tree. If it was
        shown, the zone shows the next panel, else the previous, else
        nothing. A drag of it in progress is cancelled. It stays alive
        while a handle to it exists, so `dock_panel` can dock it again,
        as after `remove()`. Raises `ValueError` if `panel` isn't docked.
        """
        ...

@final
class LayerWindow(Window):
    """(0.5.8) A window whose Wayland role is a layer surface: a bar, a panel, a dock or an
    OSD that the compositor places (an edge, a stacking layer, a size, margins) and that
    can reserve screen space. It is a `Window` in every way that makes sense (`root`,
    `create`, `show_layer`, `after`, `every`, `on`, `simulate`, `advance`, `snapshot`,
    `close`) and is opened by `App.run()` like one.

    ```python
    bar = LayerWindow("tesserae-shell.bar", layer="top", anchor=("top", "left", "right"),
                      size=(0, 32), exclusive_zone=32)
    app.add_window(bar)
    ```

    `namespace` says what the surface is for. `layer` is `"background"`, `"bottom"`,
    `"top"` or `"overlay"`. `anchor` is a sequence of edge names (`"top"`, `"bottom"`,
    `"left"`, `"right"`). `size` is `(width, height)` in logical pixels, or (unreleased, TRE-REQ-022) `"content"` for an axis, which
    makes the surface the size of what is in it, the root's padding included, followed as the content changes
    (see `min_size` and `max_size`, which clamp it); a 0 stretches
    between the two edges anchored on that axis, which must both be in `anchor`.
    `exclusive_zone` is how many pixels to reserve along the anchored edge (0 reserves
    none, -1 ignores other surfaces' zones). `exclusive_edge` is which anchored edge a
    corner-anchored surface's zone is for (`anchor=("top", "right")` with `exclusive_edge="top"`
    reserves from the top); it needs layer-shell version 5 (older: a `warning`, the edge
    ignored) and cannot be cleared once set. `margin` is `(top, right, bottom, left)`, or
    one number for all four; a negative margin is accepted. `keyboard` is `"none"`,
    `"on_demand"` or `"exclusive"`. `output` is an `Output` (from `App.outputs()`) or a connector name such as
    `"DP-1"`; `None` picks the output at (0, 0), or the first by name, the same on every run.
    `input_region` is where the compositor delivers pointer and touch input: `None` (the
    whole surface), `[]` (nothing; clicks fall through), `"auto"` (the shapes of the drawn,
    hit-testable nodes, rounded corners included) or a list of `(x, y, width,
    height)` rectangles in logical pixels, rounded outward, at most 256. `click_through=True`
    is `input_region=[]`; saying both with different meanings raises.

    (0.6.12) `first_present` (`"immediate"`, the default; `"on_ready"`; or an `int` of
    milliseconds, 1 to 600000) holds the first present until `ready()` (or until that long after
    the surface's first configure): a layer surface is mapped by its first buffer, so until then
    the compositor shows nothing and reserves no `exclusive_zone`. Fixed at construction.
    `background` is the `(r, g, b, a)` every frame is cleared to; `None` clears to nothing.

    The protocol's errors raise `ValueError` naming the key, before anything is sent to
    the compositor. It raises `UnsupportedPlatform` where there is no layer shell (X11,
    GNOME's Mutter, Windows, macOS); with no display at all it can be built and driven
    headless (`simulate`, `advance`, `snapshot`), though not opened. A stretched axis is
    1920 or 1080 logical pixels headless, until `resize` says otherwise. The root has no
    padding, and layout is in logical pixels, drawn at the surface's scale.

    Events: `configure` (`width`, `height`, logical), `closed` (`event.reason`:
    `"compositor"`, `"output_removed"` or `"app"`), `output_changed` (`event.output`) and
    `warning` (`event.key`, `event.message`: a zone the protocol would ignore), `moved`
    (`event.margin`: the final `(top, right, bottom, left)` after a `window_region="drag_margin"`
    drag), besides the
    window events that apply (`resize`, `close_requested`, `scale_factor`, ...).
    """

    def __new__(
        cls,
        namespace: str,
        *,
        layer: Literal["background", "bottom", "top", "overlay"] = ...,
        anchor: str | Sequence[str] | None = ...,
        size: tuple[int | Literal["content"], int | Literal["content"]] | None = ...,
        min_size: tuple[int | None, int | None] | None = ...,
        max_size: tuple[int | None, int | None] | None = ...,
        exclusive_zone: int | None = ...,
        exclusive_edge: Literal["top", "bottom", "left", "right"] | None = ...,
        margin: int | tuple[int, int, int, int] | None = ...,
        keyboard: Literal["none", "on_demand", "exclusive"] = ...,
        output: str | Output | None = ...,
        input_region: Literal["auto"] | Sequence[tuple[float, float, float, float]] | None = ...,
        click_through: bool | None = ...,
        scheme: Literal["light", "dark", "auto"] | None = ...,
        first_present: Literal["immediate", "on_ready"] | int | None = ...,
        background: tuple[int, int, int, int] | None = ...,
    ) -> LayerWindow: ...
    def set(self, **props: Any) -> None:
        """Sets properties; the layer ones (`layer`, `anchor`, `size`, `exclusive_zone`,
        `margin`, `keyboard`, `input_region`, `click_through`) in one commit, with the keys `Window.set` shares that mean
        something to a placed surface. Raises `ValueError`, changing nothing, for a bad
        value, for a window key that means nothing here (`title`, `decorations`,
        `maximized`, `fullscreen`, `resize_border`, `system_menu`, `min_width`,
        `min_height`, `icon`, `x`, `y`, `always_on_top`, `resizable`, `skip_taskbar`,
        `blur_behind`) and for `namespace` and `output`, which only the constructor
        takes."""
        ...
    def animate(
        self,
        property: Literal["margin_top", "margin_right", "margin_bottom", "margin_left"],
        to: float,
        duration_ms: int = 0,
        easing: str | tuple[float, float, float, float] | tuple[str, float] | None = None,
        on_complete: Callable[[], object] | None = None,
    ) -> None:
        """Moves one margin to `to` pixels from where it is now, in the engine: one small
        commit per step and no Python until `on_complete` (called once). Same `duration_ms`,
        `easing` and `on_complete` as `Node.animate`; the root gets `animation_end`.
        Retargeting starts from the current value; `set(margin=...)` cancels. Only the four
        margins animate (a surface's size and `exclusive_zone` are step changes), anything
        else raises `ValueError`. `advance(ms)` runs it headless."""
        ...
    def get(self, name: str) -> Any:
        """Reads a layer setting (`namespace`, `layer`, `anchor`, `size`, `exclusive_zone`,
        `exclusive_edge`, `margin`, `keyboard`, `output`) or anything `Window.get` reads."""
        ...
    def close(self) -> None:
        """Closes the surface on the loop's next turn: `close_requested` first (a listener may
        cancel it with `event.cancel()`), then `closed` with reason `"app"`. Called before the
        compositor has made the surface (the app running, the surface not yet configured), the close is
        remembered and made the moment it exists, so the surface never lingers (0.6.8, TRE-REQ-019)."""
        ...

@final
class LockWindow(Window):
    """(New) One output's lock screen: a `Window` whose Wayland role is a session-lock surface.
    Made by the `make_window(output)` function `App.lock_session` calls on the loop's thread,
    once per output; never added to an app. The compositor sizes it to the output. The tree,
    `simulate`, `advance` and `snapshot` work headless, as for a `LayerWindow`.

    It has no position, anchor, layer, margin, keyboard mode or exclusive zone, no popups
    (`PopupWindow` refuses it as a parent; show menus with `show_layer`), and it refuses the
    clipboard (`read_clipboard` returns `None`, `write_clipboard` returns `False`, and the copy,
    cut and paste shortcuts do nothing), drag-out and file drops. `output` is the `Output` the
    factory was given (or a connector name, or `None` headless).
    """

    def __new__(
        cls,
        output: str | Output | None = ...,
        *,
        scheme: Literal["light", "dark", "auto"] | None = ...,
    ) -> LockWindow: ...
    def set(self, **props: Any) -> None:
        """As `Window.set` for the keys that mean something to a lock surface. Raises
        `ValueError`, changing nothing, for a window key that means nothing here, for any layer
        setting (`layer`, `anchor`, `size`, `exclusive_zone`, `margin`, `keyboard`,
        `input_region`, `click_through`), and for `transparent`, `namespace` and `output`."""
        ...
    def get(self, name: str) -> Any:
        """Reads `output` (the connector name, or `None`) or anything `Window.get` reads."""
        ...
    def close(self) -> None:
        """Always raises `LockStateError`: a lock window ends with the unlock, or with the
        process."""
        ...

@final
class SessionLock:
    """(New) The session lock an `App` asked for with `App.lock_session`: its state, its events
    and the one way to release it. Dropping it, the app or the windows never unlocks: a
    process that dies or exits leaves the session locked.
    """

    @property
    def state(self) -> Literal["pending", "locked", "unlocking", "unlocked", "finished", "ended", "unlock_unconfirmed"]:
        """`"pending"` until the compositor says `locked`; `"locked"`; `"unlocked"` after a
        confirmed unlock; `"finished"` when the compositor refused before `locked`;
        `"ended"` when it ended a held lock (nobody authenticated); `"unlocking"` while an unlock is sent
        and not confirmed; `"unlock_unconfirmed"`."""
        ...
    def on(self, event: Literal["locked", "finished"], handler: Callable[..., object]) -> None:
        """`on("locked", fn)`: `fn()` once the session is locked and this client's frames are
        on every output: the only safe point to suspend or proceed. `on("finished", fn)`:
        `fn(reason)` (or `fn()`) once, when the lock is over without being held: `"refused"`
        (before `locked`; after the retries of recovery mode) or `"ended"`. The loop ends right
        after it. One handler per event; register before `run()`. An exception a handler raises
        is logged and changes nothing. Raises `ValueError` for another event and `TypeError` for
        a handler that is not callable."""
        ...
    def unlock(self) -> None:
        """Unlocks the session: call it only after authenticating the user, from the loop's
        thread, while `state` is `"locked"`. Blocks until the compositor confirmed (a few
        seconds at most, GIL released). Raises `LockStateError` (nothing sent) in any other
        state or thread and `UnlockUnconfirmed` when the compositor did not confirm: the
        session may be locked, and the process leaves with status 70 so a supervisor locks
        again. After a confirmed unlock the process leaves with status 0 as soon as the loop
        turns, with no Python finalization: flush what you must write first."""
        ...

class LockError(RuntimeError):
    """The session lock cannot be asked for, or was refused: this app has windows, or the
    compositor has no `wp_viewporter`. Nothing was sent to the compositor."""

class LockStateError(LockError):
    """An operation the lock's state does not allow (`unlock()` before `locked`, or from
    another thread). Nothing was sent."""

class UnlockUnconfirmed(LockError):
    """`unlock()` was sent and the compositor did not confirm: the session may be locked."""

def lock_exit_status() -> int | None:
    """The status a locker leaves with, per the sysexits table: `0` after a confirmed unlock,
    `64` a refusal or failed precondition, `65` the compositor ended the lock, `70` anything
    that may have left the session locked. `None` while no lock was requested."""
    ...

def lock_exit(code: int = 70) -> NoReturn:
    """Ends the process now with `code`, unless the lock decides first: a lock that may be
    held gives 70 and a confirmed unlock 0, whatever `code` says. `_exit`: no Python
    finalization, no atexit, no request to the compositor (stdout and stderr are flushed
    first). The way for a locker to leave; `sys.exit` is not."""
    ...

@final
class PopupWindow(Window):
    """(0.5.8) A menu or flyout the compositor places next to a rectangle of its parent: a window whose
    Wayland role is `xdg_popup`, parented to a `LayerWindow` (a tray menu off a 32 px bar) or to another
    `PopupWindow` (a submenu). It is menu-sized, so it costs about a bar's worth of memory, not a whole
    output's, and the compositor flips and slides it to stay on screen.

    ```python
    menu = PopupWindow(bar, size=(180, 120), anchor_rect=(100, 0, 60, 32),
                       anchor="bottom_left", gravity="bottom_right",
                       constraint_adjustment=("flip_y", "slide_x"))
    menu.root.set(fill=(0x2B, 0x29, 0x30, 0xFF))
    menu.on("closed", lambda e: print(e.reason))   # "dismissed" on an outside click
    app.add_window(menu)       # from a click handler, with `bar` already open
    ```

    `parent` must be a `LayerWindow` or `PopupWindow` that is open when the popup is added to the app;
    otherwise `closed` arrives with reason `"failed"`. `size` is `(width, height)` in logical pixels,
    fixed for the popup's life. `anchor_rect` is `(x, y, width, height)` in the parent's coordinates;
    `anchor` is the point on that rectangle the popup attaches to and `gravity` the direction it
    extends (`"none"`, `"top"`, `"bottom"`, `"left"`, `"right"`, `"top_left"`, `"bottom_left"`,
    `"top_right"`, `"bottom_right"`). `constraint_adjustment` is what the compositor may do to keep it
    on screen: `"slide_x"`, `"slide_y"`, `"flip_x"`, `"flip_y"`, `"resize_x"`, `"resize_y"` (a name or a
    sequence; the default is `("flip_y", "slide_x")`, and `()` asks for none). `offset` is a fixed `(x, y)` shift after
    placement. `grab=True` (the default) gives the popup the pointer and keyboard, so a click outside
    it ends it with `closed`, reason `"dismissed"`; the click is the popup's, not the
    window's below. Escape is not handled by the engine: KWin delivers it to the grabbing popup as a
    key (close the popup from a `key_down` handler), sway keeps the keyboard on the layer surface below.

    `geometry=(x, y, width, height)` (0.6.3, #266) is the popup proper, in the popup's own pixels, when
    the surface is bigger: a transparent margin that holds a shadow. The compositor places and keeps
    on screen that rectangle and ignores the rest, so `anchor_rect`, `anchor`, `gravity`, `offset` and
    the flip and slide refer to the body, and `configure`'s `x` and `y` are the body's. It must lie
    inside `size`; the default is the whole surface. A compositor that resizes the popup resizes the
    body: the surface follows with the same margins.

    `edge_margin` (0.6.12, constructor only) is the clearance, a whole number of pixels or `(top, right,
    bottom, left)`, the compositor keeps between the body and the output's edge when it flips or slides
    the popup (default `None`: 0). It is taken from the transparent room around `geometry`, so a side
    with less gets what there is (`get("edge_margin_applied")`) and a popup without `geometry` gets none;
    `get("edge_margin")` reads the request.

    `input_region` (0.6.5, #282) is where the compositor delivers pointer and touch input, as in a
    `LayerWindow`: `None` (the default: the whole surface), `[]` (nothing), or rectangles
    `[(x, y, width, height), ...]` in the popup's own logical pixels, at most 256; or the string
    `"geometry"` for the body. A click outside it, in a shadow margin say, reaches the window below.
    Unlike the other settings it can change after the popup is made: `popup.set(input_region=...)`.
    There is no `"auto"` here.

    (0.6.12) `first_present` (`"immediate"`, `"on_ready"` or milliseconds, as in `LayerWindow`) holds the
    popup's first present until `popup.ready()` or the deadline; an `xdg_popup` is mapped by its first
    buffer, so until then it is not shown and, with `grab=True`, does not take the pointer or keyboard.
    Its parent is not blocked. If the parent closes while the popup is held (or open), the popup is
    closed first: `closed` arrives with reason `"dismissed"`. `background` is the `(r, g, b, a)` every
    frame is cleared to; `None` clears to nothing.

    The popup is a window like any other: its nodes, events, listeners, animation and input method
    work as in a `LayerWindow`. `configure` reports `width`, `height` and, for a popup, `x` and `y`:
    where the compositor put it, in its parent's coordinates, after any flip or slide. Errors raise
    `ValueError` before anything is sent; `UnsupportedPlatform` where there is no Wayland compositor
    with the layer shell. The popup's own settings cannot be changed after it is made."""

    def __new__(
        cls,
        parent: LayerWindow | PopupWindow,
        *,
        size: tuple[int, int],
        anchor_rect: tuple[int, int, int, int],
        anchor: Literal["none", "top", "bottom", "left", "right", "top_left", "bottom_left", "top_right", "bottom_right"] = ...,
        gravity: Literal["none", "top", "bottom", "left", "right", "top_left", "bottom_left", "top_right", "bottom_right"] = ...,
        constraint_adjustment: str | Sequence[str] | None = ...,
        offset: tuple[int, int] | None = ...,
        grab: bool = ...,
        geometry: tuple[int, int, int, int] | None = ...,
        edge_margin: int | tuple[int, int, int, int] | None = ...,
        input_region: Sequence[Sequence[float]] | Literal["geometry"] | None = ...,
        scheme: Literal["light", "dark", "auto"] | None = ...,
        first_present: Literal["immediate", "on_ready"] | int | None = ...,
        background: tuple[int, int, int, int] | None = ...,
    ) -> PopupWindow: ...
    def set(self, **props: Any) -> None:
        """Sets `input_region` and the window keys a popup shares (`touch_slop`, `partial_redraw`,
        ...). The popup's other settings can only be given to the constructor, and the keys that mean nothing to a popup
        (`title`, `decorations`, `x`, `y`, ...) raise `ValueError`."""
        ...
    def get(self, name: str) -> Any:
        """Reads `size`, `anchor_rect`, `anchor`, `gravity`, `constraint_adjustment`, `offset`,
        `grab`, `geometry` (the body; the whole surface when none was given), `input_region`, `position` (where the
        compositor placed the body, in the parent's coordinates, or `None`
        until it has) or anything `Window.get` reads."""
        ...
    def close(self) -> None:
        """Closes the popup on the loop's next turn: `close_requested` first, then `closed` with
        reason `"app"`. Called before the compositor has placed the popup (in the same loop turn as
        `App.add_window`, say), the close is remembered and made when it is placed: the popup never
        stays on screen with no owner, and a second `close()` is harmless (0.6.8, TRE-REQ-019)."""
        ...

@final
class Output:
    """(0.5.8) A screen the compositor has. Read-only; two `Output`s are equal when their
    connector names are. Get them from `App.outputs()` or an output event's handler;
    `LayerWindow(output=...)` takes one."""

    @property
    def name(self) -> str:
        """The connector name (`"DP-1"`, `"HDMI-A-1"`): stable across runs."""
        ...
    @property
    def description(self) -> str:
        """The compositor's description (make, model, serial)."""
        ...
    @property
    def x(self) -> int:
        """The output's left edge in the desktop's logical layout."""
        ...
    @property
    def y(self) -> int:
        """The output's top edge in the desktop's logical layout."""
        ...
    @property
    def width(self) -> int:
        """The logical width, in pixels."""
        ...
    @property
    def height(self) -> int:
        """The logical height, in pixels."""
        ...
    @property
    def scale_factor(self) -> float:
        """Physical over logical pixels: 1.5 on a 1.5x output."""
        ...
    @property
    def transform(self) -> str:
        """`"normal"`, `"90"`, `"180"`, `"270"`, or one of those after `"flipped_"`."""
        ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...

@final
class ClipboardEvent:
    """What an `App.on("clipboard_changed", handler)` handler receives: the clipboard (or the
    primary selection) now offers these types. **There is deliberately no data here**: the app
    decides from the types whether to read, so a password manager's entry (see
    `x-kde-passwordManagerHint`) is never copied just because it changed."""

    @property
    def mimes(self) -> list[str]:
        """The MIME types now on offer, in the owner's order; empty when the selection was
        cleared. At most 64 are kept and names over 255 bytes are dropped."""
        ...
    @property
    def primary(self) -> bool:
        """`True` for the primary selection (select to copy, middle-click to paste), `False`
        for the clipboard."""
        ...
    @property
    def own(self) -> bool:
        """`True` when this app called `Clipboard.write` or `clear` for it. It says nothing
        about the content now: another client's selection at the same moment can be reported
        this way. Use `serial` or read the data to know what is selected."""
        ...
    @property
    def serial(self) -> int:
        """Names this selection: `Clipboard.read_event(event, mime)` binds to it, so the read is
        refused if the selection has changed since this event (a later change has a larger number)."""
        ...

@final
class Clipboard:
    """`app.clipboard`: the compositor's clipboard and primary selection, over Wayland
    data-control (`ext_data_control_v1`, else `zwlr_data_control_v1`: KWin, sway). No keyboard
    focus is needed, so a bar can use it. Only the first seat is used.

    Runtime conditions never raise: no data-control protocol, a format that is not on offer, a
    timeout, too much data and a refused write give `None` or `False`.

    **Privacy.** The change event carries types only. Clipboard content is never logged, not at
    debug level either, and no error text contains any. A read waits at most `timeout` seconds
    (default 0.5, at most 30) for at most 64 MiB, and never blocks the event loop's other
    threads (the GIL is released). A write takes only `image/png`, `text/plain;charset=utf-8`,
    `text/plain`, `text/uri-list` and `x-kde-passwordManagerHint`, at most 8 formats and 64 MiB
    in all. What a write offers is lost when the app exits (or another client takes the
    clipboard) unless a clipboard manager copied it. Set `x-kde-passwordManagerHint` to
    `b"secret"` in the same write to ask clipboard managers to skip an entry, and look for it in
    `mimes()` before reading someone else's. The hint's value must be exactly `b"secret"`: a
    write with any other value for it returns `False`."""

    def supported(self) -> str | None:
        """The protocol in use (`"ext-data-control-v1"` or `"zwlr-data-control-v1"`), or `None`:
        no Wayland display, a compositor without either protocol, or the connection is gone.
        The first call connects (usually a few milliseconds)."""
        ...
    def mimes(self, primary: bool = False) -> list[str]:
        """The MIME types on offer now (`primary`: the primary selection); empty when nothing
        is selected or the clipboard is unsupported. Reads no data and does not wait."""
        ...
    def serial(self, primary: bool = False) -> int:
        """The serial of the selection now: it changes whenever the selection does (another
        client's copy, this app's `write` or `clear`). Read it **before** `mimes()` and pass it to
        `read(serial=...)`; `0` where the clipboard is unsupported or nothing has been seen."""
        ...
    def read(self, mime: str, primary: bool = False, timeout: float = 0.5, serial: int | None = None) -> bytes | None:
        """The data offered as `mime`, or `None` when the clipboard is unsupported, nothing is
        selected, `mime` is not on offer, the owner did not finish within `timeout` seconds, or
        the data is over 64 MiB. Blocks the calling thread for at most `timeout`.

        With `serial` (a `ClipboardEvent.serial`, or `serial()`) the read is refused (`None`)
        when the selection has changed since that number was taken: a decision made on the
        types of a selection (above all the password hint) holds for the data read. Without it
        the read takes whatever is selected when it runs, which may not be what the types you
        looked at described. In a handler use `read_event` instead."""
        ...
    def read_event(self, event: ClipboardEvent, mime: str, timeout: float = 0.5) -> bytes | None:
        """`read` for a `clipboard_changed` handler: always bound to `event.serial` and
        `event.primary`, so it returns `None` when the selection has changed since the event and
        what the handler checked is what is read. Raises `TypeError` when `event` is not the
        `ClipboardEvent` the handler got. A plain `read` without `serial` can read a selection
        the app never checked: in a handler use this."""
        ...
    def write(self, items: dict[str, bytes], primary: bool = False) -> bool:
        """Offers every entry of `items` (MIME type to `bytes`) as one selection. `False` for a
        format outside the allowlist, more than 8 formats, no formats, more than 64 MiB in all, an
        unsupported clipboard, or a compositor that did not answer in two seconds (the request
        is then withdrawn: `False` means it was not applied, or, only if the clipboard thread was
        already past that check, applied late); nothing is offered otherwise. Raises
        `ValueError` only when `items` is not a dict of `str` to `bytes` (wrong-type scalar
        arguments to other methods raise `TypeError`, as in any pyo3 call). Calling it again
        replaces the previous write at once; `clipboard_changed` follows with `own=True`."""
        ...
    def clear(self, primary: bool = False) -> None:
        """Empties the clipboard (`primary`: the primary selection), whoever set it."""
        ...

@final
class IdleWatch:
    """A watch on the user's activity, made by `App.idle_watch`: `"idle"` fires once the first
    seat has had no input for `seconds`, `"resume"` on its next input. Handlers run on the loop's
    thread while `run()` is going, and take the watch or nothing. A repeated report of the state
    the watch already has is ignored.

    **Privacy.** Whether the user is idle is an activity signal. The protocol
    (`ext_idle_notifier_v1`) lets any client on the compositor observe it; the only thing a
    handler learns is which watch changed. Nothing is logged."""

    @property
    def idle(self) -> bool:
        """Whether the seat is idle, as far as the handlers have been told; `False` after
        `close()`."""
        ...
    @property
    def closed(self) -> bool:
        """Whether `close()` was called."""
        ...
    @property
    def seconds(self) -> float:
        """The idle time the watch was made with."""
        ...
    @property
    def respect_inhibitors(self) -> bool:
        """Whether an idle inhibitor keeps the compositor from reporting idle. This is what the
        compositor does, not always what was asked: a watch made with `respect_inhibitors=False`
        on a compositor with only version 1 of the protocol has no input-only request and reports
        `True` here."""
        ...
    def on(self, event: Literal["idle", "resume"], handler: Callable[..., object]) -> None:
        """Registers `handler(watch)` (or `handler()`) for `"idle"` or `"resume"`; a second
        replaces the first. `ValueError` for another event name, `TypeError` for something that
        is not callable."""
        ...
    def off(self, event: Literal["idle", "resume"]) -> None:
        """Removes the handler for `"idle"` or `"resume"`."""
        ...
    def close(self) -> None:
        """Stops the watch: no more events, its handlers are dropped and its slot (8 per app) is
        free. Calling it again does nothing."""
        ...

@final
class Toplevel:
    """(New) One window of the compositor's window list, as `App.toplevels` reports it. It is a
    snapshot object that the watch keeps current: `title`, `app_id`, `state` and `control` change
    when the compositor says so, and `alive` turns `False` once the window is gone (the last
    values stay readable).

    **Untrusted text.** `title` and `app_id` are chosen by whatever program owns the window
    (a web page sets the title of its browser tab). Do not use them as a command, a path or markup.

    **Privacy.** The list shows every window of the session, with its title, to any client that
    asks. Nothing is logged by tess_re."""

    @property
    def id(self) -> str:
        """The compositor's identifier for the window (up to 32 printable ASCII characters),
        stable while the window lives and never reused for another window of that compositor."""
        ...
    @property
    def title(self) -> str:
        """The window's title (untrusted text), empty until the compositor sends one."""
        ...
    @property
    def app_id(self) -> str:
        """The application id of the window (untrusted text), empty if there is none."""
        ...
    @property
    def state(self) -> frozenset[str] | None:
        """A subset of `"maximized"`, `"minimized"`, `"activated"`, `"fullscreen"`, or `None` when
        the state is not known: there is no `zwlr_foreign_toplevel_manager_v1`, or another window
        has the same `(app_id, title)` so the two lists cannot be joined with certainty."""
        ...
    @property
    def control(self) -> bool:
        """Whether `activate`, `close` and `set_minimized` work on this window (it has a wlr handle)."""
        ...
    @property
    def outputs(self) -> tuple[str, ...]:
        """Always empty in this version (reserved)."""
        ...
    @property
    def alive(self) -> bool:
        """`False` once the compositor reported the window closed."""
        ...
    def capture(self, *, on_frame: Callable[..., object], on_error: Callable[..., object] | None = None, max_fps: float = 5.0, max_size: tuple[int, int] | None = None, cursor: bool = False) -> Capture:
        """(New) Opens a capture of the window: `on_frame(frame)` gets a `CaptureFrame` (upright
        RGBA pixels) at most `max_fps` times a second (above 0, at most 60), scaled down to fit
        `max_size` (two whole numbers, 1 to 16384) if given; `cursor=True` asks the compositor to
        paint the pointer into the frames. `on_error(reason)` gets `"unsupported"` (the compositor
        offers no shared-memory picture), `"stopped"` (the window closed, or the compositor ended
        the session; the capture is over) or `"failed"` (one frame failed; the capture goes on).
        Handlers run on the loop's thread while `run()` is going; a slow `on_frame` makes frames
        drop (the newest is kept), never pile up. The first frame comes after the compositor has
        sent the window's size.

        Raises `PermissionError` unless the app was made with `App(allow_window_capture=True)`,
        `UnsupportedPlatform` where `tess_re.supports("window_capture")` is `False`, `TypeError`
        for a handler that is not callable, `ValueError` for a bad `max_fps` or `max_size`, and
        `RuntimeError` for a window that is gone or with 8 captures already open. A second
        capture of the same window opens a session of its own.

        **Privacy.** The picture is whatever the window shows: a password manager, a private
        browsing window. Nothing is captured before this call, nothing is written to disk or
        logged by tess_re, and every open capture is listed in `App.captures`."""
        ...
    def activate(self) -> None:
        """Asks the compositor to focus the window. Does nothing for a window that is gone;
        `UnsupportedPlatform` when `control` is `False`. The compositor may ignore the request."""
        ...
    def close(self) -> None:
        """Asks the window to close (as the close button does; the program may refuse). Same
        rules as `activate`."""
        ...
    def set_minimized(self, on: bool) -> None:
        """Minimizes (`True`) or restores (`False`) the window. Same rules as `activate`."""
        ...

@final
class ToplevelWatch:
    """(New) A watch on the compositor's window list, made by `App.toplevels`. Handlers run on the
    loop's thread while `run()` is going, and take the `Toplevel` or nothing. A repeat of what the
    watch already knows is ignored."""

    @property
    def windows(self) -> list[Toplevel]:
        """The windows now, in the order the compositor sent them; empty after `close()`."""
        ...
    @property
    def closed(self) -> bool:
        """Whether `close()` was called."""
        ...
    @property
    def simulated_requests(self) -> list[tuple[str, str]]:
        """For a watch made by `simulate_toplevels`: the `(id, request)` pairs asked of its windows
        (`"activate"`, `"close"`, `"minimize"`, `"restore"`). Empty for a real one."""
        ...
    def on(self, event: Literal["open", "change", "close"], handler: Callable[..., object]) -> None:
        """Registers `handler(toplevel)` (or `handler()`) for `"open"`, `"change"` or `"close"`; a
        second replaces the first. `ValueError` for another event name, `TypeError` for something
        that is not callable."""
        ...
    def off(self, event: Literal["open", "change", "close"]) -> None:
        """Removes the handler for the event."""
        ...
    def close(self) -> None:
        """Stops the watch: no more events, handlers dropped, its slot (4 per app) is free.
        Calling it again does nothing."""
        ...

@final
class CaptureFrame:
    """(New) One picture of a window, given to the `on_frame` handler of a `Capture`."""

    @property
    def width(self) -> int:
        """Width in pixels."""
        ...
    @property
    def height(self) -> int:
        """Height in pixels."""
        ...
    @property
    def size(self) -> tuple[int, int]:
        """`(width, height)`."""
        ...
    @property
    def rgba(self) -> bytes:
        """`width * height * 4` bytes: R, G, B, A for each pixel, row by row, top row first, upright
        (the compositor's transform is undone). Alpha is as the compositor wrote it (premultiplied
        for formats with alpha, 255 for the others). A copy the program owns. Untrusted: another
        program drew it."""
        ...

@final
class Capture:
    """(New) A live capture of one window, made by `Toplevel.capture`; `close()` ends it."""

    @property
    def window(self) -> Toplevel:
        """The window being captured."""
        ...
    @property
    def closed(self) -> bool:
        """Whether `close()` was called or the session ended (the window closed, an error)."""
        ...
    @property
    def max_fps(self) -> float:
        """The frame rate ceiling it was made with."""
        ...
    @property
    def max_size(self) -> tuple[int, int] | None:
        """The size frames are scaled down to fit, or `None`."""
        ...
    @property
    def cursor(self) -> bool:
        """Whether the compositor was asked to paint the pointer into the frames."""
        ...
    @property
    def frames(self) -> int:
        """Frames handed to `on_frame` so far."""
        ...
    @property
    def dropped(self) -> int:
        """Frames replaced by a newer one before the loop took them."""
        ...
    def close(self) -> None:
        """Ends the capture: no more frames, its slot (8 per app) is free. Calling it again does
        nothing."""
        ...

class UnsupportedPlatform(RuntimeError):
    """A feature this platform does not have: `LayerWindow` needs a Wayland compositor with
    the layer-shell protocol."""

def supports(feature: str, refresh: bool = False) -> bool:
    """Whether this process can use an optional feature: `"layer_shell"` (a Wayland compositor
    with `zwlr_layer_shell_v1`) and `"session_lock"` (a Wayland compositor with
    `ext_session_lock_v1` and `wp_viewporter`: sway, niri, Hyprland, river; not KWin),
    (New) `"toplevel_list"` (`ext_foreign_toplevel_list_v1`: sway 1.10 and later, Hyprland, river,
    labwc; not KWin or GNOME), `"toplevel_control"` (the list and `zwlr_foreign_toplevel_manager_v1`)
    and (New) `"window_capture"` (the list with `ext_image_copy_capture_v1`, its toplevel source and
    `wl_shm`; whether an app may use it is `App(allow_window_capture=True)`); an
    unknown name is `False`. The first
    answer is remembered, a "no" included; `refresh=True` asks the compositor again (0.6.10),
    so a program started before its compositor can poll until it is there."""
    ...


@final
class App:
    """Collects one or more `Window`s and drives them all together in
    one blocking call.
    """

    def __new__(cls, scheme: Literal["light", "dark", "auto"] | None = None, *, allow_window_capture: bool = False) -> App:
        """(0.6.11) `scheme` is the color scheme every window follows that sets none of
        its own (`Window(scheme=...)`, `window.set(scheme=...)`): `"light"`, `"dark"`, or
        `"auto"` (the default: the OS appearance, light while it is unknown).

        (New) `allow_window_capture=True` lets this app take pictures of other programs'
        windows with `Toplevel.capture`; it is off by default, and without it `capture()`
        raises `PermissionError`."""
        ...
    def set(self, *, scheme: Literal["light", "dark", "auto"] = ...) -> None:
        """(0.6.11) Sets `scheme`, live: every window that sets none of its own repaints in
        it. Raises `ValueError` for a bad value or an unknown key, changing nothing."""
        ...
    def get(self, name: Literal["scheme"]) -> Literal["light", "dark", "auto"]:
        """(0.6.11) Reads `scheme`."""
        ...
    def add_window(self, window: Window) -> None:
        """Registers `window` to open on `run()`. Since 0.5.6 it also works
        while the app runs (from a listener, a `frame` handler or
        `LoopHandle.call_soon`): the window opens on the loop's next turn.
        Raises `ValueError` for a window that is already open.
        """
        ...
    def lock_session(self, make_window: Callable[[Output], LockWindow], *, recover: bool = False) -> SessionLock:
        """(New) Locks the session (Wayland `ext_session_lock_v1`: sway, niri, Hyprland, river;
        KWin has none) and draws a lock screen: `make_window(output)` is called on the loop's
        thread once per output, now and for each output plugged in later, and returns a
        `LockWindow` (one per output; a function that raises leaves that output blank, which is
        safe). Returns a `SessionLock` at once; the request goes out when `run()` is going.

        Only a dedicated locker process may lock. Raises `LockError` when this app has any
        window or the compositor has no `wp_viewporter`, and `UnsupportedPlatform` where this
        is not a Wayland session with the lock protocol; in each case nothing was sent. While
        the lock is pending or held `add_window` raises `LockError`. `recover=True` (a locker
        a supervisor restarted after a crash) asks again, 0.2 s doubling, for about five
        seconds when the compositor refuses because it has not cleaned up the dead locker's
        lock, before it reports `finished("refused")`. `run()` ends the loop when the lock is
        over without being held; leave with `lock_exit`."""
        ...
    def set_defaults(self, kind: str | Mapping[str, Mapping[str, Any]], **props: Any) -> None:
        """(0.6.11) `Window.set_defaults` for every window of this app: the baseline look of the
        nodes its windows create afterwards, unless the window sets its own default for the
        property (the window's wins) or `create` is given it (that wins over both). A window
        gets the app's defaults from `add_window` on: add a window before it creates nodes.
        Node-valued properties (`anchor`, a `shader` with input nodes) belong to one window and
        raise `ValueError` here."""
        ...
    def get_defaults(self, kind: str | None = None) -> dict[str, Any]:
        """(0.6.11) The app's defaults: `{property: value}` for `kind`, or
        `{kind: {property: value}}` for all. A copy."""
        ...
    def clear_defaults(self, kind: str | None = None) -> None:
        """(0.6.11) Removes the app's defaults for `kind`, or all of them."""
        ...
    def thread_handle(self) -> LoopHandle:
        """M87: a thread-safe handle to this `App`'s event loop. `App`
        and `Window` may only be used from the thread that created
        them; this handle may be passed to and used from any thread.
        Every handle from one `App` shares the same queue.
        """
        ...
    @property
    def clipboard(self) -> Clipboard:
        """The compositor's clipboard and primary selection: any format, an image included, and
        no keyboard focus needed (Wayland data-control). Nothing is started until it is used
        (`supported()`, `read`, `write`, ... or `on("clipboard_changed", ...)`), never at import.
        `Window.read_clipboard` / `write_clipboard` are unchanged and still text only."""
        ...
    def run(self, max_frames: int | None = None, keep_alive: bool = False) -> None:
        """Blocks, pumping every added window's real event loop, until
        every window closes (or, if given, `max_frames` is reached on
        each). Design Principle 1's own "one blocking call" -- returns
        `None` (rather than raising) if no real display is reachable,
        the same headless-CI-safe convention every example in this
        project relies on. Raises `RuntimeError` if a window's GPU can't
        be set up (no adapter, no device, or an unsupported surface), or
        if no window was added.

        (0.5.9) `keep_alive=True` keeps the loop running with no window
        open: it does not raise when none was added and does not return
        when the last one closes (including a bar closed because its
        output was unplugged). Output events (`App.on`) and
        `LoopHandle.call_soon` callbacks still arrive, and windows can be
        added from them. Only `LoopHandle.stop()` ends it. With it,
        `max_frames` no longer ends the run when its windows are done.
        """
        ...
    def outputs(self) -> list[Output]:
        """(0.5.8) The screens the compositor has, top to bottom and left to right, read
        now (so it works before `run()`). Empty where the platform cannot say (not
        Wayland)."""
        ...
    def on(self, event: Literal["output_added", "output_removed", "output_updated", "connection_lost", "clipboard_changed"], handler: Callable[..., object]) -> None:
        """(0.5.8) Registers `handler(output)` for a screen being plugged in, removed, or
        moved, resized, rescaled or rotated. One handler per event; a second replaces
        the first. Outputs that exist when the app starts are not "added": read them
        with `outputs()`. Needs the compositor's layer shell (the events come from the
        same connection a `LayerWindow` uses).

        (0.6.10) `"connection_lost"`: `handler()` (no argument) is called once when the
        compositor goes away while `run()` is going, before its windows hear `closed`
        (reason `"connection_lost"`) and before `run()` returns normally. The app is
        still its own: save state, then exit or wait for a compositor and run again.

        `"clipboard_changed"`: `handler(event)` (or `handler()`) is called, on the loop's
        thread while `run()` is going, each time the clipboard or the primary selection
        changes, whoever changed it. `event` is a `ClipboardEvent`: the MIME types on offer,
        whether it is the primary selection, whether this app set it; **never the data**.
        Decide from the types (see `Clipboard.read` and `x-kde-passwordManagerHint`) before
        reading. Registering starts the clipboard connection (`App.clipboard`); where
        there is no data-control protocol the handler is never called."""
        ...
    def off(self, event: Literal["output_added", "output_removed", "output_updated", "connection_lost", "clipboard_changed"]) -> None:
        """(0.5.8) Removes the handler for an output event, for `"connection_lost"` or for
        `"clipboard_changed"`."""
        ...
    def idle_watch(self, seconds: float, *, respect_inhibitors: bool = True, on_idle: Callable[..., object] | None = None, on_resume: Callable[..., object] | None = None) -> IdleWatch | None:
        """Watches for the user going idle (Wayland `ext_idle_notifier_v1`; no window needed):
        `"idle"` fires once the first seat has had no input for `seconds`, `"resume"` on the next
        input. Returns `None` where there is nothing to ask: no Wayland display, a compositor
        without the protocol (an X11 session, headless), or the connection is gone. The first
        call connects (usually a few milliseconds). The app keeps the watch until `close()`, so
        it needs no variable.

        `respect_inhibitors=True` (the default) is `get_idle_notification`: the compositor does
        not report idle while an idle inhibitor (a video player, a presentation) is active, so it
        is "the session is unused". `False` is `get_input_idle_notification` (protocol version 2):
        input only, inhibitors ignored; a compositor that only has version 1 uses
        `get_idle_notification` for it instead, and the watch's `respect_inhibitors` then reads `True`.
        `on_idle` and `on_resume` are shortcuts for
        `watch.on(...)`.

        Raises `ValueError` when `seconds` is not a finite number above 0 and at most 24 days
        (2073600), `TypeError` for a handler that is not callable and `RuntimeError` with 8
        watches already open. An event carries nothing but the watch. See `IdleWatch` for the
        privacy note."""
        ...
    def simulate_idle_watch(self, seconds: float = 1.0, *, respect_inhibitors: bool = True, on_idle: Callable[..., object] | None = None, on_resume: Callable[..., object] | None = None) -> IdleWatch:
        """For tests with no display: an `IdleWatch` that no compositor is asked about (same
        checks and the same limit of 8 as `idle_watch`). Move it with
        `app.simulate("idle", watch=w)` and `app.simulate("resume", watch=w)`."""
        ...
    @property
    def captures(self) -> list[Capture]:
        """(New) The captures open now (`Toplevel.capture`), oldest first, so a shell can show that
        windows are being captured."""
        ...
    def toplevels(self, *, on_open: Callable[..., object] | None = None, on_change: Callable[..., object] | None = None, on_close: Callable[..., object] | None = None) -> ToplevelWatch:
        """(New) Watches the compositor's window list (Wayland `ext_foreign_toplevel_list_v1`, with
        state and control from `zwlr_foreign_toplevel_manager_v1` where there is one; no window
        needed). `watch.windows` starts as the windows open now; the handlers are shortcuts for
        `watch.on(...)`. Raises `UnsupportedPlatform` where the compositor has no list (check
        `tess_re.supports("toplevel_list")` first), `TypeError` for a handler that is not callable
        and `RuntimeError` with 4 watches already open. See `Toplevel` for the privacy and
        untrusted-text notes."""
        ...
    def simulate_toplevels(self, *, on_open: Callable[..., object] | None = None, on_change: Callable[..., object] | None = None, on_close: Callable[..., object] | None = None) -> ToplevelWatch:
        """(New) For tests with no display: a `ToplevelWatch` no compositor is asked about (same
        checks and limit as `toplevels`). Move it with `app.simulate("toplevel_open", watch=w, id=...)`."""
        ...
    def simulate(self, event: Literal["output_added", "output_removed", "output_updated", "clipboard_changed", "idle", "resume", "toplevel_open", "toplevel_change", "toplevel_close", "capture_frame", "capture_failed", "capture_stopped"], **fields: Any) -> None:
        """(0.5.8) Delivers an output event as the compositor would, for tests with no
        display: `app.simulate("output_added", name="DP-2", width=2560, height=1440)`.
        Fields: `name` (required), `description`, `x`, `y`, `width`, `height`,
        `scale_factor`, `transform`.

        `"clipboard_changed"` takes `mimes` (a list of `str`, default empty), `primary` and
        `own` (`bool`, default `False`) and `serial` (`int`, default 0) and calls the handler at
        once with a `ClipboardEvent`; nothing is read from or written to any clipboard.

        `"idle"` and `"resume"` take `watch` (an `IdleWatch` of this app, from `idle_watch` or
        `simulate_idle_watch`) and move it as the compositor would: the handler is called once,
        and a repeat of the state it already has does nothing.

        (New) `"toplevel_open"`, `"toplevel_change"` and `"toplevel_close"` take `watch` (a
        `ToplevelWatch` of this app) and `id` (required), and for open and change `title`,
        `app_id`, `state` (a list of state names, or `None`; a list gives the window control) and
        `control` (`bool`, default `False`). Handlers are called as for a real change.

        (New) `"capture_frame"`, `"capture_failed"` and `"capture_stopped"` take `capture` (a
        `Capture` of this app, made with `Toplevel.capture` on a window of `simulate_toplevels`).
        `"capture_frame"` also takes `width` and `height` (required) and `rgba` (`bytes` of
        `width * height * 4`, default mid-gray); `"capture_stopped"` takes `reason` (`"stopped"`,
        the default, or `"unsupported"`). The handlers are called as for a real frame or error."""
        ...

@final
class TimerHandle:
    """(0.5.6) What `Window.after` and `Window.every` return."""

    def cancel(self) -> bool:
        """Stops the timer. Returns whether it was still pending: `False` for
        an `after` that already ran, or a timer already cancelled."""
        ...
    @property
    def active(self) -> bool:
        """Whether the timer is still pending: an `every` until cancelled, an
        `after` until it has run."""
        ...

@final
class StatsHandle:
    """(0.5.4) A thread-safe reader of one window's frame statistics, from
    `Window.stats_handle()`. Like `LoopHandle`, an object a background thread may
    hold."""

    def read(self, reset: bool = False) -> dict[str, Any]:
        """The dict `Window.frame_stats()` returns, except that `profile` is always
        `None` (it names `Node`s, which belong to the loop's thread). Does not
        wait for the event loop. `reset=True` clears the history after reading."""
        ...

@final
class LoopHandle:
    """M87: a thread-safe handle to an `App`'s event loop, from
    `App.thread_handle()`. The one `tess_re` object a background thread
    (a file watcher, a network client) may use.
    """

    def call_soon(self, callback: Callable[[], object]) -> None:
        """Queues `callback` (called with no arguments) to run on the
        `App`'s event-loop thread, and wakes the loop -- including an
        idle one. There it can touch a `Window` and its `Node`s like an
        input handler can -- e.g. rebuild a screen for hot reload.

        Safe from any thread, before, during, or after `App.run()`.
        Callbacks run in FIFO order at the top of the next frame; one
        queued outside a run waits for the next run's first frame. An
        exception is logged like one from an input handler and doesn't
        stop the loop or later callbacks. Raises `TypeError` if
        `callback` isn't callable.

        (0.5.9) It also runs when no window is open (a `keep_alive` loop).
        """
        ...
    def stop(self) -> bool:
        """(0.5.9) Ends the running loop, from any thread. Every open window
        is closed without a `close_requested` (a stop cannot be vetoed), each
        hearing `closed` with the reason `"stopped"`, and `App.run()` returns
        normally. Returns `True` if a loop was running and has been asked to
        end, `False` if none was (before `run()` or after it returned); nothing
        is remembered, so a stop never ends a later run. Works with or without
        `run(keep_alive=True)`."""
        ...

class ShaderError(ValueError):
    """A shader's source or names are wrong. `line`, `column` and
    `source_line` place the problem in the WGSL you gave; each is `None`
    when the problem has no position."""

    line: int | None
    column: int | None
    source_line: str | None

@final
class CursorImage:
    """(0.5.4) A pointer shape drawn from pixels, for a node's `cursor`:
    `node.set(cursor=CursorImage(rgba, 32, 32, hotspot=(4, 4)))`. `rgba` is
    straight-alpha RGBA8 bytes, `width * height * 4` of them, each side 1 to
    256 pixels; `hotspot` is the pixel that is the pointer's position. The same
    image made twice is one cursor. The image is in device pixels, not scaled
    for HiDPI, so give a larger one there. The engine decodes nothing: decode a
    PNG yourself. The OS cursor is made once `App.run()` runs its loop (see
    `ready`); the default shape shows until then. Raises `ValueError` for a bad
    size, a wrong byte count, or a hotspot outside the image."""

    def __new__(
        cls, rgba: bytes, width: int, height: int, hotspot: tuple[int, int] = ...
    ) -> CursorImage: ...
    @property
    def size(self) -> tuple[int, int]: ...
    @property
    def hotspot(self) -> tuple[int, int]: ...
    @property
    def ready(self) -> bool:
        """Whether the OS cursor has been made."""
        ...
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...

@final
class Gradient:
    """(0.5.4) A gradient to give a box (`Rect`/`Container`, `window.create("box")`),
    a path or a text node as its `fill` (a path's or box's `stroke_color` takes one
    too, and so does a canvas painter call's color, each spanning the shape's own
    bounds): `node.set(fill=Gradient.linear([...]))`. Build one with
    `Gradient.linear`, `Gradient.radial` or `Gradient.sweep`. Positions are
    relative to the box, so a gradient follows its box as layout resizes it.
    Immutable; to change a fill, set or animate `fill` to another. Setting
    `fill` to a color replaces a gradient; `node.get("fill")` returns the
    `Gradient` while one is set. Animating `fill` between gradients of the same
    kind and number of stops interpolates their colors, positions and angles;
    animating from a flat color fades the gradient in. (0.6.10) `repeat` is animated too."""

    @staticmethod
    def linear(
        stops: Sequence[Color] | Sequence[tuple[float, Color]],
        angle: float = 180.0,
        repeat: float = 1.0,
        spread: Literal["pad", "repeat", "reflect"] | None = None,
    ) -> Gradient:
        """Along a line through the box's center at `angle` degrees (0 up, 90 right,
        180 down), spanning the box. `stops` are colors spaced evenly, or
        `(offset, color)` pairs with offsets from 0 to 1 that don't decrease.
        (0.6.10) `repeat` runs the ramp that many times along the line (a fraction leaves the
        last pass partial; greater than 0); `spread` is what a pass after the first does:
        `"repeat"` starts again (the default when `repeat` is not 1), `"reflect"` runs it back,
        `"pad"` holds the last color (the default for one pass)."""
        ...
    @staticmethod
    def radial(
        stops: Sequence[Color] | Sequence[tuple[float, Color]],
        center: tuple[float, float] | None = None,
        radius: float = 1.0,
        repeat: float = 1.0,
        spread: Literal["pad", "repeat", "reflect"] | None = None,
    ) -> Gradient:
        """Outward from `center` (fractions of the box; `None` is `(0.5, 0.5)`, the middle). `radius` is a fraction of the
        half-diagonal, so `1.0` reaches the far corner of a centered gradient. (0.6.10) `repeat` and
        `spread` as for `linear`: the ramp repeats outward in rings `radius / repeat` wide."""
        ...
    @staticmethod
    def sweep(
        stops: Sequence[Color] | Sequence[tuple[float, Color]],
        center: tuple[float, float] | None = None,
        start: float = 0.0,
        repeat: float = 1.0,
        spread: Literal["pad", "repeat", "reflect"] | None = None,
    ) -> Gradient:
        """Around `center` (`None` is the middle), starting `start` degrees clockwise from up.
        (0.6.10) `repeat` and `spread` as for `linear`: the ramp runs `repeat` times around the turn."""
        ...
    @property
    def kind(self) -> str:
        """`"linear"`, `"radial"` or `"sweep"`."""
        ...
    @property
    def stops(self) -> list[tuple[float, Color]]: ...
    @property
    def angle(self) -> float | None: ...
    @property
    def center(self) -> tuple[float, float] | None: ...
    @property
    def radius(self) -> float | None: ...
    @property
    def start(self) -> float | None: ...
    @property
    def repeat(self) -> float:
        """(0.6.10) How many times the ramp runs across the span; `1.0` is one pass."""
        ...
    @property
    def spread(self) -> Literal["pad", "repeat", "reflect"]:
        """(0.6.10) What a pass after the first does."""
        ...
    def __eq__(self, other: object, /) -> bool: ...

@final
class Shader:
    """0.5.1: WGSL with one function, `fn shade(p: Pixel) -> vec4<f32>`,
    checked when it is made -- a mistake raises `ShaderError` with the line
    and column in your source, and needs no GPU.

    `uniforms` maps names to a number or a tuple of 2 to 4 numbers (an
    `f32` or a `vec2`/`vec3`/`vec4`). `inputs` maps names to `Node`s of one
    window, read in the shader as `input_<name>(uv)`: an image or video node is
    its pixels, any other node must have a shader, whose output is read. `mode` is `"fill"`
    (paints the node's box behind its content) or `"effect"` (transforms the
    node's own rendered content, read as `content(uv)`). `animated=True`
    redraws every frame. Shaders are shared: give one `Shader` to several
    nodes and `set(uniforms=...)` updates them all.
    """

    def __new__(
        cls,
        wgsl: str,
        uniforms: dict[str, float | tuple[float, ...]] | None = None,
        inputs: dict[str, Node] | None = None,
        mode: str = "fill",
        animated: bool = False,
    ) -> Shader: ...
    @staticmethod
    def filter(
        *,
        saturate: float = ...,
        brightness: float = ...,
        contrast: float = ...,
        grayscale: float = ...,
        hue_rotate: float = ...,
        invert: float = ...,
        sepia: float = ...,
    ) -> Shader:
        """(0.5.4) A ready-made effect shader that applies CSS color filters to a
        node and its subtree: `node.set(shader=Shader.filter(grayscale=1.0))`.
        Give the filters you want as keywords; they apply in the order given,
        each as CSS defines it (1.0 is no change for `saturate`, `brightness` and
        `contrast`; `grayscale`, `invert` and `sepia` run 0 to 1; `hue_rotate` is
        in degrees). Each is a uniform of the same name, so
        `shader.set(uniforms={...})` changes them live, naming every filter the
        shader was made with. A node has one shader: this takes its place.
        Raises `TypeError` for an unknown filter and `ValueError` for no filter
        or a value out of range."""
        ...
    @property
    def wgsl(self) -> str: ...
    @property
    def mode(self) -> str: ...
    @property
    def animated(self) -> bool: ...
    @property
    def uniforms(self) -> dict[str, float | tuple[float, ...]]: ...
    @property
    def inputs(self) -> dict[str, Node]: ...
    def set(self, *, uniforms: dict[str, float | tuple[float, ...]]) -> None:
        """Replaces the uniforms, all at once: a mistake raises and changes
        nothing. It also stops any `animate` running on this shader."""
    def animate(
        self,
        name: str,
        to: float | tuple[float, ...],
        duration_ms: int = 0,
        easing: str | tuple[float, float, float, float] | tuple[str, float] | None = None,
    ) -> None:
        """(0.6.4) Moves uniform `name` to `to` over `duration_ms`, from where it is now,
        like `Node.animate`: a number for a number uniform, 2 to 4 numbers for a
        vector one, `easing` as `Node.animate` takes it. It starts on the next frame
        of a window that draws this shader, every node using the shader follows,
        and a window draws only while it runs. Asking again retargets from the
        current value; `set` stops it. An unknown name or a `to` of another type
        raises `ValueError` or `TypeError`, and changes nothing."""
    def __eq__(self, other: object, /) -> bool: ...
    def __hash__(self) -> int: ...

@final
class Painter:
    """The drawing surface a canvas's `draw` callback receives -- never
    constructed directly. M100 renamed it from `CanvasContext`.
    """

    def fill_rect(self, x: float, y: float, width: float, height: float, color: Color | Gradient) -> None: ...
    def fill_circle(self, cx: float, cy: float, radius: float, color: Color | Gradient) -> None: ...
    def stroke_path(
        self,
        points: Sequence[Sequence[float]],
        color: Color | Gradient,
        width: float,
    ) -> None:
        """Strokes a path in canvas-local coordinates. `points` starts
        with an `[x, y]` point; each later entry is a line (`[x, y]`), a
        quadratic curve (`[cx, cy, x, y]`), or a cubic curve (`[c1x, c1y,
        c2x, c2y, x, y]`). Raises `ValueError` for any other shape.
        """
        ...
    def set_hit_test_circle(self, cx: float, cy: float, radius: float) -> None:
        """Replaces this canvas's default rectangular hit test with a
        circular one.
        """
        ...
    def set_hit_test_path(self, points: Sequence[Sequence[float]], tolerance: float) -> None:
        """Replaces this canvas's default rectangular hit test with a
        stroke-shaped one -- a point hits if it's within `tolerance` of
        the path `points` describes, in `stroke_path`'s form.
        """
        ...

def register_font(data: bytes) -> list[str]:
    """M86: registers a font the caller already loaded -- a `.ttf`/
    `.otf`/`.ttc` file's raw bytes -- with every current and future
    window in this process. `tess_re` never reads a font file itself; the
    caller (a framework like Tesserae) owns that.

    Returns the family names the data contains: the exact strings a
    node's `font_family` must use to resolve to it.
    Registering identical bytes twice is a no-op that still returns the
    names. A window already running picks the font up on its next frame.
    (0.5.4) A registered font also fills in glyphs that a node's own
    `font_family` lacks: the registered families follow it in the node's
    family stack, so one call per script is enough.
    Raises `ValueError` if `data` holds no parseable font face.
    """
    ...

def set_system_fonts(enabled: bool) -> None:
    """(0.5.4) Lets text use the fonts installed on this machine: for the
    glyphs the bundled and registered fonts lack (CJK, Hebrew, Indic, color
    emoji) and for family names that aren't registered. Off by default, so
    text is the same on every machine -- turn it on for an app that must show
    any language, and ship fonts with `register_font` where the same pixels
    everywhere matter. Applies to every window in this process, live: open
    windows repaint their text on their next frame."""
    ...

def system_fonts() -> bool:
    """(0.5.4) Whether system fonts are on (`set_system_fonts`)."""
    ...

def scheme_colors(scheme: Literal["light", "dark"]) -> dict[str, tuple[int, int, int, int]]:
    """(0.6.11) The baseline color roles of `scheme`, `{role: (r, g, b, a)}`: the 49 roles of
    the Material 3 baseline (seed `#6750A4`, standard contrast) in snake case -- `primary`,
    `on_surface`, `surface_container`, ... A toolkit can start from them; a window's
    `set(scheme_colors={...})` overrides single roles. The engine's own defaults use
    `on_surface` (text), `on_surface_variant` (scroll thumb, placeholder), `primary`
    (caret, terminal cursor) and `primary` at 30% alpha (selection). Raises `ValueError`
    for another name."""
    ...
