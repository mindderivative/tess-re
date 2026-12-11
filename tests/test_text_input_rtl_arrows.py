"""Direction PR 2: Left and Right in a `text_input` go by what is on screen when the text has a
right-to-left character (`Window.simulate("key_down", ...)`, positions `selection` as UTF-8 byte
offsets and `caret_rect()`; nothing needs a display).

The text is `abc `, the Hebrew word שלום (bytes 4..12, four letters of two bytes) and ` def`. It
is drawn `abc `, then the Hebrew letters from the right (ם ו ל ש), then ` def`, so Right walks
the caret across the screen: 1 2 3, then 4 (after the space), 10 8 6 inside the Hebrew, then 4
again (the Hebrew's right end: the same offset, the other side of it), then 13 14 15 16. Text
with no right-to-left character keeps the old character moves exactly.
"""

import pytest

from tess_re import Window

HEBREW = "\u05e9\u05dc\u05d5\u05dd"
MIXED = f"abc {HEBREW} def"
ARABIC = "abc \u0645\u0631\u062d\u0628\u0627 def"
WHITE = (255, 255, 255, 255)


def field(text, **props):
    window = Window(width=400, height=100)
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    node = window.create("text_input", width=300, height=30, text=text, fill=WHITE,
                         caret_visible=False, **props)
    window.root.add_child(node)
    node.focus()
    node.set(selection=(0, 0))
    return window, node


def press(window, key, **modifiers):
    window.simulate("key_down", key=key, **modifiers)


def place(node, cursor, anchor=None):
    # `selection` is (start, end) with start <= end: a backward selection (anchor after the cursor)
    # cannot be set from Python, so only forward ones are tested here; the Rust tests cover both.
    node.set(selection=(cursor if anchor is None else anchor, cursor))


def cursor(node):
    return node.get("selection")[1]


def walk(window, node, key, **modifiers):
    """Press `key` until the caret stops: the (offset, x) after each press."""
    stops = []
    for _ in range(60):
        before = (node.get("selection"), node.caret_rect())
        press(window, key, **modifiers)
        if (node.get("selection"), node.caret_rect()) == before:
            return stops
        stops.append((cursor(node), node.caret_rect()[0]))
    raise AssertionError(f"the caret did not stop: {stops}")


def test_right_walks_the_screen_left_to_right_through_the_hebrew():
    window, node = field(MIXED)
    stops = walk(window, node, "arrow_right")
    assert [offset for offset, _ in stops] == [1, 2, 3, 4, 10, 8, 6, 4, 13, 14, 15, 16]
    xs = [x for _, x in stops]
    assert xs == sorted(xs) and len(set(xs)) == len(xs), "every press moves the caret right"


def test_left_walks_the_screen_right_to_left_through_the_hebrew():
    window, node = field(MIXED)
    place(node, len(MIXED.encode()))
    stops = walk(window, node, "arrow_left")
    assert [offset for offset, _ in stops] == [15, 14, 13, 12, 6, 8, 10, 12, 3, 2, 1, 0]
    xs = [x for _, x in stops]
    assert xs == sorted(xs, reverse=True) and len(set(xs)) == len(xs)


@pytest.mark.parametrize("text", [ARABIC, "\u0645\u0631\u062d\u0628\u0627", "a\u05d0b"])
def test_the_caret_crosses_arabic_and_hebrew_in_both_directions(text):
    window, node = field(text)
    walk(window, node, "arrow_left")  # to the left edge on screen, wherever the text starts
    right = walk(window, node, "arrow_right")
    left = walk(window, node, "arrow_left")
    assert right and len(right) == len(left)
    assert [x for _, x in right] == sorted(x for _, x in right)
    assert [x for _, x in left] == sorted((x for _, x in left), reverse=True)


def test_shift_extends_the_selection_from_its_anchor_by_the_screen():
    window, node = field(MIXED)
    seen = []
    for _ in range(5):
        press(window, "arrow_right", shift=True)
        seen.append(node.get("selection"))
    assert seen == [(0, 1), (0, 2), (0, 3), (0, 4), (0, 10)]
    press(window, "arrow_left", shift=True)
    assert node.get("selection") == (0, 12), "back over the Hebrew's left letter"


def test_a_selection_collapses_to_its_edge_on_screen():
    window, node = field(MIXED)
    # ל and ו (bytes 6..10) are drawn right to left: the end of the text order is on the left.
    place(node, 10, anchor=6)
    press(window, "arrow_left")
    assert node.get("selection") == (10, 10)
    place(node, 10, anchor=6)
    press(window, "arrow_right")
    assert node.get("selection") == (6, 6)
    # In the left-to-right part it is the start and the end of the selection, as before.
    place(node, 3, anchor=1)
    press(window, "arrow_left")
    assert node.get("selection") == (1, 1)


def test_ctrl_moves_by_words_on_the_screen():
    window, node = field(MIXED)
    by_character = len(walk(window, node, "arrow_right"))
    place(node, 0)
    words = walk(window, node, "arrow_right", ctrl=True)
    assert 2 <= len(words) < by_character
    assert [x for _, x in words] == sorted(x for _, x in words)
    back = walk(window, node, "arrow_left", ctrl=True)
    assert [x for _, x in back] == sorted((x for _, x in back), reverse=True)
    assert cursor(node) == 0


def test_the_caret_stops_between_clusters_not_inside_one():
    text = "e\u0301x \u05d0\u05b8\u05d1 e\u0301"  # é, a Hebrew letter with a vowel mark, é
    window, node = field(text)
    for key, start in (("arrow_right", 0), ("arrow_left", len(text.encode()))):
        place(node, start)
        for offset, _ in walk(window, node, key):
            assert not text.encode()[offset:].startswith(
                ("\u0301".encode(), "\u05b8".encode())
            ), offset


def test_text_with_no_right_to_left_character_moves_by_characters_as_before():
    text = "ab\U0001f600e\u0301c \u65e5\u672c x"
    window, node = field(text)
    data = text.encode()
    expected = [i for i in range(len(data) + 1) if (data[i:i + 1] or b"\x00")[0] & 0xC0 != 0x80]
    stops = [offset for offset, _ in walk(window, node, "arrow_right")]
    assert stops == expected[1:], "a character a press, a combining mark its own stop"
    back = [offset for offset, _ in walk(window, node, "arrow_left")]
    assert back == expected[-2::-1]
    press(window, "arrow_right", shift=True)
    press(window, "arrow_right", shift=True)
    assert node.get("selection") == (0, 2)
    press(window, "arrow_left")
    assert node.get("selection") == (0, 0)


def test_home_and_end_stay_the_logical_start_and_end():
    window, node = field(MIXED)
    place(node, 6)
    press(window, "end")
    assert cursor(node) == len(MIXED.encode())
    press(window, "home")
    assert cursor(node) == 0
