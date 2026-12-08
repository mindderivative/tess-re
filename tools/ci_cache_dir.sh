#!/bin/sh
# CI: point $GITHUB_WORKSPACE/target at a cache directory of its OWN.
#
# Jobs of one type used to share one fixed target dir (/cache/target-rust, ...), so concurrent
# runs of different PRs saw each other's newer artifacts (cargo's mtime freshness) and linked or
# tested another tree's code. Now: one directory per PR (key pr<N>) and one for main, each seeded
# by a reflink copy of the shared directory (a copy-on-write clone: seconds, no extra disk).
#
#   tools/ci_cache_dir.sh <name> [key]      e.g. rust, python, live-2, msrv, docs, devwheel
#
# The key is `pr<N>` when PR_NUMBER is set, else `main`; the optional second argument overrides it
# (the dev-wheel workflow passes its version). Runs as root in the CI container, before the build.
set -eu
name=$1
if [ "${2:-}" ]; then
    key=$2
elif [ "${PR_NUMBER:-}" ]; then
    key="pr${PR_NUMBER}"
else
    key=main
fi
case "$key" in *[!A-Za-z0-9._-]*|"") echo "bad cache key: $key" >&2; exit 1 ;; esac
cache=/cache
base="$cache/target-$name"
seed="$base-main"
dir="$base-$key"

chown -R ubuntu:ubuntu "$GITHUB_WORKSPACE"
install -d -o ubuntu -g ubuntu "$cache/cargo"
[ -d "$base" ] || install -d -o ubuntu -g ubuntu "$base"
[ -d "$seed" ] || cp -a --reflink=always "$base" "$seed"
[ -d "$dir" ] || cp -a --reflink=always "$seed" "$dir"
touch "$dir"
ln -sfn "$dir" "$GITHUB_WORKSPACE/target"
chown -h ubuntu:ubuntu "$GITHUB_WORKSPACE/target"

# Directories (PRs, dev versions) nobody has run for a week are dropped (a reflink copy frees what it alone holds).
find "$cache" -maxdepth 1 -type d -name "target-$name-*" ! -name "target-$name-main" -mtime +7 -exec rm -rf {} + 2>/dev/null || true
