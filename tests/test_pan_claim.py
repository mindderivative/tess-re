"""`on("pan", fn, claim_axis=...)`: a pan handler takes one axis and leaves the other to the list.

Simulated touches, as in `test_touch.py`.
"""

import pytest

from tess_re import Window


def scene(claim=None):
    """A scroll view holding a row that listens for `pan`."""
    window = Window(width=200, height=200)
    window.root.set(padding=0)
    view = window.create("scroll_view", width=200, height=200)
    window.root.add_child(view)
    content = window.create("box", width=200, height=1000)
    view.add_child(content)
    row = window.create("box", width=200, height=200)
    content.add_child(row)
    log = []
    if claim is None:
        row.on("pan", log.append)
    else:
        row.on("pan", log.append, claim_axis=claim)
    window.snapshot()
    return window, view, content, row, log


def touch(window, phase, x, y):
    window.simulate(f"touch_{phase}", x=x, y=y, id=0)


def drag(window, start, *moves, ms=0):
    touch(window, "start", *start)
    for point in moves:
        if ms:
            window.advance(ms)
        touch(window, "move", *point)
    touch(window, "end", *moves[-1])


def phases(log):
    return [e.phase for e in log]


SIDEWAYS = ((50, 150), (90, 140), (130, 130))   # 80 right, 20 up
UPWARD = ((100, 150), (90, 110), (80, 70))      # 20 left, 80 up


@pytest.mark.parametrize("claim,path,taken,other,total", [("x", SIDEWAYS, "x", "y", 80),
                                                          ("y", UPWARD, "y", "x", -80)])
def test_a_claimed_axis_is_the_listeners_with_no_travel_on_the_other(claim, path, taken, other,
                                                                     total):
    window, view, _, _, log = scene(claim)
    drag(window, *path)
    assert phases(log) == ["began", "changed", "ended"]
    assert view.get("scroll_offset") == 0
    for event in log:
        assert getattr(event, f"delta_{other}") == 0
        assert getattr(event, f"total_{other}") == 0
        assert getattr(event, f"velocity_{other}") == 0
    assert getattr(log[-1], f"total_{taken}") == total


@pytest.mark.parametrize("claim,path,scrolled", [("x", UPWARD, 80), ("y", SIDEWAYS, 20),
                                                 ("none", UPWARD, 80), ("none", SIDEWAYS, 20)])
def test_a_lost_listener_hears_only_cancelled_and_the_list_scrolls(claim, path, scrolled):
    window, view, _, _, log = scene(claim)
    drag(window, *path)
    assert phases(log) == ["cancelled"]
    event = log[0]
    assert (event.delta_x, event.delta_y, event.total_x, event.total_y) == (0, 0, 0, 0)
    assert (event.velocity_x, event.velocity_y) == (0, 0)
    assert view.get("scroll_offset") == scrolled


@pytest.mark.parametrize("claim", [None, "both"])
def test_the_default_takes_every_pan(claim):
    window, view, _, _, log = scene(claim)
    drag(window, *UPWARD)
    assert phases(log) == ["began", "changed", "ended"]
    assert (log[-1].total_x, log[-1].total_y) == (-20, -80)
    assert view.get("scroll_offset") == 0


def test_the_direction_is_read_once_when_the_slop_is_passed():
    window, view, _, _, log = scene("x")
    drag(window, (50, 150), (80, 150), (80, 40))
    assert phases(log) == ["began", "changed", "ended"]
    assert [e.delta_y for e in log] == [0, 0, 0]
    assert view.get("scroll_offset") == 0


def test_a_tie_is_horizontal():
    window, view, _, _, log = scene("x")
    drag(window, (100, 150), (60, 110))
    assert phases(log) == ["began", "ended"]
    assert view.get("scroll_offset") == 0


def test_the_nearest_listener_that_takes_the_direction_wins():
    window, view, content, _, log = scene("x")
    outer = []
    content.on("pan", outer.append)
    drag(window, *UPWARD)
    assert phases(log) == ["cancelled"]
    assert phases(outer) == ["began", "changed", "ended"]
    assert outer[-1].total_y == -80
    assert view.get("scroll_offset") == 0

    log.clear()
    outer.clear()
    drag(window, *SIDEWAYS)
    # The row's claim is the pan's: the ancestor it bubbles to sees the same event.
    assert phases(log) == phases(outer) == ["began", "changed", "ended"]
    assert outer[-1].total_y == 0


def test_an_ancestor_that_does_not_take_the_direction_is_told_so():
    window, _, content, _, log = scene("x")
    outer = []
    content.on("pan", outer.append, claim_axis="y")
    drag(window, *SIDEWAYS)
    assert phases(log) == ["began", "changed", "ended"]
    assert phases(outer) == ["cancelled"]


def test_stop_on_a_lost_listener_keeps_nothing_from_another():
    window, _, content, row, log = scene("x")
    heard = []

    def stop(event):
        heard.append(event.phase)
        event.stop()

    row.on("pan", stop, claim_axis="x")
    content.on("pan", log.append, claim_axis="x")
    drag(window, *UPWARD)
    assert heard == ["cancelled"]
    assert phases(log) == ["cancelled"]


@pytest.mark.parametrize("claim,coasts", [("x", True), ("y", False)])
def test_only_a_lost_pan_coasts(claim, coasts):
    window, view, _, _, _ = scene(claim)
    drag(window, (100, 190), (100, 150), (100, 110), ms=20)
    released = view.get("scroll_offset")
    window.advance(200)
    assert (view.get("scroll_offset") > released) is coasts


def test_a_swipe_still_reaches_the_claiming_node():
    window, _, _, row, _ = scene("x")
    swipes = []
    row.on("swipe", lambda e: swipes.append(e.direction))
    drag(window, (40, 100), (90, 100), (140, 100), ms=20)
    assert swipes == ["right"]


def test_a_cancelled_touch_cancels_the_claimed_pan():
    window, _, _, _, log = scene("x")
    touch(window, "start", 50, 150)
    touch(window, "move", 100, 150)
    touch(window, "cancel", 100, 150)
    assert phases(log) == ["began", "cancelled"]


def test_registering_again_or_removing_drops_the_claim():
    window, view, _, row, log = scene("x")
    row.on("pan", log.append)
    drag(window, *UPWARD)
    assert phases(log) == ["began", "changed", "ended"]
    assert view.get("scroll_offset") == 0

    log.clear()
    row.on("pan", log.append, claim_axis="none")
    row.off("pan")
    drag(window, *UPWARD)
    assert log == []
    assert view.get("scroll_offset") == 80


def test_a_bad_claim_is_an_error_and_changes_nothing():
    window, _, _, row, log = scene("x")
    with pytest.raises(ValueError, match="claim_axis"):
        row.on("pan", log.append, claim_axis="z")
    with pytest.raises(ValueError, match="claim_axis"):
        row.on("click", log.append, claim_axis="x")
    row.on("click", log.append, claim_axis="both")
    row.off("click")
    drag(window, *UPWARD)
    assert phases(log) == ["cancelled"]
