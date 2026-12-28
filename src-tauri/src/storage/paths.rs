use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, Runtime};

use crate::error::{AppError, AppResult};

/// Environment variable that selects an isolated data profile. Used to run two
/// instances on one machine during development (see docs/DEVELOPMENT.md).
pub const PROFILE_ENV: &str = "NEXDESK_PROFILE";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub default_log_dir: PathBuf,
    pub profile: Option<String>,
}

impl AppPaths {
    pub fn resolve<R: Runtime>(app: &AppHandle<R>) -> AppResult<Self> {
        let profile = read_profile()?;
        let base_data = app.path().app_data_dir()?;
        let base_logs = app.path().app_log_dir()?;
        Ok(Self::from_bases(base_data, base_logs, profile))
    }

    pub fn from_bases(base_data: PathBuf, base_logs: PathBuf, profile: Option<String>) -> Self {
        match &profile {
            Some(p) => Self {
                data_dir: base_data.join("profiles").join(p),
                default_log_dir: base_logs.join("profiles").join(p),
                profile,
            },
            None => Self {
                data_dir: base_data,
                default_log_dir: base_logs,
                profile,
            },
        }
    }

    pub fn device_file(&self) -> PathBuf {
        self.data_dir.join("device.json")
    }
    pub fn settings_file(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }
    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("history.json")
    }
    /// What is kept of the access password (encrypted like the login).
    pub fn access_password_file(&self) -> PathBuf {
        self.data_dir.join("access-password.dat")
    }
    /// DPAPI-encrypted login on the server (refresh token).
    pub fn server_credentials_file(&self) -> PathBuf {
        self.data_dir.join("server-credentials.dat")
    }

    /// The Wayland desktop's permission to share its screen again without asking.
    #[cfg(target_os = "linux")]
    pub fn screen_share_token_file(&self) -> PathBuf {
        self.data_dir.join("screen-share.token")
    }

    /// Log directory honoring a user override from settings.
    pub fn log_dir(&self, custom: Option<&Path>) -> PathBuf {
        custom
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.default_log_dir.clone())
    }
}

/// Reads and validates the profile name. An invalid name is an error rather than being
/// silently sanitized, so data never lands in an unexpected directory.
pub(crate) fn read_profile() -> AppResult<Option<String>> {
    match std::env::var(PROFILE_ENV) {
        Ok(v) if v.is_empty() => Ok(None),
        Ok(v) => validate_profile(&v).map(Some),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(AppError::validation(format!(
            "{PROFILE_ENV} must be valid Unicode"
        ))),
    }
}

pub fn validate_profile(name: &str) -> AppResult<String> {
    let ok = (1..=32).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(name.to_string())
    } else {
        Err(AppError::validation(format!(
            "{PROFILE_ENV} must be 1-32 characters of a-z, 0-9 or '-', got {name:?}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_validation() {
        assert!(validate_profile("b").is_ok());
        assert!(validate_profile("peer-2").is_ok());
        assert!(validate_profile("").is_err());
        assert!(validate_profile("../x").is_err());
        assert!(validate_profile("A").is_err());
    }

    #[test]
    fn profile_nests_paths() {
        let p = AppPaths::from_bases("D:/data".into(), "D:/logs".into(), Some("b".into()));
        assert!(p.settings_file().ends_with("profiles/b/settings.json"));
        assert!(p.default_log_dir.ends_with("profiles/b"));
    }
}
