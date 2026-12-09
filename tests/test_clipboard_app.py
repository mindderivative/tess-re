"""`App.clipboard` and `App.on("clipboard_changed")` without a compositor: the event's shape, the
handler rules, the checks a write makes before anything is sent, and the answers where there is no
clipboard. The compositor side is `tests/test_clipboard_live.py`.
"""

import os
import threading

import pytest

from tess_re import App, Clipboard, ClipboardEvent

TEXT = "text/plain;charset=utf-8"
HAS_DISPLAY = bool(os.environ.get("WAYLAND_DISPLAY"))
no_display = pytest.mark.skipif(HAS_DISPLAY, reason="checks the answers where no compositor is reachable")


def test_the_app_has_a_clipboard_object():
    app = App()
    assert isinstance(app.clipboard, Clipboard)


def test_a_simulated_change_reaches_the_handler_with_formats_and_flags_and_no_data():
    app = App()
    seen = []
    app.on("clipboard_changed", seen.append)
    app.simulate("clipboard_changed", mimes=[TEXT, "image/png"], primary=True, own=False)
    (event,) = seen
    assert isinstance(event, ClipboardEvent)
    assert event.mimes == [TEXT, "image/png"]
    assert event.primary is True and event.own is False
    assert [name for name in dir(event) if not name.startswith("_")] == ["mimes", "own", "primary", "serial"]
    assert not any(hasattr(event, name) for name in ("data", "text", "bytes", "content", "value"))


def test_a_change_event_is_read_only_and_does_not_carry_the_data_in_its_repr():
    app = App()
    seen = []
    app.on("clipboard_changed", seen.append)
    app.simulate("clipboard_changed", mimes=["image/png"])
    (event,) = seen
    assert event.mimes == ["image/png"] and event.primary is False and event.own is False
    with pytest.raises(AttributeError):
        event.mimes = []  # type: ignore[misc]
    assert repr(event) == 'ClipboardEvent(mimes=["image/png"], primary=False, own=False, serial=0)'
    assert event.serial == 0
    # The list is a copy: changing it does not change the event.
    event.mimes.append("text/html")
    assert event.mimes == ["image/png"]


def test_a_handler_may_take_the_event_or_nothing():
    app = App()
    calls = []
    app.on("clipboard_changed", lambda: calls.append("none"))
    app.simulate("clipboard_changed")
    app.on("clipboard_changed", lambda event: calls.append(event.mimes))
    app.simulate("clipboard_changed", mimes=["text/uri-list"])
    assert calls == ["none", ["text/uri-list"]]


def test_a_second_handler_replaces_the_first_and_off_removes_it():
    app = App()
    calls = []
    app.on("clipboard_changed", lambda: calls.append(1))
    app.on("clipboard_changed", lambda: calls.append(2))
    app.simulate("clipboard_changed")
    app.off("clipboard_changed")
    app.simulate("clipboard_changed")
    assert calls == [2]


def test_a_handler_that_raises_is_logged_and_does_not_break_the_caller():
    app = App()
    app.on("clipboard_changed", lambda: 1 / 0)
    app.simulate("clipboard_changed", mimes=["text/plain"])


def test_a_handler_must_be_callable():
    app = App()
    with pytest.raises(TypeError, match="clipboard_changed handler must be callable"):
        app.on("clipboard_changed", "not callable")  # type: ignore[arg-type]


def test_simulate_checks_its_fields():
    app = App()
    with pytest.raises(ValueError, match="unknown field `data`"):
        app.simulate("clipboard_changed", data=b"secret")
    with pytest.raises(ValueError, match="`mimes` has the wrong type"):
        app.simulate("clipboard_changed", mimes="text/plain")
    with pytest.raises(ValueError, match="`primary` has the wrong type"):
        app.simulate("clipboard_changed", primary="yes")


def test_an_unknown_event_names_the_valid_ones_including_the_clipboard_event():
    app = App()
    with pytest.raises(ValueError, match="clipboard_changed"):
        app.on("clipboard_chnaged", lambda: None)


def test_a_write_of_anything_but_a_dict_of_str_to_bytes_raises_value_error():
    clip = App().clipboard
    for bad in (None, "text", [(TEXT, b"x")], {TEXT: "text"}, {TEXT: bytearray(b"x")}, {1: b"x"}, {TEXT: None}):
        with pytest.raises(ValueError, match="dict of MIME type"):
            clip.write(bad)  # type: ignore[arg-type]


def test_a_refused_write_returns_false_without_raising():
    clip = App().clipboard
    assert clip.write({}) is False
    assert clip.write({"text/html": b"<b>x</b>"}) is False
    assert clip.write({TEXT: b"x", "application/octet-stream": b"y"}) is False
    assert clip.write({"text/plain": b"x", "TEXT/PLAIN": b"y"}) is False
    many = {f"text/plain;charset=utf-8{'' if i == 0 else ' ' * i}": b"" for i in range(9)}
    assert clip.write(many) is False
    assert clip.write({"image/png": b"\0" * (64 * 1024 * 1024 + 1)}) is False


@no_display
def test_without_a_compositor_nothing_is_supported_and_nothing_raises():
    app = App()
    clip = app.clipboard
    assert clip.supported() is None
    assert clip.mimes() == [] and clip.mimes(primary=True) == []
    assert clip.read(TEXT) is None
    assert clip.read(TEXT, primary=True, timeout=0.01) is None
    assert clip.read(TEXT, serial=1) is None
    assert clip.write({TEXT: b"x"}) is False
    assert clip.write({TEXT: b"x"}, primary=True) is False
    clip.clear()
    clip.clear(primary=True)
    app.on("clipboard_changed", lambda: None)  # registering starts nothing and raises nothing


def test_odd_read_arguments_return_none_without_raising():
    clip = App().clipboard
    assert clip.read("x" * 1000) is None
    assert clip.read(TEXT, timeout=-1.0) is None or HAS_DISPLAY
    assert clip.read(TEXT, timeout=float("nan")) is None or HAS_DISPLAY
    with pytest.raises(TypeError):
        clip.read(None)  # type: ignore[arg-type]
    with pytest.raises(OverflowError):
        clip.read(TEXT, serial=-1)


def test_a_read_with_a_serial_that_is_not_the_selections_returns_none():
    clip = App().clipboard
    assert clip.read(TEXT, serial=2**63) is None
    assert isinstance(clip.serial(), int) and isinstance(clip.serial(primary=True), int)


def test_read_event_is_bound_to_the_events_serial_and_takes_only_events():
    app = App()
    clip = app.clipboard
    seen = []
    app.on("clipboard_changed", seen.append)
    app.simulate("clipboard_changed", mimes=[TEXT], serial=2**40)
    (event,) = seen
    # An event of a selection that is long gone (or never was): nothing is read.
    assert clip.read_event(event, TEXT) is None
    assert clip.read_event(event, TEXT, timeout=0.01) is None
    for bad in (None, 7, "event", {"serial": 1}):
        with pytest.raises(TypeError):
            clip.read_event(bad, TEXT)  # type: ignore[arg-type]
    with pytest.raises(TypeError):
        clip.read_event(event, None)  # type: ignore[arg-type]


def test_a_hint_other_than_secret_is_refused_without_raising():
    clip = App().clipboard
    for bad in (b"", b"Secret", b"1"):
        assert clip.write({TEXT: b"x", "x-kde-passwordManagerHint": bad}) is False


@no_display
def test_without_a_compositor_the_serial_is_zero():
    assert App().clipboard.serial() == 0


def test_the_clipboard_object_may_be_used_from_another_thread():
    clip = App().clipboard
    got = []
    thread = threading.Thread(target=lambda: got.append((clip.mimes(), clip.read(TEXT, timeout=0.01))))
    thread.start()
    thread.join(10)
    assert got and got[0][1] is None or HAS_DISPLAY
