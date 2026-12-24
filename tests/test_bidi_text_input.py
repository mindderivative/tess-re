"""Mixed-direction text in a `text_input`: the order on screen, hit tests, highlight rectangles,
double-click and drag (gap N4). Positions are UTF-8 byte offsets; nothing needs a display.

No bundled face has Hebrew, so a Hebrew letter is drawn as the font's missing-glyph box: the
order, the direction and the places are the engine's.
"""

import pytest

from tess_re import Window

HE1 = "\u05e9\u05dc\u05d5\u05dd"
HE2 = "\u05e2\u05d5\u05dc\u05dd"
AR1 = "\u0645\u0631\u062d\u0628\u0627"
AR2 = "\u0639\u0627\u0644\u0645"


def field(text, **props):
    window = Window(width=600, height=200)
    window.root.set(padding=0)
    node = window.create("text_input", width=300, height=80 if "\n" in text else 30, text=text,
                         multiline="\n" in text, **props)
    window.root.add_child(node)
    node.focus()
    return window, node


def offsets(text):
    at = [0]
    for char in text:
        at.append(at[-1] + len(char.encode()))
    return at


def boxes(node, text):
    """Each character's rectangle, by its index."""
    at = offsets(text)
    found = {}
    for i, char in enumerate(text):
        if char != "\n":
            rects = node.text_rects(at[i], at[i + 1])
            assert len(rects) == 1, (i, char, rects)
            found[i] = rects[0]
    return found


def union(rects):
    """The stretches `(row, left, right)` that `rects` cover, touching ones joined."""
    out = []
    for x, y, width, _ in sorted(rects, key=lambda r: (round(r[1]), r[0])):
        if out and out[-1][0] == round(y) and x - out[-1][2] < 0.6:
            out[-1][2] = max(out[-1][2], x + width)
        else:
            out.append([round(y), x, x + width])
    return out


def assert_same(got, want, what):
    assert len(got) == len(want), (what, got, want)
    for a, b in zip(got, want):
        assert a[0] == b[0] and abs(a[1] - b[1]) < 0.6 and abs(a[2] - b[2]) < 0.6, (what, got, want)


# The text, and what is read from left to right on the screen.
ORDERS = [
    (f"{HE1} hello {HE2}", f"{HE2[::-1]} hello {HE1[::-1]}"),
    (f"{HE1} 123 {HE2}", f"{HE2[::-1]} 123 {HE1[::-1]}"),
    (f"{HE1} http://a.io/x?q=1 {HE2}", f"{HE2[::-1]} http://a.io/x?q=1 {HE1[::-1]}"),
    (f"{AR1} hello {AR2}", f"{AR2[::-1]} hello {AR1[::-1]}"),
    (f"{AR1} 123 {AR2}", f"{AR2[::-1]} 123 {AR1[::-1]}"),
    (f"abc {HE1} def", f"abc {HE1[::-1]} def"),
]


@pytest.mark.parametrize(("text", "screen"), ORDERS)
def test_characters_are_placed_in_bidi_order_and_a_hit_finds_them(text, screen):
    _, node = field(text)
    found = boxes(node, text)
    # (Arabic joins its letters, so a letter's box may be narrow, but the order holds.)
    assert "".join(text[i] for i in sorted(found, key=lambda i: found[i][0])) == screen
    at = offsets(text)
    for i, (x, y, width, height) in found.items():
        if width < 2:
            continue
        for part in (0.2, 0.8):
            assert node.offset_at(x + width * part, y + height / 2) in (at[i], at[i + 1]), (i, part)


@pytest.mark.parametrize("text", [
    f"{HE1} hello {HE2}",
    f"{HE1} 123 {HE2}.",
    f"abc {AR1} 12 def",
    f"{HE1} abc\n{HE2} 12 def",
    f"{HE1}\nab\n{HE2}",
    f"abc {HE1}\n{HE2}",
])
def test_the_highlight_is_exactly_the_selected_characters(text):
    _, node = field(text)
    at, found = offsets(text), boxes(node, text)
    for i in range(len(text)):
        for j in range(i + 1, len(text) + 1):
            if "\n" in text[i:j]:
                continue  # a selected line break adds its own mark, checked below
            want = union([found[k] for k in range(i, j)])
            assert_same(union(node.text_rects(at[i], at[j])), want, text[i:j])


def test_a_selected_line_break_shows_at_the_left_of_a_right_to_left_line():
    text = f"{HE1}\nab"
    _, node = field(text)
    found = boxes(node, text)
    left = min(found[i][0] for i in range(4))
    (x, _, width, _), = node.text_rects(8, 9)
    assert width > 1 and x + width <= left + 0.6


def click(window, x, y, times=1):
    # The input is the only child of a root with no padding: its coordinates are the window's.
    for _ in range(times):
        window.simulate("pointer_down", x=x, y=y)
        window.simulate("pointer_up", x=x, y=y)


@pytest.mark.parametrize(("text", "start", "end"), [
    (f"{HE1} hello {HE2}", 0, 4),
    (f"{HE1} hello {HE2}", 5, 10),
    (f"{HE1} 123 {HE2}", 9, 13),
    (f"abc {HE1} def", 4, 8),
    (f"{HE1} abc\n{HE2}", 0, 4),
])
def test_a_double_click_selects_the_word_under_it(text, start, end):
    window, node = field(text)
    x, y, width, height = boxes(node, text)[start + 1]
    click(window, x + width / 2, y + height / 2, times=2)
    at = offsets(text)
    assert node.get("selection") == (at[start], at[end])


@pytest.mark.parametrize("text", [f"{HE1} hello {HE2}", f"abc {HE1} def"])
def test_a_drag_across_a_direction_change_selects_between_its_two_ends(text):
    window, node = field(text)
    found, at = boxes(node, text), offsets(text)
    first, last = 1, len(text) - 2
    ends = []
    for i in (first, last):
        x, y, width, height = found[i]
        # A quarter in from the edge the character starts at.
        inside = x + width * (0.75 if "\u0590" <= text[i] <= "\u08ff" else 0.25)
        ends.append((inside, y + height / 2))
    window.simulate("pointer_down", x=ends[0][0], y=ends[0][1])
    window.simulate("pointer_move", x=ends[1][0], y=ends[1][1])
    window.simulate("pointer_up", x=ends[1][0], y=ends[1][1])
    low, high = node.get("selection")
    assert (low, high) == (at[first], at[last])
    want = union([found[i] for i in range(first, last)])
    assert_same(union(node.text_rects(low, high)), want, "the drag")


def test_the_caret_at_the_first_letter_of_a_line_is_on_that_line():
    text = f"{HE1}\nab"
    _, node = field(text)
    first = node.text_rects(0, 2)[0]
    node.set(selection=(0, 0))
    x, y, _, _ = node.caret_rect()
    assert abs(y - first[1]) < 1.5 and abs(x - (first[0] + first[2])) < 2.0
