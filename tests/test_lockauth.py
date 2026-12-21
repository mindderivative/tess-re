"""`tess_re.lockauth`: spawning the helper, its descriptors, and every way an attempt can end.

No real PAM and no real helper: each test writes a small script, points the module constant
`lockauth.HELPER_PATH` at it (a test's own process only; shipped code never assigns it), and plays the
engine's part by writing the frame to the socket the attempt hands to the field.
"""

from __future__ import annotations

import os
import queue
import socket
import sys
import time
from pathlib import Path

import pytest

from tess_re import lockauth

PASSWORD = b"pw-for-the-test"


class Loop:
    """What `LoopHandle` is to an attempt: callables to run on 'the loop thread' (the test's)."""

    def __init__(self) -> None:
        self.calls: queue.Queue = queue.Queue()

    def call_soon(self, callback) -> None:
        self.calls.put(callback)

    def run_one(self, timeout: float = 15.0) -> None:
        self.calls.get(timeout=timeout)()

    def idle(self) -> bool:
        return self.calls.empty()


class Field:
    """A `secret_input` as far as an attempt knows it: `set(submit_sink=fd)`. Like the engine it
    duplicates the descriptor, so the attempt's own copy can be closed."""

    def __init__(self, refuse: bool = False) -> None:
        self.refuse = refuse
        self.sockets: list[socket.socket] = []

    def set(self, **props) -> None:
        if self.refuse:
            raise ValueError("node property `submit_sink` must be the number of an open socket")
        self.sockets.append(socket.socket(fileno=os.dup(props["submit_sink"])))

    def send(self, password: bytes = PASSWORD) -> None:
        """The engine's write on Enter; a helper that already left makes it fail, as it does there."""
        try:
            self.sockets[0].sendall(len(password).to_bytes(4, "little") + password)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def close(self) -> None:
        for sock in self.sockets:
            sock.close()


PRELUDE = """#!{python}
import json, os, signal, sys, time

def read_frame():
    data = b""
    while len(data) < 4:
        chunk = os.read(3, 4 - len(data))
        if not chunk:
            sys.exit(2)
        data += chunk
    want = int.from_bytes(data, "little")
    body = b""
    while len(body) < want:
        chunk = os.read(3, want - len(body))
        if not chunk:
            sys.exit(2)
        body += chunk
    return body

def is_open(fd):
    try:
        os.fstat(fd)
    except OSError:
        return False
    return True

def note(**what):
    with open({notes!r}, "a") as out:
        out.write(json.dumps(what) + chr(10))
"""


@pytest.fixture
def helper(tmp_path, monkeypatch):
    """`make(body)` writes a helper script and points `HELPER_PATH` at it; `notes()` reads what it noted."""
    notes_file = tmp_path / "notes.jsonl"

    def make(body: str) -> Path:
        path = tmp_path / "helper"
        path.write_text(PRELUDE.format(python=sys.executable, notes=str(notes_file)) + body)
        path.chmod(0o755)
        monkeypatch.setattr(lockauth, "HELPER_PATH", str(path))
        return path

    def notes() -> list[dict]:
        import json

        if not notes_file.exists():
            return []
        return [json.loads(line) for line in notes_file.read_text().splitlines()]

    make.notes = notes  # type: ignore[attr-defined]
    return make


def run_attempt(timeout: float = 20.0, password: bytes | None = PASSWORD):
    """An attempt, the engine's frame written to it, and the one outcome it reports."""
    loop = Loop()
    got: list[tuple[str, str]] = []
    field = Field()
    attempt = lockauth.Attempt(loop, lambda outcome, detail: got.append((outcome, detail)), [field], timeout=timeout)
    try:
        if password is not None:
            field.send(password)
            attempt.submitted()
        loop.run_one()
    finally:
        field.close()
    assert loop.idle(), "an attempt reports once"
    assert len(got) == 1
    assert attempt.state == "done"
    return got[0]


OK = 'read_frame(); os.write(4, b"\\xa5"); sys.exit(0)'


def test_the_helpers_byte_and_a_zero_status_is_ok(helper):
    helper(OK)
    assert run_attempt()[0] == "ok"


def test_status_one_with_no_byte_is_denied(helper):
    helper("read_frame(); sys.exit(1)")
    assert run_attempt()[0] == "denied"


@pytest.mark.parametrize(
    "body",
    [
        "read_frame(); sys.exit(2)",  # the helper could not tell
        "read_frame(); sys.exit(0)",  # success status, no byte
        'read_frame(); os.write(4, b"\\xa5"); sys.exit(1)',  # the byte, a refusal status
        'read_frame(); os.write(4, b"\\xa5"); sys.exit(2)',  # the byte, an error status
        'read_frame(); os.write(4, b"\\x5a"); sys.exit(0)',  # another byte
        'read_frame(); os.write(4, b"\\xa5\\xa5"); sys.exit(0)',  # extra bytes
        'read_frame(); os.write(4, b"\\xa5"); os.write(4, b"\\x00"); sys.exit(0)',
        "read_frame(); sys.exit(3)",  # an unknown status
        "read_frame(); os.kill(os.getpid(), signal.SIGKILL)",  # killed
        "sys.exit(2)",  # gone before it read anything: a closed socket
    ],
)
def test_anything_but_the_byte_with_status_zero_or_status_one_alone_is_unavailable(helper, body):
    helper(body)
    outcome, detail = run_attempt()
    assert outcome == "unavailable", detail


def test_a_status_one_helper_that_wrote_a_byte_is_not_denied_either(helper):
    helper('read_frame(); os.write(4, b"\\xa5"); sys.exit(1)')
    assert run_attempt()[0] == "unavailable"


def test_a_helper_that_does_not_answer_in_time_is_killed_and_reaped(helper):
    helper('note(pid=os.getpid()); read_frame(); time.sleep(60)')
    started = time.monotonic()
    outcome, detail = run_attempt(timeout=0.8)
    assert (outcome, detail) == ("unavailable", "timeout")
    assert time.monotonic() - started < 10
    (note,) = helper.notes()
    with pytest.raises(ProcessLookupError):
        os.kill(note["pid"], 0)  # not running and not a zombie: it was waited for


def test_no_clock_runs_while_the_helper_waits_for_the_user(helper):
    helper('note(pid=os.getpid()); read_frame(); os.write(4, b"\\xa5")')
    loop = Loop()
    got: list = []
    field = Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [field], timeout=0.3)
    try:
        time.sleep(1.2)  # four times the timeout, and nobody typed
        assert attempt.state == "armed"
        assert loop.idle() and not got
        field.send()
        attempt.submitted()
        loop.run_one()
    finally:
        field.close()
    assert got[0][0] == "ok"


def test_abort_kills_an_armed_helper_and_reports_nothing(helper):
    helper('note(pid=os.getpid()); read_frame(); sys.exit(0)')
    loop = Loop()
    got: list = []
    field = Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [field])
    try:
        deadline = time.monotonic() + 10
        while not helper.notes() and time.monotonic() < deadline:
            time.sleep(0.05)
        (note,) = helper.notes()
        attempt.abort()
        with pytest.raises(ProcessLookupError):
            os.kill(note["pid"], 0)
        assert attempt.state == "done"
        attempt.abort()  # again: nothing
        time.sleep(0.2)
        assert loop.idle() and not got
    finally:
        field.close()


def test_abort_while_the_helper_is_answering_reports_nothing(helper):
    helper('note(pid=os.getpid()); read_frame(); time.sleep(60)')
    loop = Loop()
    got: list = []
    field = Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [field])
    try:
        field.send()
        attempt.submitted()
        deadline = time.monotonic() + 10
        while not helper.notes() and time.monotonic() < deadline:
            time.sleep(0.05)
        (note,) = helper.notes()
        attempt.abort()
        with pytest.raises(ProcessLookupError):
            os.kill(note["pid"], 0)
        time.sleep(0.3)
        assert loop.idle() and not got
    finally:
        field.close()


def test_an_attempt_is_single_shot(helper):
    helper(OK)
    loop = Loop()
    got: list = []
    field = Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [field])
    try:
        field.send()
        attempt.submitted()
        attempt.submitted()  # a second `submit` event changes nothing
        loop.run_one()
        attempt.abort()  # nor does an abort after the outcome
        attempt.submitted()
        time.sleep(0.3)
        assert loop.idle()
    finally:
        field.close()
    assert [outcome for outcome, _ in got] == ["ok"]


def test_the_helper_gets_exactly_sockets_three_and_pipe_four_and_nothing_else(helper):
    helper(
        'fds = [fd for fd in range(64) if is_open(fd)]\n'
        'note(fds=fds, stdin=os.readlink("/proc/self/fd/0"), stdout=os.readlink("/proc/self/fd/1"),\n'
        '     stderr=os.readlink("/proc/self/fd/2"), env=sorted(os.environ), argv=sys.argv, frame=read_frame().hex())\n'
        'os.write(4, b"\\xa5"); sys.exit(0)'
    )
    assert run_attempt()[0] == "ok"
    (note,) = helper.notes()
    assert note["fds"] == [0, 1, 2, 3, 4]
    assert note["stdin"] == note["stdout"] == note["stderr"] == "/dev/null"
    assert set(note["env"]) <= {"LC_CTYPE"}  # empty, bar the interpreter's own locale coercion
    assert len(note["argv"]) == 1  # the path alone: no argument
    assert bytes.fromhex(note["frame"]) == PASSWORD


def test_the_locker_keeps_no_copy_of_the_helpers_ends(helper):
    helper(OK)

    def open_fds() -> int:
        return len(os.listdir("/proc/self/fd"))

    baseline = open_fds()
    loop = Loop()
    field = Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: None, [field])
    # While armed the locker holds its read end, the wake pipe's two ends and the pidfd, and the
    # field holds the engine's duplicate: that is all.
    assert open_fds() - baseline == 4 + 1
    field.send()
    attempt.submitted()
    loop.run_one()
    field.close()
    deadline = time.monotonic() + 5
    while open_fds() != baseline and time.monotonic() < deadline:
        time.sleep(0.05)
    assert open_fds() == baseline


def test_a_failed_attempt_leaks_nothing_and_leaves_no_helper(helper, monkeypatch, tmp_path):
    def open_fds() -> int:
        return len(os.listdir("/proc/self/fd"))

    baseline = open_fds()
    monkeypatch.setattr(lockauth, "HELPER_PATH", str(tmp_path / "does-not-exist"))
    with pytest.raises(OSError):
        lockauth.Attempt(Loop(), lambda *outcome: None, [Field()])
    monkeypatch.setattr(lockauth, "HELPER_PATH", "tess-lock-auth")
    with pytest.raises(OSError, match="absolute"):
        lockauth.Attempt(Loop(), lambda *outcome: None, [Field()])
    assert open_fds() == baseline


def test_a_field_that_refuses_the_socket_kills_the_helper_and_raises(helper):
    helper('note(pid=os.getpid()); read_frame(); sys.exit(0)')
    with pytest.raises(ValueError):
        lockauth.Attempt(Loop(), lambda *outcome: None, [Field(refuse=True)])
    time.sleep(0.5)
    notes = helper.notes()
    # The helper may be killed before it wrote its note; if it did, it is gone now.
    for note in notes:
        with pytest.raises(ProcessLookupError):
            os.kill(note["pid"], 0)


def test_two_fields_share_one_helper_and_the_first_to_submit_wins(helper):
    helper('note(frame=read_frame().hex()); os.write(4, b"\\xa5"); sys.exit(0)')
    loop = Loop()
    got: list = []
    first, second = Field(), Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [first, second])
    try:
        second.send(b"typed-on-the-second-output")
        attempt.submitted()
        loop.run_one()
    finally:
        first.close()
        second.close()
    assert got[0][0] == "ok"
    (note,) = helper.notes()
    assert bytes.fromhex(note["frame"]) == b"typed-on-the-second-output"


def test_an_outcome_queued_before_abort_is_not_delivered_after_it(helper):
    helper(OK)
    loop = Loop()
    got: list = []
    field = Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [field])
    try:
        field.send()
        attempt.submitted()
        deadline = time.monotonic() + 10
        while loop.idle() and time.monotonic() < deadline:
            time.sleep(0.02)
        assert not loop.idle(), "the outcome was queued"
        attempt.abort()  # on the loop's thread, before it runs the queued call
        loop.run_one()
    finally:
        field.close()
    assert got == []


def test_a_field_that_refuses_the_socket_is_skipped_while_another_takes_it(helper):
    helper('note(frame=read_frame().hex()); os.write(4, b"\\xa5"); sys.exit(0)')
    loop = Loop()
    got: list = []
    gone, live = Field(refuse=True), Field()
    attempt = lockauth.Attempt(loop, lambda *outcome: got.append(outcome), [gone, live])
    try:
        assert attempt.armed == 1
        live.send()
        attempt.submitted()
        loop.run_one()
    finally:
        live.close()
    assert got[0][0] == "ok"


def test_every_field_refusing_the_socket_is_an_error(helper):
    helper(OK)
    with pytest.raises(ValueError):
        lockauth.Attempt(Loop(), lambda *outcome: None, [Field(refuse=True), Field(refuse=True)])


# -- the tally directory (a fake-root predicate: the test hooks `_TRUSTED_UID` and `_CHAIN_ROOT`) --------


@pytest.fixture
def tally(tmp_path, monkeypatch):
    state = tmp_path / "var" / "lib" / "tess-lock"
    directory = state / "faillock"
    directory.mkdir(parents=True, mode=0o755)
    state.chmod(0o755)
    directory.chmod(0o700)
    monkeypatch.setattr(lockauth, "TALLY_DIR", str(directory))
    monkeypatch.setattr(lockauth, "_TRUSTED_UID", os.getuid())
    monkeypatch.setattr(lockauth, "_CHAIN_ROOT", str(tmp_path))
    return state, directory


def test_a_tally_directory_the_helper_can_use_is_accepted(tally):
    assert lockauth._tally_problem() is None


def test_a_tally_directory_that_would_lock_the_owner_out_is_refused(tally, monkeypatch, tmp_path):
    state, directory = tally
    directory.chmod(0o755)
    assert "0700" in (lockauth._tally_problem() or "")
    directory.chmod(0o700)
    state.chmod(0o775)
    assert "writable" in (lockauth._tally_problem() or "")
    state.chmod(0o755)
    monkeypatch.setattr(lockauth, "_owner_uid", lambda: os.getuid() + 1)
    assert "not owned" in (lockauth._tally_problem() or "")
    monkeypatch.undo()
    # a link in place of the directory, and no directory at all
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir(mode=0o700)
    directory.rename(state / "aside")
    directory.symlink_to(elsewhere)
    monkeypatch.setattr(lockauth, "TALLY_DIR", str(directory))
    monkeypatch.setattr(lockauth, "_TRUSTED_UID", os.getuid())
    monkeypatch.setattr(lockauth, "_CHAIN_ROOT", str(tmp_path))
    assert "not a real directory" in (lockauth._tally_problem() or "")
    directory.unlink()
    assert "No such file" in (lockauth._tally_problem() or "")


# -- the install check ---------------------------------------------------------------------------


def test_a_helper_somebody_else_can_replace_is_not_installed(helper, tmp_path):
    helper(OK)  # a script in a temporary directory: not root-owned, and /tmp is writable by others
    reason = lockauth.check_install()
    assert reason is not None
    assert "owned by root" in reason or "writable" in reason, reason


def test_a_writable_directory_above_the_file_is_refused(tmp_path):
    reason = lockauth._unsafe_chain(str(tmp_path / "x"))
    assert reason is not None and ("writable" in reason or "owned by root" in reason), reason


def test_the_install_check_passes_for_root_owned_files_and_a_helper_whose_selftest_passes(monkeypatch):
    if not (Path("/usr/bin/true").exists() and Path("/etc/passwd").exists()):
        pytest.skip("needs /usr/bin/true and /etc/passwd")
    monkeypatch.setattr(lockauth, "HELPER_PATH", "/usr/bin/true")
    monkeypatch.setattr(lockauth, "PAM_FILE", "/etc/passwd")
    monkeypatch.setattr(lockauth, "_tally_problem", lambda: None)  # covered by the tally tests below
    reason = lockauth.check_install()
    if reason is not None and "owned by root" in reason:
        pytest.skip(f"this machine's system files are not root-owned as expected: {reason}")
    assert reason is None, reason


def test_the_install_check_fails_when_the_selftest_fails(monkeypatch):
    if not (Path("/usr/bin/false").exists() and Path("/etc/passwd").exists()):
        pytest.skip("needs /usr/bin/false and /etc/passwd")
    monkeypatch.setattr(lockauth, "HELPER_PATH", "/usr/bin/false")
    monkeypatch.setattr(lockauth, "PAM_FILE", "/etc/passwd")
    monkeypatch.setattr(lockauth, "_tally_problem", lambda: None)  # covered by the tally tests below
    reason = lockauth.check_install()
    if reason is not None and "owned by root" in reason:
        pytest.skip(f"this machine's system files are not root-owned as expected: {reason}")
    assert reason is not None and "self-test failed (status 1)" in reason, reason


def test_a_missing_pam_file_or_helper_is_a_reason_not_an_exception(monkeypatch, tmp_path):
    monkeypatch.setattr(lockauth, "HELPER_PATH", "/usr/bin/true")
    monkeypatch.setattr(lockauth, "PAM_FILE", str(tmp_path / "tess-lock"))
    assert lockauth.check_install() is not None
    monkeypatch.setattr(lockauth, "HELPER_PATH", str(tmp_path / "tess-lock-auth"))
    monkeypatch.setattr(lockauth, "PAM_FILE", "/etc/passwd")
    assert lockauth.check_install() is not None
    monkeypatch.setattr(lockauth, "HELPER_PATH", "relative/helper")
    assert "absolute" in (lockauth.check_install() or "")


# -- the throttle ----------------------------------------------------------------------------------


def test_the_wait_doubles_after_each_failure_up_to_the_ceiling():
    throttle = lockauth.Throttle()
    waits = [throttle.record("denied") for _ in range(8)]
    assert waits == [1, 2, 4, 8, 16, 30, 30, 30]


def test_a_success_resets_the_wait_and_the_counts():
    throttle = lockauth.Throttle()
    for _ in range(4):
        throttle.record("denied")
    assert throttle.record("ok") == 0
    assert throttle.record("denied") == 1
    assert throttle.failures == 1


def test_only_consecutive_helper_failures_say_unavailable():
    throttle = lockauth.Throttle(unavailable_after=3)
    throttle.record("unavailable")
    throttle.record("unavailable")
    assert not throttle.unavailable
    throttle.record("denied")  # the helper worked: a user's mistake
    throttle.record("unavailable")
    throttle.record("unavailable")
    assert not throttle.unavailable
    throttle.record("unavailable")
    assert throttle.unavailable
    throttle.record("ok")
    assert not throttle.unavailable
