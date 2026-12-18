use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

use crate::device::info::SystemInfo;
use crate::device::{DeviceIdentity, RemoteId};
use crate::media::PipelineHandle;
use crate::network::status::NetworkStatus;
use crate::storage::history::HistoryStore;
use crate::storage::paths::AppPaths;
use crate::storage::settings::Settings;

/// Shared application state managed by Tauri. Locks are held only for short,
/// non-async critical sections.
pub struct AppState {
    pub paths: AppPaths,
    /// Changes once, when the server assigns this device its permanent Remote ID.
    pub identity: RwLock<DeviceIdentity>,
    pub system: SystemInfo,
    pub settings: RwLock<Settings>,
    pub history: Mutex<HistoryStore>,
    pub network: RwLock<NetworkStatus>,
    /// Log directory in use for this run (a changed setting applies after restart).
    pub active_log_dir: PathBuf,
    /// Running local screen preview, if any.
    pub preview: Mutex<Option<PipelineHandle>>,
}

impl AppState {
    /// This device's current Remote ID.
    pub fn remote_id(&self) -> RemoteId {
        match self.identity.read() {
            Ok(identity) => identity.remote_id,
            Err(poisoned) => poisoned.into_inner().remote_id,
        }
    }
}
