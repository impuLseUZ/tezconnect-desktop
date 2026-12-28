//! Viewing without the WebView's WebRTC.
//!
//! The viewer normally runs on the WebView's own `RTCPeerConnection`. WebKitGTK as Linux
//! distributions build it has none, so there the connection runs here: a [`HostPeer`] at
//! the viewer's end receives the video, [`decoder`] turns it into pictures, and the
//! interface fetches the newest one whenever it is ready to draw (`src/lib/nativePeer.ts`
//! wraps all of it as the part of `RTCPeerConnection` the viewer uses). A picture that is
//! not fetched in time is replaced by the next one, so a slow window shows fewer pictures,
//! not older ones.

pub mod decoder;

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self as std_mpsc, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::encoder::h264;
use crate::error::{AppError, AppResult};
use crate::files::FILES_CHANNEL;
use crate::server::protocol::IceServer;
use crate::session::WebCandidate;
use crate::webrtc::host::INPUT_CHANNEL;
use crate::webrtc::{HostPeer, NetStats, PeerEvent, PeerInputs, PeerOptions, VideoUnit};
use decoder::Decoder;

/// Frames waiting for the decoder beyond this mean it fell behind: skip to a keyframe.
const MAX_QUEUE: usize = 12;
/// A keyframe is asked for again this often until one arrives.
const KEYFRAME_RETRY: Duration = Duration::from_secs(1);
/// How long a request for a picture waits before it returns empty-handed.
const PICTURE_WAIT: Duration = Duration::from_secs(1);
/// No connection this long after an answer: it is reported as failed.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// File bytes the interface may have waiting here (it sends one piece at a time).
const MAX_FILE_MESSAGE: usize = 256 * 1024;

/// What the interface hears; bytes of files travel separately, in order with these.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ViewerEvent {
    /// A local candidate to send to the host.
    Candidate { candidate: WebCandidate },
    GatheringDone,
    /// `connected`, `disconnected`, `failed` or `closed`, as in `RTCPeerConnectionState`.
    State { state: &'static str, relayed: bool },
    /// The host's data channel with this label opened or closed.
    Channel { label: &'static str, open: bool },
    /// A text message on that channel.
    Message { label: &'static str, text: String },
    Stats(ViewerStats),
    #[serde(skip)]
    FileBytes(Vec<u8>),
}

/// Once a second: what arrives and what is shown of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStats {
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub bytes_received: u64,
    pub loss_percent: f32,
    pub jitter_ms: Option<f32>,
    pub rtt_ms: Option<f32>,
    pub frames_dropped: u64,
    pub decoder: &'static str,
    pub relayed: bool,
}

enum Command {
    Answer { offer: String, reply: oneshot::Sender<AppResult<String>> },
    Candidate(String),
    IceServers(Vec<IceServer>),
    Input(Vec<String>),
    /// `done` hears once the message is on its way (false: the channel is closed).
    File { binary: bool, data: Vec<u8>, done: oneshot::Sender<bool> },
    Close,
}

/// The newest picture, taken by the interface.
#[derive(Default)]
struct PictureSlot {
    picture: Mutex<Option<Vec<u8>>>,
    ready: Notify,
    shown: AtomicU32,
    dropped: AtomicU64,
    size: Mutex<(u32, u32)>,
    /// The decoder lost the picture and waits for a keyframe.
    wants_keyframe: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PictureSlot {
    fn publish(&self, picture: Vec<u8>, size: (u32, u32)) {
        *lock(&self.size) = size;
        if lock(&self.picture).replace(picture).is_some() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        self.ready.notify_one();
    }

    async fn next(&self) -> Option<Vec<u8>> {
        let wait = async {
            loop {
                if let Some(picture) = lock(&self.picture).take() {
                    return picture;
                }
                self.ready.notified().await;
            }
        };
        let picture = tokio::time::timeout(PICTURE_WAIT, wait).await.ok()?;
        self.shown.fetch_add(1, Ordering::Relaxed);
        Some(picture)
    }
}

/// A connection opened with [`Viewer::open`]. Closes when dropped.
struct Viewer {
    commands: mpsc::UnboundedSender<Command>,
    pictures: Arc<PictureSlot>,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Close);
    }
}

pub struct ViewerOptions {
    pub ice: Vec<IceServer>,
    /// Look for public and relayed candidates and send them separately.
    pub trickle: bool,
    pub relay_only: bool,
}

impl Viewer {
    /// `alive` is asked once a second; the connection ends when it says no.
    async fn open(
        lan_ips: &[IpAddr],
        options: ViewerOptions,
        events: impl Fn(ViewerEvent) -> bool + Send + 'static,
        alive: impl Fn() -> bool + Send + 'static,
    ) -> AppResult<Self> {
        let peer_options = PeerOptions { relay_only: options.relay_only };
        let (peer, inputs) = HostPeer::viewer(lan_ips, peer_options).await?;
        let pictures = Arc::new(PictureSlot::default());
        let units = spawn_decoder(Arc::clone(&pictures))?;
        let (commands, rx) = mpsc::unbounded_channel();
        let connection = Connection {
            peer,
            ice: options.ice,
            trickle: options.trickle,
            answered: false,
            connect_by: None,
            closed: false,
            fresh_relays: false,
            files: VecDeque::new(),
            net: NetStats::default(),
            units: Some(units),
            pictures: Arc::clone(&pictures),
            waiting_for_key: true,
            keyframe_asked: None,
            events,
        };
        tokio::spawn(connection.run(inputs, rx, alive));
        Ok(Self { commands, pictures })
    }
}

fn spawn_decoder(pictures: Arc<PictureSlot>) -> AppResult<std_mpsc::SyncSender<Vec<u8>>> {
    let mut decoder = Decoder::new()?;
    let (tx, rx) = std_mpsc::sync_channel::<Vec<u8>>(MAX_QUEUE);
    std::thread::Builder::new()
        .name("viewer-decoder".into())
        .spawn(move || {
            while let Ok(unit) = rx.recv() {
                match decoder.decode(&unit) {
                    Ok(Some(picture)) => pictures.publish(picture.packed, (picture.width, picture.height)),
                    Ok(None) => {}
                    Err(e) => {
                        tracing::debug!("the decoder lost the picture: {e}");
                        pictures.wants_keyframe.store(true, Ordering::Relaxed);
                    }
                }
            }
        })
        .map_err(|e| AppError::Internal(format!("cannot start the decoder: {e}")))?;
    Ok(tx)
}

struct Connection<E> {
    peer: HostPeer,
    ice: Vec<IceServer>,
    trickle: bool,
    answered: bool,
    connect_by: Option<Instant>,
    /// The host ended the connection.
    closed: bool,
    /// New TURN credentials arrived since the relays were set up.
    fresh_relays: bool,
    files: VecDeque<(bool, Vec<u8>, oneshot::Sender<bool>)>,
    net: NetStats,
    units: Option<std_mpsc::SyncSender<Vec<u8>>>,
    pictures: Arc<PictureSlot>,
    waiting_for_key: bool,
    keyframe_asked: Option<Instant>,
    events: E,
}

impl<E: Fn(ViewerEvent) -> bool> Connection<E> {
    async fn run(
        mut self,
        mut inputs: PeerInputs,
        mut commands: mpsc::UnboundedReceiver<Command>,
        alive: impl Fn() -> bool,
    ) {
        let mut second = tokio::time::interval(Duration::from_secs(1));
        let mut last_stats = Instant::now();
        let result = loop {
            let step = tokio::select! {
                command = commands.recv() => match command {
                    None | Some(Command::Close) => break Ok(()),
                    Some(command) => self.command(command),
                },
                Some(input) = inputs.recv() => self.peer.handle_input(input),
                () = tokio::time::sleep_until(self.peer.deadline().into()) => self.peer.handle_timeout(),
                _ = second.tick() => {
                    if !alive() || !(self.events)(ViewerEvent::Stats(self.stats(last_stats.elapsed()))) {
                        break Ok(());
                    }
                    last_stats = Instant::now();
                    if self.connect_by.is_some_and(|t| Instant::now() >= t) {
                        self.connect_by = None;
                        self.state("failed");
                    }
                    Ok(Vec::new())
                }
            };
            if let Err(e) = step.and_then(|events| self.settle(events)) {
                break Err(e);
            }
            if self.closed {
                break Ok(());
            }
        };
        self.peer.close();
        for (_, _, done) in self.files.drain(..) {
            let _ = done.send(false);
        }
        // The decoder thread ends with its queue.
        self.units = None;
        let state = match result {
            Ok(()) => "closed",
            Err(e) => {
                tracing::warn!("the viewer connection failed: {e}");
                "failed"
            }
        };
        self.state(state);
    }

    fn state(&self, state: &'static str) {
        self.emit(ViewerEvent::State { state, relayed: self.peer.is_relayed() });
    }

    fn command(&mut self, command: Command) -> AppResult<Vec<PeerEvent>> {
        match command {
            Command::Answer { offer, reply } => {
                let (answer, mut events) = match self.peer.answer(&offer) {
                    Ok(answered) => answered,
                    Err(e) => {
                        let _ = reply.send(Err(e));
                        return Ok(Vec::new());
                    }
                };
                // The answer first: candidates found from here on follow it.
                let _ = reply.send(Ok(answer));
                if self.trickle {
                    if self.answered {
                        events.extend(self.peer.regather(std::mem::take(&mut self.fresh_relays))?);
                    } else {
                        self.peer.start_gathering(&self.ice);
                    }
                }
                self.answered = true;
                self.connect_by = Some(Instant::now() + CONNECT_TIMEOUT);
                Ok(events)
            }
            Command::Candidate(line) => self.peer.add_remote_candidate(&line),
            Command::IceServers(servers) => {
                self.peer.update_ice_servers(&servers);
                self.fresh_relays = true;
                Ok(Vec::new())
            }
            Command::Input(messages) => {
                let mut events = Vec::new();
                for message in messages {
                    events.extend(self.peer.send_input_message(&message)?.1);
                }
                Ok(events)
            }
            Command::File { binary, data, done } => {
                self.files.push_back((binary, data, done));
                Ok(Vec::new())
            }
            Command::Close => Ok(Vec::new()),
        }
    }

    /// Handles what the peer reported and whatever that sets off.
    fn settle(&mut self, mut events: Vec<PeerEvent>) -> AppResult<()> {
        loop {
            for event in events {
                self.on_event(event);
            }
            events = self.send_files()?;
            events.extend(self.ask_for_keyframe()?);
            if events.is_empty() {
                return Ok(());
            }
        }
    }

    fn emit(&self, event: ViewerEvent) {
        (self.events)(event);
    }

    fn on_event(&mut self, event: PeerEvent) {
        let text = |label, data: Vec<u8>| ViewerEvent::Message {
            label,
            text: String::from_utf8_lossy(&data).into_owned(),
        };
        match event {
            PeerEvent::Connected | PeerEvent::Reconnected => {
                self.connect_by = None;
                self.state("connected");
            }
            PeerEvent::Disconnected => self.state("disconnected"),
            PeerEvent::Closed => self.closed = true,
            PeerEvent::LocalCandidate(c) if self.trickle => self.emit(ViewerEvent::Candidate {
                candidate: WebCandidate {
                    candidate: c.candidate,
                    sdp_mid: Some(c.mid),
                    sdp_m_line_index: Some(0),
                    username_fragment: Some(c.ufrag),
                },
            }),
            PeerEvent::GatheringComplete => self.emit(ViewerEvent::GatheringDone),
            PeerEvent::InputOpen => self.emit(ViewerEvent::Channel { label: INPUT_CHANNEL, open: true }),
            PeerEvent::InputClosed => self.emit(ViewerEvent::Channel { label: INPUT_CHANNEL, open: false }),
            PeerEvent::Input(data) => self.emit(text(INPUT_CHANNEL, data)),
            PeerEvent::FilesOpen => self.emit(ViewerEvent::Channel { label: FILES_CHANNEL, open: true }),
            PeerEvent::FilesClosed => {
                for (_, _, done) in self.files.drain(..) {
                    let _ = done.send(false);
                }
                self.emit(ViewerEvent::Channel { label: FILES_CHANNEL, open: false });
            }
            PeerEvent::FilesText(data) => self.emit(text(FILES_CHANNEL, data)),
            PeerEvent::FilesData(data) => self.emit(ViewerEvent::FileBytes(data)),
            PeerEvent::Stats(stats) => self.net = stats,
            PeerEvent::Video(unit) => self.video(unit),
            PeerEvent::LocalCandidate(_)
            | PeerEvent::FilesWritable
            | PeerEvent::KeyframeRequest
            | PeerEvent::Estimate(_) => {}
        }
    }

    /// Hands a frame to the decoder. After a loss, or when the decoder fell behind,
    /// everything up to the next keyframe is useless to it.
    fn video(&mut self, unit: VideoUnit) {
        let key = h264::find_sps(&unit.data).is_some();
        if !unit.contiguous || self.pictures.wants_keyframe.swap(false, Ordering::Relaxed) {
            self.waiting_for_key = true;
        }
        if self.waiting_for_key && !key {
            return;
        }
        self.waiting_for_key = false;
        self.keyframe_asked = None;
        let Some(units) = &self.units else { return };
        if let Err(TrySendError::Full(_)) = units.try_send(unit.data) {
            tracing::debug!("the decoder fell behind; skipping to the next keyframe");
            self.waiting_for_key = true;
        }
    }

    fn ask_for_keyframe(&mut self) -> AppResult<Vec<PeerEvent>> {
        let due = self.keyframe_asked.is_none_or(|t| t.elapsed() >= KEYFRAME_RETRY);
        if !self.waiting_for_key || !due || !self.peer.is_connected() {
            return Ok(Vec::new());
        }
        self.keyframe_asked = Some(Instant::now());
        self.peer.request_keyframe()
    }

    fn send_files(&mut self) -> AppResult<Vec<PeerEvent>> {
        let mut events = Vec::new();
        while !self.files.is_empty() && self.peer.files_writable() {
            let Some((binary, data, done)) = self.files.pop_front() else { break };
            let (sent, more) = self.peer.send_files_message(binary, &data)?;
            events.extend(more);
            let _ = done.send(sent);
        }
        Ok(events)
    }

    fn stats(&self, over: Duration) -> ViewerStats {
        let shown = self.pictures.shown.swap(0, Ordering::Relaxed);
        let (width, height) = *lock(&self.pictures.size);
        ViewerStats {
            fps: shown as f32 / over.as_secs_f32().max(0.1),
            width,
            height,
            bytes_received: self.net.bytes_received,
            loss_percent: self.net.loss_in_percent.unwrap_or(0.0),
            jitter_ms: self.net.jitter_ms,
            rtt_ms: self.net.rtt_ms,
            frames_dropped: self.pictures.dropped.load(Ordering::Relaxed),
            decoder: decoder::NAME,
            relayed: self.peer.is_relayed(),
        }
    }
}

/// The viewer's connection the interface drives, at most one at a time. Calls name it by
/// its number, so a late call for the previous one does nothing to the current one.
#[derive(Default)]
pub struct NativeViewer {
    current: Mutex<Option<(u32, Viewer)>>,
    last: AtomicU32,
}

impl NativeViewer {
    pub async fn open(
        &self,
        lan_ips: &[IpAddr],
        options: ViewerOptions,
        events: impl Fn(ViewerEvent) -> bool + Send + 'static,
        alive: impl Fn() -> bool + Send + 'static,
    ) -> AppResult<u32> {
        let viewer = Viewer::open(lan_ips, options, events, alive).await?;
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        *lock(&self.current) = Some((id, viewer));
        Ok(id)
    }

    fn with<T>(&self, id: u32, f: impl FnOnce(&Viewer) -> T) -> AppResult<T> {
        match lock(&self.current).as_ref() {
            Some((current, viewer)) if *current == id => Ok(f(viewer)),
            _ => Err(gone()),
        }
    }

    fn send(&self, id: u32, command: Command) -> AppResult<()> {
        self.with(id, |v| v.commands.send(command))?.map_err(|_| gone())
    }

    /// The answer to an offer of the host.
    pub async fn answer(&self, id: u32, offer: String) -> AppResult<String> {
        let (reply, answer) = oneshot::channel();
        self.send(id, Command::Answer { offer, reply })?;
        answer.await.map_err(|_| gone())?
    }

    pub fn add_candidate(&self, id: u32, line: String) -> AppResult<()> {
        self.send(id, Command::Candidate(line))
    }

    pub fn set_ice_servers(&self, id: u32, servers: Vec<IceServer>) -> AppResult<()> {
        self.send(id, Command::IceServers(servers))
    }

    pub fn send_input(&self, id: u32, messages: Vec<String>) -> AppResult<()> {
        self.send(id, Command::Input(messages))
    }

    /// Sends one message on the `files` channel; returns once there is room for the next.
    pub async fn send_file(&self, id: u32, binary: bool, data: Vec<u8>) -> AppResult<bool> {
        if data.len() > MAX_FILE_MESSAGE {
            return Err(AppError::validation("file message too long"));
        }
        let (done, sent) = oneshot::channel();
        self.send(id, Command::File { binary, data, done })?;
        Ok(sent.await.unwrap_or(false))
    }

    /// The newest picture not fetched yet, packed as [`decoder::Picture`] says; `None`
    /// when none came for a while (the screen there does not change).
    pub async fn picture(&self, id: u32) -> AppResult<Option<Vec<u8>>> {
        let pictures = self.with(id, |v| Arc::clone(&v.pictures))?;
        Ok(pictures.next().await)
    }

    pub fn close(&self, id: u32) {
        let mut current = lock(&self.current);
        if current.as_ref().is_some_and(|(c, _)| *c == id) {
            *current = None;
        }
    }
}

fn gone() -> AppError {
    AppError::Internal("this viewer connection is closed".into())
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
