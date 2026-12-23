//! Turns validated viewer messages into the low-level actions to inject, and remembers
//! what is held down so it can always be let go: when the viewer loses focus, control
//! is withdrawn, the connection drops or the session ends. A key left "down" on the
//! host would keep typing or keep Ctrl held for the person sitting there.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::keymap::{ScanCode, scan_code};
use super::mapping::{Rect, to_desktop};
use super::protocol::{Button, ViewerMessage};

/// Messages per second accepted from the viewer. A mouse sends ~60–250 moves a second;
/// anything far beyond that is not a person.
const RATE_LIMIT: u32 = 600;
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// One action for the injector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawInput {
    /// Move the pointer to this desktop pixel.
    MoveTo { x: i32, y: i32 },
    Button { button: Button, down: bool },
    /// Wheel in Windows units (120 per notch): positive scrolls up / right.
    Wheel { horizontal: bool, amount: i32 },
    Key { key: ScanCode, down: bool },
}

/// What happened to a message (besides the actions it produced).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    None,
    /// Too many messages this second; this one was dropped.
    RateLimited,
    /// A key with no scan code (e.g. Pause); nothing sent.
    UnknownKey(String),
}

#[derive(Default)]
pub struct InputState {
    monitor: Option<Rect>,
    keys: HashSet<ScanCode>,
    buttons: HashSet<Button>,
    window_start: Option<Instant>,
    in_window: u32,
}

impl InputState {
    /// The monitor whose picture the viewer sees.
    pub fn set_monitor(&mut self, monitor: Rect) {
        self.monitor = Some(monitor);
    }

    /// Actions for one message from the viewer.
    pub fn apply(&mut self, message: ViewerMessage, now: Instant) -> (Vec<RawInput>, Note) {
        // Letting go is never limited: dropping it would leave something held.
        let releases = matches!(
            message,
            ViewerMessage::Release
                | ViewerMessage::Hello { .. }
                | ViewerMessage::Clipboard { .. }
                | ViewerMessage::Monitor { .. } | ViewerMessage::Password { .. }
                | ViewerMessage::Key { down: false, .. }
                | ViewerMessage::Button { down: false, .. }
        );
        if !releases && !self.admit(now) {
            return (Vec::new(), Note::RateLimited);
        }
        let mut out = Vec::new();
        let mut note = Note::None;
        match message {
            ViewerMessage::Move { x, y } => self.move_to(x, y, &mut out),
            ViewerMessage::Button { b, down, x, y } => {
                self.move_to(x, y, &mut out);
                if down {
                    self.buttons.insert(b);
                } else {
                    self.buttons.remove(&b);
                }
                out.push(RawInput::Button { button: b, down });
            }
            ViewerMessage::Wheel { dx, dy } => {
                if dy != 0 {
                    out.push(RawInput::Wheel { horizontal: false, amount: dy });
                }
                if dx != 0 {
                    out.push(RawInput::Wheel { horizontal: true, amount: dx });
                }
            }
            ViewerMessage::Key { code, down } => match scan_code(&code) {
                Some(key) => {
                    if down {
                        self.keys.insert(key);
                    } else {
                        self.keys.remove(&key);
                    }
                    out.push(RawInput::Key { key, down });
                }
                None => note = Note::UnknownKey(code),
            },
            ViewerMessage::Release => out = self.release_all(),
            // Not input; the session handles it before it gets here.
            ViewerMessage::Hello { .. } | ViewerMessage::Clipboard { .. } | ViewerMessage::Monitor { .. } | ViewerMessage::Password { .. } => {}
        }
        (out, note)
    }

    /// Lets go of every key and button the viewer is holding.
    pub fn release_all(&mut self) -> Vec<RawInput> {
        let mut out: Vec<RawInput> = self
            .keys
            .drain()
            .map(|key| RawInput::Key { key, down: false })
            .collect();
        out.extend(self.buttons.drain().map(|button| RawInput::Button { button, down: false }));
        out
    }

    /// Whether anything is held.
    pub fn holding(&self) -> bool {
        !self.keys.is_empty() || !self.buttons.is_empty()
    }

    fn move_to(&self, x: f64, y: f64, out: &mut Vec<RawInput>) {
        if let Some(monitor) = &self.monitor {
            let (x, y) = to_desktop(monitor, x, y);
            out.push(RawInput::MoveTo { x, y });
        }
    }

    fn admit(&mut self, now: Instant) -> bool {
        match self.window_start {
            Some(start) if now.duration_since(start) < RATE_WINDOW => {
                self.in_window += 1;
                self.in_window <= RATE_LIMIT
            }
            _ => {
                self.window_start = Some(now);
                self.in_window = 1;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> InputState {
        let mut s = InputState::default();
        s.set_monitor(Rect { x: 0, y: 0, width: 1001, height: 501 });
        s
    }

    fn key(code: &str, down: bool) -> ViewerMessage {
        ViewerMessage::Key { code: code.into(), down }
    }

    #[test]
    fn a_click_moves_first_then_presses() {
        let mut s = state();
        let (out, _) = s.apply(
            ViewerMessage::Button { b: Button::Left, down: true, x: 0.5, y: 1.0 },
            Instant::now(),
        );
        assert_eq!(
            out,
            vec![
                RawInput::MoveTo { x: 500, y: 500 },
                RawInput::Button { button: Button::Left, down: true }
            ]
        );
        assert!(s.holding());
    }

    #[test]
    fn release_lets_go_of_everything_held() {
        let mut s = state();
        let now = Instant::now();
        s.apply(key("ControlLeft", true), now);
        s.apply(key("KeyC", true), now);
        s.apply(key("KeyC", false), now);
        s.apply(ViewerMessage::Button { b: Button::Right, down: true, x: 0.0, y: 0.0 }, now);
        let (out, _) = s.apply(ViewerMessage::Release, now);
        assert_eq!(out.len(), 2);
        assert!(out.contains(&RawInput::Key { key: scan_code("ControlLeft").unwrap(), down: false }));
        assert!(out.contains(&RawInput::Button { button: Button::Right, down: false }));
        assert!(!s.holding());
        assert!(s.release_all().is_empty());
    }

    #[test]
    fn wheel_goes_both_ways() {
        let mut s = state();
        let (out, _) = s.apply(ViewerMessage::Wheel { dx: 120, dy: -240 }, Instant::now());
        assert_eq!(
            out,
            vec![
                RawInput::Wheel { horizontal: false, amount: -240 },
                RawInput::Wheel { horizontal: true, amount: 120 }
            ]
        );
    }

    #[test]
    fn unknown_keys_send_nothing() {
        let mut s = state();
        let (out, note) = s.apply(key("Pause", true), Instant::now());
        assert!(out.is_empty());
        assert_eq!(note, Note::UnknownKey("Pause".into()));
    }

    #[test]
    fn no_monitor_yet_means_no_pointer_moves() {
        let mut s = InputState::default();
        let (out, _) = s.apply(ViewerMessage::Move { x: 0.5, y: 0.5 }, Instant::now());
        assert!(out.is_empty());
    }

    #[test]
    fn a_flood_is_cut_but_letting_go_still_works() {
        let mut s = state();
        let now = Instant::now();
        s.apply(key("ShiftLeft", true), now);
        for _ in 0..RATE_LIMIT {
            s.apply(ViewerMessage::Move { x: 0.1, y: 0.1 }, now);
        }
        assert_eq!(s.apply(ViewerMessage::Move { x: 0.2, y: 0.2 }, now).1, Note::RateLimited);
        let (out, note) = s.apply(key("ShiftLeft", false), now);
        assert_eq!(note, Note::None);
        assert_eq!(out.len(), 1);
        // A new second admits again.
        let later = now + RATE_WINDOW;
        assert_eq!(s.apply(ViewerMessage::Move { x: 0.2, y: 0.2 }, later).1, Note::None);
    }
}
