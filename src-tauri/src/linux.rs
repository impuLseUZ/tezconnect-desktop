//! What the Linux code shares: which kind of desktop this is, and connections to X11.

use std::fmt::Display;

use x11rb::rust_connection::RustConnection;

use crate::error::{AppError, AppResult};

/// Whether the person here is in a Wayland session. X11 programs run there too, but see
/// neither the screen nor other programs' input.
pub fn on_wayland() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|v: std::ffi::OsString| !v.is_empty());
    set("WAYLAND_DISPLAY")
}

/// Whether this desktop's screen can be shared.
pub fn can_host() -> bool {
    !on_wayland() && std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

/// A new connection to the X server and its screen's number.
pub fn connect() -> AppResult<(RustConnection, usize)> {
    RustConnection::connect(None).map_err(|e| AppError::Platform(format!("cannot reach the X server: {e}")))
}

/// Names the failed step of a conversation with the X server.
pub trait X11Context<T> {
    fn x11(self, what: &str) -> AppResult<T>;
}

impl<T, E: Display> X11Context<T> for Result<T, E> {
    fn x11(self, what: &str) -> AppResult<T> {
        self.map_err(|e| AppError::Platform(format!("X11: {what}: {e}")))
    }
}
