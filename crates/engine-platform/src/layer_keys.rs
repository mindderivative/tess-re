//! 0.5.8 (#198): a layer surface's keyboard, through `xkbcommon-dl`.
//!
//! Wayland sends the keyboard layout as an xkb keymap in a file descriptor and the key
//! codes raw; turning a code into a symbol and the text it types is xkbcommon's job.
//! `smithay-client-toolkit` does it too, but through the `xkbcommon` crate, which links
//! libxkbcommon when the crate is built; a wheel must not depend on that library to
//! import. `xkbcommon-dl` (already here through `winit`) loads it the first time a
//! layer surface has a keyboard, and without it a layer surface simply gets no text.

use std::ffi::{CStr, c_char};
use std::os::fd::OwnedFd;

use engine_core::Modifiers;
use engine_core::secret::SecretText;
use xkbcommon_dl::{
    XKB_MOD_NAME_ALT, XKB_MOD_NAME_CTRL, XKB_MOD_NAME_LOGO, XKB_MOD_NAME_SHIFT,
    xkb_compose_compile_flags, xkb_compose_feed_result, xkb_compose_state, xkb_compose_state_flags,
    xkb_compose_status, xkb_compose_table, xkb_context, xkb_context_flags, xkb_keymap,
    xkb_keymap_compile_flags, xkb_keymap_format, xkb_state, xkb_state_component,
    xkbcommon_compose_option, xkbcommon_option,
};

/// Wayland key codes are evdev's; xkb's are those plus 8.
const EVDEV_OFFSET: u32 = 8;

/// A compiled keymap and the state (which modifiers are down) that goes with it.
pub(crate) struct Keymap {
    context: *mut xkb_context,
    keymap: *mut xkb_keymap,
    state: *mut xkb_state,
    /// The compose table of the locale and a state over it, for a lock surface's password
    /// field only (`secret_text`): dead keys and compose sequences. Null when libxkbcommon has no
    /// compose support or no table for the locale; a lock surface then types plain keys only.
    compose_table: *mut xkb_compose_table,
    compose: *mut xkb_compose_state,
}

// The pointers are only used from the layer thread, which owns the `Keymap`.
unsafe impl Send for Keymap {}

impl Keymap {
    /// Builds a keymap from the file descriptor `wl_keyboard.keymap` delivers (`size`
    /// bytes of text, NUL-terminated); `None` where libxkbcommon is missing or the
    /// keymap does not compile.
    pub(crate) fn from_fd(fd: OwnedFd, size: usize) -> Option<Self> {
        let xkb = xkbcommon_option()?;
        // SAFETY: the compositor promises `size` readable bytes in the descriptor; the
        // map is private and dropped at the end of this function.
        let map = unsafe {
            memmap2::MmapOptions::new()
                .len(size)
                .map_copy_read_only(&fd)
                .ok()?
        };
        let text = CStr::from_bytes_until_nul(&map).ok()?;
        // SAFETY: the calls follow xkbcommon's contract; null results are checked.
        unsafe {
            let context = (xkb.xkb_context_new)(xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            if context.is_null() {
                return None;
            }
            let keymap = (xkb.xkb_keymap_new_from_string)(
                context,
                text.as_ptr(),
                xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1,
                xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            if keymap.is_null() {
                (xkb.xkb_context_unref)(context);
                return None;
            }
            let state = (xkb.xkb_state_new)(keymap);
            if state.is_null() {
                (xkb.xkb_keymap_unref)(keymap);
                (xkb.xkb_context_unref)(context);
                return None;
            }
            let (compose_table, compose) = compose_for_locale(context);
            Some(Self {
                context,
                keymap,
                state,
                compose_table,
                compose,
            })
        }
    }

    /// Forgets a compose sequence under way: a dead key pressed before the focus moved must not
    /// combine with a key typed after it.
    pub(crate) fn reset_compose(&mut self) {
        if self.compose.is_null() {
            return;
        }
        if let Some(compose) = xkbcommon_compose_option() {
            // SAFETY: `compose` is a live compose state.
            unsafe { (compose.xkb_compose_state_reset)(self.compose) };
        }
    }

    /// `wl_keyboard.modifiers`: the depressed, latched and locked modifier masks and
    /// the layout group.
    pub(crate) fn update_mask(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if let Some(xkb) = xkbcommon_option() {
            // SAFETY: `state` is live for as long as `self`.
            unsafe {
                (xkb.xkb_state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
            }
        }
    }

    /// The keysym `code` (a Wayland key code) means now, with the modifiers down.
    pub(crate) fn keysym(&self, code: u32) -> u32 {
        let Some(xkb) = xkbcommon_option() else {
            return 0;
        };
        // SAFETY: `state` is live.
        unsafe { (xkb.xkb_state_key_get_one_sym)(self.state, code + EVDEV_OFFSET) }
    }

    /// The text `code` types now (empty for a key that types nothing).
    pub(crate) fn utf8(&self, code: u32) -> String {
        let Some(xkb) = xkbcommon_option() else {
            return String::new();
        };
        let mut buffer = [0 as c_char; 16];
        // SAFETY: `state` is live; the buffer's length is passed.
        let length = unsafe {
            (xkb.xkb_state_key_get_utf8)(
                self.state,
                code + EVDEV_OFFSET,
                buffer.as_mut_ptr(),
                buffer.len(),
            )
        };
        if length <= 0 {
            return String::new();
        }
        let bytes: Vec<u8> = buffer[..(length as usize).min(buffer.len() - 1)]
            .iter()
            .map(|&c| c as u8)
            .collect();
        String::from_utf8(bytes).unwrap_or_default()
    }

    /// What `code` types now, written by xkb straight into a [`SecretText`]: no `Vec`, no
    /// `String` and no 16-byte scratch buffer is made, so the only copy of the character this
    /// side holds is the carrier's own. Empty for a key that types nothing, or text that is not
    /// one clean UTF-8 string that fits.
    ///
    /// Dead keys and compose sequences work as they do in a text field: a key that starts or
    /// continues a sequence types nothing yet, the key that completes it types the composed
    /// character, and one that breaks it is swallowed (libxkbcommon's own rule). A repeat of a key
    /// while a sequence is under way types nothing and does not feed the sequence. `repeat` is
    /// whether this is a key-repeat tick, not a press.
    pub(crate) fn secret_text(&mut self, code: u32, repeat: bool) -> SecretText {
        let mut text = SecretText::new();
        let Some(xkb) = xkbcommon_option() else {
            return text;
        };
        if !self.compose.is_null()
            && let Some(compose) = xkbcommon_compose_option()
        {
            // SAFETY: `state` and `compose` are live; the status and feed calls take no other
            // pointers.
            let (accepted, status) = unsafe {
                if repeat
                    && (compose.xkb_compose_state_get_status)(self.compose)
                        != xkb_compose_status::XKB_COMPOSE_NOTHING
                {
                    return text;
                }
                let keysym = (xkb.xkb_state_key_get_one_sym)(self.state, code + EVDEV_OFFSET);
                let fed = (compose.xkb_compose_state_feed)(self.compose, keysym);
                (
                    fed == xkb_compose_feed_result::XKB_COMPOSE_FEED_ACCEPTED,
                    (compose.xkb_compose_state_get_status)(self.compose),
                )
            };
            if accepted {
                match status {
                    xkb_compose_status::XKB_COMPOSE_COMPOSING => return text,
                    xkb_compose_status::XKB_COMPOSE_CANCELLED => {
                        // SAFETY: `compose` is a live compose state.
                        unsafe { (compose.xkb_compose_state_reset)(self.compose) };
                        return text;
                    }
                    xkb_compose_status::XKB_COMPOSE_COMPOSED => {
                        text.fill_with(|bytes| {
                            // SAFETY: the state is live; the buffer's length is passed and xkb
                            // writes at most that many bytes (a NUL included).
                            let length = unsafe {
                                (compose.xkb_compose_state_get_utf8)(
                                    self.compose,
                                    bytes.as_mut_ptr().cast::<c_char>(),
                                    bytes.len(),
                                )
                            };
                            usize::try_from(length).unwrap_or(0)
                        });
                        // SAFETY: `compose` is a live compose state.
                        unsafe { (compose.xkb_compose_state_reset)(self.compose) };
                        return text;
                    }
                    xkb_compose_status::XKB_COMPOSE_NOTHING => {}
                }
            }
        }
        text.fill_with(|bytes| {
            // SAFETY: `state` is live; the buffer's length is passed, and xkb writes at most that
            // many bytes (a NUL included).
            let length = unsafe {
                (xkb.xkb_state_key_get_utf8)(
                    self.state,
                    code + EVDEV_OFFSET,
                    bytes.as_mut_ptr().cast::<c_char>(),
                    bytes.len(),
                )
            };
            usize::try_from(length).unwrap_or(0)
        });
        text
    }

    /// Whether holding `code` repeats it (a letter does, a modifier does not).
    pub(crate) fn repeats(&self, code: u32) -> bool {
        xkbcommon_option().is_some_and(|xkb| {
            // SAFETY: `keymap` is live.
            unsafe { (xkb.xkb_keymap_key_repeats)(self.keymap, code + EVDEV_OFFSET) != 0 }
        })
    }

    /// The modifier keys down now, as the engine's `Modifiers`.
    pub(crate) fn modifiers(&self) -> Modifiers {
        let Some(xkb) = xkbcommon_option() else {
            return Modifiers::default();
        };
        let active = |name: &[u8]| {
            // SAFETY: `state` is live; the names are NUL-terminated byte strings.
            unsafe {
                (xkb.xkb_state_mod_name_is_active)(
                    self.state,
                    name.as_ptr().cast(),
                    xkb_state_component::XKB_STATE_MODS_EFFECTIVE,
                ) > 0
            }
        };
        Modifiers {
            shift: active(XKB_MOD_NAME_SHIFT),
            ctrl: active(XKB_MOD_NAME_CTRL),
            alt: active(XKB_MOD_NAME_ALT),
            meta: active(XKB_MOD_NAME_LOGO),
        }
    }
}

/// The compose table for the user's locale (`LC_ALL`, `LC_CTYPE`, `LANG`, else `C`, the order
/// libxkbcommon's own examples use) and a state over it; both null when there is none.
///
/// # Safety
/// `context` is a live `xkb_context`.
unsafe fn compose_for_locale(
    context: *mut xkb_context,
) -> (*mut xkb_compose_table, *mut xkb_compose_state) {
    let none = (std::ptr::null_mut(), std::ptr::null_mut());
    let Some(compose) = xkbcommon_compose_option() else {
        return none;
    };
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "C".to_string());
    let Ok(locale) = std::ffi::CString::new(locale) else {
        return none;
    };
    // SAFETY: the context is live; the locale is NUL-terminated.
    unsafe {
        let table = (compose.xkb_compose_table_new_from_locale)(
            context,
            locale.as_ptr(),
            xkb_compose_compile_flags::XKB_COMPOSE_COMPILE_NO_FLAGS,
        );
        if table.is_null() {
            return none;
        }
        let state = (compose.xkb_compose_state_new)(
            table,
            xkb_compose_state_flags::XKB_COMPOSE_STATE_NO_FLAGS,
        );
        if state.is_null() {
            (compose.xkb_compose_table_unref)(table);
            return none;
        }
        (table, state)
    }
}

impl Drop for Keymap {
    fn drop(&mut self) {
        if !self.compose.is_null()
            && let Some(compose) = xkbcommon_compose_option()
        {
            // SAFETY: each pointer was made by xkbcommon and is released once.
            unsafe {
                (compose.xkb_compose_state_unref)(self.compose);
                (compose.xkb_compose_table_unref)(self.compose_table);
            }
        }
        if let Some(xkb) = xkbcommon_option() {
            // SAFETY: each pointer was made by xkbcommon and is released once.
            unsafe {
                (xkb.xkb_state_unref)(self.state);
                (xkb.xkb_keymap_unref)(self.keymap);
                (xkb.xkb_context_unref)(self.context);
            }
        }
    }
}

/// The name `InputEvent::Key` carries for a keysym (see `key_name` for `winit`'s keys):
/// a named key in lowercase snake case (`arrow_left`, `f5`), or the character it types.
pub(crate) fn key_name(keysym: u32, text: &str) -> Option<String> {
    if let Some(named) = named_key(keysym) {
        return Some(named);
    }
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Some(text.to_string()),
        // A letter pressed with Ctrl makes a control character, which is no name: the key's own
        // character names it, as `winit`'s `logical_key` does (Ctrl+Z is "z", Ctrl+Shift+Z "Z"), so
        // `key_down` (and its `prevent_default()`) is the same on both paths.
        (Some(_), None) => u8::try_from(keysym)
            .ok()
            .filter(|b| b.is_ascii_graphic())
            .map(|b| char::from(b).to_string()),
        _ => None,
    }
}

/// The name of a key that is not a character: lowercase snake case, `arrow_left`, `f5`.
/// `space` is among them for the general path (a lock surface treats it as the character it is).
pub(crate) fn named_key(keysym: u32) -> Option<String> {
    use xkbcommon_dl::keysyms as k;
    let named = match keysym {
        k::Return | k::KP_Enter | k::ISO_Enter => "enter",
        k::Tab | k::ISO_Left_Tab => "tab",
        k::space => "space",
        k::Escape => "escape",
        k::BackSpace => "backspace",
        k::Delete | k::KP_Delete => "delete",
        k::Insert | k::KP_Insert => "insert",
        k::Left | k::KP_Left => "arrow_left",
        k::Right | k::KP_Right => "arrow_right",
        k::Up | k::KP_Up => "arrow_up",
        k::Down | k::KP_Down => "arrow_down",
        k::Home | k::KP_Home => "home",
        k::End | k::KP_End => "end",
        k::Page_Up | k::KP_Page_Up => "page_up",
        k::Page_Down | k::KP_Page_Down => "page_down",
        k::Shift_L | k::Shift_R => "shift",
        k::Control_L | k::Control_R => "control",
        k::Alt_L | k::Alt_R => "alt",
        k::Super_L | k::Super_R | k::Meta_L | k::Meta_R => "super",
        k::Caps_Lock => "caps_lock",
        k::Num_Lock => "num_lock",
        k::Scroll_Lock => "scroll_lock",
        k::Menu => "context_menu",
        k::Print => "print_screen",
        k::Pause => "pause",
        k::F1..=k::F24 => return Some(format!("f{}", keysym - k::F1 + 1)),
        _ => "",
    };
    (!named.is_empty()).then(|| named.to_string())
}

/// The engine's own small key vocabulary (`engine_core::Key`) for a keysym.
pub(crate) fn engine_key(keysym: u32) -> Option<engine_core::Key> {
    use engine_core::Key;
    use xkbcommon_dl::keysyms as k;
    Some(match keysym {
        k::Tab | k::ISO_Left_Tab => Key::Tab,
        k::Return | k::KP_Enter | k::ISO_Enter => Key::Enter,
        k::space => Key::Space,
        k::Escape => Key::Escape,
        k::BackSpace => Key::Backspace,
        k::Delete | k::KP_Delete => Key::Delete,
        k::Left | k::KP_Left => Key::ArrowLeft,
        k::Right | k::KP_Right => Key::ArrowRight,
        k::Up | k::KP_Up => Key::ArrowUp,
        k::Down | k::KP_Down => Key::ArrowDown,
        k::Home | k::KP_Home => Key::Home,
        k::End | k::KP_End => Key::End,
        k::Page_Up | k::KP_Page_Up => Key::PageUp,
        k::Page_Down | k::KP_Page_Down => Key::PageDown,
        k::Insert | k::KP_Insert => Key::Insert,
        _ => return None,
    })
}

/// The engine events one key press or release on a layer surface produces, in order, as the
/// `winit` path produces them for a window: the named key (`InputEvent::Key`), then the engine's
/// own narrow key (`KeyPressed` or `KeyReleased`, with Shift) or, for Ctrl plus a letter, the
/// clipboard or control shortcut, or, for a character, its text -- but no text for a chord with
/// Ctrl, Alt or Meta held. Ctrl itself reaches the tree as `ModifiersChanged`, not here, so
/// Ctrl+Backspace is a `KeyPressed` Backspace with Ctrl held.
pub(crate) fn key_events(
    keysym: u32,
    text: &str,
    modifiers: Modifiers,
    pressed: bool,
    repeat: bool,
) -> Vec<engine_core::InputEvent> {
    use engine_core::InputEvent;
    let shift = modifiers.shift;
    let mut events = Vec::new();
    if let Some(name) = key_name(keysym, text) {
        events.push(InputEvent::Key {
            name,
            pressed,
            repeat,
        });
    }
    if let Some(key) = engine_key(keysym) {
        events.push(if pressed {
            InputEvent::KeyPressed { key, shift }
        } else {
            InputEvent::KeyReleased { key, shift }
        });
    } else if pressed
        && modifiers.ctrl
        && let Some(letter) = ascii_letter(keysym)
        && let Some(event) = engine_core::ctrl_shortcut(letter, shift)
    {
        events.push(event);
    } else if pressed
        && modifiers.types_text()
        && !text.is_empty()
        && !text.chars().any(char::is_control)
    {
        events.push(InputEvent::TextInput(text.to_string()));
    }
    events
}

/// The name `InputEvent::Key` has for a key pressed on a session-lock surface that types a
/// character (a letter, a digit, a space, a chord's letter): this, never the character.
pub(crate) const LOCK_CHARACTER_KEY: &str = "character";

/// The engine events one key press or release on a session-lock surface produces: named keys as
/// on any layer surface, and for a key that types a character the one name `character`. No
/// text: no `TextInput`, no clipboard or control shortcut, no narrow key for the space bar, no
/// `String` holding the character. What the key types travels separately, in the `SecretText`
/// the caller makes (and drops unless a `secret_input` has focus).
pub(crate) fn lock_key_events(
    keysym: u32,
    modifiers: Modifiers,
    pressed: bool,
    repeat: bool,
) -> Vec<engine_core::InputEvent> {
    use engine_core::InputEvent;
    let shift = modifiers.shift;
    let named = named_key(keysym).filter(|name| name != "space");
    let mut events = Vec::new();
    match named {
        Some(name) => events.push(InputEvent::Key {
            name,
            pressed,
            repeat,
        }),
        // A key that is not a named one is a character key (or a key nothing names, like a dead
        // key, which reports the same: it types nothing, and that must not be told apart).
        None => events.push(InputEvent::Key {
            name: LOCK_CHARACTER_KEY.to_string(),
            pressed,
            repeat,
        }),
    }
    if let Some(key) = engine_key(keysym).filter(|key| *key != engine_core::Key::Space) {
        events.push(if pressed {
            InputEvent::KeyPressed { key, shift }
        } else {
            InputEvent::KeyReleased { key, shift }
        });
    }
    events
}

fn ascii_letter(keysym: u32) -> Option<char> {
    u8::try_from(keysym)
        .ok()
        .map(char::from)
        .filter(char::is_ascii_alphabetic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xkbcommon_dl::keysyms as k;

    #[test]
    fn named_keys_have_the_winit_path_names() {
        assert_eq!(key_name(k::Left, "").as_deref(), Some("arrow_left"));
        assert_eq!(key_name(k::Return, "\r").as_deref(), Some("enter"));
        assert_eq!(
            key_name(k::BackSpace, "\u{8}").as_deref(),
            Some("backspace")
        );
        assert_eq!(key_name(k::F5, "").as_deref(), Some("f5"));
        assert_eq!(key_name(k::F12, "").as_deref(), Some("f12"));
        assert_eq!(key_name(k::Page_Down, "").as_deref(), Some("page_down"));
    }

    #[test]
    fn a_character_key_is_named_by_what_it_types_and_a_silent_key_has_no_name() {
        assert_eq!(key_name(k::a, "a").as_deref(), Some("a"));
        assert_eq!(key_name(k::A, "A").as_deref(), Some("A"));
        assert_eq!(key_name(0, ""), None);
        // A control character is not a name; what Ctrl made of a letter is named by the key itself.
        assert_eq!(key_name(k::c, "\u{3}").as_deref(), Some("c"));
        assert_eq!(key_name(k::C, "\u{3}").as_deref(), Some("C"));
        assert_eq!(key_name(0, "\u{3}"), None);
    }

    #[test]
    fn the_engines_key_vocabulary_is_the_same_small_set() {
        use engine_core::Key;
        assert_eq!(engine_key(k::Left), Some(Key::ArrowLeft));
        assert_eq!(engine_key(k::Return), Some(Key::Enter));
        assert_eq!(engine_key(k::KP_Enter), Some(Key::Enter));
        assert_eq!(engine_key(k::a), None);
        assert_eq!(engine_key(k::F5), None);
    }

    #[test]
    fn backspace_and_the_delete_keys_map_to_the_engines_keys() {
        use engine_core::Key;
        assert_eq!(engine_key(k::BackSpace), Some(Key::Backspace));
        assert_eq!(engine_key(k::Delete), Some(Key::Delete));
        assert_eq!(engine_key(k::KP_Delete), Some(Key::Delete));
    }

    /// 0.6.18: Alt plus an arrow moves the focused row of a `reorderable` list. The tree reads it
    /// from the `KeyPressed` arrow and the Alt the window reports as `ModifiersChanged`
    /// (`Tree::reorder_key`, tested through `Tree::dispatch`), the same pair a window's winit path
    /// sends: the layer surface sends the named key and the arrow, never text for the chord.
    #[test]
    fn alt_and_an_arrow_are_the_named_key_and_the_arrow_press_with_no_text() {
        use engine_core::{InputEvent, Key};
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        for (keysym, name, key) in [
            (k::Up, "arrow_up", Key::ArrowUp),
            (k::Down, "arrow_down", Key::ArrowDown),
            (k::Left, "arrow_left", Key::ArrowLeft),
            (k::Right, "arrow_right", Key::ArrowRight),
        ] {
            assert_eq!(
                key_events(keysym, "", alt, true, false),
                vec![
                    InputEvent::Key {
                        name: name.to_string(),
                        pressed: true,
                        repeat: false
                    },
                    InputEvent::KeyPressed { key, shift: false },
                ],
                "Alt+{name}"
            );
        }
    }

    #[test]
    fn ctrl_backspace_and_ctrl_delete_are_a_key_press_and_no_text_as_on_a_window() {
        use engine_core::{InputEvent, Key};
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        // The text xkbcommon gives for BackSpace is the control character; Delete gives 0x7f.
        for (keysym, text, name, key) in [
            (k::BackSpace, "\u{8}", "backspace", Key::Backspace),
            (k::Delete, "\u{7f}", "delete", Key::Delete),
            (k::KP_Delete, "\u{7f}", "delete", Key::Delete),
        ] {
            assert_eq!(
                key_events(keysym, text, ctrl, true, false),
                vec![
                    InputEvent::Key {
                        name: name.to_string(),
                        pressed: true,
                        repeat: false
                    },
                    InputEvent::KeyPressed { key, shift: false },
                ],
                "{name} with Ctrl: the key, no text"
            );
        }
        // Shift is carried (Shift+Backspace stays a plain Backspace for the tree); a repeat and a
        // release keep the key.
        let both = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            key_events(k::BackSpace, "\u{8}", both, true, true),
            vec![
                InputEvent::Key {
                    name: "backspace".to_string(),
                    pressed: true,
                    repeat: true
                },
                InputEvent::KeyPressed {
                    key: Key::Backspace,
                    shift: true
                },
            ]
        );
        assert_eq!(
            key_events(k::Delete, "\u{7f}", ctrl, false, false).last(),
            Some(&InputEvent::KeyReleased {
                key: Key::Delete,
                shift: false
            })
        );
    }

    /// A `key_down` listener's `prevent_default()` drops what the same press produces *after* the
    /// named key, so the layer path must send the named key first, then at most one more event: the
    /// engine's key, the shortcut or the text (as the winit path does).
    #[test]
    fn the_named_key_comes_first_and_one_event_follows_it() {
        use engine_core::InputEvent;
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for (keysym, text, modifiers) in [
            (k::BackSpace, "\u{8}", Modifiers::default()),
            (k::BackSpace, "\u{8}", ctrl),
            (k::Tab, "\t", Modifiers::default()),
            (k::a, "a", Modifiers::default()),
            (k::z, "\u{1a}", ctrl),
            (k::v, "\u{16}", ctrl),
        ] {
            let events = key_events(keysym, text, modifiers, true, false);
            assert!(
                matches!(events.first(), Some(InputEvent::Key { pressed: true, .. })),
                "{keysym:#x}: {events:?}"
            );
            assert_eq!(events.len(), 2, "{keysym:#x}: {events:?}");
        }
    }

    fn named(name: &str) -> engine_core::InputEvent {
        engine_core::InputEvent::Key {
            name: name.to_string(),
            pressed: true,
            repeat: false,
        }
    }

    /// What each kind of chord sends on this path, so a `key_down` listener (and its
    /// `prevent_default()`) sees what it sees on a window.
    #[test]
    fn chords_send_the_named_key_then_their_one_event() {
        use engine_core::{InputEvent, Key};
        let mods = |ctrl, shift, alt| Modifiers {
            ctrl,
            shift,
            alt,
            ..Modifiers::default()
        };
        // Ctrl+Shift+C is a terminal's copy, Ctrl+Shift+Z a redo: named by the shifted letter.
        assert_eq!(
            key_events(k::C, "\u{3}", mods(true, true, false), true, false),
            vec![named("C"), InputEvent::TerminalCopyRequested]
        );
        assert_eq!(
            key_events(k::Z, "\u{1a}", mods(true, true, false), true, false),
            vec![named("Z"), InputEvent::ControlChar('z')]
        );
        // With Caps Lock the keysym is the capital while Shift is up: key "C", shift false.
        assert_eq!(
            key_events(k::C, "\u{3}", mods(true, false, false), true, false),
            vec![named("C"), InputEvent::Copy]
        );
        // Ctrl+[ is named by its character and is no letter shortcut.
        assert_eq!(
            key_events(
                k::bracketleft,
                "\u{1b}",
                mods(true, false, false),
                true,
                false
            ),
            vec![named("[")]
        );
        // Ctrl+Shift+Escape: the same as before.
        assert_eq!(
            key_events(k::Escape, "\u{1b}", mods(true, true, false), true, false),
            vec![
                named("escape"),
                InputEvent::KeyPressed {
                    key: Key::Escape,
                    shift: true
                }
            ]
        );
        // Alt alone types no text; Ctrl+Alt still is the Ctrl shortcut, as on a window.
        assert_eq!(
            key_events(k::a, "a", mods(false, false, true), true, false),
            vec![named("a")]
        );
        assert_eq!(
            key_events(k::a, "\u{1}", mods(true, false, true), true, false),
            vec![named("a"), InputEvent::ControlChar('a')]
        );
        // AltGr is a third-level shift, no modifier here: its character types.
        assert_eq!(
            key_events(k::q, "@", Modifiers::default(), true, false),
            vec![named("@"), InputEvent::TextInput("@".to_string())]
        );
    }

    #[test]
    fn a_chord_with_ctrl_types_no_text_and_a_plain_character_does() {
        use engine_core::InputEvent;
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert!(
            !key_events(k::bracketleft, "[", ctrl, true, false)
                .iter()
                .any(|e| matches!(e, InputEvent::TextInput(_)))
        );
        assert!(
            key_events(k::a, "a", Modifiers::default(), true, false)
                .contains(&InputEvent::TextInput("a".to_string()))
        );
    }

    /// Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y on a layer surface produce what the winit path produces
    /// (`ctrl_shortcut`'s `ControlChar`, no text), in the same order, so the engine's undo and redo
    /// shortcut (bound on `ControlChar('z' | 'y')`, Shift read from the modifiers, which the layer
    /// sends as `ModifiersChanged` first) runs for a layer exactly as for a window.
    #[test]
    fn ctrl_z_ctrl_shift_z_and_ctrl_y_are_the_same_control_chars_as_on_a_window() {
        use engine_core::InputEvent;
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        // xkbcommon gives the lower-case keysym without Shift and the upper-case one with it; the
        // text of a Ctrl chord is a control character.
        for (keysym, text, mods, letter, name) in [
            (k::z, "\u{1a}", ctrl, 'z', "z"),
            (k::Z, "\u{1a}", ctrl_shift, 'z', "Z"),
            (k::y, "\u{19}", ctrl, 'y', "y"),
        ] {
            let events = key_events(keysym, text, mods, true, false);
            let shortcut = engine_core::ctrl_shortcut(letter, mods.shift).unwrap();
            assert_eq!(
                shortcut,
                InputEvent::ControlChar(letter),
                "the window path's event"
            );
            assert_eq!(events.last(), Some(&shortcut), "{name}: the shortcut, last");
            assert!(
                !events.iter().any(|e| matches!(e, InputEvent::TextInput(_))),
                "{name}: no text"
            );
            // A release is no shortcut.
            let released = key_events(keysym, text, mods, false, false);
            assert!(!released.contains(&shortcut), "{name}: not on release");
        }
    }

    /// A keymap of four keys (a, e, a dead acute accent and the space bar) and a compose file with
    /// two sequences, read through `XCOMPOSEFILE`: dead keys and compose sequences type on a lock
    /// surface's carrier. Skips where libxkbcommon is not installed, unless `TESS_RE_CI` is set.
    #[test]
    fn dead_keys_and_compose_sequences_type_through_the_secret_carrier() {
        use std::io::Write;
        const KEYMAP: &str = r#"xkb_keymap {
  xkb_keycodes "k" { minimum = 8; maximum = 255; <AE01> = 10; <AD03> = 26; <AC01> = 38; <SPCE> = 65; };
  xkb_types "t" { virtual_modifiers NumLock; type "ONE_LEVEL" { modifiers = none; map[none] = Level1; }; };
  xkb_compat "c" { };
  xkb_symbols "s" {
    key <AE01> { [ dead_acute ] };
    key <AD03> { [ e ] };
    key <AC01> { [ a ] };
    key <SPCE> { [ space ] };
  };
};
"#;
        const COMPOSE: &str =
            "<dead_acute> <e> : \"\u{e9}\" eacute\n<dead_acute> <space> : \"'\" apostrophe\n";
        const DEAD: u32 = 2; // evdev codes: `1`, `e`, `a`, space
        const E: u32 = 18;
        const A: u32 = 30;
        const SPACE: u32 = 57;
        let dir = std::env::temp_dir().join(format!("tre-compose-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let compose_path = dir.join("Compose");
        std::fs::write(&compose_path, COMPOSE).unwrap();
        let keymap_path = dir.join("keymap.xkb");
        let mut file = std::fs::File::create(&keymap_path).unwrap();
        file.write_all(KEYMAP.as_bytes()).unwrap();
        file.write_all(&[0]).unwrap();
        drop(file);
        // SAFETY: this is the only test that sets this variable, before the keymap reads it.
        unsafe { std::env::set_var("XCOMPOSEFILE", &compose_path) };
        let fd = std::os::fd::OwnedFd::from(std::fs::File::open(&keymap_path).unwrap());
        let size = KEYMAP.len() + 1;
        let Some(mut keymap) = Keymap::from_fd(fd, size) else {
            assert!(
                std::env::var_os("TESS_RE_CI").is_none(),
                "TESS_RE_CI is set and libxkbcommon (or its keymap compiler) is missing"
            );
            eprintln!("SKIP: libxkbcommon is not available");
            return;
        };
        let typed = |keymap: &mut Keymap, code: u32, repeat: bool| {
            String::from_utf8_lossy(keymap.secret_text(code, repeat).as_bytes()).into_owned()
        };
        assert_eq!(typed(&mut keymap, A, false), "a");
        // A dead key types nothing yet; the next key completes the sequence.
        assert_eq!(typed(&mut keymap, DEAD, false), "");
        assert_eq!(typed(&mut keymap, E, false), "\u{e9}");
        // The sequence is over: the next key is plain again.
        assert_eq!(typed(&mut keymap, E, false), "e");
        // Dead key then space types the accent itself.
        assert_eq!(typed(&mut keymap, DEAD, false), "");
        assert_eq!(typed(&mut keymap, SPACE, false), "'");
        // A repeat tick while a sequence is under way is ignored: it neither types nor cancels.
        assert_eq!(typed(&mut keymap, DEAD, false), "");
        assert_eq!(typed(&mut keymap, DEAD, true), "");
        assert_eq!(typed(&mut keymap, E, false), "\u{e9}");
        // A key that breaks a sequence is swallowed, and the next one is plain.
        assert_eq!(typed(&mut keymap, DEAD, false), "");
        assert_eq!(typed(&mut keymap, A, false), "");
        assert_eq!(typed(&mut keymap, A, false), "a");
        // Focus moving forgets a half-typed sequence.
        assert_eq!(typed(&mut keymap, DEAD, false), "");
        keymap.reset_compose();
        assert_eq!(typed(&mut keymap, E, false), "e");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A key pressed on a session-lock surface is never named by what it types and never makes
    /// text: not a letter, a digit, a symbol, the space bar, a Ctrl chord or a capital.
    #[test]
    fn a_lock_surface_hears_named_keys_and_the_word_character_and_never_text() {
        use engine_core::{InputEvent, Key};
        let none = Modifiers::default();
        let ctrl = Modifiers { ctrl: true, ..none };
        let shift = Modifiers {
            shift: true,
            ..none
        };
        let word = |pressed: bool, repeat: bool| InputEvent::Key {
            name: LOCK_CHARACTER_KEY.to_string(),
            pressed,
            repeat,
        };
        for (keysym, mods) in [
            (k::a, none),
            (k::A, shift),
            (0x31, none),
            (0x40, none),
            (k::bracketleft, ctrl),
            (k::z, ctrl),
            (0xe9, none),
            (k::space, none),
            (k::space, ctrl),
        ] {
            for (pressed, repeat) in [(true, false), (true, true), (false, false)] {
                assert_eq!(
                    lock_key_events(keysym, mods, pressed, repeat),
                    vec![word(pressed, repeat)],
                    "keysym {keysym:#x}"
                );
            }
        }
        // Named keys keep their names and their narrow keys.
        let named = |name: &str| InputEvent::Key {
            name: name.to_string(),
            pressed: true,
            repeat: false,
        };
        assert_eq!(
            lock_key_events(k::BackSpace, none, true, false),
            vec![
                named("backspace"),
                InputEvent::KeyPressed {
                    key: Key::Backspace,
                    shift: false
                }
            ]
        );
        assert_eq!(
            lock_key_events(k::Return, none, true, false),
            vec![
                named("enter"),
                InputEvent::KeyPressed {
                    key: Key::Enter,
                    shift: false
                }
            ]
        );
        assert_eq!(
            lock_key_events(k::Caps_Lock, none, true, false),
            vec![named("caps_lock")]
        );
        assert_eq!(
            lock_key_events(k::Left, none, true, false)[0],
            named("arrow_left")
        );
        // Nothing a lock surface hears can be a character or text, for any keysym at all.
        for keysym in 0..0x3000u32 {
            for mods in [none, ctrl, shift] {
                for event in lock_key_events(keysym, mods, true, false) {
                    match event {
                        InputEvent::Key { name, .. } => assert!(
                            name == LOCK_CHARACTER_KEY
                                || named_key(keysym).as_deref() == Some(&name),
                            "keysym {keysym:#x} named {name:?}"
                        ),
                        InputEvent::KeyPressed { key, .. } => assert_ne!(key, Key::Space),
                        other => panic!("keysym {keysym:#x}: {other:?}"),
                    }
                }
            }
        }
    }
}
