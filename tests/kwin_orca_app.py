#!/usr/bin/env python3
"""The window `tests/kwin_orca_ci.py` runs under Orca on a private KWin: one of each widget a screen reader must speak.

Keyboard order (Tab): Save (button), Subscribe (checkbox), Name (text input), Item 1, 2, 3 (a list), Fruit (a tree row,
collapsed; Enter opens it and shows Apple). Names and roles come from docs/guide/accessibility.md. Prints, one per line on stdout (the CI driver
reads them to tell which stage of key -> focus -> speech broke): `STARTED`, `SIZE <w> <h>`, `WINDOW_FOCUS true|false` (the OS gave
or took the window's focus), `FOCUS <name>` (a node gained keyboard focus), `KEY <key>` (a key reached the tree), `CLICK <name>`.
Runs until it is killed or 300 s pass.

argv[1] is the accessible role of the root node (default `dialog`; `none` leaves the engine's default). The engine has no window or
frame role property: the root is a plain container (AT-SPI role `unknown`) named after the window title, and `dialog` is the
closest top-level role, so the first run asks Orca's active-window tracking to accept the window as a dialog.
"""
import os
import sys
import threading
import time

from tess_re import App, Window

app = App()
ROOT_ROLE = sys.argv[1] if len(sys.argv) > 1 else "dialog"
w = Window(width=420, height=520, title="kwin-orca-app")
w.root.set(flex_direction="vertical", fill=(0xFF, 0xFF, 0xFF, 0xFF), label="kwin-orca-app")
if ROOT_ROLE != "none":
    w.root.set(role=ROOT_ROLE)


def log(*parts):
    print(*parts, flush=True)


w.on("active", lambda e: log("WINDOW_FOCUS", str(bool(e.active)).lower()))
w.root.on("key_down", lambda e: log("KEY", getattr(e, "key", "?")))
GRAY = (0xDD, 0xDD, 0xDD, 0xFF)
DARK = (0x20, 0x20, 0x20, 0xFF)


def add(node):
    w.root.add_child(node)
    return node


save = add(w.create("box", width=120, height=36, flex_shrink=0, fill=(0x67, 0x50, 0xA4, 0xFF), role="button",
                    label="Save", focusable=True))
subscribe = add(w.create("box", width=160, height=36, flex_shrink=0, fill=GRAY, role="checkbox", label="Subscribe",
                         checked=False, focusable=True))


def toggle(_event=None):
    log("CLICK Subscribe")
    subscribe.set(checked=not subscribe.get("checked"))


subscribe.on("click", toggle)
name_input = add(w.create("text_input", width=240, height=36, flex_shrink=0, label="Name", focusable=True))

fruits = add(w.create("box", width=240, flex_direction="vertical", flex_shrink=0, role="list", label="Items", set_size=3))
items = []
for i in (1, 2, 3):
    items.append(w.create("box", width=240, height=28, flex_shrink=0, fill=GRAY, role="listitem",
                              label="Item %d" % i, pos_in_set=i, focusable=True))
    fruits.add_child(items[-1])

# A flat tree (ADR-0028): rows are direct children of the tree; Apple exists but is hidden until Fruit is expanded.
tree = add(w.create("box", width=240, flex_direction="vertical", flex_shrink=0, role="tree", label="Food"))
fruit = w.create("box", width=240, height=28, flex_shrink=0, fill=GRAY, role="treeitem", label="Fruit", level=1,
                 expanded=False, focusable=True)
apple = w.create("box", width=240, height=28, flex_shrink=0, fill=GRAY, role="treeitem", label="Apple", level=2,
                 visible=False, focusable=True)
tree.add_child(fruit)
tree.add_child(apple)


def open_close(_event=None):
    log("CLICK Fruit")
    now = not fruit.get("expanded")
    fruit.set(expanded=now)
    apple.set(visible=now)


fruit.on("click", open_close)

save.on("click", lambda e: log("CLICK Save"))
for _node in [save, subscribe, name_input, *items, fruit, apple]:
    _node.on("focus", lambda e, n=_node: log("FOCUS", n.get("label")))

threading.Thread(target=lambda: (time.sleep(300), os._exit(0)), daemon=True).start()
app.add_window(w)
log("STARTED root_role=" + ROOT_ROLE)
log("SIZE 420 520")
app.run()
