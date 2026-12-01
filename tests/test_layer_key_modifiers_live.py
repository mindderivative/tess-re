"""A key event on a layer surface carries the modifiers held (private sway and KWin).

The layer backend keeps an xkb state but used to send no `ModifiersChanged`, so every key event of a `LayerWindow`
said shift, ctrl, alt and meta were up (tess-shell's chords: Shift+F6, Ctrl+Alt+Shift+F11, Alt+arrows never matched).
"""

import json
import queue
import subprocess
import sys
import textwrap
import threading
import time

import live_compositor
import pytest
import tess_re

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux") or not tess_re.supports("layer_shell"),
    reason="needs a compositor with the layer-shell protocol",
)

CHILD = textwrap.dedent(
    """
    import json
    from tess_re import App, LayerWindow

    def say(kind, **kw):
        print(json.dumps({"kind": kind, **kw}), flush=True)

    app = App()
    bar = LayerWindow("key-mods-bar", layer="overlay", anchor=("top", "left"), size=(300, 40), keyboard="exclusive")
    bar.root.set(fill=(30, 30, 200, 255))
    box = bar.create("box", width=300, height=40, position="absolute", x=0, y=0, focusable=True,
                     fill=(30, 30, 200, 255))
    bar.root.add_child(box)
    box.on("key_down", lambda e: say("key", key=e.key, shift=e.shift, ctrl=e.ctrl, alt=e.alt, meta=e.meta))
    bar.on("configure", lambda e: (say("configured"), box.focus()))
    app.add_window(bar)
    handle = app.thread_handle()
    bar.after(40000, handle.stop)
    app.run()
    """
)


class Child:
    def __init__(self):
        self.process = subprocess.Popen([sys.executable, "-c", CHILD], stdout=subprocess.PIPE, text=True)
        self.events = queue.Queue()
        self.seen = []
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            self.events.put(json.loads(line))

    def wait_for(self, kind, timeout=15):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                event = self.events.get(timeout=0.1)
            except queue.Empty:
                continue
            self.seen.append(event)
            if event["kind"] == kind:
                return event
        raise AssertionError(f"no {kind!r} within {timeout} s; saw {self.seen}")

    def stop(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()


@pytest.fixture
def child():
    app = Child()
    yield app
    app.stop()


@pytest.fixture
def keyboard(compositor):
    try:
        device = live_compositor.input_device()
    except RuntimeError as error:
        pytest.skip(str(error))
    with device:
        yield device


def last_key(app, name, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        event = app.wait_for("key", timeout=timeout)
        if event["key"] == name:
            return event
    raise AssertionError(app.seen)


@pytest.mark.parametrize(
    "chord, flags",
    [
        (("Escape",), (False, False, False)),
        (("Shift", "Escape"), (True, False, False)),
        (("Ctrl", "Escape"), (False, True, False)),
        (("Ctrl", "Shift", "Escape"), (True, True, False)),
        (("Alt", "Escape"), (False, False, True)),
    ],
)
def test_a_layer_surface_key_event_carries_the_held_modifiers(child, keyboard, chord, flags):
    child.wait_for("configured")
    time.sleep(1.0)
    keyboard.chord(*chord)
    event = last_key(child, "escape")
    assert (event["shift"], event["ctrl"], event["alt"]) == flags, (chord, event, child.seen)
    # And released again: a plain key afterwards carries none. (Escape: Ctrl+a is a shortcut, not a key event.)
    keyboard.chord("Escape")
    event = last_key(child, "escape")
    assert (event["shift"], event["ctrl"], event["alt"]) == (False, False, False), child.seen
