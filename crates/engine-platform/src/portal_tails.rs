//! `Window.export_handle()` and `Window.activate(token)`: the two things a program that talks to
//! the XDG desktop portals needs from its window, which `winit` 0.30 does not give.
//!
//! **The handle** is the string a portal call takes as `parent_window`, so that its dialog
//! (a file chooser, a print dialog) is shown on top of this window: `"x11:<xid in hex>"` on X11,
//! and `"wayland:<handle>"` on Wayland, where the handle is what the compositor's
//! `zxdg_exporter_v2.export_toplevel` returns for the window's `wl_surface`. Nothing else is
//! returned: a compositor without `xdg_foreign` (or a surface that is not an `xdg_toplevel`)
//! gives `None`, and the caller opens its portal dialog without a parent, as a program that
//! knows no handle does.
//!
//! **Its life.** A Wayland export stays valid only while the exported object lives, so an
//! [`ExportedHandle`] owns it: the caller keeps one per window (asking again must give the same
//! string, as a portal may be asked twice for one dialog) and drops it when the window closes or
//! when it wants the handle revoked, which sends `xdg_exported_v2.destroy` (the compositor then
//! forgets the handle and a client that had imported it loses its parent). X11 has nothing to
//! release.
//!
//! **Activation** is `xdg_activation_v1.activate(token, surface)`: the compositor decides, from
//! the token's origin (a notification's action, the launcher that started a second copy of the
//! program), whether to focus and raise the window or only mark it as wanting attention. `true`
//! means the request was sent, not that the window was raised: the protocol has no answer. On X11
//! the token is set as the window's `_NET_STARTUP_ID` and a `_NET_ACTIVE_WINDOW` message (source:
//! an application) is sent to the root window, which is what a startup-notification-aware
//! window manager acts on.
//!
//! Both use a connection and an event queue of their own, on the `wl_display` `winit` owns (as
//! `tablet_wayland.rs` does), and roundtrip on it from the calling thread: the one that owns the
//! window. A layer-shell surface is not a `winit` window and has no `xdg_toplevel`: the callers
//! give it `None` and `false`.

use std::ffi::c_void;
use std::ptr::NonNull;

use smithay_client_toolkit::reexports::client::backend::{Backend, ObjectId};
use smithay_client_toolkit::reexports::client::globals::{
    GlobalList, GlobalListContents, registry_queue_init,
};
use smithay_client_toolkit::reexports::client::protocol::wl_registry::WlRegistry;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::reexports::client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exported_v2::{self, ZxdgExportedV2};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::Window;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{Atom, ClientMessageEvent, ConnectionExt as _, EventMask, PropMode};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// The longest handle string kept. The protocol puts no bound on it; compositors give a UUID.
const MAX_HANDLE_BYTES: usize = 256;
/// The longest activation token passed on. Tokens are short; this stops a runaway string from
/// being sent to the compositor.
pub const MAX_TOKEN_BYTES: usize = 1024;

/// A window's native identity, as far as this module cares.
enum Native {
    X11(u32),
    Wayland {
        surface: NonNull<c_void>,
        display: NonNull<c_void>,
    },
    Other,
}

fn native(window: &Window) -> Native {
    let Ok(handle) = window.window_handle() else {
        return Native::Other;
    };
    match handle.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).map_or(Native::Other, Native::X11),
        RawWindowHandle::Xcb(h) => Native::X11(h.window.get()),
        RawWindowHandle::Wayland(h) => match window.display_handle().map(|d| d.as_raw()) {
            Ok(RawDisplayHandle::Wayland(d)) => Native::Wayland {
                surface: h.surface,
                display: d.display,
            },
            _ => Native::Other,
        },
        _ => Native::Other,
    }
}

/// The handle string of an X11 window: `x11:` and the window id in lowercase hex.
pub fn x11_handle(xid: u32) -> String {
    format!("x11:{xid:x}")
}

/// The handle string of a Wayland export, or `None` for one a portal could not use (empty, too
/// long, or with anything but printable ASCII in it: it travels over D-Bus as text).
pub fn wayland_handle(raw: &str) -> Option<String> {
    let usable = !raw.is_empty()
        && raw.len() <= MAX_HANDLE_BYTES
        && raw.bytes().all(|b| b.is_ascii_graphic());
    usable.then(|| format!("wayland:{raw}"))
}

/// Whether `token` can be passed to a compositor or a window manager: not empty, within
/// [`MAX_TOKEN_BYTES`], and with no NUL (the wire string and the X property are both C-like).
pub fn token_usable(token: &str) -> bool {
    !token.is_empty() && token.len() <= MAX_TOKEN_BYTES && !token.contains('\0')
}

/// What the Wayland side of a roundtrip collects.
#[derive(Default)]
struct State {
    handle: Option<String>,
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

impl Dispatch<ZxdgExporterV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZxdgExporterV2,
        _: <ZxdgExporterV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: <XdgActivationV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgExportedV2, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            state.handle = Some(handle);
        }
    }
}

/// A connection on `winit`'s `wl_display`, a queue of its own, and the window's `wl_surface`.
struct Wayland {
    conn: Connection,
    queue: EventQueue<State>,
    globals: GlobalList,
    surface: WlSurface,
    state: State,
}

impl Wayland {
    /// `None` if the surface cannot be wrapped (a dead pointer, an unusable display).
    fn open(surface: NonNull<c_void>, display: NonNull<c_void>) -> Option<Self> {
        // SAFETY: both pointers are `winit`'s, for a window that is open (the caller holds it);
        // the backend does not own the display, and the surface is only named, not destroyed.
        let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
        // SAFETY: as above; the interface is the one of the object the pointer names.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()) }.ok()?;
        let surface = WlSurface::from_id(&conn, id).ok()?;
        Some(Self {
            conn,
            queue,
            globals,
            surface,
            state: State::default(),
        })
    }
}

/// A handle a portal can take as `parent_window`, and what keeps it valid. Dropping it revokes a
/// Wayland handle.
pub struct ExportedHandle {
    handle: String,
    /// The Wayland export (and the connection it needs to be destroyed on): `None` on X11.
    export: Option<(ZxdgExportedV2, Connection, EventQueue<State>)>,
}

impl ExportedHandle {
    /// The string for `parent_window`.
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// Whether it is a Wayland export, which is revoked when this is dropped.
    pub fn is_wayland(&self) -> bool {
        self.export.is_some()
    }
}

impl Drop for ExportedHandle {
    fn drop(&mut self) {
        if let Some((exported, conn, _queue)) = self.export.take() {
            exported.destroy();
            let _ = conn.flush();
        }
    }
}

impl std::fmt::Debug for ExportedHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportedHandle")
            .field("handle", &self.handle)
            .finish()
    }
}

/// The handle of `window` for a portal, or `None`: a compositor without `zxdg_exporter_v2`, a
/// surface that is not an `xdg_toplevel`, a window that is neither X11 nor Wayland, or a
/// connection that fails. The caller keeps the answer (see the module comment).
pub fn export_handle(window: &Window) -> Option<ExportedHandle> {
    match native(window) {
        Native::X11(xid) => Some(ExportedHandle {
            handle: x11_handle(xid),
            export: None,
        }),
        Native::Wayland { surface, display } => {
            let mut wl = Wayland::open(surface, display)?;
            let qh = wl.queue.handle();
            let exporter: ZxdgExporterV2 = wl.globals.bind(&qh, 1..=1, ()).ok()?;
            let exported = exporter.export_toplevel(&wl.surface, &qh, ());
            // The compositor answers the request with one `handle` event; a roundtrip carries
            // both. A second one covers a compositor that answers after its own sync.
            let mut failed = false;
            for _ in 0..2 {
                if wl.queue.roundtrip(&mut wl.state).is_err() {
                    failed = true;
                    break;
                }
                if wl.state.handle.is_some() {
                    break;
                }
            }
            exporter.destroy();
            let handle = (!failed)
                .then(|| wl.state.handle.take())
                .flatten()
                .as_deref()
                .and_then(wayland_handle);
            let Some(handle) = handle else {
                exported.destroy();
                let _ = wl.conn.flush();
                return None;
            };
            Some(ExportedHandle {
                handle,
                export: Some((exported, wl.conn, wl.queue)),
            })
        }
        Native::Other => None,
    }
}

/// Asks the compositor (or the window manager) to focus and raise `window` for `token`.
/// `false`: nothing was sent (the token is unusable, the compositor has no `xdg_activation_v1`,
/// the window is not one this module knows, or the connection failed).
pub fn activate(window: &Window, token: &str) -> bool {
    if !token_usable(token) {
        return false;
    }
    match native(window) {
        Native::Wayland { surface, display } => {
            let Some(mut wl) = Wayland::open(surface, display) else {
                return false;
            };
            let qh = wl.queue.handle();
            let Ok(activation) = wl.globals.bind::<XdgActivationV1, _, _>(&qh, 1..=1, ()) else {
                return false;
            };
            activation.activate(token.to_string(), &wl.surface);
            // The request is on the wire when the roundtrip returns; the object goes after it.
            let sent = wl.queue.roundtrip(&mut wl.state).is_ok();
            activation.destroy();
            let _ = wl.conn.flush();
            sent
        }
        Native::X11(xid) => activate_x11(xid, token).is_some(),
        Native::Other => false,
    }
}

fn atom(conn: &RustConnection, name: &str) -> Option<Atom> {
    Some(
        conn.intern_atom(false, name.as_bytes())
            .ok()?
            .reply()
            .ok()?
            .atom,
    )
}

/// `_NET_STARTUP_ID` on the window, then a `_NET_ACTIVE_WINDOW` message to the root window.
fn activate_x11(xid: u32, token: &str) -> Option<()> {
    let (conn, screen) = RustConnection::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let startup_id = atom(&conn, "_NET_STARTUP_ID")?;
    let utf8 = atom(&conn, "UTF8_STRING")?;
    let active = atom(&conn, "_NET_ACTIVE_WINDOW")?;
    conn.change_property8(PropMode::REPLACE, xid, startup_id, utf8, token.as_bytes())
        .ok()?;
    // Data: source indication 1 (an application), timestamp CurrentTime, no requestor window.
    let event = ClientMessageEvent::new(32, xid, active, [1u32, 0, 0, 0, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .ok()?;
    conn.flush().ok()?;
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_x11_window_id_is_in_lowercase_hex() {
        assert_eq!(x11_handle(0x2a0000b), "x11:2a0000b");
        assert_eq!(x11_handle(0), "x11:0");
        assert_eq!(x11_handle(u32::MAX), "x11:ffffffff");
    }

    #[test]
    fn a_wayland_handle_is_the_compositors_string_after_wayland() {
        assert_eq!(
            wayland_handle("0a1b2c3d-4e5f").as_deref(),
            Some("wayland:0a1b2c3d-4e5f")
        );
    }

    #[test]
    fn a_wayland_handle_a_portal_cannot_take_is_refused() {
        assert_eq!(wayland_handle(""), None);
        assert_eq!(wayland_handle("has space"), None);
        assert_eq!(wayland_handle("line\nbreak"), None);
        assert_eq!(wayland_handle("nul\0"), None);
        assert_eq!(wayland_handle("caf\u{e9}"), None);
        assert_eq!(wayland_handle(&"a".repeat(MAX_HANDLE_BYTES + 1)), None);
        assert!(wayland_handle(&"a".repeat(MAX_HANDLE_BYTES)).is_some());
    }

    #[test]
    fn a_token_is_usable_when_it_is_short_text_without_nul() {
        assert!(token_usable("abc123"));
        assert!(token_usable("kde-startup/42_TIME1234"));
        assert!(!token_usable(""));
        assert!(!token_usable("a\0b"));
        assert!(!token_usable(&"t".repeat(MAX_TOKEN_BYTES + 1)));
        assert!(token_usable(&"t".repeat(MAX_TOKEN_BYTES)));
    }
}
