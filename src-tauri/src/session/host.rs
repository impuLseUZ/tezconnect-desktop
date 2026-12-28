//! Host side of a session: someone asks to view this screen.
//!
//! Order of events (nothing is captured before the person here accepts):
//! request (LAN `hello` or the server's `session.incoming`) → approval (30 s) → accept →
//! (server: ICE servers, public address via STUN) → WebRTC offer/answer → ICE + DTLS
//! connected → capture + encoding start → frames stream until either side ends.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager, UserAttentionType};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::time::Instant;
use uuid::Uuid;

use super::{
    HostStats, Incoming, PeerInfo, Phase, Role, SessionCommand, SessionEnd, SessionManager,
    SessionSnapshot,
    local_name, next,
};
use crate::app::approval::{self, ApprovalWindowGuard};
use crate::app::window;
use crate::clipboard::{ClipboardSync, Copied};
use crate::encoder::{EncodedFrame, MAX_BITRATE_BPS, target_bitrate};
use crate::service::Elevated;
use crate::media::{
    self, EndReason, MediaSink, PipelineConfig, PipelineHandle, PipelineStats, StreamInfo,
};
use crate::network::status::NetworkStatus;
use crate::server::ServerService;
use crate::server::api::IceServerList;
use crate::server::protocol::{IceCandidate, IceServer};
use crate::server::sessions::IncomingRequest;
use crate::signaling::protocol::sanitize_name;
use crate::signaling::{
    ByeReason, PROTOCOL_VERSION, RejectReason, SignalMessage, SignalingChannel,
};
use crate::state::AppState;
use crate::storage::settings::VideoQuality;
use crate::security::password::Verifier;
use crate::utils::sync;
use crate::utils::time::now_ms;
use super::control::Control;
use super::files::{HostFiles, Out};
use super::gate::{Access, Checked, GATE_TIMEOUT, Gate, unhex};
use super::summary::SummaryWindow;
use crate::files::{FILES_FEATURE, TransfersUpdate};
use crate::capture::MonitorInfo;
use crate::input::protocol::{CLIPBOARD_FEATURE, MAX_MONITORS, MONITORS_FEATURE, PASSWORD_FEATURE};
use crate::security::access::PasswordAccess;
use crate::input::{HostMessage, Rect, SharedMonitor};
use crate::webrtc::{BitrateController, HostPeer, NetStats, PeerEvent, PeerOptions};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the approval request waits for the person at this computer.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(30);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
/// Server: how long the host waits for its ICE servers after accepting.
const ICE_SERVERS_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Server sessions: one connection attempt (answer → ICE connected) before a restart.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(13);
/// The server ends sessions without `session.connected` 45 s after acceptance; the
/// host stays inside that with a margin.
const NEGOTIATION_BUDGET: Duration = Duration::from_secs(43);
/// ICE restarts after a failed attempt or a lost connection.
const MAX_RESTARTS: u32 = 2;
/// A restart before the first connection needs at least this much of the budget left.
const RESTART_MIN_LEFT: Duration = Duration::from_secs(8);
/// How long the viewer may take to answer a restart offer.
const RESTART_ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// The host renews TURN credentials a little after the viewer, so the viewer already
/// has its new list when the restart offer arrives.
const HOST_RENEW_DELAY: Duration = Duration::from_secs(30);
const RENEW_RETRY: Duration = Duration::from_secs(60);
/// How long a lost ICE path may take to come back before the session ends.
const RECONNECT_GRACE: Duration = Duration::from_secs(10);
/// A monitor plugged in or out shows up in the choice within this many seconds.
const MONITORS_EVERY_STATS: u32 = 3;
/// Starting point for bandwidth estimation and the encoder.
const INITIAL_BITRATE: u32 = 3_000_000;
const MEDIA_QUEUE: usize = 6;

/// Handles one incoming LAN signaling connection from start to finish.
pub async fn handle_incoming(app: AppHandle, mut channel: SignalingChannel) {
    let Some(address) = channel.peer() else {
        return;
    };
    let (protocol, remote_id, name, target_id) =
        match tokio::time::timeout(HELLO_TIMEOUT, channel.recv()).await {
            Ok(Some(SignalMessage::Hello {
                protocol,
                remote_id,
                name,
                target_id,
                ..
            })) => (protocol, remote_id, name, target_id),
            Ok(None) => return,
            Ok(Some(_)) | Err(_) => {
                tracing::warn!(%address, "incoming connection did not introduce itself");
                reject(channel, RejectReason::BadRequest).await;
                return;
            }
        };

    let state = app.state::<AppState>();
    let own_id = state.remote_id();
    if protocol != PROTOCOL_VERSION {
        tracing::info!(%address, protocol, "incompatible protocol version");
        reject(channel, RejectReason::Incompatible).await;
        return;
    }
    if target_id.is_some_and(|t| t != own_id) {
        reject(channel, RejectReason::WrongId).await;
        return;
    }
    if remote_id == own_id {
        tracing::warn!(%address, "a peer used this device's own ID");
        reject(channel, RejectReason::BadRequest).await;
        return;
    }

    let peer = PeerInfo {
        remote_id: Some(remote_id),
        name: sanitize_name(&name),
        address: Some(address.ip().to_string()),
    };
    host(app, channel, peer, APPROVAL_TIMEOUT).await;
}

/// Handles a request that arrived through the Tez Connect server.
pub async fn handle_server_incoming(app: AppHandle, request: IncomingRequest) {
    let IncomingRequest {
        channel,
        remote_id,
        name,
        accept_timeout,
    } = request;
    tracing::info!(peer = ?remote_id, "connection request through the server");
    let peer = PeerInfo {
        remote_id,
        name,
        address: None,
    };
    host(app, channel, peer, accept_timeout).await;
}

/// Asks the person here, then shares the screen if they accept.
async fn host(app: AppHandle, channel: SignalingChannel, peer: PeerInfo, approval: Duration) {
    if !crate::app::can_host() {
        tracing::info!("rejecting request: this platform cannot share its screen yet");
        reject(channel, RejectReason::Disabled).await;
        return;
    }
    if !allows_incoming(&app) {
        tracing::info!("rejecting request: incoming connections are turned off");
        reject(channel, RejectReason::Disabled).await;
        return;
    }
    // Wrong passwords are counted by what the other side cannot choose freely: its
    // address on the LAN, its ID through the server.
    let peer_key = peer.address.clone().or_else(|| peer.remote_id.map(|id| id.to_string()));
    let verifier = peer_key.as_deref().and_then(|key| app.state::<PasswordAccess>().for_peer(key));
    let approval = if verifier.is_some() { GATE_TIMEOUT } else { approval };
    let manager = app.state::<SessionManager>();
    let (tx, mut commands) = mpsc::unbounded_channel();
    let id = match manager.begin(Role::Host, Phase::AwaitingApproval, peer, tx) {
        Ok(Some(snapshot)) => snapshot.id,
        Ok(None) => {
            tracing::info!("rejecting request: another session is in progress");
            reject(channel, RejectReason::Busy).await;
            return;
        }
        Err(e) => {
            tracing::error!("cannot register the incoming session: {e}");
            reject(channel, RejectReason::Busy).await;
            return;
        }
    };
    let via_server = channel.via_server();
    let deadline_ms = now_ms() + approval.as_millis() as i64;
    manager.update(id, |s| {
        s.decision_deadline_ms = Some(deadline_ms);
        s.via_server = via_server;
        s.password_possible = verifier.is_some();
    });
    if approval::open(&app, crate::app::texts::current(&app).request_window, verifier.is_some()) {
        manager.update(id, |s| s.approval_in_window = true);
    } else {
        attract_attention(&app);
    }

    let password = verifier.zip(peer_key);
    let end = run(&app, id, channel, &mut commands, approval, password).await;
    crate::app::indicator::close(&app);
    manager.finish(id, end);
}

fn allows_incoming(app: &AppHandle) -> bool {
    sync::read(&app.state::<AppState>().settings)
        .map(|s| s.allow_incoming)
        .unwrap_or(true)
}

async fn reject(channel: SignalingChannel, reason: RejectReason) {
    channel.close_with(SignalMessage::Reject { reason }).await;
}

fn attract_attention(app: &AppHandle) {
    window::show_main(app);
    if let Some(w) = app.get_webview_window(window::MAIN_WINDOW)
        && let Err(e) = w.request_user_attention(Some(UserAttentionType::Critical))
    {
        tracing::debug!("cannot flash the window: {e}");
    }
}

async fn run(
    app: &AppHandle,
    id: Uuid,
    mut channel: SignalingChannel,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    approval: Duration,
    password: Option<(Verifier, String)>,
) -> SessionEnd {
    // 1. Approval by the person at this computer. The request window closes when this
    // step ends, whichever way.
    let approval_window = ApprovalWindowGuard::new(app);
    let deadline = Instant::now() + approval;
    let mut access = match password {
        // The connection is set up first; the gate then waits for the password or for
        // the person here.
        Some((verifier, peer)) => {
            tracing::info!("access by password is on: the request can also be opened with it");
            Access::Open(Box::new(Gate::new(verifier, peer, Some(approval_window))))
        }
        None => match approve(&mut channel, commands, deadline).await {
            Ok(control) => {
                drop(approval_window);
                Access::Granted { control }
            }
            Err((reason, end)) => {
                if let Some(reason) = reason {
                    reject(channel, reason).await;
                }
                return end;
            }
        },
    };

    let manager = app.state::<SessionManager>();
    if let Access::Granted { control } = access {
        manager.update(id, |s| accepted(s, control, false));
    }
    let state = app.state::<AppState>();
    let accept = SignalMessage::Accept {
        remote_id: state.remote_id(),
        name: local_name(&state),
    };
    if channel.send(accept).await.is_err() {
        return SessionEnd::Cancelled;
    }
    let accepted_at = Instant::now();

    // 2. Through the server: wait for this side's STUN/TURN servers.
    let ice = if channel.via_server() {
        let mut answer = None;
        let ice = match ice_servers(&mut channel, commands, &mut answer).await {
            Ok(ice) => ice,
            Err(end) => return end,
        };
        // The person here was quicker than the connection.
        match (answer, &access) {
            (Some((true, control)), Access::Open(_)) => {
                access = Access::Granted { control };
                manager.update(id, |s| accepted(s, control, false));
            }
            (Some((false, _)), Access::Open(_)) => {
                bye(&channel, ByeReason::Ended).await;
                return SessionEnd::Declined;
            }
            _ => {}
        }
        ice
    } else {
        Vec::new()
    };

    // 3. WebRTC and media.
    stream(app, id, channel, commands, &ice, accepted_at, access).await
}

/// The request was accepted, by the person here or by the password.
fn accepted(s: &mut SessionSnapshot, control: bool, by_password: bool) {
    s.phase = Phase::Negotiating;
    s.decision_deadline_ms = None;
    s.control_allowed = control;
    s.approval_in_window = false;
    s.password_possible = false;
    s.by_password = by_password;
}

/// Waits for the person here: whether they allow control, or how the request ended and
/// what to tell the viewer about it.
async fn approve(
    channel: &mut SignalingChannel,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    deadline: Instant,
) -> Result<bool, (Option<RejectReason>, SessionEnd)> {
    loop {
        match next(channel, commands, deadline).await {
            Incoming::Command(Some(SessionCommand::Respond {
                accept: true,
                allow_control,
            })) => return Ok(allow_control),
            Incoming::Command(
                Some(SessionCommand::Respond { accept: false, .. } | SessionCommand::End) | None,
            ) => return Err((Some(RejectReason::Declined), SessionEnd::Declined)),
            Incoming::Command(Some(_)) => {}
            Incoming::Signal(None | Some(SignalMessage::Bye { .. })) => {
                return Err((None, SessionEnd::Cancelled));
            }
            // The server ended the request (e.g. its own accept timeout).
            Incoming::Signal(Some(SignalMessage::Reject { reason })) => {
                return Err((None, SessionEnd::from_reject(reason)));
            }
            Incoming::Signal(Some(SignalMessage::Ended(end))) => return Err((None, end)),
            Incoming::Signal(Some(other)) => {
                tracing::debug!(kind = other.kind(), "ignoring message before approval");
            }
            Incoming::Deadline => return Err((Some(RejectReason::Timeout), SessionEnd::Timeout)),
        }
    }
}

/// Server: the reply to `session.accept` carries this device's ICE servers. `answer`: what
/// the person here decided meanwhile, if the request was still open (accept, control).
async fn ice_servers(
    channel: &mut SignalingChannel,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    answer: &mut Option<(bool, bool)>,
) -> Result<Vec<IceServer>, SessionEnd> {
    let deadline = Instant::now() + ICE_SERVERS_TIMEOUT;
    loop {
        match next(channel, commands, deadline).await {
            Incoming::Signal(Some(SignalMessage::IceServers(ice))) => return Ok(ice),
            Incoming::Signal(Some(SignalMessage::Ended(end))) => return Err(end),
            Incoming::Signal(Some(SignalMessage::Bye { .. })) => {
                return Err(SessionEnd::RemoteEnded);
            }
            Incoming::Signal(None) => return Err(SessionEnd::ConnectionLost),
            Incoming::Signal(Some(other)) => {
                tracing::debug!(kind = other.kind(), "ignoring message before the ICE servers");
            }
            Incoming::Command(Some(SessionCommand::End) | None) => {
                bye(channel, ByeReason::Ended).await;
                return Err(SessionEnd::LocalEnded);
            }
            Incoming::Command(Some(SessionCommand::Respond { accept, allow_control })) => {
                *answer = Some((accept, allow_control));
            }
            Incoming::Command(Some(_)) => {}
            Incoming::Deadline => {
                tracing::warn!("the server did not send the ICE servers; offering local addresses only");
                return Ok(Vec::new());
            }
        }
    }
}

async fn bye(channel: &SignalingChannel, reason: ByeReason) {
    let _ = channel.send(SignalMessage::Bye { reason }).await;
}

/// Messages from the capture pipeline thread to the session task.
enum MediaMsg {
    Stream(StreamInfo),
    Frame(EncodedFrame),
    Stats(PipelineStats),
    Ended(EndReason),
}

/// Pipeline output → session task. Never blocks the pipeline on frames: if the
/// session falls behind, frames are dropped up to the next keyframe.
struct SessionSink {
    tx: mpsc::Sender<MediaMsg>,
    skipping: bool,
    want_keyframe: Arc<AtomicBool>,
}

impl MediaSink for SessionSink {
    fn on_stream(&mut self, info: &StreamInfo) -> bool {
        self.tx
            .blocking_send(MediaMsg::Stream(info.clone()))
            .is_ok()
    }

    fn on_frame(&mut self, frame: &EncodedFrame) -> bool {
        if self.skipping && !frame.keyframe {
            return true;
        }
        match self.tx.try_send(MediaMsg::Frame(frame.clone())) {
            Ok(()) => {
                self.skipping = false;
                true
            }
            Err(TrySendError::Full(_)) => {
                // A dropped frame breaks the references of the following ones.
                self.skipping = true;
                self.want_keyframe.store(true, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Closed(_)) => false,
        }
    }

    fn on_stats(&mut self, stats: &PipelineStats) {
        let _ = self.tx.try_send(MediaMsg::Stats(stats.clone()));
    }

    fn on_ended(&mut self, reason: &EndReason) {
        let _ = self.tx.blocking_send(MediaMsg::Ended(reason.clone()));
    }
}

/// Mutable state of a streaming session.
struct Streaming {
    app: AppHandle,
    id: Uuid,
    peer: HostPeer,
    config: PipelineConfig,
    pipeline: Option<PipelineHandle>,
    media_tx: Option<mpsc::Sender<MediaMsg>>,
    want_keyframe: Arc<AtomicBool>,
    controller: BitrateController,
    stream: Option<StreamInfo>,
    net: NetStats,
    /// Ends the session at this time unless something happens first (server sessions
    /// may restart ICE instead).
    deadline: Option<(Instant, SessionEnd)>,
    /// Signaling to send after the current step: trickled candidates, offers.
    outbox: Vec<SignalMessage>,
    via_server: bool,
    /// Mouse and keyboard from the viewer.
    control: Control,
    /// Per-minute log line of how the sharing goes.
    summary: SummaryWindow,
    /// Copied text both ways; runs only while control is allowed and video flows.
    clipboard: Option<ClipboardSync>,
    /// Where the watcher puts what is copied here.
    copied_tx: mpsc::UnboundedSender<Copied>,
    /// The "share clipboard" setting when the session started.
    share_clipboard: bool,
    /// The viewer said in its hello that it shares copied text.
    viewer_shares_clipboard: bool,
    /// Files both ways; possible only while control is allowed and video flows.
    files: HostFiles,
    /// The "file transfer" setting when the session started.
    share_files: bool,
    /// The viewer said in its hello that it takes files.
    viewer_takes_files: bool,
    /// The viewer opened the `files` channel.
    files_open: bool,
    /// The monitors here, as last told to the viewer and the interface.
    monitors: Vec<MonitorInfo>,
    /// The one shown, by its place in `monitors`.
    monitor: Option<usize>,
    /// The viewer said in its hello that it can choose a monitor.
    viewer_picks_monitor: bool,
    /// Statistics reports until the monitors are listed again.
    monitors_due: u32,
    /// The WebRTC connection came up at least once.
    connected: bool,
    /// The request is still open: a password or the person here decides.
    gate: Option<Box<Gate>>,
    /// The viewer said in its hello that it can answer the password question.
    viewer_takes_password: bool,
}

impl Streaming {
    fn on_events(&mut self, events: Vec<PeerEvent>) -> Option<SessionEnd> {
        for event in events {
            match event {
                PeerEvent::Connected => {
                    self.connected = true;
                    self.deadline = None;
                    if self.gate.is_some() {
                        tracing::info!("viewer connected; waiting for the password or for the person here");
                    } else if let Some(end) = self.start_pipeline() {
                        return Some(end);
                    }
                }
                PeerEvent::Disconnected => {
                    self.control.release_all("the connection was interrupted");
                    self.deadline =
                        Some((Instant::now() + RECONNECT_GRACE, SessionEnd::ConnectionLost));
                }
                PeerEvent::Reconnected => self.deadline = None,
                PeerEvent::KeyframeRequest => {
                    if let Some(p) = &self.pipeline {
                        p.request_keyframe();
                    }
                }
                PeerEvent::Estimate(bps) => {
                    if let Some(bitrate) =
                        self.controller.on_estimate(bps, std::time::Instant::now())
                        && let Some(p) = &self.pipeline
                    {
                        tracing::debug!(estimate = bps, bitrate, "encoder bitrate adapted");
                        p.set_bitrate(bitrate);
                    }
                }
                PeerEvent::Stats(stats) => self.net = stats,
                PeerEvent::LocalCandidate(c) => {
                    if self.via_server {
                        tracing::info!(kind = c.kind, candidate = %c.candidate, "local candidate sent");
                        self.outbox.push(SignalMessage::Candidate(IceCandidate {
                            candidate: c.candidate,
                            sdp_mid: Some(c.mid),
                            sdp_m_line_index: Some(0),
                            username_fragment: Some(c.ufrag),
                        }));
                    }
                }
                PeerEvent::GatheringComplete => {
                    if self.via_server {
                        self.outbox.push(SignalMessage::CandidatesDone);
                    }
                }
                PeerEvent::InputOpen => {
                    if let Some(end) = self
                        .send_to_viewer(&HostMessage::hello(self.share_files))
                        .or_else(|| self.send_control_state())
                    {
                        return Some(end);
                    }
                }
                PeerEvent::Input(data) => {
                    let active = self.pipeline.is_some();
                    let reply = self.control.on_message(&data, active);
                    if let Some(hello) = reply.hello {
                        tracing::info!(app = %hello.app, features = ?hello.features, "viewer version");
                        self.viewer_shares_clipboard = hello.features.iter().any(|f| f == CLIPBOARD_FEATURE);
                        self.viewer_takes_files = hello.features.iter().any(|f| f == FILES_FEATURE);
                        let files_available = self.share_files && self.viewer_takes_files;
                        self.app.state::<SessionManager>().update(self.id, |s| {
                            s.peer_app_version = Some(hello.app);
                            s.files_available = files_available;
                        });
                        self.viewer_picks_monitor = hello.features.iter().any(|f| f == MONITORS_FEATURE);
                        self.viewer_takes_password = hello.features.iter().any(|f| f == PASSWORD_FEATURE);
                        self.update_clipboard();
                        if let Some(end) = self.update_files().or_else(|| self.send_monitors()).or_else(|| self.ask_password()) {
                            return Some(end);
                        }
                    }
                    if let Some(proof) = reply.proof
                        && let Some(end) = self.check_password(&proof)
                    {
                        return Some(end);
                    }
                    if let Some(index) = reply.monitor {
                        self.show_monitor(index, "the viewer");
                    }
                    if let Some(text) = reply.clipboard {
                        match &self.clipboard {
                            Some(clipboard) => clipboard.write(text),
                            None => tracing::debug!("clipboard text from the viewer ignored: sharing is off"),
                        }
                    }
                    if reply.notify_refused
                        && let Some(end) = self.send_to_viewer(&HostMessage::InputRefused)
                    {
                        return Some(end);
                    }
                }
                PeerEvent::InputClosed => self.control.release_all("the input channel closed"),
                PeerEvent::FilesOpen => {
                    self.files_open = true;
                    if let Some(end) = self.update_files() {
                        return Some(end);
                    }
                }
                PeerEvent::FilesText(data) => {
                    let out = self.files.on_text(&data);
                    if let Some(end) = self.send_files(out) {
                        return Some(end);
                    }
                }
                PeerEvent::FilesData(data) => {
                    let out = self.files.on_data(data);
                    if let Some(end) = self.send_files(out) {
                        return Some(end);
                    }
                }
                // Room on the channel again: the loop feeds it on its next turn.
                PeerEvent::FilesWritable => {}
                PeerEvent::FilesClosed => {
                    self.files_open = false;
                    self.files.close();
                    if let Some(end) = self.update_files() {
                        return Some(end);
                    }
                }
                PeerEvent::Closed => return Some(SessionEnd::RemoteEnded),
                // Video goes the other way.
                PeerEvent::Video(_) => {}
            }
        }
        None
    }

    /// Asks the viewer for the password while the request is open.
    fn ask_password(&mut self) -> Option<SessionEnd> {
        if !self.viewer_takes_password {
            return None;
        }
        let access = self.app.state::<PasswordAccess>();
        let question = self.gate.as_mut().filter(|g| g.refused.is_none())?.ask(&access);
        self.send_to_viewer(&question)
    }

    fn check_password(&mut self, proof: &str) -> Option<SessionEnd> {
        let proof = unhex(proof)?;
        let channel = self.app.state::<SessionManager>().channel(self.id);
        let checked = self.gate.as_mut()?.check(&self.app.state::<PasswordAccess>(), &proof, channel);
        match checked {
            Checked::Right => self.open_gate(true, true),
            Checked::Again(question) => self.send_to_viewer(&question),
            Checked::Refused => self.refuse(SessionEnd::WrongPassword),
            Checked::Ignored => None,
        }
    }

    /// The person here answered the request. Ignored once it was decided.
    fn respond(&mut self, accept: bool, control: bool) -> Option<SessionEnd> {
        if self.gate.as_ref().is_none_or(|g| g.refused.is_some()) {
            return None;
        }
        if accept { self.open_gate(control, false) } else { self.refuse(SessionEnd::Declined) }
    }

    /// The viewer may see this screen from now on (and control it with `control`).
    fn open_gate(&mut self, control: bool, by_password: bool) -> Option<SessionEnd> {
        self.gate = None;
        self.control.allowed = control;
        self.app.state::<SessionManager>().update(self.id, |s| accepted(s, control, by_password));
        if by_password {
            tracing::info!("the access password is right: the session starts");
            crate::app::indicator::open(&self.app);
        }
        let granted = if self.viewer_takes_password { self.send_to_viewer(&HostMessage::AccessGranted) } else { None };
        granted
            .or_else(|| self.send_control_state())
            .or_else(|| if self.connected { self.start_pipeline() } else { None })
    }

    /// Refuses the open request. A viewer that understands it is told why and leaves by
    /// itself; the session ends then, or shortly after.
    fn refuse(&mut self, end: SessionEnd) -> Option<SessionEnd> {
        let told = self.connected && self.viewer_takes_password;
        let gate = self.gate.as_mut().filter(|_| told);
        let Some(gate) = gate else { return Some(end) };
        let message = gate.refuse(end);
        // Nothing left to answer here, not even in the main window.
        self.app.state::<SessionManager>().update(self.id, |s| s.approval_in_window = true);
        self.send_to_viewer(&message)
    }

    /// The person here allowed or withdrew mouse and keyboard control.
    fn set_control(&mut self, allowed: bool) -> Option<SessionEnd> {
        if self.control.allowed == allowed || self.gate.is_some() {
            return None;
        }
        self.control.allowed = allowed;
        if !allowed {
            self.control.release_all("control was withdrawn");
        }
        self.app
            .state::<SessionManager>()
            .update(self.id, |s| s.control_allowed = allowed);
        self.update_clipboard();
        self.send_control_state().or_else(|| self.update_files())
    }

    /// Files can go both ways only while control is allowed, video flows, the setting
    /// is on, the viewer takes files and its channel is open.
    fn update_files(&mut self) -> Option<SessionEnd> {
        let want = self.share_files
            && self.viewer_takes_files
            && self.files_open
            && self.control.allowed
            && self.pipeline.is_some();
        let out = self.files.set_allowed(want);
        self.send_files(out)
    }

    /// Sends what file transfer produced on the `files` channel.
    fn send_files(&mut self, out: Vec<Out>) -> Option<SessionEnd> {
        for message in out {
            let (binary, bytes) = match &message {
                Out::Text(text) => (false, text.as_bytes()),
                Out::Data(data) => (true, data.as_slice()),
            };
            match self.peer.send_files_message(binary, bytes) {
                Ok((true, events)) => {
                    if let Some(end) = self.on_events(events) {
                        return Some(end);
                    }
                }
                Ok((false, events)) => {
                    tracing::debug!(binary, "not sent: the files channel is not ready");
                    if binary {
                        // A lost piece would corrupt the file: stop it.
                        let more = self.files.send_failed();
                        if let Some(end) = self.on_events(events).or_else(|| self.send_files(more)) {
                            return Some(end);
                        }
                        break;
                    }
                    if let Some(end) = self.on_events(events) {
                        return Some(end);
                    }
                }
                Err(e) => tracing::debug!("not sent on the files channel: {e}"),
            }
        }
        None
    }

    /// The file list for the interface here, when it changed.
    fn publish_files(&mut self) {
        if let Some(transfers) = self.files.take_update(std::time::Instant::now()) {
            self.app.state::<SessionManager>().emit_transfers(&TransfersUpdate { session_id: self.id, transfers });
        }
    }

    /// Starts or stops sharing copied text: only while control is allowed, video
    /// flows, the setting is on and the viewer shares too.
    fn update_clipboard(&mut self) {
        let want = self.share_clipboard
            && self.viewer_shares_clipboard
            && self.control.allowed
            && self.pipeline.is_some();
        if want == self.clipboard.is_some() {
            return;
        }
        if !want {
            self.clipboard = None;
            tracing::info!("clipboard sharing stopped");
            return;
        }
        let tx = self.copied_tx.clone();
        match ClipboardSync::start(move |copied| {
            let _ = tx.send(copied);
        }) {
            Ok(sync) => {
                self.clipboard = Some(sync);
                tracing::info!("clipboard sharing started");
            }
            Err(e) => tracing::warn!("cannot share the clipboard: {e}"),
        }
    }

    /// Something was copied here: text goes to the viewer while sharing is on.
    fn on_copied(&mut self, copied: Copied) -> Option<SessionEnd> {
        // Copies that were queued before sharing stopped are dropped.
        self.clipboard.as_ref()?;
        match copied {
            Copied::Text(text) => {
                let message = HostMessage::Clipboard { text };
                if message.to_json().len() > crate::input::protocol::MAX_CLIPBOARD_MESSAGE_BYTES {
                    tracing::info!("clipboard: the text copied here is too long to send");
                    return None;
                }
                self.send_to_viewer(&message)
            }
            Copied::TooLarge => None,
        }
    }

    /// Lists the monitors again; the viewer and the interface here hear of a change.
    fn update_monitors(&mut self) -> Option<SessionEnd> {
        self.monitors_due = MONITORS_EVERY_STATS;
        let mut monitors = match media::monitors() {
            Ok(list) => list,
            Err(e) => {
                tracing::debug!("cannot list the monitors: {e}");
                return None;
            }
        };
        monitors.truncate(MAX_MONITORS);
        let shown = self.stream.as_ref().map(|s| s.monitor.id.as_str());
        let monitor = shown.and_then(|id| monitors.iter().position(|m| m.id == id));
        if monitors == self.monitors && monitor == self.monitor {
            return None;
        }
        self.monitors = monitors;
        self.monitor = monitor;
        let list = self.shared_monitors();
        self.app.state::<SessionManager>().update(self.id, |s| {
            s.monitors = list;
            s.monitor = monitor;
        });
        self.send_monitors()
    }

    fn shared_monitors(&self) -> Vec<SharedMonitor> {
        self.monitors
            .iter()
            .map(|m| SharedMonitor { width: m.width, height: m.height, primary: m.is_primary })
            .collect()
    }

    fn send_monitors(&mut self) -> Option<SessionEnd> {
        if !self.viewer_picks_monitor || self.monitors.is_empty() {
            return None;
        }
        let message = HostMessage::Monitors { list: self.shared_monitors(), current: self.monitor };
        self.send_to_viewer(&message)
    }

    /// Shares another monitor from the list; the session goes on.
    fn show_monitor(&mut self, index: usize, who: &str) {
        let (Some(monitor), Some(pipeline)) = (self.monitors.get(index), &self.pipeline) else {
            return;
        };
        if self.monitor == Some(index) {
            return;
        }
        tracing::info!(monitor = %monitor.id, "another monitor was chosen by {who}");
        pipeline.set_monitor(monitor.id.clone());
        // A button held on the old monitor must not drag across to the new one.
        self.control.release_all("another monitor is shown");
    }

    /// Tells the viewer whether it may control this computer.
    fn send_control_state(&mut self) -> Option<SessionEnd> {
        self.send_to_viewer(&HostMessage::Control { allowed: self.control.allowed })
    }

    fn send_to_viewer(&mut self, message: &HostMessage) -> Option<SessionEnd> {
        match self.peer.send_input_message(&message.to_json()) {
            Ok((sent, events)) => {
                if !sent {
                    tracing::debug!(?message, "not sent: the input channel is not ready");
                }
                self.on_events(events)
            }
            Err(e) => {
                tracing::debug!(?message, "not sent: {e}");
                None
            }
        }
    }

    fn start_pipeline(&mut self) -> Option<SessionEnd> {
        let tx = self.media_tx.take()?;
        let sink = SessionSink {
            tx,
            skipping: false,
            want_keyframe: Arc::clone(&self.want_keyframe),
        };
        self.config.elevated = Elevated::connect();
        self.control.elevated = self.config.elevated.clone();
        match media::start(self.config.clone(), sink) {
            Ok(handle) => {
                tracing::info!("viewer connected; screen capture started");
                self.pipeline = Some(handle);
                self.deadline = None;
                let manager = self.app.state::<SessionManager>();
                manager.update(self.id, |s| {
                    s.phase = Phase::Active;
                    s.connected_at_ms = Some(now_ms());
                });
                self.update_clipboard();
                self.update_files()
            }
            Err(e) => Some(SessionEnd::error(e.to_string())),
        }
    }

    fn on_media(&mut self, msg: MediaMsg) -> Option<SessionEnd> {
        match msg {
            MediaMsg::Frame(frame) => match self.peer.write_frame(frame) {
                Ok(events) => self.on_events(events),
                Err(e) => {
                    tracing::debug!("frame not sent: {e}");
                    None
                }
            },
            MediaMsg::Stream(info) => {
                // `Auto` lets the network decide up to the "quality" level.
                let quality = match self.config.quality {
                    VideoQuality::Auto => VideoQuality::Quality,
                    q => q,
                };
                let ceiling = target_bitrate(info.width, info.height, info.fps, quality);
                self.controller.set_ceiling(ceiling);
                if let Err(e) = self.peer.set_desired_bitrate(ceiling) {
                    tracing::debug!("cannot update the desired bitrate: {e}");
                }
                // A rebuilt encoder starts from its default bitrate; restore the adapted one.
                if let Some(p) = &self.pipeline {
                    p.set_bitrate(self.controller.current());
                }
                tracing::info!(
                    width = info.width,
                    height = info.height,
                    ceiling,
                    "sharing stream configured"
                );
                let m = &info.monitor;
                self.control.state.set_monitor(Rect { x: m.x, y: m.y, width: m.width, height: m.height });
                self.stream = Some(info);
                self.update_monitors()
            }
            MediaMsg::Stats(stats) => {
                self.publish_stats(&stats);
                if let Some(m) = self.summary.add(&stats, &self.net) {
                    tracing::info!(
                        fps_avg = format_args!("{:.1}", m.fps_avg),
                        fps_min = format_args!("{:.0}", m.fps_min),
                        bitrate_kbps = m.bitrate_kbps_avg,
                        encode_ms_max = format_args!("{:.0}", m.latency_ms_max),
                        cpu_avg = format_args!("{:.1}", m.cpu_avg),
                        cpu_max = format_args!("{:.1}", m.cpu_max),
                        memory_mb = m.memory_mb,
                        rtt_ms = ?m.rtt_ms_avg.map(|r| r.round()),
                        loss_max = ?m.loss_percent_max,
                        path = ?self.net.path,
                        "sharing: last minute"
                    );
                }
                self.monitors_due = self.monitors_due.saturating_sub(1);
                if self.monitors_due == 0 { self.update_monitors() } else { None }
            }
            MediaMsg::Ended(reason) => Some(match reason {
                EndReason::MonitorDisconnected => SessionEnd::DisplayDisconnected,
                EndReason::Error(message) => SessionEnd::error(message),
                EndReason::Stopped | EndReason::SinkClosed => SessionEnd::LocalEnded,
            }),
        }
    }

    fn publish_stats(&self, stats: &PipelineStats) {
        let (encoder, hardware) = self
            .stream
            .as_ref()
            .map(|s| (s.encoder.name.clone(), s.encoder.hardware))
            .unwrap_or_default();
        let manager = self.app.state::<SessionManager>();
        manager.emit_host_stats(&HostStats {
            session_id: self.id,
            fps: stats.encode_fps,
            bitrate_kbps: stats.bitrate_kbps,
            target_kbps: self.controller.current() / 1000,
            estimate_kbps: self.net.estimate_bps.map(|b| (b / 1000) as u32),
            rtt_ms: self.net.rtt_ms,
            loss_percent: self.net.loss_percent,
            width: stats.width,
            height: stats.height,
            encoder,
            hardware,
            cpu_percent: stats.cpu_percent,
            path: self.net.path.clone(),
        });
    }
}

async fn stream(
    app: &AppHandle,
    id: Uuid,
    mut channel: SignalingChannel,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    ice: &[IceServer],
    accepted_at: Instant,
    access: Access,
) -> SessionEnd {
    let via_server = channel.via_server();
    let lan_ips: Vec<IpAddr> = NetworkStatus::detect()
        .lan_addresses
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect();
    let options = PeerOptions {
        relay_only: via_server && super::env_flag(super::HOST_RELAY_ONLY_ENV),
    };
    if via_server {
        tracing::info!(
            ice_servers = ?ice,
            "ICE servers for this session"
        );
    }
    let (mut peer, offer, mut inputs) =
        match HostPeer::new(&lan_ips, INITIAL_BITRATE, options).await {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("cannot create the WebRTC peer: {e}");
                channel
                    .close_with(SignalMessage::Bye {
                        reason: ByeReason::Error,
                    })
                    .await;
                return SessionEnd::error(e.to_string());
            }
        };
    if via_server {
        peer.start_gathering(ice);
    }
    // The verification code is derived from the first offer (an ICE restart keeps the
    // same DTLS certificate, so the code stays the same).
    let first_offer = offer.clone();
    if channel
        .send(SignalMessage::Offer { sdp: offer })
        .await
        .is_err()
    {
        return SessionEnd::ConnectionLost;
    }

    let (config, share_clipboard, share_files) = match sync::read(&app.state::<AppState>().settings) {
        Ok(s) => (
            PipelineConfig {
                monitor_id: None,
                fps: s.max_fps,
                quality: s.video_quality,
                elevated: Elevated::default(),
            },
            s.share_clipboard,
            s.share_files,
        ),
        Err(e) => return SessionEnd::error(e.to_string()),
    };
    let received_dir = match crate::files::received_dir(app) {
        Ok(dir) => Some(dir),
        Err(e) => {
            tracing::warn!("files from the viewer cannot be saved: {e}");
            None
        }
    };
    let (files, mut saved_rx) = HostFiles::new(received_dir);
    let (media_tx, mut media_rx) = mpsc::channel::<MediaMsg>(MEDIA_QUEUE);
    let (copied_tx, mut copied_rx) = mpsc::unbounded_channel::<Copied>();
    let (allow_control, gate) = match access {
        Access::Granted { control } => (control, None),
        Access::Open(gate) => (false, Some(gate)),
    };
    let mut s = Streaming {
        app: app.clone(),
        id,
        peer,
        config,
        pipeline: None,
        media_tx: Some(media_tx),
        want_keyframe: Arc::new(AtomicBool::new(false)),
        controller: BitrateController::new(INITIAL_BITRATE, MAX_BITRATE_BPS),
        stream: None,
        net: NetStats::default(),
        deadline: Some((
            Instant::now() + ANSWER_TIMEOUT,
            SessionEnd::ViewerNoResponse,
        )),
        outbox: Vec::new(),
        via_server,
        control: Control::new(allow_control),
        summary: SummaryWindow::default(),
        clipboard: None,
        copied_tx,
        share_clipboard,
        viewer_shares_clipboard: false,
        files,
        share_files,
        viewer_takes_files: false,
        files_open: false,
        monitors: Vec::new(),
        monitor: None,
        viewer_picks_monitor: false,
        monitors_due: MONITORS_EVERY_STATS,
        connected: false,
        gate,
        viewer_takes_password: false,
    };
    let mut answered = false;
    // Viewer candidates that arrived before its answer (server only).
    let mut early_candidates: Vec<String> = Vec::new();
    // The end was decided by the other side or the server: nothing to tell them.
    let mut ended_remotely = false;
    let far_future = Duration::from_secs(24 * 3600);
    let negotiation_end = accepted_at + NEGOTIATION_BUDGET;
    let mut restarts_left = if via_server { MAX_RESTARTS } else { 0 };
    // TURN credential renewal (server only).
    let server_session = channel.server_session().map(str::to_string);
    let mut renew_at = renewal_time(ice, HOST_RENEW_DELAY);
    let mut renewal: Option<tokio::task::JoinHandle<Result<IceServerList, String>>> = None;

    let end = loop {
        if s.want_keyframe.swap(false, Ordering::Relaxed)
            && let Some(p) = &s.pipeline
        {
            p.request_keyframe();
        }
        if !flush(&channel, &mut s.outbox).await {
            ended_remotely = true;
            break SessionEnd::ConnectionLost;
        }
        s.publish_files();
        let can_send_file = s.files.is_sending() && s.peer.files_writable();
        let files_due = s.files.update_due().map(Instant::from_std);
        let peer_deadline = Instant::from_std(s.peer.deadline());
        let has_deadline = s.deadline.is_some();
        let phase_deadline = s
            .deadline
            .as_ref()
            .map(|(t, _)| *t)
            .unwrap_or_else(|| Instant::now() + far_future);
        let gate_due = s.gate.as_ref().map(|g| g.deadline);
        let renew_due = renew_at.unwrap_or_else(|| Instant::now() + far_future);
        let can_renew = renew_at.is_some() && renewal.is_none() && server_session.is_some();

        let outcome = tokio::select! {
            biased;
            command = commands.recv() => match command {
                Some(SessionCommand::End) | None => Some(SessionEnd::LocalEnded),
                Some(SessionCommand::Respond { accept, allow_control }) => s.respond(accept, allow_control),
                Some(SessionCommand::SetControl(allowed)) => s.set_control(allowed),
                Some(SessionCommand::SetMonitor(index)) => {
                    s.show_monitor(index, "the person here");
                    None
                }
                Some(SessionCommand::SendFiles(paths)) => {
                    let out = s.files.send(paths);
                    s.send_files(out)
                }
                Some(SessionCommand::CancelFile(key)) => {
                    let out = s.files.cancel(&key);
                    s.send_files(out)
                }
                Some(_) => None,
            },
            message = channel.recv() => match message {
                Some(SignalMessage::Answer { sdp }) if !answered => {
                    answered = true;
                    let candidates = candidate_summary(&sdp);
                    tracing::info!(count = candidates.len(), ?candidates, "viewer answer received");
                    publish_verification_code(app, id, &first_offer, &sdp);
                    let now = Instant::now();
                    s.deadline = Some(if s.connected {
                        // A restart of a session that was already connected.
                        (now + ATTEMPT_TIMEOUT, SessionEnd::ConnectionLost)
                    } else if via_server {
                        ((now + ATTEMPT_TIMEOUT).min(negotiation_end), SessionEnd::NoDirectPath)
                    } else {
                        (now + CONNECT_TIMEOUT, SessionEnd::NoDirectPath)
                    });
                    match s.peer.accept_answer(&sdp) {
                        Ok(events) => s.on_events(events).or_else(|| {
                            add_candidates(&mut s, early_candidates.drain(..))
                        }),
                        Err(e) => Some(SessionEnd::error(e.to_string())),
                    }
                }
                Some(SignalMessage::Candidate(c)) => {
                    tracing::info!(candidate = ?candidate_summary(&c.candidate), answered, "viewer candidate received");
                    if answered {
                        add_candidates(&mut s, std::iter::once(c.candidate))
                    } else {
                        early_candidates.push(c.candidate);
                        None
                    }
                }
                Some(SignalMessage::CandidatesDone) => {
                    tracing::info!("the viewer finished gathering candidates");
                    None
                }
                Some(SignalMessage::Bye { .. }) => {
                    ended_remotely = true;
                    // A refused viewer leaves; the reason stays.
                    Some(s.gate.as_mut().and_then(|g| g.refused.take()).unwrap_or(SessionEnd::RemoteEnded))
                }
                Some(SignalMessage::Ended(end)) => {
                    ended_remotely = true;
                    Some(end)
                }
                None => {
                    ended_remotely = true;
                    Some(SessionEnd::ConnectionLost)
                }
                Some(other) => {
                    tracing::debug!(kind = other.kind(), "ignoring message during the session");
                    None
                }
            },
            Some(input) = inputs.recv() => match s.peer.handle_input(input) {
                Ok(events) => s.on_events(events),
                Err(e) => Some(SessionEnd::error(e.to_string())),
            },
            _ = tokio::time::sleep_until(peer_deadline) => match s.peer.handle_timeout() {
                Ok(events) => s.on_events(events),
                Err(e) => Some(SessionEnd::error(e.to_string())),
            },
            Some(msg) = media_rx.recv() => s.on_media(msg),
            Some(copied) = copied_rx.recv() => s.on_copied(copied),
            Some(saved) = saved_rx.recv() => {
                let out = s.files.on_saved(saved);
                s.send_files(out)
            }
            chunk = s.files.next_chunk(), if can_send_file => {
                let out = s.files.on_chunk(chunk);
                s.send_files(out)
            }
            _ = tokio::time::sleep_until(files_due.unwrap_or_else(|| Instant::now() + far_future)), if files_due.is_some() => None,
            _ = tokio::time::sleep_until(phase_deadline), if has_deadline => {
                let Some((_, end)) = s.deadline.take() else { continue };
                let now = Instant::now();
                let connected_before = s.connected;
                let retryable = matches!(end, SessionEnd::NoDirectPath | SessionEnd::ConnectionLost);
                let time_left = connected_before || now + RESTART_MIN_LEFT <= negotiation_end;
                if retryable && restarts_left > 0 && time_left {
                    restarts_left -= 1;
                    tracing::info!(
                        attempt = MAX_RESTARTS - restarts_left,
                        of = MAX_RESTARTS,
                        reason = ?end,
                        "ICE restart"
                    );
                    restart(&mut s, false, &mut answered, &mut early_candidates)
                } else {
                    Some(end)
                }
            }
            _ = tokio::time::sleep_until(gate_due.unwrap_or_else(|| Instant::now() + far_future)), if gate_due.is_some() => {
                match s.gate.as_mut().and_then(|g| g.refused.take()) {
                    Some(end) => Some(end),
                    None => s.refuse(SessionEnd::Timeout),
                }
            }
            _ = tokio::time::sleep_until(renew_due), if can_renew => {
                renew_at = None;
                let app = app.clone();
                let session = server_session.clone().unwrap_or_default();
                renewal = Some(tokio::spawn(async move {
                    app.state::<ServerService>().ice_servers(&session).await
                }));
                None
            }
            result = async {
                match renewal.as_mut() {
                    Some(task) => task.await,
                    None => std::future::pending().await,
                }
            } => {
                renewal = None;
                match result {
                    Ok(Ok(list)) => {
                        tracing::info!(ice_servers = ?list.ice_servers, "TURN credentials renewed");
                        s.peer.update_ice_servers(&list.ice_servers);
                        renew_at = renewal_time(&list.ice_servers, HOST_RENEW_DELAY);
                        if s.peer.is_relayed() {
                            tracing::info!("the connection runs through a relay: ICE restart with new relays");
                            restart(&mut s, true, &mut answered, &mut early_candidates)
                        } else {
                            None
                        }
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("cannot renew the TURN credentials: {e}");
                        renew_at = Some(Instant::now() + RENEW_RETRY);
                        None
                    }
                    Err(e) => {
                        tracing::warn!("TURN renewal task failed: {e}");
                        renew_at = Some(Instant::now() + RENEW_RETRY);
                        None
                    }
                }
            }
        };
        if let Some(end) = outcome {
            break end;
        }
    };

    // Teardown: let go of any held keys first, tell the viewer (if we are the ones
    // ending), close DTLS, release the relays, stop capture.
    s.control.release_all("the session ended");
    s.clipboard = None;
    s.files.close();
    s.publish_files();
    s.peer.close();
    if let Some(pipeline) = s.pipeline.take() {
        let _ = tokio::task::spawn_blocking(move || pipeline.stop()).await;
        tracing::info!("screen capture stopped");
    }
    // Every exit is reported, so the other side and the server stop at once instead of
    // waiting for a timeout.
    if !ended_remotely && !matches!(end, SessionEnd::RemoteEnded) {
        let reason = match &end {
            SessionEnd::LocalEnded | SessionEnd::Declined | SessionEnd::Timeout | SessionEnd::WrongPassword => ByeReason::Ended,
            _ => ByeReason::Error,
        };
        channel.close_with(SignalMessage::Bye { reason }).await;
    }
    end
}

/// Puts the verification code into the session snapshot (once; restarts keep it).
pub(super) fn publish_verification_code(app: &AppHandle, id: Uuid, offer: &str, answer: &str) {
    let Some(code) = crate::security::verification_code(offer, answer) else {
        tracing::warn!("no verification code: the offer or the answer has no DTLS fingerprint");
        return;
    };
    let manager = app.state::<SessionManager>();
    manager.set_channel(id, crate::security::channel_id(offer, answer));
    let mut changed = false;
    manager.update(id, |s| {
        changed = s.verification_code.as_deref() != Some(code.as_str());
        s.verification_code = Some(code.clone());
    });
    if changed {
        tracing::info!(%code, "verification code");
    }
}

/// Sends queued signaling. False when the channel is gone.
async fn flush(channel: &SignalingChannel, outbox: &mut Vec<SignalMessage>) -> bool {
    for message in std::mem::take(outbox) {
        if channel.send(message).await.is_err() {
            return false;
        }
    }
    true
}

/// ICE restart: a new offer (sent from the outbox) and a fresh wait for the answer.
fn restart(
    s: &mut Streaming,
    fresh_relays: bool,
    answered: &mut bool,
    early_candidates: &mut Vec<String>,
) -> Option<SessionEnd> {
    match s.peer.restart(fresh_relays) {
        Ok((offer, events)) => {
            s.outbox.push(SignalMessage::Offer { sdp: offer });
            *answered = false;
            early_candidates.clear();
            s.deadline = Some((
                Instant::now() + RESTART_ANSWER_TIMEOUT,
                SessionEnd::ViewerNoResponse,
            ));
            s.on_events(events)
        }
        Err(e) => Some(SessionEnd::error(e.to_string())),
    }
}

/// When to renew TURN credentials: at 80 % of their remaining lifetime, plus `delay`.
pub(super) fn renewal_time(ice: &[IceServer], delay: Duration) -> Option<Instant> {
    let expiry = crate::server::protocol::credential_expiry(ice)?;
    let now = u64::try_from(now_ms() / 1000).ok()?;
    let ttl = expiry.checked_sub(now)?;
    if ttl < 120 {
        return None;
    }
    Some(Instant::now() + Duration::from_secs(ttl * 8 / 10) + delay)
}

/// `typ address:port` for every ICE candidate in an SDP or a single candidate line, for
/// the log: it shows which paths the viewer offered when a connection does not come up.
pub(super) fn candidate_summary(sdp: &str) -> Vec<String> {
    sdp.lines()
        .filter_map(|line| {
            let line = line.trim();
            let body = line.strip_prefix("a=").unwrap_or(line);
            let fields: Vec<&str> = body.strip_prefix("candidate:")?.split_whitespace().collect();
            // foundation component transport priority address port "typ" type ...
            let (address, port, kind) = (fields.get(4)?, fields.get(5)?, fields.get(7)?);
            Some(format!("{kind} {address}:{port}"))
        })
        .collect()
}

/// Feeds trickled viewer candidates to the peer.
fn add_candidates(s: &mut Streaming, lines: impl Iterator<Item = String>) -> Option<SessionEnd> {
    for line in lines {
        match s.peer.add_remote_candidate(&line) {
            Ok(events) => {
                if let Some(end) = s.on_events(events) {
                    return Some(end);
                }
            }
            Err(e) => return Some(SessionEnd::error(e.to_string())),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::candidate_summary;

    #[test]
    fn candidate_summary_lists_type_and_address() {
        let sdp = "v=0\r\n\
            a=candidate:1 1 udp 2122260223 192.168.1.5 54400 typ host generation 0\r\n\
            a=candidate:2 1 udp 1686052607 203.0.113.7 54400 typ srflx raddr 192.168.1.5 rport 54400\r\n\
            a=candidate:3 1 udp 41885439 93.184.216.34 61000 typ relay raddr 203.0.113.7 rport 54400\r\n\
            a=end-of-candidates\r\n";
        assert_eq!(
            candidate_summary(sdp),
            ["host 192.168.1.5:54400", "srflx 203.0.113.7:54400", "relay 93.184.216.34:61000"]
        );
        // A trickled candidate arrives without the `a=` prefix.
        assert_eq!(
            candidate_summary("candidate:3 1 udp 41885439 93.184.216.34 61000 typ relay"),
            ["relay 93.184.216.34:61000"]
        );
        assert!(candidate_summary("a=candidate:broken").is_empty());
    }
}
