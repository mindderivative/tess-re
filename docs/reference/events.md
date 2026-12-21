# Events and Listeners

Listeners registered with `on(event, handler)` on a [`Node`](node.md) or a
[`Window`](window.md). For a walkthrough, see
[Events and Input](../guide/events-and-input.md).

## Node listeners

```python
button.on("click", lambda e: print("clicked", e.target == button))
button.off("click")
```

`node.on(event, handler)` registers `handler`, replacing any earlier listener
for the same event on that node. `handler` receives an [`Event`](#event), or
nothing if it takes no parameters. An unknown event name raises `ValueError`
listing the valid ones.

| Event | Fires when | Bubbles |
| --- | --- | --- |
| `pointer_enter`, `pointer_leave` | The pointer enters or leaves the node's **subtree** — not when it moves between the node and its own descendants, and `pointer_leave` also fires when the pointer leaves the window | no |
| `pointer_down`, `pointer_move`, `pointer_up` | A button is pressed, the pointer moves, a button is released. At most one `pointer_move` per frame batch of OS events: intermediate positions are dropped and the latest is delivered, before any later press, release, key or wheel | yes |
| `pointer_cancel` | A press was taken by the OS — to move the window from a drag region, toggle maximize, or show the window menu — so no `pointer_up` or click follows, and any pointer capture is released (0.5.0). Also (0.6.12) **Escape during a gesture**: a captured pointer, a scrollbar thumb drag or a dock drag ends, once, on the node that held the capture (else the one pressed); no `pointer_up`, no `click`, and Escape goes no further (no `key_down`, no terminal byte, no overlay `dismiss`). Without a gesture Escape is unchanged | yes |
| `click` | Primary press and release on the same node, or keyboard activation | yes |
| `secondary_click` | Secondary press and release on the same node | yes |
| `wheel` | A wheel or trackpad scroll | yes |
| `file_hover`, `file_hover_cancel`, `file_drop` | Files dragged from the OS over, away from, or dropped on the node under the pointer; `paths` (0.5.4) | yes |
| `drag_enter`, `drag_over`, `drag_leave`, `drop` | A typed drag (MIME types, not only files) from another app over the node under the pointer (new): `drag_enter`/`drag_leave` when the pointer moves onto or off the node (neither bubbles), `drag_over` for each move, `drop` on release; `mimes`, `actions`, `window_x`, `window_y`; `event.accept(mime, action)` in `drag_over`, `event.read(mime)` in `drop`. Fired by `simulate` and by a Wayland session (a real drop from another app, with the pointer's position; on Wayland a drop reaches the app only if a `drag_over` accepted it, and the bytes are read at the drop). See [Typed drag and drop](../guide/events-and-input.md#typed-drag-and-drop) and [Typed drops on Wayland](../guide/events-and-input.md#typed-drops-on-wayland) | `drag_over`, `drop`: yes |
| `link` | A click (press and release) on a text span that has a `link`; `href` is the span's link string. Not fired when the press became a selection (0.5.4) | yes |
| `touch_start`, `touch_move`, `touch_end`, `touch_cancel` | A finger touches the screen, moves, lifts, or is taken away by the system; each carries `pointer_id`, and a finger's events all go to the node it landed on (0.5.4) | yes |
| `tablet` | A tablet tool (pen, eraser, ...) came near, touched, moved, lifted or left range; carries `phase`, `tool`, `pressure`, `tilt_x`, `tilt_y`, `distance`, `twist` and `buttons`. A hovering tool reports to the node under it, a touching tool to the node it touched down on until it lifts; nothing is emulated. Real tablets report on Wayland compositors with `zwp_tablet_v2` (sway and KWin advertise it), from the first `tablet` listener on; from then on the compositor sends this app's pen as tablet events, and on a compositor that behaves like sway no longer as pointer events (see the guide; not exercised on a device). Also fired by `simulate`. See [Tablet and stylus](../guide/events-and-input.md#tablet-and-stylus) (new) | yes |
| `tap` | A quick touch and release in place; `count` is 2 for a second tap close to the first (0.5.4) | yes |
| `long_press` | A touch held in place for half a second (0.5.4) | yes |
| `pan` | One finger dragging past a small slop; `phase` is `"began"`, `"changed"`, `"ended"` or `"cancelled"` (0.5.4) | yes |
| `pinch` | Two fingers moving together or apart, or a trackpad pinch; carries `scale` and `scale_delta` (0.5.4) | yes |
| `rotate` | Two fingers turning about their midpoint, once past about 7 degrees; carries `rotation` and `rotation_delta` in radians (0.5.8) | yes |
| `swipe` | A pan that lifted fast (600 px/s) and far (40 px) enough: `direction` is `"left"`, `"right"`, `"up"` or `"down"`, after the pan's own `ended` (0.5.8) | yes |
| `key_down`, `key_up` | A key is pressed or released while the node, or a descendant, has focus (the root gets keys when nothing is focused). A `key_down` listener on a node **between the focused node and a scroll view, list or container that scrolls or chooses by keys** keeps every key from it (the engine's keyboard scrolling and `selection_mode` keys step aside; `prevent_default()` does not give one back): listen on the scroll view, list or container itself, or above it, to hear keys without blocking them (see [keyboard scrolling](../guide/nodes-and-layout.md#keyboard-scrolling) and [selecting rows](../guide/nodes-and-layout.md)). **Cancelable (new):** a `key_down` press (not a `key_up`) heard while a **text input** has focus can call `event.prevent_default()`; the engine then does not handle that key at all: no typing, deletion, caret move, select-all, undo or redo, paste or cut, no Tab in the field or focus traversal from it. The listener runs before the engine handles the key, so `node.get("text")` and `get("selection")` still read what they were before it, and a key nobody prevents is handled exactly as before. For any other focused node `prevent_default()` does nothing | yes |
| `input` | Committed text arrives for the focused text field | yes |
| `before_input` | **Cancelable (new).** A text input is about to edit its text: typing (including Space, and Enter and Tab in a multiline input, and an input method's commit), a paste, a cut, Backspace or Delete (with Ctrl, a word), Ctrl+Z and Ctrl+Y or Ctrl+Shift+Z. It fires before the engine changes anything, so `node.get("text")` is still the text before; `event.prevent_default()` cancels the edit entirely (no text change, no `input`, `change` or `caret_move`, nothing recorded for undo, the caret and selection as they were). `text` is what it inserts (`""` for a deletion), `start` and `end` the UTF-8 byte range of the current text it replaces (equal for a plain insertion; the same units as `selection`), `origin` what made it — `"typing"`, `"paste"`, `"cut"`, `"delete"`, `"undo"` or `"redo"` — and `selection` the `(anchor, caret)` before it. It fires only for an edit that would change something (not for a Backspace at the start, a read-only input, or text a `max_length` has no room for; `text` is the part that fits) and only on an input with a listener; it does not bubble and is not fired for `node.set(text=...)` or `node.undo()`/`redo()`. See [Cancelable key and edit hooks](../guide/text.md#cancelable-key-and-edit-hooks) | no |
| `focus`, `unfocus` | A node gains or loses keyboard focus | yes |
| `change` | A text field's text was changed by the user | no |
| `scroll` | A scroll view's or (0.6.11) virtual list's offset changed, by any cause: wheel, keys, `scroll_into_view`, focus, `set`, a thumb drag or page, or an animation, once a frame (0.4.2); on either axis of a `"both"` view, with `x` and `y` the offsets after it (0.6.11) | no |
| `animation_end` | An animation on the node ended: it ran to its end (`finished` is `True`), or it was replaced by another animation of the same property, or the property was set or `stop_animation`ped (`finished` is `False`); `property` names it. Delivered in the frame after, and after any `on_complete` callback (0.5.6) | no |
| `submit` | Enter in a single-line text input (0.5.6) | no |
| `compose_start`, `compose_update`, `compose_end` | An IME composition began, changed or ended in a text input; `text` is the preedit text and `preedit_cursor` the IME's cursor range. The commit follows as `input` and `change` (0.5.6) | no |
| `caret_move` | A text input's caret moved or its text changed by a key, click or drag; `caret` is its rectangle and `inserted` the bytes an edit inserted. Not for `set` (0.5.6) | no |
| `text_scroll` | A text input's text scrolled, by any cause: the wheel, the caret following, `set`, a scrollbar drag, an edit that moved it. `x`/`y` are the new offsets in pixels (positive: scrolled right and down) and `old_value`/`new_value` the `(x, y)` before and after. Once a frame or call at most, and not when nothing moved. Only an input with a listener is watched. See [A code editor from a text input](../guide/text.md#a-code-editor-from-a-text-input) (new) | no |
| `overwrite_change` | The user toggled a text input's overwrite mode with the Insert key; `old_value` and `new_value` are the modes. Not for `set(overwrite=...)` (0.6.7) | no |
| `terminal_escape` | A focused terminal's `escape_chord` or `escape_chord_reverse` was pressed: the key was not sent to the shell and focus moved on; `key` is the chord (`"ctrl+shift+escape"`), `related_target` the node that took focus (0.6.11) | yes |
| `selection_change` | The chosen rows of a `virtual_list`, or (0.6.13) the chosen children of a box, container or scroll view, with a `selection_mode` changed by a click, a key or a `set` (on a container `selection` and `anchor` are child nodes); once for each, with the whole set: `selection` (keys, ascending), `ranges`, `count`, `anchor` and `selection_source` (`"pointer"`, `"keyboard"`, `"api"`). See [Selecting rows of a virtual list](../guide/nodes-and-layout.md#selecting-rows-of-a-virtual-list) (0.6.12) | no |
| `reorder_start` | A drag of a row of a [reorderable](../guide/nodes-and-layout.md#reordering-rows) list began (the pointer went 4 dp): `from_index` and `item` (0.6.18) | no |
| `reorder` | A row of a reorderable list goes to a new place, by the pointer (let go in the list) or the keyboard (Alt plus an arrow): `from_index`, `to_index` (the row's index once it is taken out and put back), `item`, `count` (the rows the list has) and `reason` (`"pointer"` or `"keyboard"`). The engine changes nothing: move the row yourself (`list.insert_child(e.to_index, e.item)`). Not fired when the row would stay where it is. The engine announces the move politely as the list's `reorder_announce` says (0.6.18) | no |
| `reorder_cancel` | A row drag ended with nothing moved: `from_index`, `item` and `reason`, `"escape"`, `"capture_lost"` (the list's pointer capture went elsewhere), `"tree_changed"` (the row or the list left the tree, or the row is no longer where it was) or `"dropped_outside"` (let go more than 24 dp outside the list) (0.6.18) | no |
| `layout` | The node's laid-out size changed, or it was laid out for the first time, by any cause (a `set`, a parent's resize, a calc size, new text); `width`/`height` are the new size and `old_value`/`new_value` the `(width, height)` before (`None` the first time) and after. Only a node with a listener is watched; once a frame (0.5.7) | no |
| `dismiss` | An outside press or Escape asked a [layer](layers.md) to close | no |
| `a11y_action` | An assistive technology requested `increment`, `decrement`, `expand`, `collapse`, `scroll_into_view`, or `set_value` (its activate and focus requests arrive as `click` and `focus`) | yes |

### Propagation

A bubbling event runs the target's listener, then its parent's, and so on to
the root. Any listener can call `event.stop()` to end it. `event.target` is
where the event happened and `event.current` is the node whose listener is
running. Because `focus` and `unfocus` bubble, a container knows focus moved
somewhere inside it, and `event.target` says where.

### Focus

`focus` and `unfocus` each carry `event.related_target`: the node on the other
side of the move. It's the node losing focus for `focus` and the node gaining
it for `unfocus`. It's `None` when focus comes from, or goes to, nowhere in the
window. A search bar wrapping a text field and a clear button can use it to
tell focus moving between its own children from focus leaving it:

```python
def on_unfocus(e):
    if e.related_target not in (field, clear_button):
        close_suggestions()

bar.on("unfocus", on_unfocus)
```

`focus` also carries `event.focus_visible`, which says whether to draw a focus
indicator (Tesserae Engine draws none itself):

- `True` when focus arrived by keyboard: Tab, Shift+Tab, or an assistive
  technology's focus request.
- `False` when focus arrived from a pointer press.
- For `node.focus()` and other programmatic focus, whatever the last
  interaction was. Before any pointer press, that's `True`.

Key presses with Ctrl, Alt, or Meta held are shortcuts, not navigation, so they
don't count as keyboard input for this. This is the heuristic browsers use for
`:focus-visible`.

Raw input is delivered before what it caused, so a click delivers
`pointer_down`, then `pointer_up`, then `click`.

A `text` node is the target of pointer events like any node (0.6.11; before, only a
selectable or linked one was), so a tooltip listener on a label gets `pointer_enter` and
`pointer_leave`. `click` and the other bubbling events still reach the button around a
label, once, and the button stays hovered. Set `hit_testable=False` on a label or on an
icon (a `path`) to let a press fall to the node under it.

### Pointer capture

```python
def on_down(e):
    thumb.capture_pointer()

thumb.on("pointer_down", on_down)
thumb.on("pointer_move", lambda e: print(e.x))  # keeps firing off the thumb
```

`node.capture_pointer()` routes every later pointer event to `node`, wherever
the pointer goes, until a button is released or `node.release_pointer()` is
called. While captured, the capturing node is the target and events still
bubble from it. A node that holds the capture does **not** receive `key_down` (keys go to the focused node);
the way to end a drag from the keyboard is Escape, which sends the holder one `pointer_cancel` (0.6.12).

## Window listeners

```python
window.on("resize", lambda e: print(e.width, e.height))
window.on("close_requested", lambda e: e.cancel())  # keep the window open
```

| Event | Fires when | Payload |
| --- | --- | --- |
| `resize` | The window's client area changed size | `width`, `height` |
| `color_scheme` | The OS switched between light and dark | `dark` |
| `frame` | A frame was drawn and presented (0.5.4); fires every frame, so keep the handler cheap | `stats` |
| `reduced_motion` | The OS's reduce-motion preference changed (0.5.4) | `reduced_motion` |
| `high_contrast` | The OS's increased-contrast preference changed (0.5.4) | `high_contrast` |
| `scale_factor` | The window moved to a display with a different scale factor | `scale_factor` |
| `close_requested` | The user asked to close the window; `event.cancel()` keeps it open | — |
| `closed` | The window closed — by the user or by reaching `max_frames`. A [`LayerWindow`](layer-window.md) also says why (0.5.8) | `reason` on a `LayerWindow`: `"compositor"`, `"output_removed"` or `"app"`; `"stopped"` on any window when `LoopHandle.stop()` ended the run (0.5.9) |
| `dock_target` | During a docking drag, the pointer moved into another dock zone, or out of every zone | `side` |
| `file_hover` | Files are being dragged from the OS over the window (0.5.4); `paths` | — |
| `file_hover_cancel` | The file drag left the window or was abandoned (0.5.4) | — |
| `file_drop` | Files were dropped on the window (0.5.4); `paths` | — |
| `drag_end` | A drag this window started with [`start_drag`](window.md#start_drag) ended (new); `action` is `"copy"` or `"move"` (the target took the data; with `"move"` the app deletes its own copy) or `"none"` (cancelled, dropped where nothing accepted it, the target never finished, the compositor never took the drag, or a transfer was cut short or refused). Fires once per drag that started; a refused `start_drag` fires nothing | `action` |
| `dock_drop` | A docking drag ended with the primary button's release; the panel has moved to the zone there, if any | `panel`, `side` |
| `titlebar_double_click` | A double-click on a `window_region="drag"` node, only with `window.set(titlebar_double_click="event")` (0.6.12) | `x`, `y` |
| `dock_cancel` | A docking drag was cancelled with Escape (0.6.12): the panel stays in its zone and `dock_drop` never fires. If a zone was highlighted, `dock_target` fires first with `side=None` | `panel` |
| `maximized` | The window was maximized or restored (0.5.0) | `maximized` |
| `active` | The window gained or lost the OS's focus (0.5.0) | `active` |
| `occluded` | The window became completely hidden, or showed again (0.5.10; X11 and macOS only) | `occluded` |
| `titlebar_inset` | The area the OS's window controls take over the content changed — macOS's traffic lights on an undecorated window, 0 in fullscreen (0.5.0) | `titlebar_inset` |
| `configure` | A [`LayerWindow`](layer-window.md)'s surface was given a size by the compositor, first and on every change (0.5.8); `resize` fires too | `width`, `height` (logical) |
| `output_changed` | A `LayerWindow`'s surface entered an output (0.5.8) | `output` (its connector name) |
| `warning` | A `LayerWindow` setting the protocol accepts but ignores, such as an `exclusive_zone` its `anchor` cannot reserve (0.5.8) | `key` (the setting), `message` |
| `gpu_lost` | The GPU was lost — a driver fault, or a hang the driver's own timeout caught — and the run is ending (0.5.1) | `reason` (`"unknown"` or `"destroyed"`), `message` |
| `gpu_error` | The GPU reported an error; the draw that caused it was skipped. Once per distinct message (0.5.1) | `message` |
| `gpu_stalled` | A submitted frame hasn't completed after `gpu_watchdog` seconds (0.5.1) | `seconds` |

A window event has no node: `event.target` is `None`.

## Window properties

```python
window.set(title="Editor — draft.md")
window.get("scale_factor")  # 1.0 until App.run() opens the window
window.get("dark")          # True, False, or None where the OS can't say
window.get("reduced_motion")  # (0.5.4) True if the user asked for less motion
window.get("high_contrast")   # (0.5.4) True if the user asked for more contrast
```

`window.set(title=...)` changes the title, live if the window is open.
`window.set(partial_redraw=False)` redraws the whole window every frame
instead of only what changed ([Window](window.md)). `window.get(name)` reads
`width`, `height`, `title`, `scale_factor`, `dark`, `reduced_motion`, `high_contrast`, `partial_redraw`,
`partial_redraw_active`, or `show_damage`, and (0.5.0) `decorations`,
`fullscreen`, `min_width`, `min_height`, `maximized`, `minimized`, `active`,
`platform`, `resize_border`, `system_menu`, (0.6.12) `titlebar_double_click`, `resize_cursors`,
`undecorated_shadow`, `titlebar_inset`,
`native_controls`, and (0.5.1) `gpu_watchdog` — see
[Window controls and state](window.md#window-controls-and-state),
[macOS: the overlay title bar](window.md#macos-the-overlay-title-bar), and
[Title bar and borders](window.md#title-bar-and-borders).
`root` is the window's root node.

`dark` is the OS's appearance right now, so an app that follows it can start
in the right one and then listen to `color_scheme`. Linux reads it from the
desktop's settings portal, before `App.run()` too, and the portal's changes
arrive as `color_scheme`; macOS and Windows answer once the window is open,
and `None` before. `None` also means no portal answered (a headless session).

**Reduced motion and increased contrast** (0.5.4) are the OS's accessibility
preferences, read the same way. `window.get("reduced_motion")` is `True` when the
user asked the system to cut animation, `False` when they did not, and `None` where
the platform can't say; `get("high_contrast")` is the same for "more contrast". An
app that honors them reads them at start and listens for `reduced_motion` and
`high_contrast`:

```python
if window.get("reduced_motion"):
    ANIMATE_MS = 0                      # snap instead of easing
window.on("reduced_motion", lambda e: set_animations(not e.reduced_motion))
window.on("high_contrast", lambda e: use_high_contrast_palette(e.high_contrast))
```

(0.6.11) The engine's own animations follow the preference too: the scrollbar's fades, smooth scrolling
(`scroll_smooth_ms`) and the scroll snap settle (`scroll_snap_duration_ms`) take no time while it is on; a touch fling
(`fling_tau_ms`, `fling_stop_speed`, `fling_min_speed`) is the finger's own momentum and is not changed by it. `window.set(reduced_motion=True)` or
`False` overrides the OS for the window, and `None` (the default) follows it again; `get("reduced_motion")` then reads
the window's own say, else the OS's.

The engine reports them and changes nothing itself: durations are the app's to
shorten, and colors its to swap. Linux reads the settings portal's
`reduced-motion` and `contrast` (with GNOME's `enable-animations` and
`high-contrast` for an older portal, read and watched alike, but only where the newer keys are absent) and its changes arrive live; Windows reads the
client-area animation setting and the High Contrast theme, macOS the "Reduce motion"
and "Increase contrast" options. Windows and macOS announce no change, so the event
fires when the window regains focus after one. Only the Linux read is checked on real
hardware; the Windows and macOS code is compiled for those targets and untested.

## Event

| Field | Present for |
| --- | --- |
| `type` | every event |
| `target` | every node event — where it happened |
| `current` | node listener events — the node whose listener is running |
| `x`, `y` | pointer, wheel and `tablet` events — local to `current`; `scroll` — how far the content is scrolled right and down after the change (0.6.11); `text_scroll` — a text input's offsets after the change, in pixels (new) |
| `window_x`, `window_y` | pointer, wheel and `tablet` events — in the window |
| `button` | pointer events and pointer clicks — `"primary"`, `"secondary"`, `"middle"`, or the mouse's side buttons `"back"` and `"forward"` (0.4.1; they make no `click`) |
| `delta_x`, `delta_y` | `wheel` — pixels, positive scrolling right and down; with Shift held, a wheel with no horizontal part arrives as `delta_x` (0.4.3) |
| `pointer_id` | `touch_*` — which finger |
| `phase` | `pan`, `pinch` — `"began"`, `"changed"`, `"ended"`, `"cancelled"`; `tablet` — `"proximity_in"`, `"down"`, `"move"`, `"up"`, `"proximity_out"` (new) |
| `tool`, `pressure`, `tilt_x`, `tilt_y`, `distance`, `twist`, `buttons` | `tablet` — the tool (`"pen"`, `"eraser"`, `"brush"`, `"pencil"`, `"airbrush"`, `"finger"`, `"mouse"`, `"lens"`), pressure 0 to 1, tilt in degrees from vertical (-90 to 90), hover distance 0 to 1, twist in degrees (0 or more, under 360), and the buttons held as a list of `"tip"`, `"barrel"`, `"barrel2"` (new) |
| `count` | `tap` — 1, or 2 for a double tap; `selection_change` — how many rows are chosen; `reorder` — how many rows the list has |
| `from_index`, `to_index`, `item` | `reorder_start`, `reorder`, `reorder_cancel` — the row's index when the move began, where it goes (`reorder` only) and the row itself; `reason` is `"pointer"` or `"keyboard"` for `reorder` and the cancel reason for `reorder_cancel` |
| `start`, `end`, `origin` | `before_input` — the byte range of the current text the edit replaces, and what made it (`"typing"`, `"paste"`, `"cut"`, `"delete"`, `"undo"`, `"redo"`); `selection` is the `(anchor, caret)` before it (new) |
| `selection`, `ranges`, `anchor`, `selection_source` | `selection_change` — the chosen rows' keys (ascending; on a container, the chosen child nodes), the same set as half-open `(start, end)` pairs of indices, the row a range starts from (or `None`; on a container, that child node), and `"pointer"`, `"keyboard"` or `"api"` |
| `scale`, `scale_delta` | `pinch` — the distance between fingers over what it was at the start, and over what it was at the last event |
| `rotation`, `rotation_delta` | `rotate` — the angle the fingers have turned from where they started, and since the last event, in radians (positive is clockwise on the screen); the first event carries the whole turn so far |
| `direction` | `swipe` — `"left"`, `"right"`, `"up"` or `"down"`, the pan's larger axis; `velocity_x`/`velocity_y` and `total_x`/`total_y` come with it |
| `delta_x`, `delta_y` | (also) `pan`, `pinch` — how far the point (a pan's finger, a pinch's midpoint) moved since the last event |
| `total_x`, `total_y` | `pan`, `pinch` — how far it has moved in all |
| `velocity_x`, `velocity_y` | `pan` when it ends — the speed the finger lifted at, in pixels a second |
| `key`, `repeat` | `key_down`, `key_up` (`terminal_escape`: `key` is the chord) |
| `shift`, `ctrl`, `alt`, `meta` | pointer, wheel, key, click and `tablet` events |
| `text` | `input` — the committed text; `before_input` — the text the edit inserts (new) |
| `old_value`, `new_value` | `change` — the text; `scroll` — the offset of the view's main axis, which is its own on a `"vertical"` or `"horizontal"` view and the vertical one on a `"both"` view; `layout` — the `(width, height)` size before (`None` the first time) and after; `text_scroll` — the `(x, y)` offsets before and after (new) |
| `action`, `value` | `a11y_action`; `drag_end` has `action` only (`"copy"`, `"move"` or `"none"`) |
| `related_target` | `focus`, `unfocus` — the node on the other side of the move; `terminal_escape` — the node that took focus |
| `focus_visible` | `focus` — whether focus arrived by keyboard |
| `width`, `height` / `dark` / `scale_factor` | `resize` / `color_scheme` / `scale_factor` (and `layout` on a node: its new size) |
| `reduced_motion` / `high_contrast` | `reduced_motion` / `high_contrast` — the new preference |
| `stats` | `frame` — the frame's costs, the same dict as `window.frame_stats()["last"]`, with (new) `start`, `end` and `input` in seconds on `time.monotonic()`'s clock (see [`frame_stats`](window.md#frame_stats)) |
| `maximized` / `active` | `maximized` / `active` — the window's new state |
| `path`, `paths` | `file_hover`, `file_drop` — the dragged files' paths as `str`s; `path` is the first |
| `mimes`, `actions` | `drag_enter`, `drag_over`, `drag_leave`, `drop` — the offered MIME types (at most 64, names at most 255 bytes, control characters dropped), the offered actions (`"copy"`, `"move"`, `"link"`) (the pointer is `window_x`, `window_y`, `None` on an explicit `drag_leave`) |
| `href` | `link` — the clicked span's `link` string |
| `preedit_cursor` | `compose_start`, `compose_update` — the IME's `(start, end)` cursor range in the preedit text, or `None` |
| `caret`, `inserted` | `caret_move` — the caret's `(x, y, width, height)` in the node's coordinates, and the `(start, end)` bytes an edit inserted or `None` |
| `property`, `finished` | `animation_end` — the animated property, and whether it ran to the end (`False`: it was replaced or stopped) |
| `side` | `dock_target`, `dock_drop` — the dock zone under the pointer, or `None` |
| `panel` | `dock_drop`, `dock_cancel` — the dragged panel |

Methods: `stop()` ends propagation; `prevent_default()` prevents the default of
a cancelable event: `close_requested` leaves the window open, a `key_down` in a
focused text input is not handled by the engine, `before_input` cancels the
edit (new; any other event raises `ValueError`). `cancel()` is the same call.
`default_prevented` reads whether a listener has called it (new).

Key names are snake_case (`"enter"`, `"escape"`, `"arrow_left"`, `"page_up"`,
`"f5"`) for named keys, and the produced character (`"a"`, or `"A"` with Shift)
for character keys.

`Node` handles compare equal, and hash equal, when they name the same node —
`event.target == button` works, and nodes can key a dict.

## Testing without a display

`window.simulate(event, node=None, **fields)` delivers a synthetic event through
the same pipeline as real input, so every listener fires as it would live.

```python
window.simulate("click", node=button)
window.simulate("pointer_down", node=thumb, x=4, y=10, shift=True)
window.simulate("key_down", key="tab")
window.simulate("resize", width=800, height=600)
```

| Event | Fields |
| --- | --- |
| `pointer_down`, `pointer_up` | `node` and/or `x`, `y`; `button` |
| `pointer_move`, `pointer_enter`, `click`, `secondary_click` | `node` and/or `x`, `y` |
| `wheel` | `node` and/or `x`, `y`; `delta_x`, `delta_y` |
| `pointer_leave` | — (the pointer leaves the window) |
| `file_hover`, `file_drop` | `paths` (a list of str) or `path`; `node` and/or `x`, `y` for where they are over |
| `link` | `node` and `href` (a `str`); delivers the event as a click on a link would |
| `file_hover_cancel` | — |
| `drag_enter`, `drag_over`, `drag_leave`, `drop` | `mimes` (list of MIME `str`) and/or `data` (`{mime: bytes}`) to start a drag; `actions` (default `("copy",)`); `position=(x, y)` in window coordinates, or `node` and/or `x`, `y` |
| `drag_end` | `action`: `"copy"`, `"move"` or `"none"` (required); fires the window's `drag_end` as a finished `start_drag` does |
| `touch_start`, `touch_move`, `touch_end`, `touch_cancel` | `node` and/or `x`, `y`; `id` (default 0) tells fingers apart |
| `tablet` | `phase` (required: `"proximity_in"`, `"down"`, `"move"`, `"up"`, `"proximity_out"`); `node` and/or `x`, `y`; `tool` (default `"pen"`), `pressure`, `tilt_x`, `tilt_y`, `distance`, `twist` (default 0), `buttons` (a list of `"tip"`, `"barrel"`, `"barrel2"`; the engine sets `"tip"` itself); `shift`, `ctrl`, `alt`, `meta` |
| `trackpad_pinch` | `node` and/or `x`, `y`; `delta` (a magnification step, `1 + delta` the scale to apply), `phase` (`"started"`, `"moved"` — the default — `"ended"`, `"cancelled"`) |
| `key_down`, `key_up` | `key`; `repeat` |
| `input` | `text` |
| `focus`, `unfocus` | `node` |
| `a11y_action` | `node`, `action`; `value` for `set_value` |
| `resize` | `width`, `height` |
| `color_scheme` | `dark` |
| `reduced_motion`, `high_contrast` | `value` (a bool) |
| `scale_factor` | `scale_factor` |
| `close_requested`, `closed` | — |
| `maximized` / `active` | `maximized` / `active` — sets the window's state; the event fires only if it changed, as the live window's does. Before `App.run()`, `maximize()`/`restore()`/`minimize()` change the state with no event, so simulating the state you're already in fires nothing |

Pointer events aim at `node`'s center, at `x`/`y` local to `node`, or at
window-space `x`/`y` without a node. Pointer, wheel, click, and key events also
take `shift`, `ctrl`, `alt`, and `meta`. A simulated key press edits text and moves focus exactly
as a real one does — Ctrl+C/X/V/A included — and a focused terminal takes
every key, as it does live. Simulated pointer, touch and key events also reach the
parts of text handling that need the text layout (0.5.4): a press, drag and release
select text, a press and release on a link span fire `link`, two quick presses select a
word, and Shift+Up and Shift+Down move a selection a line, all as they do live (the text
layout comes from a headless renderer, and the clock is the window's, so `advance` moves
the double-click window). An unknown event or field raises `ValueError`.
