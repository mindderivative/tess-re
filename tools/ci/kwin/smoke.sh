#!/usr/bin/env bash
# kwin-smoke: proves the throwaway KWin/Klipper session works. Exit 0 = all good.
set -u
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=kwin-session.sh
source "$here/kwin-session.sh" start || exit 1
trap 'source "$here/kwin-session.sh" stop' EXIT
fail=0; ok() { echo "ok: $*"; }; bad() { echo "FAIL: $*"; fail=1; }
wayland-info 2>/dev/null | grep -q ext_data_control_manager_v1 && ok "ext-data-control-v1 offered" || bad "ext-data-control-v1 missing"
printf 'smoke-%s' $$ | wl-copy; [ "$(wl-paste)" = "smoke-$$" ] && ok "wl-copy/wl-paste round trip" || bad "clipboard round trip"
sleep 1
got=$(busctl --user call org.kde.klipper /klipper org.kde.klipper.klipper getClipboardContents | sed 's/^s "//;s/"$//')
[ "$got" = "smoke-$$" ] && ok "Klipper sees the selection" || bad "Klipper clipboard contents: '$got'"
printf 'second-%s' $$ | wl-copy; sleep 1
h=$(busctl --user call org.kde.klipper /klipper org.kde.klipper.klipper getClipboardHistoryItem i 0 | sed 's/^s "//;s/"$//')
[ "$h" = "second-$$" ] && ok "Klipper history item 0 is the newest copy" || bad "Klipper history item 0: '$h'"
ps -eo rss,comm | awk '/kwin_wayland|plasmawindowed|dbus-daemon/ {s+=$1} END {printf "session RSS %d MB\n", s/1024}'
exit $fail
