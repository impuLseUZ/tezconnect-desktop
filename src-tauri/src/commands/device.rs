use serde::Serialize;
use tauri::State;

use crate::device::info::SystemInfo;
use crate::device::{IdSource, RemoteId};
use crate::error::AppResult;
use crate::network::status::NetworkStatus;
use crate::session::{LanService, SessionManager};
use crate::state::AppState;
use crate::utils::sync;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceOverview {
    pub remote_id: RemoteId,
    pub remote_id_formatted: String,
    /// `server` once the Tez Connect server assigned the ID.
    pub remote_id_source: IdSource,
    pub computer_name: String,
    pub system: SystemInfo,
    pub network: NetworkStatus,
    /// Listener and discovery state for incoming connections.
    pub lan: LanService,
    /// Whether this computer can share its screen (Windows); otherwise it can only
    /// connect to others.
    pub can_host: bool,
}

#[tauri::command]
pub fn get_device_overview(
    state: State<'_, AppState>,
    sessions: State<'_, SessionManager>,
) -> AppResult<DeviceOverview> {
    let settings = sync::read(&state.settings)?;
    let identity = sync::read(&state.identity)?.clone();
    Ok(DeviceOverview {
        remote_id: identity.remote_id,
        remote_id_formatted: identity.remote_id.formatted(),
        remote_id_source: identity.source,
        computer_name: settings.effective_computer_name(&state.system.host_name),
        system: state.system.clone(),
        network: sync::read(&state.network)?.clone(),
        lan: sessions.lan(),
        can_host: crate::app::can_host(),
    })
}

/// Validates and normalizes a Remote ID typed by the user.
#[tauri::command]
pub fn validate_remote_id(input: String) -> AppResult<String> {
    Ok(RemoteId::parse(&input)?.to_string())
}
