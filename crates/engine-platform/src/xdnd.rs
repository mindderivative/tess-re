//! New: the XDND (X11 drag and drop, protocol version 5) rules of a drag *source*, apart from any
//! X connection: how a message is laid out, which version two ends speak, which action is
//! proposed, when a `XdndPosition` is due, which selection request may be answered with bytes,
//! and the [`Session`], the state machine that turns "the pointer is here, over this window, a
//! status came, the button went up" into the messages to send and the one end of the drag. The
//! X side that applies them (a second connection, the polling loop) is [`crate::xdnd_x11`]; this
//! module has no X object in it, so every rule is unit-tested without a server.
//!
//! **What XDND asks of a source** (the protocol, <https://www.freedesktop.org/wiki/Specifications/XDND/>):
//! own the selection `XdndSelection`; find the window under the pointer that has the property
//! `XdndAware` (its value is the highest version that window speaks; a window may name a proxy
//! window with `XdndProxy` that receives its messages); tell it `XdndEnter` (the source window,
//! the version, the first three offered types or a flag that more are in the property
//! `XdndTypeList`), then `XdndPosition` as the pointer moves (root coordinates, the proposed
//! action), each answered by `XdndStatus` (accepted or not, the action it would take, and a
//! rectangle in which no further positions are needed); `XdndLeave` when the pointer goes
//! elsewhere; on release over a window that accepted, `XdndDrop`, after which the target converts
//! the selection and reads the bytes (`SelectionRequest`), and in version 5 tells the source it is
//! done with `XdndFinished` (the action it performed).
//!
//! **Privacy: X11 cannot keep the bytes from other local clients.** The *types* are announced to
//! every XDND window the pointer crosses (the protocol makes that unavoidable). The *bytes* are
//! served only after the drop was sent ([`classify`] refuses a conversion of an offered type
//! before it), and each type at most [`MAX_READS_PER_TYPE`] times, but **the X server cannot say
//! which client sent a `ConvertSelection`**: the requestor window is whatever the sender names,
//! and a `SendEvent` can forge the request too. So from `XdndDrop` until the drag ends **any
//! local X client can read the payload**, exactly as with the X clipboard: never put a secret in
//! an X11 drag payload. The checks here are *sanity filters* that make accidents and blind
//! clients fail, not a security boundary: the requestor must look like a window of the client the
//! drop went to ([`plausibly_same_client`]), the event must not carry the `send_event` flag
//! ([`sent_by_client`]), its time must be `CurrentTime` or the drop's ([`time_ok`]), and the
//! property it names must not be a core or window-manager one ([`property_allowed`]).

use std::time::{Duration, Instant};

use engine_core::DropAction;

use crate::clipboard::Payload;
use crate::dnd_source::{Ended, SourceMachine};

/// The XDND version this source speaks.
pub(crate) const OUR_VERSION: u32 = 5;
/// The lowest version of a target a drag is offered to (versions 1 and 2 are not spoken).
pub(crate) const MIN_VERSION: u32 = 3;
/// A `XdndPosition` that gets no `XdndStatus` for this long stops being waited for.
pub(crate) const STATUS_WAIT: Duration = Duration::from_millis(1000);
/// A release while a position is still unanswered waits this long for the answer before it
/// decides (it drops if the target accepted, else the drag is cancelled).
pub(crate) const RELEASE_WAIT: Duration = Duration::from_millis(500);
/// A version 5 target that has read the bytes must say `XdndFinished` within this long.
pub(crate) const FINISH_AFTER_READ: Duration = Duration::from_secs(5);
/// A target older than version 5 never says it is finished: the drag ends this long after its
/// last conversion was answered.
pub(crate) const IDLE_AFTER_READ: Duration = Duration::from_secs(2);
/// ... and this long after the drop when it never asked for the bytes at all.
pub(crate) const FIRST_READ_WAIT: Duration = Duration::from_secs(10);
/// Room kept below the connection's maximum request size for a `ChangeProperty` header.
const REQUEST_HEADROOM: usize = 64;

// ---- modifier and button masks (core protocol `KeyButMask`) ---------------------------------

pub(crate) const MASK_SHIFT: u16 = 0x0001;
pub(crate) const MASK_CONTROL: u16 = 0x0004;
/// Button 1 to 5, in the order of the protocol.
pub(crate) const MASK_BUTTONS: [u16; 5] = [0x0100, 0x0200, 0x0400, 0x0800, 0x1000];

/// The button a drag starts with: the lowest one down in `mask`.
pub(crate) fn starting_button(mask: u16) -> Option<u16> {
    MASK_BUTTONS.iter().copied().find(|b| mask & b != 0)
}

// ---- atoms ------------------------------------------------------------------------------------

/// The atoms a source needs, by the numbers a server gave them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Atoms {
    pub aware: u32,
    pub enter: u32,
    pub position: u32,
    pub status: u32,
    pub leave: u32,
    pub drop: u32,
    pub finished: u32,
    pub selection: u32,
    pub type_list: u32,
    pub action_copy: u32,
    pub action_move: u32,
    pub proxy: u32,
    pub targets: u32,
}

impl Atoms {
    /// The names, in the order [`from_ids`](Self::from_ids) takes the numbers.
    pub(crate) const NAMES: [&'static str; 13] = [
        "XdndAware",
        "XdndEnter",
        "XdndPosition",
        "XdndStatus",
        "XdndLeave",
        "XdndDrop",
        "XdndFinished",
        "XdndSelection",
        "XdndTypeList",
        "XdndActionCopy",
        "XdndActionMove",
        "XdndProxy",
        "TARGETS",
    ];

    pub(crate) fn from_ids(ids: [u32; 13]) -> Self {
        let [
            aware,
            enter,
            position,
            status,
            leave,
            drop,
            finished,
            selection,
            type_list,
            action_copy,
            action_move,
            proxy,
            targets,
        ] = ids;
        Self {
            aware,
            enter,
            position,
            status,
            leave,
            drop,
            finished,
            selection,
            type_list,
            action_copy,
            action_move,
            proxy,
            targets,
        }
    }

    /// The atom naming `action` in a message.
    pub(crate) fn action_atom(&self, action: DropAction) -> u32 {
        match action {
            DropAction::Move => self.action_move,
            DropAction::Copy | DropAction::Link => self.action_copy,
        }
    }

    /// The action `atom` names, if it is one this source offers (`copy` or `move` and allowed).
    /// `XdndActionPrivate`, `Link`, `Ask`, an unknown atom and none are `None`: a drag offering
    /// copy and move does not take a target's private or ask answer as a delivery.
    pub(crate) fn action_from_atom(&self, atom: u32, copy: bool, mv: bool) -> Option<DropAction> {
        if atom == 0 {
            None
        } else if atom == self.action_copy && copy {
            Some(DropAction::Copy)
        } else if atom == self.action_move && mv {
            Some(DropAction::Move)
        } else {
            None
        }
    }
}

// ---- versions, actions, types ------------------------------------------------------------------

/// The version to speak to a target whose `XdndAware` says `aware`: ours or the target's, the
/// lower; `None` below [`MIN_VERSION`].
pub(crate) fn negotiated_version(aware: u32) -> Option<u32> {
    let version = aware.min(OUR_VERSION);
    (version >= MIN_VERSION).then_some(version)
}

/// The action to propose now: the only one the app allows, else (with both) `Move` while Shift
/// is held and `Copy` otherwise (Control also asks for `Copy`; with both held, Control wins: the
/// action that deletes nothing). Recomputed on every position, so a modifier pressed mid-drag
/// shows up.
pub(crate) fn proposed_action(copy: bool, mv: bool, mask: u16) -> DropAction {
    match (copy, mv) {
        (true, false) | (false, false) => DropAction::Copy,
        (false, true) => DropAction::Move,
        (true, true) => {
            if mask & MASK_CONTROL == 0 && mask & MASK_SHIFT != 0 {
                DropAction::Move
            } else {
                DropAction::Copy
            }
        }
    }
}

/// One offered selection target: the atom's name and the payload type it serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offered {
    pub name: String,
    pub mime: &'static str,
}

/// The selection targets a payload is offered under: each type by its own name, then the legacy
/// name an X client without MIME types asks for (`UTF8_STRING` for UTF-8 plain text). At most
/// one more than the payload's types.
pub(crate) fn offered_names(mimes: impl IntoIterator<Item = &'static str>) -> Vec<Offered> {
    let mut list: Vec<Offered> = mimes
        .into_iter()
        .map(|mime| Offered {
            name: mime.to_string(),
            mime,
        })
        .collect();
    if let Some(text) = list
        .iter()
        .find(|o| o.mime == "text/plain;charset=utf-8")
        .map(|o| o.mime)
    {
        list.push(Offered {
            name: "UTF8_STRING".into(),
            mime: text,
        });
    }
    list
}

// ---- messages ----------------------------------------------------------------------------------

/// A target window and where its messages go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    /// The `XdndAware` window under the pointer; the `window` of every message.
    pub window: u32,
    /// Where messages are sent: `window`, or its `XdndProxy`.
    pub dest: u32,
    /// The version spoken (see [`negotiated_version`]).
    pub version: u32,
}

/// `XdndEnter`'s data: the source, the version in the top byte and bit 0 set when more than three
/// types are offered (then they are in `XdndTypeList`), and the first three types (zero fills).
pub(crate) fn enter_data(source: u32, version: u32, types: &[u32]) -> [u32; 5] {
    let mut data = [source, version << 24, 0, 0, 0];
    if types.len() > 3 {
        data[1] |= 1;
    }
    for (slot, atom) in data[2..].iter_mut().zip(types) {
        *slot = *atom;
    }
    data
}

/// A coordinate as the 16 bits the protocol has; a negative or huge one is clamped.
fn short(v: i32) -> u32 {
    v.clamp(0, i32::from(u16::MAX)) as u32
}

/// `XdndPosition`'s data: the source, the pointer in root coordinates, the time and the action.
pub(crate) fn position_data(source: u32, x: i32, y: i32, time: u32, action: u32) -> [u32; 5] {
    [source, 0, (short(x) << 16) | short(y), time, action]
}

pub(crate) fn leave_data(source: u32) -> [u32; 5] {
    [source, 0, 0, 0, 0]
}

pub(crate) fn drop_data(source: u32, time: u32) -> [u32; 5] {
    [source, 0, time, 0, 0]
}

/// A rectangle in root coordinates; empty (zero width or height) contains nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub(crate) fn contains(&self, x: i32, y: i32) -> bool {
        let inside = |p: i32, origin: i32, len: u32| {
            p >= origin && i64::from(p) - i64::from(origin) < i64::from(len)
        };
        inside(x, self.x, self.w) && inside(y, self.y, self.h)
    }
}

/// A decoded `XdndStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StatusMsg {
    /// The target window that answers (`window` of the `XdndEnter` it answers).
    pub window: u32,
    pub accept: bool,
    /// The target wants positions even while the pointer stays in `rect`.
    pub want_in_rect: bool,
    pub rect: Rect,
    /// The action atom the target would perform.
    pub action: u32,
}

pub(crate) fn parse_status(d: [u32; 5]) -> StatusMsg {
    StatusMsg {
        window: d[0],
        accept: d[1] & 1 != 0,
        want_in_rect: d[1] & 2 != 0,
        rect: Rect {
            x: (d[2] >> 16) as i32,
            y: (d[2] & 0xFFFF) as i32,
            w: d[3] >> 16,
            h: d[3] & 0xFFFF,
        },
        action: d[4],
    }
}

/// A decoded `XdndFinished` (version 5; earlier versions send only the window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FinishedMsg {
    pub window: u32,
    pub accepted: bool,
    pub action: u32,
}

pub(crate) fn parse_finished(d: [u32; 5]) -> FinishedMsg {
    FinishedMsg {
        window: d[0],
        accepted: d[1] & 1 != 0,
        action: d[2],
    }
}

// ---- selection requests --------------------------------------------------------------------------

/// What to answer a selection request with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The list of offered target atoms.
    Targets,
    /// The bytes of this payload type.
    Data(&'static str),
    /// Nothing: reply with property `None`.
    Refuse,
}

/// A **sanity filter**, not authentication: whether two window ids *look like* one X client's, a
/// client's ids sharing every bit outside the server's `resource_id_mask`. The requestor field of
/// a selection request is whatever its sender writes, so a hostile client passes this by naming
/// a window of the target (see the module notes).
pub(crate) fn plausibly_same_client(a: u32, b: u32, resource_mask: u32) -> bool {
    a != 0 && b != 0 && (a & !resource_mask) == (b & !resource_mask)
}

/// The answer to a `SelectionRequest` for `selection` and `target`. `plausible`: the request
/// passed the sanity filters ([`plausibly_same_client`] and the others); `dropped`: `XdndDrop` has been sent. The list of
/// types may be read by that client at any time (it was announced in `XdndEnter`); bytes only
/// after the drop; anything else is refused.
pub(crate) fn classify(
    atoms: &Atoms,
    offered: &[(u32, &'static str)],
    selection: u32,
    target: u32,
    plausible: bool,
    dropped: bool,
) -> Answer {
    if selection != atoms.selection || !plausible {
        return Answer::Refuse;
    }
    if target == atoms.targets {
        return Answer::Targets;
    }
    match offered.iter().find(|(atom, _)| *atom == target) {
        Some((_, mime)) if dropped => Answer::Data(mime),
        _ => Answer::Refuse,
    }
}

/// The most bytes one property write may carry on a connection whose largest request is
/// `max_request_bytes` (INCR is not spoken, so a payload must fit one write).
pub(crate) fn max_property_bytes(max_request_bytes: usize) -> usize {
    max_request_bytes.saturating_sub(REQUEST_HEADROOM)
}

/// Whether every type of `payload` fits one property write of at most `limit` bytes.
pub(crate) fn payload_fits(payload: &Payload, limit: usize) -> bool {
    payload
        .mimes()
        .all(|mime| payload.get(mime).is_some_and(|data| data.len() <= limit))
}

// ---- one drag ------------------------------------------------------------------------------------

/// The most times one offered type is served in one drag (a target reads once; a second read is
/// room for a retry). Limits what a blind reader gets from one drag.
pub(crate) const MAX_READS_PER_TYPE: u8 = 2;
/// The highest predefined X atom (`XA_WM_TRANSIENT_FOR`): a request naming one of these
/// properties (`WM_NAME`, `WM_HINTS`, `RESOURCE_MANAGER`, the cut buffers ...) is refused.
const LAST_PREDEFINED_ATOM: u32 = 68;
/// Property name prefixes a selection reply may never write: window-manager, EWMH, XDND, Motif,
/// GTK, XSETTINGS, XKB and KDE hints on the target's windows.
const BLOCKED_PROPERTY_PREFIXES: [&str; 9] = [
    "WM_",
    "_NET_",
    "Xdnd",
    "_MOTIF_",
    "_GTK_",
    "_XSETTINGS",
    "_XKB",
    "_KDE_",
    "XKLAVIER",
];

/// Whether a `SelectionRequest` event was sent by a client with `SendEvent` (the `0x80` bit of
/// its type): the server's own never are, so a forged request is refused.
pub(crate) fn sent_by_client(response_type: u8) -> bool {
    response_type & 0x80 != 0
}

/// Whether a request's `time` is acceptable: `CurrentTime` (0) or the time the `XdndDrop` named
/// (`drop_time`). A speed bump against a blind client, nothing more (0 is always allowed).
pub(crate) fn time_ok(time: u32, drop_time: u32) -> bool {
    time == 0 || time == drop_time
}

/// Whether the reply may be written to the property `property` (named `name`): a property
/// the requestor chose is never a predefined atom nor one with a blocked prefix. With no property
/// in the request (an obsolete client) the *target atom* is the property, and only the drop's
/// own target window may be given that (`none_ok`).
pub(crate) fn property_allowed(property: u32, name: &str, was_none: bool, none_ok: bool) -> bool {
    property > LAST_PREDEFINED_ATOM
        && !BLOCKED_PROPERTY_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        && (!was_none || none_ok)
}

/// What the X side is to do, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Out {
    /// Send `XdndEnter` to the target.
    Enter(Target),
    /// Send `XdndPosition`.
    Position {
        target: Target,
        x: i32,
        y: i32,
        action: DropAction,
    },
    Leave(Target),
    Drop(Target),
    /// The drag is over: the one end, with what the target did (`None`: nothing).
    End(Option<DropAction>),
}

/// What is known of the window the pointer is over.
#[derive(Debug)]
struct Over {
    target: Target,
    /// The action the target said it would perform, when it accepted.
    accepted: Option<DropAction>,
    /// A position was sent at this time and not yet answered.
    awaiting: Option<Instant>,
    /// The latest position sent and the action proposed with it.
    sent: Option<((i32, i32), DropAction)>,
    /// From the last status: positions inside the rectangle are not needed unless wanted.
    rect: Option<(Rect, bool)>,
}

impl Over {
    fn new(target: Target) -> Self {
        Self {
            target,
            accepted: None,
            awaiting: None,
            sent: None,
            rect: None,
        }
    }
}

/// The state machine of one XDND drag source. Pure: the X thread calls these methods with what it
/// saw and sends what they return; every method returns at most one [`Out::End`] in all.
#[derive(Debug)]
pub(crate) struct Session {
    copy: bool,
    mv: bool,
    machine: SourceMachine,
    over: Option<Over>,
    /// The drop was sent (to `over`).
    dropped: bool,
    /// Released while a position was unanswered: decide at this time at the latest.
    release_by: Option<Instant>,
    dropped_at: Option<Instant>,
    served_at: Option<Instant>,
    /// How many times each offered type was served.
    reads: Vec<(&'static str, u8)>,
    ended: bool,
}

impl Session {
    pub(crate) fn new(copy: bool, mv: bool, now: Instant) -> Self {
        Self {
            copy,
            mv,
            machine: SourceMachine::new_at(now),
            over: None,
            dropped: false,
            release_by: None,
            dropped_at: None,
            served_at: None,
            reads: Vec::new(),
            ended: false,
        }
    }

    /// The actions the app offered: `(copy, move)`.
    pub(crate) fn actions(&self) -> (bool, bool) {
        (self.copy, self.mv)
    }

    /// Still being carried: the pointer decides what happens next.
    pub(crate) fn is_carrying(&self) -> bool {
        !self.ended && !self.dropped && self.release_by.is_none()
    }

    /// The window the drag is over (or was dropped on): its client may request the selection.
    pub(crate) fn over_target(&self) -> Option<Target> {
        self.over.as_ref().map(|over| over.target)
    }

    /// Whether `XdndDrop` has been sent and the drag is not over.
    pub(crate) fn is_dropped(&self) -> bool {
        self.dropped && !self.ended
    }

    /// A conversion was answered with bytes at `now` (a failed write is not one).
    pub(crate) fn served(&mut self, now: Instant) {
        self.served_at = Some(now);
    }

    /// An offered type was asked for after the drop and refused: the target may have less than
    /// it needs, so the drag cannot end as a delivery.
    pub(crate) fn transfer_cut(&mut self) {
        self.machine.transfer_cut();
    }

    fn end(&mut self, ended: Option<Ended>) -> Option<Out> {
        let Ended(action) = ended?;
        self.ended = true;
        Some(Out::End(action))
    }

    /// The pointer is at `pos` (root coordinates) over `hovered` (`None`: no `XdndAware` window),
    /// with modifier and button state `mask`. Call it on every turn while [`is_carrying`](Self::is_carrying):
    /// it sends only what is due (an enter or a leave when the window changed, a position when the
    /// pointer or the proposed action changed and the last was answered).
    pub(crate) fn pointer(
        &mut self,
        now: Instant,
        pos: (i32, i32),
        mask: u16,
        hovered: Option<Target>,
    ) -> Vec<Out> {
        if !self.is_carrying() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.over.as_ref().map(|o| o.target) != hovered {
            if let Some(old) = self.over.take() {
                out.push(Out::Leave(old.target));
                self.machine.action_chosen(None);
            }
            if let Some(target) = hovered {
                self.over = Some(Over::new(target));
                out.push(Out::Enter(target));
            }
        }
        let action = proposed_action(self.copy, self.mv, mask);
        if let Some(over) = self.over.as_mut() {
            if over
                .awaiting
                .is_some_and(|since| now.saturating_duration_since(since) >= STATUS_WAIT)
            {
                over.awaiting = None;
            }
            let unchanged = over.sent == Some((pos, action));
            let quiet = over.sent.is_some_and(|(_, a)| a == action)
                && over
                    .rect
                    .is_some_and(|(rect, want)| !want && rect.contains(pos.0, pos.1));
            if over.awaiting.is_none() && !unchanged && !quiet {
                over.awaiting = Some(now);
                over.sent = Some((pos, action));
                out.push(Out::Position {
                    target: over.target,
                    x: pos.0,
                    y: pos.1,
                    action,
                });
            }
        }
        out
    }

    /// An `XdndStatus` came: `action` is what the target would do, already decoded
    /// ([`Atoms::action_from_atom`]); a status of a window that is not the current one is ignored.
    pub(crate) fn status(
        &mut self,
        now: Instant,
        msg: &StatusMsg,
        action: Option<DropAction>,
    ) -> Vec<Out> {
        if self.ended || self.dropped {
            return Vec::new();
        }
        // A status that answers no position of ours is stale or forged.
        let Some(over) = self
            .over
            .as_mut()
            .filter(|o| o.target.window == msg.window && o.awaiting.is_some())
        else {
            return Vec::new();
        };
        over.awaiting = None;
        over.accepted = if msg.accept { action } else { None };
        over.rect = Some((msg.rect, msg.want_in_rect));
        let chosen = over.accepted;
        self.machine.action_chosen(chosen);
        if self.release_by.is_some() {
            return self.resolve_release(now);
        }
        Vec::new()
    }

    /// The starting button went up. Over a window that accepted: `XdndDrop`. Over one that did
    /// not, or none: the drag is cancelled. With a position unanswered, waits (at most
    /// [`RELEASE_WAIT`]) for the answer first.
    pub(crate) fn release(&mut self, now: Instant) -> Vec<Out> {
        if !self.is_carrying() {
            return Vec::new();
        }
        if self.over.as_ref().is_some_and(|o| o.awaiting.is_some()) {
            self.release_by = Some(now + RELEASE_WAIT);
            return Vec::new();
        }
        self.release_by = Some(now);
        self.resolve_release(now)
    }

    fn resolve_release(&mut self, now: Instant) -> Vec<Out> {
        self.release_by = None;
        let Some(over) = self.over.as_ref() else {
            let ended = self.machine.cancelled();
            return self.end(ended).into_iter().collect();
        };
        let target = over.target;
        if over.accepted.is_some() {
            self.machine.dropped(now);
            self.dropped = true;
            self.dropped_at = Some(now);
            vec![Out::Drop(target)]
        } else {
            let ended = self.machine.cancelled();
            let mut out = vec![Out::Leave(target)];
            out.extend(self.end(ended));
            out
        }
    }

    /// Escape, or any other reason to abandon a drag still being carried (a lost selection, the
    /// host stopping): leaves the window it is over and ends as `none`. After the drop the
    /// target owns the outcome: only [`abort`](Self::abort) ends it.
    pub(crate) fn cancel(&mut self) -> Vec<Out> {
        if !self.is_carrying() && self.release_by.is_none() {
            return Vec::new();
        }
        self.release_by = None;
        let mut out = Vec::new();
        if let Some(over) = self.over.take() {
            out.push(Out::Leave(over.target));
        }
        let ended = self.machine.cancelled();
        out.extend(self.end(ended));
        out
    }

    /// The selection was lost or the connection failed: ends as `none` in any phase.
    pub(crate) fn abort(&mut self) -> Vec<Out> {
        if self.ended {
            return Vec::new();
        }
        if self.dropped {
            let ended = self.machine.cancelled();
            return self.end(ended).into_iter().collect();
        }
        self.cancel()
    }

    /// An `XdndFinished` came (version 5 targets send it; an older one may). It is only believed
    /// once an offered type was really served: before any read it can only end the drag as
    /// cancelled (a forged "done" must not make the app delete data nobody received). The
    /// action reported is the one the target accepted in its last `XdndStatus`, never the one
    /// the `XdndFinished` names (a proposed copy cannot be turned into a move by it).
    pub(crate) fn finished(&mut self, msg: &FinishedMsg) -> Vec<Out> {
        if self.ended || !self.dropped {
            return Vec::new();
        }
        let Some(over) = self.over.as_ref().filter(|o| o.target.window == msg.window) else {
            return Vec::new();
        };
        let version = over.target.version;
        let ended = if !msg.accepted && version >= 5 {
            self.machine.cancelled()
        } else if self.served_at.is_some() {
            self.machine.finished()
        } else {
            return Vec::new();
        };
        self.end(ended).into_iter().collect()
    }

    /// Time passing: a release waiting for a status that never came, a target that never
    /// finished (or, before version 5, one that has been quiet long enough), a drag carried too
    /// long.
    pub(crate) fn tick(&mut self, now: Instant) -> Vec<Out> {
        if self.ended {
            return Vec::new();
        }
        if let Some(by) = self.release_by {
            return if now >= by {
                self.resolve_release(now)
            } else {
                Vec::new()
            };
        }
        if self.machine.overdue(now) {
            return self.abort();
        }
        if self.dropped {
            let old = self.over.as_ref().is_some_and(|o| o.target.version < 5);
            // A version 5 target that read and never said it is finished is given up on soon
            // (the bytes stay readable by anyone until the drag ends): as cancelled, so the app
            // deletes nothing.
            if !old
                && self
                    .served_at
                    .is_some_and(|at| now.saturating_duration_since(at) >= FINISH_AFTER_READ)
            {
                return self.abort();
            }
            if old {
                let (since, wait) = match self.served_at {
                    Some(at) => (at, IDLE_AFTER_READ),
                    None => (self.dropped_at.unwrap_or(now), FIRST_READ_WAIT),
                };
                if now.saturating_duration_since(since) >= wait {
                    let ended = self.machine.finished();
                    return self.end(ended).into_iter().collect();
                }
            }
        }
        Vec::new()
    }

    /// Whether bytes of `mime` may be written now (see [`SourceMachine::may_serve`]).
    pub(crate) fn may_serve(&self, payload: &Payload, mime: &str) -> bool {
        self.machine.may_serve(payload, mime)
    }

    /// How many times `mime` was served in this drag.
    pub(crate) fn reads_of(&self, mime: &str) -> u8 {
        self.reads
            .iter()
            .find(|(m, _)| *m == mime)
            .map_or(0, |(_, n)| *n)
    }

    /// [`may_serve`](Self::may_serve) and counts the read: `false` once `mime` was served
    /// [`MAX_READS_PER_TYPE`] times in this drag.
    pub(crate) fn take_read(&mut self, payload: &Payload, mime: &'static str) -> bool {
        if !self.may_serve(payload, mime) {
            return false;
        }
        match self.reads.iter_mut().find(|(m, _)| *m == mime) {
            Some((_, n)) if *n >= MAX_READS_PER_TYPE => false,
            Some((_, n)) => {
                *n += 1;
                true
            }
            None => {
                self.reads.push((mime, 1));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATOMS: Atoms = Atoms {
        aware: 1,
        enter: 2,
        position: 3,
        status: 4,
        leave: 5,
        drop: 6,
        finished: 7,
        selection: 8,
        type_list: 9,
        action_copy: 10,
        action_move: 11,
        proxy: 12,
        targets: 13,
    };

    fn target(version: u32) -> Target {
        Target {
            window: 0x400001,
            dest: 0x400001,
            version,
        }
    }

    fn accept(window: u32, action: u32) -> StatusMsg {
        StatusMsg {
            window,
            accept: true,
            want_in_rect: false,
            rect: Rect::default(),
            action,
        }
    }

    fn payload() -> Payload {
        Payload::new(vec![
            ("text/plain;charset=utf-8".into(), b"hello".to_vec()),
            ("text/uri-list".into(), b"file:///a\r\n".to_vec()),
        ])
        .unwrap()
    }

    // -- encoding

    #[test]
    fn xdnd_enter_carries_the_version_and_up_to_three_types() {
        assert_eq!(enter_data(7, 5, &[20, 21]), [7, 5 << 24, 20, 21, 0]);
        assert_eq!(enter_data(7, 5, &[20, 21, 22]), [7, 5 << 24, 20, 21, 22]);
        assert_eq!(
            enter_data(7, 4, &[20, 21, 22, 23]),
            [7, (4 << 24) | 1, 20, 21, 22],
            "more than three: the flag, the first three, the rest in XdndTypeList"
        );
        assert_eq!(enter_data(7, 5, &[]), [7, 5 << 24, 0, 0, 0]);
    }

    #[test]
    fn xdnd_position_packs_root_coordinates_into_two_shorts() {
        assert_eq!(
            position_data(7, 300, 200, 0, 10),
            [7, 0, (300 << 16) | 200, 0, 10]
        );
        assert_eq!(
            position_data(7, -5, 70000, 0, 10)[2],
            65535,
            "x clamps to 0, y to 65535"
        );
    }

    #[test]
    fn xdnd_leave_and_drop_name_the_source() {
        assert_eq!(leave_data(9), [9, 0, 0, 0, 0]);
        assert_eq!(drop_data(9, 1234), [9, 0, 1234, 0, 0]);
    }

    #[test]
    fn xdnd_status_and_finished_decode() {
        let status = parse_status([0x400001, 3, (10 << 16) | 20, (30 << 16) | 40, 10]);
        assert_eq!(
            status,
            StatusMsg {
                window: 0x400001,
                accept: true,
                want_in_rect: true,
                rect: Rect {
                    x: 10,
                    y: 20,
                    w: 30,
                    h: 40
                },
                action: 10,
            }
        );
        let refused = parse_status([5, 0, 0, 0, 0]);
        assert!(!refused.accept && !refused.want_in_rect);
        assert_eq!(
            parse_finished([5, 1, 11, 0, 0]),
            FinishedMsg {
                window: 5,
                accepted: true,
                action: 11
            }
        );
        assert!(!parse_finished([5, 0, 0, 0, 0]).accepted);
    }

    #[test]
    fn xdnd_a_rectangle_contains_its_inside_only() {
        let r = Rect {
            x: 10,
            y: 10,
            w: 5,
            h: 5,
        };
        assert!(r.contains(10, 10) && r.contains(14, 14));
        assert!(!r.contains(15, 10) && !r.contains(10, 15) && !r.contains(9, 10));
        assert!(
            !Rect::default().contains(0, 0),
            "an empty rectangle holds nothing"
        );
    }

    // -- negotiation, actions, types

    #[test]
    fn xdnd_the_lower_version_is_spoken_and_old_targets_are_not() {
        assert_eq!(negotiated_version(5), Some(5));
        assert_eq!(
            negotiated_version(9),
            Some(5),
            "a newer target is spoken to as 5"
        );
        assert_eq!(negotiated_version(4), Some(4));
        assert_eq!(negotiated_version(3), Some(3));
        assert_eq!(negotiated_version(2), None);
        assert_eq!(negotiated_version(0), None);
    }

    #[test]
    fn xdnd_actions_follow_the_modifiers_and_the_app() {
        assert_eq!(proposed_action(true, false, 0), DropAction::Copy);
        assert_eq!(proposed_action(true, false, MASK_SHIFT), DropAction::Copy);
        assert_eq!(proposed_action(false, true, 0), DropAction::Move);
        assert_eq!(proposed_action(true, true, 0), DropAction::Copy);
        assert_eq!(proposed_action(true, true, MASK_SHIFT), DropAction::Move);
        assert_eq!(proposed_action(true, true, MASK_CONTROL), DropAction::Copy);
        assert_eq!(
            proposed_action(true, true, MASK_CONTROL | MASK_SHIFT),
            DropAction::Copy,
            "Control wins: the action that deletes nothing"
        );
    }

    #[test]
    fn xdnd_a_target_answer_counts_only_when_the_app_allows_it() {
        assert_eq!(
            ATOMS.action_from_atom(10, true, false),
            Some(DropAction::Copy)
        );
        assert_eq!(
            ATOMS.action_from_atom(10, false, true),
            None,
            "copy not offered"
        );
        assert_eq!(
            ATOMS.action_from_atom(11, true, true),
            Some(DropAction::Move)
        );
        assert_eq!(
            ATOMS.action_from_atom(11, true, false),
            None,
            "move not offered"
        );
        assert_eq!(
            ATOMS.action_from_atom(99, true, true),
            None,
            "private, link, ask, unknown"
        );
        assert_eq!(ATOMS.action_from_atom(0, true, true), None);
        assert_eq!(ATOMS.action_atom(DropAction::Move), 11);
        assert_eq!(ATOMS.action_atom(DropAction::Copy), 10);
    }

    #[test]
    fn xdnd_utf8_text_gets_the_legacy_name_too() {
        let names = offered_names(payload().mimes());
        let list: Vec<(&str, &str)> = names.iter().map(|o| (o.name.as_str(), o.mime)).collect();
        assert_eq!(
            list,
            vec![
                ("text/plain;charset=utf-8", "text/plain;charset=utf-8"),
                ("text/uri-list", "text/uri-list"),
                ("UTF8_STRING", "text/plain;charset=utf-8"),
            ]
        );
        let only_uris = offered_names(["text/uri-list"]);
        assert_eq!(only_uris.len(), 1);
    }

    #[test]
    fn xdnd_the_button_a_drag_starts_with_is_the_lowest_down() {
        assert_eq!(starting_button(0), None);
        assert_eq!(
            starting_button(MASK_SHIFT),
            None,
            "a modifier is not a button"
        );
        assert_eq!(starting_button(0x0100 | 0x0400), Some(0x0100));
        assert_eq!(starting_button(0x0400), Some(0x0400));
    }

    // -- selection requests

    const OFFERED: [(u32, &str); 3] = [
        (30, "text/plain;charset=utf-8"),
        (31, "text/uri-list"),
        (14, "text/plain;charset=utf-8"),
    ];

    #[test]
    fn xdnd_bytes_are_served_only_after_the_drop() {
        let ask = |target, ok, dropped| classify(&ATOMS, &OFFERED, 8, target, ok, dropped);
        assert_eq!(ask(31, true, false), Answer::Refuse, "while hovering");
        assert_eq!(ask(31, true, true), Answer::Data("text/uri-list"));
        assert_eq!(
            ask(14, true, true),
            Answer::Data("text/plain;charset=utf-8"),
            "the UTF8_STRING alias serves the text"
        );
    }

    #[test]
    fn xdnd_the_type_list_is_answered_without_a_drop_but_only_to_the_target() {
        assert_eq!(
            classify(&ATOMS, &OFFERED, 8, 13, true, false),
            Answer::Targets
        );
        assert_eq!(
            classify(&ATOMS, &OFFERED, 8, 13, false, true),
            Answer::Refuse
        );
    }

    #[test]
    fn xdnd_a_stranger_another_selection_or_an_unoffered_type_is_refused() {
        assert_eq!(
            classify(&ATOMS, &OFFERED, 8, 31, false, true),
            Answer::Refuse
        );
        assert_eq!(
            classify(&ATOMS, &OFFERED, 99, 31, true, true),
            Answer::Refuse,
            "CLIPBOARD, say"
        );
        assert_eq!(
            classify(&ATOMS, &OFFERED, 8, 77, true, true),
            Answer::Refuse
        );
    }

    #[test]
    fn xdnd_two_windows_look_like_one_client_when_their_ids_share_the_base() {
        let mask = 0x001f_ffff;
        assert!(plausibly_same_client(0x0480_0001, 0x0480_0abc, mask));
        assert!(!plausibly_same_client(0x0480_0001, 0x0500_0001, mask));
        assert!(!plausibly_same_client(0, 0, mask), "no window is no client");
        assert!(!plausibly_same_client(0x0480_0001, 0, mask));
    }

    #[test]
    fn xdnd_a_payload_must_fit_one_property_write() {
        let p = payload();
        assert!(payload_fits(&p, 11));
        assert!(!payload_fits(&p, 10), "text/uri-list holds 11 bytes");
        assert_eq!(max_property_bytes(100), 36);
        assert_eq!(max_property_bytes(10), 0);
    }

    // -- the session

    fn session(copy: bool, mv: bool) -> (Session, Instant) {
        let t0 = Instant::now();
        (Session::new(copy, mv, t0), t0)
    }

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn xdnd_a_copy_drag_enters_positions_drops_and_ends_with_the_targets_action() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        assert_eq!(
            s.pointer(t0, (100, 50), 0x100, Some(t)),
            vec![
                Out::Enter(t),
                Out::Position {
                    target: t,
                    x: 100,
                    y: 50,
                    action: DropAction::Copy
                }
            ]
        );
        assert!(
            s.status(ms(t0, 5), &accept(t.window, 10), Some(DropAction::Copy))
                .is_empty()
        );
        assert_eq!(s.release(ms(t0, 10)), vec![Out::Drop(t)]);
        assert!(s.is_dropped() && !s.is_carrying());
        assert!(
            s.tick(ms(t0, 20)).is_empty(),
            "a version 5 target is waited for"
        );
        s.served(ms(t0, 15));
        let done = FinishedMsg {
            window: t.window,
            accepted: true,
            action: 10,
        };
        assert_eq!(s.finished(&done), vec![Out::End(Some(DropAction::Copy))]);
        assert!(s.finished(&done).is_empty(), "one end");
        assert!(s.abort().is_empty());
    }

    #[test]
    fn xdnd_a_move_the_target_performs_is_reported_as_move() {
        let (mut s, t0) = session(true, true);
        let t = target(5);
        s.pointer(t0, (1, 1), MASK_SHIFT | 0x100, Some(t));
        s.status(t0, &accept(t.window, 11), Some(DropAction::Move));
        s.release(t0);
        s.served(ms(t0, 15));
        let done = FinishedMsg {
            window: t.window,
            accepted: true,
            action: 11,
        };
        assert_eq!(s.finished(&done), vec![Out::End(Some(DropAction::Move))]);
    }

    #[test]
    fn xdnd_a_target_that_refuses_the_finished_drop_ends_none() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        let refused = FinishedMsg {
            window: t.window,
            accepted: false,
            action: 0,
        };
        assert_eq!(s.finished(&refused), vec![Out::End(None)]);
    }

    #[test]
    fn xdnd_a_cut_transfer_ends_none_even_when_the_target_reports_success() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        s.transfer_cut();
        s.served(ms(t0, 15));
        let done = FinishedMsg {
            window: t.window,
            accepted: true,
            action: 10,
        };
        assert_eq!(s.finished(&done), vec![Out::End(None)]);
    }

    #[test]
    fn xdnd_releasing_over_a_target_that_did_not_accept_leaves_and_ends_none() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        let no = StatusMsg {
            accept: false,
            ..accept(t.window, 0)
        };
        s.status(t0, &no, None);
        assert_eq!(s.release(t0), vec![Out::Leave(t), Out::End(None)]);
    }

    #[test]
    fn xdnd_a_target_answering_with_an_action_the_app_did_not_offer_is_not_a_drop() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        // A target that answers move to a copy-only drag: decoded to None by the caller.
        s.status(t0, &accept(t.window, 11), None);
        assert_eq!(s.release(t0), vec![Out::Leave(t), Out::End(None)]);
    }

    #[test]
    fn xdnd_releasing_over_nothing_ends_none_without_a_message() {
        let (mut s, t0) = session(true, false);
        s.pointer(t0, (1, 1), 0x100, None);
        assert_eq!(s.release(t0), vec![Out::End(None)]);
    }

    #[test]
    fn xdnd_a_release_with_a_position_unanswered_waits_for_the_status() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        assert!(
            s.release(ms(t0, 3)).is_empty(),
            "the position is not answered yet"
        );
        assert!(!s.is_carrying());
        assert!(
            s.pointer(ms(t0, 4), (9, 9), 0x100, Some(t)).is_empty(),
            "no more positions"
        );
        assert_eq!(
            s.status(ms(t0, 6), &accept(t.window, 10), Some(DropAction::Copy)),
            vec![Out::Drop(t)]
        );
    }

    #[test]
    fn xdnd_a_release_whose_status_never_comes_is_cancelled() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.release(ms(t0, 3));
        assert!(s.tick(ms(t0, 100)).is_empty());
        assert_eq!(
            s.tick(ms(t0, 3) + RELEASE_WAIT),
            vec![Out::Leave(t), Out::End(None)]
        );
    }

    #[test]
    fn xdnd_escape_leaves_and_ends_none_but_not_after_the_drop() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        assert_eq!(s.cancel(), vec![Out::Leave(t), Out::End(None)]);
        assert!(s.cancel().is_empty());

        let (mut s, t0) = session(true, false);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        assert!(s.cancel().is_empty(), "the target owns a performed drop");
        assert_eq!(s.abort(), vec![Out::End(None)], "a lost selection ends it");
    }

    #[test]
    fn xdnd_moving_to_another_window_leaves_the_old_and_enters_the_new() {
        let (mut s, t0) = session(true, false);
        let a = target(5);
        let b = Target {
            window: 0x500001,
            dest: 0x500009,
            version: 4,
        };
        s.pointer(t0, (1, 1), 0x100, Some(a));
        s.status(t0, &accept(a.window, 10), Some(DropAction::Copy));
        let out = s.pointer(ms(t0, 10), (500, 1), 0x100, Some(b));
        assert_eq!(out[0], Out::Leave(a));
        assert_eq!(out[1], Out::Enter(b));
        assert!(matches!(out[2], Out::Position { target, .. } if target == b));
        // The old window's late status changes nothing.
        assert!(
            s.status(ms(t0, 11), &accept(a.window, 10), Some(DropAction::Copy))
                .is_empty()
        );
        assert_eq!(s.release(ms(t0, 12)), Vec::new(), "b has not answered yet");
        let out = s.pointer(ms(t0, 20), (600, 1), 0x100, None);
        assert!(out.is_empty(), "a pending release takes no more pointer");
    }

    #[test]
    fn xdnd_leaving_every_window_sends_a_leave_and_a_release_there_cancels() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        assert_eq!(
            s.pointer(ms(t0, 5), (900, 1), 0x100, None),
            vec![Out::Leave(t)]
        );
        assert_eq!(s.release(ms(t0, 6)), vec![Out::End(None)]);
    }

    #[test]
    fn xdnd_positions_wait_for_a_status_and_skip_a_quiet_rectangle() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        let first = s.pointer(t0, (10, 10), 0x100, Some(t));
        assert_eq!(first.len(), 2);
        assert!(
            s.pointer(ms(t0, 8), (11, 10), 0x100, Some(t)).is_empty(),
            "the first position is not answered"
        );
        let quiet = StatusMsg {
            rect: Rect {
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
            ..accept(t.window, 10)
        };
        s.status(ms(t0, 9), &quiet, Some(DropAction::Copy));
        assert!(
            s.pointer(ms(t0, 10), (50, 50), 0x100, Some(t)).is_empty(),
            "inside the rectangle: nothing needed"
        );
        let out = s.pointer(ms(t0, 11), (150, 50), 0x100, Some(t));
        assert!(matches!(out.as_slice(), [Out::Position { x: 150, .. }]));
        // A target that wants positions inside its rectangle gets them.
        s.status(
            ms(t0, 12),
            &StatusMsg {
                want_in_rect: true,
                ..quiet
            },
            Some(DropAction::Copy),
        );
        assert_eq!(
            s.pointer(ms(t0, 13), (60, 60), 0x100, Some(t)).len(),
            1,
            "wanted inside the rectangle: sent"
        );
    }

    #[test]
    fn xdnd_a_changed_action_is_sent_even_while_the_pointer_rests() {
        let (mut s, t0) = session(true, true);
        let t = target(5);
        s.pointer(t0, (10, 10), 0x100, Some(t));
        let rect = StatusMsg {
            rect: Rect {
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
            ..accept(t.window, 10)
        };
        s.status(ms(t0, 1), &rect, Some(DropAction::Copy));
        assert!(s.pointer(ms(t0, 2), (10, 10), 0x100, Some(t)).is_empty());
        let out = s.pointer(ms(t0, 3), (10, 10), 0x100 | MASK_SHIFT, Some(t));
        assert!(matches!(
            out.as_slice(),
            [Out::Position {
                action: DropAction::Move,
                ..
            }]
        ));
    }

    #[test]
    fn xdnd_an_unanswered_position_is_given_up_on_after_a_second() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (10, 10), 0x100, Some(t));
        assert!(s.pointer(ms(t0, 900), (11, 10), 0x100, Some(t)).is_empty());
        assert_eq!(s.pointer(ms(t0, 1000), (12, 10), 0x100, Some(t)).len(), 1);
    }

    #[test]
    fn xdnd_an_old_target_ends_when_it_has_been_quiet_long_enough() {
        let (mut s, t0) = session(true, false);
        let t = target(4);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        assert!(
            s.tick(ms(t0, 5000)).is_empty(),
            "it may still ask for the bytes"
        );
        s.served(ms(t0, 5000));
        assert!(s.tick(ms(t0, 6000)).is_empty());
        assert_eq!(
            s.tick(ms(t0, 5000) + IDLE_AFTER_READ),
            vec![Out::End(Some(DropAction::Copy))]
        );
    }

    #[test]
    fn xdnd_an_old_target_that_never_asks_ends_after_the_first_wait() {
        let (mut s, t0) = session(true, false);
        let t = target(3);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        assert!(
            s.tick(t0 + FIRST_READ_WAIT - Duration::from_millis(1))
                .is_empty()
        );
        assert_eq!(
            s.tick(t0 + FIRST_READ_WAIT),
            vec![Out::End(Some(DropAction::Copy))]
        );
    }

    #[test]
    fn xdnd_a_cut_transfer_to_an_old_target_ends_none() {
        let (mut s, t0) = session(true, false);
        let t = target(4);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        s.transfer_cut();
        assert_eq!(s.tick(t0 + FIRST_READ_WAIT), vec![Out::End(None)]);
    }

    #[test]
    fn xdnd_a_target_that_never_finishes_is_given_up_on() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        s.release(t0);
        assert!(s.tick(t0 + Duration::from_secs(30)).is_empty());
        assert_eq!(
            s.tick(t0 + crate::dnd_source::FINISH_LIMIT),
            vec![Out::End(None)]
        );
    }

    #[test]
    fn xdnd_a_status_or_finished_of_another_window_is_ignored() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        assert!(
            s.status(t0, &accept(0xdead, 10), Some(DropAction::Copy))
                .is_empty()
        );
        assert_eq!(
            s.release(t0),
            Vec::new(),
            "still waiting: the stray status answered nothing"
        );
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        assert!(!s.is_carrying());
        let stray = FinishedMsg {
            window: 0xdead,
            accepted: true,
            action: 10,
        };
        assert!(s.finished(&stray).is_empty());
    }

    #[test]
    fn xdnd_bytes_are_not_served_until_the_drop_was_sent() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        let p = payload();
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        assert!(!s.may_serve(&p, "text/uri-list"), "hovering");
        s.release(t0);
        assert!(s.may_serve(&p, "text/uri-list"));
        assert!(!s.may_serve(&p, "image/png"), "not offered");
        s.abort();
        assert!(!s.may_serve(&p, "text/uri-list"), "never after the end");
    }

    #[test]
    fn xdnd_a_drag_carried_for_ten_minutes_is_ended() {
        let (mut s, t0) = session(true, false);
        s.pointer(t0, (1, 1), 0x100, None);
        assert!(s.tick(t0 + Duration::from_secs(60)).is_empty());
        assert_eq!(
            s.tick(t0 + crate::dnd_source::DRAG_LIMIT),
            vec![Out::End(None)]
        );
    }

    #[test]
    fn xdnd_the_atom_names_and_ids_line_up() {
        let ids: [u32; 13] = std::array::from_fn(|i| i as u32 + 100);
        let atoms = Atoms::from_ids(ids);
        assert_eq!(Atoms::NAMES[0], "XdndAware");
        assert_eq!(atoms.aware, 100);
        assert_eq!(Atoms::NAMES[7], "XdndSelection");
        assert_eq!(atoms.selection, 107);
        assert_eq!(Atoms::NAMES[12], "TARGETS");
        assert_eq!(atoms.targets, 112);
        assert_eq!(Atoms::NAMES[11], "XdndProxy");
        assert_eq!(atoms.proxy, 111);
    }

    // -- forged and stale messages, and the sanity filters

    fn dropped_session(version: u32, accepted: DropAction) -> (Session, Instant, Target) {
        let (mut s, t0) = session(true, true);
        let t = target(version);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        let atom = if accepted == DropAction::Move { 11 } else { 10 };
        s.status(t0, &accept(t.window, atom), Some(accepted));
        assert_eq!(s.release(t0), vec![Out::Drop(t)]);
        (s, t0, t)
    }

    #[test]
    fn xdnd_a_finished_before_any_read_is_ignored() {
        let (mut s, _t0, t) = dropped_session(5, DropAction::Move);
        let forged = FinishedMsg {
            window: t.window,
            accepted: true,
            action: 11,
        };
        assert!(s.finished(&forged).is_empty(), "nobody has read anything");
        assert!(s.is_dropped());
    }

    #[test]
    fn xdnd_a_finished_that_refuses_ends_none_even_before_a_read() {
        let (mut s, _t0, t) = dropped_session(5, DropAction::Copy);
        let refused = FinishedMsg {
            window: t.window,
            accepted: false,
            action: 0,
        };
        assert_eq!(s.finished(&refused), vec![Out::End(None)]);
    }

    #[test]
    fn xdnd_the_finished_action_cannot_turn_a_copy_into_a_move() {
        let (mut s, t0, t) = dropped_session(5, DropAction::Copy);
        s.served(ms(t0, 5));
        let says_move = FinishedMsg {
            window: t.window,
            accepted: true,
            action: 11,
        };
        assert_eq!(
            s.finished(&says_move),
            vec![Out::End(Some(DropAction::Copy))],
            "the action of the last status counts"
        );
    }

    #[test]
    fn xdnd_a_status_without_a_position_waiting_is_ignored() {
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        s.status(t0, &accept(t.window, 10), Some(DropAction::Copy));
        // The position was answered; a second status (forged or late) answers nothing.
        let no = StatusMsg {
            accept: false,
            ..accept(t.window, 0)
        };
        assert!(s.status(ms(t0, 1), &no, None).is_empty());
        assert_eq!(
            s.release(ms(t0, 2)),
            vec![Out::Drop(t)],
            "the real answer stands"
        );
        // And a status for a window that was never entered.
        let (mut s, t0) = session(true, false);
        assert!(
            s.status(t0, &accept(5, 10), Some(DropAction::Copy))
                .is_empty()
        );
    }

    #[test]
    fn xdnd_a_version_5_target_that_read_but_never_finishes_ends_none_soon() {
        let (mut s, t0, _t) = dropped_session(5, DropAction::Move);
        s.served(ms(t0, 100));
        assert!(
            s.tick(ms(t0, 100) + FINISH_AFTER_READ - Duration::from_millis(1))
                .is_empty()
        );
        assert_eq!(
            s.tick(ms(t0, 100) + FINISH_AFTER_READ),
            vec![Out::End(None)]
        );
    }

    #[test]
    fn xdnd_each_type_is_served_at_most_twice_and_never_after_the_end() {
        let (mut s, _t0, _t) = dropped_session(5, DropAction::Copy);
        let p = payload();
        assert!(s.take_read(&p, "text/uri-list"));
        assert!(s.take_read(&p, "text/uri-list"));
        assert!(!s.take_read(&p, "text/uri-list"), "a third read");
        assert!(
            s.take_read(&p, "text/plain;charset=utf-8"),
            "another type has its own count"
        );
        s.abort();
        assert!(!s.take_read(&p, "text/plain;charset=utf-8"));
        let (mut s, t0) = session(true, false);
        let t = target(5);
        s.pointer(t0, (1, 1), 0x100, Some(t));
        assert!(!s.take_read(&p, "text/uri-list"), "before the drop");
    }

    #[test]
    fn xdnd_a_request_event_sent_by_a_client_is_recognized() {
        assert!(sent_by_client(30 | 0x80));
        assert!(!sent_by_client(30));
    }

    #[test]
    fn xdnd_a_request_time_is_current_time_or_the_drops() {
        assert!(time_ok(0, 0));
        assert!(time_ok(0, 777));
        assert!(time_ok(777, 777));
        assert!(!time_ok(778, 777));
        assert!(!time_ok(5, 0), "any other time is refused");
    }

    #[test]
    fn xdnd_a_reply_never_goes_to_a_core_or_window_manager_property() {
        assert!(property_allowed(300, "TRE_XDND_DATA", false, false));
        assert!(property_allowed(300, "text/uri-list", true, true));
        assert!(
            !property_allowed(39, "WM_NAME", false, false),
            "predefined atom"
        );
        assert!(!property_allowed(68, "WM_TRANSIENT_FOR", false, false));
        assert!(!property_allowed(300, "WM_STATE", false, false));
        assert!(!property_allowed(300, "_NET_WM_NAME", false, false));
        assert!(!property_allowed(300, "XdndAware", false, false));
        assert!(!property_allowed(300, "XdndProxy", false, false));
        assert!(!property_allowed(300, "_MOTIF_WM_HINTS", false, false));
        assert!(
            !property_allowed(300, "text/uri-list", true, false),
            "no property named: only the drop's own target window may get the target atom"
        );
    }
}
