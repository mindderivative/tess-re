#!/usr/bin/env python3
"""Drag and drop between two tre windows on a real KWin (kwin_wayland --virtual), with real pointer input. Not collected by pytest.

Run by `.forgejo/workflows/kwin-dnd.yml` inside `localhost/tess-ci-kwin:arch` after `kwin-session.sh start` (needs WAYLAND_DISPLAY,
XDG_RUNTIME_DIR, the session bus, `kwin-input` with press/release, QT_LOGGING_RULES for KWin script output). Two processes of
`tests/kwin_dnd_app.py` (`source`, `target`), each its own window and log. Diagnostics (KWin's window list, geometry, both logs) are
printed BEFORE any assertion. KWin places new windows by its own policy, so a KWin script moves them to fixed, non-overlapping places;
the pointer is then driven in global coordinates (window client origin plus a local point), many small moves with short sleeps so KWin
delivers enter and motion to the target.

Scenarios: (1) drag out of the source and drop on the target: the source started it, the target saw both types and read the exact bytes,
the source heard drag_end "copy"; (2) release over empty space: drag_end "none"; (3) the same as (1) with a Node as the drag image
(and (3b) an RGBA tuple); (4) start_drag outside a handler is False.
Exit 0 = all passed; 1 = a check failed; 2 = a window never appeared.
"""
import glob
import json
import os
import re
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
KWIN_DIR = os.environ.get("KWIN_CI_DIR") or "/tmp"
TEXT = "text/plain;charset=utf-8"
URIS = "text/uri-list"
HELLO = b"hello kwin".hex()
URI_BYTES = b"file:///tmp/a.txt\r\n".hex()
SRC_POS, DST_POS = (50, 50), (700, 50)
EMPTY = (580, 600)  # between and below the two windows (screen 1280x800)


def say(tag, text=""):
    print(f"{tag} {text}".rstrip(), flush=True)


def run(cmd, timeout=30):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return out.stdout + out.stderr
    except (OSError, subprocess.TimeoutExpired) as error:
        return f"(failed: {error})"


def kwin_script(source, timeout=10.0):
    """A one-shot KWin script; returns what it passed to emit(value) (printed into kwin.log: needs QT_LOGGING_RULES)."""
    token = os.urandom(4).hex()
    marker = f"TRE_OUT {token} "
    path = os.path.join(KWIN_DIR, f"tre-script-{token}.js")
    with open(path, "w") as handle:
        handle.write(f'function emit(v) {{ print("{marker}" + JSON.stringify(v)); }}\n' + source)
    out = run(["busctl", "--user", "call", "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "loadScript", "ss", path, f"tre-{token}"], 10)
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
    return {caption: String(w.caption), cls: String(w.resourceClass), active: !!w.active,
            client: {x: c.x, y: c.y, width: c.width, height: c.height},
            frame: {x: f.x, y: f.y, width: f.width, height: f.height}};
}));
"""
PLACE = """
var n = 0;
workspace.windowList().forEach(function (w) {
    var c = String(w.caption);
    var at = c.indexOf("dnd-source") >= 0 ? [%d, %d] : c.indexOf("dnd-target") >= 0 ? [%d, %d] : null;
    if (at) { var f = w.frameGeometry; w.frameGeometry = ({x: at[0], y: at[1], width: f.width, height: f.height}); n++; }
});
emit(n);
""" % (*SRC_POS, *DST_POS)


def windows(title):
    found = kwin_script(WINDOWS)
    say(title, "KWin windows: " + json.dumps(found))
    return found or []


def find(found, caption):
    return next((w for w in found if caption in w["caption"]), None)


class App:
    def __init__(self, mode, env):
        self.mode = mode
        self.path = os.path.join(KWIN_DIR, f"kwin-dnd-{mode}.log")
        self.log = open(self.path, "w")
        self.proc = subprocess.Popen([sys.executable, "-u", os.path.join(HERE, "kwin_dnd_app.py"), mode], env=env, stdin=subprocess.PIPE,
                                     stdout=self.log, stderr=subprocess.STDOUT, text=True)

    def lines(self):
        try:
            with open(self.path, errors="replace") as f:
                return f.read().splitlines()
        except OSError:
            return []

    def events(self):
        out = []
        for line in self.lines():
            try:
                out.append(json.loads(line))
            except ValueError:
                pass
        return out

    def send(self, text):
        self.proc.stdin.write(text + "\n")
        self.proc.stdin.flush()

    def wait(self, pred, timeout, since=0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            for event in self.events()[since:]:
                if pred(event):
                    return event
            time.sleep(0.2)
        return None

    def stop(self):
        try:
            self.send("stop")
            self.proc.wait(5)
        except (OSError, subprocess.TimeoutExpired):
            self.proc.kill()


def pointer_drag(start, end, release_extra=()):
    """Move to `start`, press, many small moves to `end`, release. One kwin-input call so the button is held across it."""
    args = ["move", str(start[0]), str(start[1]), "sleep", "300", "press", "sleep", "300"]
    steps = 40
    for i in range(1, steps + 1):
        x = start[0] + (end[0] - start[0]) * i / steps
        y = start[1] + (end[1] - start[1]) * i / steps
        args += ["move", f"{x:.0f}", f"{y:.0f}", "sleep", "40"]
    args += ["sleep", "600", *release_extra, "release"]
    return run(["kwin-input", *args], 60)


def main():
    env = dict(os.environ)
    env.pop("DISPLAY", None)
    for pattern in ("/usr/share/vulkan/icd.d/lvp_icd*.json", "/etc/vulkan/icd.d/lvp_icd*.json"):
        hits = sorted(glob.glob(pattern))
        if hits:
            env["VK_ICD_FILENAMES"] = hits[0]
            break
    env["WGPU_BACKEND"] = "vulkan"
    for name in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR"):
        say("INFO", f"{name}={env.get(name)}")
    verbs = run(["kwin-input", "bogus"], 10)
    say("INFO", f"kwin-input answers to a bad command with: {verbs.strip()[:200]!r}")

    source, target = App("source", env), App("target", env)
    apps = (source, target)
    failures = []

    def finish(code):
        say("----", "source log")
        say("\n".join(source.lines()))
        say("----", "target log")
        say("\n".join(target.lines()))
        windows("END")
        for app in apps:
            app.stop()
        say("SUMMARY", f"result (0 pass, 1 a check failed, 2 a window never appeared): {code}; failures: {failures}")
        return code

    for app in apps:
        if app.wait(lambda e: e.get("ev") == "started", 60) is None:
            say("DIAG", f"the {app.mode} app never printed started (GPU adapter? Wayland surface?)")
            return finish(2)
    end = time.monotonic() + 40
    src = dst = None
    while time.monotonic() < end and not (src and dst):
        found = windows("WAIT")
        src, dst = find(found, "dnd-source"), find(found, "dnd-target")
        time.sleep(1)
    if not (src and dst):
        say("DIAG", "KWin never listed both windows")
        return finish(2)
    say("INFO", f"KWin moved {kwin_script(PLACE)} window(s)")
    time.sleep(1.5)
    found = windows("PLACED")
    src, dst = find(found, "dnd-source"), find(found, "dnd-target")
    say("INFO", f"source client {src and src['client']}, target client {dst and dst['client']}")
    if not (src and dst):
        return finish(2)
    s, d = src["client"], dst["client"]
    overlap = not (s["x"] + s["width"] <= d["x"] or d["x"] + d["width"] <= s["x"] or s["y"] + s["height"] <= d["y"] or d["y"] + d["height"] <= s["y"])
    say("INFO", f"windows overlap: {overlap}")
    if overlap:
        failures.append("windows overlap: KWin refused the placement script")
        return finish(1)
    card = (s["x"] + 80, s["y"] + 60)           # the card is at (20, 20), 120x80
    over_target = (d["x"] + 200, d["y"] + 150)
    say("INFO", f"press at {card}, target at {over_target}, empty space at {EMPTY}")

    def check(name, ok, detail=""):
        say("PASS" if ok else "FAIL", f"{name} {detail}".rstrip())
        if not ok:
            failures.append(name)

    def drag(icon, end, label):
        s_before, t_before = len(source.events()), len(target.events())
        source.send(f"icon {icon}")
        time.sleep(0.3)
        say("INFO", f"{label}: kwin-input -> {pointer_drag(card, end).strip()!r}")
        started = source.wait(lambda e: e.get("ev") == "start", 5, s_before)
        ended = source.wait(lambda e: e.get("ev") == "drag_end", 15, s_before)
        say("INFO", f"{label}: source events {source.events()[s_before:]}; target events {target.events()[t_before:]}")
        return started, ended, target.events()[t_before:]

    for icon, label in (("none", "1 drop on the target"), ("node", "3 node icon"), ("tuple", "3b tuple icon")):
        started, ended, got = drag(icon, over_target, label)
        check(f"{label}: start_drag returned True", bool(started and started["ok"]), str(started))
        enter = next((e for e in got if e["ev"] == "enter"), None)
        check(f"{label}: the target saw both types", bool(enter and TEXT in enter["mimes"] and URIS in enter["mimes"]), str(enter))
        drop = next((e for e in got if e["ev"] == "drop"), None)
        check(f"{label}: the target read the exact bytes", bool(drop and drop["data"].get(TEXT) == HELLO and drop["data"].get(URIS) == URI_BYTES), str(drop))
        check(f"{label}: the source heard drag_end copy", bool(ended and ended["action"] == "copy"), str(ended))
        time.sleep(1)

    started, ended, got = drag("none", EMPTY, "2 release over empty space")
    check("2: start_drag returned True", bool(started and started["ok"]), str(started))
    check("2: the source heard drag_end none", bool(ended and ended["action"] == "none"), str(ended))
    check("2: the target saw no drop", not any(e["ev"] == "drop" for e in got), str(got))

    before = len(source.events())
    source.send("outside")
    outside = source.wait(lambda e: e.get("ev") == "outside", 5, before)
    check("4: start_drag outside a handler is False", bool(outside and outside["ok"] is False), str(outside))
    return finish(1 if failures else 0)


if __name__ == "__main__":
    sys.exit(main())
