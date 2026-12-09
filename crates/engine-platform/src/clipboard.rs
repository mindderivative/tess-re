//! The clipboard's rules, apart from any compositor: what an app may put on it, how big, how
//! many formats, and how a change is told to the app. The Wayland side that applies them is
//! `clipboard_host` (Linux only).
//!
//! **Privacy rules, kept in this module and its host so a security review finds them in one
//! place:**
//!
//! * A change carries the offered MIME types only ([`ClipboardChange`] has no data field), so
//!   the app can look at them (`x-kde-passwordManagerHint`) before it reads anything.
//! * Nothing here, nor in the host, logs clipboard bytes or puts them in an error, a panic
//!   message or a `Debug` output ([`Payload`]'s `Debug` prints MIME types and sizes only).
//! * Every size is capped: [`MAX_BYTES`] for a read and for all of a write, [`MAX_WRITE_ITEMS`]
//!   formats per write, [`MAX_MIME_LEN`] per format name, [`MAX_OFFERED_MIMES`] per offer heard.
//! * A write may only offer the formats in [`allowed_write_mime`].

use std::sync::Arc;
use std::time::Duration;

/// The most bytes one read returns and one write holds in all its formats together (64 MiB).
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// The most formats one write offers.
pub const MAX_WRITE_ITEMS: usize = 8;
/// The longest MIME type name kept, in bytes. Longer names an offer lists are ignored.
pub const MAX_MIME_LEN: usize = 255;
/// The most formats kept from one offer heard from the compositor; the rest are ignored.
pub const MAX_OFFERED_MIMES: usize = 64;
/// How long a read waits for the data when the caller names no time.
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_millis(500);
/// The longest a read may be asked to wait.
pub const MAX_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// The format a password manager sets (value `secret`) so clipboard managers and history tools
/// skip an entry. The engine only offers it; the app decides what to mark.
pub const PASSWORD_HINT_MIME: &str = "x-kde-passwordManagerHint";

/// The formats a write may offer; anything else is refused.
const WRITE_ALLOWLIST: [&str; 5] = [
    "image/png",
    "text/plain;charset=utf-8",
    "text/plain",
    "text/uri-list",
    PASSWORD_HINT_MIME,
];

/// The allowlisted spelling of `mime` (compared ASCII case-insensitively, no trimming), or
/// `None` when a write may not offer it. The returned spelling, not the caller's, goes on the
/// wire.
pub fn allowed_write_mime(mime: &str) -> Option<&'static str> {
    WRITE_ALLOWLIST
        .iter()
        .copied()
        .find(|allowed| allowed.eq_ignore_ascii_case(mime))
}

/// Why a write was refused. Carries nothing from the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteRefusal {
    /// No formats: use `clear` to empty the clipboard.
    NoItems,
    /// More than [`MAX_WRITE_ITEMS`] formats.
    TooManyItems,
    /// A format outside [`allowed_write_mime`].
    MimeNotAllowed,
    /// The same format twice.
    DuplicateMime,
    /// All formats together exceed [`MAX_BYTES`].
    TooLarge,
    /// [`PASSWORD_HINT_MIME`] with a value other than `secret`.
    BadHint,
}

/// The only value [`PASSWORD_HINT_MIME`] may carry (the KDE convention).
pub const PASSWORD_HINT_VALUE: &[u8] = b"secret";

/// Whether `data` is acceptable as the value of `mime`: any value, except that the password
/// hint must be exactly `secret`.
pub fn hint_value_ok(mime: &str, data: &[u8]) -> bool {
    !mime.eq_ignore_ascii_case(PASSWORD_HINT_MIME) || data == PASSWORD_HINT_VALUE
}

/// Checks a write from the format names and data sizes alone (so a caller can refuse before it
/// copies any data). Returns each format's allowlisted spelling, in order.
pub fn check_write<'a>(
    items: impl IntoIterator<Item = (&'a str, usize)>,
) -> Result<Vec<&'static str>, WriteRefusal> {
    let mut items = items.into_iter();
    // One more than the cap is enough to know: a hostile caller's long iterator is not walked.
    let items: Vec<(&'a str, usize)> = items.by_ref().take(MAX_WRITE_ITEMS + 1).collect();
    if items.len() > MAX_WRITE_ITEMS {
        return Err(WriteRefusal::TooManyItems);
    }
    let mut mimes: Vec<&'static str> = Vec::new();
    let mut total: usize = 0;
    for (mime, len) in items {
        let canonical = allowed_write_mime(mime).ok_or(WriteRefusal::MimeNotAllowed)?;
        if mimes.contains(&canonical) {
            return Err(WriteRefusal::DuplicateMime);
        }
        total = total.saturating_add(len);
        if total > MAX_BYTES {
            return Err(WriteRefusal::TooLarge);
        }
        mimes.push(canonical);
    }
    if mimes.is_empty() {
        return Err(WriteRefusal::NoItems);
    }
    Ok(mimes)
}

/// What a write offers: each allowlisted format with its bytes. Immutable once made. Each
/// format's bytes are shared separately, so a transfer in flight holds only the one it serves.
pub struct Payload {
    items: Vec<(&'static str, Arc<Vec<u8>>)>,
}

impl Payload {
    /// Checks `items` with [`check_write`] and keeps them.
    pub fn new(items: Vec<(String, Vec<u8>)>) -> Result<Self, WriteRefusal> {
        let mimes = check_write(items.iter().map(|(mime, data)| (mime.as_str(), data.len())))?;
        if !items.iter().all(|(mime, data)| hint_value_ok(mime, data)) {
            return Err(WriteRefusal::BadHint);
        }
        Ok(Self {
            items: mimes
                .into_iter()
                .zip(items.into_iter().map(|(_, data)| Arc::new(data)))
                .collect(),
        })
    }

    /// The formats, in the order given.
    pub fn mimes(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.items.iter().map(|(mime, _)| *mime)
    }

    /// The bytes offered as `mime` (exact, as listed by [`mimes`](Self::mimes)).
    pub fn get(&self, mime: &str) -> Option<&[u8]> {
        self.items
            .iter()
            .find(|(offered, _)| *offered == mime)
            .map(|(_, data)| data.as_slice())
    }

    /// The bytes offered as `mime`, shared: for a thread that outlives the payload.
    pub fn share(&self, mime: &str) -> Option<Arc<Vec<u8>>> {
        self.items
            .iter()
            .find(|(offered, _)| *offered == mime)
            .map(|(_, data)| data.clone())
    }
}

/// MIME types and sizes only: the bytes never reach a log.
impl std::fmt::Debug for Payload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.items.iter().map(|(mime, data)| (mime, data.len())))
            .finish()
    }
}

/// The selection changed. The formats now on offer, never the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardChange {
    /// The formats offered, in the order the owner listed them (empty: the selection was
    /// cleared).
    pub mimes: Vec<String>,
    /// The primary selection (select to copy, middle-click to paste), not the clipboard.
    pub primary: bool,
    /// This process called `write` or `clear` (never: the content now is this process's; see
    /// [`OwnTracker`]).
    pub own: bool,
    /// Names this selection: a read that passes it is refused if the selection has changed
    /// since (a later change has a larger serial). Counts over both selections.
    pub serial: u64,
}

/// Keeps a format name an offer lists, or not: too many already, too long, or containing a
/// control character (below U+0020 or U+007F). **Format names are text another program chose**:
/// they are never used to build a path, a command or a log line by this crate, and an app must
/// treat them the same way. A name `receive` is asked for is always one that was kept here (the
/// host checks the request against the offer's list first).
pub fn accept_offered_mime(kept: usize, mime: &str) -> bool {
    kept < MAX_OFFERED_MIMES
        && mime.len() <= MAX_MIME_LEN
        && !mime.chars().any(|c| c < ' ' || c == '\u{7f}')
}

/// Whether a read that names `expected` (the serial an event carried) may go ahead when the
/// selection's serial is `current`: no serial named always may; a named one must still be the
/// selection's.
pub fn serial_matches(expected: Option<u64>, current: u64) -> bool {
    expected.is_none_or(|expected| expected == current)
}

/// What the app is told of a selection announced by the compositor that is not the echo of our
/// own write: the change with `own: false`, or nothing while the selection that was there at
/// start is being learned (`announce` off).
pub fn foreign_change(
    announce: bool,
    mimes: Vec<String>,
    primary: bool,
    serial: u64,
) -> Option<ClipboardChange> {
    announce.then_some(ClipboardChange {
        mimes,
        primary,
        own: false,
        serial,
    })
}

/// Tells this process's own selections from other clients'. A write expects the compositor to
/// announce the selection back to this connection once: **the first announcement of that
/// selection after the write** is judged, and it is the echo of our own write only if its
/// formats are the ones just offered (the echo is then not told to the app again: the write
/// already did). The expectation is consumed by that first announcement, match or not: a second
/// announcement, or one with other formats, is another client's. data-control gives an offer no
/// source identity, so a client that offers exactly our formats and is announced before the
/// echo cannot be told apart by this alone; that case ends at our source's `cancelled`, which
/// is definitive proof that another client holds the selection ([`cancel`](Self::cancel)).
/// So `own: true` on a change means only "this process called `write` or `clear`", set by the
/// call itself and never by anything another client can send; an app must not read it as "the
/// content is ours now" (read it, or compare serials, for that).
#[derive(Debug, Default)]
pub struct OwnTracker {
    expect: [Option<Vec<String>>; 2],
    /// Another client's announcement has been told since the last write or clear.
    foreign: [bool; 2],
}

fn same_formats(a: &[String], b: &[String]) -> bool {
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

impl OwnTracker {
    /// A write (or clear: no formats) of the selection was just sent.
    pub fn expect(&mut self, primary: bool, mimes: Vec<String>) {
        let kind = usize::from(primary);
        self.expect[kind] = Some(mimes);
        self.foreign[kind] = false;
    }

    /// A selection was announced with `mimes`: whether it is the echo of our own write. The
    /// first announcement after a write consumes the expectation, echo or not.
    pub fn take_echo(&mut self, primary: bool, mimes: &[String]) -> bool {
        let kind = usize::from(primary);
        let echo = self.expect[kind]
            .take()
            .is_some_and(|expected| same_formats(&expected, mimes));
        if !echo {
            self.foreign[kind] = true;
        }
        echo
    }

    /// Our source for this selection was cancelled: another client holds the selection. Nothing
    /// is expected any more. Returns whether that client's selection still has to be told to the
    /// app (no announcement of it was judged foreign since our write), in which case the caller
    /// publishes one now.
    pub fn cancel(&mut self, primary: bool) -> bool {
        let kind = usize::from(primary);
        self.expect[kind] = None;
        !std::mem::replace(&mut self.foreign[kind], true)
    }
}

/// Whether a read may be served from our own write's bytes: the selection is still the one our
/// source offers and that source has not been cancelled.
pub fn read_is_local(own_current: bool, source_live: bool) -> bool {
    own_current && source_live
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(mime: &str, len: usize) -> (String, Vec<u8>) {
        (mime.to_string(), vec![0u8; len])
    }

    #[test]
    fn only_the_allowlisted_formats_pass_in_their_own_spelling() {
        assert_eq!(allowed_write_mime("image/png"), Some("image/png"));
        assert_eq!(
            allowed_write_mime("TEXT/PLAIN;charset=UTF-8"),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(allowed_write_mime("text/plain"), Some("text/plain"));
        assert_eq!(allowed_write_mime("text/uri-list"), Some("text/uri-list"));
        assert_eq!(
            allowed_write_mime("x-kde-passwordmanagerhint"),
            Some(PASSWORD_HINT_MIME)
        );
        for refused in [
            "",
            "text/html",
            "image/jpeg",
            "application/octet-stream",
            " image/png",
            "image/png ",
            "image/png\0",
            "text/plain;charset=utf-8;x=1",
            "x-secret",
        ] {
            assert_eq!(allowed_write_mime(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_write_is_refused_for_each_broken_rule_and_names_no_data() {
        assert_eq!(check_write([]), Err(WriteRefusal::NoItems));
        assert_eq!(
            check_write([("text/html", 3)]),
            Err(WriteRefusal::MimeNotAllowed)
        );
        assert_eq!(
            check_write([("text/plain", 1), ("TEXT/PLAIN", 1)]),
            Err(WriteRefusal::DuplicateMime)
        );
        // Over the item cap is refused before the formats are looked at.
        let many: Vec<(&str, usize)> = vec![("text/plain", 1); MAX_WRITE_ITEMS + 1];
        assert_eq!(check_write(many), Err(WriteRefusal::TooManyItems));
        assert_eq!(
            check_write([("image/png", MAX_BYTES), ("text/plain", 1)]),
            Err(WriteRefusal::TooLarge)
        );
        assert_eq!(
            check_write([("image/png", usize::MAX), ("text/plain", usize::MAX)]),
            Err(WriteRefusal::TooLarge)
        );
    }

    #[test]
    fn a_write_at_the_cap_passes_and_keeps_order() {
        let mimes = check_write([
            ("text/plain;charset=utf-8", 10),
            ("image/png", MAX_BYTES - 10),
        ])
        .unwrap();
        assert_eq!(mimes, ["text/plain;charset=utf-8", "image/png"]);
        // Sizes alone pass the hint; its value is checked by `Payload::new`.
        assert!(check_write([(PASSWORD_HINT_MIME, 0)]).is_ok());
    }

    #[test]
    fn the_password_hint_must_be_exactly_secret() {
        let item = |value: &[u8]| vec![(PASSWORD_HINT_MIME.to_string(), value.to_vec())];
        assert!(Payload::new(item(b"secret")).is_ok());
        for bad in [&b""[..], b"Secret", b"secret\n", b"1", b"secrets"] {
            assert!(matches!(
                Payload::new(item(bad)),
                Err(WriteRefusal::BadHint)
            ));
        }
        assert!(hint_value_ok("text/plain", b"anything"));
        assert!(!hint_value_ok("X-KDE-passwordManagerHint", b"x"));
    }

    #[test]
    fn a_payload_serves_each_format_and_hides_its_bytes_from_debug() {
        let payload = Payload::new(vec![
            ("IMAGE/PNG".into(), b"png-bytes-secret".to_vec()),
            ("text/plain".into(), b"hello".to_vec()),
        ])
        .unwrap();
        assert_eq!(
            payload.mimes().collect::<Vec<_>>(),
            ["image/png", "text/plain"]
        );
        assert_eq!(payload.get("text/plain"), Some(&b"hello"[..]));
        assert_eq!(payload.get("image/png"), Some(&b"png-bytes-secret"[..]));
        assert_eq!(payload.get("text/uri-list"), None);
        let shown = format!("{payload:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("hello"),
            "{shown}"
        );
        assert!(shown.contains("image/png"));
        assert!(Payload::new(vec![item("text/html", 1)]).is_err());
    }

    #[test]
    fn offered_formats_are_capped_in_count_and_length() {
        assert!(accept_offered_mime(0, "text/plain"));
        assert!(accept_offered_mime(MAX_OFFERED_MIMES - 1, "text/plain"));
        assert!(!accept_offered_mime(MAX_OFFERED_MIMES, "text/plain"));
        assert!(accept_offered_mime(0, &"a".repeat(MAX_MIME_LEN)));
        assert!(!accept_offered_mime(0, &"a".repeat(MAX_MIME_LEN + 1)));
    }

    #[test]
    fn a_change_has_formats_and_flags_and_no_data() {
        let change = ClipboardChange {
            mimes: vec!["text/plain".into()],
            primary: false,
            own: false,
            serial: 1,
        };
        // The shape the app sees: exactly these four fields (a destructuring that names them
        // all fails to compile if a data field is ever added).
        let ClipboardChange {
            mimes,
            primary,
            own,
            serial,
        } = change;
        assert_eq!((mimes.len(), primary, own, serial), (1, false, false, 1));
    }

    #[test]
    fn the_first_announcement_after_a_write_is_judged_and_consumes_the_expectation() {
        let mut tracker = OwnTracker::default();
        let ours = vec!["image/png".to_string(), "text/plain".to_string()];
        tracker.expect(false, ours.clone());
        // The echo, in any order.
        assert!(tracker.take_echo(false, &["text/plain".to_string(), "image/png".to_string()]));
        // Consumed: the same formats again are another client's.
        assert!(!tracker.take_echo(false, &ours));
    }

    #[test]
    fn a_non_matching_first_announcement_is_foreign_and_ends_the_expectation() {
        let mut tracker = OwnTracker::default();
        let ours = vec!["text/plain".to_string()];
        tracker.expect(false, ours.clone());
        assert!(!tracker.take_echo(false, &["text/html".to_string()]));
        // A later announcement with our formats is not the echo any more.
        assert!(!tracker.take_echo(false, &ours));
    }

    #[test]
    fn a_second_matching_announcement_is_foreign() {
        let mut tracker = OwnTracker::default();
        let ours = vec!["text/plain".to_string()];
        tracker.expect(true, ours.clone());
        assert!(tracker.take_echo(true, &ours));
        assert!(!tracker.take_echo(true, &ours));
        assert!(!tracker.take_echo(true, &ours));
    }

    #[test]
    fn the_clipboard_and_the_primary_selection_are_tracked_apart() {
        let mut tracker = OwnTracker::default();
        let mimes = vec!["text/plain".to_string()];
        tracker.expect(true, mimes.clone());
        assert!(!tracker.take_echo(false, &mimes));
        assert!(tracker.take_echo(true, &mimes));
    }

    #[test]
    fn a_clear_expects_one_empty_announcement() {
        let mut tracker = OwnTracker::default();
        tracker.expect(false, Vec::new());
        assert!(tracker.take_echo(false, &[]));
        tracker.expect(false, Vec::new());
        // Another client's selection arrives instead of the echo: the expectation ends with it.
        assert!(!tracker.take_echo(false, &["text/plain".to_string()]));
        assert!(!tracker.take_echo(false, &[]));
    }

    #[test]
    fn a_cancel_clears_the_expectation() {
        let mut tracker = OwnTracker::default();
        let ours = vec!["text/plain".to_string()];
        tracker.expect(false, ours.clone());
        assert!(tracker.cancel(false));
        assert!(!tracker.take_echo(false, &ours));
    }

    #[test]
    fn a_cancel_asks_for_a_foreign_change_only_when_none_was_judged_since_the_write() {
        let ours = vec!["text/plain".to_string()];
        // Our formats announced first (taken for the echo), then the cancel: tell it now, once.
        let mut tracker = OwnTracker::default();
        tracker.expect(false, ours.clone());
        assert!(tracker.take_echo(false, &ours));
        assert!(tracker.cancel(false));
        assert!(!tracker.cancel(false));
        // A foreign announcement came first: the cancel adds nothing.
        let mut tracker = OwnTracker::default();
        tracker.expect(false, ours.clone());
        assert!(!tracker.take_echo(false, &["text/html".to_string()]));
        assert!(!tracker.cancel(false));
        // A new write starts over.
        tracker.expect(false, ours.clone());
        assert!(tracker.cancel(false));
        // The other selection is untouched.
        tracker.expect(true, ours);
        assert!(tracker.cancel(true));
    }

    #[test]
    fn a_local_read_needs_a_current_and_live_source() {
        assert!(read_is_local(true, true));
        assert!(!read_is_local(true, false));
        assert!(!read_is_local(false, true));
        assert!(!read_is_local(false, false));
    }

    #[test]
    fn a_read_bound_to_a_serial_goes_ahead_only_while_the_selection_has_it() {
        assert!(serial_matches(None, 7));
        assert!(serial_matches(Some(7), 7));
        assert!(!serial_matches(Some(6), 7));
        assert!(!serial_matches(Some(8), 7));
    }

    #[test]
    fn format_names_with_control_characters_are_dropped() {
        assert!(accept_offered_mime(0, "text/plain;charset=utf-8"));
        for bad in ["a\u{1}b", "a\nb", "a\tb", "a\u{7f}", "\u{1b}[31m", "x\r"] {
            assert!(!accept_offered_mime(0, bad), "{bad:?}");
        }
        // Non-ASCII text is allowed (it is only text).
        assert!(accept_offered_mime(0, "application/x-é"));
    }

    #[test]
    fn a_foreign_announcement_with_nothing_expected_is_never_an_echo_and_is_told_as_not_own() {
        // A tracker with no write pending matches nothing, not even an empty or a full format set.
        let mut tracker = OwnTracker::default();
        for mimes in [vec![], vec!["text/plain;charset=utf-8".to_string()]] {
            for primary in [false, true] {
                assert!(!tracker.take_echo(primary, &mimes));
                let change = foreign_change(true, mimes.clone(), primary, 5).unwrap();
                assert_eq!(
                    change,
                    ClipboardChange {
                        mimes: mimes.clone(),
                        primary,
                        own: false,
                        serial: 5
                    }
                );
            }
        }
        // Not told while the selection from before the start is being learned.
        assert_eq!(foreign_change(false, vec![], false, 1), None);
    }

    #[test]
    fn one_format_can_be_shared_without_the_rest() {
        let payload = Payload::new(vec![
            ("image/png".into(), vec![1, 2, 3]),
            ("text/plain".into(), vec![4]),
        ])
        .unwrap();
        let png = payload.share("image/png").unwrap();
        drop(payload);
        assert_eq!(*png, vec![1, 2, 3]);
    }
}
