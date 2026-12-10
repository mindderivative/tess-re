#!/usr/bin/env bash
# Scripted screen reader (Orca) for CI, on top of kwin-session.sh. Captures what Orca would SPEAK to a text file.
#
#   source tools/ci/kwin/kwin-session.sh start
#   source tools/ci/kwin/screenreader.sh start          # at-spi bus, speech-dispatcher (espeak-ng), Orca with debug log
#   ... start the app under test (it must expose AT-SPI: GTK4/GTK3 via GTK_A11Y=atspi, Qt via QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1) ...
#   python3 tools/ci/kwin/atspi-focus.py --role text --name 'Name'   # moves AT-SPI focus; Orca speaks it
#   screenreader_wait_for "Name field text" 10          # polls the capture file; returns 1 on timeout
#   cat "$SR_SPEECH"                                    # one spoken utterance per line, e.g. "TestApp dialog"
#   source tools/ci/kwin/screenreader.sh stop
#
# Speech capture: Orca's own debug log ("SPEECH OUTPUT: '<text>'") is filtered into $SR_SPEECH (what Orca sends to
# the speech server), so no audio device is needed; speech-dispatcher runs with espeak-ng and no output device.
# Env exported by start: GTK_A11Y=atspi QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 NO_AT_BRIDGE=0. Start the app AFTER it.
# Files in $KWIN_CI_DIR: orca-debug.log (full), speech.txt (utterances), atspi.log, spd.log, orca.out.

screenreader_start() {
  [ -n "${KWIN_CI_DIR:-}" ] && [ -n "${WAYLAND_DISPLAY:-}" ] || { echo "screenreader: start kwin-session.sh first" >&2; return 1; }
  export GTK_A11Y=atspi NO_AT_BRIDGE=0 QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 GSETTINGS_BACKEND=memory
  export XDG_CONFIG_HOME="$KWIN_CI_DIR/cfg" XDG_DATA_HOME="$KWIN_CI_DIR/data"; mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME"
  export SR_SPEECH="$KWIN_CI_DIR/speech.txt"; : > "$SR_SPEECH"
  /usr/lib/at-spi-bus-launcher --launch-immediately >"$KWIN_CI_DIR/atspi.log" 2>&1 </dev/null &
  SR_PIDS="$!"
  local i
  for i in $(seq 50); do busctl --user list 2>/dev/null | grep -q '^org.a11y.Bus ' && break; sleep 0.1; done
  speech-dispatcher -d >"$KWIN_CI_DIR/spd.log" 2>&1 </dev/null
  sleep 1
  orca --debug-file="$KWIN_CI_DIR/orca-debug.log" -d >"$KWIN_CI_DIR/orca.out" 2>&1 </dev/null &
  SR_PIDS="$SR_PIDS $!"
  # speech.txt follows the debug log
  ( tail -n +1 -F "$KWIN_CI_DIR/orca-debug.log" 2>/dev/null | sed -u -n "s/^[0-9:.]* - SPEECH OUTPUT: '\\(.*\\)'{.*}\$/\\1/p" >> "$SR_SPEECH" ) &
  SR_PIDS="$SR_PIDS $!"
  screenreader_wait_for "Screen reader on" 20 || { echo "screenreader: Orca did not start" >&2; tail -20 "$KWIN_CI_DIR/orca-debug.log" >&2; return 1; }
  echo "screenreader: ready (speech capture $SR_SPEECH)"
}

# screenreader_wait_for TEXT [SECONDS]: wait until an utterance containing TEXT was spoken.
screenreader_wait_for() {
  local t=${2:-10} i
  for i in $(seq $((t * 5))); do grep -qF -- "$1" "$SR_SPEECH" 2>/dev/null && return 0; sleep 0.2; done
  echo "screenreader: '$1' not spoken within ${t}s; spoken so far:" >&2; cat "$SR_SPEECH" >&2; return 1
}

screenreader_stop() {
  # shellcheck disable=SC2086
  [ -n "${SR_PIDS:-}" ] && kill $SR_PIDS 2>/dev/null
  speech-dispatcher --help >/dev/null 2>&1; command -v spd-say >/dev/null && timeout 3 spd-say -S >/dev/null 2>&1
  unset SR_PIDS
}

case "${1:-}" in
  start) screenreader_start ;;
  stop) screenreader_stop ;;
  *) echo "usage: source screenreader.sh start|stop" >&2; return 2 2>/dev/null || exit 2 ;;
esac
