"""`tools/check_install_layout.py` passes: the installer's layout and the install check's refusals.

It runs as an ordinary user with a fake-root predicate, so it cannot prove real root ownership or the
real PAM stack (the script says so)."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_the_install_layout_and_every_refusal_of_the_install_check():
    done = subprocess.run(
        [sys.executable, str(ROOT / "tools" / "check_install_layout.py")], capture_output=True, text=True, timeout=120
    )
    assert done.returncode == 0, done.stdout + done.stderr
