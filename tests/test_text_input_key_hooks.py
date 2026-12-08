"""Cancelable key hooks of a `text_input`: `event.prevent_default()` on a `key_down` stops the engine
handling that key, and the cancelable `before_input` event refuses any edit of the text. All
headless, through `Window.simulate`, which sends a key the way a live key press does (the named key
first, then the engine's key, shortcut or text). Every case runs on a `Window` and on a `LayerWindow`:
both reach the same input pipeline."""

import time

import pytest

from helpers import add
from tess_re import LayerWindow, Window


@pytest.fixture(params=["window", "layer"])
def make_window(request, monkeypatch):
    """A function building the window under test: no display, so a layer surface can be built."""
    monkeypatch.delenv("WAYLAND_DISPLAY", raising=False)
    monkeypatch.delenv("DISPLAY", raising=False)

    def build():
        if request.param == "window":
            return Window(width=400, height=300)
        return LayerWindow("key-hooks", layer="top", anchor=("top", "left"), size=(400, 300))

    return build


def editor(make_window, text="", **props):
    window = make_window()
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    props = {"multiline": True, **props}
    node = add(window, "text_input", width=200, height=100, text=text, caret_visible=False, **props)
    node.focus()
    return window, node


def key(window, name, **modifiers):
    window.simulate("key_down", key=name, **modifiers)


def watch(node):
    """Records `input` and `change`: what an edit that happened would fire."""
    fired = []
    node.on("input", lambda e: fired.append(("input", e.text)))
    node.on("change", lambda e: fired.append(("change", e.new_value)))
    return fired


def prevent(node, *names):
    """A `key_down` listener that prevents the keys in `names` (all of them if none) and records the rest."""
    seen = []

    def listener(e):
        seen.append(e.key)
        if not names or e.key in names:
            e.prevent_default()

    node.on("key_down", listener)
    return seen


# --- key_down + prevent_default --------------------------------------------------------------------


def test_a_prevented_character_is_not_typed(make_window):
    window, node = editor(make_window, "hello")
    fired = watch(node)
    prevent(node, "x")
    key(window, "x")
    assert node.get("text") == "hello" and node.get("selection") == (5, 5)
    assert fired == [], "nothing was typed, so no input or change"
    key(window, "y")
    assert node.get("text") == "helloy"
    assert ("input", "y") in fired


def test_a_prevented_backspace_and_delete_do_not_delete(make_window):
    window, node = editor(make_window, "hello")
    prevent(node, "backspace", "delete")
    key(window, "backspace")
    assert node.get("text") == "hello" and node.get("selection") == (5, 5)
    node.set(selection=(2, 2))
    key(window, "delete")
    assert node.get("text") == "hello" and node.get("selection") == (2, 2)
    node.set(selection=(1, 4))
    key(window, "backspace")
    assert node.get("text") == "hello" and node.get("selection") == (1, 4), "a selection stays selected too"


def test_a_prevented_ctrl_backspace_deletes_no_word(make_window):
    window, node = editor(make_window, "one two")
    prevent(node, "backspace")
    key(window, "backspace", ctrl=True)
    assert node.get("text") == "one two"
    node.off("key_down")
    key(window, "backspace", ctrl=True)
    assert node.get("text") == "one ", "the same key deletes the word once nothing prevents it"


def test_a_prevented_ctrl_z_undoes_nothing_and_a_prevented_ctrl_y_redoes_nothing(make_window):
    window, node = editor(make_window, "", history=True)
    window.simulate("input", text="a")
    window.advance(1000)
    window.simulate("input", text="b")
    assert node.get("text") == "ab"
    seen = prevent(node, "z", "y")
    key(window, "z", ctrl=True)
    assert node.get("text") == "ab" and node.get("can_redo") is False
    assert seen == ["z"]
    node.off("key_down")
    key(window, "z", ctrl=True)
    assert node.get("text") == "a"
    prevent(node, "z", "y")
    key(window, "y", ctrl=True)
    key(window, "z", ctrl=True, shift=True)
    assert node.get("text") == "a" and node.get("can_redo") is True


def test_a_prevented_tab_inserts_no_tab_and_a_prevented_single_line_tab_keeps_the_focus(make_window):
    window, node = editor(make_window, "ab")
    prevent(node, "tab")
    key(window, "tab")
    assert node.get("text") == "ab"
    # A single-line input hands Tab to focus traversal: prevented, focus stays.
    window2, single = editor(make_window, "x", multiline=False)
    other = add(window2, "box", width=20, height=20, focusable=True)
    prevent(single, "tab")
    key(window2, "tab")
    assert single.get("focused") and not other.get("focused")
    single.off("key_down")
    key(window2, "tab")
    assert other.get("focused") and not single.get("focused"), "unprevented, Tab moves the focus as before"


def test_prevented_caret_keys_and_select_all_leave_the_selection_alone(make_window):
    window, node = editor(make_window, "hello")
    prevent(node, "arrow_left", "home", "a")
    key(window, "arrow_left")
    key(window, "home", shift=True)
    key(window, "a", ctrl=True)
    assert node.get("selection") == (5, 5)
    node.off("key_down")
    key(window, "a", ctrl=True)
    assert node.get("selection") == (0, 5)


def test_a_listener_that_does_not_prevent_changes_nothing(make_window):
    window, node = editor(make_window, "hello", history=True)
    seen = []
    node.on("key_down", lambda e: seen.append((e.key, node.get("text"), node.get("selection"))))
    key(window, "x")
    key(window, "backspace")
    key(window, "arrow_left")
    assert node.get("text") == "hello" and node.get("selection") == (4, 4)
    # The listener saw every key before the engine handled it.
    assert seen == [("x", "hello", (5, 5)), ("backspace", "hellox", (6, 6)), ("arrow_left", "hello", (5, 5))]


def test_the_default_prevented_property_and_a_prevention_by_an_ancestor(make_window):
    window, node = editor(make_window, "")
    states = []

    def first(e):
        states.append(e.default_prevented)
        e.prevent_default()
        states.append(e.default_prevented)

    window.root.on("key_down", first)
    node.on("key_down", lambda e: states.append(e.default_prevented))
    key(window, "q")
    # The field's own listener runs first (the event bubbles up), so the ancestor prevents after it.
    assert node.get("text") == "" and states == [False, False, True]


def test_prevent_default_on_a_key_up_and_on_other_events_is_an_error(make_window):
    window, node = editor(make_window, "")
    errors = []

    def release(e):
        try:
            e.prevent_default()
        except ValueError as err:
            errors.append(str(err))

    node.on("key_up", release)
    node.on("input", release)
    window.simulate("key_up", key="a")
    window.simulate("input", text="b")
    assert len(errors) == 2 and all("can't be cancelled" in e for e in errors)
    assert node.get("text") == "b"


def test_prevent_default_on_a_key_in_a_node_that_is_not_a_text_input_changes_nothing(make_window):
    window = make_window()
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    first = add(window, "box", width=20, height=20, focusable=True)
    second = add(window, "box", width=20, height=20, focusable=True)
    first.focus()
    first.on("key_down", lambda e: e.prevent_default())
    key(window, "tab")
    assert second.get("focused") and not first.get("focused")


def test_a_prevented_key_with_no_engine_event_does_not_swallow_the_next_input(make_window):
    window, node = editor(make_window, "")
    prevent(node)  # every key
    key(window, "shift")  # a modifier has no engine event to drop
    window.simulate("input", text="a")
    key(window, "f5")
    window.simulate("key_up", key="f5")  # and the release of a key ends its swallow
    window.simulate("input", text="b")  # an input method's commit, say
    assert node.get("text") == "ab"


def test_a_listener_that_moves_focus_does_not_swallow_the_new_focus_typing(make_window):
    window, first = editor(make_window, "")
    second = add(window, "text_input", width=200, height=100, text="", caret_visible=False)

    def hand_over(e):
        e.prevent_default()
        second.focus()

    first.on("key_down", hand_over)
    key(window, "x")
    assert first.get("text") == "" and second.get("text") == "x"


# --- before_input ----------------------------------------------------------------------------------


def record_before(node, prevent_when=None):
    seen = []

    def listener(e):
        seen.append((e.text, e.start, e.end, e.origin, e.selection, node.get("text")))
        if prevent_when is not None and prevent_when(e):
            e.prevent_default()

    node.on("before_input", listener)
    return seen


def test_before_input_reports_typing_at_the_caret_and_over_a_selection(make_window):
    window, node = editor(make_window, "hello world")
    seen = record_before(node)
    key(window, "x")
    node.set(selection=(6, 12))
    window.simulate("input", text="W")
    # The last field is the text before the edit (the event comes first); ranges are UTF-8 bytes.
    assert seen == [
        ("x", 11, 11, "typing", (11, 11), "hello world"),
        ("W", 6, 12, "typing", (6, 12), "hello worldx"),
    ]
    assert node.get("text") == "hello W"


def test_before_input_counts_bytes_not_characters(make_window):
    window, node = editor(make_window, "héllo")
    node.set(selection=(1, 3))
    seen = record_before(node)
    window.simulate("input", text="e")
    assert [s[:4] for s in seen] == [("e", 1, 3, "typing")]


def test_before_input_reports_a_deletion_with_empty_text(make_window):
    window, node = editor(make_window, "one two three")
    seen = record_before(node)
    key(window, "backspace")
    key(window, "backspace", ctrl=True)
    node.set(selection=(0, 3))
    key(window, "delete")
    assert [s[:4] for s in seen] == [
        ("", 12, 13, "delete"),
        ("", 8, 12, "delete"),
        ("", 0, 3, "delete"),
    ]


def test_before_input_names_enter_tab_and_space_typing(make_window):
    window, node = editor(make_window, "")
    seen = record_before(node)
    for name in ("space", "enter", "tab"):
        key(window, name)
    assert [s[:4] for s in seen] == [(" ", 0, 0, "typing"), ("\n", 1, 1, "typing"), ("\t", 2, 2, "typing")]
    assert node.get("text") == " \n\t"


def test_a_prevented_before_input_cancels_the_edit_entirely(make_window):
    window, node = editor(make_window, "hello", history=True)
    fired = watch(node)
    record_before(node, lambda e: True)
    node.set(selection=(1, 3))
    for name, mods in (("x", {}), ("backspace", {}), ("backspace", {"ctrl": True}), ("space", {}), ("enter", {})):
        key(window, name, **mods)
    window.simulate("input", text="paste or IME commit")
    assert node.get("text") == "hello"
    assert node.get("selection") == (1, 3), "the caret and the selection stay as they were"
    assert node.get("can_undo") is False, "nothing was recorded for undo"
    assert fired == []
    node.off("before_input")
    key(window, "x")
    assert node.get("text") == "hxlo"


def test_before_input_can_choose_per_edit(make_window):
    window, node = editor(make_window, "")
    record_before(node, lambda e: e.text.isdigit() is False)
    for ch in "a1b2":
        key(window, ch)
    assert node.get("text") == "12"


def test_a_before_input_listener_that_only_watches_changes_nothing(make_window):
    window, node = editor(make_window, "hello", history=True)
    fired = watch(node)
    seen = record_before(node)
    key(window, "!")
    key(window, "backspace")
    assert node.get("text") == "hello"
    assert len(seen) == 2
    assert [f[0] for f in fired].count("change") == 2


def test_no_before_input_for_an_edit_that_changes_nothing_or_a_read_only_input(make_window):
    window, node = editor(make_window, "ab")
    seen = record_before(node)
    node.set(selection=(0, 0))
    key(window, "backspace")  # nothing before the caret
    key(window, "arrow_right")  # a caret key is no edit
    assert seen == []
    node.set(read_only=True)
    key(window, "x")
    assert seen == [] and node.get("text") == "ab"


def test_a_max_length_cut_is_what_before_input_reports(make_window):
    window, node = editor(make_window, "abc", max_length=5)
    seen = record_before(node)
    window.simulate("input", text="12345")
    assert [s[:4] for s in seen] == [("12", 3, 3, "typing")]
    assert node.get("text") == "abc12"


def test_before_input_for_undo_and_redo_is_the_net_change(make_window):
    window, node = editor(make_window, "", history=True)
    for ch in "hi":
        window.advance(50)
        window.simulate("input", text=ch)
    assert node.get("text") == "hi"
    seen = record_before(node, lambda e: e.origin == "redo")
    key(window, "z", ctrl=True)
    assert node.get("text") == ""
    key(window, "y", ctrl=True)  # refused: the text stays undone
    assert node.get("text") == ""
    assert node.get("can_redo") is True
    key(window, "z", ctrl=True, shift=True)
    assert [s[:4] for s in seen] == [("", 0, 2, "undo"), ("hi", 0, 0, "redo"), ("hi", 0, 0, "redo")]
    # The API's undo() is not user input: no before_input.
    node.off("before_input")
    node.redo()
    again = record_before(node)
    node.undo()
    assert again == []


def test_a_prevented_undo_leaves_the_history_alone(make_window):
    window, node = editor(make_window, "", history=True)
    window.simulate("input", text="a")
    record_before(node, lambda e: e.origin == "undo")
    key(window, "z", ctrl=True)
    assert node.get("text") == "a" and node.get("can_undo") is True


def test_key_down_runs_before_before_input_and_both_before_the_edit(make_window):
    window, node = editor(make_window, "")
    order = []
    node.on("key_down", lambda e: order.append(("key_down", node.get("text"))))
    node.on("before_input", lambda e: order.append(("before_input", node.get("text"))))
    node.on("change", lambda e: order.append(("change", node.get("text"))))
    key(window, "a")
    assert order == [("key_down", ""), ("before_input", ""), ("change", "a")]


# --- the clipboard: paste and cut (skipped where no clipboard service is reachable) ---------------


def needs_clipboard(window, probe="tre-key-hooks-probe"):
    if not window.write_clipboard(probe) or window.read_clipboard() != probe:
        pytest.skip("no OS clipboard service reachable in this environment")


def clipboard_is(window, expected, seconds=2.0):
    """The clipboard's text once it reads `expected` (a write reaches the selection a moment later)."""
    deadline = time.monotonic() + seconds
    text = window.read_clipboard()
    while text != expected and time.monotonic() < deadline:
        time.sleep(0.02)
        text = window.read_clipboard()
    return text


def test_before_input_names_a_paste_and_can_refuse_it(make_window):
    window, node = editor(make_window, "hello")
    needs_clipboard(window, "XY")
    seen = record_before(node, lambda e: e.text == "no")
    node.set(selection=(0, 1))
    key(window, "v", ctrl=True)
    assert [s[:5] for s in seen] == [("XY", 0, 1, "paste", (0, 1))]
    assert node.get("text") == "XYello"
    window.write_clipboard("no")
    assert clipboard_is(window, "no") == "no"
    key(window, "v", ctrl=True)
    assert node.get("text") == "XYello", "a refused paste types nothing"


def test_before_input_names_a_cut_and_a_refused_cut_copies_nothing(make_window):
    window, node = editor(make_window, "hello world")
    needs_clipboard(window, "untouched")
    seen = record_before(node, lambda e: True)
    node.set(selection=(6, 11))
    key(window, "x", ctrl=True)
    assert [s[:5] for s in seen] == [("", 6, 11, "cut", (6, 11))]
    assert node.get("text") == "hello world" and node.get("selection") == (6, 11)
    assert window.read_clipboard() == "untouched"
    node.off("before_input")
    seen = record_before(node)
    key(window, "x", ctrl=True)
    assert node.get("text") == "hello "
    assert [s[3] for s in seen] == ["cut"]


def test_a_prevented_ctrl_v_and_ctrl_x_do_not_reach_the_clipboard_or_the_text(make_window):
    window, node = editor(make_window, "hello")
    needs_clipboard(window, "XY")
    prevent(node, "v", "x")
    node.set(selection=(0, 5))
    key(window, "v", ctrl=True)
    key(window, "x", ctrl=True)
    assert node.get("text") == "hello"
    assert window.read_clipboard() == "XY"
