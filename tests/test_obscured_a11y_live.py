"""An `obscured` (password) text input on the AT-SPI bus: a password-text role, and none of its text
anywhere a screen reader can read it (names, descriptions, the text interface), read over a private
AT-SPI bus (`atspi_env`).

Needs a Wayland compositor (run it with `tools/sway_live.sh`), `dbus-daemon`, `busctl`, `at-spi2-registryd`
and `dbus-fast`; skips without them. AT-SPI role numbers are `ATSPI_ROLE_*`.
"""

import json
import os
import subprocess
import sys
import time

import pytest

pytestmark = pytest.mark.skipif(
    not sys.platform.startswith("linux") or not os.environ.get("TESS_RE_PRIVATE_COMPOSITOR"),
    reason="needs a private compositor: tools/sway_live.sh -- pytest ...",
)

CHILD = """
import json, os, threading, time
from tess_re import App, Window
app = App()
w = Window(width=400, height=200, title="obscured-a11y")
w.root.set(flex_direction="vertical")
w.root.add_child(w.create("box", width=300, height=24, fill=(60, 60, 60, 255), role="status", label="Ready marker"))
w.root.add_child(w.create("text_input", text="hunter2", obscured=True, label="Secret field", width=300, height=30))
w.root.add_child(w.create("text_input", text="visible text", label="Plain field", width=300, height=30))
app.add_window(w)
threading.Thread(
    target=lambda: (time.sleep(2.0), print(json.dumps({"kind": "ready"}), flush=True), time.sleep(20), os._exit(0)),
    daemon=True,
).start()
app.run()
"""

PASSWORD_TEXT, ENTRY = 40, 79  # ATSPI_ROLE_*


@pytest.fixture(scope="module")
def seen():
    sys.path.insert(0, os.path.dirname(__file__))
    import atspi_env

    if not atspi_env.available():
        pytest.skip("needs dbus-daemon, busctl, at-spi2-registryd and dbus-fast (pip install dbus-fast)")
    env = atspi_env.AtspiEnvironment()
    child = subprocess.Popen(
        [sys.executable, "-c", CHILD], env=env.env(), stdout=subprocess.PIPE, text=True,
    )
    try:
        assert json.loads(child.stdout.readline())["kind"] == "ready"
        env.enable()
        root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
        found = {}
        deadline = time.time() + 15
        while time.time() < deadline and not found:
            for destination, path in env.children(*root):
                tree = env.tree(destination, path)
                if any(node[2] == "Ready marker" for node in tree):
                    for depth, role, name, d, p in tree:
                        found[name] = {
                            "role": role,
                            "everything": [
                                str(env.call(d, p, "org.freedesktop.DBus.Properties", "Get",
                                             "ss", "org.a11y.atspi.Accessible", "Description")),
                                # The text interface: absent (None) or its whole text.
                                str(env.call(d, p, "org.a11y.atspi.Text", "GetText", "ii", "0", "-1")),
                                str(env.attributes(d, p)),
                                str(name),
                            ],
                        }
        assert found, "the window's tree was never published on the a11y bus"
        yield found
    finally:
        child.kill()
        env.close()


def test_an_obscured_input_is_password_text_and_a_plain_one_is_an_entry(seen):
    assert seen["Secret field"]["role"] == PASSWORD_TEXT, seen["Secret field"]
    assert seen["Plain field"]["role"] == ENTRY, seen["Plain field"]


def test_no_part_of_the_obscured_text_is_on_the_bus(seen):
    for name, node in seen.items():
        assert "hunter2" not in " ".join(node["everything"]), (name, node)
