#!/usr/bin/env python3
"""tre's App clipboard on a real KWin (kwin_wayland --virtual) with real Klipper, in a throwaway CI session.

Run by `.forgejo/workflows/kwin-clipboard.yml` inside the `localhost/tess-ci-kwin:arch` image after
`tools/ci/kwin/kwin-session.sh start` (it needs WAYLAND_DISPLAY, XDG_RUNTIME_DIR and the session bus), with the
branch's wheel installed. The session is thrown away afterward, so nothing is saved or restored. Not collected
by pytest (no `test_` prefix); exit 0 = every check passed, 1 = a check failed, no tests run on a real desktop.

Needs `wl-copy`/`wl-paste` (wl-clipboard) and `busctl`. Checks, in order, with a unique marker nobody else uses:
  1. `supported()` names a data-control protocol, and Klipper answers on the session bus;
  2. wl-copy of the marker -> `clipboard_changed` with the marker's formats, own=False, NO data attribute;
     `read` returns the marker bytes; an unoffered format reads None; a read bound to the event's serial works;
  3. app write of text + a PNG -> `wl-paste --list-types` shows both and returns the exact bytes; the own event
     arrives once;
  4. serial: after another wl-copy a higher serial is announced and a read bound to the old one is refused;
  5. Klipper (a): a normal app write reaches Klipper's history;
  6. Klipper (b): a write with the password hint (`x-kde-passwordManagerHint` = b"secret") is offered with the
     hint, readable by wl-paste, and is NOT in Klipper's history (checked after a later normal write proved
     Klipper was still recording; a failure here is a finding about Klipper or the engine, not the script);
  6b. `Window.write_clipboard` / `read_clipboard` (a headless `Window`, no GPU) use the same connection: one own
     event, no hint, read-back, a foreign copy read, None for an image-only selection;
  7. Klipper (c): `clear()` raises an own event with no formats, and the selection ends up empty, or Klipper's
     "prevent empty clipboard" refilled it (reported, not a failure: that is Klipper's setting).
It prints formats, lengths and booleans, never clipboard content.
"""
import json
import os
import subprocess
import sys
import threading
import time

from tess_re import App, Window

BASE = "tre-clip-ci-%d-%s" % (os.getpid(), os.urandom(4).hex())
TEXT = "text/plain;charset=utf-8"
PLAIN = "text/plain"
PNG_MIME = "image/png"
HINT = "x-kde-passwordManagerHint"
PNG = b"\x89PNG\r\n\x1a\n" + bytes(range(256)) * 64
PROTOCOLS = ("ext-data-control-v1", "zwlr-data-control-v1")
KLIPPER = ("busctl", "--user", "--json=short", "call", "org.kde.klipper", "/klipper", "org.kde.klipper.klipper")
results: list[tuple[str, bool]] = []
failed = False


def mk(name: str) -> str:
    """A delimited marker: no marker is a substring of another."""
    return f"{BASE}:{name}:"


def check(name: str, ok: bool, detail: str = "") -> None:
    global failed
    failed |= not ok
    results.append((name, ok))
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail}]" if detail else ""), flush=True)


def info(text: str) -> None:
    print("INFO " + text, flush=True)


def sh(*args: str, timeout: float = 10) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(args, capture_output=True, timeout=timeout)


def copy(mime: str, text: str) -> None:
    """wl-copy forks and serves the selection; its stdio must not be pipes we would wait on."""
    subprocess.run(["wl-copy", "--type", mime, text], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, timeout=10)


def types() -> list[str]:
    return sorted(sh("wl-paste", "--list-types").stdout.decode(errors="replace").split())


def klipper(method: str, sig: str = "", *args: object) -> str | None:
    """One Klipper D-Bus call returning a string; None when the call failed."""
    cmd = list(KLIPPER) + [method] + ([sig, *map(str, args)] if sig else [])
    try:
        out = subprocess.run(cmd, capture_output=True, timeout=10)
        return json.loads(out.stdout)["data"][0] if out.returncode == 0 else None
    except (subprocess.TimeoutExpired, ValueError, KeyError, IndexError):
        return None


def klipper_history(limit: int = 20) -> list[str]:
    items: list[str] = []
    for index in range(limit):
        item = klipper("getClipboardHistoryItem", "i", index)
        if not item:
            break
        items.append(item)
    return items


def wait_history(marker: str, timeout: float = 6.0) -> int | None:
    """Index of the first history item containing `marker`, or None after `timeout`."""
    end = time.monotonic() + timeout
    while True:
        for index, item in enumerate(klipper_history()):
            if marker in item:
                return index
        if time.monotonic() >= end:
            return None
        time.sleep(0.25)


events: list[dict] = []
lock = threading.Lock()
app = App()
clip = app.clipboard


def on_change(event) -> None:
    with lock:
        events.append({"mimes": list(event.mimes), "primary": event.primary, "own": event.own,
                       "serial": event.serial,
                       "has_data": any(hasattr(event, n) for n in ("data", "text", "bytes", "content"))})


app.on("clipboard_changed", on_change)
handle = app.thread_handle()


def drain() -> None:
    """Forget the events so far (Klipper may announce selections of its own); match only what follows."""
    with lock:
        events.clear()


def wait_event(pred, timeout: float = 5.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        with lock:
            for e in events:
                if pred(e):
                    events.remove(e)
                    return e
        time.sleep(0.05)
    return None


def run() -> None:
    protocol = clip.supported()
    check("supported() names a data-control protocol", protocol in PROTOCOLS, str(protocol))
    if protocol is None:
        return
    check("Klipper answers on the session bus", klipper("getClipboardContents") is not None)
    klipper("clearClipboardHistory")
    time.sleep(1.0)
    drain()

    # 2. a foreign selection
    copy(TEXT, mk("foreign"))
    e = wait_event(lambda e: TEXT in e["mimes"] and not e["own"] and not e["primary"])
    check("wl-copy raises clipboard_changed (own=False, has the text format)", e is not None, str(e and e["mimes"]))
    check("the event carries no data attribute", e is not None and not e["has_data"])
    check("read returns the marker bytes", clip.read(TEXT, timeout=5.0) == mk("foreign").encode())
    check("an unoffered format reads None", clip.read(PNG_MIME, timeout=1.0) is None)
    serial = e["serial"] if e else None
    check("a read bound to the event's serial succeeds",
          e is not None and clip.read(TEXT, serial=serial, timeout=5.0) == mk("foreign").encode())

    # 3. our own write, read back by wl-paste
    drain()
    check("write() of text + png returns True", clip.write({TEXT: mk("mine").encode(), PNG_MIME: PNG}) is True)
    own = wait_event(lambda e: e["own"] and not e["primary"])
    check("the own event arrives (own=True, both formats)", own is not None and {TEXT, PNG_MIME} <= set(own["mimes"]))
    time.sleep(0.5)
    check("wl-paste lists both formats", {TEXT, PNG_MIME} <= set(types()), str(types()))
    check("wl-paste returns the exact text", sh("wl-paste", "--no-newline", "--type", TEXT).stdout == mk("mine").encode())
    check("wl-paste returns the exact png bytes", sh("wl-paste", "--type", PNG_MIME).stdout == PNG)
    check("no second own event for the compositor's echo", wait_event(lambda e: e["own"], 1.0) is None)

    # 4. a foreign copy invalidates the old serial
    own_serial = own["serial"] if own else None
    drain()
    copy(TEXT, mk("theirs"))
    later = wait_event(lambda e: not e["own"] and not e["primary"] and TEXT in e["mimes"])
    check("a later foreign copy raises a new event with a higher serial",
          later is not None and own_serial is not None and later["serial"] > own_serial)
    check("a read bound to the old serial is refused", clip.read(TEXT, serial=own_serial, timeout=2.0) is None)

    # 5. Klipper (a): a normal write is recorded
    drain()
    check("Klipper (a) setup: write() of text returns True",
          clip.write({TEXT: mk("k1").encode(), PLAIN: mk("k1").encode()}) is True)
    index = wait_history(mk("k1"))
    check("Klipper (a): a normal app write is in Klipper's history", index is not None,
          "history index %s" % index)

    # 6. Klipper (b): a password-hinted write is not kept
    drain()
    check("Klipper (b) setup: write() with the password hint returns True",
          clip.write({TEXT: mk("secret").encode(), HINT: b"secret"}) is True)
    time.sleep(0.5)
    listed = types()
    check("Klipper (b) setup: the hint is offered next to the text", {TEXT, HINT} <= set(listed), str(listed))
    check("Klipper (b) setup: the secret is readable by a paste target (so Klipper could have read it)",
          sh("wl-paste", "--no-newline", "--type", TEXT).stdout == mk("secret").encode())
    time.sleep(2.0)
    check("Klipper (b) setup: a later normal write still reaches Klipper (it kept recording)",
          clip.write({TEXT: mk("k2").encode(), PLAIN: mk("k2").encode()}) is True and wait_history(mk("k2")) is not None)
    where = wait_history(mk("secret"), timeout=0.0)
    check("Klipper (b): the password-hinted entry is NOT in Klipper's history", where is None,
          "found at history index %s: a finding about Klipper's hint handling" % where if where is not None else "")
    check("Klipper (b): the password-hinted entry is not Klipper's clipboard contents",
          mk("secret") not in (klipper("getClipboardContents") or ""))

    # 6b. the text path (Window.read_clipboard / write_clipboard) goes through the same connection
    drain()
    window = Window(width=100, height=50)
    check("legacy: write_clipboard returns True", window.write_clipboard(mk("legacy")) is True)
    own = wait_event(lambda e: e["own"] and not e["primary"])
    with lock:
        seen = [(e["own"], e["primary"], sorted(e["mimes"])) for e in events]
    check("legacy: one own event with both text formats", own is not None and {TEXT, PLAIN} <= set(own["mimes"]),
          "own=%s; other events still queued: %s" % (own and sorted(own["mimes"]), seen))
    check("legacy: no second own event", wait_event(lambda e: e["own"], 1.0) is None)
    check("legacy: read_clipboard reads the text back", window.read_clipboard() == mk("legacy"))
    check("legacy: wl-paste sees the text", sh("wl-paste", "--no-newline", "--type", TEXT).stdout == mk("legacy").encode())
    check("legacy: no password hint is offered", HINT not in types())
    copy(TEXT, mk("legacy-foreign"))
    wait_event(lambda e: not e["own"] and not e["primary"] and TEXT in e["mimes"])
    check("legacy: read_clipboard reads a foreign copy", window.read_clipboard() == mk("legacy-foreign"))
    copy(PNG_MIME, "x")
    wait_event(lambda e: not e["own"] and PNG_MIME in e["mimes"])
    check("legacy: read_clipboard is None when only an image is on offer", window.read_clipboard() is None)

    # 7. Klipper (c): clear
    drain()
    clip.clear()
    cleared = wait_event(lambda e: e["own"] and not e["primary"] and e["mimes"] == [])
    check("Klipper (c): clear() raises an own event with no formats", cleared is not None)
    time.sleep(1.5)
    refilled = wait_event(lambda e: not e["own"] and not e["primary"] and e["mimes"] != [], 0.1)
    empty = clip.mimes() == [] and types() == []
    check("Klipper (c): after clear() the selection is empty, or Klipper refilled it", empty or refilled is not None,
          "empty=%s refilled_by_another_client=%s" % (empty, refilled is not None))
    info("Klipper 'prevent empty clipboard' refilled the cleared clipboard: %s" % (refilled is not None))


def main() -> None:
    try:
        run()
    except Exception as error:  # type names only: nothing from the clipboard goes into a message
        check("the script ran to the end", False, "unexpected %s" % type(error).__name__)
    finally:
        handle.stop()


def watchdog() -> None:
    print("FAIL watchdog: the check did not finish in 180 s", flush=True)
    os._exit(1)


timer = threading.Timer(180.0, watchdog)
timer.daemon = True
timer.start()
threading.Thread(target=main, daemon=True).start()  # the loop thread must stay free: events are delivered on it
app.run(keep_alive=True)
timer.cancel()
print("RESULT: " + ("FAILED" if failed else "ALL PASSED") + f"  ({sum(ok for _, ok in results)}/{len(results)})")
sys.exit(1 if failed else 0)
