use std::sync::{Mutex, RwLock};

use tauri::{App, Manager};

use crate::app::{AUTOSTART_ARG, tray, window};
use crate::device::DeviceIdentity;
use crate::device::info::SystemInfo;
use crate::error::AppResult;
use crate::network;
use crate::network::status::NetworkStatus;
use crate::server::credentials::CredentialStore;
use crate::server::{self, ServerEndpoint, ServerService};
use crate::session::{self, SessionManager};
use crate::state::AppState;
use crate::storage::history::HistoryStore;
use crate::storage::paths::AppPaths;
use crate::storage::settings::Settings;
use crate::update::UpdateService;
use crate::utils::logging;

/// Runs once inside Tauri's `setup` hook.
pub fn setup(app: &mut App) -> AppResult<()> {
    let handle = app.handle().clone();
    let paths = AppPaths::resolve(&handle)?;
    std::fs::create_dir_all(&paths.data_dir)?;
    #[cfg(target_os = "linux")]
    crate::linux::portal::remember_in(paths.screen_share_token_file());

    let settings = Settings::load(&paths.settings_file())?;
    let wanted_log_dir = paths.log_dir(settings.log_dir.as_deref());
    let log_guard = match logging::init(&wanted_log_dir) {
        Ok(guard) => guard,
        Err(e) => {
            // The custom folder is unusable (removed drive, no permission): fall back to
            // the default app log folder, which lives inside the app data area.
            eprintln!("cannot use log folder {}: {e}", wanted_log_dir.display());
            logging::init(&paths.default_log_dir)?
        }
    };
    tracing::info!(
        version = %app.package_info().version,
        profile = ?paths.profile,
        data_dir = %paths.data_dir.display(),
        "Tez Connect starting"
    );

    let mut identity = DeviceIdentity::load_or_create(&paths.device_file())?;
    // A device already registered on the server shows its server ID from the first frame.
    if let Ok(endpoint) = ServerEndpoint::parse(&settings.server_url) {
        match CredentialStore::new(paths.server_credentials_file()).load(&endpoint.origin) {
            Ok(Some(credentials)) => {
                if let Err(e) =
                    identity.adopt_server_id(&paths.device_file(), credentials.remote_id)
                {
                    tracing::warn!("cannot save the Remote ID: {e}");
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("cannot read the server login: {e}"),
        }
    }
    let server_address = ServerEndpoint::parse(&settings.server_url)
        .map(|e| e.display)
        .unwrap_or_else(|_| settings.server_url.clone());
    let history = HistoryStore::load(&paths.history_file())?;
    let at_sign_in = std::env::args().any(|a| a == AUTOSTART_ARG) || crate::app::package::launched_at_startup();
    let start_hidden = settings.start_minimized && at_sign_in;

    let access = crate::security::access::PasswordAccess::load(paths.access_password_file());
    let state = AppState {
        paths,
        identity: RwLock::new(identity),
        system: SystemInfo::collect(),
        settings: RwLock::new(settings),
        history: Mutex::new(history),
        network: RwLock::new(NetworkStatus::detect()),
        active_log_dir: log_guard.dir.clone(),
        preview: Mutex::new(None),
    };
    tracing::info!(remote_id = %state.remote_id().formatted(), "device identity loaded");

    app.manage(log_guard);
    app.manage(state);
    app.manage(access);
    app.manage(SessionManager::new(handle.clone()));
    app.manage(ServerService::new(handle.clone(), server_address));
    app.manage(UpdateService::new());
    app.manage(crate::clipboard::ViewerClipboard::default());
    app.manage(crate::input::grab::KeyGrab::default());
    app.manage(crate::files::ViewerFiles::default());
    app.manage(crate::viewer::NativeViewer::default());

    tray::create(&handle)?;
    network::status::spawn_monitor(handle.clone());
    session::listener::spawn(handle.clone());
    server::spawn(handle.clone());
    crate::update::spawn(handle.clone());

    if start_hidden {
        tracing::info!("started by Windows autostart; staying in tray");
    } else {
        window::show_main(&handle);
    }
    Ok(())
}
