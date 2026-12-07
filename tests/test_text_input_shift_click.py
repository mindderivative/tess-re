"""Shift+click in a `text_input`: the click keeps the selection's anchor (the caret when nothing is
selected) and moves the head to the clicked offset; it is no part of a double click, and a drag after it
goes on from the same anchor. Headless, through `Window.simulate`."""

from tess_re import Window

from helpers import add

TEXT = "hello world"


def scene():
    window = Window(width=400, height=100)
    window.root.set(padding=0)
    field = add(window, "text_input", text=TEXT, width=300, height=24)
    window.advance(16)
    return window, field


def click(window, field, x, **mods):
    window.simulate("pointer_down", node=field, x=x, y=12, **mods)
    window.simulate("pointer_up", node=field, x=x, y=12, **mods)


def test_a_plain_click_places_the_caret_and_selects_nothing():
    window, field = scene()
    click(window, field, 40)
    start, end = field.get("selection")
    assert start == end and 0 < start < len(TEXT)


def test_shift_click_extends_from_the_caret_to_the_click():
    window, field = scene()
    click(window, field, 40)
    caret = field.get("selection")[0]
    click(window, field, 290, shift=True)
    assert field.get("selection") == (caret, len(TEXT))
    assert field.get("text") == TEXT


def test_shift_click_keeps_the_anchor_when_the_head_crosses_it():
    window, field = scene()
    click(window, field, 40)
    caret = field.get("selection")[0]
    click(window, field, 290, shift=True)
    click(window, field, 1, shift=True)
    assert field.get("selection") == (caret, 0)
    click(window, field, 290, shift=True)
    assert field.get("selection") == (caret, len(TEXT))


def test_shift_click_in_an_unfocused_input_extends_from_its_caret():
    window, field = scene()
    field.set(selection=(3, 3))
    click(window, field, 290, shift=True)
    assert field.get("selection") == (3, len(TEXT))


def test_shift_click_keeps_the_anchor_of_a_selection_made_by_dragging():
    window, field = scene()
    field.set(selection=(2, 5))
    click(window, field, 290, shift=True)
    assert field.get("selection") == (2, len(TEXT))


def test_two_shift_clicks_on_one_spot_do_not_select_a_word():
    window, field = scene()
    field.set(selection=(0, 0))
    click(window, field, 60, shift=True)
    click(window, field, 60, shift=True)
    start, end = field.get("selection")
    assert start == 0, "the anchor stayed where it was"
    assert 0 < end < len(TEXT)


def test_a_drag_after_a_shift_click_goes_on_from_the_same_anchor():
    window, field = scene()
    field.set(selection=(4, 4))
    window.simulate("pointer_down", node=field, x=60, y=12, shift=True)
    window.simulate("pointer_move", node=field, x=290, y=12, shift=True)
    assert field.get("selection") == (4, len(TEXT))
    window.simulate("pointer_move", node=field, x=1, y=12, shift=True)
    assert field.get("selection") == (4, 0)
    window.simulate("pointer_up", node=field, x=1, y=12, shift=True)


def test_without_shift_a_click_collapses_the_selection_as_before():
    window, field = scene()
    field.set(selection=(2, 8))
    click(window, field, 40)
    start, end = field.get("selection")
    assert start == end
