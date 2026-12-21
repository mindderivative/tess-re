"""The session lock's Python API without a compositor: `LockWindow`, `App.lock_session`'s refusals, the
errors, and the clipboard that a lock window refuses. What a compositor does with a lock is in
`test_session_lock_live.py`.

A lock window is built and driven headless like a `LayerWindow` (`simulate`, `advance`, `snapshot`).
`lock_session` is refused before it sends anything, so every refusal is testable here; the recovery
schedule and the state names are pure functions tested in `crates/engine-py/src/lock_api.rs`.
"""

import sys

import pytest

import tess_re
from tess_re import (
    App,
    LockError,
    LockStateError,
    LockWindow,
    PopupWindow,
    SessionLock,
    UnlockUnconfirmed,
    UnsupportedPlatform,
    Window,
)

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux"), reason="the session lock is a Linux (Wayland) feature"
)


@pytest.fixture(autouse=True)
def headless(monkeypatch):
    """No display: a lock window can be built, and no lock can be asked for."""
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    monkeypatch.delenv("DISPLAY", raising=False)


def output_of(app, **fields):
    """An `Output` as the compositor would report one, through the app's own simulated event."""
    seen = []
    app.on("output_added", lambda output: seen.append(output))
    app.simulate("output_added", **fields)
    app.off("output_added")
    return seen[0]


# -- LockWindow ---------------------------------------------------------------------------------------


def test_a_lock_window_is_a_window_driven_headless():
    w = LockWindow()
    assert isinstance(w, Window)
    w.root.set(fill=(255, 0, 0, 255))
    button = w.create("box", width=60, height=24, fill=(1, 2, 3, 255), x=10, y=4, position="absolute")
    w.root.add_child(button)
    clicks = []
    button.on("click", lambda e: clicks.append(1))
    w.advance(16)
    w.simulate("click", node=button)
    assert clicks == [1]
    pixels, width, height = w.snapshot()
    assert (width, height) == (1920, 1080)
    assert len(pixels) == width * height * 4
    assert tuple(pixels[:4]) == (255, 0, 0, 255)  # the root has no padding: the corner is its fill


def test_a_lock_window_for_an_output_takes_its_name_and_size():
    app = App()
    output = output_of(app, name="DP-2", width=800, height=600)
    w = LockWindow(output)
    assert w.get("output") == "DP-2"
    w.advance(16)
    assert w.snapshot()[1:] == (800, 600)
    assert LockWindow("HDMI-A-1").get("output") == "HDMI-A-1"
    assert LockWindow().get("output") is None


def test_the_output_must_be_an_output_a_name_or_none():
    with pytest.raises(ValueError, match="output"):
        LockWindow(3)


@pytest.mark.parametrize(
    "settings",
    [
        {"anchor": ("top",)},
        {"layer": "overlay"},
        {"size": (100, 100)},
        {"margin": 4},
        {"exclusive_zone": 10},
        {"keyboard": "exclusive"},
        {"input_region": []},
        {"click_through": True},
        {"transparent": True},
        {"x": 10},
        {"title": "locked"},
        {"namespace": "x"},
        {"output": "DP-1"},
    ],
)
def test_keys_a_lock_surface_has_no_use_for_raise_and_change_nothing(settings):
    w = LockWindow("DP-1")
    with pytest.raises(ValueError, match="LockWindow"):
        w.set(**settings)
    assert w.get("output") == "DP-1"


def test_the_keys_a_window_shares_still_work():
    w = LockWindow()
    w.set(partial_redraw=False)
    assert w.get("partial_redraw") is False


@pytest.mark.parametrize("keyword", ["anchor", "layer", "namespace", "keyboard", "margin"])
def test_the_constructor_takes_no_placement(keyword):
    with pytest.raises(TypeError):
        LockWindow(**{keyword: "top"})


def test_a_lock_window_is_not_closed_by_the_app():
    with pytest.raises(LockStateError, match="cannot be closed"):
        LockWindow().close()


def test_a_lock_window_cannot_be_a_popup_parent():
    with pytest.raises(ValueError, match="LockWindow cannot have popups"):
        PopupWindow(LockWindow(), size=(100, 60), anchor_rect=(0, 0, 10, 10))


def test_a_lock_window_refuses_the_clipboard():
    w = LockWindow()
    assert w.write_clipboard("secret") is False
    assert w.read_clipboard() is None


def seeded_clipboard():
    """An ordinary window that put text on the OS clipboard, or a skip where none is reachable."""
    ordinary = Window(width=100, height=100)
    if not ordinary.write_clipboard("XY") or ordinary.read_clipboard() != "XY":
        pytest.skip("no OS clipboard service reachable in this environment")
    return ordinary


def field_of(window, text):
    node = window.create("text_input", width=200, height=60, text=text, multiline=True, caret_visible=False)
    window.root.add_child(node)
    node.focus()
    return node


def test_the_clipboard_shortcuts_do_nothing_in_a_lock_window():
    ordinary = seeded_clipboard()
    w = LockWindow()
    node = field_of(w, "hello")
    node.set(selection=(0, 5))
    w.simulate("key_down", key="c", ctrl=True)
    w.simulate("key_down", key="x", ctrl=True)
    w.simulate("key_down", key="v", ctrl=True)
    assert node.get("text") == "hello"  # no cut, no paste
    assert ordinary.read_clipboard() == "XY"  # no copy


def test_an_ordinary_window_does_paste_so_the_test_above_proves_something():
    ordinary = seeded_clipboard()
    node = field_of(ordinary, "hello")
    node.set(selection=(0, 1))
    ordinary.simulate("key_down", key="v", ctrl=True)
    assert node.get("text") == "XYello"


# -- App.lock_session, refused before anything is sent ---------------------------------------------------


def make_window(output):
    return LockWindow(output)


def test_lock_session_off_wayland_raises_unsupported_platform_and_leaves_nothing_behind():
    app = App()
    with pytest.raises(UnsupportedPlatform):
        app.lock_session(make_window)
    # Nothing was recorded: asking again is refused for the same reason, not as "already asked".
    with pytest.raises(UnsupportedPlatform):
        app.lock_session(make_window)
    assert tess_re.lock_exit_status() is None  # no lock was ever requested in this process


def test_lock_session_refuses_an_app_that_has_windows():
    app = App()
    app.add_window(Window(width=100, height=100))
    with pytest.raises(LockError, match="windows"):
        app.lock_session(make_window)


def test_the_factory_must_be_callable():
    with pytest.raises(TypeError, match="make_window"):
        App().lock_session("not a function")


def test_a_lock_window_is_made_by_the_factory_and_never_added():
    app = App()
    with pytest.raises(LockError, match="make_window"):
        app.add_window(LockWindow())


def test_supports_session_lock_is_false_without_a_wayland_session():
    assert tess_re.supports("session_lock") is False
    assert tess_re.supports("session_lock", refresh=True) is False
    assert tess_re.supports("no_such_feature") is False


# -- the errors and the exit helpers ----------------------------------------------------------------------


def test_the_error_types_are_runtime_errors_a_locker_can_tell_apart():
    for error in (LockError, LockStateError, UnlockUnconfirmed, UnsupportedPlatform):
        assert issubclass(error, RuntimeError)
    assert issubclass(LockStateError, LockError)
    assert issubclass(UnlockUnconfirmed, LockError)
    # A platform without the protocol is not a lock error: a locker exits 64 for either, but a
    # caller may want to tell "cannot lock here" from "refused".
    assert not issubclass(UnsupportedPlatform, LockError)


def test_a_session_lock_is_made_by_lock_session_only():
    with pytest.raises(TypeError):
        SessionLock()


def test_lock_exit_status_is_none_while_no_lock_was_requested():
    assert tess_re.lock_exit_status() is None


def _run_template(*args, **env):
    """examples/tess_lock.py as a child with the guard variables removed, plus `env`."""
    import os
    import subprocess
    from pathlib import Path

    script = Path(__file__).resolve().parents[1] / "examples" / "tess_lock.py"
    clean = {k: v for k, v in os.environ.items() if not k.startswith("TESS_RE_PRIVATE") and not k.startswith("TESS_LOCK_")}
    return subprocess.run(
        [sys.executable, str(script), *args], env={**clean, **env}, capture_output=True, text=True, timeout=60
    )


def test_the_locker_template_refuses_a_session_that_may_be_real():
    # No compositor is involved: the template refuses before it asks the platform anything, so no
    # lock request can have been sent. The message is the guard's own, not "no session_lock support".
    done = _run_template("--lock")
    assert done.returncode == 64, (done.returncode, done.stdout, done.stderr)
    assert "refusing to lock a session that may be real" in done.stderr, done.stderr
    assert "locked" not in done.stdout.split(), done.stdout


def test_the_locker_template_without_lock_only_builds_the_window():
    done = _run_template()
    assert done.returncode == 0, (done.returncode, done.stdout, done.stderr)
    assert "built the lock window headless" in done.stdout
