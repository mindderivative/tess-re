"""`anchor_align` on an anchored node, and logical `layer_align` on a layer.

Below or above its anchor a node lines up with the anchor's `"start"`, `"center"` or `"end"` edge, which
are logical: the start of an anchor that resolves to `"rtl"` is its right edge. `"left"` and `"right"` are
the physical edges. Beside the anchor the aligned axis is vertical and no direction moves it. A
left-to-right scene is what it always was. The node is placed in the layout pass, so it is exact in the
first frame after the anchor's layout.
"""

import pytest

import tess_re

W, H = 400, 300
# The anchor: x 100..160, y 100..130. The node is 20 x 10.
LEFT_EDGE, MIDDLE, RIGHT_EDGE = 100, 120, 140


def scene(direction, **node):
    window = tess_re.Window(W, H, "anchor align")
    window.root.set(padding=0, gap=0)
    anchor = window.create(
        "box", position="absolute", x=100, y=100, width=60, height=30, direction=direction
    )
    window.root.add_child(anchor)
    badge = window.create("box", width=20, height=10, anchor=anchor, **node)
    window.root.add_child(badge)
    window.advance(16)
    return window, anchor, badge


def at(node):
    return (node.get("layout_x"), node.get("layout_y"))


@pytest.mark.parametrize(
    "align, ltr_x, rtl_x",
    [
        ("start", LEFT_EDGE, RIGHT_EDGE),
        ("end", RIGHT_EDGE, LEFT_EDGE),
        ("center", MIDDLE, MIDDLE),
        ("left", LEFT_EDGE, LEFT_EDGE),
        ("right", RIGHT_EDGE, RIGHT_EDGE),
    ],
)
@pytest.mark.parametrize("placement", ["below", "above"])
def test_the_horizontal_axis_follows_the_anchors_direction(placement, align, ltr_x, rtl_x):
    _, _, ltr = scene("ltr", placement=placement, anchor_align=align)
    _, _, rtl = scene("rtl", placement=placement, anchor_align=align)
    assert at(ltr)[0] == ltr_x
    assert at(rtl)[0] == rtl_x
    assert at(ltr)[1] == at(rtl)[1] == (130 if placement == "below" else 90)


def test_the_default_is_start_and_a_left_to_right_scene_is_unchanged():
    _, _, plain = scene("ltr", placement="below")
    _, _, start = scene("ltr", placement="below", anchor_align="start")
    assert at(plain) == at(start) == (LEFT_EDGE, 130)
    assert plain.get("anchor_align") == "start"


@pytest.mark.parametrize(
    "align, y",
    [("start", 100), ("left", 100), ("center", 110), ("end", 120), ("right", 120)],
)
def test_beside_the_anchor_the_vertical_axis_aligns_and_no_direction_moves_it(align, y):
    _, _, ltr = scene("ltr", placement="end", anchor_align=align)
    _, _, rtl = scene("rtl", placement="end", anchor_align=align)
    assert at(ltr) == (160, y)
    assert at(rtl) == (80, y)  # "end" is the left side of an rtl anchor


def test_a_point_placement_ignores_it():
    _, _, a = scene("rtl", placement="top_end", anchor_align="end")
    _, _, b = scene("rtl", placement="top_end")
    assert at(a) == at(b)


def test_it_is_placed_in_the_first_layout_pass_and_follows_a_change():
    window, anchor, badge = scene("rtl", placement="below", anchor_align="start")
    assert at(badge)[0] == RIGHT_EDGE
    badge.set(anchor_align="end")
    window.advance(16)
    assert at(badge)[0] == LEFT_EDGE and badge.get("anchor_align") == "end"
    # The anchor's direction decides, so a change of it moves the node in the same pass.
    anchor.set(direction="ltr")
    window.advance(16)
    assert at(badge)[0] == RIGHT_EDGE


def test_it_needs_an_anchor_and_a_known_value():
    window = tess_re.Window(W, H, "anchor align")
    loose = window.create("box", width=20, height=10)
    window.root.add_child(loose)
    assert loose.get("anchor_align") is None
    with pytest.raises(ValueError, match="need an `anchor`"):
        loose.set(anchor_align="end")
    with pytest.raises(ValueError, match="need an `anchor`"):
        window.create("box", anchor_align="end")
    _, _, badge = scene("ltr", placement="below")
    for bad in ("middle", "", None, 3):
        with pytest.raises(ValueError):
            badge.set(anchor_align=bad)


def layer(direction, **args):
    window = tess_re.Window(W, H, "layer align")
    window.root.set(padding=0, gap=0)
    anchor = window.create(
        "box", position="absolute", x=100, y=100, width=60, height=30, direction=direction
    )
    window.root.add_child(anchor)
    node = window.create("box", width=20, height=10)
    window.show_layer(node, anchor=anchor, **args)
    window.advance(16)
    return node


@pytest.mark.parametrize(
    "align, ltr_x, rtl_x",
    [
        ("start", LEFT_EDGE, RIGHT_EDGE),
        ("end", RIGHT_EDGE, LEFT_EDGE),
        ("center", MIDDLE, MIDDLE),
        ("left", LEFT_EDGE, LEFT_EDGE),
        ("right", RIGHT_EDGE, RIGHT_EDGE),
    ],
)
def test_layer_align_is_logical_and_has_physical_names(align, ltr_x, rtl_x):
    assert layer("ltr", align=align).get("layout_x") == ltr_x
    node = layer("rtl", align=align)
    assert node.get("layout_x") == rtl_x
    assert node.get("layer_align") == align


def test_layer_align_can_be_set_on_a_shown_layer():
    node = layer("rtl", align="left")
    node.set(layer_align="start")
    assert node.get("layer_align") == "start"
    with pytest.raises(ValueError):
        node.set(layer_align="middle")
