"""`text_input`'s `inline_nodes`: the state, its checks, how edits move it and the boxes the
layout gives them, and what the clipboard takes of them. All headless; the clipboard test is skipped where no
clipboard service is reachable."""

import time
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
    field.edit([(4, 7, "")])
    assert offsets(field) == [6]
    assert field.undo()
    assert field.get("text") == f"xy{TEXT}"
    assert offsets(field) == [9]


def caret_at(field: Any, offset: int) -> tuple[float, float, float, float]:
    field.set(selection=(offset, offset))
    return field.caret_rect()


def test_an_entry_takes_its_width_and_the_caret_goes_round_it() -> None:
    _, bare = scene("nn")
    _, field = scene(f"n{OBJ}n", inline_nodes=[entry(1)])
    x, y, w, h = caret_at(bare, 1)
    assert caret_at(field, 1) == pytest.approx((x, y, w, h), abs=0.5)
    assert caret_at(field, 4) == pytest.approx((x + 16.0, y, w, h), abs=0.5)
    assert caret_at(field, 5)[0] == pytest.approx(caret_at(bare, 2)[0] + 16.0, abs=0.5)


def test_offset_at_a_box_is_its_nearer_side() -> None:
    _, field = scene(f"n{OBJ}n", inline_nodes=[entry(1)])
    x, y, _, h = caret_at(field, 1)
    assert field.offset_at(x + 3.0, y + h / 2) == 1
    assert field.offset_at(x + 13.0, y + h / 2) == 4


def test_a_tall_entry_makes_its_row_taller() -> None:
    _, field = scene(f"n{OBJ}n")
    short = field.line_rect(0)[1]
    field.set(inline_nodes=[(1, IMAGE, 16.0, 60.0, "tall")])
    assert field.line_rect(0)[1] >= 60.0 > short


def test_a_secret_input_takes_none() -> None:
    window, _ = scene()
    secret = window.create("secret_input")
    with pytest.raises(ValueError):
        secret.set(inline_nodes=[])


def test_copy_gives_the_alt_text_cut_drops_the_entry_and_paste_drops_the_character() -> None:
    window, field = scene(f"n{OBJ}m", inline_nodes=[entry(1, "[cat]")])
    if not window.write_clipboard("probe") or window.read_clipboard() != "probe":
        pytest.skip("no OS clipboard service reachable in this environment")

    def clipboard_is(expected: str) -> str | None:
        end = time.monotonic() + 2.0
        while window.read_clipboard() != expected and time.monotonic() < end:
            time.sleep(0.02)
        return window.read_clipboard()

    field.focus()
    field.set(selection=(0, 5))
    window.simulate("key_down", key="c", ctrl=True)
    assert clipboard_is("n[cat]m") == "n[cat]m"
    assert offsets(field) == [1]
    field.set(selection=(0, 4))
    window.simulate("key_down", key="x", ctrl=True)
    assert clipboard_is("n[cat]") == "n[cat]"
    assert (field.get("text"), offsets(field)) == ("m", [])
    window.write_clipboard(f"x{OBJ}y")
    assert clipboard_is(f"x{OBJ}y") == f"x{OBJ}y"
    field.set(selection=(0, 0))
    window.simulate("key_down", key="v", ctrl=True)
    assert (field.get("text"), offsets(field)) == ("xym", [])
