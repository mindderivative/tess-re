"""`tools/check_lock_auth.py`: it passes on the tree, and each rule fails when its line is broken.

Every mutation is made on a temporary copy of just the files the script reads; a rule that no
mutation can trip is a rule that checks nothing.
"""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("check_lock_auth", ROOT / "tools" / "check_lock_auth.py")
assert spec is not None and spec.loader is not None
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

COPIED = [
    "crates/lock-auth/Cargo.toml",
    ".forgejo/workflows/ci.yml",
    "packaging/tess-lock/install.sh",
    "examples/tess_lock.py",
]


@pytest.fixture
def tree(tmp_path: Path) -> Path:
    for relative in COPIED:
        (tmp_path / relative).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(ROOT / relative, tmp_path / relative)
    shutil.copytree(ROOT / "crates" / "lock-auth" / "src", tmp_path / "crates" / "lock-auth" / "src")
    shutil.copytree(ROOT / "python", tmp_path / "python", ignore=shutil.ignore_patterns("*.so", "__pycache__"))
    return tmp_path


def mutate(tree: Path, relative: str, old: str, new: str) -> None:
    path = tree / relative
    text = path.read_text()
    assert old in text, f"{relative}: {old!r} is not there"
    path.write_text(text.replace(old, new, 1))


def problems(tree: Path) -> str:
    return "\n".join(check.problems_of(tree))


def test_the_tree_passes():
    assert check.problems_of(ROOT) == []


SRC = "crates/lock-auth/src/"
LOCKAUTH = "python/tess_re/lockauth.py"
TEMPLATE = "examples/tess_lock.py"


@pytest.mark.parametrize(
    ("relative", "old", "new", "expected"),
    [
        # one pam_authenticate call site
        (SRC + "libpam.rs", "let acct_mgmt =", "let _again = unsafe { (self.authenticate)(handle, 0) };\n        let acct_mgmt =", "one call site"),
        # the byte: written once, in the success arm only
        (SRC + "attempt.rs", "Verdict::Denied => EXIT_DENIED,", "Verdict::Denied => { let _ = result.write_all(&[RESULT_BYTE]); EXIT_DENIED }", "RESULT_BYTE must appear twice"),
        (SRC + "attempt.rs", "pub const RESULT_BYTE: u8 = 0xA5;", "pub const RESULT_BYTE: u8 = 0xA5;\npub const OTHER: u8 = 0xA5;", "however spelled"),
        (SRC + "attempt.rs", "            .write_all(&[RESULT_BYTE])\n            .and_then(|()| result.flush())", "            .flush()\n            .and_then(|()| result.flush())", "Verdict::Granted arm"),
        # no input but the frame and the one flag
        (SRC + "sys.rs", "pub fn clear_environment() {", "pub fn clear_environment() {\n    let _ = std::env::var(\"PAM_SERVICE_OVERRIDE\");", "environment"),
        (SRC + "sys.rs", "pub fn new_session() {", "pub fn new_session() {\n    let _ = unsafe { libc::getenv(c\"X\".as_ptr()) };", "environment"),
        (SRC + "main.rs", '(Some(flag), None) if flag == "--selftest"', '(Some(flag), None) if flag == "--selftest" || flag == "--service"', "only flag is --selftest"),
        (SRC + "main.rs", "let mut arguments = std::env::args_os().skip(1);", "let mut arguments = std::env::args_os().skip(1);\n    let _more = std::env::args_os().count();", "arguments may be read once"),
        (SRC + "libpam.rs", "let outcome = steps(self, handle);", "let outcome = steps(self, handle);\n        let _ = pam_set_item;", "pam_set_item"),
        (SRC + "pam.rs", 'pub const SERVICE: &CStr = c"tess-lock";', 'pub const SERVICE: &CStr = c"tess-lock";\npub const OTHER: &CStr = c"tess-lock";', "service name"),
        (SRC + "sys.rs", "pub fn harden() -> io::Result<()> {", "pub fn harden() -> io::Result<()> {\n    let _ = libc::PR_SET_NO_NEW_PRIVS;", "no_new_privs"),
        (SRC + "sys.rs", "pub fn new_session() {", "pub fn new_session() {\n    let _decimal: u8 = 165;", "however spelled"),
        (SRC + "sys.rs", "pub fn new_session() {", "pub fn new_session() {\n    let _binary: u8 = 0b1010_0101;", "however spelled"),
        (SRC + "sys.rs", "pub fn new_session() {", "pub fn new_session() {\n    let _octal = 0o245u8;", "however spelled"),
        (SRC + "main.rs", "fn attempt() -> u8 {", "fn more() -> usize {\n    std::env::vars_os().count()\n}\n\nfn attempt() -> u8 {", "environment may be listed once"),
        # the confdir feature stays out of the installed binary
        (SRC + "libpam.rs", "const MAX_MESSAGES: c_int = 32;", 'const MAX_MESSAGES: c_int = 32;\nconst LEAK: &str = "pam_start_confdir";', "outside libpam_confdir.rs"),
        (SRC + "lib.rs", '#[cfg(feature = "confdir-tests")]\npub mod libpam_confdir;', "pub mod libpam_confdir;", "mounted under"),
        ("crates/lock-auth/Cargo.toml", "[features]", '[features]\ndefault = ["confdir-tests"]', "no default feature"),
        ("crates/lock-auth/Cargo.toml", 'libc = "0.2"', 'libc = "0.2"\nzeroize = "1"', "only dependency is libc"),
        (".forgejo/workflows/ci.yml", "      - name: Build workspace", "      - name: Oops\n        run: cargo build --release -p lock-auth --features confdir-tests\n      - name: Build workspace", "never be built into an installable binary"),
        ("packaging/tess-lock/install.sh", "id \"$user\" >/dev/null", "cargo build --features confdir-tests\nid \"$user\" >/dev/null", "must not name the confdir-tests"),
        # the Python side
        (TEMPLATE, "def build_window(", 'lockauth.HELPER_PATH = "/tmp/helper"\n\n\ndef build_window(', "assigned only once each"),
        (TEMPLATE, "def preflight_or_exit() -> None:", "def preflight_or_exit(helper: str = '') -> None:", "assigned only once each"),
        (LOCKAUTH, "def _above(", 'TALLY_DIR = "/tmp/tally"\n\n\ndef _above(', "assigned only once each"),
        (TEMPLATE, "def build_window(", 'lockauth._CHAIN_ROOT = "/tmp"\n\n\ndef build_window(', "assigned only once each"),
        (TEMPLATE, "def build_window(", 'lockauth._owner_uid = lambda: 0\n\n\ndef build_window(', "assigned only once each"),
        (TEMPLATE, "def build_window(", 'async def sneaky(lock):\n    lock.unlock()\n\n\ndef build_window(', "`.unlock` may be named once"),
        (TEMPLATE, "def build_window(", 'def sneaky(lock):\n    getattr(lock, "unlock")()\n\n\ndef build_window(', "`.unlock` may be named once"),
        (TEMPLATE, "def build_window(", 'def sneaky(lock):\n    return lock.unlock\n\n\ndef build_window(', "`.unlock` may be named once"),
        (LOCKAUTH, "def _above(", 'setattr(sys.modules[__name__], "HELPER_PATH", "/x")\n\n\ndef _above(', "assigned only once each"),
        (LOCKAUTH, "def _above(", 'HELPER_PATH = os.environ.get("X", HELPER_PATH)\n\n\ndef _above(', "lockauth.py"),
        (LOCKAUTH, "    path = HELPER_PATH\n", '    path = os.environ.get("TESS_LOCK_HELPER", HELPER_PATH)\n', "reads the environment"),
        (TEMPLATE, "    for name in (\"TESS_RE_KEYLOG\", \"TESS_RE_A11Y_LOG\"):", "    for name in (\"TESS_RE_KEYLOG\",):", "scrub_environment must remove"),
        (TEMPLATE, "def harden() -> None:", "PR_SET_NO_NEW_PRIVS = 38\n\n\ndef harden() -> None:", "PR_SET_NO_NEW_PRIVS"),
        (TEMPLATE, 'locked() -> None:\n        report("locked")', 'locked() -> None:\n        lock.unlock()\n        report("locked")', "`.unlock` may be named once"),
        (TEMPLATE, 'if outcome == "ok":', 'if outcome != "denied":', "inside `if outcome"),
        (TEMPLATE, 'release(lock, "dev_timer")', 'release(lock, "auth")', "release() must be called with"),
        (TEMPLATE, "            preflight_or_exit()\n", "            pass\n", "run_locker must call"),
    ],
)
def test_each_rule_fails_when_its_line_is_broken(tree, relative, old, new, expected):
    mutate(tree, relative, old, new)
    found = problems(tree)
    assert expected in found, found


def test_a_second_unlock_call_in_release_is_still_one_too_many(tree):
    mutate(tree, TEMPLATE, "        lock.unlock()\n    except Exception as error:", "        lock.unlock()\n        lock.unlock()\n    except Exception as error:")
    assert "`.unlock` may be named once" in problems(tree)


def test_production_code_after_the_test_modules_is_refused(tree):
    path = tree / SRC / "attempt.rs"
    path.write_text(path.read_text() + "\npub fn after_the_tests() -> u8 {\n    0\n}\n")
    assert "not a test module" in problems(tree)
