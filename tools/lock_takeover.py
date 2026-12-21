#!/usr/bin/env python3
"""Takes over an abandoned session lock and releases it: the way back from a locker that died.

    WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/1000 python3 tools/lock_takeover.py

Run it from a TTY (Ctrl+Alt+F3, log in as the same user) when the screen is locked and no locker
is running (it was killed, crashed or hung and was restarted too late). On wlroots compositors
(sway, niri, Hyprland, river) a new client may take over a lock whose client died: this script asks
for the lock like any locker, draws a plain screen on every output, and as soon as the compositor
says `locked` it unlocks, through `SessionLock.unlock()`: the public API, nothing more. It sends no
password to anything and checks none.

**This unlocks the session without authenticating anyone.** It is meant for the owner at a TTY:
it refuses to run without a terminal on stdin unless `--yes` is given, and asks you to type
`UNLOCK`. Anyone who can already run code as you can do this (that is in the threat model of
`docs/guide/session-lock.md`); it is not a way around the lock for anyone who cannot.

If a live locker holds the lock the compositor refuses (`finished refused`) and this prints so and
exits 64: stop that locker first, or use the locker's own unlock. As root, `faillock --user NAME
--reset` clears the lock screen's failure counter if it is the counter that locks you out.

Exit status (tess_re's sysexits table): 0 unlocked, 64 refused or a precondition failed, 65 the
compositor ended the lock, 70 anything else.
"""

from __future__ import annotations

import os
import sys

WARNING = """\
=====================================================================
  tess-lock TAKEOVER: this will UNLOCK your session WITHOUT a password.
  Only do this if you are the owner and the locker is not running.
====================================================================="""


def say(line: str) -> None:
    print(line, flush=True)


def confirmed(argv: list[str]) -> bool:
    """`--yes`, or a person at a terminal who types UNLOCK."""
    if "--yes" in argv:
        return True
    if not sys.stdin.isatty():
        print("lock_takeover: no terminal on stdin; run it from a TTY, or pass --yes", file=sys.stderr)
        return False
    return input("Type UNLOCK to take the lock over and release it: ").strip() == "UNLOCK"


def main(argv: list[str]) -> int:
    missing = [name for name in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR") if not os.environ.get(name)]
    if missing:
        print(
            f"lock_takeover: {' and '.join(missing)} must be set: from a TTY run, for example,\n"
            "  XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=wayland-1 python3 tools/lock_takeover.py\n"
            "(`ls $XDG_RUNTIME_DIR` shows the compositor's socket name)",
            file=sys.stderr,
        )
        return 64
    say(WARNING)
    if not confirmed(argv):
        say("takeover: not confirmed, nothing was done")
        return 64
    import tess_re
    from tess_re import App, LockError, LockWindow, UnsupportedPlatform

    def make_window(output: tess_re.Output) -> LockWindow:
        window = LockWindow(output)
        window.root.set(fill=(0x20, 0x10, 0x10, 0xFF), align_items="center", justify_content="center")
        window.root.add_child(
            window.create(
                "text",
                text="Recovery takeover: unlocking",
                font_size=36,
                fill=(0xF0, 0xE0, 0xE0, 0xFF),
                width="fit-content",
                height="fit-content",
            )
        )
        return window

    try:
        app = App()
        # `recover=True`: a lock whose client just died may still be refused for a moment.
        lock = app.lock_session(make_window, recover=True)
    except (UnsupportedPlatform, LockError) as why:
        print(f"lock_takeover: no session lock: {why}", file=sys.stderr)
        tess_re.lock_exit(64)
        return 64  # unreachable
    loop = app.thread_handle()

    def release() -> None:
        try:
            lock.unlock()
        except Exception as error:  # the lock stays held; the exit status says so
            say(f"takeover: unlock failed: {type(error).__name__}")
        else:
            say("takeover: unlocked")

    lock.on("locked", lambda: (say("takeover: took the lock over"), loop.call_soon(release)))

    def finished(reason: str) -> None:
        say(f"takeover: the compositor said {reason}: " + (
            "another locker holds the lock, or the compositor has no lock protocol" if reason == "refused"
            else "it ended the lock"))

    lock.on("finished", finished)
    app.run()
    status = tess_re.lock_exit_status()
    tess_re.lock_exit(70 if status is None else status)
    return 70  # unreachable


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
