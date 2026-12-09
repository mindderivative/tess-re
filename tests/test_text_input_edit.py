"""`node.edit(edits, selection=None, group="new")` on a `text_input`: atomic range edits in UTF-8 byte
offsets of the current text, one undo step, ranges moved as for typing, `ValueError` that changes
nothing. Headless: `Window.simulate`, `advance`, `node.get`."""

import pytest

from tess_re import Window


def editor(text="", **props):
    window = Window(width=400, height=300)
    window.root.set(fill=(0, 0, 0, 255), padding=0)
    node = window.create("text_input", width=200, height=100, text=text, multiline=True, caret_visible=False,
                         history=True, **props)
    window.root.add_child(node)
    node.focus()
    return window, node


def test_a_single_edit_and_a_list_apply_against_the_current_text():
    _, node = editor("hello world")
    node.edit((6, 11, "there"))
    assert node.get("text") == "hello there"
    node.edit([(6, 11, "WORLD"), (0, 5, "HOWDY"), (5, 5, ",")])
    assert node.get("text") == "HOWDY, WORLD"
    assert node.edit([]) is None


def test_the_selection_is_moved_through_the_edits_or_set_in_the_new_text():
    _, node = editor("hello world")
    node.set(selection=(6, 11))
    node.edit([(0, 5, "HOWDY"), (6, 11, "there")])
    assert node.get("selection") == (6, 11)
    node.edit((0, 5, ""), selection=(1, 3))
    assert node.get("text") == " there" and node.get("selection") == (1, 3)


def test_the_whole_call_is_one_undo_step_restoring_the_selection():
    _, node = editor("hello world")
    node.set(selection=(2, 4))
    node.edit([(0, 5, "HELLO"), (6, 11, "WORLD")], selection=(11, 11))
    assert node.get("can_undo") is True
    assert node.undo() is True
    assert node.get("text") == "hello world" and node.get("selection") == (2, 4)
    assert node.get("can_undo") is False
    assert node.redo() is True
    assert node.get("text") == "HELLO WORLD" and node.get("selection") == (11, 11)


def test_group_merge_joins_a_following_edit_call_and_new_never_does():
    window, node = editor("")
    node.edit((0, 0, "a"), group="merge")
    node.edit((1, 1, "b"), group="merge")
    node.undo()
    assert node.get("text") == ""
    node.edit((0, 0, "a"))
    node.edit((1, 1, "b"))
    node.undo()
    assert node.get("text") == "a"
    # typing never joins an edit call
    window.simulate("input", text="z")
    node.undo()
    assert node.get("text") == "a"


def test_folds_and_spans_move_as_for_typing():
    _, node = editor("ab\ncdef", folded_ranges=[(3, 7)], syntax_spans=[(3, 7, (1, 2, 3, 255))])
    node.edit((1, 1, "XYZ"))
    assert node.get("folded_ranges") == [(6, 10)]
    assert node.get("syntax_spans")[0][:2] == (6, 10)
    node.undo()
    assert node.get("folded_ranges") == [(3, 7)]


@pytest.mark.parametrize(
    ("edits", "selection", "message"),
    [
        ([(0, 1, "x"), (2, 99, "y")], None, "edit 1: offset 99 is past the end"),
        ([(2, 1, "x")], None, "edit 0: start 2 is after end 1"),
        ([(0, 4, "x"), (2, 5, "y")], None, "edit 1 overlaps edit 0"),
        ([(0, 1, "x")], (0, 99), "selection"),
        ("nope", None, "must be one"),
        ([(0, 1)], None, "edit 0 must be a"),
        ([(-1, 1, "x")], None, "edit 0 must be a"),
    ],
)
def test_a_bad_call_raises_and_changes_nothing(edits, selection, message):
    _, node = editor("ab\u00e9cd")
    node.set(selection=(1, 2))
    with pytest.raises(ValueError, match=message):
        node.edit(edits, selection=selection)
    assert node.get("text") == "ab\u00e9cd" and node.get("selection") == (1, 2)
    assert node.get("can_undo") is False


def test_an_offset_inside_a_character_is_refused():
    _, node = editor("\u00e9a")
    with pytest.raises(ValueError, match="edit 0: offset 1 is inside a character"):
        node.edit((1, 2, "x"))
    assert node.get("text") == "\u00e9a"


def test_read_only_max_length_and_group_are_checked():
    _, node = editor("abc")
    node.set(read_only=True)
    with pytest.raises(ValueError, match="text_input is read_only"):
        node.edit((0, 0, "x"))
    node.set(read_only=False, max_length=3)
    with pytest.raises(ValueError, match="past max_length 3"):
        node.edit((0, 0, "x"))
    node.edit((0, 1, "z"))
    assert node.get("text") == "zbc"
    with pytest.raises(ValueError, match="`group` must be"):
        node.edit((0, 0, ""), group="other")


def test_edit_fires_change_and_no_before_input_or_input():
    _, node = editor("abc")
    seen = []
    node.on("change", lambda e: seen.append(("change", e.old_value, e.new_value)))
    node.on("before_input", lambda e: seen.append(("before_input",)))
    node.on("input", lambda e: seen.append(("input",)))
    node.edit((3, 3, "d"))
    node.edit((0, 0, ""))
    assert seen == [("change", "abc", "abcd")]


def test_edit_applies_only_to_a_text_input():
    window = Window(width=100, height=100)
    with pytest.raises(ValueError, match="edit\\(\\) applies only to a text_input node"):
        window.create("box").edit((0, 0, "x"))
