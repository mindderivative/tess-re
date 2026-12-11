"""`mirror_in_rtl`: a node under a right-to-left direction is painted (and hit, and read back by
`layout_x`) flipped left to right about its own center, with nothing laid out again. The pixel
proof is `engine-render`'s `mirror_in_rtl.rs`; this is what the Python surface promises.
"""

from __future__ import annotations

import pytest

import tess_re


def window() -> tess_re.Window:
    w = tess_re.Window(400, 300, "mirror")
    w.root.set(padding=0, gap=0)
    return w


def row(w: tess_re.Window, **props: object) -> tuple[tess_re.Node, list[tess_re.Node]]:
    """A 400 wide row of three 100 wide boxes under the root."""
    parent = w.create("box", width=400, height=50, **props)
    kids = [w.create("box", width=100, height=50) for _ in range(3)]
    for kid in kids:
        parent.add_child(kid)
    w.root.add_child(parent)
    return parent, kids


def left(parent: tess_re.Node, kids: list[tess_re.Node]) -> list[float]:
    """Where each kid is drawn, relative to the row."""
    return [kid.get("layout_x") - parent.get("layout_x") for kid in kids]


def clicked(w: tess_re.Window, kids: list[tess_re.Node], x: float) -> int | None:
    """Which kid a click at window `x` reaches (a fresh listener on each, so call it once a window)."""
    hits: list[int] = []

    def listen(index: int) -> None:
        kids[index].on("click", lambda: hits.append(index))

    for index in range(len(kids)):
        listen(index)
    w.simulate("click", x=x, y=25)
    return hits[0] if hits else None


def test_the_default_is_off_and_reads_back_as_set() -> None:
    box = window().create("box")
    assert box.get("mirror_in_rtl") is False
    box.set(mirror_in_rtl=True)
    assert box.get("mirror_in_rtl") is True
    box.set(mirror_in_rtl=False)
    assert box.get("mirror_in_rtl") is False
    assert window().create("box", mirror_in_rtl=True).get("mirror_in_rtl") is True


@pytest.mark.parametrize("bad", [1, 0, "yes", None, 1.0])
def test_mirror_in_rtl_takes_a_bool(bad: object) -> None:
    box = window().create("box")
    with pytest.raises(ValueError, match="mirror_in_rtl"):
        box.set(mirror_in_rtl=bad)
    assert box.get("mirror_in_rtl") is False


def test_it_is_not_inherited_it_is_the_nodes_own_ask() -> None:
    w = window()
    parent, kids = row(w, mirror_in_rtl=True)
    assert [kid.get("mirror_in_rtl") for kid in kids] == [False, False, False]
    assert parent.get("mirror_in_rtl") is True


def test_mirroring_a_node_moves_nothing_in_the_layout() -> None:
    for direction, expected in (("ltr", [0, 100, 200]), ("rtl", [300, 200, 100])):
        w = window()
        parent, kids = row(w, direction=direction)
        assert left(parent, kids) == expected
        for kid in kids:
            # A box is symmetric about its own center: it is drawn, and hit, where it was laid out.
            kid.set(mirror_in_rtl=True)
        assert left(parent, kids) == expected
        assert [kid.get("layout_width") for kid in kids] == [100, 100, 100]
        assert [kid.get("layout_height") for kid in kids] == [50, 50, 50]
        assert parent.get("layout_width") == 400


def test_a_mirrored_group_is_hit_where_it_is_drawn_in_rtl_only() -> None:
    # Unmirrored rtl: the first kid is the rightmost box (x 300..400).
    w = window()
    parent, kids = row(w, direction="rtl")
    assert clicked(w, kids, 350) == 0
    assert clicked(w, kids, 50) is None

    # Mirrored: the whole row is flipped about its center, so the first kid is drawn at x 0..100.
    w = window()
    parent, kids = row(w, direction="rtl", mirror_in_rtl=True)
    assert clicked(w, kids, 50) == 0
    assert clicked(w, kids, 150) == 1
    assert clicked(w, kids, 250) == 2
    assert clicked(w, kids, 350) is None

    # In left to right the property does nothing: the first kid is at x 0..100 anyway.
    w = window()
    parent, kids = row(w, direction="ltr", mirror_in_rtl=True)
    assert clicked(w, kids, 50) == 0
    assert clicked(w, kids, 250) == 2


def test_layout_x_reports_where_a_flipped_box_is_drawn() -> None:
    w = window()
    parent, kids = row(w, direction="rtl")
    assert [kid.get("layout_x") for kid in kids] == [300, 200, 100]
    parent.set(mirror_in_rtl=True)
    assert parent.get("layout_x") == 0
    assert [kid.get("layout_x") for kid in kids] == [0, 100, 200]


def test_changing_the_direction_or_the_property_at_runtime_follows() -> None:
    w = window()
    parent, kids = row(w, mirror_in_rtl=True)
    assert clicked(w, kids, 50) == 0, "ltr: not flipped"
    parent.set(direction="rtl")
    assert [kid.get("layout_x") for kid in kids] == [0, 100, 200], "rtl: flipped layout back"
    parent.set(mirror_in_rtl=False)
    assert [kid.get("layout_x") for kid in kids] == [300, 200, 100]
    parent.set(mirror_in_rtl=True, direction="ltr")
    assert [kid.get("layout_x") for kid in kids] == [0, 100, 200]


def test_a_mirror_inherits_the_direction_from_an_ancestor() -> None:
    w = window()
    page = w.create("box", width=400, height=50, direction="rtl")
    w.root.add_child(page)
    icon = w.create("box", width=100, height=50, mirror_in_rtl=True)
    page.add_child(icon)
    assert icon.get("direction") is None
    assert icon.get("resolved_direction") == "rtl"
    # Its own box is symmetric about its center, so it is where layout put it.
    assert icon.get("layout_x") == 300
    page.set(direction="ltr")
    assert icon.get("layout_x") == 0
