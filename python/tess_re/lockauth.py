"""Checking a password for a session locker without Python ever holding it.

A locker has the user type into a `secret_input` (the engine edits the password and writes it, on
Enter, to a socket it was given) and asks a small helper, `tess-lock-auth`, whether it is the
user's password. This module spawns the helper, waits for its answer off the event loop's thread
and reports one outcome per attempt. It reads no password: the engine writes it to the helper.

    attempt = lockauth.Attempt(loop, on_outcome, [field])   # spawns a helper, arms the field
    field.on("submit", lambda e: attempt.submitted(e.length))
    # ... later, on the loop thread: on_outcome("ok" | "denied" | "unavailable", detail)

The trust rules (`docs/guide/session-lock.md`, "The authentication helper"):

* **One helper, one path.** The helper is `HELPER_PATH`, an absolute install-time constant,
  spawned by that path with an empty environment. There is no argument, environment variable or
  file that points somewhere else, because a helper that says "ok" unlocks the screen. A test
  replaces the constant in its own process; shipped code never assigns it.
* **Install check first.** `check_install()` requires the helper, the PAM file and every
  directory above them to be owned by root and not writable by group or others, and runs the
  helper's `--selftest`. A locker calls it **before** it locks and leaves with 64 when it returns
  a reason.
* **Success is a byte and a status.** `ok` needs the helper's one byte `0xA5` and exit status 0.
  Exit status 1 with no byte is `denied` (a wrong password, a refused account). Everything else
  (status 2, a signal, a missing or extra or odd byte, no answer in `RESULT_TIMEOUT` seconds) is
  `unavailable`: never a grant.
* **One attempt per helper.** A helper handles exactly one password; an `Attempt` is single-shot
  and reports once. The next attempt spawns a fresh helper.
"""

from __future__ import annotations

import fcntl
import os
import select
import signal
import socket
import stat
import subprocess
import sys
import threading
import time
from collections.abc import Callable, Sequence
from typing import Literal, Protocol

__all__ = [
    "EXIT_DENIED",
    "EXIT_UNAVAILABLE",
    "HELPER_PATH",
    "PAM_FILE",
    "RESULT_BYTE",
    "RESULT_TIMEOUT",
    "TALLY_DIR",
    "Attempt",
    "Throttle",
    "check_install",
]

#: Where the helper is installed (`packaging/tess-lock/install.sh`): root-owned, mode 0755.
HELPER_PATH = "/usr/lib/tess-lock/tess-lock-auth"

#: The PAM service file the helper starts (`tess-lock`): root-owned, not writable by others.
PAM_FILE = "/etc/pam.d/tess-lock"

#: The failure counter of the PAM file's `pam_faillock` (`dir=`): a real directory owned by the user
#: the locker runs as, mode 0700, below root-owned directories. The helper runs unprivileged, so it
#: must be able to write it; if it cannot, every attempt, the right password included, is unavailable.
TALLY_DIR = "/var/lib/tess-lock/faillock"

#: The one byte the helper writes when, and only when, the user authenticated.
RESULT_BYTE = 0xA5

#: The helper's exit status for "the password or the account was refused".
EXIT_DENIED = 1

#: The helper's exit status for "could not tell" (no PAM, a bad frame, a prompt it cannot answer).
EXIT_UNAVAILABLE = 2

#: Seconds the helper has, from the moment the password was submitted, to answer.
RESULT_TIMEOUT = 20.0

#: The owner the helper, the PAM file and their directories must have. Private: a test whose
#: files belong to an ordinary user sets it to that user's id.
_TRUSTED_UID = 0

#: Where `_unsafe_chain` starts looking: `None` means at `/`. A test sets it to a temporary
#: directory so the directories above it (`/tmp` is writable by everyone) are not judged.
_CHAIN_ROOT: str | None = None

#: How long the install check lets the helper's `--selftest` run.
_SELFTEST_TIMEOUT = 20.0



class _Loop(Protocol):
    """What an attempt needs of the loop: run a callable on the loop's thread (`LoopHandle`)."""

    def call_soon(self, callback: Callable[[], object]) -> None: ...


class _Field(Protocol):
    """What an attempt needs of a `secret_input` node (`Node`)."""

    def set(self, **props: object) -> None: ...


def _owner_uid() -> int:
    """Who must own the tally directory: the user the locker runs as."""
    return os.getuid()


def _unsafe_chain(path: str, *, include_last: bool = True) -> str | None:
    """Why `path`, or a directory above it, may be changed by someone but root: a reason, or
    `None`. Every component is looked at without following the last symlink. With
    `include_last=False` only the directories above `path` are judged."""
    parts = [part for part in path.split("/") if part]
    current = "/"
    chain = [current]
    for part in parts:
        current = os.path.join(current, part)
        chain.append(current)
    if not include_last:
        chain.pop()
    if _CHAIN_ROOT is not None:
        # Entries at or above the root of the look are not judged (a test's temporary directory).
        chain = [e for e in chain if not (e == _CHAIN_ROOT or _CHAIN_ROOT.startswith(e.rstrip("/") + "/"))]
    for entry in chain:
        try:
            info = os.lstat(entry)
        except OSError as why:
            return f"{entry}: {why.strerror}"
        if info.st_uid != _TRUSTED_UID:
            return f"{entry} is not owned by root"
        if not stat.S_ISLNK(info.st_mode) and info.st_mode & 0o022:
            return f"{entry} is writable by its group or by others"
    return None


def _tally_problem() -> str | None:
    """Why the tally directory would make every attempt fail (or stop `pam_faillock` counting): a
    reason, or `None`. It must be a real directory (not a link), owned by the locker's user, mode
    0700, below root-owned directories nobody else can write."""
    reason = _unsafe_chain(TALLY_DIR, include_last=False)
    if reason is not None:
        return reason
    try:
        info = os.lstat(TALLY_DIR)
    except OSError as why:
        return f"{TALLY_DIR}: {why.strerror} (the helper cannot count failures there)"
    if not stat.S_ISDIR(info.st_mode):
        return f"{TALLY_DIR} is not a real directory"
    if info.st_uid != _owner_uid():
        return f"{TALLY_DIR} is not owned by the user the locker runs as (the unprivileged helper cannot write it)"
    if stat.S_IMODE(info.st_mode) != 0o700:
        return f"{TALLY_DIR} must have mode 0700, not {stat.S_IMODE(info.st_mode):04o}"
    return None


def check_install() -> str | None:
    """`None` when the helper and the PAM file are installed as the guide says, else the reason
    (a locker leaves with 64 without locking). Never raises.

    The helper and the PAM file must be regular, root-owned, not writable by group or others, with
    every directory above them root-owned and not writable by group or others (on the real path
    as well, if a link is in the way); the tally directory `TALLY_DIR` must be a real directory
    owned by this user with mode 0700 (the self-test does not exercise `pam_faillock`, so a broken
    one would make every password "unavailable"); then the helper's `--selftest` must pass ("configuration
    present and loadable": the PAM file parses, its modules load, the account is usable; it never
    authenticates). It runs here, after the process was hardened, so it sees what a real attempt
    will see."""
    try:
        for path in (HELPER_PATH, PAM_FILE):
            if not os.path.isabs(path):
                return f"{path} is not an absolute path"
            for candidate in {path, os.path.realpath(path)}:
                reason = _unsafe_chain(candidate)
                if reason is not None:
                    return reason
            info = os.stat(path)
            if not stat.S_ISREG(info.st_mode):
                return f"{path} is not a regular file"
        if not os.access(HELPER_PATH, os.X_OK):
            return f"{HELPER_PATH} is not executable by this user"
        reason = _tally_problem()
        if reason is not None:
            return reason
        done = subprocess.run(
            [HELPER_PATH, "--selftest"],
            env={},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            timeout=_SELFTEST_TIMEOUT,
            check=False,
            close_fds=True,
        )
        if done.returncode != 0:
            tail = done.stderr.decode("utf-8", "replace").strip()[-300:]
            return f"the helper's self-test failed (status {done.returncode}): {tail}"
        return None
    except subprocess.TimeoutExpired:
        return "the helper's self-test did not finish"
    except (OSError, ValueError) as why:
        return f"cannot check the install: {why}"


def _above(fd: int, floor: int = 10) -> int:
    """A copy of `fd` numbered `floor` or more (close-on-exec), so it cannot be 3 or 4."""
    return fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, floor)


def _spawn(password_end: int, result_end: int) -> int:
    """Starts the helper with the socket at descriptor 3, the pipe at 4 and `/dev/null` on 0-2,
    by absolute path with an empty environment, in a session of its own. Returns its pid."""
    path = HELPER_PATH
    if not os.path.isabs(path):
        raise OSError(f"the helper path is not absolute: {path!r}")
    actions = [
        (os.POSIX_SPAWN_OPEN, 0, os.devnull, os.O_RDONLY, 0),
        (os.POSIX_SPAWN_OPEN, 1, os.devnull, os.O_WRONLY, 0),
        (os.POSIX_SPAWN_OPEN, 2, os.devnull, os.O_WRONLY, 0),
        (os.POSIX_SPAWN_DUP2, password_end, 3),
        (os.POSIX_SPAWN_DUP2, result_end, 4),
    ]
    if sys.version_info >= (3, 13):
        return os.posix_spawn(path, [path], {}, file_actions=actions, setsid=True)
    # Before 3.13 `posix_spawn` cannot start a session; the helper starts its own.
    return os.posix_spawn(path, [path], {}, file_actions=actions)


class Attempt:
    """One helper process, from armed to its outcome. Single-shot.

    Lifecycle: **armed** (the helper is running and blocked on its password socket, no timer: a
    user may take as long as they like to type) -> **submitted** (the engine wrote the password;
    `submitted()` was called; `RESULT_TIMEOUT` seconds start) -> **done** (one outcome, delivered
    once on the loop's thread). Construction spawns the helper and arms every field in `fields`:
    the first to submit wins and the helper sees one frame. The attempt closes its own copies of
    the helper's ends, so a failed submit (the engine closes its end) shows the helper EOF.

    `on_outcome(outcome, detail)` runs on the loop's thread (through `loop.call_soon`), at most
    once, and not after `abort()` has run on that thread: the queued call checks the abort flag.
    `detail` says why, without any password (`"exit 2"`, `"timeout"`). A field that refuses the
    socket (its window is gone) is skipped; `armed` says how many took it. Raises `OSError`
    (nothing left running) if the helper cannot be started, and the field's error if there were
    fields and **none** took the socket.
    """

    def __init__(
        self,
        loop: _Loop,
        on_outcome: Callable[[Literal["ok", "denied", "unavailable"], str], object],
        fields: Sequence[_Field],
        *,
        timeout: float = RESULT_TIMEOUT,
    ) -> None:
        self._loop = loop
        self._on_outcome = on_outcome
        self._timeout = timeout
        self._lock = threading.Lock()
        self._state: Literal["armed", "submitted", "done"] = "armed"
        self._delivered = False
        self._aborted = False
        self.armed = 0
        self._thread: threading.Thread | None = None
        self._submitted_at = 0.0
        mine, theirs = socket.socketpair()
        result_read, result_write = os.pipe()
        wake_read, wake_write = os.pipe()
        self._result_read = result_read
        self._wake_read = wake_read
        self._wake_write = wake_write
        self._pid = 0
        self._pidfd = -1
        password_end = result_end = -1
        try:
            password_end = _above(theirs.fileno())
            result_end = _above(result_write)
            self._pid = _spawn(password_end, result_end)
        except BaseException:
            mine.close()
            for fd in (result_read, wake_read, wake_write):
                os.close(fd)
            raise
        finally:
            # The helper has its own copies now (or none): the locker keeps neither of its ends.
            for fd in (password_end, result_end):
                if fd >= 0:
                    os.close(fd)
            theirs.close()
            os.close(result_write)
        os.set_blocking(result_read, False)
        try:
            self._pidfd = os.pidfd_open(self._pid)
            refused: Exception | None = None
            for field in fields:
                try:
                    field.set(submit_sink=mine.fileno())
                except Exception as why:  # a window that is gone: the others can still take it
                    refused = why
                else:
                    self.armed += 1
            if refused is not None and self.armed == 0:
                raise refused
        except BaseException:
            self._abort_unstarted()
            raise
        finally:
            # The engine duplicated the socket for each field: these are the only copies left.
            mine.close()

    @property
    def state(self) -> Literal["armed", "submitted", "done"]:
        return self._state

    def submitted(self) -> None:
        """The engine submitted a password: starts the answer's clock. Call it from the field's
        `submit` handler (on the loop thread). Later calls do nothing."""
        with self._lock:
            if self._state != "armed":
                return
            self._state = "submitted"
            self._submitted_at = time.monotonic()
            self._thread = threading.Thread(target=self._wait, name="lockauth-wait", daemon=True)
            self._thread.start()

    def abort(self) -> None:
        """Ends the helper without an outcome: the locker is going away, or the attempt is moot.
        Kills the saved pid by its pidfd, then waits for it."""
        with self._lock:
            self._aborted = True
            if self._state == "done":
                return
            was = self._state
            self._state = "done"
            self._delivered = True
            if was == "submitted":
                os.write(self._wake_write, b"x")  # the waiter kills, reaps and closes
        if was == "submitted":
            if self._thread is not None and self._thread is not threading.current_thread():
                self._thread.join(timeout=5.0)
            return
        self._kill_and_reap()
        self._close_all()

    def _abort_unstarted(self) -> None:
        """The attempt failed while it was being made: nothing is armed, nothing reports."""
        self._state = "done"
        self._delivered = True
        self._kill_and_reap()
        self._close_all()

    # -- the waiter (a worker thread) ----------------------------------------------------------

    def _wait(self) -> None:
        try:
            outcome, detail = self._answer()
        except BaseException as why:  # a bug here must not leave the user stuck
            outcome, detail = "unavailable", f"internal error {type(why).__name__}"
        with self._lock:
            deliver = not self._delivered
            self._delivered = True
            self._state = "done"
        self._kill_and_reap()
        self._close_all()
        if not deliver:
            return
        try:
            self._loop.call_soon(lambda: self._deliver(outcome, detail))
        except Exception:  # the loop is gone: nobody is left to tell
            pass

    def _deliver(self, outcome: Literal["ok", "denied", "unavailable"], detail: str) -> None:
        """On the loop's thread: reports unless `abort()` ran since the call was queued."""
        if not self._aborted:
            self._on_outcome(outcome, detail)

    def _answer(self) -> tuple[Literal["ok", "denied", "unavailable"], str]:
        deadline = self._submitted_at + self._timeout
        ready, _, _ = select.select([self._pidfd, self._wake_read], [], [], max(0.0, deadline - time.monotonic()))
        if self._wake_read in ready:
            return "unavailable", "aborted"
        if self._pidfd not in ready:
            return "unavailable", "timeout"
        _, status = os.waitpid(self._pid, 0)
        self._pid = 0
        code = os.waitstatus_to_exitcode(status)
        data = b""
        while len(data) <= 2:
            try:
                chunk = os.read(self._result_read, 16)
            except BlockingIOError:
                break
            if not chunk:
                break
            data += chunk
        if data == bytes([RESULT_BYTE]) and code == 0:
            return "ok", "authenticated"
        if data == b"" and code == EXIT_DENIED:
            return "denied", "refused"
        return "unavailable", f"exit {code}, {len(data)} result bytes"

    def _kill_and_reap(self) -> None:
        """SIGKILL the helper by pidfd if it still exists, then wait for it (no zombie)."""
        if self._pid == 0:
            return
        if self._pidfd >= 0:
            try:
                signal.pidfd_send_signal(self._pidfd, signal.SIGKILL)
            except OSError:  # already gone
                pass
        else:  # no pidfd (it could not be opened): the child is ours and unreaped, so its pid is valid
            try:
                os.kill(self._pid, signal.SIGKILL)
            except OSError:
                pass
        try:
            os.waitpid(self._pid, 0)
        except ChildProcessError:
            pass
        self._pid = 0

    def _close_all(self) -> None:
        for name in ("_result_read", "_wake_read", "_wake_write", "_pidfd"):
            fd: int = getattr(self, name)
            if fd >= 0:
                setattr(self, name, -1)
                try:
                    os.close(fd)
                except OSError:
                    pass


class Throttle:
    """How long a locker makes the user wait after a failed attempt, and when it says "unavailable".

    Backoff doubles with each consecutive failure of any kind (`denied` or `unavailable`):
    `first`, `2 * first`, `4 * first`, ... up to `ceiling` seconds (default 1, 2, 4, ... 30).
    A success resets it. After `unavailable_after` consecutive `unavailable` outcomes (the helper
    is missing or broken, not the user's typing) `unavailable` is true, and the locker's text
    says "authentication unavailable" instead of "wrong password". The stack's own failure delay
    and `pam_faillock` come on top of this."""

    def __init__(self, *, first: float = 1.0, ceiling: float = 30.0, unavailable_after: int = 3) -> None:
        self._first = first
        self._ceiling = ceiling
        self._after = unavailable_after
        self.failures = 0
        self.infrastructure_failures = 0

    @property
    def unavailable(self) -> bool:
        return self.infrastructure_failures >= self._after

    def record(self, outcome: Literal["ok", "denied", "unavailable"]) -> float:
        """Counts `outcome`; returns the seconds before the next attempt may start (0 after `ok`)."""
        if outcome == "ok":
            self.failures = 0
            self.infrastructure_failures = 0
            return 0.0
        self.failures += 1
        self.infrastructure_failures = self.infrastructure_failures + 1 if outcome == "unavailable" else 0
        return min(self._ceiling, self._first * float(2 ** (self.failures - 1)))
