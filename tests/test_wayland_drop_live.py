"""New: a drop from another Wayland client reaches a tre window (the Wayland drop target).

`winit` never bound the compositor's data device, so before this nothing dropped on a Wayland window
arrived: `file_drop` never fired. In a private sway (`tools/sway_live.sh`) two clients meet:

* the **app**: a tess_re window `dnd-target` that prints one JSON line per `drag_enter`, `drag_over`,
  `drag_leave`, `drop` and `file_drop` (its `drag_over` accepts `text/plain;charset=utf-8` unless told
  not to; a `file_drop` listener is registered and no `accept` is ever called for files), and
* the **source** (`tests/wl_drag_source.py`, pywayland): a toplevel `dnd-source` whose button press
  gives the serial for `wl_data_device.start_drag`, offering the types the test chooses.

The compositor's own virtual pointer (`live_compositor.input_device()`, no uinput) presses on the
source window, carries the drag over the app's window and releases. What the source heard is asserted
as well: that no byte was requested before the drop, that the app's answer reached the compositor (the
source's `target` event), which types were asked for at the drop, and that `finished` or `cancelled`
came. Two windows must not overlap; a compositor that stacks them on top of each other (KWin's default
cascade) skips with that reason.
"""

import os
import subprocess
import sys
import time

import live_compositor
import pytest
import wl_data_control
import wl_drag_source

pytestmark = [
    pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Wayland is Linux only"),
    pytest.mark.skipif(not wl_drag_source.available(), reason="needs pywayland (and its bundled protocols)"),
    pytest.mark.usefixtures("compositor"),
]

TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"
CUSTOM = "application/x-tre-test"

APP = r"""
import json, sys, threading
from tess_re import App, Window

TEXT = "text/plain;charset=utf-8"
app = App()
window = Window(width=400, height=300, title="dnd-target")
window.root.set(padding=0, gap=0, fill=(30, 90, 160, 255))
app.add_window(window)
handle = app.thread_handle()
state = {"accept": True}


def out(obj):
    print(json.dumps(obj), flush=True)


def where(e):
    return {"x": e.window_x, "y": e.window_y}


root = window.root
root.on("drag_enter", lambda e: out({"ev": "enter", "mimes": e.mimes, "actions": e.actions, **where(e)}))


def over(e):
    out({"ev": "over", **where(e)})
    if state["accept"] and TEXT in e.mimes:
        e.accept(TEXT, "copy")


def drop(e):
    data = {}
    for mime in e.mimes:
        value = e.read(mime, 0)
        data[mime] = None if value is None else value.hex()
    out({"ev": "drop", "mimes": e.mimes, "data": data, **where(e)})


root.on("drag_over", over)
root.on("drag_leave", lambda e: out({"ev": "leave"}))
root.on("drop", drop)
window.on("file_drop", lambda e: out({"ev": "file_drop", "paths": e.paths}))


def reader():
    for line in sys.stdin:
        word = line.split()
        if word[0] == "accept":
            handle.call_soon(lambda v=word[1] == "1": state.update(accept=v))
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

    def accept(self, value):
        self.process.stdin.write(f"accept {int(value)}\n")
        self.process.stdin.flush()

    def forget(self):
        """Drops the events heard so far (the motion of an earlier step)."""
        self.wait(lambda e: False, 0.2)
        self.pending.clear()

    def close(self):
        try:
            self.process.stdin.write("stop\n")
            self.process.stdin.flush()
            self.process.wait(timeout=10)
        except Exception:
            self.process.kill()


@pytest.fixture
def app(compositor):
    """A fresh window per test (a drag leaves state in the compositor: the next one starts clean)."""
    started = App()
    deadline = time.monotonic() + 60
    while live_compositor.toplevel("dnd-target") is None:
        assert time.monotonic() < deadline, "the compositor never mapped the dnd-target window"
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
    """One drag, step by step: the source window, the pointer on it, the press, the carry."""

    def __init__(self, app, dev, source):
        self.app, self.dev, self.source = app, dev, source
        self.src = None
        self.dst = None
        self.pressed = False

    def locate(self):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            self.src = live_compositor.toplevel(self.source.title)
            self.dst = live_compositor.toplevel("dnd-target")
            if self.src and self.dst:
                break
            self.source.pump(0.1)
        assert self.src and self.dst, "the compositor did not map both windows"
        if overlaps(self.src, self.dst):
            pytest.skip("this compositor stacks the two windows on top of each other")

    def press_on_source(self):
        x, y = center(self.src)
        self.dev.move(x, y)
        assert self.source.pump_until(lambda: self.source.pointer_inside, 10), "the pointer never entered the source"
        self.dev.press()
        self.pressed = True
        assert self.source.pump_until(lambda: self.source.serial is not None, 10), "no button serial reached the source"

    def carry_to(self, rect, steps=8):
        """Moves the pointer from where it is, in small steps, to the middle of `rect`."""
        fx, fy = center(self.src)
        tx, ty = center(rect)
        for i in range(1, steps + 1):
            self.dev.move(fx + (tx - fx) * i / steps, fy + (ty - fy) * i / steps)
            self.source.pump(0.05)
        return tx, ty

    def release(self):
        if self.pressed:
            self.pressed = False
            self.dev.release()


def run_drag(app, offers, actions=("copy",), fn=None):
    """Starts a drag offering `offers` from a fresh source window and runs `fn(drag)`; the source is
    closed afterwards."""
    try:
        dev = live_compositor.input_device()
    except RuntimeError as error:
        pytest.skip(str(error))
    with dev:
        with wl_drag_source.DragSource("dnd-source") as source:
            drag = Drag(app, dev, source)
            drag.locate()
            drag.press_on_source()
            source.start_drag(offers, actions)
            try:
                fn(drag)
            finally:
                # A drag left open would keep the button down for the next test.
                drag.release()
                source.pump(0.3)


def describe(app, source):
    return f"{app.describe()}; {source.describe()}"


def test_a_text_drop_arrives_with_position_and_bytes_read_only_at_the_drop(app):
    app.accept(True)
    app.forget()
    offers = {TEXT: b"hello drop", CUSTOM: b"secret"}

    def drag(d):
        x, y = d.carry_to(d.dst)
        enter = app.wait(lambda e: e["ev"] == "enter", 15)
        assert enter is not None, "the app never heard drag_enter: " + describe(app, d.source)
        assert set(enter["mimes"]) == {TEXT, CUSTOM} and enter["actions"] == ["copy"], enter
        # The enter comes where the pointer crossed the window's edge, on the way; the position
        # to check is the last `drag_over`, once the pointer has settled at the target.
        want = (x - d.dst["x"], y - d.dst["y"])
        settled = app.wait(
            lambda e: e["ev"] == "over" and abs(e["x"] - want[0]) <= 3 and abs(e["y"] - want[1]) <= 3, 10
        )
        assert settled is not None, ("no drag_over at the target", want, d.dst, app.events(lambda e: e["ev"] == "over"))
        # The app's answer reached the compositor: the source is told the type that was accepted.
        assert d.source.pump_until(lambda: d.source.heard("target", TEXT), 10), describe(app, d.source)
        assert d.source.pump_until(lambda: d.source.heard("action"), 5)
        assert ("action", 1) in d.source.log, d.source.describe()
        # And nothing was asked for yet: the bytes come with the drop.
        assert not d.source.heard("send"), "a byte was requested before the drop: " + d.source.describe()
        d.release()
        assert d.source.pump_until(lambda: d.source.heard("finished"), 20), describe(app, d.source)
        dropped = app.wait(lambda e: e["ev"] == "drop", 15)
        assert dropped is not None, "no drop event: " + describe(app, d.source)
        assert dropped["data"][TEXT] == b"hello drop".hex(), dropped
        assert dropped["data"][CUSTOM] is None, "an unaccepted app-specific type was read: " + d.source.describe()
        assert d.source.heard("send", TEXT) and not d.source.heard("send", CUSTOM), d.source.describe()
        # A successful drop ends with `dnd_finished`; the compositor may still send `cancelled` afterwards
        # when it tears the source down at the end of the drag (seen on the CI sway), so what must not
        # happen is a cancel BEFORE the finish.
        kinds = [e[0] for e in d.source.log]
        assert "cancelled" not in kinds[: kinds.index("finished")], d.source.describe()

    run_drag(app, offers, fn=drag)


def test_a_uri_list_drop_fires_file_drop_for_an_app_that_never_calls_accept(app):
    app.accept(False)  # drag_over answers nothing: only the engine's answer for a file listener remains
    app.forget()
    uris = b"# a comment\r\nfile:///tmp/tre%20dnd%20a.txt\r\nhttps://example.com/not-a-file\r\nfile:///tmp/tre-dnd-b\r\n"

    def drag(d):
        d.carry_to(d.dst)
        assert app.wait(lambda e: e["ev"] == "enter", 15) is not None, describe(app, d.source)
        assert d.source.pump_until(lambda: d.source.heard("target", URIS), 10), (
            "the engine did not accept text/uri-list for the file_drop listener: " + describe(app, d.source)
        )
        d.release()
        assert d.source.pump_until(lambda: d.source.heard("finished"), 20), describe(app, d.source)
        file_drop = app.wait(lambda e: e["ev"] == "file_drop", 15)
        assert file_drop is not None, "no file_drop: " + describe(app, d.source)
        assert file_drop["paths"] == ["/tmp/tre dnd a.txt", "/tmp/tre-dnd-b"], file_drop
        dropped = app.wait(lambda e: e["ev"] == "drop", 5)
        assert dropped is not None and dropped["data"][URIS] == uris.hex(), dropped

    run_drag(app, {URIS: uris}, fn=drag)
    app.accept(True)


def test_a_drag_the_app_does_not_accept_is_cancelled_and_nothing_is_read(app):
    app.accept(False)
    app.forget()

    def drag(d):
        d.carry_to(d.dst)
        assert app.wait(lambda e: e["ev"] == "enter", 15) is not None, describe(app, d.source)
        assert app.wait(lambda e: e["ev"] == "over", 5) is not None
        d.source.pump(0.5)
        assert not d.source.heard("target", TEXT), "the compositor was told a drag was accepted: " + d.source.describe()
        d.release()
        assert d.source.pump_until(lambda: d.source.heard("cancelled"), 15), describe(app, d.source)
        assert app.quiet(lambda e: e["ev"] == "drop", 1.0), "a refused drag was dropped: " + describe(app, d.source)
        assert not d.source.heard("send") and not d.source.heard("finished"), d.source.describe()

    run_drag(app, {TEXT: b"no thanks"}, fn=drag)
    app.accept(True)


def test_leaving_the_window_before_the_release_is_a_leave_and_a_cancel(app):
    app.accept(True)
    app.forget()

    def drag(d):
        d.carry_to(d.dst)
        assert app.wait(lambda e: e["ev"] == "enter", 15) is not None, describe(app, d.source)
        assert d.source.pump_until(lambda: d.source.heard("target", TEXT), 10), describe(app, d.source)
        # Back to the source window: the drag leaves the app's window.
        fx, fy = center(d.dst)
        tx, ty = center(d.src)
        for i in range(1, 9):
            d.dev.move(fx + (tx - fx) * i / 8, fy + (ty - fy) * i / 8)
            d.source.pump(0.05)
        assert app.wait(lambda e: e["ev"] == "leave", 10) is not None, "no drag_leave: " + describe(app, d.source)
        d.release()
        assert d.source.pump_until(lambda: d.source.heard("cancelled"), 15), describe(app, d.source)
        assert app.quiet(lambda e: e["ev"] == "drop", 1.0)
        assert not d.source.heard("send"), "bytes were requested for a drag that never dropped: " + d.source.describe()

    run_drag(app, {TEXT: b"changed my mind"}, fn=drag)


def test_a_hostile_offer_is_cut_down_or_ignored(app):
    app.accept(True)
    app.forget()
    # 100 names, one with a control character and one over 255 bytes, behind a usable one: the app sees
    # at most 64, all valid.
    names = {TEXT: b"ok", "x/ctl\x01": b"", "x/" + "a" * 300: b""}
    names.update({f"x/{i}": b"" for i in range(100)})

    def cut(d):
        d.carry_to(d.dst)
        enter = app.wait(lambda e: e["ev"] == "enter", 15)
        assert enter is not None, describe(app, d.source)
        mimes = enter["mimes"]
        assert mimes[0] == TEXT and len(mimes) == 64, mimes
        assert all(m.isascii() and m.isprintable() and len(m) <= 255 for m in mimes), mimes

    run_drag(app, names, fn=cut)
    app.forget()
    # Over 256 names: the whole offer is ignored, never accepted.
    flood = {TEXT: b"ok", **{f"x/{i}": b"" for i in range(300)}}

    def ignored(d):
        d.carry_to(d.dst)
        d.source.pump(1.0)
        assert app.quiet(lambda e: e["ev"] == "enter", 0.5), "an offer of 300 names reached the app"
        assert not d.source.heard("target", TEXT), d.source.describe()

    run_drag(app, flood, fn=ignored)
