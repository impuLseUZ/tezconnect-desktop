use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{AppError, AppResult};
use crate::utils::time::now_ms;

/// Result of loading a JSON document.
pub enum Loaded<T> {
    /// File existed and parsed successfully.
    Found(T),
    /// File does not exist yet.
    Missing,
    /// File existed but was unreadable; it was renamed to `backup` so it is not lost.
    Corrupted { backup: PathBuf, reason: String },
}

/// Reads and parses `path`. A malformed file is moved aside instead of being overwritten.
pub fn load<T: DeserializeOwned>(path: &Path) -> AppResult<Loaded<T>> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Loaded::Missing),
        Err(e) => return Err(e.into()),
    };
    match serde_json::from_slice::<T>(&bytes) {
        Ok(v) => Ok(Loaded::Found(v)),
        Err(err) => {
            let backup = path.with_extension(format!("corrupt-{}.json", now_ms()));
            fs::rename(path, &backup)?;
            Ok(Loaded::Corrupted {
                backup,
                reason: err.to_string(),
            })
        }
    }
}

/// Serializes `value` and atomically replaces `path`.
pub fn save<T: Serialize>(path: &Path, value: &T) -> AppResult<()> {
    let dir = path
        .parent()
        .ok_or_else(|| AppError::Internal(format!("path has no parent: {}", path.display())))?;
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
    }
    // On Windows `rename` uses MoveFileEx with MOVEFILE_REPLACE_EXISTING.
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Doc {
        a: u32,
    }

    #[test]
    fn roundtrip_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.json");
        assert!(matches!(load::<Doc>(&path).unwrap(), Loaded::Missing));
        save(&path, &Doc { a: 7 }).unwrap();
        save(&path, &Doc { a: 8 }).unwrap();
        match load::<Doc>(&path).unwrap() {
            Loaded::Found(d) => assert_eq!(d, Doc { a: 8 }),
            _ => panic!("expected document"),
        }
    }

    #[test]
    fn corrupted_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.json");
        fs::write(&path, b"{not json").unwrap();
        match load::<Doc>(&path).unwrap() {
            Loaded::Corrupted { backup, .. } => {
                assert!(backup.exists());
                assert!(!path.exists());
            }
            _ => panic!("expected corruption"),
        }
    }
}
