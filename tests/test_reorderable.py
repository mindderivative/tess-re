"""`reorderable` containers: a box, container or scroll view whose rows the pointer and Alt plus an arrow move.
The engine never changes the tree; it says which row goes where (`reorder_start`, `reorder`, `reorder_cancel`
on the list) and the app moves its own rows. Everything runs headless through `Window.simulate`; the rules and
numbers are checked in Rust (`tree/reorder_tests.rs`), this is what an app sees.
"""

import pytest

from tess_re import Window


def make_list(window, count=4, kind="box", **props):
    """A 200 wide, 100 tall column of `count` focusable 20 dp rows at the window's top left, with a recorder of the
    three events: `(name, from_index, to_index, reason, count, item)`. Returns `(host, rows, log)`."""
    window.root.set(padding=0, gap=0)
    host = window.create(kind, width=200, height=100, reorderable=True, **props)
    parent = host
    if kind == "scroll_view":
        host.set(orientation="vertical")
        parent = window.create("box", width=200, flex_direction="vertical")
        host.add_child(parent)
    else:
        host.set(flex_direction="vertical")
    height = 40 if kind == "scroll_view" else 20
    rows = [window.create("box", width=200, height=height, flex_shrink=0, focusable=True) for _ in range(count)]
    for row in rows:
        parent.add_child(row)
    window.root.add_child(host)
    window.advance(16)
    log = []
    for name in ("reorder_start", "reorder", "reorder_cancel"):
        host.on(name, lambda e, name=name: log.append((name, e.from_index, e.to_index, e.reason, e.count, e.item)))
    return host, rows, log


def drag(window, press, release, x=10, start=6):
    """A press at height `press`, a move far enough to start the drag, a move to `release`, and the release."""
    window.simulate("pointer_down", x=x, y=press)
    window.simulate("pointer_move", x=x, y=press + start)
    window.simulate("pointer_move", x=x, y=release)
    window.simulate("pointer_up", x=x, y=release)
    window.advance(16)


def key(window, name, **modifiers):
    window.simulate("key_down", key=name, **modifiers)
    window.advance(16)


def names(log):
    return [entry[0] for entry in log]


# --- properties ------------------------------------------------------------------------------


def test_the_defaults_make_nothing_reorderable():
    window = Window(width=400, height=300)
    box = window.create("box", width=10, height=10)
    assert box.get("reorderable") is False
    assert box.get("reorder_axis") == "auto" and box.get("reorder_items") == "all"
    assert box.get("reorder_row") is False and box.get("reorder_exempt") is False and box.get("reorder_handle") is False
    assert box.get("dragged_layer") is None and box.get("dragged_layer_ms") is None
    assert box.get("dragged_layer_easing") is None


def test_the_properties_set_get_and_validate():
    window = Window(width=400, height=300)
    for kind in ("box", "scroll_view"):
        node = window.create(kind, reorderable=True, reorder_axis="horizontal", reorder_items="marked")
        assert node.get("reorderable") is True
        assert node.get("reorder_axis") == "horizontal" and node.get("reorder_items") == "marked"
        node.set(reorderable=False, reorder_axis="auto", reorder_items=None)
        assert node.get("reorderable") is False
        assert node.get("reorder_axis") == "auto" and node.get("reorder_items") == "all"
    row = window.create("text", text="x")
    row.set(reorder_row=True, reorder_exempt=True, reorder_handle=True)
    assert (row.get("reorder_row"), row.get("reorder_exempt"), row.get("reorder_handle")) == (True, True, True)
    box = window.create("box")
    for bad in ({"reorderable": 1}, {"reorderable": "yes"}, {"reorder_axis": "diagonal"}, {"reorder_axis": 3},
                {"reorder_items": "some"}, {"reorder_row": None}, {"reorder_exempt": 0}, {"reorder_handle": "x"}):
        with pytest.raises(ValueError, match="must be"):
            box.set(**bad)
    assert box.get("reorderable") is False
    # A list property on a node that has no rows says so, and a call that fails changes nothing.
    with pytest.raises(ValueError, match="applies only to a box, container or scroll_view"):
        row.set(reorderable=True)
    with pytest.raises(ValueError, match="applies only to a box, container or scroll_view"):
        row.get("reorder_axis")
    with pytest.raises(ValueError):
        box.set(reorder_axis="vertical", reorder_items="some")
    assert box.get("reorder_axis") == "auto"


def test_the_dragged_layer_is_a_state_layer_property():
    window = Window(width=400, height=300)
    row = window.create("box", dragged_layer=(0, 0, 0, 40), dragged_layer_ms=30, dragged_layer_easing="linear")
    assert row.get("dragged_layer") == (0, 0, 0, 40)
    assert row.get("dragged_layer_ms") == 30 and row.get("dragged_layer_easing") == "linear"
    row.set(dragged_layer=None, dragged_layer_ms=None, dragged_layer_easing=None)
    assert row.get("dragged_layer") is None and row.get("dragged_layer_ms") is None
    with pytest.raises(ValueError):
        row.set(dragged_layer=(1, 2))
    with pytest.raises(ValueError):
        row.set(dragged_layer_ms=-1)
    with pytest.raises(ValueError):
        row.set(dragged_layer_easing="wobble")


def test_the_look_and_announcement_properties_default_set_get_and_validate():
    window = Window(width=400, height=300)
    box = window.create("box", width=10, height=10)
    assert box.get("reorder_line_color") is None and box.get("reorder_line_thickness") == 2
    assert box.get("reorder_ghost") is True and box.get("reorder_ghost_opacity") == 0.92
    assert box.get("reorder_announce") == "Moved to position {position} of {count}"
    for kind in ("box", "scroll_view"):
        node = window.create(
            kind,
            reorder_line_color=(200, 0, 0, 255),
            reorder_line_thickness=4,
            reorder_ghost=False,
            reorder_ghost_opacity=0.5,
            reorder_announce="{position}/{count}",
        )
        assert node.get("reorder_line_color") == (200, 0, 0, 255)
        assert node.get("reorder_line_thickness") == 4
        assert node.get("reorder_ghost") is False and node.get("reorder_ghost_opacity") == 0.5
        assert node.get("reorder_announce") == "{position}/{count}"
        # They are looks, not the switch: the list is still not reorderable.
        assert node.get("reorderable") is False
        node.set(reorder_line_color=None, reorder_announce="")
        assert node.get("reorder_line_color") is None and node.get("reorder_announce") == ""
    for bad in ({"reorder_line_color": (1, 2)}, {"reorder_line_thickness": 0}, {"reorder_line_thickness": "2"},
                {"reorder_line_thickness": True}, {"reorder_ghost": 1}, {"reorder_ghost_opacity": 1.5},
                {"reorder_ghost_opacity": -0.1}, {"reorder_announce": None}, {"reorder_announce": 3}):
        with pytest.raises(ValueError, match="must be"):
            box.set(**bad)
    assert box.get("reorder_line_thickness") == 2
    row = window.create("text", text="x")
    with pytest.raises(ValueError, match="applies only to a box, container or scroll_view"):
        row.set(reorder_ghost=False)
    with pytest.raises(ValueError, match="applies only to a box, container or scroll_view"):
        row.get("reorder_announce")


def test_a_drag_with_the_look_properties_changed_still_reports_the_same_events():
    window = Window(width=400, height=300)
    host, rows, log = make_list(
        window, reorder_ghost=False, reorder_line_thickness=6, reorder_announce="", reorder_line_color=(0, 0, 255, 255)
    )
    drag(window, 10, 45)
    assert names(log) == ["reorder_start", "reorder"]
    assert log[1][1:5] == (0, 1, "pointer", 4)


def test_the_three_events_are_node_events():
    window = Window(width=400, height=300)
    host = window.create("box")
    for name in ("reorder_start", "reorder", "reorder_cancel"):
        host.on(name, lambda e: None)
        host.off(name)


# --- the pointer -------------------------------------------------------------------------------


def test_a_press_goes_four_dp_before_it_is_a_drag():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=10, y=13)
    assert log == []
    window.simulate("pointer_move", x=10, y=15)
    assert log == [("reorder_start", 0, None, None, None, rows[0])]
    window.simulate("pointer_up", x=10, y=15)


def test_the_windows_drag_start_px_replaces_the_four_dp():
    window = Window(width=400, height=300)
    window.set(drag_start_px=12)
    host, rows, log = make_list(window)
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=10, y=20)
    assert log == []
    window.simulate("pointer_move", x=10, y=23)
    assert names(log) == ["reorder_start"]
    window.simulate("pointer_up", x=10, y=23)


def test_letting_go_past_the_next_middle_says_where_the_row_goes():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    drag(window, 10, 35)
    assert log == [
        ("reorder_start", 0, None, None, None, rows[0]),
        ("reorder", 0, 1, "pointer", 4, rows[0]),
    ]
    # The engine changed nothing: the app does, and `insert_child` keeps the row's identity and focus.
    assert host.children() == rows


def test_the_app_moves_its_rows_with_insert_child():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    host.on("reorder", lambda e: host.insert_child(e.to_index, e.item))
    rows[3].focus()
    drag(window, 70, 5)
    assert host.children() == [rows[3], rows[0], rows[1], rows[2]]
    assert rows[3].get("focused")
    # And back to the end: the row that is first now goes to place 3.
    drag(window, 10, 95)
    assert host.children() == rows


def test_letting_go_where_the_row_is_says_nothing_and_ends_the_drag():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    drag(window, 30, 15)
    assert names(log) == ["reorder_start"]
    drag(window, 30, 49)
    assert names(log) == ["reorder_start", "reorder_start"]
    # The pointer was given back: a press elsewhere starts afresh and the row hears a click.
    clicks = []
    rows[2].on("click", lambda: clicks.append(1))
    window.simulate("pointer_down", x=10, y=50)
    window.simulate("pointer_up", x=10, y=50)
    assert clicks == [1]


def test_letting_go_outside_the_drop_zone_is_a_cancel():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    drag(window, 10, 125)
    assert log[1:] == [("reorder_cancel", 0, None, "dropped_outside", None, rows[0])]
    del log[:]
    drag(window, 10, 123)
    assert log[1:] == [("reorder", 0, 3, "pointer", 4, rows[0])], "24 dp past the list is still the list"


def test_escape_cancels_and_the_list_hears_pointer_cancel():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    seen = []
    for name in ("pointer_cancel", "pointer_up", "click"):
        host.on(name, lambda e, name=name: seen.append(name))
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=10, y=40)
    window.simulate("key_down", key="escape")
    window.advance(16)
    assert log[1:] == [("reorder_cancel", 0, None, "escape", None, rows[0])]
    assert "pointer_cancel" in seen
    window.simulate("pointer_up", x=10, y=70)
    window.advance(16)
    assert names(log) == ["reorder_start", "reorder_cancel"]
    assert "click" not in seen and "pointer_up" not in seen


def test_losing_the_pointer_capture_is_a_cancel():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=10, y=40)
    host.release_pointer()
    window.advance(16)
    assert log[1:] == [("reorder_cancel", 0, None, "capture_lost", None, rows[0])]
    window.simulate("pointer_up", x=10, y=70)
    window.advance(16)
    assert names(log) == ["reorder_start", "reorder_cancel"]


def test_removing_the_dragged_row_is_a_cancel_with_tree_changed():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=10, y=40)
    rows[0].remove()
    window.advance(16)
    assert names(log) == ["reorder_start", "reorder_cancel"]
    assert log[1][3] == "tree_changed" and log[1][1] == 0
    window.simulate("pointer_up", x=10, y=70)
    window.advance(16)
    assert names(log) == ["reorder_start", "reorder_cancel"]


def test_a_click_that_never_goes_far_enough_is_still_a_click():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    seen = []
    for name in ("pointer_down", "pointer_up", "click"):
        rows[0].on(name, lambda e, name=name: seen.append(name))
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=10, y=12)
    window.simulate("pointer_up", x=10, y=12)
    assert seen == ["pointer_down", "pointer_up", "click"]
    assert log == []


def test_a_drag_takes_the_press_from_the_row_so_it_gets_no_click_or_release():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    seen = []
    for name in ("pointer_down", "pointer_up", "pointer_cancel", "click"):
        rows[0].on(name, lambda e, name=name: seen.append(name))
    heard = []
    host.on("pointer_up", lambda e: heard.append("pointer_up"))
    drag(window, 10, 35)
    assert seen == ["pointer_down", "pointer_cancel"]
    assert heard == ["pointer_up"], "the list holds the pointer, so it hears the release"


def test_a_press_that_is_refused_never_starts():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    # A secondary button.
    window.simulate("pointer_down", x=10, y=10, button="secondary")
    window.simulate("pointer_move", x=10, y=50)
    window.simulate("pointer_up", x=10, y=50, button="secondary")
    # A disabled row, and a row with a drag of its own.
    rows[1].set(disabled=True)
    drag(window, 30, 70)
    rows[2].set(reorder_exempt=True)
    drag(window, 50, 10)
    assert log == []
    # Not when the list is not reorderable (any more).
    host.set(reorderable=False)
    drag(window, 10, 50)
    assert log == []


def test_a_press_in_a_text_input_is_the_inputs():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    field = window.create("text_input", width=100, height=20)
    rows[1].add_child(field)
    window.advance(16)
    drag(window, 30, 70)
    assert log == []
    # Beside the input it is the row's.
    drag(window, 30, 70, x=150)
    assert names(log) == ["reorder_start", "reorder"]


def test_a_handle_alone_starts_the_drag_of_a_row_that_has_one():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    handle = window.create("box", width=20, height=20, reorder_handle=True)
    rows[1].add_child(handle)
    window.advance(16)
    drag(window, 30, 70, x=100)
    assert log == []
    drag(window, 30, 70, x=10)
    assert names(log) == ["reorder_start", "reorder"]
    assert log[1][1] == 1 and log[1][5] == rows[1]


def test_reorder_items_marked_leaves_the_other_children_out():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window, count=3, reorder_items="marked")
    marker = window.create("box", width=200, height=20, flex_shrink=0)
    host.add_child(marker)
    for row in rows:
        row.set(reorder_row=True)
    window.advance(16)
    drag(window, 70, 10)  # the marker: no drag
    assert log == []
    drag(window, 10, 90)  # past the last row, in the marker's place: the end of the rows
    assert log[1:] == [("reorder", 0, 2, "pointer", 3, rows[0])]


def test_a_scroll_view_takes_the_children_of_its_content_as_rows():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window, count=5, kind="scroll_view")
    drag(window, 10, 105)
    assert log[1:] == [("reorder", 0, 2, "pointer", 5, rows[0])]
    del log[:]
    drag(window, 10, 125)
    assert log[1:] == [("reorder_cancel", 0, None, "dropped_outside", None, rows[0])]


def test_a_horizontal_list_and_a_wrapped_one_look_at_the_x_middles_and_the_nearest_line():
    window = Window(width=400, height=300)
    window.root.set(padding=0, gap=0)
    host = window.create("box", width=200, height=100, reorderable=True, flex_direction="horizontal",
                         flex_wrap="wrap", align_content="flex_start")
    chips = [window.create("box", width=60, height=20, flex_shrink=0, focusable=True) for _ in range(5)]
    for chip in chips:
        host.add_child(chip)
    window.root.add_child(host)
    window.advance(16)
    log = []
    host.on("reorder", lambda e: log.append((e.from_index, e.to_index)))
    # Chip 0 to the second line, past the middle of chip 3 (which is at x 30).
    window.simulate("pointer_down", x=10, y=10)
    window.simulate("pointer_move", x=16, y=10)
    window.simulate("pointer_move", x=70, y=30)
    window.simulate("pointer_up", x=70, y=30)
    window.advance(16)
    assert log == [(0, 3)]


# --- the keyboard ------------------------------------------------------------------------------


def test_alt_and_an_arrow_move_the_focused_row_one_place():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    rows[1].focus()
    key(window, "arrow_down", alt=True)
    key(window, "arrow_up", alt=True)
    assert log == [("reorder", 1, 2, "keyboard", 4, rows[1]), ("reorder", 1, 0, "keyboard", 4, rows[1])]
    # A press that started no drag leaves nothing behind: the keys still work, and the row keeps focus.
    assert rows[1].get("focused")


def test_the_row_that_holds_the_focused_node_is_the_row():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    inner = window.create("box", width=20, height=20, focusable=True)
    rows[2].add_child(inner)
    window.advance(16)
    inner.focus()
    key(window, "arrow_down", alt=True)
    assert log == [("reorder", 2, 3, "keyboard", 4, rows[2])]


def test_a_row_at_the_end_stays_where_it_is():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    rows[0].focus()
    key(window, "arrow_up", alt=True)
    rows[3].focus()
    key(window, "arrow_down", alt=True)
    assert log == []


@pytest.mark.parametrize("modifiers", [
    {}, {"ctrl": True}, {"alt": True, "ctrl": True}, {"alt": True, "meta": True}, {"alt": True, "shift": True},
])
def test_only_alt_moves_a_row(modifiers):
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    rows[1].focus()
    key(window, "arrow_down", **modifiers)
    assert log == []


def test_a_text_input_and_a_disabled_row_keep_the_keys():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    field = window.create("text_input", width=100, height=20)
    rows[1].add_child(field)
    window.advance(16)
    field.focus()
    key(window, "arrow_down", alt=True)
    assert log == []
    rows[2].set(disabled=True)
    rows[2].focus()
    key(window, "arrow_down", alt=True)
    assert log == []


def test_the_keys_are_ignored_while_the_pointer_drags():
    window = Window(width=400, height=300)
    host, rows, log = make_list(window)
    rows[1].focus()
    window.simulate("pointer_down", x=10, y=30)
    window.simulate("pointer_move", x=10, y=40)
    assert names(log) == ["reorder_start"]
    key(window, "arrow_down", alt=True)
    assert names(log) == ["reorder_start"]
    window.simulate("pointer_up", x=10, y=40)


def test_a_horizontal_list_takes_left_and_right_and_mirrors_them_in_rtl():
    window = Window(width=400, height=300)
    window.root.set(padding=0, gap=0)
    host = window.create("box", width=200, height=20, reorderable=True, flex_direction="horizontal")
    chips = [window.create("box", width=60, height=20, flex_shrink=0, focusable=True) for _ in range(3)]
    for chip in chips:
        host.add_child(chip)
    window.root.add_child(host)
    window.advance(16)
    log = []
    host.on("reorder", lambda e: log.append((e.from_index, e.to_index, e.reason)))
    chips[1].focus()
    key(window, "arrow_down", alt=True)  # not this axis
    key(window, "arrow_right", alt=True)
    key(window, "arrow_left", alt=True)
    assert log == [(1, 2, "keyboard"), (1, 0, "keyboard")]
    del log[:]
    host.set(direction="rtl")
    window.advance(16)
    key(window, "arrow_left", alt=True)  # the next chip is to the left
    key(window, "arrow_right", alt=True)
    assert log == [(1, 2, "keyboard"), (1, 0, "keyboard")]


def test_an_explicit_axis_beats_the_flex_direction():
    window = Window(width=400, height=300)
    window.root.set(padding=0, gap=0)
    host = window.create("box", width=200, height=100, reorderable=True, reorder_axis="vertical",
                         flex_direction="horizontal")
    chips = [window.create("box", width=60, height=20, flex_shrink=0, focusable=True) for _ in range(3)]
    for chip in chips:
        host.add_child(chip)
    window.root.add_child(host)
    window.advance(16)
    log = []
    host.on("reorder", lambda e: log.append((e.from_index, e.to_index)))
    chips[1].focus()
    key(window, "arrow_right", alt=True)
    key(window, "arrow_down", alt=True)
    assert log == [(1, 2)]
