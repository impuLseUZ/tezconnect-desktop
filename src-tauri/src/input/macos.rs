//! Injects input with `CGEvent` on a thread of its own, so the session task never
//! waits on the window server.
//!
//! macOS posts synthetic events only for apps the person allowed under «Privacy &
//! Security → Accessibility»; without it `CGEventPost` drops them silently, so the
//! injector checks the permission and reports a refusal like Windows' UIPI does.
//!
//! Unlike `SendInput`, a `CGEvent` carries the whole state the receiving app looks at:
//! a move with a button held is a "dragged" event, the modifiers held are flags on every
//! event, and a double click is a second click with click state 2. The injector keeps
//! that state itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGPreflightPostEventAccess, CGScrollEventUnit,
};

use super::mac_keys::{Modifier, mac_key_code};
use super::protocol::{Button, WHEEL_NOTCH};
use super::state::RawInput;

/// "Not allowed by macOS" is logged at most this often.
const BLOCKED_LOG_EVERY: Duration = Duration::from_secs(10);
/// Marks events Tez Connect posted (`kCGEventSourceUserData`).
const USER_DATA: i64 = 0x5443_4E58; // "TCNX"
/// Two clicks closer than this in time and space make a double click.
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_DISTANCE: f64 = 4.0;

/// Sends actions to the injection thread. Dropping it ends the thread after the queued
/// actions (the final "let go of everything") are posted.
pub struct Injector {
    tx: mpsc::Sender<Vec<RawInput>>,
    /// Set when macOS refused input since the last [`Injector::take_refused`].
    refused: Arc<AtomicBool>,
}

impl Injector {
    pub fn start(_elevated: crate::service::Elevated) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<RawInput>>();
        let refused = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&refused);
        std::thread::Builder::new()
            .name("input-injector".into())
            .spawn(move || run(rx, &flag))?;
        Ok(Self { tx, refused })
    }

    /// Whether macOS refused some input since the last call.
    pub fn take_refused(&self) -> bool {
        self.refused.swap(false, Ordering::Relaxed)
    }

    pub fn inject(&self, actions: Vec<RawInput>) {
        if !actions.is_empty() {
            let _ = self.tx.send(actions);
        }
    }
}

fn run(rx: mpsc::Receiver<Vec<RawInput>>, refused: &AtomicBool) {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    let mut poster = Poster::new(source);
    let mut last_blocked_log: Option<Instant> = None;
    while let Ok(actions) = rx.recv() {
        if !CGPreflightPostEventAccess() {
            refused.store(true, Ordering::Relaxed);
            if last_blocked_log.is_none_or(|t| t.elapsed() >= BLOCKED_LOG_EVERY) {
                last_blocked_log = Some(Instant::now());
                tracing::warn!(
                    "macOS did not accept the remote input: Tez Connect is not allowed under \
                     Privacy & Security → Accessibility"
                );
            }
            // Still track what is held, so letting go stays consistent once allowed.
        }
        for action in actions {
            poster.apply(action);
        }
    }
}

/// What the injector remembers between events.
struct Poster {
    source: Option<CFRetained<CGEventSource>>,
    position: CGPoint,
    flags: CGEventFlags,
    /// Held modifier keys by macOS key code (left and right are separate keys).
    modifiers: Vec<u16>,
    buttons: Vec<Button>,
    clicks: ClickCounter,
    wheel: WheelAccumulator,
}

impl Poster {
    fn new(source: Option<CFRetained<CGEventSource>>) -> Self {
        Self {
            source,
            position: CGPoint { x: 0.0, y: 0.0 },
            flags: CGEventFlags(0),
            modifiers: Vec::new(),
            buttons: Vec::new(),
            clicks: ClickCounter::default(),
            wheel: WheelAccumulator::default(),
        }
    }

    fn apply(&mut self, action: RawInput) {
        match action {
            RawInput::MoveTo { x, y } => {
                self.position = CGPoint { x: f64::from(x), y: f64::from(y) };
                // A move with a button held is a drag; apps select text and move windows
                // only on drag events.
                let (kind, button) = match self.buttons.first() {
                    Some(b) => (dragged_type(*b), mouse_button(*b)),
                    None => (CGEventType::MouseMoved, CGMouseButton::Left),
                };
                let event = CGEvent::new_mouse_event(self.source.as_deref(), kind, self.position, button);
                if let Some(b) = self.buttons.first() {
                    set_button_number(event.as_deref(), *b);
                }
                self.post(event);
            }
            RawInput::Button { button, down } => {
                if down {
                    if !self.buttons.contains(&button) {
                        self.buttons.push(button);
                    }
                } else {
                    self.buttons.retain(|b| *b != button);
                }
                let count = if down {
                    self.clicks.press(button, self.position, Instant::now())
                } else {
                    self.clicks.current()
                };
                let kind = button_type(button, down);
                let event = CGEvent::new_mouse_event(
                    self.source.as_deref(),
                    kind,
                    self.position,
                    mouse_button(button),
                );
                set_button_number(event.as_deref(), button);
                CGEvent::set_integer_value_field(
                    event.as_deref(),
                    CGEventField::MouseEventClickState,
                    count,
                );
                self.post(event);
            }
            RawInput::Wheel { horizontal, amount } => {
                let lines = self.wheel.add(horizontal, amount);
                if lines == 0 {
                    return;
                }
                // Wheel 1 is vertical (positive scrolls up, as on Windows); wheel 2 is
                // horizontal, where macOS counts positive to the left.
                let (vertical, sideways) = if horizontal { (0, -lines) } else { (lines, 0) };
                let event = CGEvent::new_scroll_wheel_event2(
                    self.source.as_deref(),
                    CGScrollEventUnit::Line,
                    2,
                    vertical,
                    sideways,
                    0,
                );
                self.post(event);
            }
            RawInput::Key { key, down } => {
                let Some(code) = mac_key_code(key) else {
                    return;
                };
                if let Some(modifier) = Modifier::of(code) {
                    if down {
                        if !self.modifiers.contains(&code) {
                            self.modifiers.push(code);
                        }
                    } else {
                        self.modifiers.retain(|c| *c != code);
                    }
                    let held = self
                        .modifiers
                        .iter()
                        .any(|c| Modifier::of(*c) == Some(modifier));
                    if held {
                        self.flags.0 |= modifier.flag();
                    } else {
                        self.flags.0 &= !modifier.flag();
                    }
                }
                let event = CGEvent::new_keyboard_event(self.source.as_deref(), code, down);
                self.post(event);
            }
        }
    }

    fn post(&self, event: Option<CFRetained<CGEvent>>) {
        let Some(event) = event else {
            tracing::debug!("CGEvent could not be created");
            return;
        };
        CGEvent::set_flags(Some(&event), self.flags);
        CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, USER_DATA);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
}

fn mouse_button(button: Button) -> CGMouseButton {
    match button {
        Button::Left => CGMouseButton::Left,
        Button::Right => CGMouseButton::Right,
        Button::Middle | Button::Back | Button::Forward => CGMouseButton::Center,
    }
}

/// `kCGMouseEventButtonNumber`: 2 middle, 3 back, 4 forward (macOS numbers "other"
/// buttons from 2).
fn set_button_number(event: Option<&CGEvent>, button: Button) {
    let number = match button {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    };
    CGEvent::set_integer_value_field(event, CGEventField::MouseEventButtonNumber, number);
}

fn button_type(button: Button, down: bool) -> CGEventType {
    match (button, down) {
        (Button::Left, true) => CGEventType::LeftMouseDown,
        (Button::Left, false) => CGEventType::LeftMouseUp,
        (Button::Right, true) => CGEventType::RightMouseDown,
        (Button::Right, false) => CGEventType::RightMouseUp,
        (_, true) => CGEventType::OtherMouseDown,
        (_, false) => CGEventType::OtherMouseUp,
    }
}

fn dragged_type(button: Button) -> CGEventType {
    match button {
        Button::Left => CGEventType::LeftMouseDragged,
        Button::Right => CGEventType::RightMouseDragged,
        _ => CGEventType::OtherMouseDragged,
    }
}

/// Counts clicks for `kCGMouseEventClickState`: 1, 2 (double), 3 (triple) …
#[derive(Default)]
struct ClickCounter {
    last: Option<(Button, CGPoint, Instant)>,
    count: i64,
}

impl ClickCounter {
    fn press(&mut self, button: Button, at: CGPoint, now: Instant) -> i64 {
        let repeat = self.last.is_some_and(|(b, p, t)| {
            b == button
                && now.duration_since(t) <= DOUBLE_CLICK_TIME
                && (p.x - at.x).abs() <= DOUBLE_CLICK_DISTANCE
                && (p.y - at.y).abs() <= DOUBLE_CLICK_DISTANCE
        });
        self.count = if repeat { self.count + 1 } else { 1 };
        self.last = Some((button, at, now));
        self.count
    }

    fn current(&self) -> i64 {
        self.count.max(1)
    }
}

/// Turns Windows wheel units (120 a notch, smaller from precise touchpads) into whole
/// lines, keeping the remainder for the next message.
#[derive(Default)]
struct WheelAccumulator {
    vertical: i32,
    horizontal: i32,
}

impl WheelAccumulator {
    fn add(&mut self, horizontal: bool, amount: i32) -> i32 {
        let total = if horizontal { &mut self.horizontal } else { &mut self.vertical };
        *total += amount;
        let lines = *total / WHEEL_NOTCH;
        *total -= lines * WHEEL_NOTCH;
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_second_click_in_place_is_a_double_click() {
        let mut clicks = ClickCounter::default();
        let t = Instant::now();
        let at = CGPoint { x: 100.0, y: 100.0 };
        assert_eq!(clicks.press(Button::Left, at, t), 1);
        assert_eq!(clicks.press(Button::Left, at, t + Duration::from_millis(200)), 2);
        assert_eq!(clicks.press(Button::Left, at, t + Duration::from_millis(400)), 3);
        // Too late: a new single click.
        assert_eq!(clicks.press(Button::Left, at, t + Duration::from_secs(2)), 1);
        // Another button: a new single click.
        assert_eq!(clicks.press(Button::Right, at, t + Duration::from_millis(2100)), 1);
        // Moved away: a new single click.
        let far = CGPoint { x: 300.0, y: 100.0 };
        assert_eq!(clicks.press(Button::Right, far, t + Duration::from_millis(2200)), 1);
    }

    #[test]
    fn wheel_keeps_the_remainder() {
        let mut wheel = WheelAccumulator::default();
        assert_eq!(wheel.add(false, 120), 1);
        assert_eq!(wheel.add(false, 60), 0);
        assert_eq!(wheel.add(false, 60), 1);
        assert_eq!(wheel.add(false, -240), -2);
        assert_eq!(wheel.add(true, 120), 1);
        assert_eq!(wheel.add(false, 0), 0);
    }
}
