//! Screen capture.
//!
//! Platform-neutral types live here; the Windows implementation (Windows Graphics
//! Capture on a shared D3D11 device) lives in `windows`, the macOS one
//! (ScreenCaptureKit) in `macos`, the Linux ones in `x11` and, for Wayland, `pipewire`. All enumerate monitors, start a capture that
//! publishes the latest frame into a `FrameSlot`, and stop and release on drop.

use serde::Serialize;

#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(any(target_os = "linux", test))]
pub mod i420;

#[cfg(target_os = "linux")]
pub mod pipewire;

#[cfg(target_os = "linux")]
pub mod x11;

/// Why a capture ended by itself.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEnd {
    MonitorDisconnected,
    /// The monitor was moved or has another size now.
    Changed,
    Failed(String),
}

/// A physical display as seen by the capture backend. Coordinates are in physical
/// pixels on the virtual desktop on Windows and in points on macOS: the space each
/// platform's input injection uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    /// Stable identifier for this session: the GDI device name on Windows
    /// (`\\.\DISPLAY1`), the Core Graphics display id on macOS, RandR's name on X11.
    pub id: String,
    /// Human-friendly label such as "Display 1".
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
    /// Effective DPI scale (1.0 = 96 DPI on Windows); pixels per point on macOS, where
    /// the rectangle above is in points.
    pub scale: f32,
}

/// Picks the monitor with `id`, or the primary one, or the first one.
pub fn choose_monitor<'a>(
    monitors: &'a [MonitorInfo],
    id: Option<&str>,
) -> Option<&'a MonitorInfo> {
    id.and_then(|id| monitors.iter().find(|m| m.id == id))
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            name: id.into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: primary,
            scale: 1.0,
        }
    }

    #[test]
    fn chooses_requested_then_primary_then_first() {
        let list = vec![mon("a", false), mon("b", true)];
        assert_eq!(choose_monitor(&list, Some("a")).unwrap().id, "a");
        assert_eq!(choose_monitor(&list, Some("gone")).unwrap().id, "b");
        assert_eq!(choose_monitor(&list, None).unwrap().id, "b");
        let no_primary = vec![mon("x", false)];
        assert_eq!(choose_monitor(&no_primary, None).unwrap().id, "x");
        assert!(choose_monitor(&[], None).is_none());
    }
}
