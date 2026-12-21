//! 0.5.8 (#198): layer surfaces inside the `winit` event loop.
//!
//! The layer thread (`layer`) reports through a callback that posts
//! `PlatformEvent::Layer`; the loop handles those here, on its own thread, where the
//! host's callbacks (which touch Python) may run. A layer surface has no `winit`
//! `WindowId`, so each is given one minted from the high-bit range of the `u64`s
//! `WindowId` converts from (the ids `winit` makes on Wayland, X11, Windows and macOS
//! are pointers or small numbers and never set the top bit): the callbacks the loop
//! already has keep their signature, and a layer surface is one more window to them.

use std::sync::Arc;

use engine_core::InputEvent;
use engine_core::secret::SecretText;
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::{Window, WindowId};

use crate::layer::{
    CloseReason, LayerController, LayerEvent, LayerHost, LayerNotice, LayerRequest,
    LayerSurfaceInfo, LockEvent, RawPtr,
};
use crate::outputs::OutputInfo;
use crate::session_lock::{
    LockRefusal, LockState, Prepared, UnlockOutcome, lock_drawable, lock_may_be_held,
    mark_unlock_unconfirmed, on_loop_thread, prepare_lock_frame,
};
use crate::{MultiWindowApp, PerWindow, PlatformEvent, WindowLifecycle};

const LAYER_ID_TAG: u64 = 1 << 63;

/// The `WindowId` the loop uses for layer surface number `n`.
pub fn window_id(n: u64) -> WindowId {
    WindowId::from(LAYER_ID_TAG | n)
}

/// A layer surface's state in the loop.
pub(crate) struct PerLayer {
    token: u64,
    /// Its number (the low bits of its `WindowId`).
    id: u64,
    /// For a popup, the number of the surface it hangs off.
    parent: Option<u64>,
    controller: LayerController,
    pub(crate) surface: Option<RawPtr>,
    /// The surface's scale as the compositor last said (what drop positions are scaled by).
    pub(crate) scale: f64,
    /// Whether the host has built its GPU side (after the first configure).
    pub(crate) opened: bool,
    pub(crate) needs_frame: bool,
    animating: bool,
    frame: u32,
    max_frames: Option<u32>,
    /// The accessibility adapter for this surface (see `layer_access`).
    access: accesskit_unix::Adapter,
    /// Set for a session-lock surface: the loop is its sole committer (see [`LockSide`]).
    lock: Option<LockSide>,
}

/// What the loop thread keeps for a session-lock surface to commit on it in the one safe
/// order: reconfigure the swapchain, ack, then present (see `prepare_lock_frame`).
pub(crate) struct LockSide {
    /// The logical size of the newest configure the loop heard of.
    logical: (u32, u32),
    /// A configure or a rescale arrived that no preparation has handled yet.
    dirty: bool,
    /// An ack was sent: a frame may be presented once nothing is dirty.
    ready: bool,
}

/// The host's answer to a new output: the token of the window that draws on it, or `None`.
pub type OnOutput = Box<dyn FnMut(&OutputInfo) -> Option<u64>>;

/// The accessibility update of a layer surface, through the opt-in log (`TESS_RE_A11Y_LOG`) unless
/// the surface is a session-lock surface: that log is a diagnosis aid for ordinary windows and is
/// never reachable from a lock.
fn layer_update(
    lock: bool,
    window: WindowId,
    build: impl FnOnce() -> accesskit::TreeUpdate,
) -> accesskit::TreeUpdate {
    if lock {
        build()
    } else {
        crate::access_log::logged(window, build)
    }
}

/// What the host gives the loop to draw session-lock surfaces (see `layer_loop`). Everything
/// runs on the loop thread.
pub struct LockHooks {
    /// An output has no lock surface: the token of the window to draw on it, or `None` to
    /// leave the output blank (which is safe: the compositor shows a solid color there).
    pub on_output: OnOutput,
    /// The lock was requested, refused, or changed state.
    pub on_notice: Box<dyn FnMut(LockNotice)>,
    /// Reconfigure the GPU surface of the lock window to this physical size, now. It must
    /// leave no present in flight (wait for the device to be idle) before it returns `true`:
    /// the loop acks the configure right after, and a present committed between the ack and
    /// the viewport destination would be a protocol error. `false`: no frame is presented.
    pub on_resize: Box<dyn FnMut(WindowId, u32, u32) -> bool>,
    /// A character was typed on a lock surface, in the carrier made for it: the host gives it
    /// to the focused secret input (and drops it when there is none).
    pub on_secret: Box<dyn FnMut(WindowId, SecretText)>,
}

/// What the loop tells the host about the session lock.
#[derive(Debug)]
pub enum LockNotice {
    /// The `lock` request was sent: the handle unlocks. The state follows as `State`.
    Requested(LockHandle),
    /// The lock was not requested (nothing was sent), except [`LockRefusal::SendFailed`].
    Refused(LockRefusal),
    /// The lock is in this state now.
    State(LockState),
}

/// A handle to the process's session lock, valid from any thread.
#[derive(Clone)]
pub struct LockHandle {
    controller: LayerController,
}

impl std::fmt::Debug for LockHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockHandle")
    }
}

impl LockHandle {
    /// Unlocks the session: `unlock_and_destroy`, then a round trip to the compositor (up to 5
    /// s on the layer thread; the caller waits 7 s), which never takes the loop.
    /// [`UnlockOutcome::Confirmed`] is the only success; the process then leaves with status 0
    /// whatever else happens. Anything else but `NotLocked` and `WrongThread` (nothing was
    /// sent) is [`UnlockOutcome::Unconfirmed`], after which the process leaves with status 70
    /// and a supervisor locks again: the user may have to authenticate twice.
    ///
    /// Call it only after authenticating the user, and **only from the loop thread** (a host
    /// callback): the loop thread is the only committer of a lock surface, so no frame is being
    /// drawn while it runs. From another thread it sends nothing and returns
    /// [`UnlockOutcome::WrongThread`]. Once `unlock_and_destroy` is sent the loop draws no more
    /// lock frames.
    pub fn unlock(&self) -> UnlockOutcome {
        if !on_loop_thread() {
            return UnlockOutcome::WrongThread;
        }
        let outcome = self.controller.lock_unlock();
        if outcome == UnlockOutcome::Unconfirmed {
            // From here the process leaves with status 70, whatever the layer thread learns.
            mark_unlock_unconfirmed();
        }
        outcome
    }
}

/// A logical size at `scale`, in physical pixels.
fn physical(logical: u32, scale: f64) -> u32 {
    (f64::from(logical) * scale).round().max(1.0) as u32
}

impl<C, F, A, N, X, L> MultiWindowApp<C, F, A, N, X, L>
where
    C: FnMut(WindowId, u64, Arc<Window>) -> bool,
    F: FnMut(WindowId, u32, bool) -> bool,
    A: FnMut(WindowId) -> accesskit::TreeUpdate,
    N: FnMut(WindowId, InputEvent),
    X: FnMut(WindowId, accesskit::ActionRequest),
    L: FnMut(WindowId, WindowLifecycle) -> bool,
{
    fn notice(&mut self, id: WindowId, token: u64, notice: LayerNotice) {
        if let Some(hooks) = &mut self.layer_hooks {
            (hooks.on_notice)(id, token, notice);
        }
    }

    /// Starts the layer thread on `winit`'s `wl_display` if it is not running.
    pub(crate) fn ensure_layer_host(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        if self.layer_host.is_some() {
            return Ok(());
        }
        let display = match event_loop.display_handle().map(|h| h.as_raw()) {
            Ok(RawDisplayHandle::Wayland(handle)) => handle.display,
            _ => return Err("layer surfaces and output events need a Wayland session".into()),
        };
        let proxy = self.proxy.clone();
        let host = LayerHost::start(display, move |event| {
            proxy.send_event(PlatformEvent::Layer(event)).is_ok()
        })
        .map_err(|error| error.to_string())?;
        self.layer_host = Some(host);
        Ok(())
    }

    /// The loop is up: start the layer thread now if the host wants output events.
    pub(crate) fn start_output_watch(&mut self, event_loop: &ActiveEventLoop) {
        if self.layer_hooks.as_ref().is_some_and(|h| h.watch_outputs) {
            // Not a Wayland session, or no layer shell: there are simply no output events.
            let _ = self.ensure_layer_host(event_loop);
        }
    }

    /// 0.6.12: a surface is going away, and so is every popup hanging off it (deepest first):
    /// each gets `closed` with reason `dismissed`, as when the compositor ends a popup because its
    /// parent went, drops its GPU surface and is destroyed before the parent's `wl_surface`. A
    /// popup that is still held (`first_present`) was never shown; this ends it the same way.
    fn dismiss_popups_of(&mut self, parent: u64) {
        let children: Vec<(WindowId, u64)> = self
            .layers
            .iter()
            .filter(|(_, l)| l.parent == Some(parent))
            .map(|(wid, l)| (*wid, l.id))
            .collect();
        for (wid, id) in children {
            self.dismiss_popups_of(id);
            if let Some(layer) = self.layers.remove(&wid) {
                self.notice(
                    wid,
                    layer.token,
                    LayerNotice::Closed(CloseReason::Dismissed),
                );
                if layer.opened {
                    (self.on_lifecycle)(wid, WindowLifecycle::Closed);
                }
                layer.controller.destroy(layer.id);
            }
        }
    }

    /// `PlatformEvent::OpenLayer`: starts the layer thread if this is the first, and
    /// asks it for the surface.
    pub(crate) fn open_layer(&mut self, event_loop: &ActiveEventLoop, request: LayerRequest) {
        let n = self.next_layer;
        self.next_layer += 1;
        let id = window_id(n);
        if lock_may_be_held() {
            self.notice(
                id,
                request.token,
                LayerNotice::Failed(
                    "a session lock is pending or held: no other window can be opened".into(),
                ),
            );
            return;
        }
        if let Err(message) = self.ensure_layer_host(event_loop) {
            self.notice(id, request.token, LayerNotice::Failed(message));
            return;
        }
        self.ensure_dnd_host(event_loop);
        let controller = self
            .layer_host
            .as_ref()
            .expect("the host was just started")
            .controller();
        let parent = request.popup.as_ref().map(|popup| popup.parent);
        match request.popup {
            Some(popup) => controller.create_popup(n, popup),
            None => controller.create(n, request.config),
        }
        self.layers.insert(
            id,
            PerLayer {
                token: request.token,
                id: n,
                parent,
                controller,
                surface: None,
                scale: 1.0,
                opened: false,
                needs_frame: false,
                animating: false,
                frame: 0,
                max_frames: request.max_frames,
                access: crate::layer_access::adapter(self.proxy.clone(), id),
                lock: None,
            },
        );
    }

    /// `PlatformEvent::LayerAccess`: a screen reader connected to, or acted on, a surface.
    pub(crate) fn layer_access_event(
        &mut self,
        window: WindowId,
        event: crate::layer_access::LayerAccessEvent,
    ) {
        use crate::layer_access::LayerAccessEvent;
        let Self {
            layers,
            build_access_update,
            on_access_action,
            ..
        } = self;
        let Some(layer) = layers.get_mut(&window) else {
            return;
        };
        match event {
            // Before the surface is open there are no nodes to describe; the update after it
            // opens answers the connection.
            LayerAccessEvent::InitialTree => {
                if layer.opened {
                    let lock = layer.lock.is_some();
                    layer.access.update_if_active(|| {
                        layer_update(lock, window, || build_access_update(window))
                    });
                }
            }
            LayerAccessEvent::Action(request) => {
                on_access_action(window, request);
                layer.needs_frame = true;
            }
        }
    }

    /// `PlatformEvent::Layer`: one thing the layer thread reports.
    pub(crate) fn layer_event(&mut self, event_loop: &ActiveEventLoop, event: LayerEvent) {
        match event {
            LayerEvent::Created { id, surface, .. } => {
                if let Some(layer) = self.layers.get_mut(&window_id(id)) {
                    layer.surface = Some(surface);
                }
            }
            LayerEvent::Configure {
                id,
                width,
                height,
                scale,
            }
            | LayerEvent::Rescale {
                id,
                width,
                height,
                scale,
            } => {
                let wid = window_id(id);
                let (pw, ph) = (physical(width, scale), physical(height, scale));
                let Some(layer) = self.layers.get_mut(&wid) else {
                    return;
                };
                layer.scale = scale;
                if let Some(lock) = &mut layer.lock {
                    lock.logical = (width, height);
                    lock.dirty = true;
                }
                if layer.opened {
                    layer.needs_frame = true;
                    (self.on_input)(
                        wid,
                        InputEvent::ScaleFactorChanged {
                            scale_factor: scale,
                        },
                    );
                    (self.on_input)(
                        wid,
                        InputEvent::Resized {
                            width: pw as f32,
                            height: ph as f32,
                        },
                    );
                    return;
                }
                let (Some(surface), token) = (layer.surface, layer.token) else {
                    return;
                };
                let controller = layer.controller.clone();
                let is_lock = layer.lock.is_some();
                let display = self
                    .layer_host
                    .as_ref()
                    .map(LayerHost::display)
                    .expect("a surface implies a host");
                let info = LayerSurfaceInfo {
                    id,
                    display,
                    surface,
                    width: pw,
                    height: ph,
                    scale,
                    controller: controller.clone(),
                    lock: is_lock,
                };
                let accepted = self
                    .layer_hooks
                    .as_mut()
                    .is_some_and(|hooks| (hooks.on_created)(wid, token, info));
                if accepted {
                    if let Some(layer) = self.layers.get_mut(&wid) {
                        layer.opened = true;
                        layer.needs_frame = true;
                        layer.animating = true;
                        // A screen reader that connected before the surface opened is waiting.
                        let lock = layer.lock.is_some();
                        layer.access.update_if_active(|| {
                            layer_update(lock, wid, || (self.build_access_update)(wid))
                        });
                    }
                } else {
                    controller.destroy(id);
                    self.layers.remove(&wid);
                    self.exit_if_empty(event_loop);
                }
            }
            LayerEvent::Lock(event) => self.lock_event(event),
            LayerEvent::Closed { id, reason } => {
                let wid = window_id(id);
                self.dismiss_popups_of(id);
                if let Some(layer) = self.layers.remove(&wid) {
                    self.notice(wid, layer.token, LayerNotice::Closed(reason));
                    if layer.opened {
                        // The host drops its `wgpu` surface here; only then is the
                        // `wl_surface` destroyed.
                        (self.on_lifecycle)(wid, WindowLifecycle::Closed);
                    }
                    layer.controller.destroy(layer.id);
                    self.exit_if_empty(event_loop);
                }
            }
            LayerEvent::Failed { id, message } => {
                let wid = window_id(id);
                self.dismiss_popups_of(id);
                if let Some(layer) = self.layers.remove(&wid) {
                    self.notice(wid, layer.token, LayerNotice::Failed(message));
                    layer.controller.destroy(layer.id);
                    self.exit_if_empty(event_loop);
                }
            }
            LayerEvent::Input { id, event } => {
                let wid = window_id(id);
                if self.layers.get(&wid).is_some_and(|l| l.opened) {
                    if let (InputEvent::Focused { focused }, Some(layer)) =
                        (&event, self.layers.get_mut(&wid))
                    {
                        layer.access.update_window_focus_state(*focused);
                    }
                    (self.on_input)(wid, event);
                    if let Some(layer) = self.layers.get_mut(&wid) {
                        layer.needs_frame = true;
                    }
                }
            }
            // A typed character from a lock surface: the carrier goes to the host's lock hook and
            // nowhere else. Only a lock surface's keyboard makes the event; for anything else it
            // is dropped (the carrier wipes itself).
            LayerEvent::SecretChar { id, text } => {
                let wid = window_id(id);
                if self
                    .layers
                    .get(&wid)
                    .is_some_and(|l| l.opened && l.lock.is_some())
                    && let Some(hooks) = &mut self.lock_hooks
                {
                    (hooks.on_secret)(wid, text);
                    if let Some(layer) = self.layers.get_mut(&wid) {
                        layer.needs_frame = true;
                    }
                }
            }
            LayerEvent::Output(event) => {
                if let Some(hooks) = &mut self.layer_hooks {
                    (hooks.on_output)(event);
                }
            }
            LayerEvent::PopupPlaced { id, x, y } => {
                let wid = window_id(id);
                if let Some(token) = self.layers.get(&wid).map(|l| l.token) {
                    self.notice(wid, token, LayerNotice::PopupPlaced(x, y));
                }
            }
            // 0.5.10 (#246): the compositor showed the surface; it may be drawn again.
            LayerEvent::FrameDone { id } => {
                // A frame asked for while the callback was out (input, a wake, a configure)
                // was held back, not dropped: keep it, and add the animation's own.
                if let Some(layer) = self.layers.get_mut(&window_id(id)) {
                    layer.needs_frame |= layer.animating;
                }
            }
            LayerEvent::MarginMoved { id, margin } => {
                let wid = window_id(id);
                if let Some(token) = self.layers.get(&wid).map(|l| l.token) {
                    self.notice(wid, token, LayerNotice::MarginMoved(margin));
                }
            }
            LayerEvent::ActivationToken { id, request, token } => {
                let wid = window_id(id);
                if let Some(token_id) = self.layers.get(&wid).map(|l| l.token) {
                    self.notice(wid, token_id, LayerNotice::ActivationToken(request, token));
                }
            }
            LayerEvent::Warning { id, key, message } => {
                let wid = window_id(id);
                if let Some(token) = self.layers.get(&wid).map(|l| l.token) {
                    self.notice(wid, token, LayerNotice::Warning(key, message));
                }
            }
            LayerEvent::OutputChanged { id, name } => {
                let wid = window_id(id);
                if let Some(token) = self.layers.get(&wid).map(|l| l.token) {
                    self.notice(wid, token, LayerNotice::OutputChanged(name));
                }
            }
        }
    }

    /// Draws every layer surface that needs a frame, and sets the loop's pace for all
    /// surfaces together.
    pub(crate) fn run_layer_frames(&mut self, event_loop: &ActiveEventLoop) {
        if self.layers.is_empty() {
            return;
        }
        let due: Vec<WindowId> = self
            .layers
            .iter()
            .filter(|(_, l)| l.opened && l.needs_frame && !l.controller.frame_pending(l.id))
            .map(|(id, _)| *id)
            .collect();
        for wid in due {
            let frame = match self.layers.get_mut(&wid) {
                Some(layer) => {
                    layer.needs_frame = false;
                    layer.frame
                }
                None => continue,
            };
            if !self.lock_ready_to_draw(wid) {
                continue;
            }
            // `false`: this loop asked for the frame (input, an animation, a wake), not
            // the compositor; a frame with nothing changed is then skipped, as a window's.
            self.frame_ran = true;
            let still = (self.on_frame)(wid, frame, false);
            let Some(layer) = self.layers.get_mut(&wid) else {
                continue;
            };
            // What a screen reader sees follows what was just drawn, as for a window.
            let lock = layer.lock.is_some();
            layer
                .access
                .update_if_active(|| layer_update(lock, wid, || (self.build_access_update)(wid)));
            layer.frame += 1;
            layer.animating = still || layer.max_frames.is_some();
            layer.needs_frame = layer.animating;
            if layer.max_frames.is_some_and(|max| layer.frame >= max) {
                let (id, controller) = (layer.id, layer.controller.clone());
                self.dismiss_popups_of(id);
                self.layers.remove(&wid);
                (self.on_lifecycle)(wid, WindowLifecycle::Closed);
                controller.destroy(id);
            }
        }
        let any = self.windows.values().any(PerWindow::polls)
            || self
                .layers
                .values()
                .any(|l| (l.animating || l.needs_frame) && !l.controller.frame_pending(l.id));
        event_loop.set_control_flow(if any {
            ControlFlow::Poll
        } else {
            ControlFlow::Wait
        });
        self.exit_if_empty(event_loop);
    }

    /// The app closes a layer surface (`close()`): `close_requested` first, which may
    /// keep it open.
    pub(crate) fn close_layer(&mut self, event_loop: &ActiveEventLoop, wid: WindowId) {
        // A lock window is not closed by the app: it ends with the unlock, or with the process.
        if self.layers.get(&wid).is_none_or(|l| l.lock.is_some()) {
            return;
        }
        if (self.on_lifecycle)(wid, WindowLifecycle::CloseRequested)
            && let Some(id) = self.layers.get(&wid).map(|l| l.id)
        {
            self.dismiss_popups_of(id);
            let Some(layer) = self.layers.remove(&wid) else {
                return;
            };
            self.notice(wid, layer.token, LayerNotice::Closed(CloseReason::App));
            (self.on_lifecycle)(wid, WindowLifecycle::Closed);
            layer.controller.destroy(layer.id);
            self.exit_if_empty(event_loop);
        }
    }

    /// The loop is exiting: the host drops its GPU surfaces, then the layer thread
    /// destroys the Wayland ones and ends, all while `winit`'s connection is alive.
    pub(crate) fn shutdown_layers(&mut self) {
        if let Some(hooks) = &mut self.layer_hooks {
            (hooks.on_shutdown)();
        }
        self.layers.clear();
        self.layer_host = None;
    }

    /// 0.5.9 (#238): closes every layer surface for good (a stop): the host hears `closed` for
    /// each that was open, the surface is destroyed, and no `close_requested` is asked.
    pub(crate) fn stop_layers(&mut self) {
        // A lock surface is never closed by a stop: the loop ends, and the process leaves with
        // the lock's own status.
        let ids: Vec<WindowId> = self
            .layers
            .iter()
            .filter(|(_, layer)| layer.lock.is_none())
            .map(|(wid, _)| *wid)
            .collect();
        for wid in ids {
            if let Some(layer) = self.layers.remove(&wid) {
                if layer.opened {
                    (self.on_lifecycle)(wid, WindowLifecycle::Closed);
                }
                layer.controller.destroy(layer.id);
            }
        }
    }

    /// Every layer surface wants a frame (a wake from another thread).
    pub(crate) fn wake_layers(&mut self) {
        for layer in self.layers.values_mut() {
            layer.needs_frame = true;
        }
    }

    /// Gives every open layer surface an event (an OS preference changed).
    pub(crate) fn tell_layers(&mut self, event: InputEvent) {
        let ids: Vec<WindowId> = self
            .layers
            .iter()
            .filter(|(_, l)| l.opened)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            (self.on_input)(id, event.clone());
            if let Some(layer) = self.layers.get_mut(&id) {
                layer.needs_frame = true;
            }
        }
    }

    /// `PlatformEvent::LockSession`: asks the compositor for the session lock. Only a process
    /// that has no other window may: another window's accessibility tree would stay on the
    /// bus under the lock, and any module could reach the unlock. What happens is reported to
    /// the host's `LockHooks::on_notice`.
    pub(crate) fn lock_session(&mut self, event_loop: &ActiveEventLoop) {
        if self.lock_hooks.is_none() {
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                b"tess_re: a session lock was asked for but the host gave the loop no lock hooks\n",
            );
            return;
        }
        if !self.windows.is_empty() || self.layers.values().any(|l| l.lock.is_none()) {
            return self.lock_notice(LockNotice::Refused(LockRefusal::WindowsOpen));
        }
        if let Err(message) = self.ensure_layer_host(event_loop) {
            return self.lock_notice(LockNotice::Refused(LockRefusal::NotWayland(message)));
        }
        let Some(controller) = self.layer_host.as_ref().map(LayerHost::controller) else {
            return;
        };
        match controller.lock_request() {
            Ok(()) => self.lock_notice(LockNotice::Requested(LockHandle { controller })),
            Err(refusal) => self.lock_notice(LockNotice::Refused(refusal)),
        }
    }

    fn lock_notice(&mut self, notice: LockNotice) {
        if let Some(hooks) = &mut self.lock_hooks {
            (hooks.on_notice)(notice);
        }
    }

    /// One thing the layer thread reports about the lock.
    fn lock_event(&mut self, event: LockEvent) {
        match event {
            LockEvent::State(state) => self.lock_notice(LockNotice::State(state)),
            LockEvent::Output { name, info } => {
                let Some(hooks) = &mut self.lock_hooks else {
                    return;
                };
                // No window for the output: it stays blank.
                let Some(token) = (hooks.on_output)(&info) else {
                    return;
                };
                let Some(controller) = self.layer_host.as_ref().map(LayerHost::controller) else {
                    return;
                };
                let n = self.next_layer;
                self.next_layer += 1;
                let id = window_id(n);
                controller.lock_surface(n, name);
                self.layers.insert(
                    id,
                    PerLayer {
                        token,
                        id: n,
                        parent: None,
                        controller,
                        surface: None,
                        scale: 1.0,
                        opened: false,
                        needs_frame: false,
                        animating: false,
                        frame: 0,
                        max_frames: None,
                        access: crate::layer_access::adapter(self.proxy.clone(), id),
                        lock: Some(LockSide {
                            logical: (0, 0),
                            dirty: false,
                            ready: false,
                        }),
                    },
                );
            }
        }
    }

    /// Whether a frame of the surface may be presented now. For a lock surface this runs the
    /// sole committer's sequence when a configure or a rescale is waiting: reconfigure the
    /// swapchain (the host's `on_resize`, no present in flight), ack the configure with that
    /// size (which sets the viewport destination), and only then draw. A newer configure that
    /// arrived meanwhile is followed first, so no buffer is committed at a size other than
    /// the acked one. A frame that cannot be prepared is not drawn.
    fn lock_ready_to_draw(&mut self, wid: WindowId) -> bool {
        let Some(layer) = self.layers.get(&wid) else {
            return false;
        };
        let Some(lock) = &layer.lock else {
            return true;
        };
        if !lock_drawable() {
            return false;
        }
        if lock.ready && !lock.dirty {
            return true;
        }
        let (id, scale, logical, was_ready) = (layer.id, layer.scale, lock.logical, lock.ready);
        let controller = layer.controller.clone();
        let Some(hooks) = self.lock_hooks.as_mut() else {
            return false;
        };
        let mut resize = |size: (u32, u32)| {
            (hooks.on_resize)(wid, physical(size.0, scale), physical(size.1, scale))
        };
        let mut ack = |expect: (u32, u32)| controller.lock_ack(id, expect);
        let (prepared, size) = prepare_lock_frame(logical, was_ready, &mut resize, &mut ack);
        if let Some(lock) = self.layers.get_mut(&wid).and_then(|l| l.lock.as_mut()) {
            lock.logical = size;
            if prepared == Prepared::Ready {
                lock.ready = true;
                lock.dirty = false;
            }
        }
        prepared == Prepared::Ready
    }
}
