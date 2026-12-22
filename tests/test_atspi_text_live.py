"""TRE-7: what a screen reader gets from the AT-SPI `Text` interface, read over a private bus (`atspi_env`).

A selectable `text` node is a text container with runs, so Orca can read it, find a character's place, ask which
character is under a point and select a range. A `text_input` is not: it has a value and no runs, so it has no `Text`
interface at all and a reader cannot follow its caret (`docs/design/text-input-access.md`). That gap is pinned here
as a strict `xfail`: the engine change that closes it makes the test pass, which makes the run fail until the
marker is removed.

Needs a Wayland compositor (run it with `tools/sway_live.sh`), `dbus-daemon`, `busctl`, `at-spi2-registryd` and
`dbus-fast`; skips without them. Positions are compared with each other, never with a screen position, because
Wayland gives an application none.
"""

import json
import os
import subprocess
import sys
import time

import pytest

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux") or not os.environ.get("TESS_RE_PRIVATE_COMPOSITOR"),
    reason="needs a private compositor: tools/sway_live.sh -- pytest ...",
)

LATIN = "Hello world"
# "ab " + a Hebrew word (four letters, read right to left) + " cd": logical order a b _ S L V M _ c d.
MIXED = "ab \u05e9\u05dc\u05d5\u05dd cd"
FIELD_TEXT = "typed text"

CHILD = """
import json, os, threading, time
from tess_re import App, Window
app = App()
w = Window(width=500, height=240, title="atspi-text")
w.root.set(flex_direction="vertical")
w.root.add_child(w.create("box", width=300, height=24, fill=(60, 60, 60, 255), role="status", label="Ready marker"))
for text in (%a, %a):
    w.root.add_child(w.create("text", text=text, selectable=True, width=300, height=28, flex_shrink=0))
w.root.add_child(w.create("text_input", text=%a, label="Field", width=300, height=30, flex_shrink=0))
app.add_window(w)
threading.Thread(
    target=lambda: (time.sleep(2.0), print(json.dumps({"kind": "ready"}), flush=True), time.sleep(60), os._exit(0)),
    daemon=True,
).start()
app.run()
""" % (LATIN, MIXED, FIELD_TEXT)


class Seen:
    def __init__(self, env, texts, nodes, dump):
        self.env = env
        self.dump = dump  # (depth, role, name, interfaces) of every node, for a failure message
        self.texts = texts  # the text of each node that has a Text interface -> (bus name, path)
        self.nodes = nodes  # accessible name -> (bus name, path)


@pytest.fixture(scope="module")
def seen():
    sys.path.insert(0, os.path.dirname(__file__))
    import atspi_env

    if not atspi_env.available():
        pytest.skip("needs dbus-daemon, busctl, at-spi2-registryd and dbus-fast (pip install dbus-fast)")
    env = atspi_env.AtspiEnvironment()
    child = subprocess.Popen([sys.executable, "-c", CHILD], env=env.env(), stdout=subprocess.PIPE, text=True)
    try:
        assert json.loads(child.stdout.readline())["kind"] == "ready"
        env.enable()
        root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
        texts, nodes, dump = {}, {}, []
        deadline = time.time() + 20
        while time.time() < deadline and not nodes:
            for destination, path in env.children(*root):
                tree = env.tree(destination, path)
                if any(node[2] == "Ready marker" for node in tree):
                    for depth, role, name, d, p in tree:
                        nodes[name] = (d, p)
                        interfaces = env.interfaces(d, p)
                        dump.append((depth, role, name, interfaces))
                        # The Text interface, whatever GetText says for a range: ask for the whole of its text.
                        count = env.character_count(d, p) if "Text" in interfaces else None
                        text = env.text(d, p, 0, count) if count is not None else None
                        if text is not None:
                            texts.setdefault(text, (d, p))
            time.sleep(0.5)
        assert nodes, "the window's tree was never published on the a11y bus"
        yield Seen(env, texts, nodes, dump)
    finally:
        child.kill()
        env.close()


def _node(seen, text):
    assert text in seen.texts, (text, sorted(seen.texts), seen.dump)
    return seen.texts[text]


def _extents(seen, text):
    node = _node(seen, text)
    return [seen.env.character_extents(*node, i) for i in range(len(text))]


def test_a_selectable_text_node_has_a_text_interface_with_its_text(seen):
    assert LATIN in seen.texts and MIXED in seen.texts, (sorted(seen.texts), seen.dump)
    node = _node(seen, LATIN)
    assert seen.env.text(*node, 6, 11) == "world"
    assert seen.env.character_count(*node) == len(LATIN)


def test_each_character_has_a_box_and_they_run_left_to_right_in_latin_text(seen):
    boxes = _extents(seen, LATIN)
    assert all(b and b[2] > 0 and b[3] > 0 for b in boxes if b is not None) and None not in boxes, boxes
    xs = [b[0] for b in boxes]
    assert xs == sorted(xs) and len(set(xs)) == len(xs), xs
    assert len({b[1] for b in boxes}) == 1, "one line, one top"


def test_the_character_under_a_point_is_the_one_whose_box_holds_it(seen):
    node = _node(seen, LATIN)
    for i, (x, y, w, h) in enumerate(_extents(seen, LATIN)):
        assert seen.env.offset_at_point(*node, x + w // 2, y + h // 2) == i, (i, (x, y, w, h))


def test_a_right_to_left_word_runs_right_to_left_inside_left_to_right_text(seen):
    boxes = _extents(seen, MIXED)
    assert None not in boxes, boxes
    x = [b[0] for b in boxes]
    # a b _ | S L V M | _ c d : the word's first letter (index 3) is its rightmost.
    assert x[0] < x[1] < x[2], x
    assert x[3] > x[4] > x[5] > x[6], x
    assert x[2] < x[6], "the word sits right of the space before it"
    assert x[7] > x[3], "the space after the word sits right of the whole word"
    assert x[7] < x[8] < x[9], x


def test_the_character_under_a_point_in_a_right_to_left_word_is_found_too(seen):
    node = _node(seen, MIXED)
    for i, (x, y, w, h) in enumerate(_extents(seen, MIXED)):
        assert seen.env.offset_at_point(*node, x + w // 2, y + h // 2) == i, (i, (x, y, w, h))


def test_a_reader_can_select_a_range_and_read_it_back(seen):
    node = _node(seen, LATIN)
    assert seen.env.set_selection(*node, 6, 11)
    deadline = time.time() + 10
    while time.time() < deadline and seen.env.selections(*node) != [(6, 11)]:
        time.sleep(0.3)
    assert seen.env.selections(*node) == [(6, 11)]


@pytest.mark.xfail(
    strict=True,
    reason="a text_input has a value and no text runs, so AccessKit offers no text interface for it "
    "(docs/design/text-input-access.md); remove this marker with the engine change that adds them",
)
def test_a_text_input_has_a_text_interface_with_its_text(seen):
    assert seen.env.text(*seen.nodes["Field"]) == FIELD_TEXT
