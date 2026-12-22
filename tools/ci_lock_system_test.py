#!/usr/bin/env python3
"""CI-only system test of the session lock's authentication path: real root, real PAM, real `pam_unix`.

    TESS_RE_CI_SYSTEM=1 python3 tools/ci_lock_system_test.py [--helper PATH] [--phases a,b] [--python PATH]

**Never run this on a workstation.** It installs files under `/usr/lib`, `/etc/pam.d` and `/var/lib`,
creates a user account and changes its password. It refuses to start unless ALL of these hold (every
failed one is printed): `TESS_RE_CI_SYSTEM=1`; the CI environment (`CI=true`, an Actions variable `true`,
the repository inside `GITHUB_WORKSPACE`); the effective user is root; `/run/.containerenv` or `/.dockerenv`
exists; at least two independent signs of a container (runtime in the cgroup, container-id hostname, a PID 1
that is not an init system, `container=` in PID 1's environment); `/proc/self/uid_map` is not the identity map
(rootless: container root is an unprivileged host user); no toolbox or distrobox; `/` is an overlay and no
mount point equals or contains an install path; and no name starting with `/etc/pam.d/tess-lock`,
`/usr/lib/tess-lock` or `/var/lib/tess-lock` (a `.bak-` copy included) and no account exists. Whatever
happens afterwards (SIGTERM and SIGINT too), the account and everything it installed are removed again by
exact name (a rerun in the same container works).

What it proves (as root, in the CI container, with a throwaway account whose random password is never
printed or logged):

* `install`: the REAL `packaging/tess-lock/install.sh` without `--destdir`: real root ownership and
  modes of the helper, the PAM file and their directories, the tally directory owned by the account
  (mode 0700), `lockauth.check_install()` passing as that account on the real paths, a second install
  refusing, `--force` keeping a `.bak-` copy; the helper is a default-features build (no test hook).
* `negative`: each way of breaking that install makes `check_install()` return a reason, and the
  install is restored exactly afterwards (kit check 12, at the `lockauth` level).
* `template` (needs `--python` with `tess_re`; run in the Python job, where the extension exists): the
  real `examples/tess_lock.py --lock --auth` exits 64 with "install check failed, nothing was locked"
  when the PAM file is missing or group-writable (kit check 12, the CLI), the files restored afterwards.
* `hostile`: the helper as the account cannot be steered: a hostile environment or argument vector gives
  exit 2 and no byte even with the right password framed; the helper runs unprivileged, without
  `no_new_privs`, not dumpable (kit check 0 and the design claims).
* `kill`: the helper killed while armed, mid-frame and (if PAM's failure delay leaves a window) inside
  PAM is `unavailable`, never `ok`, nothing leaks, a later right password still works; the 20 s
  timeout kills a silent helper (kit check 8).
* `pam`: the helper through the packaged PAM file and the real `pam_unix` as an ordinary user: the right
  password is exactly byte 0xA5 and exit 0, a wrong one writes nothing (exit 1), failures are counted in
  the PRIVATE directory (`faillock --dir /var/lib/tess-lock/faillock --user NAME`) and not in the system
  counter, the right password works after four wrong ones, five wrong ones lock the account for the
  documented two minutes (a right password stays denied until `unlock_time` runs out or root runs
  `faillock --reset`) (kit checks 1, 2 and 7 as far as a machine can).

**What this cannot prove** (still the owner's, on a real machine): the PAM stack and account of the
owner's own system (aging, a fingerprint module, a different password hash), the owner's own keymap, a compositor
session on real hardware and what is on the screen, suspend and resume. A rootless-podman
container is not a desktop: `unix_chkpwd` here is the container image's.

Exit status: 0 all assertions passed (skips are printed loudly), 1 an assertion or a phase failed or a phase ran fewer
assertions than its floor (`PHASE_FLOORS`: a degraded run is not a pass),
2 refused by a guard, 3 the whole test was skipped because the container cannot run `unix_chkpwd` (a
skipped proof is not a pass; `TESS_RE_CI_SYSTEM_ALLOW_SKIP=1` turns that into 0). Standard library only;
importable without running anything.
"""

from __future__ import annotations

import argparse
import fcntl
import glob
import hashlib
import importlib.util
import json
import os
import pathlib
import pwd
import queue
import re
import secrets
import select
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time
import traceback
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any

ROOT = pathlib.Path(__file__).resolve().parent.parent
INSTALL_SH = ROOT / "packaging" / "tess-lock" / "install.sh"
PAM_SOURCE = ROOT / "packaging" / "tess-lock" / "pam.d" / "tess-lock"
LOCKAUTH_SOURCE = ROOT / "python" / "tess_re" / "lockauth.py"

#: The throwaway account. Fixed on purpose: the guard refuses when it already exists.
ACCOUNT = "tesslocksys"

LIB_DIR = "/usr/lib/tess-lock"
HELPER_PATH = LIB_DIR + "/tess-lock-auth"
PAM_FILE = "/etc/pam.d/tess-lock"
STATE_DIR = "/var/lib/tess-lock"
TALLY_DIR = STATE_DIR + "/faillock"
#: What the guard requires to be absent before anything is installed.
INSTALL_PATHS = (PAM_FILE, LIB_DIR, STATE_DIR)

RESULT_BYTE = b"\xa5"
#: The packaged PAM file: `deny=5 fail_interval=900 unlock_time=120`.
DENY = 5
UNLOCK_TIME = 120

PHASES = ("install", "negative", "template", "hostile", "kill", "pam")
DEFAULT_PHASES = ("install", "negative", "hostile", "kill", "pam")

#: The fewest assertions each phase must run AND pass, a little below what a full run gives today (install 22,
#: negative 17, template 9, hostile 14, kill 9 (8 when PAM leaves no failure-delay window to kill in), pam 26: 88 for the
#: default phases, 31 for install + template). A phase that quietly runs fewer checks (a skipped branch, a loop over
#: an empty list, a helper that stopped answering early) must not stay green; lower a floor only on purpose, with the
#: phase that shrank.
PHASE_FLOORS = {"install": 20, "negative": 16, "template": 8, "hostile": 13, "kill": 8, "pam": 24}


# -- guards (pure parts) ----------------------------------------------------------------------------


CONTAINER_WORDS = ("docker", "podman", "libpod", "containerd", "kubepods", "lxc", "crio")


def container_hints(hostname: str, cgroup_text: str, pid1_comm: str, pid1_environ: str = "") -> list[str]:
    """The independent signs of a container: a runtime named in the cgroup, a hostname that is a
    container id (12 or 64 hex digits), a PID 1 that is not an init system, and the `container=`
    variable the runtime puts in PID 1's environment."""
    hints: list[str] = []
    if any(word in cgroup_text for word in CONTAINER_WORDS):
        hints.append("cgroup")
    if re.fullmatch(r"[0-9a-f]{12}|[0-9a-f]{64}", hostname):
        hints.append("hostname")
    if pid1_comm.strip() not in ("", "systemd", "init"):
        hints.append("pid1")
    if any(item.startswith("container=") for item in pid1_environ.split("\0")):
        hints.append("pid1-environ")
    return hints


def looks_like_container(hostname: str, cgroup_text: str, pid1_comm: str, pid1_environ: str = "") -> bool:
    """At least two independent hints (see `container_hints`), not one."""
    return len(container_hints(hostname, cgroup_text, pid1_comm, pid1_environ)) >= 2


def ci_env_problems(env: Mapping[str, str], root: str) -> list[str]:
    """The CI runner's environment: `CI=true`, one of the Actions variables `true`, and the repository
    root inside `GITHUB_WORKSPACE`."""
    problems: list[str] = []
    if env.get("CI") != "true":
        problems.append("CI=true is not set: this is not a CI runner")
    if not any(env.get(name) == "true" for name in ("GITHUB_ACTIONS", "FORGEJO_ACTIONS", "GITEA_ACTIONS")):
        problems.append("none of GITHUB_ACTIONS, FORGEJO_ACTIONS, GITEA_ACTIONS is 'true': this is not an Actions job")
    workspace = env.get("GITHUB_WORKSPACE", "")
    if not workspace:
        problems.append("GITHUB_WORKSPACE is not set")
    else:
        base = os.path.realpath(workspace).rstrip("/")
        here = os.path.realpath(root)
        if not (here == base or here.startswith(base + "/")):
            problems.append(f"the repository root {here} is not inside GITHUB_WORKSPACE ({base})")
    return problems


def uid_map_problems(uid_map_text: str) -> list[str]:
    """Rootless podman maps container root to an unprivileged host user. The identity map (container
    root is host root) means this is a workstation, a root container or a VM: refuse."""
    rows = [line.split() for line in uid_map_text.splitlines() if line.strip()]
    if not rows or any(len(row) != 3 or not all(item.isdigit() for item in row) for row in rows):
        return ["/proc/self/uid_map is unreadable or odd"]
    if any(int(row[0]) == 0 and int(row[1]) == 0 for row in rows):
        return ["/proc/self/uid_map maps uid 0 to host uid 0: container root would be host root (CI runs rootless)"]
    return []


def toolbox_problems(env: Mapping[str, str], marker_exists: bool) -> list[str]:
    """A toolbox or distrobox shares the host's files: never here."""
    problems: list[str] = []
    if marker_exists:
        problems.append("/run/.toolboxenv or /run/host exists: a toolbox or distrobox shares the host")
    problems.extend(f"{name} is set: a toolbox or distrobox shares the host" for name in sorted(env) if name.startswith(("DISTROBOX_", "TOOLBOX_")))
    return problems


def _mounts(mountinfo_text: str) -> list[tuple[str, str]]:
    """(mount point, file system type) of each line of `/proc/self/mountinfo`."""
    mounts: list[tuple[str, str]] = []
    for line in mountinfo_text.splitlines():
        fields = line.split()
        if "-" not in fields[6:] or len(fields) < 8:
            continue
        separator = fields.index("-", 6)
        if separator + 1 < len(fields):
            mounts.append((fields[4].replace("\\040", " "), fields[separator + 1]))
    return mounts


def mount_guard_problems(mountinfo_text: str, paths: Sequence[str]) -> list[str]:
    """`/` must be an overlay (the container image's own root); no mount point may equal or be a
    parent of one of `paths` (a bind-mounted `/etc` or `/var/lib` is the host's, not the container's).
    Single-file mounts such as `/etc/hosts` are fine."""
    mounts = _mounts(mountinfo_text)
    problems: list[str] = []
    roots = [fstype for mount_point, fstype in mounts if mount_point == "/"]
    if not roots:
        problems.append("/proc/self/mountinfo has no mount for /")
    elif roots[-1] not in ("overlay", "fuse.overlayfs"):
        problems.append(f"/ is a {roots[-1]} mount, not an overlay: this is not a container image's root")
    for mount_point, _ in mounts:
        if mount_point == "/":
            continue
        for path in paths:
            if path == mount_point or path.startswith(mount_point.rstrip("/") + "/"):
                problems.append(f"{mount_point} is a mount point at or above {path}: its files may be the host's")
    return problems


def guard_problems(
    *,
    env: Mapping[str, str],
    euid: int,
    containerenv: bool,
    dockerenv: bool,
    hostname: str,
    cgroup_text: str,
    pid1_comm: str,
    pid1_environ: str,
    existing: Sequence[str],
    account_exists: bool,
    uid_map_text: str,
    mountinfo_text: str,
    toolbox_marker: bool,
    root: str,
) -> list[str]:
    """Every reason this must not run here; empty means it may. All guards are reported."""
    problems: list[str] = []
    if env.get("TESS_RE_CI_SYSTEM") != "1":
        problems.append("TESS_RE_CI_SYSTEM=1 is not set (this test changes /etc, /usr/lib and /var/lib; CI only)")
    problems.extend(ci_env_problems(env, root))
    if euid != 0:
        problems.append(f"not root (euid {euid}); it runs as root in the CI container")
    if not (containerenv or dockerenv):
        problems.append("neither /run/.containerenv nor /.dockerenv exists: this is not a container")
    hints = container_hints(hostname, cgroup_text, pid1_comm, pid1_environ)
    if len(hints) < 2:
        problems.append(
            f"fewer than two independent signs of a container (found {hints or 'none'}; hostname {hostname!r}, PID 1 {pid1_comm.strip()!r})"
        )
    problems.extend(uid_map_problems(uid_map_text))
    problems.extend(toolbox_problems(env, toolbox_marker))
    problems.extend(mount_guard_problems(mountinfo_text, INSTALL_PATHS))
    problems.extend(f"{path} already exists (this test installs it and removes it again)" for path in existing)
    if account_exists:
        problems.append(f"the account {ACCOUNT!r} already exists")
    return problems


def mount_options_for(path: str, mountinfo_text: str) -> frozenset[str] | None:
    """The per-mount options of the mount `path` lives on (the longest mount point that is a prefix of
    it), from the text of `/proc/self/mountinfo`; `None` when no line fits."""
    best: tuple[int, frozenset[str]] | None = None
    for line in mountinfo_text.splitlines():
        fields = line.split()
        if len(fields) < 6:
            continue
        mount_point = fields[4].replace("\\040", " ")
        if path == mount_point or path.startswith(mount_point.rstrip("/") + "/"):
            if best is None or len(mount_point) >= best[0]:
                best = (len(mount_point), frozenset(fields[5].split(",")))
    return None if best is None else best[1]


def chkpwd_problems(
    *, mode: int, gid: int, uid: int, overflow_uid: int, overflow_gid: int, options: frozenset[str] | None
) -> list[str]:
    """Why PAM's `unix_chkpwd` cannot work for an unprivileged user in this container: it needs its
    setuid or setgid bit, an owner and group that exist here, and a mount without `nosuid`."""
    problems: list[str] = []
    if not mode & (stat.S_ISUID | stat.S_ISGID):
        problems.append("unix_chkpwd has neither the setuid nor the setgid bit")
    if mode & stat.S_ISGID and gid == overflow_gid:
        problems.append("unix_chkpwd's group is not mapped in this user namespace (the kernel ignores its setgid bit)")
    if mode & stat.S_ISUID and uid == overflow_uid:
        problems.append("unix_chkpwd's owner is not mapped in this user namespace (the kernel ignores its setuid bit)")
    if options is not None and "nosuid" in options:
        problems.append("the file system holding unix_chkpwd is mounted nosuid")
    return problems


_ENTRY = re.compile(r"^\d{4}-\d{2}-\d{2}\s+\d{2}:\d{2}:\d{2}\s.*\sV\s*$")


def count_valid_failures(faillock_output: str) -> int:
    """The valid (not expired) failures `faillock --user NAME` lists."""
    return sum(1 for line in faillock_output.splitlines() if _ENTRY.match(line))


def parse_args(argv: Sequence[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="CI-only system test of the session lock's PAM path")
    parser.add_argument("--helper", default=str(ROOT / "target" / "release" / "tess-lock-auth"), help="the release helper")
    parser.add_argument("--phases", default=",".join(DEFAULT_PHASES), help=f"comma list of {', '.join(PHASES)}; install always runs")
    parser.add_argument("--python", default=None, help="a Python with tess_re, for the template phase")
    args = parser.parse_args(list(argv))
    wanted = [name for name in args.phases.split(",") if name]
    unknown = [name for name in wanted if name not in PHASES]
    if unknown:
        parser.error(f"unknown phase(s): {', '.join(unknown)}")
    if "template" in wanted and not args.python:
        parser.error("the template phase needs --python (a Python that can import tess_re)")
    args.phases = [name for name in PHASES if name == "install" or name in wanted]
    return args


# -- reporting ---------------------------------------------------------------------------------------


class Report:
    """Counts of what passed, failed and was skipped; lines are printed as they happen."""

    def __init__(self) -> None:
        self.reset()

    def reset(self) -> None:
        self.passed = 0
        self.failed: list[str] = []
        self.skipped: list[str] = []

    def dump(self) -> dict[str, Any]:
        return {"passed": self.passed, "failed": self.failed, "skipped": self.skipped}

    def merge(self, other: Mapping[str, Any]) -> None:
        self.passed += int(other["passed"])
        self.failed.extend(other["failed"])
        self.skipped.extend(other["skipped"])


REPORT = Report()


def say(line: str) -> None:
    print(line, flush=True)


def check(ok: bool, name: str, detail: str = "") -> bool:
    """One assertion. `detail` is shown only on failure and must never hold a password."""
    if ok:
        REPORT.passed += 1
        say(f"PASS  {name}")
    else:
        REPORT.failed.append(name)
        say(f"FAIL  {name}" + (f": {detail}" if detail else ""))
    return ok


def skip(name: str, reason: str) -> None:
    REPORT.skipped.append(f"{name}: {reason}")
    say(f"SKIP  {name}: {reason}")


class SystemTestError(RuntimeError):
    """A phase cannot go on (a child crashed, a tool failed)."""


class Interrupted(BaseException):
    """SIGTERM or SIGINT arrived: unwinds to `main`'s `finally`, which cleans up. Not an `Exception`, so no
    phase handler swallows it."""


def _raise_interrupted(signum: int, frame: object) -> None:
    raise Interrupted(signal.Signals(signum).name)


# -- the pieces that touch the system -------------------------------------------------------------------


def run_root(command: Sequence[str], *, input_text: str | None = None, timeout: float = 120.0) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        list(command), input=input_text, capture_output=True, text=True, timeout=timeout, check=False, stdin=None if input_text else subprocess.DEVNULL
    )


def load_lockauth() -> Any:
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("lockauth_system_test", LOCKAUTH_SOURCE)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def read_text(path: str) -> str:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read()
    except OSError:
        return ""


def system_facts() -> dict[str, Any]:
    return {
        "containerenv": os.path.exists("/run/.containerenv"),
        "dockerenv": os.path.exists("/.dockerenv"),
        "hostname": socket.gethostname(),
        "cgroup_text": read_text("/proc/1/cgroup") + read_text("/proc/self/cgroup"),
        "pid1_comm": read_text("/proc/1/comm"),
        "pid1_environ": read_text("/proc/1/environ"),
        "existing": existing_install_names(),
        "account_exists": _account_exists(),
        "uid_map_text": read_text("/proc/self/uid_map"),
        "mountinfo_text": read_text("/proc/self/mountinfo"),
        "toolbox_marker": os.path.exists("/run/.toolboxenv") or os.path.exists("/run/host"),
        "root": str(ROOT),
    }


def existing_install_names() -> list[str]:
    """Every name that starts with one of the install paths (a leftover `.bak-` copy included): the
    test installs into a clean container only."""
    names = {name for path in INSTALL_PATHS for name in glob.glob(path + "*")}
    names.update(path for path in INSTALL_PATHS if os.path.lexists(path))
    return sorted(names)


def _account_exists() -> bool:
    try:
        pwd.getpwnam(ACCOUNT)
    except KeyError:
        return False
    return True


def proc_status(pid: int) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in read_text(f"/proc/{pid}/status").splitlines():
        key, _, value = line.partition(":")
        values[key] = value.strip()
    return values


def environment_problems() -> tuple[list[str], list[str]]:
    """(fatal, impossible): `fatal` are missing tools (a broken test setup), `impossible` are things
    about this container that make PAM's `unix_chkpwd` unable to work for an ordinary user."""
    fatal: list[str] = []
    for tool in ("faillock", "useradd", "userdel", "chpasswd", "runuser", "install"):
        if shutil.which(tool) is None and not os.path.exists(f"/usr/sbin/{tool}"):
            fatal.append(f"{tool} is not installed")
    for module in ("pam_faillock.so", "pam_unix.so", "pam_permit.so"):
        if not glob.glob(f"/usr/lib/*/security/{module}") and not os.path.exists(f"/lib/security/{module}"):
            fatal.append(f"{module} is not installed (libpam-modules)")
    impossible: list[str] = []
    if proc_status(os.getpid()).get("NoNewPrivs") == "1":
        impossible.append("this process has NoNewPrivs=1 (the runner's container disables setuid/setgid exec)")
    chkpwd = "/usr/sbin/unix_chkpwd"
    if not os.path.exists(chkpwd):
        fatal.append("/usr/sbin/unix_chkpwd is not installed (libpam-modules-bin)")
    else:
        info = os.stat(chkpwd)
        impossible.extend(
            chkpwd_problems(
                mode=info.st_mode,
                gid=info.st_gid,
                uid=info.st_uid,
                overflow_uid=int(read_text("/proc/sys/kernel/overflowuid").strip() or 65534),
                overflow_gid=int(read_text("/proc/sys/kernel/overflowgid").strip() or 65534),
                options=mount_options_for(os.path.realpath(chkpwd), read_text("/proc/self/mountinfo")),
            )
        )
    return fatal, impossible


def sha256(path: str) -> str:
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def snapshot() -> dict[str, tuple[int, int, int, str]]:
    """Mode, owner, group and (for files) content hash of everything the install made."""
    state: dict[str, tuple[int, int, int, str]] = {}
    for path in (LIB_DIR, HELPER_PATH, PAM_FILE, STATE_DIR, TALLY_DIR):
        try:
            info = os.lstat(path)
        except OSError as why:
            state[path] = (-1, -1, -1, why.strerror)
            continue
        content = sha256(path) if stat.S_ISREG(info.st_mode) else ""
        state[path] = (stat.S_IMODE(info.st_mode), info.st_uid, info.st_gid, content)
    return state


# -- running as the throwaway account --------------------------------------------------------------------


@dataclass
class Ctx:
    lockauth: Any
    helper_copy: str
    work: str
    uid: int
    gid: int
    python: str | None
    good: bytes = field(repr=False)
    bad: bytes = field(repr=False)
    install_started: bool = False
    backups: list[str] = field(default_factory=list)


def as_user(ctx: Ctx, function: Callable[[], Any]) -> Any:
    """Runs `function()` in a forked child that dropped to the throwaway account (groups, gid, uid; it
    proves it cannot get root back) and returns its JSON-able result. Assertions made inside are
    printed and counted as usual. The child never runs the parent's cleanup."""
    sys.stdout.flush()
    sys.stderr.flush()
    read_end, write_end = os.pipe()
    pid = os.fork()
    if pid == 0:
        code = 1
        payload: dict[str, Any]
        try:
            os.close(read_end)
            signal.signal(signal.SIGTERM, signal.SIG_DFL)
            signal.signal(signal.SIGINT, signal.SIG_DFL)
            os.chdir("/")
            os.initgroups(ACCOUNT, ctx.gid)
            os.setgid(ctx.gid)
            os.setuid(ctx.uid)
            try:
                os.setuid(0)
            except PermissionError:
                pass
            else:
                raise RuntimeError("the child could get root back after dropping it")
            os.environ.clear()
            REPORT.reset()
            value = function()
            payload = {"value": value, "report": REPORT.dump()}
            code = 0
        except BaseException:
            tail = traceback.format_exc()[-1500:]
            sys.stderr.write(tail)
            payload = {"error": tail, "report": REPORT.dump()}
        try:
            data = json.dumps(payload).encode()
            while data:
                data = data[os.write(write_end, data) :]
        finally:
            sys.stdout.flush()
            sys.stderr.flush()
            os._exit(code)
    os.close(write_end)
    chunks: list[bytes] = []
    try:
        while True:
            chunk = os.read(read_end, 65536)
            if not chunk:
                break
            chunks.append(chunk)
    except BaseException:  # an interrupt: do not leave the child running as the account
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        raise
    finally:
        os.close(read_end)
    os.waitpid(pid, 0)
    try:
        payload = json.loads(b"".join(chunks))
    except ValueError as why:
        raise SystemTestError(f"the child running {getattr(function, '__name__', 'a function')} sent no result: {why}") from why
    REPORT.merge(payload["report"])
    if "error" in payload:
        raise SystemTestError(f"the child running {getattr(function, '__name__', 'a function')} crashed: {payload['error'].strip().splitlines()[-1]}")
    return payload["value"]


# -- attempts (these run inside `as_user`) ------------------------------------------------------------


class _Loop:
    """What `lockauth.Attempt` needs of the event loop: queued callbacks that this test runs itself."""

    def __init__(self) -> None:
        self.queue: queue.Queue[Callable[[], object]] = queue.Queue()

    def call_soon(self, callback: Callable[[], object]) -> None:
        self.queue.put(callback)


class _Field:
    """What `lockauth.Attempt` needs of a `secret_input`: it takes the socket the password goes to. The
    test writes the frame itself (`u32` little endian length, then the bytes), as the engine does."""

    def __init__(self) -> None:
        self.sock: socket.socket | None = None

    def set(self, **props: object) -> None:
        self.sock = socket.fromfd(int(props["submit_sink"]), socket.AF_UNIX, socket.SOCK_STREAM)


class Round:
    """One real `lockauth.Attempt` (the real spawn, by the installed path with an empty environment)."""

    def __init__(self, lockauth: Any, *, timeout: float = 30.0) -> None:
        self.loop = _Loop()
        self.field = _Field()
        self.outcomes: list[tuple[str, str]] = []
        self.attempt = lockauth.Attempt(self.loop, lambda o, d: self.outcomes.append((o, d)), [self.field], timeout=timeout)
        self.pid: int = self.attempt._pid  # the saved pid of the child this test spawned
        self.started = time.monotonic()

    def send(self, password: bytes | None, *, header_only: bool = False) -> bool:
        """Writes the frame (or, for `header_only`, a header promising ten bytes and three of them). `False` if
        the helper was already gone."""
        assert self.field.sock is not None
        if password is None:
            data = struct.pack("<I", 10) + b"abc"
        else:
            data = struct.pack("<I", len(password)) + password
        try:
            self.field.sock.sendall(data)
        except OSError:
            return False
        return True

    def submit(self) -> None:
        self.attempt.submitted()

    def poll(self) -> tuple[str, str] | None:
        while not self.outcomes:
            try:
                self.loop.queue.get_nowait()()
            except queue.Empty:
                return None
        return self.outcomes[0]

    def result(self, wait: float = 40.0) -> tuple[str, str]:
        end = time.monotonic() + wait
        while not self.outcomes:
            left = end - time.monotonic()
            if left <= 0:
                self.attempt.abort()
                return ("none", "no outcome")
            try:
                self.loop.queue.get(timeout=left)()
            except queue.Empty:
                continue
        self.close()
        return self.outcomes[0]

    def close(self) -> None:
        if self.field.sock is not None:
            self.field.sock.close()
            self.field.sock = None


def attempts(ctx: Ctx, kinds: Sequence[str]) -> list[list[Any]]:
    """For each of "good" and "bad": one real attempt; `[outcome, detail, seconds]`."""
    results: list[list[Any]] = []
    for kind in kinds:
        round_ = Round(ctx.lockauth)
        round_.send(ctx.good if kind == "good" else ctx.bad)
        round_.submit()
        outcome, detail = round_.result()
        results.append([outcome, detail, round(time.monotonic() - round_.started, 2)])
    return results


def throttled_failures(ctx: Ctx, count: int) -> dict[str, Any]:
    """`count` wrong passwords, each followed by the locker's real wait (a short `Throttle`)."""
    throttle = ctx.lockauth.Throttle(first=0.25, ceiling=30.0)
    delays: list[float] = []
    outcomes: list[str] = []
    for _ in range(count):
        outcome = attempts(ctx, ["bad"])[0][0]
        outcomes.append(outcome)
        delay = throttle.record(outcome)
        delays.append(delay)
        time.sleep(delay)
    return {"outcomes": outcomes, "delays": delays}


def throttle_resets_on_success(ctx: Ctx) -> dict[str, Any]:
    """Three recorded failures (as just happened), then the right password: the wait resets."""
    throttle = ctx.lockauth.Throttle(first=0.25, ceiling=30.0)
    for _ in range(3):
        throttle.record("denied")
    good = attempts(ctx, ["good"])[0][0]
    return {"failures_before": throttle.failures, "good": good, "after": throttle.record(good), "failures": throttle.failures}


@dataclass
class Raw:
    pid: int
    sock: socket.socket
    result_fd: int


def spawn_raw(argv: Sequence[str], env: Mapping[str, str]) -> Raw:
    """The helper with an arbitrary argument vector and environment, descriptors laid out as the locker
    does (socket 3, pipe 4, `/dev/null` on 0-2). For the hostile cases `Round` cannot produce."""
    mine, theirs = socket.socketpair()
    result_read, result_write = os.pipe()
    password_end = fcntl.fcntl(theirs.fileno(), fcntl.F_DUPFD_CLOEXEC, 10)
    result_end = fcntl.fcntl(result_write, fcntl.F_DUPFD_CLOEXEC, 10)
    actions = [
        (os.POSIX_SPAWN_OPEN, 0, os.devnull, os.O_RDONLY, 0),
        (os.POSIX_SPAWN_OPEN, 1, os.devnull, os.O_WRONLY, 0),
        (os.POSIX_SPAWN_OPEN, 2, os.devnull, os.O_WRONLY, 0),
        (os.POSIX_SPAWN_DUP2, password_end, 3),
        (os.POSIX_SPAWN_DUP2, result_end, 4),
    ]
    try:
        pid = os.posix_spawn(HELPER_PATH, list(argv), dict(env), file_actions=actions)
    finally:
        for fd in (password_end, result_end, result_write):
            os.close(fd)
        theirs.close()
    os.set_blocking(result_read, False)
    return Raw(pid, mine, result_read)


def finish_raw(raw: Raw, timeout: float = 40.0) -> tuple[int, bytes]:
    """Waits for the helper, then returns (exit code, the bytes it wrote to the result pipe)."""
    pidfd = os.pidfd_open(raw.pid)
    try:
        ready, _, _ = select.select([pidfd], [], [], timeout)
        if not ready:
            os.kill(raw.pid, signal.SIGKILL)
            os.waitpid(raw.pid, 0)
            return (-999, b"")
        _, status = os.waitpid(raw.pid, 0)
    finally:
        os.close(pidfd)
    data = b""
    while True:
        try:
            chunk = os.read(raw.result_fd, 64)
        except BlockingIOError:
            break
        if not chunk:
            break
        data += chunk
    os.close(raw.result_fd)
    raw.sock.close()
    return (os.waitstatus_to_exitcode(status), data)


def raw_attempt(password: bytes, *, argv: Sequence[str] | None = None, env: Mapping[str, str] | None = None) -> list[Any]:
    raw = spawn_raw(argv if argv is not None else [HELPER_PATH], env if env is not None else {})
    try:
        raw.sock.sendall(struct.pack("<I", len(password)) + password)
    except OSError:
        pass  # a helper that refused before reading closed its end
    code, data = finish_raw(raw)
    return [code, data.hex()]


def selftest_as_user(env: Mapping[str, str]) -> list[Any]:
    done = subprocess.run(
        [HELPER_PATH, "--selftest"], env=dict(env), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=30, check=False
    )
    return [done.returncode, done.stderr.decode("utf-8", "replace")]


def install_reason(ctx: Ctx) -> str | None:
    return ctx.lockauth.check_install()  # type: ignore[no-any-return]


# -- phases ------------------------------------------------------------------------------------------------


def faillock_count(*, private: bool) -> int:
    command = ["faillock", "--dir", TALLY_DIR, "--user", ACCOUNT] if private else ["faillock", "--user", ACCOUNT]
    done = run_root(command)
    if done.returncode != 0 and "No such file" not in done.stderr + done.stdout:
        raise SystemTestError(f"{' '.join(command)} failed ({done.returncode}): {(done.stderr or done.stdout).strip()[-300:]}")
    return count_valid_failures(done.stdout)


def faillock_reset() -> None:
    done = run_root(["faillock", "--dir", TALLY_DIR, "--user", ACCOUNT, "--reset"])
    if done.returncode != 0 and "No such file" not in done.stderr + done.stdout:  # no tally file yet: nothing to reset
        raise SystemTestError(f"faillock --reset failed ({done.returncode}): {done.stderr.strip()[-300:]}")


def phase_install(ctx: Ctx) -> None:
    helper_bytes = pathlib.Path(ctx.helper_copy).read_bytes()
    check(b"pam_start_confdir" not in helper_bytes, "the helper under test is a default-features build (no PAM test hook in it)")
    ctx.install_started = True
    done = run_root(["sh", str(INSTALL_SH), "--user", ACCOUNT, "--helper", ctx.helper_copy])
    check(done.returncode == 0, "install.sh (no --destdir) installs into the container root", f"{done.returncode}: {done.stderr.strip()[-400:]}")
    if done.returncode != 0:
        raise SystemTestError("the install failed; nothing else can be tested")
    check(f"installed {HELPER_PATH}" in done.stdout, "install.sh says what it installed", done.stdout[-300:])
    check("configuration present and loadable" in done.stderr, "install.sh ran the helper's --selftest as the account and it passed", done.stderr[-300:])

    expected = {
        LIB_DIR: (0o755, 0, 0),
        STATE_DIR: (0o755, 0, 0),
        HELPER_PATH: (0o755, 0, 0),
        PAM_FILE: (0o644, 0, 0),
        TALLY_DIR: (0o700, ctx.uid, ctx.gid),
    }
    for path, (mode, uid, gid) in expected.items():
        info = os.lstat(path)
        found = (stat.S_IMODE(info.st_mode), info.st_uid, info.st_gid)
        check(found == (mode, uid, gid), f"{path}: mode {mode:04o} owner {uid}:{gid}", f"found {found[0]:04o} {found[1]}:{found[2]}")
    check(stat.S_ISREG(os.lstat(HELPER_PATH).st_mode) and stat.S_ISREG(os.lstat(PAM_FILE).st_mode), "the helper and the PAM file are regular files")
    check(sha256(HELPER_PATH) == sha256(ctx.helper_copy), "the installed helper is the built helper")
    check(sha256(PAM_FILE) == sha256(str(PAM_SOURCE)), "the installed PAM file is the packaged one")

    reason = as_user(ctx, lambda: install_reason(ctx))
    check(reason is None, "lockauth.check_install() passes as the account on the real paths", f"reason: {reason}")

    before = snapshot()
    again = run_root(["sh", str(INSTALL_SH), "--user", ACCOUNT, "--helper", ctx.helper_copy])
    check(again.returncode == 1 and "already exists" in again.stderr, "a second install refuses to overwrite", f"{again.returncode}: {again.stderr.strip()[-300:]}")
    check(snapshot() == before, "the refused second install changed nothing")

    try:
        forced = run_root(["sh", str(INSTALL_SH), "--user", ACCOUNT, "--helper", ctx.helper_copy, "--force"])
    finally:
        for target in (HELPER_PATH, PAM_FILE):
            ctx.backups.extend(path for path in glob.glob(target + ".bak-*") if path not in ctx.backups)
    check(forced.returncode == 0, "--force installs again", f"{forced.returncode}: {forced.stderr.strip()[-300:]}")
    for target, source in ((HELPER_PATH, ctx.helper_copy), (PAM_FILE, str(PAM_SOURCE))):
        backups = glob.glob(target + ".bak-*")
        good = len(backups) == 1 and sha256(backups[0]) == sha256(source)
        check(good, f"--force kept a .bak- copy of {target}", f"found {backups}")
        if backups:
            check(stat.S_IMODE(os.lstat(backups[0]).st_mode) == stat.S_IMODE(os.lstat(target).st_mode), f"the .bak- copy of {target} keeps its mode")
    check(snapshot() == before, "after --force the files, modes and owners are as before")
    reason = as_user(ctx, lambda: install_reason(ctx))
    check(reason is None, "check_install() still passes after --force", f"reason: {reason}")


def _mode_change(path: str, mode: int) -> Callable[[], None]:
    original = stat.S_IMODE(os.lstat(path).st_mode)
    os.chmod(path, mode)
    return lambda: os.chmod(path, original)


def _owner_change(path: str, uid: int) -> Callable[[], None]:
    info = os.lstat(path)
    os.chown(path, uid, -1)
    return lambda: os.chown(path, info.st_uid, info.st_gid)


def _move_away(path: str) -> Callable[[], None]:
    os.rename(path, path + ".away")
    return lambda: os.rename(path + ".away", path)


def _atomic_write(path: str, content: bytes, *, mode: int, uid: int, gid: int) -> None:
    """Writes a temporary file next to `path` and renames it over: no reader sees half a file."""
    temporary = path + ".systest-tmp"
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        os.write(descriptor, content)
        os.fchmod(descriptor, mode)
        os.fchown(descriptor, uid, gid)
    finally:
        os.close(descriptor)
    os.rename(temporary, path)


def _replace_content(path: str, content: bytes) -> Callable[[], None]:
    saved = pathlib.Path(path).read_bytes()
    info = os.lstat(path)
    mode, uid, gid = stat.S_IMODE(info.st_mode), info.st_uid, info.st_gid
    _atomic_write(path, content, mode=mode, uid=uid, gid=gid)
    return lambda: _atomic_write(path, saved, mode=mode, uid=uid, gid=gid)


def _tally_as_link() -> Callable[[], None]:
    os.rename(TALLY_DIR, TALLY_DIR + ".aside")
    os.symlink(TALLY_DIR + ".aside", TALLY_DIR)

    def restore() -> None:
        os.unlink(TALLY_DIR)
        os.rename(TALLY_DIR + ".aside", TALLY_DIR)

    return restore


#: (label, how to break it (returns the undo), a text the reason must contain). The first two are also the
#: breakages the template phase runs the CLI against.
def breakages(ctx: Ctx) -> list[tuple[str, Callable[[], Callable[[], None]], str]]:
    return [
        ("the PAM file is missing", lambda: _move_away(PAM_FILE), "/etc/pam.d/tess-lock: No such file"),
        ("the PAM file is group-writable", lambda: _mode_change(PAM_FILE, 0o664), "/etc/pam.d/tess-lock is writable by its group or by others"),
        ("the PAM file is world-writable", lambda: _mode_change(PAM_FILE, 0o666), "/etc/pam.d/tess-lock is writable by its group or by others"),
        ("the PAM file is owned by the account", lambda: _owner_change(PAM_FILE, ctx.uid), "/etc/pam.d/tess-lock is not owned by root"),
        ("the helper is group-writable", lambda: _mode_change(HELPER_PATH, 0o775), f"{HELPER_PATH} is writable by its group or by others"),
        ("the helper is owned by the account", lambda: _owner_change(HELPER_PATH, ctx.uid), f"{HELPER_PATH} is not owned by root"),
        ("the helper is missing", lambda: _move_away(HELPER_PATH), f"{HELPER_PATH}: No such file"),
        ("the helper's directory is group-writable", lambda: _mode_change(LIB_DIR, 0o775), f"{LIB_DIR} is writable by its group or by others"),
        ("the helper's directory is owned by the account", lambda: _owner_change(LIB_DIR, ctx.uid), f"{LIB_DIR} is not owned by root"),
        ("the tally directory has mode 0755", lambda: _mode_change(TALLY_DIR, 0o755), "must have mode 0700"),
        ("the tally directory is owned by root", lambda: _owner_change(TALLY_DIR, 0), "not owned by the user the locker runs as"),
        ("the tally directory is missing", lambda: _move_away(TALLY_DIR), f"{TALLY_DIR}: No such file"),
        ("the tally directory is a link", _tally_as_link, "not a real directory"),
        ("the helper's self-test fails", lambda: _replace_content(HELPER_PATH, b"#!/bin/sh\nexit 1\n"), "self-test failed (status 1)"),
        (
            "the PAM stack rejects the account",
            lambda: _replace_content(PAM_FILE, b"auth required pam_deny.so\naccount required pam_deny.so\n"),
            "pam_acct_mgmt returned",
        ),
    ]


def phase_negative(ctx: Ctx) -> None:
    baseline = snapshot()
    for label, make, expected in breakages(ctx):
        undo = make()
        try:
            reason = as_user(ctx, lambda: install_reason(ctx))
        finally:
            undo()
        check(reason is not None and expected in reason, f"check_install() refuses when {label}", f"expected {expected!r} in {reason!r}")
    check(snapshot() == baseline, "after every breakage the install is restored exactly (modes, owners, contents)")
    reason = as_user(ctx, lambda: install_reason(ctx))
    check(reason is None, "check_install() passes again after the restores", f"reason: {reason}")


def phase_template(ctx: Ctx) -> None:
    assert ctx.python is not None
    template = str(ROOT / "examples" / "tess_lock.py")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("WAYLAND", "DISPLAY", "TESS_LOCK_", "TESS_RE_PRIVATE", "TESS_RE_CI_SYSTEM"))}
    env.update(TESS_RE_PRIVATE_COMPOSITOR="1", PYTHONDONTWRITEBYTECODE="1")
    baseline = snapshot()
    for label, make, expected in breakages(ctx)[:2]:
        undo = make()
        try:
            done = subprocess.run(
                [ctx.python, template, "--lock", "--auth"], cwd=ROOT, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=240, check=False
            )
        finally:
            undo()
        check(done.returncode == 64, f"tess_lock.py --lock --auth exits 64 when {label}", f"exit {done.returncode}: {done.stderr.strip()[-400:]}")
        check("install check failed, nothing was locked" in done.stderr, f"...and says 'install check failed, nothing was locked' ({label})", done.stderr.strip()[-400:])
        check(expected in done.stderr, f"...with the reason ({label})", done.stderr.strip()[-400:])
        check("locked" not in done.stdout.split(), f"...and nothing was locked ({label})", done.stdout.strip()[-200:])
    check(snapshot() == baseline, "the PAM file and the install are restored after the template runs")


def phase_hostile(ctx: Ctx) -> None:
    good = ctx.good

    def run() -> dict[str, Any]:
        out: dict[str, Any] = {}
        out["control"] = raw_attempt(good)
        out["env_ld"] = raw_attempt(good, env={"LD_LIBRARY_PATH": "/nonexistent-tess-lock", "LANG": "C"})
        out["env_pam"] = raw_attempt(good, env={"PAM_SERVICE": "login", "PAM_USER": "root"})
        out["argv_service"] = raw_attempt(good, argv=[HELPER_PATH, "--service", "login"])
        out["argv_user"] = raw_attempt(good, argv=[HELPER_PATH, "root"])
        out["argv_selftest_extra"] = raw_attempt(good, argv=[HELPER_PATH, "--selftest", "x"])
        out["selftest_clean"] = selftest_as_user({})
        out["selftest_env"] = selftest_as_user({"FOO": "1"})
        raw = spawn_raw([HELPER_PATH], {})
        status: dict[str, str] = {}
        hidden = False
        end = time.monotonic() + 5.0
        while time.monotonic() < end:
            status = proc_status(raw.pid)
            # Not dumpable: the same account may not open the helper's memory (ptrace access denied), where
            # it could before the helper ran prctl (an exec'd, dumpable process of the same uid).
            try:
                with open(f"/proc/{raw.pid}/mem", "rb"):
                    hidden = False
            except PermissionError:
                hidden = True
            except OSError:
                hidden = False
            if hidden and status.get("NoNewPrivs"):
                break
            time.sleep(0.05)
        out["status"] = {key: status.get(key, "") for key in ("NoNewPrivs", "Uid", "Gid", "CapEff", "CapPrm", "State")}
        out["hidden"] = hidden
        raw.sock.close()  # end of file instead of a frame
        out["eof"] = finish_raw(raw)[0]
        return out

    got = as_user(ctx, run)
    uid = ctx.uid
    check(got["control"] == [0, "a5"], "control: the harness with an empty environment and no arguments accepts the right password (0xA5, exit 0)", str(got["control"]))
    for name, label in (
        ("env_ld", "an environment with LD_LIBRARY_PATH"),
        ("env_pam", "an environment naming another PAM service and user"),
        ("argv_service", "arguments naming another service"),
        ("argv_user", "an argument naming root"),
        ("argv_selftest_extra", "--selftest with an extra argument"),
    ):
        check(got[name] == [2, ""], f"the helper refuses {label}: exit 2, no byte, even with the right password framed", str(got[name]))
    check(got["selftest_clean"][0] == 0 and "configuration present and loadable" in got["selftest_clean"][1], "--selftest with an empty environment passes as the account", str(got["selftest_clean"]))
    check(got["selftest_env"][0] == 2 and "environment is not empty" in got["selftest_env"][1], "--selftest with an environment refuses (exit 2)", str(got["selftest_env"]))
    status = got["status"]
    check(status["NoNewPrivs"] == "0", "the helper process does not have no_new_privs (PAM's unix_chkpwd can work)", str(status))
    ids = status["Uid"].split()
    gids = status["Gid"].split()
    check(ids == [str(uid)] * 4 and gids == [str(ctx.gid)] * 4, "the helper runs as the account, not root (real, effective, saved and fs ids)", f"{ids} {gids}")
    for key in ("CapEff", "CapPrm"):
        check(status[key] != "" and status[key].strip("0") == "", f"the helper has no capabilities ({key})", str(status))
    check(bool(got["hidden"]), "the helper is not dumpable (its own account cannot open /proc/PID/mem)")
    check(got["eof"] == 2, "a helper whose socket closes before a frame is unavailable (exit 2)", str(got["eof"]))


def phase_kill(ctx: Ctx) -> None:
    def run() -> dict[str, Any]:
        out: dict[str, Any] = {}
        lockauth = ctx.lockauth

        # Killed while armed (blocked on the password socket), then the password arrives.
        round_ = Round(lockauth)
        os.kill(round_.pid, signal.SIGKILL)
        round_.send(ctx.good)
        round_.submit()
        out["armed"] = list(round_.result())

        # Killed in the middle of a frame (a header promising ten bytes, three of them sent).
        round_ = Round(lockauth)
        round_.send(None)
        round_.submit()
        time.sleep(0.3)
        os.kill(round_.pid, signal.SIGKILL)
        out["partial"] = list(round_.result())

        # Killed while PAM works on a wrong password (PAM delays a failure, which leaves a window).
        round_ = Round(lockauth)
        round_.send(ctx.bad)
        round_.submit()
        time.sleep(0.5)
        early = round_.poll()
        if early is not None:
            out["inside_pam"] = ["early", early[0]]
            round_.close()
        else:
            os.kill(round_.pid, signal.SIGKILL)
            out["inside_pam"] = list(round_.result())

        # A silent helper: the answer's clock runs out and the helper is killed and reaped.
        round_ = Round(lockauth, timeout=1.0)
        pid = round_.pid
        round_.submit()
        out["timeout"] = list(round_.result(wait=10.0))
        try:
            os.kill(pid, 0)
            out["timeout_gone"] = False
        except ProcessLookupError:
            out["timeout_gone"] = True

        # The three infrastructure failures make the locker say "unavailable"; one success resets it.
        throttle = lockauth.Throttle(first=1.0)
        for name in ("armed", "partial", "timeout"):
            throttle.record(out[name][0])
        out["throttle_unavailable"] = throttle.unavailable

        # A later correct attempt still works.
        out["after"] = attempts(ctx, ["good"])[0][:2]
        throttle.record("ok")
        out["throttle_reset"] = not throttle.unavailable and throttle.failures == 0
        try:
            os.waitpid(-1, os.WNOHANG)
            out["children_left"] = True
        except ChildProcessError:
            out["children_left"] = False
        return out

    got = as_user(ctx, run)
    for name, label in (("armed", "killed while it waits for the password"), ("partial", "killed in the middle of the frame")):
        outcome, detail = got[name]
        check(outcome == "unavailable" and detail.startswith("exit -9"), f"a helper {label} is unavailable, never ok", str(got[name]))
    outcome, detail = got["inside_pam"]
    if outcome == "early":
        skip("helper killed while PAM works", f"the helper answered ({detail}) before the kill: PAM left no failure-delay window on this system; killed-while-armed and mid-frame are still asserted")
    else:
        check(outcome == "unavailable" and detail.startswith("exit -9"), "a helper killed while PAM works on a wrong password is unavailable, not denied", str(got["inside_pam"]))
    check(got["timeout"] == ["unavailable", "timeout"], "a silent helper times out as unavailable", str(got["timeout"]))
    check(bool(got["timeout_gone"]), "the timed-out helper was killed and reaped")
    check(bool(got["throttle_unavailable"]), "three unavailable outcomes in a row make the locker say 'authentication unavailable'")
    check(got["after"] == ["ok", "authenticated"], "after the kills a correct attempt still works (0xA5, exit 0)", str(got["after"]))
    check(bool(got["throttle_reset"]), "a success resets the locker's failure state")
    check(not got["children_left"], "no helper process is left behind")
    faillock_reset()


def phase_pam(ctx: Ctx) -> None:
    faillock_reset()
    def raw_good() -> list[Any]:
        return raw_attempt(ctx.good)

    def raw_bad() -> list[Any]:
        return raw_attempt(ctx.bad)

    # The right password: exactly the byte 0xA5 and exit 0, through the packaged stack and pam_unix, as an ordinary user.
    check(as_user(ctx, raw_good) == [0, "a5"], "right password, raw helper: exactly byte 0xA5 and exit 0 (pam_unix via unix_chkpwd as an ordinary user)")
    first = as_user(ctx, lambda: attempts(ctx, ["good"]))[0]
    check(first[:2] == ["ok", "authenticated"], "right password through lockauth.Attempt: ok", str(first))

    # A wrong one: refused, nothing written; counted in the private directory only.
    check(as_user(ctx, raw_bad) == [1, ""], "wrong password, raw helper: exit 1 and no byte")
    listing = subprocess.run(["ls", "-la", "/run/faillock", "/var/run/faillock"], capture_output=True, text=True, check=False)
    check(not os.path.exists(f"/run/faillock/{ACCOUNT}"), "no tally file was created in /run/faillock", listing.stdout + listing.stderr)
    count = faillock_count(private=True)
    check(count == 1, "the failure is counted in the private tally directory", f"count {count}")
    check(faillock_count(private=False) == 0, "the system's own failure counter (faillock --user NAME) stays 0")

    # The locker's wait grows with each failure; the stack counts on its own; the right password after four wrong ones works.
    waited = time.monotonic()
    result = as_user(ctx, lambda: throttled_failures(ctx, 3))
    check(result["outcomes"] == ["denied"] * 3, "three more wrong passwords are denied (refused)", str(result))
    check(result["delays"] == [0.25, 0.5, 1.0], "the locker's wait doubles after each failure (0.25, 0.5, 1.0 s here)", str(result["delays"]))
    check(time.monotonic() - waited >= 1.75, "the waits really took their time")
    count = faillock_count(private=True)
    check(count == 4, "four failures are counted in the private directory", f"count {count}")
    check(faillock_count(private=False) == 0, "the system counter is still 0 after four failures")
    outcome = as_user(ctx, lambda: throttle_resets_on_success(ctx))
    check(
        outcome["failures_before"] == 3 and outcome["good"] == "ok" and outcome["after"] == 0.0 and outcome["failures"] == 0,
        "a success resets the locker's wait",
        str(outcome),
    )
    check(faillock_count(private=True) == 0, "the right password after failures works and resets the private counter")

    # Five wrong passwords lock the account (deny=5); the right one stays denied until unlock_time or a root reset.
    results = as_user(ctx, lambda: attempts(ctx, ["bad"] * DENY))
    last_failure = time.monotonic()
    check([r[0] for r in results] == ["denied"] * DENY, "five wrong passwords are denied", str(results))
    count = faillock_count(private=True)
    check(count == DENY, "five failures are counted in the private directory", f"count {count}")
    check(faillock_count(private=False) == 0, "the system counter is 0 after the lockout")
    check(as_user(ctx, raw_good) == [1, ""], "locked out: the RIGHT password is denied (exit 1, no byte)")
    locked = as_user(ctx, lambda: attempts(ctx, ["good"]))[0]
    check(locked[0] == "denied", "locked out: the RIGHT password through lockauth.Attempt is denied, not ok", str(locked))
    check(faillock_count(private=True) == DENY, "attempts while locked do not add failures")
    until = last_failure + UNLOCK_TIME - 20
    time.sleep(max(0.0, until - time.monotonic()))
    check(as_user(ctx, raw_good) == [1, ""], f"still locked out {UNLOCK_TIME - 20} s after the fifth failure")
    until = last_failure + UNLOCK_TIME + 5
    time.sleep(max(0.0, until - time.monotonic()))
    check(as_user(ctx, raw_good) == [0, "a5"], f"after unlock_time ({UNLOCK_TIME} s) the right password works again (exactly 0xA5, exit 0)")
    check(faillock_count(private=True) == 0, "the success after the lockout reset the private counter")

    # The documented recovery: root resets the private counter.
    as_user(ctx, lambda: attempts(ctx, ["bad"] * DENY))
    check(as_user(ctx, raw_good) == [1, ""], "locked out again: the right password is denied")
    faillock_reset()
    check(faillock_count(private=True) == 0, "faillock --dir /var/lib/tess-lock/faillock --user NAME --reset clears the lockout")
    check(as_user(ctx, raw_good) == [0, "a5"], "after the root reset the right password works")
    check(faillock_count(private=False) == 0, "the system counter was never touched")


# -- main ----------------------------------------------------------------------------------------------------------


def _remove(path: str) -> str | None:
    """Removes one exact path (a file, a link or a directory tree); a reason when it cannot."""
    try:
        if os.path.islink(path) or os.path.isfile(path):
            os.unlink(path)
        elif os.path.isdir(path):
            shutil.rmtree(path)
    except OSError as why:
        return f"{path}: {why.strerror}"
    return None


def cleanup(ctx: Ctx | None, work: str | None) -> list[str]:
    """Removes the account and what the test installed, by exact name: the installed files, the `.bak-`
    names recorded after `--force`, the few names a breakage or the installer may leave (`.away`, `.aside`,
    `.new`, `.systest-tmp`), the tally directory, then the two empty directories. Returns what could not
    be removed. The guard saw none of these names before the run, so none of them is anyone else's."""
    left: list[str] = []
    if ctx is not None and ctx.install_started:
        names = [PAM_FILE, HELPER_PATH, *ctx.backups]
        for base in (PAM_FILE, HELPER_PATH, TALLY_DIR):
            names.extend(base + suffix for suffix in (".away", ".aside", ".new", ".systest-tmp"))
        names.append(TALLY_DIR)
        for path in names:
            problem = _remove(path)
            if problem:
                left.append(problem)
        for directory in (LIB_DIR, STATE_DIR):
            try:
                if os.path.lexists(directory):
                    os.rmdir(directory)
            except OSError as why:
                left.append(f"{directory}: {why.strerror} (unexpected content: {sorted(os.listdir(directory))[:5]})")
    if _account_exists():
        run_root(["userdel", "-f", ACCOUNT])
        if _account_exists():
            left.append(f"the account {ACCOUNT} still exists")
        else:
            run_root(["groupdel", ACCOUNT])  # a no-op when userdel already removed the group
    if work:
        shutil.rmtree(work, ignore_errors=True)
    return left


def create_account(ctx_password: bytes) -> tuple[int, int]:
    done = run_root(["useradd", "--no-create-home", "--shell", "/usr/sbin/nologin", ACCOUNT])
    if done.returncode != 0:
        raise SystemTestError(f"useradd failed ({done.returncode}): {done.stderr.strip()[-300:]}")
    done = run_root(["chpasswd"], input_text=f"{ACCOUNT}:{ctx_password.decode()}\n")
    if done.returncode != 0:
        raise SystemTestError(f"chpasswd failed ({done.returncode}): {done.stderr.strip()[-300:]}")
    info = pwd.getpwnam(ACCOUNT)
    return info.pw_uid, info.pw_gid


def floor_problems(passed_by_phase: Mapping[str, int], phases: Sequence[str]) -> list[str]:
    """One line per requested phase whose passed assertions are below its floor (a phase that never ran has 0)."""
    return [
        f"phase {name}: {passed_by_phase.get(name, 0)} assertions passed, the floor is {PHASE_FLOORS[name]}"
        for name in phases
        if passed_by_phase.get(name, 0) < PHASE_FLOORS[name]
    ]


PHASE_FUNCTIONS: dict[str, Callable[[Ctx], None]] = {
    "install": phase_install,
    "negative": phase_negative,
    "template": phase_template,
    "hostile": phase_hostile,
    "kill": phase_kill,
    "pam": phase_pam,
}


def main(argv: Sequence[str], env: Mapping[str, str] | None = None) -> int:
    args = parse_args(argv)
    problems = guard_problems(env=os.environ if env is None else env, euid=os.geteuid(), **system_facts())
    if problems:
        print("ci_lock_system_test: refusing to run:", file=sys.stderr)
        for line in problems:
            print(f"  - {line}", file=sys.stderr)
        return 2
    os.environ["PATH"] = "/usr/sbin:/usr/bin:/sbin:/bin"  # useradd, faillock and runuser live in sbin
    helper = pathlib.Path(args.helper)
    if not (helper.is_file() and os.access(helper, os.X_OK)):
        print(f"ci_lock_system_test: {helper} is not an executable file (cargo build --release -p lock-auth)", file=sys.stderr)
        return 2
    fatal, impossible = environment_problems()
    if fatal:
        for line in fatal:
            say(f"FAIL  test setup: {line}")
        return 1
    if impossible:
        say("SKIP  THE WHOLE SYSTEM TEST: PAM's unix_chkpwd cannot work for an ordinary user in this container, so no real")
        say("SKIP  password can be checked (install.sh's own --selftest would fail too). Reasons:")
        for line in impossible:
            say(f"SKIP    - {line}")
        say("SKIPPED: everything. The real-root, real-PAM proof did NOT run in this job.")
        allowed = (os.environ if env is None else env).get("TESS_RE_CI_SYSTEM_ALLOW_SKIP") == "1"
        say(
            "exit 0: TESS_RE_CI_SYSTEM_ALLOW_SKIP=1 allows the skip"
            if allowed
            else "exit 3: a skipped proof is not a pass (set TESS_RE_CI_SYSTEM_ALLOW_SKIP=1 to allow it)"
        )
        return 0 if allowed else 3

    passed_by_phase: dict[str, int] = {}
    work: str | None = None
    ctx: Ctx | None = None
    signal.signal(signal.SIGTERM, _raise_interrupted)
    signal.signal(signal.SIGINT, _raise_interrupted)
    try:
        work = tempfile.mkdtemp(prefix="tess-lock-systest-")
        os.chmod(work, 0o755)
        copy = os.path.join(work, "tess-lock-auth")
        shutil.copy2(helper, copy)
        os.chmod(copy, 0o755)
        good = secrets.token_urlsafe(24).encode()
        bad = secrets.token_urlsafe(18).encode()
        ctx = Ctx(load_lockauth(), copy, work, -1, -1, os.path.abspath(args.python) if args.python else None, good=good, bad=bad)
        ctx.uid, ctx.gid = create_account(good)
        say(f"account {ACCOUNT} created (uid {ctx.uid}, gid {ctx.gid}); phases: {', '.join(args.phases)}")
        for name in args.phases:
            say(f"--- phase {name}")
            failed_before = len(REPORT.failed)
            passed_before = REPORT.passed
            try:
                PHASE_FUNCTIONS[name](ctx)
            except SystemTestError as why:
                REPORT.failed.append(f"phase {name} aborted")
                say(f"FAIL  phase {name} aborted: {why}")
            except Exception:
                REPORT.failed.append(f"phase {name} crashed")
                say(f"FAIL  phase {name} crashed: {traceback.format_exc()[-1500:]}")
            passed_by_phase[name] = REPORT.passed - passed_before
            if name == "install" and len(REPORT.failed) > failed_before:
                break
    except Interrupted as why:
        REPORT.failed.append(f"interrupted by {why}")
        say(f"FAIL  interrupted by {why}: cleaning up")
    except Exception:
        REPORT.failed.append("setup crashed")
        say(f"FAIL  setup crashed: {traceback.format_exc()[-1500:]}")
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)  # nothing may cut the cleanup short
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        left = cleanup(ctx, work)
        for line in left:
            REPORT.failed.append(f"cleanup: {line}")
            say(f"FAIL  cleanup: {line}")
    for line in floor_problems(passed_by_phase, args.phases):
        REPORT.failed.append(f"assertion floor: {line}")
        say(f"FAIL  assertion floor: {line}")
    say("assertions passed per phase: " + ", ".join(f"{name} {passed_by_phase.get(name, 0)} (floor {PHASE_FLOORS[name]})" for name in args.phases))
    say(f"system test: {REPORT.passed} passed, {len(REPORT.failed)} failed, {len(REPORT.skipped)} skipped")
    for line in REPORT.skipped:
        say(f"SKIPPED: {line}")
    return 1 if REPORT.failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
