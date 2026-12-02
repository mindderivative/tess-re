#!/usr/bin/env bash
# Check a published release by hand (this replaced the post-publish.yml workflow; GitHub runs only wheels.yml and docs.yml):
#     tools/check_published.sh 0.6.14
# PyPI serves the version, a clean venv installs it and imports tess_re, PyPI and the GitHub Release have the Linux wheels
# (at least 3), one sdist, and (Release) one standalone .so. Reads only: it never tags, approves or publishes.
set -euo pipefail
v="${1:?usage: tools/check_published.sh X.Y.Z}"
repo="${REPO:-mindderivative/tess-re}"
venv="$(mktemp -d)/venv"
python3 -m venv "$venv"
"$venv/bin/python" -m pip install --quiet --no-cache-dir "tesserae-engine==$v"
(cd "$(dirname "$venv")" && "$venv/bin/python" -I -c "
import importlib.metadata as m, sys, tess_re
assert m.version('tesserae-engine') == '$v', m.version('tesserae-engine')
assert 'site-packages' in tess_re.__file__, tess_re.__file__
w = tess_re.Window(width=10, height=10)   # headless-safe: builds a window object, opens nothing
print('tesserae-engine $v imports')")
python3 - "$v" "$repo" <<'PY'
import json, subprocess, sys, urllib.request
v, repo = sys.argv[1:]
files = [f["filename"] for f in json.load(urllib.request.urlopen(f"https://pypi.org/pypi/tesserae-engine/{v}/json"))["urls"]]
rel = json.loads(subprocess.run(["gh", "release", "view", f"v{v}", "-R", repo, "--json", "assets,body,url"],
                                check=True, capture_output=True, text=True).stdout)
names = [a["name"] for a in rel["assets"]]
wheels = lambda xs: sum(1 for x in xs if x.endswith(".whl") and "manylinux" in x)
problems = []
if wheels(files) < 3: problems.append(f"PyPI has {wheels(files)} Linux wheels, expected at least 3")
if wheels(names) < 3: problems.append(f"the Release has {wheels(names)} Linux wheels, expected at least 3")
if sum(f.endswith(".tar.gz") for f in files) != 1: problems.append("PyPI does not have exactly one sdist")
if sum(n.endswith(".tar.gz") for n in names) != 1: problems.append("the Release does not have exactly one sdist")
if sum(n.endswith(".so") for n in names) != 1: problems.append("the Release does not have exactly one standalone .so")
if not rel["body"].strip(): problems.append("the Release body is empty")
print(f"PyPI {len(files)} files, Release {len(names)} assets: {rel['url']}")
print("\n".join(f"PROBLEM: {p}" for p in problems) or "ok")
sys.exit(1 if problems else 0)
PY
