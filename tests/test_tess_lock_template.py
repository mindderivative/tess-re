"""The locker template's authentication (`examples/tess_lock.py --auth`) without a compositor or a helper.

`lockauth.Attempt` is replaced by a recorder, so these tests are about what the template does with
an attempt's life: which fields it arms, what it shows, when it unlocks (once, only on `ok`, only
while the lock is `locked`), how it waits, and what it does when the lock ends. The real helper
plumbing is `tests/test_lockauth.py`; the real keyboard, helper protocol and compositor are the live
scenarios of `tests/test_session_lock_live.py`.
"""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
TEMPLATE = ROOT / "examples" / "tess_lock.py"
TAKEOVER = ROOT / "tools" / "lock_takeover.py"


def load_template():
    spec = importlib.util.spec_from_file_location("tess_lock_template_under_test", TEMPLATE)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Loop:
    """`LoopHandle` for a test: callables queued by timers and attempts, run by `drain`."""

    def __init__(self) -> None:
        self.pending: list = []
        self.guard = threading.Lock()

    def call_soon(self, callback) -> None:
        with self.guard:
            self.pending.append(callback)

    def drain(self) -> None:
        with self.guard:
            calls, self.pending = self.pending, []
        for call in calls:
            call()

    def until(self, condition, timeout: float = 10.0) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.drain()
            if condition():
                return
            time.sleep(0.02)
        raise AssertionError("the condition did not become true")


class FakeLock:
    def __init__(self, state: str = "locked") -> None:
        self.state = state
        self.unlocks = 0

    def unlock(self) -> None:
        self.unlocks += 1
        self.state = "unlocked"


class FakeAttempt:
    made: list[FakeAttempt] = []
    fail_next = False

    def __init__(self, loop, on_outcome, fields, *, timeout=20.0) -> None:
        if FakeAttempt.fail_next:
            FakeAttempt.fail_next = False
            raise OSError("no helper")
        self.on_outcome = on_outcome
        self.fields = list(fields)
        self.submitted_calls = 0
        self.aborted = False
        FakeAttempt.made.append(self)

    def submitted(self) -> None:
        self.submitted_calls += 1

    def abort(self) -> None:
        self.aborted = True


@pytest.fixture
def template(monkeypatch):
    module = load_template()
    FakeAttempt.made = []
    FakeAttempt.fail_next = False
    monkeypatch.setattr(module.lockauth, "Attempt", FakeAttempt)
    return module


def screen(template, name="DP-1"):
    window = template.build_window(name)
    field, status = template.add_password_controls(window)
    return window, field, status


def disabled(field) -> bool:
    return field.get("disabled") is True


def make(template, lock=None):
    loop = Loop()
    auth = template.Authenticator(loop, lock)
    return loop, auth


def add(template, auth, name):
    window, field, status = screen(template, name)
    auth.add_screen(window, field, status)
    return field, status


def test_nothing_is_started_before_start_and_the_first_screen_arms_a_helper(template):
    loop, auth = make(template, FakeLock())
    field, status = add(template, auth, "DP-1")
    assert FakeAttempt.made == []
    assert disabled(field), "a field is disabled until an attempt is armed"
    auth.start()
    (attempt,) = FakeAttempt.made
    assert attempt.fields == [field]
    assert not disabled(field)
    assert status.get("text") == "Enter your password"


def test_a_second_output_re_arms_so_that_both_fields_are_in_one_attempt(template):
    loop, auth = make(template, FakeLock())
    auth.start()
    first, _ = add(template, auth, "DP-1")
    second, _ = add(template, auth, "HDMI-A-1")
    assert len(FakeAttempt.made) == 2
    assert FakeAttempt.made[0].aborted and not FakeAttempt.made[1].aborted
    assert FakeAttempt.made[1].fields == [first, second]


def test_a_submit_disables_every_field_and_starts_the_clock_once(template):
    loop, auth = make(template, FakeLock())
    auth.start()
    first, status_a = add(template, auth, "DP-1")
    second, status_b = add(template, auth, "HDMI-A-1")
    attempt = FakeAttempt.made[-1]
    auth._submitted()
    auth._submitted()  # a second submit while checking is ignored
    assert attempt.submitted_calls == 1
    assert disabled(first) and disabled(second)
    assert status_a.get("text") == status_b.get("text") == "Checking..."


def test_ok_unlocks_once_and_says_by_what(template, capsys):
    lock = FakeLock()
    loop, auth = make(template, lock)
    auth.start()
    add(template, auth, "DP-1")
    attempt = FakeAttempt.made[-1]
    auth._submitted()
    attempt.on_outcome("ok", "authenticated")
    assert lock.unlocks == 1
    assert "unlocked by=auth" in capsys.readouterr().out
    attempt.on_outcome("ok", "authenticated")  # a repeated report changes nothing
    assert lock.unlocks == 1


def test_ok_does_not_unlock_a_lock_that_is_not_locked(template, capsys):
    lock = FakeLock(state="unlocking")
    loop, auth = make(template, lock)
    auth.start()
    add(template, auth, "DP-1")
    auth._submitted()
    FakeAttempt.made[-1].on_outcome("ok", "authenticated")
    assert lock.unlocks == 0
    assert "unlock_refused state=unlocking" in capsys.readouterr().out
    assert auth.phase == "waiting"


def test_a_refusal_waits_shows_the_time_and_then_arms_a_fresh_helper(template, capsys):
    lock = FakeLock()
    loop, auth = make(template, lock)
    auth.start()
    field, status = add(template, auth, "DP-1")
    auth._submitted()
    FakeAttempt.made[-1].on_outcome("denied", "refused")
    assert lock.unlocks == 0
    assert auth.phase == "waiting"
    assert disabled(field)
    assert status.get("text").startswith("Not accepted. Try again in ")
    assert "backoff 1" in capsys.readouterr().out
    loop.until(lambda: len(FakeAttempt.made) == 2)
    assert not disabled(field) and auth.phase == "idle"
    assert status.get("text") == "Enter your password"
    # The second failure waits twice as long.
    auth._submitted()
    FakeAttempt.made[-1].on_outcome("denied", "refused")
    assert "backoff 2" in capsys.readouterr().out


def test_repeated_helper_failures_say_authentication_is_unavailable(template):
    loop, auth = make(template, FakeLock())
    auth.start()
    _, status = add(template, auth, "DP-1")
    for expected in ("Could not check the password.", "Could not check the password.", "Authentication unavailable."):
        auth._wait_then_arm("unavailable")
        assert status.get("text").startswith(expected), status.get("text")


def test_a_helper_that_cannot_be_started_is_a_wait_not_a_crash(template, capsys):
    FakeAttempt.fail_next = True
    loop, auth = make(template, FakeLock())
    auth.start()
    field, status = add(template, auth, "DP-1")
    assert FakeAttempt.made == []
    assert auth.phase == "waiting" and disabled(field)
    assert "auth_spawn_failed OSError" in capsys.readouterr().out
    loop.until(lambda: len(FakeAttempt.made) == 1)  # the retry after the wait works


def test_a_screen_whose_output_was_unplugged_is_no_longer_armed(template):
    loop, auth = make(template, FakeLock())
    auth.start()
    first, _ = add(template, auth, "DP-1")
    second, _ = add(template, auth, "HDMI-A-1")
    first_screen, second_screen = auth.screens
    first_screen.output = "DP-1"
    second_screen.output = "HDMI-A-1"
    auth.remove_output("DP-1")
    assert auth.screens == [second_screen]
    assert FakeAttempt.made[-1].fields == [second]
    assert FakeAttempt.made[-2].aborted
    auth.remove_output("DP-1")  # again: nothing
    auth.remove_output("HDMI-A-1")
    assert auth.screens == [] and auth.phase == "stopped" and FakeAttempt.made[-1].aborted


def test_closing_aborts_the_helper_and_ignores_a_late_answer(template):
    lock = FakeLock()
    loop, auth = make(template, lock)
    auth.start()
    add(template, auth, "DP-1")
    attempt = FakeAttempt.made[-1]
    auth._submitted()
    auth.close()
    assert attempt.aborted
    attempt.on_outcome("ok", "authenticated")  # the attempt reported just before it was aborted
    assert lock.unlocks == 0


def test_verify_mode_says_ok_and_unlocks_nothing(template, capsys):
    loop, auth = make(template, None)
    auth.start()
    _, status = add(template, auth, "verify")
    auth._submitted()
    FakeAttempt.made[-1].on_outcome("ok", "authenticated")
    out = capsys.readouterr().out
    assert "verified ok" in out and "unlocked" not in out
    assert "Nothing was unlocked" in status.get("text")


def test_the_development_banner_is_on_screen_only_while_the_timer_is_armed(template):
    plain = template.build_window("DP-1")
    template.add_banner(plain)
    assert len(plain.root.children()) == 1  # just the label
    template._dev_banner = "DEVELOPMENT BUILD: unlocks itself 30 s after locking, WITHOUT a password"
    armed = template.build_window("DP-1")
    template.add_banner(armed)
    texts = [child.get("text") for child in armed.root.children()]
    assert any("WITHOUT a password" in text for text in texts), texts


def test_the_template_loses_the_log_variables_from_its_environment(template, monkeypatch):
    monkeypatch.setenv("TESS_RE_KEYLOG", "/tmp/k")
    monkeypatch.setenv("TESS_RE_A11Y_LOG", "/tmp/a")
    template.scrub_environment()
    assert "TESS_RE_KEYLOG" not in os.environ and "TESS_RE_A11Y_LOG" not in os.environ


# -- the template and the takeover tool as programs ---------------------------------------------------


def run(script: Path, *args: str, **env: str):
    clean = {k: v for k, v in os.environ.items() if not k.startswith(("TESS_RE_PRIVATE", "TESS_LOCK_", "WAYLAND", "DISPLAY"))}
    return subprocess.run(
        [sys.executable, str(script), *args], env={**clean, **env}, capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL
    )


def test_auth_without_lock_only_builds_the_window():
    done = run(TEMPLATE, "--auth")
    assert done.returncode == 0, (done.stdout, done.stderr)
    assert "built the lock window headless" in done.stdout


@pytest.mark.skipif(Path("/usr/lib/tess-lock/tess-lock-auth").exists(), reason="the helper is installed here")
def test_a_bad_install_refuses_before_anything_is_locked():
    done = run(TEMPLATE, "--lock", "--auth", TESS_RE_PRIVATE_COMPOSITOR="1")
    assert done.returncode == 64, (done.stdout, done.stderr)
    assert "install check failed, nothing was locked" in done.stderr, done.stderr
    assert "locked" not in done.stdout.split()


@pytest.mark.skipif(Path("/usr/lib/tess-lock/tess-lock-auth").exists(), reason="the helper is installed here")
def test_verify_with_a_bad_install_refuses_and_opens_nothing():
    done = run(TEMPLATE, "--verify")
    assert done.returncode == 64, (done.stdout, done.stderr)
    assert "install check failed" in done.stderr


def test_the_takeover_tool_needs_a_compositor_socket_and_a_confirmation():
    done = run(TAKEOVER, "--yes")
    assert done.returncode == 64 and "WAYLAND_DISPLAY" in done.stderr, (done.stdout, done.stderr)
    # No terminal on stdin and no --yes: it does nothing (it would unlock without a password).
    done = run(TAKEOVER, WAYLAND_DISPLAY="wayland-test", XDG_RUNTIME_DIR="/nonexistent")
    assert done.returncode == 64, (done.stdout, done.stderr)
    assert "no terminal on stdin" in done.stderr
    assert "took the lock over" not in done.stdout
