use tauri::State;

use crate::error::{AppError, AppResult};
use crate::server::{ServerService, ServerStatus};

#[tauri::command]
pub fn get_server_status(server: State<'_, ServerService>) -> ServerStatus {
    server.status()
}

/// Connects to the server again now (also after a stop such as "started elsewhere").
#[tauri::command]
pub fn reconnect_server(server: State<'_, ServerService>) {
    server.reconnect();
}

/// Registers this computer again under a new Remote ID (another computer on the LAN
/// uses the same one). Needs the server.
#[tauri::command]
pub async fn request_new_remote_id(server: State<'_, ServerService>) -> AppResult<()> {
    if server.register_anew().await {
        Ok(())
    } else {
        Err(AppError::invalid(
            "newIdNeedsServer",
            "A new ID is issued by the Tez Connect server; connect to it first.",
        ))
    }
}
