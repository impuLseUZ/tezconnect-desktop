//! Files sent between the two computers of a session, both ways, while control is
//! allowed. They travel on their own `files` data channel next to `input`, so a big
//! file never delays the mouse; received files go to Downloads\Tez Connect.
//!
//! The host runs its side in the session task (`session::files`); the viewer's data
//! channel lives in the WebView, which sends files itself and hands received bytes to
//! [`ViewerFiles`] through commands.

mod mark;
pub mod protocol;
pub mod read;
mod receive;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::error::{AppError, AppResult};
pub use receive::Receiving;

/// Label of the data channel for files.
pub const FILES_CHANNEL: &str = "files";
/// Hello feature: this side sends and takes files.
pub const FILES_FEATURE: &str = "files";
/// Bytes of a file per binary message.
pub const CHUNK_BYTES: usize = 16 * 1024;
/// Longest binary message accepted.
pub const MAX_CHUNK_BYTES: usize = 64 * 1024;
/// Folder inside Downloads for received files.
const RECEIVED_FOLDER: &str = "Tez Connect";
/// Host → interface: the list of this session's files, as [`TransfersUpdate`].
pub const TRANSFERS_EVENT: &str = "files://transfers";

/// Where received files go: Downloads\Tez Connect.
pub fn received_dir(app: &AppHandle) -> AppResult<PathBuf> {
    let downloads = app
        .path()
        .download_dir()
        // Linux desktops need not name one.
        .or_else(|e| if cfg!(target_os = "linux") { Ok(app.path().home_dir()?.join("Downloads")) } else { Err(e) })
        .map_err(|e| AppError::Platform(format!("no Downloads folder: {e}")))?;
    Ok(downloads.join(RECEIVED_FOLDER))
}

/// Whether `path` is a file directly inside the folder of received files.
pub fn is_received(app: &AppHandle, path: &Path) -> bool {
    let (Ok(dir), Ok(file)) = (
        received_dir(app).and_then(|d| Ok(d.canonicalize()?)),
        path.canonicalize(),
    ) else {
        return false;
    };
    file.parent() == Some(dir.as_path()) && file.is_file()
}

/// Where a transfer stands, for the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferState {
    /// Waiting for the files before it.
    Queued,
    Active,
    /// Saved on the receiving side.
    Done,
    /// Stopped on this side.
    Cancelled,
    /// Stopped by the other side.
    Stopped,
    /// The other side does not take files now (control or the setting is off).
    Refused,
    /// Could not be read or saved.
    Failed,
}

/// One file sent or received in this session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    /// Unique in the session: `in-<id>` or `out-<id>`.
    pub key: String,
    pub incoming: bool,
    pub name: String,
    pub size: u64,
    /// Bytes sent or received so far.
    pub done: u64,
    pub state: TransferState,
    /// Received and saved: where it is.
    pub path: Option<String>,
}

/// The host's files of one session, sent to its interface.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransfersUpdate {
    pub session_id: uuid::Uuid,
    pub transfers: Vec<Transfer>,
}

/// The viewer's files being received, written as the WebView hands the bytes over.
#[derive(Default)]
pub struct ViewerFiles {
    next: Mutex<u32>,
    open: Mutex<HashMap<u32, Arc<Mutex<Receiving>>>>,
}

impl ViewerFiles {
    pub fn insert(&self, receiving: Receiving) -> u32 {
        let id = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            *next = next.wrapping_add(1);
            *next
        };
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Arc::new(Mutex::new(receiving)));
        id
    }

    pub fn get(&self, id: u32) -> Option<Arc<Mutex<Receiving>>> {
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
    }

    pub fn remove(&self, id: u32) -> Option<Arc<Mutex<Receiving>>> {
        self.open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
    }

    /// The session ended: unfinished files are deleted.
    pub fn clear(&self) {
        let open = std::mem::take(&mut *self.open.lock().unwrap_or_else(|e| e.into_inner()));
        if !open.is_empty() {
            tracing::info!(
                count = open.len(),
                "files: unfinished received files deleted"
            );
        }
    }
}
