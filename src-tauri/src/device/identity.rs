use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::device::RemoteId;
use crate::error::AppResult;
use crate::storage::json_store::{self, Loaded};
use crate::utils::time::now_ms;

const IDENTITY_VERSION: u32 = 1;

/// Where the Remote ID came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum IdSource {
    /// Generated on this computer (LAN only, before the server assigned one).
    #[default]
    Local,
    /// Assigned by the Tez Connect server at registration; permanent.
    Server,
}

/// Persistent identity of this installation. Created on first launch with a local ID;
/// replaced once by the ID the server assigns at registration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceIdentity {
    pub version: u32,
    pub remote_id: RemoteId,
    pub created_at_ms: i64,
    #[serde(default)]
    pub source: IdSource,
}

impl DeviceIdentity {
    pub fn new_random() -> Self {
        Self {
            version: IDENTITY_VERSION,
            remote_id: RemoteId::generate(),
            created_at_ms: now_ms(),
            source: IdSource::Local,
        }
    }

    /// Switches to the ID assigned by the server and persists it. Returns `true` if
    /// anything changed (also when only saving failed; the error is returned then).
    pub fn adopt_server_id(&mut self, path: &Path, remote_id: RemoteId) -> AppResult<bool> {
        if self.remote_id == remote_id && self.source == IdSource::Server {
            return Ok(false);
        }
        tracing::info!(
            old = %self.remote_id.formatted(),
            new = %remote_id.formatted(),
            "now using the Remote ID assigned by the server"
        );
        // Applied in memory even if saving fails: the server knows this device by the
        // new ID, so showing the old one would be wrong. Saving is retried next time.
        self.remote_id = remote_id;
        self.source = IdSource::Server;
        json_store::save(path, self)?;
        Ok(true)
    }

    /// Loads the stored identity or creates and persists a new one.
    pub fn load_or_create(path: &Path) -> AppResult<Self> {
        match json_store::load::<DeviceIdentity>(path)? {
            Loaded::Found(identity) => Ok(identity),
            Loaded::Missing => {
                let identity = Self::new_random();
                json_store::save(path, &identity)?;
                tracing::info!("generated new Remote ID {}", identity.remote_id.formatted());
                Ok(identity)
            }
            Loaded::Corrupted { backup, reason } => {
                let identity = Self::new_random();
                json_store::save(path, &identity)?;
                tracing::error!(
                    "device identity was corrupted ({reason}); old file kept at {}; new Remote ID {}",
                    backup.display(),
                    identity.remote_id.formatted()
                );
                Ok(identity)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_is_stable_across_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.json");
        let first = DeviceIdentity::load_or_create(&path).unwrap();
        let second = DeviceIdentity::load_or_create(&path).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn server_id_replaces_local_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.json");
        let mut identity = DeviceIdentity::load_or_create(&path).unwrap();
        assert_eq!(identity.source, IdSource::Local);
        let server_id = RemoteId::from_u32(839_245_761).unwrap();
        assert!(identity.adopt_server_id(&path, server_id).unwrap());
        assert!(!identity.adopt_server_id(&path, server_id).unwrap());
        let reloaded = DeviceIdentity::load_or_create(&path).unwrap();
        assert_eq!(reloaded.remote_id, server_id);
        assert_eq!(reloaded.source, IdSource::Server);
    }

    #[test]
    fn old_files_without_source_are_local() {
        let parsed: DeviceIdentity =
            serde_json::from_str(r#"{"version":1,"remoteId":"123456789","createdAtMs":1}"#)
                .unwrap();
        assert_eq!(parsed.source, IdSource::Local);
    }
}
