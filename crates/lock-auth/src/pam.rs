//! What the helper needs from PAM, behind a trait, and the rules that are the helper's own: the
//! conversation, and how PAM's return codes become a verdict. The real libpam is `libpam.rs`;
//! these rules are tested against a fake backend (and, with the `confdir-tests` feature, against
//! the real library with a throwaway stack).

use std::ffi::CStr;

/// The one PAM service the helper ever starts. A compile-time constant: there is no argument,
/// environment variable or file that changes it, because a different service would be a way to
/// authenticate against a different stack.
pub const SERVICE: &CStr = c"tess-lock";

/// Linux-PAM's return codes (`<security/_pam_types.h>`).
pub mod code {
    pub const SUCCESS: i32 = 0;
    pub const PERM_DENIED: i32 = 6;
    pub const AUTH_ERR: i32 = 7;
    pub const CRED_INSUFFICIENT: i32 = 8;
    pub const USER_UNKNOWN: i32 = 10;
    pub const MAXTRIES: i32 = 11;
    pub const NEW_AUTHTOK_REQD: i32 = 12;
    pub const ACCT_EXPIRED: i32 = 13;
    pub const CONV_ERR: i32 = 19;
}

/// `pam_message.msg_style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    PromptEchoOff,
    PromptEchoOn,
    ErrorMsg,
    TextInfo,
    RadioType,
    BinaryPrompt,
    /// A style this version does not know: never answered.
    Unknown,
}

impl Style {
    pub fn from_raw(style: i32) -> Self {
        match style {
            1 => Self::PromptEchoOff,
            2 => Self::PromptEchoOn,
            3 => Self::ErrorMsg,
            4 => Self::TextInfo,
            5 => Self::RadioType,
            7 => Self::BinaryPrompt,
            _ => Self::Unknown,
        }
    }
}

/// What the conversation does with one message.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer<'a> {
    /// The response to a password prompt.
    Password(&'a [u8]),
    /// A message that needs no response (it is discarded, never printed or stored).
    Nothing,
    /// A prompt the helper cannot answer: the conversation fails (`PAM_CONV_ERR`).
    Refuse,
}

/// The helper's side of the PAM conversation: the password goes to the **first**
/// `PAM_PROMPT_ECHO_OFF` and nowhere else.
///
/// * `PAM_TEXT_INFO` and `PAM_ERROR_MSG` are discarded: modules say these on success too (a
///   password-aging warning, the last login), and a text message carries no answer.
/// * Anything that wants an answer and is not the first password prompt (an echoed prompt, a
///   second password prompt, a radio choice, a binary prompt, an unknown style) is refused, and
///   the attempt is **unavailable**, never a grant: a stack that asks for a second factor cannot
///   be answered by a lock screen with one field.
pub struct Conversation<'a> {
    password: &'a [u8],
    answered: bool,
    refused: bool,
}

impl<'a> Conversation<'a> {
    pub fn new(password: &'a [u8]) -> Self {
        Self {
            password,
            answered: false,
            refused: false,
        }
    }

    pub fn respond(&mut self, style: Style) -> Answer<'a> {
        match style {
            Style::TextInfo | Style::ErrorMsg => Answer::Nothing,
            Style::PromptEchoOff if !self.answered => {
                self.answered = true;
                Answer::Password(self.password)
            }
            _ => {
                self.refused = true;
                Answer::Refuse
            }
        }
    }

    /// Whether a prompt was refused.
    pub fn refused(&self) -> bool {
        self.refused
    }

    /// Whether the password was handed out.
    pub fn answered(&self) -> bool {
        self.answered
    }
}

/// The codes PAM returned for one attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Codes {
    pub authenticate: i32,
    /// `pam_acct_mgmt`'s, asked only after a successful `pam_authenticate`.
    pub acct_mgmt: Option<i32>,
}

/// PAM could not be used at all.
#[derive(Debug, PartialEq, Eq)]
pub enum PamError {
    /// `libpam.so.0` (or a function of it) is missing.
    Load,
    /// `pam_start` failed with this code.
    Start(i32),
}

/// A PAM implementation: the real libpam, or a fake in the tests.
pub trait Pam {
    /// `pam_start` for [`SERVICE`] and `user`, `pam_authenticate`, then (only if that succeeded)
    /// `pam_acct_mgmt`, then `pam_end` on every path. The conversation callback is
    /// `conversation`.
    fn authenticate(
        &mut self,
        user: &CStr,
        conversation: &mut Conversation<'_>,
    ) -> Result<Codes, PamError>;

    /// `pam_start` and `pam_acct_mgmt` only, for the self-test: it loads the whole configuration
    /// without a password and without touching a failure counter. Returns `pam_acct_mgmt`'s code.
    fn check_account(
        &mut self,
        user: &CStr,
        conversation: &mut Conversation<'_>,
    ) -> Result<i32, PamError>;
}

/// What an attempt came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The stack authenticated the user and the account is usable.
    Granted,
    /// The password (or the account) was refused: a user's mistake, counted by the stack.
    Denied,
    /// The helper could not tell: no PAM, a bad frame, a prompt it cannot answer, an error code
    /// that is not a refusal.
    Unavailable,
}

/// `pam_authenticate` results that mean "no": a wrong password, an unknown user, too many tries.
const AUTH_REFUSALS: [i32; 5] = [
    code::PERM_DENIED,
    code::AUTH_ERR,
    code::CRED_INSUFFICIENT,
    code::USER_UNKNOWN,
    code::MAXTRIES,
];

/// `pam_acct_mgmt` results that mean the account may not be used.
const ACCOUNT_REFUSALS: [i32; 4] = [
    code::PERM_DENIED,
    code::ACCT_EXPIRED,
    code::AUTH_ERR,
    code::USER_UNKNOWN,
];

/// The verdict for what PAM returned. `refused` is whether the conversation had to refuse a
/// prompt.
///
/// Granted only when `pam_authenticate` returned `PAM_SUCCESS`, `pam_acct_mgmt` returned
/// `PAM_SUCCESS` or `PAM_NEW_AUTHTOK_REQD` (the user is already logged in and just proved the
/// password: an expired one must not make the screen unlockable by nobody), and no prompt was
/// refused. Every other code is unavailable unless it is one of the refusals above.
pub fn judge(codes: &Codes, refused: bool) -> Verdict {
    if refused {
        return Verdict::Unavailable;
    }
    if codes.authenticate == code::SUCCESS {
        return match codes.acct_mgmt {
            Some(code::SUCCESS | code::NEW_AUTHTOK_REQD) => Verdict::Granted,
            Some(other) if ACCOUNT_REFUSALS.contains(&other) => Verdict::Denied,
            _ => Verdict::Unavailable,
        };
    }
    if AUTH_REFUSALS.contains(&codes.authenticate) {
        Verdict::Denied
    } else {
        Verdict::Unavailable
    }
}

/// Whether `pam_acct_mgmt`'s code is one the self-test accepts (the same two as a grant).
pub fn account_usable(code: i32) -> bool {
    matches!(code, self::code::SUCCESS | self::code::NEW_AUTHTOK_REQD)
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// A scripted PAM: it plays `messages` through the conversation (as modules would), then
    /// returns `codes`. Records what the conversation answered.
    pub struct FakePam {
        pub messages: Vec<Style>,
        pub codes: Result<Codes, PamError>,
        pub account: Result<i32, PamError>,
        pub answers: Vec<Option<Vec<u8>>>,
        pub started_for: Vec<Vec<u8>>,
        pub authenticate_calls: usize,
        pub check_calls: usize,
    }

    impl FakePam {
        pub fn returning(authenticate: i32, acct_mgmt: Option<i32>) -> Self {
            Self {
                messages: vec![Style::PromptEchoOff],
                codes: Ok(Codes {
                    authenticate,
                    acct_mgmt,
                }),
                account: Ok(code::SUCCESS),
                answers: Vec::new(),
                started_for: Vec::new(),
                authenticate_calls: 0,
                check_calls: 0,
            }
        }
    }

    impl Pam for FakePam {
        fn authenticate(
            &mut self,
            user: &CStr,
            conversation: &mut Conversation<'_>,
        ) -> Result<Codes, PamError> {
            self.authenticate_calls += 1;
            self.started_for.push(user.to_bytes().to_vec());
            for style in self.messages.clone() {
                self.answers.push(match conversation.respond(style) {
                    Answer::Password(bytes) => Some(bytes.to_vec()),
                    Answer::Nothing | Answer::Refuse => None,
                });
            }
            match &self.codes {
                Ok(codes) => Ok(*codes),
                Err(PamError::Load) => Err(PamError::Load),
                Err(PamError::Start(rc)) => Err(PamError::Start(*rc)),
            }
        }

        fn check_account(
            &mut self,
            user: &CStr,
            _: &mut Conversation<'_>,
        ) -> Result<i32, PamError> {
            self.check_calls += 1;
            self.started_for.push(user.to_bytes().to_vec());
            match &self.account {
                Ok(code) => Ok(*code),
                Err(PamError::Load) => Err(PamError::Load),
                Err(PamError::Start(rc)) => Err(PamError::Start(*rc)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_echo_off_prompt_gets_the_password() {
        let mut conversation = Conversation::new(b"secret");
        assert_eq!(
            conversation.respond(Style::PromptEchoOff),
            Answer::Password(b"secret")
        );
        assert_eq!(conversation.respond(Style::PromptEchoOff), Answer::Refuse);
        assert!(conversation.refused());
    }

    #[test]
    fn info_and_error_messages_are_discarded_and_do_not_fail_the_conversation() {
        let mut conversation = Conversation::new(b"secret");
        assert_eq!(conversation.respond(Style::TextInfo), Answer::Nothing);
        assert_eq!(conversation.respond(Style::ErrorMsg), Answer::Nothing);
        assert!(!conversation.refused());
        // ...and a password prompt after them still gets the password.
        assert_eq!(
            conversation.respond(Style::PromptEchoOff),
            Answer::Password(b"secret")
        );
    }

    #[test]
    fn prompts_the_helper_cannot_answer_are_refused() {
        for style in [
            Style::PromptEchoOn,
            Style::RadioType,
            Style::BinaryPrompt,
            Style::Unknown,
        ] {
            let mut conversation = Conversation::new(b"secret");
            assert_eq!(conversation.respond(style), Answer::Refuse, "{style:?}");
            assert!(conversation.refused());
            assert!(
                !conversation.answered(),
                "the password was not handed out for {style:?}"
            );
        }
    }

    #[test]
    fn the_raw_styles_map_as_linux_pam_numbers_them() {
        assert_eq!(Style::from_raw(1), Style::PromptEchoOff);
        assert_eq!(Style::from_raw(2), Style::PromptEchoOn);
        assert_eq!(Style::from_raw(3), Style::ErrorMsg);
        assert_eq!(Style::from_raw(4), Style::TextInfo);
        assert_eq!(Style::from_raw(5), Style::RadioType);
        assert_eq!(Style::from_raw(7), Style::BinaryPrompt);
        assert_eq!(Style::from_raw(0), Style::Unknown);
        assert_eq!(Style::from_raw(6), Style::Unknown);
        assert_eq!(Style::from_raw(-1), Style::Unknown);
    }

    fn verdict(authenticate: i32, acct: Option<i32>) -> Verdict {
        judge(
            &Codes {
                authenticate,
                acct_mgmt: acct,
            },
            false,
        )
    }

    #[test]
    fn a_grant_needs_authenticate_success_and_a_usable_account() {
        assert_eq!(verdict(0, Some(0)), Verdict::Granted);
        assert_eq!(verdict(0, Some(code::NEW_AUTHTOK_REQD)), Verdict::Granted);
    }

    #[test]
    fn success_without_an_account_check_is_not_a_grant() {
        assert_eq!(verdict(0, None), Verdict::Unavailable);
    }

    #[test]
    fn a_refused_account_after_the_right_password_is_denied_and_an_odd_code_is_unavailable() {
        assert_eq!(verdict(0, Some(code::ACCT_EXPIRED)), Verdict::Denied);
        assert_eq!(verdict(0, Some(code::PERM_DENIED)), Verdict::Denied);
        assert_eq!(verdict(0, Some(25)), Verdict::Unavailable, "PAM_IGNORE");
        assert_eq!(verdict(0, Some(3)), Verdict::Unavailable, "PAM_SERVICE_ERR");
        assert_eq!(verdict(0, Some(1000)), Verdict::Unavailable);
        assert_eq!(verdict(0, Some(-1)), Verdict::Unavailable);
    }

    #[test]
    fn the_refusals_are_denied_and_everything_else_is_unavailable() {
        for refusal in [6, 7, 8, 10, 11] {
            assert_eq!(verdict(refusal, None), Verdict::Denied, "{refusal}");
        }
        // SERVICE_ERR, SYSTEM_ERR, AUTHINFO_UNAVAIL, CONV_ERR, IGNORE, ABORT, MODULE_UNKNOWN, and
        // numbers no version defines.
        for other in [3, 4, 9, 19, 25, 26, 28, 12, 13, 99, -5, i32::MAX] {
            assert_eq!(verdict(other, None), Verdict::Unavailable, "{other}");
        }
    }

    #[test]
    fn a_refused_prompt_is_unavailable_even_when_the_stack_said_success() {
        let codes = Codes {
            authenticate: 0,
            acct_mgmt: Some(0),
        };
        assert_eq!(judge(&codes, true), Verdict::Unavailable);
        assert_eq!(judge(&codes, false), Verdict::Granted);
    }

    #[test]
    fn the_service_is_the_constant() {
        assert_eq!(SERVICE.to_bytes(), b"tess-lock");
    }
}
