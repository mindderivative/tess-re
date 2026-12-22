# Window List

`app.toplevels()` watches the compositor's list of windows: every window of the session with its title,
application id and (where the compositor says) its state, and tells the app when one opens, changes or
closes. It needs no window of its own, so a task bar, a window switcher or a launcher can use it. (New)

It uses `ext_foreign_toplevel_list_v1` for the list and, where there is one, `zwlr_foreign_toplevel_manager_v1`
for the state (`maximized`, `minimized`, `activated`, `fullscreen`) and for requests to focus, close or
minimize a window. It runs on a connection of its own.

## What has it

| Compositor | `supports("toplevel_list")` | `supports("toplevel_control")` |
|---|---|---|
| sway 1.10 and later (checked on 1.11), Hyprland, river, labwc | yes | yes (wlr manager) |
| COSMIC | yes | no (no wlr manager) |
| KWin (6.7), GNOME | **no** | **no** |
| X11, headless | no | no |

Older sway (1.9) has the wlr manager but not the ext list, so it is `False` too: a watch is built on the ext
list. Ask before you build the interface; `app.toplevels()` raises `UnsupportedPlatform` where there is no list.

## Use

<!-- doctest skip -->
```python
import tess_re
from tess_re import App

app = App()
if tess_re.supports("toplevel_list"):
    watch = app.toplevels(
        on_open=lambda t: print("open", t.id, t.title),
        on_change=lambda t: print("change", t.id, t.title, t.state),
        on_close=lambda t: print("close", t.id),
    )
    for t in watch.windows:          # the windows open now
        print(t.title, t.app_id)
app.run()
```

A `Toplevel` is kept current by the watch: its `title`, `app_id`, `state` and `control` change when the
compositor says so, and `alive` turns `False` when the window closes (the last values stay readable). `id`
is the compositor's identifier, at most 32 printable ASCII characters, stable for the life of the window.

Handlers run on the loop's thread while `run()` is going and take the `Toplevel` or nothing. An app has at most four
watches (`RuntimeError`), and `watch.close()` frees a slot.

## State and control

The two protocols give no link between a window of the list and a handle of the manager. tess_re joins them
only when the pair `(app_id, title)` is **unique on both sides**; otherwise the window has `state` `None` and
`control` `False`, and `activate()`, `close()` and `set_minimized(on)` raise `UnsupportedPlatform` for it.
That is a limit of the protocols, not a guess that can be wrong the other way: a request is never sent to a
window it might not belong to. The compositor may refuse a request (focus stealing rules), and a program may
refuse `close()`.

## Testing without a compositor

`app.simulate_toplevels()` makes a watch nothing is asked about, and `app.simulate("toplevel_open", ...)`
moves it:

<!-- doctest -->
```python
from tess_re import App

app = App()
seen = []
watch = app.simulate_toplevels(on_open=lambda t: seen.append(t.title))
app.simulate("toplevel_open", watch=watch, id="w1", title="Terminal", app_id="foot", state=["activated"])
assert seen == ["Terminal"]
(window,) = watch.windows
assert window.state == frozenset({"activated"}) and window.control
window.set_minimized(True)
assert watch.simulated_requests == [("w1", "minimize")]
app.simulate("toplevel_close", watch=watch, id="w1")
assert not window.alive and watch.windows == []
```

## Window previews

`toplevel.capture(on_frame=...)` takes pictures of another program's window, for a task bar tooltip or an
overview with thumbnails. (New) It is **off unless the app asks for it**: `App(allow_window_capture=True)`.
Without that, `capture()` raises `PermissionError`, so a library running in your app cannot look at other
windows by surprise. `tess_re.supports("window_capture")` says whether the compositor can do it at all
(`ext_image_copy_capture_v1` with its toplevel source `ext_foreign_toplevel_image_capture_source_manager_v1`,
and the window list). **Not** sway 1.11 (it offers copy capture but only an output source, no toplevel source),
KWin or GNOME; by the compositors' registries Hyprland, river, labwc and COSMIC offer it, which is unchecked.

<!-- doctest skip -->
```python
import tess_re
from tess_re import App

app = App(allow_window_capture=True)
if tess_re.supports("window_capture"):
    def on_open(window):
        window.capture(
            on_frame=lambda frame: thumbnails.update(window.id, frame.size, frame.rgba),
            on_error=lambda reason: print("capture", reason),   # "unsupported", "stopped" or "failed"
            max_fps=2.0,
            max_size=(320, 200),
        )
    app.toplevels(on_open=on_open)
app.run()
```

- A `CaptureFrame` has `width`, `height`, `size` and `rgba` (`width * height * 4` bytes, R, G, B, A, top row
  first, upright). It is a copy; the program owns it.
- Frames come at most `max_fps` times a second (default 5, at most 60) and only when the window changed (the
  compositor sends a frame when there is something new). `max_size=(w, h)` scales a frame down to fit, keeping
  the aspect ratio, never up. `cursor=True` asks the compositor to paint the pointer into the frames.
- A handler that is slower than the frames makes frames **drop** (the newest is kept), never pile up.
  `capture.frames` and `capture.dropped` count both.
- Shared memory only: a compositor that offers only dmabuf buffers gives `on_error("unsupported")`.
- `"stopped"` means the window closed or the compositor ended the session: the capture is over.
  `"failed"` is one frame; the capture goes on.
- `app.captures` lists every open capture, so a shell can show an indicator that windows are being captured.
  At most 8 are open at once (`RuntimeError`); `capture.close()` frees a slot.

Test it with no compositor with `simulate`:

<!-- doctest -->
```python
from tess_re import App

app = App(allow_window_capture=True)
watch = app.simulate_toplevels()
app.simulate("toplevel_open", watch=watch, id="w1", title="Doc", app_id="viewer")
(window,) = watch.windows
sizes, errors = [], []
capture = window.capture(on_frame=lambda f: sizes.append(f.size), on_error=errors.append, max_size=(10, 10))
assert app.captures == [capture]
app.simulate("capture_frame", capture=capture, width=40, height=20)
assert sizes == [(10, 5)]
app.simulate("capture_stopped", capture=capture)
assert errors == ["stopped"] and capture.closed and app.captures == []
```

**Privacy.** A window's picture is whatever it shows: a password manager, a private browsing window. The
compositor gives it to any client that asks (that is where the permission lives; the engine does not work
around a compositor that refuses). tess_re captures nothing before `capture()`, writes nothing to disk and
logs no title or pixel. Do not send a frame anywhere without the user knowing, and treat `rgba` as untrusted
input to whatever decodes or displays it further.

## Verified so far

The list and capture were built against the protocols' definitions and unit tested from recorded event
sequences, with the Python side tested by `simulate`.

- **The window list is verified on a real compositor** (2026-12-22): the live test
  `test_the_window_list_on_a_private_sway[sway]` passed in the CI `live-sway` job on sway 1.11 (Ubuntu
  1.11-3, wlroots 0.19.2, image `tess-ci:26.04`; PR 488's CI), with no skip or fallback, so
  `ext_foreign_toplevel_list_v1` and the host thread ran against a real sway.
- **Window capture is still unproven on a real compositor.** Its live test
  `test_a_window_is_captured_on_a_private_sway[sway]` skips on that sway: sway 1.11 offers
  `ext_image_copy_capture_manager_v1` (version 1) and only `ext_output_image_capture_source_manager_v1` (an
  output source), but no `ext_foreign_toplevel_image_capture_source_manager_v1`, and capture of a window needs
  that one. It needs a compositor that offers it (a sway newer than 1.11; which release adds it is unchecked;
  KWin 6.7 has none). Until a run passes there, capture rests on the unit tests and `simulate`; the first real
  run may also show that a headless backend does not composite a window for capture. An earlier version of
  this page and of the spec said that sway 1.11 has what window capture needs; that was wrong.

## Privacy, untrusted text, accessibility

- **Privacy.** The list shows every window of the session, with its title, to anything that connects to the
  compositor and asks. A title often says what the user is reading. tess_re logs none of it; do not send it
  anywhere without the user knowing.
- **Untrusted text.** `title` and `app_id` are set by the program that owns the window (a web page sets its
  tab's title). Do not use them as a command, a path or markup.
- **Accessibility.** A list built from this should give each row its name and role through the accessibility
  tree like any other list; see [Accessibility](accessibility.md).

## Not in this version

`outputs` is always empty, `set_rectangle` (the place a minimize animates to) is not there, dmabuf capture
and a KWin backend are not built: see the [design](../design/toplevel-capture.md).
