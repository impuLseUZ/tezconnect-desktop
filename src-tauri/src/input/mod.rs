//! Remote control: mouse and keyboard from the viewer, applied on the host.
//!
//! The viewer sends events on the `input` data channel ([`protocol`]); the host session
//! checks that the person here allows control, turns each event into actions
//! ([`state`]: positions via [`mapping`], keys via [`keymap`]) and injects them
//! ([`Injector`], `SendInput` on Windows). Whatever is held is let go when control
//! ends for any reason.

pub mod keymap;
pub mod mapping;
pub mod protocol;
pub mod state;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::Injector;

pub use mapping::Rect;
pub use protocol::{APP_VERSION, HostMessage, ViewerMessage};
pub use state::{InputState, Note, RawInput};

/// Other platforms have no injector yet: input is accepted and dropped.
#[cfg(not(windows))]
pub struct Injector;

#[cfg(not(windows))]
impl Injector {
    pub fn start() -> std::io::Result<Self> {
        Ok(Self)
    }

    pub fn inject(&self, _actions: Vec<RawInput>) {}

    pub fn take_refused(&self) -> bool {
        false
    }
}
