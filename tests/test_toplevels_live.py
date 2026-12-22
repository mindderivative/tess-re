"""`App.toplevels` against a real compositor (TRE-4 plan, test 3): the host thread, on a private sway.

A "watcher" process makes the watch and prints what it sees as JSON lines; a "window" process opens a
window with a unique title. Neither has `DISPLAY` (no X11 to fall back on). Parent and children never
touch the real session: the compositor is private (`compositor` fixture).

**What this proves depends on the sway.** `ext_foreign_toplevel_list_v1` is in sway 1.10 and later; the
CI runner's sway is Ubuntu's, which may be older. Where the compositor has no list, the test checks the
other half of the contract on a real connection: `supports("toplevel_list")` is False and `toplevels()`
raises `UnsupportedPlatform`. Where it has one, the watcher must see the window open with its title, a
change when the title is set, the window close when its process ends, and (with the wlr manager) control:
`close()` on the window ends its process.
"""

import json
import os
import select
import subprocess
import sys
import time
import uuid

import pytest

pytestmark = pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Wayland, Linux only")

WATCHER = r"""
import json, sys, threading
import tess_re
from tess_re import App, UnsupportedPlatform

title = sys.argv[1]

def say(**fields):
    print(json.dumps(fields), flush=True)

app = App()
say(event="start", display=bool(__import__("os").environ.get("DISPLAY")),
    list=tess_re.supports("toplevel_list", refresh=True),
    control=tess_re.supports("toplevel_control", refresh=True))
try:
    watch = app.toplevels(
        on_open=lambda t: say(event="open", id=t.id, title=t.title, control=t.control,
                              state=sorted(t.state) if t.state is not None else None),
        on_change=lambda t: say(event="change", id=t.id, title=t.title, control=t.control,
                                state=sorted(t.state) if t.state is not None else None),
        on_close=lambda t: say(event="close", id=t.id, title=t.title, alive=t.alive),
    )
except UnsupportedPlatform as error:
    say(event="unsupported", message=str(error))
    raise SystemExit(0)
say(event="watching", titles=[w.title for w in watch.windows])
handle = app.thread_handle()

def commands():
    for line in sys.stdin:
        command = line.strip()
        if command == "stop":
            break
        if command.startswith("close "):
            wanted = command[6:]
            def ask():
                for w in watch.windows:
                    if w.title == wanted:
                        try:
                            w.close()
                            say(event="asked", title=wanted)
                        except UnsupportedPlatform as error:
                            say(event="refused", title=wanted)
            handle.call_soon(ask)
    handle.stop()

threading.Thread(target=commands, daemon=True).start()
app.run(keep_alive=True)
"""

WINDOW = r"""
import sys
from tess_re import App, Window

app = App()
window = Window(200, 100, sys.argv[1])
window.root.set(fill=(20, 40, 60, 255))
app.add_window(window)
app.run()
"""


def spawn(code, *args, stdin=False):
    env = {k: v for k, v in os.environ.items() if k != "DISPLAY"}
    return subprocess.Popen(
        [sys.executable, "-I", "-c", code, *args],
        stdin=subprocess.PIPE if stdin else subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env,
    )


class Reader:
    """The JSON lines a child prints, read with a deadline."""

    def __init__(self, process):
        self.process = process
        self.lines = []

    def until(self, wanted, timeout=20.0):
        """The first line (new or already read) that `wanted(line)` accepts, or None."""
        end = time.time() + timeout
        seen = 0
        while True:
            while seen < len(self.lines):
                line = self.lines[seen]
                seen += 1
                if wanted(line):
                    return line
            if time.time() > end:
                return None
            if select.select([self.process.stdout], [], [], 0.2)[0]:
                raw = self.process.stdout.readline()
                if raw.startswith("{"):
                    self.lines.append(json.loads(raw))
            elif self.process.poll() is not None and not select.select([self.process.stdout], [], [], 0)[0]:
                return None


def stop(process):
    """Ends a child this test started (by its own handle, never by name)."""
    try:
        if process.stdin and not process.stdin.closed:
            process.stdin.write("stop\n")
            process.stdin.flush()
            process.stdin.close()
    except (BrokenPipeError, ValueError):
        pass
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def test_the_window_list_on_a_private_sway(compositor):
    title = f"tre-toplevel-{uuid.uuid4().hex[:12]}"
    watcher = spawn(WATCHER, title, stdin=True)
    window = None
    try:
        reader = Reader(watcher)
        start = reader.until(lambda line: line["event"] == "start")
        assert start is not None, "the watcher process printed nothing"
        assert start["display"] is False, "DISPLAY leaked into the child"
        if not start["list"]:
            raised = reader.until(lambda line: line["event"] == "unsupported")
            assert raised is not None, "toplevels() must raise UnsupportedPlatform where there is no list"
            assert "ext_foreign_toplevel_list_v1" in raised["message"]
            assert start["control"] is False
            return
        assert reader.until(lambda line: line["event"] == "watching") is not None
        window = spawn(WINDOW, title)
        opened = reader.until(lambda line: line["event"] == "open" and line["title"] == title)
        assert opened is not None, "the new window never appeared in the list"
        assert opened["id"] and len(opened["id"]) <= 32
        if start["control"]:
            # With the wlr manager and a unique title, the window is joined: state and control.
            joined = opened if opened["control"] else reader.until(
                lambda line: line["event"] == "change" and line["title"] == title and line["control"]
            )
            assert joined is not None, "the wlr handle was never joined to the window"
            assert joined["state"] is not None
            watcher.stdin.write(f"close {title}\n")
            watcher.stdin.flush()
            assert reader.until(lambda line: line["event"] == "asked") is not None
            closed = reader.until(lambda line: line["event"] == "close" and line["title"] == title)
            assert closed is not None and closed["alive"] is False
            assert window.wait(timeout=20) is not None, "close() did not end the window's process"
        else:
            window.terminate()
            window.wait(timeout=20)
            closed = reader.until(lambda line: line["event"] == "close" and line["title"] == title)
            assert closed is not None and closed["alive"] is False
    finally:
        if window is not None and window.poll() is None:
            window.kill()
            window.wait()
        stop(watcher)
