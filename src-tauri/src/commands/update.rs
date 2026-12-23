//! Update notice: what the website says about newer versions.

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::error::{AppError, AppResult};
use crate::update::{InstallRefused, UpdateService, UpdateStatus};

/// The last update check (nothing known until the website's manifest was read).
#[tauri::command]
pub fn get_update_status(updates: State<'_, UpdateService>) -> UpdateStatus {
    updates.status()
}

/// Checks the website now; the result arrives as an `update://status` event.
#[tauri::command]
pub fn check_for_updates(updates: State<'_, UpdateService>) {
    updates.check_now();
}

/// Downloads and installs the newer version; progress arrives as `update://status`
/// events. The program closes and the new version starts.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> AppResult<()> {
    crate::update::install(&app, false).await.map_err(|refused| match refused {
        InstallRefused::Session => {
            AppError::invalid("updateSession", "Finish the session first: the update restarts Tez Connect")
        }
        InstallRefused::Unavailable => {
            AppError::invalid("noUpdate", "There is no update this copy can install itself")
        }
    })
}

/// Opens the download link from the manifest in the browser. Only that link (already
/// checked to lead to tezconnect.uz over HTTPS) can be opened this way.
#[tauri::command]
pub fn open_update_download(app: AppHandle, updates: State<'_, UpdateService>) -> AppResult<()> {
    let Some(url) = updates.status().url else {
        return Err(AppError::invalid("noUpdate", "No download link is known yet"));
    };
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| AppError::Platform(format!("cannot open the download page: {e}")))
}
