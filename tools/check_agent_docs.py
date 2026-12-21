#!/usr/bin/env python3
"""Deterministic checks of the agent instruction files (stdlib only; copy into any repo).

Fails (exit 1) when:
  * AGENTS.md is over 150 lines or over 2,000 tokens (bytes / 4);
  * a backticked path under tools/, docs/, src/, tests/ or .forgejo/ in AGENTS.md does not exist;
  * CLAUDE.md is not the single line `@AGENTS.md`;
  * AGENTS.md leaks something a public repo must not carry: the LAN address, /home/phil paths,
    or a token-looking string.

    python3 tools/check_agent_docs.py [--fix] [repo-root]

`--fix` first moves a section that a tool (for example `graphify claude install`) appended to CLAUDE.md into
AGENTS.md and restores CLAUDE.md, then runs the checks.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

MAX_LINES = 150
MAX_TOKENS = 2000
PATH_PREFIXES = ("tools/", "docs/", "src/", "tests/", ".forgejo/")
LEAKS = {
    "LAN address": re.compile(r"192\.168\.\d+\.\d+"),
    "home path": re.compile(r"/home/phil"),
    "token": re.compile(r"\b(?:ghp_|gho_|glpat-|github_pat_)\w{10,}|\b[0-9a-f]{40,}\b"),
}
_PLACEHOLDER = re.compile(r"[<>*{}$]|\.\.\.")
IMPORT = "@AGENTS.md\n"


def sections(text):
    """Split into (heading, body) pairs at `## ` headings; the preamble has heading None."""
    parts = re.split(r"(?m)^(?=## )", text)
    return [(p.splitlines()[0] if p.startswith("## ") else None, p) for p in parts if p]


def fix(root: Path) -> None:
    """Move a section a tool appended to CLAUDE.md into AGENTS.md (unless AGENTS.md has that heading), then restore CLAUDE.md."""
    agents, claude = root / "AGENTS.md", root / "CLAUDE.md"
    current = claude.read_text(encoding="utf-8") if claude.is_file() else ""
    if current == IMPORT:
        return
    have = {h for h, _ in sections(agents.read_text(encoding="utf-8")) if h}
    moved = [body for h, body in sections(current) if h and h not in have]
    if moved:
        text = agents.read_text(encoding="utf-8").rstrip("\n") + "\n\n" + "\n".join(b.strip("\n") + "\n" for b in moved)
        agents.write_text(text, encoding="utf-8")
        print(f"moved {len(moved)} section(s) into AGENTS.md")
    claude.write_text(IMPORT, encoding="utf-8")
    print("restored CLAUDE.md")


def check(root: Path) -> list[str]:
    problems: list[str] = []
    agents = root / "AGENTS.md"
    if not agents.is_file():
        return ["AGENTS.md is missing"]
    text = agents.read_text(encoding="utf-8")
    lines = text.count("\n") + (0 if text.endswith("\n") or not text else 1)
    tokens = len(text.encode("utf-8")) // 4
    if lines > MAX_LINES:
        problems.append(f"AGENTS.md has {lines} lines (limit {MAX_LINES})")
    if tokens > MAX_TOKENS:
        problems.append(f"AGENTS.md is about {tokens} tokens (limit {MAX_TOKENS})")
    for number, line in enumerate(text.splitlines(), 1):
        for span in re.findall(r"`([^`]+)`", line):
            words = span.split()
            word = words[0] if words else ""
            if word.startswith(PATH_PREFIXES) and not _PLACEHOLDER.search(word):
                if not (root / word.rstrip(",.;:")).exists():
                    problems.append(f"AGENTS.md:{number}: `{word}` does not exist")
        for name, pattern in LEAKS.items():
            if pattern.search(line):
                problems.append(f"AGENTS.md:{number}: public-repo leak ({name})")
    claude = root / "CLAUDE.md"
    if not claude.is_file() or claude.read_text(encoding="utf-8") != "@AGENTS.md\n":
        problems.append("CLAUDE.md must be exactly one line: @AGENTS.md")
    return problems


def main(argv: list[str]) -> int:
    args = [a for a in argv[1:] if a != "--fix"]
    root = Path(args[0]) if args else Path(__file__).resolve().parent.parent
    if "--fix" in argv[1:]:
        fix(root)
    problems = check(root)
    for problem in problems:
        print(problem)
    if not problems:
        print("ok: agent docs are within size, paths exist, no leaks, CLAUDE.md imports AGENTS.md")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
