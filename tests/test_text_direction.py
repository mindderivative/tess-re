"""Text with no strong character (digits, punctuation, an empty input) sits on the right in a
right-to-left node; text with a strong character keeps the shaper's own result."""

from __future__ import annotations

import pytest

import tess_re


def field(direction: str, text: str = "") -> tuple[tess_re.Window, tess_re.Node]:
    window = tess_re.Window(400, 300, "text direction")
    window.root.set(padding=0, gap=0)
    node = window.create("text_input", text=text, width=200, height=32, direction=direction)
    window.root.add_child(node)
    window.advance(16)
    return window, node


def test_an_empty_input_keeps_its_caret_at_the_right_edge_in_an_rtl_node() -> None:
    _, rtl = field("rtl")
    x, _, width, _ = rtl.caret_rect()
    assert x > 150
    assert x + width <= 200 + 0.01
    _, ltr = field("ltr")
    assert ltr.caret_rect()[0] < 20


def test_toggling_direction_moves_the_caret_of_an_empty_input() -> None:
    window, node = field("ltr")
    left = node.caret_rect()[0]
    node.set(direction="rtl")
    window.advance(16)
    assert node.caret_rect()[0] > left + 100
    node.set(direction="ltr")
    window.advance(16)
    assert node.caret_rect()[0] == pytest.approx(left)


def test_a_latin_letter_puts_the_caret_back_at_the_left_of_an_rtl_input() -> None:
    _, node = field("rtl", text="a")
    assert node.caret_rect()[0] < 40
    _, digits = field("rtl", text="123")
    assert digits.caret_rect()[0] > 150
