"""The project writes US English: no British spellings in tracked text files.

A hit is reported as ``path:line:text``. ``cancelled``/``cancelling`` are accepted US usage and are
not in the word list; ``catalogue``, ``programme``, ``analyse`` and ``defence`` are left out too
(ambiguous or used in code).
"""

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

STEMS = [
    "colour", "centre", "centred", "centring", "grey", "behaviour", "neighbour", "favour", "honour",
    "licence", "labelled", "labelling", "artefact", "judgement", "travelled", "travelling",
    "modelled", "modelling", "millimetre", "anticlockwise",
]
ISE = [
    "initialis", "serialis", "optimis", "normalis", "recognis", "organis", "synchronis", "customis",
    "visualis", "minimis", "maximis", "summaris", "rasteris", "randomis", "materialis",
]
EMPHASISED = ["emphasised", "emphasises", "emphasising"]
BANNED = re.compile(
    "|".join(STEMS + [s + r"(?:e|ed|es|ing|er|ers|ation|ations)\b" for s in ISE] + EMPHASISED),
    re.IGNORECASE,
)

SKIP_PREFIXES = ("third_party/", "archive/", ".claude/", "tests/data/", "crates/engine-render/assets/fonts/")
SKIP_FILES = {"LOG.md", "Cargo.lock", "tests/test_us_english.py"}

# (path, substring of the line, reason): lines that keep a British spelling on purpose.
ALLOWLIST = [
    ("tests/test_dpi_scaling.py", "colour", "deliberately unknown property name"),
    ("tests/test_gpu_health.py", "colour", "deliberately unknown property name"),
    ("tests/test_grid.py", "colour=1", "deliberately unknown property name"),
    ("tests/test_layout_props.py", "colour=1", "deliberately unknown property name"),
    ("tests/test_listeners.py", "colour=", "deliberately unknown keyword"),
    ("tests/test_node_props.py", '"colour"', "deliberately unknown property name"),
    ("tests/test_outputs.py", "colour", "deliberately unknown field name"),
    ("tests/test_present_mode.py", "colour", "deliberately unknown property name"),
    ("tests/test_rich_text.py", "colour", "deliberately unknown span key"),
    ("tests/test_set_defaults.py", "colour=", "deliberately unknown property name"),
    ("tests/test_shader.py", "colour=1", "deliberately unknown property name"),
    ("tests/test_transform_origin.py", '"centre"', "deliberately invalid origin name"),
    ("tests/test_window_controls.py", "colour", "deliberately unknown property name"),
    ("tests/test_window_regions.py", "colour=1", "deliberately unknown property name"),
    ("tests/test_window_titlebar.py", "colour", "deliberately unknown property name"),
]


def _allowed(path: str, line: str) -> bool:
    return any(path == p and sub in line for p, sub, _reason in ALLOWLIST)


def _tracked() -> list[str]:
    out = subprocess.run(
        ["git", "ls-files"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout
    return [
        f
        for f in out.splitlines()
        if f not in SKIP_FILES
        and not f.startswith(SKIP_PREFIXES)
        and not f.rsplit("/", 1)[-1].startswith("LICENSE")
        and (ROOT / f).is_file()
    ]


def test_tracked_text_uses_us_english():
    hits: list[str] = []
    for path in _tracked():
        try:
            text = (ROOT / path).read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue  # binary
        for number, line in enumerate(text.splitlines(), 1):
            if BANNED.search(line) and not _allowed(path, line):
                hits.append(f"{path}:{number}:{line.strip()}")
    assert not hits, "British spellings (use US English):\n" + "\n".join(hits[:30])
