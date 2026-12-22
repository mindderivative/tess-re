# Headless KWin and Klipper for CI

`kwin-session.sh` and `smoke.sh` are the helper kit for the Arch image `localhost/tess-ci-kwin:arch` (KWin and Klipper on a
private D-Bus session, `kwin_wayland --virtual`), copied unchanged from the server's kit. The image is built from
`/mnt/appdata/runner-images/tess-ci-kwin/Containerfile` on the runner host and rebuilt only by homelab-architect; it has no GPU
(no screenshots, no window rendering), only Wayland protocols and D-Bus services.
`.forgejo/workflows/kwin-clipboard.yml` uses the session to run `tests/kwin_clipboard_ci.py`. Do not edit the two scripts here:
change the kit and copy it again.
`atspi-focus.py` and `screenreader.sh` (Orca with its speech captured to `$SR_SPEECH`, `screenreader_wait_for`) are copied from the same
kit (`atspi-events.py` additionally subscribes to `object:text-caret-moved`, `object:text-selection-changed` and `object:text-changed`, so the kwin-orca transcript shows the caret events a reader gets) for `.forgejo/workflows/kwin-orca.yml` (`tests/kwin_orca_ci.py`: an experiment, does a tre window open here and what does Orca speak).
