"""Ctrl+Backspace and Ctrl+Delete delete a code token, through the real key path (`Window.simulate`
with `ctrl=True` holds Ctrl for the key event, as the platform layers do).

A token is a run of one kind of character: letters, digits and the underscore; spaces; or any other
characters (`===`). Ctrl+Backspace: at a line start only the line feed; otherwise the spaces before
the caret and the token before them, never past the line start. Ctrl+Delete: at a line end the line
feed, the next line's leading spaces and its first token; otherwise the spaces after the caret and
the token after them, never past the line end. A selection is deleted instead; Shift changes
nothing. Pure-function cases are the unit tests of `engine-core` `tree/text_editing.rs`."""

import pytest

from tess_re import Window

BLACK = (0, 0, 0, 255)
WHITE = (255, 255, 255, 255)


def editor(text, at, anchor=None, **props):
    window = Window(width=300, height=300)
    window.root.set(fill=BLACK, padding=0)
    field = window.create(
        "text_input", text=text, width=200, height=100, fill=WHITE, caret_visible=False, **props
    )
    window.root.add_child(field)
    window.advance(16)
    window.simulate("click", node=field)
    field.set(selection=(at if anchor is None else anchor, at))
    return window, field


def press(window, name, **modifiers):
    window.simulate("key_down", key=name, **modifiers)


def state(field):
    return field.get("text"), field.get("selection")


# -- Ctrl+Backspace ----------------------------------------------------------------------------


def test_ctrl_backspace_in_the_middle_of_a_word_deletes_back_to_its_start():
    window, field = editor("let value = 1", 6, multiline=True)  # "let va|lue"
    press(window, "backspace", ctrl=True)
    assert state(field) == ("let lue = 1", (4, 4))


def test_ctrl_backspace_after_a_space_deletes_the_space_and_the_word_before_it():
    window, field = editor("let value = 1", 10, multiline=True)  # "let value |= 1"
    press(window, "backspace", ctrl=True)
    assert state(field) == ("let = 1", (4, 4))


def test_ctrl_backspace_after_a_run_of_punctuation_deletes_the_whole_run_only():
    window, field = editor("a === b", 5, multiline=True)  # "a ===| b"
    press(window, "backspace", ctrl=True)
    assert state(field) == ("a  b", (2, 2))
    window, field = editor("foo.bar", 3, multiline=True)  # "foo|.bar": the word, not the dot
    press(window, "backspace", ctrl=True)
    assert state(field) == (".bar", (0, 0))


def test_ctrl_backspace_at_a_line_start_deletes_only_the_line_feed():
    window, field = editor("first line\nsecond", 11, multiline=True)
    press(window, "backspace", ctrl=True)
    assert state(field) == ("first linesecond", (10, 10))
    window, field = editor("one\n\nthree", 4, multiline=True)  # an empty line goes alone
    press(window, "backspace", ctrl=True)
    assert state(field) == ("one\nthree", (3, 3))


def test_ctrl_backspace_stops_at_the_line_start_and_does_not_eat_the_line_above():
    window, field = editor("above\n    indented", 10, multiline=True)  # "    |indented"
    press(window, "backspace", ctrl=True)
    assert state(field) == ("above\nindented", (6, 6)), "the spaces to the line start only"
    press(window, "backspace", ctrl=True)
    assert state(field) == ("aboveindented", (5, 5)), "then the line feed only"


# -- Ctrl+Delete -------------------------------------------------------------------------------


def test_ctrl_delete_in_the_middle_of_a_word_deletes_the_rest_of_it():
    window, field = editor("let value = 1", 6, multiline=True)  # "let va|lue"
    press(window, "delete", ctrl=True)
    assert state(field) == ("let va = 1", (6, 6))


def test_ctrl_delete_before_a_space_deletes_the_space_and_the_next_token():
    window, field = editor("let value = 1", 3, multiline=True)  # "let| value"
    press(window, "delete", ctrl=True)
    assert state(field) == ("let = 1", (3, 3))
    window, field = editor("a === b", 1, multiline=True)  # "a| === b"
    press(window, "delete", ctrl=True)
    assert state(field) == ("a b", (1, 1))


def test_ctrl_delete_at_a_line_end_takes_the_line_feed_and_the_next_lines_first_token():
    window, field = editor("one\n    two three\nfour", 3, multiline=True)
    press(window, "delete", ctrl=True)
    assert state(field) == ("one three\nfour", (3, 3))
    window, field = editor("one\n\ntwo", 3, multiline=True)  # an empty next line: the line feed only
    press(window, "delete", ctrl=True)
    assert state(field) == ("one\ntwo", (3, 3))


def test_ctrl_delete_with_only_spaces_left_on_the_line_deletes_them_and_stops():
    window, field = editor("one   \ntwo", 3, multiline=True)
    press(window, "delete", ctrl=True)
    assert state(field) == ("one\ntwo", (3, 3))


# -- a selection, Shift and a single-line input ---------------------------------------------


@pytest.mark.parametrize("name", ["backspace", "delete"])
def test_ctrl_backspace_and_ctrl_delete_over_a_selection_delete_just_the_selection(name):
    window, field = editor("let value = 1", 8, anchor=2, multiline=True)  # "le[t valu]e"
    press(window, name, ctrl=True)
    assert state(field) == ("lee = 1", (2, 2))


@pytest.mark.parametrize(
    "name, want", [("backspace", ("onetwo", (3, 3))), ("delete", ("one wo", (4, 4)))]
)
def test_shift_with_backspace_or_delete_is_the_plain_key(name, want):
    window, field = editor("one two", 4, multiline=True)
    press(window, name, shift=True)
    assert state(field) == want, "one character, not a token"


def test_a_single_line_input_deletes_a_space_run_and_a_token_each_time():
    window, field = editor("alpha beta === gamma", 20)
    press(window, "backspace", ctrl=True)
    assert state(field) == ("alpha beta === ", (15, 15))
    press(window, "backspace", ctrl=True)
    assert state(field) == ("alpha beta ", (11, 11))
    press(window, "backspace", ctrl=True)
    assert state(field) == ("alpha ", (6, 6))
    window, field = editor("alpha beta === gamma", 0)
    press(window, "delete", ctrl=True)
    assert state(field) == (" beta === gamma", (0, 0))
    press(window, "delete", ctrl=True)
    assert state(field) == (" === gamma", (0, 0))
    press(window, "delete", ctrl=True)
    assert state(field) == (" gamma", (0, 0))
