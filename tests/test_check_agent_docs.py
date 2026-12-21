import importlib.util
from pathlib import Path

import pytest

_spec = importlib.util.spec_from_file_location(
    "check_agent_docs", Path(__file__).resolve().parents[1] / "tools" / "check_agent_docs.py"
)
assert _spec and _spec.loader
cad = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cad)


def _repo(tmp_path: Path, agents: str, claude: str = "@AGENTS.md\n") -> Path:
    (tmp_path / "AGENTS.md").write_text(agents)
    (tmp_path / "CLAUDE.md").write_text(claude)
    (tmp_path / "tools").mkdir()
    (tmp_path / "tools" / "real.py").write_text("")
    return tmp_path


def test_a_clean_repo_passes(tmp_path: Path) -> None:
    root = _repo(tmp_path, "# x\nRun `tools/real.py --flag`; `tools/<name>.py` is a placeholder.\n")
    assert cad.check(root) == []


@pytest.mark.parametrize(
    ("agents", "claude", "expected"),
    [
        ("a\n" * 151, "@AGENTS.md\n", "151 lines"),
        ("x" * 8004, "@AGENTS.md\n", "tokens"),
        ("see `tools/gone.py`\n", "@AGENTS.md\n", "does not exist"),
        ("ok\n", "@AGENTS.md\nmore\n", "CLAUDE.md"),
        ("host 192.168." + "4.202\n", "@AGENTS.md\n", "LAN address"),
        ("at /home/" + "phil/x\n", "@AGENTS.md\n", "home path"),
        ("t ghp_" + "a" * 20 + "\n", "@AGENTS.md\n", "token"),
    ],
)
def test_each_problem_is_reported(tmp_path: Path, agents: str, claude: str, expected: str) -> None:
    problems = cad.check(_repo(tmp_path, agents, claude))
    assert any(expected in p for p in problems), problems


def test_this_repo_passes() -> None:
    assert cad.check(Path(__file__).resolve().parents[1]) == []
