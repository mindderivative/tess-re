"""Changing `wrap` on a scrolled multiline `text_input` keeps the line at the top of its view there
(it used to start again from the top and show the caret). A caret that stays in view stays; a
caret that the new layout pushes out of view is followed; a caret the view was already scrolled
away from is left alone. Headless: geometry from the node's own queries, input from
`Window.simulate`."""

import pytest

from tess_re import Window

LINES = [f"line {i} the quick brown fox jumps over the lazy dog" for i in range(40)]
TEXT = "\n".join(LINES)


def start_of(line):
    return sum(len(text) + 1 for text in LINES[:line])


def scene(**props):
    props = {"wrap": "none", **props}
    window = Window(width=300, height=300)
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    field = window.create(
        "text_input",
        text=TEXT,
        width=120,
        height=100,
        multiline=True,
        fill=(0, 0, 0, 255),
        caret_visible=False,
        position="absolute",
        x=0,
        y=0,
        **props,
    )
    window.root.add_child(field)
    window.advance(16)
    return window, field


def put_caret(field, line):
    field.focus()
    offset = start_of(line)
    field.set(selection=(offset, offset))


@pytest.mark.parametrize(("before", "wrap"), [("none", "word"), ("word", "none")])
def test_a_wrap_change_keeps_the_first_visible_line_and_a_visible_caret(before, wrap):
    window, field = scene(scrollbar_show="always", wrap=before)
    # Scrolled into the text with the caret on the first line that shows.
    window.simulate("wheel", node=field, delta_y=700)
    window.advance(1000)
    first = field.get("first_visible_line")
    assert first > 5
    put_caret(field, first)
    window.advance(16)
    assert field.get("first_visible_line") == first
    field.set(wrap=wrap)
    window.advance(16)
    assert field.get("first_visible_line") == first, "the line at the top is still the one at the top"
    top, _ = field.line_rect(first)
    assert -1 <= top <= 1, "and it starts at the top edge of the box"
    x, y, w, h = field.caret_rect()
    assert y >= -1 and y + h <= 101, "the caret that was in view still is"


def test_a_view_scrolled_away_from_the_caret_is_not_pulled_back_by_a_wrap_change():
    window, field = scene(scrollbar_show="always")
    # A focused input with the caret on line 5; a frame draws (the caret follow runs) before the wheel.
    put_caret(field, 5)
    window.snapshot()
    window.simulate("wheel", node=field, delta_y=1500)
    window.advance(1000)
    first = field.get("first_visible_line")
    assert first > 25, "scrolled to the end of the text, far from the caret on line 5"
    field.set(wrap="word")
    window.advance(16)
    assert field.get("first_visible_line") == first
    field.set(wrap="none")
    window.advance(16)
    assert field.get("first_visible_line") == first


def test_a_caret_the_new_layout_pushes_out_of_view_is_followed():
    window, field = scene()
    window.advance(16)
    put_caret(field, 4)
    window.advance(16)
    assert field.get("first_visible_line") == 0
    # Four lines down and in view when each line is one row; several rows each once it wraps.
    x, y, w, h = field.caret_rect()
    assert 0 <= y and y + h <= 101
    field.set(wrap="word")
    window.advance(16)
    x, y, w, h = field.caret_rect()
    assert y >= -1 and y + h <= 101, "the caret is brought back into the box"
    assert 0 < field.get("first_visible_line") <= 4
    # And typing afterwards follows as usual.
    put_caret(field, 30)
    window.advance(16)
    x, y, w, h = field.caret_rect()
    assert y >= -1 and y + h <= 101


def test_a_wrap_set_before_any_scroll_does_not_hold_the_view_at_the_top():
    window, field = scene(scrollbar_show="always")
    field.set(wrap="word")
    window.simulate("wheel", node=field, delta_y=1000)
    window.advance(1000)
    assert field.get("text_scroll")[1] > 100, "the wheel scrolled it and nothing pulled it back"
    window.advance(16)
    assert field.get("text_scroll")[1] > 100


def test_a_scroll_after_a_wrap_change_is_not_undone_by_it():
    window, field = scene(scrollbar_show="always")
    window.simulate("wheel", node=field, delta_y=500)
    window.advance(1000)
    field.set(wrap="word")
    window.simulate("wheel", node=field, delta_y=500)
    window.advance(1000)
    first = field.get("first_visible_line")
    window.advance(16)
    assert field.get("first_visible_line") == first


def test_the_caret_is_followed_after_a_wrap_set_on_a_field_that_never_scrolled():
    window, field = scene()
    field.set(wrap="word")
    put_caret(field, 30)
    window.advance(16)
    x, y, w, h = field.caret_rect()
    assert y >= -1 and y + h <= 101


def test_set_text_after_a_wrap_change_keeps_the_scroll_the_old_text_had():
    window, field = scene(scrollbar_show="always")
    window.simulate("wheel", node=field, delta_y=500)
    window.advance(1000)
    field.set(wrap="word")
    field.set(text=TEXT + "\nmore")
    window.advance(16)
    assert field.get("text_scroll")[1] > 0
