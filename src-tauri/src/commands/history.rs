use tauri::State;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::storage::history::HistoryEntry;
use crate::utils::sync;

#[tauri::command]
pub fn list_history(state: State<'_, AppState>) -> AppResult<Vec<HistoryEntry>> {
    Ok(sync::lock(&state.history)?.list())
}

#[tauri::command]
pub fn delete_history_entry(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::validation("Invalid history entry id"))?;
    sync::lock(&state.history)?.remove(id)
}

#[tauri::command]
pub fn clear_history(state: State<'_, AppState>) -> AppResult<()> {
    sync::lock(&state.history)?.clear()
}
