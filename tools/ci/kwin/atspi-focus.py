#!/usr/bin/env python3
"""Move AT-SPI focus to the first accessible matching --role (and optionally --name substring); Orca then speaks it.
Also: --dump prints the whole accessibility tree (role: name), useful for finding names.
--states [--app NAME]: for every application matching NAME, prints each top-level window and every node that is focused,
active or named by --name, with its AT-SPI state set (focusable, focused, active, showing, visible, ...) and the chain of its parents up to the application.
Roles are matched by the name the application reports: tre's push button is `button`, not `push button`.
Usage: atspi-focus.py --dump | --states [--app python] [--name Save] | --role text [--name 'Name'] [--app zenity]
"""
import argparse
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402


def walk(node, depth=0):
    try:
        for i in range(node.get_child_count()):
            child = node.get_child_at_index(i)
            yield child, depth
            yield from walk(child, depth + 1)
    except Exception:
        return


def parents(node) -> str:
    """The chain of `role:name` from the node's parent up to the application: Orca ignores a focus that is not inside the active window."""
    chain = []
    try:
        parent = node.get_parent()
        while parent is not None and len(chain) < 12:
            chain.append(f"{parent.get_role_name()}:{parent.get_name()}")
            parent = parent.get_parent()
    except Exception as error:
        chain.append(f"(error: {error})")
    return " < ".join(chain)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--dump", action="store_true")
    ap.add_argument("--states", action="store_true")
    ap.add_argument("--role")
    ap.add_argument("--name", default="")
    ap.add_argument("--app", default="")
    ap.add_argument("--timeout", type=float, default=10)
    a = ap.parse_args()
    desktop = Atspi.get_desktop(0)
    if a.dump:
        for c, d in walk(desktop):
            print("  " * d + f"{c.get_role_name()}: {c.get_name()!r}")
        return 0
    if a.states:
        for app in (desktop.get_child_at_index(i) for i in range(desktop.get_child_count())):
            if a.app not in (app.get_name() or ""):
                continue
            print(f"application {app.get_name()!r}")
            for c, d in walk(app):
                states = sorted(st.value_nick for st in c.get_state_set().get_states())
                if d == 0 or "focused" in states or "active" in states or (a.name and a.name in (c.get_name() or "")):
                    print("  " * (d + 1) + f"{c.get_role_name()}: {c.get_name()!r} states={states} parents={parents(c)}")
        return 0
    deadline = time.time() + a.timeout
    while time.time() < deadline:
        for app in (desktop.get_child_at_index(i) for i in range(desktop.get_child_count())):
            if a.app and a.app not in (app.get_name() or ""):
                continue
            for c, _ in walk(app):
                if c.get_role_name() == a.role and a.name in (c.get_name() or ""):
                    try:
                        ok = Atspi.Component.grab_focus(c)
                    except Exception:  # widget not ready yet: retry until the timeout
                        continue
                    if ok:
                        print(f"focused {a.role} {c.get_name()!r}")
                        return 0
        time.sleep(0.3)
    print(f"no focusable {a.role} {a.name!r} found", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
