"""The session lock on a private sway: `ext_session_lock_v1` end to end (the Rust probe, and the Python locker).

A lock blocks every other client of the compositor it is held on, so each scenario runs in a sway of
its own: the test starts `tools/sway_live.sh` as a child (a fresh headless sway, its own runtime
directory) and, inside it, runs this file as a script (`--scenario NAME`). The scenario starts the Rust
probe `crates/engine-platform/examples/session_lock_probe.rs` (a locker with no Python: it asks for the
lock, draws a solid color on every output's lock surface through the real wgpu/Vulkan present path and
unlocks on a stdin command), watches the screen with `grim`, and signals only the pid it started.

Scenarios (each a fresh sway):

  lock_and_unlock          LOCKED arrives, the lock surface shows the probe's color, `unlock` confirms
                           (`UNLOCK Confirmed`), the process exits 0 and the desktop is back.
  sigkill_stays_locked     SIGKILL of the locker leaves the output locked (not the probe's color, not the
                           desktop); a second locker may then take the abandoned lock over (recorded).
  sigterm_stays_locked     SIGTERM: the same.
  stop_while_locked        the loop ends while locked (`stop`): exit status 70, the output stays locked.
  trace_rules              the protocol trace (`WAYLAND_DEBUG=1`): no `attach(nil` on the lock surface,
                           no commit before the first `ack_configure`, the viewport destination equals
                           the acked size at every commit, one `unlock_and_destroy` and no other end of
                           the lock object.
  resize_while_locked      the output is resized twice, back to back, while locked: every configure is
                           acked, and the same rules hold on the trace.

The `py_` scenarios run the Python locker, `tests/tess_lock_test_locker.py` (the template
`examples/tess_lock.py` plus stdin commands; it refuses to run without `TESS_LOCK_ALLOW_TEST_UNLOCK=1`), through the
installed `tess_re`, so they need the wheel and not the probe:

  py_lock_and_unlock       `locked` is reported on stdout, the lock surface shows the locker's color, `unlock`
                           through the Python API confirms, the status is 0, the desktop is back, and the
                           protocol trace keeps every rule of the lock (no `attach(nil`, one unlock request).
  py_sigkill_stays_locked  SIGKILL leaves the output locked.
  py_sigterm_stays_locked  SIGTERM: the same.
  py_stop_while_locked     `LoopHandle.stop()` while locked: status 70, locked, no unlock.
  py_finalize_stays_locked the interpreter is shut down (`Py_Exit`) from a callback while locked: status 70,
                           still locked, no unlock request on the trace.
  py_callbacks_may_raise   a callback that raises, and one that raises `SystemExit`, do not end the lock;
                           the lock is still unlockable afterwards (status 0).
  py_unlock_off_thread     `unlock()` from a thread other than the loop's raises `LockStateError` and sends
                           nothing; the lock stays unlockable.
  py_second_locker_refused a second locker while the first lives is refused: `finished refused`, status 64.
  py_recovery_retries      the same in recovery mode asks again for about five seconds first.
  py_secret_input          a sentinel password typed on the virtual keyboard into a lock window's `secret_input`
                           reaches the test's socket as exactly `u32 length + bytes` (no key-repeat duplicates),
                           and no handler of the locker saw a character: only named keys, `character`, and
                           lengths. Holding a key repeats through the same path.
  py_secret_dead_keys      the layout `us(intl)` (apostrophe is `dead_acute`, Shift+apostrophe `dead_diaeresis`): dead key
                           then `e` types one `é`, dead_diaeresis then `a` one `ä`, dead_acute then space one `'`, and
                           dead_acute then `x` types nothing at all (libxkbcommon cancels the sequence and the key that
                           broke it is swallowed; the next key is plain). The socket gets exactly the UTF-8 bytes of
                           the composed characters (`u32 length + bytes`), the `input` lengths count characters, not
                           key presses, no handler saw a character, and a dead key left dangling by Enter does not
                           leak into the next password. The compose table is the system's `en_US.UTF-8` one (locale
                           route: `LC_ALL` set for the locker only), or a small file named by `XCOMPOSEFILE` where
                           the image has none (the scenario prints which).
  py_secret_compose_key    the layout `us` with option `compose:ralt` (Right Alt is `Multi_key`): Multi_key ' e types
                           `é`, Multi_key o c `©`, Multi_key s s `ß`, Multi_key q e types only the `e` (`q` broke the
                           sequence); the same assertions.
  py_auth_ok               the template's real `--auth` flow (the test locker with `--auth`: the password field
                           on every output, `Authenticator`, `lockauth.Attempt`) with a TEST helper (a script at the
                           monkeypatched `lockauth.HELPER_PATH`) that records the exact bytes it receives: a sentinel
                           password typed on the virtual keyboard arrives as exactly `u32 length + bytes`, the helper
                           has only descriptors 0-4 (3 a socket, 0-2 `/dev/null`) and an empty environment, the
                           helper's answer unlocks (`unlocked by=auth`, status 0) and the desktop is back. The real
                           helper and the real PAM stack are NOT used by any live test.
  py_auth_denied_and_forged a wrong password keeps the lock and starts a backoff (keys typed during it go nowhere);
                           a helper that writes the byte but exits with a failure status is not a grant; then the
                           right password unlocks.
  py_takeover              the locker is killed with SIGKILL; `tools/lock_takeover.py --yes` (public API only) takes
                           the abandoned lock over, unlocks, exits 0, and the desktop is back.

KWin has no `ext_session_lock_v1`: sway only. The probe must be built first
(`cargo build -p engine-platform --example session_lock_probe`; `TESS_RE_LOCK_PROBE` names another).
"""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import warnings
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCENARIOS = [
    "lock_and_unlock",
    "sigkill_stays_locked",
    "sigterm_stays_locked",
    "stop_while_locked",
    "trace_rules",
    "resize_while_locked",
    "py_lock_and_unlock",
    "py_sigkill_stays_locked",
    "py_sigterm_stays_locked",
    "py_stop_while_locked",
    "py_finalize_stays_locked",
    "py_callbacks_may_raise",
    "py_unlock_off_thread",
    "py_second_locker_refused",
    "py_recovery_retries",
    "py_template_dev_unlock",
    "py_secret_input",
    "py_secret_dead_keys",
    "py_secret_compose_key",
    "py_auth_ok",
    "py_auth_denied_and_forged",
    "py_takeover",
]
LOCKER = ROOT / "tests" / "tess_lock_test_locker.py"
COLOR = (0x1A, 0x73, 0xE8)

# -- the protocol trace (WAYLAND_DEBUG=1: requests are the lines with ` -> `) -------------------------

GET_LOCK_SURFACE = re.compile(
    r"ext_session_lock_v1[#@]\d+\.get_lock_surface\(new id ext_session_lock_surface_v1[#@](\d+), "
    r"wl_surface[#@](\d+), wl_output[#@]\d+\)"
)
GET_VIEWPORT = re.compile(r"wp_viewporter[#@]\d+\.get_viewport\(new id wp_viewport[#@](\d+), wl_surface[#@](\d+)\)")
UNLOCK_AND_DESTROY = re.compile(r" -> ext_session_lock_v1[#@]\d+\.unlock_and_destroy\(\)")
LOCK_DESTROY = re.compile(r" -> ext_session_lock_v1[#@]\d+\.destroy\(\)")


def analyze_lock_trace(text: str) -> dict:
    """The rules a lock surface's requests must keep, checked on a client trace.

    Per lock surface: no commit before the first ack, no commit without a buffer (`attach(nil`), and at
    every commit the viewport destination equals the size of the last acked configure.
    """
    surfaces: dict[str, dict] = {}  # lock surface id -> state
    by_wl_surface: dict[str, str] = {}
    by_viewport: dict[str, str] = {}
    viewports: dict[str, int] = {}  # wl_surface id -> how many viewports were made on it
    violations: list[str] = []
    result = {"unlock_requests": 0, "lock_destroy_requests": 0, "commits": 0, "acks": 0, "null_attaches": 0}
    for number, line in enumerate(text.splitlines(), 1):
        request = " -> " in line
        if request and (m := GET_LOCK_SURFACE.search(line)):
            lock_surface, wl_surface = m.group(1), m.group(2)
            surfaces[lock_surface] = {"wl": wl_surface, "configures": {}, "acked": None, "dest": None}
            by_wl_surface[wl_surface] = lock_surface
            continue
        if request and (m := GET_VIEWPORT.search(line)):
            viewport, wl_surface = m.group(1), m.group(2)
            viewports[wl_surface] = viewports.get(wl_surface, 0) + 1
            by_viewport[viewport] = wl_surface
            continue
        if request and UNLOCK_AND_DESTROY.search(line):
            result["unlock_requests"] += 1
            continue
        if request and LOCK_DESTROY.search(line):
            result["lock_destroy_requests"] += 1
            continue
        if not request:
            if m := re.search(r"ext_session_lock_surface_v1[#@](\d+)\.configure\((\d+), (\d+), (\d+)\)", line):
                state = surfaces.get(m.group(1))
                if state is not None:
                    state["configures"][m.group(2)] = (int(m.group(3)), int(m.group(4)))
            continue
        if m := re.search(r"ext_session_lock_surface_v1[#@](\d+)\.ack_configure\((\d+)\)", line):
            state = surfaces.get(m.group(1))
            if state is not None:
                result["acks"] += 1
                size = state["configures"].get(m.group(2))
                if size is None:
                    violations.append(f"line {number}: ack of a serial that was never sent: {m.group(2)}")
                state["acked"] = size
            continue
        if m := re.search(r"wp_viewport[#@](\d+)\.set_destination\((-?\d+), (-?\d+)\)", line):
            wl_surface = by_viewport.get(m.group(1))
            state = surfaces.get(by_wl_surface.get(wl_surface or "", ""))
            if state is not None:
                state["dest"] = (int(m.group(2)), int(m.group(3)))
            continue
        if m := re.search(r"wl_surface[#@](\d+)\.attach\(nil", line):
            if m.group(1) in by_wl_surface:
                result["null_attaches"] += 1
                violations.append(f"line {number}: a null attach on a lock surface")
            continue
        if m := re.search(r"wl_surface[#@](\d+)\.commit\(\)", line):
            state = surfaces.get(by_wl_surface.get(m.group(1), ""))
            if state is None:
                continue
            result["commits"] += 1
            if state["acked"] is None:
                violations.append(f"line {number}: a commit before the first ack_configure")
            elif state["dest"] != state["acked"]:
                violations.append(
                    f"line {number}: a commit with viewport destination {state['dest']} "
                    f"while the acked size is {state['acked']}"
                )
    for wl_surface, count in viewports.items():
        if wl_surface in by_wl_surface and count != 1:
            violations.append(f"{count} viewports on lock surface wl_surface@{wl_surface}")
    result["lock_surfaces"] = len(surfaces)
    result["violations"] = violations
    return result


GOOD_TRACE = """\
[1.0]  -> ext_session_lock_v1@10.get_lock_surface(new id ext_session_lock_surface_v1@11, wl_surface@12, wl_output@5)
[1.0]  -> wp_viewporter@8.get_viewport(new id wp_viewport@15, wl_surface@12)
[1.1] ext_session_lock_surface_v1@11.configure(7, 1280, 720)
[1.2]  -> ext_session_lock_surface_v1@11.ack_configure(7)
[1.2]  -> wp_viewport@15.set_destination(1280, 720)
[1.3]  -> wl_surface@12.attach(wl_buffer@20, 0, 0)
[1.3]  -> wl_surface@12.commit()
[2.0] ext_session_lock_surface_v1@11.configure(8, 800, 600)
[2.0]  -> wl_surface@12.commit()
[2.1]  -> ext_session_lock_surface_v1@11.ack_configure(8)
[2.1]  -> wp_viewport@15.set_destination(800, 600)
[2.2]  -> wl_surface@12.attach(wl_buffer@21, 0, 0)
[2.2]  -> wl_surface@12.commit()
[3.0]  -> ext_session_lock_v1@10.unlock_and_destroy()
"""


def test_the_trace_analysis_accepts_the_valid_order():
    got = analyze_lock_trace(GOOD_TRACE)
    assert got["violations"] == []
    assert (got["commits"], got["acks"], got["unlock_requests"], got["lock_destroy_requests"]) == (3, 2, 1, 0)


def test_the_trace_analysis_reads_libwayland_1_24_lines():
    """libwayland 1.24 writes `{queue}  -> name#id.request(...)`: `#` for `@`, a queue name after the time."""
    lines = []
    for line in GOOD_TRACE.splitlines():
        stamp, rest = line.split("] ", 1)
        lines.append(f"{stamp}] {{Default Queue}} {rest}".replace("@", "#"))
    got = analyze_lock_trace("\n".join(lines) + "\n")
    assert got["violations"] == []
    assert (got["commits"], got["acks"], got["unlock_requests"]) == (3, 2, 1)


@pytest.mark.parametrize(
    ("edit", "needle"),
    [
        (lambda t: t.replace("[1.2]  -> ext_session_lock_surface_v1@11.ack_configure(7)\n", ""), "before the first ack"),
        (lambda t: t.replace("set_destination(1280, 720)", "set_destination(1280, 700)"), "viewport destination"),
        (lambda t: t.replace("attach(wl_buffer@21, 0, 0)", "attach(nil, 0, 0)"), "null attach"),
        (lambda t: t + "[3.1]  -> wp_viewporter@8.get_viewport(new id wp_viewport@16, wl_surface@12)\n", "2 viewports"),
    ],
)
def test_the_trace_analysis_catches_each_violation(edit, needle):
    got = analyze_lock_trace(edit(GOOD_TRACE))
    assert any(needle in v for v in got["violations"]), got["violations"]


def test_the_trace_analysis_counts_a_plain_destroy_of_the_lock_object():
    got = analyze_lock_trace(GOOD_TRACE + "[3.5]  -> ext_session_lock_v1@10.destroy()\n")
    assert got["lock_destroy_requests"] == 1


# -- scenarios, run inside the private sway --------------------------------------------------------------


class Probe:
    """The Rust probe as a child: a line reader on its stdout, commands on its stdin."""

    def __init__(
        self,
        path: str,
        trace: Path | None = None,
        color: str = "1a73e8",
        argv: list[str] | None = None,
        pass_fds: tuple[int, ...] = (),
        extra_env: dict[str, str] | None = None,
    ) -> None:
        env = dict(os.environ, PROBE_COLOR=color, TESS_LOCK_COLOR=color, TESS_LOCK_ALLOW_TEST_UNLOCK="1")
        env.update(extra_env or {})
        self.stderr_path = trace or Path(tempfile.mkstemp(prefix="probe-stderr-")[1])
        if trace is not None:
            env["WAYLAND_DEBUG"] = "1"
        self.stderr_file = open(self.stderr_path, "wb")
        self.process = subprocess.Popen(
            argv if argv is not None else [path],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.stderr_file,
            env=env,
            text=True,
            bufsize=1,
            pass_fds=pass_fds,
        )
        self.lines: list[str] = []
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        assert self.process.stdout is not None
        for line in self.process.stdout:
            self.lines.append(line.rstrip("\n"))

    def wait_for(self, prefix: str, timeout: float = 30.0) -> str:
        deadline = time.monotonic() + timeout
        seen = 0
        while time.monotonic() < deadline:
            while seen < len(self.lines):
                if self.lines[seen].startswith(prefix):
                    return self.lines[seen]
                seen += 1
            if self.process.poll() is not None and seen >= len(self.lines):
                break
            time.sleep(0.05)
        raise AssertionError(f"no {prefix!r} from the probe in {timeout} s; it said {self.lines}; {self.tail()}")

    def tail(self) -> str:
        try:
            data = Path(self.stderr_path).read_bytes()[-1500:].decode(errors="replace")
        except OSError:
            data = ""
        return f"stderr tail: {data!r}"

    def send(self, command: str) -> None:
        assert self.process.stdin is not None
        self.process.stdin.write(command + "\n")
        self.process.stdin.flush()

    def wait_exit(self, timeout: float = 15.0) -> int:
        try:
            return self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired as error:
            raise AssertionError(f"the probe did not exit in {timeout} s; it said {self.lines}") from error

    def finish(self) -> None:
        if self.process.poll() is None:
            self.process.kill()  # the pid this test started
            self.process.wait()
        self.stderr_file.close()


def close(a: tuple[int, int, int], b: tuple[int, int, int], tolerance: int = 4) -> bool:
    return all(abs(x - y) <= tolerance for x, y in zip(a, b))


def center() -> tuple[int, int, int]:
    import live_compositor

    x, y, width, height = live_compositor.output_rect()
    return live_compositor.pixel(x + width // 2, y + height // 2)


def locked_and_drawn(probe: Probe) -> tuple[int, int, int]:
    """The probe holds the lock and its first frame is on the screen; the desktop color seen before."""
    probe.wait_for("REQUESTED")
    probe.wait_for("LOCKED")
    probe.wait_for("PRESENTED")
    time.sleep(1.0)  # sway composites the frame
    return center()


def assert_still_locked(before: tuple[int, int, int], where: str) -> None:
    time.sleep(1.0)
    shown = center()
    assert not close(shown, COLOR), f"{where}: the probe's color is still on screen: {shown}"
    assert not close(shown, before, 2), f"{where}: the desktop is back ({shown}): the session is unlocked"


def scenario_lock_and_unlock(path: str, work: Path) -> None:
    before = center()
    probe = Probe(path)
    try:
        shown = locked_and_drawn(probe)
        assert close(shown, COLOR), f"the lock surface is not the probe's color: {shown}"
        probe.send("unlock")
        probe.wait_for("UNLOCK Confirmed")
        probe.wait_for("UNLOCKED")
        assert probe.wait_exit() == 0, f"the status after a confirmed unlock is not 0; {probe.lines}"
        time.sleep(1.0)
        assert close(center(), before, 2), f"the desktop did not come back: {center()} vs {before}"
    finally:
        probe.finish()


def takeover(path: str, before: tuple[int, int, int]) -> None:
    """A second locker after the first died. Sway lets a new client take over an abandoned lock (same user,
    documented in the design); a compositor that refuses answers `finished`. Recorded, not asserted."""
    second = Probe(path, color="e8731a")
    try:
        try:
            second.wait_for("LOCKED", timeout=15)
        except AssertionError:
            warnings.warn(f"SESSION_LOCK takeover: the second locker was not locked: {second.lines}", stacklevel=1)
            print(f"SESSION_LOCK takeover refused: {second.lines}")
            return
        print("SESSION_LOCK takeover: the second locker holds the abandoned lock")
        second.wait_for("PRESENTED")
        second.send("unlock")
        second.wait_for("UNLOCK Confirmed")
        assert second.wait_exit() == 0
        time.sleep(1.0)
        assert close(center(), before, 2), "the desktop did not come back after the second locker unlocked"
    finally:
        second.finish()


def scenario_sigkill_stays_locked(path: str, work: Path) -> None:
    before = center()
    probe = Probe(path)
    try:
        locked_and_drawn(probe)
        probe.process.send_signal(signal.SIGKILL)
        assert probe.wait_exit() == -signal.SIGKILL
        assert_still_locked(before, "after SIGKILL")
        takeover(path, before)
    finally:
        probe.finish()


def scenario_sigterm_stays_locked(path: str, work: Path) -> None:
    before = center()
    probe = Probe(path)
    try:
        locked_and_drawn(probe)
        probe.process.send_signal(signal.SIGTERM)
        assert probe.wait_exit() == -signal.SIGTERM
        assert_still_locked(before, "after SIGTERM")
    finally:
        probe.finish()


def scenario_stop_while_locked(path: str, work: Path) -> None:
    before = center()
    probe = Probe(path)
    try:
        locked_and_drawn(probe)
        probe.send("stop")
        code = probe.wait_exit()
        assert code == 70, f"the loop ended while locked: the status must be 70, got {code}; {probe.lines}"
        assert not any(line.startswith("UNLOCK") for line in probe.lines), probe.lines
        assert_still_locked(before, "after the loop ended")
    finally:
        probe.finish()


def check_trace(trace: Path, *, unlocked: bool) -> dict:
    got = analyze_lock_trace(trace.read_text(errors="replace"))
    assert got["lock_surfaces"] >= 1, "the trace has no lock surface"
    assert got["violations"] == [], got["violations"]
    assert got["commits"] >= 1, "no buffer was committed on the lock surface"
    assert got["lock_destroy_requests"] == 0, "the lock object was destroyed with a plain destroy"
    assert got["unlock_requests"] == (1 if unlocked else 0), got
    return got


def scenario_trace_rules(path: str, work: Path) -> None:
    trace = work / "trace.txt"
    probe = Probe(path, trace=trace)
    try:
        locked_and_drawn(probe)
        probe.send("unlock")
        probe.wait_for("UNLOCK Confirmed")
        assert probe.wait_exit() == 0
    finally:
        probe.finish()
    got = check_trace(trace, unlocked=True)
    print(f"SESSION_LOCK trace {got}")
    warnings.warn(f"SESSION_LOCK trace {got}", stacklevel=1)


def scenario_resize_while_locked(path: str, work: Path) -> None:
    import live_compositor

    trace = work / "trace.txt"
    probe = Probe(path, trace=trace)
    try:
        locked_and_drawn(probe)
        outputs = json.loads(subprocess.run(["swaymsg", "-t", "get_outputs", "-r"], capture_output=True, check=True).stdout)
        name = outputs[0]["name"]
        # Two resizes back to back: the second configure may arrive before the first one is acked.
        subprocess.run(["swaymsg", f"output {name} resolution 800x600"], capture_output=True, check=True)
        subprocess.run(["swaymsg", f"output {name} resolution 1024x768"], capture_output=True, check=True)
        time.sleep(2.0)
        x, y, width, height = live_compositor.output_rect()
        assert (width, height) == (1024, 768), (width, height)
        shown = live_compositor.pixel(x + width // 2, y + height // 2)
        assert close(shown, COLOR), f"the lock surface does not cover the resized output: {shown}"
        probe.send("unlock")
        probe.wait_for("UNLOCK Confirmed")
        assert probe.wait_exit() == 0
    finally:
        probe.finish()
    got = check_trace(trace, unlocked=True)
    assert got["acks"] >= 2, f"the resizes were not acked: {got}"
    print(f"SESSION_LOCK resize trace {got}")
    warnings.warn(f"SESSION_LOCK resize trace {got}", stacklevel=1)


# -- the Python locker (tests/tess_lock_test_locker.py through the installed tess_re) -------------------


def py_locker(trace: Path | None = None, color: str = "1a73e8", *extra: str) -> Probe:
    return Probe("", trace=trace, color=color, argv=[sys.executable, str(LOCKER), *extra])


def corner() -> tuple[int, int, int]:
    """A pixel near the output's corner: the template centers a label, so the middle is not the color."""
    import live_compositor

    x, y, _width, _height = live_compositor.output_rect()
    return live_compositor.pixel(x + 8, y + 8)


def py_locked_and_drawn(locker: Probe) -> tuple[int, int, int]:
    locker.wait_for("locked", timeout=60)
    time.sleep(1.5)  # sway composites the frame
    return corner()


def py_assert_still_locked(before: tuple[int, int, int], where: str, alive: bool = False) -> None:
    """The session is still locked. With the locker dead (`alive` False) sway shows its own abandoned-lock
    color, never the locker's frame; with the locker alive its own frame is what is on screen."""
    time.sleep(1.0)
    shown = corner()
    if alive:
        assert close(shown, COLOR), f"{where}: the locker's frame is not on screen: {shown}"
    else:
        assert not close(shown, COLOR), f"{where}: the locker's color is still on screen: {shown}"
    assert not close(shown, before, 2), f"{where}: the desktop is back ({shown}): the session is unlocked"


def scenario_py_lock_and_unlock(path: str, work: Path) -> None:
    trace = work / "trace.txt"
    before = corner()
    locker = py_locker(trace)
    try:
        shown = py_locked_and_drawn(locker)
        assert close(shown, COLOR), f"the lock surface is not the locker's color: {shown}"
        locker.send("status")
        locker.wait_for("status locked")
        locker.send("unlock")
        locker.wait_for("unlocked")
        assert locker.wait_exit() == 0, f"the status after a confirmed unlock is not 0; {locker.lines}"
        time.sleep(1.0)
        assert close(corner(), before, 2), f"the desktop did not come back: {corner()} vs {before}"
    finally:
        locker.finish()
    got = check_trace(trace, unlocked=True)
    warnings.warn(f"SESSION_LOCK python trace {got}", stacklevel=1)


def scenario_py_template_dev_unlock(path: str, work: Path) -> None:
    """The shipped template (not the test locker) with the private-compositor variable that
    `tools/sway_live.sh` sets: it locks, then unlocks itself within a few seconds and exits 0."""
    template = ROOT / "examples" / "tess_lock.py"
    assert os.environ.get("TESS_RE_PRIVATE_COMPOSITOR") == "1", "the harness must set the private marker"
    before = corner()
    locker = Probe("", argv=[sys.executable, str(template), "--lock", "--dev-unlock-after", "3"])
    try:
        locker.wait_for("locked", timeout=60)
        locked_at = time.monotonic()
        time.sleep(1.5)
        assert not close(corner(), before, 2), "the session is not locked while the template holds it"
        locker.wait_for("unlocked", timeout=8)
        took = time.monotonic() - locked_at
        assert 2.0 <= took <= 7.0, f"the auto-unlock came {took:.1f} s after locked (asked for 3 s)"
        assert locker.wait_exit() == 0, f"after the auto-unlock the status must be 0; {locker.lines}"
        time.sleep(1.0)
        assert close(corner(), before, 2), f"the desktop did not come back: {corner()} vs {before}"
    finally:
        locker.finish()


def scenario_py_sigkill_stays_locked(path: str, work: Path) -> None:
    before = corner()
    locker = py_locker()
    try:
        py_locked_and_drawn(locker)
        locker.process.send_signal(signal.SIGKILL)
        assert locker.wait_exit() == -signal.SIGKILL
        py_assert_still_locked(before, "after SIGKILL")
    finally:
        locker.finish()


def scenario_py_sigterm_stays_locked(path: str, work: Path) -> None:
    before = corner()
    locker = py_locker()
    try:
        py_locked_and_drawn(locker)
        locker.process.send_signal(signal.SIGTERM)
        assert locker.wait_exit() == -signal.SIGTERM
        py_assert_still_locked(before, "after SIGTERM")
    finally:
        locker.finish()


def scenario_py_stop_while_locked(path: str, work: Path) -> None:
    before = corner()
    locker = py_locker()
    try:
        py_locked_and_drawn(locker)
        locker.send("stop")
        code = locker.wait_exit()
        assert code == 70, f"the loop ended while locked: the status must be 70, got {code}; {locker.lines}"
        assert not any(line.startswith("unlocked") for line in locker.lines), locker.lines
        py_assert_still_locked(before, "after the loop ended")
    finally:
        locker.finish()


def scenario_py_finalize_stays_locked(path: str, work: Path) -> None:
    trace = work / "trace.txt"
    before = corner()
    locker = py_locker(trace)
    try:
        py_locked_and_drawn(locker)
        locker.send("finalize")
        code = locker.wait_exit()
        assert code == 70, f"the interpreter shut down while locked: the status must be 70, got {code}; {locker.lines}"
        assert not any(line.startswith("unlocked") for line in locker.lines), locker.lines
        py_assert_still_locked(before, "after the interpreter shut down")
    finally:
        locker.finish()
    got = check_trace(trace, unlocked=False)
    warnings.warn(f"SESSION_LOCK python finalize trace {got}", stacklevel=1)


def scenario_py_callbacks_may_raise(path: str, work: Path) -> None:
    before = corner()
    locker = py_locker()
    try:
        py_locked_and_drawn(locker)
        locker.send("raise")
        locker.send("exit")
        locker.send("status")
        locker.wait_for("status locked")
        assert locker.process.poll() is None, "a raising callback ended the locker"
        py_assert_still_locked(before, "after callbacks raised", alive=True)
        locker.send("unlock")
        locker.wait_for("unlocked")
        assert locker.wait_exit() == 0, locker.lines
    finally:
        locker.finish()


def scenario_py_unlock_off_thread(path: str, work: Path) -> None:
    before = corner()
    locker = py_locker()
    try:
        py_locked_and_drawn(locker)
        locker.send("thread_unlock")
        assert locker.wait_for("thread_unlock") == "thread_unlock LockStateError", locker.lines
        py_assert_still_locked(before, "after an unlock from another thread", alive=True)
        locker.send("unlock")
        locker.wait_for("unlocked")
        assert locker.wait_exit() == 0, locker.lines
    finally:
        locker.finish()


def scenario_py_second_locker_refused(path: str, work: Path) -> None:
    first = py_locker()
    second = None
    try:
        py_locked_and_drawn(first)
        second = py_locker(None, "e8731a")
        second.wait_for("finished refused", timeout=60)
        assert second.wait_exit() == 64, f"a refused lock leaves with 64; {second.lines}"
        assert first.process.poll() is None, "the first locker ended"
        first.send("unlock")
        first.wait_for("unlocked")
        assert first.wait_exit() == 0
    finally:
        if second is not None:
            second.finish()
        first.finish()


def scenario_py_recovery_retries(path: str, work: Path) -> None:
    first = py_locker()
    second = None
    try:
        py_locked_and_drawn(first)
        second = py_locker(None, "e8731a", "--recover")
        started = time.monotonic()
        second.wait_for("finished refused", timeout=60)
        # Recovery asks again at 0.2, 0.6, 1.4, 3.0 and 5.0 seconds before it reports the refusal; the
        # interpreter's own start-up adds to that, so only the lower bound is asserted.
        waited = time.monotonic() - started
        assert waited >= 3.5, f"recovery mode reported the refusal after {waited:.1f} s: it did not retry"
        assert second.wait_exit() == 64, second.lines
        first.send("unlock")
        first.wait_for("unlocked")
        assert first.wait_exit() == 0
    finally:
        if second is not None:
            second.finish()
        first.finish()


SENTINEL = "S3NTINEL-pw"
#: the keys the locker may report: named keys and the word that stands for any character
NAMED_KEYS = {"character", "shift", "enter", "backspace", "control", "alt", "caps_lock"}


def read_exactly(sock, count: int, timeout: float = 10.0) -> bytes:
    sock.settimeout(timeout)
    data = b""
    while len(data) < count:
        chunk = sock.recv(count - len(data))
        assert chunk, f"the socket closed after {data!r}"
        data += chunk
    return data


def assert_nothing_more(sock, seconds: float = 1.0) -> None:
    sock.settimeout(seconds)
    try:
        extra = sock.recv(4096)
    except TimeoutError:
        return
    raise AssertionError(f"extra bytes on the submit socket: {len(extra)}")


def secret_events(locker: Probe) -> list[dict]:
    events = []
    for line in locker.lines:
        if line.startswith("event "):
            fields = dict(part.split("=", 1) for part in line.split()[2:])
            events.append({"type": line.split()[1], **fields})
    return events


def scenario_py_secret_input(path: str, work: Path) -> None:
    import socket

    import live_compositor

    mine, theirs = socket.socketpair()
    locker = Probe(
        "",
        argv=[sys.executable, str(LOCKER), "--secret"],
        pass_fds=(theirs.fileno(),),
        extra_env={"TESS_LOCK_SECRET_FD": str(theirs.fileno())},
    )
    try:
        py_locked_and_drawn(locker)
        keyboard = live_compositor.SwayInput()
        time.sleep(1.0)  # the lock surface has the keyboard focus
        keyboard.type_text(SENTINEL)
        time.sleep(0.5)
        keyboard.key("Enter")
        frame = read_exactly(mine, 4 + len(SENTINEL))
        assert int.from_bytes(frame[:4], "little") == len(SENTINEL), frame
        assert frame[4:] == SENTINEL.encode(), "the engine did not write exactly the typed password"
        assert_nothing_more(mine)
        locker.wait_for("event submit", timeout=10)
        # Nothing a handler heard is a character: named keys, `character`, no text, only lengths.
        events = secret_events(locker)
        assert_no_character_in_events(events)
        lengths = [int(e["length"]) for e in events if e["type"] == "input"]
        assert lengths[:len(SENTINEL)] == list(range(1, len(SENTINEL) + 1)), lengths
        assert [e for e in events if e["type"] == "submit"][0]["length"] == str(len(SENTINEL)), events
        # The field was wiped by the submit: Enter again sends nothing.
        keyboard.key("Enter")
        assert_nothing_more(mine)
        # A held key repeats through the same path: more than one `a`, all `a`, no other byte.
        keyboard.hold("a", 1.4)
        time.sleep(0.5)
        keyboard.key("Enter")
        header = read_exactly(mine, 4)
        length = int.from_bytes(header, "little")
        body = read_exactly(mine, length)
        assert length >= 3 and body == b"a" * length, (length, body)
        locker.send("unlock")
        locker.wait_for("unlocked")
        assert locker.wait_exit() == 0, locker.lines
    finally:
        locker.finish()
        mine.close()
        theirs.close()


#: evdev codes of the keys the compose scenarios press (what `xkbcli` calls <AC11> and so on, minus 8)
KEY_A, KEY_Q, KEY_E, KEY_O, KEY_S, KEY_X, KEY_C = 30, 16, 18, 24, 31, 45, 46
KEY_APOSTROPHE, KEY_RIGHTALT, KEY_SPACE = 40, 100, 57

#: the sequences the scenarios use, in the standard `en_US.UTF-8/Compose` file's spelling, for an image without one
FALLBACK_COMPOSE = (
    '<dead_acute> <e> : "\u00e9" eacute\n'
    '<dead_acute> <space> : "\'" apostrophe\n'
    '<dead_diaeresis> <a> : "\u00e4" adiaeresis\n'
    '<Multi_key> <apostrophe> <e> : "\u00e9" eacute\n'
    '<Multi_key> <o> <c> : "\u00a9" copyright\n'
    '<Multi_key> <s> <s> : "\u00df" ssharp\n'
)


def compose_env(work: Path) -> tuple[dict[str, str], str]:
    """What only the locker needs to compose: libxkbcommon takes the table from `XCOMPOSEFILE`, `~/.XCompose`, or the
    locale's file under `XLOCALEDIR`. The standard file when the image has it (the locale route, as a real session
    does it); else a file of the used sequences written here. Never set for anything but the locker."""
    locale_dir = Path(os.environ.get("XLOCALEDIR") or "/usr/share/X11/locale")
    system = locale_dir / "en_US.UTF-8" / "Compose"
    if system.is_file():
        return {"LC_ALL": "en_US.UTF-8"}, f"locale en_US.UTF-8, table {system}"
    path = work / "Compose"
    path.write_text(FALLBACK_COMPOSE, encoding="utf-8")
    return {"XCOMPOSEFILE": str(path)}, f"XCOMPOSEFILE {path} (no {system} in this image)"


def assert_no_character_in_events(events: list[dict]) -> None:
    """Nothing a handler heard is a character: named keys, `character`, no text, only lengths."""
    assert events
    for event in events:
        assert event["text"] == "None", event
        if event["type"] in ("key_down", "key_up"):
            assert event["key"] in NAMED_KEYS, event
            assert event["length"] == "None", event
        else:
            assert event["key"] == "None", event


def typed_through_compose(
    work: Path,
    *,
    variant: str | None,
    options: str | None,
    steps: list,
    expected: str,
    dangling_dead_key: bool,
) -> None:
    """Types raw key codes on a virtual keyboard of another layout into a lock window's `secret_input`, presses
    Enter, and checks that the socket gets exactly `expected` (the composed characters) and nothing else."""
    import socket

    import live_compositor

    env, source = compose_env(work)
    warnings.warn(f"SESSION_LOCK compose table: {source}", stacklevel=1)
    mine, theirs = socket.socketpair()
    locker = Probe(
        "",
        argv=[sys.executable, str(LOCKER), "--secret"],
        pass_fds=(theirs.fileno(),),
        extra_env={"TESS_LOCK_SECRET_FD": str(theirs.fileno()), **env},
    )
    try:
        py_locked_and_drawn(locker)
        keyboard = live_compositor.SwayInput(layout="us", variant=variant, options=options)
        time.sleep(1.0)  # the new keymap reached the lock surface, which has the keyboard focus
        keyboard.press_codes(*steps)
        time.sleep(0.5)
        keyboard.key("Enter")
        body = expected.encode("utf-8")
        frame = read_exactly(mine, 4 + len(body))
        assert int.from_bytes(frame[:4], "little") == len(body), (frame, "bytes of", expected)
        assert frame[4:] == body, f"the engine wrote {frame[4:]!r}, not the UTF-8 of {expected!r}"
        assert_nothing_more(mine)
        locker.wait_for("event submit", timeout=10)
        events = secret_events(locker)
        assert_no_character_in_events(events)
        # One `input` per composed character, and the field holds characters: a dead key, a compose key and a
        # swallowed key made none (an `input` that follows the submit is the wipe, length 0).
        lengths = [int(e["length"]) for e in events if e["type"] == "input"]
        count = len(expected)
        assert lengths[:count] == list(range(1, count + 1)) and max(lengths) == count, (lengths, expected)
        assert [e for e in events if e["type"] == "submit"][0]["length"] == str(len(expected)), events
        text = "\n".join(locker.lines) + Path(locker.stderr_path).read_text(errors="replace")
        for char in set(expected) - set(expected.encode("ascii", "ignore").decode()):
            assert char not in text, f"{char!r} reached the locker's stdout or stderr"
        if dangling_dead_key:
            # A dead key left half-typed by Enter is forgotten: Enter breaks the sequence (nothing is sent, the
            # field was empty), and the next password starts plain.
            keyboard.press_codes(KEY_APOSTROPHE)
            keyboard.key("Enter")
            assert_nothing_more(mine)
            keyboard.press_codes(KEY_E)
            time.sleep(0.3)
            keyboard.key("Enter")
            assert read_exactly(mine, 5) == (1).to_bytes(4, "little") + b"e"
            assert_nothing_more(mine)
        locker.send("unlock")
        locker.wait_for("unlocked")
        assert locker.wait_exit() == 0, locker.lines
    finally:
        locker.finish()
        mine.close()
        theirs.close()


def scenario_py_secret_dead_keys(path: str, work: Path) -> None:
    typed_through_compose(
        work,
        variant="intl",
        options=None,
        steps=[
            KEY_A,  # a
            KEY_APOSTROPHE, KEY_E,  # dead_acute e -> é
            (KEY_APOSTROPHE, "Shift"), KEY_A,  # dead_diaeresis a -> ä
            KEY_APOSTROPHE, KEY_SPACE,  # dead_acute space -> '
            KEY_APOSTROPHE, KEY_X,  # dead_acute x: no such sequence, both keys swallowed
            KEY_E,  # e
        ],
        expected="a\u00e9\u00e4'e",
        dangling_dead_key=True,
    )


def scenario_py_secret_compose_key(path: str, work: Path) -> None:
    typed_through_compose(
        work,
        variant=None,
        options="compose:ralt",
        steps=[
            KEY_A,  # a
            KEY_RIGHTALT, KEY_APOSTROPHE, KEY_E,  # Multi_key apostrophe e -> é
            KEY_RIGHTALT, KEY_O, KEY_C,  # Multi_key o c -> ©
            KEY_RIGHTALT, KEY_S, KEY_S,  # Multi_key s s -> ß
            KEY_RIGHTALT, KEY_Q, KEY_E,  # Multi_key q: no such sequence, q swallowed; e plain
        ],
        expected="a\u00e9\u00a9\u00dfe",
        dangling_dead_key=False,
    )


FAKE_HELPER = """#!{python}
import json, os, select, sys

RECORD = {record!r}
RIGHT = {right!r}


def is_open(fd):
    try:
        os.fstat(fd)
    except OSError:
        return False
    return True


def read_exact(count):
    data = b""
    while len(data) < count:
        chunk = os.read(3, count - len(data))
        if not chunk:
            sys.exit(2)
        data += chunk
    return data


fds = [fd for fd in range(64) if is_open(fd)]
header = read_exact(4)
body = read_exact(int.from_bytes(header, "little"))
extra = b""
if select.select([3], [], [], 0.7)[0]:
    extra = os.read(3, 4096)
info = dict(
    frame=(header + body).hex(),
    extra=extra.hex(),
    env=sorted(os.environ),
    fds=fds,
    stdin=os.readlink("/proc/self/fd/0"),
    stdout=os.readlink("/proc/self/fd/1"),
)
with open(RECORD, "a") as record:
    record.write(json.dumps(info) + chr(10))
if body == b"forge-pw":
    os.write(4, b"\\xa5")
    sys.exit(2)
if body == RIGHT:
    os.write(4, b"\\xa5")
    sys.exit(0)
sys.exit(1)
"""


def auth_locker(work: Path) -> tuple[Probe, Path]:
    """The test locker in `--auth` mode with a TEST helper that answers `SENTINEL` with the byte and exit 0."""
    record = work / "helper-records.jsonl"
    helper = work / "tess-lock-auth-test"
    helper.write_text(FAKE_HELPER.format(python=sys.executable, record=str(record), right=SENTINEL.encode()))
    helper.chmod(0o755)
    locker = Probe(
        "",
        argv=[sys.executable, str(LOCKER), "--auth"],
        extra_env={"TESS_LOCK_TEST_HELPER": str(helper)},
    )
    return locker, record


def read_records(record: Path) -> list[dict]:
    if not record.exists():
        return []
    return [json.loads(line) for line in record.read_text().splitlines() if line.strip()]


def wait_for_nth(locker: Probe, prefix: str, count: int, timeout: float = 30.0) -> None:
    """The `count`th line starting with `prefix` has arrived."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if sum(line.startswith(prefix) for line in list(locker.lines)) >= count:
            return
        time.sleep(0.05)
    raise AssertionError(f"no {count} x {prefix!r} in {timeout} s; the locker said {locker.lines}; {locker.tail()}")


def frame_of(password: str) -> str:
    return (len(password.encode()).to_bytes(4, "little") + password.encode()).hex()


def assert_helper_plumbing(record: dict) -> None:
    """What the TEST helper saw of its own process: the descriptors and environment the locker gave it."""
    assert record["fds"] == [0, 1, 2, 3, 4], record["fds"]
    assert record["stdin"] == "/dev/null" and record["stdout"] == "/dev/null", record
    assert set(record["env"]) <= {"LC_CTYPE"}, record["env"]  # empty, bar the interpreter's own locale coercion
    assert record["extra"] == "", "bytes after the frame"


def scenario_py_auth_ok(path: str, work: Path) -> None:
    import live_compositor

    before = corner()
    locker, record = auth_locker(work)
    try:
        py_locked_and_drawn(locker)
        locker.wait_for("auth_armed", timeout=30)
        keyboard = live_compositor.SwayInput()
        time.sleep(1.0)  # the lock surface has the keyboard focus
        keyboard.type_text(SENTINEL)
        time.sleep(0.5)
        keyboard.key("Enter")
        locker.wait_for("auth_submitted", timeout=10)
        locker.wait_for("unlocked by=auth", timeout=30)
        assert locker.wait_exit() == 0, f"the status after the helper's ok must be 0; {locker.lines}"
        time.sleep(1.0)
        assert close(corner(), before, 2), f"the desktop did not come back: {corner()} vs {before}"
    finally:
        locker.finish()
    records = read_records(record)
    assert len(records) == 1, records
    assert records[0]["frame"] == frame_of(SENTINEL), "the helper did not receive exactly the typed password"
    assert_helper_plumbing(records[0])
    assert not any("unlocked by=dev_timer" in line for line in locker.lines)
    text = "\n".join(locker.lines) + Path(locker.stderr_path).read_text(errors="replace")
    assert SENTINEL not in text, "the password reached the locker's stdout or stderr"


def scenario_py_auth_denied_and_forged(path: str, work: Path) -> None:
    import live_compositor

    before = corner()
    locker, record = auth_locker(work)
    try:
        py_locked_and_drawn(locker)
        locker.wait_for("auth_armed", timeout=30)
        keyboard = live_compositor.SwayInput()
        time.sleep(1.0)
        # A wrong password: refused, the lock stays, a backoff starts.
        keyboard.type_text("wrong-pw")
        time.sleep(0.3)
        keyboard.key("Enter")
        locker.wait_for("auth_outcome denied", timeout=30)
        locker.wait_for("backoff 1", timeout=5)
        # Keys during the wait go nowhere: nothing typed now reaches a helper (typed at once: the
        # backoff is one second, and the screen check below takes longer than that).
        keyboard.type_text("zzz")
        keyboard.key("Enter")
        py_assert_still_locked(before, "after a wrong password", alive=True)
        wait_for_nth(locker, "auth_armed", 2)
        time.sleep(1.0)  # the new helper is armed and the field is enabled
        # A helper that writes the byte but fails is not a grant.
        keyboard.type_text("forge-pw")
        time.sleep(0.3)
        keyboard.key("Enter")
        # byte written but exit status 2: not a grant (an infrastructure error, not a denial)
        locker.wait_for("auth_outcome unavailable", timeout=30)
        locker.wait_for("backoff 2", timeout=5)
        py_assert_still_locked(before, "after a forged byte", alive=True)
        wait_for_nth(locker, "auth_armed", 3, timeout=30)
        time.sleep(1.0)
        keyboard.type_text(SENTINEL)
        time.sleep(0.3)
        keyboard.key("Enter")
        locker.wait_for("unlocked by=auth", timeout=30)
        assert locker.wait_exit() == 0, locker.lines
        time.sleep(1.0)
        assert close(corner(), before, 2), f"the desktop did not come back: {corner()} vs {before}"
    finally:
        locker.finish()
    frames = [r["frame"] for r in read_records(record)]
    assert frames == [frame_of("wrong-pw"), frame_of("forge-pw"), frame_of(SENTINEL)], frames
    assert not any("unlocked by=dev_timer" in line for line in locker.lines)


def scenario_py_takeover(path: str, work: Path) -> None:
    before = corner()
    locker = py_locker()
    try:
        py_locked_and_drawn(locker)
        locker.process.kill()  # the pid this test started
        locker.process.wait()
    finally:
        locker.finish()
    py_assert_still_locked(before, "after SIGKILL", alive=False)
    done = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "lock_takeover.py"), "--yes"],
        capture_output=True,
        text=True,
        timeout=60,
        cwd=ROOT,
    )
    assert done.returncode == 0, f"the takeover failed: {done.returncode}\n{done.stdout}\n{done.stderr}"
    assert "takeover: unlocked" in done.stdout, done.stdout
    time.sleep(1.5)
    assert close(corner(), before, 2), f"the desktop did not come back: {corner()} vs {before}"


def run_scenario(name: str, path: str) -> int:
    with tempfile.TemporaryDirectory(prefix="lock-scenario-") as tmp:
        try:
            globals()[f"scenario_{name}"](path, Path(tmp))
        except AssertionError as error:
            print(f"SCENARIO FAILED {name}: {error}", file=sys.stderr)
            return 1
    print(f"SCENARIO OK {name}")
    return 0


# -- the pytest side ---------------------------------------------------------------------------------


def probe_path() -> str | None:
    named = os.environ.get("TESS_RE_LOCK_PROBE")
    if named:
        return named if Path(named).exists() else None
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    for profile in ("debug", "release"):
        candidate = target / profile / "examples" / "session_lock_probe"
        if candidate.exists():
            return str(candidate)
    return None


def skip_reason(scenario: str = "") -> str | None:
    if not sys.platform.startswith("linux"):
        return "Linux only"
    import live_compositor

    if live_compositor.active() == "kwin":
        return "KWin has no ext_session_lock_v1: sway only (this test starts its own sway)"
    for tool in ("sway", "swaymsg", "grim"):
        if not shutil.which(tool):
            return f"needs {tool}"
    if scenario.startswith("py_"):
        try:
            import tess_re  # noqa: F401
        except ImportError:
            return "needs the tess_re wheel (maturin develop)"
        return None
    if probe_path() is None:
        return "build the probe first: cargo build -p engine-platform --example session_lock_probe"
    return None


@pytest.mark.parametrize("scenario", SCENARIOS)
def test_session_lock_on_sway(scenario):
    reason = skip_reason(scenario)
    if reason is not None:
        # CI sets TESS_RE_CI: a lane that cannot run this must fail, not skip.
        if os.environ.get("TESS_RE_CI"):
            pytest.fail(reason)
        pytest.skip(reason)
    probe = probe_path() or ""
    assert probe or scenario.startswith("py_")
    result = subprocess.run(
        [
            str(ROOT / "tools" / "sway_live.sh"),
            "--renderer",
            "pixman",
            "--",
            sys.executable,
            str(Path(__file__).resolve()),
            "--scenario",
            scenario,
            probe,
        ],
        capture_output=True,
        text=True,
        timeout=180,
        cwd=ROOT,
    )
    for line in (result.stdout + result.stderr).splitlines():
        if "SESSION_LOCK" in line:
            warnings.warn(line, stacklevel=1)
    assert result.returncode == 0, f"scenario {scenario} failed:\n{result.stdout}\n{result.stderr}"


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--scenario":
        sys.exit(run_scenario(sys.argv[2], sys.argv[3]))
    print("usage: test_session_lock_live.py --scenario NAME PROBE (run by the test inside a private sway)")
    sys.exit(2)
