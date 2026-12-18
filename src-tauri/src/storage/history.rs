use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::device::RemoteId;
use crate::error::{AppError, AppResult};
use crate::storage::json_store::{self, Loaded};

/// Oldest entries are dropped beyond this limit.
pub const MAX_ENTRIES: usize = 500;
const FILE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionDirection {
    /// This device controlled a remote device.
    Outgoing,
    /// A remote device viewed/controlled this device.
    Incoming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionOutcome {
    Completed,
    Rejected,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: Uuid,
    pub remote_id: RemoteId,
    pub remote_name: Option<String>,
    pub direction: SessionDirection,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub outcome: SessionOutcome,
    pub error: Option<String>,
}

impl HistoryEntry {
    pub fn duration_ms(&self) -> i64 {
        (self.ended_at_ms - self.started_at_ms).max(0)
    }
}

#[derive(Serialize, Deserialize)]
struct HistoryFile {
    version: u32,
    entries: Vec<HistoryEntry>,
}

/// Connection history kept in memory and mirrored to disk on every change.
pub struct HistoryStore {
    path: PathBuf,
    /// Oldest first.
    entries: Vec<HistoryEntry>,
}

impl HistoryStore {
    pub fn load(path: &Path) -> AppResult<Self> {
        let entries = match json_store::load::<HistoryFile>(path)? {
            Loaded::Found(f) => f.entries,
            Loaded::Missing => Vec::new(),
            Loaded::Corrupted { backup, reason } => {
                tracing::warn!(
                    "history file was corrupted ({reason}); moved to {}",
                    backup.display()
                );
                Vec::new()
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    /// Entries, newest first.
    pub fn list(&self) -> Vec<HistoryEntry> {
        self.entries.iter().rev().cloned().collect()
    }

    pub fn record(&mut self, entry: HistoryEntry) -> AppResult<()> {
        self.entries.push(entry);
        if self.entries.len() > MAX_ENTRIES {
            let excess = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(..excess);
        }
        self.persist()
    }

    pub fn remove(&mut self, id: Uuid) -> AppResult<()> {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        if self.entries.len() == before {
            return Err(AppError::validation("History entry not found"));
        }
        self.persist()
    }

    pub fn clear(&mut self) -> AppResult<()> {
        self.entries.clear();
        self.persist()
    }

    fn persist(&self) -> AppResult<()> {
        json_store::save(
            &self.path,
            &HistoryFile {
                version: FILE_VERSION,
                entries: self.entries.clone(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(n: i64) -> HistoryEntry {
        HistoryEntry {
            id: Uuid::new_v4(),
            remote_id: RemoteId::parse("123456789").unwrap(),
            remote_name: Some("PC".into()),
            direction: SessionDirection::Outgoing,
            started_at_ms: n,
            ended_at_ms: n + 1000,
            outcome: SessionOutcome::Completed,
            error: None,
        }
    }

    #[test]
    fn records_newest_first_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let mut store = HistoryStore::load(&path).unwrap();
        store.record(entry(1)).unwrap();
        store.record(entry(2)).unwrap();
        let reloaded = HistoryStore::load(&path).unwrap();
        let list = reloaded.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].started_at_ms, 2);
        assert_eq!(list[0].duration_ms(), 1000);
    }

    #[test]
    fn caps_size() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = HistoryStore::load(&dir.path().join("h.json")).unwrap();
        for i in 0..(MAX_ENTRIES as i64 + 5) {
            store.entries.push(entry(i));
        }
        store.record(entry(10_000)).unwrap();
        assert_eq!(store.entries.len(), MAX_ENTRIES);
        assert_eq!(store.entries[0].started_at_ms, 6);
    }

    #[test]
    fn remove_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = HistoryStore::load(&dir.path().join("h.json")).unwrap();
        let e = entry(1);
        let id = e.id;
        store.record(e).unwrap();
        assert!(store.remove(Uuid::new_v4()).is_err());
        store.remove(id).unwrap();
        store.record(entry(2)).unwrap();
        store.clear().unwrap();
        assert!(store.list().is_empty());
    }
}
