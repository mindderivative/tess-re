#!/usr/bin/env python3
"""What Orca SPEAKS for a tre window, on a real KWin (kwin_wayland --virtual) in a throwaway CI session. EXPERIMENT.

Run by `.forgejo/workflows/kwin-orca.yml` inside `localhost/tess-ci-kwin:arch` after `kwin-session.sh start` and
`screenreader.sh start` (needs WAYLAND_DISPLAY, XDG_RUNTIME_DIR, the session bus, SR_SPEECH, `kwin-input`). Not collected
by pytest. Whether a tre (winit/wgpu) window opens in that session without a GPU is the open question, so it is
diagnostic-first: it launches `tests/kwin_orca_app.py` on lavapipe (software Vulkan), prints the app's stdout/stderr,
whether the window shows up on the AT-SPI bus and the tree summary, and only then drives the keyboard and asserts speech.
Exit 0 = window up and every utterance heard; 1 = a check failed; 2 = the window never appeared (diagnostics printed).

Iteration 2 (run 1646: the window opened and is on AT-SPI with the right roles, but Orca spoke nothing for it). The driver now
shows WHERE the chain breaks, stage by stage, for each key:
  1. KWin activation: a one-shot KWin script (org.kde.kwin.Scripting, output in kwin.log) lists the windows (caption, class, active,
     geometry) and makes the app's window the active one; listed again afterward. The script prints `js: TRE_OUT <id> <json>` into
     $KWIN_CI_DIR/kwin.log, which the session script must export (it did not, so the driver read /tmp/kwin.log and found nothing).
  2. key delivery: the app prints `KEY <key>` for every key that reaches its tree, `WINDOW_FOCUS true|false` when the OS gives or takes focus.
  3. tre focus: the app prints `FOCUS <name>` when a node gains keyboard focus.
  4. AT-SPI focus / Orca: Orca's debug log is filtered for the app and focus lines; the speech file is compared.
Iteration 3 (run 1694: the window is now a `frame`, Orca's active window and locus of focus are the app's frame, tre gets the keys and
moves its focus, but Orca never leaves the frame and speaks nothing: no focus event from a tre node reaches it). New: a standalone AT-SPI
listener (tools/ci/kwin/atspi-events.py) started before the app logs every focused/active/window event any client would get; the
AT-SPI state sets (focusable, focused, active, showing, ...) are dumped before any focus request, after the first key and at the end;
the engine prints `A11Y_UPDATE` lines (TESS_RE_A11Y_LOG=1: one per accessibility update, with the node it says has the focus); the app
prints its frame count with each key; all focus lines of Orca's debug log are printed, not only the tail.
Before any key it also moves AT-SPI focus to the Save button (atspi-focus.py) and clicks it with the pointer. One attempt: the app's
root is a top-level window (AT-SPI `frame`, named after the title) by default, which Orca needs to treat the window as the active one.

Expected speech per step (Orca's wording varies by version: every group needs ONE of its alternatives, case-insensitive,
somewhere in what was spoken since the key was sent):

  key      window must speak
  (click)  "Save" + "button" (the pointer click or the AT-SPI request that focuses Save first; a Tab then goes on to Subscribe)
  Tab      "Subscribe" + "check box"/"checkbox" + "not checked"/"unchecked"
  space    "checked"
  Tab      "Name" + "text"/"edit"/"entry"
  Tab      "Item 1" + "List with 3 items" (Orca says the list size on entering the list;
           it does not speak "n of m" for list items by default: the position is on the AT-SPI
           bus, guarded by the sway live tests)
  Tab      "Fruit" + "collapsed"
  Return   "expanded"
  Return   "collapsed"
  Tab      focus reaches the `secret_input` "Secret" and then the `obscured` text input "Masked"; a sentinel (`hunter2xyz`) is typed
           into each with `kwin-input key`: Orca must speak NO typed character (no lone `h`, `u`, `n`, `t`, `e`, `r`, `2`, `x`, `y`,
           `z`) and not the word `hunter`; it may say "password", "edit" or the label. A plain text input is the positive control:
           the same keys typed into "Notes" (the control runs there, right after the Tab that focuses it; a first version typed into
           Masked again, because the AT-SPI lookup of "Name" used the wrong role) show whether Orca echoes typed characters in this session at all (printed, not asserted:
           if it does not, the password result proves nothing here).
"""
import glob
import json
import os
import re
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
SPEECH = os.environ["SR_SPEECH"]
# The session script exports KWIN_CI_DIR; SR_SPEECH (exported by the screen reader script) lives in the same directory.
KWIN_DIR = os.environ.get("KWIN_CI_DIR") or os.path.dirname(SPEECH)
ATSPI = os.path.join(ROOT, "tools", "ci", "kwin", "atspi-focus.py")
APP_OUT = os.path.join(KWIN_DIR, "kwin-orca-app.log")
ORCA_DEBUG = os.path.join(KWIN_DIR, "orca-debug.log")
CAPTION = "kwin-orca-app"

# (what we do, [group of alternatives, ...]); every group needs one hit in the speech after the action.
STEPS = [
    (["key", "Tab"], [["Save"], ["button"]]),
    (["key", "Tab"], [["Subscribe"], ["check box", "checkbox"], ["not checked", "unchecked", "not selected"]]),
    (["key", "space"], [["checked"]]),
    (["key", "Tab"], [["Name"], ["text", "edit", "entry"]]),
    (["key", "Tab"], [["Item 1"], ["List with 3 items", "3 items"]]),
    (["key", "Tab"], [["Item 2"]]),
    (["key", "Tab"], [["Item 3"]]),
    (["key", "Tab"], [["Fruit"], ["collapsed", "expandable"]]),
    (["key", "Return"], [["expanded"]]),
    (["key", "Return"], [["collapsed"]]),
]


# The caret, selection and announce steps (after the password fields; the Tab order before them is unchanged). A group's alternative
# that starts with "=" must be a whole utterance (Orca speaking a lone character); any other is a substring of what was spoken since the
# key, case-insensitive. Orca's wording varies by version, so the caret steps accept the character it passes over or lands on, or the
# line; the transcript is printed either way. Tab from Masked goes to Notes (`hello world`, the caret at the end).
TEXT_STEPS = [
    (["key", "Tab"], [["Notes"], ["text", "edit", "entry"]], True),
    (["key", "Home"], [["=h", "hello world", "hello"]], True),
    (["key", "Right"], [["=e", "=h"]], True),
    (["key", "Right"], [["=l", "=e"]], True),
    (["key", "F5"], [["hello"], ["selected"]], False),
    (["key", "Tab"], [["Announce"], ["button"]], True),
    (["key", "Return"], [["Saved all"]], True),
]
# The third field says whether a miss in Orca's speech fails the run. Home, Right and Right are asserted since run 3659 (Orca spoke h,
# e, l, and the plain-field control echoed all ten typed characters, so the lane hears Orca). F5's speech is print-only: the app selects
# `hello` from code, the events reach Orca (run 5291), and Orca logs "Ignoring event because reason for change is unknown" and says only
# the key name (it speaks a selection it can tie to a selection key or the pointer: SELECT_STEPS below). What tre
# sends for F5 is asserted from the standalone listener instead (BUS_EVENTS).
BUS_EVENTS = {"F5": ["object:text-selection-changed detail1=0 ", "object:text-caret-moved detail1=5 "]}
BUS_SOURCE = "/entry/Notes"


def missing_events(expected: list[str], lines: list[str], source: str = BUS_SOURCE) -> list[str]:
    """The events of `expected` that no line of the listener's log from `source` (`Notes`) holds."""
    return [event for event in expected if not any(event in line and line.endswith(source) for line in lines)]


# Selection by keyboard and pointer, and a right-to-left field (R6), after TEXT_STEPS (`Announce` has the focus; `Notes` holds
# `hello worldhunter2xyz` with `hello` selected). Each step: (name, field, kwin-input arguments (None: built from the RECT lines),
# selection tre must report (UTF-8 bytes, None for a focus step), caret offset the bus must carry (characters), speech groups).
# Hebrew holds `שלום עולם` (2 bytes a letter): Home is its right edge, Left goes forward.
SELECT_STEPS = [
    ("Tab to Hebrew", "Hebrew", ["key", "Tab"], None, None, [["Hebrew"], ["שלום עולם"]]),
    ("Hebrew Home", "Hebrew", ["key", "Home"], (0, 0), 0, [["=ש"]]),
    ("Hebrew Left", "Hebrew", ["key", "Left"], (2, 2), 1, [["=ל"]]),
    ("Hebrew Left again", "Hebrew", ["key", "Left"], (4, 4), 2, [["=ו"]]),
    ("Hebrew Shift+Left", "Hebrew", ["key", "shift+Left"], (4, 6), 3, [["=ו"], ["=selected"]]),
    ("Hebrew Shift+Left again", "Hebrew", ["key", "shift+Left"], (4, 8), 4, [["=ם"], ["=selected"]]),
    ("Shift+Tab to Announce", None, ["key", "shift+Tab"], None, None, [["Announce"]]),
    ("Shift+Tab to Notes", "Notes", ["key", "shift+Tab"], None, None, [["Notes"]]),
    ("Notes Home", "Notes", ["key", "Home"], (0, 0), 0, [["unselected"], ["=h"]]),
    ("Notes Shift+Right", "Notes", ["key", "shift+Right"], (0, 1), 1, [["=h"], ["=selected"]]),
    ("Notes Shift+Right again", "Notes", ["key", "shift+Right"], (0, 2), 2, [["=e"], ["=selected"]]),
    ("Notes Home again", "Notes", ["key", "Home"], (0, 0), 0, [["unselected"], ["=h"]]),
    ("pointer drag over world", "Notes", None, (6, 11), 11, [["=w"], ["=selected"]]),
    ("pointer double-click on hello", "Notes", None, (0, 5), 5, [["=hello"], ["=selected"]]),
]


def pointer_action(name: str, lines: list[str], origin: tuple[int, int]) -> list[str] | None:
    """The kwin-input arguments of a pointer step, from the app's last `RECT Notes <start> <end> <x> <y> <w> <h>` line of its word."""
    start = "6" if "drag" in name else "0"
    rects = [line.split() for line in lines if line.startswith("RECT Notes " + start + " ")]
    if not rects:
        return None
    x, y, w, h = (int(v) for v in rects[-1][4:8])
    left, right, mid = origin[0] + x + 1, origin[0] + x + w - 1, origin[1] + y + h // 2
    if "drag" not in name:
        return ["move", str((left + right) // 2), str(mid), "sleep", "300", "click", "sleep", "80", "click"]
    args = ["move", str(left), str(mid), "sleep", "300", "press", "sleep", "300"]
    for i in range(1, 9):
        args += ["move", str(left + (right - left) * i // 8), str(mid), "sleep", "50"]
    return args + ["sleep", "300", "release"]


def selection_cases(events_log: str, origin: tuple[int, int] | None) -> int:
    """R6: tre must get each key and pointer gesture (its CARET line), put the change on the bus, and Orca must speak it: the
    character passed, the text selected and `selected` or `unselected` (first seen in run 5351). A drag is spoken in the pieces the
    pointer added, so only its first letter is asserted. Returns the failures."""
    failed = 0
    for name, field, action, selection, caret, groups in SELECT_STEPS:
        if action is None:
            action = pointer_action(name, app_lines(), origin) if origin else None
            if action is None:
                failed += 1
                say("FAIL", f"{name}: no window origin or no RECT line, so no pointer target")
                continue
        mark, before, dbg = len(spoken()), len(app_lines()), orca_debug_mark()
        seen = len(read_file(events_log).splitlines())
        out = run(["kwin-input", *action], 30).strip()
        time.sleep(3)
        new, lines = spoken()[mark:], app_lines()[before:]
        carets = [line for line in lines if line.startswith(f"CARET {field} ")]
        sent = read_file(events_log).splitlines()[seen:]
        if selection is None:
            done = f"FOCUS {field}" in lines if field else True
            say("PASS" if done else "FAIL", f"{name}: app {lines}")
            failed += 0 if done else 1
        else:
            want = f"CARET {field} {selection[0]} {selection[1]}"
            done = bool(carets) and carets[-1] == want
            say("PASS" if done else "FAIL", f"{name}: tre reports {carets[-1:]}, wanted {want!r}" + ("" if done else f"; app {lines}; kwin-input {out!r}"))
            expected = [f"object:text-caret-moved detail1={caret} "]
            if selection[0] != selection[1]:
                expected.append("object:text-selection-changed ")
            lost = missing_events(expected, sent, "/entry/" + field)
            say("FAIL" if lost else "PASS", f"{name}: AT-SPI events from {field}, missing {lost}" + (f"; seen: {sent}" if lost else ""))
            failed += (0 if done else 1) + (1 if lost else 0)
        missing = missing_groups(groups, new)
        say("FAIL" if missing else "PASS", f"{name}: Orca spoke {new}" + (f", missing {[' / '.join(g) for g in missing]}" if missing else ""))
        if missing:
            failed += 1
            say("INFO", f"  Orca debug after {name}: " + " | ".join(orca_debug_since(dbg)))
    return failed


def missing_groups(groups: list, utterances: list[str]) -> list:
    """The groups none of whose alternatives was spoken: `=x` needs a whole utterance equal to x, any other a substring."""
    text = "\n".join(utterances).lower()
    whole = {line.strip().lower() for line in utterances}
    return [g for g in groups if not any((alt[1:].lower() in whole) if alt.startswith("=") else (alt.lower() in text) for alt in g)]


def say(tag: str, text: str = "") -> None:
    print(f"{tag} {text}".rstrip(), flush=True)


# What Orca sent to its speech server, read from its debug log. The kit's speech.txt (screenreader.sh) filters single lines of the form
# `SPEECH OUTPUT: '<text>'{...}`, but Orca wraps the voice dict over several lines for some utterances (a lone character, as the caret
# steps speak, and a key echo), so those never reached speech.txt: runs 3455, 3516 and 3553 showed Orca speaking 'h', 'e' and 'l' in its
# log while the capture said []. A key echo goes to speech-dispatcher without a SPEECH OUTPUT line (`Speaking '<speak>..F5</speak>'`).
SPOKEN = re.compile(r"^[0-9:.]+ - (?:SPEECH OUTPUT: '(?P<out>.*)'\{|SPEECH DISPATCHER: Speaking '<speak>(?:<mark[^>]*/>)?(?P<ssml>.*?)</speak>')", re.MULTILINE)


def spoken() -> list[str]:
    try:
        with open(ORCA_DEBUG, encoding="utf-8", errors="replace") as f:
            text = f.read()
    except OSError:
        text = ""
    heard = [m.group("out") if m.group("out") is not None else m.group("ssml") for m in SPOKEN.finditer(text)]
    if heard:
        return heard
    try:
        with open(SPEECH, encoding="utf-8", errors="replace") as f:
            return f.read().splitlines()
    except OSError:
        return []


def app_lines() -> list[str]:
    try:
        with open(APP_OUT, encoding="utf-8", errors="replace") as f:
            return f.read().splitlines()
    except OSError:
        return []


def run(cmd: list[str], timeout: float = 30) -> str:
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return out.stdout + out.stderr
    except (OSError, subprocess.TimeoutExpired) as error:
        return f"(failed: {error})"


def atspi_dump() -> str:
    return run(["/usr/bin/python3", ATSPI, "--dump"])


def find_icd() -> str | None:
    for pattern in ("/usr/share/vulkan/icd.d/lvp_icd*.json", "/etc/vulkan/icd.d/lvp_icd*.json"):
        hits = sorted(glob.glob(pattern))
        if hits:
            return hits[0]
    return None


def kwin_script(source: str, timeout: float = 10.0):
    """Runs a one-shot KWin script (org.kde.kwin.Scripting over busctl) and returns what it passed to emit(value).
    `print` goes to kwin.log only because the workflow exports QT_LOGGING_RULES before starting KWin; None if nothing came."""
    token = os.urandom(4).hex()
    marker = f"TRE_OUT {token} "
    path = os.path.join(KWIN_DIR, f"tre-script-{token}.js")
    with open(path, "w") as handle:
        handle.write(f'function emit(v) {{ print("{marker}" + JSON.stringify(v)); }}\n' + source)
    out = run(["busctl", "--user", "call", "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "loadScript", "ss", path,
               f"tre-{token}"], 10)
    match = re.search(r"i (\d+)", out)
    if not match:
        say("DIAG", f"KWin loadScript failed: {out.strip()}")
        return None
    run_out = run(["busctl", "--user", "call", "org.kde.KWin", f"/Scripting/Script{match.group(1)}", "org.kde.kwin.Script", "run"], 10)
    result = None
    end = time.monotonic() + timeout
    while time.monotonic() < end and result is None:
        try:
            with open(os.path.join(KWIN_DIR, "kwin.log"), errors="ignore") as text:
                for line in text:
                    if marker in line:
                        result = json.loads(line.split(marker, 1)[1])
        except OSError:
            pass
        time.sleep(0.2)
    run(["busctl", "--user", "call", "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", "s", f"tre-{token}"], 10)
    os.unlink(path)
    if result is None:
        say("DIAG", f"the KWin script printed nothing into kwin.log (run: {run_out.strip()!r}); is QT_LOGGING_RULES exported?")
    return result


WINDOWS = """
emit(workspace.windowList().map(function (w) {
    var c = w.clientGeometry, f = w.frameGeometry;
    return {caption: String(w.caption), cls: String(w.resourceClass), active: !!w.active, minimized: !!w.minimized,
            client: {x: c.x, y: c.y, width: c.width, height: c.height},
            frame: {x: f.x, y: f.y, width: f.width, height: f.height}};
}));
"""
ACTIVATE = """
var n = 0;
workspace.windowList().forEach(function (w) { if (String(w.caption).indexOf("%s") >= 0) { workspace.activeWindow = w; n++; } });
emit(n);
""" % CAPTION


def windows(title: str) -> list[dict]:
    found = kwin_script(WINDOWS)
    say(title, "KWin windows: " + json.dumps(found))
    return found or []


def app_window(found: list[dict]) -> dict | None:
    return next((w for w in found if CAPTION in w["caption"]), None)


def stage(before: list[str], action: list[str], missing: list) -> str:
    """Which link of key -> focus -> speech broke, from what the app printed since the key."""
    new = app_lines()[len(before):]
    keys = [line for line in new if line.startswith("KEY")]
    focus = [line for line in new if line.startswith("FOCUS")]
    if not keys:
        return "stage 1/2: the key never reached tre (no KEY line): KWin did not give the window keyboard focus, or kwin-input did not deliver"
    if action[1] == "Tab" and not focus:
        return "stage 3: tre got the key (%s) but no node gained focus (no FOCUS line)" % keys
    if not missing:
        return ""
    updates = [line for line in new if line.startswith("A11Y_UPDATE")]
    if not updates:
        return ("stage 3b: tre focus moved (%s) but the engine handed AT-SPI NO accessibility update after the key (no A11Y_UPDATE line): "
                "the update waits for a drawn frame and the compositor sent no frame callback" % (focus or keys))
    if focus and not any("moved=yes" in line for line in updates):
        return "stage 3c: %d update(s) followed the key but none moved the focus (%s)" % (len(updates), updates[-1])
    return "stage 4: tre focus moved (%s) and %d update(s) followed (last: %s) but Orca said nothing matching: AT-SPI focus event not emitted/received, or Orca has no active window" % (
        focus or keys, len(updates), updates[-1])


def orca_log() -> None:
    path = os.path.join(KWIN_DIR, "orca-debug.log")
    try:
        lines = open(path, errors="replace").read().splitlines()
    except OSError:
        say("DIAG", f"no {path}")
        return
    pick = [l for l in lines if re.search(r"python3|kwin-orca-app|focus|activate|window", l, re.I)]
    say("----", f"Orca debug log: {len(pick)} of {len(lines)} lines mention python/the app/focus/activate/window; last 80")
    say("\n".join(pick[-80:]))
    # Every focus event line Orca logged (so none is cut off by the tail above), and what it did with the ones about the app.
    events = [l for l in lines if re.search(r"state-changed:focused|state-changed:active|focus:|window:activate|locus of focus|active window", l, re.I)]
    say("----", f"Orca debug log: all {len(events)} focus/activate event lines (of {len(lines)})")
    say("\n".join(events[-600:]))
    # Orca (event_manager._ignore, default.py _on_focused_changed) drops a focus event silently when the source "lacks focused
    # state", or when the frame above it cannot be the active window (not `active`, not `showing`, iconified, app unknown to AT-SPI).
    # Those decisions are logged near the event: print the lines that name them, then 8 lines of context after each focus event
    # whose line mentions one of the app's widgets.
    reasons = [l for l in lines if re.search(
        r"lacks focused state|did not update state|can be active window|lacks active state|lacks showing state|is iconified|"
        r"unknown to AT-SPI2|could not find top-level|Ignoring|Not ignoring|obsoleted|is in frame|not in the active window", l)]
    say("----", f"Orca debug log: {len(reasons)} lines that say why an event was ignored or a window refused; last 300")
    say("\n".join(reasons[-300:]))
    widgets = re.compile(r"Save|Subscribe|Name|Item [123]|Fruit|kwin-orca-app")
    shown = []
    for i, l in enumerate(lines):
        if re.search(r"state-changed:focused|focus:", l) and widgets.search(l):
            shown.append("\n".join(lines[max(0, i - 1):i + 9]))
    say("----", f"Orca debug log: {len(shown)} focus events of the app's widgets, each with its following lines; last 20")
    say("\n--\n".join(shown[-20:]))


def read_file(path: str) -> str:
    try:
        return open(path, errors="replace").read().rstrip()
    except OSError as error:
        return f"(no {path}: {error})"


def states(name: str = "") -> str:
    """The AT-SPI state set of the app's windows and of every focused or active node (and of the nodes named `name`)."""
    args = ["--states", "--app", "python"] + (["--name", name] if name else [])
    return run(["/usr/bin/python3", ATSPI, *args])


def start_listener(path: str):
    """The AT-SPI event listener (tools/ci/kwin/atspi-events.py): what any screen reader would be sent, started before the app."""
    handle = open(path + ".err", "w")
    proc = subprocess.Popen(["/usr/bin/python3", os.path.join(ROOT, "tools", "ci", "kwin", "atspi-events.py"), path],
                            stdout=handle, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and "LISTENING" not in read_file(path):
        time.sleep(0.2)
    say("INFO", "AT-SPI event listener: " + read_file(path)[:300] + " " + read_file(path + ".err")[:500])
    return proc


def stop_listener(proc, path: str) -> None:
    proc.terminate()
    try:
        proc.wait(5)
    except subprocess.TimeoutExpired:
        proc.kill()
    say("----", "AT-SPI events seen by the standalone listener, in full")
    say(read_file(path))


SENTINEL = "hunter2xyz"


def echoed(utterances: list[str]) -> list[str]:
    """The utterances that speak what was typed: a lone typed character (letter or digit, any case, punctuation ignored), a
    spelling-out or a word echo of the sentinel, or the word `hunter`. Orca saying "password", "edit" or "star" is allowed."""
    found = []
    for utterance in utterances:
        plain = re.sub(r"[^a-z0-9 ]", "", utterance.lower()).strip()
        if plain in set(SENTINEL) or "hunter" in plain or SENTINEL in plain.replace(" ", ""):
            found.append(utterance)
    return found


def type_sentinel() -> list[str]:
    """Types the sentinel with `kwin-input key`, one key per character; returns what Orca spoke from the first key on until it was quiet."""
    mark = len(spoken())
    for char in SENTINEL:
        run(["kwin-input", "key", char], 15)
        time.sleep(0.15)
    time.sleep(3)
    return spoken()[mark:]


def key_lines_since(before: int) -> list[str]:
    return [line for line in app_lines()[before:] if line.startswith("KEY")]


def secret_cases() -> int:
    """Orca never reads the characters of a password field, in an ordinary window (an `obscured` text input and a `secret_input`
    expose no value and no length on AT-SPI: docs/guide/accessibility.md). Each field gets the keyboard focus by Tab and the sentinel typed;
    the keys must have reached the window (else the check proves nothing and fails), and what Orca spoke must not echo them.
    Returns the number of failed checks."""
    failed = 0
    for field in ("Secret", "Masked"):
        before = len(app_lines())
        run(["kwin-input", "key", "Tab"], 15)
        end = time.monotonic() + 8
        while time.monotonic() < end and f"FOCUS {field}" not in app_lines()[before:]:
            time.sleep(0.25)
        if f"FOCUS {field}" not in app_lines()[before:]:
            failed += 1
            say("FAIL", f"{field}: Tab did not give the field the keyboard focus; app: {app_lines()[before:]}")
            continue
        time.sleep(1.5)
        before = len(app_lines())
        heard = type_sentinel()
        if field == "Secret":
            # A secret_input shows no key to key handlers; the window's proof of delivery is the length it reports.
            lengths = [int(line.split()[1]) for line in app_lines()[before:] if line.startswith("SECRET_INPUT")]
            keys = ["x"] * (max(lengths) if lengths else 0)
        else:
            keys = key_lines_since(before)
        say("INFO", f"{field}: the window saw {len(keys)} key line(s): {keys}")
        say("INFO", f"{field}: Orca spoke {heard}")
        if len(keys) < len(SENTINEL):
            failed += 1
            say("FAIL", f"{field}: only {len(keys)} of {len(SENTINEL)} typed keys reached the window, so the silence below proves nothing")
            continue
        leaked = echoed(heard)
        if leaked:
            failed += 1
            say("FAIL", f"{field}: Orca spoke typed characters of the password field: {leaked}")
        else:
            say("PASS", f"{field}: Orca spoke none of the typed characters ({len(heard)} other utterance(s))")
    tree = atspi_dump()
    if "hunter" in tree:
        failed += 1
        say("FAIL", "the AT-SPI tree names or shows what was typed into a password field")
    else:
        say("PASS", "the AT-SPI tree (roles and names) holds no typed character sequence")
    return failed


def orca_debug_mark() -> int:
    try:
        return os.path.getsize(ORCA_DEBUG)
    except OSError:
        return 0


NOISE = re.compile(r"AXUtilities|FOCUS MANAGER|AXObject: Clearing|SCRIPT UTILITIES|GSETTINGS REGISTRY|Active window")


def orca_debug_since(mark: int, limit: int = 30) -> list[str]:
    """What Orca logged after `mark`, without the focus bookkeeping; the last `limit` lines (why it spoke nothing, if it did not)."""
    try:
        with open(ORCA_DEBUG, "rb") as f:
            f.seek(mark)
            lines = f.read().decode("utf-8", "replace").splitlines()
    except OSError:
        return []
    return [line[:240] for line in lines if not NOISE.search(line)][-limit:]


def text_control() -> bool:
    """The positive control, in `Notes` (a plain text input with a value on AT-SPI, focused by the Tab step before): the sentinel typed
    there. True when Orca spoke any typed character, which is what makes the password silence mean something."""
    before = len(app_lines())
    mark = orca_debug_mark()
    heard = type_sentinel()
    say("INFO", f"control (plain text input Notes): the window saw {len(key_lines_since(before))} key line(s); Orca spoke {heard}")
    if echoed(heard):
        say("INFO", f"CONTROL ECHOES: Orca does speak typed characters of a plain field here, so its silence for the password fields means something: {echoed(heard)}")
        return True
    say("WARN", "control did not echo: Orca spoke no typed character of the plain field either, so the password result only shows the same silence")
    say("INFO", "Orca debug after the control keys: " + " | ".join(orca_debug_since(mark, 25)))
    return False


def text_cases(events_log: str) -> int:
    """Orca for a text input's caret and selection and for `Window.announce` (TRE-7): the keys move the caret in `Notes`, F5
    selects its first word, Return on `Announce` raises a live announcement; every step but F5 needs its speech, and F5 needs its events on the AT-SPI bus. Returns the failures."""
    failed = 0
    for n, (action, groups, asserted) in enumerate(TEXT_STEPS):
        mark, before, dbg = len(spoken()), app_lines(), orca_debug_mark()
        seen = len(read_file(events_log).splitlines())
        run(["kwin-input", *action], 15)
        end = time.monotonic() + 8
        missing = groups
        while time.monotonic() < end:
            missing = missing_groups(groups, spoken()[mark:])
            if not missing:
                break
            time.sleep(0.25)
        new = spoken()[mark:]
        want = " ".join(action)
        if missing and asserted:
            failed += 1
            say("FAIL", f"{want}: missing {[' / '.join(g) for g in missing]}; spoken: {new}; app: {app_lines()[len(before):]}; {stage(before, action, missing)}")
        elif missing:
            say("INFO", f"{want} (print-only): Orca spoke {new}, expected one of {[' / '.join(g) for g in missing]}; app: {app_lines()[len(before):][:3]}")
            say("INFO", f"  Orca debug after {want}: " + " | ".join(orca_debug_since(dbg)))
        else:
            say("PASS", f"{want}: {new}")
        if action[-1] in BUS_EVENTS:
            sent = read_file(events_log).splitlines()[seen:]
            lost = missing_events(BUS_EVENTS[action[-1]], sent)
            failed += 1 if lost else 0
            say("FAIL" if lost else "PASS", f"{want}: AT-SPI events from Notes, missing {lost}" + (f"; seen: {sent}" if lost else ""))
        if n == 0:
            text_control()
    return failed


def attempt(env: dict) -> int:
    """One run of the app: 0 pass, 1 a check failed, 2 the window never appeared."""
    failed = 0
    events_log = os.path.join(KWIN_DIR, "atspi-events.log")
    listener = start_listener(events_log)
    log = open(APP_OUT, "w")
    proc = subprocess.Popen([sys.executable, "-u", os.path.join(HERE, "kwin_orca_app.py")], env=env, stdout=log,
                            stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    mapped = False
    dump = ""
    end = time.monotonic() + 40
    while time.monotonic() < end and proc.poll() is None:
        dump = atspi_dump()
        if CAPTION in dump or "Subscribe" in dump:
            mapped = True
            break
        time.sleep(1)
    time.sleep(1.5)
    log.flush()
    say("----", f"app output ({APP_OUT}), exit code {proc.poll()}")
    say("\n".join(app_lines()))
    say("----", "AT-SPI tree")
    say(atspi_dump() if proc.poll() is None else dump)
    if proc.poll() is not None:
        say("DIAG", "the tre process exited before showing up on AT-SPI: read its output above (GPU adapter? Wayland surface?)")
        listener.terminate()
        return 2
    if not mapped:
        say("DIAG", "tre is running but never appeared on the AT-SPI bus within 40 s")
        say("----", "speech so far")
        say("\n".join(spoken()))
        listener.terminate()
        proc.terminate()
        return 2
    say("INFO", "MAPPED: the tre window is on the AT-SPI bus")
    say("INFO", "top-level node is a frame named after the window: " + str(f"frame: '{CAPTION}'" in dump))
    time.sleep(2)

    # 1. KWin: who is active, then activate the app's window
    found = windows("BEFORE-ACTIVATE")
    win = app_window(found)
    say("INFO", "app window known to KWin: " + ("yes" if win else "NO (not in KWin's window list)"))
    say("INFO", f"KWin activation script touched {kwin_script(ACTIVATE)} window(s)")
    time.sleep(1)
    win = app_window(windows("AFTER-ACTIVATE"))
    say("INFO", "app window active in KWin: " + str(bool(win and win["active"])))
    say("INFO", "app saw WINDOW_FOCUS: " + str([l for l in app_lines() if l.startswith("WINDOW_FOCUS")]))
    # 2. AT-SPI focus on Save (Orca should speak it when it follows AT-SPI focus)
    say("INFO", "AT-SPI states before any focus request:")
    say(states("Save"))
    focus_mark = mark = len(spoken())
    before = app_lines()
    say("INFO", "atspi-focus Save: " + run(["/usr/bin/python3", ATSPI, "--role", "button", "--name", "Save", "--timeout", "5"]).strip())
    time.sleep(1.5)
    say("INFO", "after atspi focus: app printed " + str(app_lines()[len(before):]) + "; Orca spoke " + str(spoken()[mark:]))
    # 3. pointer click on Save: the window's client area origin plus the button's center
    if win:
        x = win["client"]["x"] + 60
        y = win["client"]["y"] + 18
        mark, before = len(spoken()), app_lines()
        say("INFO", f"pointer click at {x},{y} (window client origin {win['client']['x']},{win['client']['y']})")
        run(["kwin-input", "move", str(x), str(y), "click"], 15)
        time.sleep(1.5)
        say("INFO", "after click: app printed " + str(app_lines()[len(before):]) + "; Orca spoke " + str(spoken()[mark:]))
        windows("AFTER-CLICK")
    else:
        say("INFO", "no pointer click: KWin does not list the window")

    steps = STEPS
    focus_lines = [line for line in app_lines() if line.startswith("FOCUS")]
    if focus_lines and focus_lines[-1] == "FOCUS Save":
        # The click or the AT-SPI request already focused Save, so Tab goes on to Subscribe: Save is checked above.
        steps = STEPS[1:]
        heard = "\n".join(spoken()[focus_mark:]).lower()
        missing = [g for g in STEPS[0][1] if not any(alt.lower() in heard for alt in g)]
        say("FAIL" if missing else "PASS", f"focus Save (click / AT-SPI): spoken {spoken()[focus_mark:]}, missing {missing}")
        failed += 1 if missing else 0
    first = True
    for action, groups in steps:
        mark, before = len(spoken()), app_lines()
        run(["kwin-input", *action], 15)
        want = " ".join(action)
        end = time.monotonic() + 8
        missing = groups
        while time.monotonic() < end:
            text = "\n".join(spoken()[mark:]).lower()
            missing = [g for g in groups if not any(alt.lower() in text for alt in g)]
            if not missing:
                break
            time.sleep(0.25)
        new = spoken()[mark:]
        why = stage(before, action, missing)
        if missing:
            failed += 1
            say("FAIL", f"{want}: missing {[' / '.join(g) for g in missing]}; spoken: {new}; app: {app_lines()[len(before):]}; {why}")
        else:
            say("PASS", f"{want}: {new}")
        if first:
            first = False
            say("INFO", "AT-SPI states right after the first key (the node tre focused should say `focused`, the frame `active`):")
            say(states("Subscribe"))
            say("INFO", "AT-SPI events so far:")
            say(read_file(events_log))
    failed += secret_cases()
    failed += text_cases(events_log)
    failed += selection_cases(events_log, (win["client"]["x"], win["client"]["y"]) if win else None)
    say("----", "everything spoken")
    say("\n".join(spoken()))
    say("----", "app output at the end")
    say("\n".join(app_lines()))
    windows("END")
    say("----", "AT-SPI states at the end")
    say(states())
    orca_log()
    stop_listener(listener, events_log)
    proc.terminate()
    time.sleep(1)
    return 1 if failed else 0


def main() -> int:
    env = dict(os.environ)
    env.pop("DISPLAY", None)
    icd = find_icd()
    say("INFO", f"lavapipe ICD: {icd}")
    if icd:
        env["VK_ICD_FILENAMES"] = icd
    env["WGPU_BACKEND"] = "vulkan"
    env["TESS_RE_A11Y_LOG"] = "1"  # the engine prints an A11Y_UPDATE line per accessibility update it hands to AT-SPI
    env.setdefault("RUST_LOG", "info")
    for name in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "GTK_A11Y", "NO_AT_BRIDGE"):
        say("INFO", f"{name}={env.get(name)}")
    say("INFO", "vulkaninfo: " + (subprocess.run("vulkaninfo --summary 2>&1 | grep -iE 'deviceName|driverName|ERROR' | head",
                                                  shell=True, capture_output=True, text=True, env=env).stdout.strip() or "(none)"))
    code = attempt(env)
    say("SUMMARY", "result (0 pass, 1 a check failed, 2 window never appeared): " + str(code))
    return code


if __name__ == "__main__":
    sys.exit(main())
