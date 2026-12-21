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
  `lock_surface`, `wl_surface`, `viewport` or `fractional` (a lock surface, its surface and the
  objects on it: legal to destroy at any time), or `lock` once, in `fn send_destroy`. Any other
  receiver fails.
* The lock objects (`ext_session_lock*`, `ExtSessionLock*`), `SessionLock` and the toolkit's
  `session_lock` (whose drop destroys the lock object) are not named outside the lock files. The
  one exception is the crate's own module path `session_lock` (`mod session_lock;`,
  `use crate::session_lock::{..}`, `session_lock::f()`), which `lib.rs`, `layer.rs` and
  `layer_loop.rs` may write: they get the driver, the refusal and outcome types and the exit
  helpers through it and never the protocol objects or the machine.
* `layer.rs` commits a surface in a fixed set of places (below). A lock surface must never get a
  commit without a buffer (`null_buffer`), so the one commit that is not tied to a layer role
  (`InputRegion`) is guarded by `may_commit_bare()`, and the lock files call no `.commit(`.
* No `Drop` impl in the lock files, tests included.
* The Python bindings (`crates/engine-py/src/lock_api.rs`, the one engine-py file that may name the
  lock, and `app_lock.rs`): `LockHandle::unlock` is called once, in `fn unlock` of `lock_api.rs`;
  the process is ended only in `fn lock_exit` and `fn lock_at_exit` (the interpreter-exit guard, which
  `atexit` registers once, in `fn register_exit_guard`); neither file has a `Drop` impl, `__del__` or
  `__exit__`.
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
LAYER = SRC + "layer.rs"
LAYER_LOOP = SRC + "layer_loop.rs"
MODULE_PATH_USERS = (LIB, LAYER, LAYER_LOOP)
# The Python bindings: `lock_api.rs` is the one engine-py file that names the lock (its Python
# classes), and `app_lock.rs` wires its hooks into `App.run`. Neither may release the lock or end
# the process anywhere but the one function each rule below names.
PY_SRC = "crates/engine-py/src/"
PY_API = PY_SRC + "lock_api.rs"
PY_WIRING = PY_SRC + "app_lock.rs"
LOCK_FILES = (WIRE, STATE, TESTS)

TEST_MOUNT = '#[cfg(test)]\n#[path = "session_lock_tests.rs"]\nmod tests;'
CFG_TEST = re.compile(r"#\s*\[\s*cfg\s*\([^\]]*\btest\b")
LOCK_NAMES = re.compile(r"ext_session_lock|ExtSessionLock|\bsession_lock\b|\bSessionLock")
DESTROY = re.compile(r"(?P<recv>\w+|\))\s*(?:\.|::)\s*destroy\s*\(")
COMMIT = re.compile(r"(?P<recv>\w+)\s*\.\s*commit\s*\(")
# The commits of `layer.rs` (function, receiver), all on a layer role or a popup's own surface,
# except the `run` one on `surface`, which is guarded by `may_commit_bare()`.
LAYER_COMMITS = [
    ("apply", "layer"),
    ("create_popup", "surface"),
    ("apply_drag", "layer"),
    ("run", "surface"),
    ("run", "layer"),
    ("run", "layer"),
]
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
            if receiver in {"lock_surface", "wl_surface", "viewport", "fractional"}:
                continue
            if receiver == "lock":
                lock_destroys.append((relative, enclosing_fn(text, match.start())))
            else:
                problems.append(f"{where}: destroy() on {receiver!r}: only lock surfaces and wl_surfaces may be destroyed here")
    if lock_destroys != [(WIRE, "send_destroy")]:
        problems.append(f"the lock object's destroy() must be called once, in fn send_destroy of {WIRE}; found {lock_destroys}")

    # The lock objects and the toolkit's session_lock are named only in the lock files; a few
    # files may name the crate's own module path (see the docstring), and nothing else of it.
    for relative, text in crate_files.items():
        if relative in LOCK_FILES or relative == PY_API:
            continue
        for match in LOCK_NAMES.finditer(text):
            line = text.splitlines()[line_of(text, match.start()) - 1].strip()
            if relative == LIB and re.fullmatch(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+session_lock\s*;", line):
                continue
            if relative in MODULE_PATH_USERS and match.group(0) == "session_lock" and text[match.end() : match.end() + 2] == "::":
                continue
            problems.append(f"{relative}:{line_of(text, match.start())}: names the session lock ({match.group(0)}); only the lock files may")

    # The lock files never commit a surface; layer.rs commits only where expected.
    for relative in (WIRE, STATE):
        for match in COMMIT.finditer(production[relative]):
            problems.append(f"{relative}:{line_of(production[relative], match.start())}: a commit in the session lock code")
    layer = crate_files.get(LAYER, "")
    commits = [
        (enclosing_fn(layer, m.start()), m.group("recv"))
        for m in COMMIT.finditer(layer)
        if m.group("recv") != "text_input"
    ]
    if commits != LAYER_COMMITS:
        problems.append(f"{LAYER}: the surface commits changed: expected {LAYER_COMMITS}, found {commits}")
    guarded = re.search(r"may_commit_bare\(\)\s*\{[^}]*?\bsurface\s*\.\s*commit\s*\(", layer)
    if not guarded:
        problems.append(f"{LAYER}: the InputRegion commit must be guarded by may_commit_bare()")

    # The crate-level unlock chain: one call of the driver's send_unlock (in `unlock_and_sync`),
    # one Command::LockUnlock constructor, one caller of the controller's lock_unlock.
    sends = []
    for relative, text in crate_files.items():
        if relative in (STATE, WIRE):
            continue
        for m in re.finditer(r"\.\s*send_unlock\s*\(", text):
            sends.append((relative, enclosing_fn(text, m.start())))
    if sends != [(LAYER, "unlock_and_sync")]:
        problems.append(f"the driver's send_unlock must be called once, in fn unlock_and_sync of {LAYER}; found {sends}")
    constructors = [enclosing_fn(layer, m.start()) for m in re.finditer(r"Command::LockUnlock\b", layer)]
    if constructors != ["lock_unlock", "run"]:
        problems.append(f"{LAYER}: Command::LockUnlock must appear in fn lock_unlock and the command match of fn run only; found {constructors}")
    callers = []
    for relative, text in crate_files.items():
        for m in re.finditer(r"\.\s*lock_unlock\s*\(", text):
            callers.append((relative, enclosing_fn(text, m.start())))
    if callers != [(LAYER_LOOP, "unlock")]:
        problems.append(f"lock_unlock must be called once, in LockHandle::unlock of {LAYER_LOOP}; found {callers}")

    # A live lock surface is never destroyed by the layer thread: State::destroy returns early for
    # a lock role, destroy_lock does nothing unless the surface is retired, and the final surface
    # loop skips lock surfaces.
    if not re.search(
        r"fn destroy\(&mut self, id: u64\)\s*\{\s*if let Some\(&Role::Lock \{ name, handle \}\)[^{]*\{\s*self\.destroy_lock\(id, name, handle\);\s*return;\s*\}",
        layer,
    ):
        problems.append(f"{LAYER}: State::destroy must return early through destroy_lock for a Role::Lock surface")
    if not re.search(
        r"fn destroy_lock\([^)]*\)\s*\{\s*let retired = self\s*\.lock\s*\.as_ref\(\)\s*\.is_some_and\(\|lock\| lock\.is_retired\(handle\)\);\s*if !retired \{\s*return;\s*\}",
        layer,
    ):
        problems.append(f"{LAYER}: destroy_lock must do nothing unless the surface is retired")
    if not re.search(
        r"for id in ids \{\s*if matches!\(\s*state\.surfaces\.get\(&id\)\.map\(\|surf\| &surf\.role\),\s*Some\(Role::Lock \{ \.\. \}\)\s*\) \{\s*continue;\s*\}\s*state\.destroy\(id\);",
        layer,
    ):
        problems.append(f"{LAYER}: the thread's final surface loop must skip Role::Lock surfaces")

    # The Python bindings: `LockHandle::unlock` is called once in the crate, in `fn unlock` of the
    # `SessionLock` class; the process is ended by the lock's own exit helper once, in `fn lock_exit`;
    # and no `Drop` impl, `__del__` or `__exit__` of the binding files can release the lock.
    py_unlocks = []
    py_exits = []
    for relative, text in crate_files.items():
        if not relative.startswith(PY_SRC):
            continue
        # Messages are not calls: string literals are blanked (line breaks kept).
        text = re.sub(r'"(?:[^"\\]|\\.)*"', lambda m: '""' + "\n" * m.group(0).count("\n"), text, flags=re.S)
        # Method, path and bare calls alike (`h.unlock(`, `LockHandle::unlock(&h)`, `unlock(h)`);
        # a definition (`fn unlock(`) is not a call.
        for m in re.finditer(r"\bunlock\s*\(", text):
            if re.search(r"\bfn\s+$", text[: m.start()]):
                continue
            py_unlocks.append((relative, enclosing_fn(text, m.start())))
        for m in re.finditer(r"\block_exit_now\b|\bexit_now\b|process::exit|\bexit\s*\(|\babort\s*\(|libc::(?:_exit|exit|abort)\b|\b_exit\b", text):
            py_exits.append((relative, enclosing_fn(text, m.start())))
    if py_unlocks != [(PY_API, "unlock")]:
        problems.append(f"LockHandle::unlock must be called once in engine-py, in fn unlock of {PY_API}; found {py_unlocks}")
    if py_exits != [(PY_API, "lock_exit"), (PY_API, "lock_at_exit")]:
        problems.append(f"engine-py must end the process in fn lock_exit and fn lock_at_exit of {PY_API} only; found {py_exits}")
    for relative in (PY_API, PY_WIRING):
        text = crate_files.get(relative)
        if text is None:
            problems.append(f"{relative}: missing")
            continue
        for match in DROP.finditer(text):
            problems.append(f"{relative}:{line_of(text, match.start())}: a Drop impl in the session lock bindings")
        for match in re.finditer(r"__del__|__exit__", text):
            problems.append(f"{relative}:{line_of(text, match.start())}: {match.group(0)} in the session lock bindings")
    # `lock_session` of `App` registers the exit guard, once.
    app_text = crate_files.get(PY_SRC + "app.rs", "")
    guards = [enclosing_fn(app_text, m.start()) for m in re.finditer(r"\bregister_exit_guard\s*\(", app_text)]
    if guards != ["lock_session"]:
        problems.append(f"{PY_SRC}app.rs: register_exit_guard must be called once, in fn lock_session; found {guards}")
    # `atexit` is only the exit guard, registered once: it can end the process with the lock's own
    # status (`lock_at_exit`) and has no way to the unlock.
    py_atexit = [
        (relative, enclosing_fn(text, m.start()))
        for relative, text in crate_files.items()
        if relative.startswith(PY_SRC)
        for m in re.finditer(r"\batexit\b", text)
    ]
    if py_atexit != [(PY_API, "register_exit_guard")]:
        problems.append(f"atexit must appear once in engine-py, in fn register_exit_guard of {PY_API}; found {py_atexit}")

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
