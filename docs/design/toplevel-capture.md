# Window lists and window previews for a shell: the design (TRE-4)

**Status: decided (capture opt-in and off by default; shm only for the first version; names as below; the KWin question is the owner's and does not block). Built so far: PR 1 (`engine-platform`: `ToplevelHost` and the window model, no Python) PR 2 (`App.toplevels`, `Toplevel`, `ToplevelWatch`, `supports("toplevel_list"|"toplevel_control")`, [guide](../guide/window-list.md)), PR 3 (`engine-platform`: `capture.rs` and capture sessions on `ToplevelHost`, shm only, no Python) and PR 4 (`Toplevel.capture`, `Capture`, `CaptureFrame`, `App.captures`, `App(allow_window_capture=True)`, `supports("window_capture")`). **Window list: verified on a real compositor, 2026-12-22** (the live list test passed in the `live-sway` job on sway 1.11, Ubuntu 1.11-3 with wlroots 0.19.2, image `tess-ci:26.04`, PR 488's CI). **Window capture: UNPROVEN on a real compositor.** The CI sway 1.11 offers `ext_image_copy_capture_manager_v1` (version 1) and `ext_output_image_capture_source_manager_v1` but no `ext_foreign_toplevel_image_capture_source_manager_v1`, which capturing a window needs, so the live capture test skips there; it is proven only when it runs on a compositor that offers the toplevel source (a sway newer than 1.11; which release adds it is unchecked; KWin 6.7 has none). Until then the unit tests, `simulate`, the state machine and the conversion are the evidence. Differences from the shape proposed below: `frame.damage` and `frame.time` are not provided; a second `capture()` of a window opens a session of its own (no sharing); the limit is 8 captures per app (the host's), not 16; the opt-in error is `PermissionError`.** For the gap list's TRE-4 ("Wayland protocols for the
shell") this page covers the three protocols a task bar or window switcher with previews needs:
`ext-foreign-toplevel-list-v1`, `wlr-foreign-toplevel-management-unstable-v1` and
`ext-image-copy-capture-v1` (with its companion `ext-image-capture-source-v1`). Idle watching
(`ext_idle_notifier_v1`, `App.idle_watch`) and the session lock (`ext_session_lock_v1`, `App.lock_session`)
are already on main and are not part of this page. The consumer is `tess-shell` (its `Tasks` module and a
window overview with thumbnails); nothing here is specific to it.

> **Read this first.** The registry data below says **KWin 6.7 has none of these protocols**. The owner's desktop
> runs KWin, so on it `supports("toplevel_list")` and the rest would be `False`, and a preview feature built
> only on this page works on sway, Hyprland, river, labwc and COSMIC, not on the machine the shell is
> developed on. What to do about that is a decision for the owner (see [Decisions](#decisions-needed-from-the-owner)).

## Facts, and how sure they are

Each fact says where it comes from. **Nothing here was run on a compositor**: no live-compositor run was made
for this page (the owner's rule), and no KWin source was built.

| Fact | Source | Confidence |
|---|---|---|
| Protocol text (requests, events, versions, the quotes below) | wayland.app pages, fetched 2026-12-22 | Read |
| Per-compositor support (the table below) | the "Compositor Support" tables of those same wayland.app pages | A registry's data, not checked against any compositor |
| KWin master has no handler for any of the four | KWin's `src/wayland/` file list on invent.kde.org (master, commit `b7ae169f16`, 2026-12-22): it holds `plasmawindowmanagement.h`, `screencast_v1.h`, `xdgforeign_v2.h` and others, and no foreign-toplevel, `image_copy_capture` or `image_capture_source` file | **Weaker evidence**: a file list, not a code search (the search API needs a login), so a handler under another name or directory is not excluded |
| `wayland-protocols` 0.32.13 (a dependency already) has `ext::foreign_toplevel_list`, `ext::image_capture_source` and `ext::image_copy_capture` under its `staging` feature, which `engine-platform` already enables; `wayland-protocols-wlr` 0.3.12 (a dependency already) has the wlr one | read from the crates' sources in the local cargo registry | Read, not compiled against |

### Support by compositor (the registry, 2026-12-22)

A number is the version of the global the compositor advertises, `x` is "not advertised".

| Compositor | `ext_foreign_toplevel_list_v1` | `zwlr_foreign_toplevel_manager_v1` | `ext_image_copy_capture_manager_v1` | `ext_foreign_toplevel_image_capture_source_manager_v1` | `ext_output_image_capture_source_manager_v1` |
|---|---|---|---|---|---|
| **KWin 6.7** | x | x | x | x | x |
| Sway 1.11 (Ubuntu 1.11-3, wlroots 0.19.2; read in the CI image, 2026-12-22) | 1 | 3 | 1 | **x** | 1 |
| Hyprland 0.57.2 | 1 | 3 | 1 | 1 | 1 |
| niri 26.04 | 1 | 3 | x | x | x |
| river 0.5.0 | 1 | 3 | 1 | 1 | 1 |
| Labwc 0.20.2 | 1 | 3 | 1 | 1 | 1 |
| COSMIC 1.11.0 | 1 | x | 1 | 1 | 1 |
| Mutter 51 (GNOME) | x | x | x | x | x |

What follows from the table, to be confirmed by a live check on each compositor before anyone relies on it: a
window list works on the wlroots family and COSMIC; **window control** (activate, close, minimize) needs the
wlr protocol, which COSMIC lacks; **window previews** need the copy-capture protocol and the toplevel source,
which niri lacks. The output source is not needed for windows.

### What KWin has instead (unverified for use)

KWin's own `org_kde_plasma_window_management` (window list, state and control) and `zkde_screencast_unstable_v1`
(a stream of a window or output delivered through PipeWire). Both have Rust bindings in
`wayland-protocols-plasma` 0.3.12, which is already in `Cargo.lock`. **Unverified:** that KWin 6.7 lets an
ordinary client bind either of them (KWin restricts some interfaces to clients it launched or has listed in a
desktop file; this was not checked), what the screencast's PipeWire node needs from the client, and whether a
shell running beside Plasma may use them at all. A KWin backend is therefore a separate piece of work, not
part of the three-protocol plan (PR 5 below).

## What the shell needs

* A live list of windows with title, application id and state (a task bar; `Tasks` today takes this from a
  KWin script, so on KWin this page changes nothing).
* Control: activate, close, minimize, with the click and the menu.
* A picture of a window while the pointer rests on its button, and a grid of them for an overview.

## The three protocols

**`ext_foreign_toplevel_list_v1` (version 1).** The list. One `toplevel` event for each mapped window, then the
handle's `identifier`, `title` and `app_id` and a `done`; later `title`, `app_id` and `done` again, and `closed`.
The identifier is "up to 32 printable ASCII bytes", unique per toplevel, and never reused. That is the
only stable key. No state (maximized, minimized, focused) and no requests except destroy. The protocol says a
compositor "may choose to restrict this protocol to a special client", so a bind can be absent for a client the
compositor does not trust (see Security).

**`zwlr_foreign_toplevel_manager_v1` (version 3).** A list that also has state and control: `title`, `app_id`,
`output_enter` and `output_leave`, `state` (an array: maximized, minimized, activated, fullscreen), `parent`,
`done`, `closed`; and requests `set_maximized`, `unset_maximized`, `set_minimized`, `unset_minimized`,
`activate(seat)`, `close`, `set_rectangle` (a hint where the shell shows the window, for the minimize animation)
and `set_fullscreen`. The compositor decides whether to honor a request ("no guarantee").

**`ext_image_copy_capture_v1` with `ext_image_capture_source_v1`.** The picture. The client makes a source from
an ext toplevel handle (`ext_foreign_toplevel_image_capture_source_manager_v1.create_source`) or from an output,
then a session on the manager (`create_session(source, options)`, option `paint_cursors`). The session sends the
buffer constraints (`buffer_size`, any number of `shm_format` and `dmabuf_format`, at most one `dmabuf_device`,
then `done`); the client makes a buffer, attaches it, sets damage, and asks for a frame (`create_frame`,
`capture`). The frame answers with `transform`, `damage`, `presentation_time` and `ready`, or `failed` (with a
reason). The compositor may send `ready` only when the window has new content, and may resend the constraints
when the size changes; the session ends with `stopped` (for example when the window closes).

### The two lists do not join

**There is no field that links an `ext_foreign_toplevel_handle_v1` to a `zwlr_foreign_toplevel_handle_v1`.** A
shell that wants both control (wlr) and previews (ext) holds two handles for one window and can only match them
by `app_id` and `title`, which fails for two windows with the same pair. This is a real limit, not a detail:

* the window list in the Python API is built from one protocol, **the ext list where it exists**, because its
  identifier is the only stable key and the preview needs its handle;
* the wlr handle is bound next to it only for state and control, and matched by `(app_id, title)`; when more
  than one wlr handle fits, the match is **not made** (the window is listed without control, `state` `None`)
  rather than guessed, since a wrong match would close the wrong window;
* a compositor with only the wlr protocol gets a list, state and control and no previews
  (`supports("window_capture")` is `False`).

## Python API (proposed shape)

Names follow `idle_watch` and `lock_session`: a method on `App`, a handle object that is closed to stop, handlers
that run on the event loop thread, never on the protocol thread, a `simulate` hook so tests need no compositor.

```python
tess_re.supports("toplevel_list")      # ext list bound
tess_re.supports("toplevel_control")   # wlr manager bound
tess_re.supports("window_capture")     # ext list + capture source + copy capture bound

watch = app.toplevels(on_open=f, on_change=g, on_close=h)   # raises UnsupportedPlatform if there is no list
watch.windows            # list[Toplevel], a snapshot at the call, in the order the compositor sent them
watch.close()

class Toplevel:
    id: str                         # the ext identifier (<= 32 ASCII bytes), stable for the window's life
    title: str                      # "" when unset
    app_id: str                     # "" when unset
    state: frozenset[str] | None    # {"maximized", "minimized", "activated", "fullscreen"}; None: no wlr match
    outputs: tuple[str, ...]        # output names, from wlr; () when unknown
    alive: bool                     # False after "closed"; the object stays readable
    def activate(self) -> None: ...         # needs control; raises UnsupportedPlatform otherwise
    def close(self) -> None: ...            # a request: the app may refuse, `on_close` is the proof
    def set_minimized(self, on: bool) -> None: ...
    def set_rectangle(self, node: Node) -> None: ...   # where the shell shows it, for the animation
    def capture(self, *, on_frame, on_error=None, max_fps: float = 5.0,
                max_size: tuple[int, int] | None = None, cursor: bool = False) -> Capture: ...

class Capture:
    def close(self) -> None: ...
# on_frame(frame): frame.size, frame.rgba (bytes, straight-alpha RGBA8, the tuple `(rgba, w, h)` the engine
# already uses for images), frame.damage (list of rects), frame.time (monotonic seconds, may be None)
# on_error(reason): "unsupported", "stopped" (window gone) or "failed" (the compositor refused a frame)
```

Rules for the shape:

* Handlers get plain values, never a protocol object. Frames are converted off the loop thread and handed over
  whole; a slow handler makes the engine drop frames (the newest wins), never queue them.
* `max_fps` is a ceiling the engine enforces by delaying the next `capture` request, since the protocol itself
  sends `ready` per damage, not per time. `max_size` scales down on the engine side (the protocol gives the size
  the compositor chooses; there is no request to ask for a smaller one).
* One live capture per window is the default; a second `capture()` for the same window shares the session
  (reference counted) rather than opening another. A hard limit on sessions (proposal: 16 per app) turns a loop
  that forgets `close()` into an error, not a memory leak.
* Formats: shm first (`argb8888`, `xrgb8888`, and `abgr8888` / `xbgr8888` if offered), converted to straight
  alpha RGBA. `dmabuf` is **not** part of the first version: a session that offers only dmabuf formats reports
  `on_error("unsupported")`. The compositor's `transform` is applied by the engine so `frame.rgba` is upright.
* Nothing runs at `import tess_re`, and no thread starts until the first call (as for idle and the clipboard).
* The public surface is new API, so the docs mark it "New", and the stub and the generated pages are
  regenerated in the PR that adds it (the existing gate).

## Architecture

The same shape as `IdleHost` and the clipboard thread: one thread with a Wayland connection of its own,
`engine_platform::ToplevelHost` as the handle the app holds; the thread owns the queue and every protocol
object; commands (`add_capture`, `activate`, ...) go over a channel with a wake socket; events go onto a
bounded queue and wake the event loop, which hands them to Python at the top of its next frame
(`deliver_pending`). Capture buffers are shm pools owned by the thread; a frame is copied out before the buffer is
reused. The thread never touches Python. The `wl_seat` a request uses is the first seat the compositor lists
(as for idle).

* **Lifetime.** Starts on the first call, stops when the last holder (the `App`, the watches, the captures) is
  gone; objects are destroyed in protocol order (`stop`, wait for `finished`, handles, then the list).
* **Errors from the protocol** (for example `duplicate_frame`, `invalid_option`) are programming errors in the
  host; the host never sends the request that causes one, and a test pins that, as the session lock does.

## Security and permission

These protocols let a client **see every window's title and application, and a picture of its contents**,
including a password manager's window or a private browsing window, without any prompt.

* The compositor is where the permission lives. Where a compositor restricts the global to a privileged client
  (the ext list's text allows it; the registry does not say which ones do), a refused bind makes `supports`
  `False` and `app.toplevels()` raise `UnsupportedPlatform`; the engine never tries to work around it.
* **No capture without a call.** Binding the list captures nothing. `capture()` is explicit, per window, and
  every live capture is listed by `app.captures` so a shell can show an indicator. The engine adds no
  background captures, no thumbnail cache on disk and no logging of titles or pixels (titles can hold secrets:
  a URL, a document name).
* **Sandboxed apps** (Flatpak and similar) are not given these globals by a well-behaved compositor; the engine
  does not try to reach them through a portal in this version.
* A frame is only ever in memory; `frame.rgba` is a copy the app owns. The shm file is an anonymous one with no
  path, sized once, and closed as soon as the compositor has the descriptor.
* Titles and app ids are **untrusted text** from other clients: the docs say so, and nothing in the engine parses
  them or uses them in a path or a command line.

## Accessibility

* The list is data; a shell draws it. A button for a window should expose its title as the accessible name and
  `state` as states (`"minimized"`, `"activated"`), which the shell does with the existing `role` and `name`
  properties. The engine adds nothing to the accessibility tree by itself.
* A preview is a picture of another program's window: the guide tells the shell to give a thumbnail
  `role="img"` with the window title as its name, and not to expose the captured pixels in any other form.
* Previews must not be the only way to tell windows apart: the title stays visible or reachable by keyboard
  (a point for the shell's guide section; the engine cannot enforce it).
* Reduced motion: the `set_rectangle` hint and frame updates are the app's to animate; the engine adds no
  animation of its own.

## Test plan (CI only; nothing runs on the owner's workstation)

1. **Pure unit tests (headless, in `engine-platform`)**, no compositor: the list state machine (open, `done`
   batching, title change, closed, a late event after closed), the wlr match rule (one match joins; two or none
   gives no match), the buffer constraint negotiation (shm choice, dmabuf-only gives "unsupported", size change
   resends, `stopped`), pixel format conversion for each shm format, and `transform` handling, each from
   recorded event sequences.
2. **Python tests with `simulate`**: `app.simulate("toplevel_open", ...)` and friends move a watch with no
   compositor, as `simulate("idle")` does; handlers run on the loop, frames are dropped not queued, `max_fps`
   and the session limit hold, `close()` is idempotent. `supports()` is `False` without a Wayland display.
3. **A live lane in the existing `live-sway` job** (sway 1.11 has the list, the wlr manager and copy capture
   with an output source only, **no toplevel source**, so capture cannot run there; an earlier version of this
   page listed the toplevel source for sway 1.11, which was wrong): start a second client window in the private sway, assert it appears
   in `app.toplevels()` with its title and app id, `capture()` returns a frame of the right size whose pixels
   are not blank (a window the test paints a known color), `close()` ends the session, closing the window gives
   `on_close` and `on_error("stopped")`. **Unverified before it runs: that sway's headless backend, as
   configured in that job, composites a window so that a capture returns pixels. If it does not, this lane
   tests the list and the errors only, and the pixel check stays a unit test of the converter.** The PR that
   adds it states the sway result in one line, as every PR must.
4. **KWin lanes** (`kwin-*`, manual dispatch) are not required: the protocols are absent there by the registry,
   so the one KWin test is that `supports(...)` is `False` and `app.toplevels()` raises `UnsupportedPlatform`
   (the day KWin adds a protocol, that test fails and the claim here is corrected).
5. **Counters, not times**: the benchmarks follow the counter style of the existing ones (sessions opened,
   frames copied, frames dropped); times are reported, never asserted. Not part of the first PRs.
6. No test sends real input, uses `/dev/uinput`, or touches the real session.

## Implementation split

Each is its own PR, in order, each green in CI and each with its own docs.

1. **`engine-platform`: `ToplevelHost`, list only.** The thread, the ext list with `done` batching and the wlr
   manager for state and control, the match rule, pure unit tests. No Python. (`wayland-protocols` and `-wlr` are
   already dependencies; only their use is new.)
2. **`engine-py`: `app.toplevels()`, `Toplevel`, `supports("toplevel_list" | "toplevel_control")`, `simulate`**,
   the stub, the guide page, the generated API pages, the live-sway list test.
3. **`engine-platform`: capture sessions.** The source and session objects, shm buffers, the constraint and
   frame state machine, format conversion, the session limit; unit tests over recorded sequences. No Python.
4. **`engine-py`: `Toplevel.capture`, `Capture`, `supports("window_capture")`, `app.captures`**, the guide and
   security section, the live-sway capture test, a counter bench.
5. **(only if the owner decides so) a KWin backend**: `org_kde_plasma_window_management` for the list and
   control, `zkde_screencast_unstable_v1` and PipeWire for pictures, behind the same Python names. Its own
   design page first, since it adds a PipeWire dependency and the restriction question above.

Output capture (`ext_output_image_capture_source_manager_v1`, a monitor preview) is out of scope: the source
object is the same, so adding it later is small.

## Decisions needed from the owner

1. **KWin.** Is a shell that does not work on the owner's own desktop acceptable for these protocols, with KWin
   covered later by PR 5 (or never, the shell keeping its KWin script)? Without a decision the plan builds
   PRs 1 to 4 only.
2. **Privilege.** Should `capture()` need an explicit opt-in at app level (for example
   `App(allow_window_capture=True)`) so that a library cannot capture windows by surprise? The proposal is
   **yes, off by default**, since the call reads other programs' windows; it costs one argument.
3. **dmabuf.** Accept shm-only previews for the first version (proposal: yes; thumbnails do not need the
   speed), leaving dmabuf for later.
4. **Names.** `toplevels`, `Toplevel`, `capture`, and the three `supports` strings are proposals.

## Unverified, in one place

* Everything about KWin beyond the registry's `x` and the file list: that it has no handler under another name,
  that `plasma_window_management` and `zkde_screencast` can be bound by a normal client, and the PipeWire needs.
* That the registry's table is current for the compositors' released builds (it is a snapshot of data the
  registry collects).
* That the three Rust protocol modules compile and behave as the crate sources read (the first compile is PR 1).
* That a compositor that offers the toplevel source, in a headless job, composites windows so that a capture has pixels (see test 3); no run has reached that point, since sway 1.11 lacks the source.
* Which compositors restrict the globals to privileged clients (the registry does not say).
* Behavior on XWayland windows (the ext list says they "may be treated like toplevels").
* Frame rates, copy cost and memory of previews; nothing was measured.

## Where the live capture test's skip reason comes from

`tests/test_toplevel_capture_live.py` has two skips, both printed by `pytest -rs`. (1) A sway older than
`MIN_SWAY` (1.10): "window capture needs sway 1.10 or later ... the full-protocol path is not exercised here",
from the version the test reads from `sway --version`. (2) After the watcher process started: if its report
`capture` is false (`supports("window_capture")` is false: the window list is missing or there is no
`ext_image_copy_capture_v1` with a toplevel source), "this sway lacks the window-capture protocols (window list:
...; ... with a toplevel source: missing or the list is)". On sway 1.11 the second one fires (CI, 2026-12-22):
the version check passes, but the toplevel source is missing. The sway 1.10 threshold in the first skip is the
list's, not capture's; the test needs no change until a compositor with the source is available.
