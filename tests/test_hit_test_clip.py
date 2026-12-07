"""Pointer input respects an ancestor's clip: a child overflowing a `clip_children` box (or a scroll
view's viewport) is not hit, hovered, entered or wheeled where it is not painted. All headless."""

from tess_re import Window


def scene(clip_children=True):
    window = Window(400, 200)
    window.root.set(padding_left=0, padding_top=0, padding_right=0, padding_bottom=0)
    clip = window.create(
        "box", position="absolute", x=100.0, y=0.0, width=100.0, height=100.0, clip_children=clip_children
    )
    child = window.create("box", position="absolute", x=-80.0, y=10.0, width=150.0, height=30.0)
    clip.add_child(child)
    window.root.add_child(clip)
    window.advance(16)
    return window, clip, child


def test_pointer_down_outside_the_clip_misses_the_child():
    window, _clip, child = scene()
    calls = []
    child.on("pointer_down", lambda event: calls.append(event))
    window.simulate("pointer_down", x=60.0, y=20.0)
    assert calls == []
    window.simulate("pointer_down", x=150.0, y=20.0)
    assert len(calls) == 1


def test_an_unclipped_overflow_is_still_hit():
    window, _clip, child = scene(clip_children=False)
    calls = []
    child.on("pointer_down", lambda event: calls.append(event))
    window.simulate("pointer_down", x=60.0, y=20.0)
    assert len(calls) == 1


def test_pointer_move_enters_and_leaves_only_through_the_visible_part():
    window, _clip, child = scene()
    log = []
    child.on("pointer_enter", lambda event: log.append("enter"))
    child.on("pointer_leave", lambda event: log.append("leave"))
    window.simulate("pointer_move", x=60.0, y=20.0)
    assert log == []
    window.simulate("pointer_move", x=150.0, y=20.0)
    assert log == ["enter"]
    window.simulate("pointer_move", x=60.0, y=20.0)
    assert log == ["enter", "leave"]


def test_a_wheel_outside_the_clip_does_not_reach_the_child():
    window, _clip, child = scene()
    calls = []
    child.on("wheel", lambda event: calls.append(event))
    window.simulate("wheel", x=60.0, y=20.0, delta_y=10.0)
    assert calls == []
    window.simulate("wheel", x=150.0, y=20.0, delta_y=10.0)
    assert len(calls) == 1


def test_simulate_aims_at_the_visible_part_of_a_node():
    window, _clip, child = scene()
    calls = []
    child.on("pointer_down", lambda event: calls.append(event))
    # The child's own center (x=95) is clipped away; the visible part is x 100..170.
    window.simulate("click", node=child)
    assert len(calls) == 1
    window.simulate("pointer_down", node=child, x=5.0, y=5.0)  # local x 5 is window x 25: clipped
    assert len(calls) == 1


def test_a_fully_clipped_node_is_not_hit_by_a_node_aimed_event():
    window, clip, _child = scene()
    hidden = window.create("box", position="absolute", x=-90.0, y=10.0, width=50.0, height=30.0)
    clip.add_child(hidden)
    window.advance(16)
    calls = []
    hidden.on("pointer_down", lambda event: calls.append(event))
    window.simulate("click", node=hidden)
    assert calls == []
