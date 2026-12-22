"""`App.toplevels` and `Toplevel` (TRE-4): the window list of the compositor, with no compositor.

`App.simulate_toplevels` makes a watch nothing is asked about and `App.simulate("toplevel_open", ...)`
moves it, so what the watch does with a change (the handlers, the idempotence, the request rules) is
checked here; the Wayland thread under the real thing is checked by `tests/test_toplevels_live.py`.
"""

import pytest

import tess_re
from tess_re import App, UnsupportedPlatform


def watch_with_log(**extra):
    app = App()
    log = []
    watch = app.simulate_toplevels(
        on_open=lambda t: log.append(("open", t.id, t.title)),
        on_change=lambda t: log.append(("change", t.id, t.title)),
        on_close=lambda t: log.append(("close", t.id, t.alive)),
        **extra,
    )
    return app, watch, log


def test_open_change_close_call_the_handlers_in_order():
    app, watch, log = watch_with_log()
    assert watch.windows == []
    app.simulate("toplevel_open", watch=watch, id="a1", title="Term", app_id="foot")
    app.simulate("toplevel_change", watch=watch, id="a1", title="Term: ls", app_id="foot")
    app.simulate("toplevel_close", watch=watch, id="a1")
    assert log == [("open", "a1", "Term"), ("change", "a1", "Term: ls"), ("close", "a1", False)]
    assert watch.windows == []


def test_a_toplevel_reads_what_the_compositor_said_and_stays_readable_after_it_closes():
    app, watch, _ = watch_with_log()
    app.simulate("toplevel_open", watch=watch, id="a1", title="Term", app_id="foot")
    (window,) = watch.windows
    assert (window.id, window.title, window.app_id) == ("a1", "Term", "foot")
    assert window.state is None and window.control is False and window.outputs == ()
    assert window.alive
    app.simulate("toplevel_close", watch=watch, id="a1")
    assert not window.alive and window.title == "Term"


def test_a_repeat_changes_nothing_and_calls_no_handler():
    app, watch, log = watch_with_log()
    for _ in range(2):
        app.simulate("toplevel_open", watch=watch, id="a1", title="T")
    app.simulate("toplevel_change", watch=watch, id="a1", title="T")
    app.simulate("toplevel_close", watch=watch, id="nope")
    assert log == [("open", "a1", "T")]
    assert len(watch.windows) == 1


def test_a_second_open_of_a_known_window_is_a_change():
    app, watch, log = watch_with_log()
    app.simulate("toplevel_open", watch=watch, id="a1", title="One")
    app.simulate("toplevel_open", watch=watch, id="a1", title="Two")
    assert log == [("open", "a1", "One"), ("change", "a1", "Two")]


def test_windows_keep_the_order_they_opened_in():
    app, watch, _ = watch_with_log()
    for window_id in ("c", "a", "b"):
        app.simulate("toplevel_open", watch=watch, id=window_id)
    assert [w.id for w in watch.windows] == ["c", "a", "b"]


def test_state_is_a_frozenset_and_gives_control():
    app, watch, _ = watch_with_log()
    app.simulate("toplevel_open", watch=watch, id="a1", state=["activated", "maximized"])
    (window,) = watch.windows
    assert window.state == frozenset({"activated", "maximized"})
    assert isinstance(window.state, frozenset)
    assert window.control is True


def test_requests_need_control_and_a_simulated_watch_records_them():
    app, watch, _ = watch_with_log()
    app.simulate("toplevel_open", watch=watch, id="plain", title="No control")
    app.simulate("toplevel_open", watch=watch, id="ctl", state=[])
    plain, ctl = watch.windows
    for call in (plain.activate, plain.close, lambda: plain.set_minimized(True)):
        with pytest.raises(UnsupportedPlatform, match="cannot be controlled"):
            call()
    ctl.activate()
    ctl.set_minimized(True)
    ctl.set_minimized(False)
    ctl.close()
    assert watch.simulated_requests == [
        ("ctl", "activate"), ("ctl", "minimize"), ("ctl", "restore"), ("ctl", "close"),
    ]
    app.simulate("toplevel_close", watch=watch, id="ctl")
    ctl.activate()  # a window that is gone is not an error, and asks for nothing
    assert len(watch.simulated_requests) == 4


def test_a_handler_may_take_no_argument_and_a_raising_one_does_not_stop_the_next():
    app = App()
    seen = []

    def boom(_):
        raise RuntimeError("handler failure")

    watch = app.simulate_toplevels(on_open=boom, on_close=lambda: seen.append("closed"))
    app.simulate("toplevel_open", watch=watch, id="a")
    assert [w.id for w in watch.windows] == ["a"], "the window is listed though the handler raised"
    app.simulate("toplevel_close", watch=watch, id="a")
    assert seen == ["closed"]


def test_on_and_off_and_their_errors():
    app, watch, log = watch_with_log()
    watch.off("open")
    app.simulate("toplevel_open", watch=watch, id="a")
    assert log == []
    watch.on("open", lambda t: log.append(("again", t.id)))
    app.simulate("toplevel_open", watch=watch, id="b")
    assert log == [("again", "b")]
    with pytest.raises(ValueError, match="unknown event"):
        watch.on("opened", lambda t: None)
    with pytest.raises(ValueError, match="unknown event"):
        watch.off("opened")
    with pytest.raises(TypeError, match="callable"):
        watch.on("open", 3)


def test_close_stops_events_clears_the_list_and_frees_the_slot():
    app, watch, log = watch_with_log()
    app.simulate("toplevel_open", watch=watch, id="a")
    watch.close()
    watch.close()
    assert watch.closed and watch.windows == []
    with pytest.raises(ValueError, match="closed or belongs to another app"):
        app.simulate("toplevel_open", watch=watch, id="b")
    assert log == [("open", "a", "")]
    watches = [app.simulate_toplevels() for _ in range(4)]
    with pytest.raises(RuntimeError, match="at most 4"):
        app.simulate_toplevels()
    watches[0].close()
    app.simulate_toplevels()


def test_simulate_checks_its_fields():
    app, watch, _ = watch_with_log()
    with pytest.raises(ValueError, match="needs `watch`"):
        app.simulate("toplevel_open", id="a")
    with pytest.raises(ValueError, match="needs `id`"):
        app.simulate("toplevel_open", watch=watch)
    with pytest.raises(ValueError, match="unknown field"):
        app.simulate("toplevel_open", watch=watch, id="a", colour="red")
    with pytest.raises(ValueError, match="unknown field"):
        app.simulate("toplevel_close", watch=watch, id="a", title="x")
    with pytest.raises(ValueError, match="unknown window state"):
        app.simulate("toplevel_open", watch=watch, id="a", state=["floating"])
    with pytest.raises(ValueError, match="unknown event"):
        app.simulate("toplevel_moved", watch=watch, id="a")
    with pytest.raises(TypeError, match="ToplevelWatch"):
        app.simulate("toplevel_open", watch=3, id="a")
    other = App().simulate_toplevels()
    with pytest.raises(ValueError, match="belongs to another app"):
        app.simulate("toplevel_open", watch=other, id="a")


def test_supports_names_are_known_and_false_without_a_compositor(monkeypatch):
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    assert tess_re.supports("toplevel_list", refresh=True) is False
    assert tess_re.supports("toplevel_control", refresh=True) is False


def test_without_a_compositor_toplevels_raises_unsupported(monkeypatch):
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    with pytest.raises(UnsupportedPlatform, match="ext_foreign_toplevel_list_v1"):
        App().toplevels()
