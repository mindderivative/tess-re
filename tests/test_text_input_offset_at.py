"""`node.offset_at(x, y)` on a `text_input`: the byte offset a click at the point would put the caret
at, in the node's own coordinates (the ones `text_rects` and `caret_rect` use). Headless."""

import math

import pytest

from tess_re import Window

BLACK = (0, 0, 0, 255)


def scene(text="hello world\nsecond line", **props):
    window = Window(width=400, height=300)
    window.root.set(fill=BLACK, padding=0)
    props = {
        "width": 200,
        "height": 100,
        "multiline": True,
        "fill": BLACK,
        "caret_visible": False,
        "position": "absolute",
        "x": 0,
        "y": 0,
        "font_family": "Roboto",
        "font_size": 16,
        **props,
    }
    field = window.create("text_input", text=text, **props)
    window.root.add_child(field)
    window.advance(16)
    return window, field


def middle(field, start, end):
    x, y, w, h = field.text_rects(start, end)[0]
    return x + w / 2, y + h / 2


def test_a_point_on_a_character_gives_the_nearer_edge():
    _, field = scene()
    x, y, w, h = field.text_rects(4, 5)[0]
    assert field.offset_at(x + w * 0.25, y + h / 2) == 4
    assert field.offset_at(x + w * 0.75, y + h / 2) == 5


def test_it_agrees_with_text_rects_on_every_row():
    _, field = scene()
    for offset in (0, 3, 6, 12, 15, 20):
        x, y, w, h = field.text_rects(offset, offset + 1)[0]
        assert field.offset_at(x + 0.5, y + h / 2) == offset


def test_a_point_outside_the_text_gives_the_nearest_end():
    _, field = scene()
    _, y = middle(field, 0, 1)
    assert field.offset_at(-50, y) == 0
    assert field.offset_at(500, y) == 11
    _, y2 = middle(field, 12, 13)
    assert field.offset_at(500, y2) == 23


def test_an_empty_text_gives_zero():
    _, field = scene(text="")
    assert field.offset_at(10, 5) == 0


def test_it_is_the_offset_a_click_places_the_caret_at():
    window, field = scene()
    for offset in (2, 8, 14):
        x, y, w, h = field.text_rects(offset, offset + 1)[0]
        px, py = x + w * 0.9, y + h / 2
        expected = field.offset_at(px, py)
        window.advance(1000)
        window.simulate("pointer_down", node=field, x=px, y=py)
        window.simulate("pointer_up", node=field, x=px, y=py)
        assert field.get("selection") == (expected, expected)


def test_mixed_sizes_a_fold_and_a_wrap_are_followed():
    _, field = scene(text="aaa BIG bbb ccc ddd eee fff ggg hhh", width=120)
    field.set(style_spans=[(4, 7, {"font_size": 40})])
    x, y, w, h = field.text_rects(5, 6)[0]
    assert field.offset_at(x + 1, y + h / 2) == 5
    # A wrapped row: the last characters are on a later row, still found.
    n = len("aaa BIG bbb ccc ddd eee fff ggg hhh")
    x, y, w, h = field.text_rects(n - 1, n)[0]
    assert field.offset_at(x + 1, y + h / 2) == n - 1
    field.set(folded_ranges=[(8, 15)])
    x, y, w, h = field.text_rects(0, 1)[0]
    assert field.offset_at(x + 1, y + h / 2) == 0


def test_multibyte_text_gives_byte_offsets_on_character_boundaries():
    _, field = scene(text="a\u00e9\U0001f600b")
    boundaries = {0, 1, 3, 7, 8}
    seen = {field.offset_at(x / 2, 8) for x in range(0, 400)}
    assert seen <= boundaries
    assert {0, 8} <= seen


@pytest.mark.parametrize("point", [(math.nan, 0), (0, math.inf), (-math.inf, 1)])
def test_a_point_that_is_not_finite_is_refused(point):
    _, field = scene()
    with pytest.raises(ValueError, match="finite"):
        field.offset_at(*point)


def test_only_a_text_input_has_it():
    window, _ = scene()
    other = window.create("box")
    window.root.add_child(other)
    with pytest.raises(ValueError):
        other.offset_at(1, 1)
