"""New: a tess_re window starts a drag and another Wayland client takes the drop (`Window.start_drag`).

The mirror of `tests/test_wayland_drop_live.py`. In a private compositor (`tools/sway_live.sh`,
`tools/kwin_live.sh`) two clients meet:

* the **app**: a tess_re window `dnd-source` whose `pointer_down` handler calls `window.start_drag`
  (what it offers and how is set over stdin) and which prints one JSON line per `pointer_down`,
  `pointer_cancel`, `start_drag` result and `drag_end`, and
* the **sink** (`tests/wl_drag_target.py`, pywayland): a toplevel `dnd-sink` that accepts a type on
  `enter`, asks for the bytes on `drop`, reads them from the pipe and finishes.

The compositor's own virtual pointer (`live_compositor.input_device()`, no uinput) presses on the app,
which starts the drag from the press's serial (taken by the engine from a `wl_pointer` of its own, see
`dnd_wayland.rs`), carries it over the sink and releases. Asserted: that the sink heard `enter` with
the offered types, that it received exactly the bytes at the drop and none before it, and that the app
heard `drag_end` with the action (`copy`, `move`, or `none` for a drag nothing took), plus the refusals
(`start_drag` outside a handler, a type outside the allowlist, a second drag while one runs).
"""

import json
import os
import subprocess
import sys
import time

import live_compositor
import pytest
import wl_data_control
import wl_drag_source
import wl_drag_target

pytestmark = [
    pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Wayland is Linux only"),
    pytest.mark.skipif(not wl_drag_source.available(), reason="needs pywayland (and its bundled protocols)"),
    pytest.mark.usefixtures("compositor"),
]

TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"
BYTES = b"dragged out of tess_re"

APP = r"""
import json, sys, threading
from tess_re import App, Window

TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"
app = App()
window = Window(width=400, height=300, title="dnd-source")
window.root.set(padding=0, gap=0, fill=(160, 60, 30, 255))
app.add_window(window)
handle = app.thread_handle()
state = {"mode": "drag", "actions": ("copy",), "image": None}
PAYLOAD = {TEXT: b"dragged out of tess_re", URIS: b"file:///tmp/tre-drag-out.txt\r\n"}


def out(obj):
    print(json.dumps(obj), flush=True)


def down(e):
    out({"ev": "down", "button": e.button})
    mode = state["mode"]
    if mode == "bad":
        out({"ev": "start", "ok": window.start_drag({"application/x-evil": b"x"})})
        return
    image = None
    if state["image"]:
        width, height = state["image"]
        image = (width, height, bytes([200, 100, 50, 255]) * (width * height))
    ok = window.start_drag(PAYLOAD, actions=state["actions"], image=image, hotspot=(4, 4) if image else None)
    out({"ev": "start", "ok": ok})
    if mode == "twice":
        out({"ev": "again", "ok": window.start_drag(PAYLOAD)})


def late():
    out({"ev": "late", "ok": window.start_drag(PAYLOAD)})


window.root.on("pointer_down", down)
window.root.on("pointer_move", lambda e: out({"ev": "move"}))
window.root.on("pointer_cancel", lambda e: out({"ev": "cancel"}))
window.root.on("pointer_up", lambda e: out({"ev": "up"}))
window.on("drag_end", lambda e: out({"ev": "drag_end", "action": e.action}))


def reader():
    for line in sys.stdin:
        word = line.split()
        if word[0] == "mode":
            handle.call_soon(lambda v=word[1]: state.update(mode=v))
        elif word[0] == "actions":
            handle.call_soon(lambda v=tuple(word[1].split(",")): state.update(actions=v))
        elif word[0] == "image":
            handle.call_soon(lambda v=(int(word[1]), int(word[2])): state.update(image=v))
        elif word[0] == "late":
            handle.call_soon(late)
        elif word[0] == "stop":
            break
    handle.stop()


threading.Thread(target=reader, daemon=True).start()
out({"ev": "started"})
app.run()
"""


class App(wl_data_control.Lines):
    """The tess_re window, started in the private compositor and driven over stdin."""

    def __init__(self):
        env = {k: v for k, v in os.environ.items() if k != "DISPLAY"}
        process = subprocess.Popen(
            [sys.executable, "-I", "-c", APP],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env,
        )
        super().__init__(process)
        assert self.wait(lambda e: e["ev"] == "started", 60) is not None, "the app did not start"

    def send(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def forget(self):
        """Drops the events heard so far (the motion of an earlier step)."""
        self.wait(lambda e: False, 0.2)
        self.pending.clear()

    def close(self):
        try:
            self.send("stop")
            self.process.wait(timeout=10)
        except Exception:
            self.process.kill()


@pytest.fixture
def app(compositor):
    """A fresh window per test (a drag leaves state in the compositor: the next one starts clean)."""
    started = App()
    deadline = time.monotonic() + 60
    while live_compositor.toplevel("dnd-source") is None:
        assert time.monotonic() < deadline, "the compositor never mapped the dnd-source window"
        time.sleep(0.2)
    yield started
    started.close()


def center(rect):
    return rect["x"] + rect["width"] // 2, rect["y"] + rect["height"] // 2


def overlaps(a, b):
    return (
        a["x"] < b["x"] + b["width"] and b["x"] < a["x"] + a["width"]
        and a["y"] < b["y"] + b["height"] and b["y"] < a["y"] + a["height"]
    )


class Drag:
    """One drag, step by step: the app's window, the pointer on it, the press, the carry to the sink."""

    def __init__(self, app, dev, sink):
        self.app, self.dev, self.sink = app, dev, sink
        self.src = None
        self.dst = None
        self.pressed = False

    def locate(self):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            self.src = live_compositor.toplevel("dnd-source")
            self.dst = live_compositor.toplevel(self.sink.title)
            if self.src and self.dst:
                break
            self.sink.pump(0.1)
        assert self.src and self.dst, "the compositor did not map both windows"
        if overlaps(self.src, self.dst):
            pytest.skip("this compositor stacks the two windows on top of each other")

    def press_on_app(self):
        """Puts the pointer on the app's window, waits until the app has heard it, and presses."""
        self.app.forget()
        x, y = center(self.src)
        # A move to where the pointer already is produces no motion event (an earlier test may have
        # left it right here): come from a few pixels away.
        self.dev.move(x + 6, y + 6)
        self.dev.move(x, y)
        assert self.app.wait(lambda e: e["ev"] == "move", 10) is not None, "the pointer never reached the app"
        self.dev.press()
        self.pressed = True
        assert self.app.wait(lambda e: e["ev"] == "down", 10) is not None, "the app never heard the press"

    def carry_to(self, rect, steps=8):
        """Moves the pointer from the app's window, in small steps, to the middle of `rect`."""
        fx, fy = center(self.src)
        tx, ty = center(rect)
        for i in range(1, steps + 1):
            self.dev.move(fx + (tx - fx) * i / steps, fy + (ty - fy) * i / steps)
            self.sink.pump(0.05)
        return tx, ty

    def release(self):
        if self.pressed:
            self.pressed = False
            self.dev.release()


def run_drag(app, fn, accept=TEXT, prefer="copy", prefetch=False):
    """Runs `fn(drag)` with a fresh sink window that accepts `accept` (`None`: refuses)."""
    try:
        dev = live_compositor.input_device()
    except RuntimeError as error:
        pytest.skip(str(error))
    with dev:
        with wl_drag_target.DragTarget("dnd-sink", accept=accept, prefer=prefer, prefetch=prefetch) as sink:
            drag = Drag(app, dev, sink)
            drag.locate()
            try:
                fn(drag)
            finally:
                # A drag left open would keep the button down for the next test.
                drag.release()
                sink.pump(0.3)


def describe(app, sink):
    return f"{app.describe()}; {sink.describe()}"


def started_ok(app, d, timeout=10):
    start = app.wait(lambda e: e["ev"] == "start", timeout)
    assert start is not None, "start_drag never answered: " + describe(app, d.sink)
    return start["ok"]


def test_a_drag_out_delivers_the_bytes_at_the_drop_and_ends_with_copy(app):
    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, "the compositor refused the drag: " + describe(app, d.sink)
        # The press was taken by the drag, as a window move takes one: the pressed node hears
        # `pointer_cancel` and never a `pointer_up` for it.
        assert app.wait(lambda e: e["ev"] == "cancel", 10) is not None, describe(app, d.sink)
        d.carry_to(d.dst)
        assert d.sink.pump_until(lambda: d.sink.entered(), 15), "the sink never heard enter: " + describe(app, d.sink)
        offered = set(d.sink.entered()[0][1])
        assert offered == {TEXT, URIS}, d.sink.describe()
        # The sink accepted: the compositor tells the source the action (copy).
        assert d.sink.pump_until(lambda: ("action", 1) in d.sink.events, 10), d.sink.describe()
        # Nothing has been asked for: the bytes only leave with the drop.
        assert not d.sink.received(), "bytes were requested before the drop: " + d.sink.describe()
        d.release()
        assert d.sink.pump_until(lambda: "finished" in d.sink.kinds(), 20), describe(app, d.sink)
        assert d.sink.received() == [("received", TEXT, BYTES)], d.sink.describe()
        end = app.wait(lambda e: e["ev"] == "drag_end", 15)
        assert end is not None, "the app never heard drag_end: " + describe(app, d.sink)
        assert end["action"] == "copy", end
        assert not app.events(lambda e: e["ev"] == "up"), "the drag's release reached a pointer_up listener"
        # Exactly one `drag_end` for the drag (sway sends `cancelled` after `dnd_finished`).
        assert app.quiet(lambda e: e["ev"] == "drag_end", 1.0), app.describe()

    run_drag(app, drag)


def test_a_target_that_reads_while_hovering_gets_nothing_and_the_drag_ends_none(app):
    app.send("actions copy,move")

    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, describe(app, d.sink)
        d.carry_to(d.dst)
        prefetched = lambda: [e for e in d.sink.events if e[0] == "prefetched"]  # noqa: E731
        assert d.sink.pump_until(prefetched, 15), "the sink never read at hover: " + describe(app, d.sink)
        assert prefetched() == [("prefetched", TEXT, b"")], "bytes left before the drop: " + d.sink.describe()
        assert d.sink.pump_until(lambda: ("action", 1) in d.sink.events, 10), d.sink.describe()
        d.release()
        assert d.sink.pump_until(lambda: "finished" in d.sink.kinds(), 20), describe(app, d.sink)
        # The drop itself is served in full ...
        assert d.sink.received() == [("received", TEXT, BYTES)], d.sink.describe()
        # ... but a target that was refused once must not make the app delete anything.
        end = app.wait(lambda e: e["ev"] == "drag_end", 15)
        assert end is not None and end["action"] == "none", (end, describe(app, d.sink))

    run_drag(app, drag, prefetch=True)


def test_a_move_drop_reports_move_and_the_app_does_the_deleting(app):
    app.send("actions copy,move")

    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, describe(app, d.sink)
        d.carry_to(d.dst)
        assert d.sink.pump_until(lambda: ("action", 2) in d.sink.events, 15), describe(app, d.sink)
        d.release()
        assert d.sink.pump_until(lambda: "finished" in d.sink.kinds(), 20), describe(app, d.sink)
        end = app.wait(lambda e: e["ev"] == "drag_end", 15)
        assert end is not None and end["action"] == "move", (end, describe(app, d.sink))

    run_drag(app, drag, prefer="move")


def test_a_drag_with_an_icon_completes(app):
    app.send("image 16 16")

    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, describe(app, d.sink)
        d.carry_to(d.dst)
        assert d.sink.pump_until(lambda: ("action", 1) in d.sink.events, 15), describe(app, d.sink)
        d.release()
        assert d.sink.pump_until(lambda: "finished" in d.sink.kinds(), 20), describe(app, d.sink)
        end = app.wait(lambda e: e["ev"] == "drag_end", 15)
        assert end is not None and end["action"] == "copy", (end, describe(app, d.sink))
        assert app.process.poll() is None, "the app died during a drag with an icon (a protocol error?)"

    run_drag(app, drag)


def test_a_drop_the_target_refuses_ends_none_and_nothing_is_read(app):
    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, describe(app, d.sink)
        d.carry_to(d.dst)
        assert d.sink.pump_until(lambda: d.sink.entered(), 15), describe(app, d.sink)
        d.release()
        end = app.wait(lambda e: e["ev"] == "drag_end", 20)
        assert end is not None, "the app never heard drag_end: " + describe(app, d.sink)
        assert end["action"] == "none", end
        assert not d.sink.received(), "a refusing target was sent bytes: " + d.sink.describe()

    run_drag(app, drag, accept=None)


def test_releasing_over_the_apps_own_window_ends_none(app):
    # The app's window is a target too, but it never answers a drag: nothing is accepted, nothing is
    # sent, and the compositor cancels the drag.
    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, describe(app, d.sink)
        x, y = center(d.src)
        d.dev.move(x + 10, y + 10)
        d.sink.pump(0.2)
        d.release()
        end = app.wait(lambda e: e["ev"] == "drag_end", 20)
        assert end is not None and end["action"] == "none", (end, describe(app, d.sink))
        assert not d.sink.received()

    run_drag(app, drag)


def test_start_drag_outside_a_handler_is_refused(app):
    app.send("late")
    late = app.wait(lambda e: e["ev"] == "late", 10)
    assert late is not None and late["ok"] is False, late
    assert app.quiet(lambda e: e["ev"] == "drag_end", 1.0), "a refused drag must not report drag_end"


def test_a_type_outside_the_allowlist_is_refused(app):
    app.send("mode bad")

    def drag(d):
        d.press_on_app()
        start = app.wait(lambda e: e["ev"] == "start", 10)
        assert start is not None and start["ok"] is False, start
        assert app.quiet(lambda e: e["ev"] == "drag_end", 1.0), "a refused drag must not report drag_end"
        assert not d.sink.entered(), "something was dragged: " + d.sink.describe()

    run_drag(app, drag)


def test_a_second_drag_while_one_runs_is_refused(app):
    app.send("mode twice")

    def drag(d):
        d.press_on_app()
        assert started_ok(app, d) is True, describe(app, d.sink)
        again = app.wait(lambda e: e["ev"] == "again", 10)
        assert again is not None and again["ok"] is False, again

    run_drag(app, drag)
