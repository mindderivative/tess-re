//! M96: one text shaper per thread, for measuring text outside a render --
//! a terminal's cell size, `window.measure_text`. Building a `TextRenderer`
//! registers every bundled font, so doing it per call (as the terminal
//! factories used to) repeats that work each time; this builds it once, on
//! first use, and keeps fonts registered since (`tess_re.register_font`) in sync.
//!
//! Its text-input layouts (the caret, a click, the rows) are kept in one process-wide memo
//! (`field_memo`) that every window's renderer uses too, so the text a keystroke changed is shaped
//! once for the geometry asked here and the frame painted from it, not once by each renderer.

use std::cell::RefCell;
use std::sync::LazyLock;

use engine_render::{SharedFieldMemo, TextRenderer};

thread_local! {
    static SHAPER: RefCell<Option<TextRenderer>> = const { RefCell::new(None) };
}

/// The memo of text-input layouts the shapers and the windows' renderers share. Entries carry the
/// font set of the renderer that shaped them, so a renderer takes only what its fonts would make.
pub(crate) fn field_memo() -> &'static SharedFieldMemo {
    static MEMO: LazyLock<SharedFieldMemo> = LazyLock::new(SharedFieldMemo::new);
    &MEMO
}

/// Runs `f` with this thread's shaper.
pub(crate) fn with<R>(f: impl FnOnce(&mut TextRenderer) -> R) -> R {
    SHAPER.with(|shaper| {
        let mut shaper = shaper.borrow_mut();
        let renderer = shaper.get_or_insert_with(|| {
            let mut renderer = TextRenderer::new();
            renderer.share_field_memo(field_memo());
            renderer
        });
        renderer.sync_registered_fonts();
        f(renderer)
    })
}
