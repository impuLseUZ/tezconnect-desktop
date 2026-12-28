use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::error::{AppError, AppResult};
use crate::service::ServiceState;
use crate::state::AppState;
use crate::utils::logging::{self, LogTail};
use crate::utils::sync;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub identifier: String,
    pub tauri_version: &'static str,
    pub platform: String,
    pub profile: Option<String>,
    pub data_dir: String,
    /// Log directory used by this run.
    pub active_log_dir: String,
    /// Log directory that will be used after restart (may differ if changed in settings).
    pub configured_log_dir: String,
    pub default_log_dir: String,
    /// Installed from the Microsoft Store: the Store delivers updates.
    pub packaged: bool,
    /// This copy can install updates itself (installed on Windows by our installer).
    pub self_update: bool,
}

#[tauri::command]
pub fn get_app_info(app: AppHandle, state: State<'_, AppState>) -> AppResult<AppInfo> {
    let settings = sync::read(&state.settings)?;
    let pkg = app.package_info();
    Ok(AppInfo {
        name: pkg.name.clone(),
        version: pkg.version.to_string(),
        identifier: app.config().identifier.clone(),
        tauri_version: tauri::VERSION,
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        profile: state.paths.profile.clone(),
        data_dir: state.paths.data_dir.display().to_string(),
        active_log_dir: state.active_log_dir.display().to_string(),
        configured_log_dir: state
            .paths
            .log_dir(settings.log_dir.as_deref())
            .display()
            .to_string(),
        default_log_dir: state.paths.default_log_dir.display().to_string(),
        packaged: crate::app::package::is_packaged(),
        self_update: crate::update::install::replaceable(),
    })
}

/// Opens the active log directory in Explorer.
#[tauri::command]
pub fn open_log_dir(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    std::fs::create_dir_all(&state.active_log_dir)?;
    app.opener()
        .open_path(state.active_log_dir.display().to_string(), None::<&str>)
        .map_err(|e| AppError::Platform(format!("cannot open folder: {e}")))
}

/// Pages the interface may open in the browser. The addresses live here, so the
/// interface can only choose one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppLink {
    Website,
    /// Questions and problem reports, in Telegram.
    Feedback,
}

impl AppLink {
    fn url(self) -> &'static str {
        match self {
            Self::Website => "https://tezconnect.uz/",
            Self::Feedback => "https://t.me/impuLse_c",
        }
    }
}

/// Opens the website or the feedback chat in the browser.
#[tauri::command]
pub fn open_link(app: AppHandle, link: AppLink) -> AppResult<()> {
    app.opener()
        .open_url(link.url(), None::<&str>)
        .map_err(|e| AppError::Platform(format!("cannot open the page: {e}")))
}

/// The log view reads at most this much of the end of the current file…
const LOG_TAIL_BYTES: u64 = 1024 * 1024;
/// …and shows at most this many lines of it.
const LOG_TAIL_LINES: usize = 4000;
/// Longest note the interface may add to the log.
const UI_NOTE_MAX_CHARS: usize = 400;

/// The end of the current log file, for the in-app log view.
#[tauri::command]
pub async fn read_log(state: State<'_, AppState>) -> AppResult<LogTail> {
    let dir = state.active_log_dir.clone();
    tauri::async_runtime::spawn_blocking(move || logging::tail(&dir, LOG_TAIL_BYTES, LOG_TAIL_LINES))
        .await
        .map_err(|e| AppError::Internal(format!("reading the log failed: {e}")))?
}

/// A diagnostic note from the interface (e.g. how long answering an offer took), so
/// both halves of the viewer appear in one log. Async: it must not wait for the main
/// thread, whose stalls it may be reporting.
#[tauri::command]
pub async fn log_ui_event(message: String) -> AppResult<()> {
    let note: String = message
        .chars()
        .take(UI_NOTE_MAX_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    tracing::info!(target: "nexdesk_lib::ui", "{note}");
    Ok(())
}

/// Shows a native folder picker. Returns `None` if the user cancelled.
#[tauri::command]
pub async fn pick_log_dir(app: AppHandle) -> AppResult<Option<String>> {
    let language = app
        .try_state::<crate::state::AppState>()
        .and_then(|s| {
            crate::utils::sync::read(&s.settings)
                .ok()
                .map(|s| s.language)
        })
        .unwrap_or_default();
    let title = crate::app::texts::texts(language).pick_log_dir;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_title(title).blocking_pick_folder()
    })
    .await
    .map_err(|e| AppError::Internal(format!("folder picker failed: {e}")))?;

    match picked {
        None => Ok(None),
        Some(path) => {
            let path = path
                .into_path()
                .map_err(|e| AppError::Platform(format!("invalid folder: {e}")))?;
            Ok(Some(path.display().to_string()))
        }
    }
}

/// The Windows service for administrator windows, UAC prompts and the lock screen.
#[tauri::command]
pub async fn get_service_state() -> AppResult<ServiceState> {
    #[cfg(windows)]
    {
        blocking(|| Ok(crate::service::manage::state())).await
    }
    #[cfg(not(windows))]
    {
        Ok(ServiceState::Unavailable)
    }
}

/// Turns that service on or off; Windows asks the person here for administrator rights.
#[tauri::command]
pub async fn set_service(on: bool) -> AppResult<ServiceState> {
    #[cfg(windows)]
    {
        blocking(move || {
            crate::service::manage::set(on)?;
            let state = crate::service::manage::state();
            tracing::info!(on, ?state, "the Windows service was changed");
            Ok(state)
        })
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        Ok(ServiceState::Unavailable)
    }
}

#[cfg(windows)]
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> AppResult<T> + Send + 'static) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| AppError::Internal(format!("the service task failed: {e}")))?
}

/// macOS privacy permissions hosting needs; `null` on platforms without them.
#[tauri::command]
pub fn get_host_permissions() -> Option<crate::app::permissions::HostPermissions> {
    crate::app::permissions::current()
}

/// Whether a Wayland desktop shares its screen without asking; `null` on other systems.
#[tauri::command]
pub fn get_screen_consent() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::on_wayland().then(crate::linux::portal::is_remembered)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// How the person answered the desktop's "share your screen" window.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum ScreenConsent {
    /// The desktop will not ask again.
    Remembered,
    /// Agreed, but this desktop asks every time.
    Once,
    Declined,
}

/// Shows the desktop's "share your screen" window ahead of the first connection.
#[tauri::command]
pub async fn ask_screen_consent() -> AppResult<ScreenConsent> {
    #[cfg(target_os = "linux")]
    if crate::linux::on_wayland() {
        use crate::linux::portal::{Desktop, Refusal, current, is_remembered};
        // Being shared right now: it was agreed to.
        if current().is_none() {
            // GNOME gives no answer when its window is confirmed without a screen.
            let too_long = tokio::time::sleep(std::time::Duration::from_secs(180));
            match Desktop::open(too_long).await {
                Ok(desktop) => desktop.close().await,
                Err(Refusal::Declined) => return Ok(ScreenConsent::Declined),
                Err(Refusal::Failed(e)) => return Err(e),
            }
        }
        return Ok(if is_remembered() { ScreenConsent::Remembered } else { ScreenConsent::Once });
    }
    Err(AppError::Platform("this system does not ask for it".into()))
}

/// Asks macOS for a hosting permission, opening its page in System Settings when
/// macOS no longer prompts on its own.
#[tauri::command]
pub fn request_host_permission(
    app: AppHandle,
    permission: crate::app::permissions::Permission,
) -> AppResult<()> {
    #[cfg(target_os = "macos")]
    if let Some(url) = crate::app::permissions::request(permission) {
        app.opener()
            .open_url(url, None::<&str>)
            .map_err(|e| AppError::Platform(format!("cannot open System Settings: {e}")))?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, permission);
    Ok(())
}
