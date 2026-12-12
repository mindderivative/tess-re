//! Idle detection on Wayland: a thread with a Wayland connection of its own that speaks
//! `ext_idle_notifier_v1`, and the handle ([`IdleHost`]) the app uses to reach it. No window is
//! needed.
//!
//! **Who owns what.** The thread owns the connection, the event queue and every Wayland object
//! (the notifier and one `ext_idle_notification_v1` per watch). The [`IdleHost`] owns the
//! thread's `JoinHandle`, the command channel and one end of a wake socket, never a Wayland
//! object. The only state both sides see is whether the thread is alive. Same shape as the
//! clipboard thread (`clipboard_host.rs`); this one does not need winit's connection, so it needs
//! no lifetime gate against the display being closed.
//!
//! **What an event is.** The compositor sends `idled` once the seat has been idle for the
//! watch's timeout and `resumed` on the next activity. The thread keeps a [`WatchSet`] and posts
//! an [`IdleChange`] only when a watch really changes state, so a repeated `idled` is ignored.
//! The callback runs on the thread and must not block (queue and wake, no more). An event
//! carries the watch's id and the new state, nothing else.
//!
//! **Which seat.** Only the first seat the compositor lists (v1): the watch is made for it.
//!
//! **Inhibitors.** With `respect_inhibitors` the watch uses `get_idle_notification`: the
//! compositor does not report idle while an idle inhibitor (a video player, a presentation) is
//! active, so the watch is about the session going unused. Without it the watch uses
//! `get_input_idle_notification` (protocol version 2): it is about input only and ignores
//! inhibitors; on a compositor that only has version 1 it falls back to
//! `get_idle_notification`, and [`IdleHost::start`] reports that through
//! [`IdleHost::input_idle_supported`].
//!
//! **Privacy.** Whether the user is idle is an activity signal. The protocol lets any client
//! observe it; nothing but a boolean per watch leaves this module, and it is never logged.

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
use smithay_client_toolkit::reexports::client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self as notification, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

use crate::idle::{IdleChange, IdleError, WatchSet};

/// How long a call from the app waits for the thread to answer a command.
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long starting the thread may take (connect, two round trips).
const START_TIMEOUT: Duration = Duration::from_secs(5);

enum Command {
    Add {
        id: u64,
        ms: u32,
        respect_inhibitors: bool,
        reply: SyncSender<bool>,
    },
    Remove(u64),
    Shutdown,
}

/// What both sides of the host see.
struct Shared {
    alive: AtomicBool,
}

/// The app's handle to the idle thread. Thread-safe; dropping it stops the thread.
pub struct IdleHost {
    input_idle: bool,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    wake: Mutex<UnixStream>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl IdleHost {
    /// Starts the thread. `on_change` runs on that thread for every state change of a watch; it
    /// must not block (queue and wake, no more).
    pub fn start(on_change: impl Fn(IdleChange) + Send + 'static) -> Result<Self, IdleError> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err(IdleError::NoDisplay);
        }
        let (commands, command_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|_| IdleError::Thread)?;
        wake_rx.set_nonblocking(true).ok();
        wake_tx.set_nonblocking(true).ok();
        let (ready_tx, ready_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            alive: AtomicBool::new(true),
        });
        let thread_shared = shared.clone();
        let thread = thread::Builder::new()
            .name("tre-idle".into())
            .spawn(move || {
                run(
                    Box::new(on_change),
                    command_rx,
                    wake_rx,
                    ready_tx,
                    thread_shared,
                )
            })
            .map_err(|_| IdleError::Thread)?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(input_idle)) => Ok(Self {
                input_idle,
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
                Err(IdleError::Thread)
            }
        }
    }

    /// Whether the thread is still running (the compositor has not gone away).
    pub fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }

    /// Whether the compositor offers `get_input_idle_notification` (protocol version 2).
    pub fn input_idle_supported(&self) -> bool {
        self.input_idle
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

    /// Starts watching: `on_change` gets an [`IdleChange`] with `id` when the seat has been idle
    /// for `ms` milliseconds, and when it resumes. The compositor reports idle at once if it
    /// already is. `Err(Refused)` at the limit or for an id in use, `Err(Thread)` when the
    /// thread is gone or did not answer.
    pub fn add(&self, id: u64, ms: u32, respect_inhibitors: bool) -> Result<(), IdleError> {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.send(Command::Add {
            id,
            ms,
            respect_inhibitors,
            reply,
        }) {
            return Err(IdleError::Thread);
        }
        match answer.recv_timeout(ACK_TIMEOUT) {
            Ok(true) => Ok(()),
            Ok(false) => Err(IdleError::Refused),
            Err(_) => {
                // The thread may still create the notification late: remove it behind the add
                // (commands run in order), so no slot leaks on its side.
                self.send(Command::Remove(id));
                Err(IdleError::Thread)
            }
        }
    }

    /// Stops watching `id`. Nothing is reported for it afterwards; unknown ids are ignored.
    pub fn remove(&self, id: u64) {
        self.send(Command::Remove(id));
    }
}

impl Drop for IdleHost {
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

// ---- the thread ---------------------------------------------------------------------------

struct State {
    notifier: ExtIdleNotifierV1,
    seat: WlSeat,
    watches: WatchSet,
    objects: HashMap<u64, ExtIdleNotificationV1>,
    on_change: Box<dyn Fn(IdleChange) + Send>,
}

impl State {
    fn add(&mut self, qh: &QueueHandle<Self>, id: u64, ms: u32, respect_inhibitors: bool) -> bool {
        if !self.watches.add(id) {
            return false;
        }
        let object = if !respect_inhibitors && self.notifier.version() >= 2 {
            self.notifier
                .get_input_idle_notification(ms, &self.seat, qh, id)
        } else {
            self.notifier.get_idle_notification(ms, &self.seat, qh, id)
        };
        self.objects.insert(id, object);
        true
    }

    fn remove(&mut self, id: u64) {
        if self.watches.remove(id)
            && let Some(object) = self.objects.remove(&id)
        {
            object.destroy();
        }
    }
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

impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtIdleNotifierV1,
        _: <ExtIdleNotifierV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtIdleNotificationV1, u64> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: notification::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let idle = match event {
            notification::Event::Idled => true,
            notification::Event::Resumed => false,
            _ => return,
        };
        if let Some(change) = state.watches.apply(*id, idle) {
            (state.on_change)(change);
        }
    }
}

fn run(
    on_change: Box<dyn Fn(IdleChange) + Send>,
    commands: Receiver<Command>,
    wake: UnixStream,
    ready: Sender<Result<bool, IdleError>>,
    shared: Arc<Shared>,
) {
    let _ended = EndGuard(shared);
    let Ok(conn) = Connection::connect_to_env() else {
        let _ = ready.send(Err(IdleError::NoDisplay));
        return;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        let _ = ready.send(Err(IdleError::NoDisplay));
        return;
    };
    let qh = queue.handle();
    let Ok(notifier) = globals.bind::<ExtIdleNotifierV1, _, _>(&qh, 1..=2, ()) else {
        let _ = ready.send(Err(IdleError::NoProtocol));
        return;
    };
    // The first seat only (v1).
    let Ok(seat) = globals.bind::<WlSeat, _, _>(&qh, 1..=1, ()) else {
        let _ = ready.send(Err(IdleError::NoProtocol));
        return;
    };
    let input_idle = notifier.version() >= 2;
    let mut state = State {
        notifier,
        seat,
        watches: WatchSet::default(),
        objects: HashMap::new(),
        on_change,
    };
    let _ = queue.roundtrip(&mut state);
    let _ = ready.send(Ok(input_idle));

    let mut wake = wake;
    loop {
        let mut buffer = [0u8; 64];
        while matches!(wake.read(&mut buffer), Ok(n) if n > 0) {}
        let mut shutdown = false;
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Add {
                    id,
                    ms,
                    respect_inhibitors,
                    reply,
                } => {
                    let _ = reply.try_send(state.add(&qh, id, ms, respect_inhibitors));
                }
                Command::Remove(id) => state.remove(id),
                Command::Shutdown => shutdown = true,
            }
        }
        if shutdown {
            break;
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
    for object in state.objects.drain().map(|(_, object)| object) {
        object.destroy();
    }
    let _ = queue.flush();
}

/// Marks the thread ended however it leaves `run`.
struct EndGuard(Arc<Shared>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::Release);
    }
}
