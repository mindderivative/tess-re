"""`App.idle_watch` and `IdleWatch` without a compositor: argument checks, the handler rules, the
limit, `close`, and the events through `simulate`. The compositor side is
`tests/test_idle_notify_live.py`.
"""

import math
import os

import pytest

from tess_re import App, IdleWatch

HAS_DISPLAY = bool(os.environ.get("WAYLAND_DISPLAY"))
no_display = pytest.mark.skipif(HAS_DISPLAY, reason="checks the answers where no compositor is reachable")


@no_display
def test_without_a_compositor_idle_watch_is_none():
    assert App().idle_watch(5) is None


@pytest.mark.parametrize("seconds", [0, -1, 0.0, math.nan, math.inf, -math.inf, 2073601, 1e300])
def test_seconds_must_be_finite_above_zero_and_at_most_24_days(seconds):
    app = App()
    with pytest.raises(ValueError):
        app.idle_watch(seconds)
    with pytest.raises(ValueError):
        app.simulate_idle_watch(seconds)


def test_the_longest_watch_is_24_days():
    watch = App().simulate_idle_watch(2073600)
    assert isinstance(watch, IdleWatch)
    assert watch.seconds == 2073600
    watch.close()


def test_a_handler_must_be_callable():
    app = App()
    with pytest.raises(TypeError):
        app.simulate_idle_watch(1, on_idle=5)  # type: ignore[arg-type]
    watch = app.simulate_idle_watch(1)
    with pytest.raises(TypeError):
        watch.on("idle", "no")  # type: ignore[arg-type]
    with pytest.raises(ValueError):
        watch.on("lock", lambda: None)  # type: ignore[arg-type]
    with pytest.raises(ValueError):
        watch.off("lock")  # type: ignore[arg-type]


def test_idle_and_resume_reach_the_handlers_with_the_watch_or_nothing():
    app = App()
    seen = []
    watch = app.simulate_idle_watch(
        30, on_idle=lambda w: seen.append(("idle", w, w.idle)), on_resume=lambda: seen.append("resume")
    )
    assert watch.idle is False and watch.closed is False and watch.respect_inhibitors is True
    app.simulate("idle", watch=watch)
    assert seen == [("idle", watch, True)]
    assert watch.idle is True
    app.simulate("resume", watch=watch)
    assert seen[1:] == ["resume"]
    assert watch.idle is False


def test_a_repeated_state_is_ignored():
    app = App()
    calls = []
    watch = app.simulate_idle_watch(1, on_idle=lambda: calls.append("idle"), on_resume=lambda: calls.append("resume"))
    app.simulate("resume", watch=watch)  # already not idle
    app.simulate("idle", watch=watch)
    app.simulate("idle", watch=watch)
    app.simulate("resume", watch=watch)
    app.simulate("resume", watch=watch)
    assert calls == ["idle", "resume"]


def test_on_and_off_replace_and_remove_handlers_and_a_handler_may_remove_itself():
    app = App()
    calls = []
    watch = app.simulate_idle_watch(1)
    watch.on("idle", lambda: calls.append("first"))
    watch.on("idle", lambda: calls.append("second"))
    app.simulate("idle", watch=watch)
    app.simulate("resume", watch=watch)
    watch.off("idle")
    app.simulate("idle", watch=watch)
    assert calls == ["second"]
    watch.on("resume", lambda w: (calls.append("resume"), w.off("resume")))
    app.simulate("resume", watch=watch)
    app.simulate("idle", watch=watch)
    app.simulate("resume", watch=watch)
    assert calls == ["second", "resume"]


def test_a_raising_handler_is_logged_and_the_state_still_moves():
    app = App()

    def boom():
        raise RuntimeError("handler failed")

    watch = app.simulate_idle_watch(1, on_idle=boom)
    app.simulate("idle", watch=watch)
    assert watch.idle is True


def test_each_watch_has_its_own_state_and_handlers():
    app = App()
    calls = []
    a = app.simulate_idle_watch(1, on_idle=lambda: calls.append("a"))
    b = app.simulate_idle_watch(2, respect_inhibitors=False, on_idle=lambda: calls.append("b"))
    assert b.respect_inhibitors is False and b.seconds == 2
    app.simulate("idle", watch=b)
    assert calls == ["b"] and b.idle and not a.idle


def test_close_is_idempotent_stops_events_and_drops_the_handlers():
    app = App()
    calls = []
    watch = app.simulate_idle_watch(1, on_idle=lambda: calls.append("idle"))
    app.simulate("idle", watch=watch)
    watch.close()
    watch.close()
    assert watch.closed is True and watch.idle is False
    app.simulate("resume", watch=watch)
    app.simulate("idle", watch=watch)
    assert calls == ["idle"]
    watch.on("idle", lambda: calls.append("late"))  # ignored on a closed watch
    app.simulate("idle", watch=watch)
    assert calls == ["idle"]


def test_at_most_eight_watches_are_open_and_closing_frees_a_slot():
    app = App()
    watches = [app.simulate_idle_watch(1) for _ in range(8)]
    with pytest.raises(RuntimeError):
        app.simulate_idle_watch(1)
    watches[3].close()
    ninth = app.simulate_idle_watch(1)
    assert not ninth.closed
    with pytest.raises(RuntimeError):
        app.simulate_idle_watch(1)
    # The limit is per app.
    App().simulate_idle_watch(1)


def test_simulate_needs_a_watch_of_this_app():
    app = App()
    with pytest.raises(ValueError):
        app.simulate("idle")
    with pytest.raises(TypeError):
        app.simulate("idle", watch="no")
    with pytest.raises(ValueError):
        app.simulate("idle", watch=app.simulate_idle_watch(1), other=1)
    with pytest.raises(ValueError):
        app.simulate("idle", watch=App().simulate_idle_watch(1))


def test_the_repr_names_the_state():
    watch = App().simulate_idle_watch(1.5)
    assert repr(watch) == "IdleWatch(seconds=1.5, respect_inhibitors=True, idle=False, closed=False)"
