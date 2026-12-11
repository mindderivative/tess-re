"""Typed drag and drop onto a window: `drag_enter`, `drag_over`, `drag_leave`, `drop`.

Headless: `Window.simulate` feeds them. Nothing here reaches an OS.
"""

import pytest

from tess_re import Window

TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"


def scene():
    window = Window(width=300, height=200)
    window.root.set(padding=0, gap=0)
    zone = window.create("box", width=100, height=100, x=20, y=20, position="absolute")
    other = window.create("box", width=100, height=100, x=170, y=20, position="absolute")
    for node in (zone, other):
        window.root.add_child(node)
    log = []
    for name, node in (("zone", zone), ("other", other)):
        for event in ("drag_enter", "drag_over", "drag_leave", "drop", "file_hover", "file_hover_cancel", "file_drop"):
            node.on(event, lambda e, name=name, event=event: log.append((name, event, e)))
    return window, zone, other, log


def kinds(log):
    return [(name, event) for name, event, _ in log]


def start(window, **extra):
    window.simulate("drag_enter", mimes=[TEXT, "x/y"], data={TEXT: b"hello"}, position=(40, 40), **extra)


def test_enter_over_drop_reach_the_node_under_the_pointer():
    window, zone, other, log = scene()
    start(window)
    window.simulate("drag_over", position=(45, 41))
    window.simulate("drop", position=(46, 42))
    assert kinds(log) == [("zone", "drag_enter"), ("zone", "drag_over"), ("zone", "drop")]
    enter, over, drop = (e for _, _, e in log)
    assert enter.mimes == [TEXT, "x/y"] and enter.actions == ["copy"]
    assert (enter.window_x, enter.window_y) == (40.0, 40.0)
    assert (over.window_x, over.window_y) == (45.0, 41.0)
    assert drop.type == "drop" and drop.target == zone


def test_moving_to_another_node_leaves_then_enters_then_over():
    window, zone, other, log = scene()
    start(window)
    log.clear()
    window.simulate("drag_over", position=(200, 40))
    assert kinds(log) == [("zone", "drag_leave"), ("other", "drag_enter"), ("other", "drag_over")]
    assert (log[0][2].window_x, log[0][2].window_y) == (200.0, 40.0)
    log.clear()
    window.simulate("drag_leave")
    assert kinds(log) == [("other", "drag_leave")] and log[0][2].window_x is None and log[0][2].window_y is None


def test_enter_and_leave_do_not_bubble_but_over_and_drop_do():
    window, zone, other, log = scene()
    seen = []
    for event in ("drag_enter", "drag_over", "drag_leave", "drop"):
        window.root.on(event, lambda e, event=event: seen.append(event))
    start(window)
    window.simulate("drag_over", position=(41, 41))
    window.simulate("drop", position=(41, 41))
    assert seen == ["drag_over", "drop"]


def test_accept_is_recorded_and_reset_each_over():
    window, zone, other, log = scene()
    zone.on("drag_over", lambda e: e.accept(TEXT, "move") if e.window_x < 60 else None)
    start(window, actions=("copy", "move"))
    assert window.drag_accepted is None
    window.simulate("drag_over", position=(50, 40))
    assert window.drag_accepted == (TEXT, "move")
    window.simulate("drag_over", position=(80, 40))
    assert window.drag_accepted is None, "each drag_over starts unanswered"
    window.simulate("drag_over", position=(50, 40))
    window.simulate("drop", position=(50, 40))
    assert window.drag_accepted == (TEXT, "move"), "survives the drop"
    window.simulate("drag_enter", mimes=["a/b"], position=(40, 40))
    assert window.drag_accepted is None


def test_accept_refuses_unoffered_types_actions_and_other_events():
    window, zone, other, log = scene()
    errors = []

    def over(e):
        for args in (("nope/x",), (TEXT, "link"), (TEXT, "bogus")):
            with pytest.raises(ValueError):
                e.accept(*args)
        errors.append(e)

    zone.on("drag_over", over)
    zone.on("drag_enter", lambda e: pytest.raises(ValueError, e.accept, TEXT))
    start(window)
    window.simulate("drag_over", position=(41, 41))
    assert len(errors) == 1 and window.drag_accepted is None
    with pytest.raises(ValueError):
        errors[0].accept(TEXT)  # the handler is over


def test_drop_read_returns_payload_none_and_validates():
    window, zone, other, log = scene()
    got = []

    def drop(e):
        got.append((e.read(TEXT), e.read("x/y"), e.read("not/offered", timeout=0)))
        for bad in (-1, 31, float("nan")):
            with pytest.raises(ValueError):
                e.read(TEXT, timeout=bad)
        with pytest.raises(ValueError):
            e.read("bad\nname")

    zone.on("drop", drop)
    start(window)
    window.simulate("drop", position=(41, 41))
    assert got == [(b"hello", None, None)]
    with pytest.raises(ValueError):
        log_event = []
        zone.on("drag_enter", lambda e: log_event.append(e))
        window.simulate("drag_enter", mimes=["a/b"], position=(41, 41))
        log_event[0].read("a/b")


def test_uri_list_also_fires_the_file_events():
    window, zone, other, log = scene()
    uris = b"file:///tmp/a%20b.png\r\n# c\r\nfile:///tmp/c.txt\r\nhttps://example.com/x\r\n"
    window.simulate("drag_enter", mimes=[URIS], data={URIS: uris}, position=(40, 40))
    window.simulate("drop", position=(40, 40))
    assert kinds(log) == [
        ("zone", "drag_enter"),
        ("zone", "file_hover"),
        ("zone", "drop"),
        ("zone", "file_drop"),
    ]
    assert log[1][2].paths == ["/tmp/a b.png", "/tmp/c.txt"]
    assert log[3][2].paths == ["/tmp/a b.png", "/tmp/c.txt"] and log[3][2].path == "/tmp/a b.png"


def test_leaving_cancels_the_file_hover_and_no_data_means_no_file_events():
    window, zone, other, log = scene()
    window.simulate("drag_enter", mimes=[URIS], data={URIS: b"file:///tmp/a\r\n"}, position=(40, 40))
    log.clear()
    window.simulate("drag_leave")
    assert kinds(log) == [("zone", "drag_leave"), ("zone", "file_hover_cancel")]
    log.clear()
    window.simulate("drag_enter", mimes=[URIS], position=(40, 40))  # offered, no payload in hand
    window.simulate("drop", position=(40, 40))
    assert kinds(log) == [("zone", "drag_enter"), ("zone", "drop")]


def test_drag_over_or_drop_may_start_a_drag_themselves():
    window, zone, other, log = scene()
    window.simulate("drop", mimes=["a/b"], data={"a/b": b"1"}, position=(40, 40))
    assert kinds(log) == [("zone", "drag_enter"), ("zone", "drop")]


def test_leave_without_a_drag_is_quiet():
    window, zone, other, log = scene()
    window.simulate("drag_leave")
    assert log == []


@pytest.mark.parametrize(
    "fields",
    [
        {"mimes": ["bad\nname"], "position": (1, 1)},
        {"mimes": [""], "position": (1, 1)},
        {"mimes": ["a/" + "x" * 255], "position": (1, 1)},
        {"mimes": [f"a/{i}" for i in range(65)], "position": (1, 1)},
        {"mimes": ["a/b"], "actions": ("explode",), "position": (1, 1)},
        {"mimes": ["a/b"], "actions": (), "position": (1, 1)},
        {"mimes": ["a/b"], "data": {"c/d": b"1"}, "position": (1, 1)},
        {"mimes": ["a/b"], "data": {"a/b": "text"}, "position": (1, 1)},
        {"mimes": ["a/b"], "data": {"a/b": bytearray(b"1")}, "position": (1, 1)},
        {"mimes": "a/b", "position": (1, 1)},
        {"mimes": ["a/b"]},
        {"mimes": ["a/b"], "position": (1, 1), "bogus": 1},
        {"position": (1, 1)},
    ],
)
def test_bad_simulated_offers_raise_value_error(fields):
    window, *_ = scene()
    with pytest.raises(ValueError):
        window.simulate("drag_enter", **fields)
    assert window.drag_accepted is None


def test_mime_limits_are_inclusive():
    window, zone, other, log = scene()
    window.simulate("drag_enter", mimes=["a/" + "x" * 253] + [f"a/{i}" for i in range(63)], position=(40, 40))
    assert len(log[0][2].mimes) == 64 and len(log[0][2].mimes[0].encode()) == 255


def test_a_second_offer_while_a_drag_runs_is_refused():
    window, *_ = scene()
    start(window)
    with pytest.raises(ValueError):
        window.simulate("drag_over", mimes=["a/b"], position=(1, 1))
    with pytest.raises(ValueError):
        window.simulate("drag_leave", mimes=["a/b"])


def test_payload_over_the_cap_is_refused():
    window, *_ = scene()
    chunk = b"\0" * (33 * 1024 * 1024)
    with pytest.raises(ValueError):
        window.simulate("drag_enter", mimes=["a/b", "c/d"], data={"a/b": chunk, "c/d": chunk}, position=(1, 1))


def test_mime_names_are_lowercase_and_matched_ignoring_case():
    window, zone, other, log = scene()
    got = []
    zone.on("drop", lambda e: got.append((e.mimes, e.read("TEXT/Plain"), e.read(TEXT.upper()))))
    window.simulate("drag_enter", mimes=["Text/Plain", TEXT.upper()], data={"TEXT/PLAIN": b"x"}, position=(40, 40))
    window.simulate("drop", position=(40, 40))
    assert got == [(["text/plain", TEXT], b"x", None)]


def test_uri_list_name_in_any_case_reaches_file_drop():
    window, zone, other, log = scene()
    window.simulate("drop", mimes=["Text/URI-List"], data={"TEXT/uri-list": b"file:///tmp/x%00y\r\nfile:///tmp/ok?q#f\r\nfile:///bad%ff\r\n"}, position=(40, 40))
    assert [e.paths for _, ev, e in log if ev == "file_drop"] == [["/tmp/ok"]]


@pytest.mark.parametrize("name", ["a/b\u202e", "a/b\u200b", "a/\ufeffb", "a/b\u2028", "a b/c", "a/b c", "plain", "a/b/c", "é/b", "a/b;"])
def test_unicode_format_and_malformed_names_are_refused(name):
    window, *_ = scene()
    with pytest.raises(ValueError):
        window.simulate("drag_enter", mimes=[name], position=(1, 1))


def test_a_stored_drop_event_cannot_read_after_the_drop_ended():
    window, zone, other, log = scene()
    kept = []
    zone.on("drop", lambda e: kept.append(e) or e.read(TEXT))
    zone.on("drag_enter", lambda e: kept.append(e))
    start(window)
    window.simulate("drop", position=(40, 40))
    drop = kept[-1]
    with pytest.raises(ValueError, match="ended"):
        drop.read(TEXT)
    assert drop.mimes == [TEXT, "x/y"]


def test_leaving_ends_the_drag_and_closes_its_offer():
    window, zone, other, log = scene()
    kept = []
    zone.on("drag_over", lambda e: kept.append(e))
    zone.on("drop", lambda e: kept.append(e))
    start(window)
    window.simulate("drag_over", position=(40, 40))
    window.simulate("drag_leave")
    assert [e.type for e in kept] == ["drag_over"]
    with pytest.raises(ValueError):
        kept[0].read(TEXT)  # not a drop event
    # a new drag after the leave works, and its drop can read
    window.simulate("drag_enter", mimes=["a/b"], data={"a/b": b"1"}, position=(40, 40))
    window.simulate("drop", position=(40, 40))
    assert kept[-1].type == "drop"
    with pytest.raises(ValueError, match="ended"):
        kept[-1].read("a/b")
    # a drop ended the drag: a fresh drag_over without an offer needs one
    with pytest.raises(ValueError):
        window.simulate("drag_over", position=(40, 40))
    assert window.drag_accepted is None


def test_a_drop_event_stored_across_a_leave_cannot_read():
    window, zone, other, log = scene()
    kept = []
    zone.on("drop", lambda e: kept.append(e))
    window.simulate("drop", mimes=["a/b"], data={"a/b": b"1"}, position=(40, 40))
    window.simulate("drag_leave")
    with pytest.raises(ValueError, match="ended"):
        kept[0].read("a/b")


def test_an_older_drag_over_event_cannot_answer_a_later_one():
    window, zone, other, log = scene()
    kept = []
    zone.on("drag_over", lambda e: kept.append(e))
    start(window)
    window.simulate("drag_over", position=(41, 41))
    window.simulate("drag_over", position=(42, 41))
    with pytest.raises(ValueError):
        kept[0].accept(TEXT)
    with pytest.raises(ValueError):
        kept[1].accept(TEXT)  # its own handler is over as well
    assert window.drag_accepted is None


def test_a_nested_simulate_replacing_the_drag_is_not_overwritten():
    window, zone, other, log = scene()
    seen = []

    def nested(e):
        seen.append(e.type)
        window.simulate("drag_leave")
        window.simulate("drag_enter", mimes=["n/n"], data={"n/n": b"1"}, position=(200, 40))

    zone.on("drag_over", nested)
    start(window)
    window.simulate("drag_over", position=(41, 41))
    window.simulate("drop", position=(200, 40))
    assert ("other", "drop") in kinds(log)


def test_a_file_drop_listener_gets_uri_lists_accepted_without_calling_accept():
    # A Wayland compositor sends a drop only to a target that accepted; an app written for
    # `file_drop` never calls `accept`, so the engine answers for it.
    window, zone, other, log = scene()  # `file_drop` listeners on both nodes
    window.simulate("drag_enter", mimes=[URIS], data={URIS: b"file:///tmp/a\r\n"}, position=(40, 40))
    window.simulate("drag_over", position=(41, 40))
    assert window.drag_accepted == (URIS, "copy")
    window.simulate("drag_over", position=(42, 40))
    assert window.drag_accepted == (URIS, "copy"), "answered again for each drag_over"
    window.simulate("drag_leave")
    window.simulate(
        "drag_enter", mimes=[URIS], data={URIS: b"file:///tmp/a\r\n"}, actions=("move",), position=(40, 40)
    )
    window.simulate("drag_over", position=(41, 40))
    assert window.drag_accepted == (URIS, "move"), "what the source allows when it does not allow copy"


def test_an_explicit_answer_wins_and_no_listener_means_no_answer():
    window, zone, other, log = scene()
    zone.on("drag_over", lambda e: e.accept(TEXT, "copy"))
    window.simulate("drag_enter", mimes=[TEXT, URIS], data={URIS: b"file:///tmp/a\r\n"}, position=(40, 40))
    window.simulate("drag_over", position=(41, 40))
    assert window.drag_accepted == (TEXT, "copy")

    bare = Window(width=300, height=200)
    bare.root.set(padding=0, gap=0)
    bare.simulate("drag_enter", mimes=[URIS], data={URIS: b"file:///tmp/a\r\n"}, position=(40, 40))
    bare.simulate("drag_over", position=(41, 40))
    assert bare.drag_accepted is None, "nothing listens for files: nothing is accepted for it"

    text_only = Window(width=300, height=200)
    text_only.on("file_drop", lambda e: None)
    text_only.simulate("drag_enter", mimes=[TEXT], data={TEXT: b"x"}, position=(40, 40))
    text_only.simulate("drag_over", position=(41, 40))
    assert text_only.drag_accepted is None, "only text/uri-list is answered for a file listener"
