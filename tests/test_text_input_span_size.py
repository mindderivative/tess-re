"""`font_size` and `font_family` in a `text_input`'s `style_spans`: the round trip, validation, a
taller row for a larger span, the caret, the selection rectangles and the click hit test with mixed
sizes, and the spans moving with typing and undo. All headless."""

import math

import pytest

import tess_re
from tess_re import Window

BLACK = (0, 0, 0, 255)
TEXT = "small BIG small\nsecond"
BIG = (6, 9)


def scene(text=TEXT, **props):
    window = Window(width=400, height=300)
    window.root.set(fill=BLACK, padding=0)
    props = {
        "width": 300,
        "height": 160,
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


def test_font_size_and_family_round_trip_and_clear():
    _, field = scene()
    spans = [(6, 9, {"font_size": 40.0, "font_family": "Roboto Mono", "weight": 700.0})]
    field.set(style_spans=spans)
    assert field.get("style_spans") == spans
    field.set(style_spans=[])
    assert field.get("style_spans") == []


@pytest.mark.parametrize(
    "style",
    [
        {"font_size": 0},
        {"font_size": -4},
        {"font_size": math.nan},
        {"font_size": math.inf},
        {"font_size": True},
        {"font_size": "big"},
        {"font_family": 3},
        {"font_family": None},
    ],
)
def test_a_bad_size_or_family_raises_and_changes_nothing(style):
    _, field = scene()
    field.set(style_spans=[(0, 1, {"font_size": 20})])
    with pytest.raises(ValueError, match="node property `style_spans`"):
        field.set(style_spans=[(0, 1, style)])
    assert field.get("style_spans") == [(0, 1, {"font_size": 20.0})]


def test_a_larger_span_makes_its_line_taller_and_moves_the_next_line_down():
    _, field = scene()
    y1_before = field.line_rect(1)[0]
    height0_before = field.line_rect(0)[1]
    field.set(style_spans=[(*BIG, {"font_size": 48})])
    y1_after, height1 = field.line_rect(1)
    height0_after = field.line_rect(0)[1]
    assert height0_after > height0_before * 1.5
    assert y1_after > y1_before + (height0_after - height0_before) * 0.9
    assert height1 == pytest.approx(field.line_rect(1)[1])
    field.set(style_spans=[])
    assert field.line_rect(0)[1] == pytest.approx(height0_before)


def test_a_smaller_span_does_not_shrink_the_line_below_the_inputs_own_size():
    _, field = scene()
    before = field.line_rect(0)[1]
    field.set(style_spans=[(*BIG, {"font_size": 8})])
    assert field.line_rect(0)[1] == pytest.approx(before, rel=0.2)


def test_the_selection_rectangles_and_the_caret_follow_mixed_sizes():
    _, field = scene()
    plain = field.text_rects(6, 9)[0]
    small_end = field.text_rects(0, 9)[0]
    field.set(style_spans=[(*BIG, {"font_size": 40})])
    big = field.text_rects(6, 9)[0]
    assert big[2] > plain[2] * 2, "wider glyphs, wider rectangle"
    assert big[3] > plain[3] * 1.5, "and a taller one"
    assert field.text_rects(0, 9)[0][2] > small_end[2]
    # The caret after the big word is as tall as the row and sits right of the big word.
    field.set(selection=(9, 9))
    x, _, _, h = field.caret_rect()
    assert x == pytest.approx(big[0] + big[2], abs=1.5)
    assert h >= plain[3]


def test_a_click_lands_on_the_right_offset_with_mixed_sizes():
    window, field = scene()
    field.set(style_spans=[(*BIG, {"font_size": 40})])
    window.advance(16)
    # Click the middle of the big "I" (offset 7..8): the caret goes to the nearer edge, 7 or 8.
    rect = field.text_rects(7, 8)[0]
    window.simulate("click", node=field, x=rect[0] + rect[2] * 0.25, y=rect[1] + rect[3] / 2)
    assert field.get("selection") == (7, 7)
    window.simulate("click", node=field, x=rect[0] + rect[2] * 0.75, y=rect[1] + rect[3] / 2)
    assert field.get("selection") == (8, 8)
    # A click in the small word after it.
    after = field.text_rects(11, 12)[0]
    window.simulate("click", node=field, x=after[0] + after[2] * 0.25, y=after[1] + after[3] / 2)
    assert field.get("selection") == (11, 11)


def test_a_larger_span_widens_the_text_so_the_following_word_moves_right():
    _, field = scene()
    x_before = field.text_rects(10, 15)[0][0]
    field.set(style_spans=[(*BIG, {"font_size": 40})])
    assert field.text_rects(10, 15)[0][0] > x_before + 20


def test_a_family_span_changes_the_width_of_its_range():
    window, field = scene(text="iiii wwww")
    before = field.text_rects(5, 9)[0][2]
    field.set(style_spans=[(5, 9, {"font_family": tess_re.MONOSPACE_FONT_FAMILY})])
    window.advance(16)
    rects = field.text_rects(5, 9)
    assert rects and rects[0][2] != pytest.approx(before, abs=0.5)


def key_input(window, text):
    window.advance(50)
    window.simulate("input", text=text)


def test_the_sized_span_moves_with_typing_and_back_with_undo():
    window = Window(width=400, height=300)
    window.root.set(fill=BLACK, padding=0)
    field = window.create(
        "text_input", width=300, height=160, text=TEXT, multiline=True, caret_visible=False, history=True
    )
    window.root.add_child(field)
    field.focus()
    field.set(style_spans=[(*BIG, {"font_size": 40, "font_family": "Roboto Mono"})], selection=(0, 0))
    key_input(window, "XY")
    assert field.get("style_spans") == [(8, 11, {"font_size": 40.0, "font_family": "Roboto Mono"})]
    # Typing inside the span grows it; the style keeps its size.
    field.set(selection=(9, 9))
    key_input(window, "z")
    assert field.get("style_spans")[0][:2] == (8, 12)
    assert field.undo()
    assert field.get("style_spans")[0] == (8, 11, {"font_size": 40.0, "font_family": "Roboto Mono"})
    assert field.undo()
    assert field.get("style_spans")[0][:2] == BIG
    assert field.redo()
    assert field.get("style_spans")[0][:2] == (8, 11)


def test_node_edit_is_one_undo_step_and_keeps_the_sized_span_on_its_text():
    window = Window(width=400, height=300)
    field = window.create("text_input", width=300, height=160, text=TEXT, multiline=True, history=True)
    window.root.add_child(field)
    field.set(style_spans=[(*BIG, {"font_size": 40})])
    field.edit([(0, 0, ">> "), (15, 15, "!")])
    assert field.get("style_spans")[0][:2] == (9, 12)
    assert field.undo()
    assert field.get("style_spans")[0][:2] == BIG
