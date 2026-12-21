"""Tablet and stylus events: routing, capture, fields and `simulate("tablet", ...)`.

No tablet hardware needed: `window.simulate("tablet", ...)` delivers the same `InputEvent::Tablet`
a platform would. Nothing here is a live test.
"""

import pytest

from tess_re import Window


def scene():
    window = Window(width=400, height=300)
    window.root.set(padding=0)
    canvas = window.create("box", width=200, height=200, x=20, y=20, position="absolute",
                           fill=(200, 200, 200, 255))
    other = window.create("box", width=100, height=100, x=250, y=20, position="absolute",
                          fill=(100, 100, 100, 255))
    window.root.add_child(canvas)
    window.root.add_child(other)
    log = []
    canvas.on("tablet", lambda e: log.append(("canvas", e)))
    other.on("tablet", lambda e: log.append(("other", e)))
    return window, canvas, other, log


def seen(log):
    return [(who, e.phase) for who, e in log]


def pen(window, phase, x, y, **fields):
    window.simulate("tablet", x=x, y=y, phase=phase, **fields)


def test_an_event_carries_every_field():
    window, canvas, other, log = scene()
    window.simulate("tablet", node=canvas, x=30, y=40, phase="down", tool="brush", pressure=0.5,
                    tilt_x=12.5, tilt_y=-30, distance=0.0, twist=90, buttons=["barrel2", "barrel"],
                    shift=True)
    (who, e), = log
    assert who == "canvas"
    assert e.type == "tablet"
    assert e.phase == "down" and e.tool == "brush"
    assert (e.pressure, e.tilt_x, e.tilt_y, e.distance, e.twist) == (0.5, 12.5, -30.0, 0.0, 90.0)
    # The names come in a fixed order, and the tip is the engine's: the tool touches.
    assert e.buttons == ["tip", "barrel", "barrel2"]
    # Window position and the position local to the node the listener is on.
    assert (e.window_x, e.window_y) == (50.0, 60.0)
    assert (e.x, e.y) == (30.0, 40.0)
    assert e.target == canvas and e.current == canvas
    assert e.shift is True and e.ctrl is False


def test_a_hovering_tool_reports_to_the_node_under_it():
    window, canvas, other, log = scene()
    pen(window, "proximity_in", 100, 100)
    pen(window, "move", 110, 100)
    pen(window, "move", 300, 50)
    pen(window, "proximity_out", 300, 50)
    assert seen(log) == [("canvas", "proximity_in"), ("canvas", "move"), ("other", "move"),
                         ("other", "proximity_out")]
    # Hovering is not touching.
    assert all(e.buttons == [] for _, e in log)


def test_a_touching_tool_is_captured_by_the_node_it_touched_down_on():
    window, canvas, other, log = scene()
    pen(window, "down", 100, 100, pressure=0.3)
    pen(window, "move", 300, 50, pressure=0.6)        # over `other`
    pen(window, "move", 390, 290, pressure=0.7)       # over nothing
    pen(window, "up", 300, 50)
    assert seen(log) == [("canvas", "down"), ("canvas", "move"), ("canvas", "move"),
                         ("canvas", "up")]
    assert [e.buttons for _, e in log] == [["tip"], ["tip"], ["tip"], []]
    # The local position is read where the pen is, even outside the captured node.
    assert (log[1][1].window_x, log[1][1].x) == (300.0, 280.0)
    # After the up the tool hovers over what is under it again.
    pen(window, "move", 300, 50)
    assert seen(log)[-1] == ("other", "move")


def test_a_pen_and_an_eraser_are_captured_on_their_own():
    window, canvas, other, log = scene()
    pen(window, "down", 100, 100, tool="pen")
    pen(window, "down", 300, 50, tool="eraser")
    del log[:]
    pen(window, "move", 300, 50, tool="pen")
    pen(window, "move", 100, 100, tool="eraser")
    assert [(who, e.tool) for who, e in log] == [("canvas", "pen"), ("other", "eraser")]
    pen(window, "up", 100, 100, tool="pen")
    pen(window, "move", 100, 100, tool="eraser")
    assert (log[-1][0], log[-1][1].buttons) == ("other", ["tip"])


def test_tip_follows_the_phase_whatever_the_source_says():
    window, canvas, other, log = scene()
    pen(window, "down", 100, 100, buttons=[])
    pen(window, "move", 100, 100, buttons=["barrel"])
    pen(window, "up", 100, 100, buttons=["tip", "barrel"])
    pen(window, "move", 100, 100, buttons=["tip"])
    assert [e.buttons for _, e in log] == [["tip"], ["tip", "barrel"], ["barrel"], []]


def test_going_out_of_range_while_touching_lifts_first():
    window, canvas, other, log = scene()
    pen(window, "down", 100, 100)
    pen(window, "proximity_out", 100, 100)
    assert seen(log) == [("canvas", "down"), ("canvas", "up"), ("canvas", "proximity_out")]
    assert log[1][1].pressure == 0.0 and log[1][1].buttons == []
    # The stroke is over: the next event hovers.
    pen(window, "move", 300, 50)
    assert seen(log)[-1] == ("other", "move")


def test_coming_back_in_range_or_touching_down_again_ends_the_old_stroke_first():
    window, canvas, other, log = scene()
    pen(window, "down", 100, 100)
    pen(window, "down", 300, 50)          # the `up` was lost: the first stroke ends, a second begins
    assert seen(log) == [("canvas", "down"), ("canvas", "up"), ("other", "down")]
    assert log[1][1].buttons == [] and log[1][1].pressure == 0.0
    assert log[2][1].buttons == ["tip"]
    pen(window, "proximity_in", 100, 100)
    assert seen(log)[-2:] == [("other", "up"), ("canvas", "proximity_in")]
    # Every down has met its up.
    phases = [e.phase for _, e in log]
    assert phases.count("down") == phases.count("up") == 2


def test_the_event_bubbles_and_stop_ends_it():
    window, canvas, other, log = scene()
    heard = []
    window.root.on("tablet", lambda e: heard.append((e.target, e.current)))
    pen(window, "move", 100, 100)
    assert heard == [(canvas, window.root)]
    canvas.on("tablet", lambda e: e.stop())
    pen(window, "move", 100, 100)
    assert len(heard) == 1


def test_nothing_is_emulated():
    window, canvas, other, log = scene()
    pointer = []
    for name in ("pointer_down", "pointer_move", "pointer_up", "click", "wheel", "touch_start"):
        canvas.on(name, lambda e, name=name: pointer.append(name))
    pen(window, "proximity_in", 100, 100)
    pen(window, "down", 100, 100, pressure=1.0)
    pen(window, "move", 120, 100, pressure=1.0)
    pen(window, "up", 120, 100)
    assert len(log) == 4
    assert pointer == []


def test_a_node_that_leaves_during_a_stroke_ends_it_quietly():
    window, canvas, other, log = scene()
    pen(window, "down", 100, 100)
    canvas.remove()
    del log[:]
    pen(window, "move", 100, 100)
    pen(window, "up", 100, 100)
    assert log == []
    # The capture is gone: a hover finds what is under the tool now.
    pen(window, "move", 300, 50)
    assert seen(log) == [("other", "move")]


def test_a_tool_over_nothing_that_listens_reports_nowhere():
    window, canvas, other, log = scene()
    pen(window, "move", 390, 290)
    assert log == []


def test_defaults_are_a_pen_with_nothing_pressed():
    window, canvas, other, log = scene()
    pen(window, "move", 100, 100)
    e = log[0][1]
    assert (e.tool, e.pressure, e.tilt_x, e.tilt_y, e.distance, e.twist, e.buttons) == (
        "pen", 0.0, 0.0, 0.0, 0.0, 0.0, [])


@pytest.mark.parametrize("fields, message", [
    ({}, "phase"),
    ({"phase": "hover"}, "phase"),
    ({"phase": "move", "tool": "stylus"}, "tool"),
    ({"phase": "move", "pressure": 1.5}, "pressure"),
    ({"phase": "move", "pressure": -0.1}, "pressure"),
    ({"phase": "move", "tilt_x": 91}, "tilt_x"),
    ({"phase": "move", "tilt_y": float("nan")}, "tilt_y"),
    ({"phase": "move", "distance": 2}, "distance"),
    ({"phase": "move", "twist": 400}, "twist"),
    ({"phase": "move", "twist": 360}, "twist"),
    ({"phase": "move", "buttons": ["middle"]}, "buttons"),
    ({"phase": "move", "buttons": "tip"}, "buttons"),
    ({"phase": "move", "nonsense": 1}, "nonsense"),
])
def test_bad_simulate_arguments_name_the_problem(fields, message):
    window, canvas, other, log = scene()
    with pytest.raises(ValueError, match=message):
        window.simulate("tablet", x=100, y=100, **fields)
    assert log == []


def test_a_position_is_needed():
    window, canvas, other, log = scene()
    with pytest.raises(ValueError, match="tablet"):
        window.simulate("tablet", phase="move")


def modal_scene():
    """The scene with a small modal layer at (300, 200), clear of both boxes."""
    window, canvas, other, log = scene()
    dialog = window.create("box", width=60, height=60, x=300, y=200, position="absolute",
                           fill=(255, 255, 255, 255))
    dialog.on("tablet", lambda e: log.append(("dialog", e)))
    return window, canvas, other, dialog, log


def test_an_open_modal_layer_blocks_a_tool_over_the_page_beneath():
    window, canvas, other, dialog, log = modal_scene()
    window.show_layer(dialog, modal=True)
    pen(window, "proximity_in", 100, 100)
    pen(window, "down", 100, 100, pressure=0.5)
    pen(window, "move", 110, 100, pressure=0.5)
    pen(window, "up", 110, 100)
    assert log == []
    # Over the layer the tool reports to the layer.
    pen(window, "move", 320, 220)
    assert seen(log) == [("dialog", "move")]
    # A stroke cannot start under the layer and wander into view: it never began.
    del log[:]
    pen(window, "down", 100, 100)
    pen(window, "move", 320, 220)
    pen(window, "up", 320, 220)
    assert log == []


def test_a_stroke_begun_before_a_modal_layer_opened_keeps_its_capture():
    window, canvas, other, dialog, log = modal_scene()
    pen(window, "down", 100, 100)
    window.show_layer(dialog, modal=True)
    pen(window, "move", 320, 220)         # over the layer: still the canvas's stroke
    pen(window, "move", 100, 100)
    pen(window, "up", 100, 100)
    assert seen(log) == [("canvas", "down"), ("canvas", "move"), ("canvas", "move"),
                         ("canvas", "up")]
    # Afterward the layer blocks again.
    pen(window, "move", 100, 100)
    assert len(log) == 4
