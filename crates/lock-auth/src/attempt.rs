//! One authentication attempt, start to exit status, and the self-test.
//!
//! The helper's whole contract with the locker is here:
//!
//! * success is **one** byte, [`RESULT_BYTE`], written to the result pipe, then exit status
//!   [`EXIT_GRANTED`] (0);
//! * a refusal writes nothing and exits [`EXIT_DENIED`] (1);
//! * anything the helper could not decide (a bad frame, no PAM, a prompt it cannot answer, an
//!   odd PAM code, a failed write) writes nothing and exits [`EXIT_UNAVAILABLE`] (2).
//!
//! The byte is written in the `Verdict::Granted` arm of [`run_attempt`] and nowhere else
//! (`tools/check_lock_auth.py` checks it), after the password was wiped.

use std::ffi::CStr;
use std::io::Write;
use std::path::Path;

use crate::frame::{ByteSource, read_frame};
use crate::pam::{Conversation, Pam, Verdict, account_usable, judge};
use crate::sys::SecretBuffer;

/// The one byte that means "authenticated". Meaningful only together with exit status 0.
pub const RESULT_BYTE: u8 = 0xA5;

/// Authenticated.
pub const EXIT_GRANTED: u8 = 0;
/// The password or the account was refused.
pub const EXIT_DENIED: u8 = 1;
/// The helper could not tell (also: the self-test failed, an unknown argument).
pub const EXIT_UNAVAILABLE: u8 = 2;

/// Reads the frame, asks PAM, writes the result, wipes the password, and returns the exit status.
/// Nothing is printed anywhere.
pub fn run_attempt(
    pam: &mut dyn Pam,
    user: &CStr,
    input: &mut dyn ByteSource,
    password: &mut SecretBuffer,
    result: &mut dyn Write,
) -> u8 {
    let verdict = match read_frame(input, password) {
        Err(_) => Verdict::Unavailable,
        Ok(_) => {
            let mut conversation = Conversation::new(password.bytes());
            let outcome = pam.authenticate(user, &mut conversation);
            let refused = conversation.refused();
            match outcome {
                Ok(codes) => judge(&codes, refused),
                Err(_) => Verdict::Unavailable,
            }
        }
    };
    // Whatever PAM did, the password is gone before the answer leaves.
    password.wipe();
    match verdict {
        Verdict::Granted => match result
            .write_all(&[RESULT_BYTE])
            .and_then(|()| result.flush())
        {
            Ok(()) => EXIT_GRANTED,
            Err(_) => EXIT_UNAVAILABLE,
        },
        Verdict::Denied => EXIT_DENIED,
        Verdict::Unavailable => EXIT_UNAVAILABLE,
    }
}

/// What the self-test did **not** check, printed with its success so nobody reads "loadable" as "it
/// works". The tally directory of `pam_faillock` is checked by the locker's `check_install`, not here.
pub const SELFTEST_NOT_CHECKED: &str = "NOT checked: pam_authenticate and the auth stack (pam_faillock \
and its tally directory, pam_unix with unix_chkpwd), any password, whether the account can authenticate";

/// Why the self-test failed (printed by `--selftest`'s caller to stderr, never a password).
#[derive(Debug, PartialEq, Eq)]
pub enum SelfTestError {
    /// The PAM file is missing or unreadable.
    NoPamFile,
    /// The PAM file is not a plain file, or someone but the owner may write it.
    PamFileUnsafe,
    /// `NoNewPrivs` is 1: PAM's setuid `unix_chkpwd` would not work.
    NoNewPrivs,
    /// `/proc/self/status` could not be read.
    ProcStatus,
    /// libpam is missing or `pam_start` failed.
    Pam(crate::pam::PamError),
    /// `pam_acct_mgmt` returned this: the stack did not load or the account is not usable.
    Account(i32),
}

impl std::fmt::Display for SelfTestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPamFile => f.write_str("the PAM file is missing"),
            Self::PamFileUnsafe => {
                f.write_str("the PAM file is not owned by root or is writable by group or others")
            }
            Self::NoNewPrivs => f.write_str(
                "NoNewPrivs is set: PAM's setuid unix_chkpwd cannot work (the locker must not set it)",
            ),
            Self::ProcStatus => f.write_str("cannot read /proc/self/status"),
            Self::Pam(error) => write!(f, "PAM is not usable: {error:?}"),
            Self::Account(code) => write!(f, "pam_acct_mgmt returned {code}"),
        }
    }
}

/// "The configuration is present and loadable": the PAM file exists, is a plain file owned by
/// `owner` (root in production) that nobody else may write, this process is not under
/// `no_new_privs`, and `pam_start` plus `pam_acct_mgmt` for `user` succeed (which parses the
/// stack and loads every module of it). It never calls `pam_authenticate`, so it counts no
/// failure, and it proves nothing about the password: `tools/ci_lock_system_test.py` does, in CI.
pub fn selftest(
    pam: &mut dyn Pam,
    user: &CStr,
    pam_file: &Path,
    owner: u32,
    no_new_privs: Option<bool>,
) -> Result<(), SelfTestError> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(pam_file).map_err(|_| SelfTestError::NoPamFile)?;
    if !meta.file_type().is_file() || meta.uid() != owner || meta.mode() & 0o022 != 0 {
        return Err(SelfTestError::PamFileUnsafe);
    }
    match no_new_privs {
        None => return Err(SelfTestError::ProcStatus),
        Some(true) => return Err(SelfTestError::NoNewPrivs),
        Some(false) => {}
    }
    let mut conversation = Conversation::new(&[]);
    match pam.check_account(user, &mut conversation) {
        Ok(code) if account_usable(code) && !conversation.refused() => Ok(()),
        Ok(code) => Err(SelfTestError::Account(code)),
        Err(error) => Err(SelfTestError::Pam(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::fake::{Scripted, Step};
    use crate::pam::fake::FakePam;
    use crate::pam::{PamError, Style, code};
    use std::io;

    const USER: &CStr = c"phil";

    /// Runs one attempt with `password` framed correctly; returns (status, bytes written, the
    /// password buffer after, the fake).
    fn attempt(pam: &mut FakePam, password: &[u8]) -> (u8, Vec<u8>, SecretBuffer) {
        let mut buffer = SecretBuffer::new().expect("a page");
        let mut out = Vec::new();
        let status = run_attempt(
            pam,
            USER,
            &mut Scripted::frame(password),
            &mut buffer,
            &mut out,
        );
        (status, out, buffer)
    }

    #[test]
    fn success_writes_exactly_one_byte_and_exits_zero() {
        let mut pam = FakePam::returning(0, Some(0));
        let (status, out, _) = attempt(&mut pam, b"right");
        assert_eq!((status, out), (EXIT_GRANTED, vec![0xA5]));
        assert_eq!(pam.answers, vec![Some(b"right".to_vec())]);
        assert_eq!(pam.started_for, vec![b"phil".to_vec()]);
    }

    #[test]
    fn an_expired_password_that_was_typed_right_still_unlocks() {
        let mut pam = FakePam::returning(0, Some(code::NEW_AUTHTOK_REQD));
        let (status, out, _) = attempt(&mut pam, b"right");
        assert_eq!((status, out), (EXIT_GRANTED, vec![0xA5]));
    }

    #[test]
    fn a_wrong_password_writes_nothing_and_exits_one() {
        let mut pam = FakePam::returning(code::AUTH_ERR, None);
        let (status, out, _) = attempt(&mut pam, b"wrong");
        assert_eq!((status, out), (EXIT_DENIED, vec![]));
    }

    #[test]
    fn a_refused_account_writes_nothing_and_exits_one() {
        let mut pam = FakePam::returning(0, Some(code::ACCT_EXPIRED));
        let (status, out, _) = attempt(&mut pam, b"right");
        assert_eq!((status, out), (EXIT_DENIED, vec![]));
    }

    #[test]
    fn no_byte_for_any_pam_code_but_the_granting_pair() {
        for authenticate in [-3, 1, 3, 4, 6, 7, 9, 12, 19, 25, 26, 28, 77] {
            for acct in [None, Some(0), Some(12), Some(13), Some(25), Some(99)] {
                if authenticate == 0 {
                    continue;
                }
                let mut pam = FakePam::returning(authenticate, acct);
                let (status, out, _) = attempt(&mut pam, b"x");
                assert!(
                    out.is_empty(),
                    "authenticate {authenticate} acct {acct:?} wrote {out:?}"
                );
                assert_ne!(status, EXIT_GRANTED);
            }
        }
        for acct in [
            None,
            Some(3),
            Some(6),
            Some(13),
            Some(25),
            Some(99),
            Some(-1),
        ] {
            let mut pam = FakePam::returning(0, acct);
            let (status, out, _) = attempt(&mut pam, b"x");
            assert!(out.is_empty(), "acct {acct:?} wrote {out:?}");
            assert_ne!(status, EXIT_GRANTED);
        }
    }

    #[test]
    fn an_info_message_before_the_prompt_changes_nothing() {
        let mut pam = FakePam::returning(0, Some(0));
        pam.messages = vec![Style::TextInfo, Style::PromptEchoOff, Style::ErrorMsg];
        let (status, out, _) = attempt(&mut pam, b"right");
        assert_eq!((status, out), (EXIT_GRANTED, vec![0xA5]));
        assert_eq!(pam.answers, vec![None, Some(b"right".to_vec()), None]);
    }

    #[test]
    fn a_second_password_prompt_is_unavailable_even_if_the_stack_says_success() {
        let mut pam = FakePam::returning(0, Some(0));
        pam.messages = vec![Style::PromptEchoOff, Style::PromptEchoOff];
        let (status, out, _) = attempt(&mut pam, b"right");
        assert_eq!((status, out), (EXIT_UNAVAILABLE, vec![]));
        assert_eq!(
            pam.answers,
            vec![Some(b"right".to_vec()), None],
            "the password went out once"
        );
    }

    #[test]
    fn an_echoed_radio_or_binary_prompt_is_unavailable_and_gets_no_password() {
        for style in [
            Style::PromptEchoOn,
            Style::RadioType,
            Style::BinaryPrompt,
            Style::Unknown,
        ] {
            let mut pam = FakePam::returning(0, Some(0));
            pam.messages = vec![style];
            let (status, out, _) = attempt(&mut pam, b"right");
            assert_eq!((status, out), (EXIT_UNAVAILABLE, vec![]), "{style:?}");
            assert_eq!(pam.answers, vec![None]);
        }
    }

    #[test]
    fn pam_that_cannot_start_is_unavailable() {
        for error in [PamError::Load, PamError::Start(26)] {
            let mut pam = FakePam::returning(0, Some(0));
            pam.codes = Err(error);
            let (status, out, _) = attempt(&mut pam, b"right");
            assert_eq!((status, out), (EXIT_UNAVAILABLE, vec![]));
        }
    }

    #[test]
    fn a_bad_frame_never_reaches_pam() {
        let bad = |source: &mut Scripted| {
            let mut pam = FakePam::returning(0, Some(0));
            let mut buffer = SecretBuffer::new().expect("a page");
            let mut out = Vec::new();
            let status = run_attempt(&mut pam, USER, source, &mut buffer, &mut out);
            assert_eq!(pam.authenticate_calls, 0);
            (status, out)
        };
        assert_eq!(bad(&mut Scripted::frame(b"")), (EXIT_UNAVAILABLE, vec![]));
        assert_eq!(
            bad(&mut Scripted::frame(b"a\0b")),
            (EXIT_UNAVAILABLE, vec![])
        );
        assert_eq!(
            bad(&mut Scripted::frame(&vec![b'x'; 1025])),
            (EXIT_UNAVAILABLE, vec![])
        );
        assert_eq!(bad(&mut Scripted::new(vec![])), (EXIT_UNAVAILABLE, vec![]));
        assert_eq!(
            bad(&mut Scripted::new(vec![Step::Bytes(vec![
                5, 0, 0, 0, b'a'
            ])])),
            (EXIT_UNAVAILABLE, vec![]),
            "a short read"
        );
        assert_eq!(
            bad(&mut Scripted::new(vec![
                Step::Bytes(vec![5]),
                Step::TimedOut
            ])),
            (EXIT_UNAVAILABLE, vec![])
        );
    }

    #[test]
    fn the_password_is_zeroed_after_every_outcome() {
        for (authenticate, acct) in [(0, Some(0)), (7, None), (26, None)] {
            let mut pam = FakePam::returning(authenticate, acct);
            let (_, _, buffer) = attempt(&mut pam, b"a long enough password to find");
            assert!(buffer.backing().iter().all(|b| *b == 0), "{authenticate}");
            assert_eq!(buffer.bytes().len(), 0);
        }
    }

    #[test]
    fn a_failed_write_of_the_result_is_not_a_grant() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut pam = FakePam::returning(0, Some(0));
        let mut buffer = SecretBuffer::new().expect("a page");
        let status = run_attempt(
            &mut pam,
            USER,
            &mut Scripted::frame(b"right"),
            &mut buffer,
            &mut Broken,
        );
        assert_eq!(status, EXIT_UNAVAILABLE);
    }

    #[test]
    fn the_exit_statuses_are_distinct() {
        assert_eq!([EXIT_GRANTED, EXIT_DENIED, EXIT_UNAVAILABLE], [0, 1, 2]);
    }

    // The self-test.

    fn pam_file(mode: u32) -> (tempfile::TempDir, std::path::PathBuf, u32) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().expect("a tempdir");
        let path = dir.path().join("tess-lock");
        std::fs::write(&path, "auth required pam_permit.so\n").expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        let owner = std::fs::metadata(&path).expect("stat").uid();
        (dir, path, owner)
    }

    #[test]
    fn the_selftest_says_what_it_did_not_check() {
        for word in ["pam_authenticate", "pam_faillock", "tally", "password"] {
            assert!(SELFTEST_NOT_CHECKED.contains(word), "{word}");
        }
    }

    #[test]
    fn the_selftest_passes_on_a_good_file_and_a_usable_account() {
        let (_dir, path, owner) = pam_file(0o644);
        let mut pam = FakePam::returning(0, Some(0));
        assert_eq!(selftest(&mut pam, USER, &path, owner, Some(false)), Ok(()));
        assert_eq!(pam.check_calls, 1);
        assert_eq!(
            pam.authenticate_calls, 0,
            "the self-test never authenticates"
        );
    }

    #[test]
    fn the_selftest_accepts_an_account_that_needs_a_new_password() {
        let (_dir, path, owner) = pam_file(0o644);
        let mut pam = FakePam::returning(0, Some(0));
        pam.account = Ok(code::NEW_AUTHTOK_REQD);
        assert_eq!(selftest(&mut pam, USER, &path, owner, Some(false)), Ok(()));
    }

    #[test]
    fn the_selftest_refuses_each_unsafe_condition() {
        let (_dir, good, owner) = pam_file(0o644);
        let mut pam = FakePam::returning(0, Some(0));
        let missing = good.with_file_name("nope");
        assert_eq!(
            selftest(&mut pam, USER, &missing, owner, Some(false)),
            Err(SelfTestError::NoPamFile)
        );
        assert_eq!(
            selftest(&mut pam, USER, &good, owner + 1, Some(false)),
            Err(SelfTestError::PamFileUnsafe)
        );
        for mode in [0o664, 0o646, 0o666, 0o622] {
            let (_d, path, owner) = pam_file(mode);
            assert_eq!(
                selftest(&mut pam, USER, &path, owner, Some(false)),
                Err(SelfTestError::PamFileUnsafe),
                "{mode:o}"
            );
        }
        assert_eq!(
            selftest(&mut pam, USER, &good, owner, Some(true)),
            Err(SelfTestError::NoNewPrivs)
        );
        assert_eq!(
            selftest(&mut pam, USER, &good, owner, None),
            Err(SelfTestError::ProcStatus)
        );
        assert_eq!(
            pam.check_calls, 0,
            "PAM was not asked when a precondition failed"
        );
    }

    #[test]
    fn the_selftest_follows_no_symlink() {
        use std::os::unix::fs::symlink;
        let (dir, real, owner) = pam_file(0o644);
        let link = dir.path().join("link");
        symlink(&real, &link).expect("symlink");
        let mut pam = FakePam::returning(0, Some(0));
        assert_eq!(
            selftest(&mut pam, USER, &link, owner, Some(false)),
            Err(SelfTestError::PamFileUnsafe)
        );
    }

    #[test]
    fn the_selftest_fails_when_the_stack_does_not_load_or_the_account_is_unusable() {
        let (_dir, path, owner) = pam_file(0o644);
        let mut pam = FakePam::returning(0, Some(0));
        pam.account = Ok(code::ACCT_EXPIRED);
        assert_eq!(
            selftest(&mut pam, USER, &path, owner, Some(false)),
            Err(SelfTestError::Account(13))
        );
        pam.account = Ok(28);
        assert_eq!(
            selftest(&mut pam, USER, &path, owner, Some(false)),
            Err(SelfTestError::Account(28))
        );
        pam.account = Err(PamError::Load);
        assert_eq!(
            selftest(&mut pam, USER, &path, owner, Some(false)),
            Err(SelfTestError::Pam(PamError::Load))
        );
    }
}
