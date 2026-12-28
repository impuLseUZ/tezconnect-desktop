//! The optional Windows service: administrator windows, UAC prompts and the lock screen.
//!
//! Tez Connect runs with the rights of the person who started it. Windows does not let
//! such a program type into administrator windows, nor see the "secure desktop" of UAC
//! prompts and the lock screen. The service, turned on in the settings with one
//! administrator prompt, does both for it during a session, and nothing else:
//!
//! ```text
//! Tez Connect (user) ──pipe──► tezconnect-service.exe --service        (SYSTEM, session 0)
//!        ▲                          │ checks who connected, starts
//!        └──────── same pipe ───────┴► tezconnect-service.exe --desktop-helper (SYSTEM, user's session)
//! ```
//!
//! - [`manage`]: installing, removing and the state shown in the settings.
//! - [`run`]: the service process: the pipe and the check of who connects.
//! - [`helper`]: applies input and captures desktops other than the user's own.
//! - [`Elevated`]: the session's end of the pipe.
//!
//! The service is a copy of the program in Program Files, where only administrators can
//! change it; the program itself lives in a folder its user can write to. What this
//! does and does not protect from: docs/SECURITY.md.

#[cfg(windows)]
mod desktop;
#[cfg(windows)]
pub mod helper;
#[cfg(windows)]
mod link;
#[cfg(windows)]
pub mod manage;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod wire;

#[cfg(windows)]
pub use link::{Elevated, Picture};

use serde::Serialize;

/// What the settings show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceState {
    /// Not offered to this copy (portable, from the Store, or not on Windows).
    Unavailable,
    Off,
    On,
    /// Installed, but stopped, from an incompatible version, or for another user or
    /// copy: installing it again puts it right.
    Repair,
}

/// Does the work of a process started as the service, its helper or its installer.
/// `None`: this is an ordinary start of the program. The value is the exit code.
pub fn run_from_args() -> Option<i32> {
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            [manage::SERVICE_ARG] => Some(run::dispatch()),
            [manage::HELPER_ARG, service, pipe] => Some(helper::main(service, pipe)),
            [manage::INSTALL_ARG, user] => Some(manage::exit_code("installing", manage::install(user))),
            [manage::REMOVE_ARG] => Some(manage::exit_code("removing", manage::remove())),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Elsewhere there is no such service: macOS asks for its permissions once and then
/// allows all of this.
#[cfg(not(windows))]
#[derive(Debug, Clone, Default)]
pub struct Elevated(());

#[cfg(not(windows))]
impl Elevated {
    pub fn connect() -> Self {
        Self(())
    }
}
