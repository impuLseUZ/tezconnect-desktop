//! Host: mouse and keyboard from the viewer, within what the person here allows.
//!
//! Input is applied only while control is allowed and the session is active (video
//! flowing, the server's `CONNECTED`), never before the person here accepted. Anything
//! held is let go whenever that stops being true.

use std::time::{Duration, Instant};

use crate::input::{self, Injector, InputState, Note, ViewerMessage};
use crate::service::Elevated;

/// What the session should do after a message from the viewer.
pub(super) struct Reply {
    /// Tell the viewer that Windows here refuses its input.
    pub notify_refused: bool,
    /// The viewer introduced itself.
    pub hello: Option<PeerHello>,
    /// Text the viewer copied, while control is allowed and the session active.
    pub clipboard: Option<String>,
    /// The monitor the viewer wants to see, while control is allowed: whoever may move
    /// windows here may also look at the other monitors.
    pub monitor: Option<usize>,
    /// An answer to the password question.
    pub proof: Option<String>,
}

/// A message that is not input, for the session to handle.
enum Other {
    Hello(PeerHello),
    Clipboard(String),
    Monitor(usize),
    Proof(String),
}

/// The viewer's version and features from its hello.
pub(super) struct PeerHello {
    pub app: String,
    pub features: Vec<String>,
}

/// The viewer is told about refused input at most this often.
const REFUSED_NOTICE_EVERY: Duration = Duration::from_secs(10);

/// The injection thread starts with the first input actually applied, so a view-only
/// session never creates it.
pub(super) struct Control {
    pub allowed: bool,
    pub state: InputState,
    injector: Option<Injector>,
    /// The Windows service's part in this session, once the picture starts.
    pub elevated: Elevated,
    /// Counts for the end-of-session log line.
    applied: u64,
    refused: u64,
    unknown_key_logged: bool,
    rate_limit_logged: bool,
    refused_noticed: Option<Instant>,
}

impl Control {
    pub fn new(allowed: bool) -> Self {
        Self {
            allowed,
            state: InputState::default(),
            injector: None,
            elevated: Elevated::default(),
            applied: 0,
            refused: 0,
            unknown_key_logged: false,
            rate_limit_logged: false,
            refused_noticed: None,
        }
    }

    /// One message from the viewer. `active`: the session is connected and streaming.
    pub fn on_message(&mut self, data: &[u8], active: bool) -> Reply {
        let other = self.apply_message(data, active);
        let mut reply = Reply {
            notify_refused: self.refused_notice_due(),
            hello: None,
            clipboard: None,
            monitor: None,
            proof: None,
        };
        match other {
            Some(Other::Hello(hello)) => reply.hello = Some(hello),
            Some(Other::Clipboard(text)) => reply.clipboard = Some(text),
            Some(Other::Monitor(index)) => reply.monitor = Some(index),
            Some(Other::Proof(proof)) => reply.proof = Some(proof),
            None => {}
        }
        reply
    }

    fn refused_notice_due(&mut self) -> bool {
        let refused = self.injector.as_ref().is_some_and(Injector::take_refused);
        if !refused || self.refused_noticed.is_some_and(|t| t.elapsed() < REFUSED_NOTICE_EVERY) {
            return false;
        }
        self.refused_noticed = Some(Instant::now());
        true
    }

    /// Applies one message; returns what is not input (the hello, copied text).
    fn apply_message(&mut self, data: &[u8], active: bool) -> Option<Other> {
        let message = match input::protocol::parse(data) {
            Ok(message) => message,
            Err(reason) => {
                self.refused += 1;
                tracing::debug!(?reason, "input message refused");
                return None;
            }
        };
        if let ViewerMessage::Hello { app, features } = message {
            return Some(Other::Hello(PeerHello { app, features }));
        }
        if let ViewerMessage::Password { proof } = message {
            return Some(Other::Proof(proof));
        }
        if !self.allowed || !active {
            // A viewer that does not know yet; nothing is applied.
            self.refused += 1;
            return None;
        }
        if let ViewerMessage::Clipboard { text } = message {
            return Some(Other::Clipboard(text));
        }
        if let ViewerMessage::Monitor { index } = message {
            return Some(Other::Monitor(index));
        }
        let (actions, note) = self.state.apply(message, Instant::now());
        match note {
            Note::None => {}
            Note::RateLimited if !self.rate_limit_logged => {
                self.rate_limit_logged = true;
                tracing::warn!("too much input from the viewer; some is dropped");
            }
            Note::UnknownKey(code) if !self.unknown_key_logged => {
                self.unknown_key_logged = true;
                tracing::debug!(%code, "a key that cannot be sent was skipped");
            }
            Note::RateLimited | Note::UnknownKey(_) => {}
        }
        if actions.is_empty() {
            return None;
        }
        self.applied += 1;
        self.inject(actions);
        None
    }

    /// Lets go of every held key and button, if any.
    pub fn release_all(&mut self, why: &str) {
        if !self.state.holding() {
            return;
        }
        tracing::info!("releasing held keys and buttons: {why}");
        let actions = self.state.release_all();
        self.inject(actions);
    }

    fn inject(&mut self, actions: Vec<input::RawInput>) {
        if self.injector.is_none() {
            match Injector::start(self.elevated.clone()) {
                Ok(injector) => {
                    tracing::info!("remote control: input from the viewer is being applied");
                    self.injector = Some(injector);
                }
                Err(e) => {
                    tracing::error!("cannot start applying remote input: {e}");
                    return;
                }
            }
        }
        if let Some(injector) = &self.injector {
            injector.inject(actions);
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.release_all("the session is closing");
        if self.applied > 0 || self.refused > 0 {
            tracing::info!(applied = self.applied, refused = self.refused, "remote input summary");
        }
    }
}
