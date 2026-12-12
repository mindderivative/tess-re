"""`app.idle_watch` against a real compositor (`compositor` fixture: sway in `tools/sway_live.sh`,
KWin in `tools/kwin_live.sh`).

The **app** is a windowless tess_re `App` (`run(keep_alive=True)`: no GPU needed) that opens a
1-second watch and prints every `idle` / `resume` its handlers get. The test waits for `idle` (nobody
touches the private compositor), moves the compositor's virtual pointer (`live_compositor.input_device`)
and expects `resume`, then closes the watch and expects silence.

A compositor without `ext_idle_notifier_v1` (the CI runner's sway may be older than the one the owner
runs) makes `idle_watch` return `None`: the test then skips and says so, it does not fail.
"""

import json
import os
import subprocess
import sys
import time

import pytest

import live_compositor
import wl_data_control

pytestmark = [
    pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Wayland idle-notify is Linux only"),
    pytest.mark.usefixtures("compositor"),
]

APP = r"""
import json, sys, threading
from tess_re import App

app = App()
handle = app.thread_handle()


def out(obj):
    print(json.dumps(obj), flush=True)


watch = app.idle_watch(
    1.0,
    on_idle=lambda w: out({"ev": "idle", "idle": w.idle}),
    on_resume=lambda w: out({"ev": "resume", "idle": w.idle}),
)
out({"ev": "started", "watch": watch is not None})
if watch is None:
    sys.exit(0)


def reader():
    for line in sys.stdin:
        if line.strip() == "close":
            handle.call_soon(lambda: (watch.close(), out({"ev": "closed", "closed": watch.closed, "idle": watch.idle})))
        elif line.strip() == "stop":
            break
    handle.stop()


threading.Thread(target=reader, daemon=True).start()
app.run(keep_alive=True)
"""


class AppProcess(wl_data_control.Lines):
    def __init__(self):
        env = {k: v for k, v in os.environ.items() if k != "DISPLAY"}
        process = subprocess.Popen(
            [sys.executable, "-I", "-c", APP],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env,
        )
        super().__init__(process)

    def send(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def stop(self):
        try:
            self.send("stop")
            self.process.wait(timeout=10)
        except Exception:
            self.process.kill()
            self.process.wait(timeout=10)


def test_the_watch_reports_idle_then_resume_on_input_and_goes_quiet_when_closed():
    with live_compositor.input_device() as device:
        app = AppProcess()
        try:
            started = app.wait(lambda e: e["ev"] == "started", 30)
            assert started is not None, "the app did not start"
            if not started["watch"]:
                pytest.skip("this compositor has no ext_idle_notifier_v1 (idle_watch returned None)")
            idle = app.wait(lambda e: e["ev"] == "idle", 20)
            assert idle is not None, "no idle event after 1 s without input"
            assert idle["idle"] is True
            # Any input resumes: the virtual pointer moves.
            deadline = time.time() + 10
            resume = None
            step = 0
            while resume is None and time.time() < deadline:
                step += 1
                device.move(20 + 10 * (step % 5), 20 + 10 * (step % 3))
                resume = app.wait(lambda e: e["ev"] == "resume", 0.5)
            assert resume is not None, "no resume event after pointer input"
            assert resume["idle"] is False
            app.send("close")
            closed = app.wait(lambda e: e["ev"] == "closed", 10)
            assert closed == {"ev": "closed", "closed": True, "idle": False}
            # Left alone for longer than the watch's time: a closed watch says nothing.
            assert app.quiet(lambda e: e["ev"] in ("idle", "resume"), 2.5), app.describe()
        finally:
            app.stop()
