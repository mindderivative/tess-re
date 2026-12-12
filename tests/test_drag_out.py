"""`Window.start_drag` and the `drag_end` event, headless.

A drag out needs a compositor, a window and a held button (`tests/test_wayland_drag_out_live.py`
runs the real thing in a private compositor). Here: what the API checks before it asks the platform,
what it refuses, and the `drag_end` event `simulate` delivers. Nothing here reaches an OS.
"""

import pytest

from tess_re import Window

TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"


def window():
    w = Window(width=200, height=100)
    w.root.set(padding=0, gap=0)
    return w


def test_start_drag_outside_an_input_handler_is_refused():
    w = window()
    assert w.start_drag({TEXT: b"hi"}) is False


def test_headless_a_pointer_handler_cannot_start_one_either_and_the_press_is_not_taken():
    w = window()
    log = []
    w.root.on("pointer_down", lambda e: log.append(("down", w.start_drag({TEXT: b"hi"}))))
    w.root.on("pointer_move", lambda e: log.append(("move", w.start_drag({TEXT: b"hi"}))))
    w.root.on("pointer_cancel", lambda e: log.append(("cancel", None)))
    w.simulate("pointer_move", node=w.root)
    w.simulate("pointer_down", node=w.root)
    assert log == [("move", False), ("down", False)], "no window to drag from, and no pointer_cancel"


def test_the_scope_of_a_handler_ends_with_it():
    w = window()
    seen = []
    w.root.on("pointer_down", lambda e: seen.append(w.start_drag({TEXT: b"x"})))
    w.simulate("pointer_down", node=w.root)
    assert seen == [False]
    assert w.start_drag({TEXT: b"x"}) is False


@pytest.mark.parametrize(
    "payload",
    [
        {},
        {"application/x-evil": b"x"},
        {"x-kde-passwordManagerHint": b"secret"},
        {TEXT: b"a", "TEXT/PLAIN;CHARSET=UTF-8": b"b"},
        {f"image/png{i}": b"" for i in range(9)},
        {TEXT: b"a", URIS: b"b", "text/plain": b"c", "image/png": b"d", "application/x-a": b"e"},
    ],
)
def test_a_payload_the_clipboard_rules_refuse_is_false_not_an_error(payload):
    assert window().start_drag(payload) is False


def test_a_payload_over_the_size_cap_is_refused_without_an_error():
    assert window().start_drag({"image/png": bytes(64 * 1024 * 1024 + 1)}) is False
    assert window().start_drag({"image/png": bytes(40 * 1024 * 1024), TEXT: bytes(40 * 1024 * 1024)}) is False


def test_the_clipboards_types_and_case_are_accepted_by_the_checks():
    # Accepted by every check; refused only because nothing here can drag.
    assert window().start_drag({TEXT: b"x", URIS: b"file:///tmp/a\r\n", "image/png": b"png"}) is False
    assert window().start_drag({"TEXT/PLAIN": b"x"}) is False


@pytest.mark.parametrize(
    "arguments",
    [
        {"payload": [(TEXT, b"x")]},
        {"payload": "text"},
        {"payload": {TEXT: "not bytes"}},
        {"payload": {1: b"x"}},
        {"payload": {TEXT: b"x"}, "actions": "copy"},
        {"payload": {TEXT: b"x"}, "actions": ["copy", 3]},
        {"payload": {TEXT: b"x"}, "actions": []},
        {"payload": {TEXT: b"x"}, "actions": ["delete"]},
        {"payload": {TEXT: b"x"}, "actions": ["link"]},
        {"payload": {TEXT: b"x"}, "image": (2, 2, b"\0" * 15)},
        {"payload": {TEXT: b"x"}, "image": (0, 2, b"")},
        {"payload": {TEXT: b"x"}, "image": (257, 1, b"\0" * 4 * 257)},
        {"payload": {TEXT: b"x"}, "image": (2, 2, "pixels")},
        {"payload": {TEXT: b"x"}, "image": (2, 2)},
        {"payload": {TEXT: b"x"}, "hotspot": (1,)},
        {"payload": {TEXT: b"x"}, "hotspot": ("a", "b")},
        {"payload": {TEXT: b"x"}, "hotspot": (10**6, 0)},
        {"payload": {TEXT: b"x"}, "hotspot": (-(2**31), 0)},
        {"payload": {TEXT: b"x"}, "hotspot": (2**31 - 1, 0)},
        {"payload": {TEXT: b"x"}, "hotspot": (0, -(2**31))},
        {"payload": {TEXT: b"x"}, "hotspot": (2**31, 0)},
    ],
)
def test_arguments_of_the_wrong_shape_raise_value_error_even_outside_a_handler(arguments):
    with pytest.raises(ValueError):
        window().start_drag(**arguments)


def test_valid_arguments_in_every_form_are_only_refused_for_lack_of_a_drag_to_start():
    w = window()
    pixels = bytes([10, 20, 30, 255]) * 4
    assert w.start_drag({TEXT: b"x"}, actions=("copy", "move")) is False
    assert w.start_drag({TEXT: b"x"}, actions=["move"]) is False
    assert w.start_drag({TEXT: b"x"}, image=(2, 2, pixels), hotspot=(1, 1)) is False
    assert w.start_drag({TEXT: b"x"}, actions=None, image=None, hotspot=None) is False


def test_drag_end_reaches_the_window_with_the_action():
    w = window()
    ends = []
    w.on("drag_end", lambda e: ends.append((e.type, e.action)))
    w.simulate("drag_end", action="copy")
    w.simulate("drag_end", action="move")
    w.simulate("drag_end", action="none")
    assert ends == [("drag_end", "copy"), ("drag_end", "move"), ("drag_end", "none")]


def test_simulating_drag_end_needs_a_known_action():
    w = window()
    for fields in ({}, {"action": "link"}, {"action": "COPY"}, {"action": 1}):
        with pytest.raises(ValueError):
            w.simulate("drag_end", **fields)
    with pytest.raises(ValueError):
        w.simulate("drag_end", action="copy", position=(1, 1))


def test_drag_end_is_a_window_event_not_a_node_event():
    w = window()
    with pytest.raises(ValueError):
        w.root.on("drag_end", lambda e: None)


def test_a_node_of_this_window_is_a_fine_icon_but_headless_nothing_starts():
    w = window()
    card = w.create("box", width=40, height=30)
    w.root.add_child(card)
    assert w.start_drag({TEXT: b"x"}, image=card) is False
    assert w.start_drag({TEXT: b"x"}, image=card, hotspot=(5, 5)) is False


def test_a_node_of_another_window_is_refused_as_an_icon():
    w, other = window(), window()
    foreign = other.create("box", width=10, height=10)
    other.root.add_child(foreign)
    with pytest.raises(ValueError):
        w.start_drag({TEXT: b"x"}, image=foreign)


def test_an_icon_that_is_neither_a_node_nor_an_image_tuple_is_refused():
    with pytest.raises(ValueError):
        window().start_drag({TEXT: b"x"}, image="icon")
