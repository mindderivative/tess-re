"""`tools/doc_examples.py`: finding the marked blocks of a guide page and running them.

It runs on temporary Markdown files and imports nothing of `tess_re`, so these tests need no GPU, display or
built extension.
"""

import os
import sys
from pathlib import Path

import pytest

TOOLS = Path(__file__).resolve().parent.parent / "tools"
sys.path.insert(0, str(TOOLS))
import doc_examples  # noqa: E402


def page_of(text, name="page.md"):
    return doc_examples.parse(text, name)


def test_only_marked_python_fences_are_blocks_and_each_knows_its_page_line():
    page = page_of(
        "# Title\n"  # 1
        "\n"  # 2
        "```python\n"  # 3: prose, never run
        "boom()\n"  # 4
        "```\n"  # 5
        "<!-- doctest -->\n"  # 6
        "```python\n"  # 7
        "x = 1\n"  # 8
        "y = 2\n"  # 9
        "```\n"  # 10
        "<!-- doctest skip -->\n"  # 11
        "```python\n"  # 12
        "needs_a_compositor()\n"  # 13
        "```\n"
        "```toml\n"
        "<!-- doctest -->\n"  # inside another fence: not a marker
        "```\n"
    )
    assert [(b.line, b.skip, b.source) for b in page.blocks] == [
        (8, False, "x = 1\ny = 2"),
        (13, True, "needs_a_compositor()"),
    ]
    assert page.setup == []


def test_a_setup_comment_is_read_wherever_it_stands():
    page = page_of("text\n<!-- doctest-setup\nimport os\n\nvalue = 3\n-->\nmore\n")
    assert [(b.line, b.source) for b in page.setup] == [(3, "import os\n\nvalue = 3")]
    assert page.blocks == []


@pytest.mark.parametrize(
    "text, line, words",
    [
        ("<!-- doctest -->\nplain prose\n```python\nx = 1\n```\n", 1, "directly above"),
        ("<!-- doctest -->\n\n```python\nx = 1\n```\n", 1, "directly above"),
        ("<!-- doctest -->\n```toml\na = 1\n```\n", 1, "directly above"),
        ("text\n<!-- doctest -->\n", 2, "directly above"),
        ("<!-- doctest -->\n```python\nx = 1\n", 2, "never closed"),
        ("<!-- doctest-setup\nx = 1\n", 1, "never closed"),
    ],
)
def test_a_mark_that_leads_nowhere_is_an_error_not_a_dropped_block(text, line, words):
    with pytest.raises(doc_examples.DocError) as caught:
        page_of(text)
    assert caught.value.line == line and words in caught.value.message


def test_a_longer_fence_closes_only_with_as_many_marks():
    page = page_of("<!-- doctest -->\n````python\n```\nx = 1\n````\n")
    assert page.blocks[0].source == "```\nx = 1"


def test_blocks_share_one_namespace_and_the_setup_runs_first_even_when_it_is_last():
    page = page_of(
        "<!-- doctest -->\n```python\nassert base == 10\ntotal = base + 5\n```\n"
        "<!-- doctest -->\n```python\nassert total == 15\n```\n"
        "<!-- doctest-setup\nbase = 10\n-->\n"
    )
    result = doc_examples.run_page(page)
    assert (result.run, result.skipped, result.failed, result.messages) == (2, 0, 0, [])


def test_a_skipped_block_is_counted_and_never_run():
    page = page_of("<!-- doctest skip -->\n```python\nraise RuntimeError('ran')\n```\n")
    result = doc_examples.run_page(page)
    assert (result.run, result.skipped, result.failed) == (0, 1, 0)


def test_a_failing_block_names_the_page_line_of_the_failing_statement_and_the_rest_still_run():
    page = page_of(
        "intro\n"  # 1
        "<!-- doctest -->\n"  # 2
        "```python\n"  # 3
        "a = 1\n"  # 4
        "assert a == 2, 'a is one'\n"  # 5
        "```\n"  # 6
        "<!-- doctest -->\n"
        "```python\n"
        "b = 3\n"
        "```\n",
        "docs/guide/x.md",
    )
    result = doc_examples.run_page(page)
    assert (result.run, result.failed) == (1, 1)
    assert "docs/guide/x.md:5" in result.messages[0]
    assert "assert a == 2" in result.messages[0] and "a is one" in result.messages[0]


def test_a_block_that_exits_or_has_a_syntax_error_fails_it_instead_of_ending_the_run():
    page = page_of(
        "<!-- doctest -->\n```python\nimport sys\nsys.exit(0)\n```\n"
        "<!-- doctest -->\n```python\nx = = 1\n```\n"
        "<!-- doctest -->\n```python\nok = True\n```\n"
    )
    result = doc_examples.run_page(page)
    assert (result.run, result.failed) == (1, 2)
    assert "page.md:4" in result.messages[0] and "page.md:8" in result.messages[1]


def test_a_failing_setup_runs_no_block_and_says_so():
    page = page_of(
        "<!-- doctest-setup\nimport nothing_of_the_kind\n-->\n"
        "<!-- doctest -->\n```python\nx = 1\n```\n"
        "<!-- doctest skip -->\n```python\ny = 1\n```\n"
    )
    result = doc_examples.run_page(page)
    assert (result.run, result.failed, result.not_run, result.skipped) == (0, 1, 1, 1)
    assert "page.md:2" in result.messages[0] and "doctest-setup" in result.messages[0]


def test_a_page_with_no_mark_is_left_alone(tmp_path, capsys):
    plain = tmp_path / "plain.md"
    plain.write_text("```python\nraise RuntimeError\n```\n")
    assert doc_examples.main([str(plain)]) == 0
    assert "total: 0 run, 0 skipped, 0 failed" in capsys.readouterr().out


def test_main_exits_one_after_every_page_ran_and_reports_each(tmp_path, capsys, monkeypatch):
    monkeypatch.setenv("DISPLAY", ":0")
    monkeypatch.setenv("WAYLAND_DISPLAY", "wayland-9")
    good = tmp_path / "good.md"
    good.write_text(
        "<!-- doctest -->\n```python\nimport os\nassert 1 + 1 == 2\n"
        "assert 'DISPLAY' not in os.environ and 'WAYLAND_DISPLAY' not in os.environ\n```\n"
    )
    bad = tmp_path / "bad.md"
    bad.write_text("<!-- doctest -->\n```python\nassert 1 + 1 == 3\n```\n")
    later = tmp_path / "later.md"
    later.write_text("<!-- doctest -->\n```python\nassert True\n```\n<!-- doctest skip -->\n```python\nx\n```\n")
    assert doc_examples.main([str(good), str(bad), str(later)]) == 1
    out = capsys.readouterr().out
    assert "bad.md:3" in out
    assert "good.md: 1 run, 0 skipped, 0 failed" in out
    assert "bad.md: 0 run, 0 skipped, 1 failed" in out
    assert "later.md: 1 run, 1 skipped, 0 failed" in out
    assert "total: 2 run, 1 skipped, 1 failed" in out
    assert os.environ["DISPLAY"] == ":0" and os.environ["WAYLAND_DISPLAY"] == "wayland-9", "the caller's environment is back"


def test_main_exits_zero_when_every_block_passes_and_one_for_a_page_that_cannot_be_read(tmp_path, capsys):
    good = tmp_path / "good.md"
    good.write_text("<!-- doctest -->\n```python\nassert True\n```\n")
    assert doc_examples.main([str(good)]) == 0
    broken = tmp_path / "broken.md"
    broken.write_text("text\n<!-- doctest -->\nno fence\n")
    assert doc_examples.main([str(good), str(broken)]) == 1
    assert "broken.md:2" in capsys.readouterr().out
