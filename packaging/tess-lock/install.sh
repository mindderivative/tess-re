#!/bin/sh
# Installs the tess-lock authentication helper and its PAM service. Run as root.
#
#   packaging/tess-lock/install.sh --user NAME --helper target/release/tess-lock-auth
#
# Build the helper first, as an ordinary user, with default features:
#
#   cargo build --release -p lock-auth          # NOT --features confdir-tests
#
# What it installs (everything root-owned, nothing writable by anyone else):
#   /usr/lib/tess-lock/tess-lock-auth    0755  the helper (the one path tess_re.lockauth spawns)
#   /etc/pam.d/tess-lock                 0644  the PAM service (self-contained, see the file)
#   /var/lib/tess-lock/faillock          0700  NAME's failure counter for the lock screen only
#
# It never overwrites a file silently: if one exists it stops, unless --force, which keeps a
# copy next to it with a .bak-<time> suffix. Who may write the helper, the PAM file and the
# directories above them is part of the lock's security: a pip --user or virtualenv copy of the
# helper is NOT the installed one and voids the guarantee (tess_re.lockauth.check_install refuses it).
#
# --destdir DIR installs the same layout under DIR with no root and no ownership changes (the
# modes, the refusal to overwrite and the notes are identical). It is for a CI check of the layout
# (tools/check_install_layout.py); it proves nothing about root ownership or the real PAM stack
# (tools/ci_lock_system_test.py does, in CI, with a throwaway account).
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
set -eu

user=""
helper=""
force=0
destdir=""
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

while [ $# -gt 0 ]; do
    case "$1" in
        --user) user=${2:?--user needs a name}; shift 2 ;;
        --helper) helper=${2:?--helper needs a path}; shift 2 ;;
        --force) force=1; shift ;;
        --destdir) destdir=${2:?--destdir needs a directory}; shift 2 ;;
        *) echo "install.sh: unknown argument $1" >&2; exit 64 ;;
    esac
done

if [ -z "$destdir" ]; then
    [ "$(id -u)" -eq 0 ] || { echo "install.sh: run as root" >&2; exit 64; }
fi
[ -n "$user" ] || { echo "install.sh: --user NAME is required (the account that runs the locker)" >&2; exit 64; }
[ -n "$helper" ] || { echo "install.sh: --helper PATH is required (the built tess-lock-auth)" >&2; exit 64; }
if [ -z "$destdir" ]; then
    id "$user" >/dev/null 2>&1 || { echo "install.sh: no such user: $user" >&2; exit 64; }
fi
[ -f "$helper" ] && [ -x "$helper" ] || { echo "install.sh: $helper is not an executable file" >&2; exit 64; }
[ -f "$here/pam.d/tess-lock" ] || { echo "install.sh: $here/pam.d/tess-lock is missing" >&2; exit 64; }

target_helper=$destdir/usr/lib/tess-lock/tess-lock-auth
target_pam=$destdir/etc/pam.d/tess-lock
tally=$destdir/var/lib/tess-lock/faillock
if [ -z "$destdir" ]; then
    own_root="-o root -g root"
else
    own_root=""
fi
stamp=$(date +%Y%m%d-%H%M%S)

for path in "$target_helper" "$target_pam"; do
    if [ -e "$path" ] || [ -L "$path" ]; then
        if [ "$force" -ne 1 ]; then
            echo "install.sh: $path already exists; remove it first or pass --force (a copy is kept)" >&2
            exit 1
        fi
        cp -p -- "$path" "$path.bak-$stamp"
        echo "install.sh: kept $path.bak-$stamp"
    fi
done

# shellcheck disable=SC2086 # own_root is two words on purpose
install -d -m 0755 $own_root "$destdir/usr/lib/tess-lock" "$destdir/var/lib/tess-lock"
[ -z "$destdir" ] || install -d -m 0755 "$destdir/etc/pam.d"
install -m 0755 $own_root -- "$helper" "$target_helper.new"
mv -f -- "$target_helper.new" "$target_helper"
install -m 0644 $own_root -- "$here/pam.d/tess-lock" "$target_pam.new"
mv -f -- "$target_pam.new" "$target_pam"
if [ -z "$destdir" ]; then
    group=$(id -gn "$user")
    install -d -m 0700 -o "$user" -g "$group" "$tally"
else
    install -d -m 0700 "$tally"
fi

echo "install.sh: installed $target_helper, $target_pam and $tally"
if [ -z "$destdir" ]; then
    echo "install.sh: checking the configuration as $user (--selftest: present and loadable, no password, and it does not exercise pam_faillock)..."
    if command -v runuser >/dev/null 2>&1; then
        runuser -u "$user" -- env -i "$target_helper" --selftest
    else
        su -s /bin/sh -c "env -i $target_helper --selftest" "$user"
    fi
else
    echo "install.sh: --destdir: a layout only; no ownership was set and nothing was checked as root or against PAM"
fi

cat <<NOTE

Next steps (as $user, in a graphical session):
  1. Check your real password, layout and keyboard:   python examples/tess_lock.py --verify
  2. Check it on your own machine before you trust it with a real session (docs/guide/session-lock.md).

The locker still has its development auto-unlock and its real-session guard until the owner
removes them after checking it on a real machine.

To uninstall, as root:
  rm -f /usr/lib/tess-lock/tess-lock-auth /etc/pam.d/tess-lock
  rmdir /usr/lib/tess-lock 2>/dev/null || true
  rm -rf /var/lib/tess-lock                 # the lock screen's failure counter
  (and stop and disable the locker's unit: systemctl --user disable --now tess-lock.service)
NOTE
