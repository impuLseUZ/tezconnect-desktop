//! Application wiring: startup, tray, window lifecycle.

pub mod approval;
pub mod package;
pub mod permissions;
pub mod bootstrap;
pub mod indicator;
pub mod single_instance;
pub mod texts;
pub mod tray;
pub mod window;

/// Whether this computer can share its screen (host a session): Windows, macOS and Linux
/// with an X11 desktop. Elsewhere Tez Connect can only connect to other computers,
/// incoming connections are off on the server and refused on the LAN.
pub fn can_host() -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::linux::can_host()
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(windows, target_os = "macos"))
    }
}

/// Command-line flag passed by the Windows autostart entry.
pub const AUTOSTART_ARG: &str = "--autostart";
