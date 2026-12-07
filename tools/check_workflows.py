#!/usr/bin/env python3
"""Checks every workflow file: .forgejo/workflows/*.yml and .github/workflows/*.yml.

    python3 tools/check_workflows.py        # needs PyYAML (uv run --no-project --with pyyaml python tools/check_workflows.py)

An invalid workflow produces NO jobs on Forgejo (a step name with an unquoted ': ' is enough), so no check inside
that file can report it; CI runs this from its own file, `.forgejo/workflows/lint-workflows.yml`. Checked: the file
parses as YAML, has `jobs`, every job has `runs-on` (or `uses`), every `needs` names an existing job, every step is a
mapping with `run` or `uses`. Prints one line per problem and exits 1 if there is any.
"""

import glob
import sys

import yaml

PATTERNS = (".forgejo/workflows/*.yml", ".forgejo/workflows/*.yaml", ".github/workflows/*.yml", ".github/workflows/*.yaml")


def problems_of(path: str) -> list[str]:
    try:
        with open(path, encoding="utf-8") as handle:
            data = yaml.safe_load(handle)
    except yaml.YAMLError as error:
        return [f"{path}: not valid YAML: {str(error).splitlines()[0]} ({getattr(error, 'problem_mark', '')})"]
    if not isinstance(data, dict) or not isinstance(data.get("jobs"), dict) or not data["jobs"]:
        return [f"{path}: no `jobs` mapping"]
    found = []
    jobs = data["jobs"]
    for name, job in jobs.items():
        if not isinstance(job, dict):
            found.append(f"{path}: job {name!r} is not a mapping")
            continue
        if "runs-on" not in job and "uses" not in job:
            found.append(f"{path}: job {name!r} has no `runs-on`")
        needs = job.get("needs", [])
        for needed in [needs] if isinstance(needs, str) else needs:
            if needed not in jobs:
                found.append(f"{path}: job {name!r} needs {needed!r}, which is not a job")
        for index, step in enumerate(job.get("steps", [])):
            if not isinstance(step, dict) or ("run" not in step and "uses" not in step):
                found.append(f"{path}: job {name!r} step {index + 1} has neither `run` nor `uses`")
    return found


def main() -> int:
    files = sorted(path for pattern in PATTERNS for path in glob.glob(pattern))
    if not files:
        print("no workflow files found", file=sys.stderr)
        return 1
    problems = [line for path in files for line in problems_of(path)]
    for line in problems:
        print(line)
    print(f"{len(files)} workflow files checked, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
