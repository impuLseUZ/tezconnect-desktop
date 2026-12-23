//! Messages on the `input` data channel, as JSON text.
//!
//! Viewer → host: pointer and keyboard events. Host → viewer: whether control is
//! allowed. Both ways: copied text ([`crate::clipboard`]). Every message is a closed,
//! validated shape: nothing in it is executed, looked up on disk or passed to a shell.

use serde::{Deserialize, Serialize};

use crate::clipboard::MAX_TEXT_BYTES;

/// Longest message accepted from the viewer, in bytes (clipboard text aside).
pub const MAX_MESSAGE_BYTES: usize = 256;
/// Longest clipboard message, in bytes: room for [`MAX_TEXT_BYTES`] of text with JSON
/// escapes, within the 256 KiB a data channel message may have.
pub const MAX_CLIPBOARD_MESSAGE_BYTES: usize = 240 * 1024;
/// How a clipboard message from the viewer starts (`JSON.stringify` keeps key order).
const CLIPBOARD_PREFIX: &[u8] = br#"{"t":"clipboard","#;
/// Both sides share copied text (in the hello).
pub const CLIPBOARD_FEATURE: &str = "clipboard";
/// Longest `KeyboardEvent.code` there is ("NumpadParenRight" is 16).
const MAX_CODE_LEN: usize = 32;
/// Versions are like "0.2.0" or "1.4.0-beta.2".
const MAX_VERSION_LEN: usize = 32;
const MAX_FEATURES: usize = 16;
const MAX_FEATURE_LEN: usize = 32;

/// This build's version, sent in the hello.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// What this build supports on the `input` channel, sent in the hello (for the logs
/// and future decisions; unknown names are ignored).
pub const FEATURES: &[&str] = &["control", "verificationCode", "inputRefused", CLIPBOARD_FEATURE, MONITORS_FEATURE, PASSWORD_FEATURE];
/// The viewer can show a choice of the host's monitors (in the hello).
pub const MONITORS_FEATURE: &str = "monitors";
/// The viewer can answer [`HostMessage::PasswordWanted`] (in the hello).
pub const PASSWORD_FEATURE: &str = "password";
/// Monitors listed to the viewer at most.
pub const MAX_MONITORS: usize = 16;
/// Added to the host's hello on a Mac, so a viewer on Windows can send its Ctrl as Cmd.
pub const MAC_HOST_FEATURE: &str = "macHost";
/// One wheel notch in Windows units (`WHEEL_DELTA`).
pub const WHEEL_NOTCH: i32 = 120;
/// Wheel movement per message is capped at this many notches.
const MAX_WHEEL_NOTCHES: i32 = 20;

/// A mouse button, named as the viewer's `MouseEvent.button` order suggests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    Left,
    Middle,
    Right,
    /// Browser "back" side button (X1).
    Back,
    /// Browser "forward" side button (X2).
    Forward,
}

/// Viewer → host.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum ViewerMessage {
    /// Pointer at (`x`, `y`): fractions 0..1 of the shared picture.
    Move { x: f64, y: f64 },
    /// A button pressed or released at (`x`, `y`).
    Button {
        b: Button,
        down: bool,
        x: f64,
        y: f64,
    },
    /// Wheel movement in Windows units (120 per notch); positive `dy` scrolls up,
    /// positive `dx` scrolls right.
    Wheel { dx: i32, dy: i32 },
    /// A key by its physical position (`KeyboardEvent.code`), so neither side's
    /// keyboard layout matters.
    Key { code: String, down: bool },
    /// Let go of everything held (the viewer lost focus).
    Release,
    /// The viewer's version, sent once when the channel opens.
    Hello { app: String, features: Vec<String> },
    /// Text copied on the viewer's computer, for the clipboard here.
    Clipboard { text: String },
    /// Show this monitor: its place in the last [`HostMessage::Monitors`] list.
    Monitor { index: usize },
    /// The answer to [`HostMessage::PasswordWanted`]: 32 bytes in hex, never the password.
    Password { proof: String },
}

/// One of the host's monitors, as the viewer and the interface here see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedMonitor {
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// Host → viewer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum HostMessage {
    /// Whether the person at the host allows the viewer to use mouse and keyboard.
    Control { allowed: bool },
    /// Windows on the host refused the input just sent (an elevated window, UAC, the
    /// lock screen, a minimized Remote Desktop session). Sent at most every few seconds.
    InputRefused,
    /// The host's version, sent once when the channel opens.
    Hello { app: String, features: Vec<String> },
    /// Text copied on this computer, for the viewer's clipboard.
    Clipboard { text: String },
    /// The monitors here and which one is shown (`current`, `None` until video starts).
    /// Sent to viewers with the `monitors` feature, again whenever something changes.
    Monitors { list: Vec<SharedMonitor>, current: Option<usize> },
    /// The request is not accepted yet, and the access password would open it. `salt` and
    /// `nonce` in hex; `wrong`: the last answer was not right; `left`: attempts left.
    PasswordWanted { salt: String, nonce: String, wrong: bool, left: usize },
    /// The password was right, or the person here allowed the connection.
    AccessGranted,
    /// The request is refused; the session ends.
    AccessRefused { reason: Refusal },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    Declined,
    Timeout,
    WrongPassword,
}

impl HostMessage {
    /// This build's hello; `files`: this computer takes and sends files (the setting).
    pub fn hello(files: bool) -> Self {
        let mut features: Vec<String> = FEATURES.iter().map(|f| f.to_string()).collect();
        if cfg!(target_os = "macos") {
            features.push(MAC_HOST_FEATURE.to_string());
        }
        if files {
            features.push(crate::files::FILES_FEATURE.to_string());
        }
        HostMessage::Hello {
            app: APP_VERSION.to_string(),
            features,
        }
    }
}

impl HostMessage {
    pub fn to_json(&self) -> String {
        // Serializing a fixed enum cannot fail.
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Why a message was refused (for the debug log; the viewer is not told).
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    TooLong,
    Malformed,
    BadValue,
}

/// Parses and checks one message from the viewer.
pub fn parse(data: &[u8]) -> Result<ViewerMessage, Refused> {
    let limit = if data.starts_with(CLIPBOARD_PREFIX) {
        MAX_CLIPBOARD_MESSAGE_BYTES
    } else {
        MAX_MESSAGE_BYTES
    };
    if data.len() > limit {
        return Err(Refused::TooLong);
    }
    let message: ViewerMessage = serde_json::from_slice(data).map_err(|_| Refused::Malformed)?;
    validate(message)
}

fn validate(message: ViewerMessage) -> Result<ViewerMessage, Refused> {
    let fraction = |v: f64| if v.is_finite() { Ok(v.clamp(0.0, 1.0)) } else { Err(Refused::BadValue) };
    Ok(match message {
        ViewerMessage::Move { x, y } => ViewerMessage::Move { x: fraction(x)?, y: fraction(y)? },
        ViewerMessage::Button { b, down, x, y } => ViewerMessage::Button {
            b,
            down,
            x: fraction(x)?,
            y: fraction(y)?,
        },
        ViewerMessage::Wheel { dx, dy } => {
            let cap = MAX_WHEEL_NOTCHES * WHEEL_NOTCH;
            ViewerMessage::Wheel {
                dx: dx.clamp(-cap, cap),
                dy: dy.clamp(-cap, cap),
            }
        }
        ViewerMessage::Key { code, down } => {
            let plain = !code.is_empty()
                && code.len() <= MAX_CODE_LEN
                && code.chars().all(|c| c.is_ascii_alphanumeric());
            if !plain {
                return Err(Refused::BadValue);
            }
            ViewerMessage::Key { code, down }
        }
        ViewerMessage::Release => ViewerMessage::Release,
        ViewerMessage::Hello { app, features } => {
            let version_ok = !app.is_empty()
                && app.len() <= MAX_VERSION_LEN
                && app.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
            let features_ok = features.len() <= MAX_FEATURES
                && features.iter().all(|f| {
                    !f.is_empty() && f.len() <= MAX_FEATURE_LEN && f.chars().all(|c| c.is_ascii_alphanumeric())
                });
            if !version_ok || !features_ok {
                return Err(Refused::BadValue);
            }
            ViewerMessage::Hello { app, features }
        }
        ViewerMessage::Clipboard { text } => {
            // A NUL would cut the text short in the Windows clipboard.
            if text.is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
                return Err(Refused::BadValue);
            }
            ViewerMessage::Clipboard { text }
        }
        ViewerMessage::Monitor { index } => {
            if index >= MAX_MONITORS {
                return Err(Refused::BadValue);
            }
            ViewerMessage::Monitor { index }
        }
        ViewerMessage::Password { proof } => {
            if proof.len() != 64 || !proof.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Refused::BadValue);
            }
            ViewerMessage::Password { proof }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_message() {
        assert_eq!(
            parse(br#"{"t":"move","x":0.25,"y":0.5}"#),
            Ok(ViewerMessage::Move { x: 0.25, y: 0.5 })
        );
        assert_eq!(
            parse(br#"{"t":"button","b":"right","down":true,"x":1,"y":0}"#),
            Ok(ViewerMessage::Button { b: Button::Right, down: true, x: 1.0, y: 0.0 })
        );
        assert_eq!(
            parse(br#"{"t":"wheel","dx":0,"dy":-120}"#),
            Ok(ViewerMessage::Wheel { dx: 0, dy: -120 })
        );
        assert_eq!(
            parse(br#"{"t":"key","code":"KeyA","down":false}"#),
            Ok(ViewerMessage::Key { code: "KeyA".into(), down: false })
        );
        assert_eq!(parse(br#"{"t":"release"}"#), Ok(ViewerMessage::Release));
        assert_eq!(
            parse(br#"{"t":"hello","app":"0.2.0","features":["control","verificationCode"]}"#),
            Ok(ViewerMessage::Hello {
                app: "0.2.0".into(),
                features: vec!["control".into(), "verificationCode".into()]
            })
        );
    }

    #[test]
    fn monitor_choice() {
        assert_eq!(parse(br#"{"t":"monitor","index":1}"#), Ok(ViewerMessage::Monitor { index: 1 }));
        assert_eq!(parse(br#"{"t":"monitor","index":16}"#), Err(Refused::BadValue));
        assert_eq!(parse(br#"{"t":"monitor","index":-1}"#), Err(Refused::Malformed));
        let list = vec![SharedMonitor { width: 2560, height: 1440, primary: true }];
        assert_eq!(
            HostMessage::Monitors { list, current: Some(0) }.to_json(),
            r#"{"t":"monitors","list":[{"width":2560,"height":1440,"primary":true}],"current":0}"#
        );
    }

    #[test]
    fn password_messages() {
        let proof = "0f".repeat(32);
        assert_eq!(
            parse(format!(r#"{{"t":"password","proof":"{proof}"}}"#).as_bytes()),
            Ok(ViewerMessage::Password { proof })
        );
        assert_eq!(parse(br#"{"t":"password","proof":"my password"}"#), Err(Refused::BadValue));
        let wanted = HostMessage::PasswordWanted { salt: "00".into(), nonce: "11".into(), wrong: true, left: 2 };
        assert_eq!(wanted.to_json(), r#"{"t":"passwordWanted","salt":"00","nonce":"11","wrong":true,"left":2}"#);
        assert_eq!(HostMessage::AccessGranted.to_json(), r#"{"t":"accessGranted"}"#);
        assert_eq!(
            HostMessage::AccessRefused { reason: Refusal::WrongPassword }.to_json(),
            r#"{"t":"accessRefused","reason":"wrongPassword"}"#
        );
    }

    #[test]
    fn refuses_odd_hellos() {
        assert_eq!(parse(br#"{"t":"hello","app":"","features":[]}"#), Err(Refused::BadValue));
        assert_eq!(parse(br#"{"t":"hello","app":"1.0 beta","features":[]}"#), Err(Refused::BadValue));
        assert_eq!(parse(br#"{"t":"hello","app":"1.0","features":["a b"]}"#), Err(Refused::BadValue));
    }

    #[test]
    fn clamps_positions_and_wheel() {
        assert_eq!(
            parse(br#"{"t":"move","x":-3,"y":7.5}"#),
            Ok(ViewerMessage::Move { x: 0.0, y: 1.0 })
        );
        assert_eq!(
            parse(br#"{"t":"wheel","dx":99999,"dy":-99999}"#),
            Ok(ViewerMessage::Wheel { dx: 2400, dy: -2400 })
        );
    }

    #[test]
    fn refuses_anything_else() {
        assert_eq!(parse(br#"{"t":"exec","cmd":"calc"}"#), Err(Refused::Malformed));
        assert_eq!(parse(br#"{"t":"move","x":0.1,"y":0.1,"extra":1}"#), Err(Refused::Malformed));
        assert_eq!(parse(br#"{"t":"key","code":"Key A","down":true}"#), Err(Refused::BadValue));
        assert_eq!(parse(br#"{"t":"key","code":"","down":true}"#), Err(Refused::BadValue));
        assert_eq!(parse(br#"{"t":"button","b":"thumb","down":true,"x":0,"y":0}"#), Err(Refused::Malformed));
        assert_eq!(parse(b"not json"), Err(Refused::Malformed));
        let long = format!(r#"{{"t":"key","code":"{}","down":true}}"#, "A".repeat(300));
        assert_eq!(parse(long.as_bytes()), Err(Refused::TooLong));
    }

    #[test]
    fn clipboard_text_may_be_long() {
        let text = "строка\t\"в кавычках\"\n".repeat(1500);
        let json = serde_json::to_string(&serde_json::json!({ "t": "clipboard", "text": text })).unwrap();
        assert!(json.len() > MAX_MESSAGE_BYTES);
        assert_eq!(parse(json.as_bytes()), Ok(ViewerMessage::Clipboard { text }));
    }

    #[test]
    fn refuses_odd_clipboard_text() {
        assert_eq!(parse(br#"{"t":"clipboard","text":""}"#), Err(Refused::BadValue));
        assert_eq!(parse(br#"{"t":"clipboard","text":"a\u0000b"}"#), Err(Refused::BadValue));
        let too_long = format!(r#"{{"t":"clipboard","text":"{}"}}"#, "a".repeat(MAX_TEXT_BYTES + 1));
        assert_eq!(parse(too_long.as_bytes()), Err(Refused::BadValue));
        let huge = format!(r#"{{"t":"clipboard","text":"{}"}}"#, "a".repeat(MAX_CLIPBOARD_MESSAGE_BYTES));
        assert_eq!(parse(huge.as_bytes()), Err(Refused::TooLong));
        // Only clipboard messages may be long.
        let long_key = format!(r#"{{"t":"key","code":"KeyA","down":true,"pad":"{}"}}"#, "a".repeat(300));
        assert_eq!(parse(long_key.as_bytes()), Err(Refused::TooLong));
    }

    #[test]
    fn host_message_json() {
        assert_eq!(HostMessage::Control { allowed: true }.to_json(), r#"{"t":"control","allowed":true}"#);
        assert_eq!(HostMessage::InputRefused.to_json(), r#"{"t":"inputRefused"}"#);
        assert_eq!(
            HostMessage::Clipboard { text: "a\n\"b\"".into() }.to_json(),
            r#"{"t":"clipboard","text":"a\n\"b\""}"#
        );
        let hello = HostMessage::hello(false).to_json();
        assert!(hello.starts_with(&format!(r#"{{"t":"hello","app":"{APP_VERSION}","features":["control""#)));
        assert!(!hello.contains(r#""files""#));
        assert!(HostMessage::hello(true).to_json().contains(r#""files""#));
    }
}
