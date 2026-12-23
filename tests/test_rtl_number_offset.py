"""Right-to-left text with a number between words stays inside its field (tess-ui's D report).

The report: in `App(direction="rtl")` a Hebrew word, a number and a Hebrew word in one text input
(Roboto 16 dp, line height 1.5, width 300, height 40, no wrap) started about 4 dp to the left of the
field, "as if scrolled"; the same text without the number started at 0. This measures it.
"""

from __future__ import annotations

import pytest

import tess_re

HEBREW = "\u05e9\u05dc\u05d5\u05dd 123 \u05e2\u05d5\u05dc\u05dd"
ARABIC = "\u0645\u0631\u062d\u0628\u0627 123 \u0639\u0627\u0644\u0645"


def measure(text: str, overflow: str | None) -> tuple[float, float, list[tuple[float, float, float, float]]]:
    window = tess_re.Window(600, 300, "rtl number")
    window.root.set(direction="rtl", padding=0, gap=0)
    column = window.create("box", flex_direction="vertical", width="100%")
    window.root.add_child(column)
    field = window.create(
        "text_input",
        text=text,
        font_family="Roboto",
        font_weight=400,
        font_size=16,
        line_height=1.5,
        width=300,
        height=40,
        overflow=overflow,
    )
    column.add_child(field)
    window.advance(16)
    first_end = text.index(" ")
    number = text.index("123")
    last = number + 4
    parts = [
        field.text_rects(0, len(text[:first_end].encode()))[0],
        field.text_rects(len(text[:number].encode()), len(text[: number + 3].encode()))[0],
        field.text_rects(len(text[:last].encode()), len(text.encode()))[0],
    ]
    return field.get("layout_width"), field.get("layout_x"), parts


@pytest.mark.parametrize("overflow", [None, "scroll"])
@pytest.mark.parametrize("text", [HEBREW, ARABIC], ids=["hebrew", "arabic"])
def test_a_number_between_right_to_left_words_starts_inside_the_field(
    text: str, overflow: str | None
) -> None:
    """Every part lies inside the field and the text starts at its right edge, as tess-ui's
    `test_a_text_with_a_number_between_hebrew_words_starts_inside_the_field` asks.

    Measured on `main` with #494 and #495 (CI, 2026-12-22): the Hebrew parts start at x 271.6
    (first word, 28.4 wide), 240.7 (the number, 27.0) and 208.4 (last word): the smallest left is
    about 208, the right edge is the field's 300 (298.5 with `overflow="scroll"`, which keeps room
    for the caret bar), and the gap of 4 dp between parts is the width of a space. Nothing is
    left of 0. No bundled face has Hebrew, so each Hebrew letter is Roboto's `.notdef` box
    (7.09 dp at 16 dp): the order, the direction and the alignment are the engine's, the
    glyph widths are not a Hebrew face's. The Arabic text uses a real face (Noto Sans Arabic).
    """
    width, x, parts = measure(text, overflow)
    lefts = [part[0] for part in parts]
    rights = [part[0] + part[2] for part in parts]
    report = f"field x={x} width={width}, parts (x, y, w, h)={parts}"
    assert min(lefts) >= 0.0, report
    assert max(rights) <= width + 0.01, report
    # Right to left: the first word is the rightmost part, the last word the leftmost.
    assert lefts[0] > lefts[1] > lefts[2], report
    # It starts at the right edge (less the caret bar's room in a field that scrolls).
    assert width - 3.0 <= rights[0] <= width + 0.01, report
