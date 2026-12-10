#!/usr/bin/env python3
"""What Orca SPEAKS for a tre window, on a real KWin (kwin_wayland --virtual) in a throwaway CI session. EXPERIMENT.

Run by `.forgejo/workflows/kwin-orca.yml` inside `localhost/tess-ci-kwin:arch` after `kwin-session.sh start` and
`screenreader.sh start` (needs WAYLAND_DISPLAY, XDG_RUNTIME_DIR, the session bus, SR_SPEECH, `kwin-input`). Not collected
by pytest. Whether a tre (winit/wgpu) window opens in that session without a GPU is the open question, so it is
diagnostic-first: it launches `tests/kwin_orca_app.py` on lavapipe (software Vulkan), prints the app's stdout/stderr,
whether the window shows up on the AT-SPI bus and the tree summary, and only then drives the keyboard and asserts speech.
Exit 0 = window up and every utterance heard; 1 = a check failed; 2 = the window never appeared (diagnostics printed).

Expected speech per step (Orca's wording varies by version: every group needs ONE of its alternatives, case-insensitive,
somewhere in what was spoken since the key was sent):

  key      window must speak
  Tab      "Save" + "button"
  Tab      "Subscribe" + "check box"/"checkbox" + "not checked"/"unchecked"
  space    "checked"
  Tab      "Name" + "text"/"edit"/"entry"
  Tab      "Item 1" + "1 of 3"
  Tab      "Fruit" + "collapsed"
  Return   "expanded"
  Return   "collapsed"
"""
import glob
import os
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
SPEECH = os.environ["SR_SPEECH"]
ATSPI = os.path.join(ROOT, "tools", "ci", "kwin", "atspi-focus.py")
APP_OUT = os.path.join(os.environ.get("KWIN_CI_DIR", "/tmp"), "kwin-orca-app.log")

# (what we do, [group of alternatives, ...]); every group needs one hit in the speech after the action.
STEPS = [
    (["key", "Tab"], [["Save"], ["button"]]),
    (["key", "Tab"], [["Subscribe"], ["check box", "checkbox"], ["not checked", "unchecked", "not selected"]]),
    (["key", "space"], [["checked"]]),
    (["key", "Tab"], [["Name"], ["text", "edit", "entry"]]),
    (["key", "Tab"], [["Item 1"], ["1 of 3"]]),
    (["key", "Tab"], [["Item 2"], ["2 of 3"]]),
    (["key", "Tab"], [["Item 3"], ["3 of 3"]]),
    (["key", "Tab"], [["Fruit"], ["collapsed", "expandable"]]),
    (["key", "Return"], [["expanded"]]),
    (["key", "Return"], [["collapsed"]]),
]
failed = 0


def say(tag: str, text: str = "") -> None:
    print(f"{tag} {text}".rstrip(), flush=True)


def spoken() -> list[str]:
    try:
        with open(SPEECH, encoding="utf-8", errors="replace") as f:
            return f.read().splitlines()
    except OSError:
        return []


def atspi_dump() -> str:
    out = subprocess.run(["/usr/bin/python3", ATSPI, "--dump"], capture_output=True, text=True, timeout=30)
    return out.stdout + out.stderr


def find_icd() -> str | None:
    for pattern in ("/usr/share/vulkan/icd.d/lvp_icd*.json", "/etc/vulkan/icd.d/lvp_icd*.json"):
        hits = sorted(glob.glob(pattern))
        if hits:
            return hits[0]
    return None


def main() -> int:
    global failed
    env = dict(os.environ)
    env.pop("DISPLAY", None)
    icd = find_icd()
    say("INFO", f"lavapipe ICD: {icd}")
    if icd:
        env["VK_ICD_FILENAMES"] = icd
    env["WGPU_BACKEND"] = "vulkan"
    env.setdefault("RUST_LOG", "info")
    for name in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "GTK_A11Y", "NO_AT_BRIDGE"):
        say("INFO", f"{name}={env.get(name)}")
    say("INFO", "vulkaninfo: " + (subprocess.run("vulkaninfo --summary 2>&1 | grep -iE 'deviceName|driverName|ERROR' | head",
                                                  shell=True, capture_output=True, text=True, env=env).stdout.strip() or "(none)"))
    log = open(APP_OUT, "w")
    proc = subprocess.Popen([sys.executable, "-u", os.path.join(HERE, "kwin_orca_app.py")], env=env, stdout=log,
                            stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    mapped = False
    dump = ""
    end = time.monotonic() + 40
    while time.monotonic() < end and proc.poll() is None:
        dump = atspi_dump()
        if "kwin-orca-app" in dump or "Subscribe" in dump:
            mapped = True
            break
        time.sleep(1)
    time.sleep(1.5)
    log.flush()
    say("----", f"app output ({APP_OUT}), exit code {proc.poll()}")
    say(open(APP_OUT, errors="replace").read())
    say("----", "AT-SPI tree")
    say(atspi_dump() if proc.poll() is None else dump)
    if proc.poll() is not None:
        say("DIAG", "the tre process exited before showing up on AT-SPI: read its output above (GPU adapter? Wayland surface? "
                    "'no GPU adapter' means lavapipe could not present to a surface of this KWin)")
        return 2
    if not mapped:
        say("DIAG", "tre is running but never appeared on the AT-SPI bus within 40 s: window not mapped, or AccessKit is not "
                    "connected to the a11y bus (is Orca/the bus up? see the speech so far below)")
        say("----", "speech so far")
        say("\n".join(spoken()))
        proc.terminate()
        return 2
    say("INFO", "MAPPED: the tre window is on the AT-SPI bus")
    time.sleep(2)
    for action, groups in STEPS:
        mark = len(spoken())
        subprocess.run(["kwin-input", *action], check=False, timeout=15)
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
        if missing:
            failed += 1
            say("FAIL", f"{want}: missing {[' / '.join(g) for g in missing]}; spoken: {new}")
        else:
            say("PASS", f"{want}: {new}")
    say("----", "everything spoken")
    say("\n".join(spoken()))
    say("----", "app output at the end")
    say(open(APP_OUT, errors="replace").read())
    proc.terminate()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
