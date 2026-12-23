"""`text_input`'s `inline_nodes`: the state, its checks and how edits move it. There is no layout
yet: a character with an entry takes no width. All headless."""

from typing import Any

import pytest

from tess_re import Window

OBJ = "\ufffc"
IMAGE = (bytes([255, 0, 0, 255]) * 4, 2, 2)
# "ab", a node at byte 2, "cd", a node at byte 7.
TEXT = f"ab{OBJ}cd{OBJ}"


def entry(offset: int, alt: str = "a") -> tuple[Any, ...]:
    return (offset, IMAGE, 16.0, 12.0, alt)


def scene(text: str = TEXT, **props: Any) -> tuple[Any, Any]:
    window = Window(width=300, height=200)
    window.root.set(padding=0)
    field = window.create("text_input", text=text, width=200, multiline=True, **props)
    window.root.add_child(field)
    window.advance(16)
    return window, field


def offsets(field: Any) -> list[int]:
    return [e[0] for e in field.get("inline_nodes")]


def test_reads_back_what_was_set_at_creation_and_by_set() -> None:
    _, field = scene()
    assert field.get("inline_nodes") == []
    field.set(inline_nodes=[entry(2, "one"), entry(7, "two")])
    assert field.get("inline_nodes") == [entry(2, "one"), entry(7, "two")]
    _, made = scene(inline_nodes=[entry(2)])
    assert made.get("inline_nodes") == [entry(2)]
    field.set(inline_nodes=[])
    assert field.get("inline_nodes") == []


@pytest.mark.parametrize(
    "value",
    [
        [entry(7), entry(2)],
        [entry(2), entry(2)],
        [entry(0)],
        [entry(3)],
        [entry(10)],
        [(2, IMAGE, 0.0, 12.0, "a")],
        [(2, IMAGE, 16.0, float("nan"), "a")],
        [(2, IMAGE, float("inf"), 12.0, "a")],
        [(2, (b"\0" * 3, 1, 1), 16.0, 12.0, "a")],
        [(2, (b"", 0, 0), 16.0, 12.0, "a")],
        [(2, IMAGE, 16.0, 12.0, 5)],
        [(2, IMAGE, 16.0, 12.0)],
        [(True, IMAGE, 16.0, 12.0, "a")],
        "nodes",
    ],
)
def test_a_bad_list_raises_and_changes_nothing(value: Any) -> None:
    _, field = scene(inline_nodes=[entry(2)])
    with pytest.raises(ValueError):
        field.set(inline_nodes=value)
    assert field.get("inline_nodes") == [entry(2)]


def test_offsets_are_checked_against_the_text_of_the_same_call() -> None:
    _, field = scene("plain")
    field.set(inline_nodes=[entry(1)], text=f"x{OBJ}")
    assert offsets(field) == [1]
    with pytest.raises(ValueError):
        field.set(text="none", inline_nodes=[entry(1)])
    assert field.get("text") == f"x{OBJ}"


def test_a_different_text_keeps_the_entries_still_on_their_character() -> None:
    _, field = scene(inline_nodes=[entry(2), entry(7)])
    field.set(text=TEXT)
    assert offsets(field) == [2, 7]
    field.set(text=f"ab{OBJ}")
    assert offsets(field) == [2]


def test_edits_move_and_drop_entries_and_undo_keeps_dropped_ones_dropped() -> None:
    window, field = scene(inline_nodes=[entry(2), entry(7)], history=True)
    field.focus()
    field.set(selection=(0, 0))
    window.simulate("input", field, text="xy")
    assert offsets(field) == [4, 9]
    field.apply_edits([(4, 7, "")])
    assert offsets(field) == [6]
    assert field.undo()
    assert field.get("text") == f"xy{TEXT}"
    assert offsets(field) == [9]


def caret_at(field: Any, offset: int) -> tuple[float, float, float, float]:
    field.set(selection=(offset, offset))
    return field.caret_rect()


def test_a_character_with_an_entry_takes_no_width() -> None:
    _, bare = scene("nn")
    _, field = scene(f"n{OBJ}n", inline_nodes=[entry(1)])
    for offset, same in [(1, 1), (4, 1), (5, 2)]:
        assert caret_at(field, offset) == pytest.approx(caret_at(bare, same), abs=0.5)


def test_a_secret_input_takes_none() -> None:
    window, _ = scene()
    secret = window.create("secret_input")
    with pytest.raises(ValueError):
        secret.set(inline_nodes=[])
