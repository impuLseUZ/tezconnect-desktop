//! What the Linux code shares: which kind of desktop this is, connections to X11 and the
//! portal of a Wayland desktop.

pub mod portal;

use std::fmt::Display;

use x11rb::rust_connection::RustConnection;

use crate::error::{AppError, AppResult};

/// Whether the person here is in a Wayland session. X11 programs run there too, but see
/// neither the screen nor other programs' input.
pub fn on_wayland() -> bool {
    is_set("WAYLAND_DISPLAY")
}

/// Whether the person here is in an X11 session.
pub fn on_x11() -> bool {
    !on_wayland() && is_set("DISPLAY")
}

fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

/// Whether this desktop's screen can be shared.
pub fn can_host() -> bool {
    on_wayland() || on_x11()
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
