//! The `tess-lock-auth` binary: argument handling and the process's setup, around
//! [`lock_auth::attempt`]. The only argument is `--selftest`; there is no other input.

use std::process::ExitCode;

use lock_auth::attempt::{
    EXIT_GRANTED, EXIT_UNAVAILABLE, SELFTEST_NOT_CHECKED, run_attempt, selftest,
};
use lock_auth::libpam::Libpam;
use lock_auth::sys;

/// The PAM file the self-test checks: the `tess-lock` service's.
const PAM_FILE: &str = "/etc/pam.d/tess-lock";

fn main() -> ExitCode {
    // The one place arguments are read: nothing but `--selftest` means anything.
    let mut arguments = std::env::args_os().skip(1);
    let code = match (arguments.next(), arguments.next()) {
        (None, _) => attempt(),
        (Some(flag), None) if flag == "--selftest" => self_test(),
        _ => EXIT_UNAVAILABLE,
    };
    ExitCode::from(code)
}

/// The locker starts the helper with an empty environment; anything else is refused before libpam
/// is loaded (the loader's `LD_*` variables were read before `main`).
fn environment_is_empty() -> bool {
    sys::require_empty_environment(std::env::vars_os().map(|(name, _)| name)).is_ok()
}

fn attempt() -> u8 {
    if !environment_is_empty() {
        return EXIT_UNAVAILABLE;
    }
    sys::new_session();
    if sys::harden().is_err() {
        return EXIT_UNAVAILABLE;
    }
    let Ok(mut inherited) = sys::take_descriptors() else {
        return EXIT_UNAVAILABLE;
    };
    sys::clear_environment();
    let Ok(user) = sys::current_user() else {
        return EXIT_UNAVAILABLE;
    };
    let Ok(mut password) = sys::SecretBuffer::new() else {
        return EXIT_UNAVAILABLE;
    };
    let Ok(mut pam) = Libpam::load() else {
        return EXIT_UNAVAILABLE;
    };
    let status = run_attempt(
        &mut pam,
        &user,
        &mut inherited.password,
        &mut password,
        &mut inherited.result,
    );
    drop(password);
    status
}

fn self_test() -> u8 {
    if !environment_is_empty() {
        eprintln!(
            "tess-lock-auth: self-test failed: the environment is not empty (start it with env -i)"
        );
        return EXIT_UNAVAILABLE;
    }
    sys::new_session();
    if sys::harden().is_err() {
        return EXIT_UNAVAILABLE;
    }
    sys::clear_environment();
    let outcome = sys::current_user()
        .map_err(|error| format!("cannot find the account: {error}"))
        .and_then(|user| {
            let mut pam =
                Libpam::load().map_err(|error| format!("PAM is not usable: {error:?}"))?;
            selftest(
                &mut pam,
                &user,
                std::path::Path::new(PAM_FILE),
                0,
                sys::no_new_privs(),
            )
            .map_err(|error| error.to_string())
        });
    match outcome {
        Ok(()) => {
            eprintln!("tess-lock-auth: configuration present and loadable. {SELFTEST_NOT_CHECKED}");
            EXIT_GRANTED
        }
        Err(why) => {
            eprintln!("tess-lock-auth: self-test failed: {why}");
            EXIT_UNAVAILABLE
        }
    }
}
