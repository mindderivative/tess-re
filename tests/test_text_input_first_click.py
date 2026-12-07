"""The first click in a `text_input` that has not had the focus puts the caret where it was pressed.

An editor loads another file with `set(text=...)`, which leaves the caret at the end of the new
text and the scroll where the old text had it, and the first click then focuses the input. A
`focus` listener (a line-number gutter) reads `text_scroll`, `first_visible_line` and `line_rect`
right then, before the press has placed the caret, and those queries make the input follow its
caret: the text scrolled to the old caret under the pointer, the click landed on another line than
the one pressed, and the document jumped to it. The input must stay as painted until the press has
placed the caret, and then follow the caret as it always did. All headless: the click is
`Window.simulate`, the geometry is the node's own (`text_rects`, `line_rect`, `text_scroll`).
"""

import pytest

from tess_re import Window

WHITE = (255, 255, 255, 255)
BLACK = (0, 0, 0, 255)
OLD = "\n".join(f"alpha line {i:03d}" for i in range(120))
NEW = "\n".join(f"bravo row {i:03d} text" for i in range(150))
ONE_LINE_OLD = "abcdefghij" * 20
ONE_LINE_NEW = "klmnopqrst" * 25


def scene(text, **props):
    window = Window(width=300, height=300)
    window.root.set(fill=BLACK, padding=0)
    props = {
        "width": 200,
        "height": 120,
        "fill": WHITE,
        "caret_visible": False,
        "position": "absolute",
        "x": 0,
        "y": 0,
        **props,
    }
    field = window.create("text_input", text=text, **props)
    window.root.add_child(field)
    window.advance(16)
    return window, field


def editor(text, wrap, **props):
    """A multiline input with its scrollbar on, as a code editor has it."""
    return scene(text, multiline=True, wrap=wrap, scrollbar_show="always", **props)


def settle(window):
    for _ in range(30):
        window.advance(16)


def scroll_y(field):
    return field.get("text_scroll")[1]


def like_a_gutter(field):
    """What a line-number gutter does on `focus`: reads where the text is scrolled and where every
    visible line is. Returns the scrolls it saw."""
    seen = []

    def refresh(_event):
        seen.append(scroll_y(field))
        first, last = field.get("first_visible_line"), field.get("last_visible_line")
        for line in range(first, min(field.get("line_count"), last + 1)):
            field.line_rect(line)

    field.on("focus", refresh)
    return seen


def line_start(text, line):
    return sum(len(row) + 1 for row in text.split("\n")[:line])


def point_in(field, offset):
    """A point a quarter of the way into the character at `offset`: a click there puts the caret
    before it."""
    x, y, width, height = field.text_rects(offset, offset + 1)[0]
    return x + width * 0.25, y + height / 2


def click_character(window, field, offset):
    x, y = point_in(field, offset)
    window.simulate("click", node=field, x=x, y=y)


def scrolled_editor_with_new_text(wrap):
    """An editor whose text was scrolled down by the wheel and then replaced by a longer one, as a
    load does, with no focus anywhere."""
    window, field = editor(OLD, wrap)
    window.simulate("wheel", node=field, delta_y=1000)
    settle(window)
    assert scroll_y(field) > 100, "the old text is scrolled"
    field.set(text=NEW)
    window.advance(16)
    assert field.get("focused") is False
    assert field.get("selection") == (len(NEW), len(NEW)), "the caret is at the end of the new text"
    assert scroll_y(field) > 100, "and the scroll is what the old text had"
    return window, field


@pytest.mark.parametrize("wrap", ["word", "none"])
@pytest.mark.parametrize("gutter", [False, True], ids=["plain", "focus listener reads the scroll"])
def test_the_first_click_after_new_text_lands_on_the_line_pressed(wrap, gutter):
    window, field = scrolled_editor_with_new_text(wrap)
    seen = like_a_gutter(field) if gutter else []
    before = scroll_y(field)
    line = field.get("first_visible_line") + 3
    offset = line_start(NEW, line) + 4
    click_character(window, field, offset)
    assert field.get("focused") is True
    assert field.get("selection") == (offset, offset), "the caret is on the character pressed"
    assert scroll_y(field) == pytest.approx(before, abs=0.5), "the text did not jump"
    if gutter:
        assert seen and seen[0] == pytest.approx(before, abs=0.5), "the focus listener saw it as painted"

    # The input follows its caret again from here on.
    field.set(selection=(0, 0))
    window.advance(16)
    assert scroll_y(field) == pytest.approx(0.0, abs=1.0)


@pytest.mark.parametrize("wrap", ["word", "none"])
def test_a_click_in_an_input_that_has_the_focus_lands_on_the_line_pressed(wrap):
    """What worked all along: the same load, in an input that already had the focus."""
    window, field = editor(OLD, wrap)
    field.focus()
    window.simulate("wheel", node=field, delta_y=1000)
    settle(window)
    field.set(text=NEW)
    window.advance(16)
    line = field.get("first_visible_line") + 3
    offset = line_start(NEW, line) + 4
    like_a_gutter(field)
    click_character(window, field, offset)
    assert field.get("selection") == (offset, offset)


@pytest.mark.parametrize("gutter", [False, True], ids=["plain", "focus listener reads the scroll"])
def test_the_first_click_in_a_scrolling_single_line_input_lands_on_the_character_pressed(gutter):
    window, field = scene(ONE_LINE_OLD, width=100, height=30, multiline=False, overflow="scroll")
    field.set(text=ONE_LINE_NEW)
    window.advance(16)
    assert field.get("focused") is False
    if gutter:
        like_a_gutter(field)
    click_character(window, field, 5)
    assert field.get("selection") == (5, 5)
    assert field.get("text_scroll")[0] == pytest.approx(0.0, abs=1.0), "it shows what was pressed: the start"
