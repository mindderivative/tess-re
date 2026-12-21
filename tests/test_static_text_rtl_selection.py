"""Shift+Left and Shift+Right in a selectable static `text` go by what is on screen when the text
has a right-to-left character (`Window.simulate("key_down", ...)`; the `selection` property is
(anchor, moving end) as UTF-8 byte offsets; nothing needs a display).

The text is `abc `, the Hebrew word שלום (bytes 4..12) and ` def`, drawn `abc `, the Hebrew letters
from the right, ` def`. Shift+Right from the start walks the moving end across the screen:
1 2 3 4, then 10 8 6 inside the Hebrew, then 4 again (the other side of the offset), then
13 14 15 16. Text with no right-to-left character keeps the character moves.
"""

from tess_re import Window

HEBREW = "\u05e9\u05dc\u05d5\u05dd"
MIXED = f"abc {HEBREW} def"
WHITE = (255, 255, 255, 255)


def label(text, **props):
    window = Window(width=400, height=100)
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    node = window.create("text", text=text, selectable=True, width=300, height=30, **props)
    window.root.add_child(node)
    node.set(selection=(0, 0))
    return window, node


def press(window, key, **modifiers):
    window.simulate("key_down", key=f"arrow_{key}", shift=True, **modifiers)


def walk(window, node, key, **modifiers):
    """Press Shift+`key` until the moving end stops: its offset after each press."""
    stops = []
    for _ in range(60):
        before = node.get("selection")
        press(window, key, **modifiers)
        if node.get("selection") == before:
            return stops
        stops.append(node.get("selection")[1])
    raise AssertionError(f"the selection did not stop: {stops}")


def test_shift_right_walks_the_screen_through_the_hebrew():
    window, node = label(MIXED)
    assert walk(window, node, "right") == [1, 2, 3, 4, 10, 8, 6, 4, 13, 14, 15, 16]
    assert node.get("selection")[0] == 0


def test_shift_left_in_hebrew_grows_toward_the_screen_left():
    window, node = label(HEBREW)
    press(window, "left")
    assert node.get("selection") == (0, 2)
    press(window, "left")
    assert node.get("selection") == (0, 4)
    press(window, "right")
    assert node.get("selection") == (0, 2)


def test_ctrl_shift_moves_by_word_on_the_screen():
    window, node = label(MIXED)
    by_character = len(walk(window, node, "right"))
    node.set(selection=(0, 0))
    words = walk(window, node, "right", ctrl=True)
    assert 2 <= len(words) < by_character


def test_text_with_no_rtl_character_moves_by_characters():
    window, node = label("plain latin text")
    assert walk(window, node, "right")[:3] == [1, 2, 3]
