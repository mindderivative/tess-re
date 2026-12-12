//! New: the Wayland side of a session lock (`ext_session_lock_v1`): [`LockSink`] over the real
//! objects, and the dispatch handler for their events. The rules (what may be sent, when) are
//! in `session_lock_state.rs`; this file only sends what the machine, through a token, asks for.
//!
//! Nothing here is started yet: no thread connects to a compositor and no app can reach it (the
//! surfaces and the app API are later changes), so the module is compiled and unit-tested
//! through the fake sink only.
//!
//! **Raw bindings, no toolkit wrapper.** `smithay-client-toolkit`'s `session_lock` destroys the
//! lock object when it is dropped, which after `locked` is the protocol error `invalid_destroy`
//! (the compositor kills the connection and stays locked); its `unlock` is a silent no-op until
//! `locked`. So the objects are bound here from `wayland-protocols`, and **no type in this file
//! has a `Drop` that sends anything** (wayland-client proxies send nothing when dropped; a
//! dropped sink or a dead process is a dead locker, and the session stays locked).
//!
//! The lock object is ended in exactly two places: [`WaylandLockSink::send_unlock`]
//! (`unlock_and_destroy`, reachable only with a `SendUnlock` token) and
//! [`WaylandLockSink::send_destroy`] (`destroy`, only with a `SendDestroy` token, which exists
//! only after `finished` came before `locked`). `tools/check_session_lock_unlock.py` checks both.
//! Lock surfaces and their `wl_surface`s are destroyed in [`WaylandLockSink::destroy_surface`],
//! which is legal in every state.
//!
//! **No commit.** This file never calls `wl_surface.commit`: the lock role has no bufferless
//! commit anywhere (`null_buffer` and `commit_before_first_ack` are protocol errors).
//!
//! **Sealed events.** The rules are the private child module `state`; what it makes
//! `pub(super)` (the [`WireEvent`] constructors, the machine's `generation`) is visible here
//! and nowhere else in the crate. The dispatch handler below is the only code that makes a
//! [`WireEvent`], from the generation its lock object was created with.
//!
//! **PR 2 wiring.** The lock thread runs its body inside `guard_lock_thread(&mirror,
//! &ProcessExit, body)`; on an abandonment the process ends in [`ProcessExit::exit_now`], which
//! never returns. After `SessionLock::unlock` the thread runs `wl_display.sync` on its own queue
//! and reports the result to `SessionLock::confirm_unlock`.
#![allow(dead_code)] // started by the next change; until then only the tests reach it

use std::collections::{BTreeMap, VecDeque};
use std::os::fd::AsRawFd;

use smithay_client_toolkit::reexports::client::backend::WaylandError;
use smithay_client_toolkit::reexports::client::protocol::wl_compositor::WlCompositor;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::reexports::client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::{self, ExtSessionLockManagerV1},
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};

#[path = "session_lock_state.rs"]
mod state;

use state::{
    Configure, ConfigureRecorder, LockGeneration, LockSink, SendDestroy, SendUnlock, SinkError,
    SurfaceHandle, WireEvent,
};
#[allow(unused_imports)] // the driver of the next change uses these
pub(crate) use state::{
    Exit, GuardOutcome, Handled, LockState, OutputName, PhaseMirror, SessionLock, UnlockError,
    UnlockSent, guard_lock_thread,
};

/// How often a flush that would block is tried again, and how long each wait for the socket is.
const FLUSH_TRIES: u32 = 50;
const FLUSH_WAIT_MS: libc::c_int = 20;

/// A lock surface and the `wl_surface` it gives a role to.
struct WaylandLockSurface {
    lock_surface: ExtSessionLockSurfaceV1,
    wl_surface: WlSurface,
}

/// [`LockSink`] over the real objects. `D` is the dispatching state (the lock thread's).
pub(crate) struct WaylandLockSink<D: 'static> {
    conn: Connection,
    qh: QueueHandle<D>,
    manager: ExtSessionLockManagerV1,
    compositor: WlCompositor,
    lock: Option<ExtSessionLockV1>,
    /// One proxy per registry global name, filled by the registry owner.
    outputs: BTreeMap<OutputName, WlOutput>,
    surfaces: BTreeMap<SurfaceHandle, WaylandLockSurface>,
    next_handle: u64,
}

impl<D> WaylandLockSink<D>
where
    D: Dispatch<ExtSessionLockV1, LockGeneration>
        + Dispatch<ExtSessionLockSurfaceV1, ConfigureRecorder>
        + Dispatch<WlSurface, ()>
        + 'static,
{
    pub(crate) fn new(
        conn: Connection,
        qh: QueueHandle<D>,
        manager: ExtSessionLockManagerV1,
        compositor: WlCompositor,
    ) -> Self {
        Self {
            conn,
            qh,
            manager,
            compositor,
            lock: None,
            outputs: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            next_handle: 0,
        }
    }

    /// Flushes the connection. A full socket (`WouldBlock`) is not a failure: the request is
    /// queued, so wait for the socket to drain and flush again, a bounded number of times; a
    /// real error, or a socket that stays full, is `Disconnected` (the caller then fails
    /// closed: an unlock stays unconfirmed).
    fn flush(&self) -> Result<(), SinkError> {
        for _ in 0..FLUSH_TRIES {
            match self.conn.flush() {
                Ok(()) => return Ok(()),
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let backend = self.conn.backend();
                    let mut poll = libc::pollfd {
                        fd: backend.poll_fd().as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: one valid pollfd, live for the call; the result is not needed (the
                    // next flush says whether the socket drained).
                    let _ = unsafe { libc::poll(&mut poll, 1, FLUSH_WAIT_MS) };
                }
                Err(_) => return Err(SinkError::Disconnected),
            }
        }
        Err(SinkError::Disconnected)
    }
}

impl<D> LockSink for WaylandLockSink<D>
where
    D: Dispatch<ExtSessionLockV1, LockGeneration>
        + Dispatch<ExtSessionLockSurfaceV1, ConfigureRecorder>
        + Dispatch<WlSurface, ()>
        + 'static,
{
    type Output = WlOutput;

    fn send_lock(&mut self, generation: LockGeneration) -> Result<(), SinkError> {
        if self.lock.is_some() {
            return Err(SinkError::AlreadyLocking);
        }
        self.lock = Some(self.manager.lock(&self.qh, generation));
        self.flush()
    }

    fn send_destroy(&mut self, _: SendDestroy) -> Result<(), SinkError> {
        let lock = self.lock.take().ok_or(SinkError::NoLockObject)?;
        lock.destroy();
        self.flush()
    }

    fn send_unlock(&mut self, _: SendUnlock) -> Result<(), SinkError> {
        let lock = self.lock.take().ok_or(SinkError::NoLockObject)?;
        lock.unlock_and_destroy();
        self.flush()
    }

    fn register_output(&mut self, name: OutputName, output: WlOutput) -> bool {
        if self.outputs.contains_key(&name) {
            return false;
        }
        self.outputs.insert(name, output);
        true
    }

    fn forget_output(&mut self, name: OutputName) {
        self.outputs.remove(&name);
    }

    fn create_surface(
        &mut self,
        output: OutputName,
        recorder: ConfigureRecorder,
    ) -> Result<SurfaceHandle, SinkError> {
        // Checked now, at the moment of sending, not when the global was announced.
        let wl_output = self.outputs.get(&output).ok_or(SinkError::OutputGone)?;
        let lock = self.lock.as_ref().ok_or(SinkError::NoLockObject)?;
        // Fresh: no role, no buffer, nothing between creating it and giving it the role.
        let wl_surface = self.compositor.create_surface(&self.qh, ());
        let lock_surface = lock.get_lock_surface(&wl_surface, wl_output, &self.qh, recorder);
        let handle = SurfaceHandle(self.next_handle);
        self.next_handle += 1;
        self.surfaces.insert(
            handle,
            WaylandLockSurface {
                lock_surface,
                wl_surface,
            },
        );
        if let Err(error) = self.flush() {
            // No surface may stay behind that the machine does not know: it would make a later
            // surface for the same output `duplicate_output`. Destroying is legal at any time.
            if let Some(surface) = self.surfaces.remove(&handle) {
                surface.lock_surface.destroy();
                surface.wl_surface.destroy();
            }
            return Err(error);
        }
        Ok(handle)
    }

    fn ack_configure(&mut self, surface: SurfaceHandle, serial: u32) -> Result<(), SinkError> {
        let surface = self.surfaces.get(&surface).ok_or(SinkError::NoLockObject)?;
        surface.lock_surface.ack_configure(serial);
        self.flush()
    }

    fn destroy_surface(&mut self, surface: SurfaceHandle) {
        if let Some(surface) = self.surfaces.remove(&surface) {
            // The role object first, then its surface.
            surface.lock_surface.destroy();
            surface.wl_surface.destroy();
            let _ = self.flush();
        }
    }
}

/// The dispatch state: lock events queue here as sealed [`WireEvent`]s (the lock thread feeds
/// them to the machine after each dispatch), and each surface's `configure` goes straight to
/// its [`ConfigureRecorder`] (the user data), which only records: it cannot ack.
#[derive(Default)]
pub(crate) struct LockProtocolHandler {
    pub(crate) events: VecDeque<WireEvent>,
}

impl Dispatch<ExtSessionLockManagerV1, ()> for LockProtocolHandler {
    fn event(
        _: &mut Self,
        _: &ExtSessionLockManagerV1,
        _: ext_session_lock_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

impl Dispatch<ExtSessionLockV1, LockGeneration> for LockProtocolHandler {
    fn event(
        state: &mut Self,
        _: &ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        generation: &LockGeneration,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => {
                state.events.push_back(WireEvent::locked(*generation));
            }
            ext_session_lock_v1::Event::Finished => {
                state.events.push_back(WireEvent::finished(*generation));
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, ConfigureRecorder> for LockProtocolHandler {
    fn event(
        _: &mut Self,
        _: &ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        recorder: &ConfigureRecorder,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Recorded only. The single owner of the machine acks the newest one, once.
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            recorder.record(Configure {
                serial,
                width,
                height,
            });
        }
    }
}

impl Dispatch<WlSurface, ()> for LockProtocolHandler {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: <WlSurface as smithay_client_toolkit::reexports::client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Enter/leave and scale hints are not used on a lock surface.
    }
}

/// The real [`Exit`]: ends the process at once with `_exit`, so no destructor, atexit handler or
/// interpreter teardown runs and no request is sent.
pub(crate) struct ProcessExit;

impl ProcessExit {
    /// Ends the process now, without running anything. For code that must not continue.
    pub(crate) fn exit_now(code: i32) -> ! {
        // SAFETY: `_exit` has no preconditions; it ends the process without running anything.
        unsafe { libc::_exit(code) }
    }

    /// [`Self::exit_now`] with the abandonment status.
    pub(crate) fn abandon_now() -> ! {
        Self::exit_now(state::EXIT_ABANDONED)
    }
}

impl Exit for ProcessExit {
    /// Never returns (the signature is the trait's, which tests implement by recording).
    fn exit(&self, code: i32) {
        Self::exit_now(code)
    }
}
