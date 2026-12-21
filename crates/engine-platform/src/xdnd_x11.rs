//! New: the X11 drag source (XDND version 5). `winit`'s X11 backend answers `XdndEnter` and its
//! siblings for its own windows and never starts a drag, so a drag out of a window on X11 is a
//! source of its own on a *second X connection* (`x11rb`'s pure-Rust `RustConnection`, which
//! `winit` already depends on, so nothing new is built). The rules (message layout, versions,
//! when a position is due, which request may be served, the state machine) are in [`crate::xdnd`]
//! and unit-tested there; this file is the X calls and the thread that make them.
//!
//! **Threads.** The `tre-xdnd` thread sleeps on a wake socket. [`start_drag`] (loop thread) hands
//! it a [`Request`] and waits (at most [`START_WAIT`] plus [`START_GRACE`]) on a [`Ticket`] for the
//! truthful answer, as the Wayland source does; the thread then runs the whole drag on a
//! connection of its own, made for that drag and closed at its end (after a round trip, see the
//! `Drop` of `Drag`; closing also frees the selection and the source window, and could never leave
//! a grab behind), and reports the end as
//! a [`DndKind::SourceEnd`] the loop turns into the app's `drag_end`. A second `start_drag` while
//! one runs is refused. The thread makes no libwayland or `winit` call; `RustConnection` is safe
//! to use from it.
//!
//! **No pointer grab.** The press that starts a drag already gave the pointer to `winit`'s
//! connection (the implicit grab of a pressed button), and a second client cannot take an active
//! grab from it. So this source does not grab: it *polls* `QueryPointer` every [`TICK`] for the
//! pointer's position, its modifiers and whether the starting button is still down, and
//! `QueryKeymap` for Escape (the state of one key, only while a drag runs). The consequences, all
//! documented for apps: the pressed window keeps hearing the pointer's moves and the release
//! (`pointer_move` / `pointer_up` events continue during an X11 drag, unlike Wayland), the cursor
//! is the window's own (no drag cursor), and there is no drag icon (`image` and `hotspot` are
//! accepted and ignored on X11).
//!
//! **Protocol flow.** `start_drag`: the thread connects, checks that a button is held with the
//! pointer inside the window, makes a 1x1 `InputOnly` source window, owns `XdndSelection` with
//! it and sets `XdndTypeList` (more than three types). Each turn: events are drained
//! (`XdndStatus`, `XdndFinished`, `SelectionRequest`, `SelectionClear`), the pointer is queried,
//! and the [`Session`] says what to send: `XdndEnter` / `XdndPosition` / `XdndLeave` /
//! `XdndDrop` to the `XdndAware` window under the pointer (found by walking `QueryPointer`'s
//! `child` from the root, honoring `XdndProxy`), at version `min(5, the target's)`, targets
//! below 3 left alone. A `SelectionRequest` for `TARGETS` is answered whenever it passes the
//! sanity filters below; for an offered type only after the drop, at most twice per type, by
//! writing the whole payload to the property the request names on the requestor, and refused with
//! property `None` otherwise. **INCR is not spoken**: a payload type
//! over what one `ChangeProperty` request can carry (the server's maximum request size, about
//! 16 MiB with BIG-REQUESTS) makes `start_drag` return `False` up front.
//!
//! **Privacy: on X11 the payload is readable by any local X client from `XdndDrop` until the drag
//! ends, as with the X clipboard. Do not put a secret in an X11 drag payload.** The server cannot
//! tell who sent a `ConvertSelection` (the requestor is a window id the sender names) and
//! `SendEvent` can forge a `SelectionRequest`, so nothing here can authenticate a requestor. What
//! `Drag::serve` does is a *sanity filter*, not a boundary: it refuses a request that carries
//! the `send_event` flag, whose `time` is not `CurrentTime` (the drop's own timestamp), whose
//! requestor does not look like a window of the client the drop went to (or is this source), or
//! whose property is a predefined atom or a window-manager, EWMH, XDND, Motif, GTK or similar
//! name (a request naming no property only goes to the drop's own target window); and it
//! serves each type at most twice, and nothing once the target said `XdndFinished` (believed only
//! after a read) or the drag ended. A version 5 target that read and does not finish within 5 s
//! is given up on, ending the drag (and closing the exposure) as `none`. Bytes are never logged
//! or put in an error. **Escape is read globally:** `QueryKeymap` is queried for the Escape key's
//! bit (nothing else of the keyboard) while a drag is being carried, so an Escape pressed in any
//! app cancels the drag, and nobody swallows the key: that app sees it too.
//!
//! **Not covered:** a drag icon or cursor, `XdndActionAsk` / `Link` / `Private`, targets of
//! versions 1 and 2, INCR, and touch (a drag starts only from a held mouse button).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use crate::clipboard::Payload;
use crate::dnd_source::{DragSpec, START_GRACE, START_WAIT, Ticket};
use crate::dnd_wayland::{DndEvent, DndKind};
use crate::xdnd::{
    Answer, Atoms, MAX_READS_PER_TYPE, Offered, Out, Session, Target, classify, drop_data,
    enter_data, leave_data, max_property_bytes, negotiated_version, offered_names, parse_finished,
    parse_status, payload_fits, plausibly_same_client, position_data, property_allowed,
    sent_by_client, starting_button, time_ok,
};

/// The timestamp sent in `XdndPosition` and `XdndDrop` (`CurrentTime`), and the only one besides
/// 0 that a selection request may carry.
const DROP_TIME: u32 = CURRENT_TIME;
/// How often the thread looks at the pointer, the keys and its connection while a drag runs.
const TICK: Duration = Duration::from_millis(8);
/// The window under the pointer is looked up again at least this often even when the pointer
/// does not move (a window can open or close under it).
const RESCAN: Duration = Duration::from_millis(250);
/// The deepest window tree walked to find an `XdndAware` window.
const MAX_DEPTH: usize = 32;
/// The keysym of Escape.
const KEYSYM_ESCAPE: u32 = 0xff1b;

/// Why a drag could not start or went on: any X error. Carries nothing about the payload.
#[derive(Debug)]
struct XError;

impl<E: std::error::Error> From<E> for XError {
    fn from(_: E) -> Self {
        Self
    }
}

type XResult<T> = Result<T, XError>;

/// How a drag ended: `Some(action)` to report (`action` is what the target did, `None` for
/// nothing), `None` when the host stopped and nothing is reported.
type Finish = Option<Option<engine_core::DropAction>>;

/// The offered selection targets: `(atom, payload type it serves)`.
type OfferedAtoms = Vec<(u32, &'static str)>;

/// Where the window under the pointer was last looked up, and when.
type Scan = Option<((i32, i32), Instant)>;

/// The loop's callback for what the thread reports; `false` once the loop has ended.
type Callback = Box<dyn FnMut(DndEvent) -> bool + Send>;

struct Request {
    window: u32,
    spec: DragSpec,
    ticket: Arc<Ticket>,
}

/// What `start_drag` reaches the thread through: the request channel and the wake socket.
struct Control {
    requests: mpsc::Sender<Request>,
    wake: UnixStream,
}

/// The running host's [`Control`], for [`start_drag`] (a `Window` has no link to the host).
static CONTROL: Mutex<Option<Arc<Control>>> = Mutex::new(None);

/// The X id of `window`, `None` off X11.
pub(crate) fn window_xid(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}

/// Starts a drag out of `window` (see [`crate::dnd_source::start_drag`], which calls this).
pub(crate) fn start_drag(window: &Window, spec: DragSpec) -> bool {
    let Some(xid) = window_xid(window) else {
        return false;
    };
    let Some(control) = CONTROL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    else {
        return false;
    };
    let ticket = Ticket::new();
    let request = Request {
        window: xid,
        spec,
        ticket: ticket.clone(),
    };
    if control.requests.send(request).is_err() {
        return false;
    }
    if (&control.wake).write(&[1]).is_err() {
        let _ = ticket.wait(Duration::ZERO, Duration::ZERO);
        return false;
    }
    ticket.wait(START_WAIT, START_GRACE)
}

/// Owns the `tre-xdnd` thread; dropping it stops the thread (and a running drag) and waits.
pub(crate) struct XdndHost {
    stop: Arc<AtomicBool>,
    wake: UnixStream,
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
}

impl XdndHost {
    /// Starts the thread. It makes no X connection until a drag starts, so this fails only when
    /// the thread or its wake pipe cannot be made. `on_event` returns `false` once the loop ended.
    pub(crate) fn start(
        on_event: impl FnMut(DndEvent) -> bool + Send + 'static,
    ) -> Result<Self, String> {
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|e| format!("no wake pipe: {e}"))?;
        let control_wake = wake_tx
            .try_clone()
            .map_err(|e| format!("no wake pipe: {e}"))?;
        control_wake.set_nonblocking(true).ok();
        let (request_tx, request_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let callback: Callback = Box::new(on_event);
        let thread = thread::Builder::new()
            .name("tre-xdnd".into())
            .spawn(move || run(callback, thread_stop, wake_rx, request_rx))
            .map_err(|e| format!("no drag-source thread: {e}"))?;
        let control = Arc::new(Control {
            requests: request_tx,
            wake: control_wake,
        });
        *CONTROL.lock().unwrap_or_else(PoisonError::into_inner) = Some(control.clone());
        Ok(Self {
            stop,
            wake: wake_tx,
            control,
            thread: Some(thread),
        })
    }
}

impl Drop for XdndHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        {
            let mut current = CONTROL.lock().unwrap_or_else(PoisonError::into_inner);
            if current
                .as_ref()
                .is_some_and(|control| Arc::ptr_eq(control, &self.control))
            {
                *current = None;
            }
        }
        let _ = (&self.wake).write(&[1]);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The thread: sleeps on the wake socket, runs one drag at a time.
fn run(
    mut callback: Callback,
    stop: Arc<AtomicBool>,
    mut wake: UnixStream,
    requests: mpsc::Receiver<Request>,
) {
    let mut buf = [0u8; 64];
    while !stop.load(Ordering::Acquire) {
        match requests.try_recv() {
            Ok(request) => {
                if request.ticket.claim() {
                    drag(request, &mut callback, &stop, &mut wake, &requests);
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                wake.set_read_timeout(None).ok();
                match wake.read(&mut buf) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
        }
    }
}

/// One drag, start to end: begins it, answers the caller, runs it, reports its end.
fn drag(
    request: Request,
    callback: &mut Callback,
    stop: &AtomicBool,
    wake: &mut UnixStream,
    requests: &mpsc::Receiver<Request>,
) {
    let Request {
        window,
        spec,
        ticket,
    } = request;
    let Ok(mut drag) = Drag::begin(window, spec) else {
        ticket.finish(false);
        return;
    };
    if !ticket.finish(true) {
        // The caller gave up and was told no drag started: end it without a word.
        return;
    }
    let end = drag.run(stop, wake, requests);
    // The connection closes first: the selection and the source window are gone when the app hears.
    drop(drag);
    if let Some(action) = end {
        callback(DndEvent {
            surface: window as usize,
            kind: DndKind::SourceEnd { action },
        });
    }
}

/// A drag in progress, on its own connection.
struct Drag {
    conn: RustConnection,
    atoms: Atoms,
    root: u32,
    /// The 1x1 `InputOnly` window that owns the selection and receives the answers.
    source: u32,
    resource_mask: u32,
    payload: Payload,
    /// Offered target atoms and the payload type each serves.
    offered: OfferedAtoms,
    /// The atoms of the offered names in order, for `XdndEnter` and `XdndTypeList`.
    types: Vec<u32>,
    session: Session,
    button: u16,
    escape: Option<u8>,
    escape_down: bool,
    limit: usize,
}

impl Drag {
    fn begin(window: u32, spec: DragSpec) -> XResult<Self> {
        let (conn, _) = RustConnection::connect(None)?;
        let atoms = intern_atoms(&conn)?;
        let geometry = conn.get_geometry(window)?.reply()?;
        let root = geometry.root;
        // A button must be held, with the pointer inside the window it was pressed in.
        let pointer = conn.query_pointer(root)?.reply()?;
        let mask = u16::from(pointer.mask);
        let button = starting_button(mask).ok_or(XError)?;
        let at = conn
            .translate_coordinates(root, window, pointer.root_x, pointer.root_y)?
            .reply()?;
        let inside = at.same_screen
            && (0..i32::from(geometry.width)).contains(&i32::from(at.dst_x))
            && (0..i32::from(geometry.height)).contains(&i32::from(at.dst_y));
        if !inside {
            return Err(XError);
        }
        // INCR is not spoken: every type must fit one property write.
        let limit = max_property_bytes(conn.maximum_request_bytes());
        if !payload_fits(&spec.payload, limit) {
            return Err(XError);
        }
        let names = offered_names(spec.payload.mimes());
        let (offered, types) = intern_offered(&conn, &names)?;
        let source = conn.generate_id()?;
        conn.create_window(
            0,
            source,
            root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )?;
        if types.len() > 3 {
            conn.change_property32(
                PropMode::REPLACE,
                source,
                atoms.type_list,
                AtomEnum::ATOM,
                &types,
            )?;
        }
        conn.set_selection_owner(source, atoms.selection, CURRENT_TIME)?;
        conn.flush()?;
        if conn.get_selection_owner(atoms.selection)?.reply()?.owner != source {
            return Err(XError);
        }
        let escape = escape_keycode(&conn);
        let escape_down = escape.is_some_and(|code| key_down(&conn, code).unwrap_or(false));
        let resource_mask = conn.setup().resource_id_mask;
        Ok(Self {
            conn,
            atoms,
            root,
            source,
            resource_mask,
            session: Session::new(spec.copy, spec.mv, Instant::now()),
            payload: spec.payload,
            offered,
            types,
            button,
            escape,
            escape_down,
            limit,
        })
    }

    /// Runs the drag to its end. `Some(action)`: report the end (`action` is what the target did,
    /// `None` for nothing); `None`: the host stopped, nothing is reported.
    fn run(
        &mut self,
        stop: &AtomicBool,
        wake: &mut UnixStream,
        requests: &mpsc::Receiver<Request>,
    ) -> Finish {
        let mut hovered: Option<Target> = None;
        let mut scanned: Scan = None;
        wake.set_read_timeout(Some(TICK)).ok();
        let mut buf = [0u8; 64];
        loop {
            if stop.load(Ordering::Acquire) {
                return None;
            }
            // One drag at a time: a request that arrives meanwhile is refused.
            while let Ok(other) = requests.try_recv() {
                if other.ticket.claim() {
                    other.ticket.finish(false);
                }
            }
            let now = Instant::now();
            match self.step(now, &mut hovered, &mut scanned) {
                Ok(Some(action)) => return Some(action),
                Ok(None) => {}
                Err(XError) => return Some(None),
            }
            // Sleep a tick, or until woken (a stop, or a refused second request).
            if matches!(wake.read(&mut buf), Ok(0)) {
                return None;
            }
        }
    }

    /// One turn: events, pointer, keys, the session's due messages. `Some(end)` once over.
    fn step(
        &mut self,
        now: Instant,
        hovered: &mut Option<Target>,
        scanned: &mut Scan,
    ) -> XResult<Finish> {
        let mut out = Vec::new();
        while let Some(event) = self.conn.poll_for_event()? {
            self.event(event, now, &mut out)?;
        }
        // The pointer and the keyboard matter only while the drag is being carried: after the
        // drop nothing here can cancel it, and the polling stops.
        if self.session.is_carrying() {
            let pointer = self.conn.query_pointer(self.root)?.reply()?;
            let pos = (i32::from(pointer.root_x), i32::from(pointer.root_y));
            let mask = u16::from(pointer.mask);
            let escape_now = match self.escape {
                Some(code) => key_down(&self.conn, code)?,
                None => false,
            };
            let escape_pressed = escape_now && !self.escape_down;
            self.escape_down = escape_now;
            if escape_pressed {
                out.extend(self.session.cancel());
            } else if mask & self.button == 0 {
                out.extend(self.session.release(now));
            } else {
                let stale = scanned.is_none_or(|(at, when)| {
                    at != pos || now.saturating_duration_since(when) >= RESCAN
                });
                if stale {
                    // A window destroyed mid-walk keeps the last answer and is retried.
                    if let Lookup::Found(found) =
                        find_target(&self.conn, &self.atoms, self.root, self.source)?
                    {
                        *hovered = found;
                        *scanned = Some((pos, now));
                    }
                }
                out.extend(self.session.pointer(now, pos, mask, *hovered));
            }
        }
        out.extend(self.session.tick(now));
        self.send(&out)
    }

    /// Sends what the session asked for; `Some(end)` when it ended.
    fn send(&self, out: &[Out]) -> XResult<Finish> {
        let mut ended = None;
        for step in out {
            match *step {
                Out::Enter(target) => self.message(
                    target,
                    self.atoms.enter,
                    enter_data(self.source, target.version, &self.types),
                )?,
                Out::Position {
                    target,
                    x,
                    y,
                    action,
                } => self.message(
                    target,
                    self.atoms.position,
                    position_data(
                        self.source,
                        x,
                        y,
                        CURRENT_TIME,
                        self.atoms.action_atom(action),
                    ),
                )?,
                Out::Leave(target) => {
                    self.message(target, self.atoms.leave, leave_data(self.source))?;
                }
                Out::Drop(target) => {
                    self.message(target, self.atoms.drop, drop_data(self.source, DROP_TIME))?;
                }
                Out::End(action) => ended = Some(action),
            }
        }
        self.conn.flush()?;
        Ok(ended)
    }

    /// One client message to `target` (to its proxy when it has one; the `window` field names the
    /// target either way).
    fn message(&self, target: Target, kind: u32, data: [u32; 5]) -> XResult<()> {
        let event = ClientMessageEvent::new(32, target.window, kind, data);
        self.conn
            .send_event(false, target.dest, EventMask::NO_EVENT, event)?;
        Ok(())
    }

    fn event(&mut self, event: Event, now: Instant, out: &mut Vec<Out>) -> XResult<()> {
        match event {
            Event::ClientMessage(message)
                if message.format == 32 && message.window == self.source =>
            {
                let data = message.data.as_data32();
                if message.type_ == self.atoms.status {
                    let status = parse_status(data);
                    let copy = self.session.actions();
                    let action = self.atoms.action_from_atom(status.action, copy.0, copy.1);
                    out.extend(self.session.status(now, &status, action));
                } else if message.type_ == self.atoms.finished {
                    let finished = parse_finished(data);
                    out.extend(self.session.finished(&finished));
                }
            }
            Event::SelectionRequest(request) => self.serve(&request, now)?,
            Event::SelectionClear(clear) if clear.selection == self.atoms.selection => {
                out.extend(self.session.abort());
            }
            _ => {}
        }
        Ok(())
    }

    /// Answers one `SelectionRequest` as [`classify`] says, with the payload only after the drop.
    /// Every check on the request is a **sanity filter** (see the module notes): X cannot say who
    /// sent it.
    fn serve(&mut self, request: &SelectionRequestEvent, now: Instant) -> XResult<()> {
        let over = self.session.over_target();
        let plausible = !sent_by_client(request.response_type)
            && request.requestor != self.source
            && time_ok(request.time, DROP_TIME)
            && over.is_some_and(|t| {
                plausibly_same_client(request.requestor, t.window, self.resource_mask)
                    || plausibly_same_client(request.requestor, t.dest, self.resource_mask)
            });
        let dropped = self.session.is_dropped();
        let mut answer = classify(
            &self.atoms,
            &self.offered,
            request.selection,
            request.target,
            plausible,
            dropped,
        );
        // An obsolete requestor names no property: it means the target's atom.
        let was_none = request.property == NONE;
        let property = if was_none {
            request.target
        } else {
            request.property
        };
        if answer != Answer::Refuse {
            let none_ok =
                over.is_some_and(|t| request.requestor == t.window || request.requestor == t.dest);
            let allowed = self
                .atom_name(property)
                .is_some_and(|name| property_allowed(property, &name, was_none, none_ok));
            if !allowed {
                answer = Answer::Refuse;
            }
        }
        let mut exhausted = false;
        let written = match answer {
            Answer::Targets => {
                let mut list = vec![self.atoms.targets];
                list.extend(self.offered.iter().map(|(atom, _)| *atom));
                self.conn
                    .change_property32(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        AtomEnum::ATOM,
                        &list,
                    )
                    .ok()
                    .is_some_and(|cookie| cookie.check().is_ok())
            }
            Answer::Data(mime) => {
                exhausted = self.session.reads_of(mime) >= MAX_READS_PER_TYPE;
                // `check()` waits for the server's answer: a write it refused is not a read.
                let ok = self.session.take_read(&self.payload, mime)
                    && self.payload.get(mime).is_some_and(|data| {
                        data.len() <= self.limit
                            && self
                                .conn
                                .change_property8(
                                    PropMode::REPLACE,
                                    request.requestor,
                                    property,
                                    request.target,
                                    data,
                                )
                                .ok()
                                .is_some_and(|cookie| cookie.check().is_ok())
                    });
                if ok {
                    self.session.served(now);
                }
                ok
            }
            Answer::Refuse => false,
        };
        if dropped && !written && !exhausted && self.is_offered(request.target) {
            // An offered type asked for after the drop was refused or failed to write: the target
            // may have less than it needs, so this drag cannot end as a delivery. (A read over
            // the per-type limit is not that: it only refuses one more copy.)
            self.session.transfer_cut();
        }
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: if written { property } else { NONE },
        };
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        Ok(())
    }

    /// The name of `atom`, `None` when the server does not know it.
    fn atom_name(&self, atom: u32) -> Option<String> {
        let reply = self.conn.get_atom_name(atom).ok()?.reply().ok()?;
        Some(String::from_utf8_lossy(&reply.name).into_owned())
    }

    fn is_offered(&self, atom: u32) -> bool {
        self.offered.iter().any(|(offered, _)| *offered == atom)
    }
}

impl Drop for Drag {
    /// Hanging up is not a way to finish sending. An X server closes a client whose socket reports a
    /// hang-up *without reading what the client sent last* (`ClientReady` in Xorg's `os/connection.c`,
    /// which Xwayland shares), so on a busy server the final `XdndLeave` of a cancelled or refused drag
    /// was thrown away together with the window that sent it: the target never heard the pointer leave.
    /// One round trip first makes the server handle everything sent so far, as `XCloseDisplay` does.
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }
        let _ = self
            .conn
            .get_input_focus()
            .ok()
            .and_then(|cookie| cookie.reply().ok());
    }
}

/// Interns the names of [`Atoms`] in one round trip.
fn intern_atoms(conn: &RustConnection) -> XResult<Atoms> {
    let cookies = Atoms::NAMES
        .iter()
        .map(|name| conn.intern_atom(false, name.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut ids = [0u32; 13];
    for (id, cookie) in ids.iter_mut().zip(cookies) {
        *id = cookie.reply()?.atom;
    }
    Ok(Atoms::from_ids(ids))
}

/// The atoms of the offered names: `(atom, type served)` pairs and the plain atom list.
fn intern_offered(conn: &RustConnection, names: &[Offered]) -> XResult<(OfferedAtoms, Vec<u32>)> {
    let cookies = names
        .iter()
        .map(|offered| conn.intern_atom(false, offered.name.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut pairs = Vec::with_capacity(names.len());
    let mut types = Vec::with_capacity(names.len());
    for (offered, cookie) in names.iter().zip(cookies) {
        let atom = cookie.reply()?.atom;
        pairs.push((atom, offered.mime));
        types.push(atom);
    }
    Ok((pairs, types))
}

/// The keycode that types Escape, if the keyboard has one.
fn escape_keycode(conn: &RustConnection) -> Option<u8> {
    let setup = conn.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let count = max.checked_sub(min)?.checked_add(1)?;
    let map = conn.get_keyboard_mapping(min, count).ok()?.reply().ok()?;
    let per = usize::from(map.keysyms_per_keycode).max(1);
    map.keysyms
        .chunks(per)
        .position(|syms| syms.contains(&KEYSYM_ESCAPE))
        .and_then(|i| u8::try_from(i).ok())
        .map(|i| min.saturating_add(i))
}

/// Whether the key with `code` is down (the server's state, whichever window has the focus).
fn key_down(conn: &RustConnection, code: u8) -> XResult<bool> {
    let keys = conn.query_keymap()?.reply()?.keys;
    Ok(keys[usize::from(code / 8)] & (1 << (code % 8)) != 0)
}

/// What a walk of the window tree found.
enum Lookup {
    /// The first `XdndAware` window under the pointer, or `None` when there is none.
    Found(Option<Target>),
    /// A window of the path was destroyed meanwhile (`BadWindow`): keep the last answer.
    Stale,
}

/// The first `XdndAware` window under the pointer, walking down from `root`. Only a failing
/// connection is an error; a window that vanished mid-walk is [`Lookup::Stale`].
fn find_target(conn: &RustConnection, atoms: &Atoms, root: u32, source: u32) -> XResult<Lookup> {
    let mut window = root;
    for _ in 0..MAX_DEPTH {
        let reply = match conn.query_pointer(window)?.reply() {
            Ok(reply) => reply,
            Err(ReplyError::X11Error(error)) if error.error_kind == ErrorKind::Window => {
                return Ok(Lookup::Stale);
            }
            Err(error) => return Err(error.into()),
        };
        let child = reply.child;
        if child == NONE || child == source {
            return Ok(Lookup::Found(None));
        }
        window = child;
        if let Some(target) = aware_target(conn, atoms, window) {
            return Ok(Lookup::Found(Some(target)));
        }
    }
    Ok(Lookup::Found(None))
}

/// `window` as a drop target: it (or its proxy) says `XdndAware`, at a version that is spoken.
fn aware_target(conn: &RustConnection, atoms: &Atoms, window: u32) -> Option<Target> {
    let dest = proxy_of(conn, atoms, window).unwrap_or(window);
    let aware = first_value(conn, dest, atoms.aware, AtomEnum::ATOM.into())?;
    let version = negotiated_version(aware)?;
    Some(Target {
        window,
        dest,
        version,
    })
}

/// The `XdndProxy` of `window`, if it names a window that names itself back (the check that
/// keeps a stale property from redirecting messages).
fn proxy_of(conn: &RustConnection, atoms: &Atoms, window: u32) -> Option<u32> {
    let proxy = first_value(conn, window, atoms.proxy, AtomEnum::WINDOW.into())?;
    let back = first_value(conn, proxy, atoms.proxy, AtomEnum::WINDOW.into())?;
    (proxy != NONE && back == proxy).then_some(proxy)
}

/// The first 32-bit value of a property, `None` when it is missing or the window is gone.
fn first_value(conn: &RustConnection, window: u32, property: u32, kind: u32) -> Option<u32> {
    let reply = conn
        .get_property(false, window, property, kind, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    reply.value32()?.next()
}

#[cfg(test)]
mod tests {
    use x11rb::rust_connection::DefaultStream;

    use super::*;

    const SEND_EVENT: u8 = 25;
    const GET_INPUT_FOCUS: u8 = 43;
    /// Not an opcode: what the stand-in server notes when the client hangs up.
    const HANG_UP: u8 = 0;

    /// What an X server with one screen answers to a connection setup request.
    fn setup_reply() -> Vec<u8> {
        let mut body = Vec::new();
        // release, resource id base and mask, motion buffer size
        for word in [12_000_000u32, 0x0020_0000, 0x001f_ffff, 256] {
            body.extend(word.to_ne_bytes());
        }
        body.extend(4u16.to_ne_bytes()); // vendor length
        body.extend(u16::MAX.to_ne_bytes()); // maximum request length
        // screens, pixmap formats, byte order, bit order, scanline unit and pad, keycodes, padding
        body.extend([1, 1, 0, 0, 32, 32, 8, 255, 0, 0, 0, 0]);
        body.extend(*b"test");
        body.extend([24, 32, 32, 0, 0, 0, 0, 0]); // one pixmap format
        // the screen: root, colormap, white and black pixel, input masks
        for word in [0x100u32, 0x101, 0x00ff_ffff, 0, 0] {
            body.extend(word.to_ne_bytes());
        }
        // size in pixels and millimeters, installed maps
        for half in [800u16, 600, 200, 150, 1, 1] {
            body.extend(half.to_ne_bytes());
        }
        body.extend(0x102u32.to_ne_bytes()); // root visual
        body.extend([0, 0, 24, 0]); // backing stores, save unders, root depth, no depths
        let mut reply = vec![1, 0]; // success
        reply.extend(11u16.to_ne_bytes());
        reply.extend(0u16.to_ne_bytes());
        reply.extend(u16::try_from(body.len() / 4).unwrap().to_ne_bytes());
        reply.extend(body);
        reply
    }

    /// A stand-in X server on one end of a socket pair: it answers the setup and `GetInputFocus`, and
    /// returns the major opcode of every request it received, then [`HANG_UP`] when the client closed.
    fn serve(mut stream: UnixStream) -> JoinHandle<Vec<u8>> {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        thread::spawn(move || {
            let mut seen = Vec::new();
            let mut setup = [0u8; 12];
            if stream.read_exact(&mut setup).is_err() || stream.write_all(&setup_reply()).is_err() {
                return seen;
            }
            let mut sequence = 0u16;
            loop {
                let mut head = [0u8; 4];
                let words = match stream.read_exact(&mut head) {
                    Ok(()) => usize::from(u16::from_ne_bytes([head[2], head[3]])),
                    Err(_) => 0,
                };
                let mut rest = vec![0u8; (words * 4).saturating_sub(4)];
                if words == 0 || stream.read_exact(&mut rest).is_err() {
                    seen.push(HANG_UP);
                    return seen;
                }
                sequence = sequence.wrapping_add(1);
                seen.push(head[0]);
                if head[0] == GET_INPUT_FOCUS {
                    let mut reply = [0u8; 32];
                    reply[0] = 1; // a reply
                    reply[1] = 1; // revert to the pointer root
                    reply[2..4].copy_from_slice(&sequence.to_ne_bytes());
                    if stream.write_all(&reply).is_err() {
                        return seen;
                    }
                }
            }
        })
    }

    #[test]
    fn xdnd_x11_the_connection_is_hung_up_only_after_the_server_handled_the_last_message() {
        let (client, server) = UnixStream::pair().unwrap();
        let server = serve(server);
        let (stream, _) = DefaultStream::from_unix_stream(client).unwrap();
        let conn = RustConnection::connect_to_stream(stream, 0).unwrap();
        let drag = Drag {
            conn,
            atoms: Atoms::from_ids([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]),
            root: 0x100,
            source: 0x0020_0001,
            resource_mask: 0x001f_ffff,
            payload: Payload::new(vec![("text/plain;charset=utf-8".into(), b"hello".to_vec())])
                .unwrap(),
            offered: Vec::new(),
            types: Vec::new(),
            session: Session::new(true, false, Instant::now()),
            button: 0x100,
            escape: None,
            escape_down: false,
            limit: 1 << 20,
        };
        let target = Target {
            window: 0x0040_0001,
            dest: 0x0040_0001,
            version: 5,
        };
        // What a release over a target that refused sends: the leave, then the end of the drag.
        let ended = drag.send(&[Out::Leave(target), Out::End(None)]);
        assert!(matches!(ended, Ok(Some(None))));
        drop(drag);
        assert_eq!(
            server.join().unwrap(),
            [SEND_EVENT, GET_INPUT_FOCUS, HANG_UP],
            "the leave, a round trip that waits for it to be handled, and only then the hang-up"
        );
    }
}
