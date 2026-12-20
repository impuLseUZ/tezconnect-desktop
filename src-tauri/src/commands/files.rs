//! File transfer commands. The host's side runs inside its session; the viewer's data
//! channel lives in the WebView, which hands received bytes over here to be saved.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

use super::clipboard::viewing;
use crate::error::{AppError, AppResult};
use crate::files::protocol::{MAX_FILE_SIZE, MAX_NAME_CHARS};
use crate::files::{MAX_CHUNK_BYTES, Receiving, ViewerFiles};
use crate::session::{SessionCommand, SessionManager};
use crate::state::AppState;
use crate::utils::sync;

/// Header of `receive_file_write` naming the file the bytes belong to.
const FILE_HEADER: &str = "x-file";
/// Bytes the WebView may hand over in one call (it gathers chunks).
const MAX_WRITE_BYTES: usize = 4 * 1024 * 1024;

fn not_receiving() -> AppError {
    AppError::invalid("fileTransferOff", "Files are not taken now")
}

/// Host: shows a file picker and sends the picked files to the viewer. Returns how
/// many were picked (0 when the person cancelled).
#[tauri::command]
pub async fn pick_files_to_send(app: AppHandle, session_id: Uuid) -> AppResult<usize> {
    let language = sync::read(&app.state::<AppState>().settings)?.language;
    let title = crate::app::texts::texts(language).pick_files_to_send;
    let dialog = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        dialog
            .dialog()
            .file()
            .set_title(title)
            .blocking_pick_files()
    })
    .await
    .map_err(|e| AppError::Internal(format!("file picker failed: {e}")))?;
    let paths: Vec<PathBuf> = picked
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .collect();
    if paths.is_empty() {
        return Ok(0);
    }
    let count = paths.len();
    tracing::info!(%session_id, count, "files picked to send to the viewer");
    app.state::<SessionManager>()
        .command(session_id, SessionCommand::SendFiles(paths))?;
    Ok(count)
}

/// Host: stops sending or receiving one file.
#[tauri::command]
pub fn cancel_file_transfer(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    key: String,
) -> AppResult<()> {
    if key.len() > 32 {
        return Err(AppError::invalid("fileTransferOff", "Unknown transfer"));
    }
    sessions.command(session_id, SessionCommand::CancelFile(key))
}

/// Viewer: a file from the host starts. Refused unless this computer is viewing and
/// its setting is on. Returns the id for the calls that follow.
#[tauri::command]
pub async fn receive_file_start(
    app: AppHandle,
    files: State<'_, ViewerFiles>,
    name: String,
    size: u64,
) -> AppResult<u32> {
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_NAME_CHARS || size > MAX_FILE_SIZE {
        return Err(AppError::invalid(
            "fileTransferOff",
            "Odd file name or size",
        ));
    }
    if !viewing(&app)? || !sync::read(&app.state::<AppState>().settings)?.share_files {
        return Err(not_receiving());
    }
    let dir = crate::files::received_dir(&app)?;
    let receiving =
        tauri::async_runtime::spawn_blocking(move || Receiving::create(&dir, &name, size))
            .await
            .map_err(|e| AppError::Internal(format!("saving failed: {e}")))??;
    tracing::info!(size, "files: receiving a file from the host");
    Ok(files.insert(receiving))
}

fn open(files: &ViewerFiles, id: u32) -> AppResult<Arc<Mutex<Receiving>>> {
    files.get(id).ok_or_else(not_receiving)
}

/// Viewer: bytes of a file being received (raw body, the id in the `x-file` header).
#[tauri::command]
pub async fn receive_file_write(
    request: Request<'_>,
    files: State<'_, ViewerFiles>,
) -> AppResult<()> {
    let id = request
        .headers()
        .get(FILE_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u32>().ok())
        .ok_or_else(not_receiving)?;
    let InvokeBody::Raw(data) = request.body() else {
        return Err(AppError::invalid("fileTransferOff", "File bytes expected"));
    };
    if data.len() > MAX_WRITE_BYTES.max(MAX_CHUNK_BYTES) {
        return Err(AppError::invalid(
            "fileTransferOff",
            "Too many bytes at once",
        ));
    }
    let data = data.clone();
    let receiving = open(&files, id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        receiving
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write(&data)
    })
    .await
    .map_err(|e| AppError::Internal(format!("saving failed: {e}")))?;
    if result.is_err() {
        // A broken file is not kept.
        files.remove(id);
    }
    Ok(result?)
}

/// Viewer: all bytes arrived. Returns where the file was saved.
#[tauri::command]
pub async fn receive_file_finish(files: State<'_, ViewerFiles>, id: u32) -> AppResult<String> {
    let receiving = files.remove(id).ok_or_else(not_receiving)?;
    let path = tauri::async_runtime::spawn_blocking(move || {
        let receiving = Arc::try_unwrap(receiving)
            .map_err(|_| std::io::Error::other("the file is still being written"))?
            .into_inner()
            .unwrap_or_else(|e| e.into_inner());
        receiving.finish()
    })
    .await
    .map_err(|e| AppError::Internal(format!("saving failed: {e}")))??;
    tracing::info!("files: a file from the host saved");
    Ok(path.display().to_string())
}

/// Viewer: the file was stopped; what arrived of it is deleted.
#[tauri::command]
pub async fn receive_file_abort(files: State<'_, ViewerFiles>, id: u32) -> AppResult<()> {
    if let Some(receiving) = files.remove(id) {
        tauri::async_runtime::spawn_blocking(move || drop(receiving))
            .await
            .map_err(|e| AppError::Internal(format!("deleting failed: {e}")))?;
        tracing::info!("files: a file from the host stopped");
    }
    Ok(())
}

/// Shows a received file in Explorer or Finder; only files in the received folder.
#[tauri::command]
pub fn reveal_received_file(app: AppHandle, path: String) -> AppResult<()> {
    let path = PathBuf::from(path);
    if !crate::files::is_received(&app, &path) {
        return Err(AppError::invalid("fileMissing", "Not a received file"));
    }
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| AppError::Platform(format!("cannot show the file: {e}")))
}
