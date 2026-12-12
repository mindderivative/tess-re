"""An `obscured` (password) text input never puts its text in the accessibility tree.

The tree that goes to a screen reader is the one `Window.dump_tree(include="a11y")` summarizes
(both come from the same builder), so the headless check is on that dump: a password role, no
value (no text, and no length either), and no plaintext anywhere in a dump with the props too. What a
reader on the AT-SPI bus can read is `test_obscured_a11y_live.py`; the update's every string is
checked by the Rust tests (`cargo test -p engine-core --lib obscured`).
"""

from __future__ import annotations

import json

from tess_re import Node, Window


def field(*, obscured: bool, text: str = "hunter2") -> tuple[Window, Node]:
    w = Window(300, 120)
    w.root.set(padding=0, gap=0)
    node = w.create("text_input", text=text, obscured=obscured, label="Password", width=200.0, height=30.0)
    w.root.add_child(node)
    w.advance(16)
    return w, node


def dumped(w: Window, node: Node) -> dict:
    return next(n for n in _walk(w.dump_tree(include=["props", "a11y"])) if n["id"] == node.id)


def _walk(d: dict):
    yield d
    for child in d["children"]:
        yield from _walk(child)


def test_an_obscured_input_is_a_password_with_no_value() -> None:
    w, node = field(obscured=True)
    d = dumped(w, node)
    assert d["a11y"]["role"] == "password", d["a11y"]
    assert d["a11y"]["value"] is None, d["a11y"]
    assert d["a11y"]["name"] == "Password"
    assert d["props"]["text"] == "[hidden]", d["props"]


def test_no_plaintext_is_anywhere_in_the_dump_of_an_obscured_input() -> None:
    w, node = field(obscured=True)
    assert "hunter2" not in json.dumps(w.dump_tree(include=["props", "layout", "a11y", "state"]))
    # The app's own read is the app's: it still has the text.
    assert node.get("text") == "hunter2"


def test_an_app_set_value_does_not_bring_the_text_back() -> None:
    w, node = field(obscured=True)
    node.set(value="hunter2", value_text="hunter2")
    d = dumped(w, node)
    assert d["a11y"]["value"] is None, d["a11y"]
    assert "hunter2" not in json.dumps(w.dump_tree(include=["props", "a11y"]))


def test_an_input_that_is_not_obscured_is_a_textbox_with_its_text() -> None:
    w, node = field(obscured=False)
    d = dumped(w, node)
    assert d["a11y"]["role"] == "textbox" and d["a11y"]["value"] == "hunter2", d["a11y"]
    assert d["props"]["text"] == "hunter2"


def test_toggling_obscured_changes_what_the_tree_says() -> None:
    w, node = field(obscured=False)
    node.set(obscured=True)
    w.advance(16)
    d = dumped(w, node)
    assert d["a11y"]["role"] == "password" and d["a11y"]["value"] is None
    node.set(obscured=False)
    w.advance(16)
    d = dumped(w, node)
    assert d["a11y"]["role"] == "textbox" and d["a11y"]["value"] == "hunter2"


def test_typing_into_an_obscured_input_changes_nothing_in_the_a11y_dump() -> None:
    w, node = field(obscured=True, text="")
    before = dumped(w, node)["a11y"]
    node.set(text="abc")
    w.advance(16)
    after = dumped(w, node)
    assert after["a11y"] == before, (before, after)
    # An empty and a filled input read alike: the dump says no length.
    assert after["props"]["text"] == "[hidden]"
