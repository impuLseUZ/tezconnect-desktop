use tauri::{AppHandle, Manager, State};
use tauri_plugin_autostart::ManagerExt;

use crate::error::{AppError, AppResult};
use crate::server::ServerService;
use crate::session::SessionManager;
use crate::state::AppState;
use crate::storage::settings::Settings;
use crate::utils::sync;

/// Returns settings; `launchAtStartup` reflects the real Windows autostart registration.
#[tauri::command]
pub fn get_settings(app: AppHandle, state: State<'_, AppState>) -> AppResult<Settings> {
    let mut settings = sync::read(&state.settings)?.clone();
    match autostart_enabled(&app) {
        Ok(enabled) => settings.launch_at_startup = enabled,
        Err(e) => tracing::warn!("cannot read autostart state: {e}"),
    }
    Ok(settings)
}

/// Start at sign-in: the package's startup task when installed from the Store, the
/// Run-key entry otherwise.
fn autostart_enabled(app: &AppHandle) -> AppResult<bool> {
    #[cfg(windows)]
    if crate::app::package::is_packaged() {
        return crate::app::package::startup::is_enabled();
    }
    app.autolaunch()
        .is_enabled()
        .map_err(|e| AppError::Platform(format!("cannot read autostart state: {e}")))
}

fn set_autostart(app: &AppHandle, enabled: bool) -> AppResult<()> {
    #[cfg(windows)]
    if crate::app::package::is_packaged() {
        return crate::app::package::startup::set(enabled);
    }
    let autolaunch = app.autolaunch();
    let result = if enabled { autolaunch.enable() } else { autolaunch.disable() };
    result.map_err(|e| AppError::Platform(format!("cannot change Windows startup registration: {e}")))
}

#[tauri::command]
pub fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> AppResult<Settings> {
    let new = settings.validated()?;
    let old = sync::read(&state.settings)?.clone();

    if new.launch_at_startup != old.launch_at_startup {
        set_autostart(&app, new.launch_at_startup)?;
    }

    new.save(&state.paths.settings_file())?;
    *sync::write(&state.settings)? = new.clone();
    tracing::info!("settings updated");
    if new.language != old.language {
        crate::app::tray::set_language(&app, new.language);
    }
    if new.server_url != old.server_url || new.computer_name != old.computer_name {
        // A new address means another server; a new name is sent at registration.
        if let Some(server) = app.try_state::<ServerService>() {
            server.reconnect();
        }
    }
    if new.check_updates
        && !old.check_updates
        && let Some(updates) = app.try_state::<crate::update::UpdateService>()
    {
        updates.check_now();
    }
    if new.allow_incoming != old.allow_incoming
        && let Some(server) = app.try_state::<ServerService>()
    {
        server.sync_settings();
    }
    if new.computer_name != old.computer_name {
        // Other devices see the new name in discovery and connection requests.
        if let Some(sessions) = app.try_state::<SessionManager>() {
            sessions.refresh_advertisement();
        }
    }
    Ok(new)
}
