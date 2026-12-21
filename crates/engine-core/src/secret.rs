//! The password path of a `secret_input` node: a one-character carrier, the password buffer, and
//! the sink the engine writes a submitted password to.
//!
//! What this module promises, and what it does not:
//!
//! * A typed character travels from the keyboard layer to the node in a [`SecretText`] (eight
//!   bytes, wiped when the value is dropped, not `Clone`, `Debug` prints `<secret>`), never in a
//!   `String`, an `InputEvent` or an event a listener can read. Rust moves the carrier by copying
//!   its bytes (out of xkb's caller, into the event, through the loop's queue, into the hook), and
//!   a move does not wipe the place it came from: those earlier stack and queue slots may hold the
//!   character until they are overwritten.
//! * The password lives in one [`SecretBuf`]: 1024 bytes (the same cap the helper that checks it
//!   has) in a page of its own, mapped once, so it never reallocates and no other allocation
//!   shares its page; it is locked in memory (best effort), kept out of core dumps, zeroed in a
//!   forked child, and wiped before it is unmapped. It has no `Hash`, `Clone`, `PartialEq`, `Display` or `Serialize`, so no cache can be keyed by
//!   it. The node shows only bullets: its `content` is the bullet character repeated once per
//!   typed character, and everything the renderer hashes or stamps is that string.
//! * On Enter the engine itself writes `u32 length (little endian)` and the bytes to a socket
//!   the app gave it ([`SubmitSink`]); no string ever reaches Python.
//!
//! Not covered: copies the compositor, the xkb library, the kernel's socket buffers or a swap
//! device may hold. `mlock` on the buffer is best effort.

use std::io::{self, IoSlice};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{Ordering, compiler_fence};
use std::time::{Duration, Instant};

/// The most bytes a password may have: the limit of the helper that checks it. Characters past it
/// are ignored.
pub const SECRET_CAP: usize = 1024;

/// How long a `secret_input` without focus keeps what was typed.
pub const FOCUS_LOST_WIPE: Duration = Duration::from_secs(15);

/// How long a focused `secret_input` keeps what was typed with no input.
pub const IDLE_WIPE: Duration = Duration::from_secs(30);

/// The bullet a `secret_input` paints for each character, unless `bullet` says otherwise.
pub const DEFAULT_BULLET: char = '\u{2022}';

/// Overwrites `bytes` with zeros in a way the optimizer may not drop.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// One typed character (or a short string a key types, like a ligature) on its way from the
/// keyboard layer to a `secret_input`. Fixed size, with no heap allocation, and wiped when the
/// value is dropped. A move copies it bit for bit and does not wipe the slot it left, so this is
/// not a guarantee that no other copy exists (see the module docs);
/// not `Clone`; its `Debug` prints `<secret>`.
pub struct SecretText {
    bytes: [u8; Self::CAPACITY],
    len: u8,
}

impl SecretText {
    /// The most bytes one carrier holds (a key types one character: up to four bytes).
    pub const CAPACITY: usize = 8;

    pub fn new() -> Self {
        Self {
            bytes: [0; Self::CAPACITY],
            len: 0,
        }
    }

    /// A carrier holding `c`, for callers that already have a `char` (a test or `simulate`). The
    /// same filter as `fill_with`: a control character (NUL, a line feed, DEL, ...) leaves it empty.
    pub fn from_char(c: char) -> Self {
        let mut text = Self::new();
        if !c.is_control() {
            let len = c.encode_utf8(&mut text.bytes).len();
            text.len = len as u8;
        }
        text
    }

    /// Lets `fill` write into the carrier's own bytes and return how many it wrote (what a C
    /// library's `get_utf8` does), so no other copy is made. A length that does not fit, bytes that
    /// are not UTF-8 or a control character leave the carrier empty and the bytes wiped.
    pub fn fill_with(&mut self, fill: impl FnOnce(&mut [u8]) -> usize) {
        self.len = 0;
        let wrote = fill(&mut self.bytes);
        // A C library writes a NUL after the text and reports the length it wanted: a text of
        // eight bytes or more does not fit with its NUL.
        if wrote == 0 || wrote >= Self::CAPACITY {
            wipe(&mut self.bytes);
            return;
        }
        match std::str::from_utf8(&self.bytes[..wrote]) {
            Ok(text) if !text.chars().any(char::is_control) => self.len = wrote as u8,
            _ => wipe(&mut self.bytes),
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for SecretText {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SecretText {
    fn drop(&mut self) {
        wipe(&mut self.bytes);
        self.len = 0;
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<secret>")
    }
}

/// One page of anonymous memory of its own, so no other allocation shares it: locked in RAM where
/// the system allows (best effort), kept out of core dumps and zeroed in a forked child. Unmapped
/// (after a wipe and an unlock) on drop. Not a type of the password's API: `SecretBuf` owns one.
struct Page {
    ptr: std::ptr::NonNull<u8>,
    size: usize,
    locked: bool,
}

// SAFETY: the page is uniquely owned; no pointer to it is shared.
unsafe impl Send for Page {}
unsafe impl Sync for Page {}

impl Page {
    fn new() -> Self {
        // SAFETY: `sysconf` has no preconditions.
        let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
        let size = SECRET_CAP.next_multiple_of(page.max(1));
        // SAFETY: an anonymous private mapping with no address hint.
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert!(map != libc::MAP_FAILED, "no memory for a password buffer");
        // Best effort, each: out of swap, out of core dumps, empty in a forked child.
        // SAFETY: the range is the mapping just made.
        let locked = unsafe {
            libc::madvise(map, size, libc::MADV_DONTDUMP);
            libc::madvise(map, size, libc::MADV_WIPEONFORK);
            libc::mlock(map, size) == 0
        };
        Self {
            ptr: std::ptr::NonNull::new(map.cast()).expect("mmap does not return null"),
            size,
            locked,
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `size >= SECRET_CAP` bytes of a live mapping, zero-filled at creation.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), SECRET_CAP) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as `bytes`, and `&mut self` is the only way to the mapping.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), SECRET_CAP) }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: the whole mapping, wiped first (the volatile wipe, then unlocked, then unmapped).
        unsafe {
            wipe(std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.size));
            if self.locked {
                libc::munlock(self.ptr.as_ptr().cast(), self.size);
            }
            libc::munmap(self.ptr.as_ptr().cast(), self.size);
        }
    }
}

/// The password: [`SECRET_CAP`] bytes in a page of their own, mapped at creation and never again.
/// Wiped (and unlocked and unmapped) on drop. Deliberately not `Hash`, `Clone`, `PartialEq`,
/// `Display` or `Serialize`.
pub struct SecretBuf {
    page: Page,
    len: usize,
    chars: usize,
}

impl SecretBuf {
    pub fn new() -> Self {
        Self {
            page: Page::new(),
            len: 0,
            chars: 0,
        }
    }

    /// Bytes held.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Characters held.
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// The bytes held. Only the engine's own submit path reads them.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.page.bytes()[..self.len]
    }

    /// The byte offset of the `index`th character (`self.len` for the end).
    fn offset_of(&self, index: usize) -> usize {
        if index >= self.chars {
            return self.len;
        }
        let mut seen = 0;
        for (at, byte) in self.as_bytes().iter().enumerate() {
            if byte & 0xC0 != 0x80 {
                if seen == index {
                    return at;
                }
                seen += 1;
            }
        }
        self.len
    }

    /// Inserts the character(s) of `text` before character `index`. `false`, with nothing
    /// changed, when they would not fit in [`SECRET_CAP`].
    pub fn insert(&mut self, index: usize, text: &SecretText) -> bool {
        let new = text.as_bytes();
        if new.is_empty() || self.len + new.len() > SECRET_CAP {
            return false;
        }
        let at = self.offset_of(index);
        let len = self.len;
        let bytes = self.page.bytes_mut();
        bytes.copy_within(at..len, at + new.len());
        bytes[at..at + new.len()].copy_from_slice(new);
        self.len += new.len();
        // A key types characters; count what was added, not the keys.
        self.chars += new.iter().filter(|b| **b & 0xC0 != 0x80).count();
        true
    }

    /// Removes character `index`. `false` when there is none.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.chars {
            return false;
        }
        let at = self.offset_of(index);
        let len = self.len;
        let bytes = self.page.bytes_mut();
        let mut end = at + 1;
        while end < len && bytes[end] & 0xC0 == 0x80 {
            end += 1;
        }
        let gone = end - at;
        bytes.copy_within(end..len, at);
        wipe(&mut bytes[len - gone..len]);
        self.len -= gone;
        self.chars -= 1;
        true
    }

    /// Wipes every byte (not only the used ones) and empties the buffer.
    pub fn wipe(&mut self) {
        wipe(self.page.bytes_mut());
        self.len = 0;
        self.chars = 0;
    }

    /// The backing store, to prove in a test that a wipe zeroed it all.
    #[cfg(test)]
    fn backing(&self) -> &[u8] {
        self.page.bytes()
    }
}

impl Default for SecretBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SecretBuf {
    fn drop(&mut self) {
        // The page wipes and unmaps itself; the buffer's own wipe comes first so a reader of a
        // leaked mapping sees zeros even before the page drops.
        self.wipe();
    }
}

impl std::fmt::Debug for SecretBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<secret len={}>", self.len)
    }
}

/// The socket the engine writes a submitted password to: a duplicate of a descriptor the app
/// gave, owned (and closed) by the engine.
pub struct SubmitSink {
    fd: OwnedFd,
}

impl SubmitSink {
    /// Duplicates `fd` (close-on-exec). `Err` when it is not an open socket.
    pub fn from_fd_number(fd: RawFd) -> io::Result<Self> {
        // SAFETY: `fstat` only reads the descriptor number; a bad one is an `EBADF` error.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut stat) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if stat.st_mode & libc::S_IFMT != libc::S_IFSOCK {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the submit sink must be a socket",
            ));
        }
        // SAFETY: `F_DUPFD_CLOEXEC` returns a new descriptor this code owns, or -1.
        let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if dup < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `dup` is a fresh descriptor nobody else owns.
        Ok(Self {
            fd: unsafe { OwnedFd::from_raw_fd(dup) },
        })
    }

    /// One non-blocking attempt to write the frame. `true` only when all of it went.
    fn send(&self, password: &[u8]) -> bool {
        let fd = self.fd.as_raw_fd();
        send_frame(
            |parts| {
                let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
                message.msg_iov = parts.as_ptr() as *mut libc::iovec;
                message.msg_iovlen = parts.len() as _;
                loop {
                    // SAFETY: `IoSlice` has the layout of `iovec`; `message` points at the
                    // caller's slices for the length of the call.
                    let sent = unsafe {
                        libc::sendmsg(fd, &message, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT)
                    };
                    if sent >= 0 {
                        return Ok(sent as usize);
                    }
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
            },
            password,
        )
    }
}

/// The frame a submit writes: `u32 length (little endian)` then the bytes, as two slices so the
/// password is not copied into a third buffer. `send` gets them once and says how many bytes went;
/// the frame is sent only if all of it did, so a short write is a failed attempt (the reader sees a
/// truncated frame, then EOF, and fails). No retry: this runs on the loop thread.
pub(crate) fn send_frame(
    send: impl FnOnce(&[IoSlice<'_>]) -> io::Result<usize>,
    password: &[u8],
) -> bool {
    debug_assert!(password.len() <= SECRET_CAP);
    let header = (password.len() as u32).to_le_bytes();
    let parts = [IoSlice::new(&header), IoSlice::new(password)];
    matches!(send(&parts), Ok(sent) if sent == header.len() + password.len())
}

/// What Enter did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submit {
    /// An empty field, or no sink armed: nothing was sent. The field is wiped.
    Nothing,
    /// The engine tried to send `length` bytes; `sent` says whether all of them went. A failed
    /// attempt closes the sink, so the reader sees EOF. The field is wiped.
    Attempted { length: usize, sent: bool },
}

/// The state of a `secret_input` besides the shape a text input has: the password, the bullet,
/// the sink and the clocks that wipe it.
pub struct SecretField {
    buf: SecretBuf,
    /// The caret, as a character index into the password (what `content` shows as bullets).
    caret: usize,
    bullet: char,
    sink: Option<SubmitSink>,
    /// When something was last typed (the idle wipe's clock); `None` while empty.
    last_activity: Option<Instant>,
    /// When focus was lost with something typed (the focus wipe's clock).
    unfocused_since: Option<Instant>,
}

impl SecretField {
    pub fn new() -> Self {
        Self {
            buf: SecretBuf::new(),
            caret: 0,
            bullet: DEFAULT_BULLET,
            sink: None,
            last_activity: None,
            unfocused_since: None,
        }
    }

    /// Characters typed.
    pub fn length(&self) -> usize {
        self.buf.chars()
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn set_caret(&mut self, caret: usize) {
        self.caret = caret.min(self.buf.chars());
    }

    pub fn bullet(&self) -> char {
        self.bullet
    }

    pub fn set_bullet(&mut self, bullet: char) {
        self.bullet = bullet;
    }

    /// Whether a sink is armed.
    pub fn armed(&self) -> bool {
        self.sink.is_some()
    }

    /// Arms the sink (the old one, if any, is closed), or disarms it with `None`.
    pub fn set_sink(&mut self, sink: Option<SubmitSink>) {
        self.sink = sink;
    }

    /// What `content` shows: one bullet per character.
    pub fn bullets(&self) -> String {
        std::iter::repeat_n(self.bullet, self.buf.chars()).collect()
    }

    /// Types `text` at the caret. `false` when it was ignored (the cap).
    pub fn type_text(&mut self, text: &SecretText, now: Instant) -> bool {
        let before = self.buf.chars();
        if !self.buf.insert(self.caret, text) {
            return false;
        }
        self.caret += self.buf.chars() - before;
        self.last_activity = Some(now);
        true
    }

    /// Backspace. `true` if a character went.
    pub fn backspace(&mut self, now: Instant) -> bool {
        if self.caret == 0 || !self.buf.remove(self.caret - 1) {
            return false;
        }
        self.caret -= 1;
        self.touch(now);
        true
    }

    /// Delete. `true` if a character went.
    pub fn delete(&mut self, now: Instant) -> bool {
        if !self.buf.remove(self.caret) {
            return false;
        }
        self.touch(now);
        true
    }

    fn touch(&mut self, now: Instant) {
        self.last_activity = (!self.buf.is_empty()).then_some(now);
    }

    /// Wipes the password and puts the caret home. `true` if there was something.
    pub fn clear(&mut self) -> bool {
        let had = !self.buf.is_empty();
        self.buf.wipe();
        self.caret = 0;
        self.last_activity = None;
        self.unfocused_since = None;
        had
    }

    /// Enter: sends the password to the sink, once, and wipes.
    pub fn submit(&mut self) -> Submit {
        let length = self.buf.chars();
        if self.buf.is_empty() || self.sink.is_none() {
            self.clear();
            return Submit::Nothing;
        }
        let sent = self
            .sink
            .as_ref()
            .is_some_and(|sink| sink.send(self.buf.as_bytes()));
        if !sent {
            // The reader sees EOF and ends its attempt.
            self.sink = None;
        }
        self.clear();
        Submit::Attempted { length, sent }
    }

    /// Focus left the field at `now`: the 15 s clock starts here, not at the next frame.
    pub fn focus_lost(&mut self, now: Instant) {
        if !self.buf.is_empty() {
            self.unfocused_since = Some(now);
        }
    }

    /// Focus arrived: the lost-focus clock stops.
    pub fn focus_gained(&mut self) {
        self.unfocused_since = None;
    }

    /// The time-based wipes. `focused` is whether the node has keyboard focus. `true` if the
    /// password was wiped now.
    pub fn tick(&mut self, focused: bool, now: Instant) -> bool {
        if self.buf.is_empty() {
            self.unfocused_since = None;
            return false;
        }
        let due = if focused {
            self.unfocused_since = None;
            self.last_activity
                .is_some_and(|at| now.saturating_duration_since(at) >= IDLE_WIPE)
        } else {
            let since = *self.unfocused_since.get_or_insert(now);
            now.saturating_duration_since(since) >= FOCUS_LOST_WIPE
        };
        if due {
            self.clear();
        }
        due
    }

    /// When `tick` next has something to do, for a wake-up; `None` with nothing typed.
    pub fn next_deadline(&self, focused: bool, now: Instant) -> Option<Instant> {
        if self.buf.is_empty() {
            return None;
        }
        Some(if focused {
            self.last_activity.unwrap_or(now) + IDLE_WIPE
        } else {
            self.unfocused_since.unwrap_or(now) + FOCUS_LOST_WIPE
        })
    }
}

impl Drop for SecretField {
    fn drop(&mut self) {
        // The buffer wipes itself too; the field says so itself rather than rely on field order.
        self.buf.wipe();
    }
}

impl Default for SecretField {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SecretField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<secret len={}>", self.buf.chars())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    fn text(s: &str) -> SecretText {
        let mut t = SecretText::new();
        t.fill_with(|buf| {
            buf[..s.len()].copy_from_slice(s.as_bytes());
            s.len()
        });
        t
    }

    fn type_all(field: &mut SecretField, s: &str, now: Instant) {
        for c in s.chars() {
            assert!(field.type_text(&SecretText::from_char(c), now));
        }
    }

    #[test]
    fn the_carrier_wipes_and_does_not_print() {
        let t = text("p");
        assert_eq!(format!("{t:?}"), "<secret>");
        assert_eq!(t.as_bytes(), b"p");
        let mut t = t;
        let at: *const u8 = t.bytes.as_ptr();
        // Drop in place so the same memory can be read back.
        // SAFETY: `t` is not used again; the memory is still the stack slot of `t`.
        unsafe { std::ptr::drop_in_place(&mut t) };
        let after = unsafe { std::slice::from_raw_parts(at, SecretText::CAPACITY) };
        assert!(after.iter().all(|b| *b == 0));
        std::mem::forget(t);
    }

    #[test]
    fn from_char_has_the_same_control_filter_as_the_xkb_path() {
        for c in ['\0', '\n', '\r', '\t', '\u{7f}', '\u{8}', '\u{85}'] {
            assert!(SecretText::from_char(c).is_empty(), "{c:?}");
        }
        assert_eq!(SecretText::from_char(' ').as_bytes(), b" ");
        assert_eq!(SecretText::from_char('é').len(), 2);
        let mut field = SecretField::new();
        assert!(!field.type_text(&SecretText::from_char('\n'), Instant::now()));
        assert_eq!(field.length(), 0);
    }

    #[test]
    fn the_buffer_lives_in_a_page_of_its_own() {
        let buf = SecretBuf::new();
        let at = buf.backing().as_ptr() as usize;
        // SAFETY: `sysconf` has no preconditions.
        let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap();
        assert!(at.is_multiple_of(page), "page aligned");
        assert!(buf.page.size >= SECRET_CAP && buf.page.size.is_multiple_of(page));
    }

    #[test]
    fn the_focus_clock_starts_when_focus_is_lost() {
        let start = Instant::now();
        let mut field = SecretField::new();
        type_all(&mut field, "abc", start);
        // No tick in between: the instant of the loss is what counts.
        field.focus_lost(start + Duration::from_secs(2));
        assert!(!field.tick(false, start + FOCUS_LOST_WIPE));
        assert!(field.tick(false, start + Duration::from_secs(2) + FOCUS_LOST_WIPE));
        type_all(&mut field, "abc", start);
        field.focus_lost(start);
        field.focus_gained();
        assert!(!field.tick(false, start + FOCUS_LOST_WIPE));
    }

    #[test]
    fn the_carrier_refuses_what_is_not_one_clean_text() {
        let mut t = SecretText::new();
        t.fill_with(|_| 0);
        assert!(t.is_empty());
        // Does not fit with its NUL.
        t.fill_with(|buf| {
            buf.fill(b'a');
            SecretText::CAPACITY
        });
        assert!(t.is_empty());
        assert!(t.bytes.iter().all(|b| *b == 0));
        t.fill_with(|buf| {
            buf[0] = 0xFF;
            1
        });
        assert!(t.is_empty());
        t.fill_with(|buf| {
            buf[0] = 0x07;
            1
        });
        assert!(t.is_empty());
        assert_eq!(text("é").len(), 2);
    }

    #[test]
    fn the_buffer_never_grows_past_its_cap_and_never_moves() {
        let mut buf = SecretBuf::new();
        let base = buf.backing().as_ptr();
        for _ in 0..SECRET_CAP {
            assert!(buf.insert(buf.chars(), &SecretText::from_char('x')));
        }
        assert!(!buf.insert(buf.chars(), &SecretText::from_char('y')));
        assert!(!buf.insert(0, &SecretText::from_char('y')));
        assert_eq!((buf.len(), buf.chars()), (SECRET_CAP, SECRET_CAP));
        assert_eq!(buf.backing().as_ptr(), base);
        assert_eq!(buf.backing().len(), SECRET_CAP);
    }

    #[test]
    fn a_wide_character_that_does_not_fit_changes_nothing() {
        let mut buf = SecretBuf::new();
        for _ in 0..SECRET_CAP - 1 {
            assert!(buf.insert(buf.chars(), &SecretText::from_char('x')));
        }
        assert!(!buf.insert(buf.chars(), &SecretText::from_char('é')));
        assert_eq!((buf.len(), buf.chars()), (SECRET_CAP - 1, SECRET_CAP - 1));
    }

    #[test]
    fn editing_in_the_middle_counts_characters_not_bytes() {
        let mut field = SecretField::new();
        let now = Instant::now();
        type_all(&mut field, "aéb", now);
        assert_eq!((field.length(), field.caret()), (3, 3));
        field.set_caret(1);
        assert!(field.type_text(&SecretText::from_char('z'), now));
        assert_eq!(field.buf.as_bytes(), "azéb".as_bytes());
        assert!(field.backspace(now));
        assert!(field.delete(now));
        assert_eq!(field.buf.as_bytes(), b"ab");
        assert_eq!(field.bullets(), "\u{2022}\u{2022}");
        field.set_caret(0);
        assert!(!field.backspace(now));
        field.set_caret(9);
        assert_eq!(field.caret(), 2);
        assert!(!field.delete(now));
    }

    #[test]
    fn a_wipe_leaves_every_backing_byte_zero() {
        let mut field = SecretField::new();
        type_all(&mut field, "S3NTINEL-pw", Instant::now());
        assert!(field.buf.backing().iter().any(|b| *b != 0));
        // The freed tail of a removal is zero too.
        assert!(field.backspace(Instant::now()));
        assert_eq!(
            field.buf.backing()[field.buf.len()..]
                .iter()
                .filter(|b| **b != 0)
                .count(),
            0
        );
        let at = field.buf.backing().as_ptr();
        assert!(field.clear());
        // SAFETY: the Vec is alive and its allocation never moves; read through the raw pointer,
        // not through `len`.
        let backing = unsafe { std::slice::from_raw_parts(at, SECRET_CAP) };
        assert!(backing.iter().all(|b| *b == 0));
        assert_eq!((field.length(), field.caret()), (0, 0));
    }

    #[test]
    fn debug_never_shows_the_password() {
        let mut field = SecretField::new();
        type_all(&mut field, "S3NTINEL-pw", Instant::now());
        for shown in [format!("{field:?}"), format!("{:?}", field.buf)] {
            assert!(!shown.contains("S3N") && !shown.contains('w'));
            assert!(shown.contains("<secret len="));
        }
    }

    fn sink_pair() -> (SubmitSink, UnixStream) {
        let (mine, theirs) = UnixStream::pair().unwrap();
        let sink = SubmitSink::from_fd_number(mine.as_raw_fd()).unwrap();
        // The engine owns a duplicate: the app's own end may close.
        drop(mine);
        (sink, theirs)
    }

    #[test]
    fn submit_writes_the_length_and_the_bytes_once_and_wipes() {
        let mut field = SecretField::new();
        let (sink, mut reader) = sink_pair();
        field.set_sink(Some(sink));
        type_all(&mut field, "pé s", Instant::now());
        assert_eq!(
            field.submit(),
            Submit::Attempted {
                length: 4,
                sent: true
            }
        );
        assert_eq!(field.length(), 0);
        let mut frame = [0u8; 4 + 5];
        reader.read_exact(&mut frame).unwrap();
        assert_eq!(u32::from_le_bytes(frame[..4].try_into().unwrap()), 5);
        assert_eq!(&frame[4..], "pé s".as_bytes());
        // Armed still: a second submit with nothing typed sends nothing.
        assert_eq!(field.submit(), Submit::Nothing);
        reader.set_nonblocking(true).unwrap();
        assert_eq!(
            reader.read(&mut [0u8; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn submit_with_an_empty_field_or_no_sink_does_nothing_and_wipes() {
        let mut field = SecretField::new();
        let now = Instant::now();
        type_all(&mut field, "abc", now);
        assert_eq!(field.submit(), Submit::Nothing);
        assert_eq!(field.length(), 0);
        let (sink, _reader) = sink_pair();
        field.set_sink(Some(sink));
        assert_eq!(field.submit(), Submit::Nothing);
        assert!(field.armed());
    }

    #[test]
    fn a_closed_reader_fails_the_attempt_without_a_signal() {
        let mut field = SecretField::new();
        let (sink, reader) = sink_pair();
        field.set_sink(Some(sink));
        drop(reader);
        type_all(&mut field, "abc", Instant::now());
        assert_eq!(
            field.submit(),
            Submit::Attempted {
                length: 3,
                sent: false
            }
        );
        assert!(!field.armed(), "a failed attempt closes the sink");
        assert_eq!(field.length(), 0);
    }

    #[test]
    fn a_full_socket_fails_at_once_and_the_reader_sees_the_end() {
        let mut field = SecretField::new();
        let (mine, mut reader) = UnixStream::pair().unwrap();
        mine.set_nonblocking(true).unwrap();
        field.set_sink(Some(SubmitSink::from_fd_number(mine.as_raw_fd()).unwrap()));
        // Fill the socket buffer: the next send would block.
        let filler = [0u8; 4096];
        let mut filled = 0usize;
        while let Ok(n) = io::Write::write(&mut &mine, &filler) {
            filled += n;
        }
        assert!(filled > 0);
        drop(mine);
        type_all(&mut field, "abc", Instant::now());
        let started = Instant::now();
        assert_eq!(
            field.submit(),
            Submit::Attempted {
                length: 3,
                sent: false
            }
        );
        assert!(started.elapsed() < Duration::from_millis(500), "no waiting");
        assert!(!field.armed());
        // Drain the filler: what follows is the end of the stream, not a frame.
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(rest.len(), filled);
    }

    #[test]
    fn a_short_write_is_a_failed_attempt() {
        let password = b"abcdef";
        let sent = send_frame(
            |parts| Ok(parts.iter().map(|p| p.len()).sum::<usize>() - 1),
            password,
        );
        assert!(!sent);
        assert!(send_frame(
            |parts| Ok(parts.iter().map(|p| p.len()).sum()),
            password
        ));
        assert!(!send_frame(
            |_| Err(io::ErrorKind::WouldBlock.into()),
            password
        ));
        assert!(!send_frame(
            |_| Err(io::ErrorKind::BrokenPipe.into()),
            password
        ));
        // The framing itself.
        let mut seen = Vec::new();
        send_frame(
            |parts| {
                for part in parts {
                    seen.extend_from_slice(part);
                }
                Ok(seen.len())
            },
            b"xy",
        );
        assert_eq!(seen, [2, 0, 0, 0, b'x', b'y']);
    }

    #[test]
    fn a_sink_must_be_a_socket() {
        let (read, _write) = std::io::pipe().unwrap();
        assert!(SubmitSink::from_fd_number(read.as_raw_fd()).is_err());
        assert!(SubmitSink::from_fd_number(-1).is_err());
    }

    #[test]
    fn it_wipes_after_idle_and_after_focus_loss() {
        let start = Instant::now();
        let mut field = SecretField::new();
        type_all(&mut field, "abc", start);
        assert!(!field.tick(true, start + IDLE_WIPE - Duration::from_secs(1)));
        assert_eq!(field.next_deadline(true, start), Some(start + IDLE_WIPE));
        assert!(field.tick(true, start + IDLE_WIPE));
        assert_eq!(field.length(), 0);
        assert!(field.buf.backing().iter().all(|b| *b == 0));

        type_all(&mut field, "abc", start);
        // Focus lost at `start`; the clock starts at the first tick without focus.
        assert!(!field.tick(false, start));
        assert!(!field.tick(false, start + FOCUS_LOST_WIPE - Duration::from_secs(1)));
        assert!(field.tick(false, start + FOCUS_LOST_WIPE));
        assert_eq!(field.length(), 0);

        // Focus coming back in time restarts the countdown.
        type_all(&mut field, "abc", start);
        assert!(!field.tick(false, start));
        assert!(!field.tick(true, start + FOCUS_LOST_WIPE - Duration::from_secs(1)));
        assert!(!field.tick(false, start + FOCUS_LOST_WIPE));
        assert_eq!(field.length(), 3);
        assert_eq!(
            field.next_deadline(false, start),
            Some(start + FOCUS_LOST_WIPE + FOCUS_LOST_WIPE)
        );
    }

    #[test]
    fn typing_restarts_the_idle_clock() {
        let start = Instant::now();
        let mut field = SecretField::new();
        type_all(&mut field, "ab", start);
        let later = start + IDLE_WIPE - Duration::from_secs(1);
        assert!(field.type_text(&SecretText::from_char('c'), later));
        assert!(!field.tick(true, start + IDLE_WIPE));
        assert!(field.tick(true, later + IDLE_WIPE));
    }
}
