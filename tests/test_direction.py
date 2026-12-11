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


@pytest.mark.parametrize("bad", ["auto", "RTL", "inherit", 1, True])
def test_direction_takes_ltr_rtl_or_none(bad: object) -> None:
    box = window().create("box")
    with pytest.raises(ValueError, match="direction"):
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
