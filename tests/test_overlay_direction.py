"""Logical layer placement: `start`, `end` and the start and end corners follow the anchor's direction.

In `"rtl"` the start of an anchor is its right side and an offset's +x goes left; `left`, `right`
and the four physical corners never change. A left-to-right scene is unchanged.
"""

import pytest

import tess_re

W, H = 400, 300


def scene(direction, anchor_x=100, anchor_y=100, **layer_args):
    window = tess_re.Window(W, H, "overlay direction")
    window.root.set(padding=0, gap=0)
    anchor = window.create(
        "box",
        position="absolute",
        x=anchor_x,
        y=anchor_y,
        width=60,
        height=30,
        direction=direction,
    )
    window.root.add_child(anchor)
    layer = window.create("box", width=20, height=10)
    window.show_layer(layer, anchor=anchor, **layer_args)
    window.advance(16)
    return layer


def at(layer):
    return (layer.get("layout_x"), layer.get("layout_y"))


@pytest.mark.parametrize(
    "logical, physical",
    [
        ("start", "left"),
        ("end", "right"),
        ("top_start", "top_left"),
        ("top_end", "top_right"),
        ("bottom_start", "bottom_left"),
        ("bottom_end", "bottom_right"),
    ],
)
def test_left_to_right_is_the_physical_name(logical, physical):
    a = scene("ltr", placement=logical, offset=(4, 3))
    b = scene("ltr", placement=physical, offset=(4, 3))
    assert at(a) == at(b)
    assert a.get("layer_placement") == logical
    assert b.get("layer_placement") == physical


def test_left_to_right_sides_are_unchanged():
    assert at(scene("ltr", placement="start")) == (80, 100)
    assert at(scene("ltr", placement="end")) == (160, 100)


def test_right_to_left_mirrors_the_sides_and_the_offset():
    assert at(scene("rtl", placement="start")) == (160, 100)
    assert at(scene("rtl", placement="end")) == (80, 100)
    # +x of the offset is toward the end, which is left; +y is down.
    assert at(scene("rtl", placement="end", offset=(5, 3))) == (75, 103)
    assert at(scene("ltr", placement="end", offset=(5, 3))) == (165, 103)


@pytest.mark.parametrize(
    "placement, expected",
    [
        # The layer is 20 x 10, so its top-left is its center less (10, 5).
        ("top_start", (160 - 10, 100 - 5)),
        ("top_end", (100 - 10, 100 - 5)),
        ("bottom_start", (160 - 10, 130 - 5)),
        ("bottom_end", (100 - 10, 130 - 5)),
    ],
)
def test_right_to_left_mirrors_the_corners(placement, expected):
    assert at(scene("rtl", placement=placement)) == expected


@pytest.mark.parametrize("direction", ["ltr", "rtl"])
def test_physical_names_ignore_the_direction(direction):
    assert at(scene(direction, placement="left")) == (80, 100)
    assert at(scene(direction, placement="right")) == (160, 100)
    assert at(scene(direction, placement="top_right")) == (160 - 10, 100 - 5)
    assert at(scene(direction, placement="bottom_left")) == (100 - 10, 130 - 5)
    # A physical placement's offset is physical too.
    assert at(scene(direction, placement="right", offset=(5, 0))) == (165, 100)


def test_right_to_left_still_flips_near_the_window_edge():
    # The anchor's right edge is at the window's right edge, so `start` (its right) has no room
    # and the layer flips to the left, which `layer_placement` reports as `end`.
    layer = scene("rtl", anchor_x=340, placement="start")
    assert layer.get("layer_placement") == "end"
    assert at(layer) == (320, 100)
    # In ltr the same anchor has room on its left.
    layer = scene("ltr", anchor_x=340, placement="start")
    assert layer.get("layer_placement") == "start"
    assert at(layer) == (320, 100)
