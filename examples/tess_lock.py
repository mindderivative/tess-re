#!/usr/bin/env python3
"""A locker template: locks the session and draws a solid color and a label on every output.

**DO NOT RUN THIS ON A REAL SESSION: it cannot be unlocked by you until the PAM helper lands.**
It is a lock-only demo of the locker pattern (`docs/guide/session-lock.md`), not a screen locker:
the authentication helper comes later (the engine's `secret_input` exists, but nothing checks what it
collects), so nothing can authenticate a user.
Three guards keep it from locking you out:

* Without `--lock` it only builds the lock window headless and says what it would do.
* With `--lock` it refuses (exit 64) unless the compositor is a private test one
  (`TESS_RE_PRIVATE_COMPOSITOR=1`, set by `tools/sway_live.sh`) or you set
  `TESS_LOCK_ALLOW_REAL_SESSION=1` on purpose.
* A **development auto-unlock**, on by default, unlocks after `DEV_UNLOCK_SECONDS` (30) seconds:
  `--dev-unlock-after N` changes it, and it cannot be switched off. It goes through
  `SessionLock.unlock()` like any unlock. A real locker removes it and unlocks only after the
  user authenticated.

If it ever stays locked (the process was killed), the screen stays locked until another locker
takes over from a TTY:

    TESS_RE_PRIVATE_COMPOSITOR=1 python examples/tess_lock.py --lock    # in a private sway only

KWin has no `ext_session_lock_v1`: there `tess_re.supports("session_lock")` is false and nothing
happens, which is also what a run with no display (CI) does.

What the template shows, in the order a locker does it:

1. **Harden the process before anything else**: no core dumps, not dumpable (so a same-user
   process cannot attach to it with ptrace or read its memory through `/proc`), no new privileges.
2. **A dedicated process, lock windows only**: `App.lock_session` refuses an app that has any other
   window, so the lock cannot be reached from a shell's modules or leave a shell's accessibility
   tree on the bus.
3. **One `LockWindow` per output**, made by a function the engine calls on the loop thread, for the
   outputs there are and for each one plugged in later. A function that raises leaves that output
   blank, which is safe.
4. **Report `locked` on stdout** only when the compositor says the session is locked: that is the
   one safe point for a supervisor to suspend the machine or proceed.
5. **Leave with the sysexits table** (`tess_re.lock_exit`): 0 only after a confirmed unlock, 64 a
   refusal or failed precondition, 65 the compositor ended the lock, 70 anything else. The
   process never uses `sys.exit`, which would run Python's finalization, and never unlocks on its
   way out: a dead locker leaves the session locked.

Nothing typed is ever logged: this template reads no input. The auto-unlock timer starts when the
session is locked.
"""

from __future__ import annotations

import ctypes
import os
import resource
import sys
import threading
import traceback

import tess_re
from tess_re import App, LockError, LockWindow, SessionLock, UnsupportedPlatform

BACKGROUND = (0x1A, 0x1B, 0x26, 0xFF)
FOREGROUND = (0xE6, 0xE6, 0xF0, 0xFF)

#: The development auto-unlock: until the authentication helper exists, a template that cannot be
#: unlocked would lock its runner out. A real locker deletes it. It cannot be switched off.
DEV_UNLOCK_SECONDS = 30.0

#: The sysexits status a locker leaves with (see `tess_re.lock_exit_status`).
EXIT_REFUSED = 64
EXIT_INTERNAL = 70

PR_SET_DUMPABLE = 4
PR_SET_NO_NEW_PRIVS = 38


def harden() -> None:
    """No core dumps, not dumpable, no new privileges: before the lock is asked for, so a failure
    here exits with nothing locked. Raises `OSError` when the kernel refuses one of them."""
    libc = ctypes.CDLL(None, use_errno=True)
    for option, value in ((PR_SET_DUMPABLE, 0), (PR_SET_NO_NEW_PRIVS, 1)):
        if libc.prctl(option, value, 0, 0, 0) != 0:
            code = ctypes.get_errno()
            raise OSError(code, os.strerror(code))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def build_window(output: tess_re.Output | str | None = None) -> LockWindow:
    """The lock screen of one output: a solid color with a label, centered."""
    window = LockWindow(output)
    window.root.set(fill=BACKGROUND, align_items="center", justify_content="center")
    name = output if isinstance(output, str) or output is None else output.name
    label = window.create(
        "text",
        text="Locked" if name is None else f"Locked ({name})",
        font_size=48,
        fill=FOREGROUND,
        width="fit-content",
        height="fit-content",
    )
    window.root.add_child(label)
    return window


def make_window(output: tess_re.Output) -> LockWindow:
    """What `App.lock_session` calls per output, on the loop thread."""
    return build_window(output)


def report(line: str) -> None:
    """One event per line on stdout, flushed at once: how a supervisor learns `locked`."""
    print(line, flush=True)


def lock_session_or_exit(app: App, *, recover: bool) -> SessionLock:
    """Asks for the lock, or leaves with 64 when it cannot be asked for (nothing was sent)."""
    try:
        return app.lock_session(make_window, recover=recover)
    except (UnsupportedPlatform, LockError) as why:
        print(f"tess_lock: no session lock: {why}", file=sys.stderr)
        tess_re.lock_exit(EXIT_REFUSED)
        raise  # unreachable: lock_exit does not return


def refuse_real_session() -> None:
    """Leaves with 64 (nothing locked) unless this runs in a private test compositor or the
    runner said so on purpose: the template cannot authenticate anyone."""
    if os.environ.get("TESS_RE_PRIVATE_COMPOSITOR") == "1" or os.environ.get("TESS_LOCK_ALLOW_REAL_SESSION") == "1":
        return
    print(
        "tess_lock: refusing to lock a session that may be real: this template cannot be unlocked by "
        "a user until the PAM helper exists. Set TESS_LOCK_ALLOW_REAL_SESSION=1 to override.",
        file=sys.stderr,
    )
    tess_re.lock_exit(EXIT_REFUSED)


def dev_auto_unlock(app: App, lock: SessionLock, seconds: float) -> None:
    """Unlocks `seconds` after the session is locked, on the loop thread, through the one unlock."""
    loop = app.thread_handle()

    def unlock() -> None:
        try:
            lock.unlock()
        except Exception as error:  # the lock stays held: a supervisor or the user takes over
            report(f"dev_unlock_failed {type(error).__name__}")
        else:
            report("unlocked")

    def start() -> None:
        timer = threading.Timer(seconds, lambda: loop.call_soon(unlock))
        timer.daemon = True
        timer.start()

    lock.on("locked", lambda: (report("locked"), start()))


def run_locker(setup=None, *, recover: bool = False, dev_unlock_after: float | None = DEV_UNLOCK_SECONDS) -> None:
    """Locks the session and holds it. `setup(app, lock)` runs before the loop starts (the test
    locker adds its unlock hook there and passes `dev_unlock_after=None`). With a number the
    development auto-unlock runs that many seconds after `locked`. Never returns: leaves through
    `tess_re.lock_exit`."""
    try:
        refuse_real_session()
        try:
            harden()
        except OSError as why:
            # Nothing is locked yet: a failed precondition, 64 by the table.
            print(f"tess_lock: could not harden the process: {why}", file=sys.stderr)
            tess_re.lock_exit(EXIT_REFUSED)
        app = App()
        lock = lock_session_or_exit(app, recover=recover)
        if dev_unlock_after is None:
            lock.on("locked", lambda: report("locked"))
        else:
            dev_auto_unlock(app, lock, dev_unlock_after)
        lock.on("finished", lambda reason: report(f"finished {reason}"))
        if setup is not None:
            setup(app, lock)
        app.run()
        # `run()` returns only when the lock is over without being held (`finished`) or the loop
        # failed to start: the lock's own status says which.
        status = tess_re.lock_exit_status()
        tess_re.lock_exit(EXIT_INTERNAL if status is None else status)
    except BaseException:
        traceback.print_exc()
        tess_re.lock_exit(EXIT_INTERNAL)


def main(argv: list[str]) -> int:
    # Headless: the lock window is a window, with or without a compositor.
    window = build_window("DP-1")
    window.advance(16)
    pixels, width, height = window.snapshot()
    assert len(pixels) == width * height * 4
    corner = tuple(pixels[:4])
    assert all(abs(a - b) <= 2 for a, b in zip(corner, BACKGROUND)), corner  # the corner is the root's fill

    if "--lock" not in argv:
        print("tess_lock.py: built the lock window headless; pass --lock to lock this session "
              "(read the header first: it is for a private test compositor only)")
        return 0
    refuse_real_session()
    if not tess_re.supports("session_lock"):
        print("tess_lock.py: this session has no ext_session_lock_v1 (sway, niri, Hyprland and "
              "river have it; KWin does not); nothing to lock", file=sys.stderr)
        return EXIT_REFUSED
    seconds = DEV_UNLOCK_SECONDS
    if "--dev-unlock-after" in argv:
        seconds = float(argv[argv.index("--dev-unlock-after") + 1])
        if not 0 < seconds <= 3600:
            print("tess_lock.py: --dev-unlock-after takes 1..3600 seconds", file=sys.stderr)
            return EXIT_REFUSED
    run_locker(recover="--recover" in argv, dev_unlock_after=seconds)
    return EXIT_INTERNAL  # unreachable


if __name__ == "__main__":
    # `main` returns only when no lock was asked for; once it was, only `tess_re.lock_exit` ends
    # the process.
    sys.exit(main(sys.argv[1:]))
