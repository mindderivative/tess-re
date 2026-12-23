# Upgrading to 0.6.x

0.6.0 renames the Python package from `tre` to `tess_re`, and the environment
variables from `TRE_*` to `TESS_RE_*`. Nothing else changed: every class,
function, property and event keeps its name, so a search and replace is the
whole migration. There is no alias and no fallback: `import tre` raises
`ModuleNotFoundError` on 0.6.0, and the old variables are ignored.

The names moved so that the Tesserae projects share one prefix and cannot
collide with other packages: `tess_re` (this engine), `tess_ui`, `tess_el`,
`tess_dl` and `tess_shell`.

The PyPI name does not change: `pip install tesserae-engine`.

## 0.6.0

### Renamed

- **The import name.** `import tre` becomes `import tess_re`, `from tre import
  Window` becomes `from tess_re import Window`, and so on for `tre._core`,
  `tre.snapshot` and the rest. A project that supports both 0.5.x and 0.6.x
  can write `try: import tess_re as tre` / `except ModuleNotFoundError: import
  tre`.
- **The environment variables.** Add `TESS_RE_` in place of `TRE_`; the rest of
  each name is unchanged.

  | Before | After |
  |---|---|
  | `TRE_GPU_DEVICES` | `TESS_RE_GPU_DEVICES` |
  | `TRE_GPU_MEMORY` | `TESS_RE_GPU_MEMORY` |
  | `TRE_GPU_RENDERERS` | `TESS_RE_GPU_RENDERERS` |
  | `TRE_DAMAGE_FULL` | `TESS_RE_DAMAGE_FULL` |
  | `TRE_DAMAGE_VERIFY` | `TESS_RE_DAMAGE_VERIFY` |
  | `TRE_SCROLL_BLIT_MIN_NODES` | `TESS_RE_SCROLL_BLIT_MIN_NODES` |
  | `TRE_SCROLL_BLIT_OFF` | `TESS_RE_SCROLL_BLIT_OFF` |
  | `TRE_FORBID_REMOVED` | `TESS_RE_FORBID_REMOVED` |

  The variables that only the test suite and the tools read changed the same
  way: `TRE_TEST_FORCE_FALLBACK`, `TRE_TEST_PARTIAL`, `TRE_TEST_SIZE`,
  `TRE_TEST_WINDOWS`, `TRE_LIVE_INPUT`, `TRE_LIVE_CLIPBOARD`,
  `TRE_LIVE_BOTTOM_INSET`, `TRE_PRIVATE_COMPOSITOR`, `TRE_RUN_BENCHMARK` and
  `TRE_ICD_DIR`.
- **Error and log text.** Messages that named the engine as `tre` (shader
  errors, GPU debug labels, the default window title) say `tess_re` now. Code
  that matches on that text needs the new word.
- **Exception module.** `UnsupportedPlatform.__module__` is `tess_re`.

### Not changed

- The PyPI distribution name, `tesserae-engine`.
- Every public name inside the package.
- The names of the engine's own threads (`tre-gpu-wake`, `tre-timer-wake`,
  `tre-appearance`, `tre-layer`), so a tool that looks them up by name keeps
  working.
- Earlier upgrade pages (0.3.x to 0.5.x) still say `tre` and `TRE_*`: that was
  right for those releases.

### Check your project

```sh
grep -rnE '\btre\b|TRE_' --include='*.py' --include='*.toml' --include='*.yml' --include='*.sh' .
```

## 0.6.1

### Changed

- **A callback that queues itself stops with the loop (#260).** Once `App.run()` has decided to end (the last
  window closed, or `LoopHandle.stop()`), queued `LoopHandle.call_soon` callbacks are no longer run, so one
  that queues itself again cannot keep `run()` from returning. On macOS (0.5.9 to 0.6.0) such a callback kept
  `run()` from returning after the last window closed. A callback that ran once more after the last window's
  `closed` event now does not. A loop with `keep_alive=True` and no window still runs them.

## 0.6.2

### Changed

- **An unsized text node measures to its content (#263).** Until 0.6.1 a text
  node with no `width` or `height` was zero wide and zero tall, so a centered
  label wrapped one word to a line and an effect over it cropped the text.
  `width="fit-content"` and `height="fit-content"` (0.5.7) were the opt-in. Now
  unset, `"auto"` and `"fit-content"` are the same thing on a text node, on both
  sides: the size of its text.
- **A fit width is the text plus 2 pixels.** A box exactly as wide as the
  measured text can cut it off or wrap its last word. The extra pixels apply
  whenever a text node fits its width, including an explicit `"fit-content"`
  from 0.5.7, so a label you already opted in is 2 px wider. The height is
  exact. A long label is still narrowed to the space its parent offers and wraps
  there; the 2 pixels never make it overflow.
- **`get` reads `"fit-content"`.** `label.get("width")` and `get("height")` return
  `"fit-content"` for a text side that fits, where an unsized one read `"auto"`
  before. A box still reads `"auto"`.
- **`window.measure_text` is unchanged.** It returns the exact size with no extra
  pixels, so code that sizes text by hand from it keeps its numbers.

### Fixed

- **A change to one window made in another window's callback is drawn (#264).** A node set in window B from a
  timer or listener of window A could wait for the next unrelated wake of the loop before it was drawn, in about
  half of all processes with two layer surfaces (the draw order differs per process). It is drawn at once now, so a
  queued no-op `call_soon` after every cross-window change is no longer needed. Nothing to change in your code.

### What may move

- A text node in a `Row` takes its text's width instead of 0. Its height is still
  the row's when the row stretches.
- A text node in a centering or start-aligned box takes its text's size instead of
  0 by 0. In a stretching box it still fills the box's width, as in CSS.
- A passthrough effect over padded text now draws it whole.

### To get the old behavior

Give the side a number: `width=0, height=0`, or any size you want. A percentage
or a `calc(...)` size also takes that side off fit.

```python
label = window.create("text", text="Hi", width=0, height=0)   # the old unsized text
```

### Check your project

Search for text nodes you create without a size and look at the ones inside a
`Row`, a centering box or an anchored layer. The tests that pinned the old zero
(for example a label asserted to be `layout_width == 0`) need the new rule.

## 0.6.3

### Added

- **`PopupWindow(geometry=...)` (#266).** `geometry=(x, y, width, height)` names the popup proper inside a
  larger surface, so a transparent margin that holds a shadow is not placed, flipped or slid by the
  compositor. Nothing changes without it. See the
  [reference](reference/layer-window.md#popupwindow) and
  [Menus from a bar](guide/menus-from-a-bar.md).

## 0.6.4

Additions only, with one thing that can break (see Shader joins). Nothing else changes
without asking for it.

- **`transform_origin` (#269, TRE-REQ-013 step 1).** `scale` and `rotation_deg` turn about a point
  you choose: `node.set(transform_origin=(0, 0))` is the top-left corner, `(1, 1)` the bottom-right, as
  fractions of the box. The default `(0.5, 0.5)` is the center, as before, so nothing changes
  without it. See [Painting](guide/painting.md).
- **`corner_style` (#269, TRE-REQ-013 step 1).** `"concave"` (or a 4-tuple of `"round"` and
  `"concave"`, ordered as `corner_radius`) makes a box corner curve inward about the box's corner, so a
  small box is the fillet between two shapes. The default `"round"` is a plain rounded box, as before.
  See [Painting](guide/painting.md).
- **Shader joins (#270, TRE-REQ-013 step 2).** `shader.animate(name, to, duration_ms, easing)` eases a
  uniform with the engine's clock (no Python per frame); `hit_path` gives any node the shape a click
  hits, in the node's own pixels, so a shader's notches let clicks through; a shader may call the
  helpers `sd_circle`, `sd_box`, `sd_round_box`, `sd_round_union`, `sd_smooth_union` and `sd_coverage`; and
  `frame.scale` is the display scale. **One thing can break:** a shader that declares a function with one
  of the helper names is rejected, as for any other name tess_re's prelude takes; rename it. Nothing else
  changes. See [Shaders](reference/shader.md).
- **`morph` on a path (#271, TRE-REQ-013 step 3).** `morph="structure"` morphs two paths with the same
  commands number by number, so arcs stay arcs and every mid-frame is exact; `"strict"` raises for a pair
  that differs. The default `"resample"` is the morph as it was. See
  [Morphing paths](guide/animation.md#morphing-paths).
- **Parametric paths (#272, TRE-REQ-013 step 4).** A path's `data` with `{expression}` holes and
  `params={...}`, moved by `node.animate_param(name, to, duration_ms, easing)`, is filled in by the engine
  each tick. Plain data is unchanged; only a `{` in `data` makes it a template (a `{` was never valid path
  data). See [A path with parameters](guide/animation.md#a-path-with-parameters).
- **Fixed: an animation started by a timer.** A timer that called `animate` ran after the frame's tick,
  and the window, told nothing was animating, drew once and slept, so the animation did not move until
  something else woke the window. It now draws every frame it runs. (Found while measuring #272; present
  before 0.6.4.)

## 0.6.5

- **`PopupWindow(input_region=)` (#282, TRE-REQ-014).** A popup with a transparent shadow margin took clicks
  in that margin. `input_region=[(x, y, w, h), ...]`, `[]`, or `"geometry"` (the body) limits where it takes
  input, and `popup.set(input_region=...)` changes it; the default `None` is the whole surface, as before.
  See [`PopupWindow`](reference/layer-window.md#popupwindow).

## 0.6.6

- **`wrap` and `overflow` on a `text_input` (#285, TRE-REQ-016).** A multiline input takes `wrap="word"` or
  `"none"`; a single-line one takes `overflow="scroll"`, `"ellipsis"` or `"clip"`, and stays one line. The
  scroll follows the caret by the shaped text. Both default to `None`, which is exactly the 0.6.5 behavior (a
  single-line input wraps by word, a multiline one keeps each line whole), so nothing changes without them. Before,
  both properties raised `ValueError` on a text input. See [Long lines in a text input](guide/text.md#long-lines-in-a-text-input-066).

## 0.6.7

- **A text input's caret keys, Insert and double click (#288, TRE-REQ-017).** In a multiline input with a `wrap`
  (either value), Up, Down, Home, End, Page Up and Page Down go by the visual row, keep the column, and take Shift
  for selecting. Every text input gains Ctrl+Left/Right and Ctrl+Backspace/Delete by word, Ctrl+Home/End, an
  `overwrite` property toggled by the Insert key (with an `overwrite_change` event and a block caret), and double
  click (a word) and triple click (a string up to the spaces) selection. **Behavior changes, in every text input:**
  Ctrl+Left, Ctrl+Right, Ctrl+Backspace and Ctrl+Delete moved or deleted one character and now work by word; Ctrl+Home and
  Ctrl+End in a multiline input went to the start or end of the line and now go to the start or end of the text; and a
  double or triple click used to place the caret only and now selects, so code that clicks twice quickly (a test
  clicking one input twice) selects a word: advance the clock between clicks. A multiline input with no `wrap` keeps
  its 0.6.6 Up, Down, Home, End and Page keys. See
  [Keys, rows and clicks](guide/text.md#keys-rows-and-clicks-in-a-text-input-067).

## 0.6.8 (2026-11-15)

Nothing you have written breaks. A new text-input property, a new launcher call, and two fixes:

- **Setting a text input's `text` to the text it already holds changes nothing (T-037).** It used to move the caret to
  the end and drop the selection, so a framework that binds `text` two-way and sets it again after every keystroke
  threw the caret to the end whenever you typed in the middle. The caret and the selection now stay, and no `change`
  event fires. Setting a *different* text is as before: the caret goes to its end and the selection is cleared.

- **`Window.request_activation_token(callback, app_id=None)` (T-051, new, nothing to migrate).** A launcher asks for an
  `xdg_activation_v1` token and starts the program it launches with `XDG_ACTIVATION_TOKEN` set to it, so the
  compositor focuses the new window. Works on a `Window` and a `LayerWindow`; the callback gets the token, or `None`.
  See [Launching an app and giving it focus](guide/bars-and-panels.md#launching-an-app-and-giving-it-focus).

- **`tab_navigates` on a multiline `text_input` (T-018, TRE-REQ-018, new, nothing to migrate).** Set it and Tab and
  Shift+Tab move focus out of the input instead of typing a tab character, as from a single-line input. Off by
  default, so every existing multiline input behaves as before. See [Text input](guide/text.md#text-input).
- **A popup or layer window closed before it is placed now closes (T-019, TRE-REQ-019, a fix).** `close()` called in the
  same loop turn as `App.add_window`, before the compositor's first configure, used to be ignored: the surface appeared
  and stayed, and neither `close_requested` nor `closed` came. The close is now remembered and made when the surface
  exists, with the same events (`closed`, reason `"app"`). Code that worked around it by guarding its own close can
  drop the guard.

## 0.6.9 (2026-11-16)

Nothing you have written breaks. One new call and one fix:

- **`Window.announce(text, politeness="polite")` (TRE-REQ-021, new, nothing to migrate).** Raises one live announcement
  for a window through the accessibility tree with no node, on a `Window`, a `LayerWindow` and a `PopupWindow`. It works
  for a hidden module and for a repeated message, which a live node cannot do. A shell that announces through a hidden
  1x1 live box can use it instead. See [Announcing without a node](guide/accessibility.md#announcing-without-a-node).
- **A `LayerWindow.set(...)` made before the surface exists is now applied (TRE-REQ-020, a fix).** `set()` right after
  `App.add_window`, before the surface was created, was stored and read back by `get()` but never sent to the
  compositor: a launcher's `keyboard="exclusive"` could be lost, and so could an `input_region`, margin, anchor, size or
  exclusive zone. The stored configuration is now sent as soon as the surface exists, in the order it was made. Code
  that sends the setting again at the first `configure` to work around it can drop that.

## 0.6.10 (2026-11-20)

Nothing you have written breaks. New calls and fixes, listed by request:

- **`active_descendant` on any node (TRE-REQ-023, new, nothing to migrate).** `field.set(active_descendant=row)` tells
  assistive technology which node is the current item of a node that keeps keyboard focus (a search field and its
  result list); `None` clears it. Focus does not move. See
  [Active descendant](guide/accessibility.md#active-descendant).

- **`LayerWindow(size=("content", ...), min_size=, max_size=)` (TRE-REQ-022, new, nothing to migrate).** An axis of `size`
  can be `"content"`: the surface is the root node's outer size, padding included, and follows the content as it
  changes, with one request to the compositor per change and the new content held until the compositor answers.
  `min_size` and `max_size` clamp it. A fixed `size` behaves as before. See
  [A surface the size of its content](reference/layer-window.md#a-surface-the-size-of-its-content).

- **A click-away and keyboard-leave recipe for a panel that holds the keyboard (TRE-REQ-024, documentation and tests, no
  new API).** A `LayerWindow`'s `active` event is the compositor's keyboard enter and leave. *Correction (0.6.11):* this
  note first said a transparent 1x1 `PopupWindow(grab=True)` hung off the panel reports a click on another application
  as its `closed`, with the panel keeping the keyboard. That held on sway only: on KWin the grab takes the keyboard from
  the panel. Use a transparent output-sized `LayerWindow` with `keyboard="none"` under the panel instead. See
  [Knowing the keyboard left, or the user clicked elsewhere](reference/layer-window.md#knowing-the-keyboard-left-or-the-user-clicked-elsewhere).

- **`Window.announce` keeps call order (TRE-REQ-027, a fix).** Several `announce` calls made in one loop turn reached a
  screen reader in an arbitrary order in 0.6.9, because AccessKit announces the nodes one update adds in hash order.
  tre now sends one announcement per update, oldest first, and keeps drawing frames until the queue is empty, so calls
  are heard in the order they were made (six messages take six frames). Nothing to change.

- **License notices in the wheel (TRE-REQ-025, new, nothing to migrate).** `dist-info/licenses/third_party/` now holds
  `THIRD_PARTY_NOTICES.md` (the fonts the engine embeds, the five shared libraries `auditwheel` adds to the Linux
  wheels, and every Rust crate the engine links, with license, authors and license text) and the license text of each
  font and library. The package's `License-Expression` stays `MIT`: that is the engine's own code; the notices file
  says what else is inside. Regenerate with `python3 tools/gen_third_party_notices.py` after the dependency tree changes
  (`--check` says whether the committed file is stale).

- **`App.on("connection_lost", fn)` and `supports("layer_shell", refresh=True)` (TRE-REQ-026, new).** When the compositor
  goes away mid-run, `fn()` is called once from inside `run()`, then each open window hears `closed` with reason
  `"connection_lost"` and `run()` returns normally. In 0.6.9 `run()` returned with nothing said and the windows heard no
  `closed`; code that treated "run() returned with windows still open" as a lost compositor keeps working, and can use the
  callback instead. `supports()` remembers its first answer (a "no" too); `refresh=True` asks again. See
  [`connection_lost`](reference/app.md#connection_lost-0610).

- **`Gradient(..., repeat=, spread=)` (TRE-REQ-006, new, nothing to migrate).** `Gradient.linear`, `radial` and `sweep`
  run their ramp `repeat` times across the span, `spread` being `"repeat"`, `"reflect"` or `"pad"`; the default is one
  pass, drawn as in 0.6.9. `gradient.repeat` and `gradient.spread` read them back, and `repeat` animates. See
  [Repeating a ramp](reference/paint.md#repeating-a-ramp-0610).

- **Timers, `call_soon` and `on_complete` run while every Wayland window is hidden (#247, a fix).** A lone bar under a
  fullscreen window, or windows on another workspace, no longer hold back timers, thread-posted `call_soon` work and
  animation completions until a window is shown again. Nothing is drawn meanwhile. See
  [Hidden windows](reference/window.md#hidden-windows).
- **A resizing window presents at most 250 times a second (#248, a fix).** A fullscreen change on KWin with RADV made an
  animating window commit about 10,000 times a second for 0.4 s. The resize still presents without a vsync barrier, now
  at least 4 ms apart. The issue stays open until the resize is checked by hand on KWin.

## 0.6.11

0.6.11 is mostly additive: new properties, each with the Tesserae UX specification's value as its default and `None` meaning
that default. A few defaults change; read **Changed defaults** first. **New properties** are grouped by area in the order they
were added; **Internal (Rust)** lists API changes that Python never sees.

### Changed defaults

- **A wheel notch scrolls 40 px, not 20 (changed, UXREQ-001).** The Tesserae UX note "Scrollbar and Scroll Container"
  sets `scroll.wheel.notch` to 40. It applies to every `"scroll_view"` and `"virtual_list"`, and to the pixels a
  `wheel` event reports for a wheel that sends lines. Deltas that arrive in pixels (a trackpad, a touch pan) are taken
  as they come. Code that tuned a count of notches for 20 px (an app that wrote `scroll_offset` from a wheel
  listener, a test that scrolls by one line and expects 20) takes half as many notches now.

- **Color scheme: the engine's own default colors follow `Window(scheme=...)` (new; changes defaults; P4, tess-ui
  finding 5).** `scheme` (`"light"`, `"dark"`, `"auto"` = follow the OS, light while unknown) on `Window`, `LayerWindow`,
  `PopupWindow`, `window.set` and `App(scheme=...)` / `app.set`; `window.get("scheme_resolved")`,
  `tess_re.scheme_colors("light" | "dark")` (49 role colors) and `window.set(scheme_colors={...})` overrides.
  **Changed defaults:** a text's and a text input's unset `fill` is `on_surface` (`#1D1B20` light) instead of opaque
  black, so `get("fill")` reads that, and an animation of an unset `fill` starts from it; a text input with no `fill`
  paints its caret in `primary` and its selection in `primary` at 30% (were the text color, and the text color
  at 30%) and its placeholder in `on_surface_variant`; a scroll view's default thumb is `on_surface_variant`
  (`#49454F` light, `#CAC4D0` dark; it was `#CAC4D0` in both); a terminal's `palette` `foreground`, `cursor` and
  `selection` read `None` until set (the scheme's `on_surface`, `primary` at 50%, `primary` at 30%; were
  `#1C1B1F`-based). A node with a color of its own is unchanged, and a text input with a `fill` keeps the derived
  placeholder/caret/selection. To keep the old look, set the colors. `fill=None` on a text or text input gives it
  back to the scheme; `palette` takes `None` for those three keys. See
  [Color scheme](guide/painting.md#color-scheme-0611).

- **`hit_testable` is on every node, and a plain `text` is hovered by default (changed, P2; tess-ui finding #4).**
  `node.get("hit_testable")` is `None` (the default: the kind's own answer), `True` or `False`; it used to be `True`
  or `False` with `True` the default read-back. A bare `text` label never took a pointer event before (unless
  `selectable` or a link), so a tooltip listener on a label did nothing; it now gets `pointer_enter` and
  `pointer_leave`, and the button around it stays hovered. A **press** on a plain label is still its parent's, exactly
  as before (a button's label is part of the button, and a press on the label that ends on the button's padding is
  still one click): `pointer_down`, `pointer_up` and `click` reach the label only when it opts in with
  `label.set(hit_testable=True)` (or is `selectable` or a link), and then `click` bubbles to the button once with
  `event.target` the label. `hit_testable=False` makes any node transparent to the pointer. A layer window's
  `input_region="auto"` still leaves a plain label out (a click-through layer stays click-through);
  `hit_testable=True` puts one in. Rust: `Node.hit_testable` and `Tree::set_hit_testable` take `Option<bool>`.

- **Other changed defaults, each with an opt-out (read with the list above).** A single-line `text_input` now centers its
  line vertically (`vertical_align="start"` restores the old top alignment). Selected text and a text input's selection
  highlight are the scheme's `primary` at 30%, and a scroll bar's thumb, a text input's placeholder and caret and a
  terminal's colors follow the scheme (set the color to keep the old one). A plain window whose root paints nothing is
  cleared to the scheme's `surface` color instead of transparent (`set(background=(0, 0, 0, 255))` restores the old look).
  The `alert` role is an assertive live region and `status` a polite one unless `live` is set. Ctrl+Shift+Escape no longer
  reaches a shell in a `terminal` (`escape_chord=None` restores it). The `emphasized` easing preset is `(0.2, 0, 0, 1)`, the
  Tesserae Motion note's value (it was `(0.3, 0, 0, 1)` in a pre-release build). Each is described in its own bullet below.

### New properties and calls

- **`virtual_list` keys, `scroll_to_index` and `scroll_into_view` (new; from the UX spec notes "List" and "Scrollbar and
  Scroll Container").** A focused virtual list, or a node inside one, now scrolls on Up/Down (40 px), Page Up/Page Down
  (the viewport less 10 percent) and Home/End, with the scroll-view rules (a `key_down` listener or a text input keeps
  its keys, Ctrl/Alt/Meta never scroll, a list that cannot move bubbles the key to the scroller around it). Focus
  moving to a built row, and `scroll_into_view()`, scroll the list by the least distance; the row holding focus stays
  built when it scrolls out of the window. `node.scroll_to_index(index, align="nearest")` reaches rows that are not
  built. A virtual list now fires `scroll` (it did not for the wheel either). Nothing to migrate unless an app handled
  these keys itself on a list or focused a row it expected to stay put: such an app now sees the list scroll as well.
  See [Keyboard scrolling](guide/nodes-and-layout.md#keyboard-scrolling).

- **`Window.set_defaults` and `App.set_defaults` (new; P12 of the visual-hooks audit).** A toolkit declares the baseline look
  of each node kind once (`window.set_defaults("text", font_size=14)`, `"*"` for every kind, or a dict of kind to
  properties for a whole theme) instead of passing it to every `create`. A default is merged into the props of `create`
  and of each `build` node before they are parsed and read at creation only: nodes that exist are not changed, and what
  `create` gets, then the window's defaults, then the app's, win in that order. `get_defaults`, `clear_defaults`. Nothing
  to migrate: with no defaults set, `create` is as before. See
  [Defaults per kind](reference/properties.md#defaults-per-kind-0611).

- **`outline_*` and `focus_outline_*` draw a ring outside the box (UXREQ-008, new, opt-in).** Every node takes
  `outline_width` (default 0, none), `outline_offset` (0; negative draws inside), `outline_color` (`None`: the window
  scheme's role `secondary`), `outline_gap_color` (`None`: a transparent gap) and `outline_radius` (`None`: the
  corner radius plus the offset, concentric), and the same five with the prefix `focus_outline_`, which replace them
  while the node has keyboard focus that is visible (the `focus_visible` a `focus` event reports; a `text_input` shows
  it for pointer focus too). The spec's focus ring is `focus_outline_width=3, focus_outline_offset=2`. The ring is
  above the node's own paint and its children, not clipped by the node's own `clip_children` or `mask`, and clipped by
  an ancestor's clip (keep padding of `offset + width`, or use a negative offset). Nothing to migrate: a node that sets
  none paints, hits and repaints exactly as before. See
  [Outline and focus ring](reference/properties.md#outline-and-focus-ring-0611).


One behavior changes for every scroll view and virtual list: the wheel notch. The rest is new and opt-in.

- **`orientation="both"` (UXREQ-001, new, opt-in).** A `"scroll_view"` scrolls on both axes, with `scroll_offset` the
  vertical offset and the new `scroll_offset_x` the horizontal one (settable, readable, animatable). `"vertical"` and
  `"horizontal"` views are unchanged: the same offsets, thumb, hit area, keys (a Page Up is still a whole viewport)
  and `scroll` event, apart from the notch above. A `scroll` event now carries `x` and `y`, the offsets after the
  change, on every scroll view; `old_value` and `new_value` stay the main axis' offset. See
  [Two axes](guide/nodes-and-layout.md#two-axes-0611).

- **Scrollbar properties (UXREQ-001, new).** `scrollbar_hit_width`, `scrollbar_margin`, `scrollbar_min_length`,
  `scrollbar_gutter`, `scrollbar_corner`, `scrollbar_opacity`, `scrollbar_opacity_hover` and `scrollbar_opacity_drag`,
  next to `scrollbar_fill` and `scrollbar_width`. A `"both"` view defaults them to the spec (8 px thumb, 12 px hit strip,
  12 px gutter and corner, opacity 0.70 / 0.80 / 1.0); a one-axis view keeps its old look. `scrollbar_width` and the
  new ones take `None` for the default. See [Scrollbar](reference/properties.md#scrollbar-and-scroll-feel-0611).

- **`virtual_list` takes every scrollbar property, and shares the scroll view's scrollbar (P1, new, opt-in).** A
  virtual list's thumb used to be fixed (4 px, `#CAC4D0` at 55%, no emphasis) and every `scrollbar_*` property raised
  `ValueError` on it. All of them now work on a `virtual_list` (and on a `scroll_view`), with one implementation of the
  geometry, hit-testing, hover, drag and fade. A list that sets nothing looks and behaves as before; the error for a
  `scrollbar_*` property on another node now reads "applies only to a scroll_view or virtual_list node". See
  [Scrollbar and scroll feel](reference/properties.md#scrollbar-and-scroll-feel-0611).

- **`scrollbar_radius` (P1, new).** The thumb's corner radius, in pixels: default a pill (half the thickness) on a
  `"both"` view and 2 on a one-axis view and a list. `scrollbar_radius=0` is square.

- **`scrollbar_track_fill` and `scrollbar_track_opacity` (P1, new).** A track behind the thumb, as long as the lane and
  as thick as the thumb. Default none (the spec is track-less); opacity 1.0.

- **`scrollbar_fill_hover` and `scrollbar_fill_drag` (P1, new).** The thumb's color with the pointer over it and while
  dragged, faded in and out like the opacity; unset, they are `scrollbar_fill`.

- **`scrollbar_side_v` and `scrollbar_side_h` (P1, new).** The edge of each bar: `"end"` (default: right, bottom),
  `"start"` (left, top), or physical (`"left"`, `"right"` for the vertical bar, `"top"`, `"bottom"` for the horizontal).
  `"start"` and `"end"` follow the layout direction (until the `direction` property, below, every layout was
  left-to-right, so they were the right and the left edge). The gutter and the corner follow the bar to its edge (a
  left bar makes the content start 12 px in).

- **`scrollbar_show`, `scrollbar_hide_delay_ms` (P1, new).** `"overflow"` (default, today's behavior), `"always"` (a
  full-length thumb even without overflow, no gutter), `"auto_hide"` (fades out after the delay, default 1000 ms, and
  back in on scroll, hover and drag) or `"never"` (no bar and no gutter; the view still scrolls).

- **`scrollbar_fade_in_ms`, `scrollbar_fade_out_ms`, `scrollbar_hover_delay_ms`, `scrollbar_fade_easing` (P1, new).**
  The durations of the thumb's fades (default 100 ms each, replacing the fixed 100 ms), how long the pointer rests on
  the bar before the hover emphasis starts (default 0), and the curve: a preset name (`"linear"`, `"standard"` default,
  `"emphasized"`, `"ease_out"` and others) or a cubic bezier `(x1, y1, x2, y2)`.

- **`scrollbar_gutter_reserve` (P1, new).** `True` (default) reserves the gutter; `False` lets the thumb overlay the
  content.

- **`scrollbar_arrows`, `scrollbar_arrow_step` (P1, new).** `"both"` adds an arrow button at each end of the lane (a
  minimal triangle in the thumb's color); a press scrolls the step (default 40 px) and repeats while held. Default
  `"none"`.

- **`scrollbar_lane_click` (P1, new).** `"page"` (default for a `"both"` view; the existing lane paging), `"jump"` (the
  thumb's middle goes to the press and the press carries on as a drag) or `"none"` (the default for a one-axis view and a
  list, as before: a press beside the thumb goes to the content).

- **`wheel_notch`, `key_line`, `page_fraction` (P1, new).** The wheel notch, the arrow-key step and the page, per scroll
  view and virtual list: defaults 40, 40 and 0.9 (a one-axis scroll view keeps a whole-viewport page, 1.0). A list's page
  was a constant 0.9 of the viewport and is now this property.

- **`scroll_smooth_ms`, `scroll_easing` (P1, new).** With `scroll_smooth_ms` above 0 (default 0: keys and wheel jump,
  as the spec says) the wheel and keys ease over that many milliseconds with the easing (default `"standard"`); notches
  add up. Drags, lane and arrow presses and `scroll_offset=` stay direct.

- **Named easings everywhere an easing is taken (P7, new).** `animate`, `animate_param`, `Shader.animate`,
  `LayerWindow.animate_margin` (and so a path's `trim_*`/`data` and the layout properties) now take a preset name too,
  next to `"linear"`, a bezier tuple and the springs: `"linear"`, `"standard"`, `"standard_decelerate"`,
  `"standard_accelerate"`, `"emphasized"`, `"emphasized_decelerate"`, `"emphasized_accelerate"`, `"ease"`, `"ease_in"`,
  `"ease_out"`, `"ease_in_out"` (curves in [the animation guide](guide/animation.md#easing)); a name outside the table
  raises `ValueError` listing them. The first seven are the table of the Tesserae UX note "Motion". **Changed
  (unreleased P1 preset):** `"emphasized"` was `(0.3, 0, 0, 1)`, a value in no MD3 table; it is now the note's
  `(0.2, 0, 0, 1)`, the same curve as `"standard"`.

- **`scroll_snap_settle_ms`, `scroll_snap_duration_ms`, `scroll_snap_easing` (P7, new).** The wait before a snapping
  `scroll_view` settles (default 120 ms), how long the settle takes (200 ms; 0 under reduced motion) and its curve
  (`"standard"`), until now constants of the engine.

- **`fling_tau_ms`, `fling_stop_speed`, `fling_min_speed` (P7, new).** A touch flick's decay time constant (default
  350 ms), the speed at which the coast ends (30 px/s) and the speed below which a flick does not coast (150 px/s), until
  now constants of the engine. A fling is not changed by reduced motion (it never was).

- **`page_repeat_delay_ms`, `page_repeat_ms` (P1, new).** The held lane or arrow press repeats after 400 ms, then every
  100 ms (were constants).

- **`Window.set(reduced_motion=...)` (P1, new).** `True`/`False` overrides, `None` (default) follows the OS value
  `window.get("reduced_motion")` already reported; `get` returns the window's own say, else the OS's. While it is true
  the scrollbar's fades, the smooth scroll and the scroll snap settle take no time (a snap settle took 200 ms before
  whatever the OS said): this closes the "reduced motion is not wired" limit of the two-axis scroll view.

- **`vertical_align` on `text` and `text_input` (new, P3, UXREQ-005); a single-line `text_input` centers its line
  (changed).** `vertical_align` is `"start"`, `"center"` or `"end"`: where the lines sit in the content box when it is
  taller than they are. A `text` defaults to `"start"` (unchanged). A `text_input` defaults to `None`, which is
  `"center"` for a single-line input and `"start"` for a multiline one: text in a 32 px field with padding 4 no longer
  sits high. An app that sized an input to its text sees no change; one that relied on the top alignment in a taller box
  sets `vertical_align="start"`. The caret, selection rectangles, `caret_rect()`, `text_rects()`, the IME's candidate
  area and a click's caret position all follow the offset. See [Text](reference/properties.md#text).

- **`letter_spacing` and `line_height` on `text_input` (new, P3).** As on `text`: pixels after each character
  (default `0`) and a multiple of the font size (default `None`, the font's own), shaped with the same layout the
  caret, selection and clicks use.

- **Accessibility: sets, mixed, `a11y_orientation`, `modal` and 18 more roles (UXREQ-003, UXREQ-004, new, opt-in).**
  `set_size` and `pos_in_set` (positive `int` or `None`, default `None`) say a node's place in a set; AccessKit keeps the
  size on the container, so set `set_size` on the list and `pos_in_set` on each item. A `virtual_list` needs neither: it
  says its `item_count` and each built row its index plus one (a value you set wins; `get` returns only what you set).
  `checked` now also takes `"mixed"` (it was `bool` or `None`; `pressed` still wins where both are set).
  `a11y_orientation` (`"horizontal"`, `"vertical"` or `None`) is the axis of a slider, scrollbar, separator or toolbar; it is
  not called `orientation` because a `scroll_view` already has an `orientation` for its scroll axes. `modal` (`bool`,
  default `False`) marks a dialog. `role` accepts `status`, `spinbutton`, `radiogroup`, `option`, `listbox`, `toolbar`,
  `navigation`, `complementary`, `region`, `grid`, `row`, `gridcell`, `columnheader`, `rowheader`, `searchbox`, `combobox`,
  `tooltip` and `scrollbar`. One behavior change: a node with `role="alert"` and no `live` is now an assertive live
  region (AccessKit gave it no politeness; a reader may now interrupt for it), and `role="status"` is polite; set `live`
  to override. Nothing else to migrate. See [Accessibility](guide/accessibility.md#roles).

- **`escape_chord`, `escape_chord_reverse` on `terminal`, and the `terminal_escape` event (new; UXREQ-006, WCAG 2.1.2).**
  A focused terminal sent every key to the shell, so a keyboard user could not leave it. `escape_chord` (default
  `"ctrl+shift+escape"`; `None` disables) is checked before the key reaches the shell: the key is not sent, focus moves to
  the next focusable node, `terminal_escape` fires (`key` the chord, `related_target` the new focus) and `focus_visible`
  is on. `escape_chord_reverse` (default `None`) moves backward. Chords are `ctrl`/`shift`/`alt`/`meta` plus one key, matched
  exactly; a bad one raises `ValueError`. Behavior change: Ctrl+Shift+Escape no longer reaches a shell (set
  `escape_chord=None` to keep it). See [Text](guide/text.md#terminal).

- **`hover_layer`, `pressed_layer`, `focus_layer`, `focus_layer_any_modality`, `state_layer_ms`, `state_layer_easing`
  (new, P13, UX ADR-0009; opt-in).** The engine draws and fades state layers: a color whose alpha is the opacity
  (`hover_layer=(29, 27, 32, 20)` is 8 %), over the node's fill and border, under its children, clipped to its shape,
  for the hovered node and its ancestors (hover), a held primary press (pressed) and keyboard focus (focus; pointer
  focus too with `focus_layer_any_modality=True`). One layer at a time: pressed, then focus, then hover. The fade is
  `state_layer_ms` (default 100) on `state_layer_easing` (default `"standard"`), instant under reduced motion, and a
  disabled node draws none. All are `None` or off by default, so nothing changes for an app that sets none: no
  migration. An app that drew these states itself from `pointer_enter`/`pointer_leave`/`focus` can drop that code.
  See [State layers](reference/properties.md#state-layers-0611).

- **`Window(first_present=...)` and `window.ready()` (P5, new, opt-in).** `first_present` is `"immediate"` (the default,
  as before), `"on_ready"` (the first frame is presented only after the app calls `window.ready()`) or a number of
  milliseconds (`"on_ready"` with a deadline, counted from when the OS window was made). While it is held the engine
  lays out and runs timers but draws and commits nothing, so the user never sees an unfinished first frame, and on
  macOS and Windows the OS's default background cannot flash the wrong light or dark (UX spec AC-TH-7, AC-TH-8). It is
  given to the constructor only; `set(first_present=...)` raises `ValueError`. `ready()` is a no-op on a window that
  presents immediately and after the first call. `LayerWindow` and `PopupWindow` took `first_present` in 0.6.11 but only
  `"immediate"` (anything else raised `ValueError`); 0.6.12 lifts that (see `## 0.6.12

0.6.12 is mostly additive: new properties, each with the Tesserae UX specification's value as its default and `None`
meaning that default. A few behaviors change; read **Changed defaults** first. **New properties and calls** are in the
order they were added; **Internal (Rust)** lists API changes Python never sees.

### Changed defaults

- **Escape ends a drag (UXREQ-007; behavior change).** While a gesture is held — a node holds the pointer capture, a
  scrollbar thumb is dragged, or a dock drag runs — Escape is **consumed**: the capture holder (else the pressed node)
  gets one `pointer_cancel`, no `pointer_up` and no `click` follow, and the key goes no further (no `key_down`, no byte to
  a focused terminal, no text edit, no `dismiss_on_escape` overlay closing, no keyboard scroll). A thumb drag restores its
  start offset. Without a gesture Escape is unchanged. An app that closed a popup with Escape mid-drag now sees the drag
  end first and needs a second Escape. A node that holds the capture still gets no `key_down`.

- **A path node's `shadows` follow the path, holes included (a fix).** Every node's shadow was its box, blurred, so a
  `path` ring's hole filled with solid shadow. A path now casts the silhouette of what it paints (the fill under the
  non-zero rule, plus the trimmed stroke), offset, grown by `spread` and blurred by the same `blur / 2` as a box.
  No new property; a negative `spread` shrinks the silhouette. Other kinds are unchanged. An app that leaned on the
  old box shadow under a path (a drop shadow of an icon's bounding box) now sees the icon's shape instead: put the
  shadow on a `box` behind it for the old look.

- **Other behavior to know (each described in its bullet below).** A popup whose parent surface closes is now told `closed`
  with reason `"dismissed"` first, and its GPU surface is dropped before the parent's (before, a held popup could keep a
  swapchain on a destroyed surface). `multi_click_px` (default `4`, as before) is now also how far apart a title-bar
  double click's two presses may be. A `virtual_list` takes the arrow, Home, End and Page keys and Space itself only with a
  `selection_mode` (the default `none` changes nothing). The `Event.selection_source` field is new: `Event.source` is a
  removed name (M100) and is not reused.

### New properties and calls

- **`stroke_cap`, `stroke_join`, `stroke_miter_limit`, `stroke_dash`, `stroke_dash_offset` (new, opt-in; `path` nodes, P9).**
  A path's stroke was always round-capped and round-joined and could not be dashed. Now `stroke_cap` (`"round"` default,
  `"butt"`, `"square"`), `stroke_join` (`"round"` default, `"miter"`, `"bevel"`), `stroke_miter_limit` (at least 1, default
  `4`), `stroke_dash` (a list of on/off lengths in pixels; `None` or `[]`, the default, is solid) and `stroke_dash_offset`
  (default `0`) are properties of a `path` node, taken by `create`, `set` and `set_defaults("path", ...)`; `None` restores the
  default and a bad value raises `ValueError`. **No default changed.** A `hit_shape="painted"` path is hit by the styled stroke
  and a path's shadow follows it. Setting them on another kind raises `ValueError`.

- **`image_sampling` (new, opt-in; `image` nodes, P9).** `"linear"` (the default, bilinear, as every image was drawn),
  `"nearest"` or `"cubic"`; `None` is `"linear"`. **No default changed.** An svg's embedded images and shader textures stay
  linear.

- **`shadows` on every kind (verified, P9).** Headless pixel tests (`engine-render` `paint_hooks.rs`, `tests/test_paint_hooks.py`)
  show `shadows` already works on a box (so a circle or ring, which are boxes with a corner radius, casts a round shadow),
  `image`, `svg`, `canvas`, `terminal`, `scroll_view` and `path` (since #339); nothing needed a fix and nothing changed.
  the X11, macOS and Windows paths (window created hidden, shown after the first present) are written but unverified. See
  [First present and background](reference/window.md#first-present-and-background-0611).

- **`Window(background=...)` / `set(background=...)` (P5, new; changes what unpainted pixels look like).** The color every
  frame is cleared to before the scene paints, an `(r, g, b, a)` tuple, or `None`, the default. **`None` is now the window
  scheme's `surface` role** (`#FEF7FF` light, `#141218` dark) for an ordinary window: before, pixels no node painted
  were cleared to transparent, which an opaque surface shows as black, so an app that never painted a root background had a
  black window and now has the scheme's surface. A see-through window (`transparent=True`), a `LayerWindow` and a
  `PopupWindow` still clear to nothing unless `background` is given. An app that paints its own root background sees no
  change; to keep the old black, `window.set(background=(0, 0, 0, 255))`.

### Internal (Rust)

- **Internal (Rust):** `ScrollViewState::scrollbar_width` is a `Prop::Width` setting of `bar` (`ScrollbarState`, shared with `VirtualListState`; the per-kind `thumb_drag_anchor`, `level`, `scrollbar_fill` and `scrollbar` fields are gone); `ScrollbarOverrides` and `SCROLLBAR_PROPS` are the `ScrollProp` table; `grabs_virtual_list_thumb` and `grabs_scroll_view_thumb` are `Tree::grabs_thumb`;

- **Internal (Rust):** `ScrollViewState::scrollbar_width` is `scrollbar.thickness: Option<f64>`;
  `Tree::take_scroll_changes` returns `ScrollChange` values, not tuples; `grabs_scroll_view_thumb` returns the
  `ScrollAxis` it grabbed. The Python API has no such change.

## 0.6.12

- **`selection_mode`, `selection`, `selection_anchor`, `select_all_key`, `select_on_focus`, `unselectable_keys` and the
  `selection_change` event on a `virtual_list` (new, opt-in; no default changes; UX note "Selection", AC-SLT-1 to 6 and 13).**
  The engine had no selection for lists: `selected` was an accessibility flag the toolkit set by hand and every framework
  wrote its own Shift and Ctrl rules. A `virtual_list` can now choose its rows (`selection_mode` `"single"` or
  `"multiple"`; the default `"none"` leaves every click and key exactly as it was, Space still a `click`, the arrows
  still scrolling by 40). A row's key is its index; the set is stored as ranges, so Shift+End or Ctrl+A over 100 000 rows
  builds no row. Clicks (Ctrl toggles, Shift ranges, Ctrl+Shift adds, empty space clears, a press on a chosen row of
  several chooses it alone on release unless the pointer went `drag_start_px`) and keys (Up, Down, Home, End, Page keys
  move focus to a selectable row, Shift extends from the anchor, Ctrl moves focus alone, Space and Ctrl+Space toggle,
  Ctrl+A with `select_all_key`, Escape never clears) are the engine's; `selection_change` carries `selection`, `ranges`,
  `count`, `anchor` and `selection_source`. **Behavior to know:** with a `selection_mode` a list takes the arrow, Home, End and Page
  keys itself (focus moves to the next row and the list scrolls by the least distance) instead of scrolling by 40 and the
  page; with the default none of that happens. New `Event` fields `selection`, `ranges`, `anchor`, `selection_source`. Not built:
  container children as items, the `selected` and `multiselectable` accessibility flags set from the set, and the
  announcement of the count (the next change). See [Selecting rows of a virtual list](guide/nodes-and-layout.md#selecting-rows-of-a-virtual-list).

- **`titlebar_double_click`, `resize_cursors`, `undecorated_shadow` (new `Window` properties, P11; no default changes).**
  `titlebar_double_click` is what a double-click on a `window_region="drag"` node does: `None` (default, as before: the
  user's setting on macOS, maximize elsewhere), `"maximize"`, `"minimize"`, `"none"`, or `"event"` (nothing happens;
  the window fires a new `titlebar_double_click` event with `x`, `y`). `resize_cursors` maps the eight `resize_border`
  zones (`north`, `south`, `east`, `west`, `north_west`, `north_east`, `south_west`, `south_east`) to cursor names;
  `None`, the default, is the stock `ns_resize`/`ew_resize`/`nwse_resize`/`nesw_resize` map. `undecorated_shadow`
  (`bool`, default `True`) keeps or drops the OS's shadow around an undecorated window; Windows only, stored and
  ignored on macOS and Linux (tess_re draws no shadow of its own). Bad values raise `ValueError`; `LayerWindow` and
  `PopupWindow` refuse all three like `system_menu`. Skipped: separate corner size for the resize border (one
  `resize_border` serves edges and corners), double-click time/slop (the OS value, and P6's multi-click settings).
  See [Custom title bars](reference/window.md#window-controls-and-state).

- **`gesture_long_press_ms`, `gesture_tap_ms`, `gesture_double_tap_ms`, `gesture_double_tap_px`, `gesture_swipe_speed`,
  `gesture_swipe_px`, `gesture_rotate_slop`, `multi_click_ms`, `multi_click_px`, `drag_start_px` (new, opt-in; window
  properties, P6).** The touch recognizer's long press (500 ms), tap (300 ms), double tap (300 ms and 30 px), swipe
  (600 px/s and 40 px) and rotate (0.12 rad) thresholds, the text multi-click's 500 ms and 4 px, and a drag start
  distance were fixed numbers beside the existing `touch_slop`. They are now `Window.set` / `get` properties (also on
  `LayerWindow` and `PopupWindow`; milliseconds, pixels, px/s, radians), each default the old value, so no default
  changes. `drag_start_px` is new behavior with an off default (0): while the primary button is held, `pointer_move`
  listeners hear nothing until the pointer is that far from the press (the engine's own hover, thumb and selection
  drags are not held back), because tre had no drag threshold at all and the Tesserae spec wants 4 dp.
  `multi_click_px` is also the title-bar double click's press distance (it was a separate fixed 4). Bad values raise
  `ValueError` naming the property. See [Gesture, click and drag thresholds](reference/window.md#gesture-click-and-drag-thresholds-0612).

- **Terminal appearance: `font_family`, `line_height`, `caret_shape`, `caret_width`, `caret_blink`, `caret_unfocused`,
  `bold_weight`, `dim_opacity`, `underline_offset`, `underline_thickness`, `selection_foreground`, `selection_radius` on
  a `terminal` (new, opt-in; no default changes).** The audit and the UX note "Terminal" listed the font family, line
  height, cursor shape and blink, bold weight, dim opacity and underline geometry as fixed in the engine. Each is now a
  property whose default is what the terminal drew: the bundled Hack Nerd Font Mono, the font's own line height, a
  `"block"` cursor that does not blink and is not drawn without focus, bold 700, dim 0.6, an underline at 0.85 of the cell
  and 0.06 of it thick, each cell's own color in a selection and square corners. `caret_shape`, `caret_width` and
  `caret_blink` are the text input's, so a terminal's `caret_shape` reads `"block"` where a text input's reads `"bar"`;
  `caret_blink` is steady under reduced motion. A terminal's `font_family` and `line_height` resize its box as `font_size`
  does. Bad values raise `ValueError`; `bold_weight`, `dim_opacity`, `underline_*` and `caret_unfocused` raise on any
  other kind. Not done: the 256-color cube and gray ramp (the xterm values, not a design choice; the 16 ANSI colors are
  `palette`). `TerminalState` (Rust) gained the matching fields and a `cell_size` helper; it no longer derives `Debug` and
  `PartialEq` and its `Clone` is by hand (its history bar has animated state).

- **The terminal history scrollbar (UXREQ-006 second half; new, opt-in).** A `terminal` takes the `scrollbar_*`
  properties of a scroll view and `page_fraction`, `page_repeat_delay_ms`, `page_repeat_ms`, with the spec's measures,
  but **`scrollbar_show` defaults to `"never"`**: no existing terminal draws a bar until it sets `"overflow"`, `"always"`
  or `"auto_hide"`. The bar's content is the history and the screen; a thumb drag, a lane click or an arrow moves the
  view through the history in lines, and the wheel still does. `scrollbar_gutter`, `scrollbar_gutter_reserve`,
  `scrollbar_corner`, `scrollbar_side_h` and the wheel, key, smooth-scroll, snap and fling properties do not apply and
  raise `ValueError` on a terminal. The bar draws over the grid's right edge and reserves no space. The error for the
  scrollbar properties on any other kind still reads "applies only to a scroll_view or virtual_list node". Rust:
  `NodeKind::Terminal` is a `Scroller` (`ScrollDefaults::Terminal`; `TerminalState::{bar, history_len, history_back,
  line_px, scroll}`, `set_history`, `history_back_wanted`), `Tree::scrollbar_pressed`. See
  [Terminal](guide/text.md#terminal).

- **`selection_fill` on a static `text`; `selection_foreground` and `selection_radius` on `text` and `text_input` (new,
  opt-in; no default changes).** The UX note "Text Selection" has the highlight as `primary` at 30 % with the selected text
  keeping its own color and a square corner. A `text_input` took `selection_fill`; a `text` had no way to set its
  highlight, its text color, or its corner. `selection_fill` is now settable on a `text` (`None`, the default, is the
  scheme's `primary` at 30 %, or the text color at 30 % with a `fill` of its own: what was painted), `selection_foreground`
  is the color of the glyphs the selection covers (`None`: each glyph keeps its color, as before) and `selection_radius`
  the highlight's corner radius in pixels (a number from `0`, the default: square, as before). Bad values raise `ValueError`.
  `caret_width` (a `text_input`'s, 1.5 px by default) is unchanged. `TextOptions` gained `selection_fill`,
  `selection_foreground` and `selection_radius` and `TextFieldState` gained `selection_foreground` and `selection_radius`
  (Rust). See [Selection appearance](guide/text.md#selection-appearance-0612).

- **`dock_cancel` (new window event).** Escape during a dock drag leaves the panel in its zone, fires `dock_target` with
  `side=None` if a zone was highlighted (so the highlight goes within the frame), then `dock_cancel` (`event.panel`);
  `dock_drop` never fires. Add `window.on("dock_cancel", ...)` next to your `dock_drop` handler to clear drag state.

- **`edge_scroll`, `edge_scroll_band`, `edge_scroll_speed` (new, opt-in; `scroll_view` and `virtual_list`).** While a
  gesture is held, a pointer within `edge_scroll_band` dp (24) of the view's edge scrolls it, from `edge_scroll_speed[0]`
  (8) dp per frame at 60 Hz at the inner edge of the band to `[1]` (32) at the edge. Default `edge_scroll=False`, so
  nothing changes until set.

- **`hover_layer_ms`, `pressed_layer_ms`, `focus_layer_ms`, `hover_layer_easing`, `pressed_layer_easing`,
  `focus_layer_easing` (new, opt-in; per-state state-layer timings).** The UX spec's state fades differ by state
  (State Layers: hover 15 ms linear, press fade-in 105 ms; Motion `short3` 150 ms for a control state color), but
  `state_layer_ms` (100) and `state_layer_easing` were shared. Each per-state property is a number of milliseconds
  (0 to an hour; `0` is at once) or an easing (preset name or bezier), default `None` = the shared value, so nothing
  changes unless you set one. The state being entered decides a fade in (and a change from one layer to another:
  hover to pressed uses `pressed_layer_ms`); the state being left decides a fade out to nothing (leaving hover uses
  `hover_layer_ms`). Reduced motion stays instant. Bad values raise `ValueError` as for `state_layer_ms`.
  `StateLayer` (Rust) gained the matching `*_ms`/`*_easing` fields, `active` and `timing(LayerState)`;
  `StateLayer::target` returns `Option<(LayerState, Color)>` and `sync` takes it. See
  [State layers](reference/properties.md#state-layers-0611).

- **`first_present` and `ready()` on `LayerWindow` and `PopupWindow`, and a `background=` constructor argument on both
  (new, opt-in; a popup of a closing parent is now told).** In 0.6.11 only a toplevel `Window` could hold its first present;
  a layer window or popup raised `ValueError` ("not supported on LayerWindow yet") for anything but `"immediate"`. They now
  take `"on_ready"` or a number of milliseconds (1 to 600000): the surface has its role, size and acknowledged configure but
  commits no buffer, so the compositor maps it (a bar, a panel, a menu) only at `window.ready()` or the deadline (counted
  from the first configure), and the user never sees an unfinished first frame. The default is `"immediate"`, unchanged.
  Settings made before then (`keyboard`, `input_region`, `set(...)`) still reach the compositor and apply when it maps; a held
  surface reserves no `exclusive_zone` and takes no input until it is mapped. `background=` (`(r, g, b, a)`, default `None`:
  clear to nothing) is accepted by the constructors; `set(background=...)` already worked. **Behavior change:** when a layer
  surface or popup closes (`close()`, the compositor, an output going away), the popups hanging off it now get `closed` with
  reason `"dismissed"` and are destroyed before it; before, they were left without a notice on a destroyed surface. See
  [First present and ready](reference/layer-window.md#first-present-and-ready).

- **`layer_viewport_margin`, `layer_flip_threshold` (`Window.set`/`get`) and `viewport_margin`, `flip_threshold`, `align`,
  `shift` on `show_layer`, with `layer_*` node properties (new, opt-in; P10 placement policy).** The UX "Anchored
  Placement" note has a layer keep a viewport margin from the window edge (design choice 8 dp) and a flip threshold;
  the engine had margin 0 and slack 0 fixed. A margin is a number or `(top, right, bottom, left)`, the threshold a
  number of pixels, both default `0` (what layers always did): `window.set(layer_viewport_margin=8)` once, or per layer
  `show_layer(menu, anchor=b, viewport_margin=4, flip_threshold=12, align="end")`, later `menu.set(layer_viewport_margin=...)`
  (`None` follows the window). The margin also counts in the room that decides a flip. `align` (`"start"` default,
  `"center"`, `"end"`) lines the layer up with the anchor's edge; `shift=False` stops the shift (`shift=None` follows
  `flip`, so `flip=False` still pins both as before). Nothing changes unless you set one; invalid values raise
  `ValueError`. Rust: `OverlayMeta.pinned` is replaced by `no_flip` and `no_shift` (and gained `align`,
  `viewport_margin`, `flip_threshold`), `Tree::layer_defaults`/`set_layer_defaults`/`update_layer` are new, and
  `engine_core::overlay::place` is the pure placement function. See
  [Layer placement policy](reference/properties.md#layer-placement-policy-0612).

- **`PopupWindow(edge_margin=...)` (new, opt-in, constructor only).** The UX "Popup Window" note keeps the body 8 dp from
  the output edge; the compositor flipped and slid it to the edge. `edge_margin` (a whole number of pixels or `(top, right,
  bottom, left)`, default `None` = 0) grows the window geometry the compositor places by that much on each side, as far as
  the transparent room around `geometry` allows (`get("edge_margin_applied")`; a popup without `geometry` has none), and
  moves the anchor rectangle so the body attaches where it did. `position` and `configure`'s `x`, `y` stay the body's.
  `PopupConfig` (Rust) gained `edge_margin` and `edge_fit()`. See [Edge margin](reference/layer-window.md#edge-margin).

- **`ime_offset` (`Window.set`/`get`; new, opt-in).** `(dx, dy)` layout pixels added to the caret box the input method puts its
  candidate window at; default `(0, 0)`, the caret box itself as before.

### Internal (Rust)

- **Rust API changes.** `StateLayer::target` returns `Option<(LayerState, Color)>` and `StateLayer::sync` takes it;
  `OverlayMeta.pinned` became `no_flip` and `no_shift`, with the placement rule in `engine_core::overlay::place`;
  `TerminalState` lost its `Debug` and `PartialEq` derives and has a hand-written `Clone`; `ImageState` gained `sampling`
  and `PathState` `stroke_style`; `WindowOptions` gained `undecorated_shadow`; `PopupConfig` gained `edge_margin`;
  `node_callbacks::layout` takes the completions registry; `Mode::require_immediate` is gone (one
  `FirstPresent::configure` parses `first_present=` and `background=` for all three window kinds); `WindowEventType`
  gained `TitlebarDoubleClick` and `DockCancel`, `EventType` gained `SelectionChange`.

## 0.6.13

0.6.13 is additive and a fix: multi-selection for containers, the selection accessibility and announcement, and an
opt-in scrollbar on a multiline `text_input`. Nothing changes for an app that did not opt in.

### Changed defaults

None. A `selection_mode` of `none` (the default) and a `scrollbar_show` of `never` leave every list, container and input
as it was; the rules below apply only where one is set. One fix is visible without opting in (see **A fade's last step
is drawn**).

### New properties and calls

- **`selection_mode`, `selection`, `selection_anchor`, `select_all_key`, `select_on_focus`, `item_selectable` on a `box`,
  `container` and `scroll_view` (new, opt-in; no default changes; UX note "Selection", AC-SLT-1 to 5 and 8).** The
  children are the items: `selection` is a list of child **nodes**, `item_selectable=False` on a child marks it
  unselectable (an invisible child cannot be chosen either), and `selection_change` carries `event.selection` and
  `event.anchor` as nodes. A scroll view's items are the children of its one content child. The clicks, keys, Ctrl+A
  and drag rule are the virtual list's. **Reordering keeps the choice by index only** -- set `selection` again after you
  insert, remove or move children. The default `selection_mode="none"` leaves everything as it was. See
  [Selecting the children of a container](guide/nodes-and-layout.md#selecting-the-children-of-a-container).

- **Accessibility: `multiselectable` and `selected` from the set (AC-SLT-8).** A list or container with a `selection_mode`
  says `multiselectable` (when `"multiple"`) and each item says `selected` as the set says -- the built rows of a
  `virtual_list` too, including rows built later. A toolkit that set `selected` by hand on those nodes can stop;
  the derived value replaces it while a mode is set. With mode `"none"` a `selected` you set is untouched.

- **`selection_announce` and `selection_announce_ms` (new; AC-SLT-9).** On a `virtual_list` and on a container:
  `selection_announce="{count} selected"` makes one polite announcement once the set has stopped changing for
  `selection_announce_ms` (300); ten changes within that time are announced once. Default `None`: nothing. Only clicks and
  keys are announced: a `selection` (or `selection_mode`, `unselectable_keys`, `item_count`) set from code announces nothing.

- **Behavior to know, for a list or container with a `selection_mode` only (AC-SLT-5).** Tab passes over an unselectable
  item, and a click on one neither chooses it nor focuses it (before, a click on an unselectable row focused it, and Tab
  visited it). A **right click** on an item that is not chosen chooses it alone; on a chosen item it keeps the set
  (before, a secondary press changed nothing). `node.focus()` still focuses anything. `Event.selection` and `Event.anchor`
  are now typed `list[int] | list[Node] | None` and `int | Node | None`.

- **Removed names.** `Event.source` stays removed; the new field is still `selection_source`.

- **`scrollbar_*`, `wheel_notch`, `page_fraction`, `page_repeat_delay_ms`, `page_repeat_ms` on a multiline `text_input` (new, opt-in;
  no default changes).** A multiline input's own scrollbar: `scrollbar_show` is `"never"` until you set it, then it is the scroll
  view's spec bar over the shaped text, driven by and driving the input's own scroll (a drag, a lane click, the arrows, the page
  repeat and the wheel scroll it; the caret-follow moves the thumb). A vertical bar always, a horizontal one when the lines are not
  wrapped. The keys stay the caret's. A single-line input takes and keeps the properties and shows no bar; `scrollbar_gutter`,
  `scrollbar_gutter_reserve`, `key_line`, `scroll_smooth_ms`, `scroll_easing` and the snap, fling and edge-scroll properties raise
  `ValueError` on an input. **Two behaviors to know, with the bar on only:** the wheel over the input scrolls it (it did nothing
  before, and went to the scroll view around it), and an input with no `wrap` follows its caret by the shaped text (exact for any
  font) instead of the monospace estimate.
  The UX note "Text Field" has the bar on by default (`overflow`); here it is opt-in, a deviation to keep every input as it was.
  See [A scrollbar on a multiline input](guide/text.md#a-scrollbar-on-a-multiline-input-0613).

### Fixes

- **A fade's last step is drawn (a fix).** A fade that ended in a tick that visited every node (an animation had started somewhere
  since the last tick) left the frame before it on screen until something else drew: a `hover_layer` with a short
  `hover_layer_ms` (15 to 30 on a compositor with frames about 17 ms apart) stayed faintly there at rest. The tick after an
  animating one now always asks for a frame. No property or default changes. Found by tess-shell on a layer surface under sway;
  `tests/test_hover_layer_rest_live.py` pins it in the private sway and KWin lanes.

### Internal (Rust)

- `TextFieldState` gained `bar` (the `ScrollbarState`), `content_extent` and `extent_stamp`, and `bar_on` and `shaped_scroll`;
  it is a `Scroller` (`Defaults::Field`, spec measures, off until `scrollbar_show` is set; no axes when single-line).
  `Tree::set_text_field_extent` takes the measured text size (`TextRenderer::field_content_extent`) and `Tree::bar_fields`
  lists the inputs to measure; `caret_following_fields` is now `shaped_fields` (and includes those whose bar is on).
  `NodeKind::takes_wheel` and `takes_scroll_keys` say which scrollers the wheel and the keys move. The text renderer's
  caret-follow stamp no longer hashes the scroll offsets **while the input's bar is on**, so a scroll moved away from the
  caret by the bar is kept until the caret or the text changes. An input without the bar (every existing one) keeps the
  stamp it always had, offsets included, so a wrapped multiline input behaves exactly as before; not hashing the offsets
  for every input is a candidate for a later release on its own, with its own test.

- `Node` gained `item_selectable` and `selection: Option<Box<SelectionState>>`; `SelectionState` gained `announce`,
  `announce_ms` and the debounce state (`note_reported`, `take_announcement`, `set_announce`, `fits`) and a hand-written
  `Default`; `Tree` gained `container_selection`, `container_items`, `item_parent`, `holds_items`, `refresh_selection_host`
  (call it after changing a container's selection mode) and `list_secondary_press`.

## 0.6.14

0.6.14 updates the rendering engine (Vello 0.4 from crates.io), fixes key events on layer surfaces, and adds the menu bar
roles. Nothing changes for an app that does not use them.

### Changed defaults

None. `Window.outline_when_inactive` defaults to the old behavior (the focus outline stays while the window is inactive).
Rendering is pixel-identical in the scenes checked, except one pixel (a difference of 1 in two channels at scale 1.5).

### The rendering engine

- No API change for Python apps. The rendering engine is updated from a pinned `vello` git commit to `vello_gpu` 0.4.0,
  `vello_common` 0.4.0 and `glifo` 0.5.0 from crates.io (exact `=` pins); In the scenes
  checked against 0.6.13 (shapes, shadows, gradients, blur, text, emoji, images, opacity and rotation, at scales 1, 1.5
  and 2) the pixels are identical except one pixel at scale 1.5 that differs by 1 in two channels.

**Known performance change.** Measured against 0.6.13 on RADV (AMD 890M) and lavapipe, medians of 10 runs at 1920x1080 (the
`tools/baseline_compare.sh` table is in the 0.6.14 release PR and `LOG.md`): ordinary frames are unchanged (within 5%; encoding a
scene is 4 to 41% faster) and GPU memory is identical, but a node whose fill is an animated `shader` costs about 17 to 23% more
GPU time per frame (an 800x600 shader fill: 0.40 -> 0.47 ms on RADV, 3.2 -> 3.9 ms on lavapipe), a shader `effect` 5 to 9% more,
and a 720p video frame 12% more on lavapipe (RADV +0.4%). The cause is not found yet (suspected: the renderer's external-texture
path in `vello_gpu` 0.4.0); it is follow-up work.

### Fixes

- **Key events on a `LayerWindow` carry the held modifiers (a fix) and `Window.outline_when_inactive` (new, opt-in).** The layer
  backend kept the keyboard's modifier state but never reported it, so `event.shift`, `ctrl`, `alt` and `meta` were always `False`
  on a layer surface's key events and no chord with a modifier matched (Shift+F6, Ctrl+Alt+Shift+F11, Alt+arrows). They now follow
  the compositor's modifiers, as on a window. A workaround that tracks the modifier keys' own `key_down`/`key_up` keeps working. A
  focused node keeps its focus outline while its window has no focus (as it always did); `window.set(outline_when_inactive=False)`
  hides it until the window regains focus (the specification's rule; the default stays shown so no app changes).

### New

- **`menubar`, `menuitemcheckbox`, `menuitemradio` roles and `haspopup` (new; UXREQ-011).** The WAI-ARIA menu bar pattern: a node
  with `role="menubar"` is a menu bar in the platform tree, its titles are `role="menuitem"` with `haspopup="menu"` and `expanded`
  (`haspopup` is `"menu"`, `"listbox"`, `"tree"`, `"grid"`, `"dialog"`, `True` for a menu, or `None`), and a check or radio entry
  is `menuitemcheckbox` / `menuitemradio` with `checked`. Unknown role names still raise the same `ValueError`, which now lists 45
  names. No default changes; `Node` accessibility data gained `has_popup` (Rust).

### Documentation

- **Keys and `key_down` listeners on a row (documentation only; no behavior change).** A `key_down` listener on a node between
  the focused node and a scroll view, `virtual_list` or container that chooses by keys (`selection_mode`) keeps every key
  from the engine, because a `key_down` event cannot be cancelled to give one back: a row with a bare listener stops
  Shift+Arrow from extending the selection. Listen on the list or container itself (or above) to hear the keys without
  blocking them. This was already the rule for keyboard scrolling; it is now written in the events reference too.

### Internal (Rust)

- `SharedRenderer::new` and `for_format`, `FrameRenderer::new` and `WindowRenderer::new` take a `wgpu::Queue`; `FrameRenderer::render`, `render_into` and `render_over` lost their device, queue and size arguments (the renderer owns the device and queue in `vello_gpu` 0.4.0).
  `AccessNodeData` gained `has_popup`. `Tree` gained `set_window_active`, `set_outline_when_inactive` and `outline_when_inactive`.

## 0.6.15

0.6.15 gives back most of the GPU time 0.6.14 added to shader fills, shader effects and video frames. No API change; nothing
changes for an app on 0.6.14 except the speed.

### Changed defaults

None. Pixels are identical: every `engine-render` test (scene and pixel tests included) passes unchanged.

### Performance

- **Shader textures, SVG images and whole images draw through `vello_gpu`'s native image path.** `vello_gpu` 0.4.0 samples an
  external texture with the GPU's own sampler only when the paint reads the whole texture (`TextureRegion::Full`); tre passed a
  rectangle the size of the texture, which took the slower hand-written sampler (0.6.14, #369). Shader fills and effects, SVG
  bitmaps, and images drawn whole (`content_fit` `fill` and `contain`) now read the whole texture; a cropped `cover` image still
  reads a rectangle.
- **What it gives** (RADV, AMD 890M, and lavapipe, 1920x1080, medians of alternating runs of `tools/baseline_compare.sh`; the
  machine was quiet only in part, so read differences under about 5% as noise). An 800x600 animated shader fill:
  0.6.13 0.40 ms (RADV) / 3.23 (lavapipe), 0.6.14 0.47 / 3.93, 0.6.15 0.44 / 3.58. An animated shader effect on lavapipe:
  2.51 / 2.77 / 2.33. A 720p video frame on RADV: 0.6.13 1.48, 0.6.14 1.89, 0.6.15 1.59; on lavapipe 5.18 / 5.90 / 5.09. Ordinary
  scenes (idle, one card changing, shadows, a changing text label) were already within 5% of 0.6.13 in 0.6.14 and stay so;
  GPU memory is identical.
- **What is left, and why.** About 7 to 10% over 0.6.13 on those image-reading scenes. It is the cost of the `vello_gpu` feature
  `full_image_support`, which tre needs for `image_sampling="cubic"` and for a cropped `cover` image: with it compiled in,
  every image paint is dearer, even a native one (measured by building the benchmark with the feature off: the numbers match
  0.6.13; `gradient_sweep` and `blurred_rounded_rect` make no difference). tre keeps the feature. The mechanism inside `vello_gpu`
  is not proven; a report for its maintainers is written and not yet sent.
- **Upgrading from 0.6.14:** nothing to change. Apps that use animated `shader` fills or `video` nodes get the time back.

## 0.6.16

0.6.16 adds keyboard scrolling of a terminal's history. No API change; nothing to do when upgrading from 0.6.15.

### Changed defaults

A focused terminal now takes Shift+PageUp and Shift+PageDown (scroll the history by a page, the rows less one) and
Shift+Home and Shift+End (the oldest and the newest line) instead of sending them to the shell, as other terminal emulators
do. The same keys without Shift still go to the shell, and no other key changes.

## 0.6.17

0.6.17 gives a `text_input` what a code editor needs: colors, weights and italics for ranges, a highlighted current line, fold markers of your own, and the line geometry for a gutter. Everything is new and off by default; nothing changes for an app that does not use it.

### Changed defaults

None.

### Code-editor hooks on `text_input`

See [A code editor from a text input](guide/text.md) and the Text input table in [Properties](reference/properties.md).

- `style_spans=[(start, end, {color, weight, italic, underline, strikethrough})]` (byte offsets) styles ranges in the same shaped layout as the text, so the caret, selection, clicks and the IME area follow a bold range's wider letters. It wins over `syntax_spans` where both color a byte. A range starting exactly at the caret does not style an IME composition.
- `current_line_fill` (a color; drawn while the input is focused) and `line_fills=[(line, color)]` fill whole logical lines behind the text.
- `fold_marker` (a one-line string) and `fold_marker_color` replace the fold's ellipsis; `folded_ranges` is as before (the app moves the ranges when the text changes).
- Geometry for a gutter: `node.line_rect(line)` returns `(y, height)` in node coordinates after padding, scroll, wrapping and folds (`None` for a line a fold hides), and `get("line_count")`, `get("text_scroll")`, `get("first_visible_line")`, `get("last_visible_line")`. The `text_scroll` event (`event.x`, `event.y`) fires when the scroll offsets change, so a gutter follows without polling. An obscured (password) input has no line blocks: `line_rect` is `None` and nothing is filled.
- Geometry needs one layout pass first, as `caret_rect` does. A line with bold or italic runs can be 1 px taller than its neighbors: place a gutter from `line_rect`, not from a fixed line height.

### Internal (Rust)

`TextFieldState` keeps the hooks in a boxed `editor` (`style_spans()`, `current_line_fill()`, `line_fills()`, `fold_marker()`, `fold_marker_color()`); `Tree::watch_text_scroll` and `take_text_scroll_changes` report scroll changes; `elide_folded_ranges`, `to_display_offset_folded` and `from_display_offset_folded` take the marker.

### Clipboard text through one connection

New: `Window.read_clipboard()`, `Window.write_clipboard(text)` and the copy, cut and paste of text inputs and terminals use the Wayland data-control connection of `app.clipboard` when it is available, and the older library (`arboard`) when it is not (X11, a compositor without data-control). Signatures, return values and "never raises" are unchanged. What differs on Wayland: a text write offers both `text/plain;charset=utf-8` and `text/plain` (64 MiB in all, so about 32 MiB of text; larger returns `False`), and a read returns `None` for text that is not UTF-8 or larger than 64 MiB. Nothing to change in your code.

## Unreleased

### New

- **New: a window's accessibility root is a top-level window named after its title.** On Linux a screen reader (Orca) follows
  an app only through a node with the role window (AT-SPI `frame`): it learns of the window, marks it active when the OS
  focuses it, and then follows the focus inside. The root of a `Window` used to be a plain container with no name (AT-SPI
  role `unknown`), so Orca never treated tre's window as the active one and spoke nothing for its focus changes. The root is
  now a window, named after the window `title` (and renamed when `window.set(title=...)` changes it) unless you gave the
  root a `label` or a `role` of your own. Nothing to change in an app; a test that read the root's role as
  `unknown` over AT-SPI now reads `frame`. A `LayerWindow` and a `PopupWindow` keep the root they had.

### Fixes

- **A screen reader is told of a focus or state change even when the compositor sends no frame callback.** On Wayland a
  window's next frame, and with it the accessibility update, waited for the compositor's frame callback. A compositor
  that never sends one (a window it is not showing, a headless session without compositing) left every update unsent:
  tre moved its focus on Tab but an AT-SPI client never heard `object:state-changed:focused`. A redraw still unanswered
  after 100 ms now sends the accessibility tree by itself; a window whose frames come as usual builds nothing extra.
  Layer surfaces and popups are not covered yet. Nothing to change in an app.
- **New: an `obscured` text input no longer puts its text in the accessibility tree.** The tree that goes to a screen
  reader (and to UIA or NSAccessibility on the platforms that read a text input's value) carried the real content of a
  password field as its value. An obscured input is now a password input (AccessKit `PasswordInput`, AT-SPI
  `password text`) with no value at all: no text and no length, not even a bullet per character. That holds whatever
  `value` or `value_text` the app set on it. The inspector follows: `dump_tree` says `"password"` as the `a11y` role with
  no `value`, and the `text`, `value` and `value_text` props of an obscured input read `"[hidden]"`. Turning `obscured`
  on or off changes the next update. A role other than a plain text input (`textbox`, `searchbox`) that you set on the
  node is kept. Nothing to change in an app; `node.get("text")` still returns the text to the app.

- **New: `font_size` and `font_family` in a `text_input`'s `style_spans`.** A span's style takes the two keys a `text`
  span already took, so a styled range of a multi-line field can be a heading or a code word: a row grows to its
  largest span, and the caret, the selection and a click follow the shaped rows. They read back from `get`. Before, the
  keys raised `ValueError`; nothing to change in an app.
- **New: `link` in a `text_input`'s `style_spans`.** A style takes `link`, a string, as a `text` span does. A Ctrl+click on
  it in an editable input (a plain click in a `read_only` one) fires `link` with `href`, the caret still goes where
  the click was, and a screen reader gets link nodes. Before, the key raised `ValueError`; nothing to change in an app.

- **New: `node.offset_at(x, y)` on a `text_input`.** The byte offset of the caret position nearest a point in the
  node's coordinates: where a click there would put the caret. With `text_rects` and `caret_rect` it lets an app turn
  a pointer position into a text offset, for a hover on a link, a tooltip or a drag. Nothing to change in an app.

## New: layout direction

New: nodes have a layout direction, `ltr` (the default) or `rtl`, and logical `start`/`end` edges that follow it. Nothing changes for an app that does not use them.

### Changed defaults

None.

### Right-to-left layout

See [Right-to-left layout](guide/nodes-and-layout.md#right-to-left-layout) and the Flex layout table in [Properties](reference/properties.md).

- `direction` (`"ltr"`, `"rtl"` or `None`, default `None`: inherit the parent's; the root is `"ltr"`) is inherited by every descendant that does not set its own. In `"rtl"` a horizontal flex row starts at the right and runs left, the cross axis of a vertical column and grid columns mirror, and the scrollbar side `"end"` is the left edge (`"start"` the right). Read `get("resolved_direction")` for what applies to a node.
- `padding_start`, `padding_end`, `margin_start`, `margin_end`, `inset_start` and `inset_end` are the left and right sides in `"ltr"` and the right and left in `"rtl"`. The physical names (`left`, `right`, `padding_left`, ...) keep their meaning. Giving both for one side: the later `set` wins. Reading a physical or a logical name gives the value the layout uses.
- (new) `anchor_align` (`"start"`, `"center"`, `"end"`, `"left"`, `"right"`; default `"start"`) on an anchored node says which edge of the anchor it lines up with, and the same names are now taken by `layer_align` and `show_layer(align=)`. `"start"`, `"center"` and `"end"` are logical: below or above an anchor that resolves to `"rtl"`, `"start"` is its right edge (it was the left edge for a layer, before any release had it); `"left"` and `"right"` are the physical edges, so write `"left"` for the old behavior in `"rtl"`. Nothing changes in `"ltr"`.
- (new) A `text_input` that does not wrap (`overflow` set, or a multiline with `wrap="none"`) and holds right-to-left text starts it at the right edge of the box, in a left-to-right node too; it used to start at the left edge. Inputs that wrap and Latin text are unchanged.
- (new) `text_direction` (`"auto"`, `"node"`, `"ltr"`, `"rtl"`, or `None`; default `None`, which inherits and is `"auto"` at the root) chooses the paragraph direction of `text` and `text_input`. `"auto"` is what text always did, so nothing changes until an app sets it; `window.root.set(direction="rtl", text_direction="node")` starts numbers with units and Latin words at the right in a right-to-left window. Alignment only: mixed text is not reordered. `resolved_text_direction` reads what applies.
- Not part of this yet: text with no strong characters keeps its own base direction (`direction` does not force it) and `text_align` does not read `direction`.

### Right-to-left text editing and accessibility

New: in a `text_input` whose text has a right-to-left character, Left and Right move the caret by what is on screen (Shift extends the selection the same way, Ctrl moves by word, and a plain press over a selection goes to its left or right edge on screen), through the shaped text, never inside a grapheme. Where a left-to-right and a right-to-left run meet, the caret keeps the side of the offset the key took it to. Home and End stay the logical start and end. Text with no right-to-left character moves by characters exactly as before and never asks the shaped text. A static text selection and a terminal still go through the text order. See [Text](guide/text.md#keys-rows-and-clicks-in-a-text-input-067).

New: a text node's accessibility runs are cut where the text direction changes and each says `LeftToRight` or `RightToLeft`; a right-to-left run's character positions are measured from its right edge and every character is where it is drawn. It was `LeftToRight` for every run, with positions in logical order from the run's start. Nothing to change in an app.

New: typed drag-and-drop events on nodes, `drag_enter`, `drag_over`, `drag_leave` and `drop` (`mimes`, `actions`, `window_x`/`window_y`; `event.accept(mime, action)` and `Window.drag_accepted`; `event.read(mime, timeout=0.5)`), fed by `Window.simulate(...)` and, on Wayland, by a real drop from another app (see "New: Wayland drop target" below), with a `text/uri-list` drop also firing `file_hover`/`file_drop` as before; see the [guide](guide/events-and-input.md#typed-drag-and-drop).

### Internal (Rust)

`Direction` moved from `scrollbar_props` to `direction` (still exported from `engine_core`); `LAYOUT_DIRECTION` is gone and `ScrollbarMetrics::resolve` takes the direction (`ScrollbarState::direction` holds it). `Node` has `direction`, `resolved_direction` and `logical_edges`; `Tree::set_direction`, `resolved_direction` and `set_logical_edges` are the setters and the reader. A `Node { .. }` pattern that names every field needs the three new ones.

## New: mirror_in_rtl

New: a node property `mirror_in_rtl` flips an icon in a right-to-left layout. Nothing changes for an app that does not use it.

### Changed defaults

None.

### Mirroring an icon

See [Mirroring an icon](guide/nodes-and-layout.md#mirroring-an-icon) and the Transform table in [Properties](reference/properties.md).

- `mirror_in_rtl` (`bool`, default `False`) paints the node and its whole subtree flipped left to right about the node's own center while its `resolved_direction` is `"rtl"`: a back arrow or a chevron that must point the way text runs. It is not inherited (a node asks for it), and in `"ltr"` it does nothing.
- It is a paint transform, applied before `scale` and `rotation_deg`: nothing is laid out again, pointer hits and `layout_x` follow what is drawn, and the glyphs of text inside flip too, so use it on icons, images and shapes, not on text. Two nested mirrors cancel. Accessibility bounds ignore it, as they ignore every paint transform, and the caret and IME rectangle and the character bounds of text inside a mirrored node are not mirrored: do not mirror a text input.

### Internal (Rust)

`PaintProperties` has `mirror_in_rtl` (the setting) and `mirrored` (the flip in force: the setting and a right-to-left `resolved_direction`). `Tree::set_mirror_in_rtl` sets the first and `Tree::set_direction` (and attaching or detaching a node) keep the second in step; do not write `mirrored` by hand. `PaintProperties::local_transform` flips a `mirrored` node about the vertical line through the center of its box, and `Tree::absolute_position` reports the left edge of a box drawn mirrored (the image of its local right edge) instead of the image of its local origin. A `PaintProperties { .. }` pattern that names every field needs the two new ones.

`Direction` moved from `scrollbar_props` to `direction` (still exported from `engine_core`); `LAYOUT_DIRECTION` is gone and `ScrollbarMetrics::resolve` takes the direction (`ScrollbarState::direction` holds it). `Node` has `direction`, `resolved_direction` and `logical_edges`; `Tree::set_direction`, `resolved_direction` and `set_logical_edges` are the setters and the reader. A `Node { .. }` pattern that names every field needs the three new ones. For right-to-left text editing: `RowQuery::Visual` and `RowAnswer::upstream` (the arrow keys ask the shaper through `Tree::set_field_rows`), `TextFieldState::caret_upstream`, `FieldText::has_rtl` and `AccessLine::rtl`; a `TextFieldState { .. }` pattern or an `AccessLine { .. }` or `RowAnswer { .. }` literal that names every field needs the new one, and `engine-render` now depends on `unicode-segmentation` (already in the lock).

## New: font features and variations

New: OpenType feature and variable-axis control for text. `font_features` (a dict `{"tnum": 1, "smcp": True, "liga": 0}` or a CSS-like string `"tnum, smcp, liga 0, ss01 2"`) and `font_variations` (`{"wght": 650, "wdth": 90.5}` or `"'wght' 650, 'wdth' 90"`) work on `text` and `text_input`, and as keys of `spans` and `style_spans` dicts; `Window.measure_text` takes both too. Values are normalized (sorted by tag, one entry per tag, the last given winning) and read back as a dict, or `None`, the default, which shapes as before. A bad tag (not four printable ASCII characters) or value raises `ValueError` naming it. A span's setting replaces the node's list of that kind for its range. Axes change a variable font only (no bundled font is variable), and an explicit `wght` beats `font_weight` there. They are shaping inputs: a change re-measures and repaints the text, and the shaped-layout, measure and damage keys include them. Nothing to change in an app. See [Font features and variations](guide/text.md#font-features-and-variations).

### Internal (Rust)

New `engine_core::FontSettings` (`features`, `variations`; `set_features`/`set_variations` normalize; `parse_features`, `parse_variations`, `check_tag`). `TextOptions`, `TextFieldState`, `TextSpan` and `FieldSpan` have a `font_settings` field, so a struct literal that names every field needs it (`..Default::default()` does not). In `engine-render`, `MeasureKey` has `font_settings`, and `build_field_layout`, `field_layout` and `field_entry` take `(letter_spacing, line_height, &FontSettings)` where they took the first two.

## New: Wayland drop target

New: a Wayland session now delivers drops. Before this, `winit` 0.30 never bound the compositor's `wl_data_device_manager`, so nothing dropped on a Wayland window reached it: `file_drop` and `file_hover` never fired there (a bug; X11 and `simulate` worked). The engine now binds it on its own event queue of `winit`'s connection and delivers the typed events (`drag_enter`, `drag_over`, `drag_leave`, `drop`, with the pointer's real position) to windows and layer surfaces, and `file_drop` for a `text/uri-list` drop.

What an app should know:

* **A drop only lands if a `drag_over` accepts it.** Until the app calls `e.accept(mime, action)` the compositor shows the target as not droppable and never sends the drop. An app that only listens for `file_drop` changes nothing: a `drag_over` that ends unanswered on an offer that lists `text/uri-list` is answered `copy` (or what the source allows) for it, while a `file_drop` listener exists.
* **No `file_hover` on Wayland.** The paths are only known after the drop (nothing is read while the pointer is over the window), so `file_hover` and `file_hover_cancel` do not fire; `file_drop` does.
* **The bytes are read at the drop**, before `drop` is delivered: the accepted type, `text/uri-list`, and the other offered types the clipboard may also carry (`text/plain`, `text/plain;charset=utf-8`, `image/png`), at most 8 types, 64 MiB and 10 seconds in all. `e.read(mime)` is a lookup and gives `None` for an offered type that was not read (an app-specific type the app did not accept). If the accepted type cannot be read whole, the drag is cancelled (the source keeps its data) and the app hears `drag_leave`.
* **Actions** are `"copy"` and `"move"`; Wayland has no `"link"`, and `ask` is not offered to the app.

### Internal (Rust)

`engine_core::InputEvent` has four new variants, `DragEnter`, `DragOver`, `DragLeave` and `DragDrop`, carrying an `OfferRef` (a shared `DragOffer`) and the position in window pixels; an exhaustive `match` on `InputEvent` needs them. `DragOffer` gained `fill` (the payload put in hand at the drop), `settled_answer` (the answer, `None` while a `drag_over` is being handled) and `lists`. `engine-platform` has a `dnd_wayland` module (Linux): a thread on `winit`'s `wl_display` with a `wl_data_device` per seat; its events reach the loop as `PlatformEvent::Dnd`.

New: `spans` and `style_spans` take `underline_style` (`"solid"`, `"wavy"`, `"dotted"`, `"dashed"`, `"double"`) and `underline_color` (RGBA). A style alone turns the underline on; `underline=False` in the same span wins. Without either key nothing changes.

## New: right-to-left horizontal scrolling

New: a horizontal scroll view (`"horizontal"` or `"both"`) whose `resolved_direction` is `"rtl"` starts at its right edge. `scroll_offset` and `scroll_offset_x` are still non-negative and now count from the start edge, so `0` is the right end of the content in `"rtl"` (and the left in `"ltr"`, as always) and the largest offset is the left end. The wheel, touch, arrow keys, edge auto-scroll, the scrollbar thumb and lane and `scroll_into_view` follow what is on screen; Home and End are the start and the end. Nothing changes for a left-to-right tree or a vertical view. See [Right-to-left layout](guide/nodes-and-layout.md#right-to-left-layout).

New: `Window.dump_tree()` and `Window.pick(x, y)` give a tool the node tree and the node under a point as plain data, `Node.id` names a node, and `frame_stats()` has `last_damage` and `last_damage_kind`. They add to the API and change no existing behavior; see [Inspector Data](guide/inspector-data.md).

## New: dragging data out of a window (Wayland)

New: `window.start_drag(payload, actions=None, image=None, hotspot=None)` starts a drag that carries a `{mime: bytes}` payload out of the window, and the window hears `drag_end` (`e.action`: `"copy"`, `"move"` or `"none"`) when it ends. It adds to the API and changes nothing that exists; see [Dragging data out of a window](guide/events-and-input.md#dragging-data-out-of-a-window).

What an app should know:

* **Only from a press.** `start_drag` returns `False` anywhere but inside a `pointer_down` or `pointer_move` handler with the button still held (and in a headless window, in a `LayerWindow`, or when a drag of this process is already running; X11 works too, see the next section). A drag that starts takes the press: the pressed node hears `pointer_cancel`, and no `pointer_up` or `click` follows.

* **A node as the icon.** `image=` also takes a `Node` of the window: it is rendered offscreen at scale 1 (a GPU adapter is needed, a software one will do), cut out of the window and shrunk to fit 256 by 256 with a box filter; `hotspot` then defaults to the pointer's place inside the node. The `(width, height, rgba)` form is unchanged.
* **Only from a press.** `start_drag` returns `False` anywhere but inside a `pointer_down` or `pointer_move` handler with the button still held (and in a headless window, on X11, in a `LayerWindow`, or when a drag of this process is already running). A drag that starts takes the press: the pressed node hears `pointer_cancel`, and no `pointer_up` or `click` follows.
* **Only the clipboard's types.** `image/png`, `text/plain;charset=utf-8`, `text/plain` and `text/uri-list`, at most 8, 64 MiB in all; a payload outside that returns `False`. The list is the clipboard's (`engine-platform/src/clipboard.rs`, `WRITE_ALLOWLIST`): add a type there to allow it for both.
* **`"move"` is a report, not a delivery guarantee.** The target asks the source to delete what was moved; tre only tells the app (`drag_end` with `"move"`), the app deletes its own data. A transfer that was cut short or refused (a target that read while hovering, a reader that stalled or left, no free writer) ends `"none"` instead, so a stalled target cannot make the app delete data it never fully got.
* **The types are announced to every window the pointer passes over; the bytes are sent only after the drop**, by the clipboard's bounded writer threads (a target that reads while hovering gets nothing), and never after the drag ended. A drag the compositor never took (a stale click) ends `"none"` on its own, and so does one still carried after 10 minutes. The icon (`image=(width, height, rgba)`, at most 256 by 256) is drawn at scale 1.

### Internal (Rust)

`engine_core::InputEvent` has a new variant, `DragEnded { action: Option<DropAction> }`; an exhaustive `match` on `InputEvent` needs it. `engine_platform` has a new public module `dnd_source` (`DragSpec`, `DragIcon`, `DragSpecError`, `start_drag`) and its `clipboard_host` writer threads can stop on a cancel flag.

## New: dragging data out of a window (X11)

New: `window.start_drag(...)` and `drag_end` now work in an X11 session as well (XDND version 5, a drag source on a second X connection of the engine). The API is the same and nothing that exists changes; on X11 `start_drag` used to return `False`. See [Dragging data out of a window](guide/events-and-input.md#dragging-data-out-of-a-window).

What differs from Wayland, in short:

* **No icon.** `image` and `hotspot` are accepted and ignored, and the cursor stays the window's own: the press's implicit pointer grab belongs to the window's connection and cannot be taken, so the engine polls the pointer instead of grabbing it.
* **The window keeps hearing the pointer** (`pointer_move`, then `pointer_up`) while the drag runs. The press itself is ended as on Wayland (`pointer_cancel`, no `click`).
* **Not private.** The X server cannot tell who asks for a selection: from the drop until the drag ends any local X client can read the payload, as with the X clipboard. Put no secret in an X11 drag payload.
* **Payload size.** There is no INCR: a payload type over what one X request carries (about 16 MiB) makes `start_drag` return `False`.
* **Actions and the end.** `("copy", "move")` proposes `copy`, `move` while Shift is held; `drag_end` is what the target says in `XdndFinished`. A target older than XDND 5 never says it is done: the drag ends two seconds after its last request for the bytes, with the action it accepted. Escape cancels.
* **Typed drops in stay as they are on X11:** `winit` answers the protocol and only `text/uri-list` arrives (as `file_drop`).

### Internal (Rust)

`engine-platform` has a direct dependency on `x11rb` 0.13.2 (the version `winit` already locks; no extra feature, the pure-Rust connection) and two new private modules: `xdnd` (the protocol's pure rules and the `Session` state machine, unit tested) and `xdnd_x11` (the `tre-xdnd` thread, the X calls). `dnd_source::start_drag` dispatches on the window's own handle. No public item changed.


## Idle watch (branch `feat/idle-notify`; New, not yet released)

New: `app.idle_watch(seconds, *, respect_inhibitors=True, on_idle=None, on_resume=None)` returns an `IdleWatch` that fires `"idle"` after `seconds` without input and `"resume"` on the next input, from the compositor's `ext_idle_notifier_v1`; it needs no window. It returns `None` where there is no such protocol (no Wayland, X11, headless). It adds to the API and changes nothing that exists; see [Idle watch](guide/events-and-input.md#idle-watch).

What an app should know:

* **An activity signal.** Whether the user is idle is observable by any client of the compositor by protocol design; an event carries only the watch, nothing is logged.
* **Limits.** `seconds` is finite, above 0 and at most 24 days (`ValueError` otherwise); at most 8 open watches (`RuntimeError`); the first seat only.
* **Inhibitors.** `respect_inhibitors=False` ignores idle inhibitors (input only) on a compositor with `ext_idle_notifier_v1` version 2; with version 1 only it behaves as `True`, and `watch.respect_inhibitors` reports that effective value.
* **Tests.** `app.simulate_idle_watch(seconds)` and `app.simulate("idle" | "resume", watch=w)` work without a compositor.

### Internal (Rust)

`engine_platform` has a new public module `idle` (`timeout_ms`, `WatchSet`, `IdleChange`, `IdleError`, `MAX_WATCHES`, `MAX_SECONDS`) and, on Linux, `IdleHost`: a thread with its own Wayland connection, shaped like `ClipboardHost`.

## New: locking the session (`App.lock_session`, `LockWindow`, `SessionLock`)

New: `app.lock_session(make_window, *, recover=False)` locks the session through the compositor's `ext_session_lock_v1` (sway, niri, Hyprland, river; not KWin or GNOME) and draws a `LockWindow` on every output. It returns a `SessionLock` with `state`, `on("locked" | "finished", fn)` and `unlock()`. New errors `LockError`, `LockStateError` and `UnlockUnconfirmed`, `tess_re.supports("session_lock")`, and `tess_re.lock_exit(code)` / `tess_re.lock_exit_status()` for the locker's exit status. It adds to the API and changes nothing that exists; see [Locking the session](guide/session-lock.md).

What an app should know:

* **A dedicated process.** `lock_session` raises `LockError` when the app has any window, and `add_window` raises while the lock is pending or held; both before anything is sent. Run the locker as its own process, not inside a shell.
* **Fail-closed.** Nothing unlocks except `SessionLock.unlock()`, called on the loop thread after the user authenticated. A dropped object, an exception in a callback, `LoopHandle.stop()`, a crash or the interpreter shutting down leaves the session locked; the process then exits with 70, and only a confirmed unlock exits 0.
* **Not a barrier against same-user code.** A process of the same user can replace the locker on wlroots compositors.
* **Tests.** A `LockWindow` works headless (`simulate`, `advance`, `snapshot`); `lock_session` raises `UnsupportedPlatform` without a Wayland session.

### Internal (Rust)

`engine_platform` has a new function `lock_available(refresh)` (whether a lock can be asked for in this session, without sending anything). `engine-py` has three new modules: `lock_api` (the Python classes, errors and exit helpers), `app_lock` (the lock hooks of `App.run`) and, in `layer_window`, a `lock` flag on `LayerState`.


## New: the `secret_input` node (session-lock PR 3a; not yet released)

New: `window.create("secret_input", ...)` is a password field the engine edits itself, for a session locker (`docs/guide/session-lock.md`, "The password field"). Python never holds the password: the node has no `text` (`get("text")`, `get("value")` and every property that selects, sets or remembers text raise `ValueError`), its events `input` and `submit` carry only `e.length` (`Event.length`, new; there is no `change`), and `submit_sink` (a socket's number) makes the engine write `u32 length + bytes` to that socket itself on Enter and wipe the field. Other new names: `Node.clear()` (wipes it), the properties `length` (read only), `bullet` and `submit_sink`, and `Window.simulate("secret_char", text=...)`, which types through the same carrier a lock surface's keyboard uses.

What an app should know:

* **A lock surface reports no text.** Its keys are named keys, and one that types a character is named `character`; there is no `TextInput` and no input method there. A `key_down` handler on a lock window never sees what was typed.
* **Wiped, not kept.** 1024 bytes at most (extra characters ignored), wiped on `clear()`, Enter, 30 s idle, 15 s without focus, `disabled`, the window going away and the lock ending.
* **Not everything is covered.** Copies in the compositor, the keyboard library, the kernel and swap are out of the engine's reach; the guide lists them.

### Internal (Rust)

`engine-core` has a new public module `secret` (`SecretText`, `SecretBuf`, `SecretField`, `SubmitSink`, `Submit`, `wipe`) and `TextFieldState::secret` (a `secret_input` is a text field whose `content` is only bullets; `splice` ignores every edit of it); `Tree` gained `secret_text`, `tick_secrets`, `wipe_secrets`, `clear_secret`, `secret_length` and `focused_secret_swallows`, and `DispatchOutcome` the variants `SecretEdited` and `SecretSubmitted`. `engine-platform` has `LayerEvent::SecretChar` and `LockHooks::on_secret`; the lock surface's keys go through `layer_keys::lock_key_events` and `Keymap::secret_text` (xkb writes into the carrier). `LockHooks` gained a required field.


## New: the lock screen's authentication (session-lock PR 3b; not yet released)

New: `tess_re.lockauth` (a module, not re-exported from `tess_re`) checks a password for a session locker without Python holding it: `lockauth.Attempt(loop, on_outcome, fields)` starts the helper `tess-lock-auth`, arms the `secret_input` fields with the socket to it and reports one outcome (`"ok"`, `"denied"` or `"unavailable"`) on the loop thread; `lockauth.check_install()` says why an install is not trustworthy (the locker leaves with 64 without locking); `lockauth.Throttle` is the 1, 2, 4, ... 30 second wait after a failure and the "authentication unavailable" rule. The helper is the new workspace crate `lock-auth` (not in the wheel), installed by `packaging/tess-lock/install.sh` with its own PAM service file; `examples/tess_lock.py` gained `--auth` (a password field on every output; unlock only on the helper's answer) and `--verify` (an ordinary window with the same field, helper and stack, no lock); `tools/lock_takeover.py` takes an abandoned lock over from a TTY. See [Authenticating the user](guide/session-lock.md#authenticating-the-user).

What an app should know:

* **Dead keys and compose sequences type on a lock surface** (the compose table of the locale, for the password field only); an input method still does not.
* **A `secret_input` in an ordinary window takes keyboard text** (the platform's `String` is moved into the carrier and wiped), which is how `--verify` works. A lock surface remains the only place the character never exists as text.
* **The template no longer sets `no_new_privs`.** It is inherited by the helper and stops PAM's setuid `unix_chkpwd`; a locker of your own must not set it either (`lockauth.check_install()`'s self-test fails when it is set).
* **The template still has its development auto-unlock** (30 s, without a password, with a banner) and its real-session guard until the attended kit has passed; its stdout says `unlocked by=auth` or `unlocked by=dev_timer`.

### Internal (Rust)

New crate `lock-auth` (library `lock_auth`, binary `tess-lock-auth`; dependency `libc` only, libpam loaded with `dlopen`; the test-only Cargo feature `confdir-tests` adds `pam_start_confdir`). `engine-platform`'s `Keymap::secret_text` takes `&mut self` and the repeat flag (it composes); `Keymap::reset_compose` runs on keyboard enter and leave. `engine-py` has `dispatch::type_into_secret`.


## New: logical layer placement (right to left)

Changed (right to left only): a layer's or anchored node's `placement` `"start"`, `"end"`, `"top_start"`, `"top_end"`, `"bottom_start"` and `"bottom_end"` follow the **anchor's** resolved `direction`, as the guide always said: in `"rtl"` `"start"` is the anchor's right side, `"top_start"` its top-right corner, and `offset`'s +x goes left. Left to right is unchanged, byte for byte. New: the physical names `"left"`, `"right"`, `"top_left"`, `"top_right"`, `"bottom_left"` and `"bottom_right"` (also for `layer_placement`), which ignore the direction, offset included; use them where a layer must stay on a screen side. `layer_placement` still reads back the logical name you asked for (`"end"` after a flip from `"start"`). `align`, a layer window's `anchor` edges and dock sides stay physical.

## New: text follows the node's direction (text-follows-direction; not yet released)

New: in a node whose `direction` is `"rtl"`, text with no strong character (digits, punctuation, an empty or all-neutral `text_input`) is placed from the right: `text_align="start"` is the right edge, `"end"` the left, `"center"` unchanged, and an empty input's caret sits at the right edge. Before, such text was aligned and its caret placed as if the node were left to right, because the shaper takes a paragraph's direction from its first strong letter. Text with a strong character (Latin or Arabic first) and every left-to-right node lay out exactly as before. No property or API was added. Neutral text keeps its left-to-right order (a forced base direction needs a patch to the shaper); see [Text](guide/text.md).

## New: direction from the text (direction-auto; not yet released)

New: `direction` takes a third value, `"auto"`: the node is right to left when the first strong character of its text (a `text` node's text, a `text_input`'s text or, while it is empty, its placeholder; for a box or any other node, the first text below it in tree order that has one) is Hebrew, Arabic or another right-to-left letter, left to right when it is a left-to-right letter, and takes its parent's direction when the text has no strong character (digits, punctuation, nothing). It follows the text as it changes, so a `text_input` flips while the user types, and it also follows text added, removed or moved under an `"auto"` box. `get("direction")` reads back `"auto"`; `get("resolved_direction")` is always `"ltr"` or `"rtl"`. Any other string is a `ValueError` listing `ltr, rtl, auto`. An app that does not use `"auto"` lays out exactly as before. See [Direction from the text](guide/nodes-and-layout.md#direction-from-the-text-auto).

### Internal (Rust)

`Node::direction` is `Option<DirectionSetting>` (`Fixed(Direction)` or `Auto`, new in `engine_core`) and `Tree::set_direction` takes it (`Direction` converts with `.into()`). New `Tree::first_strong_direction(id)`, `Tree::settle_directions()` (runs at the start of `compute_layout` and at the end of `dispatch`; free while no node is `"auto"`) and the free function `first_strong_direction(&str)`. `engine-core` depends on `icu_properties` (the dependency moved from `engine-render`, which now calls `engine_core::first_strong_direction`).


## New: reorderable containers (reorderable; not yet released)

New: a `box`, `container` or `scroll_view` with `reorderable=True` lets the pointer and the keyboard move its rows (its children, or a scroll view's content's children). **The engine never changes the tree**: it sends `reorder_start`, `reorder` and `reorder_cancel` to the list and you move your own rows (`list.insert_child(event.to_index, event.item)` keeps the row's identity and focus). A primary-button press on a row that moves 4 dp in a straight line (the window's `drag_start_px` when it is not 0) starts the drag; below that a click stays a click. The list then holds the pointer capture, the pressed row hears `pointer_cancel`, and `reorder_start` fires with `from_index` and `item`. Letting go in the list (its visible part, 24 dp wider on every side) at a gap other than the row's own fires `reorder` with `from_index`, `to_index` (the row's index once it is taken out and put back), `item`, `count` and `reason` `"pointer"`; letting go in the same place fires nothing. Escape, a lost pointer capture, a row or list that leaves the tree, and a release outside the zone fire `reorder_cancel` with `reason` `"escape"`, `"capture_lost"`, `"tree_changed"` or `"dropped_outside"`. Alt plus an arrow moves the focused row one place (`reason` `"keyboard"`; Up and Down in a vertical list, Left and Right in a horizontal one, mirrored in `"rtl"`; Alt only, not in a text input, clamped at the ends). A press on a text input, a disabled row, a secondary button, a row with `reorder_exempt=True`, or off the `reorder_handle` of a row that has one starts nothing.

Properties: `reorderable` (default `False`), `reorder_axis` (`"auto"`, `"vertical"`, `"horizontal"`) and `reorder_items` (`"all"` or `"marked"`) on the list; `reorder_row`, `reorder_exempt` and `reorder_handle` (all `False`) on a row; and the state-layer family `dragged_layer`, `dragged_layer_ms`, `dragged_layer_easing` for the row being dragged (it wins over pressed, focus and hover). New `Event` fields: `from_index`, `to_index`, `item` (`reason` and `count` are shared). Nodes have no name to match, so `reorder_items="marked"` plus `reorder_row` stands in for tess-ui's `Reorder_Items`. Without `reorderable` nothing changes, byte for byte.

A `virtual_list` and touch are not reorderable.

### Internal (Rust)

New `engine_core::reorder` (the pure arithmetic: `slot_at`, `move_target`, `flow_lines`, `gap_at`, `edge_step`, `key_step`, the drop zone) and `Tree::take_reorder_events`, `take_reorder_key`, `refresh_reorder_host`, `reorder_rows`, `reorder_dragging`; `Node::reorder` and `Node::reorder_row`; `StateLayer::dragged` (`dragged_ms`, `dragged_easing`) and `StateHolds::dragged`; `engine-py` has `reorder.rs`. The key is handled in `Tree::dispatch` from the held modifiers, which a window's winit path and a layer surface both set (`engine-platform`'s `layer_keys::key_events` sends the arrow as `KeyPressed`).

## New: Shift+Arrow in static text follows the screen in right-to-left text (not yet released)

New: in a selectable `text` node whose text has a right-to-left character, Shift+Left and Shift+Right (with Ctrl, by word) move the selection's moving end by what is on screen, as they move a `text_input`'s caret: in Hebrew or Arabic, Shift+Left grows the selection toward the left of the screen, which is the next character in the text. At a place where a left-to-right and a right-to-left run meet, the end keeps the side of the offset the key took it to. `selection` is still a range of the text order, so a selection extended across a run boundary can cover more than its two end places show. Home and End stay logical, and text with no right-to-left character moves by characters exactly as before. A terminal still moves through the text order. See [Text](guide/text.md).

### Internal (Rust)

`FieldRows` takes a `RowSubject` (new, `Field(&TextFieldState)` or `Static { node, text, focus, upstream }`) as its first argument, and `TextRenderer::rows` answers either; `TextRenderer::field_rows` is unchanged.

## New: what shows while a row is dragged (reorderable part 2; not yet released)

New: a list with `reorderable=True` now draws, while the pointer drags one of its rows, a line at the gap a release would use and a ghost of the row, scrolls the view around it near the edge, and announces the move. Nothing changes for a list that is not reorderable, nor for the events and keys of part 1.

- **Line.** `reorder_line_color` (a color, or `None`: the scheme's `primary`) and `reorder_line_thickness` (default `2` dp, above 0 up to 100). A horizontal line between the rows of a column, a vertical one at the gap of a row; it follows where the rows are drawn (right to left, reversed flex directions, wrapped lines). Hidden when the drop would not move the row and when the pointer is outside the drop zone.
- **Ghost.** `reorder_ghost` (default `True`) and `reorder_ghost_opacity` (default `0.92`, `0` to `1`): a copy of the row follows the pointer, keeping the place where it was taken, above the tree. It is the row's own nodes drawn again, so it is not a node: it cannot be hit and is not in the accessibility tree. Set `reorder_ghost=False` to draw your own from the events.
- **Scrolling.** While the pointer is within 24 dp of the edge of the nearest scroll view around the list (or of the list, a `scroll_view`), or past it, the view scrolls toward that edge by up to 16 dp per 16 ms, along the list's axis. The drop place follows the content.
- **Announcement.** `reorder_announce` (string, default `"Moved to position {position} of {count}"`, `{position}` counted from 1) is spoken politely whenever a row moves, by the pointer or the keyboard, once for each `reorder`; `""` says nothing. Translate it by setting your own string.

Without a drag nothing is drawn or computed. The guide has a recipe (pinned launchers) in [Reordering rows](guide/nodes-and-layout.md#recipe-pinned-launchers).

### Internal (Rust)

`engine_core::ReorderList` is no longer `Copy` or `Eq` (it holds the announcement text) and has `line_color`, `line_thickness`, `ghost`, `ghost_opacity` and `announce`; new `Tree::reorder_visuals()` (`ReorderVisuals { line, ghost }`, `ReorderGhost`) which `engine-render` reads to paint (`build_scene` walks the ghost row's subtree again under its parent's transform at the ghost's opacity, then fills the line) and `DamageTracker` reads to redraw the rects of the line and ghost in the frame that draws them and the one after (a scroll under them is never carried by a copy). The autoscroll step is `Tree::tick_all`'s, from the clock it is given; during a row drag `edge_scroll_tick` leaves the views to it.

## New: tablet and stylus events (part 1: the model and `simulate`; not yet released)

New: a node can listen for `tablet`, the report of a tablet tool (a pen, an eraser, a brush, a pencil, an airbrush, a finger, a mouse or a lens) with `phase` (`"proximity_in"`, `"down"`, `"move"`, `"up"`, `"proximity_out"`), `tool`, `pressure` (0 to 1), `tilt_x` and `tilt_y` (degrees from vertical), `distance` (hover height, 0 to 1), `twist` (degrees), `buttons` (a list from `"tip"`, `"barrel"`, `"barrel2"`) and the position as `window_x`/`window_y` and local `x`/`y`. A hovering tool reports to the node under it; a tool that touches is captured by the node it touched down on until it lifts, one capture per kind of tool. The event bubbles. The engine emulates nothing from it, and an app that does not listen is not affected. `window.simulate("tablet", phase=..., ...)` fires it for tests.

A real tablet reports it on Wayland (next entry); `window.simulate("tablet", ...)` makes the same event for tests. See [Tablet and stylus](guide/events-and-input.md#tablet-and-stylus).

### Internal (Rust)

`engine_core::InputEvent::Tablet`, with `TabletTool`, `TabletPhase`, `TabletButtons` and `TabletRouter` (the capture rule, which `engine-py`'s `tablet.rs` applies). `Tree::dispatch` ignores the event; the window delivers it.

## New: real tablets on Wayland (tablet and stylus events, part 2; not yet released)

New: on a Wayland compositor with `zwp_tablet_v2` (sway and KWin advertise it), a real pen, eraser or other tablet tool reports the `tablet` event described above in the app's windows and layer surfaces. The engine does not touch the compositor's pen handling until the first `tablet` listener, because a compositor sends a client its pen as tablet events once the client asks for them (sway's source shows it then stops simulating a pointer for that client; KWin's source suggests it does not emulate a pointer for a client without tablet support by default; neither was run on a device). **If your app listens for `tablet`, expect its pen to stop producing `pointer_down`, `pointer_move`, `click` or scroll events where the compositor behaves like sway**; let the pen press your controls from the `tablet` event itself (the engine emulates nothing). The reader stays on until the app ends. A frame of a tool's changes is one event, except that a frame holding two transitions gives both in order (a tool arriving with its tip down: `proximity_in`, `down`; one leaving range while touching: `up`, `proximity_out`). `pressure` is 0 while the tip is up and `distance` is 0 while it is down. Not delivered: a pad's buttons, rings and strips, the slider and the wheel, anything on X11, a tool's cursor (the engine sets none). See [Tablet and stylus](guide/events-and-input.md#real-tablets-wayland).

### Internal (Rust)

`engine-platform` has `tablet::want()` (called with the first `tablet` listener), `tablet_translate.rs` (`ToolTranslator`, the pure rules from a tool's raw events to `Report`s, no Wayland in it) and `tablet_wayland.rs` (the `tre-tablet` thread on `winit`'s `wl_display`, which binds `zwp_tablet_manager_v2` and posts `PlatformEvent::Tablet`; the loop finds the window or layer surface by the `wl_surface` proxy address, as for drops, and scales the position like a pointer's). `MultiWindowApp::surface_target` is the lookup `dnd_event` already did, shared.

## New: a click never lands inside a grapheme (not yet released)

New: a click or a drag in a `text_input` or in selectable `text` now puts the caret or the selection edge only between graphemes, never between a letter and its combining mark or inside an emoji sequence, a pointed Hebrew letter or a conjunct, so typing at the caret no longer splits one. Which side of the grapheme it picks is the one nearer the pointer. Plain text with no such sequences behaves as before.

An obscured (password) field is the exception: it shows one bullet per character, so a click there can still land inside a grapheme of the hidden text.

## New: inline nodes in a text input (not yet released)

New: `inline_nodes=[(offset, (rgba, pixel_width, pixel_height), width, height, alt)]` on a `text_input` records an image for
each U+FFFC character that has an entry. The engine checks the list, moves and drops entries with edits, and reads it back.
Each entry is laid out as a box among the text, with its image painted in it, and is an `image` child named by its
`alt` to a screen reader. Copy and cut replace its character with `alt`.

**Changed:** paste into any `text_input` now drops U+FFFC (the object replacement character) from the clipboard's
text. Nothing else changes for a field with no entries. See [Inline nodes](guide/text.md#inline-nodes).
