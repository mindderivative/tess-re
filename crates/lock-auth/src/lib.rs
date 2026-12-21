//! `tess-lock-auth`: the helper a tre session locker asks "is this the user's password?".
//!
//! One attempt per process, no privilege of its own (it runs as the locker's user; PAM's own
//! setuid `unix_chkpwd` reads the shadow file), no argument but `--selftest`, no environment
//! input. It reads one framed password from descriptor 3, runs PAM's `tess-lock` service, and
//! answers on descriptor 4 with exactly one byte (`0xA5`) and exit status 0, or with no byte and
//! a status that says refused (1) or could not tell (2). See `docs/guide/session-lock.md`.
//!
//! * [`frame`]: the password's framing and limits.
//! * [`pam`]: the PAM trait, the conversation rules and the verdict.
//! * [`attempt`]: one attempt and the self-test.
//! * [`libpam`]: the real libpam, loaded at run time.
//! * [`sys`]: process hardening, descriptors, the user, the password's page.

pub mod attempt;
pub mod frame;
pub mod libpam;
pub mod pam;
pub mod sys;

/// TEST ONLY (`--features confdir-tests`): libpam with a private configuration directory.
#[cfg(feature = "confdir-tests")]
pub mod libpam_confdir;
