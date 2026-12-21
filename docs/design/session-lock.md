# Session lock: the protocol layer and the lock surfaces

A tre app that is a *locker* (a dedicated process that draws a lock screen) needs `ext_session_lock_v1`. This page is the contract of the first three changes of that work: the protocol layer (PR 1), in `engine-platform` only the lock thread driver, the lock surfaces and the exit rules (PR 2a, the sections from "Lock surfaces" on), and the Python API on top of them (PR 2b, "The Python API" at the end; the user's view is [Locking the session](../guide/session-lock.md)). A Rust example, `crates/engine-platform/examples/session_lock_probe.rs`, is a locker without Python. Each change has its own security review.

KWin has no `ext_session_lock_v1`; wlroots compositors (sway, niri, Hyprland, river) do.

## Why the layer is built this way

The protocol ends a lock in exactly one way after the compositor said `locked`: `unlock_and_destroy`. A plain `destroy` after `locked` is the protocol error `invalid_destroy`: the compositor kills the connection and the screen stays locked. A client that dies while locked leaves the session locked. So the code is written so that nothing but "the compositor said `locked`, then the app asked to unlock" can ever send `unlock_and_destroy`, and so that no error, panic, drop or exit path sends any request at all.

`smithay-client-toolkit`'s `session_lock` helper destroys the lock object when dropped, so it is not used. The three protocol objects are bound directly from `wayland-protocols` (the `staging` feature that the clipboard code already uses).

## State machine

Code: `crates/engine-platform/src/session_lock_state.rs` (rules, no Wayland objects; a private child module of `session_lock`) and `session_lock.rs` (the real objects behind the `LockSink` trait, and the dispatch handler).

| State | `locked` | `finished` | `unlock()` | output added / removed | configure / ack |
| --- | --- | --- | --- | --- | --- |
| Pending | -> Locked | -> Refused, `destroy` the lock, destroy surfaces | refused, nothing sent | surface created / destroyed | recorded / acked |
| Locked | ignored | -> Ended, **nothing sent** | `unlock_and_destroy`, then destroy surfaces -> UnlockSent, returns an `UnlockSent` (send failure -> UnlockUnconfirmed) | surface created / destroyed | recorded / acked |
| UnlockSent | ignored | ignored | refused, nothing sent | ignored, nothing sent | ignored |
| Unlocked, Ended, Refused, UnlockUnconfirmed | ignored | ignored | refused, nothing sent | ignored, nothing sent | ignored |

`UnlockSent` becomes `Unlocked` only through `confirm_unlock(sent, true)`, which the caller calls after a `wl_display.sync` round trip on the lock's queue; `false` gives `UnlockUnconfirmed`. Both `UnlockSent` and `UnlockUnconfirmed` are states that may hold a lock, so a thread that ends in them (including one that dropped its `UnlockSent`) is abandoned.

Ignored events are logged (states, names and serials only; a failing stderr is ignored) and never build a `LockedSession`.

**Events are sealed.** The machine takes `locked` and `finished` only as a `WireEvent`, which only `session_lock`'s dispatch handler can make (`pub(super)` constructors, private fields), tagged with the generation the lock object was created with; an event of another lock is ignored. `on_locked` and `on_finished` are private.

**Outputs.** `output_added(name, proxy)` registers the proxy with the sink and then creates the surface (undoing the registration if that fails); `output_removed` forgets the proxy and destroys the surface, so a caller cannot get the order wrong.

## What prevents each protocol error

| Error | Prevented by |
| --- | --- |
| `invalid_destroy` (destroy after `locked`) | `destroy` needs a `SendDestroy` token, made only on `finished` in `Pending`; no `Drop` sends anything |
| `invalid_unlock` (unlock before `locked`) | `unlock_and_destroy` needs a `SendUnlock` token, made only by `LockedSession::unlock`; a `LockedSession` is made only by the `locked` handler of a `Pending` lock and consumed by the call |
| `role`, `already_constructed` | the sink makes a fresh `wl_surface` and sends `get_lock_surface` with nothing in between |
| `duplicate_output` | outputs are keyed by registry global name, at most one surface per name; a second add is ignored; the surface is destroyed on removal; the sink re-checks the global exists when it sends |
| `commit_before_first_ack`, `null_buffer` | there is no commit function in the lock role; `commit_size()` is `None` until the first ack, and a later commit carries a buffer |
| `dimensions_mismatch` | `commit_size()` is the size of the last acked configure |
| `invalid_serial` | one acker per surface (`&mut self`), newest serial only, once; two back-to-back configures collapse to the newest; repeated serials and zero sizes are not recorded |

`finished` after `locked` (`Ended`) sends nothing and excludes `unlock()` (one value, replaced once). Dropping the machine or sink sends nothing.

## Abandonment

`guard_lock_thread` wraps the lock thread's body. If it panics or returns while the state may hold a lock (`Pending`, `Locked`, `UnlockUnconfirmed`) it calls `abandon_exit`, which ends the process with status 70 through an `Exit` trait (`ProcessExit` uses `_exit`: no destructors, no interpreter teardown, no request). A pending lock counts: the compositor may lock after the request. In `Unlocked`, `Ended`, `Refused` or before the request the guard reports the outcome and the caller exits with its own status.

## Checks

The type-state is the boundary; the script below is a lint that catches ways to go around it by accident.

* Unit tests (`cargo test -p engine-platform --lib session_lock`) run the machine against a fake compositor that encodes the protocol's error rules, over every order of up to five events and 20000 random longer ones, and assert it never records a protocol error.
* `tools/check_session_lock_unlock.py` (CI quick checks) reads whole files with comments removed. It fails if `unlock_and_destroy` (or the `UnlockAndDestroy` request variant) appears outside its one function, if a `destroy` call (method or path form, however rustfmt wraps it) on anything but a lock surface, its `wl_surface`, or the viewport and fractional-scale objects on it appears outside the one function that destroys the lock object, if a `Drop` impl appears in the lock files, if a permission token is made (as `(())` or a braced literal) in a second place, if `session_lock_state.rs` has any `#[cfg(test)]` but the explicit mount of its tests (or `session_lock.rs` has one), if another file than `lib.rs`, `layer.rs` and `layer_loop.rs` names the session lock (and those only by the module path `session_lock::`, never the protocol objects or the machine), if the lock files call `.commit(`, or if the set of surface commits in `layer.rs` changes.

## Lock surfaces (PR 2a)

PR 2a runs the machine on a thread and gives every output a lock surface drawn through the normal wgpu present path. Code: `session_lock.rs` (`LockDriver`, the sink, the dispatch macro, the process's lock phase), `layer.rs` (the layer thread: `Role::Lock`, the commands), `layer_loop.rs` (the loop thread: `LockHooks`, `LockHandle`, the frame sequence), `lib.rs` (the exit guards). Nothing here has a Python name yet.

### Threads and ownership

```
loop thread (winit; the only committer)              layer thread ("tre-layer", its own queue)
  PerLayer { lock: LockSide }                          State { lock: Option<LockDriver>, lock_proto, .. }
  wgpu swapchain per lock surface (host hooks)         LockDriver { SessionLock<WaylandLockSink<State>> }
        |  commands with a reply (mpsc, 2 s)                 ^ owns the machine, the sink, the queue; dispatches
        |   LockRequest | LockSurface(id, output)            |   every event; feeds WireEvents to the machine
        |   LockAck(id, expect size) -> AckIf                |   after each dispatch (`pump_lock`)
        |   LockUnlock -> UnlockOutcome (7 s)                |
        +--------------------------------------------------->+  events back: LayerEvent::Lock(State | Output),
        <---- Created, Configure(size, scale), Closed, ... ---+  Created/Configure/Closed for lock surfaces
```

The machine is owned by the layer thread alone. The dispatch handler of a lock surface only *records* a `configure` (`ConfigureRecorder`); it cannot ack. The loop thread is the sole committer of a lock surface (the swapchain's present is the only commit) and, for each frame that has a configure waiting (`lock_ready_to_draw`, `prepare_lock_frame`), does in this order: reconfigure the swapchain to the configure's size (the host's `on_resize`, which leaves no present in flight), `LockAck` (the layer thread acks the newest configure *only if it has that size*, then sets the viewport destination to it, and replies), present. If a newer configure arrived meanwhile the ack answers `Stale`, the swapchain is reconfigured for the newer size and the ack is asked again (at most 8 rounds, then the frame waits). A middle configure is never acked; the newest is acked once. A rescale (a new fractional scale at the same logical size) has nothing to ack: the swapchain is reconfigured and the frame is presented against the unchanged destination.

The layer shell is optional now: a process that only locks binds `ext_session_lock_manager_v1` and `wp_viewporter` (required: without it `lock` is not sent, `LockRefusal::NoViewporter`, exit 64).

### Where a bufferless commit is impossible for a lock surface

1. The lock files (`session_lock.rs`, `session_lock_state.rs`) call no `.commit(`: the sink's viewport destination and fractional-scale objects are double-buffered state that the swapchain's next present carries (test and script checked).
2. `layer.rs` commits in six places (`apply`, `create_popup`, `apply_drag`, and the loop's `InputRegion`, `Size` and `Margin` commands). `apply`, `apply_drag`, `Size` and `Margin` go through `Role::layer()`, which is `None` for `Role::Lock`; `InputRegion` commits a surface of any role and is guarded by `Surf::may_commit_bare()` (false for a lock role); `create_popup` commits the popup's own surface and refuses a lock parent. `tools/check_session_lock_unlock.py` pins which function holds each commit; a Rust test counts them.
3. `announce` (the layer path that sets the viewport destination before any buffer exists) skips lock surfaces: the destination is set only by the ack command.
4. The layer thread's own `configure` handling for lock surfaces never acks (layer surfaces ack inside the dispatch).
5. The loop draws a lock frame only while the lock is `Pending` or `Locked` (`lock_drawable`, read from the process's phase mirror before every frame): once `unlock_and_destroy` is sent (`UnlockSent`) or the compositor refused or ended the lock, no frame is drawn, because a commit on a surface whose lock surface is destroyed has no role object. The unlock is meant to run on the loop thread, so no frame is in progress while it runs.

### Teardown exemptions

* `State::destroy` for a lock surface does nothing while its lock surface is live; it releases only a *retired* surface, after the loop dropped its wgpu surface (`destroy_lock`, which does nothing unless `is_retired`). The thread's final loop over surfaces skips lock surfaces. Surface handles carry the lock's generation in their high 32 bits, so a stale `Destroy` of an earlier lock never names a surface of a later one.
* Retiring has two shapes. When the lock object is gone (unlock, refusal) the sink destroys the lock surface, then the viewport and the fractional-scale object, and keeps only the `wl_surface`. When the lock object is alive (an output went away mid-lock) the sink keeps *everything* of the surface alive: the layer thread tells the loop `Closed` first, the loop drops its wgpu surface and answers `Destroy`, and only then the lock surface, the viewport, the scale object and the `wl_surface` are destroyed, in that order, so a present never meets a destroyed role object. A new surface for the same output waits until then (`RetiredSurfaces::blocks`, `duplicate_output`); the output stays blank until it is announced again.
* `LayerHost::drop` calls `exit_if_lock_held()` before it stops and joins the thread; the layer thread's body runs inside `guard_lock_thread` (status 70 if it ends or panics while a lock may be held).
* `stop_layers` skips lock layers (a stop ends the loop; the loop's exit rule decides the status); `close_layer` ignores a lock window; `shutdown_layers` is reached only when no lock is held.
* The loop thread: `exiting()` calls `exit_if_lock_held()` first, before any teardown, and `run_windowed_multi_with` holds a guard whose `Drop` calls it again on any return or unwind. That function is `_exit(70)` while a lock may be held (Pending, Locked, UnlockSent, UnlockUnconfirmed, or the app was told the unlock is unconfirmed) and `_exit(0)` after a confirmed unlock (sticky: a late teardown error cannot turn into 70 and make a supervisor lock an authenticated user again). It sends nothing and runs no destructor.
* While a lock may be held the loop does not end for lack of windows (`exit_if_empty` and the window-event paths check it), and no other window or layer surface opens (`OpenWindow` is dropped, `OpenLayer` fails).

### The unlock path

`LockHandle::unlock()` (it sends nothing and returns `WrongThread` from any thread but the loop thread, which `run_windowed_multi_with` registers; no frame is being drawn while the host callback that calls it runs) sends `LockUnlock`; the layer thread sends `unlock_and_destroy` through PR 1's type-state (still the only place), flushes, runs a `wl_display.sync` **on its own queue** with a 5 s deadline (the driver is taken out of the state for the round trip; events that arrive wait in the handler), and reports `confirm_unlock(sent, ok)`. The caller waits 7 s on the reply, with no Python and no GIL involved in 2a. `Unconfirmed` means exit 70 and a supervisor locks again, so the user may authenticate twice. States:

| After | Result | Process exit |
| --- | --- | --- |
| sync answered | `Unlocked`, `UnlockOutcome::Confirmed` | 0, sticky |
| sync did not answer in 5 s, or the connection failed | `UnlockUnconfirmed`, `Unconfirmed` (no retry: the lock object is gone) | 70 |
| no reply in 7 s | `Unconfirmed`, and a process flag makes the status 70 even if the layer thread confirms later | 70 |
| the state was not `Locked` | `NotLocked(state)`, nothing sent | unchanged |

### Exit statuses (sysexits)

`0` only after a confirmed unlock; `64` a refusal (`NoLockManager`, `NoViewporter`, `WindowsOpen`, `AlreadyRequested`, `NotWayland`, or `finished` before `locked`); `65` the compositor ended the lock (`finished` after `locked`: nobody authenticated); `70` anything else, in particular a lock that may be held. `engine_platform::lock_exit_status()` reports it; `exit_status`/`forced_exit` are pure and tested.

### Host API (Rust, for PR 2b)

`LoopOptions.lock: Option<LockHooks>` (`on_output(&OutputInfo) -> Option<token>`: `None` leaves that output blank; `on_notice(LockNotice)`: `Requested(LockHandle)`, `Refused(LockRefusal)`, `State(LockState)`; `on_resize(WindowId, w, h) -> bool`), `EventLoopWaker::lock_session()`, and the existing `LayerHooks.on_created` builds the GPU side of each lock window. The lock refuses (`WindowsOpen`) when the loop has any window or non-lock layer surface.

### Tests and what is still unverified

* CPU, against the fake compositor (`cargo test -p engine-platform --lib session_lock`): the frame sequence (configure with a frame queued; two configures with a frame queued; a stale ack is never sent; a failed ack or resize leaves the frame unprepared), the exit-status table, the unlock outcome to status mapping, and the commit-site count.
* Live, on sway only (`tests/test_session_lock_live.py` with `examples/session_lock_probe.rs`; CI builds the example): lock and unlock, SIGKILL, SIGTERM, `stop` while locked (70), the protocol trace rules, two back-to-back resizes. **Written without a compositor: not run.**
* Not verified anywhere: that Mesa's WSI never attaches a null buffer on a lock surface in every case (measured on lavapipe: zero on layer and window surfaces; the live test re-checks the lock surface itself), real-GPU drivers, sway's treatment of an abandoned lock by a second client, the `wl_surface` retire order under Mesa.

### Review hardening (PR 2a)

* The four lock commands of `LayerController` are `pub(crate)`: `LockHandle` is the only way out of the crate, and `lock_surface` ignores an id that is already a surface (lock ids come from the loop's own counter).
* `LockRefusal::exit_status()` follows the process's lock phase: `AlreadyRequested` with a state that may hold a lock is 70, not 64 (a refusal that arrives while this process holds or awaits the lock must not read as "do not restart"). Hosts leave through `lock_exit_now(code)` (which applies the lock's own rule first), never `std::process::exit`.
* `LayerSurfaceInfo.lock` tells a host `on_created` that the surface is a lock surface: it may create its swapchain there, and must not present or reconfigure one before the loop's own reconfigure and ack.
* The "no present in flight" wait stays in the `LockHooks::on_resize` contract: the GPU wrapper that could do it belongs to `engine-py` (PR 2b), which should do the `device.poll(wait)` itself and drop the contract.
* `tools/check_session_lock_unlock.py` pins the crate-level chain: one `.send_unlock(` in `unlock_and_sync`, `Command::LockUnlock` only in `lock_unlock` and the command match, one `.lock_unlock(` in `LockHandle::unlock`, and the three destroy guards of `layer.rs` (`State::destroy`, `destroy_lock`, the final surface loop). The new checks were mutation-tested.

## The Python API (PR 2b)

Code: `crates/engine-py/src/lock_api.rs` (`LockWindow`, `SessionLock`, the errors, `supports`, the exit helpers), `app_lock.rs` (the hooks `App.run` gives the loop) and the `lock_session` method of `App`. The guide has the user's view.

* **One unlock path.** `SessionLock.unlock` is the only caller of `LockHandle::unlock` in `engine-py`, from the loop thread (any other thread gets `WrongThread`, mapped to `LockStateError`, nothing sent). The call blocks with the GIL released. Nothing else in the bindings can reach it: no `Drop`, `__del__`, finalizer, error path or `stop()`; `tools/check_session_lock_unlock.py` pins the one call, the places that may end the process (`lock_exit`, and `lock_at_exit`, below) and the one `atexit` registration.
* **Refusals before anything is sent** (all on the thread that owns the app, in Rust): not Wayland or no lock manager is `UnsupportedPlatform`, no `wp_viewporter` or any window in the app is `LockError`; `engine_platform::lock_available` asks on a connection of its own, so nothing reaches the lock protocol. `add_window` refuses while the lock is pending or held, and always refuses a `LockWindow`. The loop repeats the window check (`LockRefusal::WindowsOpen`) when it sends the request.
* **Per output.** `LockHooks.on_output` calls the factory on the loop thread with the `Output`; a factory that raises, returns something other than a `LockWindow`, or returns a window it returned before leaves the output blank. The window is a `LayerState` with `lock` set, so frames, input, input method and the accessibility tree take the layer path; layer settings are refused, `PopupWindow` refuses it as a parent, and the clipboard shortcuts, `read_clipboard`/`write_clipboard` and drag-out are refused on it (file drops never reach a lock surface: the loop opens no drop host for one).
* **The present contract.** `LockHooks.on_resize` is `GpuState::reconfigure_idle`: it waits for the device to be idle (`device.poll`, no present in flight), then reconfigures the swapchain, and the loop acks right after. It does not engage resize pacing. A frame is drawn only while the lock is pending or held (`lock_state`), checked in the frame callback right before the swapchain image is acquired: an unlock that a handler of the same frame sent stops that frame's present.
* **When the loop ends.** `finished` (refused after the retries, or ended) ends the loop by `stop`, once the handler ran; a confirmed or unconfirmed unlock ends it too. The loop's own exit rule then gives the status: `_exit(0)` after a confirmed unlock, `_exit(70)` while a lock may be held. A lock keeps the loop alive (`keep_alive`) so a loop with no window does not end before the request goes out.
* **Interpreter shutdown.** `lock_session` registers `lock_at_exit` with `atexit`: if Python finalizes while a lock may be held it leaves through `lock_exit_now` (70) instead of a normal exit, and sends nothing.
* **Recovery.** `recover=True` retries a `Refused` state after 0.2 s, doubling, 5 s in all (`recovery_schedule`, a pure function with unit tests); a retry is a new `lock_session` event for the loop from a short-lived timer thread.
* **Not covered anywhere yet:** a screen reader on a lock surface (the secret input and the authentication helper are PR 3a and 3b, below).

## The secret input (PR 3a) and what PR 3b had to do

PR 3a adds the engine's `secret_input` and the lock surface's key path (see the guide, "The password field"). One
property depends on the locker, not the engine: when a submit fails, the engine closes its copy of the sink and the
reader sees EOF only if no other copy of that end is open. The locker of PR 3b passes the peer end only to the
helper and closes its own copies (`lockauth.Attempt`). The carrier of a typed character is copied by moves (layer thread, event queue,
hook); the design does not claim otherwise.

## The authentication helper and the locker's side (PR 3b)

Code: `crates/lock-auth` (the helper `tess-lock-auth`: `frame`, `pam`, `attempt`, `libpam`, `sys`), `python/tess_re/lockauth.py`, `examples/tess_lock.py`, `packaging/tess-lock/`, `tools/lock_takeover.py`. The guide ("Authenticating the user") has the user's view and the threat table; this page records the decisions the independent design review of PR 3 changed.

* **No `no_new_privs`, anywhere.** It is inherited and cannot be cleared; with it the setuid `unix_chkpwd` PAM runs for `pam_unix` gets no privilege, cannot read the shadow file, and the right password fails: with the development timer gone, the owner could never unlock. The template's `harden()` keeps `PR_SET_DUMPABLE=0` and `RLIMIT_CORE=0`; the helper sets both again (exec resets dumpable); `--selftest` fails when `/proc/self/status` says `NoNewPrivs: 1`, and the locker runs the self-test after `harden()` so it sees what a real attempt sees.
* **Descriptors are placed, not inherited by number.** `Popen(pass_fds=...)` keeps the numbers a descriptor happens to have, so the helper could read the locker's epoll fd or write its byte into the Wayland socket. The locker uses `posix_spawn` with `DUP2` file actions (the socketpair end to 3, the pipe's write end to 4, `/dev/null` on 0-2) from copies numbered 10 or more, so a source can never be 3 or 4. The helper checks that 3 is a socket and 4 a pipe, opens `/dev/null` above 4 before `close_range(5..)`, sets close-on-exec on 3 and 4 (so `unix_chkpwd` and `pam_exec` children cannot hold the result pipe's write end) and the locker closes its copies of the helper's ends right after the spawn.
* **The helper path is trusted, not configured.** One absolute constant, spawned by that path with an empty environment; the install check requires the helper, the PAM file and every directory above them to be root-owned and not group or other writable. There is no `helper=` argument and no environment override in shipped code (a test locker assigns the module constant in its own process); a script rule fails CI when shipped code assigns it.
* **The self-test is honest.** `pam_start` reads no configuration; a missing service silently falls back to `other`. The self-test therefore runs `pam_acct_mgmt` for the current user (which parses the stack and loads every module, and predicts an expired or locked account) and never `pam_authenticate`, so it counts no failure. It is named "configuration present and loadable", not "authentication works".
* **The conversation does not create lockouts.** Info and error messages are discarded (aging warnings arrive on success), only prompts the helper cannot answer fail. `pam_acct_mgmt` returning `PAM_NEW_AUTHTOK_REQD` counts as success. The shipped stack is self-contained with its own `pam_faillock` directory, so the lock screen's failures cannot lock the owner out of a TTY login and no system module can make an unlock impossible.
* **Attempt lifecycle.** armed (helper blocked on its socket, no timer) -> submitted (an engine event, the length only) -> 20 s -> one outcome, single shot, one attempt at a time. A worker thread waits on a pidfd and the pipe; the loop thread never blocks and is the only thread that unlocks. The engine ignores Enter with nothing typed or no sink and wipes; a send that cannot complete at once fails the attempt and the engine closes its end, so the helper sees EOF.
* **Real libpam in CI without root.** The `confdir-tests` Cargo feature adds `pam_start_confdir` to a test-only module: with a temporary directory holding a stack of stock modules (`pam_exec expose_authtok` as the checker, `pam_deny`, `pam_permit`, `pam_echo`, `pam_debug`) the tests assert exit status and byte for the right password, a wrong one, an info message, a second prompt, an account that needs a new password and an expired one. The installed binary never has the feature (`cargo build --release -p lock-auth`); `tools/check_lock_auth.py` fails if `pam_start_confdir` leaves its module, if the feature is a default, or if CI or the installer builds with it.
* **Dead keys and compose sequences.** The layer thread's keymap has an `xkb_compose_state` (from `xkbcommon-dl`, already a dependency) for the secret carrier only: a dead key types nothing, the key that completes a sequence types its character, a key that breaks one is swallowed, a repeat tick mid-sequence is ignored, and focus changes reset it. A unit test drives it through a hand-written keymap and a compose file (`XCOMPOSEFILE`).
* **Ordinary windows.** A `secret_input` in an ordinary window takes the platform's text (`winit` builds a `String` per typed character, which the loop moves into the carrier and wipes): the one way `--verify` can take a real keyboard. It is documented as weaker than a lock surface and is not what a locker uses.
* **Recovery is a tool, not prose.** `tools/lock_takeover.py` takes an abandoned lock over with the public API and unlocks it (a live sway scenario kills a locker with SIGKILL, runs it and sees the desktop back).

