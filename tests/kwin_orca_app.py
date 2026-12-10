#!/usr/bin/env python3
"""The window `tests/kwin_orca_ci.py` runs under Orca on a private KWin: one of each widget a screen reader must speak.

Keyboard order (Tab): Save (button), Subscribe (checkbox), Name (text input), Item 1, 2, 3 (a list), Fruit (a tree row,
collapsed; Enter opens it and shows Apple). Names and roles come from docs/guide/accessibility.md. Prints STARTED before
the window loop (stdout, line buffered) and runs until it is killed or 300 s pass.
"""
import os
import sys
import threading
import time

from tess_re import App, Window

app = App()
w = Window(width=420, height=520, title="kwin-orca-app")
w.root.set(flex_direction="vertical", fill=(0xFF, 0xFF, 0xFF, 0xFF))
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
    subscribe.set(checked=not subscribe.get("checked"))


subscribe.on("click", toggle)
add(w.create("text_input", width=240, height=36, flex_shrink=0, label="Name", focusable=True))

fruits = add(w.create("box", width=240, flex_direction="vertical", flex_shrink=0, role="list", label="Items", set_size=3))
for i in (1, 2, 3):
    fruits.add_child(w.create("box", width=240, height=28, flex_shrink=0, fill=GRAY, role="listitem",
                              label="Item %d" % i, pos_in_set=i, focusable=True))

# A flat tree (ADR-0028): rows are direct children of the tree; Apple exists but is hidden until Fruit is expanded.
tree = add(w.create("box", width=240, flex_direction="vertical", flex_shrink=0, role="tree", label="Food"))
fruit = w.create("box", width=240, height=28, flex_shrink=0, fill=GRAY, role="treeitem", label="Fruit", level=1,
                 expanded=False, focusable=True)
apple = w.create("box", width=240, height=28, flex_shrink=0, fill=GRAY, role="treeitem", label="Apple", level=2,
                 visible=False, focusable=True)
tree.add_child(fruit)
tree.add_child(apple)


def open_close(_event=None):
    now = not fruit.get("expanded")
    fruit.set(expanded=now)
    apple.set(visible=now)


fruit.on("click", open_close)

threading.Thread(target=lambda: (time.sleep(300), os._exit(0)), daemon=True).start()
app.add_window(w)
print("STARTED", flush=True)
sys.stdout.flush()
app.run()
