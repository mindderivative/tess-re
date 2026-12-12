//! New: the rules of a drag *out* of a window (`Window.start_drag`), apart from any compositor:
//! what an app may offer, the icon, which button press may start a drag, and the state machine of
//! one drag source (started, action chosen, dropped, finished or cancelled, and the single
//! `drag_end` that comes out). The Wayland side that applies them is in `dnd_wayland`; this
//! module has no Wayland object in it, so every rule here is unit-tested without a compositor.
//! The X11 side (XDND: `xdnd` and `xdnd_x11`) reuses `DragSpec`, `Ticket` and `SourceMachine`.
//!
//! **Privacy.** A drag's payload goes through the clipboard's [`Payload`], so a drag offers only
//! what a clipboard write may offer: the same allowlist ([`crate::clipboard::allowed_write_mime`]),
//! the same caps (64 MiB in all, 8 formats, names of at most 255 bytes) and the same `Debug`
//! (MIME types and sizes, never bytes). Nothing here logs or formats payload bytes or puts them in
//! an error. The offered *types* are announced to every window the pointer passes over (the
//! protocol makes that unavoidable). The *bytes* are served only after the drop was performed: a
//! `send` before it (a target that reads while hovering) gets a closed pipe and nothing, and
//! never after the drag ended ([`SourceMachine::may_serve`]). Any `send` refused, and any
//! transfer a writer gives up for its own reasons (a stalled reader, the time budget), marks the
//! drag cut ([`SourceMachine::transfer_cut`]), which then ends as `none`, never `move` or `copy`:
//! `drag_end("move")` is not a delivery guarantee beyond that (a target can still close its end
//! early and report success). To let apps drag more
//! types, extend the allowlist in `clipboard.rs` (it is one list for both); a drag has no use for
//! the password-manager hint, so that one is refused here.
//!
//! **Who may start one.** Only a pointer button that is *still held*, pressed on the window the
//! app calls `start_drag` on, within [`PRESS_MAX_AGE`] ([`ButtonLog::usable`]); `start_drag` is
//! refused otherwise, and `engine-py` only calls it from inside a `pointer_down` / `pointer_move`
//! handler. The press's serial is what the compositor checks. One press starts at most one drag
//! ([`ButtonLog::consume`]).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use engine_core::DropAction;

use crate::clipboard::{PASSWORD_HINT_MIME, Payload, WriteRefusal};

/// The largest drag icon, per side, in pixels.
pub const MAX_ICON_SIDE: u32 = 256;
/// The largest hotspot offset, per axis, in pixels (either sign).
pub const MAX_HOTSPOT: i32 = 4096;
/// How old a button press may be and still start a drag.
pub(crate) const PRESS_MAX_AGE: Duration = Duration::from_secs(5);
/// How long `start_drag` waits for the Wayland thread to start (or refuse) the drag.
pub(crate) const START_WAIT: Duration = Duration::from_secs(1);
/// How much longer it waits once the thread has taken the request (a compositor roundtrip).
pub(crate) const START_GRACE: Duration = Duration::from_secs(2);
/// A drag whose drop was performed but that the target never finished or cancelled is ended
/// (as cancelled) after this long, so one stuck target cannot block every later drag.
pub(crate) const FINISH_LIMIT: Duration = Duration::from_secs(60);
/// A drag still being carried after this long is ended as cancelled (a grab the compositor never
/// took, or a lost event, must not disable drags for the life of the process).
pub(crate) const DRAG_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Why a drag could not be built from the app's arguments. Carries no payload bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragSpecError {
    Payload(WriteRefusal),
    /// The password-manager hint has no meaning on a drag.
    PasswordHint,
    NoActions,
    /// Wayland has no `link` action.
    LinkAction,
    /// An image that is empty, over [`MAX_ICON_SIDE`] a side, or whose byte length is not
    /// exactly `4 * width * height`.
    Icon,
    /// A hotspot further than [`MAX_HOTSPOT`] from the origin.
    Hotspot,
}

impl std::fmt::Display for DragSpecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Payload(WriteRefusal::NoItems) => {
                write!(f, "the payload must hold at least one MIME type")
            }
            Self::Payload(WriteRefusal::TooManyItems) => write!(
                f,
                "at most {} MIME types may be offered",
                crate::clipboard::MAX_WRITE_ITEMS
            ),
            Self::Payload(WriteRefusal::MimeNotAllowed) => write!(
                f,
                "a MIME type outside the allowed list (the clipboard's: image/png, text/plain;charset=utf-8, text/plain, text/uri-list)"
            ),
            Self::Payload(WriteRefusal::DuplicateMime) => {
                write!(f, "the same MIME type twice in the payload")
            }
            Self::Payload(WriteRefusal::TooLarge) => write!(
                f,
                "the payload is over {} bytes in all",
                crate::clipboard::MAX_BYTES
            ),
            Self::Payload(WriteRefusal::BadHint) | Self::PasswordHint => {
                write!(f, "that MIME type cannot be dragged")
            }
            Self::NoActions => write!(f, "`actions` must list at least one of \"copy\", \"move\""),
            Self::LinkAction => write!(
                f,
                "`actions` may only hold \"copy\" and \"move\": Wayland has no \"link\" action"
            ),
            Self::Icon => write!(
                f,
                "`image` must be (width, height, rgba bytes) with each side from 1 to {MAX_ICON_SIDE} and exactly 4 * width * height bytes"
            ),
            Self::Hotspot => write!(
                f,
                "`hotspot` must be two integers within {MAX_HOTSPOT} of the origin"
            ),
        }
    }
}

impl std::error::Error for DragSpecError {}

/// A drag icon: straight-alpha RGBA8, `4 * width * height` bytes. The size is checked.
#[derive(Clone, PartialEq, Eq)]
pub struct DragIcon {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// Sizes only: the pixels are the app's.
impl std::fmt::Debug for DragIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DragIcon({}x{})", self.width, self.height)
    }
}

/// Whether `width` by `height` pixels and `len` bytes are a drag icon: each side 1 to
/// [`MAX_ICON_SIDE`], exactly 4 bytes a pixel. A caller with the bytes still borrowed checks
/// this before copying them.
pub fn icon_shape_ok(width: u32, height: u32, len: usize) -> bool {
    let side_ok = |side: u32| (1..=MAX_ICON_SIDE).contains(&side);
    side_ok(width) && side_ok(height) && len == 4 * width as usize * height as usize
}

impl DragIcon {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, DragSpecError> {
        if !icon_shape_ok(width, height, rgba.len()) {
            return Err(DragSpecError::Icon);
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// The pixels as `wl_shm` `ARGB8888` wants them: premultiplied alpha, each pixel's bytes in
    /// memory order blue, green, red, alpha (a little-endian 32-bit `0xAARRGGBB`).
    pub(crate) fn argb8888(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgba.len());
        let (pixels, _) = self.rgba.as_chunks::<4>();
        for px in pixels {
            let alpha = u32::from(px[3]);
            let premultiply = |c: u8| ((u32::from(c) * alpha + 127) / 255) as u8;
            out.extend_from_slice(&[
                premultiply(px[2]),
                premultiply(px[1]),
                premultiply(px[0]),
                px[3],
            ]);
        }
        out
    }
}

/// What the app asks for: checked, ready for the platform. See [`start_drag`].
#[derive(Debug)]
pub struct DragSpec {
    pub(crate) payload: Payload,
    pub(crate) copy: bool,
    pub(crate) mv: bool,
    pub(crate) icon: Option<DragIcon>,
    pub(crate) hotspot: (i32, i32),
}

impl DragSpec {
    /// Checks the app's arguments (nothing is sent anywhere). `items` is `(MIME type, bytes)`;
    /// `actions` holds `Copy` and/or `Move`; `image` is `(width, height, rgba)`; `hotspot` is the
    /// pixel of the image that sits under the pointer (ignored without an image).
    pub fn new(
        items: Vec<(String, Vec<u8>)>,
        actions: &[DropAction],
        image: Option<(u32, u32, Vec<u8>)>,
        hotspot: (i32, i32),
    ) -> Result<Self, DragSpecError> {
        let (mut copy, mut mv) = (false, false);
        for action in actions {
            match action {
                DropAction::Copy => copy = true,
                DropAction::Move => mv = true,
                DropAction::Link => return Err(DragSpecError::LinkAction),
            }
        }
        if !copy && !mv {
            return Err(DragSpecError::NoActions);
        }
        if items
            .iter()
            .any(|(mime, _)| mime.eq_ignore_ascii_case(PASSWORD_HINT_MIME))
        {
            return Err(DragSpecError::PasswordHint);
        }
        let payload = Payload::new(items).map_err(DragSpecError::Payload)?;
        let icon = image
            .map(|(width, height, rgba)| DragIcon::new(width, height, rgba))
            .transpose()?;
        let in_range = |v: i32| (-MAX_HOTSPOT..=MAX_HOTSPOT).contains(&v);
        if !in_range(hotspot.0) || !in_range(hotspot.1) {
            return Err(DragSpecError::Hotspot);
        }
        Ok(Self {
            payload,
            copy,
            mv,
            icon,
            hotspot,
        })
    }

    /// Gives the spec its icon after the fact (an icon rendered once the drag is known to be
    /// allowed). The same size check as `new`; `hotspot` replaces the one `new` took.
    pub fn set_icon(
        &mut self,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        hotspot: (i32, i32),
    ) -> Result<(), DragSpecError> {
        self.icon = Some(DragIcon::new(width, height, rgba)?);
        self.hotspot = hotspot;
        Ok(())
    }
}

/// Starts a drag out of `window` with what `spec` holds; `true` once the compositor (Wayland) or
/// the X server (XDND, `xdnd_x11`) has taken it. `false` (nothing started) when: this is neither
/// a Wayland nor an X11 window, the platform has no drag source (no `wl_data_device_manager` of
/// version 3, no host running, no second X connection), a drag is already live, no button is
/// held that was pressed on this window (within the last few seconds on Wayland; held with the
/// pointer inside the window on X11), or, on X11, a payload type is too big for one property
/// write. On X11 the icon and hotspot are ignored. The
/// `drag_end` that follows a `true` reaches the app as `InputEvent::DragEnded`.
///
/// Call it from the event loop thread, from inside the handler of the press (or of a move while
/// the button is held); it waits at most a few seconds for the platform thread.
pub fn start_drag(window: &winit::window::Window, spec: DragSpec) -> bool {
    #[cfg(target_os = "linux")]
    {
        // The window's own session decides: an X11 window or (else) a Wayland surface.
        if crate::xdnd_x11::window_xid(window).is_some() {
            crate::xdnd_x11::start_drag(window, spec)
        } else {
            crate::dnd_wayland::start_drag(window, spec)
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, spec);
        false
    }
}

// ---- which press may start a drag ------------------------------------------------------------

/// The latest button press of one pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Press {
    pub serial: u32,
    pub button: u32,
    /// The key of the surface the pointer was over (`dnd_wayland::surface_key`); `None` when the
    /// pointer's focus was not known (its `enter` came before this pointer object existed).
    pub surface: Option<usize>,
    pub at: Instant,
}

/// The buttons of one pointer that are down, and its latest press.
#[derive(Debug, Default)]
pub(crate) struct ButtonLog {
    held: Vec<u32>,
    last: Option<Press>,
}

/// More buttons than a pointer has; a hostile compositor cannot grow the list.
const MAX_HELD: usize = 16;

impl ButtonLog {
    pub(crate) fn press(&mut self, button: u32, serial: u32, surface: Option<usize>, at: Instant) {
        if !self.held.contains(&button) && self.held.len() < MAX_HELD {
            self.held.push(button);
        }
        self.last = Some(Press {
            serial,
            button,
            surface,
            at,
        });
    }

    pub(crate) fn release(&mut self, button: u32) {
        self.held.retain(|b| *b != button);
    }

    /// The pointer left or entered a surface: a button seen down may have gone up unseen (a drag
    /// of another client, say), so none is held.
    pub(crate) fn forget_held(&mut self) {
        self.held.clear();
    }

    /// The press `surface` may start a drag with, if any: its latest press is of a button still
    /// held, was on `surface`, and is at most [`PRESS_MAX_AGE`] old at `now`.
    pub(crate) fn usable(&self, surface: usize, now: Instant) -> Option<Press> {
        let press = self.last?;
        (self.held.contains(&press.button)
            && press.surface == Some(surface)
            && now.saturating_duration_since(press.at) <= PRESS_MAX_AGE)
            .then_some(press)
    }

    /// A drag took the press: no second drag from it, and its release goes to the drag.
    pub(crate) fn consume(&mut self) {
        self.held.clear();
        self.last = None;
    }
}

// ---- one drag source ---------------------------------------------------------------------------

/// Where a drag source is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Started; the pointer is carrying it.
    Dragging,
    /// The drop was performed; the target is reading.
    Dropped,
    /// Over: finished or cancelled. Nothing is served any more.
    Ended,
}

/// The `drag_end` of a drag: what the target did, `None` for none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ended(pub Option<DropAction>);

/// The state machine of one drag source. It is pure: the Wayland handlers call these methods
/// and act on what they return.
///
/// **Is the grab real?** A `start_drag` the compositor ignores (a stale serial: the button was
/// released while the handler ran) is not always answered with `cancelled`, so the machine looks
/// for evidence on the thread's own `wl_pointer`. A real drag takes the pointer from the origin
/// client (it hears `leave`, and no more motion or release); so, until something shows the grab
/// is real ([`grab_confirmed`](Self::grab_confirmed): a `leave`, a `target` or an `action`), a
/// release of the starting button, or a motion once [armed](Self::arm) (everything the
/// compositor sent before it handled the request has been heard), means no drag is running.
/// Whatever the evidence, a drag still `Dragging` after [`DRAG_LIMIT`] is ended.
#[derive(Debug)]
pub(crate) struct SourceMachine {
    phase: Phase,
    /// The action the compositor last said the target would perform.
    action: Option<DropAction>,
    started_at: Instant,
    dropped_at: Option<Instant>,
    confirmed: bool,
    armed: bool,
    /// A transfer was cut short or refused: nothing the compositor says can make this drag a
    /// delivery.
    cut: bool,
}

impl SourceMachine {
    pub(crate) fn new() -> Self {
        Self::new_at(Instant::now())
    }

    pub(crate) fn new_at(now: Instant) -> Self {
        Self {
            phase: Phase::Dragging,
            action: None,
            started_at: now,
            dropped_at: None,
            confirmed: false,
            armed: false,
            cut: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    /// Whether a `send` for `mime` may be answered: only after the drop was performed (a target
    /// that asks for the bytes while the pointer is still over it gets nothing; the pipe is
    /// closed), never after the drag ended, and only for a type the payload holds.
    pub(crate) fn may_serve(&self, payload: &Payload, mime: &str) -> bool {
        self.phase == Phase::Dropped && payload.get(mime).is_some()
    }

    /// A `send` was refused or a writer gave up for a reason of its own (not the drag's end): the
    /// target may have an empty or short payload, so the drag cannot end as a delivery.
    pub(crate) fn transfer_cut(&mut self) {
        self.cut = true;
    }

    /// The compositor chose `action` (`None`: the target takes nothing, or nothing is under the
    /// pointer).
    pub(crate) fn action_chosen(&mut self, action: Option<DropAction>) {
        if self.phase != Phase::Ended {
            self.action = action;
        }
    }

    pub(crate) fn dropped(&mut self, now: Instant) {
        if self.phase == Phase::Dragging {
            self.phase = Phase::Dropped;
            self.dropped_at = Some(now);
        }
    }

    /// Something only a running drag causes was heard: the grab is real.
    pub(crate) fn grab_confirmed(&mut self) {
        self.confirmed = true;
    }

    /// Everything the compositor sent before it handled `start_drag` has been heard; a pointer
    /// motion from here on is evidence against the grab.
    pub(crate) fn arm(&mut self) {
        self.armed = true;
    }

    /// The pointer released the button the drag started with. If nothing has shown the grab is
    /// real, the drag was never taken: it ends as cancelled.
    pub(crate) fn release_of_starting_button(&mut self) -> Option<Ended> {
        (self.phase == Phase::Dragging && !self.confirmed)
            .then(|| self.end(None))
            .flatten()
    }

    /// The origin client's pointer moved. After [`arm`](Self::arm), with no sign the grab is
    /// real, the drag was never taken: it ends as cancelled.
    pub(crate) fn motion_seen(&mut self) -> Option<Ended> {
        (self.phase == Phase::Dragging && self.armed && !self.confirmed)
            .then(|| self.end(None))
            .flatten()
    }

    /// The target finished reading: the drag ends with the action in force, unless a transfer
    /// was cut short or refused (then `None`: a `move` must never make the app delete what the
    /// target may not have). `None` when it already ended (sway sends `cancelled` after
    /// `dnd_finished`; the second is ignored).
    pub(crate) fn finished(&mut self) -> Option<Ended> {
        let action = if self.cut { None } else { self.action };
        self.end(action)
    }

    /// Cancelled (refused, dropped nowhere, Escape, a target that never finished): ends with no
    /// action, whatever the compositor had chosen.
    pub(crate) fn cancelled(&mut self) -> Option<Ended> {
        self.end(None)
    }

    fn end(&mut self, action: Option<DropAction>) -> Option<Ended> {
        if self.phase == Phase::Ended {
            return None;
        }
        self.phase = Phase::Ended;
        Some(Ended(action))
    }

    /// A dropped drag that outlived [`FINISH_LIMIT`], or one still being carried after
    /// [`DRAG_LIMIT`], is over.
    pub(crate) fn overdue(&self, now: Instant) -> bool {
        match self.phase {
            Phase::Dragging => now.saturating_duration_since(self.started_at) >= DRAG_LIMIT,
            Phase::Dropped => self
                .dropped_at
                .is_some_and(|at| now.saturating_duration_since(at) >= FINISH_LIMIT),
            Phase::Ended => false,
        }
    }
}

// ---- the caller's wait for the platform thread ------------------------------------------------

enum TicketState {
    Waiting,
    /// The thread took the request and is working on it.
    Running,
    Done(bool),
    /// The caller gave up.
    Abandoned,
}

/// What `start_drag` waits on: the platform thread answers whether the drag started. A request
/// the caller gave up on before the thread took it is never run.
pub(crate) struct Ticket {
    state: Mutex<TicketState>,
    changed: Condvar,
}

impl Ticket {
    pub(crate) fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            state: Mutex::new(TicketState::Waiting),
            changed: Condvar::new(),
        })
    }

    /// The thread: `false` if the caller already gave up (do nothing).
    pub(crate) fn claim(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match *state {
            TicketState::Waiting => {
                *state = TicketState::Running;
                true
            }
            _ => false,
        }
    }

    /// The thread's answer. `false` when the caller has given up meanwhile: a started drag must
    /// then be ended by the thread, as the caller was told it did not start.
    pub(crate) fn finish(&self, started: bool) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*state, TicketState::Abandoned) {
            return false;
        }
        *state = TicketState::Done(started);
        self.changed.notify_all();
        true
    }

    /// The caller: the thread's answer, `false` if it takes longer than `first` (when it has not
    /// even taken the request) or `first + grace` (when it has).
    pub(crate) fn wait(&self, first: Duration, grace: Duration) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = Instant::now() + first;
        loop {
            match *state {
                TicketState::Done(started) => return started,
                TicketState::Abandoned => return false,
                TicketState::Waiting | TicketState::Running => {}
            }
            let now = Instant::now();
            let limit = if matches!(*state, TicketState::Running) {
                deadline + grace
            } else {
                deadline
            };
            let Some(left) = limit.checked_duration_since(now).filter(|d| !d.is_zero()) else {
                *state = TicketState::Abandoned;
                return false;
            };
            state = self
                .changed
                .wait_timeout(state, left.min(Duration::from_millis(50)))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(list: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        list.iter()
            .map(|(m, d)| ((*m).to_string(), d.as_bytes().to_vec()))
            .collect()
    }

    fn spec(list: &[(&str, &str)]) -> Result<DragSpec, DragSpecError> {
        DragSpec::new(items(list), &[DropAction::Copy], None, (0, 0))
    }

    #[test]
    fn a_payload_follows_the_clipboards_rules() {
        assert!(spec(&[("text/plain;charset=utf-8", "hi")]).is_ok());
        assert!(spec(&[("TEXT/URI-LIST", "file:///a\r\n")]).is_ok());
        assert_eq!(
            spec(&[]).unwrap_err(),
            DragSpecError::Payload(WriteRefusal::NoItems)
        );
        assert_eq!(
            spec(&[("application/x-evil", "x")]).unwrap_err(),
            DragSpecError::Payload(WriteRefusal::MimeNotAllowed)
        );
        assert_eq!(
            spec(&[("text/plain", "a"), ("TEXT/PLAIN", "b")]).unwrap_err(),
            DragSpecError::Payload(WriteRefusal::DuplicateMime)
        );
        let nine: Vec<(String, Vec<u8>)> = (0..9).map(|i| (format!("x/{i}"), vec![])).collect();
        assert_eq!(
            DragSpec::new(nine, &[DropAction::Copy], None, (0, 0)).unwrap_err(),
            DragSpecError::Payload(WriteRefusal::TooManyItems)
        );
        let big = vec![(
            "image/png".to_string(),
            vec![0u8; crate::clipboard::MAX_BYTES + 1],
        )];
        assert_eq!(
            DragSpec::new(big, &[DropAction::Copy], None, (0, 0)).unwrap_err(),
            DragSpecError::Payload(WriteRefusal::TooLarge)
        );
    }

    #[test]
    fn the_password_hint_is_not_draggable() {
        assert_eq!(
            spec(&[(PASSWORD_HINT_MIME, "secret")]).unwrap_err(),
            DragSpecError::PasswordHint
        );
    }

    #[test]
    fn actions_are_copy_and_or_move() {
        let one = |a: &[DropAction]| DragSpec::new(items(&[("text/plain", "a")]), a, None, (0, 0));
        let both = one(&[DropAction::Copy, DropAction::Move]).unwrap();
        assert!(both.copy && both.mv);
        let only_move = one(&[DropAction::Move]).unwrap();
        assert!(!only_move.copy && only_move.mv);
        assert_eq!(one(&[]).unwrap_err(), DragSpecError::NoActions);
        assert_eq!(
            one(&[DropAction::Copy, DropAction::Link]).unwrap_err(),
            DragSpecError::LinkAction
        );
    }

    #[test]
    fn an_icon_has_exactly_four_bytes_a_pixel_within_the_cap() {
        let ok = |w: u32, h: u32, len: usize| DragIcon::new(w, h, vec![0; len]).is_ok();
        assert!(ok(1, 1, 4));
        assert!(ok(256, 256, 4 * 256 * 256));
        assert!(!ok(0, 4, 0));
        assert!(!ok(4, 0, 0));
        assert!(!ok(257, 1, 4 * 257));
        assert!(!ok(1, 257, 4 * 257));
        assert!(!ok(2, 2, 15));
        assert!(!ok(2, 2, 17));
        assert_eq!(
            DragSpec::new(
                items(&[("text/plain", "a")]),
                &[DropAction::Copy],
                Some((2, 2, vec![0; 3])),
                (0, 0)
            )
            .unwrap_err(),
            DragSpecError::Icon
        );
        assert_eq!(
            DragSpec::new(
                items(&[("text/plain", "a")]),
                &[DropAction::Copy],
                None,
                (MAX_HOTSPOT + 1, 0)
            )
            .unwrap_err(),
            DragSpecError::Hotspot
        );
    }

    #[test]
    fn icon_pixels_are_premultiplied_bgra() {
        let icon = DragIcon::new(
            2,
            1,
            vec![
                255, 0, 0, 255, // opaque red
                200, 100, 50, 128, // half-transparent
            ],
        )
        .unwrap();
        let argb = icon.argb8888();
        assert_eq!(&argb[0..4], &[0, 0, 255, 255], "opaque red as B,G,R,A");
        // 50 * 128 / 255 = 25.1, 100 * 128 / 255 = 50.2, 200 * 128 / 255 = 100.4
        assert_eq!(&argb[4..8], &[25, 50, 100, 128]);
        let clear = DragIcon::new(1, 1, vec![255, 255, 255, 0]).unwrap();
        assert_eq!(clear.argb8888(), vec![0, 0, 0, 0]);
    }

    #[test]
    fn debug_never_prints_bytes() {
        let spec = spec(&[("text/plain", "TOP-SECRET")]).unwrap();
        assert!(!format!("{spec:?}").contains("TOP-SECRET"));
    }

    // -- which press may start a drag

    #[test]
    fn only_a_held_recent_press_on_the_window_starts_a_drag() {
        let t0 = Instant::now();
        let mut log = ButtonLog::default();
        assert!(log.usable(7, t0).is_none(), "no press at all");
        log.press(272, 41, Some(7), t0);
        assert_eq!(log.usable(7, t0).map(|p| p.serial), Some(41));
        assert!(log.usable(8, t0).is_none(), "another window's surface");
        assert!(
            log.usable(7, t0 + PRESS_MAX_AGE + Duration::from_millis(1))
                .is_none(),
            "too old"
        );
        assert!(log.usable(7, t0 + PRESS_MAX_AGE).is_some());
        log.release(272);
        assert!(log.usable(7, t0).is_none(), "the button is up");
    }

    #[test]
    fn a_press_with_an_unknown_surface_never_starts_a_drag() {
        let t0 = Instant::now();
        let mut log = ButtonLog::default();
        log.press(272, 1, None, t0);
        assert!(log.usable(7, t0).is_none());
    }

    #[test]
    fn the_latest_press_counts_and_a_second_button_keeps_the_first_held() {
        let t0 = Instant::now();
        let mut log = ButtonLog::default();
        log.press(272, 1, Some(7), t0);
        log.press(273, 2, Some(7), t0);
        assert_eq!(log.usable(7, t0).map(|p| p.serial), Some(2));
        log.release(272);
        assert_eq!(log.usable(7, t0).map(|p| p.serial), Some(2), "273 is held");
        log.release(273);
        assert!(log.usable(7, t0).is_none());
    }

    #[test]
    fn leaving_forgets_held_buttons_and_a_drag_consumes_the_press() {
        let t0 = Instant::now();
        let mut log = ButtonLog::default();
        log.press(272, 1, Some(7), t0);
        log.forget_held();
        assert!(log.usable(7, t0).is_none());
        log.press(272, 2, Some(7), t0);
        log.consume();
        assert!(log.usable(7, t0).is_none(), "one drag per press");
    }

    #[test]
    fn the_held_list_is_bounded() {
        let t0 = Instant::now();
        let mut log = ButtonLog::default();
        for button in 0..1000 {
            log.press(button, button, Some(1), t0);
        }
        assert!(log.held.len() <= MAX_HELD);
    }

    // -- the state machine

    #[test]
    fn a_copy_drop_ends_with_copy() {
        let t0 = Instant::now();
        let mut m = SourceMachine::new();
        assert_eq!(m.phase(), Phase::Dragging);
        m.action_chosen(Some(DropAction::Copy));
        m.dropped(t0);
        assert_eq!(m.phase(), Phase::Dropped);
        assert_eq!(m.finished(), Some(Ended(Some(DropAction::Copy))));
        assert_eq!(m.phase(), Phase::Ended);
    }

    #[test]
    fn the_last_chosen_action_wins_and_a_move_is_reported_as_a_move() {
        let t0 = Instant::now();
        let mut m = SourceMachine::new();
        m.action_chosen(Some(DropAction::Copy));
        m.action_chosen(Some(DropAction::Move));
        m.dropped(t0);
        assert_eq!(m.finished(), Some(Ended(Some(DropAction::Move))));
    }

    #[test]
    fn finishing_with_no_action_is_none() {
        let mut m = SourceMachine::new();
        m.action_chosen(Some(DropAction::Copy));
        m.action_chosen(None);
        m.dropped(Instant::now());
        assert_eq!(m.finished(), Some(Ended(None)));
    }

    #[test]
    fn cancelled_is_none_whatever_was_chosen() {
        let mut m = SourceMachine::new();
        m.action_chosen(Some(DropAction::Move));
        assert_eq!(m.cancelled(), Some(Ended(None)));
        let mut m = SourceMachine::new();
        m.action_chosen(Some(DropAction::Copy));
        m.dropped(Instant::now());
        assert_eq!(m.cancelled(), Some(Ended(None)), "dropped, then cancelled");
    }

    #[test]
    fn a_drag_ends_once_and_sways_late_cancelled_is_ignored() {
        let mut m = SourceMachine::new();
        m.action_chosen(Some(DropAction::Copy));
        m.dropped(Instant::now());
        assert!(m.finished().is_some());
        assert_eq!(m.cancelled(), None, "sway cancels after dnd_finished");
        assert_eq!(m.finished(), None);
        m.action_chosen(Some(DropAction::Move));
        assert_eq!(m.finished(), None, "an ended drag stays ended");
    }

    #[test]
    fn bytes_are_served_only_after_the_drop_and_never_after_the_end() {
        let payload = Payload::new(items(&[("text/plain", "hi")])).unwrap();
        let mut m = SourceMachine::new();
        assert!(
            !m.may_serve(&payload, "text/plain"),
            "a target that reads while the pointer hovers gets nothing"
        );
        m.dropped(Instant::now());
        assert!(
            m.may_serve(&payload, "text/plain"),
            "the target reads after the drop"
        );
        assert!(!m.may_serve(&payload, "text/uri-list"), "not offered");
        m.cancelled();
        assert!(!m.may_serve(&payload, "text/plain"), "never after the end");
    }

    #[test]
    fn a_cut_or_refused_transfer_never_ends_as_a_delivery() {
        for action in [DropAction::Copy, DropAction::Move] {
            let mut m = SourceMachine::new();
            m.action_chosen(Some(action));
            m.dropped(Instant::now());
            m.transfer_cut();
            assert_eq!(m.finished(), Some(Ended(None)), "{action:?}");
        }
        let mut m = SourceMachine::new();
        m.action_chosen(Some(DropAction::Move));
        m.dropped(Instant::now());
        assert_eq!(
            m.finished(),
            Some(Ended(Some(DropAction::Move))),
            "nothing cut: the compositor's action stands"
        );
    }

    #[test]
    fn a_release_of_the_starting_button_means_the_grab_was_never_taken() {
        let mut m = SourceMachine::new();
        assert_eq!(m.release_of_starting_button(), Some(Ended(None)));
        assert_eq!(m.phase(), Phase::Ended);
        assert_eq!(m.release_of_starting_button(), None, "ends once");
    }

    #[test]
    fn a_motion_counts_only_once_armed() {
        let mut m = SourceMachine::new();
        assert_eq!(
            m.motion_seen(),
            None,
            "motion sent before the compositor handled start_drag"
        );
        m.arm();
        assert_eq!(m.motion_seen(), Some(Ended(None)));
        assert_eq!(m.motion_seen(), None);
    }

    #[test]
    fn a_confirmed_grab_ignores_pointer_evidence() {
        let mut m = SourceMachine::new();
        m.arm();
        m.grab_confirmed();
        assert_eq!(m.motion_seen(), None);
        assert_eq!(m.release_of_starting_button(), None);
        assert_eq!(m.phase(), Phase::Dragging);
    }

    #[test]
    fn pointer_evidence_is_for_a_drag_still_being_carried() {
        let mut m = SourceMachine::new();
        m.arm();
        m.dropped(Instant::now());
        assert_eq!(m.motion_seen(), None, "after the drop the pointer is free");
        assert_eq!(m.release_of_starting_button(), None);
        assert_eq!(m.phase(), Phase::Dropped);
    }

    #[test]
    fn a_drag_still_carried_after_the_limit_is_overdue() {
        let t0 = Instant::now();
        let mut m = SourceMachine::new_at(t0);
        assert!(!m.overdue(t0 + DRAG_LIMIT - Duration::from_secs(1)));
        assert!(m.overdue(t0 + DRAG_LIMIT));
        assert_eq!(m.cancelled(), Some(Ended(None)));
        assert!(
            !m.overdue(t0 + DRAG_LIMIT * 2),
            "an ended drag is not overdue"
        );
    }

    #[test]
    fn a_dropped_drag_nobody_finishes_becomes_overdue() {
        let t0 = Instant::now();
        let mut m = SourceMachine::new_at(t0);
        assert!(
            !m.overdue(t0 + FINISH_LIMIT * 2),
            "a held drag waits for DRAG_LIMIT, not FINISH_LIMIT"
        );
        m.dropped(t0);
        assert!(!m.overdue(t0 + FINISH_LIMIT - Duration::from_secs(1)));
        assert!(m.overdue(t0 + FINISH_LIMIT));
        m.finished();
        assert!(!m.overdue(t0 + FINISH_LIMIT * 2));
    }

    // -- the caller's wait

    #[test]
    fn the_caller_gets_the_threads_answer() {
        let ticket = Ticket::new();
        let thread = {
            let ticket = ticket.clone();
            std::thread::spawn(move || {
                assert!(ticket.claim());
                assert!(ticket.finish(true));
            })
        };
        assert!(ticket.wait(Duration::from_secs(5), Duration::ZERO));
        thread.join().unwrap();
    }

    #[test]
    fn a_request_nobody_took_in_time_is_never_run() {
        let ticket = Ticket::new();
        assert!(!ticket.wait(Duration::from_millis(30), Duration::ZERO));
        assert!(!ticket.claim(), "the thread finds it abandoned");
    }

    #[test]
    fn a_started_drag_the_caller_gave_up_on_must_be_ended_by_the_thread() {
        let ticket = Ticket::new();
        assert!(ticket.claim());
        assert!(!ticket.wait(Duration::from_millis(30), Duration::from_millis(30)));
        assert!(
            !ticket.finish(true),
            "told false: the thread must end the drag"
        );
    }

    #[test]
    fn a_slow_but_taken_request_gets_the_grace() {
        let ticket = Ticket::new();
        assert!(ticket.claim());
        let thread = {
            let ticket = ticket.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                assert!(ticket.finish(true));
            })
        };
        assert!(ticket.wait(Duration::from_millis(20), Duration::from_secs(5)));
        thread.join().unwrap();
    }
}
