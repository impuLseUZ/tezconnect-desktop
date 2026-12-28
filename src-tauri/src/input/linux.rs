//! Injects input into the Linux desktop on a thread of its own, so the session task never
//! waits on the desktop: with XTest under X11, through the portal under Wayland.

use std::collections::HashSet;
use std::sync::mpsc;

use super::evdev::key_code;
use super::portal::Portal;
use super::protocol::{Button, WHEEL_NOTCH};
use super::state::RawInput;
use super::x11::XTest;
use crate::error::AppResult;

/// One thing to do, in terms both kinds of desktop know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    MoveTo { x: i32, y: i32 },
    Button { button: Button, down: bool },
    /// Positive is up or right.
    Notches { horizontal: bool, count: i32 },
    /// A key by its Linux code.
    Key { code: u16, down: bool },
}

/// A desktop that takes input.
pub trait Desktop {
    fn post(&mut self, actions: &[Action]) -> AppResult<()>;
}

/// Sends actions to the injection thread. Dropping it ends the thread after the queued
/// actions (the final "let go of everything") are sent.
pub struct Injector {
    tx: mpsc::Sender<Vec<RawInput>>,
}

impl Injector {
    pub fn start(_elevated: crate::service::Elevated) -> std::io::Result<Self> {
        let mut desktop: Box<dyn Desktop + Send> = if crate::linux::on_wayland() {
            Box::new(Portal)
        } else {
            Box::new(XTest::connect().map_err(std::io::Error::other)?)
        };
        let (tx, rx) = mpsc::channel::<Vec<RawInput>>();
        std::thread::Builder::new().name("input-injector".into()).spawn(move || {
            let mut translator = Translator::default();
            while let Ok(input) = rx.recv() {
                if let Err(e) = desktop.post(&translator.translate(input)) {
                    tracing::warn!("remote input is over: {e}");
                    return;
                }
            }
        })?;
        Ok(Self { tx })
    }

    pub fn inject(&self, actions: Vec<RawInput>) {
        if !actions.is_empty() {
            let _ = self.tx.send(actions);
        }
    }

    /// No window here turns input away.
    pub fn take_refused(&self) -> bool {
        false
    }
}

#[derive(Default)]
struct Translator {
    /// Keys held: the desktop repeats them itself, so the viewer's repeats are left out.
    held: HashSet<u16>,
    /// Parts of a notch still to come, vertical and horizontal.
    wheel: [i32; 2],
}

impl Translator {
    fn translate(&mut self, input: Vec<RawInput>) -> Vec<Action> {
        input.into_iter().filter_map(|input| self.one(input)).collect()
    }

    fn one(&mut self, input: RawInput) -> Option<Action> {
        match input {
            RawInput::MoveTo { x, y } => Some(Action::MoveTo { x, y }),
            RawInput::Button { button, down } => Some(Action::Button { button, down }),
            RawInput::Wheel { horizontal, amount } => {
                let total = &mut self.wheel[usize::from(horizontal)];
                *total += amount;
                let count = *total / WHEEL_NOTCH;
                *total -= count * WHEEL_NOTCH;
                (count != 0).then_some(Action::Notches { horizontal, count })
            }
            RawInput::Key { key, down } => {
                let code = key_code(key)?;
                let news = if down { self.held.insert(code) } else { self.held.remove(&code) };
                news.then_some(Action::Key { code, down })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keymap::scan_code;

    #[test]
    fn repeats_are_left_out_and_wheel_steps_add_up() {
        let mut translator = Translator::default();
        let key = |down| RawInput::Key { key: scan_code("KeyA").unwrap(), down };
        let wheel = |amount| RawInput::Wheel { horizontal: false, amount };
        let input = vec![key(true), key(true), key(false), key(false), wheel(-60), wheel(-200), wheel(20)];
        let expected = [
            Action::Key { code: 30, down: true },
            Action::Key { code: 30, down: false },
            Action::Notches { horizontal: false, count: -2 },
        ];
        assert_eq!(translator.translate(input), expected);
    }
}
