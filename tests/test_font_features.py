"""`font_features` and `font_variations` on a `text` and a `text_input`, and as keys of the span
dicts (`spans`, `style_spans`). Headless: sizes come from `Window.measure_text` and the node's
layout. The bundled Roboto has `pnum`/`tnum` (its default figures are tabular, `pnum` makes the
ones narrower) and `smcp`; no bundled font is variable, so axes are checked for what they store
and read back, not for what they draw."""

from __future__ import annotations

from typing import Any

import pytest

from tess_re import Window

FIGURES = "1111 1111"


def measure(**kwargs: Any) -> float:
    return Window(100, 100, "fonts").measure_text(**kwargs)[0]


def scene(kind: str = "text", **props: Any) -> tuple[Window, Any]:
    window = Window(width=300, height=200)
    window.root.set(padding=0)
    node = window.create(kind, **props)
    window.root.add_child(node)
    window.advance(16)
    return window, node


@pytest.mark.parametrize("kind", ["text", "text_input"])
def test_defaults_are_none(kind: str) -> None:
    _, node = scene(kind, text="x")
    assert node.get("font_features") is None
    assert node.get("font_variations") is None


@pytest.mark.parametrize("kind", ["text", "text_input"])
def test_features_round_trip_normalized(kind: str) -> None:
    _, node = scene(kind, text="x")
    node.set(font_features={"tnum": 1, "smcp": True, "liga": 0})
    assert node.get("font_features") == {"liga": 0, "smcp": 1, "tnum": 1}
    # Sorted by tag, whatever the spelling.
    assert list(node.get("font_features")) == ["liga", "smcp", "tnum"]
    node.set(font_features="tnum, smcp, liga 0, ss01 2, 'calt' off, \"kern\" on")
    assert node.get("font_features") == {
        "calt": 0,
        "kern": 1,
        "liga": 0,
        "smcp": 1,
        "ss01": 2,
        "tnum": 1,
    }
    node.set(font_features=None)
    assert node.get("font_features") is None
    node.set(font_features={"tnum": 1})
    node.set(font_features={})
    assert node.get("font_features") is None
    node.set(font_features="tnum")
    node.set(font_features="")
    assert node.get("font_features") is None


@pytest.mark.parametrize("kind", ["text", "text_input"])
def test_variations_round_trip_normalized(kind: str) -> None:
    _, node = scene(kind, text="x")
    node.set(font_variations={"wght": 650, "wdth": 90.5})
    assert node.get("font_variations") == {"wdth": 90.5, "wght": 650.0}
    assert list(node.get("font_variations")) == ["wdth", "wght"]
    node.set(font_variations="'wght' 700, wdth 85")
    assert node.get("font_variations") == {"wdth": 85.0, "wght": 700.0}
    node.set(font_variations=None)
    assert node.get("font_variations") is None


def test_the_last_entry_for_a_tag_wins() -> None:
    _, node = scene(text="x")
    node.set(font_features="tnum, tnum 0")
    assert node.get("font_features") == {"tnum": 0}


@pytest.mark.parametrize(
    ("value", "message"),
    [
        ({"tnu": 1}, "tnu"),
        ({"tnum1": 1}, "tnum1"),
        ({"tnum": 70000}, "tnum"),
        ({"tnum": -1}, "tnum"),
        ({"tnum": 1.5}, "tnum"),
        ({"tnum": "on"}, "tnum"),
        ({1: 1}, "tag"),
        ("tnum,", "empty entry"),
        ("tnum maybe", "maybe"),
        ("tnum 2.5", "integer"),
        ("'tnum", "quote"),
        (5, "font_features"),
        (["tnum"], "font_features"),
    ],
)
def test_bad_features_raise_naming_the_problem(value: Any, message: str) -> None:
    _, node = scene(text="x", font_features={"liga": 0})
    with pytest.raises(ValueError, match=message):
        node.set(font_features=value)
    assert node.get("font_features") == {"liga": 0}, "a bad value changes nothing"


@pytest.mark.parametrize(
    ("value", "message"),
    [
        ({"wgh": 400}, "wgh"),
        ({"wght": float("nan")}, "wght"),
        ({"wght": float("inf")}, "wght"),
        ({"wght": 1e99}, "wght"),
        ({"wght": True}, "wght"),
        ({"wght": "400"}, "wght"),
        ("wght", "needs a value"),
        ("wght abc", "wght"),
        ("wght 400,", "empty entry"),
        (5, "font_variations"),
    ],
)
def test_bad_variations_raise_naming_the_problem(value: Any, message: str) -> None:
    _, node = scene(text="x", font_variations={"wght": 500})
    with pytest.raises(ValueError, match=message):
        node.set(font_variations=value)
    assert node.get("font_variations") == {"wght": 500.0}


def test_only_text_and_text_input_take_them() -> None:
    window = Window(width=100, height=100)
    box = window.create("box")
    for name in ("font_features", "font_variations"):
        with pytest.raises(ValueError, match="applies only to a text or text_input"):
            box.set(**{name: None})


def test_pnum_narrows_tabular_figures_in_a_measure() -> None:
    plain = measure(text=FIGURES)
    assert measure(text=FIGURES, font_features={"pnum": 1}) < plain
    assert measure(text=FIGURES, font_features="pnum") < plain
    # Roboto's default figures are tabular.
    assert measure(text=FIGURES, font_features={"tnum": 1}) == pytest.approx(plain)
    # Switched off is the default.
    assert measure(text=FIGURES, font_features={"pnum": 0}) == pytest.approx(plain)
    assert measure(text="Hello World", font_features={"smcp": True}) != pytest.approx(
        measure(text="Hello World")
    )
    assert measure(text=FIGURES, font_features=None) == plain


def test_a_text_node_resizes_when_a_feature_changes() -> None:
    window, node = scene(text=FIGURES)
    before = node.get("layout_width")
    node.set(font_features={"pnum": 1})
    window.advance(16)
    narrower = node.get("layout_width")
    assert narrower < before
    node.set(font_features=None)
    window.advance(16)
    assert node.get("layout_width") == before


def test_a_text_node_repaints_when_a_feature_changes() -> None:
    window = Window(width=200, height=60)
    window.root.set(padding=0, fill=(255, 255, 255, 255))
    node = window.create("text", text=FIGURES, font_size=24, fill=(0, 0, 0, 255))
    window.root.add_child(node)
    window.advance(16)
    before, *_ = window.snapshot()
    node.set(font_features={"pnum": 1})
    window.advance(16)
    after, *_ = window.snapshot()
    assert bytes(before) != bytes(after)


def test_a_spans_features_shape_its_range() -> None:
    window, node = scene(text=FIGURES)
    plain = node.get("layout_width")
    node.set(spans=[(0, 4, {"font_features": {"pnum": 1}})])
    window.advance(16)
    half = node.get("layout_width")
    node.set(spans=[], font_features={"pnum": 1})
    window.advance(16)
    whole = node.get("layout_width")
    assert whole < half < plain
    assert node.get("spans") == []


def test_span_keys_read_back() -> None:
    _, node = scene(text=FIGURES)
    node.set(
        spans=[
            (0, 4, {"font_features": "pnum, smcp 0", "font_variations": {"wght": 650}}),
            (5, 9, {"weight": 700}),
        ]
    )
    assert node.get("spans") == [
        (0, 4, {"font_features": {"pnum": 1, "smcp": 0}, "font_variations": {"wght": 650.0}}),
        (5, 9, {"weight": 700.0}),
    ]
    with pytest.raises(ValueError, match="tnu"):
        node.set(spans=[(0, 4, {"font_features": {"tnu": 1}})])
    with pytest.raises(ValueError, match="wght"):
        node.set(spans=[(0, 4, {"font_variations": {"wght": float("nan")}})])


def test_style_spans_take_the_keys() -> None:
    _, field = scene("text_input", text=FIGURES, multiline=True)
    field.set(
        style_spans=[
            (0, 4, {"font_features": {"pnum": 1}, "font_variations": "'wght' 600", "weight": 700}),
            (5, 9, {"italic": True}),
        ]
    )
    assert field.get("style_spans") == [
        (0, 4, {"weight": 700.0, "font_features": {"pnum": 1}, "font_variations": {"wght": 600.0}}),
        (5, 9, {"italic": True}),
    ]
    with pytest.raises(ValueError, match="tnum1"):
        field.set(style_spans=[(0, 4, {"font_features": {"tnum1": 1}})])


def test_a_text_input_follows_its_features() -> None:
    window, field = scene("text_input", text=FIGURES, multiline=False, width=200, height=30)
    caret = field.caret_rect()
    field.set(font_features={"pnum": 1})
    window.advance(16)
    assert field.caret_rect()[0] < caret[0], "the caret moved in with the narrower figures"
    field.set(font_features=None)
    window.advance(16)
    assert field.caret_rect()[0] == pytest.approx(caret[0])


def test_measure_text_rejects_bad_settings() -> None:
    with pytest.raises(ValueError, match="font_features"):
        measure(text="x", font_features={"tnu": 1})
    with pytest.raises(ValueError, match="font_variations"):
        measure(text="x", font_variations={"wght": float("nan")})
