#!/usr/bin/env python3
"""The window `tests/kwin_orca_ci.py` runs under Orca on a private KWin: one of each widget a screen reader must speak.

Keyboard order (Tab): Save (button), Subscribe (checkbox), Name (text input), Item 1, 2, 3 (a list), Fruit (a tree row,
collapsed; Enter opens it and shows Apple), Secret (a `secret_input`) and Masked (a text input with `obscured=True`): the two
password fields the driver types a sentinel into, to show Orca never speaks it. Names and roles come from docs/guide/accessibility.md. Prints, one per line on stdout (the CI driver
reads them to tell which stage of key -> focus -> speech broke): `STARTED`, `SIZE <w> <h>`, `WINDOW_FOCUS true|false` (the OS gave
or took the window's focus), `FOCUS <name>` (a node gained keyboard focus), `KEY <key>` (a key reached the tree), `CLICK <name>`.
Then Notes (a text input holding `hello world`: the caret and selection steps; F5 selects `hello`) and Announce (a button whose
click raises `Window.announce("Saved all")`) and Hebrew (a right-to-left text input holding `שלום עולם`). Notes and Hebrew also print, for
the selection steps (R6): `CARET <name> <selection_start> <selection_end>` (UTF-8 byte offsets) after every caret move, and on focus
`RECT <name> <start> <end> <x> <y> <w> <h>` (those bytes' rectangle in window coordinates, for the pointer). Runs until it is killed or 300 s pass.

The root has no role or label of its own: the engine makes it a top-level window (AT-SPI `frame`) named after the window title,
which is what lets Orca treat the window as the active one and follow the focus inside it.
"""
import os
import threading
import time

from tess_re import App, Window

app = App()
w = Window(width=420, height=520, title="kwin-orca-app")
w.root.set(flex_direction="vertical", fill=(0xFF, 0xFF, 0xFF, 0xFF))


def log(*parts):
    print(*parts, flush=True)


w.on("active", lambda e: log("WINDOW_FOCUS", str(bool(e.active)).lower()))


def on_key(e):
    # frames drawn so far: if it does not grow between two keys, no frame (so no accessibility update) follows a key
    stats = w.frame_stats()
    log("KEY", getattr(e, "key", "?"), "frames=%d skipped=%d" % (stats["frames"], stats["skipped"]))


w.root.on("key_down", on_key)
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

# Two password fields after the tree (nothing the driver does earlier tabs into them): neither has a value or a length in the
# accessibility tree (docs/guide/accessibility.md, issue #441), so Orca has nothing to read of what is typed.
secret = add(w.create("secret_input", width=240, height=36, flex_shrink=0, label="Secret", focusable=True))
masked = add(w.create("text_input", width=240, height=36, flex_shrink=0, label="Masked", obscured=True, focusable=True))

# After the password fields, so the earlier Tab order is unchanged: a text input to move the caret in and select from, and a button
# that announces. F5 selects the first word from code (no modifier key is needed for it: the driver's `kwin-input key` takes one key).
notes = add(w.create("text_input", text="hello world", width=240, height=36, flex_shrink=0, label="Notes", focusable=True))
announce = add(w.create("box", width=120, height=36, flex_shrink=0, fill=(0x67, 0x50, 0xA4, 0xFF), role="button",
                        label="Announce", focusable=True))


def notes_key(e):
    if str(getattr(e, "key", "")).lower() == "f5":  # the tree reports the key lowercase (`KEY f5`)
        log("SELECT hello")
        notes.set(selection_start=0, selection_end=5)


notes.on("key_down", notes_key)


def say_saved(_event=None):
    log("CLICK Announce")
    w.announce("Saved all")


announce.on("click", say_saved)

# Right-to-left (R6): last in the Tab order, so the earlier steps are unchanged.
hebrew = add(w.create("text_input", text="שלום עולם", direction="rtl", width=240, height=36, flex_shrink=0, label="Hebrew",
                      focusable=True))


def watch_text(node, name, words):
    """Logs `node`'s CARET lines, and its FOCUS line followed by the RECT lines of `words` (one handler per event: `on` replaces)."""
    def caret(_event=None):
        log("CARET", name, node.get("selection_start"), node.get("selection_end"))

    def focused(_event=None):
        log("FOCUS", name)
        x, y = node.get("layout_x"), node.get("layout_y")
        for start, end in words:
            for left, top, width, height in node.text_rects(start, end):
                log("RECT", name, start, end, round(x + left), round(y + top), round(width), round(height))

    node.on("caret_move", caret)
    node.on("focus", focused)

save.on("click", lambda e: log("CLICK Save"))
secret.on("input", lambda e: log("SECRET_INPUT", e.length))  # a secret_input hides its keys from key handlers: only the length
for _node in [save, subscribe, name_input, *items, fruit, apple, secret, masked, announce]:
    _node.on("focus", lambda e, n=_node: log("FOCUS", n.get("label")))
watch_text(notes, "Notes", [(0, 5), (6, 11)])  # "hello", "world"
watch_text(hebrew, "Hebrew", [])

threading.Thread(target=lambda: (time.sleep(300), os._exit(0)), daemon=True).start()
app.add_window(w)
log("STARTED")
log("SIZE 420 520")
app.run()
