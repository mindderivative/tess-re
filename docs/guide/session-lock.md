# Locking the session

!!! danger "Do not run a locker on a real session yet"
    `examples/tess_lock.py --lock --auth` authenticates with the `tess-lock-auth` helper and PAM, but
    **that path has not been checked on a real machine** (the owner's own account, PAM stack and keyboard), so
    the template keeps two guards: it refuses to lock unless it runs in a private test compositor
    (`TESS_RE_PRIVATE_COMPOSITOR=1`, set by `tools/sway_live.sh`) or `TESS_LOCK_ALLOW_REAL_SESSION=1`
    is set on purpose, and it unlocks itself after 30 seconds **without a password**
    (`--dev-unlock-after N`, cannot be switched off; a banner on every screen and `dev_unlock_armed` on
    stdout say so). Your own code that calls `App.lock_session` has neither guard: the session stays
    locked until you unlock it from the code or take the lock over from a TTY
    ([Recovery](#recovery)). Read [Authenticating the user](#authenticating-the-user) first.

A **locker** is a program that locks the user's session and draws a lock screen: the
compositor shows nothing but the locker's own surfaces until the locker says the session is
unlocked. tre can write one on the compositor's own lock protocol, `ext_session_lock_v1`.

* **Compositors:** sway, niri, Hyprland, river and the other wlroots-based ones have the
  protocol. **KWin has none** (it locks with its own greeter), nor does GNOME's Mutter; there
  `tess_re.supports("session_lock")` is `False` and `App.lock_session` raises
  `UnsupportedPlatform`.
* **Not a barrier against the user's own code.** A process running as the same user can kill
  the locker and take the lock over (on wlroots it simply asks for a new one), read the
  accessibility bus, set the clipboard, and `ptrace` another process when `ptrace_scope` is 0.
  The lock keeps *someone at the keyboard, mouse or screen* out. It is not a sandbox for code that
  already runs as you.
* **What exists.** The lock, its lock windows, the exit statuses, the password field
  (`secret_input`), the authentication helper `tess-lock-auth` with its PAM service, the Python
  side `tess_re.lockauth`, a template locker (`examples/tess_lock.py`, with `--auth` and `--verify`),
  a takeover tool for an abandoned lock (`tools/lock_takeover.py`) and the packaging
  (`packaging/tess-lock/`). What is not finished: the owner has not yet checked it on a real machine (CI runs
  a system test with real root and real PAM in a container), so the template's development auto-unlock and
  real-session guard stay.

This is a keyboard-exclusive layer surface done right: `keyboard="exclusive"` on a
[`LayerWindow`](bars-and-panels.md#the-keyboard) is *not* a lock screen, because the compositor
keeps running and a crash of the surface's app reveals the desktop.

## The pattern: a dedicated locker process

The lock is made by a process of its own, not by the shell:

```python
import tess_re
from tess_re import App, LockWindow

def make_window(output):                      # called on the loop thread, once per output
    window = LockWindow(output)
    window.root.set(fill=(0x1A, 0x1B, 0x26, 255), align_items="center", justify_content="center")
    window.root.add_child(window.create("text", text="Locked", font_size=48,
                                        width="fit-content", height="fit-content"))
    return window

app = App()
lock = app.lock_session(make_window)           # raises before anything is sent if it cannot lock
lock.on("locked", lambda: print("locked", flush=True))      # the one safe point to suspend
lock.on("finished", lambda reason: print("finished", reason, flush=True))
app.run()                                      # returns only when the lock is over without being held
tess_re.lock_exit(tess_re.lock_exit_status() or 70)
```

Why a separate process, and what the engine enforces on it:

* `lock_session` raises `LockError` when the app has **any** window (open, queued, or added while the
  loop runs), and
  `add_window` raises while the lock is pending or held. Another window's accessibility tree would
  stay on the bus under the lock, and any module of the shell could reach the unlock.
  Both checks run in Rust.
* The locker has no popups, no `x`/`y`/`anchor`/`layer`/`margin`/`exclusive_zone` (the compositor
  sizes a lock surface to its output), and refuses the clipboard (copy, cut and paste shortcuts
  do nothing, `read_clipboard` returns `None`), drag-out and file drops.
* `make_window(output)` runs for every output there is when the lock starts and for each one
  plugged in later. It must return a new `LockWindow` each time. A function that raises, or
  returns something else, leaves that output **blank**, which is safe: the compositor shows a solid
  color there. The error is logged.
* An exception a callback raises is logged and **never ends the lock**.
* The loop does not end for lack of windows while the lock is pending or held. `LoopHandle.stop()`
  ends the loop and sends **no** unlock: the process leaves with status 70 and the session stays
  locked until a new locker takes over.
* Nothing that goes out of scope unlocks: not a dropped `SessionLock`, `App` or window, not garbage
  collection, not `atexit`, not interpreter shutdown, not a crash. A dead locker leaves the session
  locked (on sway, a solid color); start a new locker, from a TTY if you must, to take it over.

`examples/tess_lock.py` is the template: it hardens the process first (`PR_SET_DUMPABLE=0`, no core
dumps; **not** `no_new_privs`, see [Authenticating the user](#authenticating-the-user)), scrubs
`TESS_RE_KEYLOG` and `TESS_RE_A11Y_LOG` from its environment, builds one window per output with a
label, reports `locked` on stdout and exits through `tess_re.lock_exit`. `--lock` locks and (without
`--auth`) cannot unlock except by its development timer; `--lock --auth` adds the password field and
unlocks only on the helper's answer; `--verify` opens an ordinary window and locks nothing.

## The lifecycle

`lock.state` is one of:

| State | Meaning |
| --- | --- |
| `"pending"` | Requested (or about to be); the compositor has not said `locked`. In recovery mode this also covers the waits between retries. |
| `"locked"` | The compositor said `locked` and this client's frames are on every output. `on("locked")` fires. |
| `"unlocking"` | `unlock()` was sent and is not confirmed yet (visible only from another thread). |
| `"unlocked"` | `unlock()` was confirmed. |
| `"finished"` | The compositor refused before `locked`. `on("finished", fn)` gets `"refused"`. |
| `"ended"` | The compositor ended a held lock: nobody authenticated. `on("finished", fn)` gets `"ended"`. |
| `"unlock_unconfirmed"` | `unlock()` was sent and the compositor did not answer: the session may still be locked. |

Suspend or proceed only after `on("locked")`, never after a refusal or `UnsupportedPlatform`.
After `finished` the loop ends by itself (`run()` returns) because nothing is left to draw.

`lock.unlock()` is **synchronous and for the loop thread only**: call it after authenticating the
user, from a handler of the lock windows, a timer or `LoopHandle.call_soon`. It blocks (GIL
released) until the compositor confirmed. From another thread, or in any state but `"locked"`, it
raises `LockStateError` and sends nothing. After a confirmed unlock the process leaves with
status 0 as soon as the loop turns, with no Python finalization: flush what you must write first.
There is no `cancel()`: a lock that is pending ends in `locked`, in `finished`, or with the process.

## Exit statuses

A supervisor (and the shell that started the locker) reads the exit status, which follows
sysexits rather than `1`/`2` (2 is Python's usage error):

| Status | Meaning |
| --- | --- |
| `0` | Unlocked and confirmed. Only ever after a confirmed unlock, and then sticky: the process leaves at once, skipping surface and GPU teardown, so a late teardown error cannot turn it into a failure that makes the supervisor lock an authenticated user again. |
| `64` | Refused or a precondition failed: no `ext_session_lock_v1`, no `wp_viewporter`, other windows present, or `finished("refused")` (after the retries of recovery mode). |
| `65` | The compositor ended the lock (`finished("ended")`): nobody authenticated. |
| `70` | Anything else: a lock that may be held and was abandoned (the loop stopped, the interpreter shut down, an uncaught error), `UnlockUnconfirmed`, a crash. |

`tess_re.lock_exit_status()` reports the status for the lock's state (`None` while no lock was
requested) and `tess_re.lock_exit(code)` ends the process with it: `_exit`, no finalization, no
request to the compositor, stdout and stderr flushed first. A lock that may be held always wins
over `code` (it leaves with 70), and a confirmed unlock with 0. Use it instead of `sys.exit`.
`lock_session` also registers an `atexit` guard that does the same when the interpreter is shut
down while a lock may be held, so `sys.exit()` from a callback cannot make a held lock exit 0.

A supervisor restarts the locker on anything but 0, 64 and 65:

```ini
# ~/.config/systemd/user/tess-lock.service
[Unit]
Description=tre session locker
StartLimitIntervalSec=30
StartLimitBurst=5

[Service]
ExecStart=/usr/bin/python3 /usr/local/lib/tess-lock/locker.py --recover
# Restart a dead locker (70, a signal, a crash) so the session is locked again within a second;
# never restart a refusal (64) or a lock the compositor ended (65).
Restart=on-failure
RestartSec=1
RestartPreventExitStatus=64 65
# systemd counts SIGTERM, SIGHUP, SIGINT and SIGPIPE as clean exits, so `on-failure` would not
# restart a locker killed by one of them, and the session would stay locked with no locker.
RestartForceExitStatus=SIGTERM SIGHUP SIGINT SIGPIPE
```

**Recovery mode.** A locker a supervisor restarted after a crash can be refused because the
compositor has not yet cleaned up the dead client's lock. With `lock_session(make_window,
recover=True)` a `finished("refused")` is asked for again, 0.2 s doubling (0.2, 0.4, 0.8, 1.6, then the
2.0 s that remain), about five seconds in all, before `finished("refused")` is reported and the
locker leaves with 64. Outside recovery mode a refusal is reported at once. Recovery mode retries
only a refusal by the compositor; a precondition that fails (`LockError`) is never retried.
The first start in the example above is in recovery mode too, which only costs five seconds when
another locker really holds the lock.

## The password field: `secret_input`

A locker needs a field that takes a password without Python ever holding it. `window.create("secret_input", ...)` makes one,
and it is not a `text_input` with a flag: the engine edits it itself.

```python
field = window.create("secret_input", width=480, height=56, placeholder="password")
window.root.add_child(field)
field.set(submit_sink=sock.fileno())   # a socket; the engine duplicates it and writes to it itself
field.focus()
field.on("input", lambda e: print(e.length))    # how many characters, never which
field.on("submit", lambda e: print(e.length))   # Enter: the engine wrote len + bytes to the socket
```

What it does:

* **The path of a typed character.** On a lock surface the keyboard layer reports **named keys only**
  (`enter`, `backspace`, `delete`, `escape`, `tab`, the arrows, `home`, `end`, `caps_lock`, ...). A key that types a
  character is the fixed name `character`: no `key_down`, `key_up` or `input` listener, on the field, the root or
  anywhere, ever gets the character, and there is no `text` in any event. Python's `key_down` and `key_up`
  listeners do see a `Key{character}` event for each character key, so a handler learns how many keys were
  pressed and their rhythm, and which of them were repeats, but not which keys. The character itself travels in a
  fixed-size carrier (eight bytes, wiped when the value is dropped, printing as `<secret>`) written by the keyboard
  library straight into it, and goes only to the focused `secret_input`; if another node has focus it is dropped.
  Key repeat goes through the same carrier. The input method (`text-input-v3`) is **never** enabled on a lock surface,
  so no input method process sees the keys, and its preedit and commit strings are ignored there.
* **The password.** It lives in a buffer of 1024 bytes in a page of its own, mapped once (the cap: more
  characters are ignored, so it never reallocates), locked in memory where the system allows it, kept out of core
  dumps, zeroed in a forked child, and wiped, every byte, before it is unmapped. It is wiped on: `clear()`, Escape or Ctrl+Backspace, Enter, 30 s without input while focused, 15 s after the
  focus was lost (the clock starts at the loss, not at the next frame), `disabled` being set (and input ignored while it is set: use it for the backoff after a wrong
  password), the window being destroyed and the lock being unlocked, ended or refused. The buffer has no `Hash`,
  `Clone`, `PartialEq`, `Display` or `Serialize`, so no cache can key on it; the node's text is one bullet per
  character, and everything the renderer hashes or shapes is that.
* **No way to read it.** `get("text")`, `get("value")` and every property that selects, sets or remembers text raise
  `ValueError`; there is no copy, cut, paste, primary selection, drag of text or undo; the accessibility tree has a
  password input with no value and no text runs; `dump_tree` shows the kind's allow-list (its `length`, never text).
* **Submit.** With `submit_sink` armed, Enter writes `u32 length (little endian)` and the bytes to the socket in one
  non-blocking `send` (no signal, no wait). Anything short of all of it, or a closed reader, fails the attempt at
  once and closes the engine's end, so the reader sees EOF. Enter with nothing typed, or with no sink armed, sends
  nothing. Either way the field is wiped. Python hears a `submit` with `length` only.
  The reader sees EOF after a failed attempt only when **every other copy of the engine's end is closed**: a
  locker that keeps the socket's other descriptors open (its own copy of the engine's end, or one inherited by a
  child) leaves the reader waiting. `lockauth.Attempt` hands the peer end **only** to the helper and closes its
  own copies as soon as the engine has duplicated its end.

`field.clear()` wipes it now. Properties: `length` (read only), `bullet` (one character, default a bullet),
`placeholder`, `disabled`, `submit_sink` (a socket's number or `None`; `get` says whether one is armed).
Events: `input` (`e.length`), `submit` (`e.length`); there is no `change`. A headless test types with
`window.simulate("secret_char", text="...")`, which goes through the same carrier as a lock surface's keyboard;
it works in any window (not only a lock window) and types only into a focused `secret_input`.

**What this does not cover.** A copy of a typed character may sit in the compositor, the keyboard library's own
state, the layer thread's stack and the loop's event queue (the carrier is moved by copying its eight bytes, and a
move does not wipe the slot it left; these slots are overwritten by later events, not wiped), the kernel's socket buffer, a swap device (`mlock` is best effort, and hibernation writes all memory) or the
reader's memory. A process of the same user can read this process's memory or type into the field with a virtual
keyboard. The number of bullets and the rhythm of typing are on the screen. The compositor's keymap is the one that types
the password, and it is the keymap in force when the lock surface gets the keyboard focus: a layout change
before locking changes which password the keys type. Dead keys and compose sequences work on a lock surface
(the carrier path composes with the compose table libxkbcommon finds for the locale: `XCOMPOSEFILE`, then
`~/.XCompose`, then the locale's file under `XLOCALEDIR`, the locale being `LC_ALL`, `LC_CTYPE` or `LANG`, else `C`):
a dead key types nothing until the next key completes the sequence, one that breaks a sequence is swallowed,
and a repeat tick during a sequence is ignored; a half-typed sequence is forgotten when the keyboard focus
moves. An input method (CJK and the like) is never enabled there, so a password that needs one cannot be typed
on a lock surface. `TESS_RE_KEYLOG` and `TESS_RE_A11Y_LOG` are for ordinary windows; neither is reachable from a
lock surface (`tools/check_session_lock_unlock.py` checks it, and the template removes them from its
environment).

**In an ordinary window** a `secret_input` takes the text the platform delivers (the window system builds a
`String` per typed character, which the engine moves into the carrier and wipes, and the `key_down` events of
that window carry the character as in any window). That is what `--verify` uses; it is not a lock surface's
guarantee and a locker never runs there.

## Authenticating the user

A locker unlocks only when the user's password checks out. tre splits that into three pieces so
Python never holds the password and nothing but one small program is trusted to say "yes":

```
keyboard -> compositor -> layer thread (xkb, compose) -> secret_input (the engine's page)
   Enter: the engine writes  u32 length + bytes  to a socket  ->  tess-lock-auth (one process per attempt)
   tess-lock-auth: PAM service "tess-lock"  ->  one byte 0xA5 on a pipe, exit status 0  (or no byte)
   tess_re.lockauth: reads the pipe off the loop thread  ->  "ok" / "denied" / "unavailable"
   the locker: "ok" and lock.state == "locked"  ->  the one SessionLock.unlock()
```

**The helper, `tess-lock-auth`** (`crates/lock-auth`; not part of the Python wheel, installed by
root). It runs as the locker's own user and has no privilege: PAM's setuid `unix_chkpwd` reads the
shadow file for it. It takes no argument but `--selftest` and no environment input: the user is
`getuid()`, the PAM service is the constant `tess-lock`, and the library (`libpam.so.0`) is loaded at run
time, so building it needs no PAM headers. One attempt per process:

| | |
| --- | --- |
| input | descriptor 3, a socket: `u32` length (little endian) and the password. Length 0, over 1024 or a NUL byte is refused; once the first byte arrived the rest has 5 s. Nothing is read before the first byte, however long the user takes. |
| output | descriptor 4, a pipe: exactly one byte `0xA5`, then exit status 0, **only** when `pam_authenticate` returned success **and** `pam_acct_mgmt` returned success or `PAM_NEW_AUTHTOK_REQD` (an expired password the user just typed right must not make the screen impossible to open) **and** no prompt had to be refused. |
| exit status | `0` authenticated; `1` refused (wrong password, refused account) and no byte; `2` could not tell (a bad frame, no libpam, a prompt it cannot answer, any other PAM code) and no byte. |
| conversation | the password goes to the first `PAM_PROMPT_ECHO_OFF` and nowhere else. Info and error messages are discarded (modules print password-aging warnings on success). An echoed prompt, a second password prompt, a radio or binary prompt is refused: a stack that wants a second factor is *unavailable*, never a grant. Responses are allocated by libc, as libpam frees them. |
| process | descriptors other than 3, 4 and `/dev/null` on 0-2 are closed (it checks that 3 is a socket and 4 a pipe), 3 and 4 are close-on-exec so a PAM child cannot inherit the result pipe, the environment is cleared, not dumpable, no core dumps, only the password's page is locked in memory. `pam_end` runs on every path and the password is wiped before the answer leaves. **No `no_new_privs`**: it is inherited and would stop `unix_chkpwd` from reading the shadow file, so no password would ever be right (the self-test fails when it is set). |
| environment | it refuses to run (status 2) when **any** environment variable is present at entry, before libpam is loaded: the locker, the installer and the check start it with an empty one, so a helper started by hand with `LD_PRELOAD` or `LD_LIBRARY_PATH` gives no answer a locker would trust (the dynamic loader reads those before `main`; clearing the environment later would be too late, so it is not claimed to help). |
| `--selftest` | "configuration present and loadable": `/etc/pam.d/tess-lock` is a plain root-owned file nobody else can write, `NoNewPrivs` is 0, and `pam_start` plus `pam_acct_mgmt` for the current user succeed (which parses the whole stack and loads its modules). It never authenticates, so it counts no failure, and it proves nothing about the password; its output says what it did **not** check (the auth stack, `pam_faillock` and its tally directory, `unix_chkpwd`, any password). |

**The PAM service** (`packaging/tess-lock/pam.d/tess-lock`) is self-contained on purpose: no
`include system-auth`. A fingerprint reader, a security key, `pam_nologin` or `pam_access` in the system
stacks must not make the lock screen impossible to open, and failed attempts at the screen must not
count against your TTY login or `sudo`: its `pam_faillock` keeps its own counter directory,
`/var/lib/tess-lock/faillock` (owned by your user, because the helper is unprivileged): five wrong
passwords lock the *lock screen* for two minutes. It is password only; any other prompt makes every attempt
"authentication unavailable".

### Install

```sh
cargo build --release -p lock-auth                      # default features; never --features confdir-tests
sudo packaging/tess-lock/install.sh --user "$USER" --helper target/release/tess-lock-auth
```

`install.sh` (root; `--destdir DIR` installs the same layout under `DIR` with no root and no ownership changes, for CI) installs `/usr/lib/tess-lock/tess-lock-auth` (0755), `/etc/pam.d/tess-lock` (0644) and
the tally directory, never overwrites silently (`--force` keeps a `.bak-<time>` copy), runs the self-test as
your user and prints how to uninstall. **Who may write the helper, the PAM file and every directory above them
is part of the lock.** `lockauth.check_install()` refuses (and the locker leaves with 64, nothing locked) unless
the helper and the PAM file are regular, root-owned, not writable by group or others, with every directory
above them (and the real path, if a link is in the way) root-owned and not writable by group or others, and
the tally directory (`/var/lib/tess-lock/faillock`) is a real directory (not a link) owned by the user the
locker runs as, mode 0700, below root-owned directories nobody else can write (the self-test does not exercise
`pam_faillock`, so a broken tally directory would make every password, the right one included,
"authentication unavailable"), and the helper's `--selftest` passes. The CI step `tools/check_install_layout.py` runs `install.sh --destdir` as an ordinary user and
checks the layout, the modes, the refusal to overwrite and every refusal of `check_install` with a fake-root predicate;
it **cannot prove root ownership or the real PAM stack**. That is `tools/ci_lock_system_test.py`, which runs in CI as root in the job container: the real `install.sh` (no `--destdir`), real ownership and modes, `check_install` on the real paths, and the packaged PAM file with the real `pam_unix` for a throwaway account (see [Before you remove the guards](#before-you-remove-the-guards)). A `pip install --user` or virtualenv copy of the helper is not the installed
one and **voids the guarantee**: a helper that says "ok" unlocks the screen, so there is one absolute path
(`lockauth.HELPER_PATH`), no argument or variable that changes it, and `tools/check_lock_auth.py` fails CI if
shipped code assigns it. (The check is made before locking and the helper is started by that path later: a
file replaced in between is a same-user attack, which is out of scope below.)

### In the locker

```python
from tess_re import lockauth

reason = lockauth.check_install()                  # before locking; a reason string or None
attempt = lockauth.Attempt(loop, on_outcome, [field])   # spawns a helper, arms the field(s)
field.on("submit", lambda e: attempt.submitted())  # starts the 20 s clock
# on the loop thread, once: on_outcome("ok" | "denied" | "unavailable", detail)
```

An attempt is **single-shot**, a field whose window is gone is skipped when it is armed (it fails only if no field
took the socket), a queued outcome is dropped if `abort()` ran first, and the template forgets the screens of an
unplugged output (`app.on("output_removed")`). It has three states: *armed* (a helper is running and blocked on its socket;
no timer, the user may take as long as they like), *submitted* (the engine wrote the password; the helper has
`lockauth.RESULT_TIMEOUT` = 20 s) and *done*. The helper is started with `os.posix_spawn` by absolute path,
an empty environment, the socket at descriptor 3, the pipe at 4 and `/dev/null` on 0-2 (the locker's
descriptor numbers never matter), in a session of its own, and the locker keeps neither of its ends. A worker
thread waits for the helper's exit on a pidfd (the loop never blocks), reads the pipe and reports through
`call_soon`. `ok` needs the byte **and** status 0; status 1 with no byte is `denied`; **everything else** (an
extra or other byte, status 2, a signal, no answer in time) is `unavailable`. After a timeout the helper is
killed by its pidfd and waited for; `abort()` does the same without an outcome. Several fields (one per
output) share one helper and the first to submit wins; the locker disables every field while an attempt is
checking (which wipes it) and ignores Enter during a wait.

`lockauth.Throttle` is the wait after a failure: 1, 2, 4, ... up to 30 seconds, shown on screen, with the field
disabled; the stack's own `pam_faillock` counts on top. After three consecutive `unavailable` outcomes
(missing helper, broken stack, as opposed to a wrong password) the screen says "Authentication unavailable".
The template prints `auth_armed`, `auth_submitted`, `auth_outcome <outcome> (<detail>)`, `backoff <seconds>`
and, when it unlocks, `unlocked by=auth` or `unlocked by=dev_timer`. The password is in none of them.

`examples/tess_lock.py` has exactly one `.unlock()` call, in `release`, which refuses unless
`lock.state == "locked"`; `release(..., "auth")` is called only in the `ok` branch of the authenticator and
`release(..., "dev_timer")` only by the development timer (`tools/check_lock_auth.py` checks both).

There is no caps-lock or keyboard-layout indicator: the engine reports neither. A wrong layout or Caps Lock is
the commonest reason a right password fails; check them with `--verify` before you lock.

### `--verify`

```sh
python examples/tess_lock.py --verify
```

opens an **ordinary window** (no lock request is sent, nothing is unlocked) with the same password field,
the same helper and the same PAM stack. Run it with your real password, layout and keyboard after installing,
and again after any password or layout change: it says "Password accepted" or "Not accepted". The window
gets its text through the platform, not through a lock surface's key path, so it checks the password, the
layout of the window system and the stack, not the lock surface's own keymap handling: that is for your own
run on your own keyboard.

### Recovery

If the locker dies the session stays locked (that is the point). From a TTY (Ctrl+Alt+F3, log in as the same
user):

```sh
XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=wayland-1 python3 tools/lock_takeover.py
```

takes the abandoned lock over with a plain screen and unlocks it **without a password** (it asks you to type
`UNLOCK`; `--yes` skips that for scripts). It uses only the public API and a live locker's lock is refused
(`finished refused`). If the lock screen's failure counter is what locks you out, as root:
`faillock --dir /var/lib/tess-lock/faillock --user NAME --reset` (this does not touch your TTY login's own
counter, which the lock screen never shares). A supervisor that restarts a dead locker is in
`packaging/tess-lock/tess-lock.service`.

### Threat model

| Threat | What prevents or limits it | Residual |
| --- | --- | --- |
| Password in logs, argv, environment, Python's heap | descriptors only; the helper has no argument and an empty environment and prints nothing; Python never receives bytes; redacting `Debug`; no tracing of lock-surface input | event strings, the channel hop and kernel buffers on the way (the carrier is wiped where the engine owns it) |
| A forged success | the byte **and** status 0 from a process the locker spawned and holds by pidfd; one absolute helper path, root-owned chain, no override; the only `unlock()` is behind `ok` | code that already runs as you can replace the locker or its modules; a file replaced between check and spawn |
| Auth bypass through configuration | the service name is a constant; no argument or environment variable reaches PAM; the self-test checks the PAM file's owner and mode | root can edit the PAM file (out of scope) |
| Brute force at the screen | one attempt per process; the UI wait; `pam_faillock` with its own counter | a stack without `pam_faillock` (the shipped file has it) |
| A hung or crashed helper | 20 s timeout, kill by pidfd, `unavailable`; the locker keeps the lock | none |
| Lockout (the owner cannot unlock) | the install check and `--selftest` before locking (64, nothing locked); `no_new_privs` refused; a self-contained stack; `NEW_AUTHTOK_REQD` accepted; a takeover tool for a TTY; the development timer and real-session guard until the owner's run passes | a stack on the owner's own machine that rejects the right password (the CI system test proves the shipped file with `pam_unix` for a throwaway account only): caught by `--verify` and the owner's run |
| Same-user attacker | out of scope: can kill or replace the locker, read the accessibility bus, type into the field with a virtual keyboard, ptrace where `ptrace_scope` allows, reset the failure counter (its directory is owned by the user the helper runs as) and ask the setuid `unix_chkpwd` for password answers directly. The stack's counter and the UI wait limit someone at the screen, not a process of yours | `dumpable=0` and no core dumps only |
| Shoulder surfing | none beyond bullets | the bullet count and the typing rhythm are on screen and the caret rectangle goes to the compositor |
| Input method, Orca key echo, clipboard | an input method is never enabled on a lock surface; no copy or paste; no accessibility value | a screen reader on a lock surface is not covered; the manual `kwin-orca.yml` run checks that Orca speaks none of the characters typed into a `secret_input` and an `obscured` input in an ordinary window |
| Several seats | one keyboard focus and one buffer serve all seats | a virtual keyboard of the same user types into the field |
| Hibernation | none: the kernel writes RAM regardless of `mlock` | the password may reach the swap file only while it is typed and not yet wiped |

### Before you remove the guards

The template keeps the development auto-unlock and the real-session guard until the owner has checked it on a
real machine and says to remove them. What the owner's run must still show, because no machine in CI can:
`--verify` passes first (real password, layout, keyboard) on the owner's own account and PAM stack; a right
password unlocks with `unlocked by=auth` (never `dev_timer`) in a real session and a wrong one does not; an
expired or ageing account; a password typed on the owner's own keymap (CI covers only the `us(intl)` layout and a
`compose:ralt` Multi_key; a layout with other dead keys or compose rules is the owner's to try); lengths
1024 and 1025; a password with trailing spaces; the helper replaced while locked; suspend and resume; and, with
the timer effectively off (`--dev-unlock-after 3600`: the template needs no other flag), an external watchdog
(`tools/lock_takeover.py` run after N minutes by a separate process) that never had to rescue it.

What CI proves, and no CI test claims more: the helper's logic against a fake PAM and against the real libpam
with a throwaway stack of stock modules (`pam_exec`, `pam_deny`, `pam_permit`, `pam_echo`, `pam_debug`;
`cargo test -p lock-auth --features confdir-tests`, which needs no root and is never part of the installed
binary), the Python attempt logic with fake helpers, a live sway run in which a **test** helper at the
monkeypatched path records the exact bytes it receives and answers, and the **system test**
`tools/ci_lock_system_test.py`. The system test runs as root in the CI container (it refuses to run anywhere
else) with a throwaway account whose random password is never printed: the real `install.sh` and real root
ownership and modes; `check_install` on the real paths and after each way of breaking the install, and the
template exiting 64 with "install check failed, nothing was locked" when the PAM file is missing or
group-writable; the release helper through the packaged `tess-lock` PAM file and the real `pam_unix` as an
ordinary user (the right password is exactly byte `0xA5` and exit 0, a wrong one writes nothing); the failures
counted in `/var/lib/tess-lock/faillock` and not in the system counter; the right password after four wrong
ones; five wrong ones locking the account for two minutes, until `unlock_time` or `faillock --reset`; the helper
killed while armed, mid-frame and inside PAM, never a grant, and a later right password working; a hostile
environment or argument vector refused; the helper unprivileged, not dumpable and without `no_new_privs`. Each phase has a
floor of assertions that must run and pass, so a run that quietly checks less fails instead of staying green. It
cannot prove your own system's PAM stack and account, your keyboard, a compositor session or what is on the
screen.

Typing is proved in CI as well: the live sway scenarios `py_secret_input`, `py_auth_ok` and `py_auth_denied_and_forged` type
a password on a virtual keyboard into the lock window, and the helper or the test's socket receives exactly `u32 length +
bytes` with no key-repeat duplicates and no character in any handler. `py_secret_dead_keys` (layout `us(intl)`: dead acute,
dead diaeresis, dead acute and space; a dead key then a key with no sequence types nothing at all, as libxkbcommon
cancels it; a dead key left half-typed by Enter does not leak into the next password) and `py_secret_compose_key` (`compose:ralt`: Multi_key
sequences for `é`, `©` and `ß`, and one that breaks) assert that the socket gets exactly the UTF-8 bytes of the composed
characters and that the field counts characters, not key presses. The compose table is the system's `en_US.UTF-8`
file; an image without one gets a small file with the same sequences through `XCOMPOSEFILE` (the scenario prints which).
In the manual KWin lane (`kwin-orca.yml`, a real Orca in a headless session, not a required check) a sentinel typed into a
`secret_input` and an `obscured` text input must not be spoken by Orca as characters. This is weak evidence: in that run the
positive control did not echo either (Orca spoke no typed character of a plain field), so it shows Orca stays silent for those
keys, not that it would speak them if it could; the strong evidence for "no characters" is the byte and handler checks above.
What stays unproven: the owner's own keymap, a real GPU and
a real multi-monitor session lock (the live scenarios use a headless sway on lavapipe).

## Errors

| Error | Raised when |
| --- | --- |
| `UnsupportedPlatform` | Not a Wayland session, or the compositor has no lock protocol (KWin, GNOME). |
| `LockError` (a `RuntimeError`) | `lock_session` with windows in the app, a second `lock_session` on one app, a compositor without `wp_viewporter`; `add_window` while the lock is pending or held, or of a `LockWindow`. |
| `LockStateError` (a `LockError`) | `unlock()` in a state but `"locked"` or off the loop thread; `LockWindow.close()`. |
| `UnlockUnconfirmed` (a `LockError`) | `unlock()` was sent and not confirmed. The process leaves with 70. |

In every `LockError`/`UnsupportedPlatform` case from `lock_session` **nothing was sent to the
compositor**.

## Testing a locker

A `LockWindow` works headless like a `LayerWindow` (`simulate`, `advance`, `snapshot`), so a lock
screen's layout and behavior are testable without a compositor. `lock_session` raises
`UnsupportedPlatform` with no display, which is the check a headless test makes. What a real
compositor does is in `tests/test_session_lock_live.py` (a private sway: lock, unlock, SIGKILL,
SIGTERM, stop, interpreter shutdown, refusal, recovery) with `tests/tess_lock_test_locker.py`, the
template plus stdin commands. That file refuses to run without `TESS_LOCK_ALLOW_TEST_UNLOCK=1` and
its unlock hook is not for copying: a real locker unlocks only after it authenticated the user. With `--auth` it
runs the template's own authentication with a **test** helper (a script at the monkeypatched
`lockauth.HELPER_PATH`) that records what it receives; `tests/test_lockauth.py` and
`tests/test_tess_lock_template.py` cover the attempt and the template headless, and `tools/lock_takeover.py`
has its own live scenario. The same file types dead-key and compose sequences on a virtual keyboard with another keymap
(`SwayInput(layout=..., variant=..., options=...)` and `press_codes`, raw evdev codes), and the
`--secret` mode of the test locker hands the test the socket the engine writes the password to.

The protocol layer and the lock surfaces underneath are described in
[the design note](../design/session-lock.md).
