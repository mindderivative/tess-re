# Install from the local Forgejo

!!! warning "Local installation, not for public users"
    This page is for the owner's own workstation and LAN. The public way to install is
    [Installation](installation.md) (PyPI). Nothing here works outside the local network.

**Last checked:** 2026-12-21, `uv 0.13.0`, `tesserae-engine 0.6.18.dev9` (dev build) and `0.6.17` (release), CPython 3.14.10.

## What this page is

The local Forgejo (browser address `forgejo.home.arpa`) holds every tagged release of the engine with its wheel files, and a
package index with the latest **dev builds** of `tesserae-engine` (the engine, import name `tess_re`). Forgejo asks for a
login for everything. The package index links its files on the LAN address, so every command below uses that address
as the index host: the credentials then go to the same host for the index and for the files.

## One-time setup

1. In the Forgejo web UI (Settings, Applications) create **one** access token for your user with the scopes
   **read:package** and **read:repository**, nothing else. Never paste a token into a command line, a script, a page or a repository.
2. Put it in `~/.netrc` (the file may be missing or empty today), one line, then restrict it:

    ```text
    machine 192.168.4.202 login <your Forgejo user> password <the token>
    ```

    ```bash
    chmod 600 ~/.netrc
    ```

3. Check that no stray `NETRC` variable is set (see Troubleshooting):

    ```bash
    echo "NETRC=[$NETRC]"     # must print NETRC=[]
    ```

4. Create the shared virtual environment for the Tesserae libraries (the owner's layout: `/home/phil/Projects/pyDev/pyEnvs/tesserae-venv`; this path is an example, any
   absolute path of your own works, and the commands below use it throughout). Never `~/.venv` in the home root, never a global environment.
   Dev builds are built for CPython 3.14 with the GIL (`cp314`). Plain `3.14` can be the free-threaded build here, so ask for the GIL one:

    ```bash
    uv venv --python 3.14+gil /home/phil/Projects/pyDev/pyEnvs/tesserae-venv
    /home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python -c "import sysconfig; print(sysconfig.get_config_var('Py_GIL_DISABLED'))"   # 0 (or None)
    ```

## Install a tagged release (the wheel from the release)

Releases are listed in the browser at `http://forgejo.home.arpa/phil/tess-re/releases`. The wheel files are also reachable on
the LAN address; `curl -n` reads `~/.netrc`:

```bash
curl -n -L -O "http://192.168.4.202:3000/phil/tess-re/releases/download/v0.6.17/tesserae_engine-0.6.17-cp314-cp314-manylinux2014_x86_64.manylinux_2_17_x86_64.whl"
uv pip install --python /home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python ./tesserae_engine-0.6.17-cp314-cp314-manylinux2014_x86_64.manylinux_2_17_x86_64.whl
```

Releases carry wheels for CPython 3.12 to 3.15 (and the free-threaded 3.14); take the file that matches your interpreter.

## Install the latest dev build

```bash
uv pip install --python /home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python \
  --allow-insecure-host 192.168.4.202 \
  --prerelease allow \
  --index-strategy unsafe-best-match \
  --extra-index-url http://192.168.4.202:3000/api/packages/tesserae/pypi/simple \
  tesserae-engine
```

`tesserae-engine` has no dependencies of its own, so this one line is the whole install. The projects built on the engine
(the toolkit, the shell) have their own local-install pages and pull the engine from the same index.

What each flag is for (the engine installed on my uv even without `--allow-insecure-host` and without
`--index-strategy`, but they are what the other packages need and they do no harm here):

* `--allow-insecure-host 192.168.4.202`: the index is plain HTTP on the LAN.
* `--prerelease allow`: lets `0.6.18.devN` beat the last release. Without it uv installs the release `0.6.17` and says nothing.
* `--index-strategy unsafe-best-match`: the name also exists on PyPI; with the default strategy uv uses only the first index that has the name.
* `--extra-index-url` with the **IP** form: the registry's file links use the same host, so one `.netrc` entry covers both.

A dev version can never be overwritten in the registry, so a fix always arrives as a new number (`.dev10`, `.dev11`, ...).

## Check what you got

```bash
/home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python -c "import importlib.metadata as m, tess_re; print(m.version('tesserae-engine'))"
```

The newest version in the registry (same credentials):

```bash
curl -s -n http://192.168.4.202:3000/api/packages/tesserae/pypi/simple/tesserae-engine/ | grep -o 'tesserae_engine-[^"#<]*' | sort -uV | tail -3
```

or in the browser, signed in: the packages of the `tesserae` organization on `forgejo.home.arpa` (the package page address was not checked in a browser).

## First run

The engine is a library; there is nothing to start. The check that it imports and where it came from:

```bash
/home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python -c "import tess_re; print(tess_re.__file__)"
```

The first steps with it are in [Getting Started](getting-started.md).

## Upgrade

Run the dev command again with `--upgrade` (a newer `.devN` replaces the older one), then the version check:

```bash
uv pip install --python /home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python --upgrade \
  --allow-insecure-host 192.168.4.202 --prerelease allow --index-strategy unsafe-best-match \
  --extra-index-url http://192.168.4.202:3000/api/packages/tesserae/pypi/simple tesserae-engine
```

## Go back to PyPI

```bash
uv pip install --python /home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python --reinstall tesserae-engine
/home/phil/Projects/pyDev/pyEnvs/tesserae-venv/bin/python -c "import importlib.metadata as m; print(m.version('tesserae-engine'))"   # the release, e.g. 0.6.17
```

Without `--prerelease allow` and without the local index this takes the latest release from PyPI. To throw the whole
environment away, remove it by its absolute path (and only that): `rm -rf /home/phil/Projects/pyDev/pyEnvs/tesserae-venv`, typed out in full (and only if that directory exists and is yours). Never
`rm -rf` from a relative path or from a variable that may be empty.

## Troubleshooting

| Symptom (search for it) | Cause | Fix |
| --- | --- | --- |
| `has no wheels with a free-threading compatible ABI tag` (with a pinned `==0.6.18.devN`), or an unpinned install quietly gives the release | `uv venv --python 3.14` made a free-threaded environment; dev wheels are `cp314` only | `uv venv --python 3.14+gil /home/phil/Projects/pyDev/pyEnvs/tesserae-venv`, check `Py_GIL_DISABLED` is `0` |
| The dev install silently gives `0.6.17` | `--prerelease allow` missing, or the registry could not be read (the next two rows) | Add the flag; look for a `401` with `-v` |
| `An index URL (...) could not be queried due to a lack of valid authentication credentials (401 Unauthorized)` and `tesserae-engine was not found in the package registry` | The token has no `read:package` (a repository-only token gets 401 on the registry), or `.netrc` is not read | Create the token with both scopes; check the `machine 192.168.4.202` line and `chmod 600` |
| A downloaded wheel is 18 bytes and contains `scopedAccessCheck` | A package-only token cannot read release files | The token also needs `read:repository` |
| Credentials ignored; `git push` on the LAN answers 403 | A stray `NETRC` environment variable points at another (or a deleted) file | `echo $NETRC`; `unset NETRC` (and remove it from the shell startup) |
| `pip` answers `401` from the index and sees no dev versions, though `.netrc` is right | `pip` did not use the `.netrc` entry for this index in my test | Use `uv pip` (this page documents uv only) |
| The index lists versions but the file download answers 401 | Using the host name `forgejo.home.arpa` as the index: the registry links its files on the IP, and uv sends credentials only to the host of the index URL (from the homelab analysis; I did not reproduce it) | Use the IP form of the index URL everywhere |
| An error about an insecure (`http`) host on a different uv version or configuration | The index is plain HTTP | `--allow-insecure-host 192.168.4.202` (not needed on `uv 0.13.0` here) |
| `HTTP 409 package file already exists` when publishing | A published dev version can never be overwritten | Use a new `N` |

## For maintainers: publish a dev build

A dev build is one manual workflow run per merge worth testing (never a tag, never PyPI): Actions, Dev wheel, Run workflow,
ref `main`, version `X.Y.Z.devN` on the current minor line with the next patch (for example `0.6.18.dev10`; a new `N`
every time). From a shell with `fj`:

```bash
fj -H http://192.168.4.202:3000 actions dispatch dev-wheel.yml main -r phil/tess-re -I version=0.6.18.dev10
```

The job prints the install command. After it, repeat the check above and update the "Last checked" line. See also
[Contributing](contributing.md), "Publishing a dev build".
