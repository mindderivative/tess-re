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


@pytest.mark.parametrize("direction", ["rtl", "ltr"])
@pytest.mark.parametrize("text", ["\u0645\u0631\u062d\u0628\u0627", "\u05e9\u05dc\u05d5\u05dd"])
def test_right_to_left_text_in_an_input_that_does_not_wrap_starts_at_the_right_edge(
    direction: str, text: str
) -> None:
    window = tess_re.Window(400, 300, "text direction")
    window.root.set(padding=0, gap=0)
    node = window.create(
        "text_input", text=text, width=200, height=32, direction=direction, overflow="scroll"
    )
    window.root.add_child(node)
    window.advance(16)
    # The caret is at one end of a short text: both ends are near the right edge, none at the left.
    x, _, width, _ = node.caret_rect()
    assert x > 100
    assert x + width <= 200 + 0.01


def label(direction: str, text_direction: str | None, text: str) -> tess_re.Node:
    window = tess_re.Window(400, 300, "text direction")
    window.root.set(padding=0, gap=0)
    node = window.create("text", text=text, width=300, direction=direction)
    if text_direction is not None:
        node.set(text_direction=text_direction)
    window.root.add_child(node)
    window.advance(16)
    return node


def test_text_direction_defaults_to_auto_and_reads_back() -> None:
    node = label("rtl", None, "12 ms")
    assert node.get("text_direction") is None
    assert node.get("resolved_text_direction") == "auto"
    node.set(text_direction="node")
    assert node.get("text_direction") == "node"
    assert node.get("resolved_text_direction") == "node"
    node.set(text_direction=None)
    assert node.get("resolved_text_direction") == "auto"


def test_text_direction_is_inherited_and_a_child_can_override_it() -> None:
    window = tess_re.Window(400, 300, "text direction")
    outer = window.create("box", text_direction="node")
    inner = window.create("box")
    leaf = window.create("text", text="12 ms")
    window.root.add_child(outer)
    outer.add_child(inner)
    inner.add_child(leaf)
    assert leaf.get("resolved_text_direction") == "node"
    inner.set(text_direction="rtl")
    assert leaf.get("resolved_text_direction") == "rtl"
    assert outer.get("resolved_text_direction") == "node"
    inner.set(text_direction=None)
    assert leaf.get("resolved_text_direction") == "node"


def test_text_direction_rejects_an_unknown_value() -> None:
    node = label("ltr", None, "x")
    for bad in ("both", "", 3):
        with pytest.raises(ValueError, match="text_direction"):
            node.set(text_direction=bad)


def test_a_number_with_a_unit_in_an_input_starts_at_the_right_edge_with_node() -> None:
    def rect(text_direction: str) -> tuple[float, float, float, float]:
        window = tess_re.Window(400, 300, "text direction")
        window.root.set(padding=0, gap=0)
        node = window.create(
            "text_input",
            text="12 ms",
            width=300,
            height=32,
            direction="rtl",
            text_direction=text_direction,
        )
        window.root.add_child(node)
        window.advance(16)
        return node.text_rects(0, 5)[0]

    assert rect("auto")[0] < 20
    node_x, _, width, _ = rect("node")
    assert node_x > 150
    assert node_x + width <= 300 + 0.01
