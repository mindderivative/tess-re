# Install from the local Forgejo

!!! warning "Local installation, not for public users"
    This page is for the owner's own workstation and LAN. The public way to install is
    [Installation](installation.md) (PyPI). Nothing here works outside the local network.

The local Forgejo (browser address `forgejo.home.arpa`) holds every tagged release with its wheel files and a package
index with the latest **dev builds** of `tesserae-engine` (the engine, import name `tess_re`). Forgejo needs a login for
everything, and the package index and the files it links to live on the LAN address, so every command below uses
that address as the index host: the credentials then go to the same host for the index and the files, with one
`~/.netrc` entry and one `--allow-insecure-host`.

## One-time setup

1. In the Forgejo web UI: Settings, Applications, create an access token for your user with the scopes
   **read:package** and **read:repository** (nothing else). Never paste the token into a command line, a script or a repository.
2. Put it in `~/.netrc` (mode `600`), one line:

    ```text
    machine 192.168.4.202 login <your Forgejo user> password <the token>
    ```

3. Use a normal (not free-threaded) CPython 3.14 for dev builds: they are built for `cp314` only. uv's plain name `3.14`
   may pick the free-threaded build, which has no dev wheel. Check the interpreter you pass:

    ```bash
    /usr/bin/python3.14 -c "import sysconfig; print(sysconfig.get_config_var('Py_GIL_DISABLED'))"   # 0 or None
    ```

## (a) A tagged release: download the wheel and install the file

Releases are listed at `http://forgejo.home.arpa/phil/tess-re/releases` (a browser, signed in). The files are also
reachable on the LAN address; `curl -n` reads `~/.netrc`:

```bash
curl -n -L -O "http://192.168.4.202:3000/phil/tess-re/releases/download/v0.6.17/tesserae_engine-0.6.17-cp314-cp314-manylinux2014_x86_64.manylinux_2_17_x86_64.whl"
uv venv --python /usr/bin/python3.14 .venv
uv pip install --python .venv/bin/python ./tesserae_engine-0.6.17-cp314-cp314-manylinux2014_x86_64.manylinux_2_17_x86_64.whl
```

Releases carry wheels for CPython 3.12 to 3.15 (and the free-threaded 3.14); pick the file that matches your interpreter.
A `401` or an 18-byte file that says `scopedAccessCheck` means the token lacks `read:repository`.

## (b) The latest dev build from the package index

```bash
uv venv --python /usr/bin/python3.14 .venv
uv pip install --python .venv/bin/python \
  --allow-insecure-host 192.168.4.202 \
  --prerelease allow --index-strategy unsafe-best-match \
  --extra-index-url http://192.168.4.202:3000/api/packages/tesserae/pypi/simple \
  tesserae-engine
```

`--allow-insecure-host` is needed because the index is plain HTTP on the LAN. `--prerelease allow` lets the `.devN`
build win over the last release. `--index-strategy unsafe-best-match` is needed because the package also exists on PyPI,
and uv would otherwise stop at the first index that has the name. For plain pip:

```bash
python -m pip install --pre --extra-index-url http://192.168.4.202:3000/api/packages/tesserae/pypi/simple \
  --trusted-host 192.168.4.202 tesserae-engine
```

## (c) What the engine needs

`tesserae-engine` has no dependencies of its own: the one line above is the whole install. The projects built on it
(the toolkit, the shell) have their own local-install pages and pull the engine from the same index.

## (d) Check the version

```bash
.venv/bin/python -c "import importlib.metadata as m, tess_re; print(m.version('tesserae-engine'))"
```

Tested on a clean venv on 2026-12-21: the dev command above installed `tesserae-engine 0.6.18.dev9` and the release
file in (a) installed `0.6.17`.

## (e) Upgrade

Run the command in (b) again with `--upgrade`; a newer `.devN` replaces the older one. Dev builds are published by hand
(see [Contributing](contributing.md), "Publishing a dev build"); the index keeps only the most recent few.

## (f) Go back to PyPI

```bash
uv pip install --python .venv/bin/python --reinstall tesserae-engine
```

Without `--prerelease allow` and without the local index this takes the latest release from PyPI (the check in (d)
shows the version).
