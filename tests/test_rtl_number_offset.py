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
@pytest.mark.parametrize("text", [HEBREW, ARABIC])
def test_the_diagnostic(text: str, overflow: str | None) -> None:
    width, x, parts = measure(text, overflow)
    raise AssertionError(f"DIAG width={width} x={x} parts={parts} overflow={overflow}")
