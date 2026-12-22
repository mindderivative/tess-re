//! The window list on Wayland (TRE-4, `docs/design/toplevel-capture.md`): a thread with a Wayland
//! connection of its own that speaks `ext_foreign_toplevel_list_v1` (the list) and, when the
//! compositor has it, `zwlr_foreign_toplevel_manager_v1` (state and control), and the handle
//! ([`ToplevelHost`]) the app uses to reach it. No window is needed.
//!
//! **Who owns what.** Same shape as `IdleHost` (`idle_host.rs`): the thread owns the connection,
//! the event queue, every protocol object and the [`Model`]; the [`ToplevelHost`] owns the
//! thread's `JoinHandle`, the command channel and one end of a wake socket, never a Wayland
//! object. The callback runs on the thread and must not block (queue and wake, no more).
//!
//! **What it reports.** [`ToplevelChange`]s, as the model derives them from the two lists (see
//! `toplevel.rs` for the join rule). The windows that exist when the thread has started are not
//! announced: ask for them with [`ToplevelHost::windows`].
//!
//! **Requests.** `activate`, `close` and `set_minimized` go to the joined wlr handle of a window
//! and answer whether a request was sent; the compositor may still decide otherwise ("no
//! guarantee"), and the app learns what happened from the next change. A window with no joined
//! handle answers `false` and nothing is sent. The seat `activate` names is the first one the
//! compositor lists.
//!
//! **Teardown.** `stop` is sent on the list and the manager, the thread waits for one round trip
//! (for `finished`), then destroys the handles and the list: the order the protocol asks for.
//!
//! **Privacy.** The list tells any client every window's title and application. Nothing here
//! logs it; it leaves this module only through the callback and [`ToplevelHost::windows`].

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use smithay_client_toolkit::reexports::client::backend::WaylandError;
use smithay_client_toolkit::reexports::client::globals::{GlobalListContents, registry_queue_init};
use smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as ext_handle, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self as ext_list, ExtForeignToplevelListV1},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as wlr_handle, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as wlr_manager, ZwlrForeignToplevelManagerV1},
};

use crate::toplevel::{Model, ToplevelChange, ToplevelError, Window, WindowState};

/// How long a call from the app waits for the thread to answer a command.
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long starting the thread may take (connect, round trips).
const START_TIMEOUT: Duration = Duration::from_secs(5);

enum Command {
    Windows(SyncSender<Vec<Window>>),
    Activate(String, SyncSender<bool>),
    Close(String, SyncSender<bool>),
    Minimize(String, bool, SyncSender<bool>),
    Shutdown,
}

/// What both sides of the host see.
struct Shared {
    alive: AtomicBool,
}

/// The app's handle to the window list thread. Thread-safe; dropping it stops the thread.
pub struct ToplevelHost {
    control: bool,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    wake: Mutex<UnixStream>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl ToplevelHost {
    /// Starts the thread. `on_change` runs on that thread for every change of the list after the
    /// start; it must not block (queue and wake, no more).
    pub fn start(
        on_change: impl Fn(ToplevelChange) + Send + 'static,
    ) -> Result<Self, ToplevelError> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err(ToplevelError::NoDisplay);
        }
        let (commands, command_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|_| ToplevelError::Thread)?;
        wake_rx.set_nonblocking(true).ok();
        wake_tx.set_nonblocking(true).ok();
        let (ready_tx, ready_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            alive: AtomicBool::new(true),
        });
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("tre-toplevels".into())
            .spawn(move || {
                run(
                    Box::new(on_change),
                    command_rx,
                    wake_rx,
                    ready_tx,
                    thread_shared,
                )
            })
            .map_err(|_| ToplevelError::Thread)?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(control)) => Ok(Self {
                control,
                shared,
                commands,
                wake: Mutex::new(wake_tx),
                thread: Mutex::new(Some(thread)),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                // Not answering: ask it to end, and leave it.
                let _ = commands.send(Command::Shutdown);
                let _ = (&wake_tx).write(&[1]);
                Err(ToplevelError::Thread)
            }
        }
    }

    /// Whether the thread is still running (the compositor has not gone away).
    pub fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }

    /// Whether the compositor has the wlr manager, so state and control can be had at all (a
    /// window still needs a unique match to have them).
    pub fn control_supported(&self) -> bool {
        self.control
    }

    fn send(&self, command: Command) -> bool {
        if self.commands.send(command).is_err() {
            return false;
        }
        // One byte wakes the thread out of its poll. The socket is non-blocking: a full buffer
        // means the thread has wakes queued already.
        let _ = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(&[1]);
        true
    }

    /// The windows now, in the order the compositor sent them. `Err(Thread)` when the thread is
    /// gone or did not answer.
    pub fn windows(&self) -> Result<Vec<Window>, ToplevelError> {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(Command::Windows(reply)) {
            return Err(ToplevelError::Thread);
        }
        answer
            .recv_timeout(ACK_TIMEOUT)
            .map_err(|_| ToplevelError::Thread)
    }

    fn ask(&self, make: impl FnOnce(SyncSender<bool>) -> Command) -> bool {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(make(reply)) {
            return false;
        }
        answer.recv_timeout(ACK_TIMEOUT).unwrap_or(false)
    }

    /// Asks the compositor to activate window `id` on the first seat. `false` when no request
    /// was sent (unknown window, no control for it, or the thread is gone).
    pub fn activate(&self, id: &str) -> bool {
        self.ask(|reply| Command::Activate(id.to_string(), reply))
    }

    /// Asks the window to close itself; it may refuse. `false` as for [`Self::activate`].
    pub fn close(&self, id: &str) -> bool {
        self.ask(|reply| Command::Close(id.to_string(), reply))
    }

    /// Asks to minimize (`true`) or restore (`false`) the window. `false` as for
    /// [`Self::activate`].
    pub fn set_minimized(&self, id: &str, minimized: bool) -> bool {
        self.ask(|reply| Command::Minimize(id.to_string(), minimized, reply))
    }
}

impl Drop for ToplevelHost {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        let thread = self
            .thread
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// What the compositor offers for the window list: the list itself (`ext_foreign_toplevel_list_v1`)
/// and the state and control manager (`zwlr_foreign_toplevel_manager_v1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToplevelSupport {
    pub list: bool,
    pub control: bool,
}

/// Which of the two the compositor advertises, found out on a connection of its own that binds
/// nothing. The first answer is remembered; `refresh` asks the compositor again. Both `false`
/// where there is no Wayland compositor.
pub fn toplevel_available(refresh: bool) -> ToplevelSupport {
    static ANSWER: Mutex<Option<ToplevelSupport>> = Mutex::new(None);
    let mut remembered = ANSWER.lock().unwrap_or_else(PoisonError::into_inner);
    if !refresh && let Some(answer) = *remembered {
        return answer;
    }
    let answer = probe();
    *remembered = Some(answer);
    answer
}

fn probe() -> ToplevelSupport {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return ToplevelSupport::default();
    }
    let Ok(conn) = Connection::connect_to_env() else {
        return ToplevelSupport::default();
    };
    let Ok((globals, _queue)) = registry_queue_init::<State>(&conn) else {
        return ToplevelSupport::default();
    };
    let has = |interface: &str| {
        globals
            .contents()
            .with_list(|list| list.iter().any(|global| global.interface == interface))
    };
    let list = has("ext_foreign_toplevel_list_v1");
    ToplevelSupport {
        list,
        control: list && has("zwlr_foreign_toplevel_manager_v1"),
    }
}

// ---- the thread ---------------------------------------------------------------------------

struct State {
    list: ExtForeignToplevelListV1,
    manager: Option<ZwlrForeignToplevelManagerV1>,
    seat: Option<WlSeat>,
    model: Model,
    /// Handles by the model's key (the protocol object id, unique among the live objects).
    ext: HashMap<u64, ExtForeignToplevelHandleV1>,
    wlr: HashMap<u64, ZwlrForeignToplevelHandleV1>,
    /// False until the start is over: what the start finds is asked for, not announced.
    announce: bool,
    on_change: Box<dyn Fn(ToplevelChange) + Send>,
}

impl State {
    fn report(&self, changes: Vec<ToplevelChange>) {
        if self.announce {
            for change in changes {
                (self.on_change)(change);
            }
        }
    }

    fn wlr_handle_of(&self, id: &str) -> Option<&ZwlrForeignToplevelHandleV1> {
        self.model.wlr_key(id).and_then(|key| self.wlr.get(&key))
    }

    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Windows(reply) => {
                let _ = reply.try_send(self.model.windows());
            }
            Command::Activate(id, reply) => {
                let sent = match (self.wlr_handle_of(&id), &self.seat) {
                    (Some(handle), Some(seat)) => {
                        handle.activate(seat);
                        true
                    }
                    _ => false,
                };
                let _ = reply.try_send(sent);
            }
            Command::Close(id, reply) => {
                let sent = self.wlr_handle_of(&id).map(|h| h.close()).is_some();
                let _ = reply.try_send(sent);
            }
            Command::Minimize(id, minimized, reply) => {
                let sent = self
                    .wlr_handle_of(&id)
                    .map(|h| {
                        if minimized {
                            h.set_minimized();
                        } else {
                            h.unset_minimized();
                        }
                    })
                    .is_some();
                let _ = reply.try_send(sent);
            }
            Command::Shutdown => return true,
        }
        false
    }
}

fn key_of(handle: &impl Proxy) -> u64 {
    u64::from(handle.id().protocol_id())
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    // `toplevel` is event 0: the compositor makes the handle and this module reads it.
    event_created_child!(State, ExtForeignToplevelListV1, [
        0 => (ExtForeignToplevelHandleV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _: &ExtForeignToplevelListV1,
        event: ext_list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_list::Event::Toplevel { toplevel } = event {
            let key = key_of(&toplevel);
            if state.model.ext_new(key) {
                state.ext.insert(key, toplevel);
            } else {
                // Over the limit: the handle is dropped unused.
                toplevel.destroy();
            }
        }
        // `finished`: the compositor sends nothing more; the thread ends with the handle.
    }
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ExtForeignToplevelHandleV1,
        event: ext_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let key = key_of(handle);
        match event {
            ext_handle::Event::Identifier { identifier } => {
                state.model.ext_identifier(key, &identifier);
            }
            ext_handle::Event::Title { title } => state.model.ext_title(key, &title),
            ext_handle::Event::AppId { app_id } => state.model.ext_app_id(key, &app_id),
            ext_handle::Event::Done => {
                let changes = state.model.ext_done(key);
                state.report(changes);
            }
            ext_handle::Event::Closed => {
                let changes = state.model.ext_closed(key);
                state.ext.remove(&key);
                handle.destroy();
                state.report(changes);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        0 => (ZwlrForeignToplevelHandleV1, ()),
    ]);

    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: wlr_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wlr_manager::Event::Toplevel { toplevel } = event {
            let key = key_of(&toplevel);
            if state.model.wlr_new(key) {
                state.wlr.insert(key, toplevel);
            } else {
                toplevel.destroy();
            }
        }
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: wlr_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let key = key_of(handle);
        match event {
            wlr_handle::Event::Title { title } => state.model.wlr_title(key, &title),
            wlr_handle::Event::AppId { app_id } => state.model.wlr_app_id(key, &app_id),
            wlr_handle::Event::State { state: bytes } => {
                let values = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_ne_bytes(*c));
                state.model.wlr_state(key, WindowState::from_wire(values));
            }
            wlr_handle::Event::Done => {
                let changes = state.model.wlr_done(key);
                state.report(changes);
            }
            wlr_handle::Event::Closed => {
                let changes = state.model.wlr_closed(key);
                state.wlr.remove(&key);
                handle.destroy();
                state.report(changes);
            }
            _ => {}
        }
    }
}

fn run(
    on_change: Box<dyn Fn(ToplevelChange) + Send>,
    commands: Receiver<Command>,
    wake: UnixStream,
    ready: Sender<Result<bool, ToplevelError>>,
    shared: Arc<Shared>,
) {
    let _ended = EndGuard(shared);
    let Ok(conn) = Connection::connect_to_env() else {
        let _ = ready.send(Err(ToplevelError::NoDisplay));
        return;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        let _ = ready.send(Err(ToplevelError::NoDisplay));
        return;
    };
    let qh = queue.handle();
    let Ok(list) = globals.bind::<ExtForeignToplevelListV1, _, _>(&qh, 1..=1, ()) else {
        let _ = ready.send(Err(ToplevelError::NoProtocol));
        return;
    };
    let manager = globals
        .bind::<ZwlrForeignToplevelManagerV1, _, _>(&qh, 1..=3, ())
        .ok();
    // The first seat only (v1); without one, activation is unavailable and nothing else is.
    let seat = globals.bind::<WlSeat, _, _>(&qh, 1..=1, ()).ok();
    let control = manager.is_some();
    let mut state = State {
        list,
        manager,
        seat,
        model: Model::new(),
        ext: HashMap::new(),
        wlr: HashMap::new(),
        announce: false,
        on_change,
    };
    // Two round trips: the first brings the handles, the second their properties and `done`s.
    let _ = queue.roundtrip(&mut state);
    let _ = queue.roundtrip(&mut state);
    state.model.baseline();
    state.announce = true;
    let _ = ready.send(Ok(control));

    let mut wake = wake;
    'main: loop {
        let mut buffer = [0u8; 64];
        while matches!(wake.read(&mut buffer), Ok(n) if n > 0) {}
        while let Ok(command) = commands.try_recv() {
            if state.command(command) {
                break 'main;
            }
        }
        // A flush that would block leaves requests unsent: wait for the socket to take them too.
        let blocked = match queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(_) => break,
        };
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        if let Some(guard) = queue.prepare_read() {
            let mut fds = [
                libc::pollfd {
                    fd: guard.connection_fd().as_raw_fd(),
                    events: libc::POLLIN | if blocked { libc::POLLOUT } else { 0 },
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two valid pollfds, live for the call.
            unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            let broken = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
            // The wake socket's other end is gone (the handle was dropped): end.
            if fds[1].revents & broken != 0 && fds[1].revents & libc::POLLIN == 0 {
                break;
            }
            if fds[0].revents & libc::POLLIN != 0 {
                match guard.read() {
                    Ok(_) => {}
                    // Nothing to read after all (a spurious wake): not an end.
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
            } else if fds[0].revents & broken != 0 {
                // A connection that is in error or hung up with nothing to read is over.
                break;
            } else {
                drop(guard);
            }
        }
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
    }
    // The protocols' order: stop, wait for `finished` (one round trip), the handles, the list.
    state.announce = false;
    state.list.stop();
    if let Some(manager) = &state.manager {
        manager.stop();
    }
    let _ = queue.roundtrip(&mut state);
    for (_, handle) in state.ext.drain() {
        handle.destroy();
    }
    for (_, handle) in state.wlr.drain() {
        handle.destroy();
    }
    state.list.destroy();
    let _ = queue.flush();
}

/// Marks the thread ended however it leaves `run`.
struct EndGuard(Arc<Shared>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::Release);
    }
}
