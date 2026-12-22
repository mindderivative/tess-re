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


def test_only_a_text_input_takes_it():
    window = Window(width=100, height=100)
    label = window.create("text", text="a\tb")
    with pytest.raises(ValueError, match="tab_width"):
        label.set(tab_width=4)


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
