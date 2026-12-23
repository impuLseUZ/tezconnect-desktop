use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::storage::json_store::{self, Loaded};

pub const MAX_COMPUTER_NAME_LEN: usize = 64;
pub const MIN_FPS: u32 = 5;
pub const MAX_FPS: u32 = 60;
pub const DEFAULT_FPS: u32 = 30;
/// Lowest port accepted for the LAN listener (below are privileged/system ports).
pub const MIN_LAN_PORT: u16 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Interface language. Uzbek (Latin script) is the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    #[default]
    Uz,
    Ru,
    En,
}

/// Target picture quality. `Auto` lets the bandwidth estimator pick the bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum VideoQuality {
    #[default]
    Auto,
    Speed,
    Balanced,
    Quality,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Name shown to remote peers. Empty means "use the Windows computer name".
    pub computer_name: String,
    /// Start NexDesk when the user signs in to Windows.
    pub launch_at_startup: bool,
    /// When launched by Windows at sign-in, stay in the tray instead of opening the window.
    pub start_minimized: bool,
    /// Closing the window hides it to the tray so incoming requests can still be received.
    pub close_to_tray: bool,
    pub video_quality: VideoQuality,
    pub max_fps: u32,
    pub theme: Theme,
    pub language: Language,
    /// Custom log directory; `None` uses the default app log directory.
    pub log_dir: Option<PathBuf>,
    /// TCP port for connection requests from the LAN (applies after restart). If it is
    /// taken, the next free port is used and advertised.
    pub lan_port: u16,
    /// Address of the Tez Connect server, e.g. `https://go.tezconnect.uz:3477`.
    pub server_url: String,
    /// Whether other computers may ask to connect to this one. When off, requests are
    /// refused without asking (the server refuses them before they arrive).
    pub allow_incoming: bool,
    /// Whether the "allow mouse and keyboard" box starts ticked when someone asks to
    /// connect. The person still decides for each request and during the session.
    pub allow_control: bool,
    /// Viewer on a Mac: Cmd acts as Ctrl on the remote computer (Cmd+C → Ctrl+C).
    pub mac_cmd_as_ctrl: bool,
    /// Viewer on Windows: the Windows key, Alt+Tab and other system shortcuts go to the
    /// remote computer while its picture has the focus.
    pub send_system_keys: bool,
    /// While control is allowed in a session, text copied on one computer can be pasted
    /// on the other (both ways). Off: this computer neither sends nor takes it.
    pub share_clipboard: bool,
    /// While control is allowed in a session, files can be sent both ways; received
    /// ones go to DownloadsTez Connect. Off: this computer neither sends nor takes them.
    pub share_files: bool,
    /// Ask tezconnect.uz for a newer version on its own (at start, then once a day).
    /// When off, the program asks only when the person presses "Check".
    pub check_updates: bool,
    /// Install a newer version without asking while the window is closed and no session
    /// runs (only with `check_updates`, and only the copy installed on Windows).
    pub install_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            computer_name: String::new(),
            launch_at_startup: false,
            start_minimized: true,
            close_to_tray: true,
            video_quality: VideoQuality::Auto,
            max_fps: DEFAULT_FPS,
            theme: Theme::System,
            language: Language::Uz,
            log_dir: None,
            lan_port: crate::signaling::DEFAULT_PORT,
            server_url: crate::server::DEFAULT_SERVER_URL.to_string(),
            allow_incoming: true,
            allow_control: true,
            mac_cmd_as_ctrl: true,
            send_system_keys: true,
            share_clipboard: true,
            share_files: true,
            check_updates: true,
            install_updates: true,
        }
    }
}

impl Settings {
    /// Normalizes and validates user input. Returns the cleaned settings.
    pub fn validated(mut self) -> AppResult<Self> {
        self.computer_name = self.computer_name.trim().to_string();
        if self.computer_name.chars().count() > MAX_COMPUTER_NAME_LEN {
            return Err(AppError::invalid(
                "nameTooLong",
                format!("Computer name must be at most {MAX_COMPUTER_NAME_LEN} characters"),
            ));
        }
        if self.computer_name.chars().any(char::is_control) {
            return Err(AppError::invalid(
                "nameControl",
                "Computer name must not contain control characters",
            ));
        }
        if !(MIN_FPS..=MAX_FPS).contains(&self.max_fps) {
            return Err(AppError::invalid(
                "fpsRange",
                format!("FPS must be between {MIN_FPS} and {MAX_FPS}"),
            ));
        }
        if self.lan_port < MIN_LAN_PORT {
            return Err(AppError::invalid(
                "portRange",
                format!("Port must be between {MIN_LAN_PORT} and 65535"),
            ));
        }
        self.server_url = crate::server::ServerEndpoint::parse(&self.server_url)?.origin;
        if let Some(dir) = &self.log_dir
            && !dir.is_absolute()
        {
            return Err(AppError::invalid(
                "logDirRelative",
                "Log folder must be an absolute path",
            ));
        }
        Ok(self)
    }

    /// Effective computer name: the custom one or the system host name.
    pub fn effective_computer_name(&self, system_name: &str) -> String {
        if self.computer_name.is_empty() {
            system_name.to_string()
        } else {
            self.computer_name.clone()
        }
    }

    /// Loads settings; a missing or corrupted file yields defaults (the corrupted file is kept aside).
    pub fn load(path: &Path) -> AppResult<Self> {
        match json_store::load::<Settings>(path)? {
            Loaded::Found(s) => Ok(s.validated().unwrap_or_else(|e| {
                tracing::warn!("stored settings are invalid ({e}); using defaults");
                Settings::default()
            })),
            Loaded::Missing => Ok(Settings::default()),
            Loaded::Corrupted { backup, reason } => {
                tracing::warn!(
                    "settings file was corrupted ({reason}); moved to {}",
                    backup.display()
                );
                Ok(Settings::default())
            }
        }
    }

    pub fn save(&self, path: &Path) -> AppResult<()> {
        json_store::save(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert!(Settings::default().validated().is_ok());
    }

    #[test]
    fn rejects_bad_values() {
        let s = Settings {
            max_fps: 120,
            ..Settings::default()
        };
        assert!(s.validated().is_err());
        let s = Settings {
            computer_name: "x".repeat(65),
            ..Settings::default()
        };
        assert!(s.validated().is_err());
        let s = Settings {
            lan_port: 80,
            ..Settings::default()
        };
        assert!(s.validated().is_err());
        let s = Settings {
            log_dir: Some("relative/logs".into()),
            ..Settings::default()
        };
        assert!(s.validated().is_err());
        let s = Settings {
            server_url: "http://go.tezconnect.uz:3477".into(),
            ..Settings::default()
        };
        assert!(s.validated().is_err());
    }

    #[test]
    fn trims_name_and_falls_back_to_system_name() {
        let s = Settings {
            computer_name: "  Office PC ".into(),
            ..Settings::default()
        }
        .validated()
        .unwrap();
        assert_eq!(s.computer_name, "Office PC");
        assert_eq!(
            Settings::default().effective_computer_name("DESKTOP-1"),
            "DESKTOP-1"
        );
    }

    #[test]
    fn languages_round_trip_and_default_to_uzbek() {
        assert_eq!(Settings::default().language, Language::Uz);
        for (lang, text) in [
            (Language::Uz, "\"uz\""),
            (Language::Ru, "\"ru\""),
            (Language::En, "\"en\""),
        ] {
            assert_eq!(serde_json::to_string(&lang).unwrap(), text);
            assert_eq!(serde_json::from_str::<Language>(text).unwrap(), lang);
        }
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = serde_json::from_str(r#"{"maxFps": 60}"#).unwrap();
        assert_eq!(s.max_fps, 60);
        assert!(s.close_to_tray);
        assert!(s.allow_incoming);
        assert!(s.check_updates);
        assert!(s.install_updates);
        assert!(s.send_system_keys);
    }

    #[test]
    fn persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let s = Settings {
            max_fps: 60,
            theme: Theme::Dark,
            ..Settings::default()
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), s);
    }
}
