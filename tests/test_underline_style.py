"""`underline_style` and `underline_color` in `spans` and `style_spans`: parsing and read-back."""

import pytest

from tess_re import Window

RED = (255, 0, 0, 255)


def node_of(kind, **props):
    window = Window(width=300, height=60)
    node = window.create(kind, **props)
    window.root.add_child(node)
    return node


@pytest.mark.parametrize(
    "kind,prop,props",
    [("text", "spans", {"text": "Hello world"}), ("text_input", "style_spans", {"text": "Hello world"})],
)
def test_style_and_color_read_back_and_a_style_turns_the_underline_on(kind, prop, props):
    node = node_of(kind, **props)
    node.set(**{prop: [(0, 5, {"underline_style": "wavy", "underline_color": RED})]})
    assert node.get(prop) == [
        (0, 5, {"underline": True, "underline_style": "wavy", "underline_color": RED})
    ]
    # underline=False wins over a style (the style is still stored and read back, but no line is
    # drawn); a color alone draws no line; solid is not read back
    node.set(**{prop: [(0, 5, {"underline_style": "dotted", "underline": False}),
                       (5, 8, {"underline_color": RED}),
                       (8, 11, {"underline_style": "solid"})]})
    assert node.get(prop) == [
        (0, 5, {"underline_style": "dotted"}),
        (5, 8, {"underline_color": RED}),
        (8, 11, {"underline": True}),
    ]
    for name in ("solid", "wavy", "dotted", "dashed", "double"):
        node.set(**{prop: [(0, 3, {"underline": True, "underline_style": name})]})


@pytest.mark.parametrize("prop", ["spans", "style_spans"])
def test_a_bad_style_or_color_raises_and_changes_nothing(prop):
    node = node_of("text" if prop == "spans" else "text_input", text="Hello")
    good = [(0, 2, {"underline_style": "wavy"})]
    node.set(**{prop: good})
    with pytest.raises(ValueError) as err:
        node.set(**{prop: [(0, 2, {"underline_style": "squiggly"})]})
    for name in ("solid", "wavy", "dotted", "dashed", "double"):
        assert name in str(err.value)
    with pytest.raises(ValueError):
        node.set(**{prop: [(0, 2, {"underline_style": 3})]})
    with pytest.raises((ValueError, TypeError)):
        node.set(**{prop: [(0, 2, {"underline_color": "red"})]})
    assert node.get(prop) == [(0, 2, {"underline": True, "underline_style": "wavy"})]
