//! Injects input with `SendInput` on a thread of its own, so the session task never
//! waits on the input queue of the desktop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GetLastError, WIN32_ERROR};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

use super::mapping::{Rect, to_absolute};
use super::protocol::Button;
use super::state::RawInput;
use crate::service::Elevated;

/// "Blocked by Windows" is logged at most this often.
const BLOCKED_LOG_EVERY: Duration = Duration::from_secs(10);
/// Marks input Tez Connect injected (visible to hooks as `dwExtraInfo`).
pub(super) const EXTRA_INFO: usize = 0x5443_4E58; // "TCNX"

/// Sends actions to the injection thread. Dropping it ends the thread after the queued
/// actions (the final "let go of everything") are injected.
pub struct Injector {
    tx: mpsc::Sender<Vec<RawInput>>,
    /// Set when Windows refused input since the last [`Injector::take_refused`].
    refused: Arc<AtomicBool>,
    elevated: Elevated,
}

impl Injector {
    /// `elevated`: applies the input instead of this program where the service runs, also
    /// in administrator windows and on the lock screen.
    pub fn start(elevated: Elevated) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<RawInput>>();
        let refused = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&refused);
        let helper = elevated.clone();
        std::thread::Builder::new()
            .name("input-injector".into())
            .spawn(move || run(rx, &flag, &helper))?;
        Ok(Self { tx, refused, elevated })
    }

    /// Whether Windows refused some input since the last call.
    pub fn take_refused(&self) -> bool {
        self.refused.swap(false, Ordering::Relaxed) | self.elevated.take_refused()
    }

    pub fn inject(&self, actions: Vec<RawInput>) {
        if !actions.is_empty() {
            let _ = self.tx.send(actions);
        }
    }
}

/// Applies actions on the desktop this thread is attached to. On failure: how many
/// Windows took, and why it stopped.
pub fn send_input(actions: &[RawInput]) -> Result<(), (u32, WIN32_ERROR)> {
    let screen = virtual_screen();
    let inputs: Vec<INPUT> = actions.iter().map(|a| to_input(*a, &screen)).collect();
    // SAFETY: valid, fully initialized structures of the stated size.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if (sent as usize) < inputs.len() {
        return Err((sent, unsafe { GetLastError() }));
    }
    Ok(())
}

fn run(rx: mpsc::Receiver<Vec<RawInput>>, refused: &AtomicBool, elevated: &Elevated) {
    let mut last_blocked_log: Option<Instant> = None;
    while let Ok(actions) = rx.recv() {
        if elevated.send_input(&actions) {
            continue;
        }
        if let Err((sent, error)) = send_input(&actions) {
            refused.store(true, Ordering::Relaxed);
            if last_blocked_log.is_none_or(|t| t.elapsed() >= BLOCKED_LOG_EVERY) {
                last_blocked_log = Some(Instant::now());
                // 5 (access denied): UIPI (an elevated window in front) or a desktop that
                // takes no input: UAC, the lock screen, a minimized or disconnected RDP
                // session.
                tracing::warn!(
                    sent,
                    of = actions.len(),
                    error = error.0,
                    "Windows did not accept the remote input: a window running as administrator, \
                     a UAC prompt, the lock screen, or a minimized or disconnected Remote Desktop \
                     session"
                );
            }
        }
    }
}

fn virtual_screen() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32,
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32,
        }
    }
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                // Signed wheel amounts travel in this unsigned field.
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: EXTRA_INFO,
            },
        },
    }
}

fn to_input(action: RawInput, screen: &Rect) -> INPUT {
    match action {
        RawInput::MoveTo { x, y } => {
            let (ax, ay) = to_absolute((x, y), screen);
            mouse(ax, ay, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)
        }
        RawInput::Button { button, down } => {
            let (flags, data) = match (button, down) {
                (Button::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (Button::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
                (Button::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (Button::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (Button::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (Button::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                // XBUTTON1 = 1, XBUTTON2 = 2.
                (Button::Back, true) => (MOUSEEVENTF_XDOWN, 1),
                (Button::Back, false) => (MOUSEEVENTF_XUP, 1),
                (Button::Forward, true) => (MOUSEEVENTF_XDOWN, 2),
                (Button::Forward, false) => (MOUSEEVENTF_XUP, 2),
            };
            mouse(0, 0, data, flags)
        }
        RawInput::Wheel { horizontal, amount } => {
            let flags = if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL };
            mouse(0, 0, amount, flags)
        }
        RawInput::Key { key, down } => {
            let mut flags: KEYBD_EVENT_FLAGS = KEYEVENTF_SCANCODE;
            if key.extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                flags |= KEYEVENTF_KEYUP;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: key.code,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: EXTRA_INFO,
                    },
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keymap::scan_code;

    #[test]
    fn keys_are_sent_by_scan_code_with_the_extended_flag() {
        let screen = Rect { x: 0, y: 0, width: 100, height: 100 };
        let up = to_input(RawInput::Key { key: scan_code("ArrowUp").unwrap(), down: false }, &screen);
        assert_eq!(up.r#type, INPUT_KEYBOARD);
        let ki = unsafe { up.Anonymous.ki };
        assert_eq!(ki.wScan, 0x48);
        assert_eq!(ki.wVk, VIRTUAL_KEY(0));
        assert_eq!(ki.dwFlags, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
    }

    #[test]
    fn wheel_down_is_a_negative_amount() {
        let screen = Rect { x: 0, y: 0, width: 100, height: 100 };
        let wheel = to_input(RawInput::Wheel { horizontal: false, amount: -120 }, &screen);
        let mi = unsafe { wheel.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_WHEEL);
        assert_eq!(mi.mouseData as i32, -120);
    }
}
