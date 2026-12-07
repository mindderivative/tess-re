"""Undo and redo for a `text_input` (opt in with `history=True`): Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y
through `Window.simulate`, `node.undo()`/`redo()`/`can_undo`/`can_redo`/`clear_history()`, the
`change` event they fire, and the selection they restore. Time is `Window.advance`; nothing needs a
display."""

import pytest

from tess_re import Window


def editor(text="", history=True, **props):
    window = Window(width=400, height=300)
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    node = window.create("text_input", width=200, height=100, text=text, multiline=True, caret_visible=False,
                         history=history, **props)
    window.root.add_child(node)
    node.focus()
    return window, node


def type_text(window, text):
    for c in text:
        window.advance(50)
        window.simulate("input", text=c)


def key(window, name, **modifiers):
    window.advance(50)
    window.simulate("key_down", key=name, **modifiers)


def undo_key(window):
    window.simulate("key_down", key="z", ctrl=True)


def test_history_is_off_by_default_and_inert():
    window, node = editor(history=False)
    assert node.get("history") is False
    type_text(window, "abc")
    assert node.get("can_undo") is False and node.get("can_redo") is False
    undo_key(window)
    assert node.get("text") == "abc"
    assert node.undo() is False and node.redo() is False
    node.clear_history()  # nothing to clear, no error


def test_the_property_round_trips_and_applies_only_to_a_text_input():
    _, node = editor(history=False)
    node.set(history=True)
    assert node.get("history") is True
    node.set(history=False)
    assert node.get("history") is False
    with pytest.raises(ValueError, match="`history` must be a bool"):
        node.set(history=1)
    window = Window(width=100, height=100)
    box = window.create("box")
    with pytest.raises(ValueError, match="`history` applies only to a text_input node"):
        box.set(history=True)
    for name in ("can_undo", "can_redo"):
        with pytest.raises(ValueError, match=f"`{name}` applies only to a text_input node"):
            box.get(name)
        with pytest.raises(ValueError, match="unknown node property"):
            node.set(**{name: True})
    for method in ("undo", "redo", "clear_history"):
        with pytest.raises(ValueError, match="applies only to a text_input node"):
            getattr(box, method)()


def test_ctrl_z_undoes_typing_in_words_and_ctrl_shift_z_and_ctrl_y_redo():
    window, node = editor()
    type_text(window, "hello")
    key(window, "space")
    type_text(window, "world")
    assert node.get("text") == "hello world"
    assert node.get("can_undo") is True and node.get("can_redo") is False
    undo_key(window)
    assert node.get("text") == "hello "
    undo_key(window)
    assert node.get("text") == "hello"
    assert node.get("can_redo") is True
    window.simulate("key_down", key="z", ctrl=True, shift=True)
    assert node.get("text") == "hello "
    window.simulate("key_down", key="y", ctrl=True)
    assert node.get("text") == "hello world"
    assert node.get("can_redo") is False
    assert node.get("selection") == (11, 11)


def test_undo_restores_the_selection_from_before_and_redo_the_one_from_after():
    window, node = editor("hello world")
    node.set(selection=(6, 11))
    window.simulate("input", text="X")
    assert node.get("text") == "hello X" and node.get("selection") == (7, 7)
    assert node.undo() is True
    assert node.get("text") == "hello world" and node.get("selection") == (6, 11)
    assert node.redo() is True
    assert node.get("text") == "hello X" and node.get("selection") == (7, 7)
    assert node.redo() is False


def test_a_pause_a_caret_move_and_a_direction_switch_split_transactions():
    window, node = editor()
    type_text(window, "ab")
    window.advance(400)
    type_text(window, "cd")
    assert node.undo() and node.get("text") == "ab"
    assert node.undo() and node.get("text") == ""

    window, node = editor("abcdef")
    node.set(selection=(3, 3))
    key(window, "backspace")
    key(window, "backspace")
    key(window, "delete")
    assert node.get("text") == "aef"
    assert node.undo() and node.get("text") == "adef"
    assert node.undo() and node.get("text") == "abcdef"

    window, node = editor()
    type_text(window, "ab")
    key(window, "home")
    type_text(window, "X")
    assert node.get("text") == "Xab"
    assert node.undo() and node.get("text") == "ab"


def test_a_new_edit_clears_redo_and_set_text_clears_the_history():
    window, node = editor()
    type_text(window, "ab")
    node.undo()
    assert node.get("can_redo") is True
    window.advance(500)
    window.simulate("input", text="z")
    assert node.get("can_redo") is False

    node.set(text="a new document")
    assert node.get("can_undo") is False and node.get("can_redo") is False
    assert node.undo() is False
    # The same text again (a two-way binding does this after every keystroke) keeps it.
    window.advance(500)
    window.simulate("input", text="!")
    node.set(text=node.get("text"))
    assert node.get("can_undo") is True


def test_clear_history_and_turning_it_off():
    window, node = editor()
    type_text(window, "abc")
    node.undo()
    node.clear_history()
    assert node.get("can_undo") is False and node.get("can_redo") is False
    assert node.get("history") is True
    window.advance(500)
    window.simulate("input", text="x")
    assert node.get("can_undo") is True
    node.set(history=False)
    assert node.get("can_undo") is False


def test_undo_fires_change_with_the_text_before_and_after():
    window, node = editor()
    type_text(window, "abc")
    seen = []
    node.on("change", lambda e: seen.append((e.old_value, e.new_value)))
    node.undo()
    node.redo()
    undo_key(window)
    assert seen == [("abc", ""), ("", "abc"), ("abc", "")]


def test_undo_and_redo_shift_folds_and_spans():
    window, node = editor("ab\ncdef")
    node.set(selection=(1, 1), folded_ranges=[(3, 7)], syntax_spans=[(3, 7, (1, 2, 3, 255))])
    window.simulate("input", text="XYZ")
    assert node.get("folded_ranges") == [(6, 10)]
    node.undo()
    assert node.get("folded_ranges") == [(3, 7)] and node.get("text") == "ab\ncdef"
    node.redo()
    assert node.get("folded_ranges") == [(6, 10)]
    assert node.get("syntax_spans")[0][:2] == (6, 10)


def test_a_read_only_input_takes_no_undo():
    window, node = editor()
    type_text(window, "abc")
    node.set(read_only=True)
    assert node.undo() is False
    undo_key(window)
    assert node.get("text") == "abc"


def test_enter_and_tab_split_like_other_whitespace():
    window, node = editor()
    type_text(window, "ab")
    key(window, "enter")
    type_text(window, "cd")
    assert node.get("text") == "ab\ncd"
    node.undo()
    assert node.get("text") == "ab\n"
    node.undo()
    assert node.get("text") == "ab"
