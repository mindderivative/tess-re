"""What a screen reader sees of a flat tree (ADR-0028: the rows are direct children of the tree, role `treeitem`,
`level`, `set_size`, `pos_in_set` per sibling set, `expanded`) and of lists (`listbox` with `option` rows, selection),
read over a private AT-SPI bus (`atspi_env`). Acceptance: AC-TRE-01, AC-TRE-09, AC-TRE-10, AC-TRE-11, AC-LST-01,
AC-LST-07, AC-SLT-8, AC-SLT-9 and rule 13 of the UX spec "Selection".

What reaches the wire today is asserted normally: roles, `posinset` per row, `selected`/`selectable`/
`multiselectable`, StateChanged(selected), announcements. Three things the engine sets do NOT reach AT-SPI, because
accesskit_atspi_common 0.20 does not map them, and each has its own `xfail(strict=True)` test (it flips to a failure,
XPASS, once upstream or a patch of ours delivers it, so the marker must then be removed): `level` (no attribute at all),
`expanded` (no EXPANDABLE or EXPANDED state, no StateChanged) and a row's own `set_size` (`setsize` is read from the
nearest ancestor that has one, never from the row). ADR-0028 / AC-TRE-10 is therefore not met on the wire for those
three; the normal tests pin today's reality (rows report no `setsize` here, a leaf and a closed branch are not
EXPANDED).

Needs a Wayland compositor (run it with `tools/sway_live.sh`), `dbus-daemon`, `busctl`, `at-spi2-registryd` and
`dbus-fast`. Without them the tests skip, except with `TESS_RE_CI=1` (the live-sway CI job), where they fail: a CI image
that lost one of those must not turn the conformance run into a silent pass. The numbers are `ATSPI_ROLE_*` and
`ATSPI_STATE_*`; every assertion message prints what the bus reported (role, states by name, attributes, children),
so a run shows a mismatch in numbers or attribute names at once.

One child process builds one window with a tree, a multiselect tree, lists and a container that announces its count;
the test reads it once, then tells the child over stdin to change selections (`code`, `burst`, `single`), always with
the `busctl monitor` already running: a monitor only yields its output when it ends, so each log is read once.
"""

import json
import os
import select
import subprocess
import sys
import time

import pytest

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux") or not os.environ.get("TESS_RE_PRIVATE_COMPOSITOR"),
    reason="needs a private compositor: tools/sway_live.sh -- pytest ...",
)

CHILD = """
import json, os, sys, threading, time
from tess_re import App, Window

app = App()
w = Window(width=400, height=700, title="tree-list-atspi")
w.root.set(flex_direction="vertical")
GRAY = (60, 60, 60, 255)


def host(**props):
    node = w.create("box", width=300, flex_direction="vertical", flex_shrink=0, **props)
    w.root.add_child(node)
    return node


def row(parent, label, **props):
    node = w.create("box", width=300, height=20, flex_shrink=0, fill=GRAY, focusable=True, label=label, **props)
    parent.add_child(node)
    return node


# What announces its count (AC-SLT-9): six options, a multiple selection, the default 300 ms.
announcer = host(role="listbox", label="Announcer", selection_mode="multiple", selection_announce="{count} selected")
opts = [row(announcer, "Opt %d" % i, role="option") for i in range(6)]

# A flat single-select tree (ADR-0028): Notes and Draft are open, Pictures is closed and its child is not in the tree.
files = host(role="tree", label="Files", selection_mode="single")
docs = row(files, "Docs", role="treeitem", level=1, set_size=3, pos_in_set=1, expanded=True)
row(files, "Notes", role="treeitem", level=2, set_size=2, pos_in_set=1, expanded=True)
row(files, "Draft", role="treeitem", level=3, set_size=1, pos_in_set=1)
todo = row(files, "Todo", role="treeitem", level=2, set_size=2, pos_in_set=2)
row(files, "Pictures", role="treeitem", level=1, set_size=3, pos_in_set=2, expanded=False)
row(files, "Holiday", role="treeitem", level=2, set_size=1, pos_in_set=1, visible=False)
row(files, "Readme", role="treeitem", level=1, set_size=3, pos_in_set=3)
files.set(selection=[todo])

# A multiselect tree.
tags = host(role="tree", label="Tags", selection_mode="multiple")
red = row(tags, "Red", role="treeitem", level=1, set_size=3, pos_in_set=1)
row(tags, "Green", role="treeitem", level=1, set_size=3, pos_in_set=2)
blue = row(tags, "Blue", role="treeitem", level=1, set_size=3, pos_in_set=3)
tags.set(selection=[red, blue])

# A list that does not choose.
plain = host(role="list", label="Plain")
row(plain, "Plain A", role="listitem")
row(plain, "Plain B", role="listitem")

# A multiselect virtual list whose eight rows are all built, and a huge one (AC-LST-07).
pick = w.create(
    "virtual_list", item_count=8, item_extent=20.0, width=300, height=160, flex_shrink=0, role="listbox",
    label="Pick", selection_mode="multiple",
    materialize=lambda i: w.create("box", role="option", label="Pick %d" % i, width=300, height=20,
                                   fill=GRAY, focusable=True),
)
w.root.add_child(pick)
pick.set(selection=[1, 3])
huge = w.create(
    "virtual_list", item_count=100000, item_extent=20.0, width=300, height=100, flex_shrink=0, role="listbox",
    label="Huge",
    materialize=lambda i: w.create("box", role="option", label="Huge %d" % i, width=300, height=20, fill=GRAY),
)
w.root.add_child(huge)


def code():
    # From code: no announcement (AC-SLT-9).
    announcer.set(selection=opts[:4])


def burst():
    # What the user does within a moment: seven clicks, four options chosen at the end.
    w.simulate("click", node=opts[0])
    for option in (opts[1], opts[2], opts[3], opts[5], opts[5]):
        w.simulate("click", node=option, ctrl=True)


def single():
    # A click on another row of the single-select tree.
    w.simulate("click", node=docs)


COMMANDS = {"code": code, "burst": burst, "single": single}
handle = app.thread_handle()


def run(command):
    def go():
        try:
            COMMANDS[command]()
            print(json.dumps({"kind": "done", "cmd": command}), flush=True)
        except Exception as error:
            print(json.dumps({"kind": "error", "cmd": command, "error": repr(error)}), flush=True)

    handle.call_soon(go)


def read_commands():
    time.sleep(3.0)
    print(json.dumps({"kind": "ready"}), flush=True)
    for line in sys.stdin:
        if line.strip() in COMMANDS:
            run(line.strip())
    os._exit(0)


threading.Thread(target=read_commands, daemon=True).start()
threading.Thread(target=lambda: (time.sleep(300), os._exit(0)), daemon=True).start()
app.add_window(w)
app.run()
"""

REGISTRY = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")

# ATSPI_ROLE_*
LIST, LIST_ITEM, TREE, TREE_ITEM, LIST_BOX = 31, 32, 65, 91, 98
# ATSPI_STATE_*
COLLAPSED, EXPANDABLE, EXPANDED, FOCUSED, MULTISELECTABLE, SELECTABLE, SELECTED = 5, 9, 10, 12, 18, 22, 23
ROLE_NAMES = {LIST: "LIST", LIST_ITEM: "LIST_ITEM", TREE: "TREE", TREE_ITEM: "TREE_ITEM", LIST_BOX: "LIST_BOX"}
STATE_NAMES = {
    COLLAPSED: "COLLAPSED", EXPANDABLE: "EXPANDABLE", EXPANDED: "EXPANDED", FOCUSED: "FOCUSED",
    MULTISELECTABLE: "MULTISELECTABLE", SELECTABLE: "SELECTABLE", SELECTED: "SELECTED",
}


def describe(info):
    """What the bus reported for one node, readable."""
    if info is None:
        return "(not on the bus)"
    states = sorted(STATE_NAMES.get(s, "state%d" % s) for s in info["states"])
    return "role={} states={} attributes={} children={}".format(
        ROLE_NAMES.get(info["role"], info["role"]), states, info["attributes"], info["children"]
    )


class Scene:
    def __init__(self, env, child, nodes):
        self.env, self.child, self.nodes = env, child, nodes

    def node(self, name):
        info = self.nodes.get(name)
        assert info is not None, "no node named {!r} on the bus; names: {}".format(name, sorted(self.nodes))
        return info

    def says(self, name):
        return "{!r}: {}".format(name, describe(self.nodes.get(name)))


def _walk(env, destination, path, nodes, depth=0, limit=9):
    """Records every named node under `path` in `nodes`; returns its name."""
    name = env.name(destination, path) or ""
    kids = env.children(destination, path) if depth < limit else []
    child_names = [_walk(env, d, p, nodes, depth + 1, limit) for d, p in kids]
    if name:
        nodes[name] = {
            "role": env.role(destination, path),
            "states": env.states(destination, path),
            "attributes": env.attributes(destination, path),
            "depth": depth,
            "path": path,
            "destination": destination,
            "children": child_names,
        }
    return name


def command(scene, name, settle=1.5):
    """Tells the child to make a change, waits for it to say it is done, then lets the debounce and frames pass."""
    scene.child.stdin.write(name + "\n")
    scene.child.stdin.flush()
    ready, _, _ = select.select([scene.child.stdout], [], [], 30)
    assert ready, "the child did not answer the command {!r} in 30 s".format(name)
    reply = json.loads(scene.child.stdout.readline())
    assert reply.get("kind") == "done", "the child failed the command {!r}: {}".format(name, reply)
    time.sleep(settle)


@pytest.fixture(scope="module")
def scene():
    sys.path.insert(0, os.path.dirname(__file__))
    import atspi_env

    if not atspi_env.available():
        message = "needs dbus-daemon, busctl, at-spi2-registryd and dbus-fast (pip install dbus-fast)"
        if os.environ.get("TESS_RE_CI") == "1":
            pytest.fail("TESS_RE_CI=1 and the live AT-SPI environment is missing: " + message)
        pytest.skip(message)
    env = atspi_env.AtspiEnvironment()
    child = subprocess.Popen(
        [sys.executable, "-c", CHILD], env=env.env(), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    )
    try:
        assert json.loads(child.stdout.readline())["kind"] == "ready"
        env.enable()
        found = {}
        deadline = time.time() + 90
        while time.time() < deadline and "Files" not in found:
            for destination, path in env.children(*REGISTRY):
                nodes = {}
                _walk(env, destination, path, nodes)
                if "Files" in nodes:
                    found = nodes
                    break
            time.sleep(0.5)
        assert "Files" in found, "the window's tree was never published on the a11y bus"
        yield Scene(env, child, found)
    finally:
        child.kill()
        env.close()


@pytest.fixture(scope="module")
def announcements(scene):
    """What was announced after a selection set from code, then after a burst of clicks (separate monitors)."""
    code_log = scene.env.monitor("Announcement")
    time.sleep(1.0)
    command(scene, "code")
    from_code = code_log.announcements()
    burst_log = scene.env.monitor("Announcement")
    time.sleep(1.0)
    command(scene, "burst")
    return {"code": from_code, "burst": burst_log.announcements()}


@pytest.fixture(scope="module")
def single_change(scene, announcements):
    """`(announcements, StateChanged signals)` of one click on another row of the single-select tree."""
    heard_log = scene.env.monitor("Announcement")
    state_log = scene.env.monitor("StateChanged")
    time.sleep(1.0)
    command(scene, "single")
    return heard_log.announcements(), state_log.signals()


# ---- the tree (AC-TRE-01, AC-TRE-10) ----


def test_the_tree_is_a_tree_named_for_the_pane(scene):
    files = scene.node("Files")
    assert files["role"] == TREE, scene.says("Files")


FLAT_ROWS = [
    # name, level, posinset, setsize (per sibling set)
    ("Docs", "1", "1", "3"),
    ("Notes", "2", "1", "2"),
    ("Draft", "3", "1", "1"),
    ("Todo", "2", "2", "2"),
    ("Pictures", "1", "2", "3"),
    ("Readme", "1", "3", "3"),
]


def test_every_visible_row_is_a_direct_child_of_the_tree_and_a_closed_branchs_children_are_absent(scene):
    files = scene.node("Files")
    assert files["children"] == [name for name, *_ in FLAT_ROWS], scene.says("Files")
    assert "Holiday" not in scene.nodes, "a child of a closed branch is not in the tree: " + scene.says("Holiday")


@pytest.mark.parametrize("name, level, posinset, setsize", FLAT_ROWS)
def test_a_tree_row_is_a_treeitem_with_its_place_among_its_siblings(scene, name, level, posinset, setsize):
    info = scene.node(name)
    assert info["role"] == TREE_ITEM, scene.says(name)
    assert info["attributes"].get("posinset") == posinset, scene.says(name)


@pytest.mark.parametrize("name, level, posinset, setsize", FLAT_ROWS)
def test_a_tree_row_reads_its_setsize_from_the_container_not_from_itself(scene, name, level, posinset, setsize):
    # Today's reality on the wire: accesskit_atspi_common takes `setsize` from the nearest ANCESTOR that has a size
    # (`size_of_set_from_container`), never from the row. The tree container has no `set_size`, so no row reports one,
    # whatever `set_size` the row itself carries.
    assert "setsize" not in scene.node(name)["attributes"], scene.says(name)


@pytest.mark.xfail(
    strict=True,
    reason="AccessKit atspi 0.20 does not expose a row's own set_size (it reads `setsize` from the nearest ancestor): "
    "the per-sibling-set size of ADR-0028 / AC-TRE-10 is not met on the wire (upstream gap)",
)
@pytest.mark.parametrize("name, level, posinset, setsize", FLAT_ROWS)
def test_a_tree_row_says_the_size_of_its_own_sibling_set(scene, name, level, posinset, setsize):
    assert scene.node(name)["attributes"].get("setsize") == setsize, scene.says(name)


@pytest.mark.xfail(
    strict=True,
    reason="AccessKit atspi 0.20 does not expose `level` (no attribute at all): the `aria-level` of ADR-0028 / "
    "AC-TRE-10 is not met on the wire (upstream gap)",
)
@pytest.mark.parametrize("name, level, posinset, setsize", FLAT_ROWS)
def test_a_tree_row_says_its_level(scene, name, level, posinset, setsize):
    assert scene.node(name)["attributes"].get("level") == level, scene.says(name)


BRANCHES = ["Docs", "Notes", "Pictures"]
LEAVES = ["Draft", "Todo", "Readme"]


@pytest.mark.xfail(
    strict=True,
    reason="AccessKit atspi 0.20 maps no `expanded` to the EXPANDABLE state: a branch is not marked expandable on the "
    "wire (ADR-0028 / AC-TRE-10; upstream gap)",
)
@pytest.mark.parametrize("name", BRANCHES)
def test_a_branch_is_expandable(scene, name):
    assert EXPANDABLE in scene.node(name)["states"], scene.says(name)


@pytest.mark.xfail(
    strict=True,
    reason="AccessKit atspi 0.20 maps no `expanded` to the EXPANDED state: an open branch does not say it is open on "
    "the wire (ADR-0028 / AC-TRE-10; upstream gap)",
)
@pytest.mark.parametrize("name", ["Docs", "Notes"])
def test_an_open_branch_is_expanded(scene, name):
    assert EXPANDED in scene.node(name)["states"], scene.says(name)


@pytest.mark.parametrize("name", LEAVES + ["Pictures"])
def test_a_leaf_and_a_closed_branch_are_not_expanded(scene, name):
    assert EXPANDED not in scene.node(name)["states"], scene.says(name)


@pytest.mark.parametrize("name", LEAVES)
def test_a_leaf_is_not_expandable(scene, name):
    assert EXPANDABLE not in scene.node(name)["states"], scene.says(name)


# ---- selection (AC-TRE-09, AC-SLT-8, AC-TRE-11, AC-LST-01) ----


def test_a_single_select_tree_has_one_selected_row_and_is_not_multiselectable(scene):
    rows = [name for name, *_ in FLAT_ROWS]
    selected = [name for name in rows if SELECTED in scene.node(name)["states"]]
    assert selected == ["Todo"], [scene.says(name) for name in rows]
    for name in rows:
        assert SELECTABLE in scene.node(name)["states"], scene.says(name)
    assert MULTISELECTABLE not in scene.node("Files")["states"], scene.says("Files")


@pytest.mark.parametrize(
    "container, rows, selected",
    [
        ("Tags", ["Red", "Green", "Blue"], {"Red", "Blue"}),
        ("Pick", ["Pick %d" % i for i in range(8)], {"Pick 1", "Pick 3"}),
    ],
)
def test_a_multiselect_container_is_multiselectable_and_each_item_says_whether_it_is_selected(
    scene, container, rows, selected
):
    info = scene.node(container)
    assert MULTISELECTABLE in info["states"], scene.says(container)
    assert info["children"] == rows, scene.says(container)
    for name in rows:
        states = scene.node(name)["states"]
        assert SELECTABLE in states, scene.says(name)
        assert (SELECTED in states) == (name in selected), scene.says(name)


def test_a_selectable_list_is_a_listbox_with_a_name_and_option_rows(scene):
    assert scene.node("Pick")["role"] == LIST_BOX, scene.says("Pick")
    for i in range(8):
        # AccessKit has no AT-SPI role of its own for an option: it is a list item.
        assert scene.node("Pick %d" % i)["role"] == LIST_ITEM, scene.says("Pick %d" % i)


def test_a_plain_list_is_a_list_with_list_item_rows_that_do_not_choose(scene):
    assert scene.node("Plain")["role"] == LIST, scene.says("Plain")
    for name in ("Plain A", "Plain B"):
        info = scene.node(name)
        assert info["role"] == LIST_ITEM, scene.says(name)
        assert SELECTABLE not in info["states"] and SELECTED not in info["states"], scene.says(name)
    assert MULTISELECTABLE not in scene.node("Plain")["states"], scene.says("Plain")


# ---- a virtual list of 100000 rows (AC-LST-07) ----


def test_a_huge_virtual_list_builds_few_rows_and_each_says_its_place_and_the_full_size(scene):
    huge = scene.node("Huge")
    assert huge["role"] == LIST_BOX, scene.says("Huge")
    rows = huge["children"]
    viewport_rows = 100 // 20
    assert 1 <= len(rows) <= viewport_rows + 20, "{} rows built: {}".format(len(rows), scene.says("Huge"))
    for name in rows:
        index = int(name.split()[-1])
        attributes = scene.node(name)["attributes"]
        assert attributes.get("posinset") == str(index + 1), scene.says(name)
        assert attributes.get("setsize") == "100000", scene.says(name)


# ---- announcements (AC-SLT-9, rule 13) ----


def test_a_selection_set_from_code_announces_nothing(announcements):
    assert announcements["code"] == [], announcements


def test_a_burst_of_clicks_announces_the_count_once_politely(announcements):
    assert announcements["burst"] == [("4 selected", 1)], announcements


def test_a_single_selection_change_announces_nothing_extra(single_change):
    heard, signals = single_change
    assert heard == [], (heard, signals)


def test_a_single_selection_change_is_a_selected_state_change_of_the_rows(scene, single_change):
    _, signals = single_change
    selected = [(value, path) for kind, value, path in signals if kind == "selected"]
    assert (1, scene.node("Docs")["path"]) in selected, (selected, signals)
    assert (0, scene.node("Todo")["path"]) in selected, (selected, signals)
