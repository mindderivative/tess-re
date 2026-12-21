"""New: a tess_re window starts a drag on X11 (an XDND source) and another X client takes the drop.

The X11 side of `Window.start_drag` (DnD PR 5; the Wayland side is `test_wayland_drag_out_live.py`).
Three processes meet on one X display (the private Xwayland that `tools/sway_live.sh` makes, or any
X server):

* the **app**: a tess_re window whose `pointer_down` handler calls `window.start_drag` and which
  prints one JSON line for the result and for `drag_end`;
* the **target** (`tools/xdnd_target.py`): an `XdndAware` override-redirect window that accepts the
  drag, converts `XdndSelection` after the drop, reads the bytes and says `XdndFinished`;
* this test, which presses and moves the pointer with XTest (`libXtst`, through ctypes: a fake
  device of the X server, no `/dev/uinput`, so the real mouse is not touched on a private server)
  and presses Escape the same way.

Needs an X display, libX11 and libXtst; skips without them, and skips when the server does not move
its pointer for XTest. **Not run by the author** (no X session was allowed when this was written):
the first run in `tools/sway_live.sh` is the real check.
"""

import collections
import ctypes
import ctypes.util
import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

ROOT = Path(__file__).parent.parent
TOOLS = ROOT / "tools"
TITLE = "tre-x11-drag-out-test"
TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux")
    or not os.environ.get("DISPLAY")
    or not ctypes.util.find_library("X11")
    or not ctypes.util.find_library("Xtst"),
    reason="needs an X display, libX11 and libXtst",
)

APP = f"""
import json, os
from tess_re import App, Window

cfg = json.loads(os.environ["CFG"])
TEXT, URIS = {TEXT!r}, {URIS!r}
PAYLOAD = {{TEXT: b"dragged out of tess_re", URIS: b"file:///tmp/tre-x11-drag.txt\\r\\n"}}
if cfg.get("many"):
    PAYLOAD = {{TEXT: b"t", "text/plain": b"p", URIS: b"file:///tmp/a\\r\\n", "image/png": b"png"}}
if cfg.get("huge"):
    PAYLOAD = {{TEXT: b"x" * (40 << 20)}}
window = Window(width=420, height=260, title={TITLE!r})
window.root.set(padding=0, gap=0, fill=(160, 60, 30, 255))
app = App()
app.add_window(window)


def out(obj):
    print(json.dumps(obj), flush=True)


def down(e):
    out({{"ev": "start", "ok": window.start_drag(PAYLOAD, actions=tuple(cfg["actions"]))}})


window.root.on("pointer_down", down)
window.on("drag_end", lambda e: out({{"ev": "drag_end", "action": e.action}}))
app.thread_handle().call_soon(lambda: out({{"ev": "started"}}))
app.run()
"""


class Lines:
    """The JSON lines a subprocess prints, collected by a thread, and the rest of what it says.

    `log` keeps every event with its arrival time (nothing consumes it) and `stray` the tail of stderr
    and of any stdout line that is not JSON: `Scene.report()` puts both, and whether the process is
    still there, into a failure message, so a lost event says what its sender was doing.
    """

    def __init__(self, argv, env=None):
        self.process = subprocess.Popen(
            argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace", env=env,
        )
        self.queue = queue.Queue()
        self.seen = []
        self.log = []
        self.stray = collections.deque(maxlen=40)
        self.eof = threading.Event()
        threading.Thread(target=self._pump, daemon=True).start()
        threading.Thread(target=self._pump_errors, daemon=True).start()

    def _pump(self):
        for line in self.process.stdout:
            try:
                event = json.loads(line) if line.startswith("{") else None
            except ValueError:
                event = None
            if event is None:
                self.stray.append(f"stdout: {line.rstrip()}")
                continue
            self.log.append((time.monotonic(), event))
            self.queue.put(event)
        self.eof.set()

    def _pump_errors(self):
        for line in self.process.stderr:
            self.stray.append(f"stderr: {line.rstrip()}")

    def _next(self, timeout):
        """The next event that arrived, None when there was none within `timeout` seconds."""
        try:
            return self.queue.get(timeout=timeout)
        except queue.Empty:
            return None

    def _finished(self):
        return self.eof.is_set() and self.queue.empty()

    def wait(self, ev, timeout):
        """The first event named `ev`, from what is already seen or what arrives; None on timeout."""
        for event in self.seen:
            if event["ev"] == ev:
                self.seen.remove(event)
                return event
        end = time.time() + timeout
        while time.time() < end:
            event = self._next(0.1)
            if event is None:
                if self._finished():
                    return None
                continue
            if event["ev"] == ev:
                return event
            self.seen.append(event)
        return None

    def drain(self, settle=0.3):
        """Everything printed so far, after a moment for the last line."""
        time.sleep(settle)
        while True:
            try:
                self.seen.append(self.queue.get_nowait())
            except queue.Empty:
                break
        events, self.seen = self.seen, []
        return events

    def state(self):
        status = self.process.poll()
        return "still running" if status is None else f"exited with status {status}"

    def close(self):
        self.process.kill()
        self.process.wait()


class Pointer:
    """XTest: a fake pointer and keyboard on the display."""

    def __init__(self):
        sys.path.insert(0, str(TOOLS))
        import xdnd_source

        self.x11 = xdnd_source.x11
        self.find_window = xdnd_source.find_window
        self.xtst = ctypes.CDLL(ctypes.util.find_library("Xtst"))
        x11, xtst = self.x11, self.xtst
        self.dpy = x11.XOpenDisplay(None)
        assert self.dpy, "no X display"
        # Xlib's default error handler ends the whole process (pytest included, with no summary): record
        # the errors instead and let the test fail with them.
        self.errors = []
        handler = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)

        def on_error(_display, event):
            self.errors.append(f"X protocol error, event at {event}")
            return 0

        self._on_error = handler(on_error)
        x11.XSetErrorHandler(self._on_error)
        self.root = x11.XDefaultRootWindow(self.dpy)
        x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
        x11.XKeysymToKeycode.restype = ctypes.c_ubyte
        x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
        x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
        x11.XQueryPointer.argtypes = [
            ctypes.c_void_p, ctypes.c_ulong, ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int),
            ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_uint),
        ]
        xtst.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
        xtst.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
        xtst.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]

    def position(self):
        root, child = ctypes.c_ulong(), ctypes.c_ulong()
        rx, ry, wx, wy, mask = ctypes.c_int(), ctypes.c_int(), ctypes.c_int(), ctypes.c_int(), ctypes.c_uint()
        self.x11.XQueryPointer(self.dpy, self.root, ctypes.byref(root), ctypes.byref(child), ctypes.byref(rx),
                               ctypes.byref(ry), ctypes.byref(wx), ctypes.byref(wy), ctypes.byref(mask))
        return rx.value, ry.value

    def move(self, x, y):
        self.xtst.XTestFakeMotionEvent(self.dpy, -1, int(x), int(y), 0)
        self.x11.XSync(self.dpy, 0)

    def button(self, down):
        self.xtst.XTestFakeButtonEvent(self.dpy, 1, 1 if down else 0, 0)
        self.x11.XSync(self.dpy, 0)

    def escape(self):
        # This connection was opened before Xwayland had the seat's keymap and Xlib caches the map it saw
        # at connect time: look the key up on a fresh connection, retrying while the keymap arrives.
        end = time.time() + 10
        code = 0
        while not code and time.time() < end:
            fresh = self.x11.XOpenDisplay(None)
            code = self.x11.XKeysymToKeycode(fresh, 0xFF1B)
            self.x11.XCloseDisplay(fresh)
            if not code:
                time.sleep(0.2)
        if not code:
            import pytest

            pytest.skip("Xwayland has no keymap with an Escape key: the private sway has no keyboard on its seat")
        self.xtst.XTestFakeKeyEvent(self.dpy, code, 1, 0)
        self.x11.XSync(self.dpy, 0)
        time.sleep(0.05)
        self.xtst.XTestFakeKeyEvent(self.dpy, code, 0, 0)
        self.x11.XSync(self.dpy, 0)
        assert not self.errors, self.errors

    def origin(self, title):
        """The root coordinates of the top-left corner of the window named `title`, or None."""
        window = self.find_window(self.dpy, self.root, title)
        if window is None:
            return None
        x, y, child = ctypes.c_int(), ctypes.c_int(), ctypes.c_ulong()
        self.x11.XTranslateCoordinates(self.dpy, window, self.root, 0, 0, ctypes.byref(x), ctypes.byref(y),
                                       ctypes.byref(child))
        return x.value, y.value

    def glide(self, start, end, steps=8, pause=0.03):
        for i in range(1, steps + 1):
            self.move(start[0] + (end[0] - start[0]) * i / steps, start[1] + (end[1] - start[1]) * i / steps)
            time.sleep(pause)


@pytest.fixture
def pointer():
    return Pointer()


class Scene:
    """The app window, a target window next to the press point, and the XTest pointer."""

    def __init__(self, pointer, actions=("copy",), huge=False, many=False, target_args=()):
        self.pointer = pointer
        self.marks = []
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
        env["CFG"] = json.dumps({"actions": list(actions), "huge": huge, "many": many})
        self.app = Lines([sys.executable, "-I", "-c", APP], env=env)
        assert self.app.wait("started", 60), "the app did not start"
        time.sleep(0.6)  # let the window map
        origin = pointer.origin(TITLE)
        assert origin, "the app's window was not found on the X display"
        self.press_at = (origin[0] + 30, origin[1] + 30)
        pointer.move(*self.press_at)
        if max(abs(a - b) for a, b in zip(pointer.position(), self.press_at)) > 3:
            self.app.close()
            pytest.skip("this X server does not move its pointer for XTest")
        self.target_at = (origin[0] + 250, origin[1] + 30)
        self.target_center = (self.target_at[0] + 75, self.target_at[1] + 75)
        self.target = Lines(
            [sys.executable, "-I", str(TOOLS / "xdnd_target.py"), "--x", str(self.target_at[0]), "--y",
             str(self.target_at[1]), "--timeout", "12", *target_args],
        )
        assert self.target.wait("ready", 20), "the target window did not open"
        time.sleep(0.4)

    def drag_to(self, where, hold=0.5):
        """Presses on the app, carries the pointer to `where` and waits there (button still down)."""
        self.pointer.move(*self.press_at)
        time.sleep(0.1)
        self.pointer.button(True)
        self.mark("press")
        start = self.app.wait("start", 10)
        if start is None:
            pytest.skip("the XTest button press never reached the window (rootless Xwayland?)")
        self.pointer.glide(self.press_at, where)
        time.sleep(hold)
        return start

    def mark(self, name):
        self.marks.append((time.monotonic(), "test", {"ev": name}))

    def report(self):
        """One timeline of what the test did and what the app and the target printed, for a failure message."""
        rows = [(t, "app", e) for t, e in self.app.log] + [(t, "target", e) for t, e in self.target.log] + self.marks
        rows.sort(key=lambda row: row[0])
        first = rows[0][0] if rows else 0.0
        timeline = "; ".join(
            f"+{t - first:.2f}s {who} {json.dumps(e, separators=(',', ':'))}" for t, who, e in rows[-40:]
        )
        output = list(self.target.stray) + list(self.app.stray)
        return f"{timeline} | target {self.target.state()}, app {self.app.state()}; output: {output or 'none'}"

    def release(self):
        self.mark("release")
        self.pointer.button(False)

    def close(self):
        self.pointer.button(False)
        self.app.close()
        self.target.close()


@pytest.fixture
def scene_factory(pointer):
    scenes = []

    def make(**kwargs):
        scene = Scene(pointer, **kwargs)
        scenes.append(scene)
        return scene

    yield make
    for scene in scenes:
        scene.close()


def test_a_copy_drag_delivers_the_payload_after_the_drop(scene_factory):
    scene = scene_factory(target_args=("--want", URIS, "--targets"))
    start = scene.drag_to(scene.target_center)
    assert start == {"ev": "start", "ok": True}
    scene.release()
    enter = scene.target.wait("enter", 5)
    assert enter and enter["version"] == 5
    # The legacy name for UTF-8 text comes with the offered types; three, so the message holds them all.
    assert set(enter["types"]) == {TEXT, URIS, "UTF8_STRING"}
    assert scene.target.wait("position", 5)["action"] == "copy"
    assert scene.target.wait("drop", 5)
    listed = scene.target.wait("targets", 5)
    assert listed and {TEXT, URIS, "UTF8_STRING"} <= set(listed["types"])
    data = scene.target.wait("data", 5)
    assert data and bytes.fromhex(data["hex"]) == b"file:///tmp/tre-x11-drag.txt\r\n"
    assert scene.target.wait("finished", 5)
    assert scene.app.wait("drag_end", 5) == {"ev": "drag_end", "action": "copy"}


def test_more_than_three_types_are_announced_in_the_type_list(scene_factory):
    scene = scene_factory(many=True, target_args=("--want", "image/png"))
    scene.drag_to(scene.target_center)
    enter = scene.target.wait("enter", 5)
    assert set(enter["types"]) == {TEXT, "text/plain", URIS, "image/png", "UTF8_STRING"}
    scene.release()
    data = scene.target.wait("data", 8)
    assert data and bytes.fromhex(data["hex"]) == b"png"
    assert scene.app.wait("drag_end", 5)["action"] == "copy"


def test_the_legacy_text_name_serves_the_text(scene_factory):
    scene = scene_factory(target_args=("--want", "UTF8_STRING"))
    assert scene.drag_to(scene.target_center)["ok"]
    scene.release()
    data = scene.target.wait("data", 8)
    assert data and bytes.fromhex(data["hex"]) == b"dragged out of tess_re"
    assert scene.app.wait("drag_end", 5)["action"] == "copy"


def test_bytes_asked_for_before_the_drop_are_refused(scene_factory):
    scene = scene_factory(target_args=("--early", "--want", TEXT))
    scene.drag_to(scene.target_center)
    early = scene.target.wait("early", 5)
    assert early == {"ev": "early", "granted": False}
    scene.release()
    data = scene.target.wait("data", 8)
    assert data and bytes.fromhex(data["hex"]) == b"dragged out of tess_re", "after the drop they arrive"
    assert scene.app.wait("drag_end", 5)["action"] == "copy"


def test_a_move_drag_that_the_target_performs_ends_as_move(scene_factory):
    scene = scene_factory(actions=("move",), target_args=("--want", TEXT))
    scene.drag_to(scene.target_center)
    scene.release()
    assert scene.target.wait("position", 5)["action"] == "move"
    assert scene.target.wait("data", 8)
    assert scene.app.wait("drag_end", 5)["action"] == "move"


def test_a_target_that_refuses_ends_the_drag_as_none_and_gets_no_bytes(scene_factory):
    scene = scene_factory(target_args=("--reject",))
    scene.drag_to(scene.target_center)
    scene.release()
    # The source sends the leave and only then ends the drag, so the leave is waited for as an event.
    assert scene.target.wait("leave", 8), f"the target never saw the pointer leave: {scene.report()}"
    assert scene.app.wait("drag_end", 5) == {"ev": "drag_end", "action": "none"}, scene.report()
    kinds = [e["ev"] for e in scene.target.drain()]
    assert "drop" not in kinds and "data" not in kinds


def test_escape_cancels_the_drag(scene_factory):
    scene = scene_factory(target_args=("--exit-on-leave",))
    scene.drag_to(scene.target_center)
    assert scene.target.wait("position", 5)
    scene.pointer.escape()
    assert scene.app.wait("drag_end", 5) == {"ev": "drag_end", "action": "none"}, scene.report()
    assert scene.target.wait("leave", 5), f"the target never saw the pointer leave: {scene.report()}"
    scene.release()
    kinds = [e["ev"] for e in scene.target.drain()]
    assert "drop" not in kinds


def test_releasing_over_nothing_that_takes_it_ends_as_none(scene_factory):
    scene = scene_factory()
    # The pointer stays inside the app's own window, which takes only text/uri-list as a file drop.
    scene.drag_to((scene.press_at[0] + 40, scene.press_at[1] + 40))
    scene.release()
    assert scene.app.wait("drag_end", 8) == {"ev": "drag_end", "action": "none"}


def test_a_payload_over_one_x_request_is_refused_up_front(scene_factory):
    scene = scene_factory(huge=True)
    start = scene.drag_to(scene.target_center)
    assert start == {"ev": "start", "ok": False}
    scene.release()
    assert "drag_end" not in [e["ev"] for e in scene.app.drain()]
