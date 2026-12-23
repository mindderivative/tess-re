"""`link` in a `text_input`'s `style_spans`: it reads back, a Ctrl+click on it in an editable input
(a plain click in a `read_only` one) fires `link` with its `href`, the caret still goes where the
click was, a drag that selected text is not a click, and the span moves with the text. All
headless, through `Window.simulate`."""

import pytest

from tess_re import Window

BLACK = (0, 0, 0, 255)
DOCS = "https://example.com/docs"
TEXT = "Visit the docs now"
LINK = (10, 14)  # "docs"


def scene(text=TEXT, link=LINK, **props):
    window = Window(width=400, height=200)
    window.root.set(fill=BLACK, padding=0)
    props = {
        "width": 300,
        "height": 60,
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
    if link:
        field.set(style_spans=[(*link, {"link": DOCS, "underline": True})])
    window.advance(16)
    seen = []
    field.on("link", lambda event: seen.append(event.href))
    return window, field, seen


def point(field, offset):
    """The middle of the character at byte `offset`."""
    x, y, w, h = field.text_rects(offset, offset + 1)[0]
    return x + w / 2, y + h / 2


def click(window, field, offset, **modifiers):
    x, y = point(field, offset)
    window.advance(1000)  # not part of a multi-click run
    window.simulate("pointer_down", node=field, x=x, y=y, **modifiers)
    window.simulate("pointer_up", node=field, x=x, y=y, **modifiers)


def test_a_link_reads_back_and_a_bad_one_is_refused():
    _, field, _ = scene()
    assert field.get("style_spans") == [(10, 14, {"link": DOCS, "underline": True})]
    for bad in (3, None, ["x"]):
        with pytest.raises(ValueError, match="node property `style_spans`"):
            field.set(style_spans=[(0, 1, {"link": bad})])
    assert field.get("style_spans")[0][2]["link"] == DOCS


def test_a_ctrl_click_on_a_link_in_an_editable_input_fires_link_and_places_the_caret():
    window, field, seen = scene()
    click(window, field, 11, ctrl=True)
    assert seen == [DOCS]
    assert field.get("selection") in ((11, 11), (12, 12))


def test_a_plain_click_in_an_editable_input_only_places_the_caret():
    window, field, seen = scene()
    click(window, field, 11)
    assert seen == []
    assert field.get("selection") in ((11, 11), (12, 12))


def test_a_ctrl_click_off_the_link_fires_nothing():
    window, field, seen = scene()
    click(window, field, 2, ctrl=True)
    click(window, field, 16, ctrl=True)
    assert seen == []


def test_a_plain_click_in_a_read_only_input_fires_link():
    window, field, seen = scene(read_only=True)
    click(window, field, 11)
    assert seen == [DOCS]
    click(window, field, 2)
    assert seen == [DOCS]


def test_a_drag_that_selected_text_across_the_link_is_not_a_click():
    window, field, seen = scene(read_only=True)
    (x0, y0), (x1, y1) = point(field, 8), point(field, 12)
    window.simulate("pointer_down", node=field, x=x0, y=y0)
    window.simulate("pointer_move", node=field, x=x1, y=y1)
    window.simulate("pointer_up", node=field, x=x1, y=y1)
    assert seen == []
    assert field.get("selection") != (12, 12)


def test_the_link_moves_with_typing_and_the_click_follows_it():
    window, field, seen = scene()
    field.focus()
    field.set(selection=(0, 0))
    window.simulate("input", text=">> ")
    assert field.get("style_spans")[0][:2] == (13, 17)
    window.advance(16)
    click(window, field, 14, ctrl=True)
    assert seen == [DOCS]
    # The old place of the link is plain text now.
    click(window, field, 10, ctrl=True)
    assert seen == [DOCS]


def test_two_links_and_the_later_wins_where_they_overlap():
    window, field, seen = scene(link=None)
    field.set(style_spans=[(0, 5, {"link": "a"}), (3, 8, {"link": "b"})])
    window.advance(16)
    click(window, field, 1, ctrl=True)
    click(window, field, 4, ctrl=True)
    assert seen == ["a", "b"]
