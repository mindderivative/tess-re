//! New: real tablet input on Wayland. `winit` 0.30 and the toolkit it sits on do not speak
//! `zwp_tablet_v2`: a pen reaches a window only as the compositor's emulated pointer. This module
//! binds `zwp_tablet_manager_v2` on a second event queue of the connection `winit` already owns
//! (as `dnd_wayland` does for drops), makes a tablet seat for every `wl_seat`, and turns each
//! tool's events into [`Report`]s (`tablet_translate.rs` holds every rule), which the event loop
//! delivers as `InputEvent::Tablet`, the input `Window.simulate("tablet", ...)` makes.
//!
//! **When it runs.** Only once the app listens for `tablet` (see [`crate::tablet::want`]): a
//! client that binds the tablet protocol is sent the pen as tablet events (on sway, no longer as
//! emulated pointer events), so an app that did not ask for tablets must not bind it. A compositor
//! without `zwp_tablet_manager_v2` is not an error: nothing starts and nothing is said.
//!
//! **Threads.** The Wayland thread (`tre-tablet`) owns the queue and every protocol object; the
//! event loop thread owns the windows. They meet in one place: a report goes out through a
//! callback that posts `PlatformEvent::Tablet`, and the loop thread finds the window by the
//! address of the surface proxy (the same key `dnd_wayland` and the layer thread use), converts
//! the position and calls the host's `on_input`.
//!
//! **Coordinates.** The protocol gives surface-local logical coordinates. The loop thread
//! multiplies them by the surface's scale (a window's `scale_factor`, a layer surface's scale),
//! exactly as a pointer's physical position is, so the event reaches `engine-py` in window pixels
//! and is divided by the same scale there.
//!
//! **Surfaces.** Windows and layer surfaces are both found by their `wl_surface`; a lock surface
//! never is, so it gets no tablet event. A surface of this client that is none of them (a
//! decoration subsurface) finds nothing and its report is dropped.
//!
//! **Not covered.** The tool's cursor is not set: what a pen shows over the window is whatever the
//! compositor does for a client that sets none. Pad buttons, rings, strips and dials, the slider
//! and the wheel are not read (the pad objects the compositor creates are bound and ignored).
//! X11 has no reader.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use engine_core::InputEvent;
use smithay_client_toolkit::reexports::client::backend::{ObjectId, WaylandError};
use smithay_client_toolkit::reexports::client::globals::{GlobalListContents, registry_queue_init};
use smithay_client_toolkit::reexports::client::protocol::wl_registry::{self, WlRegistry};
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child,
};
use wayland_backend::client::Backend;
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_pad_dial_v2::ZwpTabletPadDialV2,
    zwp_tablet_pad_group_v2::ZwpTabletPadGroupV2,
    zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
    zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
    zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
    zwp_tablet_seat_v2::ZwpTabletSeatV2,
    zwp_tablet_tool_v2::{self, ButtonState, ZwpTabletToolV2},
    zwp_tablet_v2::{self, ZwpTabletV2},
};
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::{Window, WindowId};

use crate::layer::RawPtr;
use crate::tablet_translate::{Report, ToolEvent, ToolTranslator};
use crate::{MultiWindowApp, PlatformEvent, WindowLifecycle, tablet};

/// How long `start` waits for the Wayland thread to answer its first roundtrips.
const START_TIMEOUT: Duration = Duration::from_secs(5);

/// The loop's callback for what the thread reports; `false` once the loop has ended.
type Callback = Box<dyn FnMut(Report) -> bool + Send>;

/// Owns the Wayland thread; dropping it stops the thread and waits for it.
pub(crate) struct TabletHost {
    stop: Arc<AtomicBool>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl TabletHost {
    /// Starts the thread on `winit`'s `wl_display`. `on_report` runs on that thread and returns
    /// `false` once the loop has ended. An error says why there is no tablet input (the compositor
    /// has no `zwp_tablet_manager_v2`, say); it is for the caller to ignore. A thread that does
    /// not answer in time is told to stop and the host is still returned, to join it on drop.
    pub(crate) fn start(
        display: NonNull<c_void>,
        on_report: impl FnMut(Report) -> bool + Send + 'static,
    ) -> Result<Self, String> {
        let (wake_tx, wake_rx) = UnixStream::pair().map_err(|e| format!("no wake pipe: {e}"))?;
        wake_rx.set_nonblocking(true).ok();
        wake_tx.set_nonblocking(true).ok();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let display = RawPtr(display);
        let callback: Callback = Box::new(on_report);
        let thread_stop = stop.clone();
        let thread = thread::Builder::new()
            .name("tre-tablet".into())
            .spawn(move || run(display, callback, thread_stop, wake_rx, ready_tx))
            .map_err(|e| format!("no tablet thread: {e}"))?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                stop,
                wake: wake_tx,
                thread: Some(thread),
            }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(message)
            }
            Err(_) => {
                // Not answering (a stalled compositor): it is told to end, and the host keeps its
                // handle so that dropping the host (before `winit` closes the display) joins it:
                // no detached thread may go on using `winit`'s `wl_display`.
                stop.store(true, Ordering::Release);
                let _ = (&wake_tx).write(&[1]);
                Ok(Self {
                    stop,
                    wake: wake_tx,
                    thread: Some(thread),
                })
            }
        }
    }
}

impl Drop for TabletHost {
    fn drop(&mut self) {
        // Before `winit` closes the display: the thread's objects go first.
        self.stop.store(true, Ordering::Release);
        let _ = (&self.wake).write(&[1]);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What one tool's raw event says, or `None` for an event this module does not read (the tool's
/// descriptions, the slider, the wheel).
fn map_event(event: &zwp_tablet_tool_v2::Event) -> Option<ToolEvent> {
    use zwp_tablet_tool_v2::Event as E;
    Some(match event {
        E::Type { tool_type } => ToolEvent::Type(match tool_type {
            WEnum::Value(value) => *value as u32,
            WEnum::Unknown(raw) => *raw,
        }),
        E::ProximityIn { surface, .. } => ToolEvent::ProximityIn {
            // The proxy's address, the key every surface has (`dnd_wayland::surface_key`).
            surface: surface.id().as_ptr() as usize,
        },
        E::ProximityOut => ToolEvent::ProximityOut,
        E::Down { .. } => ToolEvent::Down,
        E::Up => ToolEvent::Up,
        E::Motion { x, y } => ToolEvent::Motion { x: *x, y: *y },
        E::Pressure { pressure } => ToolEvent::Pressure(*pressure),
        E::Distance { distance } => ToolEvent::Distance(*distance),
        E::Tilt { tilt_x, tilt_y } => ToolEvent::Tilt {
            x: *tilt_x,
            y: *tilt_y,
        },
        E::Rotation { degrees } => ToolEvent::Rotation(*degrees),
        E::Button { button, state, .. } => ToolEvent::Button {
            code: *button,
            pressed: matches!(state, WEnum::Value(ButtonState::Pressed)),
        },
        E::Frame { .. } => ToolEvent::Frame,
        E::Removed => ToolEvent::Removed,
        _ => return None,
    })
}

/// One tool the compositor told us of: its proxy (to destroy it when it is removed) and what its
/// events mean.
struct Tool {
    proxy: ZwpTabletToolV2,
    translator: ToolTranslator,
}

struct State {
    manager: ZwpTabletManagerV2,
    /// By the registry's name of the `wl_seat`.
    seats: HashMap<u32, (WlSeat, ZwpTabletSeatV2)>,
    /// By tool object, made at the tool's first event.
    tools: HashMap<ObjectId, Tool>,
    sink: Callback,
    alive: bool,
}

impl State {
    fn add_seat(&mut self, registry: &WlRegistry, qh: &QueueHandle<Self>, name: u32) {
        if self.seats.contains_key(&name) {
            return;
        }
        // Version 1 is all a tablet seat needs of `wl_seat`.
        let seat: WlSeat = registry.bind(name, 1, qh, ());
        let tablet_seat = self.manager.get_tablet_seat(&seat, qh, ());
        self.seats.insert(name, (seat, tablet_seat));
    }

    fn remove_seat(&mut self, name: u32) {
        if let Some((_, tablet_seat)) = self.seats.remove(&name) {
            tablet_seat.destroy();
        }
    }

    fn send(&mut self, report: Report) {
        if !(self.sink)(report) {
            self.alive = false;
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name, interface, ..
            } if interface == "wl_seat" => state.add_seat(registry, qh, name),
            wl_registry::Event::GlobalRemove { name } => state.remove_seat(name),
            _ => {}
        }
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

impl Dispatch<ZwpTabletManagerV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletManagerV2,
        _: <ZwpTabletManagerV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for State {
    // `tablet_added` is event 0, `tool_added` 1, `pad_added` 2: the compositor makes the object
    // and this module reads it when it speaks.
    event_created_child!(State, ZwpTabletSeatV2, [
        0 => (ZwpTabletV2, ()),
        1 => (ZwpTabletToolV2, ()),
        2 => (ZwpTabletPadV2, ()),
    ]);

    fn event(
        _: &mut Self,
        _: &ZwpTabletSeatV2,
        _: <ZwpTabletSeatV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletV2, ()> for State {
    fn event(
        _: &mut Self,
        tablet: &ZwpTabletV2,
        event: zwp_tablet_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zwp_tablet_v2::Event::Removed) {
            tablet.destroy();
        }
    }
}

impl Dispatch<ZwpTabletToolV2, ()> for State {
    fn event(
        state: &mut Self,
        tool: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(mapped) = map_event(&event) else {
            return;
        };
        let id = tool.id();
        let entry = state.tools.entry(id.clone()).or_insert_with(|| Tool {
            proxy: tool.clone(),
            translator: ToolTranslator::new(),
        });
        let reports = entry.translator.feed(mapped);
        if mapped == ToolEvent::Removed {
            state.tools.remove(&id);
            tool.destroy();
        }
        for report in reports {
            state.send(report);
        }
    }
}

// The pad objects (the buttons, rings, strips and dials of a tablet's own pad) are never used,
// but the compositor makes them and the library needs a home for each.
impl Dispatch<ZwpTabletPadV2, ()> for State {
    // `group` is event 0.
    event_created_child!(State, ZwpTabletPadV2, [
        0 => (ZwpTabletPadGroupV2, ()),
    ]);

    fn event(
        _: &mut Self,
        pad: &ZwpTabletPadV2,
        event: zwp_tablet_pad_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zwp_tablet_pad_v2::Event::Removed) {
            pad.destroy();
        }
    }
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for State {
    // `ring` is event 1, `strip` 2, `dial` 6 (protocol version 2).
    event_created_child!(State, ZwpTabletPadGroupV2, [
        1 => (ZwpTabletPadRingV2, ()),
        2 => (ZwpTabletPadStripV2, ()),
        6 => (ZwpTabletPadDialV2, ()),
    ]);

    fn event(
        _: &mut Self,
        _: &ZwpTabletPadGroupV2,
        _: <ZwpTabletPadGroupV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

macro_rules! ignore_events {
    ($($object:ty),*) => {$(
        impl Dispatch<$object, ()> for State {
            fn event(
                _: &mut Self,
                _: &$object,
                _: <$object as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

ignore_events!(ZwpTabletPadRingV2, ZwpTabletPadStripV2, ZwpTabletPadDialV2);

fn run(
    display: RawPtr,
    on_report: Callback,
    stop: Arc<AtomicBool>,
    mut wake: UnixStream,
    ready: mpsc::Sender<Result<(), String>>,
) {
    // SAFETY: the pointer is `winit`'s `wl_display`, alive until the loop ends and the host is
    // dropped (the loop drops it in `exiting`); the backend does not own it.
    let backend = unsafe { Backend::from_foreign_display(display.0.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        let _ = ready.send(Err("the Wayland registry is unavailable".into()));
        return;
    };
    let qh = queue.handle();
    let Ok(manager) = globals.bind::<ZwpTabletManagerV2, _, _>(&qh, 1..=2, ()) else {
        let _ = ready.send(Err("this compositor has no zwp_tablet_manager_v2".into()));
        return;
    };
    let mut state = State {
        manager,
        seats: HashMap::new(),
        tools: HashMap::new(),
        sink: on_report,
        alive: true,
    };
    // The seats that exist now never reach the registry handler.
    let seats: Vec<u32> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|global| global.interface == "wl_seat")
            .map(|global| global.name)
            .collect()
    });
    for name in seats {
        state.add_seat(globals.registry(), &qh, name);
    }
    // One round trip makes the tablet seats, the next brings their tablets and tools.
    let _ = queue.roundtrip(&mut state);
    let _ = queue.roundtrip(&mut state);
    let _ = ready.send(Ok(()));

    while state.alive && !stop.load(Ordering::Acquire) {
        let mut buffer = [0u8; 64];
        while matches!(wake.read(&mut buffer), Ok(n) if n > 0) {}
        // A flush that would block leaves requests unsent: wait for the socket to take them too.
        let blocked = match queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(_) => break,
        };
        if queue.dispatch_pending(&mut state).is_err() {
            break;
        }
        if !state.alive {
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
    // Objects go before the thread does; `winit`'s connection stays. With them gone the
    // compositor sends this client's pen as pointer events again.
    for (_, tool) in state.tools.drain() {
        tool.proxy.destroy();
    }
    for (_, (_, tablet_seat)) in state.seats.drain() {
        tablet_seat.destroy();
    }
    state.manager.destroy();
    let _ = queue.flush();
}

// ---- the event loop's side ------------------------------------------------------------------

impl<C, F, A, N, X, L> MultiWindowApp<C, F, A, N, X, L>
where
    C: FnMut(WindowId, u64, Arc<Window>) -> bool,
    F: FnMut(WindowId, u32, bool) -> bool,
    A: FnMut(WindowId) -> accesskit::TreeUpdate,
    N: FnMut(WindowId, InputEvent),
    X: FnMut(WindowId, accesskit::ActionRequest),
    L: FnMut(WindowId, WindowLifecycle) -> bool,
{
    /// Starts the tablet reader once, on a Wayland session, after the app first listened for
    /// `tablet` (see [`tablet::want`]). Called every turn of the loop; asks nothing until then.
    pub(crate) fn ensure_tablet_host(&mut self, event_loop: &ActiveEventLoop) {
        if self.tablet_tried || !tablet::wanted() {
            return;
        }
        self.tablet_tried = true;
        let display = match event_loop.display_handle().map(|handle| handle.as_raw()) {
            Ok(RawDisplayHandle::Wayland(handle)) => handle.display,
            _ => return,
        };
        let proxy = self.proxy.clone();
        if let Ok(host) = TabletHost::start(display, move |report| {
            proxy.send_event(PlatformEvent::Tablet(report)).is_ok()
        }) {
            self.tablet_host = Some(host);
        }
    }

    /// The loop is exiting: the thread goes before `winit`'s connection does.
    pub(crate) fn stop_tablet(&mut self) {
        self.tablet_host = None;
    }

    /// `PlatformEvent::Tablet`: one report of a tool, as the host's input.
    pub(crate) fn tablet_event(&mut self, report: Report) {
        let Some((id, scale)) = self.surface_target(report.surface) else {
            return;
        };
        (self.on_input)(id, report.into_input(scale));
        if let Some(win) = self.windows.get_mut(&id) {
            win.request_redraw();
        } else if let Some(layer) = self.layers.get_mut(&id) {
            layer.needs_frame = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tablet_protocol_events_map_to_tool_events() {
        use zwp_tablet_tool_v2::Event as E;
        assert_eq!(
            map_event(&E::Type {
                tool_type: WEnum::Value(zwp_tablet_tool_v2::Type::Eraser)
            }),
            Some(ToolEvent::Type(0x141))
        );
        assert_eq!(
            map_event(&E::Type {
                tool_type: WEnum::Unknown(0x999)
            }),
            Some(ToolEvent::Type(0x999))
        );
        assert_eq!(
            map_event(&E::Motion { x: 1.5, y: -2.0 }),
            Some(ToolEvent::Motion { x: 1.5, y: -2.0 })
        );
        assert_eq!(
            map_event(&E::Pressure { pressure: 65535 }),
            Some(ToolEvent::Pressure(65535))
        );
        assert_eq!(
            map_event(&E::Button {
                serial: 7,
                button: 0x14b,
                state: WEnum::Value(ButtonState::Pressed)
            }),
            Some(ToolEvent::Button {
                code: 0x14b,
                pressed: true
            })
        );
        assert_eq!(
            map_event(&E::Button {
                serial: 8,
                button: 0x14b,
                state: WEnum::Value(ButtonState::Released)
            }),
            Some(ToolEvent::Button {
                code: 0x14b,
                pressed: false
            })
        );
        assert_eq!(map_event(&E::Frame { time: 5 }), Some(ToolEvent::Frame));
        // Not read: the slider, the wheel, and the tool's descriptions.
        assert_eq!(map_event(&E::Slider { position: 3 }), None);
        assert_eq!(
            map_event(&E::Wheel {
                degrees: 15.0,
                clicks: 1
            }),
            None
        );
        assert_eq!(map_event(&E::Done), None);
    }
}
