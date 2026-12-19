//! Privacy permissions a Mac needs before it can be shared: «Screen Recording» to
//! capture the screen and «Accessibility» to apply the remote mouse and keyboard.
//! macOS asks the person once per app; after that only System Settings can change it.
//! Windows has no such switches, so there is nothing to report there.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPermissions {
    pub screen_recording: bool,
    pub accessibility: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    ScreenRecording,
    Accessibility,
}

/// The permissions this platform asks for; `None` where there are none (Windows).
pub fn current() -> Option<HostPermissions> {
    #[cfg(target_os = "macos")]
    {
        use objc2_core_graphics::{CGPreflightPostEventAccess, CGPreflightScreenCaptureAccess};
        Some(HostPermissions {
            screen_recording: CGPreflightScreenCaptureAccess(),
            accessibility: CGPreflightPostEventAccess(),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Asks macOS for a permission. The first time macOS shows its own prompt and lists
/// Tez Connect in System Settings; after that it stays silent, so the matching
/// settings page is opened for the person to switch it on.
#[cfg(target_os = "macos")]
pub fn request(permission: Permission) -> Option<&'static str> {
    use objc2_core_graphics::{CGRequestPostEventAccess, CGRequestScreenCaptureAccess};
    let granted = match permission {
        Permission::ScreenRecording => CGRequestScreenCaptureAccess(),
        Permission::Accessibility => CGRequestPostEventAccess(),
    };
    tracing::info!(?permission, granted, "macOS permission requested");
    (!granted).then(|| settings_url(permission))
}

/// System Settings → Privacy & Security, at the list for `permission`.
pub fn settings_url(permission: Permission) -> &'static str {
    match permission {
        Permission::ScreenRecording => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        Permission::Accessibility => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_pages_are_the_privacy_lists() {
        assert!(settings_url(Permission::ScreenRecording).ends_with("Privacy_ScreenCapture"));
        assert!(settings_url(Permission::Accessibility).ends_with("Privacy_Accessibility"));
        let kind: Permission = serde_json::from_str("\"screenRecording\"").unwrap();
        assert_eq!(kind, Permission::ScreenRecording);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn nothing_to_ask_outside_macos() {
        assert_eq!(current(), None);
    }
}
