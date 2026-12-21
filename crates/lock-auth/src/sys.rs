//! The helper's contact with the operating system: the process's own hardening, the inherited
//! descriptors, the user it runs as, and the one page that holds the password. Every `unsafe`
//! block of the process-level code is here (the libpam bindings, in `libpam.rs`, are the only
//! other one).

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{Ordering, compiler_fence};

/// The longest password the helper takes (the engine's `SECRET_CAP` is the same number).
pub const MAX_PASSWORD: usize = 1024;

/// The descriptor the password arrives on: a socket the locker made.
pub const PASSWORD_FD: RawFd = 3;
/// The descriptor the result goes out on: a pipe the locker made.
pub const RESULT_FD: RawFd = 4;

/// Overwrites `bytes` with zeros in a way the optimizer may not drop.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// One anonymous page of its own that holds the password: locked in memory where the system
/// allows it (best effort), kept out of core dumps, wiped before it is unmapped.
pub struct SecretBuffer {
    ptr: std::ptr::NonNull<u8>,
    size: usize,
    len: usize,
    locked: bool,
}

impl SecretBuffer {
    pub fn new() -> io::Result<Self> {
        // SAFETY: `sysconf` has no preconditions.
        let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
        let size = MAX_PASSWORD.next_multiple_of(page.max(1));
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
        if map == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the range is the mapping just made; both calls are best effort.
        let locked = unsafe {
            libc::madvise(map, size, libc::MADV_DONTDUMP);
            libc::mlock(map, size) == 0
        };
        Ok(Self {
            ptr: std::ptr::NonNull::new(map.cast()).expect("mmap does not return null"),
            size,
            len: 0,
            locked,
        })
    }

    /// The whole capacity, for a reader to fill.
    pub fn spare(&mut self) -> &mut [u8] {
        // SAFETY: `MAX_PASSWORD <= size` bytes of a live, zero-filled mapping that only
        // `&mut self` reaches.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), MAX_PASSWORD) }
    }

    /// Declares that the first `len` bytes of the capacity are the password.
    pub fn set_len(&mut self, len: usize) {
        self.len = len.min(MAX_PASSWORD);
    }

    /// The password.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: as `spare`, and `len <= MAX_PASSWORD`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// Wipes every byte of the capacity, not only the used ones.
    pub fn wipe(&mut self) {
        wipe(self.spare());
        self.len = 0;
    }

    /// Whether the page is locked in memory.
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// The backing store, to prove in a test that a wipe zeroed all of it.
    #[cfg(test)]
    pub fn backing(&self) -> &[u8] {
        // SAFETY: as `spare`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), MAX_PASSWORD) }
    }
}

impl Drop for SecretBuffer {
    fn drop(&mut self) {
        self.wipe();
        // SAFETY: the whole mapping, unlocked (if it was) and unmapped once.
        unsafe {
            if self.locked {
                libc::munlock(self.ptr.as_ptr().cast(), self.size);
            }
            libc::munmap(self.ptr.as_ptr().cast(), self.size);
        }
    }
}

impl std::fmt::Debug for SecretBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<secret len={}>", self.len)
    }
}

/// No core dumps and not dumpable, so a same-user process can neither read this process's memory
/// through `/proc` nor attach to it. Deliberately **not** `no_new_privs`: it would stop PAM's
/// setuid `unix_chkpwd` from reading the shadow file, and no password could ever be right.
pub fn harden() -> io::Result<()> {
    // SAFETY: `prctl` with `PR_SET_DUMPABLE` takes plain integers.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `none` outlives the call.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A new session, so a signal meant for the locker's terminal does not reach the helper. Best
/// effort: the locker's spawn asks for it too, and a process that already leads a session cannot.
pub fn new_session() {
    // SAFETY: `setsid` has no preconditions; failure is fine.
    unsafe { libc::setsid() };
}

/// What is wrong with the descriptors the locker handed over.
#[derive(Debug)]
pub enum FdError {
    /// Descriptor 3 is not a socket.
    PasswordNotSocket,
    /// Descriptor 4 is not a pipe.
    ResultNotPipe,
    Os(io::Error),
}

fn file_type(fd: RawFd) -> io::Result<libc::mode_t> {
    // SAFETY: `fstat` only reads the descriptor number into a struct this call owns.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(stat.st_mode & libc::S_IFMT)
}

/// The two inherited ends, validated: the password's socket and the result's pipe.
pub struct Inherited {
    pub password: UnixStream,
    pub result: File,
}

/// Takes over the descriptors: 3 must be a socket and 4 a pipe; `/dev/null` becomes 0, 1 and 2
/// (opened above 4 first, so a closed 0-2 cannot shift 3 and 4); every other descriptor is
/// closed; 3 and 4 get close-on-exec so a PAM child (`unix_chkpwd`, `pam_exec`) cannot inherit
/// the result pipe's write end.
pub fn take_descriptors() -> Result<Inherited, FdError> {
    if file_type(PASSWORD_FD).map_err(FdError::Os)? != libc::S_IFSOCK {
        return Err(FdError::PasswordNotSocket);
    }
    if file_type(RESULT_FD).map_err(FdError::Os)? != libc::S_IFIFO {
        return Err(FdError::ResultNotPipe);
    }
    // SAFETY: plain system calls on descriptors this process owns; `open` and `fcntl` results
    // are checked, and the new descriptors are not used after `close_range` below.
    unsafe {
        let path = c"/dev/null";
        let mut null = libc::open(path.as_ptr(), libc::O_RDWR);
        if null < 0 {
            return Err(FdError::Os(io::Error::last_os_error()));
        }
        if null <= RESULT_FD {
            let high = libc::fcntl(null, libc::F_DUPFD, RESULT_FD + 1);
            libc::close(null);
            if high < 0 {
                return Err(FdError::Os(io::Error::last_os_error()));
            }
            null = high;
        }
        for target in 0..=2 {
            if libc::dup2(null, target) < 0 {
                return Err(FdError::Os(io::Error::last_os_error()));
            }
        }
        close_from(RESULT_FD + 1);
        for fd in [PASSWORD_FD, RESULT_FD] {
            if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
                return Err(FdError::Os(io::Error::last_os_error()));
            }
        }
        Ok(Inherited {
            password: UnixStream::from_raw_fd(PASSWORD_FD),
            result: File::from_raw_fd(RESULT_FD),
        })
    }
}

/// Closes every descriptor from `first` up.
///
/// # Safety
/// The caller must not use any descriptor numbered `first` or more afterwards.
unsafe fn close_from(first: RawFd) {
    // SAFETY: `close_range` takes plain integers; the caller owns the closed descriptors.
    let done = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            first as libc::c_uint,
            libc::c_uint::MAX,
            0,
        )
    };
    if done == 0 {
        return;
    }
    // A kernel without `close_range` (before 5.9): close up to the soft limit, bounded.
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` outlives the call.
    let known = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0;
    let top = (if known {
        limit.rlim_cur.min(65_536)
    } else {
        1024
    }) as RawFd;
    for fd in first..top {
        // SAFETY: closing a number that may not be open is harmless.
        unsafe { libc::close(fd) };
    }
}

/// Empties the environment, so nothing a PAM module reads with `getenv` can come through it. This
/// is **not** what keeps `LD_LIBRARY_PATH` and `LD_PRELOAD` out: the dynamic loader read those
/// before `main` ran. The protection against them is that the locker (and the installer, with
/// `env -i`) starts the helper with an empty environment, and that the helper refuses to run at all
/// when it was not ([`require_empty_environment`], checked before `dlopen`).
pub fn clear_environment() {
    // SAFETY: the helper is single-threaded when it runs this, before any other code reads the
    // environment.
    unsafe { libc::clearenv() };
}

/// The helper was started with an environment: its name is the only thing said.
#[derive(Debug, PartialEq, Eq)]
pub struct EnvironmentNotEmpty;

/// `Ok` only when `names` (the names of the environment at entry) is empty. A spawner that is not
/// the locker (a person at a shell, a caller that passes `LD_PRELOAD`) gets no answer a locker
/// would trust.
pub fn require_empty_environment(
    mut names: impl Iterator<Item = std::ffi::OsString>,
) -> Result<(), EnvironmentNotEmpty> {
    match names.next() {
        None => Ok(()),
        Some(_) => Err(EnvironmentNotEmpty),
    }
}

/// The account name of the user this process runs as: `getuid` and `getpwuid_r`, no argument or
/// environment variable.
pub fn current_user() -> io::Result<CString> {
    // SAFETY: `getuid` has no preconditions.
    let uid = unsafe { libc::getuid() };
    // SAFETY: `sysconf` has no preconditions.
    let hint = unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) };
    let mut size = usize::try_from(hint)
        .ok()
        .filter(|n| *n > 0)
        .unwrap_or(16 * 1024);
    loop {
        let mut buffer = vec![0 as libc::c_char; size];
        // SAFETY: an all-zero `passwd` is a valid value to be filled in.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: the buffer and the entry outlive the call; `found` receives a pointer into them.
        let code = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut found,
            )
        };
        if code == libc::ERANGE && size < 1 << 20 {
            size *= 2;
            continue;
        }
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        if found.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no account for this uid",
            ));
        }
        // SAFETY: `found` is non-null, so `pw_name` is a NUL-terminated string in `buffer`.
        let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
        return Ok(name.to_owned());
    }
}

/// Whether `/proc/self/status` says `NoNewPrivs: 1`. `None` when it cannot be read.
pub fn no_new_privs() -> Option<bool> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("NoNewPrivs:"))
        .map(|value| value.trim() == "1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wipe_zeroes_the_whole_backing_store_not_only_the_used_bytes() {
        let mut buffer = SecretBuffer::new().expect("a page");
        buffer.spare().fill(0xAB);
        buffer.set_len(5);
        assert_eq!(buffer.bytes(), &[0xAB; 5]);
        buffer.wipe();
        assert_eq!(buffer.bytes().len(), 0);
        assert!(buffer.backing().iter().all(|b| *b == 0));
    }

    #[test]
    fn the_buffer_never_prints_its_bytes() {
        let mut buffer = SecretBuffer::new().expect("a page");
        buffer.spare()[..3].copy_from_slice(b"pwd");
        buffer.set_len(3);
        assert_eq!(format!("{buffer:?}"), "<secret len=3>");
    }

    #[test]
    fn only_an_empty_environment_is_accepted() {
        use std::ffi::OsString;
        assert_eq!(require_empty_environment(std::iter::empty()), Ok(()));
        for names in [vec!["LD_PRELOAD"], vec!["PATH"], vec!["A", "B"], vec![""]] {
            let given = names.into_iter().map(OsString::from);
            assert_eq!(require_empty_environment(given), Err(EnvironmentNotEmpty));
        }
    }

    #[test]
    fn this_process_has_an_account_name() {
        let name = current_user().expect("the test user has a passwd entry");
        assert!(!name.as_bytes().is_empty());
    }

    #[test]
    fn the_test_process_does_not_have_no_new_privs_unless_the_runner_set_it() {
        // Only that the file is readable and parses: the value depends on the runner.
        assert!(no_new_privs().is_some());
    }
}
