//! Viewer side: takes the keyboard while the remote picture has the focus, so the
//! Windows key, Alt+Tab, Ctrl+Esc and the like reach the other computer instead of
//! acting here. Windows handles those before any window sees them, so a low-level
//! keyboard hook is needed.
//!
//! The hook exists only while the interface asks for it (control allowed, the picture
//! focused) and takes keys only while Tez Connect is the window in front. All keys go
//! the same way, not just the system ones, so their order is kept. The keys go to the
//! interface, which sends them like any other; nothing is stored or logged.
//! Ctrl+Alt+Del and Win+L stay with this computer: Windows gives them to no program.

use std::collections::HashSet;

use super::keymap::{ScanCode, code_name};

/// Event for the interface: `{"code":"MetaLeft","down":true}`.
pub const KEY_EVENT: &str = "keys://captured";

/// The Ctrl press Windows makes up in front of AltGr; the other computer makes its own.
const ALTGR_CTRL: u32 = 0x21D;

/// A key taken from this computer, by its `KeyboardEvent.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct GrabbedKey {
    pub code: &'static str,
    pub down: bool,
}

/// A key event as the hook sees it.
#[derive(Debug, Clone, Copy)]
pub struct KeyEvent {
    pub scan: u32,
    pub extended: bool,
    pub down: bool,
    /// Injected by Tez Connect itself (a host session on this computer).
    pub ours: bool,
    /// Windows already counts the key as held, from before this event.
    pub was_down: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Leave it to this computer.
    Pass,
    /// Take it; `Some` goes to the other computer.
    Take(Option<GrabbedKey>),
}

/// Decides which keys to take. A key whose press was left to this computer keeps its
/// release too, and the other way round: otherwise it would stay held somewhere.
#[derive(Default)]
pub struct Grab {
    taken: HashSet<(u32, bool)>,
}

impl Grab {
    pub fn decide(&mut self, event: KeyEvent, active: bool) -> Verdict {
        if event.ours {
            return Verdict::Pass;
        }
        let id = (event.scan, event.extended);
        let code = grabbed_code(event.scan, event.extended);
        if code.is_none() && event.scan != ALTGR_CTRL {
            return Verdict::Pass;
        }
        let key = |down| code.map(|code| GrabbedKey { code, down });
        if !event.down {
            return if self.taken.remove(&id) { Verdict::Take(key(false)) } else { Verdict::Pass };
        }
        if self.taken.contains(&id) {
            // Auto-repeat; not wanted there once the focus is gone.
            return Verdict::Take(if active { key(true) } else { None });
        }
        // F11 on its own is this window's key (see `isLocalShortcut` in remoteInput.ts).
        let local = code == Some("F11") && self.taken.is_empty();
        if !active || event.was_down || local {
            return Verdict::Pass;
        }
        self.taken.insert(id);
        Verdict::Take(key(true))
    }
}

/// The key's name, or `None` for keys that stay here: volume and media keys, and those
/// the other side does not know.
fn grabbed_code(scan: u32, extended: bool) -> Option<&'static str> {
    let code = u16::try_from(scan).ok()?;
    // The hook marks the right Shift as extended, though it has no E0 prefix.
    let extended = extended && code != 0x36;
    code_name(ScanCode { code, extended })
        .filter(|name| !name.starts_with("Audio") && !name.starts_with("Media"))
}

#[cfg(windows)]
pub use hook::KeyGrab;

/// Other systems keep their system shortcuts.
#[cfg(not(windows))]
#[derive(Default)]
pub struct KeyGrab(());

#[cfg(not(windows))]
impl KeyGrab {
    pub fn set(
        &self,
        _deliver: Option<impl FnMut(GrabbedKey) -> bool + Send + 'static>,
    ) -> std::io::Result<bool> {
        Ok(false)
    }
}

#[cfg(windows)]
mod hook {
    use std::cell::RefCell;
    use std::sync::{Mutex, mpsc};
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HC_ACTION,
        KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_UP, MSG, PM_NOREMOVE, PeekMessageW,
        PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_QUIT,
    };

    use super::super::windows::EXTRA_INFO;
    use super::{Grab, GrabbedKey, KeyEvent, Verdict};

    /// The hook's own thread; Windows calls the hook there.
    struct Running {
        thread_id: u32,
        thread: JoinHandle<()>,
    }

    /// The keyboard hook of this computer: at most one, only while it is wanted.
    #[derive(Default)]
    pub struct KeyGrab {
        running: Mutex<Option<Running>>,
    }

    impl KeyGrab {
        /// Starts taking keys and passes them to `deliver` until that returns `false`,
        /// or stops with `None`. Returns whether keys are taken now.
        pub fn set(
            &self,
            deliver: Option<impl FnMut(GrabbedKey) -> bool + Send + 'static>,
        ) -> std::io::Result<bool> {
            let mut running = match self.running.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(old) = running.take() {
                stop(old);
            }
            if let Some(deliver) = deliver {
                *running = Some(start(deliver)?);
            }
            Ok(running.is_some())
        }
    }

    impl Drop for KeyGrab {
        fn drop(&mut self) {
            let running = match self.running.get_mut() {
                Ok(running) => running,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(old) = running.take() {
                stop(old);
            }
        }
    }

    fn stop(running: Running) {
        // Fails only if the thread has already ended.
        let _ = unsafe { PostThreadMessageW(running.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        let _ = running.thread.join();
    }

    thread_local! {
        /// What the hook works with; it runs on the thread that set it.
        static STATE: RefCell<Option<(Grab, mpsc::Sender<GrabbedKey>)>> = const { RefCell::new(None) };
    }

    fn start(mut deliver: impl FnMut(GrabbedKey) -> bool + Send + 'static) -> std::io::Result<Running> {
        let (keys, taken) = mpsc::channel::<GrabbedKey>();
        let (ready, started) = mpsc::channel::<std::io::Result<u32>>();
        let thread = std::thread::Builder::new().name("key-grab".into()).spawn(move || {
            let thread_id = unsafe { GetCurrentThreadId() };
            // Windows drops a hook that is slow to answer, so another thread delivers.
            let delivery = std::thread::Builder::new().name("key-grab-out".into()).spawn(move || {
                while let Ok(key) = taken.recv() {
                    if !deliver(key) {
                        let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
                        return;
                    }
                }
            });
            if let Err(e) = delivery {
                let _ = ready.send(Err(e));
                return;
            }
            STATE.set(Some((Grab::default(), keys)));
            let mut message = MSG::default();
            // Creates the thread's message queue, so a stop right away is not lost.
            let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
            let hook = unsafe {
                GetModuleHandleW(None)
                    .and_then(|module| SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module.into()), 0))
            };
            let hook = match hook {
                Ok(hook) => hook,
                Err(e) => {
                    STATE.set(None);
                    let _ = ready.send(Err(std::io::Error::other(e)));
                    return;
                }
            };
            let _ = ready.send(Ok(thread_id));
            // The hook is called from inside this wait.
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {}
            let _ = unsafe { UnhookWindowsHookEx(hook) };
            STATE.set(None);
        })?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok(Running { thread_id, thread }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(std::io::Error::other("the keyboard thread ended early")),
        }
    }

    /// Whether the window in front belongs to this program.
    fn in_front() -> bool {
        let mut process = 0;
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process));
            process == GetCurrentProcessId()
        }
    }

    unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && lparam.0 != 0 {
            // SAFETY: for HC_ACTION Windows passes a valid KBDLLHOOKSTRUCT.
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let event = KeyEvent {
                scan: info.scanCode,
                extended: info.flags.contains(LLKHF_EXTENDED),
                down: !info.flags.contains(LLKHF_UP),
                ours: info.dwExtraInfo == EXTRA_INFO,
                // Not updated by this event yet: the top bit is the state before it.
                was_down: unsafe { GetAsyncKeyState(info.vkCode as i32) } < 0,
            };
            let taken = STATE.with_borrow_mut(|state| {
                let Some((grab, keys)) = state else { return false };
                match grab.decide(event, in_front()) {
                    Verdict::Pass => false,
                    Verdict::Take(key) => {
                        if let Some(key) = key {
                            let _ = keys.send(key);
                        }
                        true
                    }
                }
            });
            if taken {
                return LRESULT(1);
            }
        }
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: (u32, bool) = (0x5B, true);
    const TAB: (u32, bool) = (0x0F, false);
    const F11: (u32, bool) = (0x57, false);
    const CTRL: (u32, bool) = (0x1D, false);

    fn event((scan, extended): (u32, bool), down: bool) -> KeyEvent {
        KeyEvent { scan, extended, down, ours: false, was_down: false }
    }

    fn take(code: &'static str, down: bool) -> Verdict {
        Verdict::Take(Some(GrabbedKey { code, down }))
    }

    #[test]
    fn takes_presses_and_their_releases() {
        let mut g = Grab::default();
        assert_eq!(g.decide(event(WIN, true), true), take("MetaLeft", true));
        assert_eq!(g.decide(event(TAB, true), true), take("Tab", true));
        assert_eq!(g.decide(event(TAB, true), true), take("Tab", true));
        assert_eq!(g.decide(event(TAB, false), true), take("Tab", false));
        // The window lost the focus meanwhile: the release still belongs to the press.
        assert_eq!(g.decide(event(WIN, true), false), Verdict::Take(None));
        assert_eq!(g.decide(event(WIN, false), false), take("MetaLeft", false));
        assert_eq!(g.decide(event(WIN, true), false), Verdict::Pass);
        assert_eq!(g.decide(event(WIN, false), true), Verdict::Pass);
    }

    #[test]
    fn a_key_held_from_before_stays_here() {
        let mut g = Grab::default();
        let repeat = KeyEvent { was_down: true, ..event(CTRL, true) };
        assert_eq!(g.decide(repeat, true), Verdict::Pass);
        assert_eq!(g.decide(event(CTRL, false), true), Verdict::Pass);
        assert_eq!(g.decide(event(CTRL, true), true), take("ControlLeft", true));
    }

    #[test]
    fn some_keys_stay_with_this_computer() {
        let mut g = Grab::default();
        assert_eq!(g.decide(KeyEvent { ours: true, ..event(WIN, true) }, true), Verdict::Pass);
        // Volume up, an unknown key, Pause.
        for key in [(0x30, true), (0x6F, true), (0x45, false)] {
            assert_eq!(g.decide(event(key, true), true), Verdict::Pass);
        }
        assert_eq!(g.decide(event(F11, true), true), Verdict::Pass);
        g.decide(event(CTRL, true), true);
        assert_eq!(g.decide(event(F11, true), true), take("F11", true));
    }

    #[test]
    fn right_shift_and_altgr() {
        let mut g = Grab::default();
        assert_eq!(g.decide(event((0x36, true), true), true), take("ShiftRight", true));
        // AltGr: the made-up Ctrl disappears, both press and release.
        assert_eq!(g.decide(event((ALTGR_CTRL, false), true), true), Verdict::Take(None));
        assert_eq!(g.decide(event((0x38, true), true), true), take("AltRight", true));
        assert_eq!(g.decide(event((ALTGR_CTRL, false), false), true), Verdict::Take(None));
    }

    /// Presses real keys in a window of its own, so it runs only when asked:
    /// `cargo test --lib real_windows_key -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore = "presses the Windows key on this computer"]
    fn real_windows_key_is_taken() {
        use std::sync::mpsc;
        use std::time::Duration;
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;

        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("STATIC"), w!("Tez Connect key test"),
                WS_POPUP | WS_VISIBLE, 0, 0, 200, 60, None, None, None, None,
            )
            .unwrap()
        };
        let front = || unsafe { GetForegroundWindow() } == window;
        let _ = unsafe { SetForegroundWindow(window) };
        assert!(front(), "the test window is not in front; no key was pressed");

        let (tx, rx) = mpsc::channel();
        let grab = KeyGrab::default();
        assert!(grab.set(Some(move |key: GrabbedKey| tx.send(key).is_ok())).unwrap());
        let press = |scan: u16, flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wScan: scan, dwFlags: KEYEVENTF_SCANCODE | flags, ..Default::default() },
            },
        };
        let keys = [
            press(0x5B, KEYEVENTF_EXTENDEDKEY),
            press(0x5B, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
            press(0x38, KEYBD_EVENT_FLAGS(0)),
            press(0x0F, KEYBD_EVENT_FLAGS(0)),
            press(0x0F, KEYEVENTF_KEYUP),
            press(0x38, KEYEVENTF_KEYUP),
        ];
        unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) };
        let got: Vec<_> = (0..keys.len())
            .map(|_| rx.recv_timeout(Duration::from_secs(1)).expect("a key was not taken"))
            .map(|k| (k.code, k.down))
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        let still_front = front();
        assert!(!grab.set(None::<fn(GrabbedKey) -> bool>).unwrap());
        let _ = unsafe { DestroyWindow(window) };
        assert_eq!(
            got,
            [("MetaLeft", true), ("MetaLeft", false), ("AltLeft", true), ("Tab", true), ("Tab", false), ("AltLeft", false)]
        );
        assert!(still_front, "Start or the task switcher opened on this computer");
    }
}
