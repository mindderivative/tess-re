//! New: the Wayland side of a session lock (`ext_session_lock_v1`): [`LockSink`] over the real
//! objects, the dispatch handlers for their events, and [`LockDriver`], the one value the layer
//! thread owns. The rules (what may be sent, when) are in `session_lock_state.rs`; this file
//! only sends what the machine, through a token, asks for.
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
//!
//! **Who owns what.** The layer thread owns the [`LockDriver`] (the machine and the sink) and
//! the Wayland queue; nothing else touches either. The loop thread is the sole committer of
//! every lock surface (its wgpu swapchain presents through the Vulkan WSI) and asks the layer
//! thread, through commands with a reply, for the two things only the machine may do: ack the
//! newest configure ([`LockDriver::ack_if`], which also sets the viewport destination) and
//! unlock. `LockSurfaceData`'s recorder only records a `configure`; the dispatch handler
//! cannot ack.
//!
//! **No commit.** This file never calls `wl_surface.commit`: the lock role has no bufferless
//! commit anywhere (`null_buffer` and `commit_before_first_ack` are protocol errors). The
//! sink's viewport and fractional-scale objects change double-buffered state only; the next
//! commit is the swapchain's present, with a buffer.
//!
//! **Teardown.** [`WaylandLockSink::destroy_surface`] destroys the viewport, the fractional
//! scale object and the lock surface, and *retires* the `wl_surface`: it is destroyed only by
//! [`WaylandLockSink::release_retired`], which the layer thread calls when the loop thread has
//! dropped its wgpu surface (the loop's `destroy` of that surface). A lock surface is never
//! destroyed by a layer-surface path, and nothing here destroys on drop or at thread end.
//!
//! **Sealed events.** The rules are the private child module `state`; what it makes
//! `pub(super)` (the [`WireEvent`] constructors, the machine's `generation`) is visible here
//! and nowhere else in the crate. The dispatch handler below is the only code that makes a
//! [`WireEvent`], from the generation its lock object was created with.
//!
//! **The process's lock phase.** One lock per process: [`process_phase`] is the mirror the
//! machine writes and the exit guards read from any thread. The lock thread's body runs inside
//! `guard_lock_thread`, and the loop thread's exit in `exit_if_lock_held`: both end the
//! process with [`ProcessExit::exit_now`] (status 70 while a lock may be held, sticky 0 after a
//! confirmed unlock) and run no destructor.
#![allow(dead_code)] // some accessors are only used by the example and by a later change

use std::collections::{BTreeMap, VecDeque};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::thread::ThreadId;

use smithay_client_toolkit::compositor::SurfaceData;
use smithay_client_toolkit::reexports::client::backend::WaylandError;
use smithay_client_toolkit::reexports::client::globals::{
    GlobalList, GlobalListContents, registry_queue_init,
};
use smithay_client_toolkit::reexports::client::protocol::wl_compositor::WlCompositor;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::reexports::client::{Connection, Dispatch, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::WpFractionalScaleV1,
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};

#[path = "session_lock_state.rs"]
mod state;

pub use state::{
    AckIf, LockState, OutputName, Prepared, SurfaceHandle, UnlockError, exit_status, forced_exit,
    prepare_lock_frame,
};
use state::{
    Configure, ConfigureRecorder, LockSink, Recorded, RetiredSurfaces, SendDestroy, SendUnlock,
    SinkError, WireEvent,
};
#[allow(unused_imports)] // the thread driver and the tests use these
pub(crate) use state::{
    EXIT_ABANDONED, Exit, GuardOutcome, Handled, LockGeneration, PhaseMirror, SessionLock,
    UnlockSent, guard_lock_thread,
};

/// The protocol types the dispatch macro names (so no other file has to).
pub(crate) mod wire {
    pub(crate) use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1;
    pub(crate) use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewport;
    pub(crate) use wayland_protocols::ext::session_lock::v1::client::{
        ext_session_lock_manager_v1, ext_session_lock_surface_v1, ext_session_lock_v1,
    };
}

/// The global the layer thread binds, under a name the other files can use.
pub(crate) type LockManager = ExtSessionLockManagerV1;

/// How often a flush that would block is tried again, and how long each wait for the socket is.
const FLUSH_TRIES: u32 = 50;
const FLUSH_WAIT_MS: libc::c_int = 20;

/// What a lock surface's events are dispatched with: the recorder that only records, and the
/// output the surface belongs to.
pub(crate) struct LockSurfaceData {
    recorder: ConfigureRecorder,
    name: OutputName,
}

/// What a lock surface's viewport and fractional-scale objects are dispatched with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LockScaleData(pub(crate) OutputName);

/// Everything the dispatching state must implement for the sink; the layer thread's `State`
/// does, through [`delegate_lock_dispatch`] and the compositor delegate.
pub(crate) trait LockDispatch:
    Dispatch<ExtSessionLockV1, LockGeneration>
    + Dispatch<ExtSessionLockSurfaceV1, LockSurfaceData>
    + Dispatch<WlSurface, SurfaceData>
    + Dispatch<WpViewport, LockScaleData>
    + Dispatch<WpFractionalScaleV1, LockScaleData>
    + 'static
{
}

impl<D> LockDispatch for D where
    D: Dispatch<ExtSessionLockV1, LockGeneration>
        + Dispatch<ExtSessionLockSurfaceV1, LockSurfaceData>
        + Dispatch<WlSurface, SurfaceData>
        + Dispatch<WpViewport, LockScaleData>
        + Dispatch<WpFractionalScaleV1, LockScaleData>
        + 'static
{
}

/// A lock surface, the `wl_surface` it gives a role to, and the objects on that surface.
struct WaylandLockSurface {
    output: OutputName,
    lock_surface: ExtSessionLockSurfaceV1,
    wl_surface: WlSurface,
    /// Required: without it a buffer cannot be made to match the acked size at a fractional
    /// scale.
    viewport: WpViewport,
    fractional: Option<WpFractionalScaleV1>,
}

/// What the sink holds for a retired surface: its `wl_surface` always, and the lock surface and
/// the objects on it too when the lock object was still alive at the retirement (an output went
/// away mid-lock: they are destroyed with the release, after the loop dropped its wgpu surface,
/// so a present is never made on a surface whose role object is gone).
struct RetiredObjects {
    wl_surface: WlSurface,
    deferred: Option<DeferredObjects>,
}

struct DeferredObjects {
    lock_surface: ExtSessionLockSurfaceV1,
    viewport: WpViewport,
    fractional: Option<WpFractionalScaleV1>,
}

/// [`LockSink`] over the real objects. `D` is the dispatching state (the lock thread's).
pub(crate) struct WaylandLockSink<D: 'static> {
    conn: Connection,
    qh: QueueHandle<D>,
    manager: ExtSessionLockManagerV1,
    compositor: WlCompositor,
    viewporter: WpViewporter,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    lock: Option<ExtSessionLockV1>,
    /// One proxy per registry global name, filled by the registry owner.
    outputs: BTreeMap<OutputName, WlOutput>,
    surfaces: BTreeMap<SurfaceHandle, WaylandLockSurface>,
    /// Surfaces the machine let go of, until the loop thread drops its wgpu surface (see the
    /// module doc).
    retired: RetiredSurfaces<RetiredObjects>,
    /// The next surface handle. It starts at `generation << 32` when `lock` is sent, so a stale
    /// handle of an earlier lock never names a surface of this one.
    next_handle: u64,
}

impl<D: LockDispatch> WaylandLockSink<D> {
    pub(crate) fn new(
        conn: Connection,
        qh: QueueHandle<D>,
        manager: ExtSessionLockManagerV1,
        compositor: WlCompositor,
        viewporter: WpViewporter,
        fractional_manager: Option<WpFractionalScaleManagerV1>,
    ) -> Self {
        Self {
            conn,
            qh,
            manager,
            compositor,
            viewporter,
            fractional_manager,
            lock: None,
            outputs: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            retired: RetiredSurfaces::default(),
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

    /// The surface's `wl_surface` (live, with its role), for the layer thread's bookkeeping.
    pub(crate) fn wl_surface(&self, handle: SurfaceHandle) -> Option<&WlSurface> {
        self.surfaces
            .get(&handle)
            .map(|surface| &surface.wl_surface)
    }

    /// Sets the viewport destination (the acked logical size). Double buffered: it applies with
    /// the next commit, which is the swapchain's present, never a commit of this code.
    pub(crate) fn set_destination(
        &self,
        handle: SurfaceHandle,
        width: u32,
        height: u32,
    ) -> Result<(), SinkError> {
        let surface = self.surfaces.get(&handle).ok_or(SinkError::NoLockObject)?;
        surface.viewport.set_destination(
            width.min(i32::MAX as u32) as i32,
            height.min(i32::MAX as u32) as i32,
        );
        self.flush()
    }

    /// Destroys what is left of a surface retired by [`LockSink::destroy_surface`], once the
    /// loop thread has dropped its wgpu surface: the lock surface and the objects on it if they
    /// were kept alive (the lock surface first), then the `wl_surface`. `false`: nothing was
    /// retired under the handle.
    pub(crate) fn release_retired(&mut self, handle: SurfaceHandle) -> bool {
        let Some(retired) = self.retired.release(handle) else {
            return false;
        };
        if let Some(deferred) = retired.deferred {
            deferred.lock_surface.destroy();
            deferred.viewport.destroy();
            if let Some(fractional) = deferred.fractional {
                fractional.destroy();
            }
        }
        retired.wl_surface.destroy();
        let _ = self.flush();
        true
    }

    /// Whether the handle's surface is retired and waits for [`Self::release_retired`].
    pub(crate) fn is_retired(&self, handle: SurfaceHandle) -> bool {
        self.retired.contains(handle)
    }
}

impl<D: LockDispatch> LockSink for WaylandLockSink<D> {
    type Output = WlOutput;

    fn send_lock(&mut self, generation: LockGeneration) -> Result<(), SinkError> {
        if self.lock.is_some() {
            return Err(SinkError::AlreadyLocking);
        }
        self.next_handle = generation.raw() << 32;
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
        if self.retired.blocks(output) {
            // A lock surface of this output is still alive on the wire (it waits for the loop
            // thread): a second one would be `duplicate_output`. The output stays blank.
            return Err(SinkError::OutputGone);
        }
        let wl_output = self.outputs.get(&output).ok_or(SinkError::OutputGone)?;
        let lock = self.lock.as_ref().ok_or(SinkError::NoLockObject)?;
        // Fresh: no role, no buffer, nothing between creating it and giving it the role (the
        // viewport and the scale object are made after, and are not requests of the surface).
        let wl_surface = self
            .compositor
            .create_surface(&self.qh, SurfaceData::new(None, 1));
        let lock_surface = lock.get_lock_surface(
            &wl_surface,
            wl_output,
            &self.qh,
            LockSurfaceData {
                recorder,
                name: output,
            },
        );
        let viewport = self
            .viewporter
            .get_viewport(&wl_surface, &self.qh, LockScaleData(output));
        let fractional = self.fractional_manager.as_ref().map(|manager| {
            manager.get_fractional_scale(&wl_surface, &self.qh, LockScaleData(output))
        });
        let handle = SurfaceHandle(self.next_handle);
        self.next_handle += 1;
        self.surfaces.insert(
            handle,
            WaylandLockSurface {
                output,
                lock_surface,
                wl_surface,
                viewport,
                fractional,
            },
        );
        if let Err(error) = self.flush() {
            // No surface may stay behind that the machine does not know: it would make a later
            // surface for the same output `duplicate_output`. Destroying is legal at any time.
            if let Some(surface) = self.surfaces.remove(&handle) {
                surface.lock_surface.destroy();
                surface.viewport.destroy();
                if let Some(fractional) = surface.fractional {
                    fractional.destroy();
                }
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
        let Some(objects) = self.surfaces.remove(&surface) else {
            return;
        };
        let output = objects.output;
        if self.lock.is_some() {
            // The lock object is alive (an output went away mid-lock): nothing of the surface
            // is destroyed yet. The loop thread may still be presenting on it until it has
            // heard the surface is closed and dropped its wgpu surface; destroying the role
            // object or the viewport under it could fail a commit. Everything goes with the
            // release.
            self.retired.retire(
                surface,
                output,
                true,
                RetiredObjects {
                    wl_surface: objects.wl_surface,
                    deferred: Some(DeferredObjects {
                        lock_surface: objects.lock_surface,
                        viewport: objects.viewport,
                        fractional: objects.fractional,
                    }),
                },
            );
        } else {
            // The lock object is gone (unlock or refusal): the role object first, then the
            // objects on the surface. The `wl_surface` itself is retired, not destroyed: the
            // loop thread's wgpu surface is still made from it.
            objects.lock_surface.destroy();
            objects.viewport.destroy();
            if let Some(fractional) = objects.fractional {
                fractional.destroy();
            }
            self.retired.retire(
                surface,
                output,
                false,
                RetiredObjects {
                    wl_surface: objects.wl_surface,
                    deferred: None,
                },
            );
            let _ = self.flush();
        }
    }
}

/// The dispatch state: lock events queue here as sealed [`WireEvent`]s (the lock thread feeds
/// them to the machine after each dispatch), and each surface's `configure` goes straight to
/// its [`ConfigureRecorder`] (in the user data), which only records: it cannot ack.
#[derive(Default)]
pub(crate) struct LockProtocolHandler {
    events: VecDeque<WireEvent>,
    /// Outputs whose surface got a configure that was recorded as the newest, in order.
    configured: Vec<OutputName>,
}

impl LockProtocolHandler {
    /// An event of the lock object that was made with `generation`.
    pub(crate) fn on_lock_event(
        &mut self,
        generation: LockGeneration,
        event: ext_session_lock_v1::Event,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => {
                self.events.push_back(WireEvent::locked(generation));
            }
            ext_session_lock_v1::Event::Finished => {
                self.events.push_back(WireEvent::finished(generation));
            }
            _ => {}
        }
    }

    /// An event of a lock surface: a `configure` is recorded, never acked here.
    pub(crate) fn on_surface_event(
        &mut self,
        data: &LockSurfaceData,
        event: ext_session_lock_surface_v1::Event,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            let recorded = data.recorder.record(Configure {
                serial,
                width,
                height,
            });
            if recorded == Recorded::Newest {
                self.configured.push(data.name);
            }
        }
    }

    /// Drops what is queued (the lock is not being driven).
    pub(crate) fn clear(&mut self) {
        self.events.clear();
        self.configured.clear();
    }
}

/// What [`LockDriver::pump`] found after a dispatch.
#[derive(Debug, Default)]
pub(crate) struct Pumped {
    /// The lock's states after each event that changed it, in order.
    pub(crate) states: Vec<LockState>,
    /// The outputs that have a newer unacked configure.
    pub(crate) configured: Vec<OutputName>,
}

/// Why the compositor was not asked for a lock, or was asked and the lock may not be held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockRefusal {
    /// Not a Wayland session, or the connection to the compositor could not be used.
    NotWayland(String),
    /// The compositor has no `ext_session_lock_manager_v1` (KWin has none).
    NoLockManager,
    /// The compositor has no `wp_viewporter`: a buffer could not be made to match the acked
    /// size at every scale. Reported, never a fallback.
    NoViewporter,
    /// A lock was requested already, and is not over (or ended with `Ended`, `Unlocked`).
    AlreadyRequested(LockState),
    /// Ordinary windows, layer surfaces or popups are open or queued: a locker process draws
    /// lock surfaces only.
    WindowsOpen,
    /// The `lock` request could not be sent. The compositor may have it: the state is still
    /// pending, and the process leaves with status 70.
    SendFailed,
}

impl LockRefusal {
    /// The status a locker leaves with: 64 for a precondition that failed with no lock held, 70
    /// whenever a lock may be held (a refusal that arrives while this process holds or awaits
    /// the lock, `AlreadyRequested(Locked)` say, must not read as "do not restart"), and the
    /// sticky 0 after a confirmed unlock. The process's lock phase decides, then the variant.
    pub fn exit_status(&self) -> i32 {
        let by_variant = match self {
            Self::SendFailed => state::EXIT_ABANDONED,
            Self::AlreadyRequested(state) if state.may_hold_lock() => state::EXIT_ABANDONED,
            _ => state::EXIT_REFUSED,
        };
        forced_exit(process_phase().get(), unlock_was_unconfirmed()).unwrap_or(by_variant)
    }
}

impl std::fmt::Display for LockRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotWayland(why) => write!(f, "no Wayland compositor to lock: {why}"),
            Self::NoLockManager => f.write_str(
                "this compositor has no ext_session_lock_v1 (KWin has none; sway, niri, Hyprland and river do)",
            ),
            Self::NoViewporter => f.write_str("this compositor has no wp_viewporter, which a lock surface needs"),
            Self::AlreadyRequested(state) => write!(f, "a session lock was requested already ({state:?})"),
            Self::WindowsOpen => f.write_str(
                "ordinary windows, layer surfaces or popups are open: a session lock needs a process that has lock windows only",
            ),
            Self::SendFailed => f.write_str("the lock request could not be sent; the session may be locked"),
        }
    }
}

impl std::error::Error for LockRefusal {}

/// How [`LockDriver`]'s unlock ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockOutcome {
    /// `unlock_and_destroy` was sent and the compositor answered a `wl_display.sync` after it:
    /// the session is unlocked. The process then leaves with status 0 (sticky).
    Confirmed,
    /// The request could not be sent, or the round trip failed or timed out: the session may
    /// still be locked. There is no retry (the lock object is gone on this side) and the
    /// process leaves with status 70.
    Unconfirmed,
    /// Nothing was sent: the lock was not in the `Locked` state (the state it was in).
    NotLocked(LockState),
    /// Nothing was sent: `unlock` was called from a thread that is not the loop thread, the
    /// only committer of a lock surface (a present racing the unlock would be committed on a
    /// surface whose lock surface is gone).
    WrongThread,
}

/// The layer thread's lock: the machine over the real sink.
pub(crate) struct LockDriver<D: LockDispatch> {
    machine: SessionLock<WaylandLockSink<D>>,
}

/// The one lock phase of the process, written by the machine and read by the exit guards.
pub(crate) fn process_phase() -> PhaseMirror {
    static PHASE: LazyLock<PhaseMirror> = LazyLock::new(PhaseMirror::new);
    PHASE.clone()
}

static UNLOCK_REPORTED_UNCONFIRMED: AtomicBool = AtomicBool::new(false);

/// The app was told the unlock is unconfirmed: from here the process leaves with status 70
/// whatever the layer thread learns later.
pub(crate) fn mark_unlock_unconfirmed() {
    UNLOCK_REPORTED_UNCONFIRMED.store(true, Ordering::SeqCst);
}

pub(crate) fn unlock_was_unconfirmed() -> bool {
    UNLOCK_REPORTED_UNCONFIRMED.load(Ordering::SeqCst)
}

/// Whether a lock surface may be drawn on: the lock is pending (the compositor waits for the
/// first frames) or held. After an unlock was sent, or the compositor ended or refused the
/// lock, the lock surfaces are destroyed or dead, and a commit on one has no role object.
pub(crate) fn lock_drawable() -> bool {
    matches!(
        process_phase().get(),
        LockState::Pending | LockState::Locked
    )
}

static LOOP_THREAD: OnceLock<ThreadId> = OnceLock::new();

/// Called by the loop's runner on the thread that runs the loop: the one thread that may ask
/// for an unlock (it is the only committer of a lock surface).
pub(crate) fn register_loop_thread() {
    let _ = LOOP_THREAD.set(std::thread::current().id());
}

/// Whether the calling thread is the loop thread.
pub(crate) fn on_loop_thread() -> bool {
    is_loop_thread(LOOP_THREAD.get().copied(), std::thread::current().id())
}

fn is_loop_thread(registered: Option<ThreadId>, current: ThreadId) -> bool {
    registered == Some(current)
}

/// Whether a lock is pending or held: the loop must not end for lack of windows, and the
/// process must not leave through teardown.
pub(crate) fn lock_may_be_held() -> bool {
    process_phase().get().may_hold_lock()
}

/// The loop thread's exit rule, run first when the loop ends (any reason) and when it unwinds:
/// a lock that may be held ends the process with status 70, a confirmed unlock with 0, both
/// through `_exit` with no destructor and no request. Returns when neither applies.
pub(crate) fn exit_if_lock_held() {
    if let Some(code) = forced_exit(process_phase().get(), unlock_was_unconfirmed()) {
        ProcessExit::exit_now(code);
    }
}

/// How the process's lock ended, as the status a locker exits with: see [`exit_status`].
pub fn lock_exit_status() -> Option<i32> {
    exit_status(process_phase().get(), unlock_was_unconfirmed())
}

/// Ends the process now with `code`, unless the lock decides otherwise first: a lock that may
/// be held gives 70 and a confirmed unlock 0 (see [`forced_exit`]). `_exit`: no destructor, no
/// request. The way for a host to leave after a refusal or at the end, instead of
/// `std::process::exit`, which would skip [`exit_if_lock_held`] and run destructors.
pub fn lock_exit_now(code: i32) -> ! {
    exit_if_lock_held();
    ProcessExit::exit_now(code)
}

/// The process's current lock state.
pub fn lock_state() -> LockState {
    process_phase().get()
}

/// Binds the global, if the compositor has it.
pub(crate) fn bind_lock_manager<D>(globals: &GlobalList, qh: &QueueHandle<D>) -> Option<LockManager>
where
    D: Dispatch<ExtSessionLockManagerV1, ()> + 'static,
{
    globals.bind(qh, 1..=1, ()).ok()
}

impl<D: LockDispatch> LockDriver<D> {
    /// Sends `lock`. Refuses, sending nothing, when a lock is not over yet (or ended in a state
    /// that must not be repeated), and requires the viewporter. The process's phase is
    /// `Pending` before the request goes out.
    pub(crate) fn request(
        conn: Connection,
        qh: QueueHandle<D>,
        manager: Option<LockManager>,
        compositor: WlCompositor,
        viewporter: Option<WpViewporter>,
        fractional_manager: Option<WpFractionalScaleManagerV1>,
    ) -> Result<Self, LockRefusal> {
        let phase = process_phase();
        match phase.get() {
            LockState::NotRequested | LockState::Refused => {}
            other => return Err(LockRefusal::AlreadyRequested(other)),
        }
        let manager = manager.ok_or(LockRefusal::NoLockManager)?;
        let viewporter = viewporter.ok_or(LockRefusal::NoViewporter)?;
        let sink = WaylandLockSink::new(
            conn,
            qh,
            manager,
            compositor,
            viewporter,
            fractional_manager,
        );
        let machine = SessionLock::request(sink, phase).map_err(|_| LockRefusal::SendFailed)?;
        Ok(Self { machine })
    }

    pub(crate) fn state(&self) -> LockState {
        self.machine.state()
    }

    /// Feeds the queued lock events to the machine, and reports the states it went through and
    /// the outputs with a newer configure.
    pub(crate) fn pump(&mut self, proto: &mut LockProtocolHandler) -> Pumped {
        let mut pumped = Pumped::default();
        while let Some(event) = proto.events.pop_front() {
            let before = self.machine.state();
            self.machine.on_wire_event(event);
            let after = self.machine.state();
            if after != before {
                pumped.states.push(after);
            }
        }
        pumped.configured = std::mem::take(&mut proto.configured);
        pumped
    }

    /// An output appeared: gives it a lock surface. The surface's handle and `wl_surface` when
    /// it was made; `None` when the machine ignored it (a duplicate, the lock over) or the
    /// request failed (the output stays blank, which is safe).
    pub(crate) fn add_output(
        &mut self,
        name: OutputName,
        output: WlOutput,
    ) -> Option<(SurfaceHandle, WlSurface)> {
        if self.machine.output_added(name, output) != Handled::Applied {
            return None;
        }
        let handle = self.machine.surface_handle(name)?;
        let wl_surface = self.machine.sink().wl_surface(handle)?.clone();
        Some((handle, wl_surface))
    }

    /// An output went away: its surface is destroyed (legal in any state) and its `wl_surface`
    /// retired. The handle of the surface that was removed.
    pub(crate) fn remove_output(&mut self, name: OutputName) -> Option<SurfaceHandle> {
        let handle = self.machine.surface_handle(name);
        match self.machine.output_removed(name) {
            Handled::Applied => handle,
            Handled::Ignored(_) => None,
        }
    }

    /// The logical size of the newest configure that was not acked.
    pub(crate) fn pending_size(&self, name: OutputName) -> Option<(u32, u32)> {
        self.machine
            .pending_configure(name)
            .map(|configure| (configure.width, configure.height))
    }

    /// Acks the newest configure if it has the size `expect`, and sets the viewport destination
    /// to it: the loop thread calls this after reconfiguring its swapchain for `expect`.
    pub(crate) fn ack_if(&mut self, name: OutputName, expect: (u32, u32)) -> AckIf {
        let result = self.machine.ack_latest_if(name, expect);
        if let AckIf::Acked(configure) = result {
            let destination_set = self.machine.surface_handle(name).is_some_and(|handle| {
                self.machine
                    .sink()
                    .set_destination(handle, configure.width, configure.height)
                    .is_ok()
            });
            if !destination_set {
                return AckIf::Failed;
            }
        }
        result
    }

    /// Sends `unlock_and_destroy` if, and only if, the lock is `Locked`. Follow with a
    /// `wl_display.sync` on this thread's queue and [`Self::confirm_unlock`].
    pub(crate) fn send_unlock(&mut self) -> Result<UnlockSent, UnlockError> {
        self.machine.unlock()
    }

    pub(crate) fn confirm_unlock(&mut self, sent: UnlockSent, sync_ok: bool) {
        let _ = self.machine.confirm_unlock(sent, sync_ok);
    }

    /// Destroys the `wl_surface` of a retired lock surface (the loop dropped its wgpu surface).
    pub(crate) fn release_retired(&mut self, handle: SurfaceHandle) -> bool {
        self.machine.sink_mut().release_retired(handle)
    }

    pub(crate) fn is_retired(&self, handle: SurfaceHandle) -> bool {
        self.machine.sink().is_retired(handle)
    }
}

/// Implements the dispatch traits the lock objects need for the dispatching state `$state`,
/// which holds a [`LockProtocolHandler`] in the field `$proto` and has a method
/// `lock_preferred_scale(&mut self, OutputName, u32)` (the fractional scale of a lock
/// surface, in 120ths). Impls cannot be forwarded from the handler itself (the queue handle is
/// the state's), so this expands them in the state's own file.
macro_rules! delegate_lock_dispatch {
    ($state:ty, $proto:ident) => {
        impl ::smithay_client_toolkit::reexports::client::Dispatch<
            $crate::session_lock::wire::ext_session_lock_manager_v1::ExtSessionLockManagerV1,
            (),
        > for $state
        {
            fn event(
                _: &mut Self,
                _: &$crate::session_lock::wire::ext_session_lock_manager_v1::ExtSessionLockManagerV1,
                _: $crate::session_lock::wire::ext_session_lock_manager_v1::Event,
                _: &(),
                _: &::smithay_client_toolkit::reexports::client::Connection,
                _: &::smithay_client_toolkit::reexports::client::QueueHandle<Self>,
            ) {
                // The manager has no events.
            }
        }

        impl ::smithay_client_toolkit::reexports::client::Dispatch<
            $crate::session_lock::wire::ext_session_lock_v1::ExtSessionLockV1,
            $crate::session_lock::LockGeneration,
        > for $state
        {
            fn event(
                state: &mut Self,
                _: &$crate::session_lock::wire::ext_session_lock_v1::ExtSessionLockV1,
                event: $crate::session_lock::wire::ext_session_lock_v1::Event,
                generation: &$crate::session_lock::LockGeneration,
                _: &::smithay_client_toolkit::reexports::client::Connection,
                _: &::smithay_client_toolkit::reexports::client::QueueHandle<Self>,
            ) {
                state.$proto.on_lock_event(*generation, event);
            }
        }

        impl ::smithay_client_toolkit::reexports::client::Dispatch<
            $crate::session_lock::wire::ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
            $crate::session_lock::LockSurfaceData,
        > for $state
        {
            fn event(
                state: &mut Self,
                _: &$crate::session_lock::wire::ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
                event: $crate::session_lock::wire::ext_session_lock_surface_v1::Event,
                data: &$crate::session_lock::LockSurfaceData,
                _: &::smithay_client_toolkit::reexports::client::Connection,
                _: &::smithay_client_toolkit::reexports::client::QueueHandle<Self>,
            ) {
                // Recorded only: the loop thread acks, through the layer thread's command.
                state.$proto.on_surface_event(data, event);
            }
        }

        impl ::smithay_client_toolkit::reexports::client::Dispatch<
            $crate::session_lock::wire::wp_viewport::WpViewport,
            $crate::session_lock::LockScaleData,
        > for $state
        {
            fn event(
                _: &mut Self,
                _: &$crate::session_lock::wire::wp_viewport::WpViewport,
                _: $crate::session_lock::wire::wp_viewport::Event,
                _: &$crate::session_lock::LockScaleData,
                _: &::smithay_client_toolkit::reexports::client::Connection,
                _: &::smithay_client_toolkit::reexports::client::QueueHandle<Self>,
            ) {
            }
        }

        impl ::smithay_client_toolkit::reexports::client::Dispatch<
            $crate::session_lock::wire::wp_fractional_scale_v1::WpFractionalScaleV1,
            $crate::session_lock::LockScaleData,
        > for $state
        {
            fn event(
                state: &mut Self,
                _: &$crate::session_lock::wire::wp_fractional_scale_v1::WpFractionalScaleV1,
                event: $crate::session_lock::wire::wp_fractional_scale_v1::Event,
                data: &$crate::session_lock::LockScaleData,
                _: &::smithay_client_toolkit::reexports::client::Connection,
                _: &::smithay_client_toolkit::reexports::client::QueueHandle<Self>,
            ) {
                if let $crate::session_lock::wire::wp_fractional_scale_v1::Event::PreferredScale {
                    scale,
                } = event
                {
                    state.lock_preferred_scale(data.0, scale);
                }
            }
        }
    };
}
pub(crate) use delegate_lock_dispatch;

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

/// Whether a session lock can be asked for in this session: `Ok` when a Wayland compositor is
/// there and offers the lock manager and `wp_viewporter`, else the [`LockRefusal`] that
/// `lock_request` would answer with (`NotWayland`, `NoLockManager`, `NoViewporter`). Found out
/// on a connection of its own that sends nothing to the lock protocol, so a host can refuse
/// before it starts a lock. The first answer is remembered; `refresh` asks the compositor again.
pub fn lock_available(refresh: bool) -> Result<(), LockRefusal> {
    static ANSWER: Mutex<Option<Result<(), LockRefusal>>> = Mutex::new(None);
    let mut remembered = ANSWER.lock().unwrap_or_else(PoisonError::into_inner);
    if !refresh && let Some(answer) = remembered.as_ref() {
        return answer.clone();
    }
    let answer = probe_lock();
    *remembered = Some(answer.clone());
    answer
}

struct ProbeState;

impl Dispatch<WlRegistry, GlobalListContents> for ProbeState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as smithay_client_toolkit::reexports::client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

fn probe_lock() -> Result<(), LockRefusal> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err(LockRefusal::NotWayland(
            "WAYLAND_DISPLAY is not set".to_string(),
        ));
    }
    let conn =
        Connection::connect_to_env().map_err(|error| LockRefusal::NotWayland(error.to_string()))?;
    let (globals, _queue) = registry_queue_init::<ProbeState>(&conn)
        .map_err(|error| LockRefusal::NotWayland(error.to_string()))?;
    let has = |interface: &str| {
        globals
            .contents()
            .with_list(|list| list.iter().any(|global| global.interface == interface))
    };
    if !has("ext_session_lock_manager_v1") {
        return Err(LockRefusal::NoLockManager);
    }
    if !has("wp_viewporter") {
        return Err(LockRefusal::NoViewporter);
    }
    Ok(())
}
