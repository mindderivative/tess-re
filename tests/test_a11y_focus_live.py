"""A screen reader is told when keyboard focus moves between the nodes of an ordinary `Window`, read over a private
AT-SPI bus (`atspi_env`).

Found by the real-KWin Orca run (`tests/kwin_orca_ci.py`): tre moved its own focus on every Tab and the frame was the
active window, but no `object:state-changed:focused` for any node ever reached the bus, because the accessibility
update followed a drawn frame and that compositor sent no frame callback. These tests watch the bus for
`StateChanged(focused)` on the node that gained the focus, whether the focus is moved by the app or by the real
Tab key.

Needs a Wayland compositor (run it with `tools/sway_live.sh`), `dbus-daemon`, `busctl`, `at-spi2-registryd` and
`dbus-fast`; skips without them, except with `TESS_RE_CI=1` (the live-sway CI job), where they fail. The key test
also needs `wtype` and skips without it.
"""

import json
import os
import shutil
import subprocess
import sys
import time

import pytest

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux") or not os.environ.get("TESS_RE_PRIVATE_COMPOSITOR"),
    reason="needs a private compositor: tools/sway_live.sh -- pytest ...",
)

CHILD = """
import json, os, threading, time
from tess_re import App, Window
app = App()
w = Window(width=300, height=200, title="a11y-focus")
w.root.set(flex_direction="vertical", fill=(255, 255, 255, 255))
buttons = []
for label in ("First", "Second"):
    b = w.create("box", width=120, height=36, flex_shrink=0, fill=(103, 80, 164, 255), role="button", label=label,
                 focusable=True)
    w.root.add_child(b)
    buttons.append(b)
app.add_window(w)
handle = app.thread_handle()
MOVE = %r

def say(kind, **kw):
    print(json.dumps({"kind": kind, **kw}), flush=True)

def go():
    time.sleep(2.0)
    say("ready")
    if MOVE:
        time.sleep(6.0)  # the screen reader is connected and the window has the OS focus
        for b in buttons:
            handle.call_soon(b.focus)
            time.sleep(1.5)
        handle.call_soon(lambda: say("done", active=bool(w.get("active"))))
    time.sleep(25)
    os._exit(0)

threading.Thread(target=go, daemon=True).start()
app.run()
"""


@pytest.fixture
def screen_reader():
    sys.path.insert(0, os.path.dirname(__file__))
    import atspi_env

    if not atspi_env.available():
        message = "needs dbus-daemon, busctl, at-spi2-registryd and dbus-fast (pip install dbus-fast)"
        if os.environ.get("TESS_RE_CI") == "1":
            pytest.fail("TESS_RE_CI=1 and the live AT-SPI environment is missing: " + message)
        pytest.skip(message)
    env = atspi_env.AtspiEnvironment()
    yield env
    env.close()


def _events(child, until):
    while True:
        line = child.stdout.readline()
        assert line, "the child exited before it said %r" % until
        data = json.loads(line)
        if data["kind"] == until:
            return data


def _paths(env):
    """`{name: object path}` of the window's nodes as the bus lists them."""
    root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
    deadline = time.time() + 15
    while time.time() < deadline:
        for destination, path in env.children(*root):
            nodes = env.tree(destination, path)
            if any(node[2] == "Second" for node in nodes):
                return {name: p for _depth, _role, name, _d, p in nodes}
        time.sleep(0.5)
    pytest.fail("the window's tree was never published on the a11y bus")


def _focus_gained(log):
    return [path for kind, detail, path in log.signals() if kind == "focused" and detail == 1]


def test_a_node_the_app_focuses_is_announced_to_a_screen_reader_as_focused(screen_reader):
    log = screen_reader.monitor("StateChanged")
    child = subprocess.Popen(
        [sys.executable, "-c", CHILD % True], env=screen_reader.env(), stdout=subprocess.PIPE, text=True,
    )
    try:
        _events(child, "ready")
        screen_reader.enable()
        done = _events(child, "done")
        assert done["active"], "the compositor never gave the window the focus, so a reader is told of no focus"
        paths = _paths(screen_reader)
        gained = _focus_gained(log)
    finally:
        child.kill()
    assert paths["First"] in gained, (paths, gained)
    assert paths["Second"] in gained, (paths, gained)
    assert gained.index(paths["First"]) < gained.index(paths["Second"]), gained


def test_the_real_tab_key_announces_each_node_that_gains_focus(screen_reader):
    if not shutil.which("wtype"):
        pytest.skip("needs wtype: a virtual keyboard to press Tab with")
    log = screen_reader.monitor("StateChanged")
    child = subprocess.Popen(
        [sys.executable, "-c", CHILD % False], env=screen_reader.env(), stdout=subprocess.PIPE, text=True,
    )
    try:
        _events(child, "ready")
        screen_reader.enable()
        time.sleep(4.0)
        for _ in range(2):
            subprocess.run(["wtype", "-k", "Tab"], check=True, timeout=10)
            time.sleep(1.5)
        paths = _paths(screen_reader)
        gained = _focus_gained(log)
    finally:
        child.kill()
    assert paths["First"] in gained and paths["Second"] in gained, (paths, gained)
    assert gained.index(paths["First"]) < gained.index(paths["Second"]), gained
