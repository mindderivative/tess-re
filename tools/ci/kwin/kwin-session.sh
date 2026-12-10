#!/usr/bin/env bash
# Throwaway headless Plasma 6 session for CI (image localhost/tess-ci-kwin:arch). Never touches a real session:
# private XDG_RUNTIME_DIR, private D-Bus session bus, KWin on its own socket.
#
#   source tools/ci/kwin-session.sh start     # exports KWIN_CI_DIR, WAYLAND_DISPLAY, XDG_RUNTIME_DIR, DBUS_SESSION_BUS_ADDRESS
#   ... run tests ...
#   source tools/ci/kwin-session.sh stop      # kills everything it started, removes the runtime dir
#
# Starts: dbus-daemon (session), kwin_wayland --virtual (1280x800), Klipper (inside plasmawindowed
# org.kde.plasma.clipboard; Plasma 6 has no standalone klipper binary). Waits until the Wayland socket exists and
# org.kde.klipper is on the bus. Each step has a timeout; on failure it prints the logs and returns 1.
# Logs: $KWIN_CI_DIR/{kwin,klipper}.log. Override size with KWIN_CI_WIDTH / KWIN_CI_HEIGHT.
# Limits (KWin 6.8, no GPU in the job container): no compositing, so no screenshots/ScreenShot2 and no window
# rendering; Wayland protocols (data-control, clipboard, fake input) and D-Bus services work.

kwin_ci_fail() { echo "kwin-session: $*" >&2; for f in kwin klipper; do [ -s "$KWIN_CI_DIR/$f.log" ] && { echo "--- $f.log"; tail -20 "$KWIN_CI_DIR/$f.log"; }; done >&2; return 1; }

kwin_ci_start() {
  [ -n "${KWIN_CI_PIDS:-}" ] && { echo "kwin-session: already started" >&2; return 1; }
  KWIN_CI_DIR=$(mktemp -d /tmp/kwin-ci.XXXXXX) || return 1
  export KWIN_CI_DIR
  export XDG_RUNTIME_DIR="$KWIN_CI_DIR/run"; mkdir -m 700 "$XDG_RUNTIME_DIR"
  export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=KDE KDE_FULL_SESSION=true
  export KWIN_COMPOSE=Q KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 QT_QPA_PLATFORM=wayland
  export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
  dbus-daemon --session --nofork --address="$DBUS_SESSION_BUS_ADDRESS" >"$KWIN_CI_DIR/dbus.log" 2>&1 &
  KWIN_CI_PIDS="$!"
  local i
  for i in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/bus" ] && break; sleep 0.1; done
  [ -S "$XDG_RUNTIME_DIR/bus" ] || { kwin_ci_fail "session bus did not start"; return 1; }
  kwin_wayland --virtual --socket kwin-ci --width "${KWIN_CI_WIDTH:-1280}" --height "${KWIN_CI_HEIGHT:-800}" --no-lockscreen >"$KWIN_CI_DIR/kwin.log" 2>&1 &
  KWIN_CI_PIDS="$KWIN_CI_PIDS $!"; local kpid=$!
  for i in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/kwin-ci" ] && break; kill -0 "$kpid" 2>/dev/null || break; sleep 0.1; done
  [ -S "$XDG_RUNTIME_DIR/kwin-ci" ] || { kwin_ci_fail "kwin_wayland did not create its socket"; return 1; }
  export WAYLAND_DISPLAY=kwin-ci
  plasmawindowed org.kde.plasma.clipboard >"$KWIN_CI_DIR/klipper.log" 2>&1 &
  KWIN_CI_PIDS="$KWIN_CI_PIDS $!"
  for i in $(seq 100); do busctl --user list 2>/dev/null | grep -q '^org.kde.klipper ' && break; sleep 0.2; done
  busctl --user list 2>/dev/null | grep -q '^org.kde.klipper ' || { kwin_ci_fail "org.kde.klipper did not appear on the bus"; return 1; }
  echo "kwin-session: ready (WAYLAND_DISPLAY=$WAYLAND_DISPLAY, runtime dir $XDG_RUNTIME_DIR)"
}

kwin_ci_stop() {
  # shellcheck disable=SC2086
  [ -n "${KWIN_CI_PIDS:-}" ] && kill $KWIN_CI_PIDS 2>/dev/null
  sleep 0.3
  [ -n "${KWIN_CI_DIR:-}" ] && rm -rf "$KWIN_CI_DIR"
  unset KWIN_CI_PIDS KWIN_CI_DIR WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
}

case "${1:-}" in
  start) kwin_ci_start ;;
  stop) kwin_ci_stop ;;
  *) echo "usage: source kwin-session.sh start|stop" >&2; return 2 2>/dev/null || exit 2 ;;
esac
