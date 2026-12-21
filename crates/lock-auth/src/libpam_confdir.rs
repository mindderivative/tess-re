//! TEST ONLY, compiled only with `--features confdir-tests`: the real libpam, started with
//! `pam_start_confdir` so the stack is read from a directory a test made. It lets CI run the
//! helper's attempt logic against real PAM modules (`pam_exec`, `pam_deny`, `pam_permit`,
//! `pam_echo`, `pam_debug`) as an ordinary user, with no root and nothing in `/etc`.
//!
//! The installed helper is built without this feature (`cargo build --release -p lock-auth`),
//! and nothing in it reads a directory from the environment or the command line: this module's
//! constructor takes the directory as a Rust argument that only a test can pass.
//! `tools/check_lock_auth.py` fails when `pam_start_confdir` appears anywhere else.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::libpam::{Libpam, PamConv};
use crate::pam::{Codes, Conversation, Pam, PamError, SERVICE};

type StartConfdirFn = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    *const PamConv,
    *const c_char,
    *mut *mut c_void,
) -> c_int;

/// libpam with a private configuration directory.
pub struct ConfdirPam {
    inner: Libpam,
    confdir: CString,
    start: StartConfdirFn,
}

impl ConfdirPam {
    /// Loads libpam and `pam_start_confdir`; `Err(Load)` when either is missing.
    pub fn load(confdir: &Path) -> Result<Self, PamError> {
        let inner = Libpam::load()?;
        let symbol = inner.find(c"pam_start_confdir").ok_or(PamError::Load)?;
        let confdir = CString::new(confdir.as_os_str().as_bytes()).map_err(|_| PamError::Load)?;
        Ok(Self {
            // SAFETY: the symbol is `pam_start_confdir`, whose C signature the alias transcribes.
            start: unsafe { std::mem::transmute::<*mut c_void, StartConfdirFn>(symbol) },
            inner,
            confdir,
        })
    }

    fn starter(&self, user: &CStr) -> impl FnOnce(*const PamConv, *mut *mut c_void) -> c_int {
        let start = self.start;
        let confdir = self.confdir.clone();
        let user = user.to_owned();
        move |conv, handle| {
            // SAFETY: NUL-terminated strings, and `conv` and `handle` valid for the call.
            unsafe {
                start(
                    SERVICE.as_ptr(),
                    user.as_ptr(),
                    conv,
                    confdir.as_ptr(),
                    handle,
                )
            }
        }
    }
}

impl Pam for ConfdirPam {
    fn authenticate(
        &mut self,
        user: &CStr,
        conversation: &mut Conversation<'_>,
    ) -> Result<Codes, PamError> {
        let start = self.starter(user);
        self.inner
            .run(start, conversation, Libpam::authenticate_steps)
    }

    fn check_account(
        &mut self,
        user: &CStr,
        conversation: &mut Conversation<'_>,
    ) -> Result<i32, PamError> {
        let start = self.starter(user);
        self.inner.run(start, conversation, Libpam::account_steps)
    }
}
