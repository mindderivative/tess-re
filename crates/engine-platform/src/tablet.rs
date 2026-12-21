//! New: the switch for real tablet input. A Wayland compositor that is told a client understands
//! `zwp_tablet_v2` sends that client's surfaces the pen as tablet events; sway's source shows it
//! then stops simulating pointer events for that client (KWin's source emulates a pointer only for
//! clients without tablet support and only behind `KWIN_WAYLAND_EMULATE_TABLET=1`; neither was run
//! on a device). So the platform asks for tablet events only once the app listens for them: the
//! first `tablet` listener calls [`want`], and the event loop then starts the reader
//! (`tablet_wayland.rs`) on its next turn. An app that never listens leaves the compositor's pen
//! handling exactly as it was.

use std::sync::atomic::{AtomicBool, Ordering};

static WANTED: AtomicBool = AtomicBool::new(false);

/// Says that the app listens for tablet events, so the platform should read the tablets. Called
/// by `engine-py` with the first `tablet` listener; safe to call again, from any thread, before or
/// after the event loop runs. Does nothing off Wayland.
pub fn want() {
    WANTED.store(true, Ordering::Release);
}

/// Whether [`want`] was called.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn wanted() -> bool {
    WANTED.load(Ordering::Acquire)
}
