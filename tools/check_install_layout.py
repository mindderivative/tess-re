#!/usr/bin/env python3
"""Checks the install layout and the install check, as an ordinary user (no root).

    python3 tools/check_install_layout.py

Runs `packaging/tess-lock/install.sh --destdir TMP` with a dummy helper and asserts the layout and
modes (helper 0755, PAM file 0644, tally directory 0700, the directories 0755), that a second run
refuses to overwrite and `--force` keeps a copy; then runs `lockauth.check_install` on that layout
and on each way of breaking it (helper missing, not executable, group-writable; PAM file missing or
group-writable; tally directory missing, wrong mode, a link, or owned by someone else; a writable
parent; a helper whose self-test fails) and requires a reason every time.

**What this cannot prove.** It runs as you, not root: the "root-owned" rule is exercised with a
fake predicate (`lockauth._TRUSTED_UID` set to your uid and `_CHAIN_ROOT` set to the temporary
directory, both private test hooks that shipped code never assigns), so it says nothing about real
root ownership of `/usr/lib/tess-lock` or `/etc/pam.d`, about the real PAM stack, or about the real
helper. The real-root, real-PAM proof is `tools/ci_lock_system_test.py`, which runs in CI as root in
the job container with a throwaway account. What remains unproven by any CI check, and is the owner's
on a real machine: the owner's own PAM stack and account, keyboard layout, and a real session.
"""

from __future__ import annotations

import getpass
import importlib.util
import os
import pathlib
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
INSTALL = ROOT / "packaging" / "tess-lock" / "install.sh"


def load_lockauth():
    """`tess_re/lockauth.py` by path: it needs only the standard library (the extension module is
    not built in the lint job)."""
    spec = importlib.util.spec_from_file_location("lockauth_under_test", ROOT / "python" / "tess_re" / "lockauth.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def mode_of(path: pathlib.Path) -> int:
    return stat.S_IMODE(path.lstat().st_mode)


def install(dest: pathlib.Path, helper: pathlib.Path, *extra: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["sh", str(INSTALL), "--destdir", str(dest), "--user", getpass.getuser(), "--helper", str(helper), *extra],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )


def layout_problems(dest: pathlib.Path, helper: pathlib.Path) -> list[str]:
    problems: list[str] = []
    first = install(dest, helper)
    if first.returncode != 0:
        return [f"install.sh --destdir failed: {first.returncode}: {first.stderr.strip()}"]
    expected = {
        "usr/lib/tess-lock/tess-lock-auth": 0o755,
        "etc/pam.d/tess-lock": 0o644,
        "var/lib/tess-lock/faillock": 0o700,
        "usr/lib/tess-lock": 0o755,
        "var/lib/tess-lock": 0o755,
    }
    for relative, mode in expected.items():
        path = dest / relative
        if not path.exists() and not path.is_symlink():
            problems.append(f"{relative} was not installed")
        elif mode_of(path) != mode:
            problems.append(f"{relative} has mode {mode_of(path):04o}, expected {mode:04o}")
    if (dest / "var/lib/tess-lock/faillock").is_symlink() or not (dest / "var/lib/tess-lock/faillock").is_dir():
        problems.append("the tally directory is not a real directory")
    if (dest / "usr/lib/tess-lock/tess-lock-auth").read_bytes() != helper.read_bytes():
        problems.append("the installed helper is not the one given")
    if "uninstall" not in first.stdout.lower():
        problems.append("the uninstall steps are not printed")
    second = install(dest, helper)
    if second.returncode == 0 or "already exists" not in second.stderr:
        problems.append("a second install must refuse to overwrite")
    forced = install(dest, helper, "--force")
    if forced.returncode != 0 or not list((dest / "usr/lib/tess-lock").glob("tess-lock-auth.bak-*")):
        problems.append(f"--force must succeed and keep a copy: {forced.returncode} {forced.stderr.strip()}")
    for stale in list((dest / "usr/lib/tess-lock").glob("*.bak-*")) + list((dest / "etc/pam.d").glob("*.bak-*")):
        stale.unlink()
    return problems


def install_check_problems(dest: pathlib.Path) -> list[str]:
    """`lockauth.check_install` on the layout, with the fake-root hooks, and on each breakage."""
    problems: list[str] = []
    lockauth = load_lockauth()
    lockauth.HELPER_PATH = str(dest / "usr/lib/tess-lock/tess-lock-auth")
    lockauth.PAM_FILE = str(dest / "etc/pam.d/tess-lock")
    lockauth.TALLY_DIR = str(dest / "var/lib/tess-lock/faillock")
    lockauth._TRUSTED_UID = os.getuid()
    lockauth._CHAIN_ROOT = str(dest)
    helper = pathlib.Path(lockauth.HELPER_PATH)
    pam = pathlib.Path(lockauth.PAM_FILE)
    tally = pathlib.Path(lockauth.TALLY_DIR)
    lib = helper.parent
    state = lib.parent

    baseline = lockauth.check_install()
    if baseline is not None:
        return [f"the freshly installed layout fails check_install: {baseline}"]

    def expect(name: str, wanted: str, undo) -> None:
        reason = lockauth.check_install()
        undo()
        if reason is None:
            problems.append(f"{name}: check_install accepted it")
        elif wanted not in reason:
            problems.append(f"{name}: the reason {reason!r} does not mention {wanted!r}")
        if lockauth.check_install() is not None:
            problems.append(f"{name}: the layout was not restored")

    def chmod(path: pathlib.Path, mode: int):
        before = mode_of(path)
        path.chmod(mode)
        return lambda: path.chmod(before)

    def move(path: pathlib.Path):
        aside = path.with_name(path.name + ".aside")
        path.rename(aside)
        return lambda: aside.rename(path)

    expect("helper not executable", "not executable", chmod(helper, 0o644))
    expect("helper group-writable", "writable", chmod(helper, 0o775))
    expect("helper directory group-writable", "writable", chmod(lib, 0o775))
    expect("helper missing", "No such file", move(helper))
    expect("pam file group-writable", "writable", chmod(pam, 0o664))
    expect("pam file missing", "No such file", move(pam))
    expect("tally directory mode", "0700", chmod(tally, 0o755))
    expect("tally directory group-writable parent", "writable", chmod(state, 0o775))
    expect("tally directory missing", "No such file", move(tally))

    aside = tally.with_name("elsewhere")
    aside.mkdir(mode=0o700)
    tally.rename(tally.with_name("faillock.aside"))
    tally.symlink_to(aside)
    expect("tally directory is a link", "not a real directory", lambda: (tally.unlink(), tally.with_name("faillock.aside").rename(tally), aside.rmdir()))

    real_owner = lockauth._owner_uid
    lockauth._owner_uid = lambda: os.getuid() + 1
    expect("tally directory owned by someone else", "not owned", lambda: setattr(lockauth, "_owner_uid", real_owner))

    original = helper.read_text()
    helper.write_text("#!/bin/sh\nexit 1\n")
    helper.chmod(0o755)
    expect("self-test fails", "self-test failed", lambda: helper.write_text(original))
    return problems


def main() -> int:
    if not INSTALL.exists():
        print(f"{INSTALL}: missing")
        return 1
    with tempfile.TemporaryDirectory(prefix="tess-lock-layout-") as tmp:
        base = pathlib.Path(os.path.realpath(tmp))
        dest = base / "root"
        dest.mkdir(mode=0o755)
        dummy = base / "dummy-helper"
        dummy.write_text("#!/bin/sh\nexit 0\n")
        dummy.chmod(0o755)
        problems = layout_problems(dest, dummy)
        if not problems:
            problems = install_check_problems(dest)
        shutil.rmtree(base, ignore_errors=True)
    for line in problems:
        print(line)
    print(f"install layout check: {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
