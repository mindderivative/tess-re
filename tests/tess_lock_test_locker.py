#!/usr/bin/env python3
"""TEST ONLY: the locker template with commands on stdin, for `test_session_lock_live.py`.

`examples/tess_lock.py` only auto-unlocks after a development timeout. This file imports its template and adds
what a live test needs to drive a locker from outside: one command per line on stdin. It refuses to
run unless `TESS_LOCK_ALLOW_TEST_UNLOCK=1` is set, which only the test sets, so it cannot be mistaken
for a locker. Do not copy the unlock hook: a real locker unlocks only after it authenticated the user.

Commands: `unlock` (unlock from the loop thread), `thread_unlock` (try it from another thread),
`status` (print the lock's state), `raise` (a callback that raises), `exit` (a callback that raises
`SystemExit`), `stop` (end the loop while locked: the process leaves with 70), `finalize` (shut the
interpreter down from a callback, as `sys.exit` deep in a locker would).

Lines on stdout, one event per line: `locked`, `finished <reason>`, `unlocked`,
`unlock_failed <Error>`, `thread_unlock <Error>`, `status <state>`, `raising`.
`TESS_LOCK_COLOR` (hex `rrggbb`) sets the background; `--recover` is recovery mode.

`--auth` runs the template's real `--auth` flow (the password field on every output, the
`Authenticator`, `lockauth.Attempt`) with the helper replaced by the script named in
`TESS_LOCK_TEST_HELPER` (the module constant `lockauth.HELPER_PATH`, which shipped code never
assigns) and the install check skipped: the script records what it receives and answers. The unlock
is the template's own (`unlocked by=auth`); the stdin `unlock` command still exists and is not used by
the scenarios that assert it.

`--secret` puts a `secret_input` on every lock window, focused, with `submit_sink` set to the socket
whose number is in `TESS_LOCK_SECRET_FD` (the test keeps the other end and reads the exact bytes the
engine writes). Handlers on the root and the field log every event they get, one line each:
`event <type> key=<key> text=<text> length=<length>`; a character reaching Python would show up as
a `key=` or `text=` that is not None or one of the named keys.
"""

from __future__ import annotations

import ctypes
import importlib.util
import os
import sys
import threading
from pathlib import Path

if os.environ.get("TESS_LOCK_ALLOW_TEST_UNLOCK") != "1":
    print("tess_lock_test_locker.py is a test helper: it has an unlock hook and refuses to run", file=sys.stderr)
    os._exit(64)

TEMPLATE = Path(__file__).resolve().parents[1] / "examples" / "tess_lock.py"
spec = importlib.util.spec_from_file_location("tess_lock_template", TEMPLATE)
assert spec is not None and spec.loader is not None
template = importlib.util.module_from_spec(spec)
spec.loader.exec_module(template)

color = os.environ.get("TESS_LOCK_COLOR")
if color:
    value = int(color.lstrip("#"), 16)
    template.BACKGROUND = ((value >> 16) & 255, (value >> 8) & 255, value & 255, 255)


def setup(app, lock) -> None:
    report = template.report
    loop = app.thread_handle()

    def unlock() -> None:
        try:
            lock.unlock()
        except Exception as error:  # the test reads which
            report(f"unlock_failed {type(error).__name__}")
        else:
            report("unlocked")

    def thread_unlock() -> None:
        def attempt() -> None:
            try:
                lock.unlock()
            except Exception as error:
                report(f"thread_unlock {type(error).__name__}")
            else:
                report("thread_unlock ok")

        threading.Thread(target=attempt).start()

    def status() -> None:
        report(f"status {lock.state}")

    def raising() -> None:
        report("raising")
        raise RuntimeError("a callback raised: the lock must not end")

    def exiting() -> None:
        report("raising")
        raise SystemExit(0)

    def finalize() -> None:
        # The interpreter shuts down with the loop still on the stack: `lock_session` registered
        # a guard that leaves with 70 instead of a normal exit.
        exit_now = ctypes.pythonapi.Py_Exit
        exit_now.argtypes = [ctypes.c_int]
        exit_now(0)

    on_loop = {
        "unlock": unlock,
        "status": status,
        "raise": raising,
        "exit": exiting,
        "finalize": finalize,
        "stop": loop.stop,
    }

    def read_commands() -> None:
        for line in sys.stdin:
            command = line.strip()
            if command == "thread_unlock":
                thread_unlock()
            elif command in on_loop:
                loop.call_soon(on_loop[command])

    threading.Thread(target=read_commands, daemon=True).start()


def secret_window(output):
    """The template's lock window with a focused secret input that submits to the test's socket."""
    window = template.build_window(output)
    field = window.create("secret_input", width=480, height=56, font_size=32, padding=8)
    window.root.add_child(field)
    field.set(submit_sink=int(os.environ["TESS_LOCK_SECRET_FD"]))
    field.focus()

    def log(event) -> None:
        template.report(f"event {event.type} key={event.key} text={event.text} length={event.length}")

    for name in ("key_down", "key_up", "input"):
        window.root.on(name, log)
    field.on("submit", log)
    return window


if "--secret" in sys.argv:
    template.make_window = secret_window

if "--auth" in sys.argv:
    lockauth = template.lockauth
    lockauth.HELPER_PATH = os.environ["TESS_LOCK_TEST_HELPER"]
    lockauth.check_install = lambda: None

template.run_locker(setup, recover="--recover" in sys.argv, dev_unlock_after=None, auth="--auth" in sys.argv)
