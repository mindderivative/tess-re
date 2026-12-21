//! New: the rules of a session lock (`ext_session_lock_v1`), apart from any compositor: the
//! state machine that decides what may be sent, and nothing that can send it by itself. The
//! Wayland objects sit behind [`LockSink`] (`session_lock.rs` implements it over the real
//! ones, the tests over a fake compositor that enforces the protocol's own error rules), so
//! every rule here is unit-tested without a compositor.
//!
//! This module is a private child of `session_lock`: what is `pub(super)` here is visible to
//! `session_lock` and its children and to no other code in the crate.
//!
//! **Fail closed.** A lock is released only by one request, `unlock_and_destroy`, and only
//! after the app authenticated the user. Everything else that can end a lock leaves the
//! session locked:
//!
//! * `unlock_and_destroy` is sent by exactly one function, [`LockedSession::unlock`], through
//!   [`LockSink::send_unlock`], which takes a [`SendUnlock`] token. The token has a private
//!   field, so no code outside this module can make one, and the only code in this module that
//!   makes one is [`LockedSession::unlock`]. A [`LockedSession`] in turn is made in exactly one
//!   place, the `locked` event handler of a lock that is `Pending`, and it is consumed by the
//!   call. So no path that is not "the compositor said `locked`, then the app asked to unlock"
//!   has a value to call anything on: not the `finished` handler, an error path, a panic, a
//!   `Drop`, an output removal or a late event.
//! * **The `locked` event cannot be made up.** The machine takes events only as a sealed
//!   [`WireEvent`], which only `session_lock`'s dispatch handler can make
//!   ([`WireEvent::locked`] and [`WireEvent::finished`] are `pub(super)`), tagged with the
//!   [`LockGeneration`] the lock object was created with, so a late event of an earlier lock
//!   cannot drive a newer machine. `on_locked` and `on_finished` are private.
//! * **No `Drop` in the lock code sends a request.** There is no destroying `Drop` impl in this
//!   module, `session_lock.rs` or the tests (a test and `tools/check_session_lock_unlock.py`
//!   read the sources for it). Dropping the machine, the sink or a [`LockedSession`] sends
//!   nothing: Wayland proxies do not send their destructor on drop, and the connection closing
//!   is a dead locker, which the protocol says must leave the session locked.
//!   (`smithay-client-toolkit`'s own `SessionLock` destroys the lock object on drop, which after
//!   `locked` is the protocol error `invalid_destroy`; it is not used.)
//! * **`Unlocked` means confirmed.** [`SessionLock::unlock`] sends the request and returns an
//!   [`UnlockSent`]; the state (and the [`PhaseMirror`]) stays at [`LockState::UnlockSent`], a
//!   state that may still hold a lock, until the caller ran a `wl_display.sync` round trip and
//!   reports it to [`SessionLock::confirm_unlock`]. A thread that ends without confirming is
//!   abandoned ([`guard_lock_thread`]).
//! * `finished` after `locked` ([`LockState::Ended`]) sends **nothing**: the compositor ended
//!   the lock, nobody authenticated. The machine's [`LockedSession`] is dropped unsent, so
//!   `Ended` and [`SessionLock::unlock`] exclude each other through one `replace` of one value.
//! * `finished` before `locked` ([`LockState::Refused`]) sends `destroy` of the lock object,
//!   which is valid exactly then ([`SendDestroy`] is likewise private and made only there).
//!   It is never read as "the session is unlocked".
//! * Events that do not fit the state (a second `locked`, `locked` after `finished`, `finished`
//!   twice, a configure for a surface that does not exist, anything after the end) are ignored
//!   and logged (state names and serials only) and never build a [`LockedSession`].
//!
//! **Threading.** The machine is driven by one thread (every method takes `&mut self`; the
//! type holds the sink, which is not shared). Only [`ConfigureRecorder`] is `Clone` and `Send`:
//! the Wayland dispatcher records the newest `configure` of a surface through it; the single
//! owner of the machine acks the newest one, once, through [`SessionLock::ack_latest`].
//!
//! **No bufferless commit.** The lock role has no function that commits a surface: this
//! module and the sink offer `get_lock_surface`, `ack_configure` and `destroy` and nothing that
//! calls `wl_surface.commit` (a commit without a buffer, or with a null one, is the protocol
//! error `null_buffer`, and any commit before the first ack is `commit_before_first_ack`). The
//! surface renderer of a later change commits only together with a buffer of exactly
//! [`SessionLock::commit_size`] (`None` until the first ack), and applies viewport and scale
//! with that same commit.
#![allow(dead_code)] // started by the next change; until then only the tests reach it

use std::collections::BTreeMap;
use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The exit status of a locker that lost control of a session that may be locked. Never 0:
/// 0 is only for a confirmed unlock.
pub const EXIT_ABANDONED: i32 = 70;

/// The registry global name (not the `wl_output` proxy) of an output: one lock surface at most
/// per name, however often the global is announced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputName(pub u32);

/// What a [`LockSink`] hands back for a surface it made; opaque to the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceHandle(pub u64);

/// Which lock object an event or confirmation belongs to. One per `lock` request in the
/// process, never reused; made only by [`SessionLock::request`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LockGeneration(u64);

impl LockGeneration {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The number, for a sink to make its surface handles unique across locks (a stale handle
    /// of an earlier lock never names a surface of a later one).
    pub(super) fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WireKind {
    Locked,
    Finished,
}

/// An event of the lock object, as the compositor sent it. Sealed: the fields are private and
/// the constructors are visible to `session_lock` only, which makes them in the dispatch
/// handler of the lock object, from the generation that object's user data carries.
#[derive(Debug)]
pub struct WireEvent {
    generation: LockGeneration,
    kind: WireKind,
}

impl WireEvent {
    /// The compositor sent `locked` on the lock object of `generation`.
    pub(super) fn locked(generation: LockGeneration) -> Self {
        Self {
            generation,
            kind: WireKind::Locked,
        }
    }

    /// The compositor sent `finished` on the lock object of `generation`.
    pub(super) fn finished(generation: LockGeneration) -> Self {
        Self {
            generation,
            kind: WireKind::Finished,
        }
    }
}

/// Where a lock is. `NotRequested` is only ever the state before `lock` was sent (in
/// [`PhaseMirror`]); a machine always exists in one of the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockState {
    /// No `lock` request has been made.
    NotRequested,
    /// `lock` is sent, neither `locked` nor `finished` has come.
    Pending,
    /// The compositor said `locked`: the session is locked and this client holds it.
    Locked,
    /// `unlock_and_destroy` was sent and flushed; the server may not have processed it. Still a
    /// state that may hold a lock, until [`SessionLock::confirm_unlock`].
    UnlockSent,
    /// The unlock was confirmed by a round trip.
    Unlocked,
    /// `finished` came after `locked`: nothing was sent, nobody authenticated.
    Ended,
    /// `finished` came before `locked`: the lock was refused, `destroy` was sent.
    Refused,
    /// `unlock_and_destroy` could not be sent, or its round trip failed. The session may well
    /// still be locked; there is no retry (the object is gone on this side).
    UnlockUnconfirmed,
}

impl LockState {
    /// Whether this client may have a session locked, or may be about to: the states in which
    /// leaving the process through normal teardown would be unsafe and must instead be an
    /// abandonment ([`abandon_exit`]).
    pub fn may_hold_lock(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Locked | Self::UnlockSent | Self::UnlockUnconfirmed
        )
    }

    fn to_u8(self) -> u8 {
        match self {
            Self::NotRequested => 0,
            Self::Pending => 1,
            Self::Locked => 2,
            Self::Unlocked => 3,
            Self::Ended => 4,
            Self::Refused => 5,
            Self::UnlockUnconfirmed => 6,
            Self::UnlockSent => 7,
        }
    }

    /// An unknown byte reads as `Locked`: the dangerous answer.
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::NotRequested,
            1 => Self::Pending,
            3 => Self::Unlocked,
            4 => Self::Ended,
            5 => Self::Refused,
            6 => Self::UnlockUnconfirmed,
            7 => Self::UnlockSent,
            _ => Self::Locked,
        }
    }
}

/// The lock state, readable from any thread (the panic guard reads it after the thread's own
/// data is gone). Written only by the machine, and always *before* the step that could panic in
/// a way that matters: into `Pending` before `lock` is sent, into `Refused` before `destroy`,
/// into `UnlockSent` only after `unlock_and_destroy` was sent, into `Unlocked` only by
/// [`SessionLock::confirm_unlock`].
#[derive(Clone, Debug, Default)]
pub struct PhaseMirror(Arc<AtomicU8>);

impl PhaseMirror {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self) -> LockState {
        LockState::from_u8(self.0.load(Ordering::SeqCst))
    }

    fn set(&self, state: LockState) {
        self.0.store(state.to_u8(), Ordering::SeqCst);
    }
}

/// Why a sink request did not happen or may not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinkError {
    /// The output's global is gone (checked when the request would be sent).
    OutputGone,
    /// The connection to the compositor failed, or the request could not be flushed.
    Disconnected,
    /// The sink has no lock object to use (never requested, or already ended).
    NoLockObject,
    /// A lock object exists already.
    AlreadyLocking,
}

/// Permission to send `unlock_and_destroy`. Made only by [`LockedSession::unlock`].
#[must_use = "a SendUnlock exists to be passed to LockSink::send_unlock"]
pub struct SendUnlock(());

/// Permission to send `destroy` on the lock object, which is valid only before `locked`. Made
/// only where a `finished` arrives in `Pending`.
#[must_use = "a SendDestroy exists to be passed to LockSink::send_destroy"]
pub struct SendDestroy(());

/// Proof that the compositor said `locked` and the lock was neither ended nor unlocked. Not
/// `Clone`, no `Drop`. Made in one place (the `locked` handler of a `Pending` lock), consumed by
/// [`LockedSession::unlock`], dropped unsent when the compositor ends the lock.
#[must_use]
pub struct LockedSession(());

impl LockedSession {
    /// The one function that sends `unlock_and_destroy`.
    fn unlock<S: LockSink>(self, sink: &mut S) -> Result<(), SinkError> {
        sink.send_unlock(SendUnlock(()))
    }
}

/// The request to unlock went out. The session may still be locked: run a `wl_display.sync`
/// round trip on the lock's queue and report it to [`SessionLock::confirm_unlock`]. Until then
/// the state is [`LockState::UnlockSent`], and a thread that ends is abandoned.
#[must_use = "an unlock is only done once SessionLock::confirm_unlock was told the round trip's result"]
#[derive(Debug, PartialEq, Eq)]
pub struct UnlockSent {
    generation: LockGeneration,
}

/// The wire, as the machine needs it. The real implementation is in `session_lock.rs`; the
/// tests use a fake compositor.
///
/// There is deliberately no commit and no destroy-lock-object function a caller can use freely:
/// [`Self::send_unlock`] and [`Self::send_destroy`] need tokens only this module makes, and a
/// surface can be created, acked and destroyed and nothing else.
pub trait LockSink {
    /// What the registry owner hands over for an output (a `wl_output` proxy).
    type Output;

    /// `ext_session_lock_manager_v1.lock`: makes the lock object, whose events carry
    /// `generation`. Once.
    fn send_lock(&mut self, generation: LockGeneration) -> Result<(), SinkError>;
    /// `ext_session_lock_v1.destroy`. Valid only before `locked`; the token says it is so.
    fn send_destroy(&mut self, token: SendDestroy) -> Result<(), SinkError>;
    /// `ext_session_lock_v1.unlock_and_destroy`. Valid only after `locked`; the token says so.
    /// The sink flushes the connection; waiting for the server to process it is the caller's.
    fn send_unlock(&mut self, token: SendUnlock) -> Result<(), SinkError>;
    /// Remembers the proxy of an output (one per global name). `false`: the name is known
    /// already (a second proxy for one output is one output to the server); nothing is stored.
    fn register_output(&mut self, name: OutputName, output: Self::Output) -> bool;
    /// Forgets an output's proxy, so no surface can be requested for it any more.
    fn forget_output(&mut self, name: OutputName);
    /// Makes a fresh `wl_surface` (no role, nothing attached) and sends `get_lock_surface` for
    /// the registered output with nothing in between, after checking the output's global still
    /// exists. `recorder` receives that surface's `configure` events. On an error no surface
    /// stays behind.
    fn create_surface(
        &mut self,
        output: OutputName,
        recorder: ConfigureRecorder,
    ) -> Result<SurfaceHandle, SinkError>;
    /// `ext_session_lock_surface_v1.ack_configure`.
    fn ack_configure(&mut self, surface: SurfaceHandle, serial: u32) -> Result<(), SinkError>;
    /// `ext_session_lock_surface_v1.destroy` (the lock surface, then its `wl_surface`). Legal
    /// in every state; before an unlock the compositor then shows a solid color there.
    fn destroy_surface(&mut self, surface: SurfaceHandle);
}

/// One `configure` of a lock surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Configure {
    pub serial: u32,
    pub width: u32,
    pub height: u32,
}

/// What recording a `configure` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    Newest,
    /// A zero width or height: not a size a buffer can have; ignored.
    ZeroSize,
    /// The newest or the acked serial again: ignored.
    DuplicateSerial,
}

#[derive(Debug, Default)]
struct ConfigureInner {
    latest: Option<Configure>,
    /// `latest` has not been acked.
    unacked: bool,
    acked: Option<Configure>,
}

fn lock_inner(inner: &Mutex<ConfigureInner>) -> std::sync::MutexGuard<'_, ConfigureInner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The dispatcher's half of a surface's configure state: records the newest `configure`.
/// Records only; it cannot ack.
#[derive(Clone, Debug)]
pub struct ConfigureRecorder(Arc<Mutex<ConfigureInner>>);

impl ConfigureRecorder {
    pub fn record(&self, configure: Configure) -> Recorded {
        if configure.width == 0 || configure.height == 0 {
            return Recorded::ZeroSize;
        }
        let mut inner = lock_inner(&self.0);
        let same = |known: Option<Configure>| known.is_some_and(|c| c.serial == configure.serial);
        if same(inner.latest) || same(inner.acked) {
            return Recorded::DuplicateSerial;
        }
        inner.latest = Some(configure);
        inner.unacked = true;
        Recorded::Newest
    }
}

/// What [`ConfigureAcker::ack_latest_if`] did.
enum Attempt {
    Nothing,
    Stale(Configure),
    Acked(Configure),
}

/// What [`SessionLock::ack_latest_if`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AckIf {
    /// The newest configure had the expected size and was acked, once: this one.
    Acked(Configure),
    /// A configure of another size than expected is the newest: nothing was acked. The caller
    /// prepares for its size and asks again.
    Stale(Configure),
    /// Nothing is waiting to be acked (no configure yet, or it was acked already).
    Nothing,
    /// No such surface, the lock is over, or the ack could not be sent: nothing may be
    /// committed on it.
    Failed,
}

/// The owner's half: the only way to learn which serial to ack. One per surface, not `Clone`,
/// and `ack_latest` takes `&mut self`, so the newest serial is acked once, from one place.
#[derive(Debug)]
struct ConfigureAcker(Arc<Mutex<ConfigureInner>>);

impl ConfigureAcker {
    /// The newest configure that was not acked yet, marked acked; `None` if there is none (a
    /// second call, or nothing arrived). Two configures that arrive before the ack are one:
    /// only the newest comes out.
    fn ack_latest(&mut self) -> Option<Configure> {
        let mut inner = lock_inner(&self.0);
        if !inner.unacked {
            return None;
        }
        inner.unacked = false;
        inner.acked = inner.latest;
        inner.acked
    }

    fn acked(&self) -> Option<Configure> {
        lock_inner(&self.0).acked
    }

    /// The newest configure that was not acked yet, without acking it.
    fn pending(&self) -> Option<Configure> {
        let inner = lock_inner(&self.0);
        if inner.unacked { inner.latest } else { None }
    }

    /// [`Self::ack_latest`], but only when the newest unacked configure has the size `expect`:
    /// the caller prepared its buffers for that size, and a newer configure that slipped in
    /// since must be prepared for first (it is reported, not acked).
    fn ack_latest_if(&mut self, expect: (u32, u32)) -> Attempt {
        let mut inner = lock_inner(&self.0);
        let Some(latest) = inner.latest.filter(|_| inner.unacked) else {
            return Attempt::Nothing;
        };
        if (latest.width, latest.height) != expect {
            return Attempt::Stale(latest);
        }
        inner.unacked = false;
        inner.acked = Some(latest);
        Attempt::Acked(latest)
    }
}

fn configure_pair() -> (ConfigureRecorder, ConfigureAcker) {
    let inner = Arc::new(Mutex::new(ConfigureInner::default()));
    (ConfigureRecorder(Arc::clone(&inner)), ConfigureAcker(inner))
}

/// Why an event or request had no effect (it is also logged).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ignored {
    /// `locked` while not `Pending`.
    UnexpectedLocked(LockState),
    /// `finished` while not `Pending` or `Locked`.
    UnexpectedFinished(LockState),
    /// An event of another (earlier) lock object.
    StaleGeneration,
    /// A confirmation that does not belong to this lock or comes in another state.
    UnexpectedConfirm(LockState),
    /// The lock is over (`Unlocked`, `Ended`, `Refused`, `UnlockSent`, `UnlockUnconfirmed`):
    /// nothing more is sent or accepted.
    Inert(LockState),
    /// An output that already has a lock surface.
    DuplicateOutput(OutputName),
    /// An output or surface the machine does not have.
    UnknownOutput(OutputName),
    /// The sink did not make the surface; the output stays blank (safe).
    SurfaceNotCreated(OutputName, SinkError),
    /// The configure was not recorded.
    Configure(OutputName, Recorded),
}

/// The result of an event: applied, or ignored (and logged).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Applied,
    Ignored(Ignored),
}

/// One log line: states, names and serials only, nothing the app or the user typed. Silent in
/// unit tests (the exhaustive ones would print millions of lines; they check [`Handled`]).
/// A failing stderr is ignored: `eprintln!` would panic on it.
fn log(message: std::fmt::Arguments<'_>) {
    if !cfg!(test) {
        let _ = writeln!(std::io::stderr(), "tess_re: session lock: {message}");
    }
}

fn ignored(reason: Ignored) -> Handled {
    log(format_args!("ignored: {reason:?}"));
    Handled::Ignored(reason)
}

/// Why `unlock` did nothing or failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockError {
    /// Not `Locked`: nothing was sent. The state it was in.
    NotLocked(LockState),
    /// The request could not be sent; the state is now `UnlockUnconfirmed`.
    Send(SinkError),
}

enum Phase {
    Pending,
    Locked(LockedSession),
    UnlockSent,
    Unlocked,
    Ended,
    Refused,
    UnlockUnconfirmed,
}

impl Phase {
    fn state(&self) -> LockState {
        match self {
            Self::Pending => LockState::Pending,
            Self::Locked(_) => LockState::Locked,
            Self::UnlockSent => LockState::UnlockSent,
            Self::Unlocked => LockState::Unlocked,
            Self::Ended => LockState::Ended,
            Self::Refused => LockState::Refused,
            Self::UnlockUnconfirmed => LockState::UnlockUnconfirmed,
        }
    }
}

struct Slot {
    handle: SurfaceHandle,
    recorder: ConfigureRecorder,
    acker: ConfigureAcker,
    /// An ack failed: the surface's state is unknown, so no commit size is offered and nothing
    /// more is acked on it.
    broken: bool,
}

/// One session lock. Drive it from one thread.
pub struct SessionLock<S: LockSink> {
    sink: S,
    phase: Phase,
    mirror: PhaseMirror,
    generation: LockGeneration,
    slots: BTreeMap<OutputName, Slot>,
}

impl<S: LockSink> SessionLock<S> {
    /// Sends `lock` and starts `Pending`. The mirror says `Pending` *before* the request goes
    /// out, and stays so if the request fails: a failed or interrupted send may still have
    /// reached the compositor.
    pub fn request(mut sink: S, mirror: PhaseMirror) -> Result<Self, SinkError> {
        let generation = LockGeneration::next();
        mirror.set(LockState::Pending);
        sink.send_lock(generation)?;
        Ok(Self {
            sink,
            phase: Phase::Pending,
            mirror,
            generation,
            slots: BTreeMap::new(),
        })
    }

    pub fn state(&self) -> LockState {
        self.phase.state()
    }

    /// The generation the lock object's events must carry.
    pub(super) fn generation(&self) -> LockGeneration {
        self.generation
    }

    fn is_live(&self) -> bool {
        matches!(self.phase, Phase::Pending | Phase::Locked(_))
    }

    /// An event of the lock object, from the dispatch handler. One of another generation is
    /// ignored.
    pub fn on_wire_event(&mut self, event: WireEvent) -> Handled {
        if event.generation != self.generation {
            return ignored(Ignored::StaleGeneration);
        }
        match event.kind {
            WireKind::Locked => self.on_locked(),
            WireKind::Finished => self.on_finished(),
        }
    }

    /// The compositor sent `locked`. Only a `Pending` lock becomes `Locked`.
    fn on_locked(&mut self) -> Handled {
        if !matches!(self.phase, Phase::Pending) {
            return ignored(Ignored::UnexpectedLocked(self.state()));
        }
        self.mirror.set(LockState::Locked);
        self.phase = Phase::Locked(LockedSession(()));
        Handled::Applied
    }

    /// The compositor sent `finished`. Before `locked`: refused, `destroy` is sent. After
    /// `locked`: ended, nothing is sent.
    fn on_finished(&mut self) -> Handled {
        match std::mem::replace(&mut self.phase, Phase::Ended) {
            Phase::Pending => {
                self.phase = Phase::Refused;
                self.mirror.set(LockState::Refused);
                if let Err(error) = self.sink.send_destroy(SendDestroy(())) {
                    log(format_args!("destroy after a refusal failed: {error:?}"));
                }
                self.destroy_all_surfaces();
                Handled::Applied
            }
            Phase::Locked(session) => {
                // Dropped unsent: no value is left to unlock with, and nothing is sent.
                drop(session);
                self.mirror.set(LockState::Ended);
                Handled::Applied
            }
            other => {
                self.phase = other;
                ignored(Ignored::UnexpectedFinished(self.state()))
            }
        }
    }

    /// `unlock_and_destroy`, then the lock surfaces. Only from `Locked`; anything else sends
    /// nothing. The one caller of the unlock request. The session is not unlocked yet when this
    /// returns: see [`UnlockSent`].
    pub fn unlock(&mut self) -> Result<UnlockSent, UnlockError> {
        match std::mem::replace(&mut self.phase, Phase::UnlockUnconfirmed) {
            Phase::Locked(session) => match session.unlock(&mut self.sink) {
                Ok(()) => {
                    self.phase = Phase::UnlockSent;
                    self.mirror.set(LockState::UnlockSent);
                    self.destroy_all_surfaces();
                    Ok(UnlockSent {
                        generation: self.generation,
                    })
                }
                Err(error) => {
                    self.mirror.set(LockState::UnlockUnconfirmed);
                    Err(UnlockError::Send(error))
                }
            },
            other => {
                self.phase = other;
                Err(UnlockError::NotLocked(self.state()))
            }
        }
    }

    /// Reports the `wl_display.sync` round trip that followed [`Self::unlock`]: `true` turns
    /// `UnlockSent` into `Unlocked`, `false` (timeout, connection error) into
    /// `UnlockUnconfirmed`. A confirmation of another lock, or in another state, changes
    /// nothing (and the state, still one that may hold a lock, abandons the thread).
    pub fn confirm_unlock(&mut self, sent: UnlockSent, sync_ok: bool) -> Handled {
        if sent.generation != self.generation || !matches!(self.phase, Phase::UnlockSent) {
            return ignored(Ignored::UnexpectedConfirm(self.state()));
        }
        if sync_ok {
            self.phase = Phase::Unlocked;
            self.mirror.set(LockState::Unlocked);
        } else {
            self.phase = Phase::UnlockUnconfirmed;
            self.mirror.set(LockState::UnlockUnconfirmed);
        }
        Handled::Applied
    }

    /// An output appeared (a registry `global`). The sink registers its proxy first, then one
    /// lock surface is created, one per name; both only while the lock is live, and only after
    /// the lock object exists (this value only exists after `lock` was sent). If the surface
    /// is not made the registration is undone.
    pub fn output_added(&mut self, name: OutputName, output: S::Output) -> Handled {
        if !self.is_live() {
            return ignored(Ignored::Inert(self.state()));
        }
        if self.slots.contains_key(&name) {
            return ignored(Ignored::DuplicateOutput(name));
        }
        if !self.sink.register_output(name, output) {
            return ignored(Ignored::DuplicateOutput(name));
        }
        let (recorder, acker) = configure_pair();
        match self.sink.create_surface(name, recorder.clone()) {
            Ok(handle) => {
                self.slots.insert(
                    name,
                    Slot {
                        handle,
                        recorder,
                        acker,
                        broken: false,
                    },
                );
                Handled::Applied
            }
            Err(error) => {
                self.sink.forget_output(name);
                ignored(Ignored::SurfaceNotCreated(name, error))
            }
        }
    }

    /// An output went away (`global_remove`): its proxy is forgotten, and its lock surface is
    /// destroyed (legal); the name may be added again. Once the lock ended nothing is sent.
    pub fn output_removed(&mut self, name: OutputName) -> Handled {
        self.sink.forget_output(name);
        if !self.is_live() {
            return ignored(Ignored::Inert(self.state()));
        }
        match self.slots.remove(&name) {
            Some(slot) => {
                self.sink.destroy_surface(slot.handle);
                Handled::Applied
            }
            None => ignored(Ignored::UnknownOutput(name)),
        }
    }

    /// A `configure` for the lock surface of an output, recorded for the acker.
    pub(super) fn on_configure(&mut self, name: OutputName, configure: Configure) -> Handled {
        if !self.is_live() {
            return ignored(Ignored::Inert(self.state()));
        }
        let Some(slot) = self.slots.get(&name) else {
            return ignored(Ignored::UnknownOutput(name));
        };
        match slot.recorder.record(configure) {
            Recorded::Newest => Handled::Applied,
            other => ignored(Ignored::Configure(name, other)),
        }
    }

    /// Acks the newest configure of an output's surface that was not acked yet, once, and
    /// returns it. `None`: nothing to ack (no configure, or already acked), no such output, the
    /// lock is over, or the ack could not be sent (the surface is then unusable: no commit size
    /// and no more acks). Never acks an older serial, never the same one twice.
    pub fn ack_latest(&mut self, name: OutputName) -> Option<Configure> {
        if !self.is_live() {
            ignored(Ignored::Inert(self.state()));
            return None;
        }
        let Some(slot) = self.slots.get_mut(&name) else {
            ignored(Ignored::UnknownOutput(name));
            return None;
        };
        if slot.broken {
            return None;
        }
        let configure = slot.acker.ack_latest()?;
        match self.sink.ack_configure(slot.handle, configure.serial) {
            Ok(()) => Some(configure),
            Err(error) => {
                slot.broken = true;
                log(format_args!("ack failed: {error:?}"));
                None
            }
        }
    }

    /// [`Self::ack_latest`] for a caller that must have its buffers ready first (the loop
    /// thread, which reconfigures its swapchain, then acks, then commits): acks the newest
    /// configure only if its size is `expect`. A newer size is reported as [`AckIf::Stale`]
    /// and nothing is sent. Never acks an older serial, never the same one twice.
    pub fn ack_latest_if(&mut self, name: OutputName, expect: (u32, u32)) -> AckIf {
        if !self.is_live() {
            ignored(Ignored::Inert(self.state()));
            return AckIf::Failed;
        }
        let Some(slot) = self.slots.get_mut(&name) else {
            ignored(Ignored::UnknownOutput(name));
            return AckIf::Failed;
        };
        if slot.broken {
            return AckIf::Failed;
        }
        match slot.acker.ack_latest_if(expect) {
            Attempt::Nothing => AckIf::Nothing,
            Attempt::Stale(configure) => AckIf::Stale(configure),
            Attempt::Acked(configure) => {
                match self.sink.ack_configure(slot.handle, configure.serial) {
                    Ok(()) => AckIf::Acked(configure),
                    Err(error) => {
                        slot.broken = true;
                        log(format_args!("ack failed: {error:?}"));
                        AckIf::Failed
                    }
                }
            }
        }
    }

    /// The newest configure of an output's surface that was not acked yet, not acked.
    pub fn pending_configure(&self, name: OutputName) -> Option<Configure> {
        if !self.is_live() {
            return None;
        }
        self.slots.get(&name)?.acker.pending()
    }

    /// The sink's handle of an output's live surface.
    pub fn surface_handle(&self, name: OutputName) -> Option<SurfaceHandle> {
        self.slots.get(&name).map(|slot| slot.handle)
    }

    /// The sink, for what the wire needs beyond the requests the machine decides (set a
    /// viewport destination, hand out a `wl_surface`). It has no way to send the ending
    /// requests, which need tokens only this module makes.
    pub(super) fn sink(&self) -> &S {
        &self.sink
    }

    pub(super) fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }

    /// The exact size (surface-local) of the buffer the next commit on an output's surface must
    /// carry: the size of the last acked configure. `None` until the first ack, so no commit is
    /// possible before it, and after a failed ack.
    pub fn commit_size(&self, name: OutputName) -> Option<(u32, u32)> {
        if !self.is_live() {
            return None;
        }
        let slot = self.slots.get(&name)?;
        if slot.broken {
            return None;
        }
        let acked = slot.acker.acked()?;
        Some((acked.width, acked.height))
    }

    fn destroy_all_surfaces(&mut self) {
        for slot in std::mem::take(&mut self.slots).into_values() {
            self.sink.destroy_surface(slot.handle);
        }
    }
}

/// The exit statuses of a locker (sysexits): `0` only after a confirmed unlock, `64` a refusal
/// (no protocol, no viewporter, ordinary windows open, `finished` before `locked`), `65` the
/// compositor ended the lock, `70` anything else, in particular a lost lock.
pub const EXIT_UNLOCKED: i32 = 0;
pub const EXIT_REFUSED: i32 = 64;
pub const EXIT_ENDED: i32 = 65;

/// The status for a lock in `state` that the process must leave with, whatever it was doing:
/// `Some(0)` after a confirmed unlock (sticky: a late teardown error must not turn into a
/// status that makes a supervisor lock an authenticated user again), `Some(70)` while the lock
/// may be held (or an unlock was reported unconfirmed to the app), `None` when no lock is held
/// and the caller's own status applies (`NotRequested`, `Refused`, `Ended`).
pub fn forced_exit(state: LockState, unconfirmed: bool) -> Option<i32> {
    if unconfirmed || state.may_hold_lock() {
        return Some(EXIT_ABANDONED);
    }
    (state == LockState::Unlocked).then_some(EXIT_UNLOCKED)
}

/// The status that reports how a lock ended, for a host to exit with: [`forced_exit`], else
/// `64` after a refusal and `65` after the compositor ended the lock.
pub fn exit_status(state: LockState, unconfirmed: bool) -> Option<i32> {
    forced_exit(state, unconfirmed).or(match state {
        LockState::Refused => Some(EXIT_REFUSED),
        LockState::Ended => Some(EXIT_ENDED),
        _ => None,
    })
}

/// What a frame of a lock surface needs before it may be presented. The loop thread is the
/// sole committer of a lock surface and runs this, in this order: reconfigure the swapchain
/// for the configure it knows (`resize`, which leaves no present in flight), ack that
/// configure's serial (`ack`, which also sets the viewport destination), then present. A
/// newer configure that arrived meanwhile is not acked at the old size: the ack says
/// [`AckIf::Stale`], and the swapchain is reconfigured for the newer size first, so a buffer
/// is never committed at a size other than the acked one. [`AckIf::Nothing`] after an ack
/// already happened is a rescale (the size is unchanged, nothing new to ack).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prepared {
    Ready,
    NotReady,
}

/// How many newer configures one preparation follows before giving up (the frame waits).
const PREPARE_ROUNDS: usize = 8;

/// See [`Prepared`]. `size` is the logical size the loop knows; `was_ready` says an ack
/// already happened on this surface. Returns the outcome and the size the swapchain ended at.
pub fn prepare_lock_frame(
    mut size: (u32, u32),
    was_ready: bool,
    resize: &mut dyn FnMut((u32, u32)) -> bool,
    ack: &mut dyn FnMut((u32, u32)) -> AckIf,
) -> (Prepared, (u32, u32)) {
    for _ in 0..PREPARE_ROUNDS {
        if !resize(size) {
            return (Prepared::NotReady, size);
        }
        match ack(size) {
            AckIf::Acked(_) => return (Prepared::Ready, size),
            AckIf::Nothing => {
                let ready = if was_ready {
                    Prepared::Ready
                } else {
                    Prepared::NotReady
                };
                return (ready, size);
            }
            AckIf::Stale(newer) => size = (newer.width, newer.height),
            AckIf::Failed => return (Prepared::NotReady, size),
        }
    }
    (Prepared::NotReady, size)
}

/// Surfaces the machine let go of whose objects the sink still holds: the `wl_surface` waits
/// for the loop thread to drop its wgpu surface, and, while the lock object is alive (an output
/// went away mid-lock), the lock surface and the objects on it wait too, so the loop never
/// presents on a surface whose role object was destroyed under it. The container is the rule
/// and holds no Wayland objects itself (`T` is what the sink keeps), so it is unit-tested.
#[derive(Debug)]
pub struct RetiredSurfaces<T> {
    entries: BTreeMap<SurfaceHandle, RetiredEntry<T>>,
}

#[derive(Debug)]
struct RetiredEntry<T> {
    output: OutputName,
    /// The lock surface is still alive (destroyed with the release).
    live: bool,
    value: T,
}

impl<T> Default for RetiredSurfaces<T> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }
}

impl<T> RetiredSurfaces<T> {
    pub fn retire(&mut self, handle: SurfaceHandle, output: OutputName, live: bool, value: T) {
        self.entries.insert(
            handle,
            RetiredEntry {
                output,
                live,
                value,
            },
        );
    }

    /// Takes the entry out (the sink then destroys what it holds, in order).
    pub fn release(&mut self, handle: SurfaceHandle) -> Option<T> {
        self.entries.remove(&handle).map(|entry| entry.value)
    }

    pub fn contains(&self, handle: SurfaceHandle) -> bool {
        self.entries.contains_key(&handle)
    }

    /// Whether a lock surface of this output is still alive on the wire: a new one for the
    /// same output must wait (`duplicate_output`); the output stays blank until it is announced
    /// again.
    pub fn blocks(&self, output: OutputName) -> bool {
        self.entries
            .values()
            .any(|entry| entry.live && entry.output == output)
    }
}

/// How the process leaves. The real one ends it without destructors; tests record the call
/// (so the real one must not return, a recording one does).
pub trait Exit {
    fn exit(&self, code: i32);
}

/// The only exit used when a lock thread dies, returns or fails while a session may be
/// locked: `Exit::exit(EXIT_ABANDONED)` with no destructor, no Python teardown and no request
/// of any kind (there is no value that could send one). The session stays locked; a supervisor
/// restarts the locker on the non-zero status.
pub fn abandon_exit(exit: &(impl Exit + ?Sized)) {
    exit.exit(EXIT_ABANDONED);
}

/// How [`guard_lock_thread`] saw the body end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardOutcome {
    /// The body returned in a state that holds no lock (`NotRequested`, `Unlocked`, `Ended`,
    /// `Refused`).
    Returned(LockState),
    /// The body panicked in such a state; nothing is locked by us, the caller exits as it
    /// would for any failure.
    Panicked(LockState),
    /// The body panicked or returned while a session may be locked (`Pending`, `Locked`,
    /// `UnlockSent`, `UnlockUnconfirmed`): [`abandon_exit`] was called. A pending lock counts:
    /// the compositor may have locked after the request and a dead locker must not be mistaken
    /// for a clean one. Only a recording `Exit` ever sees this value.
    Abandoned { panicked: bool },
}

/// Runs a lock thread's body and enforces the exit rule: if it panics or returns while the
/// mirror says a session may be locked, [`abandon_exit`] (status 70, no destructors, no
/// request). A body that finished its job ends `Unlocked` (status 0 only then, the caller's
/// decision), or in `Ended`/`Refused`, which the caller reports with their own statuses.
/// `catch_unwind` only reads a state and exits; it sends nothing. (With `panic = "abort"` the
/// process aborts at the panic, which is the same outcome: dead, no destructors, still locked.)
pub fn guard_lock_thread(
    mirror: &PhaseMirror,
    exit: &(impl Exit + ?Sized),
    body: impl FnOnce(),
) -> GuardOutcome {
    let result = panic::catch_unwind(AssertUnwindSafe(body));
    let panicked = result.is_err();
    // The panic payload is not inspected or printed (the hook already ran).
    forget_payload(result);
    let state = mirror.get();
    if state.may_hold_lock() {
        abandon_exit(exit);
        return GuardOutcome::Abandoned { panicked };
    }
    if panicked {
        GuardOutcome::Panicked(state)
    } else {
        GuardOutcome::Returned(state)
    }
}

fn forget_payload(result: std::thread::Result<()>) {
    // A payload whose own drop panics must not unwind out of the guard: leak it instead.
    if let Err(payload) = result {
        std::mem::forget(payload);
    }
}

#[cfg(test)]
#[path = "session_lock_tests.rs"]
mod tests;
