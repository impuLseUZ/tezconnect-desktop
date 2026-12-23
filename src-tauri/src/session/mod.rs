//! Remote sessions: one at a time, either as **host** (this screen is shared after the
//! person here accepts) or as **viewer** (this computer watches another one).
//!
//! Each session runs as one async task (`host::run`, `viewer::run`) that owns its
//! signaling channel and, on the host, the WebRTC peer and the capture pipeline. The
//! [`SessionManager`] only keeps the current [`SessionSnapshot`], forwards commands from
//! the UI to the task, publishes changes as `session://changed` and records history.

mod control;
mod files;
pub(crate) mod gate;
pub mod host;
mod summary;
pub mod listener;
pub mod viewer;

use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::device::RemoteId;
use crate::error::{AppError, AppResult};
use crate::server::protocol::{ConnectionType, IceCandidate, IceServer};
use crate::signaling::RejectReason;
use crate::signaling::discovery::Discovery;
use crate::state::AppState;
use crate::storage::history::{HistoryEntry, SessionDirection, SessionOutcome};
use crate::utils::sync;
use crate::utils::time::now_ms;

pub const CHANGED_EVENT: &str = "session://changed";
pub const HOST_STATS_EVENT: &str = "session://host-stats";
/// Viewer: a candidate the host trickled through the server.
pub const REMOTE_CANDIDATE_EVENT: &str = "session://remote-candidate";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    /// This computer shares its screen.
    Host,
    /// This computer views another one.
    Viewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Viewer: looking the ID up on the LAN.
    Resolving,
    /// Viewer: opening the signaling connection.
    Connecting,
    /// Viewer: waiting for the person at the host. Host: waiting for the person here.
    AwaitingApproval,
    /// Accepted; WebRTC is being set up.
    Negotiating,
    /// Video is flowing.
    Active,
    Ended,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInfo {
    pub remote_id: Option<RemoteId>,
    pub name: Option<String>,
    /// IP address (and port for the signaling connection).
    pub address: Option<String>,
}

/// Why a session ended. Shown to the user and mapped to a history outcome.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SessionEnd {
    /// The user on this computer ended it.
    LocalEnded,
    /// The other side ended it.
    RemoteEnded,
    /// The person at the host declined.
    Declined,
    /// The access password was wrong too often.
    WrongPassword,
    /// No decision within the approval time.
    Timeout,
    /// The host already had a session or request.
    Busy,
    /// The device at that address has a different ID.
    WrongId,
    /// The other side runs an incompatible NexDesk version.
    Incompatible,
    /// Viewer: the other computer's version is too old for the server.
    PeerOutdated,
    /// The viewer withdrew the request before it was accepted.
    Cancelled,
    /// No device with that ID answered on the LAN.
    NotFound,
    /// The device was found but could not be reached.
    Unreachable,
    /// The connection broke.
    ConnectionLost,
    /// ICE/DTLS never connected (different networks, firewall).
    NoDirectPath,
    /// Host: the viewer accepted but never answered the offer.
    ViewerNoResponse,
    /// Viewer: the host accepted but never sent an offer.
    NoOffer,
    /// Viewer: the host stopped with an error before video started.
    HostStartFailed,
    /// Viewer: this window could not create its side of the connection.
    AnswerFailed,
    /// Host: the shared display was disconnected or switched off.
    DisplayDisconnected,
    /// Viewer: LAN discovery is not running, so IDs cannot be looked up.
    DiscoveryUnavailable,
    /// Viewer: no computer with this ID is online (server and LAN).
    Offline,
    /// The host turned incoming connections off.
    IncomingDisabled,
    /// Viewer: too many requests in a short time; the server asks to wait.
    RateLimited,
    /// Viewer: this computer already has the most sessions the server allows.
    TooManySessions,
    /// The server ended the session (24-hour limit, administrator, device removed).
    Terminated,
    /// Anything unexpected; `message` is technical English text (also logged).
    Error { message: String },
}

impl SessionEnd {
    pub fn from_reject(reason: RejectReason) -> Self {
        match reason {
            RejectReason::Declined => SessionEnd::Declined,
            RejectReason::Timeout => SessionEnd::Timeout,
            RejectReason::Busy => SessionEnd::Busy,
            RejectReason::WrongId => SessionEnd::WrongId,
            RejectReason::Incompatible => SessionEnd::Incompatible,
            RejectReason::Disabled => SessionEnd::IncomingDisabled,
            RejectReason::BadRequest => SessionEnd::Error {
                message: "the other computer refused the request".into(),
            },
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        SessionEnd::Error {
            message: message.into(),
        }
    }

    /// History outcome. `was_active` = video had started.
    pub fn outcome(&self, was_active: bool) -> SessionOutcome {
        match self {
            SessionEnd::LocalEnded | SessionEnd::RemoteEnded if was_active => {
                SessionOutcome::Completed
            }
            SessionEnd::LocalEnded
            | SessionEnd::RemoteEnded
            | SessionEnd::Cancelled
            | SessionEnd::Timeout => SessionOutcome::Cancelled,
            SessionEnd::Declined
            | SessionEnd::WrongPassword
            | SessionEnd::Busy
            | SessionEnd::WrongId
            | SessionEnd::Incompatible
            | SessionEnd::PeerOutdated
            | SessionEnd::IncomingDisabled => SessionOutcome::Rejected,
            SessionEnd::ConnectionLost
            | SessionEnd::DisplayDisconnected
            | SessionEnd::Terminated
                if was_active =>
            {
                SessionOutcome::Interrupted
            }
            SessionEnd::ConnectionLost
            | SessionEnd::DisplayDisconnected
            | SessionEnd::NoDirectPath
            | SessionEnd::ViewerNoResponse
            | SessionEnd::NoOffer
            | SessionEnd::HostStartFailed
            | SessionEnd::AnswerFailed
            | SessionEnd::DiscoveryUnavailable
            | SessionEnd::Offline
            | SessionEnd::RateLimited
            | SessionEnd::TooManySessions
            | SessionEnd::Terminated
            | SessionEnd::NotFound
            | SessionEnd::Unreachable
            | SessionEnd::Error { .. } => SessionOutcome::Failed,
        }
    }

    fn history_error(&self) -> Option<String> {
        match self {
            SessionEnd::Error { message } => Some(message.clone()),
            _ => None,
        }
    }
}

/// Everything the UI needs to render the current session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub id: Uuid,
    pub role: Role,
    pub phase: Phase,
    pub peer: PeerInfo,
    pub created_at_ms: i64,
    pub connected_at_ms: Option<i64>,
    /// Host, while awaiting approval: when the request is declined automatically.
    pub decision_deadline_ms: Option<i64>,
    /// Viewer, while negotiating: the host's WebRTC offer for the WebView to answer.
    pub offer_sdp: Option<String>,
    /// Viewer: counts the host's offers; a new one (ICE restart) needs a new answer.
    pub offer_revision: u32,
    /// Viewer, test switch: only relayed paths (`iceTransportPolicy: "relay"`).
    pub relay_only: bool,
    /// Whether the session runs through the Tez Connect server (otherwise the LAN).
    pub via_server: bool,
    /// Viewer, through the server: STUN/TURN servers for the WebView's connection.
    /// Holds short-lived TURN credentials; cleared when the session ends.
    pub ice_servers: Option<Vec<IceServer>>,
    /// Host: whether the viewer may use this computer's mouse and keyboard.
    pub control_allowed: bool,
    /// Six digits both people can compare ("482 913"); known once the offer was answered.
    pub verification_code: Option<String>,
    /// Host: the request is shown in its own always-on-top window.
    pub approval_in_window: bool,
    /// Host, while awaiting approval: the viewer can also enter the access password.
    pub password_possible: bool,
    /// Host: the access password opened this session; nobody here accepted it.
    pub by_password: bool,
    /// Host: the viewer's Tez Connect version from its hello on the input channel;
    /// `None` until it arrives (versions before 0.2.0 send none).
    pub peer_app_version: Option<String>,
    /// Host: files can go both ways while control is allowed (this computer's setting
    /// is on and the viewer takes files).
    pub files_available: bool,
    /// Host: the monitors here, while the screen is shared.
    pub monitors: Vec<crate::input::SharedMonitor>,
    /// Host: which of `monitors` is shown.
    pub monitor: Option<usize>,
    pub end: Option<SessionEnd>,
}

/// Host-side figures, published every second while the screen is shared.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStats {
    pub session_id: Uuid,
    pub fps: f32,
    pub bitrate_kbps: u32,
    pub target_kbps: u32,
    pub estimate_kbps: Option<u32>,
    pub rtt_ms: Option<f32>,
    pub loss_percent: Option<f32>,
    pub width: u32,
    pub height: u32,
    pub encoder: String,
    pub hardware: bool,
    pub cpu_percent: f32,
    pub path: Option<String>,
}

/// An ICE candidate as the WebView's `RTCIceCandidateInit` names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebCandidate {
    pub candidate: String,
    #[serde(default)]
    pub sdp_mid: Option<String>,
    #[serde(default)]
    pub sdp_m_line_index: Option<u32>,
    #[serde(default)]
    pub username_fragment: Option<String>,
}

impl From<IceCandidate> for WebCandidate {
    fn from(c: IceCandidate) -> Self {
        Self {
            candidate: c.candidate,
            sdp_mid: c.sdp_mid,
            sdp_m_line_index: c.sdp_m_line_index,
            username_fragment: c.username_fragment,
        }
    }
}

impl From<WebCandidate> for IceCandidate {
    fn from(c: WebCandidate) -> Self {
        Self {
            candidate: c.candidate,
            sdp_mid: c.sdp_mid,
            sdp_m_line_index: c.sdp_m_line_index,
            username_fragment: c.username_fragment,
        }
    }
}

/// Payload of [`REMOTE_CANDIDATE_EVENT`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCandidate {
    pub session_id: Uuid,
    pub candidate: WebCandidate,
}

/// What the WebView reports about its `RTCPeerConnection`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ViewerReport {
    Connected {
        /// Direct or through a TURN relay, from the WebView's selected candidate pair.
        #[serde(default)]
        connection_type: ConnectionType,
    },
    Failed {
        reason: ViewerFailure,
        /// Technical detail for the log.
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewerFailure {
    /// ICE never connected.
    NoDirectPath,
    /// The connection was up and broke.
    ConnectionLost,
    /// Applying the offer or creating the answer failed.
    Setup,
    /// The host refused: the person there declined, …
    Declined,
    /// … nobody answered in time, …
    Timeout,
    /// … or the access password was wrong too often.
    WrongPassword,
}

/// UI → session task.
#[derive(Debug)]
pub enum SessionCommand {
    /// Host: the person here accepted or declined, and whether mouse and keyboard
    /// control is allowed.
    Respond { accept: bool, allow_control: bool },
    /// Host: allow or withdraw mouse and keyboard control during the session.
    SetControl(bool),
    /// Host: share another monitor (its place in the snapshot's `monitors`).
    SetMonitor(usize),
    /// Host: files the person here picked to send to the viewer.
    SendFiles(Vec<std::path::PathBuf>),
    /// Host: stop sending or receiving a file (its `Transfer::key`).
    CancelFile(String),
    /// Viewer: the WebView's answer to the offer.
    Answer(String),
    /// Viewer: a candidate the WebView gathered (trickled to the host via the server).
    Candidate(IceCandidate),
    /// Viewer: the WebView finished gathering.
    CandidatesDone,
    /// Viewer: result of renewing the TURN credentials (from a background task).
    IceServersRenewed(Result<Vec<IceServer>, String>),
    Viewer(ViewerReport),
    End,
}

/// State of the LAN listener and mDNS advertisement.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanService {
    /// Port the signaling listener accepted on; `None` if it is not running.
    pub port: Option<u16>,
    /// Whether this device is advertised for discovery by ID.
    pub discoverable: bool,
    pub error: Option<String>,
    /// Other computers on the LAN that use this computer's ID (copied data).
    pub duplicate_id_at: Vec<String>,
}

struct Active {
    snapshot: SessionSnapshot,
    /// Names the encrypted connection ([`crate::security::channel_id`]), once known.
    channel: Option<[u8; 32]>,
    commands: mpsc::UnboundedSender<SessionCommand>,
}

#[derive(Default)]
struct Inner {
    active: Option<Active>,
    /// The last finished session, kept so the UI can show how it ended.
    last: Option<SessionSnapshot>,
}

pub struct SessionManager {
    app: AppHandle,
    inner: Mutex<Inner>,
    lan: RwLock<LanService>,
    discovery: RwLock<Option<Arc<Discovery>>>,
}

impl SessionManager {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            inner: Mutex::new(Inner::default()),
            lan: RwLock::new(LanService::default()),
            discovery: RwLock::new(None),
        }
    }

    pub fn current(&self) -> AppResult<Option<SessionSnapshot>> {
        let inner = sync::lock(&self.inner)?;
        Ok(inner
            .active
            .as_ref()
            .map(|a| a.snapshot.clone())
            .or_else(|| inner.last.clone()))
    }

    pub fn lan(&self) -> LanService {
        sync::read(&self.lan).map(|l| l.clone()).unwrap_or_default()
    }

    pub(crate) fn set_lan(&self, lan: LanService) {
        if let Ok(mut guard) = sync::write(&self.lan) {
            *guard = lan;
        }
    }

    pub fn discovery(&self) -> Option<Arc<Discovery>> {
        sync::read(&self.discovery).ok().and_then(|d| d.clone())
    }

    pub(crate) fn set_discovery(&self, discovery: Arc<Discovery>) {
        if let Ok(mut guard) = sync::write(&self.discovery) {
            *guard = Some(discovery);
        }
    }

    /// Re-advertises this device, e.g. after the computer name changed.
    pub fn refresh_advertisement(&self) {
        let (Some(discovery), Some(port)) = (self.discovery(), self.lan().port) else {
            return;
        };
        let state = self.app.state::<AppState>();
        let name = local_name(&state);
        if let Err(e) = discovery.advertise(state.remote_id(), &name, port) {
            tracing::warn!("cannot update the LAN advertisement: {e}");
        }
    }

    /// Registers a new session. `None` = another session is in progress.
    pub(crate) fn begin(
        &self,
        role: Role,
        phase: Phase,
        peer: PeerInfo,
        commands: mpsc::UnboundedSender<SessionCommand>,
    ) -> AppResult<Option<SessionSnapshot>> {
        let mut inner = sync::lock(&self.inner)?;
        if inner.active.is_some() {
            return Ok(None);
        }
        let snapshot = SessionSnapshot {
            id: Uuid::new_v4(),
            role,
            phase,
            peer,
            created_at_ms: now_ms(),
            connected_at_ms: None,
            decision_deadline_ms: None,
            offer_sdp: None,
            offer_revision: 0,
            relay_only: false,
            via_server: false,
            ice_servers: None,
            control_allowed: false,
            verification_code: None,
            approval_in_window: false,
            password_possible: false,
            by_password: false,
            peer_app_version: None,
            files_available: false,
            monitors: Vec::new(),
            monitor: None,
            end: None,
        };
        inner.active = Some(Active {
            snapshot: snapshot.clone(),
            channel: None,
            commands,
        });
        drop(inner);
        tracing::info!(id = %snapshot.id, ?role, "session started");
        self.emit(&snapshot);
        Ok(Some(snapshot))
    }

    /// Applies a change to the running session and publishes it.
    pub(crate) fn update(&self, id: Uuid, change: impl FnOnce(&mut SessionSnapshot)) {
        let snapshot = match sync::lock(&self.inner) {
            Ok(mut inner) => match inner.active.as_mut() {
                Some(active) if active.snapshot.id == id => {
                    change(&mut active.snapshot);
                    active.snapshot.clone()
                }
                _ => return,
            },
            Err(e) => {
                tracing::error!("session update failed: {e}");
                return;
            }
        };
        self.emit(&snapshot);
    }

    /// Both sides' certificates are known: what proofs of the password are bound to.
    pub(crate) fn set_channel(&self, id: Uuid, channel: Option<[u8; 32]>) {
        if let Ok(mut inner) = sync::lock(&self.inner)
            && let Some(active) = inner.active.as_mut().filter(|a| a.snapshot.id == id)
        {
            active.channel = channel;
        }
    }

    pub(crate) fn channel(&self, id: Uuid) -> Option<[u8; 32]> {
        let inner = sync::lock(&self.inner).ok()?;
        inner.active.as_ref().filter(|a| a.snapshot.id == id)?.channel
    }

    pub(crate) fn phase(&self, id: Uuid, phase: Phase) {
        self.update(id, |s| s.phase = phase);
    }

    /// Ends the running session, publishes the final snapshot and records history.
    pub(crate) fn finish(&self, id: Uuid, end: SessionEnd) {
        let snapshot = match sync::lock(&self.inner) {
            Ok(mut inner) => {
                let is_this = inner.active.as_ref().is_some_and(|a| a.snapshot.id == id);
                if !is_this {
                    return;
                }
                let Some(active) = inner.active.take() else {
                    return;
                };
                let mut snapshot = active.snapshot;
                snapshot.phase = Phase::Ended;
                snapshot.offer_sdp = None;
                snapshot.ice_servers = None;
                snapshot.decision_deadline_ms = None;
                snapshot.control_allowed = false;
                snapshot.verification_code = None;
                snapshot.end = Some(end.clone());
                inner.last = Some(snapshot.clone());
                snapshot
            }
            Err(e) => {
                tracing::error!("cannot finish session: {e}");
                return;
            }
        };
        tracing::info!(%id, ?end, "session ended");
        self.emit(&snapshot);
        self.record_history(&snapshot, &end);
    }

    /// Forwards a UI command to the session with this id.
    pub fn command(&self, id: Uuid, command: SessionCommand) -> AppResult<()> {
        let inner = sync::lock(&self.inner)?;
        match inner.active.as_ref() {
            Some(active) if active.snapshot.id == id => active
                .commands
                .send(command)
                .map_err(|_| AppError::invalid("sessionEnded", "This session has already ended")),
            _ => Err(AppError::invalid(
                "sessionEnded",
                "This session has already ended",
            )),
        }
    }

    pub(crate) fn emit_remote_candidate(&self, candidate: &RemoteCandidate) {
        if let Err(e) = self.app.emit(REMOTE_CANDIDATE_EVENT, candidate) {
            tracing::debug!("cannot emit a remote candidate: {e}");
        }
    }

    pub(crate) fn emit_host_stats(&self, stats: &HostStats) {
        if let Err(e) = self.app.emit(HOST_STATS_EVENT, stats) {
            tracing::debug!("cannot emit host stats: {e}");
        }
    }

    pub(crate) fn emit_transfers(&self, update: &crate::files::TransfersUpdate) {
        if let Err(e) = self.app.emit(crate::files::TRANSFERS_EVENT, update) {
            tracing::debug!("cannot emit the file list: {e}");
        }
    }

    fn emit(&self, snapshot: &SessionSnapshot) {
        if let Err(e) = self.app.emit(CHANGED_EVENT, snapshot) {
            tracing::warn!("cannot emit session change: {e}");
        }
    }

    fn record_history(&self, snapshot: &SessionSnapshot, end: &SessionEnd) {
        let Some(remote_id) = snapshot.peer.remote_id else {
            // Nothing identifies the other device (e.g. an IP address that never answered).
            return;
        };
        let started = snapshot.connected_at_ms.unwrap_or(snapshot.created_at_ms);
        let entry = HistoryEntry {
            id: snapshot.id,
            remote_id,
            remote_name: snapshot.peer.name.clone(),
            direction: match snapshot.role {
                Role::Host => SessionDirection::Incoming,
                Role::Viewer => SessionDirection::Outgoing,
            },
            started_at_ms: started,
            ended_at_ms: now_ms().max(started),
            outcome: end.outcome(snapshot.connected_at_ms.is_some()),
            error: end.history_error(),
        };
        let state = self.app.state::<AppState>();
        let result = sync::lock(&state.history).and_then(|mut h| h.record(entry));
        if let Err(e) = result {
            tracing::warn!("cannot save the session to history: {e}");
        }
    }
}

/// One step of a session task while it waits for the other side or the user.
pub(crate) enum Incoming {
    Signal(Option<crate::signaling::SignalMessage>),
    Command(Option<SessionCommand>),
    Deadline,
}

/// Hidden test switches, off by default: `NEXDESK_HOST_RELAY_ONLY=1` makes the host offer
/// relayed candidates only, `NEXDESK_VIEWER_RELAY_ONLY=1` sets the viewer's
/// `iceTransportPolicy` to `relay`.
pub const HOST_RELAY_ONLY_ENV: &str = "NEXDESK_HOST_RELAY_ONLY";
pub const VIEWER_RELAY_ONLY_ENV: &str = "NEXDESK_VIEWER_RELAY_ONLY";

pub fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v == "1")
}

/// Waits for the next signaling message, UI command or the deadline.
pub(crate) async fn next(
    channel: &mut crate::signaling::SignalingChannel,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    deadline: tokio::time::Instant,
) -> Incoming {
    tokio::select! {
        biased;
        c = commands.recv() => Incoming::Command(c),
        m = channel.recv() => Incoming::Signal(m),
        _ = tokio::time::sleep_until(deadline) => Incoming::Deadline,
    }
}

/// Name this computer presents to peers.
pub(crate) fn local_name(state: &AppState) -> String {
    sync::read(&state.settings)
        .map(|s| s.effective_computer_name(&state.system.host_name))
        .unwrap_or_else(|_| state.system.host_name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes() {
        assert_eq!(
            SessionEnd::LocalEnded.outcome(true),
            SessionOutcome::Completed
        );
        assert_eq!(
            SessionEnd::RemoteEnded.outcome(false),
            SessionOutcome::Cancelled
        );
        assert_eq!(
            SessionEnd::Declined.outcome(false),
            SessionOutcome::Rejected
        );
        assert_eq!(SessionEnd::Busy.outcome(false), SessionOutcome::Rejected);
        assert_eq!(
            SessionEnd::Timeout.outcome(false),
            SessionOutcome::Cancelled
        );
        assert_eq!(
            SessionEnd::ConnectionLost.outcome(true),
            SessionOutcome::Interrupted
        );
        assert_eq!(
            SessionEnd::ConnectionLost.outcome(false),
            SessionOutcome::Failed
        );
        assert_eq!(SessionEnd::NotFound.outcome(false), SessionOutcome::Failed);
        assert_eq!(SessionEnd::error("x").outcome(true), SessionOutcome::Failed);
    }

    #[test]
    fn end_serializes_with_kind() {
        let json = serde_json::to_value(SessionEnd::error("boom")).unwrap();
        assert_eq!(json["kind"], "error");
        assert_eq!(json["message"], "boom");
        assert_eq!(
            serde_json::to_value(SessionEnd::WrongId).unwrap()["kind"],
            "wrongId"
        );
    }

    #[test]
    fn viewer_report_parses() {
        let r: ViewerReport = serde_json::from_str(r#"{"state":"connected"}"#).unwrap();
        assert_eq!(
            r,
            ViewerReport::Connected {
                connection_type: ConnectionType::Unknown
            }
        );
        let r: ViewerReport =
            serde_json::from_str(r#"{"state":"connected","connectionType":"relay"}"#).unwrap();
        assert_eq!(
            r,
            ViewerReport::Connected {
                connection_type: ConnectionType::Relay
            }
        );
        let r: ViewerReport =
            serde_json::from_str(r#"{"state":"failed","reason":"noDirectPath","message":"ice"}"#)
                .unwrap();
        assert_eq!(
            r,
            ViewerReport::Failed {
                reason: ViewerFailure::NoDirectPath,
                message: "ice".into()
            }
        );
    }
}
