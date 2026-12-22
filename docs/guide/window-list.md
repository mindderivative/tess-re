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
| sway 1.10 and later, Hyprland, river, labwc | yes | yes (wlr manager) |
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

## Privacy, untrusted text, accessibility

- **Privacy.** The list shows every window of the session, with its title, to anything that connects to the
  compositor and asks. A title often says what the user is reading. tess_re logs none of it; do not send it
  anywhere without the user knowing.
- **Untrusted text.** `title` and `app_id` are set by the program that owns the window (a web page sets its
  tab's title). Do not use them as a command, a path or markup.
- **Accessibility.** A list built from this should give each row its name and role through the accessibility
  tree like any other list; see [Accessibility](accessibility.md).

## Not in this version

`outputs` is always empty, `set_rectangle` (the place a minimize animates to) is not there, and window
previews (image capture) are a later, opt-in part of the plan: see the [design](../design/toplevel-capture.md).
