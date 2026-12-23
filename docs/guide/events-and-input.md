# Events and Input

<!-- doctest-setup
from tess_re import App, Window

window = Window(width=800, height=600)
window.root.set(padding=0, gap=0)
app = App()
zone = window.create("box", width=200, height=100, position="absolute", x=0, y=0)
button = window.create("box", width=100, height=40, focusable=True,
                       position="absolute", x=300, y=300)
label = window.create("text", text="-")
for node in (button, zone, label):
    window.root.add_child(node)
saved = []
def save():
    saved.append("saved")

def unsaved():
    return False
-->

Input reaches your code through listeners. `node.on(event, handler)`
registers one — replacing any earlier listener for that event on that node —
and `node.off(event)` removes it. A handler takes no arguments, or one: the
[`Event`](../reference/events.md#event).

<!-- doctest -->
```python
button.on("click", lambda: save())
button.on("pointer_down", lambda e: print(e.x, e.y, e.button))
window.simulate("click", node=button)
assert saved == ["saved"]
```

An exception in a handler is logged and doesn't stop the app. Every event,
and every field it carries, is in
[Events and Listeners](../reference/events.md).

## Bubbling

Most events bubble: the target's listener runs, then its parent's, and so on
up to the root, until one calls `event.stop()`. `event.target` is where it
happened; `event.current` is the node whose listener is running. So one
listener on a list handles a click on any row:

```python
def pick(event):
    if event.target in row_ids:
        select(row_ids[event.target])

list_box.on("click", pick)
```

`pointer_enter`, `pointer_leave`, `change`, `dismiss`, and `scroll` don't bubble.
`pointer_enter`/`pointer_leave` fire when the pointer enters or leaves the
node's whole subtree, not when it moves between the node and its children —
so a hover effect doesn't flicker as the pointer crosses a label.

## Pointer

A press delivers `pointer_down`, then `pointer_up`, then `click` if both
landed on the same node (`secondary_click` for the secondary button). The
middle button and the mouse's side buttons (`event.button` is `"back"` or
`"forward"`, 0.4.1) make no click; watch `pointer_down` for them. A wheel or
trackpad scroll arrives as `wheel`, with `delta_x`/`delta_y` in pixels,
positive right and down; it bubbles. With Shift held, a wheel with no
horizontal part arrives as `delta_x`, so it scrolls sideways (0.4.3).
`event.x`/`event.y` are local to `event.current`; `window_x`/`window_y` are
in the window. A text node is a target like any other (0.6.11), so a label can carry a
tooltip; hover sees it, but a press on a plain label is still its button's (`hit_testable=True` makes the label its own press target).
`hit_testable=False` makes any node transparent to
the pointer; `cursor` sets the pointer's shape over it.

A drag captures the pointer, so it keeps receiving events after the pointer
leaves it:

```python
def start(e):
    handle.capture_pointer()

handle.on("pointer_down", start)
handle.on("pointer_move", lambda e: resize_to(e.window_x))
```

Capture ends when the button is released, or on `release_pointer()`.

**Moves are coalesced.** A fast mouse sends hundreds of moves a second, so a window gets at most one `pointer_move` per batch of OS events, at the latest position; the positions in between are dropped, as a browser does for `pointermove`. Order is kept: a press, release, key or wheel that follows a move always sees that move's final position first. Use positions, not the count of moves; `Window.simulate("pointer_move")` is never coalesced.

**Cancelling a drag (0.6.12).** Escape while a gesture is held — a captured pointer, a scrollbar thumb drag, a
[dock drag](docking.md) — ends it: the node that held the capture gets one `pointer_cancel` (no `pointer_up`, no
`click`; the later release reaches nothing), a thumb drag puts its view back where it started, and a dock drag
leaves its panel in its zone (`dock_cancel`, never `dock_drop`). That Escape is consumed: it does not also reach
`key_down`, a focused terminal or text input, or close a popup or overlay. Without a gesture Escape is unchanged.
A node that holds the capture does not receive `key_down` (keys go to the focused node), so Escape-cancel is the
supported route; a splitter or slider an app drives itself is the app's to restore in its `pointer_cancel` handler.

**Scrolling at the edge during a drag (0.6.12).** `edge_scroll=True` on a `scroll_view` or `virtual_list` scrolls it
while a gesture is held and the pointer is within `edge_scroll_band` (24 dp) of its edge, from `edge_scroll_speed`
(8 dp per frame at 60 Hz at the band's inner edge) to 32 at the edge; see
[properties](../reference/properties.md#scrollbar-and-scroll-feel-0611).

## Touch and gestures

A touch screen (0.5.4) delivers each finger as `touch_start`, `touch_move`,
`touch_end` and `touch_cancel`, with `event.pointer_id` telling fingers apart.
A finger's events all go to the node it landed on, wherever it moves, so a drag
that leaves a node keeps reporting to it. The engine also recognizes four
gestures from the fingers and delivers them as events (rotate and swipe are new in 0.5.8):

| Event | When | Fields |
| --- | --- | --- |
| `tap` | a quick touch and release in place | `count` (2 for a double tap) |
| `long_press` | a touch held in place half a second | position |
| `pan` | one finger dragging past a 10 pixel slop | `phase`, `delta_x`/`delta_y` (since the last event), `total_x`/`total_y`, and on `"ended"` `velocity_x`/`velocity_y` in pixels a second |
| `rotate` | the same two fingers turning about their midpoint, past about 7 degrees (0.12 radians) | `phase`, `rotation` (radians from the start, positive clockwise on the screen), `rotation_delta` (since the last event; the first event carries the whole turn so far) |
| `swipe` | a pan that lifted at 600 pixels a second or more after traveling 40 pixels or more | `direction` (`"left"`, `"right"`, `"up"`, `"down"`: the larger axis), `velocity_x`/`velocity_y`, `total_x`/`total_y`; it follows the pan's own `ended` |
| `pinch` | two fingers moving together or apart; also a trackpad pinch | `phase`, `scale` (against the start), `scale_delta` (against the last event), `delta_x`/`delta_y` and `total_x`/`total_y` of the midpoint |

```python
canvas.on("pinch", lambda e: view.zoom_by(e.scale_delta, around=(e.window_x, e.window_y)))
canvas.on("pan", lambda e: view.pan_by(e.delta_x, e.delta_y))
photo.on("long_press", lambda: show_menu(photo))
```

The first finger on the screen is also the pointer, so an app written for a mouse
works under a finger: a tap is a `click`, and a touch hovers what it is over while
it is down. When that finger starts to pan, the press is cancelled instead
(`pointer_cancel`, no `click`), and the pan scrolls the scroll view or virtual
list under it, content following the finger. If a `pan` listener sits on the node
under the finger or an ancestor, the app has taken the pan and nothing scrolls,
unless the listener claims only one direction (see [Claiming one axis](#claiming-one-axis)).
A second finger is a pinch's, not a second pointer. Each touch event comes first,
then the pointer events it stands for, then the gesture it completes.

When the finger lifts mid-flick, the scroller it was dragging coasts on (0.5.4):
its offset eases to rest on an exponential decay from the release velocity,
stopping at the end of the content, and a finger landing on it, a wheel notch or
a thumb drag catches it where it is. A flick slower than about 150 pixels a second
does not coast, and an app that takes the pan with its own `pan` listener gets no
coast either (its own code decides what a lift means; the `ended` event carries
`velocity_x` and `velocity_y`). A trackpad or wheel with inertia of its own
already sends its own steady stream of scroll events, so those are left alone.
There is no overscroll bounce.

### Claiming one axis

A row that swipes sideways inside a list that scrolls up and down must take the
sideways pans and leave the others to the list. `claim_axis` on a `pan` listener says
which it takes: `"both"` (the default), `"x"`, `"y"` or `"none"`.

<!-- doctest -->
```python
from tess_re import Window

mail = Window(width=200, height=200)
row = mail.create("box", width=200, height=48)
mail.root.add_child(row)

def follow(e):
    if e.phase == "cancelled":
        row.set(translate_x=0)       # the list has this one: snap back closed
    else:
        row.set(translate_x=e.total_x)

row.on("pan", follow, claim_axis="x")
```

- The direction is decided once, when the touch passes `touch_slop`: the larger part of
  its travel, on the screen (a tie is horizontal; a right-to-left layout does not mirror it).
  Turning later changes nothing.
- The nearest listener (the node under the finger, then its ancestors) that takes that
  direction owns the whole pan: nothing scrolls and nothing coasts. With `"x"` its
  `delta_y`, `total_y` and `velocity_y` are 0; with `"y"` the `x` ones are.
- A listener that does not take it gets a single `pan` with `phase` `"cancelled"` (no
  `began` before it), and no other event of that pan. If no listener takes it, the scroll
  view or virtual list under the finger scrolls and coasts as usual. This holds even when
  nothing there can scroll.
- `swipe` is delivered as before, whoever owns the pan: check its `direction`.

A rotation comes with the pinch the same fingers make (a pinch's wobble under about
7 degrees is not one). A swipe is the pan plus its lift: a `pan` listener still gets
every step, and `swipe` says it was a flick and which way.

Two settings (0.5.8) make touch easier on imprecise fingers, both in layout pixels,
which are device-independent (a scale factor of 2 does not halve them):

<!-- doctest -->
```python
window.set(touch_slop=14)         # how far a finger may wander and still be a tap
window.set(touch_target_slop=10)  # a touch this near a button counts as on it
```

`touch_slop` (default 10) is how far a touch may move before it is a pan rather than
a tap or a long press. `touch_target_slop` (default 0, off) lets a touch that lands
within that distance of a node that listens for touches (`click`, `pointer_down`,
`tap`, `long_press`, `pan`, `swipe`, `pinch`, `rotate` or `touch_start`) go to that node, the
nearest one, when nothing under the finger listens: its touch events come from that node and the
press stands in for a pointer press on its box, so a near miss still clicks. The box is the node's layout box,
before any transform. A touch that lands on a listening node, or inside one, is never pulled elsewhere.

The rest of the recognizer's thresholds are properties too (0.6.12), each with its old value as the default:
`gesture_long_press_ms` (500), `gesture_tap_ms` (300), `gesture_double_tap_ms` (300) and `gesture_double_tap_px` (30),
`gesture_swipe_speed` (600 px/s) and `gesture_swipe_px` (40), `gesture_rotate_slop` (0.12 rad). For the mouse,
`multi_click_ms` (500) and `multi_click_px` (4) say how quick and near presses make a double or triple click in text,
and `drag_start_px` (0, off) holds back `pointer_move` listeners until a held press has moved that far. See
[Gesture, click and drag thresholds](../reference/window.md#gesture-click-and-drag-thresholds-0612).

<!-- doctest -->
```python
window.set(gesture_long_press_ms=400, multi_click_ms=400, drag_start_px=4)
```

Limits: layout pixels are not millimeters, so a screen that reports a scale factor of
1 but is physically dense gets a smaller finger than the default expects; `touch_slop`
and `touch_target_slop` are the app's to raise there (winit gives no physical size to
derive it from). And the engine's touch handling was written and tested with
simulated touches (`window.simulate`), not on a touch screen, so the coast's friction
is a considered default (a 0.35 second decay constant) that real fingers may want
tuned.

## Tablet and stylus

A pen on a graphics tablet reports more than a position: how hard it presses, how far it
leans, which of its buttons are held, and when it comes near the surface before it touches.
One event, `tablet`, carries all of that (new). A real tablet reports it on Wayland (see
[Real tablets](#real-tablets-wayland)); `window.simulate("tablet", ...)` makes the same event
to test with.

| Field | Meaning |
| --- | --- |
| `phase` | `"proximity_in"` (the tool came near), `"down"` (the tip touched), `"move"` (it moved, or a value changed, hovering or touching), `"up"` (the tip lifted), `"proximity_out"` (it went out of range) |
| `tool` | `"pen"`, `"eraser"`, `"brush"`, `"pencil"`, `"airbrush"`, `"finger"`, `"mouse"` or `"lens"` |
| `pressure` | 0 to 1 |
| `tilt_x`, `tilt_y` | degrees from vertical, -90 to 90: `tilt_x` to the right, `tilt_y` toward you; 0 when the tablet does not sense tilt |
| `distance` | how far the tool hovers, 0 (touching) to 1 |
| `twist` | the pen's turn about its own axis, degrees, 0 or more and under 360 |
| `buttons` | a list of the buttons held, from `"tip"`, `"barrel"` and `"barrel2"`, in that order |
| `window_x`, `window_y`, `x`, `y` | the position in the window, and local to `event.current`, as for a pointer event |
| `shift`, `ctrl`, `alt`, `meta` | the keyboard modifiers held |

How an event finds its node:

- A tool that is hovering reports to the node under it, so a canvas can draw a brush outline
  before the pen touches.
- A tool that touches the surface (`down`) is captured by the node under it until it lifts
  (`up`), as a pressed mouse button is. A stroke that wanders off the node, even out of the
  window, keeps reporting to it, and the node the stroke began on is the one that hears its `up`.
  If that node leaves the tree during the stroke, the rest of the stroke reaches nothing.
- An open modal [layer](layers.md) blocks a tool as it blocks the pointer: a hovering or
  touching-down tool over the page beneath reaches nothing, so no stroke can start there; over
  the layer it reaches the layer's nodes. A stroke already captured before the layer opened
  keeps its capture, as a held mouse button does, and ends with its `up` on the node it began on.
- Each kind of tool is captured on its own: a pen and an eraser can both be down, two pens
  cannot. After `up`, a hovering tool is hit-tested again.
- `tablet` bubbles. A tool with nothing listening on its path costs nothing beyond the
  hit test.
- The engine sets `"tip"` in `buttons` from the phase: it is there from `down` through every
  `move` before the `up`, and never otherwise, whatever the source says. A tool that goes out
  of range while it touches (`proximity_out` with no `up` before it), and one that comes back in
  range (`proximity_in`) or touches down again (`down`) while a stroke is still open, gets an `up`
  first, delivered to the node that stroke was captured by (at the new event's position), then
  the event itself; so every stroke ends with an `up` (unless the node it was on has left the tree).
- The engine emulates nothing. A tablet event makes no `click`, `pointer_down` or scroll; an
  app that wants a pen to press buttons listens for `tablet` and does it.
- **Pointer events alongside.** What a compositor sends a client's pen depends on whether the
  client asked for tablet events. sway's source shows that it simulates a pointer only for
  surfaces whose client has not bound the tablet protocol (or while its floating-window
  modifier is held), and sends tablet events otherwise, never both. KWin's source also has
  emulation only for clients without tablet support, and only behind an environment variable
  (`KWIN_WAYLAND_EMULATE_TABLET=1`), so it may not send such a pen as a pointer by default.
  That is read from the sources; it was not run on KWin, and no real device was used with
  either. So the engine asks for tablet events only once the app listens: until the first
  `tablet` listener (on any node, in any window) it does not touch the compositor's pen
  handling; from then on, over this app's windows and layer surfaces, expect the pen to send
  `tablet` and, on a compositor that behaves like sway, no `pointer_down`, `pointer_move`,
  `click` or scroll. Whether a pen still moves a pointer in an app that does not listen is the
  compositor's business, not the engine's. Nothing is filtered or merged, and a real mouse is
  never touched. An app that listens should let the pen press its own buttons (act on a `down`
  and `up` over a control; the engine emulates nothing). The engine keeps reading the tablets
  until the app ends; removing the listener does not hand the pen back.

<!-- doctest -->
```python
ink = []
def on_pen(e):
    ink.append((e.phase, e.tool, e.pressure, e.buttons, e.target == zone))
zone.on("tablet", on_pen)

window.simulate("tablet", node=zone, phase="proximity_in")
window.simulate("tablet", node=zone, phase="down", pressure=0.5, buttons=["barrel"])
# the pen wanders over the button: the stroke still belongs to `zone`
window.simulate("tablet", x=320, y=310, phase="move", pressure=0.75, tilt_x=30)
window.simulate("tablet", x=320, y=310, phase="up")
assert ink == [
    ("proximity_in", "pen", 0.0, [], True),
    ("down", "pen", 0.5, ["tip", "barrel"], True),
    ("move", "pen", 0.75, ["tip"], True),
    ("up", "pen", 0.0, [], True),
], ink

# hovering again goes to what is under the tool: the button, which does not listen
window.simulate("tablet", x=320, y=310, phase="move")
assert len(ink) == 4
```

`window.simulate("tablet", ...)` takes `phase` (required), `tool` (default `"pen"`), `pressure`,
`tilt_x`, `tilt_y`, `distance` and `twist` (default 0), `buttons` (a list of names, default
none) and `node` and/or `x`, `y` for the position like a pointer event; a value out of its
range, an unknown name, or a missing `phase` raises `ValueError`.

### Real tablets (Wayland)

On a Wayland compositor that has `zwp_tablet_v2` (the stable tablet protocol; sway and KWin advertise it),
every tablet tool over one of the app's windows or layer surfaces reports as `tablet` events,
through the same path `simulate` uses. A compositor without it, or any other platform, gives
nothing and no error.

- **When it starts.** On the loop's first turn after the first `tablet` listener
  (`node.on("tablet", ...)`), whether the listener was added before the app ran or while it
  runs. All seats are read; every tool is tracked on its own (two pens are two tools; as above,
  one capture per kind of tool).
- **One report per frame.** The tablet protocol groups a tool's changes into frames; the engine
  delivers one event per frame, with the phase worked out from what changed (the protocol's
  `down` and `up` and the tip button mean the same, and one change said twice counts once). A
  frame in which nothing changed delivers nothing. A frame that holds two transitions delivers
  both, in order: a tool that arrives with its tip down gives `proximity_in` then `down`, one
  that goes out of range or is unplugged while touching gives `up` then `proximity_out`.
- **Values.** `pressure` and `distance` are the protocol's 0 to 65535 as 0 to 1; `pressure` is
  always 0 while the tip is up and `distance` 0 while it is down. `tilt_x`, `tilt_y` are held
  to -90 to 90, and `twist` is the pen's rotation turned into 0 or more and under 360. The two
  barrel buttons are `"barrel"` and `"barrel2"`; other buttons, the slider and the wheel are not
  delivered, and neither are a tablet pad's buttons, rings, strips and dials.
- **Position.** Window coordinates like a pointer's, at the window's scale (on a layer surface,
  its scale), so `x`, `y`, `window_x` and `window_y` mean the same as in a pointer event.
- **Layer surfaces** (panels, bars, overlays) report like windows. A session-lock surface
  never does. A layer surface is not a `winit` window and has its own pointer and touch code,
  but its tablet events come from the same reader: a surface is found by its `wl_surface`, and
  the position is the surface-local logical position times the surface's scale, the same
  conversion a layer surface's pointer uses (a unit test in `layer.rs` pins that they agree). A
  layer surface that is not open yet gets nothing. `tools/tablet_kit.py` is the attended
  check with a real pen (see the contributor guide).
- **The tool's cursor** is not set by the engine and the node `cursor` property does not apply
  to a pen: what shows over a window is whatever the compositor does for a tool whose client
  set no cursor.
- **Not covered.** X11 (there a pen is the X server's pointer, and no tablet event arrives),
  Windows and macOS, and touch screens (see the touch events above).

## Files dragged from the OS

Dragging files from a file manager over the window and dropping them (0.5.4)
fires `file_hover` (with `paths`), then `file_drop` (with `paths`) or
`file_hover_cancel` if the drag leaves. Each goes to the node under the pointer,
bubbling, and to the window's own listener:

```python
drop_zone.on("file_hover", lambda e: drop_zone.set(stroke_color=ACCENT, stroke_width=2))
drop_zone.on("file_hover_cancel", lambda: drop_zone.set(stroke_width=0))
drop_zone.on("file_drop", lambda e: open_files(e.paths))

window.on("file_drop", lambda e: print("dropped anywhere:", e.paths))
```

`e.paths` is a list of path strings and `e.path` its first. A drop of several files
is one event, not one per file. The engine only reports the paths: reading the files
is yours.

Limits: the OS gives a file drag no position of its own while it is over the window,
so the node is the one under the pointer's last known position, which on some
platforms is where it was when the drag entered; for a full-window drop target,
listen on the window. On X11 this was measured (0.5.8): the pointer does not move during a drag, so a drop whose pointer never entered the window reaches the window's listener and no node's. File drag and drop works on Windows, macOS and X11. On Wayland it works through the typed drop target below, with the differences listed there (a real position, but no `file_hover`, because the paths are not read before the drop).

### Typed drag and drop

Four node events carry any drag from another app, not only files: `drag_enter`, `drag_over`,
`drag_leave` and `drop`. They are aimed like a pointer event: by a hit test at the pointer, so
`drag_over` goes to the node under it. When the pointer moves to another node the old one hears
`drag_leave` and the new one `drag_enter` first, and `drag_over` follows on the new one.
`drag_enter` and `drag_leave` stay on their node; `drag_over` and `drop` bubble.

<!-- doctest -->
```python
def over(e):
    if "text/plain;charset=utf-8" in e.mimes:       # names only: the data comes with the drop
        e.accept("text/plain;charset=utf-8", "copy")  # recorded: window.drag_accepted

def dropped(e):
    data = e.read("text/plain;charset=utf-8", timeout=0.5)   # bytes, or None if not offered
    if data is not None:
        label.set(text=data.decode("utf-8", "replace"))

zone.on("drag_over", over)
zone.on("drop", dropped)
```

* `e.mimes`: the offered types, at most 64, each at most 255 bytes, lowercase. A name must be
  plain ASCII `type/subtype`, optionally `;parameters`: names with spaces, control, format or
  separator characters (bidi overrides, zero-width marks, U+2028) are dropped from what a
  compositor offers and refused by `simulate`. Names compare ignoring case everywhere
  (`accept`, `read`, `data`): `"Text/URI-List"` is `"text/uri-list"`. `e.actions`: what the source allows (`"copy"`, `"move"`, `"link"`).
  `e.window_x`, `e.window_y`: the pointer in window coordinates (`None` on a `drag_leave` that is not caused by moving to another node).
* `e.accept(mime, action="copy")` works in a `drag_over` handler, on that event only (a stored
  older `drag_over` event cannot answer a later one); the last call stands, and each
  `drag_over` starts unanswered. The window keeps the answer (`window.drag_accepted`, a
  `(mime, action)` or `None`) and, on Wayland, the engine sends it to the compositor within about
  10 ms of the handlers returning: until the app has answered, nothing is accepted and the compositor
  shows the target as not droppable, so **a Wayland drop only reaches an app that accepts it** (see
  below for `file_drop` apps). `ValueError` for a type or action the drag does not offer.
* `e.read(mime, timeout=0.5)` works on `drop`: the bytes, or `None` for a type the drag did not
  offer. `timeout` is 0 to 30 seconds; all reads of one drop together return at most 64 MiB.
  Treat the bytes as untrusted input. Read inside the handler: the payload is dropped when the
  drop's handlers have returned (and on `drag_leave` or when another drag starts), and a later
  `read` on a stored event raises `ValueError("the drop has ended")`. Only what `accept` answered
  stays (`window.drag_accepted`).
* A drop of `text/uri-list` **also** fires the older events, so an app written for `file_drop`
  changes nothing: `file_hover` once when the drag enters (with the `file:` paths of the list; not on
  Wayland, where the paths are unknown until the drop),
  `file_hover_cancel` when it leaves, and `file_drop` after `drop`, the paths parsed from the
  list (`file:` URIs on this machine only: no host, `localhost`, or `file:/path`; `%XX` decoded;
  a raw `?` or `#` ends the path; entries with a NUL or invalid UTF-8 are skipped; comment and
  blank lines are ignored; at most 4096 entries are read, parsed once per drag). They are queued and merged as before.

Testing: `simulate` starts a drag with the first event that names `mimes` and/or `data`; later
events of the same drag need none.

<!-- doctest -->
```python
window.simulate("drag_enter", mimes=["text/plain;charset=utf-8"],
                data={"text/plain;charset=utf-8": b"hello"}, position=(40, 40), actions=("copy",))
window.simulate("drag_over", position=(41, 40))
assert window.drag_accepted == ("text/plain;charset=utf-8", "copy")   # `over` above accepted it
window.simulate("drop", position=(41, 40))      # or window.simulate("drag_leave") to cancel
assert label.get("text") == "hello"
```

`data` values are `bytes` (not `str`, not `bytearray`), at most 64 MiB in all, and each key must be
one of `mimes` (when `mimes` is left out, they are the keys). A bad name, more than 64 types or a
bad action raises `ValueError`. `simulate("drop")` delivers whether or not a handler accepted;
the compositor decides that on a real drop.

### Typed drops on Wayland

A Wayland session delivers typed drops (and with them `file_drop`) to windows and to layer
surfaces. How it differs from `simulate` and from X11:

* **Nothing is read before the drop.** While the drag is over the window the events carry the offered
  types, the actions the source allows (`"copy"` and `"move"`; Wayland has no `"link"`), and a real
  position (`window_x`, `window_y`: the compositor gives the pointer's place, which `winit` never did);
  no byte is requested until the user releases the button. So `file_hover` (it needs the paths) does
  **not** fire on Wayland; `file_drop` does, after the drop.
* **A Wayland drop only lands if the app accepted it.** `e.accept(mime, action)` in `drag_over` is
  how the compositor learns the window takes the drag (the cursor changes, and the drop happens at
  all). An app that only listens for `file_drop` need not call `accept`: if a `drag_over` ends with no
  answer, the offer lists `text/uri-list` and a `file_drop` listener exists (on the window or a node),
  the engine accepts `text/uri-list` for it (`copy` if the source allows it). The same answer is
  recorded in `window.drag_accepted`, on `simulate` too.
* **The bytes are read eagerly, at the drop.** The compositor hands the data over a pipe that must be
  read while the drop is being handled, and the handler runs on another thread from the connection, so
  the engine reads before it calls `drop`: the type the app accepted, `text/uri-list` if offered, and
  the other offered types the clipboard may also carry (`text/plain`, `text/plain;charset=utf-8`,
  `image/png`), at most 8 types, 64 MiB in all, 10 seconds in all. `e.read(mime)` is then a lookup:
  a type that was offered but not read (an app-specific name the app did not accept) gives `None`.
  The source is told the transfer is finished once the bytes are in hand, before the handler runs.
* **A failed read is not a drop.** If the accepted type cannot be read whole (the source stalls, or sends
  more than the cap), the source is **not** told the drop finished (it sees the drag cancelled and
  keeps its data, so a `"move"` never deletes what the app did not get) and the app hears
  `drag_leave`, not `drop`. Another offered type that fails is only missing from the payload.
* **Offers that are refused.** An offer with more than 256 type names, or with no usable name, is
  never accepted. Names are checked and truncated as above.
* **Scale.** Positions are scaled like pointer events: the compositor's logical position times the
  window's scale factor, then back to logical for the app.
* **Layer surfaces** (bars, panels, popups) take drops too, by the same code; their position uses
  the surface's own scale. A layer surface with no input region (click-through) cannot.
* **Not supported:** the `ask` action, and X11 typed drops beyond `text/uri-list` (X11 keeps
  `winit`'s path-only `file_drop`). Dragging data *out* is below.

### Dragging data out of a window

`window.start_drag(payload)` starts a drag that carries `payload`, a dict of MIME type to `bytes`,
out of the window, so another app (or another window of yours) can take it. It works on a Wayland
session whose compositor has a data device manager of version 3 (every current compositor does) and,
with the differences in the "On X11" bullet below, on an X11 session.

```python
def press(e):
    started = window.start_drag(
        {"text/plain;charset=utf-8": b"hello", "text/uri-list": b"file:///tmp/a.png\r\n"},
        actions=("copy", "move"),
        image=card,                   # optional icon: a Node, or (width, height, 4 * width * height bytes)
        hotspot=None,                 # the icon's pixel under the pointer (a Node: default = where you pressed)
    )
    if not started:
        ...                           # refused: see below

card.on("pointer_down", press)
window.on("drag_end", lambda e: forget(card) if e.action == "move" else None)
```

* **Only from a press.** Call it from inside a `pointer_down` handler (or a `pointer_move` handler
  while the button is still held), on the window the press happened in. Anywhere else (a timer, a
  background task, a key handler) it returns `False`: a drag can only start with a pointer button
  that is held down, and the compositor checks the press itself. A drag that starts takes the press as
  a window move does: the pressed node hears `pointer_cancel`, no `pointer_up` or `click` follows, and
  the engine's own window drag (`window_region="drag"`) does not also start.
* **`False` is a refusal, not an error.** It also means: the payload broke the clipboard's rules
  (only `image/png`, `text/plain;charset=utf-8`, `text/plain` and `text/uri-list` may be dragged, at
  most 8 types and 64 MiB in all, no type twice, at least one type), a drag of this process is already
  running (one at a time), the window is headless or a `LayerWindow` (a layer surface cannot start one), the
  compositor has no data device manager of version 3, or, on X11, a type of the payload is too big
  for one X request (see below). `ValueError` is for arguments of the
  wrong shape: `payload` not a dict of `str` to `bytes`, an empty or unknown `actions` (`"link"`
  too: Wayland has no such action), an `image` that is not `(width, height, rgba bytes)` of at most
  256 by 256 with exactly 4 bytes a pixel, a `hotspot` that is not two integers.
* **What is sent, and when.** (On X11 the bytes are readable by any local client after the drop;
  see the X11 notes below.) The *types* are announced to every window the pointer passes over
  (the protocol makes that unavoidable); the *bytes* are only sent after the drop, when the target
  asks for them. A target that asks while the pointer still hovers (some toolkits read for a
  preview) gets nothing, an empty read, until the drop; do not put a secret in a payload all the
  same, since the drop target is whatever window the user releases over. Bounded writer threads
  send the bytes (at most 8 at once for the whole process, shared with the clipboard; one stops
  after 120 seconds in all or 30 seconds with no progress, and as soon as the drag ends), and
  never after the drag ended. The payload is held until then and dropped with the drag.
* **`drag_end`.** The window hears it exactly once per drag that started, with `e.action`:
  `"copy"` or `"move"` when a target took the data, `"none"` when the drag was cancelled (Escape),
  dropped where nothing accepted it, or the target never finished, or the compositor never took the
  drag (a quick click that was released before the compositor handled the request; the engine
  sees that on its own pointer and ends it), or **a transfer was cut short or refused**: a target
  that asked too early, a reader that stalled or closed its end, a payload the writers could not
  serve. A cut transfer ends `"none"` even if the target reported success, so the app does not
  delete what the target may not have. **`"move"` is still not a guarantee of delivery beyond that**:
  it only reports that the target asked the source to move the data, and the app deletes its own
  copy, the engine never does. A drag still being carried after 10 minutes is ended as `"none"`.
  A drag whose `start_drag` returned `False` never reports `drag_end`.
* **A node as the icon.** `image=node` renders that node of the window offscreen (the same path as
  `Window.snapshot`, so it needs a GPU adapter; a software one will do) at scale 1, cuts its box out
  of the window, and shrinks it with a box filter, aspect kept, if it is over 256 by 256 (nothing is
  refused for size). The icon is the node's box as the window draws it, so a sibling that overlaps
  it or an ancestor's clip shows. The render happens inside the handler, only once the drag is
  allowed. With a node, `hotspot` is in the node's own pixels (scaled with the icon; for a rotated or mirrored node the box is its bounding box, and the hotspot is counted from that box's corner) and defaults to
  where the pointer is inside the node, so the node does not jump under the pointer. A node of another
  window, a destroyed one, or one with no area inside the window is a `ValueError`.
* **The icon** (Wayland only: not drawn on X11) is a surface at scale 1 (one image pixel is one logical pixel, not scaled for a
  HiDPI output); without `image` the compositor shows its own. A compositor that cannot make the
  icon surface still drags, with its default icon.
* **On X11** (the drag source of a window on an X session, XDND version 5; a second X connection
  of the engine carries the drag, so nothing about `winit`'s own windows changes) a drag works the
  same way, with these differences:
    * *The icon is not drawn:* `image` and `hotspot` are accepted and ignored, and the pointer
      keeps the window's own cursor (the press's implicit pointer grab stays with the window, and
      a second X client cannot take it, so the engine does not grab: it polls the pointer).
    * *The window keeps hearing the pointer* while the drag runs (`pointer_move` events, and the
      `pointer_up` when the button is released), unlike Wayland, where the compositor takes the
      pointer away. The press is ended as on Wayland (`pointer_cancel`), so an app that guards its
      own handlers on "a press is active" sees no click; an app that also tracks raw
      `pointer_move` should ignore them between `start_drag` and `drag_end`.
    * *One property write:* there is no INCR, so every type of the payload must fit one X request
      (the server's maximum, about 16 MiB with BIG-REQUESTS); a larger payload makes `start_drag`
      return `False` (the clipboard allows up to 64 MiB, a Wayland drag too).
    * *`start_drag` must be called while a button is held with the pointer inside the window*; the
      engine checks that on the X server itself, so a drag cannot start from a stale press.
    * *Action:* with `("copy", "move")` the proposed action is `copy`, and `move` while Shift is
      held (Control forces `copy`); with one action, that one. A target that answers with anything
      else (`private`, `ask`, `link`) is treated as not accepting. `drag_end` is the action the
      target reports in `XdndFinished` (version 5); a target older than version 5 never says it
      is done, so the drag ends two seconds after its last request for the bytes (ten seconds
      after the drop if it never asks) with the action it accepted. Targets of XDND version 2 or
      older are not offered the drag.
    * *Escape* cancels (`drag_end` `"none"`): the engine reads the Escape key's state from the X
      server every few milliseconds while the drag is carried (and nothing else of the keyboard).
      It is read **globally**: an Escape pressed in any other app cancels the drag too, and that
      app sees the key as well.
    * ***The bytes are not private on X11.*** The X server cannot tell who asks for a selection,
      so from the drop until the drag ends **any local X client can read the payload**, as with the
      X clipboard. **Do not put a secret in an X11 drag payload.** The engine only filters
      requests (none before `XdndDrop`; each type at most twice; none once the target said it is
      finished; a version 5 target that read the bytes and does not finish within 5 seconds is
      given up on and the drag ends `"none"`; requests that look forged are refused). Those
      filters stop accidents and blind clients, not a hostile program on the same display.
    * *Not trusted either:* a target's `XdndStatus` and `XdndFinished` can be forged by any X client
      too, so `"move"` is believed only after a type was really read (and is the action the target
      accepted, never one named by the finish message), but `"move"` is still no proof the right
      program got the data. `UTF8_STRING` is offered as well for UTF-8 text.
    * *Dropping in:* typed drops into a tre window on X11 stay as before: `winit` answers the
      protocol itself and only `text/uri-list` arrives, as `file_drop`.
* **Tests.** In a headless window `start_drag` returns `False` (`simulate("pointer_down", ...)` runs
  the handler, but there is no window to drag from); `window.simulate("drag_end", action="copy")`
  fires the end, so a handler can be tested without a compositor.

## Focus and the keyboard

A node takes keyboard focus once it's `focusable=True`; text inputs and
terminals are focusable already. Tab and Shift+Tab move through focusable
nodes in tree order, and `tab_index` changes the order: positive values come
first, and a negative one leaves the node out of the Tab order while still
focusable by click and `focus()`. A click focuses the nearest focusable node
under the pointer.

The focused node gets `key_down`/`key_up`, which bubble; when nothing is
focused, the root gets them. Enter and Space on a focused node fire `click` —
except in a text input or terminal, which take every key — so a focusable box
is already a keyboard button. Keys the focused node doesn't use scroll the
nearest scroll view around it (0.4.2), unless Ctrl, Alt, or Meta is held (0.4.3) — see
[Keyboard scrolling](nodes-and-layout.md#keyboard-scrolling).

`focus` and `unfocus` bubble too, and carry `related_target`, the node on the
other side of the move, so a composite widget can tell focus moving between
its own parts from focus leaving it. `focus` also carries `focus_visible`:
`True` when focus came from the keyboard or an assistive technology, `False`
after a pointer press — the rule browsers use for `:focus-visible`, and the
one to show a focus ring by. Tesserae Engine draws no focus ring itself.

## Text input

A focused `"text_input"` handles its own editing: typing, the arrow keys and
Home/End (with Shift to select), Backspace and Delete, Enter in a `multiline`
input, and Ctrl+C, Ctrl+X, Ctrl+V, and Ctrl+A. Ctrl+Left and Right, Ctrl+Backspace and
Delete work by word, Insert toggles an overwrite mode, and a double or triple click selects
a word or a string. In a `multiline` input with a `wrap` the caret keys, Page Up and Page Down
included, go by the rows it shows (see [Text](text.md#keys-rows-and-clicks-in-a-text-input-067));
otherwise Page Up and Page Down are left alone, to scroll the view around it. Two events report it:

- `input` — committed text arrived (`event.text`), from typing, an input
  method, or a paste.
- `change` — the user changed the text (`event.old_value`,
  `event.new_value`). Setting `text` from code fires no `change`.

With `history=True`, Ctrl+Z undoes and Ctrl+Shift+Z or Ctrl+Y redoes the engine's own edits. A `key_down`
listener can call `event.prevent_default()` to take a key away from the input, and a cancelable `before_input`
event can refuse an edit before it happens: see [Undo and redo](text.md#undo-and-redo) and
[Cancelable key and edit hooks](text.md#cancelable-key-and-edit-hooks).

## Clipboard

`window.read_clipboard()` returns the OS clipboard's text and
`window.write_clipboard(text)` replaces it. Neither raises: where no clipboard
service is reachable they return `None` and `False`. They use the Wayland
data-control connection of [`app.clipboard`](clipboard.md) where the app has one, else the OS
clipboard library. What a window writes stays on the clipboard while it runs. An `obscured` text input never copies
or cuts.

For images and other formats, the primary selection, and a change event, use
[`app.clipboard`](clipboard.md).

## Idle watch

`app.idle_watch(seconds)` tells the app when the user has stopped using the computer, and when they come
back, with no window and no keyboard focus. It uses the compositor's `ext_idle_notifier_v1` (sway, KWin and
other Wayland compositors with the protocol) and returns `None` where there is nothing to ask: no Wayland
display, an X11 session, headless, or a compositor without the protocol.

<!-- doctest -->
```python
def going_idle(watch):
    print("idle: dim the bar")

def back(watch):
    print("resumed")

watch = app.idle_watch(300, on_idle=going_idle, on_resume=back)
if watch is None:
    print("no idle protocol here")
# later: watch.close()
assert watch is None          # no Wayland display in a headless run
```

* **Events.** `"idle"` fires once the first seat has had no input for `seconds`; `"resume"` fires on its next
  input. A handler takes the watch or nothing and runs on the loop's thread in `run()`. Register with
  `on_idle=` / `on_resume=` or `watch.on("idle", handler)`; `watch.off(...)` removes one. A repeated report of
  the state the watch already has is ignored. `watch.idle` is the state the handlers have been told.
* **Inhibitors.** With the default `respect_inhibitors=True` the compositor does not report idle while an idle
  inhibitor (a video player, a presentation) is active: the watch means "the session is unused". With
  `respect_inhibitors=False` the watch looks at input only (`get_input_idle_notification`, protocol version
  2; a compositor with version 1 only answers as if it were `True`, and `watch.respect_inhibitors` then reads `True`, the effective value).
* **Limits.** `seconds` must be a finite number above 0 and at most 24 days (2073600); otherwise `ValueError`.
  At most 8 watches are open at once (`RuntimeError`); `watch.close()` frees a slot and may be called twice.
  The first seat is used.
* **Privacy.** Whether the user is idle is an activity signal. The protocol lets any client on the compositor
  observe it, and tre adds nothing to it: an event carries only the watch, and nothing is logged.
* **Tests.** `app.simulate_idle_watch(seconds)` makes a watch no compositor is asked about, and
  `app.simulate("idle", watch=w)` / `app.simulate("resume", watch=w)` move it.

## Window events

`window.on(event, handler)` listens to the window itself:

| Event | When |
| --- | --- |
| `resize` | its size changed (`width`, `height`) |
| `color_scheme` | the OS switched light or dark (`dark`); `window.get("dark")` reads it now |
| `scale_factor` | it moved to a display with another scale (`scale_factor`) |
| `close_requested` | the user asked to close it — `event.cancel()` keeps it open |
| `closed` | it closed |
| `dock_target`, `dock_drop`, `dock_cancel` | a [docking](docking.md) drag moved, ended or was cancelled with Escape |

<!-- doctest -->
```python
window.on("close_requested", lambda e: e.cancel() if unsaved() else None)
```

## Testing without a display

`window.simulate(event, node=None, **fields)` sends a synthetic event
through the same pipeline real input takes — hit testing, bubbling, focus,
text editing, the clipboard shortcuts — so tests need no display:

```python
window.simulate("click", node=button)
window.simulate("pointer_down", node=thumb, x=4, y=10)
window.simulate("key_down", key="tab", shift=True)
window.simulate("input", text="hello")
window.simulate("key_down", key="a", ctrl=True)
window.simulate("resize", width=800, height=600)
```

Pointer events aim at `node`'s center, at `x`/`y` local to it, or at window
coordinates when there's no node. Pair it with
[`window.advance`](animation.md#testing-animations) for anything animated.
