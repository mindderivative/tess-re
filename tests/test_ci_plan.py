"""`tools/ci_plan.py`: which CI tier a change gets, and what a partial run covers.

The planner reads git and the crates' Cargo.toml files and runs nothing, so these tests feed it
file lists and a crate graph and check the plan. They need no GPU, display or built extension.
"""

import sys
from pathlib import Path

import pytest

TOOLS = Path(__file__).resolve().parent.parent / "tools"
sys.path.insert(0, str(TOOLS))
import ci_plan  # noqa: E402

GRAPH = {
    "engine-core": set(),
    "engine-render": {"engine-core", "engine-platform"},  # engine-platform is a dev-dependency
    "engine-platform": {"engine-core"},
    "engine-py": {"engine-core", "engine-render", "engine-platform"},
    "lock-auth": set(),
}


def select(tests=(), unmatched=(), suite=100, examples=()):
    return ci_plan.Selection(list(tests), list(unmatched), suite, list(examples))


def plan(files, **kw):
    kw.setdefault("graph", GRAPH)
    kw.setdefault("select_tests", lambda files: select())
    return ci_plan.decide(files, **kw)


def test_the_real_workspace_graph_has_the_layering_the_rules_assume():
    real = ci_plan.crate_graph()
    assert set(real) == set(GRAPH)
    assert real["engine-core"] == set()
    assert "engine-core" in real["engine-platform"]
    assert {"engine-core", "engine-render", "engine-platform"} <= real["engine-py"]
    assert ci_plan.LOWER_CRATES | {ci_plan.PY_CRATE} == set(real)


@pytest.mark.parametrize(
    "changed, expected",
    [
        ({"engine-core"}, ["engine-core", "engine-platform", "engine-py", "engine-render"]),
        ({"engine-platform"}, ["engine-platform", "engine-py", "engine-render"]),
        ({"engine-render"}, ["engine-py", "engine-render"]),
        ({"engine-py"}, ["engine-py"]),
        (set(), []),
    ],
)
def test_a_change_reaches_the_crates_that_depend_on_it(changed, expected):
    assert ci_plan.affected_crates(changed, GRAPH) == expected


@pytest.mark.parametrize(
    "files",
    [
        ["docs/guide/text.md"],
        ["README.md", "LOG.md", "docs/index.md"],
        ["mkdocs.yml", "docs/api/python.md"],
        [".claude/skills/release-checklist/SKILL.md", "AGENTS.md"],
        [".github/workflows/docs.yml"],
        [],
    ],
)
def test_documentation_alone_gets_the_docs_tier(files):
    result = plan(files)
    assert result.tier == "docs"
    assert result.run_docs and not result.rust and result.pytest_scope == "none"


@pytest.mark.parametrize(
    "files",
    [
        ["crates/engine-core/src/node.rs"],
        ["docs/guide/text.md", "python/tess_re/__init__.py"],  # docs and code together
        ["tests/test_layers.py"],
        ["examples/popup_menu.py"],
        ["tools/gen_rust_api.py"],
        ["pyproject.toml"],
    ],
)
def test_any_code_in_the_change_gets_the_partial_tier(files):
    assert plan(files).tier == "partial"


def test_a_version_move_is_a_release_and_gets_the_full_tier():
    result = plan(["Cargo.toml", "pyproject.toml", "docs/migrating-0.5.md"], version_changed=True)
    assert result.tier == "full" and "release" in result.reason
    assert plan(["docs/guide/text.md"], version_changed=True).tier == "full"


@pytest.mark.parametrize(
    "path", ["Cargo.lock", "rust-toolchain.toml", "Cargo.toml", ".forgejo/workflows/ci.yml"]
)
def test_build_configuration_that_can_break_another_platform_gets_the_full_tier(path):
    assert plan([path, "crates/engine-py/src/app.rs"]).tier == "full"


@pytest.mark.parametrize(
    "path",
    ["crates/engine-platform/src/lib.rs", "crates/engine-platform/src/titlebar.rs", "crates/engine-platform/src/appearance.rs"],
)
def test_the_cfg_heavy_platform_files_get_the_full_tier_so_windows_and_macos_compile_them(path):
    got = plan([path, "docs/guide/text.md"])
    assert got.tier == "full" and path in got.reason


def test_other_platform_files_and_other_crates_stay_partial():
    assert plan(["crates/engine-platform/src/layer.rs"]).tier == "partial"
    assert plan(["crates/engine-core/src/lib.rs"]).tier == "partial"


def test_the_label_and_a_manual_run_ask_for_the_full_tier():
    assert plan(["docs/guide/text.md"], labels=("full-ci",)).tier == "full"
    assert plan(["docs/guide/text.md"], labels=("bug",)).tier == "docs"
    assert plan([], forced="full").tier == "full"
    assert plan([], forced="docs").tier == "docs"


def test_not_knowing_what_changed_is_the_full_tier():
    result = plan(None)
    assert result.tier == "full" and "cannot tell" in result.reason


def test_a_lower_crate_runs_every_python_test_because_it_reaches_python_indirectly():
    # (engine-platform's own lib.rs is a cfg-heavy file that gets the full tier: its layer.rs stands for it here.)
    for path in (
        "crates/engine-core/src/lib.rs",
        "crates/engine-render/src/lib.rs",
        "crates/engine-platform/src/layer.rs",
    ):
        result = plan([path])
        assert result.tier == "partial" and result.pytest_scope == "all", path
        assert result.build_ext and result.rust


def test_a_change_to_the_python_surface_runs_the_tests_that_name_it_plus_the_smoke_set():
    picked = ["tests/test_layer_window.py", "tests/test_outputs.py"]
    result = plan(["crates/engine-py/src/layer_window.rs"], select_tests=lambda f: select(picked))
    assert result.pytest_scope == "selected"
    assert set(picked) <= set(result.pytest_files) and set(ci_plan.SMOKE_TESTS) <= set(result.pytest_files)
    assert result.affected == ["engine-py"] and result.typecheck


def test_a_source_file_no_test_names_runs_the_whole_suite():
    result = plan(["crates/engine-py/src/clock.rs"], select_tests=lambda f: select(unmatched=["crates/engine-py/src/clock.rs"]))
    assert result.pytest_scope == "all" and "clock.rs" in result.why_pytest


def test_a_pick_that_is_most_of_the_suite_runs_the_whole_suite():
    many = [f"tests/test_{i}.py" for i in range(60)]
    result = plan(["crates/engine-py/src/app.rs"], select_tests=lambda f: select(many))
    assert result.pytest_scope == "all"


def test_a_selection_that_cannot_be_made_runs_the_whole_suite():
    result = plan(["python/tess_re/snapshot.py"], select_tests=lambda f: None)
    assert result.pytest_scope == "all"


def test_a_changed_example_alone_runs_that_example_and_no_tests():
    result = plan(["examples/popup_menu.py"])
    assert result.examples == ["examples/popup_menu.py"] and result.pytest_scope == "none"
    assert not result.rust and not result.typecheck and result.build_ext


def test_code_runs_the_examples_that_relate_to_it_plus_the_broad_ones():
    result = plan(
        ["crates/engine-py/src/layer_window.rs"],
        select_tests=lambda f: select(examples=["examples/layer_bar.py", "examples/popup_menu.py"]),
    )
    assert {"examples/layer_bar.py", "examples/popup_menu.py"} <= set(result.examples)
    assert set(ci_plan.SMOKE_EXAMPLES) <= set(result.examples)
    assert len(result.examples) < 10, "a partial run is not every example"


def test_a_lower_crate_change_runs_its_related_examples_too():
    result = plan(["crates/engine-core/src/gradient.rs"], select_tests=lambda f: select(examples=["examples/gradients.py"]))
    assert "examples/gradients.py" in result.examples and result.pytest_scope == "all"


def test_a_deleted_example_is_not_run():
    result = plan(["examples/gone_in_this_pr.py", "crates/engine-py/src/app.rs"])
    assert "examples/gone_in_this_pr.py" not in result.examples


def test_docs_alone_run_no_examples_and_the_full_tier_leaves_them_to_the_workflow():
    assert plan(["docs/guide/text.md"]).examples == []
    assert plan(["docs/guide/text.md"], version_changed=True).examples == []  # the full jobs glob examples/*.py


@pytest.mark.parametrize(
    "files",
    [["docs/guide/text.md"], ["docs/guide/layers.md", "docs/reference/properties.md"], ["tools/doc_examples.py"]],
)
def test_a_guide_page_or_the_runner_of_its_examples_schedules_the_marked_examples(files):
    result = plan(files)
    assert result.doc_examples and result.build_ext, "the examples import tess_re, so the extension is built"
    assert ci_plan.outputs(result)["doc_examples"] == "true"


def test_a_guide_page_alone_stays_the_docs_tier_with_no_rust_and_no_pytest():
    result = plan(["docs/guide/text.md"])
    assert result.tier == "docs" and result.doc_examples and result.build_ext
    assert not result.rust and result.pytest_scope == "none" and result.examples == []


@pytest.mark.parametrize("files", [["docs/reference/properties.md"], ["README.md", "docs/index.md"], ["mkdocs.yml"]])
def test_documentation_outside_the_guide_runs_no_marked_examples_and_builds_nothing(files):
    result = plan(files)
    assert result.tier == "docs" and not result.doc_examples and not result.build_ext
    assert ci_plan.outputs(result)["doc_examples"] == "false"


def test_a_change_that_reaches_the_python_surface_runs_the_guide_examples_again():
    assert plan(["crates/engine-py/src/app.rs"]).doc_examples
    assert plan(["crates/engine-core/src/lib.rs"]).doc_examples, "a lower crate reaches Python through engine-py"
    assert plan(["python/tess_re/snapshot.py"]).doc_examples
    assert plan(["Cargo.lock"]).doc_examples and plan(None).doc_examples and plan([], forced="full").doc_examples
    assert not plan(["tests/test_layers.py"]).doc_examples
    assert not plan(["examples/popup_menu.py"]).doc_examples
    assert not plan(["tools/gen_rust_api.py"]).doc_examples


def test_a_docs_page_beside_code_also_builds_the_site():
    assert plan(["crates/engine-py/src/app.rs", "docs/reference/app.md"]).run_docs
    assert not plan(["crates/engine-py/src/app.rs"]).run_docs


def test_a_tool_with_its_own_test_runs_that_test():
    result = ci_plan.decide(
        ["tools/ci_plan.py"], graph=GRAPH, select_tests=lambda f: select(["tests/test_ci_plan.py"])
    )
    assert result.pytest_scope == "selected" and "tests/test_ci_plan.py" in result.pytest_files


def test_the_outputs_are_flat_strings_the_workflow_can_read():
    out = ci_plan.outputs(plan(["crates/engine-render/src/damage.rs"]))
    assert out["tier"] == "partial" and out["affected_args"] == "-p engine-py -p engine-render"
    assert out["pytest_scope"] == "all" and out["rust"] == "true"
    assert all(isinstance(v, str) and "\n" not in v for v in out.values())


def test_the_workspace_version_is_read_from_cargo_toml():
    assert ci_plan.workspace_version('[workspace.package]\nversion = "1.2.3"\n') == "1.2.3"
    assert ci_plan.workspace_version("[package]\nname = 'x'\n") is None
    assert ci_plan.workspace_version("not toml [") is None
