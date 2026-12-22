//! The host's side of file transfer, driven by the session task.
//!
//! Files go one at a time each way. Every method returns the messages to send on the
//! `files` channel; disk work runs on threads ([`read`], a writer per received file)
//! that report back through channels the session task waits on. File names are not
//! logged, only sizes and outcomes.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::files::protocol::{self, FileMessage, RefuseReason};
use crate::files::read::{self, ReadChunk};
use crate::files::{MAX_CHUNK_BYTES, Receiving, Transfer, TransferState};

/// Progress reaches the interface at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// The list keeps this many files; the oldest finished ones go first.
const MAX_LISTED: usize = 100;

/// Something to send on the `files` channel.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Text(String),
    Data(Vec<u8>),
}

fn text(message: FileMessage) -> Out {
    Out::Text(message.to_json())
}

/// A received file was saved, or could not be.
#[derive(Debug)]
pub struct Saved {
    id: u32,
    result: Result<PathBuf, String>,
}

enum WriteCmd {
    Data(Vec<u8>),
    Finish,
}

/// A file being received; dropping it (without `Finish`) deletes the partial file.
struct Incoming {
    id: u32,
    size: u64,
    received: u64,
    writer: std_mpsc::Sender<WriteCmd>,
}

/// The file being sent.
struct Sending {
    id: u32,
    reader: mpsc::Receiver<ReadChunk>,
}

fn spawn_writer(
    mut receiving: Receiving,
    id: u32,
    saved: mpsc::UnboundedSender<Saved>,
) -> std::io::Result<std_mpsc::Sender<WriteCmd>> {
    let (tx, rx) = std_mpsc::channel();
    std::thread::Builder::new()
        .name("file-write".into())
        .spawn(move || {
            while let Ok(cmd) = rx.recv() {
                let result = match cmd {
                    WriteCmd::Data(data) => match receiving.write(&data) {
                        Ok(()) => continue,
                        Err(e) => Err(e.to_string()),
                    },
                    WriteCmd::Finish => receiving.finish().map_err(|e| e.to_string()),
                };
                let _ = saved.send(Saved { id, result });
                return;
            }
            // Stopped: `receiving` is dropped with its partial file.
        })?;
    Ok(tx)
}

pub struct HostFiles {
    /// Control is allowed, video flows, the setting is on and the viewer takes files.
    allowed: bool,
    /// Downloads\Tez Connect; `None` if there is no Downloads folder.
    dir: Option<PathBuf>,
    list: Vec<Transfer>,
    next_id: u32,
    queue: VecDeque<(u32, PathBuf)>,
    sending: Option<Sending>,
    incoming: Option<Incoming>,
    saved_tx: mpsc::UnboundedSender<Saved>,
    /// The list changed: `Some(true)` when the interface should hear at once.
    changed: Option<bool>,
    published: Option<Instant>,
}

impl HostFiles {
    pub fn new(dir: Option<PathBuf>) -> (Self, mpsc::UnboundedReceiver<Saved>) {
        let (saved_tx, saved_rx) = mpsc::unbounded_channel();
        let files = Self {
            allowed: false,
            dir,
            list: Vec::new(),
            next_id: 0,
            queue: VecDeque::new(),
            sending: None,
            incoming: None,
            saved_tx,
            changed: None,
            published: None,
        };
        (files, saved_rx)
    }

    /// Whether a file is being sent (the session then feeds the channel).
    pub fn is_sending(&self) -> bool {
        self.sending.is_some()
    }

    /// Transfer became possible or impossible. When it stops, everything in progress
    /// stops too: the viewer is told.
    pub fn set_allowed(&mut self, allowed: bool) -> Vec<Out> {
        if self.allowed == allowed {
            return Vec::new();
        }
        self.allowed = allowed;
        tracing::info!(
            allowed,
            "files: transfer {}",
            if allowed { "possible" } else { "stopped" }
        );
        let mut out = Vec::new();
        if !allowed {
            if let Some(incoming) = self.incoming.take() {
                out.push(text(FileMessage::Refused {
                    id: incoming.id,
                    reason: RefuseReason::Off,
                }));
                self.set_state(&key_in(incoming.id), TransferState::Refused);
            }
            if let Some(sending) = self.sending.take() {
                out.push(text(FileMessage::Cancel { id: sending.id }));
                self.set_state(&key_out(sending.id), TransferState::Refused);
            }
            for (id, _) in std::mem::take(&mut self.queue) {
                self.set_state(&key_out(id), TransferState::Refused);
            }
        }
        out
    }

    /// Files the person here picked to send.
    pub fn send(&mut self, paths: Vec<PathBuf>) -> Vec<Out> {
        if !self.allowed {
            return Vec::new();
        }
        for path in paths {
            let (name, size) = match read::describe(&path) {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!("files: cannot send a picked file: {e}");
                    continue;
                }
            };
            self.next_id += 1;
            let id = self.next_id;
            self.add(Transfer {
                key: key_out(id),
                incoming: false,
                name,
                size,
                done: 0,
                state: TransferState::Queued,
                path: None,
            });
            self.queue.push_back((id, path));
        }
        self.next_out()
    }

    /// Starts the next queued file when none is being sent.
    fn next_out(&mut self) -> Vec<Out> {
        while self.sending.is_none() {
            let Some((id, path)) = self.queue.pop_front() else {
                break;
            };
            let Some(t) = self.find(&key_out(id)) else {
                continue;
            };
            let (name, size) = (t.name.clone(), t.size);
            match read::spawn(path, size) {
                Ok(reader) => {
                    self.sending = Some(Sending { id, reader });
                    self.set_state(&key_out(id), TransferState::Active);
                    tracing::info!(size, "files: sending a file to the viewer");
                    return vec![text(FileMessage::File { id, name, size })];
                }
                Err(e) => {
                    tracing::warn!("files: cannot read a file to send: {e}");
                    self.set_state(&key_out(id), TransferState::Failed);
                }
            }
        }
        Vec::new()
    }

    /// The next piece of the file being sent (pending while nothing is sent).
    pub async fn next_chunk(&mut self) -> ReadChunk {
        match self.sending.as_mut() {
            Some(s) => s
                .reader
                .recv()
                .await
                .unwrap_or_else(|| ReadChunk::Failed("reading stopped".into())),
            None => std::future::pending().await,
        }
    }

    pub fn on_chunk(&mut self, chunk: ReadChunk) -> Vec<Out> {
        let Some(id) = self.sending.as_ref().map(|s| s.id) else {
            return Vec::new();
        };
        match chunk {
            ReadChunk::Data(data) => {
                self.progress(&key_out(id), data.len() as u64);
                vec![Out::Data(data)]
            }
            ReadChunk::Done => {
                // Done once the viewer says it saved the file.
                self.sending = None;
                let mut out = vec![text(FileMessage::End { id })];
                out.extend(self.next_out());
                out
            }
            ReadChunk::Failed(e) => {
                tracing::warn!("files: reading the file to send failed: {e}");
                self.sending = None;
                self.set_state(&key_out(id), TransferState::Failed);
                let mut out = vec![text(FileMessage::Cancel { id })];
                out.extend(self.next_out());
                out
            }
        }
    }

    /// A text message from the viewer.
    pub fn on_text(&mut self, data: &[u8]) -> Vec<Out> {
        let Some(message) = protocol::parse(data) else {
            tracing::debug!(bytes = data.len(), "files: malformed message ignored");
            return Vec::new();
        };
        match message {
            FileMessage::File { id, name, size } => self.on_file(id, name, size),
            FileMessage::End { id } => {
                match self.incoming.take_if(|i| i.id == id) {
                    Some(incoming) => {
                        // The writer answers through `Saved`.
                        if incoming.writer.send(WriteCmd::Finish).is_err() {
                            self.set_state(&key_in(id), TransferState::Failed);
                            return vec![text(FileMessage::Refused {
                                id,
                                reason: RefuseReason::Error,
                            })];
                        }
                    }
                    None => tracing::debug!(id, "files: end of a file not being received"),
                }
                Vec::new()
            }
            FileMessage::Cancel { id } => {
                if self.incoming.take_if(|i| i.id == id).is_some() {
                    tracing::info!("files: the viewer stopped sending a file");
                    self.set_state(&key_in(id), TransferState::Stopped);
                }
                Vec::new()
            }
            FileMessage::Saved { id } => {
                tracing::info!("files: the viewer saved a file sent from here");
                if let Some(t) = self.find_mut(&key_out(id)) {
                    t.done = t.size;
                }
                self.set_state(&key_out(id), TransferState::Done);
                Vec::new()
            }
            FileMessage::Refused { id, reason } => {
                tracing::info!(?reason, "files: the viewer did not take a file");
                let state = match reason {
                    RefuseReason::Off => TransferState::Refused,
                    RefuseReason::Error => TransferState::Failed,
                    RefuseReason::Cancelled => TransferState::Stopped,
                };
                self.set_state(&key_out(id), state);
                let mut out = Vec::new();
                if self.sending.as_ref().is_some_and(|s| s.id == id) {
                    // Dropping the reader stops it.
                    self.sending = None;
                    out.extend(self.next_out());
                }
                self.queue.retain(|(q, _)| *q != id);
                out
            }
        }
    }

    fn on_file(&mut self, id: u32, name: String, size: u64) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(previous) = self.incoming.take() {
            // A new file before the end of the last one: the last one is incomplete.
            out.push(text(FileMessage::Refused {
                id: previous.id,
                reason: RefuseReason::Error,
            }));
            self.set_state(&key_in(previous.id), TransferState::Failed);
        }
        let dir = match (&self.dir, self.allowed) {
            (Some(dir), true) => dir.clone(),
            _ => {
                tracing::info!("files: a file from the viewer refused: transfer is off");
                out.push(text(FileMessage::Refused {
                    id,
                    reason: RefuseReason::Off,
                }));
                return out;
            }
        };
        let mut transfer = Transfer {
            key: key_in(id),
            incoming: true,
            name,
            size,
            done: 0,
            state: TransferState::Active,
            path: None,
        };
        let started = Receiving::create(&dir, &transfer.name, size)
            .and_then(|receiving| spawn_writer(receiving, id, self.saved_tx.clone()));
        match started {
            Ok(writer) => {
                tracing::info!(size, "files: receiving a file from the viewer");
                self.incoming = Some(Incoming {
                    id,
                    size,
                    received: 0,
                    writer,
                });
                self.add(transfer);
            }
            Err(e) => {
                tracing::warn!("files: cannot save a file from the viewer: {e}");
                transfer.state = TransferState::Failed;
                self.add(transfer);
                out.push(text(FileMessage::Refused {
                    id,
                    reason: RefuseReason::Error,
                }));
            }
        }
        out
    }

    /// Bytes of the file being received.
    pub fn on_data(&mut self, data: Vec<u8>) -> Vec<Out> {
        let Some(incoming) = self.incoming.as_mut() else {
            // Still in flight after a refusal.
            return Vec::new();
        };
        let id = incoming.id;
        let fits =
            data.len() <= MAX_CHUNK_BYTES && incoming.received + data.len() as u64 <= incoming.size;
        let len = data.len() as u64;
        if !fits || incoming.writer.send(WriteCmd::Data(data)).is_err() {
            self.incoming = None;
            self.set_state(&key_in(id), TransferState::Failed);
            return vec![text(FileMessage::Refused {
                id,
                reason: RefuseReason::Error,
            })];
        }
        incoming.received += len;
        self.progress(&key_in(id), len);
        Vec::new()
    }

    /// A writer finished: the viewer hears whether the file was saved.
    pub fn on_saved(&mut self, saved: Saved) -> Vec<Out> {
        let Saved { id, result } = saved;
        // A writer that failed early leaves the transfer still open here.
        if self.incoming.as_ref().is_some_and(|i| i.id == id) {
            self.incoming = None;
        }
        match result {
            Ok(path) => {
                tracing::info!("files: a file from the viewer saved");
                if let Some(t) = self.find_mut(&key_in(id)) {
                    t.done = t.size;
                    t.path = Some(path.display().to_string());
                }
                self.set_state(&key_in(id), TransferState::Done);
                vec![text(FileMessage::Saved { id })]
            }
            Err(e) => {
                tracing::warn!("files: saving a file from the viewer failed: {e}");
                self.set_state(&key_in(id), TransferState::Failed);
                vec![text(FileMessage::Refused {
                    id,
                    reason: RefuseReason::Error,
                })]
            }
        }
    }

    /// A piece of the file being sent could not be queued: the file is stopped.
    pub fn send_failed(&mut self) -> Vec<Out> {
        let Some(sending) = self.sending.take() else {
            return Vec::new();
        };
        self.set_state(&key_out(sending.id), TransferState::Failed);
        let mut out = vec![text(FileMessage::Cancel { id: sending.id })];
        out.extend(self.next_out());
        out
    }

    /// The person here stopped a file.
    pub fn cancel(&mut self, key: &str) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(id) = key
            .strip_prefix("out-")
            .and_then(|id| id.parse::<u32>().ok())
        {
            if self.sending.as_ref().is_some_and(|s| s.id == id) {
                self.sending = None;
                out.push(text(FileMessage::Cancel { id }));
                out.extend(self.next_out());
            }
            let queued = self.queue.len();
            self.queue.retain(|(q, _)| *q != id);
            let was_open = !out.is_empty() || self.queue.len() != queued;
            if was_open {
                self.set_state(key, TransferState::Cancelled);
            }
        } else if let Some(id) = key
            .strip_prefix("in-")
            .and_then(|id| id.parse::<u32>().ok())
            && self.incoming.take_if(|i| i.id == id).is_some()
        {
            out.push(text(FileMessage::Refused {
                id,
                reason: RefuseReason::Cancelled,
            }));
            self.set_state(key, TransferState::Cancelled);
        }
        out
    }

    /// The `files` channel closed or the session ends: nothing more can arrive.
    pub fn close(&mut self) {
        if let Some(incoming) = self.incoming.take() {
            self.set_state(&key_in(incoming.id), TransferState::Failed);
        }
        if let Some(sending) = self.sending.take() {
            self.set_state(&key_out(sending.id), TransferState::Failed);
        }
        for (id, _) in std::mem::take(&mut self.queue) {
            self.set_state(&key_out(id), TransferState::Failed);
        }
    }

    /// The list for the interface when it changed (progress at most every 250 ms).
    pub fn take_update(&mut self, now: Instant) -> Option<Vec<Transfer>> {
        let urgent = self.changed?;
        let due = self
            .published
            .is_none_or(|t| now.duration_since(t) >= PROGRESS_EVERY);
        if !urgent && !due {
            return None;
        }
        self.changed = None;
        self.published = Some(now);
        Some(self.list.clone())
    }

    /// When a progress-only change is due to be published.
    pub fn update_due(&self) -> Option<Instant> {
        match self.changed {
            Some(false) => Some(
                self.published
                    .map_or_else(Instant::now, |t| t + PROGRESS_EVERY),
            ),
            Some(true) => Some(Instant::now()),
            None => None,
        }
    }

    fn add(&mut self, transfer: Transfer) {
        if self.list.len() >= MAX_LISTED
            && let Some(i) = self
                .list
                .iter()
                .position(|t| !matches!(t.state, TransferState::Queued | TransferState::Active))
        {
            self.list.remove(i);
        }
        self.list.push(transfer);
        self.changed = Some(true);
    }

    fn find(&self, key: &str) -> Option<&Transfer> {
        self.list.iter().find(|t| t.key == key)
    }

    fn find_mut(&mut self, key: &str) -> Option<&mut Transfer> {
        self.list.iter_mut().find(|t| t.key == key)
    }

    fn set_state(&mut self, key: &str, state: TransferState) {
        if let Some(t) = self.find_mut(key)
            && t.state != state
        {
            t.state = state;
            self.changed = Some(true);
        }
    }

    fn progress(&mut self, key: &str, bytes: u64) {
        if let Some(t) = self.find_mut(key) {
            t.done = (t.done + bytes).min(t.size);
            self.changed = Some(self.changed.unwrap_or(false));
        }
    }
}

fn key_in(id: u32) -> String {
    format!("in-{id}")
}

fn key_out(id: u32) -> String {
    format!("out-{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(out: &[Out]) -> Vec<FileMessage> {
        out.iter()
            .filter_map(|o| match o {
                Out::Text(t) => protocol::parse(t.as_bytes()),
                Out::Data(_) => None,
            })
            .collect()
    }

    fn state(files: &HostFiles, key: &str) -> TransferState {
        files.find(key).unwrap().state
    }

    fn file(id: u32, name: &str, size: u64) -> Vec<u8> {
        FileMessage::File {
            id,
            name: name.into(),
            size,
        }
        .to_json()
        .into_bytes()
    }

    #[tokio::test]
    async fn receives_a_file_from_the_viewer() {
        let dir = tempfile::tempdir().unwrap();
        let (mut files, mut saved) = HostFiles::new(Some(dir.path().to_path_buf()));
        files.set_allowed(true);

        assert!(files.on_text(&file(7, "note.txt", 5)).is_empty());
        assert!(files.on_data(b"hel".to_vec()).is_empty());
        assert!(files.on_data(b"lo".to_vec()).is_empty());
        assert!(
            files
                .on_text(&FileMessage::End { id: 7 }.to_json().into_bytes())
                .is_empty()
        );
        let out = files.on_saved(saved.recv().await.unwrap());
        assert_eq!(texts(&out), vec![FileMessage::Saved { id: 7 }]);

        let t = files.find("in-7").unwrap();
        assert_eq!((t.state, t.done), (TransferState::Done, 5));
        let path = PathBuf::from(t.path.clone().unwrap());
        assert_eq!(std::fs::read(path).unwrap(), b"hello");
        assert!(files.take_update(Instant::now()).is_some());
        assert!(files.take_update(Instant::now()).is_none());
    }

    #[tokio::test]
    async fn refuses_files_while_off() {
        let dir = tempfile::tempdir().unwrap();
        let (mut files, _saved) = HostFiles::new(Some(dir.path().to_path_buf()));
        let out = files.on_text(&file(1, "a.txt", 1));
        assert_eq!(
            texts(&out),
            vec![FileMessage::Refused {
                id: 1,
                reason: RefuseReason::Off
            }]
        );
        // Bytes still in flight are dropped.
        assert!(files.on_data(b"a".to_vec()).is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn too_much_data_fails_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut files, _saved) = HostFiles::new(Some(dir.path().to_path_buf()));
        files.set_allowed(true);
        files.on_text(&file(2, "a.txt", 2));
        let out = files.on_data(b"abc".to_vec());
        assert_eq!(
            texts(&out),
            vec![FileMessage::Refused {
                id: 2,
                reason: RefuseReason::Error
            }]
        );
        assert_eq!(state(&files, "in-2"), TransferState::Failed);
    }

    #[tokio::test]
    async fn withdrawn_control_stops_everything() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src.bin");
        std::fs::write(&source, vec![1u8; 100]).unwrap();
        let (mut files, _saved) = HostFiles::new(Some(dir.path().join("in")));
        files.set_allowed(true);
        files.on_text(&file(3, "a.txt", 10));
        let out = files.send(vec![source.clone(), source]);
        assert_eq!(
            texts(&out),
            vec![FileMessage::File {
                id: 1,
                name: "src.bin".into(),
                size: 100
            }]
        );
        assert_eq!(state(&files, "out-2"), TransferState::Queued);

        let out = files.set_allowed(false);
        assert_eq!(
            texts(&out),
            vec![
                FileMessage::Refused {
                    id: 3,
                    reason: RefuseReason::Off
                },
                FileMessage::Cancel { id: 1 },
            ]
        );
        for key in ["in-3", "out-1", "out-2"] {
            assert_eq!(state(&files, key), TransferState::Refused);
        }
        assert!(!files.is_sending());
    }

    #[tokio::test]
    async fn sends_files_one_after_another() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        let b = dir.path().join("b.bin");
        std::fs::write(&a, b"aaaa").unwrap();
        std::fs::write(&b, b"bb").unwrap();
        let (mut files, _saved) = HostFiles::new(None);
        files.set_allowed(true);
        files.send(vec![a, b]);

        let mut sent = Vec::new();
        let mut messages = Vec::new();
        while files.is_sending() {
            let chunk = files.next_chunk().await;
            for o in files.on_chunk(chunk) {
                match o {
                    Out::Data(d) => sent.extend(d),
                    Out::Text(t) => messages.push(protocol::parse(t.as_bytes()).unwrap()),
                }
            }
        }
        assert_eq!(sent, b"aaaabb");
        assert_eq!(
            messages,
            vec![
                FileMessage::End { id: 1 },
                FileMessage::File {
                    id: 2,
                    name: "b.bin".into(),
                    size: 2
                },
                FileMessage::End { id: 2 },
            ]
        );
        assert_eq!(state(&files, "out-1"), TransferState::Active);
        files.on_text(&FileMessage::Saved { id: 1 }.to_json().into_bytes());
        files.on_text(
            &FileMessage::Refused {
                id: 2,
                reason: RefuseReason::Cancelled,
            }
            .to_json()
            .into_bytes(),
        );
        assert_eq!(state(&files, "out-1"), TransferState::Done);
        assert_eq!(state(&files, "out-2"), TransferState::Stopped);
    }

    #[tokio::test]
    async fn cancels_here() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        std::fs::write(&a, b"aaaa").unwrap();
        let (mut files, _saved) = HostFiles::new(Some(dir.path().join("in")));
        files.set_allowed(true);
        files.send(vec![a.clone(), a]);
        files.on_text(&file(9, "x.txt", 3));

        assert_eq!(texts(&files.cancel("out-2")), vec![]);
        assert_eq!(state(&files, "out-2"), TransferState::Cancelled);
        assert_eq!(
            texts(&files.cancel("out-1")),
            vec![FileMessage::Cancel { id: 1 }]
        );
        assert_eq!(
            texts(&files.cancel("in-9")),
            vec![FileMessage::Refused {
                id: 9,
                reason: RefuseReason::Cancelled
            }]
        );
        assert_eq!(state(&files, "in-9"), TransferState::Cancelled);
        assert!(files.cancel("in-9").is_empty());
    }
}
