#!/usr/bin/env python3
"""A locker template: locks the session, draws a lock screen on every output, and with `--auth`
unlocks only when the user's password checks out.

**READ `docs/guide/session-lock.md` BEFORE RUNNING THIS ON A REAL SESSION.** The authentication
needs the `tess-lock-auth` helper and the `tess-lock` PAM file installed as root
(`packaging/tess-lock/install.sh`), and the guards below stay on until the owner has checked it on a
real machine and says they can go.

Modes:

* no flag: builds the lock window headless and says what it would do (safe anywhere);
* `--auth` alone: the same with the password screen, headless;
* `--lock`: locks the session and draws a label. **Nothing authenticates**: only the development
  auto-unlock ends it;
* `--lock --auth`: locks the session and shows a password field on every output. The user
  unlocks by typing their password; the helper checks it against PAM. The install is checked
  **before** anything is locked (exit 64 when it is wrong, with nothing locked);
* `--verify`: opens an ordinary window (not a lock; no lock request is sent) with the same
  password field, helper and PAM stack, so you can check your real password, layout and keyboard
  after installing, and after any password or layout change. It unlocks nothing.

Guards that keep a development run from locking you out:

* With `--lock` it refuses (exit 64) unless the compositor is a private test one
  (`TESS_RE_PRIVATE_COMPOSITOR=1`, set by `tools/sway_live.sh`) or you set
  `TESS_LOCK_ALLOW_REAL_SESSION=1` on purpose.
* A **development auto-unlock**, on by default, unlocks after `DEV_UNLOCK_SECONDS` (30) seconds
  *without a password*: `--dev-unlock-after N` changes it and it cannot be switched off. While it is armed
  the screen shows a banner and stdout says `dev_unlock_armed`; stdout says `unlocked by=dev_timer` or
  `unlocked by=auth`, so a test run can tell which one unlocked it.

If it ever stays locked (the process was killed), the screen stays locked until another locker
takes over from a TTY (`tools/lock_takeover.py`).

KWin has no `ext_session_lock_v1`: there `tess_re.supports("session_lock")` is false and nothing
happens, which is also what a run with no display (CI) does.

What the template shows, in the order a locker does it:

1. **Harden the process before anything else**: no core dumps, not dumpable (so a same-user
   process cannot attach to it with ptrace or read its memory through `/proc`). Not
   `no_new_privs`: it would stop PAM's setuid `unix_chkpwd` from reading the shadow file, and no
   password could ever be right. The environment loses `TESS_RE_KEYLOG` and `TESS_RE_A11Y_LOG`.
2. **Check the install (`--auth`)**: the helper and PAM file are root-owned and not writable by
   others and the helper's `--selftest` passes, or leave with 64 without locking.
3. **A dedicated process, lock windows only**: `App.lock_session` refuses an app that has any other
   window, so the lock cannot be reached from a shell's modules or leave a shell's accessibility
   tree on the bus.
4. **One `LockWindow` per output**, made by a function the engine calls on the loop thread, for the
   outputs there are and for each one plugged in later. A function that raises leaves that output
   blank, which is safe.
5. **One attempt at a time** (`Authenticator`): a helper is started and armed before anyone
   types; Enter makes the engine write the password to it; the field is disabled while it
   answers; a wrong password waits 1, 2, 4, ... up to 30 seconds. Python never holds the password.
6. **One way to unlock** (`release`): only the `ok` outcome of a helper, or the development timer.
7. **Report `locked` on stdout** only when the compositor says the session is locked: that is the
   one safe point for a supervisor to suspend the machine or proceed.
8. **Leave with the sysexits table** (`tess_re.lock_exit`): 0 only after a confirmed unlock, 64 a
   refusal or failed precondition, 65 the compositor ended the lock, 70 anything else. The
   process never uses `sys.exit`, which would run Python's finalization, and never unlocks on its
   way out: a dead locker leaves the session locked.

Nothing typed is ever logged: the password goes from the keyboard to the engine's buffer to the
helper's socket. There is no caps-lock or layout indicator: the engine does not report them.
"""

from __future__ import annotations

import ctypes
import os
import resource
import sys
import threading
import time
import traceback
from collections.abc import Callable

import tess_re
from tess_re import App, LockError, LockWindow, SessionLock, UnsupportedPlatform, lockauth

BACKGROUND = (0x1A, 0x1B, 0x26, 0xFF)
FOREGROUND = (0xE6, 0xE6, 0xF0, 0xFF)
STATUS = (0xF0, 0xB0, 0xB0, 0xFF)
BANNER = (0xFF, 0x60, 0x60, 0xFF)

#: The development auto-unlock: a template that cannot be trusted to authenticate would lock its
#: runner out. It unlocks without a password. A real locker deletes it, only after the owner has
#: checked the locker on a real machine. It cannot be switched off.
DEV_UNLOCK_SECONDS = 30.0

#: The sysexits status a locker leaves with (see `tess_re.lock_exit_status`).
EXIT_REFUSED = 64
EXIT_INTERNAL = 70

PR_SET_DUMPABLE = 4

#: The banner the lock windows show while the development timer is armed (set by `run_locker`).
_dev_banner: str | None = None


def harden() -> None:
    """No core dumps and not dumpable: before the lock is asked for, so a failure here exits with
    nothing locked. Raises `OSError` when the kernel refuses one of them. No `no_new_privs`: it
    would stop PAM's setuid `unix_chkpwd` from working (every password would be wrong)."""
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def scrub_environment() -> None:
    """The raw key log and the accessibility log are for ordinary windows: a locker never has
    them in its environment (the lock surfaces ignore them, and so should a child)."""
    for name in ("TESS_RE_KEYLOG", "TESS_RE_A11Y_LOG"):
        os.environ.pop(name, None)


def report(line: str) -> None:
    """One event per line on stdout, flushed at once: how a supervisor learns `locked`."""
    print(line, flush=True)


def build_window(output: tess_re.Output | str | None = None) -> LockWindow:
    """The lock screen of one output: a solid color with a label, centered, and while the
    development timer is armed a banner saying so."""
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


def add_banner(window: LockWindow) -> None:
    """The loud line of a development run: it unlocks itself without a password."""
    if _dev_banner is None:
        return
    banner = window.create(
        "text", text=_dev_banner, font_size=22, fill=BANNER, width="fit-content", height="fit-content"
    )
    window.root.add_child(banner)


def make_window(output: tess_re.Output) -> LockWindow:
    """What `App.lock_session` calls per output, on the loop thread."""
    window = build_window(output)
    add_banner(window)
    return window


def lock_session_or_exit(app: App, *, recover: bool, factory: Callable[..., LockWindow] | None = None) -> SessionLock:
    """Asks for the lock, or leaves with 64 when it cannot be asked for (nothing was sent)."""
    try:
        return app.lock_session(make_window if factory is None else factory, recover=recover)
    except (UnsupportedPlatform, LockError) as why:
        print(f"tess_lock: no session lock: {why}", file=sys.stderr)
        tess_re.lock_exit(EXIT_REFUSED)
        raise  # unreachable: lock_exit does not return


def refuse_real_session() -> None:
    """Leaves with 64 (nothing locked) unless this runs in a private test compositor or the
    runner said so on purpose: the template is not a finished locker."""
    if os.environ.get("TESS_RE_PRIVATE_COMPOSITOR") == "1" or os.environ.get("TESS_LOCK_ALLOW_REAL_SESSION") == "1":
        return
    print(
        "tess_lock: refusing to lock a session that may be real: this template is not a finished locker "
        "(it unlocks itself after a development timeout and its authentication has not been checked on the "
        "owner's machine). Set TESS_LOCK_ALLOW_REAL_SESSION=1 to override.",
        file=sys.stderr,
    )
    tess_re.lock_exit(EXIT_REFUSED)


def preflight_or_exit() -> None:
    """Checks the helper and PAM file install before anything is locked; leaves with 64 when it
    is wrong, so a locker that could never be unlocked never locks."""
    reason = lockauth.check_install()
    if reason is not None:
        print(f"tess_lock: install check failed, nothing was locked: {reason}", file=sys.stderr)
        tess_re.lock_exit(EXIT_REFUSED)


def release(lock: SessionLock, by: str) -> bool:
    """The template's one way out: unlocks the session if it is locked and says by what.
    `False` (nothing sent) when it is not locked. An unconfirmed unlock leaves the process with 70
    by itself, so a supervisor locks again."""
    if lock.state != "locked":
        report(f"unlock_refused state={lock.state}")
        return False
    try:
        lock.unlock()
    except Exception as error:  # the lock stays held: a supervisor or the user takes over
        report(f"unlock_failed {type(error).__name__}")
        return False
    report(f"unlocked by={by}")
    return True


def dev_auto_unlock(app: App, lock: SessionLock, seconds: float) -> None:
    """Unlocks `seconds` after the session is locked, on the loop thread, through `release`."""
    loop = app.thread_handle()

    def start() -> None:
        timer = threading.Timer(seconds, lambda: loop.call_soon(lambda: release(lock, "dev_timer")))
        timer.daemon = True
        timer.start()

    def locked() -> None:
        report("locked")
        report(f"dev_unlock_armed seconds={seconds:g}")
        start()

    lock.on("locked", locked)


class Screen:
    """One output's password field and status line."""

    def __init__(self, window: tess_re.Window, field: tess_re.Node, status: tess_re.Node) -> None:
        self.window = window
        self.field = field
        self.status = status
        try:
            self.output: str | None = window.get("output")  # the connector name, for `remove_output`
        except Exception:
            self.output = None


class Authenticator:
    """The lock's authentication: one helper attempt at a time for every output's field.

    A helper is started and armed on every field before anyone types (`idle`). Enter on one makes
    the engine write the password to the helper; every field is disabled (which wipes it) while
    the helper answers (`checking`). `ok` unlocks through `release` (or, with `lock=None`, in
    `--verify`, only says so). A failure starts a wait of 1, 2, 4, ... up to 30 seconds with the
    remaining time shown (`waiting`), then a fresh helper. All of it runs on the loop's thread
    (the helper's answer arrives through `loop.call_soon`)."""

    def __init__(self, loop: tess_re.LoopHandle, lock: SessionLock | None = None) -> None:
        self.loop = loop
        self.lock = lock
        self.throttle = lockauth.Throttle()
        self.screens: list[Screen] = []
        self.attempt: lockauth.Attempt | None = None
        self.phase = "stopped"  # stopped | idle | checking | waiting
        self.running = False
        self._generation = 0
        self._message = "Enter your password"

    # -- the screens ---------------------------------------------------------------------------

    def add_screen(self, window: tess_re.Window, field: tess_re.Node, status: tess_re.Node) -> None:
        """Registers a window's field. A screen added while the helper is armed re-arms it so
        the new field is in the attempt; one added while checking or waiting gets the current
        text and stays disabled until the next attempt."""
        screen = Screen(window, field, status)
        self.screens.append(screen)
        field.on("submit", lambda event: self._submitted())
        if self.phase == "idle" or (self.phase == "stopped" and self.running):
            self._arm()
        elif self.phase != "stopped":
            self._show(screen, disabled=True)

    def remove_screen(self, screen: Screen) -> None:
        """A lock window is gone (its output was unplugged): its field must not be armed again.
        The armed helper is replaced by one without it, or ended when no screen is left."""
        if screen not in self.screens:
            return
        self.screens.remove(screen)
        if self.phase == "idle":
            if self.screens:
                self._arm()
            else:
                if self.attempt is not None:
                    self.attempt.abort()
                    self.attempt = None
                self.phase = "stopped"

    def remove_output(self, name: str) -> None:
        """What `app.on("output_removed")` calls: drops the screens of that connector."""
        for screen in [s for s in self.screens if s.output == name]:
            self.remove_screen(screen)

    def start(self) -> None:
        """Starts authenticating (the lock exists, or the verify window is open): the first
        screen's arrival, or now if there is one, starts a helper."""
        self.running = True
        if self.screens and self.phase == "stopped":
            self._arm()

    def close(self) -> None:
        """The lock is over (or the process is going away): ends the helper without an outcome."""
        self._generation += 1
        self.running = False
        self.phase = "stopped"
        if self.attempt is not None:
            self.attempt.abort()
            self.attempt = None

    def _show(self, screen: Screen, *, disabled: bool) -> None:
        screen.field.set(disabled=disabled)
        screen.status.set(text=self._message)
        if not disabled:
            screen.field.focus()

    def _show_all(self, *, disabled: bool) -> None:
        for screen in self.screens:
            self._show(screen, disabled=disabled)

    # -- an attempt ----------------------------------------------------------------------------

    def _arm(self) -> None:
        """A fresh helper for every field; the fields are enabled once it is armed."""
        if self.attempt is not None:
            self.attempt.abort()
            self.attempt = None
        self._generation += 1
        try:
            self.attempt = lockauth.Attempt(self.loop, self._outcome, [s.field for s in self.screens])
        except (OSError, ValueError) as why:
            report(f"auth_spawn_failed {type(why).__name__}")
            self.attempt = None
            self._wait_then_arm("unavailable")
            return
        self.phase = "idle"
        self._message = "Enter your password"
        report("auth_armed")
        self._show_all(disabled=False)

    def _submitted(self) -> None:
        if self.phase != "idle" or self.attempt is None:
            return
        self.phase = "checking"
        self._message = "Checking..."
        self._show_all(disabled=True)
        report("auth_submitted")
        self.attempt.submitted()

    def _outcome(self, outcome: str, detail: str) -> None:
        self.attempt = None
        if self.phase != "checking":
            return  # the lock ended while the helper was answering
        report(f"auth_outcome {outcome} ({detail})")
        if outcome == "ok":
            self.throttle.record(outcome)
            if self.lock is None:  # --verify: there is nothing to unlock
                report("verified ok")
                self._wait_then_arm(outcome, verified=True)
            elif release(self.lock, "auth"):
                self.phase = "stopped"  # unlocked: the process leaves as the loop turns
            else:
                self._wait_then_arm("unavailable")
            return
        self._wait_then_arm(outcome)

    # -- the wait after an attempt ---------------------------------------------------------------

    def _wait_then_arm(self, outcome: str, *, verified: bool = False) -> None:
        if verified:
            delay = 2.0
        else:
            delay = self.throttle.record("unavailable" if outcome == "unavailable" else "denied")
            report(f"backoff {delay:g}")
        self.phase = "waiting"
        generation = self._generation
        until = time.monotonic() + delay

        def text(left: int) -> str:
            if verified:
                return f"Password accepted. Nothing was unlocked (verify mode). Ready again in {left} s"
            if self.throttle.unavailable:
                return f"Authentication unavailable. Retrying in {left} s"
            if outcome == "unavailable":
                return f"Could not check the password. Try again in {left} s"
            return f"Not accepted. Try again in {left} s"

        def tick() -> None:
            if generation != self._generation or self.phase != "waiting":
                return
            left = until - time.monotonic()
            if left <= 0.05:
                self._arm()
                return
            self._message = text(int(left + 0.999))
            self._show_all(disabled=True)
            self._later(min(1.0, left), tick)

        tick()

    def _later(self, seconds: float, call: Callable[[], None]) -> None:
        timer = threading.Timer(seconds, lambda: self.loop.call_soon(call))
        timer.daemon = True
        timer.start()

    # -- the windows -----------------------------------------------------------------------------

    def make_window(self, output: tess_re.Output) -> LockWindow:
        """What `App.lock_session` calls per output: the lock screen with its password field."""
        window = build_window(output)
        field, status = add_password_controls(window)
        add_banner(window)
        self.add_screen(window, field, status)
        return window


def add_password_controls(window: tess_re.Window) -> tuple[tess_re.Node, tess_re.Node]:
    """A password field and a status line under the label of `window`; the field is disabled
    until an attempt is armed."""
    field = window.create(
        "secret_input", width=420, height=52, font_size=28, padding=8, placeholder="Password", disabled=True
    )
    window.root.add_child(field)
    status = window.create(
        "text", text="", font_size=22, fill=STATUS, width="fit-content", height="fit-content"
    )
    window.root.add_child(status)
    return field, status


def run_locker(
    setup: Callable[[App, SessionLock], None] | None = None,
    *,
    recover: bool = False,
    dev_unlock_after: float | None = DEV_UNLOCK_SECONDS,
    auth: bool = False,
) -> None:
    """Locks the session and holds it. `setup(app, lock)` runs before the loop starts (the test
    locker adds its unlock hook there and passes `dev_unlock_after=None`). With a number the
    development auto-unlock runs that many seconds after `locked`. With `auth` the lock screens
    have a password field and the helper's `ok` unlocks. Never returns: leaves through
    `tess_re.lock_exit`."""
    global _dev_banner
    try:
        refuse_real_session()
        scrub_environment()
        try:
            harden()
        except OSError as why:
            # Nothing is locked yet: a failed precondition, 64 by the table.
            print(f"tess_lock: could not harden the process: {why}", file=sys.stderr)
            tess_re.lock_exit(EXIT_REFUSED)
        if auth:
            preflight_or_exit()
        if dev_unlock_after is not None:
            _dev_banner = f"DEVELOPMENT BUILD: unlocks itself {dev_unlock_after:g} s after locking, WITHOUT a password"
            print(f"tess_lock: {_dev_banner}", file=sys.stderr, flush=True)
        app = App()
        authenticator = Authenticator(app.thread_handle()) if auth else None
        lock = lock_session_or_exit(app, recover=recover, factory=None if authenticator is None else authenticator.make_window)
        if authenticator is not None:
            authenticator.lock = lock
            authenticator.start()
        if dev_unlock_after is None:
            lock.on("locked", lambda: report("locked"))
        else:
            dev_auto_unlock(app, lock, dev_unlock_after)

        def finished(reason: str) -> None:
            if authenticator is not None:
                authenticator.close()
            report(f"finished {reason}")

        lock.on("finished", finished)
        if authenticator is not None:
            try:
                app.on("output_removed", lambda output: authenticator.remove_output(output.name))
            except Exception as why:  # the attempt skips a field of a window that is gone anyway
                print(f"tess_lock: output removal is not watched: {why}", file=sys.stderr)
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


def verify_main() -> int:
    """`--verify`: an ordinary window with the real password field, helper and PAM stack. It
    sends no lock request and unlocks nothing."""
    scrub_environment()
    try:
        harden()
    except OSError as why:
        print(f"tess_lock: could not harden the process: {why}", file=sys.stderr)
        return EXIT_REFUSED
    reason = lockauth.check_install()
    if reason is not None:
        print(f"tess_lock: install check failed: {reason}", file=sys.stderr)
        return EXIT_REFUSED
    try:
        app = App()
        window = tess_re.Window(width=640, height=320, title="tess-lock verify")
        window.root.set(fill=BACKGROUND, align_items="center", justify_content="center")
        title = window.create(
            "text",
            text="Verify: type your password, press Enter. Nothing is locked or unlocked.",
            font_size=22,
            fill=FOREGROUND,
            width="fit-content",
            height="fit-content",
        )
        window.root.add_child(title)
        field, status = add_password_controls(window)
        authenticator = Authenticator(app.thread_handle())
        authenticator.add_screen(window, field, status)
        app.add_window(window)
        authenticator.start()
        app.run()
    except Exception as why:
        print(f"tess_lock: cannot open the verify window: {type(why).__name__}: {why}", file=sys.stderr)
        return EXIT_INTERNAL
    return 0


def main(argv: list[str]) -> int:
    if "--verify" in argv:
        return verify_main()
    # Headless: the lock window is a window, with or without a compositor.
    window = build_window("DP-1")
    if "--auth" in argv:
        add_password_controls(window)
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
    auth = "--auth" in argv
    if auth:
        # Local checks only: before anything is asked of the compositor, so a bad install is its
        # own message.
        scrub_environment()
        reason = lockauth.check_install()
        if reason is not None:
            print(f"tess_lock: install check failed, nothing was locked: {reason}", file=sys.stderr)
            return EXIT_REFUSED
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
    run_locker(recover="--recover" in argv, dev_unlock_after=seconds, auth=auth)
    return EXIT_INTERNAL  # unreachable


if __name__ == "__main__":
    # `main` returns only when no lock was asked for; once it was, only `tess_re.lock_exit` ends
    # the process.
    sys.exit(main(sys.argv[1:]))
