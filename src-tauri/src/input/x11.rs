//! Injects input into an X11 desktop with XTest, on a thread of its own so the session
//! task never waits on the X server.

use std::collections::HashSet;
use std::sync::mpsc;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, Window,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use super::evdev::key_code;
use super::protocol::{Button, WHEEL_NOTCH};
use super::state::RawInput;
use crate::error::AppResult;
use crate::linux::{X11Context, connect};

/// X11 key codes start at 8; the rest is Linux's own numbering.
const KEY_CODE_OFFSET: u16 = 8;

/// Sends actions to the injection thread. Dropping it ends the thread after the queued
/// actions (the final "let go of everything") are sent.
pub struct Injector {
    tx: mpsc::Sender<Vec<RawInput>>,
}

impl Injector {
    pub fn start(_elevated: crate::service::Elevated) -> std::io::Result<Self> {
        let mut poster = Poster::connect().map_err(std::io::Error::other)?;
        let (tx, rx) = mpsc::channel::<Vec<RawInput>>();
        std::thread::Builder::new().name("input-injector".into()).spawn(move || {
            while let Ok(actions) = rx.recv() {
                if let Err(e) = poster.apply(actions) {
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

    /// X11 refuses nobody.
    pub fn take_refused(&self) -> bool {
        false
    }
}

struct Poster {
    conn: RustConnection,
    root: Window,
    /// Keys held: the X server repeats them itself, so the viewer's repeats are left out.
    held: HashSet<u8>,
    wheel: [i32; 2],
}

impl Poster {
    fn connect() -> AppResult<Self> {
        let (conn, screen) = connect()?;
        conn.xtest_get_version(2, 2).x11("XTest")?.reply().x11("XTest")?;
        let root = conn.setup().roots[screen].root;
        Ok(Self { conn, root, held: HashSet::new(), wheel: [0; 2] })
    }

    fn apply(&mut self, actions: Vec<RawInput>) -> AppResult<()> {
        for action in actions {
            match action {
                RawInput::MoveTo { x, y } => self.fake(MOTION_NOTIFY_EVENT, 0, (x as i16, y as i16))?,
                RawInput::Button { button, down } => self.button(button_number(button), down)?,
                RawInput::Wheel { horizontal, amount } => self.scroll(horizontal, amount)?,
                RawInput::Key { key, down } => {
                    let code = key_code(key).and_then(|c| u8::try_from(c + KEY_CODE_OFFSET).ok());
                    let Some(code) = code else { continue };
                    let news = if down { self.held.insert(code) } else { self.held.remove(&code) };
                    if news {
                        self.fake(if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, code, (0, 0))?;
                    }
                }
            }
        }
        self.conn.flush().x11("input")
    }

    /// The wheel is buttons 4–7, one click a notch; smaller steps add up.
    fn scroll(&mut self, horizontal: bool, amount: i32) -> AppResult<()> {
        let total = &mut self.wheel[usize::from(horizontal)];
        *total += amount;
        let notches = *total / WHEEL_NOTCH;
        *total -= notches * WHEEL_NOTCH;
        let button = match (horizontal, notches > 0) {
            (false, true) => 4,
            (false, false) => 5,
            (true, false) => 6,
            (true, true) => 7,
        };
        for _ in 0..notches.abs() {
            self.button(button, true)?;
            self.button(button, false)?;
        }
        Ok(())
    }

    fn button(&self, number: u8, down: bool) -> AppResult<()> {
        self.fake(if down { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT }, number, (0, 0))
    }

    fn fake(&self, kind: u8, detail: u8, (x, y): (i16, i16)) -> AppResult<()> {
        self.conn
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)
            .x11("input")
            .map(drop)
    }
}

fn button_number(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

/// Needs an X server (CI runs it under Xvfb); skipped without one.
#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    use super::*;
    use crate::input::keymap::scan_code;

    #[test]
    fn a_window_gets_the_clicks_keys_and_wheel() {
        if !crate::linux::can_host() {
            return;
        }
        let (conn, screen) = connect().unwrap();
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id().unwrap();
        let events = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::KEY_PRESS | EventMask::KEY_RELEASE;
        let look = CreateWindowAux::new().override_redirect(1).event_mask(events);
        conn.create_window(0, window, root, 600, 300, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &look).unwrap();
        conn.map_window(window).unwrap();
        conn.sync().unwrap();
        conn.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME).unwrap().check().unwrap();

        let key = |code: &str, down| RawInput::Key { key: scan_code(code).unwrap(), down };
        let injector = Injector::start(crate::service::Elevated::default()).unwrap();
        injector.inject(vec![
            RawInput::MoveTo { x: 620, y: 330 },
            RawInput::Button { button: Button::Left, down: true },
            RawInput::Button { button: Button::Left, down: false },
            RawInput::Wheel { horizontal: false, amount: 60 },
            RawInput::Wheel { horizontal: false, amount: 60 },
            key("KeyA", true),
            key("KeyA", true),
            key("KeyA", false),
        ]);

        let mut seen = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while seen.len() < 6 && Instant::now() < until {
            match conn.poll_for_event().unwrap() {
                Some(Event::ButtonPress(e)) => seen.push((true, e.detail, (e.event_x, e.event_y))),
                Some(Event::ButtonRelease(e)) => seen.push((false, e.detail, (e.event_x, e.event_y))),
                Some(Event::KeyPress(e)) => seen.push((true, e.detail, (0, 0))),
                Some(Event::KeyRelease(e)) => seen.push((false, e.detail, (0, 0))),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        let at = (20, 30);
        assert_eq!(seen, [(true, 1, at), (false, 1, at), (true, 4, at), (false, 4, at), (true, 38, (0, 0)), (false, 38, (0, 0))]);
    }
}
