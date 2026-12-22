"""`Toplevel.capture`, `Capture` and `App.captures` (TRE-4, PR 4) with no compositor.

`App.simulate_toplevels` makes a watch nothing is asked about and `App.simulate("capture_frame", ...)`
moves a capture, so what the Python side does with a frame or an error (opt-in, handlers, scaling,
limits, the list of open captures) is checked here. The host thread under the real thing is checked by
`tests/test_toplevel_capture_live.py`, where the compositor has the protocols.
"""

import math

import pytest

import tess_re
from tess_re import App, UnsupportedPlatform


def window(app=None, **app_args):
    """(app, watch, toplevel) with one simulated window."""
    app = app or App(**app_args)
    watch = app.simulate_toplevels()
    app.simulate("toplevel_open", watch=watch, id="w1", title="Doc", app_id="viewer")
    return app, watch, watch.windows[0]


def test_capture_is_off_by_default_and_says_how_to_turn_it_on():
    app, _, toplevel = window()
    with pytest.raises(PermissionError, match="allow_window_capture=True"):
        toplevel.capture(on_frame=lambda f: None)
    assert app.captures == []
    app, _, toplevel = window(allow_window_capture=False)
    with pytest.raises(PermissionError):
        toplevel.capture(on_frame=lambda f: None)


def test_a_frame_reaches_the_handler_with_its_pixels_and_is_counted():
    app, _, toplevel = window(allow_window_capture=True)
    got = []
    cap = toplevel.capture(on_frame=lambda f: got.append((f.width, f.height, f.size, f.rgba)))
    pixels = bytes(range(2 * 3 * 4))
    app.simulate("capture_frame", capture=cap, width=2, height=3, rgba=pixels)
    assert got == [(2, 3, (2, 3), pixels)]
    assert isinstance(got[0][3], bytes)
    assert cap.frames == 1 and cap.dropped == 0 and not cap.closed
    assert cap.window is toplevel
    assert (cap.max_fps, cap.max_size, cap.cursor) == (5.0, None, False)


def test_the_default_frame_is_gray_and_a_handler_may_take_no_argument():
    app, _, toplevel = window(allow_window_capture=True)
    sizes = []
    cap = toplevel.capture(on_frame=lambda: sizes.append("frame"))
    app.simulate("capture_frame", capture=cap, width=1, height=1)
    assert sizes == ["frame"]
    seen = []
    cap2 = toplevel.capture(on_frame=lambda f: seen.append(f.rgba))
    app.simulate("capture_frame", capture=cap2, width=1, height=1)
    assert seen == [bytes([128, 128, 128, 128])]


def test_max_size_scales_a_frame_down_and_never_up():
    app, _, toplevel = window(allow_window_capture=True)
    sizes = []
    cap = toplevel.capture(on_frame=lambda f: sizes.append(f.size), max_size=(10, 10))
    assert cap.max_size == (10, 10)
    app.simulate("capture_frame", capture=cap, width=40, height=20)
    app.simulate("capture_frame", capture=cap, width=4, height=2)
    assert sizes == [(10, 5), (4, 2)]


def test_a_failed_frame_goes_to_on_error_and_the_capture_goes_on():
    app, _, toplevel = window(allow_window_capture=True)
    errors, frames = [], []
    cap = toplevel.capture(on_frame=frames.append, on_error=errors.append)
    app.simulate("capture_failed", capture=cap)
    app.simulate("capture_frame", capture=cap, width=1, height=1)
    assert errors == ["failed"] and len(frames) == 1 and not cap.closed


@pytest.mark.parametrize(
    ("fields", "name"), [({}, "stopped"), ({"reason": "stopped"}, "stopped"), ({"reason": "unsupported"}, "unsupported")]
)
def test_a_stopped_session_ends_the_capture_and_says_why(fields, name):
    app, _, toplevel = window(allow_window_capture=True)
    errors = []
    cap = toplevel.capture(on_frame=lambda f: None, on_error=errors.append)
    assert app.captures == [cap]
    app.simulate("capture_stopped", capture=cap, **fields)
    assert errors == [name]
    assert cap.closed and app.captures == []
    with pytest.raises(ValueError, match="closed or belongs to another app"):
        app.simulate("capture_frame", capture=cap, width=1, height=1)


def test_app_captures_lists_the_open_ones_oldest_first_and_close_removes():
    app, _, toplevel = window(allow_window_capture=True)
    a = toplevel.capture(on_frame=lambda f: None)
    b = toplevel.capture(on_frame=lambda f: None)
    assert app.captures == [a, b]
    a.close()
    a.close()
    assert a.closed and app.captures == [b]
    # Another app has none of them.
    assert App(allow_window_capture=True).captures == []


def test_a_closed_capture_gets_no_more_frames():
    app, _, toplevel = window(allow_window_capture=True)
    frames = []
    cap = toplevel.capture(on_frame=frames.append)
    cap.close()
    with pytest.raises(ValueError, match="closed or belongs to another app"):
        app.simulate("capture_frame", capture=cap, width=1, height=1)
    assert frames == []


def test_eight_captures_at_most_and_close_frees_a_slot():
    app, _, toplevel = window(allow_window_capture=True)
    caps = [toplevel.capture(on_frame=lambda f: None) for _ in range(8)]
    with pytest.raises(RuntimeError, match="at most 8"):
        toplevel.capture(on_frame=lambda f: None)
    caps[0].close()
    toplevel.capture(on_frame=lambda f: None)


def test_a_window_that_is_gone_cannot_be_captured():
    app, watch, toplevel = window(allow_window_capture=True)
    app.simulate("toplevel_close", watch=watch, id="w1")
    with pytest.raises(RuntimeError, match="closed"):
        toplevel.capture(on_frame=lambda f: None)


def test_bad_arguments_are_errors_and_open_nothing():
    app, _, toplevel = window(allow_window_capture=True)
    with pytest.raises(TypeError, match="on_frame"):
        toplevel.capture(on_frame=3)
    with pytest.raises(TypeError, match="on_error"):
        toplevel.capture(on_frame=lambda f: None, on_error="no")
    with pytest.raises(TypeError):
        toplevel.capture()
    for fps in (0, -1, math.nan, math.inf, 61):
        with pytest.raises(ValueError, match="max_fps"):
            toplevel.capture(on_frame=lambda f: None, max_fps=fps)
    for size in ((0, 10), (10, 0), (20000, 10)):
        with pytest.raises(ValueError, match="max_size"):
            toplevel.capture(on_frame=lambda f: None, max_size=size)
    for size in ((1,), (1, 2, 3), 5, "ab"):
        with pytest.raises((TypeError, ValueError), match="max_size"):
            toplevel.capture(on_frame=lambda f: None, max_size=size)
    assert app.captures == []


def test_a_raising_handler_does_not_stop_the_next_frame():
    app, _, toplevel = window(allow_window_capture=True)
    count = []

    def boom(frame):
        count.append(1)
        raise RuntimeError("handler failure")

    cap = toplevel.capture(on_frame=boom)
    app.simulate("capture_frame", capture=cap, width=1, height=1)
    app.simulate("capture_frame", capture=cap, width=1, height=1)
    assert count == [1, 1] and cap.frames == 2


def test_simulate_checks_its_fields():
    app, _, toplevel = window(allow_window_capture=True)
    cap = toplevel.capture(on_frame=lambda f: None)
    with pytest.raises(ValueError, match="needs `capture`"):
        app.simulate("capture_frame", width=1, height=1)
    with pytest.raises(ValueError, match="needs `width` and `height`"):
        app.simulate("capture_frame", capture=cap)
    with pytest.raises(ValueError, match="rgba"):
        app.simulate("capture_frame", capture=cap, width=2, height=2, rgba=b"123")
    with pytest.raises(ValueError, match="out of range"):
        app.simulate("capture_frame", capture=cap, width=0, height=2)
    with pytest.raises(ValueError, match="unknown field"):
        app.simulate("capture_failed", capture=cap, width=1)
    with pytest.raises(ValueError, match="unknown reason"):
        app.simulate("capture_stopped", capture=cap, reason="boom")
    with pytest.raises(ValueError, match="unknown event"):
        app.simulate("capture_other", capture=cap)
    with pytest.raises(TypeError, match="Capture"):
        app.simulate("capture_failed", capture=3)
    other, _, other_window = window(allow_window_capture=True)
    foreign = other_window.capture(on_frame=lambda f: None)
    with pytest.raises(ValueError, match="belongs to another app"):
        app.simulate("capture_failed", capture=foreign)


def test_supports_window_capture_is_false_without_a_compositor(monkeypatch):
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    assert tess_re.supports("window_capture", refresh=True) is False


def test_a_real_toplevel_without_a_host_cannot_exist_so_the_error_is_the_list_one(monkeypatch):
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    with pytest.raises(UnsupportedPlatform):
        App(allow_window_capture=True).toplevels()
