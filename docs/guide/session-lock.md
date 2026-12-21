# Locking the session

!!! danger "Do not run a locker on a real session yet"
    **Do not run this on a real session: it cannot be unlocked until the PAM helper (a later
    change) lands.** Nothing can authenticate a user today. `examples/tess_lock.py` therefore
    refuses to lock unless it runs in a private test compositor (`TESS_RE_PRIVATE_COMPOSITOR=1`,
    set by `tools/sway_live.sh`) or `TESS_LOCK_ALLOW_REAL_SESSION=1` is set on purpose, and it
    unlocks itself after 30 seconds (`--dev-unlock-after N`, cannot be switched off). Your own code
    that calls `App.lock_session` has neither guard: the session stays locked until you unlock it
    from the code or take the lock over from a TTY.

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
* **What exists today.** The lock, its lock windows, the exit statuses and a lock-only example
  (`examples/tess_lock.py`). The secret input and the authentication helper a real locker needs
  are a later change: the example only auto-unlocks after a development timeout (see the warning above).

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

`examples/tess_lock.py` is the template: it hardens the process first (`PR_SET_DUMPABLE=0`, no new
privileges, no core dumps), builds one window per output with a label, reports `locked` on stdout
and exits through `tess_re.lock_exit`. Run it with `--lock` only from a TTY or a throwaway
session: it locks and cannot unlock.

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
  The reader sees EOF after a failed attempt only when **every other copy of the engine's end is closed**: a locker
  that keeps the socket's other descriptors open (its own copy of the engine's end, or one inherited by a child)
  leaves the reader waiting. The locker of the next step (PR 3b) must hand the peer end **only** to the helper and
  close its own copies, so that is a requirement of 3b, not something this step provides.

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
the password: a dead key or a compose sequence types nothing on a lock surface (there is no compose state), so a
password that needs one cannot be typed there. `TESS_RE_KEYLOG` and `TESS_RE_A11Y_LOG` are for ordinary windows; neither
is reachable from a lock surface (`tools/check_session_lock_unlock.py` checks it).

This is the engine's half. The helper that checks the password against PAM, and a locker that unlocks on its
answer, come with the next step: until then no locker authenticates anyone, and the template keeps its
development auto-unlock.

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
its unlock hook is not for copying: a real locker unlocks only after it authenticated the user.

The protocol layer and the lock surfaces underneath are described in
[the design note](../design/session-lock.md).
