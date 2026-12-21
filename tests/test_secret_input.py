"""The `secret_input` node: a password field the engine edits itself. Python never holds the
password: no property, no event, no dump has it; the keys a lock surface reports are named keys and
`character`; a typed character reaches the field only through the carrier (`simulate("secret_char")`
takes the same path a lock surface's keyboard does)."""

import json
import socket

import pytest

from helpers import add
from tess_re import Window

# Built in pieces so no source line of this file (a traceback prints one) holds the whole string.
SENTINEL = "S3NTINEL" + "-pw"
BULLET = "\u2022"


def make(**props):
    window = Window(width=300, height=120)
    window.root.set(padding=0, gap=0)
    props.setdefault("width", 240)
    props.setdefault("height", 28)
    node = add(window, "secret_input", **props)
    node.focus()
    return window, node


def type_secret(window, text):
    window.simulate("secret_char", text=text)


class Heard:
    """Handlers on the root and on the node, recording everything an event says."""

    def __init__(self, window, node):
        self.events = []
        for where, target in (("root", window.root), ("node", node)):
            for name in ("key_down", "key_up", "input", "submit"):
                target.on(name, lambda e, where=where: self.record(e, where))

    def record(self, e, where):
        self.events.append(
            {name: getattr(e, name) for name in ("type", "key", "text", "length", "repeat") if hasattr(e, name)}
            | {"at": where}
        )

    def keys(self):
        return {e["key"] for e in self.events if e["key"] is not None}


# --- the API ---------------------------------------------------------------------------------------------


def test_a_secret_input_is_a_node_kind_with_a_length_and_no_text():
    window, node = make()
    assert node.get("kind") == "secret_input"
    assert node.get("length") == 0
    assert node.get("bullet") == BULLET
    assert node.get("submit_sink") is False
    type_secret(window, "abc")
    assert node.get("length") == 3
    for name in ("text", "value", "value_text", "selection", "selection_start", "history", "obscured", "max_length"):
        with pytest.raises(ValueError, match="secret_input"):
            node.get(name)
    for props in (
        {"text": "x"},
        {"value": "x"},
        {"selection": (0, 1)},
        {"history": True},
        {"obscured": True},
        {"max_length": 3},
        {"read_only": True},
        {"multiline": True},
    ):
        with pytest.raises(ValueError, match="secret_input"):
            node.set(**props)
    with pytest.raises(ValueError, match="read-only"):
        node.set(length=1)
    with pytest.raises(ValueError, match="secret_input"):
        window.create("secret_input", text="hunter2")
    assert node.get("length") == 3


def test_the_text_input_methods_and_the_secret_ones_do_not_cross():
    window, node = make()
    for method in ("edit", "undo", "redo", "clear_history", "caret_rect"):
        with pytest.raises(ValueError, match="text_input"):
            getattr(node, method)(*(() if method != "edit" else ((0, 0, "x"),)))
    plain = add(window, "text_input", width=100)
    with pytest.raises(ValueError, match="secret_input"):
        plain.clear()
    with pytest.raises(ValueError, match="secret_input"):
        plain.get("length")
    with pytest.raises(ValueError, match="secret_input"):
        plain.set(bullet="*")


def test_bullet_and_placeholder_are_properties_and_a_bullet_is_one_character():
    window, node = make(placeholder="password", bullet="*")
    assert node.get("bullet") == "*"
    assert node.get("placeholder") == "password"
    for bad in ("", "**", " ", "\n", 5):
        with pytest.raises(ValueError, match="bullet"):
            node.set(bullet=bad)
    assert node.get("bullet") == "*"


def test_set_defaults_for_every_kind_skip_the_text_properties_of_a_secret_input():
    window = Window(width=100, height=100)
    window.set_defaults("*", font_size=20)
    assert window.create("secret_input").get("font_size") == 20
    window.set_defaults("*", selectable=True)
    window.create("secret_input")


# --- events and handlers ---------------------------------------------------------------------------------


def test_input_events_carry_a_length_and_no_character():
    window, node = make()
    heard = Heard(window, node)
    type_secret(window, SENTINEL)
    inputs = [e for e in heard.events if e["type"] == "input" and e["at"] == "node"]
    assert [e["length"] for e in inputs[: len(SENTINEL)]] == list(range(1, len(SENTINEL) + 1))
    for e in heard.events:
        assert e["text"] is None
        if e["type"] == "input":
            assert e["key"] is None
        else:
            assert e["key"] == "character" and e["length"] is None


def test_no_handler_on_the_root_or_the_node_hears_a_character_however_it_arrives():
    window, node = make()
    heard = Heard(window, node)
    type_secret(window, SENTINEL)
    window.simulate("input", text="x")
    window.simulate("key_down", key="q")
    window.simulate("key_up", key="q")
    window.simulate("key_down", key="a", ctrl=True)
    window.simulate("ime_preedit", text="n")
    assert node.get("length") == len(SENTINEL), "text from anywhere but the carrier is refused"
    assert heard.keys() == {"character"}
    assert all(e["text"] is None for e in heard.events)
    flat = json.dumps(heard.events)
    for run in range(len(SENTINEL) - 2):
        assert SENTINEL[run : run + 3] not in flat


def test_a_carrier_with_no_secret_input_focused_goes_nowhere():
    window, node = make()
    other = add(window, "text_input", width=100)
    other.focus()
    heard = Heard(window, node)
    type_secret(window, "abc")
    assert other.get("text") == "" and node.get("length") == 0
    assert all(e["type"] != "input" for e in heard.events)


# --- editing -----------------------------------------------------------------------------------------------


def test_backspace_delete_home_end_and_clear_edit_the_password():
    window, node = make()
    heard = Heard(window, node)
    type_secret(window, "abcd")
    window.simulate("key_down", key="backspace")
    assert node.get("length") == 3
    window.simulate("key_down", key="home")
    window.simulate("key_down", key="delete")
    assert node.get("length") == 2
    window.simulate("key_down", key="arrow_right")
    type_secret(window, "zz")
    assert node.get("length") == 4
    window.simulate("key_down", key="escape")
    assert node.get("length") == 0
    assert [e["length"] for e in heard.events if e["type"] == "input"][-1] == 0
    assert heard.keys() <= {"character", "backspace", "home", "delete", "arrow_right", "escape"}
    # `clear()` is the app's own call: it wipes and fires nothing.
    type_secret(window, "ab")
    seen = len(heard.events)
    node.clear()
    assert node.get("length") == 0
    assert len(heard.events) == seen


def test_the_cap_ignores_extra_characters():
    window, node = make()
    type_secret(window, "x" * 1030)
    assert node.get("length") == 1024


def test_a_disabled_field_is_wiped_and_ignores_input():
    window, node = make()
    type_secret(window, "abc")
    node.set(disabled=True)
    assert node.get("length") == 0
    type_secret(window, "abc")
    assert node.get("length") == 0
    node.set(disabled=False)
    type_secret(window, "ab")
    assert node.get("length") == 2


def test_it_is_wiped_when_forgotten():
    window, node = make()
    heard = Heard(window, node)
    type_secret(window, "abc")
    window.advance(29_000)
    assert node.get("length") == 3
    window.advance(1_500)
    assert node.get("length") == 0
    assert heard.events[-1]["type"] == "input" and heard.events[-1]["length"] == 0
    # Focus lost: wiped 15 s after the first frame without it.
    type_secret(window, "abc")
    window.simulate("unfocus", node=node)
    window.advance(100)
    window.advance(14_000)
    assert node.get("length") == 3
    window.advance(1_200)
    assert node.get("length") == 0


# --- bullets, the dump, accessibility ------------------------------------------------------------------------


def test_the_dump_and_the_accessibility_tree_say_only_how_long_it_is():
    window, node = make(placeholder="password")
    type_secret(window, SENTINEL)
    tree = json.dumps(window.dump_tree(include=["props", "a11y", "layout", "state"]), default=str)
    for run in range(len(SENTINEL) - 2):
        assert SENTINEL[run : run + 3] not in tree
    entry = next(
        n
        for n in _walk(window.dump_tree(include=["props", "a11y"]))
        if n.get("kind") == "secret_input"
    )
    assert entry["props"]["length"] == len(SENTINEL)
    assert "text" not in entry["props"] and "value" not in entry["props"]
    assert entry["a11y"]["role"] == "password" and entry["a11y"]["value"] is None


def _walk(node):
    yield node
    for child in node.get("children", []):
        yield from _walk(child)


# --- the submit sink -------------------------------------------------------------------------------------------


def frame(sock, count):
    sock.settimeout(2)
    data = b""
    while len(data) < count:
        data += sock.recv(count - len(data))
    return data


def test_enter_writes_the_length_and_the_bytes_to_the_socket_and_nothing_reaches_python():
    window, node = make()
    mine, theirs = socket.socketpair()
    node.set(submit_sink=mine.fileno())
    mine.close()  # the engine owns its own duplicate
    assert node.get("submit_sink") is True
    heard = Heard(window, node)
    type_secret(window, SENTINEL)
    window.simulate("key_down", key="enter")
    got = frame(theirs, 4 + len(SENTINEL))
    assert int.from_bytes(got[:4], "little") == len(SENTINEL)
    assert got[4:] == SENTINEL.encode()
    assert node.get("length") == 0
    submits = [e for e in heard.events if e["type"] == "submit"]
    assert submits and all(e["length"] == len(SENTINEL) and e["text"] is None for e in submits)
    assert SENTINEL not in json.dumps(heard.events)
    # Armed still, nothing typed: Enter sends nothing and says nothing.
    before = len(heard.events)
    window.simulate("key_down", key="enter")
    theirs.settimeout(0.2)
    with pytest.raises(TimeoutError):
        theirs.recv(1)
    assert {e["type"] for e in heard.events[before:]} == {"key_down"}
    theirs.close()


def test_a_dead_reader_fails_the_attempt_closes_the_sink_and_wipes():
    window, node = make()
    mine, theirs = socket.socketpair()
    node.set(submit_sink=mine.fileno())
    mine.close()
    theirs.close()
    type_secret(window, "abc")
    window.simulate("key_down", key="enter")
    assert node.get("length") == 0
    assert node.get("submit_sink") is False
    # Disarmed: an Enter with a password and no sink sends nothing and wipes.
    type_secret(window, "abc")
    window.simulate("key_down", key="enter")
    assert node.get("length") == 0


def test_a_sink_must_be_an_open_socket_and_none_disarms_it():
    window, node = make()
    with pytest.raises(ValueError, match="submit_sink"):
        node.set(submit_sink=-1)
    with pytest.raises(ValueError, match="submit_sink"):
        node.set(submit_sink=True)
    with pytest.raises(ValueError, match="submit_sink"):
        node.set(submit_sink="3")
    read, write = __import__("os").pipe()
    try:
        with pytest.raises(ValueError, match="socket"):
            node.set(submit_sink=read)
    finally:
        __import__("os").close(read)
        __import__("os").close(write)
    mine, theirs = socket.socketpair()
    node.set(submit_sink=mine.fileno())
    assert node.get("submit_sink") is True
    node.set(submit_sink=None)
    assert node.get("submit_sink") is False
    mine.close()
    theirs.close()


# --- nothing is printed anywhere ---------------------------------------------------------------------------------


def runs(text):
    """The sentinel, and every three-character run of it."""
    return [SENTINEL] + [SENTINEL[i : i + 3] for i in range(len(SENTINEL) - 2)]


def test_the_sentinel_never_reaches_a_log_a_traceback_a_repr_or_a_payload(capfd):
    window, node = make()
    mine, theirs = socket.socketpair()
    node.set(submit_sink=mine.fileno())
    mine.close()
    theirs.close()  # a failing submit
    seen = []

    def record(e):
        seen.append(repr(e))
        seen.append(str(e))
        seen.extend(f"{name}={getattr(e, name, None)!r}" for name in dir(e) if not name.startswith("_"))

    def boom(e):
        raise RuntimeError("a callback failed")

    for target in (window.root, node):
        for name in ("key_down", "key_up", "input", "submit"):
            target.on(name, record)
    node.on("input", boom)
    type_secret(window, SENTINEL)
    window.simulate("key_down", key="enter")
    seen.extend([repr(node), str(node), repr(window), repr(window.dump_tree()), repr(window.root.get("kind"))])
    type_secret(window, SENTINEL)
    seen.append(repr(node.get("length")))
    captured = capfd.readouterr()
    everything = "\n".join(seen) + captured.out + captured.err
    assert "a callback failed" in captured.err, "the failing callback was logged"
    for run in runs(SENTINEL):
        assert run not in everything, f"{run!r} found"
    # Each character alone is too common to grep, but the keys named are exactly the allowed ones.
    assert {s.split("=")[1] for s in seen if s.startswith("key=")} <= {"'character'", "'enter'", "None"}
