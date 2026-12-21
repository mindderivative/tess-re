"""`direction`: a node property inherited down the tree that mirrors flex rows, and the
logical `padding_start`/`padding_end`, `margin_start`/`margin_end` and `inset_start`/`inset_end`
that follow it. The default, left to right, is every layout there was before.
"""

from __future__ import annotations

import pytest

import tess_re


def window() -> tess_re.Window:
    w = tess_re.Window(400, 300, "direction")
    # The root has a default padding and gap: without this a 400 wide row shrinks to fit and an
    # rtl row starts at the shrunken right edge.
    w.root.set(padding=0, gap=0)
    return w


def row(
    w: tess_re.Window, under: tess_re.Node | None = None, **props: object
) -> tuple[tess_re.Node, list[tess_re.Node]]:
    """A 400 wide row of three 100 wide boxes, attached to `under` (default: the root)."""
    parent = w.create("box", width=400, height=50, **props)
    kids = [w.create("box", width=100, height=50) for _ in range(3)]
    for kid in kids:
        parent.add_child(kid)
    (w.root if under is None else under).add_child(parent)
    return parent, kids


def xs(parent: tess_re.Node, kids: list[tess_re.Node]) -> list[float]:
    return [kid.get("layout_x") - parent.get("layout_x") for kid in kids]


def test_a_node_is_left_to_right_until_a_direction_is_set() -> None:
    parent, kids = row(window())
    assert parent.get("direction") is None
    assert parent.get("resolved_direction") == "ltr"
    assert kids[0].get("resolved_direction") == "ltr"
    assert xs(parent, kids) == [0, 100, 200]


def test_an_rtl_row_runs_from_the_right() -> None:
    parent, kids = row(window(), direction="rtl")
    assert parent.get("direction") == "rtl"
    assert parent.get("resolved_direction") == "rtl"
    assert xs(parent, kids) == [300, 200, 100]
    parent.set(direction="ltr")
    assert xs(parent, kids) == [0, 100, 200]


def test_direction_is_inherited_and_a_child_can_override_it() -> None:
    w = window()
    outer = w.create("box", width=400, height=50, direction="rtl")
    w.root.add_child(outer)
    parent, kids = row(w, outer)
    assert parent.get("direction") is None, "inherited, not copied"
    assert parent.get("resolved_direction") == "rtl"
    assert xs(parent, kids) == [300, 200, 100]
    parent.set(direction="ltr")
    assert xs(parent, kids) == [0, 100, 200]
    assert outer.get("resolved_direction") == "rtl"
    parent.set(direction=None)
    assert kids[2].get("resolved_direction") == "rtl"
    assert xs(parent, kids) == [300, 200, 100]


@pytest.mark.parametrize("bad", ["Auto", "RTL", "inherit", 1, True])
def test_direction_takes_ltr_rtl_auto_or_none(bad: object) -> None:
    box = window().create("box")
    with pytest.raises(ValueError, match=r"ltr.*rtl.*auto"):
        box.set(direction=bad)
    assert box.get("direction") is None


def test_the_resolved_direction_is_read_only() -> None:
    with pytest.raises(ValueError, match="unknown node property"):
        window().create("box").set(resolved_direction="rtl")


def test_logical_padding_is_the_start_side_of_the_direction() -> None:
    parent, kids = row(window(), padding_start=20)
    assert xs(parent, kids) == [20, 120, 220]
    assert parent.get("padding_start") == 20.0
    assert parent.get("padding_left") == 20.0
    parent.set(direction="rtl")
    assert xs(parent, kids) == [280, 180, 80]
    assert parent.get("padding_start") == 20.0
    assert parent.get("padding_right") == 20.0
    assert parent.get("padding_end") == 0.0


def test_a_later_physical_write_takes_the_side_back_and_a_later_logical_one_takes_it_again() -> None:
    parent, kids = row(window(), padding_start=20)
    parent.set(padding_left=5)
    assert parent.get("padding_start") == 5.0
    assert xs(parent, kids)[0] == 5
    parent.set(padding_start=30)
    assert parent.get("padding_left") == 30.0
    parent.set(padding=8)
    assert (parent.get("padding_start"), parent.get("padding_end")) == (8.0, 8.0)


def test_a_physical_write_takes_over_only_the_side_it_names_in_the_direction() -> None:
    parent, _ = row(window(), direction="rtl", padding_start=20)
    # In rtl the left side is the end, so the start padding on the right stays.
    parent.set(padding_left=5)
    assert (parent.get("padding_start"), parent.get("padding_end")) == (20.0, 5.0)


def test_logical_margin_and_inset() -> None:
    w = window()
    parent, kids = row(w)
    kids[0].set(margin_start=10)
    assert xs(parent, kids) == [10, 110, 210]
    parent.set(direction="rtl")
    assert xs(parent, kids) == [290, 190, 90]

    overlay = w.create("box", position="absolute", width=100, height=20, inset_start=10)
    parent.add_child(overlay)
    assert overlay.get("layout_x") - parent.get("layout_x") == 290
    parent.set(direction="ltr")
    assert overlay.get("layout_x") - parent.get("layout_x") == 10


def test_logical_edges_reject_what_the_physical_ones_reject() -> None:
    box = window().create("box")
    with pytest.raises(ValueError, match="padding_start"):
        box.set(padding_start=-1)
    with pytest.raises(ValueError, match="margin_end"):
        box.set(margin_end="wide")
    assert box.get("padding_start") == 0.0


HEBREW = "\u05e9\u05dc\u05d5\u05dd"


def test_direction_auto_reads_back_and_resolves_to_a_concrete_direction() -> None:
    box = window().create("box")
    box.set(direction="auto")
    assert box.get("direction") == "auto"
    assert box.get("resolved_direction") == "ltr", "no text: the parent's"
    box.set(direction=None)
    assert box.get("direction") is None


def test_an_auto_row_mirrors_for_hebrew_text_and_not_for_latin() -> None:
    w = window()
    latin, latin_kids = row(w, direction="auto")
    latin.add_child(w.create("text", text="hello", font_size=14))
    assert latin.get("resolved_direction") == "ltr"
    # The text child takes a slot of its own, so compare the order of the boxes, not exact x.
    latin_xs = xs(latin, latin_kids)
    assert latin_xs[0] == 0
    assert latin_xs == sorted(latin_xs) and len(set(latin_xs)) == 3

    hebrew, hebrew_kids = row(w, direction="auto")
    hebrew.add_child(w.create("text", text=HEBREW, font_size=14))
    assert hebrew.get("resolved_direction") == "rtl"
    hebrew_xs = xs(hebrew, hebrew_kids)
    assert hebrew_xs == sorted(hebrew_xs, reverse=True) and len(set(hebrew_xs)) == 3
    assert hebrew_xs[0] > 100, "the first box is on the right"


def test_an_auto_text_without_a_strong_character_takes_its_parents_direction() -> None:
    w = window()
    for parent_direction in ("ltr", "rtl"):
        outer = w.create("box", width=400, height=50, direction=parent_direction)
        w.root.add_child(outer)
        digits = w.create("text", text="2024 - 12", direction="auto", font_size=14)
        outer.add_child(digits)
        assert digits.get("resolved_direction") == parent_direction
        digits.set(text=HEBREW)
        assert digits.get("resolved_direction") == "rtl"
        digits.set(text="abc")
        assert digits.get("resolved_direction") == "ltr"


def test_an_auto_node_follows_its_text_as_it_changes() -> None:
    w = window()
    parent, kids = row(w, direction="auto")
    label = w.create("text", text="abc", font_size=14)
    parent.add_child(label)
    assert xs(parent, kids) == [0, 100, 200]
    label.set(text=HEBREW)
    assert xs(parent, kids) == [300, 200, 100]
    label.set(text="abc")
    assert xs(parent, kids) == [0, 100, 200]


def test_an_empty_auto_input_reads_its_placeholder() -> None:
    w = window()
    field = w.create("text_input", width=180, height=24, direction="auto", placeholder=HEBREW)
    w.root.add_child(field)
    assert field.get("resolved_direction") == "rtl"
    field.set(text="123")
    assert field.get("resolved_direction") == "ltr", "digits inherit; the placeholder is hidden"


def test_typing_into_an_auto_input_flips_its_direction() -> None:
    w = window()
    field = w.create("text_input", width=180, height=24, direction="auto")
    w.root.add_child(field)
    w.simulate("key_down", key="tab")
    w.simulate("input", text="12")
    assert field.get("resolved_direction") == "ltr"
    w.simulate("input", text=HEBREW)
    assert field.get("resolved_direction") == "rtl"
    w.simulate("input", text="abc")
    assert field.get("resolved_direction") == "rtl", "the first strong character decides"


def test_removing_the_only_hebrew_child_flips_an_auto_container_back() -> None:
    w = window()
    card = w.create("box", width=400, height=50, direction="auto")
    w.root.add_child(card)
    latin = w.create("text", text="abc", font_size=14)
    hebrew = w.create("text", text=HEBREW, font_size=14)
    card.add_child(hebrew)
    card.add_child(latin)
    assert card.get("resolved_direction") == "rtl"
    hebrew.remove()
    assert card.get("resolved_direction") == "ltr"
    card.add_child(hebrew)
    # Added after the Latin text: that is now the first strong text in tree order.
    assert card.get("resolved_direction") == "ltr"
    card.set_children([hebrew, latin])
    assert card.get("resolved_direction") == "rtl"


def test_a_masked_input_does_not_let_its_text_decide_the_direction() -> None:
    w = window()
    field = w.create("text_input", width=180, height=24, direction="auto", obscured=True, text=HEBREW)
    w.root.add_child(field)
    assert field.get("resolved_direction") == "ltr", "hidden text is not read"
    field.set(text="", placeholder=HEBREW)
    assert field.get("resolved_direction") == "rtl", "the placeholder is read while it is empty"
    secret = w.create("secret_input", width=180, height=24)
    card = w.create("box", width=400, height=50, direction="auto")
    card.add_child(secret)
    card.add_child(w.create("text", text="abc", font_size=14))
    w.root.add_child(card)
    assert card.get("resolved_direction") == "ltr"


def test_undo_flips_an_auto_input_back() -> None:
    w = window()
    field = w.create("text_input", width=180, height=24, direction="auto", history=True, text="1")
    w.root.add_child(field)
    field.focus()
    w.simulate("input", text="\u05d0")
    assert field.get("resolved_direction") == "rtl"
    assert field.undo()
    assert field.get("resolved_direction") == "ltr"
    assert field.redo()
    assert field.get("resolved_direction") == "rtl"

