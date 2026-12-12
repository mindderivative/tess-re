#!/usr/bin/env python3
"""A tre window for `tests/kwin_dnd_ci.py`, which runs it on a private KWin: `source` or `target` (argv[1]).

Each prints one JSON object per line on stdout. Commands arrive as lines on stdin.

* `source` (window "dnd-source", 400x300): a 120x80 card at (20, 20). A press on the card calls `window.start_drag` with
  `text/plain;charset=utf-8` = b"hello kwin" and `text/uri-list`, actions copy and move, and logs `{"ev": "start", "ok": bool, "icon": ...}`;
  `drag_end` logs `{"ev": "drag_end", "action": ...}`. Stdin: `icon none|tuple|node` (what the next drag uses), `outside` (calls
  `start_drag` from a callback, outside any handler: must log False), `stop`.
* `target` (window "dnd-target", 400x300): logs `enter`, `over`, `leave` and `drop` (mimes, `window_x`/`window_y`, and the bytes
  of every offered type as hex); `drag_over` accepts `text/plain;charset=utf-8` as a copy. Stdin: `stop`.

Both log `{"ev": "started"}` once the window is added, and `{"ev": "active", ...}` when the OS gives or takes its focus. Dies after 300 s.
"""
import json
import os
import sys
import threading
import time

from tess_re import App, Window

MODE = sys.argv[1]
TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"
PAYLOAD = {TEXT: b"hello kwin", URIS: b"file:///tmp/a.txt\r\n"}

app = App()
window = Window(width=400, height=300, title="dnd-" + MODE)
window.root.set(padding=0, gap=0, fill=(30, 90, 160, 255) if MODE == "target" else (60, 60, 60, 255))
app.add_window(window)
handle = app.thread_handle()
state = {"icon": "none"}


def out(obj):
    print(json.dumps(obj), flush=True)


def where(e):
    return {"x": e.window_x, "y": e.window_y}


window.on("active", lambda e: out({"ev": "active", "active": bool(e.active)}))

if MODE == "source":
    card = window.create("box", width=120, height=80, x=20, y=20, position="absolute", fill=(220, 80, 40, 255))
    window.root.add_child(card)

    def press(e):
        icon = state["icon"]
        image = {"none": None, "node": card, "tuple": (16, 16, bytes([255, 0, 0, 255]) * 256)}[icon]
        ok = window.start_drag(PAYLOAD, actions=("copy", "move"), image=image)
        out({"ev": "start", "ok": ok, "icon": icon})

    card.on("pointer_down", press)
    window.on("drag_end", lambda e: out({"ev": "drag_end", "action": e.action}))
else:
    root = window.root
    root.on("drag_enter", lambda e: out({"ev": "enter", "mimes": e.mimes, "actions": e.actions, **where(e)}))

    def over(e):
        if TEXT in e.mimes:
            e.accept(TEXT, "copy")

    def drop(e):
        data = {}
        for mime in e.mimes:
            value = e.read(mime, 2.0)
            data[mime] = None if value is None else value.hex()
        out({"ev": "drop", "mimes": e.mimes, "data": data, **where(e)})

    root.on("drag_over", over)
    root.on("drag_leave", lambda e: out({"ev": "leave"}))
    root.on("drop", drop)


def reader():
    for line in sys.stdin:
        word = line.split()
        if not word:
            continue
        if word[0] == "icon" and MODE == "source":
            state["icon"] = word[1]
        elif word[0] == "outside" and MODE == "source":
            handle.call_soon(lambda: out({"ev": "outside", "ok": window.start_drag(PAYLOAD)}))
        elif word[0] == "stop":
            break
    handle.stop()


threading.Thread(target=reader, daemon=True).start()
threading.Thread(target=lambda: (time.sleep(300), os._exit(0)), daemon=True).start()
out({"ev": "started"})
app.run()
