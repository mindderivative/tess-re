//! The helper's attempt logic against the **real libpam** with a throwaway stack, as an ordinary
//! user: `pam_start_confdir` (the `confdir-tests` feature, never in the installed binary) reads
//! the stack from a temporary directory made here, with stock modules only (`pam_exec` with
//! `expose_authtok` as the password checker, `pam_deny`, `pam_permit`, `pam_echo`, `pam_debug`).
//!
//! Run: `cargo test -p lock-auth --features confdir-tests`. Where libpam or a module is missing
//! the tests skip, unless `TESS_RE_CI` is set (CI), where a missing piece is a failure.

#![cfg(feature = "confdir-tests")]

use std::ffi::CString;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use lock_auth::attempt::{EXIT_DENIED, EXIT_GRANTED, EXIT_UNAVAILABLE, run_attempt};
use lock_auth::libpam_confdir::ConfdirPam;
use lock_auth::sys::SecretBuffer;

const SENTINEL: &[u8] = b"correct horse battery staple";

/// Where a stock PAM module may be.
fn module(name: &str) -> Option<PathBuf> {
    [
        "/usr/lib/security",
        "/lib/security",
        "/usr/lib64/security",
        "/usr/lib/x86_64-linux-gnu/security",
        "/lib/x86_64-linux-gnu/security",
        "/usr/lib/aarch64-linux-gnu/security",
    ]
    .iter()
    .map(|dir| Path::new(dir).join(name))
    .find(|path| path.exists())
}

fn unavailable(what: &str) -> bool {
    if std::env::var_os("TESS_RE_CI").is_some() {
        panic!("TESS_RE_CI is set and {what} is missing: this lane must have it");
    }
    eprintln!("SKIP: {what} is missing");
    true
}

/// A temporary configuration directory with the `tess-lock` service made of `stack`, where
/// `{checker}` stands for a `pam_exec` line that accepts exactly the sentinel password.
struct Stack {
    dir: tempfile::TempDir,
}

impl Stack {
    fn new(stack: &str) -> Option<Self> {
        for needed in [
            "pam_exec.so",
            "pam_deny.so",
            "pam_permit.so",
            "pam_echo.so",
            "pam_debug.so",
        ] {
            if module(needed).is_none() {
                unavailable(needed);
                return None;
            }
        }
        let dir = tempfile::tempdir().expect("a tempdir");
        let checker = dir.path().join("check.sh");
        std::fs::write(
            &checker,
            format!(
                "#!/bin/sh\nIFS= read -r password\n[ \"$password\" = \"{}\" ]\n",
                std::str::from_utf8(SENTINEL).unwrap()
            ),
        )
        .expect("write the checker");
        // `/bin/sh script` needs no execute bit, so a `noexec` temp directory does not matter.
        let exec = format!(
            "pam_exec.so quiet expose_authtok /bin/sh {}",
            checker.display()
        );
        std::fs::write(
            dir.path().join("tess-lock"),
            stack.replace("{checker}", &exec),
        )
        .expect("write the stack");
        if ConfdirPam::load(dir.path()).is_err() {
            unavailable("libpam with pam_start_confdir");
            return None;
        }
        Some(Self { dir })
    }

    /// One attempt with `password`: (exit status, bytes written to the result).
    fn attempt(&self, password: &[u8]) -> (u8, Vec<u8>) {
        let mut pam = ConfdirPam::load(self.dir.path()).expect("libpam loaded in `Stack::new`");
        let (mut writer, mut reader) = UnixStream::pair().expect("a socket pair");
        let mut frame = (password.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(password);
        writer.write_all(&frame).expect("write the frame");
        let user = CString::new(whoami()).expect("a user name");
        let mut buffer = SecretBuffer::new().expect("a page");
        let mut result = Vec::new();
        let status = run_attempt(&mut pam, &user, &mut reader, &mut buffer, &mut result);
        (status, result)
    }
}

fn whoami() -> String {
    let name = lock_auth::sys::current_user().expect("the test user has an account");
    name.to_string_lossy().into_owned()
}

/// A stack where the checker decides: a wrong password reaches `pam_deny` (`PAM_AUTH_ERR`), a
/// right one skips it.
const DECIDING: &str = "\
auth [success=1 default=ignore] {checker}
auth requisite pam_deny.so
auth required pam_permit.so
account required pam_permit.so
";

#[test]
fn the_right_password_unlocks_with_exactly_one_byte() {
    let Some(stack) = Stack::new(DECIDING) else {
        return;
    };
    assert_eq!(stack.attempt(SENTINEL), (EXIT_GRANTED, vec![0xA5]));
}

#[test]
fn a_wrong_password_is_denied_and_writes_nothing() {
    let Some(stack) = Stack::new(DECIDING) else {
        return;
    };
    assert_eq!(stack.attempt(b"not the password"), (EXIT_DENIED, vec![]));
    // The prefix and the password with a trailing space are different passwords.
    assert_eq!(
        stack.attempt(&SENTINEL[..SENTINEL.len() - 1]),
        (EXIT_DENIED, vec![])
    );
    let mut spaced = SENTINEL.to_vec();
    spaced.push(b' ');
    assert_eq!(stack.attempt(&spaced), (EXIT_DENIED, vec![]));
}

#[test]
fn a_stack_that_fails_for_another_reason_is_unavailable_not_denied() {
    // `pam_exec` itself returns `PAM_SYSTEM_ERR` when its command fails: not a refusal.
    let Some(stack) = Stack::new("auth required {checker}\naccount required pam_permit.so\n")
    else {
        return;
    };
    assert_eq!(stack.attempt(b"wrong"), (EXIT_UNAVAILABLE, vec![]));
    assert_eq!(stack.attempt(SENTINEL), (EXIT_GRANTED, vec![0xA5]));
}

#[test]
fn an_info_message_in_the_conversation_does_not_stop_the_right_password() {
    let stack_text = "\
auth optional pam_echo.so a notice the helper must discard
auth [success=1 default=ignore] {checker}
auth requisite pam_deny.so
auth required pam_permit.so
account required pam_permit.so
";
    let Some(stack) = Stack::new(stack_text) else {
        return;
    };
    assert_eq!(stack.attempt(SENTINEL), (EXIT_GRANTED, vec![0xA5]));
    assert_eq!(stack.attempt(b"wrong"), (EXIT_DENIED, vec![]));
}

#[test]
fn a_second_password_prompt_is_unavailable_even_with_the_right_password() {
    // `pam_ftp` asks for a password of its own after `pam_exec` took the first.
    if module("pam_ftp.so").is_none() {
        unavailable("pam_ftp.so");
        return;
    }
    let stack_text = "\
auth required {checker}
auth required pam_ftp.so
account required pam_permit.so
";
    let Some(stack) = Stack::new(stack_text) else {
        return;
    };
    assert_eq!(stack.attempt(SENTINEL), (EXIT_UNAVAILABLE, vec![]));
}

#[test]
fn an_account_that_needs_a_new_password_still_unlocks() {
    let stack_text = "\
auth [success=1 default=ignore] {checker}
auth requisite pam_deny.so
auth required pam_permit.so
account required pam_debug.so acct=new_authtok_reqd
";
    let Some(stack) = Stack::new(stack_text) else {
        return;
    };
    assert_eq!(stack.attempt(SENTINEL), (EXIT_GRANTED, vec![0xA5]));
}

#[test]
fn an_expired_account_after_the_right_password_is_denied() {
    let stack_text = "\
auth [success=1 default=ignore] {checker}
auth requisite pam_deny.so
auth required pam_permit.so
account required pam_debug.so acct=acct_expired
";
    let Some(stack) = Stack::new(stack_text) else {
        return;
    };
    assert_eq!(stack.attempt(SENTINEL), (EXIT_DENIED, vec![]));
}

#[test]
fn a_stack_that_asks_for_nothing_and_says_ignore_is_not_a_grant() {
    let stack_text = "auth optional pam_debug.so auth=ignore\naccount required pam_permit.so\n";
    let Some(stack) = Stack::new(stack_text) else {
        return;
    };
    let (status, bytes) = stack.attempt(SENTINEL);
    assert_ne!(status, EXIT_GRANTED);
    assert!(bytes.is_empty());
}

#[test]
fn a_missing_service_file_is_not_a_grant() {
    let Some(stack) = Stack::new(DECIDING) else {
        return;
    };
    std::fs::remove_file(stack.dir.path().join("tess-lock")).expect("remove");
    let (status, bytes) = stack.attempt(SENTINEL);
    // With no `tess-lock` file libpam falls back to its `other` service in the directory: absent,
    // so the transaction cannot be set up. Never a grant, never a byte.
    assert_ne!(status, EXIT_GRANTED);
    assert!(bytes.is_empty());
}
