//! An opt-in raw keyboard log, for finding out what the OS and `winit` really deliver
//! (a chord that never arrives with its modifier, a key that turns into text, ...).
//!
//! Set `TESS_RE_KEYLOG` to a file path before the app starts: one JSON line is appended
//! for every raw keyboard event and every modifiers change of a `winit` window, flushed
//! per line. Unset (the default), nothing is formatted or written: the variable is read
//! once, and each event only checks an `Option`.
//!
//! A `key` line has `mono` (seconds on `CLOCK_MONOTONIC`, the clock of Python's
//! `time.monotonic()` on Linux), `ev`, `state` (`pressed`/`released`), `repeat`,
//! `logical`, `physical`, `text`, `text_all_mods`, `key_no_mods` (the last three `null`
//! where the platform has none), `mods` (`shift`, `ctrl`, `alt`, `meta`: the window's
//! modifiers at that moment) and `sent` (the kinds of `InputEvent` the engine forwarded
//! for the key; empty when it swallowed it). A `mods` line has `mono`, `ev` and `mods`.
//! The log holds the keys typed, which is its purpose: enable it only for a diagnosis.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};

use engine_core::Modifiers;

/// The log file, opened once; `None` when `TESS_RE_KEYLOG` is unset or cannot be opened.
pub(crate) fn sink() -> Option<&'static Mutex<File>> {
    static SINK: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    SINK.get_or_init(|| {
        let path = std::env::var_os("TESS_RE_KEYLOG").filter(|p| !p.is_empty())?;
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => Some(Mutex::new(file)),
            Err(error) => {
                eprintln!("TESS_RE_KEYLOG: cannot open {path:?}: {error}");
                None
            }
        }
    })
    .as_ref()
}

/// Appends `line` and a newline to the log and flushes. A write error is ignored: a
/// diagnostic must not take the app down.
pub(crate) fn write_line(sink: &Mutex<File>, line: &str) {
    if let Ok(mut file) = sink.lock() {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

/// Seconds on `CLOCK_MONOTONIC`, the clock of Python's `time.monotonic()`.
#[cfg(unix)]
pub(crate) fn monotonic_seconds() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec for the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}

/// Elsewhere there is no shared clock to name: seconds since the first call.
#[cfg(not(unix))]
pub(crate) fn monotonic_seconds() -> f64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// The name of an `InputEvent` variant: its `Debug` text up to the first field.
pub(crate) fn kind(event: &engine_core::InputEvent) -> String {
    let text = format!("{event:?}");
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(text.len());
    text[..end].to_string()
}

/// One raw key event, as the `key` line writes it.
pub(crate) struct KeyRecord<'a> {
    pub mono: f64,
    pub pressed: bool,
    pub repeat: bool,
    pub logical: &'a str,
    pub physical: &'a str,
    pub text: Option<&'a str>,
    pub text_all_mods: Option<&'a str>,
    pub key_no_mods: Option<&'a str>,
    pub mods: Modifiers,
    pub sent: &'a [String],
}

/// `s` as a JSON string literal.
fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_opt(out: &mut String, s: Option<&str>) {
    match s {
        Some(s) => json_str(out, s),
        None => out.push_str("null"),
    }
}

fn mods_object(mods: Modifiers) -> String {
    format!(
        "{{\"shift\":{},\"ctrl\":{},\"alt\":{},\"meta\":{}}}",
        mods.shift, mods.ctrl, mods.alt, mods.meta
    )
}

/// The `key` line for one raw keyboard event (no trailing newline).
pub(crate) fn key_line(r: &KeyRecord<'_>) -> String {
    let mut out = format!("{{\"mono\":{:.6},\"ev\":\"key\",\"state\":", r.mono);
    out.push_str(if r.pressed {
        "\"pressed\""
    } else {
        "\"released\""
    });
    out.push_str(&format!(",\"repeat\":{},\"logical\":", r.repeat));
    json_str(&mut out, r.logical);
    out.push_str(",\"physical\":");
    json_str(&mut out, r.physical);
    out.push_str(",\"text\":");
    json_opt(&mut out, r.text);
    out.push_str(",\"text_all_mods\":");
    json_opt(&mut out, r.text_all_mods);
    out.push_str(",\"key_no_mods\":");
    json_opt(&mut out, r.key_no_mods);
    out.push_str(",\"mods\":");
    out.push_str(&mods_object(r.mods));
    out.push_str(",\"sent\":[");
    for (i, kind) in r.sent.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json_str(&mut out, kind);
    }
    out.push_str("]}");
    out
}

/// The `mods` line for a modifiers change (no trailing newline).
pub(crate) fn mods_line(mono: f64, mods: Modifiers) -> String {
    format!(
        "{{\"mono\":{mono:.6},\"ev\":\"mods\",\"mods\":{}}}",
        mods_object(mods)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_line_names_every_field_and_escapes_text() {
        let sent = vec!["Key".to_string(), "KeyPressed".to_string()];
        let line = key_line(&KeyRecord {
            mono: 12.5,
            pressed: true,
            repeat: false,
            logical: "Named(Backspace)",
            physical: "Code(Backspace)",
            text: Some("\u{8}"),
            text_all_mods: None,
            key_no_mods: Some("Named(Backspace)"),
            mods: Modifiers {
                shift: false,
                ctrl: true,
                alt: false,
                meta: false,
            },
            sent: &sent,
        });
        assert_eq!(
            line,
            "{\"mono\":12.500000,\"ev\":\"key\",\"state\":\"pressed\",\"repeat\":false,\
             \"logical\":\"Named(Backspace)\",\"physical\":\"Code(Backspace)\",\
             \"text\":\"\\u0008\",\"text_all_mods\":null,\"key_no_mods\":\"Named(Backspace)\",\
             \"mods\":{\"shift\":false,\"ctrl\":true,\"alt\":false,\"meta\":false},\
             \"sent\":[\"Key\",\"KeyPressed\"]}"
        );
    }

    #[test]
    fn quotes_and_backslashes_are_escaped_and_an_empty_sent_list_is_empty() {
        let line = key_line(&KeyRecord {
            mono: 0.0,
            pressed: false,
            repeat: true,
            logical: "Character(\"\\\")",
            physical: "x",
            text: None,
            text_all_mods: None,
            key_no_mods: None,
            mods: Modifiers::default(),
            sent: &[],
        });
        assert!(
            line.contains("\"state\":\"released\",\"repeat\":true"),
            "{line}"
        );
        assert!(
            line.contains("\"logical\":\"Character(\\\"\\\\\\\")\""),
            "{line}"
        );
        assert!(line.ends_with("\"sent\":[]}"), "{line}");
    }

    #[test]
    fn a_mods_line_carries_the_new_state() {
        let line = mods_line(
            3.25,
            Modifiers {
                shift: true,
                ctrl: false,
                alt: false,
                meta: true,
            },
        );
        assert_eq!(
            line,
            "{\"mono\":3.250000,\"ev\":\"mods\",\"mods\":{\"shift\":true,\"ctrl\":false,\"alt\":false,\"meta\":true}}"
        );
    }

    #[test]
    fn kind_is_the_variant_name() {
        use engine_core::InputEvent;
        assert_eq!(kind(&InputEvent::TextInput("x".into())), "TextInput");
        assert_eq!(kind(&InputEvent::Copy), "Copy");
        assert_eq!(
            kind(&InputEvent::Key {
                name: "a".into(),
                pressed: true,
                repeat: false
            }),
            "Key"
        );
    }
}
