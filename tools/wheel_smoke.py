#!/usr/bin/env python3
"""A smoke test for an installed `tesserae-engine` wheel: run with the python of a venv that has ONLY the wheel.

    python tools/wheel_smoke.py [--expect-version X]

Needs no display and no GPU: it imports the package, checks that the public surface a release is judged
by is really in the binary (the editor APIs, the clipboard, the hooks), and drives a headless window with
`simulate`. It prints one line per check and exits 1 on the first failure, naming what is missing, so a
wheel built from the wrong tree, or without a feature, is caught before it is published.
"""
import argparse
import importlib.metadata as metadata
import sys


def check(name, ok, detail=""):
    print(("ok   " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""), flush=True)
    if not ok:
        sys.exit(1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--expect-version")
    args = parser.parse_args()

    version = metadata.version("tesserae-engine")
    check("the installed wheel is tesserae-engine", True, version)
    if args.expect_version:
        check("the version is the one asked for", version == args.expect_version, f"wanted {args.expect_version}, got {version}")

    import tess_re
    from tess_re import App, Window

    check("the extension module loads", hasattr(tess_re, "Window") and hasattr(tess_re, "App"))
    for name in ("Clipboard", "ClipboardEvent", "LayerWindow", "PopupWindow", "Node", "Event"):
        check(f"tess_re.{name}", hasattr(tess_re, name))

    # The App-level clipboard: constructing it starts nothing.
    clip = App().clipboard
    for method in ("supported", "mimes", "serial", "read", "read_event", "write", "clear"):
        check(f"Clipboard.{method}", hasattr(clip, method))

    # A headless window with a text input: the editor surface.
    window = Window(width=320, height=200)
    field = window.create("text_input", text="hello world", multiline=True, width=300, height=100,
                          position="absolute", x=0, y=0, history=True)
    window.root.add_child(field)
    window.advance(16)
    for method in ("undo", "redo", "clear_history", "edit", "line_rect", "caret_rect", "text_rects"):
        check(f"Node.{method}", hasattr(field, method))
    check("history is a property", field.get("history") is True)

    window.simulate("click", node=field)
    window.simulate("key_down", key="end")
    field.edit([(5, 5, ",")])
    check("edit() applied", field.get("text") == "hello, world", repr(field.get("text")))
    check("undo() restores", field.undo() is True and field.get("text") == "hello world")
    check("redo() re-applies", field.redo() is True and field.get("text") == "hello, world")
    check("can_undo reads", field.get("can_undo") is True)

    seen = []
    field.on("before_input", lambda e: (seen.append(e.origin), e.prevent_default()))
    field.focus()
    window.advance(16)
    before = field.get("text")
    window.simulate("key_down", key="a")
    window.simulate("input", text="x")
    check("before_input is cancelable (text unchanged)", field.get("text") == before, repr(field.get("text")))

    # A key_down listener's prevent_default() drops the press for a focused text_input.
    field.off("before_input")
    blocked = []
    field.on("key_down", lambda e: (blocked.append(e.key), e.prevent_default()))
    field.set(selection=(0, 0))
    window.simulate("key_down", key="delete")
    check("key_down prevent_default blocks the press", field.get("text") == before and bool(blocked))

    print("wheel smoke: all checks passed")


if __name__ == "__main__":
    main()
