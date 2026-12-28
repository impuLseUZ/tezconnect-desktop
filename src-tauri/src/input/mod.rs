//! Remote control: mouse and keyboard from the viewer, applied on the host.
//!
//! The viewer sends events on the `input` data channel ([`protocol`]); the host session
//! checks that the person here allows control, turns each event into actions
//! ([`state`]: positions via [`mapping`], keys via [`keymap`]) and injects them
//! ([`Injector`]: `SendInput` on Windows, `CGEvent` on macOS, XTest or the portal on Linux). Whatever is held is let go when control
//! ends for any reason.

pub mod grab;
pub mod keymap;
pub mod mac_keys;
pub mod mapping;
pub mod protocol;
pub mod state;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{Injector, send_input};

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::Injector;

#[cfg(any(target_os = "linux", test))]
pub mod evdev;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
mod portal;

#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub use linux::Injector;

pub use mapping::Rect;
pub use protocol::{APP_VERSION, HostMessage, SharedMonitor, ViewerMessage};
pub use state::{InputState, Note, RawInput};

/// Other platforms have no injector yet: input is accepted and dropped.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub struct Injector;

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl Injector {
    pub fn start(_elevated: crate::service::Elevated) -> std::io::Result<Self> {
        Ok(Self)
    }

    pub fn inject(&self, _actions: Vec<RawInput>) {}

    pub fn take_refused(&self) -> bool {
        false
    }
}
