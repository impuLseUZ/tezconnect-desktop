//! Tracing setup: daily-rotated log file plus stdout in debug builds, and reading the
//! end of the current file for the in-app log view.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::fmt::writer::MakeWriterExt;
use tracing_subscriber::{EnvFilter, fmt};

use crate::error::AppResult;

const DEFAULT_FILTER: &str = "info,nexdesk_lib=debug";

/// Keeps the background log writer alive; dropping it flushes pending lines.
pub struct LogGuard {
    _guard: WorkerGuard,
    pub dir: PathBuf,
}

/// Initializes global logging into `dir`. Must be called once.
pub fn init(dir: &Path) -> AppResult<LogGuard> {
    std::fs::create_dir_all(dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("nexdesk")
        .filename_suffix("log")
        .max_log_files(14)
        .build(dir)
        .map_err(|e| crate::error::AppError::Internal(format!("cannot open log file: {e}")))?;
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let builder = fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_ansi(false);

    // `try_init` fails only if a subscriber is already installed (e.g. in tests); that is harmless.
    if cfg!(debug_assertions) {
        let _ = builder
            .with_writer(file_writer.and(std::io::stdout))
            .try_init();
    } else {
        let _ = builder.with_writer(file_writer).try_init();
    }

    Ok(LogGuard {
        _guard: guard,
        dir: dir.to_path_buf(),
    })
}

const FILE_PREFIX: &str = "nexdesk.";
const FILE_SUFFIX: &str = ".log";

/// The end of the newest log file.
#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogTail {
    /// File name, `None` when the folder has no log yet.
    pub file: Option<String>,
    pub lines: Vec<String>,
    /// Earlier lines of the file were left out.
    pub truncated: bool,
}

/// Newest `nexdesk.<date>.log` in `dir`. Dates sort as text, so the greatest name wins.
fn newest_file(dir: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut newest: Option<(String, PathBuf)> = None;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(FILE_PREFIX) && name.ends_with(FILE_SUFFIX)) || !entry.file_type()?.is_file() {
            continue;
        }
        if newest.as_ref().is_none_or(|(best, _)| name > *best) {
            newest = Some((name, entry.path()));
        }
    }
    Ok(newest.map(|(_, path)| path))
}

/// Reads at most the last `max_bytes` of the newest log file in `dir` and returns its
/// last `max_lines` whole lines.
pub fn tail(dir: &Path, max_bytes: u64, max_lines: usize) -> AppResult<LogTail> {
    let path = match newest_file(dir) {
        Ok(Some(path)) => path,
        Ok(None) => return Ok(LogTail::default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LogTail::default()),
        Err(e) => return Err(e.into()),
    };
    let mut file = std::fs::File::open(&path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);

    let mut lines: Vec<&str> = text.lines().collect();
    let mut truncated = false;
    if start > 0 && !lines.is_empty() {
        // The first line was cut in the middle.
        lines.remove(0);
        truncated = true;
    }
    if lines.len() > max_lines {
        lines.drain(..lines.len() - max_lines);
        truncated = true;
    }
    Ok(LogTail {
        file: path.file_name().map(|n| n.to_string_lossy().into_owned()),
        lines: lines.into_iter().map(str::to_string).collect(),
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_reads_the_newest_file_and_drops_the_cut_line() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("nexdesk.2026-12-04.log"), "old\n").unwrap();
        std::fs::write(dir.path().join("nexdesk.2026-12-05.log"), "first line\nsecond\nthird\n").unwrap();
        std::fs::write(dir.path().join("other.txt"), "ignored\n").unwrap();

        let all = tail(dir.path(), 1024, 100).unwrap();
        assert_eq!(all.file.as_deref(), Some("nexdesk.2026-12-05.log"));
        assert_eq!(all.lines, ["first line", "second", "third"]);
        assert!(!all.truncated);

        // The last 10 bytes start inside "second" ("ond"): that piece is dropped.
        let cut = tail(dir.path(), 10, 100).unwrap();
        assert_eq!(cut.lines, ["third"]);
        assert!(cut.truncated);

        let few = tail(dir.path(), 1024, 2).unwrap();
        assert_eq!(few.lines, ["second", "third"]);
        assert!(few.truncated);
    }

    #[test]
    fn tail_of_an_empty_or_missing_folder_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(tail(dir.path(), 1024, 10).unwrap().file.is_none());
        assert!(tail(&dir.path().join("missing"), 1024, 10).unwrap().lines.is_empty());
    }
}
