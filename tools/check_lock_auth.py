#!/usr/bin/env python3
"""Checks the rules of the lock screen's authentication path.

    python3 tools/check_lock_auth.py [ROOT]

A lint, a second net beside the tests: the boundaries are the helper's own structure
(`crates/lock-auth`), the unit and real-libpam tests, and the template's one `release`. This script
catches the ways a later change could go around them by accident. Rust files are read as whole texts
with comments removed and their `#[cfg(test)]` tails cut; Python files are parsed.
What no lint can show (the real-root, real-PAM proof) is `tools/ci_lock_system_test.py`, which runs in CI.

The helper (`crates/lock-auth/src`, production code):

* one `pam_authenticate` call site, in `libpam.rs`;
* the byte `0xA5` is written once, in the `Verdict::Granted` arm of `run_attempt`, and no other
  write to a descriptor exists (`write_all`, `.write(`, `libc::write`), and the value 165 exists once,
  however spelled (`0xA5`, `165`, `0b10100101`, `0o245`);
* nothing but `#[cfg(test)]` modules follows the first test module of a file (production code after
  it would escape these checks);
* no environment input (`getenv`, `env::var`, `var_os`, `env::vars`, `set_var`), the only argument
  read is `std::env::args_os` once in `main.rs` and the only flag is `--selftest`;
* no `pam_set_item`, no `PAM_SERVICE`: the service is the one constant `c"tess-lock"`, defined once;
* no `no_new_privs` (it stops PAM's setuid `unix_chkpwd`) and no `mlockall`;
* `pam_start_confdir` exists only in `libpam_confdir.rs`, which `lib.rs` mounts under
  `#[cfg(feature = "confdir-tests")]`; the feature is never default; CI never builds with it
  (`cargo build`, `--release`) and the installer never names it;
* the only dependency is `libc` (dev: `tempfile`).

The Python side (`python/`, `examples/`):

* `HELPER_PATH`, `PAM_FILE`, `TALLY_DIR` and the private test hooks `_TRUSTED_UID` and `_CHAIN_ROOT`
  are assigned once each, in `lockauth.py`, and never as an attribute, `setattr` string or `helper`
  argument elsewhere; `lockauth.py` reads no environment variable;
* the template refers to `.unlock` once (a call, a stored method or a `getattr` all count, `async`
  functions included), in `release`; `release` is called with `"auth"` once, in
  `Authenticator._outcome` under `if outcome == "ok"`, and with `"dev_timer"` once, in
  `dev_auto_unlock`;
* `run_locker` scrubs the environment, hardens, checks the install, and only then builds the app and
  asks for the lock; the template and the helper wrapper never name `PR_SET_NO_NEW_PRIVS`.
"""

from __future__ import annotations

import ast
import pathlib
import re
import sys
import tomllib

HELPER = "crates/lock-auth/"
SRC = HELPER + "src/"
PRODUCTION = ("lib.rs", "main.rs", "attempt.rs", "frame.rs", "pam.rs", "libpam.rs", "libpam_confdir.rs", "sys.rs")
LOCKAUTH = "python/tess_re/lockauth.py"
TEMPLATE = "examples/tess_lock.py"
CI = ".forgejo/workflows/ci.yml"
INSTALL = "packaging/tess-lock/install.sh"


def strip_comments(text: str) -> str:
    """Comments removed, line breaks kept."""
    text = re.sub(r"/\*.*?\*/", lambda m: "\n" * m.group(0).count("\n"), text, flags=re.S)
    return re.sub(r"//[^\n]*", "", text)


def blank_strings(text: str) -> str:
    """String literals emptied (line breaks kept), so braces in them are not counted."""
    return re.sub(r'[bc]?"(?:[^"\\]|\\.)*"', lambda m: '""' + "\n" * m.group(0).count("\n"), text, flags=re.S)


def only_test_modules(tail: str) -> bool:
    """Whether `tail` is nothing but `#[cfg(test)] mod name { ... }` items."""
    text = blank_strings(strip_comments(tail))
    head = re.compile(r"\s*#\[cfg\(test\)\]\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s+\w+\s*\{")
    position = 0
    while (m := head.match(text, position)) is not None:
        depth, i = 1, m.end()
        while i < len(text) and depth:
            depth += text[i] == "{"
            depth -= text[i] == "}"
            i += 1
        if depth:
            return False
        position = i
    return text[position:].strip() == ""


def production_text(raw: str) -> tuple[str, bool]:
    """The code before the first `#[cfg(test)] mod`, comments removed (a `#[cfg(test)]` method inside
    an impl is production code with a test helper in it, and stays), and whether everything after
    it is test modules only."""
    cut = re.search(r"^\s*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([a-z]+\))?\s+)?mod\b", raw, flags=re.M)
    if cut is None:
        return strip_comments(raw), True
    return strip_comments(raw[: cut.start()]), only_test_modules(raw[cut.start() :])


def line_of(text: str, position: int) -> int:
    return text.count("\n", 0, position) + 1


def read(root: pathlib.Path, relative: str, problems: list[str]) -> str | None:
    path = root / relative
    if not path.exists():
        problems.append(f"{relative}: missing")
        return None
    return path.read_text()


NUMBER = re.compile(r"\b(0[xX][0-9a-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|[0-9][0-9_]*)(?:[ui](?:8|16|32|64|128|size))?\b")


def number_165(text: str) -> list[int]:
    """Positions of integer literals whose value is 165, however written."""
    found = []
    for m in NUMBER.finditer(text):
        digits = m.group(1).replace("_", "")
        try:
            value = int(digits, 0) if digits[:2].lower() in ("0x", "0b", "0o") else int(digits)
        except ValueError:
            continue
        if value == 165:
            found.append(m.start())
    return found


def helper_problems(root: pathlib.Path) -> list[str]:
    problems: list[str] = []
    files: dict[str, str] = {}
    for name in PRODUCTION:
        raw = read(root, SRC + name, problems)
        if raw is not None:
            files[name], tail_ok = production_text(raw)
            if not tail_ok:
                problems.append(f"{SRC}{name}: code after the first #[cfg(test)] module that is not a test module (it would escape these checks)")
    if problems:
        return problems

    # One `pam_authenticate` call site, in libpam.rs.
    sites = [(name, m.start()) for name, text in files.items() for m in re.finditer(r"\bauthenticate\s*\)\s*\(", text)]
    if [name for name, _ in sites] != ["libpam.rs"]:
        problems.append(f"{SRC}: pam_authenticate must have one call site, in libpam.rs; found {sites}")
    symbols = [name for name, text in files.items() for _ in re.finditer(r'c"pam_authenticate"', text)]
    if symbols != ["libpam.rs"]:
        problems.append(f"{SRC}: the symbol pam_authenticate must be looked up once, in libpam.rs; found {symbols}")

    # The result byte: one literal, written once, in the success arm.
    literals = [name for name, text in files.items() for _ in number_165(text)]
    if literals != ["attempt.rs"]:
        problems.append(f"{SRC}: the byte value 0xA5 (165, however spelled) must appear once, in attempt.rs; found {literals}")
    uses = [name for name, text in files.items() for _ in re.finditer(r"\bRESULT_BYTE\b", text)]
    if uses != ["attempt.rs", "attempt.rs"]:
        problems.append(f"{SRC}: RESULT_BYTE must appear twice (its definition and its one write), in attempt.rs; found {uses}")
    attempt = files["attempt.rs"]
    granted = re.search(r"Verdict::Granted\s*=>(.*?)Verdict::Denied\s*=>", attempt, flags=re.S)
    if granted is None or "RESULT_BYTE" not in granted.group(1):
        problems.append(f"{SRC}attempt.rs: RESULT_BYTE must be written in the Verdict::Granted arm")
    elif re.search(r"Verdict::Granted|Verdict::Denied|Verdict::Unavailable", granted.group(1)):
        problems.append(f"{SRC}attempt.rs: the Verdict::Granted arm must be one arm")
    writes = [
        (name, line_of(text, m.start()))
        for name, text in files.items()
        for m in re.finditer(r"\bwrite_all\s*\(|\.\s*write\s*\(|\blibc::write\b|\bwritev\b|\bsendmsg\b|\bsend\s*\(", text)
    ]
    if [name for name, _ in writes] != ["attempt.rs"]:
        problems.append(f"{SRC}: the only write in the helper is the result byte in attempt.rs; found {writes}")
    elif granted is not None:
        write_at = [m.start() for m in re.finditer(r"\bwrite_all\s*\(", attempt)]
        if not write_at or not (granted.start(1) <= write_at[0] <= granted.end(1)):
            problems.append(f"{SRC}attempt.rs: the write is not inside the Verdict::Granted arm")

    # No input but the one descriptor pair and the one flag.
    for name, text in files.items():
        for m in re.finditer(r"\bgetenv\b|\benv::var\b|\bvar_os\b|\benv::vars\b|\bset_var\b|\bsecure_getenv\b", text):
            problems.append(f"{SRC}{name}:{line_of(text, m.start())}: reads or sets the environment ({m.group(0)})")
        for m in re.finditer(r"\bpam_set_item\b|\bPAM_SERVICE\b", text):
            problems.append(f"{SRC}{name}:{line_of(text, m.start())}: {m.group(0)}: the service is a constant")
        for m in re.finditer(r"\bPR_SET_NO_NEW_PRIVS\b|\bmlockall\b", text):
            problems.append(f"{SRC}{name}:{line_of(text, m.start())}: {m.group(0)} (no_new_privs breaks unix_chkpwd; mlock only the buffer)")
    args = [name for name, text in files.items() for _ in re.finditer(r"\bargs_os\b|\benv::args\b|\bargs\s*\(\s*\)", text)]
    if args != ["main.rs"]:
        problems.append(f"{SRC}: arguments may be read once, in main.rs; found {args}")
    names = [name for name, text in files.items() for _ in re.finditer(r"\bvars_os\b", text)]
    if names != ["main.rs"]:
        problems.append(f"{SRC}: the environment may be listed once, in main.rs, to refuse a non-empty one; found {names}")
    flags = re.findall(r'"--[a-z-]+"', files["main.rs"])
    if flags != ['"--selftest"']:
        problems.append(f"{SRC}main.rs: the only flag is --selftest; found {flags}")
    services = [name for name, text in files.items() for _ in re.finditer(r'c"tess-lock"', text)]
    if services != ["pam.rs"]:
        problems.append(f"{SRC}: the service name c\"tess-lock\" must be defined once, in pam.rs; found {services}")
    for name in ("libpam.rs", "libpam_confdir.rs"):
        if "SERVICE.as_ptr()" not in files[name]:
            problems.append(f"{SRC}{name}: pam_start must be given the constant SERVICE")

    # The confdir feature stays out of the installed build.
    for name, text in files.items():
        if name != "libpam_confdir.rs" and "pam_start_confdir" in text:
            problems.append(f"{SRC}{name}: pam_start_confdir outside libpam_confdir.rs")
    if "pam_start_confdir" not in files["libpam_confdir.rs"]:
        problems.append(f"{SRC}libpam_confdir.rs: pam_start_confdir is the point of this file")
    if not re.search(r'#\[cfg\(feature = "confdir-tests"\)\]\s*pub mod libpam_confdir\s*;', strip_comments(read(root, SRC + "lib.rs", problems) or "")):
        problems.append(f"{SRC}lib.rs: libpam_confdir must be mounted under #[cfg(feature = \"confdir-tests\")]")
    for name, text in files.items():
        if re.search(r'feature\s*=\s*"confdir-tests"', text) and name not in ("lib.rs", "libpam.rs"):
            problems.append(f"{SRC}{name}: the confdir-tests feature is named outside lib.rs and libpam.rs")
    manifest_text = read(root, HELPER + "Cargo.toml", problems)
    if manifest_text is not None:
        manifest = tomllib.loads(manifest_text)
        features = manifest.get("features", {})
        if "confdir-tests" not in features or "default" in features:
            problems.append(f"{HELPER}Cargo.toml: confdir-tests must be a feature and there must be no default feature set")
        if set(manifest.get("dependencies", {})) != {"libc"}:
            problems.append(f"{HELPER}Cargo.toml: the helper's only dependency is libc; found {sorted(manifest.get('dependencies', {}))}")
        if set(manifest.get("dev-dependencies", {})) != {"tempfile"}:
            problems.append(f"{HELPER}Cargo.toml: the only dev-dependency is tempfile; found {sorted(manifest.get('dev-dependencies', {}))}")
    ci = read(root, CI, problems)
    if ci is not None:
        for number, line in enumerate(ci.splitlines(), 1):
            if "confdir-tests" in line and re.search(r"cargo\s+(build|install|run|rustc)\b|--release|maturin", line):
                problems.append(f"{CI}:{number}: the confdir-tests feature must never be built into an installable binary")
    install = read(root, INSTALL, problems)
    if install is not None:
        for number, line in enumerate(install.splitlines(), 1):
            if "confdir-tests" in line and not line.lstrip().startswith("#"):
                problems.append(f"{INSTALL}:{number}: the installer must not name the confdir-tests feature")
    return problems


LOCATIONS = ("HELPER_PATH", "PAM_FILE", "TALLY_DIR", "_TRUSTED_UID", "_CHAIN_ROOT", "_owner_uid")


def assigns_locations(tree: ast.AST) -> list[tuple[str, int]]:
    """(name, line) of every assignment, `setattr` and `helper` argument that sets a location the
    install check trusts."""
    found: list[tuple[str, int]] = []
    for node in ast.walk(tree):
        targets: list[ast.expr] = []
        if isinstance(node, ast.Assign):
            targets = list(node.targets)
        elif isinstance(node, (ast.AnnAssign, ast.AugAssign)):
            targets = [node.target]
        for target in targets:
            name = target.id if isinstance(target, ast.Name) else target.attr if isinstance(target, ast.Attribute) else ""
            if name in LOCATIONS:
                found.append((name, node.lineno))
        if isinstance(node, ast.Call):
            callee = getattr(node.func, "id", getattr(node.func, "attr", ""))
            if callee == "setattr" and any(isinstance(a, ast.Constant) and a.value in LOCATIONS for a in node.args):
                found.append(("setattr", node.lineno))
            if any(k.arg == "helper" for k in node.keywords):
                found.append(("helper", node.lineno))
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            args = node.args
            if any(a.arg == "helper" for a in args.args + args.kwonlyargs + args.posonlyargs):
                found.append(("helper", node.lineno))
    return found


def calls_by_outermost_function(tree: ast.AST) -> list[tuple[str, int, str, str]]:
    """Every `x.unlock(...)` and `release(...)` call as (name, line, outermost enclosing function,
    the second argument when it is a string constant)."""
    found: list[tuple[str, int, str, str]] = []

    def visit(node: ast.AST, owner: str) -> None:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and not owner:
            owner = node.name
        name = ""
        if isinstance(node, ast.Attribute) and node.attr == "unlock":
            name = "unlock"  # a call, a stored bound method: every mention counts
        elif isinstance(node, ast.Call):
            if isinstance(node.func, ast.Name) and node.func.id == "release":
                name = "release"
            elif isinstance(node.func, ast.Name) and node.func.id == "getattr" and any(
                isinstance(a, ast.Constant) and a.value == "unlock" for a in node.args
            ):
                name = "unlock"
        if name:
            call = node if isinstance(node, ast.Call) else None
            by = "?"
            if call is not None and len(call.args) > 1 and isinstance(call.args[1], ast.Constant):
                by = call.args[1].value
            found.append((name, node.lineno, owner, str(by)))
        for child in ast.iter_child_nodes(node):
            visit(child, owner)

    visit(tree, "")
    return found


def python_problems(root: pathlib.Path) -> list[str]:
    problems: list[str] = []
    shipped = sorted(p for d in ("python", "examples") for p in (root / d).rglob("*.py"))
    for path in shipped:
        relative = path.relative_to(root).as_posix()
        tree = ast.parse(path.read_text(), filename=relative)
        found = assigns_locations(tree)
        expected = sorted(("HELPER_PATH", "PAM_FILE", "TALLY_DIR", "_TRUSTED_UID", "_CHAIN_ROOT")) if relative == LOCKAUTH else []
        if sorted(name for name, _ in found) != expected:
            problems.append(
                f"{relative}: HELPER_PATH, PAM_FILE, TALLY_DIR and the test hooks are assigned only once each, in lockauth.py, "
                f"and never as a helper argument; found {found}"
            )
    text = read(root, LOCKAUTH, problems)
    if text is not None:
        tree = ast.parse(text)
        for node in ast.walk(tree):
            if isinstance(node, ast.Attribute) and node.attr in ("environ", "getenv", "environb"):
                problems.append(f"{LOCKAUTH}:{node.lineno}: the helper wrapper reads the environment")
            if isinstance(node, ast.Constant) and isinstance(node.value, str) and "KEYLOG" in node.value:
                problems.append(f"{LOCKAUTH}:{node.lineno}: the key log is not part of the authentication path")
        if "PR_SET_NO_NEW_PRIVS" in text:
            problems.append(f"{LOCKAUTH}: no_new_privs breaks PAM's setuid unix_chkpwd")

    template = read(root, TEMPLATE, problems)
    if template is None:
        return problems
    if "PR_SET_NO_NEW_PRIVS" in template:
        problems.append(f"{TEMPLATE}: PR_SET_NO_NEW_PRIVS breaks PAM's setuid unix_chkpwd (every password would be wrong)")
    tree = ast.parse(template)
    functions = {n.name: n for n in ast.walk(tree) if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))}
    calls = calls_by_outermost_function(tree)
    unlocks = [(line, owner) for name, line, owner, _ in calls if name == "unlock"]
    if len(unlocks) != 1 or unlocks[0][1] != "release":
        problems.append(f"{TEMPLATE}: `.unlock` may be named once, in release; found {unlocks}")
    release_calls = [(by, line, owner) for name, line, owner, by in calls if name == "release"]
    if sorted(by for by, _, _ in release_calls) != ["auth", "dev_timer"]:
        problems.append(f"{TEMPLATE}: release() must be called with 'auth' once and 'dev_timer' once; found {release_calls}")
    outcome = functions.get("_outcome")
    if outcome is None:
        problems.append(f"{TEMPLATE}: Authenticator._outcome is missing")
    else:
        guarded = False
        for node in ast.walk(outcome):
            if (
                isinstance(node, ast.If)
                and isinstance(node.test, ast.Compare)
                and isinstance(node.test.left, ast.Name)
                and node.test.left.id == "outcome"
                and len(node.test.ops) == 1
                and isinstance(node.test.ops[0], ast.Eq)
                and isinstance(node.test.comparators[0], ast.Constant)
                and node.test.comparators[0].value == "ok"
            ):
                for inner in ast.walk(ast.Module(body=node.body, type_ignores=[])):
                    if (
                        isinstance(inner, ast.Call)
                        and isinstance(inner.func, ast.Name)
                        and inner.func.id == "release"
                        and len(inner.args) > 1
                        and isinstance(inner.args[1], ast.Constant)
                        and inner.args[1].value == "auth"
                    ):
                        guarded = True
        if not guarded:
            problems.append(f"{TEMPLATE}: release(..., 'auth') must be inside `if outcome == \"ok\":` in _outcome")
    timer = functions.get("dev_auto_unlock")
    if timer is None or not any(
        isinstance(n, ast.Call) and isinstance(n.func, ast.Name) and n.func.id == "release" and len(n.args) > 1
        and isinstance(n.args[1], ast.Constant) and n.args[1].value == "dev_timer"
        for n in ast.walk(timer)
    ):
        problems.append(f"{TEMPLATE}: dev_auto_unlock must release with 'dev_timer'")

    scrub = functions.get("scrub_environment")
    scrubbed = {n.value for n in ast.walk(scrub) if isinstance(n, ast.Constant)} if scrub else set()
    if not {"TESS_RE_KEYLOG", "TESS_RE_A11Y_LOG"} <= scrubbed:
        problems.append(f"{TEMPLATE}: scrub_environment must remove TESS_RE_KEYLOG and TESS_RE_A11Y_LOG")
    locker = functions.get("run_locker")
    if locker is None:
        problems.append(f"{TEMPLATE}: run_locker is missing")
    else:
        order: dict[str, int] = {}
        for n in ast.walk(locker):
            if isinstance(n, ast.Call) and isinstance(n.func, ast.Name):
                order.setdefault(n.func.id, n.lineno)
        sequence = ["refuse_real_session", "scrub_environment", "harden", "preflight_or_exit", "App", "lock_session_or_exit"]
        positions = [order.get(name, -1) for name in sequence]
        if -1 in positions or positions != sorted(positions):
            problems.append(f"{TEMPLATE}: run_locker must call {' -> '.join(sequence)} in that order; found {dict(order)}")
    return problems


def problems_of(root: pathlib.Path) -> list[str]:
    return helper_problems(root) + python_problems(root)


def main() -> int:
    root = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(__file__).resolve().parent.parent
    problems = problems_of(root)
    for line in problems:
        print(line)
    print(f"lock auth check: {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
