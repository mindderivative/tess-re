//! The real libpam: about a dozen declarations, loaded with `dlopen` at run time. There is no
//! link-time dependency, so the helper builds on a machine with no PAM headers and no
//! `libpam.so` development symlink; a machine with no `libpam.so.0` at run time makes every
//! attempt *unavailable* (exit status 2), never a grant.
//!
//! The one `pam_authenticate` call of the helper is in [`Libpam::run`]. The service name is
//! [`crate::pam::SERVICE`], a constant. The password reaches PAM only through the conversation
//! callback, in a response libc allocated (libpam frees it with `free`, so a Rust allocation
//! would be undefined behavior).

use std::ffi::{CStr, c_char, c_int, c_void};

use crate::pam::{Answer, Codes, Conversation, Pam, PamError, SERVICE, Style, code};

/// `PAM_SILENT`: modules print nothing of their own.
const PAM_SILENT: c_int = 0x8000;
/// `PAM_DISALLOW_NULL_AUTHTOK`: an empty password never authenticates.
const PAM_DISALLOW_NULL_AUTHTOK: c_int = 0x0001;
/// `PAM_DATA_SILENT`: `pam_end` does not run the modules' cleanup that could print.
const PAM_DATA_SILENT: c_int = 0x4000_0000;
/// `PAM_BUF_ERR`.
const PAM_BUF_ERR: c_int = 5;
/// More messages than this in one conversation call is a misbehaving module.
const MAX_MESSAGES: c_int = 32;

#[repr(C)]
pub(crate) struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
pub(crate) struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

type ConvFn = unsafe extern "C" fn(
    c_int,
    *mut *const PamMessage,
    *mut *mut PamResponse,
    *mut c_void,
) -> c_int;

#[repr(C)]
pub(crate) struct PamConv {
    conv: Option<ConvFn>,
    appdata_ptr: *mut c_void,
}

type StartFn =
    unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
type EndFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FlagsFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

/// The functions the helper uses.
pub struct Libpam {
    start: StartFn,
    end: EndFn,
    authenticate: FlagsFn,
    acct_mgmt: FlagsFn,
    /// The `dlopen` handle, for the test-only lookup of `pam_start_confdir`.
    #[cfg_attr(not(feature = "confdir-tests"), allow(dead_code))]
    library: *mut c_void,
}

/// Looks `name` up in `library`.
fn lookup(library: *mut c_void, name: &CStr) -> Option<*mut c_void> {
    // SAFETY: `library` is a live `dlopen` handle and `name` is NUL-terminated.
    let symbol = unsafe { libc::dlsym(library, name.as_ptr()) };
    (!symbol.is_null()).then_some(symbol)
}

impl Libpam {
    /// Loads `libpam.so.0`; `Err(Load)` when it or a function of it is missing.
    pub fn load() -> Result<Self, PamError> {
        // SAFETY: `dlopen` with a NUL-terminated soname; the handle is never closed.
        let library =
            unsafe { libc::dlopen(c"libpam.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if library.is_null() {
            return Err(PamError::Load);
        }
        let find = |name: &CStr| lookup(library, name).ok_or(PamError::Load);
        // SAFETY: each symbol is the function of that name in Linux-PAM, whose C signatures the
        // type aliases above transcribe.
        unsafe {
            Ok(Self {
                start: std::mem::transmute::<*mut c_void, StartFn>(find(c"pam_start")?),
                end: std::mem::transmute::<*mut c_void, EndFn>(find(c"pam_end")?),
                authenticate: std::mem::transmute::<*mut c_void, FlagsFn>(find(
                    c"pam_authenticate",
                )?),
                acct_mgmt: std::mem::transmute::<*mut c_void, FlagsFn>(find(c"pam_acct_mgmt")?),
                library,
            })
        }
    }

    /// Starts the service, runs `steps` with the live handle and always ends the transaction.
    /// `start` is how the transaction is started (`pam_start`; the test-only module starts it
    /// with a private configuration directory instead).
    pub(crate) fn run<T>(
        &self,
        start: impl FnOnce(*const PamConv, *mut *mut c_void) -> c_int,
        conversation: &mut Conversation<'_>,
        steps: impl FnOnce(&Self, *mut c_void) -> T,
    ) -> Result<T, PamError> {
        let mut slot: &mut Conversation<'_> = conversation;
        let pam_conv = PamConv {
            conv: Some(converse),
            appdata_ptr: (&raw mut slot).cast(),
        };
        let mut handle: *mut c_void = std::ptr::null_mut();
        let started = start(&pam_conv, &mut handle);
        if started != code::SUCCESS || handle.is_null() {
            // A failed `pam_start` leaves no handle to end.
            return Err(PamError::Start(started));
        }
        let outcome = steps(self, handle);
        // SAFETY: `handle` came from a successful start and is ended exactly once; `pam_conv` and
        // the conversation it points at are still alive.
        unsafe { (self.end)(handle, PAM_DATA_SILENT) };
        Ok(outcome)
    }

    fn pam_start(&self, user: &CStr) -> impl FnOnce(*const PamConv, *mut *mut c_void) -> c_int {
        let start = self.start;
        let user = user.to_owned();
        move |conv, handle| {
            // SAFETY: the service and user are NUL-terminated; `conv` and `handle` are valid for
            // the call, and libpam copies the conversation structure it is given.
            unsafe { start(SERVICE.as_ptr(), user.as_ptr(), conv, handle) }
        }
    }

    /// `pam_authenticate`, then `pam_acct_mgmt` if it succeeded.
    pub(crate) fn authenticate_steps(&self, handle: *mut c_void) -> Codes {
        // SAFETY: `handle` is a live transaction.
        let authenticate =
            unsafe { (self.authenticate)(handle, PAM_SILENT | PAM_DISALLOW_NULL_AUTHTOK) };
        let acct_mgmt = (authenticate == code::SUCCESS).then(|| {
            // SAFETY: as above.
            unsafe { (self.acct_mgmt)(handle, PAM_SILENT) }
        });
        Codes {
            authenticate,
            acct_mgmt,
        }
    }

    /// `pam_acct_mgmt` alone, for the self-test.
    pub(crate) fn account_steps(&self, handle: *mut c_void) -> i32 {
        // SAFETY: `handle` is a live transaction.
        unsafe { (self.acct_mgmt)(handle, PAM_SILENT) }
    }

    /// The `dlopen` handle, for the test-only module's lookup.
    #[cfg(feature = "confdir-tests")]
    pub(crate) fn find(&self, name: &CStr) -> Option<*mut c_void> {
        lookup(self.library, name)
    }
}

impl Pam for Libpam {
    fn authenticate(
        &mut self,
        user: &CStr,
        conversation: &mut Conversation<'_>,
    ) -> Result<Codes, PamError> {
        let start = self.pam_start(user);
        self.run(start, conversation, Self::authenticate_steps)
    }

    fn check_account(
        &mut self,
        user: &CStr,
        conversation: &mut Conversation<'_>,
    ) -> Result<i32, PamError> {
        let start = self.pam_start(user);
        self.run(start, conversation, Self::account_steps)
    }
}

/// Frees the response array and every response string in it, wiping each string first.
///
/// # Safety
/// `array` came from `calloc(count, size_of::<PamResponse>())` and each `resp` is null or a
/// `calloc`ed NUL-terminated string.
unsafe fn release(array: *mut PamResponse, count: usize) {
    for index in 0..count {
        // SAFETY: `index < count`, inside the array.
        let response = unsafe { &mut *array.add(index) };
        if !response.resp.is_null() {
            // SAFETY: a NUL-terminated string this module allocated; wiped, then freed.
            unsafe {
                let length = libc::strlen(response.resp);
                crate::sys::wipe(std::slice::from_raw_parts_mut(
                    response.resp.cast::<u8>(),
                    length,
                ));
                libc::free(response.resp.cast());
            }
            response.resp = std::ptr::null_mut();
        }
    }
    // SAFETY: allocated by `calloc` in `converse`.
    unsafe { libc::free(array.cast()) };
}

/// The conversation callback. It answers only through [`Conversation::respond`]; whatever it
/// refuses fails the whole call with `PAM_CONV_ERR` and frees what it allocated.
unsafe extern "C" fn converse(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    if count <= 0
        || count > MAX_MESSAGES
        || messages.is_null()
        || responses.is_null()
        || data.is_null()
    {
        return code::CONV_ERR;
    }
    let count = count as usize;
    // SAFETY: `data` is the address of the `&mut Conversation` slot `Libpam::run` made, alive
    // for the whole transaction, and libpam calls this on the calling thread.
    let conversation: &mut Conversation<'_> =
        unsafe { &mut **data.cast::<&mut Conversation<'_>>() };
    // SAFETY: `calloc` with a size that cannot overflow (`count <= MAX_MESSAGES`).
    let array =
        unsafe { libc::calloc(count, std::mem::size_of::<PamResponse>()) }.cast::<PamResponse>();
    if array.is_null() {
        return PAM_BUF_ERR;
    }
    for index in 0..count {
        // SAFETY: libpam passes `count` message pointers.
        let message = unsafe { *messages.add(index) };
        if message.is_null() {
            // SAFETY: `array` is ours and has `count` zeroed entries.
            unsafe { release(array, count) };
            return code::CONV_ERR;
        }
        // SAFETY: a non-null message of libpam's.
        let style = Style::from_raw(unsafe { (*message).msg_style });
        match conversation.respond(style) {
            Answer::Nothing => {}
            Answer::Refuse => {
                // SAFETY: as above.
                unsafe { release(array, count) };
                return code::CONV_ERR;
            }
            Answer::Password(bytes) => {
                // SAFETY: room for the bytes and a NUL, from libc's allocator, which is what
                // libpam will free it with.
                let copy = unsafe { libc::calloc(bytes.len() + 1, 1) }.cast::<u8>();
                if copy.is_null() {
                    // SAFETY: as above.
                    unsafe { release(array, count) };
                    return PAM_BUF_ERR;
                }
                // SAFETY: `copy` has `bytes.len() + 1` writable bytes, `array` has `count`
                // entries, `index < count`.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len());
                    (*array.add(index)).resp = copy.cast();
                }
            }
        }
    }
    // SAFETY: `responses` is libpam's out parameter.
    unsafe { *responses = array };
    code::SUCCESS
}
