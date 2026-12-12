#!/usr/bin/env python3
"""Checks that a session lock can only be released from one place.

    python3 tools/check_session_lock_unlock.py [ROOT]

This is a lint, a second net: the boundary is the type-state in
`crates/engine-platform/src/session_lock_state.rs` (a `SendUnlock` token only `LockedSession::unlock`
makes, a `LockedSession` only the `locked` handler of a pending lock makes, events only as a sealed
`WireEvent`). The script catches the ways a later change could go around it by accident. It reads
whole files (comments removed), not lines, so a call wrapped by rustfmt is seen.

The Wayland protocol ends a lock with `unlock_and_destroy` (the session unlocks) or, before the
compositor said `locked`, with `destroy`. After `locked`, a plain `destroy` is a protocol error
and a dropped lock object that sends `destroy` leaves the screen locked with a dead connection.
So the lock code has exactly these places, and this script fails when any of them moves:

* `unlock_and_destroy` (and the request enum variant `UnlockAndDestroy`) is called once in
  `crates/`, in `fn send_unlock` of `session_lock.rs`.
* A `destroy` call (method or `::destroy(` path form) in the two production files has the receiver
  `lock_surface` or `wl_surface` (surfaces, legal to destroy at any time), or `lock` once, in
  `fn send_destroy`. Any other receiver fails.
* The lock objects (`ext_session_lock*`, `ExtSessionLock*`), the toolkit's `session_lock` (whose
  drop destroys the lock object) and `SessionLock` are not named outside the lock files (and the
  one `mod session_lock;` line of `lib.rs`). A later change that needs more says so here.
* No `Drop` impl in the lock files, tests included.
* `session_lock_state.rs` has exactly one `#[cfg(test)]`, the explicit mount of the tests
  (`#[path = "session_lock_tests.rs"]`), at the end; `session_lock.rs` has none. Everything before
  the mount is production code and is checked.
* The permission tokens (`SendUnlock`, `SendDestroy`, `LockedSession`) are each made once, with
  `(())` or a braced literal; `.send_unlock(` is called once, in `fn unlock`, and `.send_destroy(`
  once. The tests (`session_lock_tests.rs`) read the same sources.
"""

import pathlib
import re
import sys

SRC = "crates/engine-platform/src/"
WIRE = SRC + "session_lock.rs"
STATE = SRC + "session_lock_state.rs"
TESTS = SRC + "session_lock_tests.rs"
LIB = SRC + "lib.rs"
LOCK_FILES = (WIRE, STATE, TESTS)

TEST_MOUNT = '#[cfg(test)]\n#[path = "session_lock_tests.rs"]\nmod tests;'
CFG_TEST = re.compile(r"#\s*\[\s*cfg\s*\([^\]]*\btest\b")
LOCK_NAMES = re.compile(r"ext_session_lock|ExtSessionLock|\bsession_lock\b|\bSessionLock")
DESTROY = re.compile(r"(?P<recv>\w+|\))\s*(?:\.|::)\s*destroy\s*\(")
DROP = re.compile(r"\bimpl\b[^{;]*?\bDrop\s+for\b")
FN = re.compile(r"\bfn\s+(\w+)")
CALL = {
    "unlock": re.compile(r"(?:\.|::)\s*send_unlock\s*\("),
    "destroy": re.compile(r"(?:\.|::)\s*send_destroy\s*\("),
}


def strip_comments(text: str) -> str:
    """Comments removed, line breaks kept (so positions still map to line numbers)."""
    text = re.sub(r"/\*.*?\*/", lambda m: "\n" * m.group(0).count("\n"), text, flags=re.S)
    return re.sub(r"//[^\n]*", "", text)


def line_of(text: str, position: int) -> int:
    return text.count("\n", 0, position) + 1


def enclosing_fn(text: str, position: int) -> str:
    names = FN.findall(text[:position])
    return names[-1] if names else ""


def split_production(raw: str, relative: str, problems: list[str]) -> str:
    """The production part of a lock file: before the explicit test mount (state) or all (wire)."""
    mounts = len(CFG_TEST.findall(raw))
    if relative == STATE:
        if mounts != 1 or raw.count(TEST_MOUNT) != 1 or not raw.rstrip().endswith(TEST_MOUNT):
            problems.append(f"{relative}: must have exactly one #[cfg(test)], the mount `{TEST_MOUNT!r}`, at the end of the file")
        return raw.split(TEST_MOUNT)[0]
    if mounts:
        problems.append(f"{relative}: no #[cfg(test)] is allowed in this production file")
    return raw


def problems_of(root: pathlib.Path) -> list[str]:
    problems: list[str] = []
    texts: dict[str, str] = {}
    for relative in LOCK_FILES + (LIB,):
        path = root / relative
        if not path.exists():
            problems.append(f"{relative}: missing")
            continue
        texts[relative] = path.read_text(encoding="utf-8")
    if problems:
        return problems

    production = {
        relative: strip_comments(split_production(texts[relative], relative, problems))
        for relative in (WIRE, STATE)
    }

    crate_files = {}
    for path in sorted((root / "crates").rglob("*.rs")):
        relative = path.relative_to(root).as_posix()
        if relative != TESTS:
            crate_files[relative] = strip_comments(path.read_text(encoding="utf-8"))

    # The unlock request: one call, in fn send_unlock of the wire file, nowhere else.
    calls = []
    for relative, text in crate_files.items():
        for match in re.finditer(r"unlock_and_destroy|UnlockAndDestroy", text):
            start = text.rfind("\n", 0, match.start()) + 1
            if re.match(r"\s*(?:pub(?:\([^)]*\))?\s+)?fn\s+unlock_and_destroy\b", text[start:]):
                continue  # a definition (the generated bindings are not in the repo)
            calls.append((relative, enclosing_fn(text, match.start()), match.group(0)))
    if calls != [(WIRE, "send_unlock", "unlock_and_destroy")]:
        problems.append(f"unlock_and_destroy must appear once, in fn send_unlock of {WIRE}; found {calls}")

    # destroy calls in the production files.
    lock_destroys = []
    for relative in (WIRE, STATE):
        text = production[relative]
        for match in DESTROY.finditer(text):
            receiver = match.group("recv")
            where = f"{relative}:{line_of(text, match.start())}"
            if receiver in {"lock_surface", "wl_surface"}:
                continue
            if receiver == "lock":
                lock_destroys.append((relative, enclosing_fn(text, match.start())))
            else:
                problems.append(f"{where}: destroy() on {receiver!r}: only lock surfaces and wl_surfaces may be destroyed here")
    if lock_destroys != [(WIRE, "send_destroy")]:
        problems.append(f"the lock object's destroy() must be called once, in fn send_destroy of {WIRE}; found {lock_destroys}")

    # The lock objects and the toolkit's session_lock are named only in the lock files.
    for relative, text in crate_files.items():
        if relative in LOCK_FILES:
            continue
        for match in LOCK_NAMES.finditer(text):
            line = text.splitlines()[line_of(text, match.start()) - 1].strip()
            if relative == LIB and re.fullmatch(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+session_lock\s*;", line):
                continue
            problems.append(f"{relative}:{line_of(text, match.start())}: names the session lock ({match.group(0)}); only the lock files may")

    # No Drop impl in the lock files (tests included: strip their comments too).
    for relative in LOCK_FILES:
        text = strip_comments(texts[relative])
        for match in DROP.finditer(text):
            problems.append(f"{relative}:{line_of(text, match.start())}: a Drop impl in the session lock code")

    # One place per permission token and per privileged call, in the production part of the state.
    state = production[STATE]
    for token in ("SendUnlock", "SendDestroy", "LockedSession"):
        literal = r"(?:\(\s*\(\s*\)\s*\)|\{\s*(?:\w+\s*:|\}))"  # `(())` or `{ field: .. }` / `{}`
        made = len(re.findall(rf"\b{token}\s*{literal}", state))
        defined = len(re.findall(rf"\bstruct\s+{token}\s*{literal}", state))
        if made - defined != 1:
            problems.append(f"{STATE}: {token} must be made once, found {made - defined}")
    unlock = [enclosing_fn(state, m.start()) for m in CALL["unlock"].finditer(state)]
    if unlock != ["unlock"]:
        problems.append(f"{STATE}: .send_unlock( must be called once, in fn unlock; found {unlock}")
    destroy = [enclosing_fn(state, m.start()) for m in CALL["destroy"].finditer(state)]
    if len(destroy) != 1:
        problems.append(f"{STATE}: .send_destroy( must be called once, found {len(destroy)}")
    return problems


def main() -> int:
    root = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(__file__).resolve().parent.parent
    problems = problems_of(root)
    for line in problems:
        print(line)
    print(f"session lock unlock check: {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
