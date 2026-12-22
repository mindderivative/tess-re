"""`Toplevel.capture` against a real compositor (TRE-4 PR 4): the capture session of the host thread.

A "watcher" process (`App(allow_window_capture=True)`) captures the window of a second process that
paints a known color, and prints what it gets as JSON lines. Neither has `DISPLAY`. The compositor is
the private one of the `compositor` fixture.

**This test skips on a compositor without the protocols, and says why.** Window capture needs
`ext_foreign_toplevel_list_v1` and `ext_image_copy_capture_v1` with its toplevel source: sway 1.10 and
later (wlroots 0.18). The CI image (`localhost/tess-ci:24.04`, Ubuntu 24.04) has sway 1.9, so there this
test is skipped, never passed: **the full-protocol path (the list on the host thread, and capture) is
unproven in CI until that image has sway 1.10 or later.** The skip reason is printed by `pytest -rs`.

Unverified before it first runs on a new enough sway: that its headless backend composites the window so
that a frame holds the painted color. The test asserts it (a frame of mostly the color), so a failure
there is a finding, not a flake.
"""

import re
import shutil
import subprocess
import sys
import uuid

import pytest

from test_toplevels_live import WINDOW, Reader, spawn, stop

pytestmark = pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Wayland, Linux only")

# The color the shared WINDOW child of test_toplevels_live paints.
FILL = (20, 40, 60)
MIN_SWAY = (1, 10)

WATCHER = r"""
import json, sys, threading
import tess_re
from tess_re import App

title = sys.argv[1]
fill = tuple(int(v) for v in sys.argv[2].split(","))

def say(**fields):
    print(json.dumps(fields), flush=True)

def near(a, b):
    return all(abs(x - y) <= 6 for x, y in zip(a, b))

app = App(allow_window_capture=True)
say(event="start", list=tess_re.supports("toplevel_list", refresh=True),
    capture=tess_re.supports("window_capture", refresh=True))
if not tess_re.supports("window_capture"):
    raise SystemExit(0)

captures = {}

def on_open(t):
    if t.title != title or t.title in captures:
        return
    def on_frame(frame):
        data = frame.rgba
        pixels = len(data) // 4
        matching = sum(1 for i in range(0, len(data), 4) if near(data[i:i + 3], fill))
        say(event="frame", width=frame.width, height=frame.height, length=len(data),
            expected=frame.width * frame.height * 4, fraction=matching / max(pixels, 1))
    def on_error(reason):
        say(event="error", reason=reason)
    captures[t.title] = t.capture(on_frame=on_frame, on_error=on_error, max_fps=10.0)
    say(event="capturing", listed=len(app.captures))

watch = app.toplevels(on_open=on_open, on_close=lambda t: say(event="close", title=t.title))
say(event="watching")
handle = app.thread_handle()

def commands():
    for line in sys.stdin:
        if line.strip() == "stop":
            break
    handle.stop()

threading.Thread(target=commands, daemon=True).start()
app.run(keep_alive=True)
"""


def sway_version():
    """(major, minor) of the sway on PATH, or None if it cannot be read."""
    sway = shutil.which("sway")
    if not sway:
        return None
    try:
        out = subprocess.run([sway, "--version"], capture_output=True, text=True, timeout=10).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    found = re.search(r"(\d+)\.(\d+)", out)
    return (int(found.group(1)), int(found.group(2))) if found else None


def test_a_window_is_captured_on_a_private_sway(compositor):
    if compositor == "sway":
        version = sway_version()
        if version is not None and version < MIN_SWAY:
            pytest.skip(
                f"window capture needs sway {MIN_SWAY[0]}.{MIN_SWAY[1]} or later "
                f"(ext_foreign_toplevel_list_v1, ext_image_copy_capture_v1); this sway is "
                f"{version[0]}.{version[1]}: the full-protocol path is not exercised here"
            )
    title = f"tre-capture-{uuid.uuid4().hex[:12]}"
    watcher = spawn(WATCHER, title, ",".join(map(str, FILL)), stdin=True)
    window = None
    try:
        reader = Reader(watcher)
        start = reader.until(lambda line: line["event"] == "start")
        assert start is not None, "the watcher process printed nothing"
        if not start["capture"]:
            pytest.skip(
                f"this {compositor} lacks the window-capture protocols "
                f"(window list: {start['list']}; ext_image_copy_capture_v1 with a toplevel source: "
                "missing or the list is): the full-protocol path is not exercised here"
            )
        assert reader.until(lambda line: line["event"] == "watching") is not None
        window = spawn(WINDOW, title)
        capturing = reader.until(lambda line: line["event"] == "capturing")
        assert capturing is not None, "the window never appeared in the list"
        assert capturing["listed"] == 1, "App.captures did not list the open capture"
        frame = reader.until(lambda line: line["event"] == "frame", timeout=30.0)
        assert frame is not None, "no frame arrived"
        assert frame["width"] > 0 and frame["height"] > 0
        assert frame["length"] == frame["expected"], "rgba is not width * height * 4 bytes"
        assert frame["fraction"] >= 0.5, (
            f"the frame is not the window's color (fraction {frame['fraction']:.2f}): "
            "the headless backend may not composite the window; see the module docstring"
        )
        window.terminate()
        window.wait(timeout=20)
        stopped = reader.until(lambda line: line["event"] == "error", timeout=20.0)
        assert stopped is not None and stopped["reason"] == "stopped", stopped
    finally:
        if window is not None and window.poll() is None:
            window.kill()
            window.wait()
        stop(watcher)
