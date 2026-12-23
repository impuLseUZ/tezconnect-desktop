//! Viewer side of a session: this computer asks to see another one.
//!
//! By ID while the Tez Connect server is online: `session.request` through the server
//! (if the server does not know the ID as online, the LAN is tried as well). Otherwise,
//! or by IP address: resolve the ID on the LAN → connect → hello.
//!
//! Then: wait for the person at the host → receive the offer → the WebView answers it →
//! the WebView reports the WebRTC connection state → session runs until either side
//! ends it.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

use super::host::APPROVAL_TIMEOUT;
use super::{
    Incoming, PeerInfo, Phase, RemoteCandidate, Role, SessionCommand, SessionEnd, SessionManager,
    SessionSnapshot, ViewerFailure, ViewerReport, local_name, next,
};
use crate::device::RemoteId;
use crate::error::{AppError, AppResult};
use crate::server::ServerService;
use crate::server::sessions::RequestError;
use crate::signaling::discovery::FoundDevice;
use crate::signaling::protocol::sanitize_name;
use crate::signaling::{
    ByeReason, DEFAULT_PORT, PROTOCOL_VERSION, SignalMessage, SignalingChannel, lan_tcp,
};
use crate::state::AppState;
use crate::utils::time::now_ms;

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(4);
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// The host declines automatically after 30 s; allow for the network on top.
const APPROVAL_WAIT: Duration = Duration::from_secs(APPROVAL_TIMEOUT.as_secs() + 10);
const OFFER_TIMEOUT: Duration = Duration::from_secs(20);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);
const MEDIA_CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
/// Through the server the host may restart ICE twice; the server itself ends sessions
/// without `session.connected` 45 s after acceptance.
const SERVER_CONNECT_BUDGET: Duration = Duration::from_secs(46);
const RENEW_RETRY: Duration = Duration::from_secs(60);

/// What the user typed into "Connect to a device".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Id(RemoteId),
    Address(SocketAddr),
}

impl Target {
    fn id(self) -> Option<RemoteId> {
        match self {
            Target::Id(id) => Some(id),
            Target::Address(_) => None,
        }
    }
}

/// Accepts a Remote ID (`839 245 761`) or an IPv4 address with optional port.
pub fn parse_target(input: &str) -> AppResult<Target> {
    let text = input.trim();
    // Check addresses first: "1.234.567.89" must not be read as an ID.
    if text.contains('.') {
        if let Ok(addr) = text.parse::<SocketAddrV4>() {
            return Ok(Target::Address(addr.into()));
        }
        if let Ok(ip) = text.parse::<Ipv4Addr>() {
            return Ok(Target::Address(SocketAddr::from((ip, DEFAULT_PORT))));
        }
        return Err(AppError::invalid(
            "invalidTarget",
            "Enter a 9-digit ID or an IPv4 address such as 192.168.1.20",
        ));
    }
    RemoteId::parse(text).map(Target::Id)
}

fn server_online(app: &AppHandle) -> bool {
    app.try_state::<ServerService>()
        .is_some_and(|s| s.is_online())
}

/// Starts an outgoing session in the background and returns its first snapshot.
pub fn start(app: &AppHandle, input: &str) -> AppResult<SessionSnapshot> {
    let target = parse_target(input)?;
    let state = app.state::<AppState>();
    if target.id() == Some(state.remote_id()) {
        return Err(AppError::invalid(
            "ownId",
            "This is this computer's own ID. Enter the ID shown on the other computer.",
        ));
    }
    let (phase, peer) = match target {
        Target::Id(id) => (
            if server_online(app) {
                Phase::Connecting
            } else {
                Phase::Resolving
            },
            PeerInfo {
                remote_id: Some(id),
                ..PeerInfo::default()
            },
        ),
        Target::Address(addr) => (
            Phase::Connecting,
            PeerInfo {
                address: Some(addr.ip().to_string()),
                ..PeerInfo::default()
            },
        ),
    };
    let manager = app.state::<SessionManager>();
    let (tx, mut commands) = mpsc::unbounded_channel();
    let snapshot = manager
        .begin(Role::Viewer, phase, peer, tx)?
        .ok_or_else(|| {
            AppError::invalid(
                "sessionBusy",
                "Another session is in progress. End it first.",
            )
        })?;

    let id = snapshot.id;
    let task_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let end = run(&task_app, id, target, &mut commands).await;
        // Files from the host that did not finish are not kept.
        task_app.state::<crate::files::ViewerFiles>().clear();
        task_app.state::<SessionManager>().finish(id, end);
    });
    Ok(snapshot)
}

/// Resolves when the user ends the session (or the manager drops the sender).
async fn ended(commands: &mut mpsc::UnboundedReceiver<SessionCommand>) {
    loop {
        match commands.recv().await {
            Some(SessionCommand::End) | None => return,
            Some(_) => {}
        }
    }
}

async fn resolve(
    app: &AppHandle,
    id: RemoteId,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
) -> Result<FoundDevice, SessionEnd> {
    let Some(discovery) = app.state::<SessionManager>().discovery() else {
        return Err(SessionEnd::DiscoveryUnavailable);
    };
    let lookup = tokio::task::spawn_blocking(move || discovery.resolve(id, RESOLVE_TIMEOUT));
    tokio::select! {
        biased;
        _ = ended(commands) => Err(SessionEnd::Cancelled),
        result = lookup => match result {
            Ok(Ok(Some(found))) => Ok(found),
            Ok(Ok(None)) => Err(SessionEnd::NotFound),
            Ok(Err(e)) => Err(SessionEnd::error(e.to_string())),
            Err(e) => Err(SessionEnd::error(format!("discovery stopped: {e}"))),
        }
    }
}

async fn bye(channel: SignalingChannel, reason: ByeReason) {
    channel.close_with(SignalMessage::Bye { reason }).await;
}

/// Asks the server to connect to `remote_id`.
async fn request(
    app: &AppHandle,
    remote_id: RemoteId,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
) -> Result<SignalingChannel, Result<RequestError, SessionEnd>> {
    let hub = app.state::<ServerService>().hub().clone();
    tokio::select! {
        biased;
        _ = ended(commands) => Err(Err(SessionEnd::Cancelled)),
        result = hub.request(remote_id) => result.map_err(Ok),
    }
}

async fn run(
    app: &AppHandle,
    id: Uuid,
    target: Target,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
) -> SessionEnd {
    let manager = app.state::<SessionManager>();

    // 1. Through the server, if it is online.
    let mut offline_on_server = false;
    if let Target::Id(remote_id) = target
        && server_online(app)
    {
        manager.update(id, |s| {
            s.phase = Phase::Connecting;
            s.via_server = true;
        });
        match request(app, remote_id, commands).await {
            Ok(channel) => {
                tracing::info!("session request accepted by the server");
                return negotiate(app, id, target, channel, commands).await;
            }
            Err(Err(end)) => return end,
            // Unknown or offline for the server: it may still be on this network.
            Err(Ok(RequestError::Unavailable)) => {
                tracing::info!("the server does not see this ID online; trying the LAN");
                offline_on_server = true;
            }
            Err(Ok(e)) => return e.session_end(),
        }
        manager.update(id, |s| {
            s.phase = Phase::Resolving;
            s.via_server = false;
        });
    }

    // 2. Where is it on the LAN?
    let addrs = match target {
        Target::Id(remote_id) => match resolve(app, remote_id, commands).await {
            Ok(found) => {
                tracing::info!(addresses = ?found.addrs, "device found on the LAN");
                manager.update(id, |s| s.peer.name = found.name.clone());
                found.addrs
            }
            Err(SessionEnd::NotFound | SessionEnd::DiscoveryUnavailable) if offline_on_server => {
                return SessionEnd::Offline;
            }
            Err(end) => return end,
        },
        Target::Address(addr) => vec![addr],
    };

    // 2. Connect and introduce ourselves.
    manager.phase(id, Phase::Connecting);
    let channel = tokio::select! {
        biased;
        _ = ended(commands) => return SessionEnd::Cancelled,
        result = lan_tcp::connect(&addrs, TCP_CONNECT_TIMEOUT) => match result {
            Ok(channel) => channel,
            Err(e) => {
                tracing::info!("the device could not be reached: {e}");
                return SessionEnd::Unreachable;
            }
        }
    };
    let address = channel.peer().map(|a| a.ip().to_string());
    manager.update(id, |s| s.peer.address = address);

    let state = app.state::<AppState>();
    let hello = SignalMessage::Hello {
        protocol: PROTOCOL_VERSION,
        remote_id: state.remote_id(),
        name: local_name(&state),
        target_id: target.id(),
        app_version: app.package_info().version.to_string(),
    };
    if channel.send(hello).await.is_err() {
        return SessionEnd::Unreachable;
    }
    negotiate(app, id, target, channel, commands).await
}

/// From the request to the end of the session; the same for the LAN and the server.
async fn negotiate(
    app: &AppHandle,
    id: Uuid,
    target: Target,
    mut channel: SignalingChannel,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
) -> SessionEnd {
    let manager = app.state::<SessionManager>();
    let via_server = channel.via_server();
    let relay_only = via_server && super::env_flag(super::VIEWER_RELAY_ONLY_ENV);
    if relay_only {
        tracing::info!("relay-only mode for the viewer");
    }
    manager.update(id, |s| s.relay_only = relay_only);
    let mut ice: Vec<crate::server::protocol::IceServer> = Vec::new();

    // 3. Wait for the person at the other computer.
    manager.phase(id, Phase::AwaitingApproval);
    let deadline = Instant::now() + APPROVAL_WAIT;
    loop {
        match next(&mut channel, commands, deadline).await {
            Incoming::Signal(Some(SignalMessage::Accept { remote_id, name })) => {
                if target.id().is_some_and(|t| t != remote_id) {
                    bye(channel, ByeReason::Error).await;
                    return SessionEnd::WrongId;
                }
                manager.update(id, |s| {
                    s.peer.remote_id = Some(remote_id);
                    s.peer.name = sanitize_name(&name).or(s.peer.name.take());
                    s.phase = Phase::Negotiating;
                });
                break;
            }
            // Through the server, the ICE servers come just before the acceptance.
            Incoming::Signal(Some(SignalMessage::IceServers(servers))) => {
                tracing::info!(ice_servers = ?servers, "ICE servers for this session");
                ice = servers.clone();
                manager.update(id, |s| s.ice_servers = Some(servers));
            }
            Incoming::Signal(Some(SignalMessage::Reject { reason })) => {
                return SessionEnd::from_reject(reason);
            }
            Incoming::Signal(Some(SignalMessage::Ended(end))) => return end,
            Incoming::Signal(Some(SignalMessage::Bye { .. })) => return SessionEnd::RemoteEnded,
            Incoming::Signal(None) => return SessionEnd::ConnectionLost,
            Incoming::Signal(Some(other)) => {
                tracing::debug!(kind = other.kind(), "ignoring message before acceptance");
            }
            Incoming::Command(Some(SessionCommand::End) | None) => {
                bye(channel, ByeReason::Ended).await;
                return SessionEnd::Cancelled;
            }
            Incoming::Command(Some(_)) => {}
            Incoming::Deadline => {
                bye(channel, ByeReason::Ended).await;
                return SessionEnd::Timeout;
            }
        }
    }

    // 4. WebRTC negotiation (the WebView answers) and the running session. Through the
    // server the host may send further offers (ICE restart), and candidates trickle
    // both ways.
    let accepted_at = Instant::now();
    let mut offered = false;
    // The host's first offer: with the answer it gives the verification code.
    let mut first_offer: Option<String> = None;
    let mut answered = false;
    let mut connected = false;
    let mut deadline = Some(Instant::now() + OFFER_TIMEOUT);
    let far_future = Duration::from_secs(24 * 3600);
    let mut renew_at = if via_server { super::host::renewal_time(&ice, Duration::ZERO) } else { None };
    let server_session = channel.server_session().map(str::to_string);
    loop {
        let phase_until = deadline.unwrap_or_else(|| Instant::now() + far_future);
        let wait_until = renew_at.map_or(phase_until, |r| r.min(phase_until));
        match next(&mut channel, commands, wait_until).await {
            Incoming::Signal(Some(SignalMessage::Offer { sdp })) => {
                let candidates = super::host::candidate_summary(&sdp);
                if offered {
                    tracing::info!(count = candidates.len(), ?candidates, "host restarted ICE: new offer");
                } else {
                    tracing::info!(count = candidates.len(), ?candidates, "host offer received");
                }
                offered = true;
                answered = false;
                if first_offer.is_none() {
                    first_offer = Some(sdp.clone());
                }
                deadline = Some(Instant::now() + ANSWER_TIMEOUT);
                manager.update(id, |s| {
                    s.offer_sdp = Some(sdp);
                    s.offer_revision += 1;
                });
            }
            Incoming::Command(Some(SessionCommand::Answer(sdp))) if offered && !answered => {
                answered = true;
                deadline = if connected {
                    None
                } else if via_server {
                    Some(accepted_at + SERVER_CONNECT_BUDGET)
                } else {
                    Some(Instant::now() + MEDIA_CONNECT_TIMEOUT)
                };
                let candidates = super::host::candidate_summary(&sdp);
                tracing::info!(count = candidates.len(), ?candidates, "answer sent to the host");
                if let Some(offer) = &first_offer {
                    super::host::publish_verification_code(app, id, offer, &sdp);
                }
                if channel.send(SignalMessage::Answer { sdp }).await.is_err() {
                    return SessionEnd::ConnectionLost;
                }
            }
            Incoming::Command(Some(SessionCommand::Candidate(c))) => {
                if via_server {
                    tracing::info!(candidate = ?super::host::candidate_summary(&c.candidate), "local candidate sent");
                    if channel.send(SignalMessage::Candidate(c)).await.is_err() {
                        return SessionEnd::ConnectionLost;
                    }
                }
            }
            Incoming::Command(Some(SessionCommand::CandidatesDone)) => {
                if via_server && channel.send(SignalMessage::CandidatesDone).await.is_err() {
                    return SessionEnd::ConnectionLost;
                }
            }
            Incoming::Command(Some(SessionCommand::IceServersRenewed(result))) => match result {
                Ok(servers) => {
                    tracing::info!(ice_servers = ?servers, "TURN credentials renewed");
                    renew_at = super::host::renewal_time(&servers, Duration::ZERO);
                    manager.update(id, |s| s.ice_servers = Some(servers));
                }
                Err(e) => {
                    tracing::warn!("cannot renew the TURN credentials: {e}");
                    renew_at = Some(Instant::now() + RENEW_RETRY);
                }
            },
            Incoming::Signal(Some(SignalMessage::Candidate(c))) => {
                tracing::info!(candidate = ?super::host::candidate_summary(&c.candidate), "host candidate received");
                manager.emit_remote_candidate(&RemoteCandidate {
                    session_id: id,
                    candidate: c.into(),
                });
            }
            Incoming::Signal(Some(SignalMessage::CandidatesDone)) => {
                tracing::info!("the host finished gathering candidates");
            }
            Incoming::Command(Some(SessionCommand::Viewer(ViewerReport::Connected {
                connection_type,
            }))) => {
                if !connected {
                    connected = true;
                    deadline = None;
                    tracing::info!(?connection_type, "video connection established");
                    manager.update(id, |s| {
                        s.phase = Phase::Active;
                        s.connected_at_ms = Some(now_ms());
                    });
                    // The server ends sessions that do not report this within 45 s.
                    if via_server
                        && channel
                            .send(SignalMessage::Connected(connection_type))
                            .await
                            .is_err()
                    {
                        return SessionEnd::ConnectionLost;
                    }
                }
            }
            Incoming::Command(Some(SessionCommand::Viewer(ViewerReport::Failed {
                reason,
                message,
            }))) => {
                tracing::warn!(?reason, "viewer connection failed: {message}");
                let refused = matches!(
                    reason,
                    ViewerFailure::Declined | ViewerFailure::Timeout | ViewerFailure::WrongPassword
                );
                bye(channel, if refused { ByeReason::Ended } else { ByeReason::Error }).await;
                return match reason {
                    ViewerFailure::Declined => SessionEnd::Declined,
                    ViewerFailure::Timeout => SessionEnd::Timeout,
                    ViewerFailure::WrongPassword => SessionEnd::WrongPassword,
                    _ if connected => SessionEnd::ConnectionLost,
                    ViewerFailure::ConnectionLost => SessionEnd::ConnectionLost,
                    ViewerFailure::NoDirectPath => SessionEnd::NoDirectPath,
                    ViewerFailure::Setup => SessionEnd::AnswerFailed,
                };
            }
            Incoming::Command(Some(SessionCommand::End) | None) => {
                bye(channel, ByeReason::Ended).await;
                return SessionEnd::LocalEnded;
            }
            Incoming::Command(Some(_)) => {}
            Incoming::Signal(Some(SignalMessage::Bye {
                reason: ByeReason::Error,
            })) => {
                return if connected {
                    SessionEnd::ConnectionLost
                } else {
                    SessionEnd::HostStartFailed
                };
            }
            Incoming::Signal(Some(SignalMessage::Bye { .. })) => return SessionEnd::RemoteEnded,
            Incoming::Signal(Some(SignalMessage::Ended(end))) => return end,
            Incoming::Signal(None) => return SessionEnd::ConnectionLost,
            Incoming::Signal(Some(other)) => {
                tracing::debug!(kind = other.kind(), "ignoring message during the session");
            }
            Incoming::Deadline if renew_at.is_some_and(|r| r <= Instant::now()) => {
                renew_at = None;
                let app = app.clone();
                let session = server_session.clone().unwrap_or_default();
                tauri::async_runtime::spawn(async move {
                    let result = app
                        .state::<ServerService>()
                        .ice_servers(&session)
                        .await
                        .map(|list| list.ice_servers);
                    let _ = app
                        .state::<SessionManager>()
                        .command(id, SessionCommand::IceServersRenewed(result));
                });
            }
            Incoming::Deadline => {
                if deadline.is_some_and(|d| d > Instant::now()) {
                    continue;
                }
                bye(channel, ByeReason::Error).await;
                return if !offered {
                    SessionEnd::NoOffer
                } else if !answered {
                    SessionEnd::AnswerFailed
                } else {
                    SessionEnd::NoDirectPath
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ids_and_addresses() {
        assert_eq!(
            parse_target(" 839 245 761 ").unwrap(),
            Target::Id(RemoteId::from_u32(839_245_761).unwrap())
        );
        assert_eq!(
            parse_target("192.168.1.20").unwrap(),
            Target::Address("192.168.1.20:47800".parse().unwrap())
        );
        assert_eq!(
            parse_target("10.0.0.5:47801").unwrap(),
            Target::Address("10.0.0.5:47801".parse().unwrap())
        );
        // Looks like nine digits once dots are removed, but it is meant as an address.
        assert!(parse_target("1.234.567.89").is_err());
        assert!(parse_target("012345678").is_err());
        assert!(parse_target("hello").is_err());
    }
}
