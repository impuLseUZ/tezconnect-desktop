//! The session's end of the pipe to the helper.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::manage;
use super::pipe::Pipe;
use super::wire::{self, Note, ToApp, ToHelper};
use crate::input::RawInput;

/// The helper of the session before may still be leaving.
const OPEN_FOR: Duration = Duration::from_secs(5);

/// A picture of a UAC prompt, the lock screen or a screen saver.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub seq: u64,
}

#[derive(Default)]
struct State {
    pipe: Option<Arc<Pipe>>,
    /// Being opened, or open but the helper has not said anything yet.
    connecting: bool,
    closed: bool,
    monitor: Option<String>,
    secure: bool,
    picture: Option<Arc<Picture>>,
    pictures: u64,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    writing: Mutex<()>,
    refused: AtomicBool,
}

/// What the service does for one session. Without the service it does nothing, and the
/// program does what it can itself. The last copy dropped ends the helper.
#[derive(Clone, Default)]
pub struct Elevated(Option<Arc<Owner>>);

struct Owner(Arc<Shared>);

impl std::fmt::Debug for Elevated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "Elevated" } else { "Elevated(none)" })
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let pipe = {
            let mut state = self.0.state();
            state.closed = true;
            state.pipe.take()
        };
        if let Some(pipe) = pipe {
            // The reader holds the other reference and is waiting.
            pipe.cancel();
        }
    }
}

impl Elevated {
    /// Asks the service for a helper, without waiting for it.
    pub fn connect() -> Self {
        match manage::running_process() {
            Some(process) => Self::with(move || manage::open_pipe(process, OPEN_FOR)),
            None => Self::default(),
        }
    }

    fn with(open: impl FnOnce() -> Result<Pipe, String> + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        shared.state().connecting = true;
        let owner = Self(Some(Arc::new(Owner(Arc::clone(&shared)))));
        let spawned = std::thread::Builder::new().name("elevated".into()).spawn(move || {
            match open() {
                Ok(pipe) => shared.serve(pipe),
                Err(e) => tracing::warn!("the service is not used in this session: {e}"),
            }
            shared.lost();
        });
        match spawned {
            Ok(_) => owner,
            Err(e) => {
                tracing::warn!("the service is not used in this session: {e}");
                Self::default()
            }
        }
    }

    fn shared(&self) -> Option<&Shared> {
        self.0.as_deref().map(|owner| &*owner.0)
    }

    /// Lets the helper apply these actions. `false`: there is none.
    pub fn send_input(&self, actions: &[RawInput]) -> bool {
        self.shared().is_some_and(|shared| shared.send(&ToHelper::Input { actions: actions.to_vec() }))
    }

    /// Whether Windows refused some input since the last call.
    pub fn take_refused(&self) -> bool {
        self.shared().is_some_and(|shared| shared.refused.swap(false, Ordering::Relaxed))
    }

    /// The monitor whose picture is needed while the user's desktop is covered.
    pub fn show(&self, monitor: &str) {
        if let Some(shared) = self.shared() {
            shared.state().monitor = Some(monitor.to_string());
            shared.send(&ToHelper::Show { monitor: monitor.to_string() });
        }
    }

    /// Whether something else than the user's desktop is in front now.
    pub fn secure(&self) -> bool {
        self.shared().is_some_and(|shared| shared.state().secure)
    }

    /// Like [`Elevated::secure`], giving the helper up to `timeout` to say so.
    pub fn wait_secure(&self, timeout: Duration) -> bool {
        let Some(shared) = self.shared() else { return false };
        let state = shared.wait(timeout, |s| !s.secure && (s.connecting || s.pipe.is_some()));
        state.secure
    }

    /// Waits for a picture newer than `after`.
    pub fn picture(&self, after: u64, timeout: Duration) -> Option<Arc<Picture>> {
        let newer = |s: &State| s.picture.as_ref().filter(|p| p.seq > after).cloned();
        let state = self.shared()?.wait(timeout, |s| s.secure && newer(s).is_none());
        newer(&state).filter(|_| state.secure)
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // Plain assignments only: a panic elsewhere cannot leave it half-changed.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, timeout: Duration, mut going: impl FnMut(&State) -> bool) -> MutexGuard<'_, State> {
        self.changed
            .wait_timeout_while(self.state(), timeout, |s| going(s))
            .map(|(state, _)| state)
            .unwrap_or_else(|poisoned| poisoned.into_inner().0)
    }

    fn send(&self, message: &ToHelper) -> bool {
        let Some(pipe) = self.state().pipe.clone() else { return false };
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        wire::send_to_helper(&pipe, message).is_ok()
    }

    /// Reads what the helper says until the pipe closes.
    fn serve(&self, pipe: Pipe) {
        let pipe = Arc::new(pipe);
        loop {
            let message = match wire::read_from_helper(&pipe) {
                Ok(message) => message,
                Err(e) => {
                    if !self.state().closed {
                        tracing::warn!("the service's helper is gone: {e}");
                    }
                    return;
                }
            };
            match message {
                ToApp::Note(Note::Refused) => self.refused.store(true, Ordering::Relaxed),
                ToApp::Note(Note::Desktop { secure }) => {
                    if !self.desktop(secure, &pipe) {
                        return;
                    }
                }
                ToApp::Picture { width, height, bgra } => {
                    let mut state = self.state();
                    state.pictures += 1;
                    state.picture = Some(Arc::new(Picture { width, height, bgra, seq: state.pictures }));
                }
            }
            self.changed.notify_all();
        }
    }

    /// The first word from the helper puts it to use. `false`: the session is over.
    fn desktop(&self, secure: bool, pipe: &Arc<Pipe>) -> bool {
        let mut state = self.state();
        if state.closed {
            return false;
        }
        if state.secure != secure {
            tracing::info!(secure, "a UAC prompt, the lock screen or a screen saver");
            state.secure = secure;
            if !secure {
                state.picture = None;
            }
        }
        if state.pipe.is_none() {
            tracing::info!("the service's helper takes part in this session");
            state.pipe = Some(Arc::clone(pipe));
            state.connecting = false;
            let monitor = state.monitor.clone();
            drop(state);
            if let Some(monitor) = monitor {
                self.send(&ToHelper::Show { monitor });
            }
        }
        true
    }

    fn lost(&self) {
        let mut state = self.state();
        state.pipe = None;
        state.connecting = false;
        state.secure = false;
        state.picture = None;
        drop(state);
        self.changed.notify_all();
    }
}

/// Opens the pipe, for at most `patience`, while another session's helper holds it.
pub(super) fn open_patiently(name: &str, patience: Duration) -> windows::core::Result<Pipe> {
    let started = Instant::now();
    loop {
        match Pipe::open(name) {
            Err(_) if started.elapsed() < patience => std::thread::sleep(Duration::from_millis(100)),
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::pipe::tests::pair;

    fn eventually(mut check: impl FnMut() -> bool) {
        let started = Instant::now();
        while !check() {
            assert!(started.elapsed() < Duration::from_secs(5), "it did not happen");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn without_the_service_the_program_works_alone() {
        let none = Elevated::default();
        assert!(!none.send_input(&[RawInput::MoveTo { x: 1, y: 1 }]));
        assert!(!none.secure() && !none.take_refused());
        assert!(!none.wait_secure(Duration::from_secs(60)));
        assert!(none.picture(0, Duration::from_secs(60)).is_none());
        let failed = Elevated::with(|| Err("not there".into()));
        assert!(!failed.wait_secure(Duration::from_secs(60)));
    }

    #[test]
    fn input_goes_to_the_helper_and_pictures_come_back() {
        let (helper, app) = pair("link");
        let elevated = Elevated::with(move || Ok(app));
        // Remembered until the helper is there.
        elevated.show("one");
        assert!(!elevated.send_input(&[]));
        wire::send_note(&helper, Note::Desktop { secure: false }).unwrap();
        assert_eq!(wire::read_from_app(&helper).unwrap(), ToHelper::Show { monitor: "one".into() });
        let actions = vec![RawInput::MoveTo { x: 3, y: 4 }];
        eventually(|| elevated.send_input(&actions));
        assert_eq!(wire::read_from_app(&helper).unwrap(), ToHelper::Input { actions });
        assert!(!elevated.secure());

        wire::send_note(&helper, Note::Desktop { secure: true }).unwrap();
        assert!(elevated.wait_secure(Duration::from_secs(5)));
        wire::send_picture(&helper, 1, 1, &[1, 2, 3, 255]).unwrap();
        let picture = elevated.picture(0, Duration::from_secs(5)).unwrap();
        assert_eq!((picture.width, picture.height, picture.seq), (1, 1, 1));
        assert!(elevated.picture(1, Duration::from_millis(10)).is_none());
        wire::send_note(&helper, Note::Refused).unwrap();
        eventually(|| elevated.take_refused());
        assert!(!elevated.take_refused());

        // The user's desktop is back.
        wire::send_note(&helper, Note::Desktop { secure: false }).unwrap();
        eventually(|| !elevated.secure());
        assert!(elevated.picture(0, Duration::from_secs(60)).is_none());

        // The end of the session is the end of the helper.
        drop(elevated);
        assert!(wire::read_from_app(&helper).is_err());
    }

    #[test]
    fn a_helper_that_dies_is_no_longer_used() {
        let (helper, app) = pair("dies");
        let elevated = Elevated::with(move || Ok(app));
        wire::send_note(&helper, Note::Desktop { secure: true }).unwrap();
        assert!(elevated.wait_secure(Duration::from_secs(5)));
        drop(helper);
        eventually(|| !elevated.secure() && !elevated.send_input(&[]));
    }
}
