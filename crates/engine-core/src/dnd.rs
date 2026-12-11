//! Typed drag-and-drop offers: what a drag brings to a window, apart from any compositor or
//! Python. A [`DragOffer`] is the MIME types a drag offers, the actions its source allows, the
//! payload behind each type (when it is already in hand, as under `simulate`), and the
//! bookkeeping the window keeps for the platform layer: which type and action the app accepted.
//!
//! **Privacy and size rules, in one place for a review:**
//!
//! * A drag over a window carries MIME names only; bytes are read after the drop, one type at a
//!   time ([`DragOffer::read`]).
//! * Every size is capped: [`MAX_MIMES`] names, [`MAX_MIME_LEN`] bytes per name, [`MAX_BYTES`]
//!   for a payload and for all reads of one drop together, [`MAX_READ_TIMEOUT_SECS`] for a wait.
//! * A name that is not a plain ASCII `type/subtype` (optionally `;parameters`) is not a MIME
//!   type: an offer heard from the platform drops it ([`sanitize_offered`]); one an app builds
//!   is refused ([`validate_mimes`]). That excludes control, format and separator characters
//!   (bidi overrides, zero-width marks, U+2028/2029) and whitespace. Names are compared ASCII
//!   case-insensitively and kept lowercase.
//! * A drop's payload is dropped when the drop ends ([`DragOffer::close`]); a later `read` is
//!   refused.
//! * Nothing here logs, prints or puts payload bytes in an error or in `Debug`.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;

/// The most MIME types one offer lists; the rest are ignored (heard) or refused (built).
pub const MAX_MIMES: usize = 64;
/// The longest MIME name, in bytes.
pub const MAX_MIME_LEN: usize = 255;
/// The most bytes a payload holds, and that all reads of one drop return together (64 MiB).
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// The longest a read may be asked to wait, in seconds.
pub const MAX_READ_TIMEOUT_SECS: f64 = 30.0;
/// How long a read waits when the caller names no time, in seconds.
pub const DEFAULT_READ_TIMEOUT_SECS: f64 = 0.5;
/// The most entries of a `text/uri-list` that are looked at; the rest are ignored.
pub const MAX_URI_ENTRIES: usize = 4096;
/// The type whose drop also reaches the older `file_hover` / `file_drop` events (lowercase, as
/// every name is kept).
pub const URI_LIST_MIME: &str = "text/uri-list";

/// What a drop does with its data, as the source offers it and the target accepts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DropAction {
    Copy,
    Move,
    Link,
}

impl DropAction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Move => "move",
            Self::Link => "link",
        }
    }

    pub fn parse(name: &str) -> Result<Self, DndError> {
        match name {
            "copy" => Ok(Self::Copy),
            "move" => Ok(Self::Move),
            "link" => Ok(Self::Link),
            other => Err(DndError::BadAction(other.to_string())),
        }
    }
}

/// Why an offer, an accept or a read was refused. Carries no payload bytes.
#[derive(Clone, Debug, PartialEq)]
pub enum DndError {
    /// A MIME name that is empty, longer than [`MAX_MIME_LEN`] or holds a control character.
    BadMime,
    NoMimes,
    TooManyMimes,
    /// More than [`MAX_BYTES`] of payload, or of reads.
    TooManyBytes,
    /// A `read` after the drop ended.
    Closed,
    BadAction(String),
    NoActions,
    /// A type the offer does not list, or (for data) a payload for one it does not list.
    NotOffered(String),
    BadTimeout,
    /// `accept` outside a `drag_over` handler.
    NotAccepting,
}

impl fmt::Display for DndError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMime => write!(
                f,
                "a MIME type must be ASCII `type/subtype` (optionally `;parameters`) of 1 to {MAX_MIME_LEN} bytes, with no spaces or control characters"
            ),
            Self::NoMimes => write!(f, "`mimes` (or `data`) must name at least one MIME type"),
            Self::TooManyMimes => write!(f, "at most {MAX_MIMES} MIME types may be offered"),
            Self::TooManyBytes => write!(f, "more than {MAX_BYTES} bytes of drag data"),
            Self::Closed => write!(f, "the drop has ended"),
            Self::BadAction(name) => write!(
                f,
                "an action must be \"copy\", \"move\" or \"link\", got {name:?}"
            ),
            Self::NoActions => write!(f, "`actions` must list at least one action"),
            Self::NotOffered(what) => {
                write!(f, "{what:?} is not among the offered types or actions")
            }
            Self::BadTimeout => write!(
                f,
                "`timeout` must be a number from 0 to {MAX_READ_TIMEOUT_SECS} seconds"
            ),
            Self::NotAccepting => write!(
                f,
                "`accept` only works inside a `drag_over` handler, while the drag is over the node"
            ),
        }
    }
}

impl std::error::Error for DndError {}

fn token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&c)
}

fn token(part: &str) -> bool {
    let bytes = part.as_bytes();
    !bytes.is_empty() && bytes[0].is_ascii_alphanumeric() && bytes.iter().all(|&c| token_char(c))
}

/// The lowercase spelling of `name` if it is a usable MIME name, else `None`. The rule: ASCII
/// only, at most [`MAX_MIME_LEN`] bytes; split at the first `;`; the head is exactly
/// `type/subtype`, each a non-empty RFC 6838 token (starts alphanumeric, then letters, digits and
/// `!#$&-^_.+`); anything after the `;` is non-empty printable ASCII without spaces.
pub fn normalize_mime(name: &str) -> Option<String> {
    if name.is_empty() || name.len() > MAX_MIME_LEN || !name.is_ascii() {
        return None;
    }
    let (head, params) = match name.split_once(';') {
        Some((head, params)) => (head, Some(params)),
        None => (name, None),
    };
    let (kind, subtype) = head.split_once('/')?;
    if !token(kind) || !token(subtype) {
        return None;
    }
    if let Some(params) = params
        && (params.is_empty() || !params.bytes().all(|c| (0x21..=0x7e).contains(&c)))
    {
        return None;
    }
    Some(name.to_ascii_lowercase())
}

/// The usable names of an offer heard from the platform: names [`normalize_mime`] refuses are
/// dropped, repeats (ignoring case) are folded, and at most [`MAX_MIMES`] are kept.
pub fn sanitize_offered<I: IntoIterator<Item = String>>(names: I) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names {
        if kept.len() == MAX_MIMES {
            break;
        }
        if let Some(name) = normalize_mime(&name)
            && !kept.contains(&name)
        {
            kept.push(name);
        }
    }
    kept
}

/// An app-built list of MIME names, checked: any bad name or more than [`MAX_MIMES`] is refused.
/// Repeats (ignoring case) are folded; names come back lowercase.
pub fn validate_mimes(names: Vec<String>) -> Result<Vec<String>, DndError> {
    if names.len() > MAX_MIMES {
        return Err(DndError::TooManyMimes);
    }
    let mut kept: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let name = normalize_mime(&name).ok_or(DndError::BadMime)?;
        if !kept.contains(&name) {
            kept.push(name);
        }
    }
    Ok(kept)
}

/// A read's wait, checked: finite, from 0 to [`MAX_READ_TIMEOUT_SECS`].
pub fn check_timeout(seconds: f64) -> Result<std::time::Duration, DndError> {
    if seconds.is_finite() && (0.0..=MAX_READ_TIMEOUT_SECS).contains(&seconds) {
        Ok(std::time::Duration::from_secs_f64(seconds))
    } else {
        Err(DndError::BadTimeout)
    }
}

/// The local paths a `text/uri-list` names (RFC 2483, RFC 8089): blank lines and `#` comment
/// lines are skipped; a `file:` URI with no host, `localhost` or `file:/path` is kept, other
/// schemes and hosts are not; a raw `?` or `#` starts a query or fragment and is cut off (a
/// literal one is `%3F` / `%23`); `%XX` is decoded, and an entry whose decoded bytes hold NUL or
/// are not valid UTF-8 is skipped, never repaired. Only the first [`MAX_URI_ENTRIES`] entries
/// are looked at. The paths are untrusted input, like any path an OS hands an app.
pub fn parse_uri_list(bytes: &[u8]) -> Vec<PathBuf> {
    let text = String::from_utf8_lossy(bytes);
    let mut paths = Vec::new();
    let entries = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(MAX_URI_ENTRIES);
    for line in entries {
        let Some(rest) = line
            .get(..5)
            .filter(|scheme| scheme.eq_ignore_ascii_case("file:"))
            .map(|_| &line[5..])
        else {
            continue;
        };
        let path = if let Some(rest) = rest.strip_prefix("//") {
            match rest.find('/') {
                Some(at) => {
                    let (host, path) = rest.split_at(at);
                    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
                        continue;
                    }
                    path
                }
                None => continue,
            }
        } else {
            rest
        };
        let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
        if !path.starts_with('/') {
            continue;
        }
        if let Some(decoded) = percent_decode(path) {
            paths.push(PathBuf::from(decoded));
        }
    }
    paths
}

/// Decodes `%XX` (a malformed escape stays as written); `None` for a NUL or invalid UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).and_then(|b| (*b as char).to_digit(16)),
                bytes.get(i + 2).and_then(|b| (*b as char).to_digit(16)),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    if out.contains(&0) {
        return None;
    }
    String::from_utf8(out).ok()
}

/// What one drag offers, and what the app answered. Shared (`Arc`) between the window's state and
/// the events it delivers, so every method takes `&self`.
pub struct DragOffer {
    mimes: Vec<String>,
    actions: Vec<DropAction>,
    state: Mutex<OfferState>,
}

#[derive(Default)]
struct OfferState {
    /// `None` once [`DragOffer::close`]d: the payload is gone.
    data: Option<HashMap<String, Vec<u8>>>,
    /// The `text/uri-list` payload's paths, parsed once at construction; emptied by `close`.
    paths: Vec<PathBuf>,
    accepting: bool,
    /// True from the moment an answer is being replaced (a `drag_over` begun, the answer
    /// cleared) until the `drag_over` handlers have returned: the platform layer must not read
    /// the answer in between, or a half-made answer would reach the compositor.
    answer_pending: bool,
    /// Counts the `drag_over`s begun; an `accept` must carry the current one.
    over_generation: u64,
    accepted: Option<(String, DropAction)>,
    read_bytes: usize,
}

impl fmt::Debug for DragOffer {
    /// Types and sizes only, never bytes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        let sizes: Vec<(&String, usize)> = state
            .data
            .iter()
            .flat_map(|d| d.iter().map(|(k, v)| (k, v.len())))
            .collect();
        f.debug_struct("DragOffer")
            .field("mimes", &self.mimes)
            .field("actions", &self.actions)
            .field("payload_sizes", &sizes)
            .finish()
    }
}

impl DragOffer {
    /// An offer, checked. `mimes` empty means the types of `data`; every `data` key must be a
    /// listed type (names compare ignoring case and are kept lowercase); `actions` empty is
    /// refused (`copy` is the caller's default to apply).
    pub fn new(
        mimes: Vec<String>,
        actions: Vec<DropAction>,
        data: Vec<(String, Vec<u8>)>,
    ) -> Result<Self, DndError> {
        let mut mimes = mimes;
        if mimes.is_empty() {
            mimes = data.iter().map(|(name, _)| name.clone()).collect();
        }
        let mimes = validate_mimes(mimes)?;
        if mimes.is_empty() {
            return Err(DndError::NoMimes);
        }
        let mut kept_actions: Vec<DropAction> = Vec::new();
        for action in actions {
            if !kept_actions.contains(&action) {
                kept_actions.push(action);
            }
        }
        if kept_actions.is_empty() {
            return Err(DndError::NoActions);
        }
        let mut total = 0usize;
        let mut map = HashMap::new();
        for (name, bytes) in data {
            let name = normalize_mime(&name).ok_or(DndError::BadMime)?;
            if !mimes.contains(&name) {
                return Err(DndError::NotOffered(name));
            }
            total = total.saturating_add(bytes.len());
            if total > MAX_BYTES {
                return Err(DndError::TooManyBytes);
            }
            map.insert(name, bytes);
        }
        let paths = map
            .get(URI_LIST_MIME)
            .map(|bytes| parse_uri_list(bytes))
            .unwrap_or_default();
        Ok(Self {
            mimes,
            actions: kept_actions,
            state: Mutex::new(OfferState {
                data: Some(map),
                paths,
                ..Default::default()
            }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, OfferState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn mimes(&self) -> &[String] {
        &self.mimes
    }

    pub fn actions(&self) -> &[DropAction] {
        &self.actions
    }

    /// The local paths the offer's `text/uri-list` payload names (parsed once; empty after
    /// [`close`](Self::close)).
    pub fn file_paths(&self) -> Vec<PathBuf> {
        self.state().paths.clone()
    }

    /// Ends the drop: the payload and parsed paths are dropped, `read` is refused from now on.
    /// What was accepted stays, for the platform layer. Idempotent.
    pub fn close(&self) {
        let mut state = self.state();
        state.data = None;
        state.paths = Vec::new();
        state.accepting = false;
    }

    /// Opens `accept` for a new `drag_over` and returns its generation, which the event carries.
    /// Each call forgets the previous answer and invalidates older generations.
    pub fn begin_over(&self) -> u64 {
        let mut state = self.state();
        state.over_generation += 1;
        state.accepting = true;
        state.answer_pending = true;
        state.accepted = None;
        state.over_generation
    }

    /// Closes `accept` once the `drag_over` handlers have returned.
    pub fn end_over(&self) {
        let mut state = self.state();
        state.accepting = false;
        state.answer_pending = false;
    }

    /// Forgets the answer (a leave, a new enter).
    pub fn clear_accepted(&self) {
        let mut state = self.state();
        state.accepted = None;
        state.answer_pending = true;
    }

    /// Records that the app will take `mime` with `action`. Only while the `drag_over` of
    /// `generation` is being handled; `mime` must be offered and `action` among the offered
    /// actions.
    pub fn accept(&self, generation: u64, mime: &str, action: DropAction) -> Result<(), DndError> {
        let mime = normalize_mime(mime).ok_or(DndError::BadMime)?;
        let mut state = self.state();
        if !state.accepting || state.over_generation != generation {
            return Err(DndError::NotAccepting);
        }
        if !self.mimes.contains(&mime) {
            return Err(DndError::NotOffered(mime));
        }
        if !self.actions.contains(&action) {
            return Err(DndError::NotOffered(action.name().to_string()));
        }
        state.accepted = Some((mime, action));
        Ok(())
    }

    /// The last answer, for the platform layer to send to the compositor.
    pub fn accepted(&self) -> Option<(String, DropAction)> {
        self.state().accepted.clone()
    }

    /// The answer the platform layer may send to the compositor now: `None` while the app is
    /// still making one (a `drag_over` is being handled, or an answer was just cleared and the
    /// next `drag_over` has not finished), otherwise `Some(answer)` where the answer is `None`
    /// when the app has not accepted. Reading [`accepted`](Self::accepted) from another thread
    /// at any moment could see the blank between the old answer and the new one.
    pub fn settled_answer(&self) -> Option<Option<(String, DropAction)>> {
        let state = self.state();
        if state.answer_pending {
            None
        } else {
            Some(state.accepted.clone())
        }
    }

    /// Whether the offer lists `mime` (already lowercase, as [`normalize_mime`] gives it).
    pub fn lists(&self, mime: &str) -> bool {
        self.mimes.iter().any(|m| m == mime)
    }

    /// Puts the payload in hand after the drop, for a platform whose data arrives only then
    /// (Wayland: the bytes are read when the drop happens, never during the drag). Every name
    /// must be an offered type, all payloads together at most [`MAX_BYTES`]; a refused call
    /// changes nothing. Types already in hand are replaced. A closed offer refuses with
    /// [`DndError::Closed`]. The `text/uri-list` paths are parsed again.
    pub fn fill(&self, data: Vec<(String, Vec<u8>)>) -> Result<(), DndError> {
        let mut total = 0usize;
        let mut incoming: Vec<(String, Vec<u8>)> = Vec::with_capacity(data.len());
        for (name, bytes) in data {
            let name = normalize_mime(&name).ok_or(DndError::BadMime)?;
            if !self.mimes.contains(&name) {
                return Err(DndError::NotOffered(name));
            }
            total = total.saturating_add(bytes.len());
            if total > MAX_BYTES {
                return Err(DndError::TooManyBytes);
            }
            incoming.push((name, bytes));
        }
        let mut state = self.state();
        let Some(map) = state.data.as_mut() else {
            return Err(DndError::Closed);
        };
        let kept: usize = map
            .iter()
            .filter(|(name, _)| !incoming.iter().any(|(n, _)| n == *name))
            .map(|(_, bytes)| bytes.len())
            .sum();
        if kept.saturating_add(total) > MAX_BYTES {
            return Err(DndError::TooManyBytes);
        }
        for (name, bytes) in incoming {
            map.insert(name, bytes);
        }
        let paths = map
            .get(URI_LIST_MIME)
            .map(|bytes| parse_uri_list(bytes))
            .unwrap_or_default();
        state.paths = paths;
        Ok(())
    }

    /// The payload of `mime` (compared ignoring case): `None` for a type not offered or with no
    /// payload in hand; `Closed` once the drop ended. All reads of this offer together return at
    /// most [`MAX_BYTES`]; one that would pass it is refused. `timeout` is checked, and unused
    /// by an in-hand payload.
    pub fn read(&self, mime: &str, timeout_secs: f64) -> Result<Option<Vec<u8>>, DndError> {
        check_timeout(timeout_secs)?;
        let mime = normalize_mime(mime).ok_or(DndError::BadMime)?;
        let mut state = self.state();
        let Some(data) = state.data.as_ref() else {
            return Err(DndError::Closed);
        };
        let Some(bytes) = data.get(&mime) else {
            return Ok(None);
        };
        let total = state.read_bytes.saturating_add(bytes.len());
        if total > MAX_BYTES {
            return Err(DndError::TooManyBytes);
        }
        let bytes = bytes.clone();
        state.read_bytes = total;
        Ok(Some(bytes))
    }
}

/// A [`DragOffer`] as an input event carries it: shared, and equal to itself only (an offer is a
/// live object with an answer, not a value).
#[derive(Clone)]
pub struct OfferRef(pub std::sync::Arc<DragOffer>);

impl PartialEq for OfferRef {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for OfferRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(mimes: &[&str], data: &[(&str, &[u8])]) -> DragOffer {
        DragOffer::new(
            mimes.iter().map(|m| m.to_string()).collect(),
            vec![DropAction::Copy, DropAction::Move],
            data.iter()
                .map(|(k, v)| (k.to_string(), v.to_vec()))
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn mime_rules() {
        for good in [
            "text/plain",
            "text/plain;charset=utf-8",
            "image/svg+xml",
            "application/x-kde.thing_1",
            "a/b;c=d/e",
        ] {
            assert_eq!(normalize_mime(good), Some(good.to_string()), "{good}");
        }
        assert_eq!(
            normalize_mime("Text/URI-List").as_deref(),
            Some("text/uri-list")
        );
        let long = format!("a/{}", "x".repeat(MAX_MIME_LEN));
        for bad in [
            "",
            "text",
            "/plain",
            "text/",
            "a/b/c",
            "a /b",
            "a/b c",
            "a/b;",
            "a/b;c d",
            " a/b",
            "a/b\n",
            "a\u{0}/b",
            "a/b\u{202e}",
            "a/b\u{200b}",
            "a/\u{feff}b",
            "a/b\u{2028}",
            "a/b\u{2066}",
            "\u{e9}/b",
            "-a/b",
            "a/(b)",
            long.as_str(),
        ] {
            assert_eq!(normalize_mime(bad), None, "{bad:?}");
        }
        let exact = format!("a/{}", "x".repeat(MAX_MIME_LEN - 2));
        assert!(normalize_mime(&exact).is_some());
    }

    #[test]
    fn sanitize_drops_bad_names_folds_case_and_caps() {
        let names = ["text/plain", "bad\nname", "", "TEXT/Plain", "a/b\u{202e}"]
            .iter()
            .map(|s| s.to_string());
        assert_eq!(sanitize_offered(names), vec!["text/plain".to_string()]);
        let many = (0..100).map(|i| format!("a/{i}"));
        let kept = sanitize_offered(many);
        assert_eq!(kept.len(), MAX_MIMES);
        assert_eq!(kept[0], "a/0");
    }

    #[test]
    fn validate_refuses_instead_of_dropping() {
        assert_eq!(
            validate_mimes(vec!["a/b\tc".into()]),
            Err(DndError::BadMime)
        );
        assert_eq!(validate_mimes(vec![String::new()]), Err(DndError::BadMime));
        assert_eq!(validate_mimes(vec!["nope".into()]), Err(DndError::BadMime));
        let many: Vec<String> = (0..=MAX_MIMES).map(|i| format!("a/{i}")).collect();
        assert_eq!(validate_mimes(many), Err(DndError::TooManyMimes));
        let ok: Vec<String> = (0..MAX_MIMES).map(|i| format!("a/{i}")).collect();
        assert_eq!(validate_mimes(ok).unwrap().len(), MAX_MIMES);
        assert_eq!(
            validate_mimes(vec!["a/b".into(), "A/B".into()]).unwrap(),
            vec!["a/b".to_string()]
        );
    }

    #[test]
    fn offer_checks_data_actions_and_size() {
        assert_eq!(
            DragOffer::new(vec![], vec![DropAction::Copy], vec![]).unwrap_err(),
            DndError::NoMimes
        );
        assert_eq!(
            DragOffer::new(vec!["a/b".into()], vec![], vec![]).unwrap_err(),
            DndError::NoActions
        );
        assert_eq!(
            DragOffer::new(
                vec!["a/b".into()],
                vec![DropAction::Copy],
                vec![("c/d".into(), vec![1])]
            )
            .unwrap_err(),
            DndError::NotOffered("c/d".into())
        );
        let big = vec![0u8; MAX_BYTES / 2 + 1];
        let err = DragOffer::new(
            vec!["a/b".into(), "c/d".into()],
            vec![DropAction::Copy],
            vec![("a/b".into(), big.clone()), ("c/d".into(), big)],
        )
        .unwrap_err();
        assert_eq!(err, DndError::TooManyBytes);
        let o = DragOffer::new(
            vec![],
            vec![DropAction::Copy],
            vec![("A/B".into(), b"x".to_vec())],
        )
        .unwrap();
        assert_eq!(o.mimes(), ["a/b".to_string()]);
        assert_eq!(o.read("a/B", 0.5).unwrap(), Some(b"x".to_vec()));
    }

    #[test]
    fn accept_is_bookkept_bounded_and_scoped_to_one_over() {
        let o = offer(&["text/plain", "a/b"], &[]);
        assert_eq!(
            o.accept(0, "text/plain", DropAction::Copy),
            Err(DndError::NotAccepting)
        );
        let first = o.begin_over();
        assert_eq!(
            o.accept(first, "x/y", DropAction::Copy),
            Err(DndError::NotOffered("x/y".into()))
        );
        assert_eq!(
            o.accept(first, "a/b", DropAction::Link),
            Err(DndError::NotOffered("link".into()))
        );
        assert_eq!(
            o.accept(first, "bad", DropAction::Copy),
            Err(DndError::BadMime)
        );
        assert_eq!(o.accepted(), None);
        o.accept(first, "A/B", DropAction::Move).unwrap();
        assert_eq!(o.accepted(), Some(("a/b".into(), DropAction::Move)));
        o.end_over();
        assert_eq!(
            o.accept(first, "a/b", DropAction::Move),
            Err(DndError::NotAccepting),
            "handlers are done"
        );
        let second = o.begin_over();
        assert_ne!(first, second);
        assert_eq!(o.accepted(), None, "a new over starts unanswered");
        assert_eq!(
            o.accept(first, "a/b", DropAction::Move),
            Err(DndError::NotAccepting),
            "an older event cannot answer a later over"
        );
        o.accept(second, "a/b", DropAction::Copy).unwrap();
        o.clear_accepted();
        assert_eq!(o.accepted(), None);
    }

    #[test]
    fn read_returns_payload_and_none_for_unoffered() {
        let o = offer(&["text/plain", "a/b"], &[("text/plain", b"hi")]);
        assert_eq!(o.read("text/plain", 0.5).unwrap(), Some(b"hi".to_vec()));
        assert_eq!(o.read("TEXT/PLAIN", 0.5).unwrap(), Some(b"hi".to_vec()));
        assert_eq!(o.read("a/b", 0.5).unwrap(), None, "offered, no payload");
        assert_eq!(o.read("x/y", 0.0).unwrap(), None);
        assert_eq!(o.read("a\nb", 0.5), Err(DndError::BadMime));
        for bad in [-1.0, 30.5, f64::NAN, f64::INFINITY] {
            assert_eq!(o.read("text/plain", bad), Err(DndError::BadTimeout));
        }
        assert!(o.read("text/plain", 30.0).is_ok());
    }

    #[test]
    fn closed_offer_keeps_no_payload_but_keeps_the_answer() {
        let o = offer(
            &["text/uri-list", "a/b"],
            &[("text/uri-list", b"file:///x\r\n")],
        );
        let g = o.begin_over();
        o.accept(g, "a/b", DropAction::Copy).unwrap();
        o.end_over();
        assert!(o.read("text/uri-list", 0.5).unwrap().is_some());
        assert_eq!(o.file_paths().len(), 1);
        o.close();
        assert_eq!(o.read("text/uri-list", 0.5), Err(DndError::Closed));
        assert_eq!(o.read("x/y", 0.5), Err(DndError::Closed));
        assert!(o.file_paths().is_empty());
        assert_eq!(o.accepted(), Some(("a/b".into(), DropAction::Copy)));
        o.close();
        assert!(format!("{o:?}").contains("payload_sizes: []"));
    }

    #[test]
    fn reads_share_one_budget() {
        let half = vec![1u8; MAX_BYTES / 2];
        let o = DragOffer::new(
            vec!["a/b".into()],
            vec![DropAction::Copy],
            vec![("a/b".into(), half)],
        )
        .unwrap();
        o.read("a/b", 0.5).unwrap();
        o.read("a/b", 0.5).unwrap();
        assert_eq!(o.read("a/b", 0.5), Err(DndError::TooManyBytes));
    }

    #[test]
    fn uri_list_gives_local_paths_only() {
        let list = b"# comment\r\nfile:///tmp/a%20b.png\r\nfile://localhost/tmp/c\r\n\
            file://remote/tmp/d\r\nhttps://example.com/x\r\nfile:relative\r\n\r\n\
            file:///t%zz%41\r\nFILE:/single/slash\r\nfile:///q/r?x=1#frag\r\n\
            file:///lit%3Fq%23h\r\nfile:///nul%00byte\r\nfile:///bad%ff%fe\r\n  file:///trim  \r\n";
        assert_eq!(
            parse_uri_list(list),
            vec![
                PathBuf::from("/tmp/a b.png"),
                PathBuf::from("/tmp/c"),
                PathBuf::from("/t%zzA"),
                PathBuf::from("/single/slash"),
                PathBuf::from("/q/r"),
                PathBuf::from("/lit?q#h"),
                PathBuf::from("/trim"),
            ]
        );
        let o = offer(&["Text/URI-List"], &[("text/uri-list", b"file:///x\r\n")]);
        assert_eq!(o.file_paths(), vec![PathBuf::from("/x")]);
        assert!(offer(&["text/uri-list"], &[]).file_paths().is_empty());
    }

    #[test]
    fn uri_list_entry_count_is_capped() {
        let mut list = String::new();
        for i in 0..(MAX_URI_ENTRIES + 10) {
            list.push_str(&format!("file:///f{i}\r\n"));
        }
        let paths = parse_uri_list(list.as_bytes());
        assert_eq!(paths.len(), MAX_URI_ENTRIES);
        assert_eq!(
            paths.last().unwrap(),
            &PathBuf::from(format!("/f{}", MAX_URI_ENTRIES - 1))
        );
        // comments and blanks do not count against the cap
        let padded = format!("{}{}", "# c\r\n\r\n".repeat(MAX_URI_ENTRIES), list);
        assert_eq!(parse_uri_list(padded.as_bytes()).len(), MAX_URI_ENTRIES);
    }

    #[test]
    fn debug_never_prints_bytes() {
        let o = offer(&["text/plain"], &[("text/plain", b"SECRET")]);
        let text = format!("{o:?}");
        assert!(!text.contains("SECRET") && text.contains("text/plain"));
    }

    #[test]
    fn the_answer_is_not_readable_while_it_is_being_made() {
        let o = offer(&["a/b"], &[]);
        assert_eq!(
            o.settled_answer(),
            Some(None),
            "a fresh drag: no answer yet"
        );
        let g = o.begin_over();
        assert_eq!(o.settled_answer(), None, "handlers running");
        o.accept(g, "a/b", DropAction::Copy).unwrap();
        assert_eq!(o.settled_answer(), None, "still inside the over");
        o.end_over();
        assert_eq!(
            o.settled_answer(),
            Some(Some(("a/b".into(), DropAction::Copy)))
        );
        o.clear_accepted();
        assert_eq!(o.settled_answer(), None, "cleared, the next over is coming");
        let g = o.begin_over();
        let _ = g;
        o.end_over();
        assert_eq!(o.settled_answer(), Some(None));
        assert!(o.lists("a/b") && !o.lists("A/B") && !o.lists("c/d"));
    }

    #[test]
    fn fill_puts_a_payload_in_hand_after_the_drop() {
        let o = offer(&["text/uri-list", "a/b"], &[]);
        assert_eq!(
            o.read("a/b", 0.5).unwrap(),
            None,
            "offered, nothing in hand"
        );
        assert!(o.file_paths().is_empty());
        o.fill(vec![
            ("Text/URI-List".into(), b"file:///tmp/x\r\n".to_vec()),
            ("a/b".into(), b"1".to_vec()),
        ])
        .unwrap();
        assert_eq!(o.read("a/b", 0.5).unwrap(), Some(b"1".to_vec()));
        assert_eq!(o.file_paths(), vec![PathBuf::from("/tmp/x")]);
        o.fill(vec![("a/b".into(), b"22".to_vec())]).unwrap();
        assert_eq!(o.read("a/b", 0.5).unwrap(), Some(b"22".to_vec()));
        assert_eq!(o.file_paths().len(), 1, "the uri-list stayed");
        o.close();
        assert_eq!(o.fill(vec![("a/b".into(), vec![1])]), Err(DndError::Closed));
    }

    #[test]
    fn fill_refuses_unoffered_bad_and_oversized_and_changes_nothing() {
        let o = offer(&["a/b", "c/d"], &[("a/b", b"keep")]);
        assert_eq!(
            o.fill(vec![("x/y".into(), vec![1])]),
            Err(DndError::NotOffered("x/y".into()))
        );
        assert_eq!(
            o.fill(vec![("bad".into(), vec![1])]),
            Err(DndError::BadMime)
        );
        let big = vec![0u8; MAX_BYTES / 2 + 1];
        assert_eq!(
            o.fill(vec![
                ("a/b".into(), big.clone()),
                ("c/d".into(), big.clone())
            ]),
            Err(DndError::TooManyBytes)
        );
        // one type alone fits, but with the other already in hand the sum does not
        o.fill(vec![("c/d".into(), big.clone())]).unwrap();
        assert_eq!(
            o.fill(vec![("a/b".into(), big)]),
            Err(DndError::TooManyBytes)
        );
        assert_eq!(o.read("a/b", 0.5).unwrap(), Some(b"keep".to_vec()));
    }

    #[test]
    fn an_offer_ref_equals_itself_only() {
        let a = std::sync::Arc::new(offer(&["a/b"], &[]));
        let b = std::sync::Arc::new(offer(&["a/b"], &[]));
        assert_eq!(OfferRef(a.clone()), OfferRef(a.clone()));
        assert_ne!(OfferRef(a), OfferRef(b));
    }
}
