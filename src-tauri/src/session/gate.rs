//! Host: a request that a password can also open.
//!
//! With access by password on, the connection is set up while the request is still
//! unanswered, so the password can be asked for over the encrypted channel (the server
//! is not involved). Until the gate opens nothing is captured, applied or shared: the
//! viewer's only way on is the right password or "Allow" pressed by the person here.

use std::time::Duration;

use tokio::time::Instant;

use super::SessionEnd;
use crate::app::approval::ApprovalWindowGuard;
use crate::input::HostMessage;
use crate::input::protocol::Refusal;
use crate::security::access::PasswordAccess;
use crate::security::password::{KEY_LEN, NONCE_LEN, Verifier};

/// How long a request stays open when a password can be typed.
pub(super) const GATE_TIMEOUT: Duration = Duration::from_secs(90);
/// After a refusal: how long the viewer has to hear the reason and leave.
const LEAVE_TIMEOUT: Duration = Duration::from_secs(2);

/// How the session starts.
pub(super) enum Access {
    /// The person here accepted, with or without mouse and keyboard.
    Granted { control: bool },
    /// Still open: a password or the person here decides.
    Open(Box<Gate>),
}

pub(super) struct Gate {
    verifier: Verifier,
    /// Whose wrong passwords are counted: the address, or the ID the server vouches for.
    peer: String,
    /// The question asked last; each is good for one answer.
    nonce: Option<[u8; NONCE_LEN]>,
    /// The request window here; it closes with the gate.
    window: Option<ApprovalWindowGuard>,
    pub deadline: Instant,
    /// Set once refused; the session then only waits for the viewer to leave.
    pub refused: Option<SessionEnd>,
}

/// What an answer to the password question led to.
#[derive(Debug, PartialEq)]
pub(super) enum Checked {
    Right,
    /// Ask again with this message.
    Again(HostMessage),
    /// That was the last allowed attempt.
    Refused,
    /// Not an answer to an open question.
    Ignored,
}

impl Gate {
    pub fn new(verifier: Verifier, peer: String, window: Option<ApprovalWindowGuard>) -> Self {
        Self {
            verifier,
            peer,
            nonce: None,
            window,
            deadline: Instant::now() + GATE_TIMEOUT,
            refused: None,
        }
    }

    /// A fresh question for the viewer.
    pub fn ask(&mut self, access: &PasswordAccess) -> HostMessage {
        let left = access.attempts_left(&self.peer);
        self.question(false, left)
    }

    fn question(&mut self, wrong: bool, left: usize) -> HostMessage {
        let nonce: [u8; NONCE_LEN] = rand::random();
        self.nonce = Some(nonce);
        HostMessage::PasswordWanted { salt: hex(&self.verifier.salt), nonce: hex(&nonce), wrong, left }
    }

    /// Checks the viewer's proof for this connection.
    pub fn check(
        &mut self,
        access: &PasswordAccess,
        proof: &[u8; KEY_LEN],
        channel: Option<[u8; KEY_LEN]>,
    ) -> Checked {
        if self.refused.is_some() {
            return Checked::Ignored;
        }
        let (Some(nonce), Some(channel)) = (self.nonce.take(), channel) else {
            return Checked::Ignored;
        };
        if self.verifier.check(proof, &nonce, &channel) {
            access.right(&self.peer);
            return Checked::Right;
        }
        let left = access.wrong(&self.peer);
        tracing::warn!(left, "wrong access password");
        if left == 0 { Checked::Refused } else { Checked::Again(self.question(true, left)) }
    }

    /// Refuses the request; the viewer gets a moment to hear why.
    pub fn refuse(&mut self, end: SessionEnd) -> HostMessage {
        let reason = match end {
            SessionEnd::WrongPassword => Refusal::WrongPassword,
            SessionEnd::Timeout => Refusal::Timeout,
            _ => Refusal::Declined,
        };
        self.refused = Some(end);
        self.window = None;
        self.nonce = None;
        self.deadline = Instant::now() + LEAVE_TIMEOUT;
        HostMessage::AccessRefused { reason }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Exactly `N` bytes in hex.
pub(crate) fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::access::PER_PEER;
    use crate::security::password::{MIN_PASSWORD_CHARS, prove};

    const CHANNEL: [u8; KEY_LEN] = [3; KEY_LEN];

    fn answer(question: &HostMessage, password: &str) -> [u8; KEY_LEN] {
        let HostMessage::PasswordWanted { salt, nonce, .. } = question else {
            panic!("not a question: {question:?}");
        };
        prove(password, &unhex(salt).unwrap(), &unhex(nonce).unwrap(), &CHANNEL).unwrap()
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_password_opens_the_gate_and_five_wrong_ones_close_it() {
        let dir = tempfile::tempdir().unwrap();
        let access = PasswordAccess::load(dir.path().join("access-password.dat"));
        access.set("correct horse").unwrap();
        let gate = || Gate::new(access.for_peer("a").unwrap(), "a".into(), None);

        // Nothing was asked yet; then an answer for a connection that is not known.
        let mut first = gate();
        assert_eq!(first.check(&access, &[0; KEY_LEN], Some(CHANNEL)), Checked::Ignored);
        let question = first.ask(&access);
        assert_eq!(first.check(&access, &answer(&question, "correct horse"), None), Checked::Ignored);
        // That question is used up: the same answer does not count later.
        assert_eq!(first.check(&access, &answer(&question, "correct horse"), Some(CHANNEL)), Checked::Ignored);
        let question = first.ask(&access);
        assert_eq!(first.check(&access, &answer(&question, "correct horse"), Some(CHANNEL)), Checked::Right);

        let mut second = gate();
        let mut question = second.ask(&access);
        for left in (1..PER_PEER).rev() {
            let wrong = "x".repeat(MIN_PASSWORD_CHARS);
            let Checked::Again(next) = second.check(&access, &answer(&question, &wrong), Some(CHANNEL)) else {
                panic!("expected another question");
            };
            assert!(matches!(next, HostMessage::PasswordWanted { wrong: true, left: l, .. } if l == left));
            question = next;
        }
        assert_eq!(second.check(&access, &answer(&question, "wrong again"), Some(CHANNEL)), Checked::Refused);
        // The right password is too late now, here and on the next connection.
        second.refuse(SessionEnd::WrongPassword);
        assert_eq!(second.check(&access, &answer(&question, "correct horse"), Some(CHANNEL)), Checked::Ignored);
        assert!(access.for_peer("a").is_none());
    }

    #[test]
    fn the_viewer_hears_why() {
        let verifier = || Verifier::new("12345678").unwrap();
        for (end, reason) in [
            (SessionEnd::WrongPassword, Refusal::WrongPassword),
            (SessionEnd::Timeout, Refusal::Timeout),
            (SessionEnd::Declined, Refusal::Declined),
        ] {
            let mut gate = Gate::new(verifier(), "a".into(), None);
            assert_eq!(gate.refuse(end.clone()), HostMessage::AccessRefused { reason });
            assert_eq!(gate.refused, Some(end));
        }
    }

    #[test]
    fn hex_there_and_back() {
        let bytes: [u8; 4] = [0, 15, 16, 255];
        assert_eq!(hex(&bytes), "000f10ff");
        assert_eq!(unhex::<4>("000f10ff"), Some(bytes));
        assert_eq!(unhex::<4>("000F10FF"), Some(bytes));
        assert_eq!(unhex::<4>("000f10f"), None);
        assert_eq!(unhex::<4>("000f10fg"), None);
        assert_eq!(unhex::<2>("+1+2"), None);
    }
}
