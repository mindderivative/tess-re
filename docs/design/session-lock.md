# Session lock: the protocol layer and the lock surfaces

A tre app that is a *locker* (a dedicated process that draws a lock screen) needs `ext_session_lock_v1`. This page is the contract of the first two changes of that work: the protocol layer (PR 1) and, in `engine-platform` only, the lock thread driver, the lock surfaces and the exit rules (PR 2a, the sections from "Lock surfaces" on). There is no Python API yet (PR 2b); a Rust example, `crates/engine-platform/examples/session_lock_probe.rs`, is the first locker. Each change has its own security review.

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
