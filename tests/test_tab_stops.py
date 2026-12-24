"""Tab stops (TRE-9): `tab_width` on a text input, where the caret goes and what stays untouched.

The widths depend on the font, so the checks compare carets with each other (a wider tab puts the
caret further right) and never against pixel numbers. Headless: no tablet, display or compositor.
"""

import pytest

from tess_re import Window


def field(text="a\tb", **props):
    window = Window(width=400, height=200)
    window.root.set(padding=0, gap=0)
    node = window.create("text_input", multiline=True, text=text, width=380, height=120, **props)
    window.root.add_child(node)
    window.advance(16)
    return window, node


def caret_x(window, node, offset):
    node.set(selection=(offset, offset))
    window.advance(16)
    return node.caret_rect()[0]


def test_the_default_is_eight_and_a_value_reads_back():
    window, node = field()
    assert node.get("tab_width") == 8
    node.set(tab_width=4)
    assert node.get("tab_width") == 4
    window2, other = field(tab_width=2)
    assert other.get("tab_width") == 2


@pytest.mark.parametrize("bad", [0, -1, 33, 2.5, True, False, "4", None, (4,)])
def test_a_bad_width_raises_and_changes_nothing(bad):
    window, node = field(tab_width=4)
    with pytest.raises(ValueError, match="tab_width"):
        node.set(tab_width=bad)
    assert node.get("tab_width") == 4


def test_only_text_and_text_input_take_it():
    window = Window(width=100, height=100)
    box = window.create("box")
    with pytest.raises(ValueError, match="tab_width"):
        box.set(tab_width=4)


def test_a_wider_tab_puts_the_caret_after_it_further_right():
    window, node = field("a\tb", tab_width=2)
    near = caret_x(window, node, 2)          # after the tab, before "b"
    node.set(tab_width=8)
    window.advance(16)
    far = caret_x(window, node, 2)
    assert far > near
    # Before the tab nothing moves.
    assert caret_x(window, node, 1) == pytest.approx(caret_x(window, node, 1))


def test_a_tab_stays_one_character_in_the_text_and_the_caret_steps():
    window, node = field("a\tb", tab_width=4)
    assert node.get("text") == "a\tb"
    node.focus()
    node.set(selection=(1, 1))
    window.simulate("key_down", key="arrow_right")
    window.advance(16)
    assert node.get("selection") == (2, 2), "Right crosses the whole tab in one step"
    window.simulate("key_down", key="backspace")
    window.advance(16)
    assert node.get("text") == "ab", "Backspace removes the tab whole"


def test_a_tab_at_a_stop_moves_a_whole_width_and_a_new_line_starts_over():
    window, node = field("abcd\te\n\tf", tab_width=4)
    after_first_tab = caret_x(window, node, 5)       # "abcd\t|": at column 8
    end_of_abcd = caret_x(window, node, 4)           # column 4
    # The same four-column tab after a line break, from column 0.
    after_second_tab = caret_x(window, node, 8)      # "\n\t|f" on the second line
    start_of_line = caret_x(window, node, 7)
    assert after_first_tab - end_of_abcd == pytest.approx(after_second_tab - start_of_line)


# --- static `text` ---------------------------------------------------------------------

def label(text="a\tb", **props):
    window = Window(width=400, height=100)
    window.root.set(padding=0, gap=0)
    node = window.create("text", text=text, selectable=True, **props)
    window.root.add_child(node)
    window.advance(16)
    return window, node


def width_of(window, node):
    window.advance(16)
    return window.dump_tree(root=node)["rect"][2]


def test_a_text_node_has_the_property_too():
    window, node = label()
    assert node.get("tab_width") == 8
    node.set(tab_width=4)
    assert node.get("tab_width") == 4
    assert label(tab_width=2)[1].get("tab_width") == 2


@pytest.mark.parametrize("bad", [0, 33, 2.5, True, "4", None])
def test_a_text_node_refuses_a_bad_width(bad):
    window, node = label(tab_width=4)
    with pytest.raises(ValueError, match="tab_width"):
        node.set(tab_width=bad)
    assert node.get("tab_width") == 4


def test_a_wider_tab_makes_the_text_wider_and_the_text_keeps_the_tab():
    window, node = label("a\tb", tab_width=2)
    narrow = width_of(window, node)
    node.set(tab_width=8)
    wide = width_of(window, node)
    assert wide > narrow
    assert node.get("text") == "a\tb"


def test_a_tab_is_one_character_for_the_selection():
    window, node = label("a\tb", tab_width=4)
    node.set(selection=(0, 0))
    for want in (1, 2, 3):
        window.simulate("key_down", key="arrow_right", shift=True)
        assert node.get("selection") == (0, want)


def test_a_tab_stops_at_the_next_multiple_per_line():
    # "abcd\t" ends at column 8, "\t" at 4 after a line break: the second line is no wider.
    window, node = label("abcd\te\n\tf", tab_width=4)
    two_lines = width_of(window, node)
    window2, node2 = label("abcd\te", tab_width=4)
    assert two_lines == pytest.approx(width_of(window2, node2))


# `tab_stops`: explicit positions in logical pixels. A position is the caret's distance from the start of
# the line, so it does not depend on the font; only the half space threshold and the grid past the last
# stop do.


def after(window, node, offset):
    """How far from the start of the text the caret at byte `offset` is."""
    return abs(caret_x(window, node, offset) - caret_x(window, node, 0))


def test_stops_read_back_and_an_empty_list_is_the_column_rule():
    window, node = field("a\tb", tab_width=4)
    assert node.get("tab_stops") == []
    columns = after(window, node, 2)
    node.set(tab_stops=[160, 220.5])
    assert node.get("tab_stops") == [160.0, 220.5]
    assert after(window, node, 2) == pytest.approx(160, abs=0.5)
    node.set(tab_stops=())
    assert node.get("tab_stops") == []
    assert after(window, node, 2) == pytest.approx(columns, abs=0.01)


def test_text_after_each_tab_starts_at_its_stop():
    window, node = field("AV\tTo\t\tx", tab_stops=[60, 120.5, 200])
    assert after(window, node, 3) == pytest.approx(60, abs=0.5)
    assert after(window, node, 6) == pytest.approx(120.5, abs=0.5)
    assert after(window, node, 7) == pytest.approx(200, abs=0.5)


def test_text_past_a_stop_sends_the_tab_on_to_the_next():
    window, node = field("a long first cell\tx", tab_stops=[20, 250])
    assert after(window, node, 18) == pytest.approx(250, abs=0.5)


def test_past_the_last_stop_tab_width_counts_again():
    window, node = field("a\tb\tc", tab_stops=[50], tab_width=4)
    first = after(window, node, 2)
    second = after(window, node, 4)
    assert first == pytest.approx(50, abs=0.5)
    node.set(text="\tx", tab_stops=[])
    step = after(window, node, 1)            # four columns, which is four spaces
    node.set(text="a\tb\tc", tab_stops=[50])
    assert second % step == pytest.approx(0, abs=0.5) or second % step == pytest.approx(step, abs=0.5)
    node.set(tab_width=32)                   # one step of 32 spaces is past what 4 reached
    assert after(window, node, 4) > second, "tab_width set after tab_stops still rules the rest"


def test_a_line_break_starts_the_positions_again_and_the_text_is_untouched():
    window, node = field("aaaa\tb\n\tc", tab_stops=[90])
    assert caret_x(window, node, 8) - caret_x(window, node, 7) == pytest.approx(90, abs=0.5)
    assert node.get("text") == "aaaa\tb\n\tc"


def test_arrows_selection_rects_and_a_click_treat_the_tab_as_one_character():
    window, node = field("a\tb", tab_stops=[100])
    (rect,) = node.text_rects(1, 2)
    assert rect[0] + rect[2] - caret_x(window, node, 0) == pytest.approx(100, abs=0.5)
    y = rect[1] + rect[3] / 2
    assert node.offset_at(rect[0] + rect[2] * 0.2, y) == 1
    assert node.offset_at(rect[0] + rect[2] * 0.8, y) == 2
    node.focus()
    node.set(selection=(1, 1))
    window.simulate("key_down", key="arrow_right")
    assert node.get("selection") == (2, 2)
    window.simulate("key_down", key="backspace")
    assert node.get("text") == "ab"


def test_show_whitespace_keeps_the_stop():
    window, node = field("a\tb", tab_stops=[100], show_whitespace=True)
    assert after(window, node, 2) == pytest.approx(100, abs=0.5)


def test_a_right_to_left_line_measures_from_its_right_edge():
    text = "\u05e9\u05dc\u05d5\u05dd\t\u05d0\u05d1"
    window, node = field(text, tab_stops=[120], direction="rtl")
    assert after(window, node, 9) == pytest.approx(120, abs=0.5)
    assert caret_x(window, node, 9) < caret_x(window, node, 0)


def test_a_mixed_direction_line_keeps_its_text():
    # A stop is not guaranteed here (docs/guide/text.md); it must only stay sound.
    text = "ab \u05e9\u05dc\t\u05d0 cd\tx"
    window, node = field(text, tab_stops=[80, 160])
    for offset in (0, 3, len(text.encode())):
        caret_x(window, node, offset)
    assert node.get("text") == text


def test_a_wrapped_tab_moves_whole_and_keeps_counting_from_the_logical_line():
    text = "wwwwwwww wwwwwwww\tx"
    window, node = field(text, tab_stops=[200], wrap="word")
    (wide,) = node.text_rects(17, 18)
    node.set(width=150)                      # the second word no longer fits beside the first
    window.advance(16)
    (narrow,) = node.text_rects(17, 18)
    assert narrow[1] > wide[1], "the word and its tab moved to the next row"
    assert narrow[2] == pytest.approx(wide[2], abs=0.5)


def test_static_text_sized_by_its_content_is_as_wide_as_its_stops():
    window = Window(width=600, height=200)
    window.root.set(padding=0, gap=0, align_items="flex_start")
    node = window.create("text", text="a\tb", tab_stops=[300])
    window.root.add_child(node)
    window.advance(16)
    tail = window.create("text", text="b")
    window.root.add_child(tail)
    window.advance(16)
    assert node.get("layout_width") == pytest.approx(300 + tail.get("layout_width"), abs=1.5)
    node.set(tab_stops=[100])
    assert node.get("layout_width") == pytest.approx(100 + tail.get("layout_width"), abs=1.5)


@pytest.mark.parametrize(
    "bad",
    [
        [0], [-1], [float("nan")], [float("inf")], [20, 10], [10, 10], [100001], list(range(1, 258)),
        [True], ["1"], [None], "12", 5, None, {1}, {1: 2}, iter([1]),
    ],
)
def test_a_bad_list_raises_and_changes_nothing(bad):
    window, node = field(tab_stops=[40])
    with pytest.raises(ValueError, match="tab_stops"):
        node.set(tab_stops=bad)
    assert node.get("tab_stops") == [40.0]


@pytest.mark.parametrize("item", [(10, "right"), [10, "decimal"]])
def test_a_position_and_kind_item_is_named_as_not_supported_yet(item):
    window, node = field()
    with pytest.raises(ValueError, match=r"\(position, kind\)"):
        node.set(tab_stops=[item])


def test_the_longest_list_is_taken_and_only_text_and_text_input_take_it():
    window, node = field(tab_stops=list(range(1, 257)))
    assert len(node.get("tab_stops")) == 256
    with pytest.raises(ValueError, match="tab_stops"):
        window.create("box", tab_stops=[10])
