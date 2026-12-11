"""A horizontal scroll view that resolves to `direction="rtl"` starts at its right edge:
`scroll_offset` 0 is the start edge, growing it reveals what is further left, and the wheel,
the arrows and `scroll_into_view` follow what is on screen. Headless: `Window.simulate` and
`advance`. (Not run in the author's session: written against the same numbers as the Rust
tests in `tree/layout_direction.rs`.)
"""

from __future__ import annotations

import tess_re


def window() -> tess_re.Window:
    w = tess_re.Window(400, 300, "rtl scroll")
    w.root.set(padding=0, gap=0)
    return w


def strip_view(
    w: tess_re.Window, orientation: str = "horizontal", **props: object
) -> tuple[tess_re.Node, list[tess_re.Node]]:
    """A 100 by 50 view over a 400 wide strip of four 100 wide boxes (the strip itself runs
    left to right, so box 0 is its left end whatever the view's direction)."""
    view = w.create("scroll_view", width=100, height=50, orientation=orientation, **props)
    strip = w.create("box", width=400, height=50, flex_shrink=0, flex_direction="horizontal", direction="ltr")
    boxes = [w.create("box", width=100, height=50, flex_shrink=0, focusable=True) for _ in range(4)]
    for box in boxes:
        strip.add_child(box)
    view.add_child(strip)
    w.root.add_child(view)
    w.advance(0)
    return view, boxes


def left(box: tess_re.Node, view: tess_re.Node) -> float:
    """Where `box` is drawn, relative to the view's left edge."""
    return box.get("layout_x") - view.get("layout_x")


def test_a_left_to_right_view_starts_at_its_left_edge() -> None:
    w = window()
    view, boxes = strip_view(w)
    assert view.get("scroll_offset") == 0.0
    assert [left(box, view) for box in boxes] == [0, 100, 200, 300]
    view.set(scroll_offset=120)
    assert left(boxes[0], view) == -120


def test_an_rtl_view_starts_at_its_right_edge() -> None:
    w = window()
    view, boxes = strip_view(w, direction="rtl")
    assert view.get("resolved_direction") == "rtl"
    assert view.get("scroll_offset") == 0.0
    # Offset 0: the strip's right end is the view's right edge.
    assert [left(box, view) for box in boxes] == [-300, -200, -100, 0]
    # A positive offset is distance from the start, so it reveals what is further left.
    view.set(scroll_offset=120)
    assert [left(box, view) for box in boxes] == [-180, -80, 20, 120]
    view.set(scroll_offset=9999)
    assert view.get("scroll_offset") == 300.0
    assert left(boxes[0], view) == 0


def test_the_offset_from_the_start_survives_a_change_of_direction() -> None:
    w = window()
    view, boxes = strip_view(w)
    view.set(scroll_offset=100)
    assert left(boxes[0], view) == -100
    view.set(direction="rtl")
    w.advance(0)
    assert view.get("scroll_offset") == 100.0
    assert left(boxes[0], view) == -200
    view.set(direction=None)
    w.advance(0)
    assert view.get("scroll_offset") == 100.0
    assert left(boxes[0], view) == -100


def test_the_direction_of_a_scroll_view_is_its_own_in_a_nested_tree() -> None:
    w = window()
    # A column, so the two views stack at their own 100 by 50 (in a row they would shrink to
    # share the 100 px, and the strip would be 350 past the edge instead of 300).
    outer = w.create("box", width=100, height=100, direction="rtl", flex_direction="vertical")
    w.root.add_child(outer)
    inherits, own = (w.create("scroll_view", width=100, height=50, orientation="horizontal") for _ in range(2))
    own.set(direction="ltr")
    for view in (inherits, own):
        view.add_child(w.create("box", width=400, height=50, flex_shrink=0))
        outer.add_child(view)
    w.advance(0)
    assert left(inherits.children()[0], inherits) == -300
    assert left(own.children()[0], own) == 0


def test_the_wheel_moves_the_content_the_way_it_looks() -> None:
    # The simulated wheel is the offset's own sign in a left-to-right view (delta_x > 0 moves
    # the content left); the same gesture moves the content left in rtl too.
    for direction, start, expected in [(None, 150.0, 180.0), ("rtl", 150.0, 120.0)]:
        w = window()
        view, boxes = strip_view(w, direction=direction)
        view.set(scroll_offset=start)
        before = left(boxes[0], view)
        w.simulate("wheel", node=view, delta_x=30.0)
        assert view.get("scroll_offset") == expected, direction
        assert left(boxes[0], view) == before - 30, direction


def test_at_the_start_a_wheel_toward_the_start_goes_to_the_view_around_it() -> None:
    w = window()
    view, _ = strip_view(w, direction="rtl")
    # At offset 0 (the right edge) the content cannot move left, so nothing happens.
    w.simulate("wheel", node=view, delta_x=30.0)
    assert view.get("scroll_offset") == 0.0
    w.simulate("wheel", node=view, delta_x=-30.0)
    assert view.get("scroll_offset") == 30.0


def test_arrows_are_visual_and_home_end_are_logical() -> None:
    w = window()
    view, boxes = strip_view(w, direction="rtl")
    boxes[3].focus()
    w.simulate("key_down", key="arrow_left")
    assert view.get("scroll_offset") > 0.0, "Left shows more of what is on the left"
    before = left(boxes[0], view)
    w.simulate("key_down", key="arrow_right")
    assert left(boxes[0], view) < before or view.get("scroll_offset") == 0.0
    w.simulate("key_down", key="end")
    assert left(boxes[0], view) == 0
    w.simulate("key_down", key="home")
    assert left(boxes[0], view) == -300


def test_scroll_into_view_reaches_a_box_on_the_left() -> None:
    w = window()
    view, boxes = strip_view(w, direction="rtl")
    boxes[0].scroll_into_view()
    assert view.get("scroll_offset") == 300.0
    assert left(boxes[0], view) == 0
    boxes[3].scroll_into_view()
    assert view.get("scroll_offset") == 0.0
    assert left(boxes[3], view) == 0


def test_a_click_reaches_the_box_that_is_drawn_there() -> None:
    w = window()
    view, boxes = strip_view(w, direction="rtl")
    hits: list[int] = []
    for index, box in enumerate(boxes):
        box.on("click", lambda index=index: hits.append(index))
    x = view.get("layout_x") + 50
    y = view.get("layout_y") + 25
    w.simulate("click", x=x, y=y)
    assert hits == [3], "the right end is what shows at offset 0"
    view.set(scroll_offset=300)
    w.simulate("click", x=x, y=y)
    assert hits == [3, 0]


def test_a_vertical_view_is_untouched_by_direction() -> None:
    w = window()
    view = w.create("scroll_view", width=100, height=50, direction="rtl")
    content = w.create("box", width=100, height=400, flex_shrink=0)
    view.add_child(content)
    w.root.add_child(view)
    w.advance(0)
    top, x = content.get("layout_y"), content.get("layout_x")
    view.set(scroll_offset=100)
    w.advance(0)
    assert view.get("scroll_offset") == 100.0
    # Only the vertical axis moved: the content did not go sideways.
    assert content.get("layout_y") == top - 100
    assert content.get("layout_x") == x
