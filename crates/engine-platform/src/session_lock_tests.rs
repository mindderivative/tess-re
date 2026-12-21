//! Tests of the session lock machine against a fake compositor that enforces the protocol's own
//! error rules (`ext-session-lock-v1.xml`): any request the machine sends that a real compositor
//! would answer with a protocol error is recorded, and every test asserts there is none.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::*;

const A: OutputName = OutputName(1);
const B: OutputName = OutputName(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProtocolError {
    InvalidDestroy,
    InvalidUnlock,
    Role,
    DuplicateOutput,
    AlreadyConstructed,
    CommitBeforeFirstAck,
    NullBuffer,
    DimensionsMismatch,
    InvalidSerial,
    /// A request on an object the client already destroyed (not a wire error in a real client,
    /// which cannot send it; here it would mean the machine used a dead handle).
    DeadObject,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Lock,
    Destroy,
    Unlock,
    GetLockSurface(OutputName),
    Ack(SurfaceHandle, u32),
    DestroySurface(SurfaceHandle),
}

struct FakeSurface {
    output: OutputName,
    sent: Vec<Configure>,
    acked_index: Option<usize>,
    acked_size: Option<(u32, u32)>,
}

#[derive(Default)]
struct Fake {
    created: bool,
    locked_sent: bool,
    finished_sent: bool,
    /// The client ended the lock object (`destroy` or `unlock_and_destroy`).
    closed: bool,
    /// The server's globals that exist.
    outputs: BTreeSet<OutputName>,
    /// What the sink holds a proxy for.
    registered: BTreeSet<OutputName>,
    surfaces: BTreeMap<SurfaceHandle, FakeSurface>,
    next_handle: u64,
    next_serial: u32,
    errors: Vec<ProtocolError>,
    requests: Vec<Request>,
    fail_unlock: bool,
    panic_on_unlock: bool,
    fail_ack: bool,
    generation: Option<LockGeneration>,
}

impl Fake {
    fn error(&mut self, error: ProtocolError) {
        // A real compositor kills the connection at the first error.
        self.errors.push(error);
    }

    fn can_send_locked(&self) -> bool {
        self.created && !self.locked_sent && !self.finished_sent && !self.closed
    }

    fn can_send_finished(&self) -> bool {
        self.created && !self.finished_sent && !self.closed
    }

    fn send_locked(&mut self) {
        assert!(self.can_send_locked());
        self.locked_sent = true;
    }

    fn send_finished(&mut self) {
        assert!(self.can_send_finished());
        self.finished_sent = true;
    }

    fn handle_of(&self, output: OutputName) -> Option<SurfaceHandle> {
        self.surfaces
            .iter()
            .find(|(_, surface)| surface.output == output)
            .map(|(handle, _)| *handle)
    }

    /// A `configure` for the live surface of an output; sizes change with the serial.
    fn send_configure(&mut self, output: OutputName) -> Option<Configure> {
        let handle = self.handle_of(output)?;
        self.next_serial += 1;
        let serial = self.next_serial;
        let configure = Configure {
            serial,
            width: 100 + serial % 3,
            height: 50 + serial % 2,
        };
        self.surfaces.get_mut(&handle)?.sent.push(configure);
        Some(configure)
    }

    /// `get_lock_surface` with the rules the compositor checks about the `wl_surface` too.
    fn raw_get_lock_surface(&mut self, has_role: bool, has_buffer: bool, output: OutputName) {
        if has_role {
            self.error(ProtocolError::Role);
        }
        if has_buffer {
            self.error(ProtocolError::AlreadyConstructed);
        }
        if self.surfaces.values().any(|s| s.output == output) {
            self.error(ProtocolError::DuplicateOutput);
        }
    }

    fn commit_buffer(&mut self, handle: SurfaceHandle, width: u32, height: u32) {
        let Some(surface) = self.surfaces.get(&handle) else {
            return self.error(ProtocolError::DeadObject);
        };
        match surface.acked_size {
            None => self.error(ProtocolError::CommitBeforeFirstAck),
            Some(size) if size != (width, height) => self.error(ProtocolError::DimensionsMismatch),
            Some(_) => {}
        }
    }

    fn commit_null(&mut self, _: SurfaceHandle) {
        self.error(ProtocolError::NullBuffer);
    }

    fn count(&self, wanted: &Request) -> usize {
        self.requests.iter().filter(|r| *r == wanted).count()
    }
}

#[derive(Clone)]
struct FakeSink(Rc<RefCell<Fake>>);

impl LockSink for FakeSink {
    type Output = ();

    fn send_lock(&mut self, generation: LockGeneration) -> Result<(), SinkError> {
        let mut fake = self.0.borrow_mut();
        if fake.created {
            return Err(SinkError::AlreadyLocking);
        }
        fake.requests.push(Request::Lock);
        fake.created = true;
        fake.generation = Some(generation);
        Ok(())
    }

    fn register_output(&mut self, name: OutputName, _: ()) -> bool {
        self.0.borrow_mut().registered.insert(name)
    }

    fn forget_output(&mut self, name: OutputName) {
        self.0.borrow_mut().registered.remove(&name);
    }

    fn send_destroy(&mut self, _: SendDestroy) -> Result<(), SinkError> {
        let mut fake = self.0.borrow_mut();
        fake.requests.push(Request::Destroy);
        if fake.closed {
            fake.error(ProtocolError::DeadObject);
        }
        if fake.locked_sent {
            fake.error(ProtocolError::InvalidDestroy);
        }
        fake.closed = true;
        Ok(())
    }

    fn send_unlock(&mut self, _: SendUnlock) -> Result<(), SinkError> {
        let mut fake = self.0.borrow_mut();
        if fake.panic_on_unlock {
            drop(fake);
            panic!("a sink that panics in send_unlock");
        }
        if fake.fail_unlock {
            return Err(SinkError::Disconnected);
        }
        fake.requests.push(Request::Unlock);
        if fake.closed {
            fake.error(ProtocolError::DeadObject);
        }
        if !fake.locked_sent {
            fake.error(ProtocolError::InvalidUnlock);
        }
        fake.closed = true;
        Ok(())
    }

    fn create_surface(
        &mut self,
        output: OutputName,
        _: ConfigureRecorder,
    ) -> Result<SurfaceHandle, SinkError> {
        let mut fake = self.0.borrow_mut();
        if !fake.registered.contains(&output) || !fake.outputs.contains(&output) {
            return Err(SinkError::OutputGone);
        }
        if !fake.created || fake.closed {
            return Err(SinkError::NoLockObject);
        }
        // A fresh wl_surface: no role, nothing attached.
        fake.raw_get_lock_surface(false, false, output);
        fake.requests.push(Request::GetLockSurface(output));
        let handle = SurfaceHandle(fake.next_handle);
        fake.next_handle += 1;
        fake.surfaces.insert(
            handle,
            FakeSurface {
                output,
                sent: Vec::new(),
                acked_index: None,
                acked_size: None,
            },
        );
        Ok(handle)
    }

    fn ack_configure(&mut self, handle: SurfaceHandle, serial: u32) -> Result<(), SinkError> {
        let mut fake = self.0.borrow_mut();
        if fake.fail_ack {
            return Err(SinkError::Disconnected);
        }
        fake.requests.push(Request::Ack(handle, serial));
        let outcome = match fake.surfaces.get_mut(&handle) {
            None => Err(ProtocolError::DeadObject),
            Some(surface) => {
                let found = surface.sent.iter().position(|c| c.serial == serial);
                match found {
                    Some(index) if surface.acked_index.is_none_or(|acked| index > acked) => {
                        surface.acked_index = Some(index);
                        let c = surface.sent[index];
                        surface.acked_size = Some((c.width, c.height));
                        Ok(())
                    }
                    _ => Err(ProtocolError::InvalidSerial),
                }
            }
        };
        if let Err(error) = outcome {
            fake.error(error);
        }
        Ok(())
    }

    fn destroy_surface(&mut self, handle: SurfaceHandle) {
        let mut fake = self.0.borrow_mut();
        fake.requests.push(Request::DestroySurface(handle));
        if fake.surfaces.remove(&handle).is_none() {
            fake.error(ProtocolError::DeadObject);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Ev {
    Locked,
    Finished,
    Configure(OutputName),
    Add(OutputName),
    Remove(OutputName),
    Ack(OutputName),
    Unlock,
    Commit(OutputName),
}

struct Harness {
    fake: Rc<RefCell<Fake>>,
    lock: SessionLock<FakeSink>,
    mirror: PhaseMirror,
}

impl Harness {
    fn new() -> Self {
        Self::with_mirror(PhaseMirror::new())
    }

    fn with_mirror(mirror: PhaseMirror) -> Self {
        let fake = Rc::new(RefCell::new(Fake::default()));
        let lock = SessionLock::request(FakeSink(Rc::clone(&fake)), mirror.clone()).unwrap();
        Self { fake, lock, mirror }
    }

    /// Delivers an event the way the dispatcher would. The fake server only emits events it
    /// could legally send; a `locked` or `finished` it could not send is still delivered to the
    /// machine, as a hostile or buggy compositor would (the machine must ignore it).
    fn apply(&mut self, event: Ev) -> Option<Handled> {
        match event {
            Ev::Locked => {
                if self.fake.borrow().can_send_locked() {
                    self.fake.borrow_mut().send_locked();
                }
                Some(self.wire(WireEvent::locked(self.lock.generation())))
            }
            Ev::Finished => {
                if self.fake.borrow().can_send_finished() {
                    self.fake.borrow_mut().send_finished();
                }
                Some(self.wire(WireEvent::finished(self.lock.generation())))
            }
            Ev::Configure(name) => {
                let sent = self.fake.borrow_mut().send_configure(name);
                // No live surface: a configure for a surface the machine cannot have.
                let configure = sent.unwrap_or(Configure {
                    serial: 9000 + name.0,
                    width: 10,
                    height: 10,
                });
                Some(self.lock.on_configure(name, configure))
            }
            Ev::Add(name) => {
                self.fake.borrow_mut().outputs.insert(name);
                Some(self.lock.output_added(name, ()))
            }
            Ev::Remove(name) => {
                self.fake.borrow_mut().outputs.remove(&name);
                Some(self.lock.output_removed(name))
            }
            Ev::Ack(name) => {
                self.lock.ack_latest(name);
                None
            }
            Ev::Unlock => {
                if let Ok(sent) = self.lock.unlock() {
                    self.lock.confirm_unlock(sent, true);
                }
                None
            }
            Ev::Commit(name) => {
                // What the renderer of a later change does: commit only with a buffer of
                // exactly `commit_size`, never before it exists.
                if let Some((w, h)) = self.lock.commit_size(name) {
                    let handle = self.fake.borrow().handle_of(name).expect("live surface");
                    self.fake.borrow_mut().commit_buffer(handle, w, h);
                }
                None
            }
        }
    }

    fn wire(&mut self, event: WireEvent) -> Handled {
        self.lock.on_wire_event(event)
    }

    fn run(&mut self, events: &[Ev]) {
        for event in events {
            self.apply(*event);
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.fake.borrow().requests.clone()
    }

    fn errors(&self) -> Vec<ProtocolError> {
        self.fake.borrow().errors.clone()
    }

    fn assert_clean(&self) {
        assert_eq!(self.errors(), Vec::new(), "protocol errors");
        assert_eq!(
            self.mirror.get(),
            self.lock.state(),
            "mirror agrees with the state"
        );
    }

    /// The rules that hold after any sequence of events.
    fn assert_invariants(&self, events: &[Ev]) {
        let fake = self.fake.borrow();
        assert!(fake.errors.is_empty(), "{events:?}: {:?}", fake.errors);
        let unlocks = fake.count(&Request::Unlock);
        let destroys = fake.count(&Request::Destroy);
        assert!(
            unlocks <= 1 && destroys <= 1 && unlocks + destroys <= 1,
            "{events:?}"
        );
        let state = self.lock.state();
        assert_eq!(self.mirror.get(), state, "{events:?}");
        assert_eq!(unlocks == 1, state == LockState::Unlocked, "{events:?}");
        assert_eq!(destroys == 1, state == LockState::Refused, "{events:?}");
        if state == LockState::Ended {
            assert_eq!(
                unlocks + destroys,
                0,
                "an ended lock sends nothing: {events:?}"
            );
        }
        if matches!(state, LockState::Unlocked | LockState::Refused) {
            assert!(
                fake.surfaces.is_empty(),
                "surfaces left after the end: {events:?}"
            );
        }
        let mut live_outputs = BTreeSet::new();
        for surface in fake.surfaces.values() {
            assert!(live_outputs.insert(surface.output), "{events:?}");
        }
    }
}

fn ev_alphabet() -> Vec<Ev> {
    let mut all = vec![Ev::Locked, Ev::Finished, Ev::Unlock];
    for name in [A, B] {
        all.extend([
            Ev::Configure(name),
            Ev::Add(name),
            Ev::Remove(name),
            Ev::Ack(name),
            Ev::Commit(name),
        ]);
    }
    all
}

// ---- the happy path and each rule -----------------------------------------------------------

#[test]
fn locks_acks_commits_and_unlocks_in_the_one_valid_order() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Add(B), Ev::Configure(A), Ev::Configure(B)]);
    assert_eq!(h.lock.state(), LockState::Pending);
    assert_eq!(
        h.lock.commit_size(A),
        None,
        "no commit before the first ack"
    );
    h.run(&[
        Ev::Ack(A),
        Ev::Ack(B),
        Ev::Commit(A),
        Ev::Commit(B),
        Ev::Locked,
    ]);
    assert_eq!(h.lock.state(), LockState::Locked);
    h.run(&[Ev::Commit(A), Ev::Unlock]);
    assert_eq!(h.lock.state(), LockState::Unlocked);
    let requests = h.requests();
    let unlock = requests.iter().position(|r| *r == Request::Unlock).unwrap();
    assert_eq!(requests[0], Request::Lock);
    assert!(
        requests[unlock + 1..]
            .iter()
            .all(|r| matches!(r, Request::DestroySurface(_))),
        "unlock first, then the surfaces: {requests:?}"
    );
    assert_eq!(requests.len() - unlock - 1, 2);
    h.assert_clean();
}

#[test]
fn unlock_before_locked_sends_nothing() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A)]);
    let before = h.requests();
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::NotLocked(LockState::Pending))
    );
    assert_eq!(h.requests(), before);
    assert_eq!(h.lock.state(), LockState::Pending);
    h.assert_clean();
}

#[test]
fn unlock_twice_sends_one_request() {
    let mut h = Harness::new();
    h.run(&[Ev::Locked]);
    let sent = h.lock.unlock().unwrap();
    assert_eq!(h.lock.state(), LockState::UnlockSent);
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::NotLocked(LockState::UnlockSent))
    );
    assert_eq!(h.lock.confirm_unlock(sent, true), Handled::Applied);
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::NotLocked(LockState::Unlocked))
    );
    assert_eq!(h.fake.borrow().count(&Request::Unlock), 1);
    h.assert_clean();
}

#[test]
fn finished_before_locked_is_a_refusal_with_destroy_and_never_an_unlock() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A), Ev::Finished]);
    assert_eq!(h.lock.state(), LockState::Refused);
    // A late `locked` is ignored and builds nothing: still refused, unlock still impossible.
    assert_eq!(
        h.apply(Ev::Locked),
        Some(Handled::Ignored(Ignored::UnexpectedLocked(
            LockState::Refused
        )))
    );
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::NotLocked(LockState::Refused))
    );
    let requests = h.requests();
    assert_eq!(requests[0], Request::Lock);
    assert_eq!(requests[1], Request::GetLockSurface(A));
    assert_eq!(requests[2], Request::Destroy);
    assert!(matches!(requests[3], Request::DestroySurface(_)));
    assert_eq!(requests.len(), 4);
    h.assert_clean();
}

#[test]
fn finished_after_locked_sends_nothing_and_blocks_unlock() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A), Ev::Ack(A), Ev::Locked]);
    let before = h.requests();
    assert_eq!(h.apply(Ev::Finished), Some(Handled::Applied));
    assert_eq!(h.lock.state(), LockState::Ended);
    assert_eq!(h.requests(), before, "ended sends nothing");
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::NotLocked(LockState::Ended))
    );
    // Everything late is ignored and sends nothing.
    assert_eq!(
        h.apply(Ev::Finished),
        Some(Handled::Ignored(Ignored::UnexpectedFinished(
            LockState::Ended
        )))
    );
    h.run(&[
        Ev::Locked,
        Ev::Add(B),
        Ev::Remove(A),
        Ev::Configure(A),
        Ev::Ack(A),
        Ev::Unlock,
    ]);
    assert_eq!(h.requests(), before);
    h.assert_clean();
}

#[test]
fn a_second_locked_and_locked_after_finished_are_ignored() {
    let mut h = Harness::new();
    h.run(&[Ev::Locked]);
    assert_eq!(
        h.apply(Ev::Locked),
        Some(Handled::Ignored(Ignored::UnexpectedLocked(
            LockState::Locked
        )))
    );
    let sent = h.lock.unlock().unwrap();
    h.lock.confirm_unlock(sent, true);
    assert_eq!(
        h.apply(Ev::Locked),
        Some(Handled::Ignored(Ignored::UnexpectedLocked(
            LockState::Unlocked
        )))
    );
    assert_eq!(h.fake.borrow().count(&Request::Unlock), 1);
    h.assert_clean();
}

#[test]
fn finished_twice_is_ignored() {
    let mut h = Harness::new();
    h.run(&[Ev::Finished]);
    assert_eq!(
        h.apply(Ev::Finished),
        Some(Handled::Ignored(Ignored::UnexpectedFinished(
            LockState::Refused
        )))
    );
    assert_eq!(h.fake.borrow().count(&Request::Destroy), 1);
    h.assert_clean();
}

#[test]
fn finished_racing_unlock_sends_at_most_one_end() {
    // `finished` arrives just before the app's unlock, and just after it.
    let mut before = Harness::new();
    before.run(&[Ev::Locked, Ev::Finished, Ev::Unlock]);
    assert_eq!(before.requests(), vec![Request::Lock]);
    before.assert_clean();

    let mut after = Harness::new();
    after.run(&[Ev::Locked, Ev::Unlock, Ev::Finished]);
    assert_eq!(after.requests(), vec![Request::Lock, Request::Unlock]);
    assert_eq!(after.lock.state(), LockState::Unlocked);
    after.assert_clean();
}

#[test]
fn a_second_add_of_the_same_output_makes_no_second_surface() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A)]);
    assert_eq!(
        h.apply(Ev::Add(A)),
        Some(Handled::Ignored(Ignored::DuplicateOutput(A)))
    );
    assert_eq!(h.fake.borrow().count(&Request::GetLockSurface(A)), 1);
    h.assert_clean();
}

#[test]
fn output_removed_while_locked_destroys_only_its_surface_and_may_return() {
    let mut h = Harness::new();
    h.run(&[
        Ev::Add(A),
        Ev::Add(B),
        Ev::Configure(A),
        Ev::Ack(A),
        Ev::Locked,
    ]);
    h.run(&[Ev::Remove(A)]);
    assert_eq!(h.fake.borrow().surfaces.len(), 1);
    assert_eq!(h.lock.state(), LockState::Locked);
    // The same global comes back (re-plug): a new surface, no duplicate_output.
    h.run(&[Ev::Add(A), Ev::Configure(A), Ev::Ack(A), Ev::Commit(A)]);
    assert_eq!(h.fake.borrow().surfaces.len(), 2);
    h.run(&[
        Ev::Unlock,
        Ev::Remove(B),
        Ev::Add(B),
        Ev::Configure(B),
        Ev::Ack(B),
    ]);
    h.assert_clean();
}

#[test]
fn an_output_that_vanishes_between_announcement_and_surface_is_left_blank() {
    let mut h = Harness::new();
    // The global is gone by the time the request would go out: the sink refuses, no request.
    let sink_error = h.lock.output_added(A, ());
    assert_eq!(
        sink_error,
        Handled::Ignored(Ignored::SurfaceNotCreated(A, SinkError::OutputGone))
    );
    assert_eq!(h.requests(), vec![Request::Lock]);
    assert!(
        h.fake.borrow().registered.is_empty(),
        "the registration is undone"
    );
    h.assert_clean();
}

#[test]
fn remove_before_the_first_configure_and_late_configures_for_it() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Remove(A)]);
    assert_eq!(
        h.apply(Ev::Configure(A)),
        Some(Handled::Ignored(Ignored::UnknownOutput(A)))
    );
    assert_eq!(h.lock.ack_latest(A), None);
    h.assert_clean();
}

#[test]
fn a_configure_for_an_unknown_surface_is_ignored() {
    let mut h = Harness::new();
    let configure = Configure {
        serial: 7,
        width: 10,
        height: 10,
    };
    assert_eq!(
        h.lock.on_configure(B, configure),
        Handled::Ignored(Ignored::UnknownOutput(B))
    );
    assert_eq!(h.requests(), vec![Request::Lock]);
}

#[test]
fn back_to_back_configures_ack_only_the_newest_once() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A), Ev::Configure(A)]);
    let newest = h.fake.borrow().surfaces.values().next().unwrap().sent[1];
    assert_eq!(h.lock.ack_latest(A), Some(newest));
    assert_eq!(h.lock.ack_latest(A), None, "never twice");
    let acks: Vec<_> = h
        .requests()
        .into_iter()
        .filter(|r| matches!(r, Request::Ack(..)))
        .collect();
    assert_eq!(acks.len(), 1);
    assert_eq!(h.lock.commit_size(A), Some((newest.width, newest.height)));
    // The next configure is acked on its own, later.
    h.run(&[Ev::Configure(A), Ev::Ack(A), Ev::Commit(A)]);
    h.assert_clean();
}

#[test]
fn commit_size_follows_the_acked_configure_not_the_latest() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A), Ev::Ack(A)]);
    let first = h.lock.commit_size(A).unwrap();
    // A newer configure that is not acked yet leaves the old size right for a commit.
    h.run(&[Ev::Configure(A)]);
    assert_eq!(h.lock.commit_size(A), Some(first));
    h.run(&[Ev::Commit(A), Ev::Ack(A), Ev::Commit(A)]);
    h.assert_clean();
}

#[test]
fn an_ack_with_nothing_to_ack_sends_nothing() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Ack(A)]);
    assert!(
        !h.requests().iter().any(|r| matches!(r, Request::Ack(..))),
        "no ack without a configure"
    );
    assert_eq!(h.lock.ack_latest(B), None);
}

#[test]
fn zero_size_and_repeated_serials_are_not_recorded() {
    let (recorder, mut acker) = configure_pair();
    let zero = Configure {
        serial: 1,
        width: 0,
        height: 10,
    };
    assert_eq!(recorder.record(zero), Recorded::ZeroSize);
    assert_eq!(acker.ack_latest(), None);
    let ok = Configure {
        serial: 2,
        width: 10,
        height: 10,
    };
    assert_eq!(recorder.record(ok), Recorded::Newest);
    assert_eq!(recorder.record(ok), Recorded::DuplicateSerial);
    assert_eq!(acker.ack_latest(), Some(ok));
    assert_eq!(
        recorder.record(ok),
        Recorded::DuplicateSerial,
        "the acked serial again"
    );
    assert_eq!(acker.ack_latest(), None);
    assert_eq!(acker.acked(), Some(ok));
}

#[test]
fn a_recorder_on_another_thread_and_the_acker_never_ack_twice_or_out_of_order() {
    fn is_send<T: Send>() {}
    is_send::<ConfigureRecorder>();
    let (recorder, mut acker) = configure_pair();
    let total = 20_000_u32;
    let writer = std::thread::spawn(move || {
        for serial in 1..=total {
            recorder.record(Configure {
                serial,
                width: 5,
                height: 5,
            });
        }
    });
    let mut acked = Vec::new();
    while acked.last().is_none_or(|last: &u32| *last < total) {
        if let Some(configure) = acker.ack_latest() {
            acked.push(configure.serial);
        } else if writer.is_finished() {
            break;
        }
    }
    writer.join().unwrap();
    assert!(
        acked.windows(2).all(|w| w[0] < w[1]),
        "strictly increasing, no repeats"
    );
    if let Some(configure) = acker.ack_latest() {
        acked.push(configure.serial);
    }
    assert_eq!(acked.last(), Some(&total));
}

#[test]
fn an_unlock_that_cannot_be_sent_is_unconfirmed_and_is_not_retried() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Locked]);
    h.fake.borrow_mut().fail_unlock = true;
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::Send(SinkError::Disconnected))
    );
    assert_eq!(h.lock.state(), LockState::UnlockUnconfirmed);
    h.fake.borrow_mut().fail_unlock = false;
    assert_eq!(
        h.lock.unlock(),
        Err(UnlockError::NotLocked(LockState::UnlockUnconfirmed))
    );
    assert_eq!(h.fake.borrow().count(&Request::Unlock), 0);
    assert!(LockState::UnlockUnconfirmed.may_hold_lock());
    h.assert_clean();
}

#[test]
fn an_event_of_another_lock_object_is_ignored() {
    let old = Harness::new();
    let mut new = Harness::new();
    assert_ne!(old.lock.generation(), new.lock.generation());
    let stale = WireEvent::locked(old.lock.generation());
    assert_eq!(new.wire(stale), Handled::Ignored(Ignored::StaleGeneration));
    assert_eq!(new.lock.state(), LockState::Pending);
    assert_eq!(
        new.wire(WireEvent::finished(old.lock.generation())),
        Handled::Ignored(Ignored::StaleGeneration)
    );
    assert_eq!(new.lock.state(), LockState::Pending);
    // The right generation still works, and the old lock is not disturbed.
    assert_eq!(
        new.wire(WireEvent::locked(new.lock.generation())),
        Handled::Applied
    );
    assert_eq!(old.lock.state(), LockState::Pending);
    old.assert_clean();
    new.assert_clean();
}

#[test]
fn unlock_is_unconfirmed_until_the_round_trip_is_reported() {
    // Sent, round trip ok: Unlocked.
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Locked]);
    let sent = h.lock.unlock().unwrap();
    assert_eq!(h.lock.state(), LockState::UnlockSent);
    assert_eq!(h.mirror.get(), LockState::UnlockSent);
    assert!(h.mirror.get().may_hold_lock());
    assert_eq!(h.lock.confirm_unlock(sent, true), Handled::Applied);
    assert_eq!(h.lock.state(), LockState::Unlocked);
    assert_eq!(h.mirror.get(), LockState::Unlocked);
    h.assert_clean();

    // Round trip failed: UnlockUnconfirmed, still may hold a lock.
    let mut h = Harness::new();
    h.run(&[Ev::Locked]);
    let sent = h.lock.unlock().unwrap();
    assert_eq!(h.lock.confirm_unlock(sent, false), Handled::Applied);
    assert_eq!(h.lock.state(), LockState::UnlockUnconfirmed);
    assert!(h.mirror.get().may_hold_lock());
    h.assert_clean();

    // A confirmation of another lock changes nothing.
    let mut one = Harness::new();
    let mut other = Harness::new();
    one.run(&[Ev::Locked]);
    other.run(&[Ev::Locked]);
    let sent = one.lock.unlock().unwrap();
    assert_eq!(
        other.lock.confirm_unlock(sent, true),
        Handled::Ignored(Ignored::UnexpectedConfirm(LockState::Locked))
    );
    assert_eq!(other.lock.state(), LockState::Locked);
}

#[test]
fn a_thread_that_ends_with_an_unconfirmed_unlock_is_abandoned() {
    let mirror = PhaseMirror::new();
    let exit = RecordingExit::default();
    let outcome = guard_lock_thread(&mirror, &exit, || {
        let mut h = Harness::with_mirror(mirror.clone());
        h.run(&[Ev::Locked]);
        // The `UnlockSent` is dropped without `confirm_unlock`.
        drop(h.lock.unlock().unwrap());
    });
    assert_eq!(outcome, GuardOutcome::Abandoned { panicked: false });
    assert_eq!(exit.0.get(), Some(70));

    // The same with a round trip that failed.
    let mirror = PhaseMirror::new();
    let exit = RecordingExit::default();
    let outcome = guard_lock_thread(&mirror, &exit, || {
        let mut h = Harness::with_mirror(mirror.clone());
        h.run(&[Ev::Locked]);
        let sent = h.lock.unlock().unwrap();
        h.lock.confirm_unlock(sent, false);
    });
    assert_eq!(outcome, GuardOutcome::Abandoned { panicked: false });

    // Confirmed: a clean end.
    let mirror = PhaseMirror::new();
    let exit = RecordingExit::default();
    let outcome = guard_lock_thread(&mirror, &exit, || {
        let mut h = Harness::with_mirror(mirror.clone());
        h.run(&[Ev::Locked]);
        let sent = h.lock.unlock().unwrap();
        h.lock.confirm_unlock(sent, true);
    });
    assert_eq!(outcome, GuardOutcome::Returned(LockState::Unlocked));
    assert_eq!(exit.0.get(), None);
}

#[test]
fn a_failed_ack_leaves_the_surface_unusable() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A)]);
    h.fake.borrow_mut().fail_ack = true;
    assert_eq!(h.lock.ack_latest(A), None);
    assert_eq!(h.lock.commit_size(A), None);
    // Even once the sink works again, no ack and no commit size for this surface.
    h.fake.borrow_mut().fail_ack = false;
    h.run(&[Ev::Configure(A)]);
    assert_eq!(h.lock.ack_latest(A), None);
    assert_eq!(h.lock.commit_size(A), None);
    assert!(!h.requests().iter().any(|r| matches!(r, Request::Ack(..))));
    h.assert_clean();
}

#[test]
fn the_machine_owns_the_order_of_output_registration() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A)]);
    assert!(h.fake.borrow().registered.contains(&A));
    // A second proxy for the same name is refused before any surface.
    assert_eq!(
        h.lock.output_added(A, ()),
        Handled::Ignored(Ignored::DuplicateOutput(A))
    );
    assert_eq!(h.fake.borrow().count(&Request::GetLockSurface(A)), 1);
    h.run(&[Ev::Remove(A)]);
    assert!(
        h.fake.borrow().registered.is_empty(),
        "forgotten on removal"
    );
    // After the lock ends, a removal still forgets the proxy but sends nothing.
    h.run(&[Ev::Add(B), Ev::Locked, Ev::Finished]);
    let before = h.requests();
    h.run(&[Ev::Remove(B)]);
    assert!(h.fake.borrow().registered.is_empty());
    assert_eq!(h.requests(), before);
    h.assert_clean();
}

// ---- exhaustive and random event orders --------------------------------------------------

#[test]
fn no_order_of_events_up_to_depth_five_makes_a_protocol_error() {
    let alphabet = ev_alphabet();
    let base = alphabet.len();
    for code in 0..base.pow(5) {
        let events: Vec<Ev> = (0..5)
            .map(|i| alphabet[code / base.pow(i) % base])
            .collect();
        let mut h = Harness::new();
        h.run(&events);
        h.assert_invariants(&events);
    }
}

#[test]
fn no_random_long_order_of_events_makes_a_protocol_error() {
    let alphabet = ev_alphabet();
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..20_000 {
        let events: Vec<Ev> = (0..40)
            .map(|_| alphabet[usize::try_from(next() % alphabet.len() as u64).unwrap()])
            .collect();
        let mut h = Harness::new();
        h.run(&events);
        h.assert_invariants(&events);
    }
}

// ---- the fake compositor itself catches each error ------------------------------------------

#[test]
fn the_fake_compositor_catches_every_protocol_error() {
    let fresh = || {
        let fake = Rc::new(RefCell::new(Fake::default()));
        fake.borrow_mut().outputs.insert(A);
        let mut sink = FakeSink(Rc::clone(&fake));
        sink.send_lock(LockGeneration::next()).unwrap();
        sink.register_output(A, ());
        (fake, sink)
    };
    let errors = |fake: &Rc<RefCell<Fake>>| fake.borrow().errors.clone();

    let (fake, mut sink) = fresh();
    fake.borrow_mut().send_locked();
    sink.send_destroy(SendDestroy(())).unwrap();
    assert_eq!(errors(&fake), vec![ProtocolError::InvalidDestroy]);

    let (fake, mut sink) = fresh();
    sink.send_unlock(SendUnlock(())).unwrap();
    assert_eq!(errors(&fake), vec![ProtocolError::InvalidUnlock]);

    let (fake, mut sink) = fresh();
    let (recorder, _) = configure_pair();
    sink.create_surface(A, recorder.clone()).unwrap();
    sink.create_surface(A, recorder).unwrap();
    assert_eq!(errors(&fake), vec![ProtocolError::DuplicateOutput]);

    let (fake, _) = fresh();
    fake.borrow_mut().raw_get_lock_surface(true, false, B);
    fake.borrow_mut().raw_get_lock_surface(false, true, B);
    assert_eq!(
        errors(&fake),
        vec![ProtocolError::Role, ProtocolError::AlreadyConstructed]
    );

    let (fake, mut sink) = fresh();
    let (recorder, _) = configure_pair();
    let handle = sink.create_surface(A, recorder).unwrap();
    fake.borrow_mut().commit_buffer(handle, 10, 10);
    fake.borrow_mut().commit_null(handle);
    let c = fake.borrow_mut().send_configure(A).unwrap();
    sink.ack_configure(handle, c.serial).unwrap();
    fake.borrow_mut()
        .commit_buffer(handle, c.width + 1, c.height);
    fake.borrow_mut().commit_buffer(handle, c.width, c.height);
    assert_eq!(
        errors(&fake),
        vec![
            ProtocolError::CommitBeforeFirstAck,
            ProtocolError::NullBuffer,
            ProtocolError::DimensionsMismatch
        ]
    );

    let (fake, mut sink) = fresh();
    let (recorder, _) = configure_pair();
    let handle = sink.create_surface(A, recorder).unwrap();
    let first = fake.borrow_mut().send_configure(A).unwrap();
    let second = fake.borrow_mut().send_configure(A).unwrap();
    sink.ack_configure(handle, second.serial).unwrap();
    sink.ack_configure(handle, second.serial).unwrap(); // twice
    sink.ack_configure(handle, first.serial).unwrap(); // older
    sink.ack_configure(handle, 4242).unwrap(); // never sent
    assert_eq!(errors(&fake), vec![ProtocolError::InvalidSerial; 3]);
}

// ---- exit and panic rules ---------------------------------------------------------------

#[derive(Default)]
struct RecordingExit(Cell<Option<i32>>);

impl Exit for RecordingExit {
    fn exit(&self, code: i32) {
        assert_eq!(self.0.replace(Some(code)), None, "exits once");
    }
}

fn guarded(events: &[Ev], panics: bool) -> (GuardOutcome, Option<i32>) {
    let mirror = PhaseMirror::new();
    let exit = RecordingExit::default();
    let outcome = guard_lock_thread(&mirror, &exit, || {
        let mut h = Harness::with_mirror(mirror.clone());
        h.run(events);
        if panics {
            panic!("the lock thread failed");
        }
    });
    (outcome, exit.0.get())
}

#[test]
fn a_panic_while_locked_or_pending_abandons_with_status_70() {
    let (outcome, code) = guarded(&[Ev::Locked], true);
    assert_eq!(outcome, GuardOutcome::Abandoned { panicked: true });
    assert_eq!(code, Some(EXIT_ABANDONED));
    assert_eq!(EXIT_ABANDONED, 70);
    // Pending: the request is out, so the compositor may lock after the thread is gone.
    let (outcome, code) = guarded(&[Ev::Add(A)], true);
    assert_eq!(outcome, GuardOutcome::Abandoned { panicked: true });
    assert_eq!(code, Some(70));
}

#[test]
fn a_panic_in_a_state_that_holds_no_lock_exits_normally() {
    for (events, state) in [
        (&[Ev::Finished][..], LockState::Refused),
        (&[Ev::Locked, Ev::Unlock][..], LockState::Unlocked),
        (&[Ev::Locked, Ev::Finished][..], LockState::Ended),
    ] {
        let (outcome, code) = guarded(events, true);
        assert_eq!(outcome, GuardOutcome::Panicked(state));
        assert_eq!(code, None);
    }
    // Before `lock` was ever sent.
    let mirror = PhaseMirror::new();
    let exit = RecordingExit::default();
    let outcome = guard_lock_thread(&mirror, &exit, || panic!("before the request"));
    assert_eq!(outcome, GuardOutcome::Panicked(LockState::NotRequested));
    assert_eq!(exit.0.get(), None);
}

#[test]
fn a_body_that_returns_while_a_session_may_be_locked_abandons_too() {
    let (outcome, code) = guarded(&[Ev::Locked], false);
    assert_eq!(outcome, GuardOutcome::Abandoned { panicked: false });
    assert_eq!(code, Some(70));
    let (outcome, code) = guarded(&[Ev::Locked, Ev::Unlock], false);
    assert_eq!(outcome, GuardOutcome::Returned(LockState::Unlocked));
    assert_eq!(code, None);
}

#[test]
fn a_panic_inside_the_unlock_send_still_reads_locked() {
    let mirror = PhaseMirror::new();
    let exit = RecordingExit::default();
    let outcome = guard_lock_thread(&mirror, &exit, || {
        let mut h = Harness::with_mirror(mirror.clone());
        h.run(&[Ev::Locked]);
        h.fake.borrow_mut().panic_on_unlock = true;
        let _ = h.lock.unlock();
    });
    assert_eq!(outcome, GuardOutcome::Abandoned { panicked: true });
    assert_eq!(exit.0.get(), Some(70));
}

#[test]
fn an_unknown_mirror_byte_reads_as_locked() {
    assert_eq!(LockState::from_u8(200), LockState::Locked);
    for state in [
        LockState::NotRequested,
        LockState::Pending,
        LockState::Locked,
        LockState::Unlocked,
        LockState::Ended,
        LockState::Refused,
        LockState::UnlockUnconfirmed,
        LockState::UnlockSent,
    ] {
        assert_eq!(LockState::from_u8(state.to_u8()), state);
    }
}

// ---- no destroying Drop, one place for each privileged request -----------------------------

const STATE_SRC: &str = include_str!("session_lock_state.rs");
const WIRE_SRC: &str = include_str!("session_lock.rs");
const TESTS_SRC: &str = include_str!("session_lock_tests.rs");

/// The text that mounts the test module: the one `#[cfg(test)]` of the production files.
const TEST_MOUNT: &str = "#[cfg(test)]\n#[path = \"session_lock_tests.rs\"]\nmod tests;";

/// A source without its test module: cut at the explicit mount of the tests, which must be the
/// only `#[cfg(test)]` of `session_lock_state.rs` (and `session_lock.rs` has none).
fn production(source: &str) -> &str {
    source.split(TEST_MOUNT).next().unwrap()
}

/// Code lines (no comments) of a source, without its test module.
fn code_lines(source: &str) -> Vec<&str> {
    production(source)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect()
}

fn count(source: &str, needle: &str, skip: &str) -> usize {
    code_lines(source)
        .iter()
        .filter(|line| line.contains(needle) && !line.contains(skip))
        .count()
}

#[test]
fn the_test_mount_is_the_only_cfg_test_of_the_production_files() {
    let cfg_test = concat!("#[cfg", "(test)]");
    assert!(STATE_SRC.contains(TEST_MOUNT));
    assert_eq!(STATE_SRC.matches(cfg_test).count(), 1);
    assert!(STATE_SRC.ends_with(&format!("{TEST_MOUNT}\n")));
    assert_eq!(WIRE_SRC.matches(cfg_test).count(), 0);
}

#[test]
fn no_lock_type_has_a_drop_impl_or_needs_drop() {
    let drop_impl = concat!("Dr", "op for");
    for source in [STATE_SRC, WIRE_SRC, TESTS_SRC] {
        let all: Vec<&str> = source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect();
        assert!(
            !all.iter().any(|line| line.contains(drop_impl)),
            "a lock type must not have a Drop impl"
        );
    }
    assert!(!std::mem::needs_drop::<LockedSession>());
    assert!(!std::mem::needs_drop::<SendUnlock>());
    assert!(!std::mem::needs_drop::<SendDestroy>());
    assert!(!std::mem::needs_drop::<UnlockSent>());
    assert!(!std::mem::needs_drop::<WireEvent>());
    assert!(!std::mem::needs_drop::<LockState>());
}

#[test]
fn each_privileged_value_and_request_has_one_place() {
    // Made once (struct definitions aside)...
    assert_eq!(count(STATE_SRC, "SendUnlock(())", "struct "), 1);
    assert_eq!(count(STATE_SRC, "SendDestroy(())", "struct "), 1);
    assert_eq!(count(STATE_SRC, "LockedSession(())", "struct "), 1);
    // ...and used once.
    assert_eq!(count(STATE_SRC, ".send_unlock(", "fn "), 1);
    assert_eq!(count(STATE_SRC, ".send_destroy(", "fn "), 1);
    let unlock_line = code_lines(STATE_SRC)
        .into_iter()
        .position(|l| l.contains(".send_unlock("))
        .unwrap();
    let enclosing = code_lines(STATE_SRC)[..unlock_line]
        .iter()
        .rev()
        .find(|l| l.contains("fn "))
        .copied()
        .unwrap();
    assert!(enclosing.contains("fn unlock<S: LockSink>"), "{enclosing}");
    // The wire: one `unlock_and_destroy` call, no other destroy of the lock object.
    assert_eq!(count(WIRE_SRC, ".unlock_and_destroy()", "fn "), 1);
    assert_eq!(count(WIRE_SRC, "lock.destroy()", "surface.destroy()"), 1);
}

// ---- the lock surface's sole committer: reconfigure, ack, set the destination, present --------

fn size_of(configure: Configure) -> (u32, u32) {
    (configure.width, configure.height)
}

/// What the loop thread does for one frame of an output's lock surface (see
/// `prepare_lock_frame`): the sizes the swapchain was reconfigured to, in order, and the outcome.
fn prepare(
    h: &mut Harness,
    name: OutputName,
    known: (u32, u32),
    was_ready: bool,
) -> (Prepared, (u32, u32), Vec<(u32, u32)>) {
    let mut resized = Vec::new();
    let lock = &mut h.lock;
    let (prepared, size) = prepare_lock_frame(
        known,
        was_ready,
        &mut |size| {
            resized.push(size);
            true
        },
        &mut |expect| lock.ack_latest_if(name, expect),
    );
    (prepared, size, resized)
}

/// The present that follows a prepared frame: a buffer of the swapchain's size.
fn present(h: &Harness, name: OutputName, size: (u32, u32)) {
    let handle = h.fake.borrow().handle_of(name).expect("live surface");
    h.fake.borrow_mut().commit_buffer(handle, size.0, size.1);
}

fn acked_serials(h: &Harness) -> Vec<u32> {
    h.requests()
        .iter()
        .filter_map(|r| match r {
            Request::Ack(_, serial) => Some(*serial),
            _ => None,
        })
        .collect()
}

fn pending(h: &Harness, name: OutputName) -> Configure {
    h.lock
        .pending_configure(name)
        .expect("an unacked configure")
}

#[test]
fn ack_if_acks_only_the_expected_size_and_only_once() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A)]);
    let first = pending(&h, A);
    let wrong = (first.width + 1, first.height);
    assert_eq!(h.lock.ack_latest_if(A, wrong), AckIf::Stale(first));
    assert!(acked_serials(&h).is_empty(), "a wrong size acks nothing");
    assert_eq!(h.lock.commit_size(A), None);
    assert_eq!(h.lock.ack_latest_if(A, size_of(first)), AckIf::Acked(first));
    assert_eq!(h.lock.ack_latest_if(A, size_of(first)), AckIf::Nothing);
    assert_eq!(acked_serials(&h), vec![first.serial]);
    assert_eq!(h.lock.pending_configure(A), None);
    assert_eq!(h.lock.commit_size(A), Some(size_of(first)));
    assert_eq!(h.lock.ack_latest_if(B, (1, 1)), AckIf::Failed);
    h.assert_clean();
}

#[test]
fn a_configure_with_a_frame_queued_is_prepared_for_before_it_is_acked() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A)]);
    let c1 = pending(&h, A);
    let (prepared, size, resized) = prepare(&mut h, A, size_of(c1), false);
    assert_eq!((prepared, size), (Prepared::Ready, size_of(c1)));
    assert_eq!(resized, vec![size_of(c1)]);
    present(&h, A, size);
    // A frame is queued; a configure of another size arrives. The queued frame is not
    // presented at the old size: the swapchain is reconfigured first, then the ack.
    h.run(&[Ev::Configure(A)]);
    let c2 = pending(&h, A);
    assert_ne!(size_of(c1), size_of(c2));
    let (prepared, size, resized) = prepare(&mut h, A, size_of(c2), true);
    assert_eq!((prepared, size), (Prepared::Ready, size_of(c2)));
    assert_eq!(resized, vec![size_of(c2)]);
    present(&h, A, size);
    assert_eq!(acked_serials(&h), vec![c1.serial, c2.serial]);
    h.assert_clean();
}

#[test]
fn two_configures_with_a_frame_queued_ack_only_the_newest_after_reconfiguring_for_it() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A)]);
    let c1 = pending(&h, A);
    let (prepared, size, _) = prepare(&mut h, A, size_of(c1), false);
    assert_eq!(prepared, Prepared::Ready);
    present(&h, A, size);
    // Two configures arrive before the queued frame is drawn; the loop heard of the first.
    h.run(&[Ev::Configure(A)]);
    let c2 = pending(&h, A);
    h.run(&[Ev::Configure(A)]);
    let c3 = pending(&h, A);
    assert_ne!(size_of(c2), size_of(c3));
    // A commit at the acked size stays valid while the newer configures wait.
    present(&h, A, size);
    let (prepared, size, resized) = prepare(&mut h, A, size_of(c2), true);
    assert_eq!((prepared, size), (Prepared::Ready, size_of(c3)));
    assert_eq!(
        resized,
        vec![size_of(c2), size_of(c3)],
        "reconfigured for the newer size before the ack"
    );
    present(&h, A, size);
    assert_eq!(
        acked_serials(&h),
        vec![c1.serial, c3.serial],
        "the middle configure was never acked, the newest once"
    );
    h.assert_clean();
}

#[test]
fn a_commit_at_the_old_size_after_a_newer_ack_is_what_the_fake_compositor_rejects() {
    // The order the sole committer must never produce: ack the newest, commit the old size.
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A)]);
    let c1 = pending(&h, A);
    assert_eq!(h.lock.ack_latest_if(A, size_of(c1)), AckIf::Acked(c1));
    h.run(&[Ev::Configure(A)]);
    let c2 = pending(&h, A);
    assert_eq!(h.lock.ack_latest_if(A, size_of(c2)), AckIf::Acked(c2));
    present(&h, A, size_of(c1));
    assert_eq!(h.errors(), vec![ProtocolError::DimensionsMismatch]);
}

#[test]
fn a_frame_is_not_ready_when_the_resize_or_the_ack_fails() {
    let mut h = Harness::new();
    h.run(&[Ev::Add(A), Ev::Configure(A)]);
    let c1 = pending(&h, A);
    let mut acks = 0;
    let (prepared, _) = prepare_lock_frame(size_of(c1), false, &mut |_| false, &mut |_| {
        acks += 1;
        AckIf::Failed
    });
    assert_eq!(
        (prepared, acks),
        (Prepared::NotReady, 0),
        "no ack without a swapchain"
    );
    h.fake.borrow_mut().fail_ack = true;
    let (prepared, _, _) = prepare(&mut h, A, size_of(c1), false);
    assert_eq!(prepared, Prepared::NotReady);
    assert_eq!(
        h.lock.commit_size(A),
        None,
        "nothing may be committed after a failed ack"
    );
    h.assert_clean();
}

#[test]
fn nothing_to_ack_is_ready_only_after_an_ack_happened() {
    let size = (10, 10);
    let mut ok = |_: (u32, u32)| true;
    let (first, _) = prepare_lock_frame(size, false, &mut ok, &mut |_| AckIf::Nothing);
    assert_eq!(
        first,
        Prepared::NotReady,
        "a rescale before the first ack presents nothing"
    );
    let (rescale, _) = prepare_lock_frame(size, true, &mut ok, &mut |_| AckIf::Nothing);
    assert_eq!(rescale, Prepared::Ready);
}

#[test]
fn preparing_gives_up_after_a_bounded_number_of_newer_configures() {
    let mut resizes = 0;
    let mut serial = 0;
    let (prepared, _) = prepare_lock_frame(
        (10, 10),
        true,
        &mut |_| {
            resizes += 1;
            true
        },
        &mut |_| {
            serial += 1;
            AckIf::Stale(Configure {
                serial,
                width: 10 + serial,
                height: 10,
            })
        },
    );
    assert_eq!(prepared, Prepared::NotReady);
    assert_eq!(resizes, 8);
}

#[test]
fn the_exit_status_follows_the_lock_state() {
    let all = [
        (LockState::NotRequested, None, None),
        (LockState::Pending, Some(70), Some(70)),
        (LockState::Locked, Some(70), Some(70)),
        (LockState::UnlockSent, Some(70), Some(70)),
        (LockState::UnlockUnconfirmed, Some(70), Some(70)),
        (LockState::Unlocked, Some(0), Some(0)),
        (LockState::Ended, None, Some(65)),
        (LockState::Refused, None, Some(64)),
    ];
    for (state, forced, status) in all {
        assert_eq!(forced_exit(state, false), forced, "{state:?}");
        assert_eq!(exit_status(state, false), status, "{state:?}");
    }
    // The app was told the unlock is unconfirmed (the wait timed out): sticky 70, even if the
    // lock thread confirmed it a moment later.
    assert_eq!(forced_exit(LockState::Unlocked, true), Some(70));
    assert_eq!(forced_exit(LockState::NotRequested, true), Some(70));
    assert_eq!(super::super::LockRefusal::NoViewporter.exit_status(), 64);
    assert_eq!(super::super::LockRefusal::WindowsOpen.exit_status(), 64);
    assert_eq!(super::super::LockRefusal::SendFailed.exit_status(), 70);
    // A refusal that arrives while this process holds or awaits the lock must not read as "do
    // not restart" (64): a lock that may be held is 70.
    for held in [
        LockState::Pending,
        LockState::Locked,
        LockState::UnlockSent,
        LockState::UnlockUnconfirmed,
    ] {
        assert_eq!(
            super::super::LockRefusal::AlreadyRequested(held).exit_status(),
            70,
            "{held:?}"
        );
    }
    // No lock held: a refusal stays a refusal.
    for idle in [
        LockState::NotRequested,
        LockState::Refused,
        LockState::Ended,
        LockState::Unlocked,
    ] {
        assert_eq!(
            super::super::LockRefusal::AlreadyRequested(idle).exit_status(),
            64,
            "{idle:?}"
        );
    }
    assert_eq!(
        super::super::LockRefusal::NotWayland(String::new()).exit_status(),
        64
    );
    assert_eq!(super::super::LockRefusal::NoLockManager.exit_status(), 64);
}

#[test]
fn the_unlock_outcome_decides_the_exit_status() {
    for (confirmed, status) in [(true, Some(0)), (false, Some(70))] {
        let mut h = Harness::new();
        h.run(&[Ev::Add(A), Ev::Configure(A), Ev::Ack(A), Ev::Locked]);
        assert_eq!(
            forced_exit(h.mirror.get(), false),
            Some(70),
            "locked: leaving is 70"
        );
        let sent = h.lock.unlock().unwrap();
        assert_eq!(
            forced_exit(h.mirror.get(), false),
            Some(70),
            "sent, not confirmed: 70"
        );
        h.lock.confirm_unlock(sent, confirmed);
        assert_eq!(forced_exit(h.mirror.get(), false), status);
        h.assert_clean();
    }
}

#[test]
fn the_layer_thread_commits_no_lock_surface_bare() {
    const LAYER_SRC: &str = include_str!("layer.rs");
    let commits = LAYER_SRC
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .filter(|line| line.contains(".commit();") && !line.contains("text_input"))
        .count();
    // apply, create_popup, apply_drag, and the three commands of the loop thread's requests;
    // `tools/check_session_lock_unlock.py` pins which function each is in.
    assert_eq!(
        commits, 6,
        "a new commit in layer.rs needs a look: is it reachable for a lock surface?"
    );
    assert!(
        LAYER_SRC.contains("&& surf.may_commit_bare()"),
        "the input region command commits a surface of any role and must be guarded"
    );
    for source in [WIRE_SRC, STATE_SRC] {
        assert!(
            !code_lines(source)
                .iter()
                .any(|line| line.contains(".commit(")),
            "the session lock code commits nothing"
        );
    }
}

// ---- surfaces retired while the loop may still draw on them ----------------------------------

#[test]
fn a_live_retired_surface_blocks_a_new_surface_for_its_output_until_it_is_released() {
    let mut retired: RetiredSurfaces<&str> = RetiredSurfaces::default();
    let (first, second) = (SurfaceHandle(1), SurfaceHandle(2));
    retired.retire(first, A, true, "role object kept");
    retired.retire(second, B, false, "role object gone");
    assert!(retired.contains(first) && retired.contains(second));
    assert!(
        retired.blocks(A),
        "a second surface for A would be duplicate_output"
    );
    assert!(
        !retired.blocks(B),
        "the role object of B is gone: nothing to collide with"
    );
    assert_eq!(retired.release(first), Some("role object kept"));
    assert_eq!(retired.release(first), None, "released once");
    assert!(!retired.blocks(A) && !retired.contains(first));
    assert_eq!(retired.release(second), Some("role object gone"));
    assert!(!retired.contains(second));
}

#[test]
fn surface_handles_of_two_locks_never_overlap() {
    let (older, newer) = (LockGeneration::next(), LockGeneration::next());
    let last_of_older = (older.raw() << 32) + u64::from(u32::MAX);
    assert!(last_of_older < newer.raw() << 32);
}

#[test]
fn only_the_registered_thread_is_the_loop_thread() {
    let here = std::thread::current().id();
    let other = std::thread::spawn(|| std::thread::current().id())
        .join()
        .unwrap();
    assert!(super::super::is_loop_thread(Some(here), here));
    assert!(!super::super::is_loop_thread(Some(here), other));
    assert!(
        !super::super::is_loop_thread(None, here),
        "no registered loop: nobody may unlock"
    );
}
