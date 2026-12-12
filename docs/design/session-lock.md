# Session lock: the protocol layer

A tre app that is a *locker* (a dedicated process that draws a lock screen) needs `ext_session_lock_v1`. This page is the contract of the first change of that work: the protocol layer only. There is no Python API, no window and no thread that connects to a compositor yet; those come in later changes, each with its own security review.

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
* `tools/check_session_lock_unlock.py` (CI quick checks) reads whole files with comments removed. It fails if `unlock_and_destroy` (or the `UnlockAndDestroy` request variant) appears outside its one function, if a `destroy` call (method or path form, however rustfmt wraps it) on anything but a lock surface or `wl_surface` appears outside the one function that destroys the lock object, if a `Drop` impl appears in the lock files, if a permission token is made (as `(())` or a braced literal) in a second place, if `session_lock_state.rs` has any `#[cfg(test)]` but the explicit mount of its tests (or `session_lock.rs` has one), or if another file names the lock objects.
