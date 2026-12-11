"""Data for a developer inspector: `Window.dump_tree`, `Window.pick`, `Node.id` and the
`last_damage` keys of `frame_stats()`. All headless (the damage keys only before a frame)."""

from __future__ import annotations

import json

import pytest

from tess_re import Node, Window


def scene() -> tuple[Window, Node, Node, Node]:
    w = Window(400, 300)
    w.root.set(padding=0, gap=0)
    outer = w.create("box", position="absolute", x=10.0, y=20.0, width=200.0, height=100.0)
    inner = w.create("box", position="absolute", x=5.0, y=7.0, width=50.0, height=40.0)
    label = w.create("text", text="hi", position="absolute", x=250.0, y=200.0, width=60.0, height=20.0)
    outer.add_child(inner)
    w.root.add_child(outer)
    w.root.add_child(label)
    w.advance(16)
    return w, outer, inner, label


def walk(d: dict):
    yield d
    for child in d["children"]:
        yield from walk(child)


def test_node_id_is_stable_and_equal_on_every_handle() -> None:
    w, outer, _inner, _label = scene()
    assert isinstance(outer.id, int)
    assert w.root.children()[0].id == outer.id
    assert w.root.id != outer.id
    with pytest.raises(AttributeError):
        outer.id = 3  # type: ignore[misc]


def test_dump_has_the_basics_and_window_rects() -> None:
    w, outer, inner, label = scene()
    d = w.dump_tree()
    assert d["id"] == w.root.id and d["kind"] == "container"
    assert d["truncated"] is False and d["node_count"] == 4
    by_id = {n["id"]: n for n in walk(d)}
    assert by_id[outer.id]["rect"] == (10.0, 20.0, 200.0, 100.0)
    assert by_id[inner.id]["rect"] == (15.0, 27.0, 50.0, 40.0)
    assert by_id[label.id]["kind"] == "text"
    for node in by_id.values():
        assert {"id", "kind", "children", "rect", "visible", "focused", "focusable", "enabled"} <= set(node)
        assert "props" not in node and "layout" not in node
    assert [c["id"] for c in by_id[outer.id]["children"]] == [inner.id]
    # JSON-friendly after turning tuples into lists.
    json.dumps(d)


def test_dump_from_a_subtree_and_a_foreign_root() -> None:
    w, outer, inner, _label = scene()
    d = w.dump_tree(outer)
    assert d["id"] == outer.id and d["node_count"] == 2
    assert d["rect"] == (10.0, 20.0, 200.0, 100.0)
    other = Window(100, 100)
    with pytest.raises(ValueError, match="another window"):
        w.dump_tree(other.root)


def test_rect_follows_rotation() -> None:
    w, outer, inner, _label = scene()
    outer.set(rotation_deg=90.0)
    d = w.dump_tree(outer)
    x, y, width, height = d["rect"]
    # A quarter turn about the center (110, 70): 200x100 becomes 100x200.
    assert (round(x), round(y), round(width), round(height)) == (60, -30, 100, 200)
    assert w.dump_tree(inner)["rect"] != (15.0, 27.0, 50.0, 40.0)


def test_include_props_lists_only_what_differs_from_the_default() -> None:
    w, outer, _inner, label = scene()
    outer.set(fill=(1, 2, 3, 255), focusable=True, label="Panel")
    d = w.dump_tree(include=("props",))
    by_id = {n["id"]: n for n in walk(d)}
    props = by_id[outer.id]["props"]
    assert props["fill"] == (1, 2, 3, 255)
    assert props["label"] == "Panel"
    assert props["focusable"] is True
    assert "tab_index" not in props
    assert by_id[label.id]["props"]["text"] == "hi"
    assert all(not callable(v) for n in by_id.values() for v in n["props"].values())
    json.dumps(d)


def test_props_dump_leaves_the_tree_and_node_ids_alone() -> None:
    w, _outer, _inner, _label = scene()
    w.dump_tree(include=("props", "layout", "a11y", "state"))
    after = w.create("box").id
    w2, *_ = scene()
    assert after == w2.create("box").id


def test_props_baseline_is_the_engine_default_not_set_defaults() -> None:
    w = Window(200, 200)
    w.set_defaults("box", focusable=True)
    box = w.create("box")
    w.root.add_child(box)
    # The baseline is the engine's default, so what set_defaults changed is listed.
    assert w.dump_tree(box, include="props")["props"]["focusable"] is True
    plain = Window(200, 200)
    text = plain.create("text", text="x")
    plain.root.add_child(text)
    props = plain.dump_tree(text, include="props")["props"]
    assert props["text"] == "x" and "font_size" not in props and "focusable" not in props


def test_include_layout_gives_the_effective_style() -> None:
    w, outer, _inner, _label = scene()
    d = w.dump_tree(outer, include="layout")
    layout = d["layout"]
    assert layout["width"] == outer.get("width") == 200.0
    assert layout["position"] == "absolute"
    assert layout["padding_left"] == outer.get("padding_left")


def test_include_a11y_comes_from_the_accessibility_builder() -> None:
    w, outer, inner, _label = scene()
    outer.set(role="list", label="Items", description="the items", set_size=4)
    inner.set(role="listitem", pos_in_set=2, disabled=True)
    inner.set(visible=False)
    d = w.dump_tree(include=("a11y",))
    by_id = {n["id"]: n for n in walk(d)}
    a = by_id[outer.id]["a11y"]
    assert (a["role"], a["name"], a["description"], a["set_size"]) == ("list", "Items", "the items", 4)
    # An invisible node is not in the accessibility update.
    assert by_id[inner.id]["a11y"] is None
    inner.set(visible=True)
    a = {n["id"]: n for n in walk(w.dump_tree(include=("a11y",)))}[inner.id]["a11y"]
    assert a["position_in_set"] == 2 and "disabled" in a["states"]


def test_include_state_and_unknown_include() -> None:
    w, outer, inner, _label = scene()
    outer.set(focusable=True)
    outer.focus()
    w.simulate("pointer_move", x=20.0, y=30.0)
    by_id = {n["id"]: n for n in walk(w.dump_tree(include=("state",)))}
    assert by_id[outer.id]["focused"] is True
    assert by_id[inner.id]["state"]["hovered"] is True
    assert by_id[outer.id]["state"] == {
        "hovered": False,
        "hover_within": True,
        "pressed": False,
        "press_within": False,
        "captured": False,
    }
    with pytest.raises(ValueError, match="include"):
        w.dump_tree(include=("nope",))


def test_depth_and_node_caps_flag_the_cut() -> None:
    w = Window(200, 200)
    node = w.root
    for _ in range(6):
        child = w.create("box")
        node.add_child(child)
        node = child
    d = w.dump_tree(max_depth=2)
    assert d["truncated"] is True
    cut = d["children"][0]["children"][0]
    assert cut["truncated"] is True and cut["child_count"] == 1 and cut["children"] == []
    deep = Window(200, 200)
    node = deep.root
    for _ in range(80):
        child = deep.create("box")
        node.add_child(child)
        node = child
    d = deep.dump_tree()
    assert d["truncated"] is True
    json.dumps(d)
    assert deep.dump_tree(max_depth=100)["truncated"] is False
    full = w.dump_tree()
    assert full["truncated"] is False and full["node_count"] == 7
    capped = w.dump_tree(max_nodes=3)
    assert capped["truncated"] is True and capped["node_count"] == 3
    wide = Window(200, 200)
    for _ in range(10):
        wide.root.add_child(wide.create("box"))
    d = wide.dump_tree(max_nodes=4)
    assert d["node_count"] == 4 and d["truncated"] is True
    assert d["children_shown"] == 3 and d["child_count"] == 10 and len(d["children"]) == 3


def test_pick_finds_the_topmost_node_and_the_chain() -> None:
    w, outer, inner, label = scene()
    assert w.pick(20.0, 30.0) == inner
    assert w.pick(100.0, 100.0) == outer
    assert w.pick(255.0, 205.0) == label
    assert w.pick(20.0, 30.0, all=True) == [inner, outer, w.root]
    assert w.pick(390.0, 290.0) == w.root
    assert w.pick(1000.0, 1000.0) is None
    assert w.pick(1000.0, 1000.0, all=True) == []


def test_pick_respects_clips_and_hit_testable() -> None:
    w = Window(400, 200)
    w.root.set(padding=0, gap=0)
    clip = w.create("box", position="absolute", x=100.0, y=0.0, width=100.0, height=100.0, clip_children=True)
    child = w.create("box", position="absolute", x=-80.0, y=10.0, width=150.0, height=30.0)
    clip.add_child(child)
    w.root.add_child(clip)
    w.advance(16)
    assert w.pick(60.0, 20.0) == w.root
    assert w.pick(150.0, 20.0) == child
    child.set(hit_testable=False)
    assert w.pick(150.0, 20.0) == clip


def test_pick_under_a_rotation() -> None:
    w, outer, _inner, _label = scene()
    outer.set(rotation_deg=90.0)
    # The 200x100 box turned about (110, 70) covers x 60..160, y -30..170: (110, 150) is in its
    # lower, formerly right, part, outside the child; (30, 70) was inside it and no longer is.
    assert w.pick(110.0, 150.0) == outer
    assert w.pick(30.0, 70.0) == w.root


def test_pick_under_mirror_in_rtl() -> None:
    w = Window(400, 100)
    w.root.set(padding=0, gap=0)
    row = w.create("box", width=400, height=50, direction="rtl", mirror_in_rtl=True)
    kids = [w.create("box", width=100, height=50) for _ in range(2)]
    for kid in kids:
        row.add_child(kid)
    w.root.add_child(row)
    w.advance(16)
    for kid in kids:
        x, y, width, height = w.dump_tree(kid)["rect"]
        assert w.pick(x + width / 2, y + 10) == kid
        assert (width, height) == (100.0, 50.0)


def test_pick_changes_no_hover_and_fires_no_events() -> None:
    w, outer, inner, _label = scene()
    seen: list[str] = []
    for node in (outer, inner, w.root):
        node.on("pointer_enter", lambda e: seen.append("enter"))
        node.on("pointer_move", lambda e: seen.append("move"))
    w.simulate("pointer_move", x=300.0, y=250.0)
    seen.clear()
    before = {n["id"]: n["state"] for n in walk(w.dump_tree(include=("state",)))}
    for _ in range(3):
        w.pick(20.0, 30.0)
        w.pick(20.0, 30.0, all=True)
        w.dump_tree(include=("props", "layout", "a11y", "state"))
    after = {n["id"]: n["state"] for n in walk(w.dump_tree(include=("state",)))}
    assert seen == [] and before == after


def test_frame_stats_has_the_damage_keys_before_any_frame() -> None:
    stats = Window().frame_stats()
    assert stats["last_damage"] == [] and stats["last_damage_kind"] is None
