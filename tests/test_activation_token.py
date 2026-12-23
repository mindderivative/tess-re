"""T-051: `request_activation_token` on a `Window` and a `LayerWindow`.

Without a window open there is nothing to ask, so the callback gets `None` on the next turn
(headless). Under a Wayland compositor that has `xdg_activation_v1` (a private sway has) a live
window gets a real token string. Whether a compositor then FOCUSES the launched app (KWin) is a
hand check: see docs/contributing.md.
"""

import ast
import os
import subprocess
import sys
import textwrap

import pytest

from tess_re import Window


def test_a_window_that_is_not_open_answers_none_on_the_next_turn():
    window = Window(width=100, height=100)
    got = []
    window.request_activation_token(got.append)
    assert got == [], "never inside the call"
    window.advance(10)
    assert got == [None]


def test_the_callback_must_be_callable():
    with pytest.raises(ValueError, match="callable"):
        Window().request_activation_token("not callable")  # type: ignore[arg-type]


LIVE = """
import os, threading, time
from tess_re import App, {kind}

app = App()
window = {make}
got = []

def answer(token):
    print("TOKEN", repr(token), flush=True)
    window.close()

def ask():
    window.request_activation_token(answer{extra})

app.add_window(window)
handle = app.thread_handle()
threading.Thread(
    target=lambda: (time.sleep(2.5), handle.call_soon(ask), time.sleep(10), print("TIMEOUT", flush=True), os._exit(1)),
    daemon=True,
).start()
app.run()
"""

LAYER = ("LayerWindow", 'LayerWindow("act-test", anchor=("top", "left", "right"), size=(0, 30), keyboard="none")', ', app_id="demo"')
TOPLEVEL = ("Window", "Window(width=200, height=100)", "")


def run_live(kind, make, extra):
    if not os.environ.get("WAYLAND_DISPLAY"):
        pytest.skip("needs a Wayland compositor (a private sway under tools/sway_live.sh)")
    script = textwrap.dedent(LIVE).format(kind=kind, make=make, extra=extra)
    done = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=60)
    lines = [line for line in done.stdout.splitlines() if line.startswith(("TOKEN", "TIMEOUT"))]
    assert lines, (done.stdout, done.stderr)
    return lines[-1]


@pytest.mark.parametrize("spec", [LAYER, TOPLEVEL], ids=["layer_window", "window"])
def test_a_live_window_gets_a_token_from_the_compositor(spec):
    line = run_live(*spec)
    assert line.startswith("TOKEN "), line
    value = line[len("TOKEN "):]
    if value == "None":
        pytest.skip("this compositor has no xdg_activation_v1")
    assert len(value) > 6, line


# ---- Window.export_handle / release_export_handle / activate (portal tails) ----------------------


def test_the_portal_calls_can_be_feature_detected():
    window = Window(width=100, height=100)
    for name in ("export_handle", "release_export_handle", "activate"):
        assert callable(getattr(window, name, None)), name


def test_a_window_that_is_not_open_has_no_handle_and_activates_nothing():
    window = Window(width=100, height=100)
    assert window.export_handle() is None
    assert window.release_export_handle() is False
    assert window.activate("some-token") is False
    assert window.activate("") is False


def test_a_layer_window_has_no_handle_and_activates_nothing():
    from tess_re import LayerWindow

    layer = LayerWindow("portal-test", anchor=("top", "left", "right"), size=(0, 30))
    assert layer.export_handle() is None
    assert layer.activate("some-token") is False


PORTAL = """
import os, threading, time
from tess_re import App, Window

app = App()
window = Window(width=200, height=100)

def ask():
    first = window.export_handle()
    print("HANDLE", repr(first), flush=True)
    print("SAME", window.export_handle() == first, flush=True)
    print("RELEASED", window.release_export_handle(), flush=True)
    print("AGAIN", window.export_handle() is None, flush=True)
    print("EMPTY", window.activate(""), flush=True)
    window.request_activation_token(done)

def done(token):
    print("ACTIVATE", None if token is None else window.activate(token), flush=True)
    window.close()

app.add_window(window)
handle = app.thread_handle()
threading.Thread(
    target=lambda: (time.sleep(2.5), handle.call_soon(ask), time.sleep(10), print("TIMEOUT", flush=True), os._exit(1)),
    daemon=True,
).start()
app.run()
"""


def test_a_live_window_exports_a_handle_and_activates_with_a_token():
    if not os.environ.get("WAYLAND_DISPLAY"):
        pytest.skip("needs a Wayland compositor (a private sway under tools/sway_live.sh)")
    done = subprocess.run(
        [sys.executable, "-c", textwrap.dedent(PORTAL)], capture_output=True, text=True, timeout=60
    )
    seen = dict(
        line.split(" ", 1)
        for line in done.stdout.splitlines()
        if line.startswith(("HANDLE", "SAME", "RELEASED", "AGAIN", "EMPTY", "ACTIVATE", "TIMEOUT"))
    )
    assert "TIMEOUT" not in seen and "ACTIVATE" in seen, (done.stdout, done.stderr)
    handle = ast.literal_eval(seen["HANDLE"])  # the repr of a str or None, from our own child
    if handle is None:
        pytest.skip("this compositor has no xdg_foreign")
    assert handle.startswith("wayland:") and len(handle) > len("wayland:"), handle
    assert all(c.isascii() and c.isprintable() and c != " " for c in handle)
    assert seen["SAME"] == "True", "the handle is kept between calls"
    assert seen["RELEASED"] == "True"
    assert seen["EMPTY"] == "False", "an empty token sends nothing"
    if seen["ACTIVATE"] == "None":
        pytest.skip("this compositor has no xdg_activation_v1")
    assert seen["ACTIVATE"] == "True"
