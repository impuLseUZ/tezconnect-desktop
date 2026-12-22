//! Reading a file to send, on its own thread so a slow disk never holds up the session.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use tokio::sync::mpsc;

use super::CHUNK_BYTES;

/// Chunks read ahead of the network.
const READ_AHEAD: usize = 32;

/// What the reader thread hands over.
#[derive(Debug)]
pub enum ReadChunk {
    Data(Vec<u8>),
    /// All announced bytes were read.
    Done,
    Failed(String),
}

/// A file picked to send: its name for the other side and its size.
pub fn describe(path: &Path) -> io::Result<(String, u64)> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    Ok((name, meta.len()))
}

/// Starts reading `size` bytes of `path`. Dropping the receiver stops the thread.
pub fn spawn(path: PathBuf, size: u64) -> io::Result<mpsc::Receiver<ReadChunk>> {
    let (tx, rx) = mpsc::channel(READ_AHEAD);
    std::thread::Builder::new()
        .name("file-read".into())
        .spawn(move || {
            let last = match read(&path, size, &tx) {
                Ok(true) => ReadChunk::Done,
                Ok(false) => return,
                Err(e) => ReadChunk::Failed(e.to_string()),
            };
            let _ = tx.blocking_send(last);
        })?;
    Ok(rx)
}

/// False when the receiver went away (the transfer was stopped).
fn read(path: &Path, size: u64, tx: &mpsc::Sender<ReadChunk>) -> io::Result<bool> {
    // A file that grew meanwhile is sent as it was announced.
    let mut file = File::open(path)?.take(size);
    let mut left = size;
    while left > 0 {
        let mut chunk = vec![0; CHUNK_BYTES.min(left as usize)];
        let mut filled = 0;
        while filled < chunk.len() {
            match file.read(&mut chunk[filled..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the file got shorter while it was sent",
                    ));
                }
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        left -= filled as u64;
        if tx.blocking_send(ReadChunk::Data(chunk)).is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_in_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.bin");
        let data: Vec<u8> = (0..CHUNK_BYTES * 2 + 10).map(|i| i as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let (name, size) = describe(&path).unwrap();
        assert_eq!((name.as_str(), size), ("big.bin", data.len() as u64));

        let mut rx = spawn(path, size).unwrap();
        let mut got = Vec::new();
        let mut chunks = 0;
        loop {
            match rx.recv().await.unwrap() {
                ReadChunk::Data(d) => {
                    chunks += 1;
                    got.extend(d);
                }
                ReadChunk::Done => break,
                ReadChunk::Failed(e) => panic!("{e}"),
            }
        }
        assert_eq!(chunks, 3);
        assert_eq!(got, data);
    }

    #[tokio::test]
    async fn reports_a_shorter_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("short.bin");
        std::fs::write(&path, b"abc").unwrap();
        let mut rx = spawn(path, 10).unwrap();
        assert!(matches!(rx.recv().await, Some(ReadChunk::Failed(_))));
        assert!(describe(dir.path()).is_err());
    }
}
