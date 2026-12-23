//! Sessions through the Tez Connect server.
//!
//! Every session gets an ordinary [`SignalingChannel`], so `session::host` and
//! `session::viewer` run the same code as on the LAN. The [`SessionHub`] translates
//! between the channel's [`SignalMessage`]s and the server's `session.*` messages:
//!
//! * outgoing — a small task per session encodes what the session sends and queues it
//!   for the WebSocket (the queue survives reconnects, so nothing is lost while the
//!   signaling connection is briefly down);
//! * incoming — the connection task hands every `session.*` message to
//!   [`SessionHub::dispatch`], which routes it by `session_id`.
//!
//! A dropped signaling connection does not end a session (server docs §4.4): routes stay
//! in place, and after the reconnect [`SessionHub::reconcile`] ends only the sessions the
//! server no longer knows.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use super::protocol::{
    self, Connected, Empty, Incoming, Reason, Sdp, SessionAccepted, SessionCreated, SessionEnded,
    SessionError, SessionIncoming, SessionRequest,
};
use crate::device::RemoteId;
use crate::session::SessionEnd;
use crate::signaling::protocol::sanitize_name;
use crate::signaling::{ByeReason, RejectReason, SignalMessage, SignalingChannel};

/// How long `session.request` waits for `session.created`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Messages buffered per session in each direction.
const ROUTE_QUEUE: usize = 64;
/// Used when `session.incoming` does not say (the server's default).
const DEFAULT_ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);

/// This device's part in a session, as the server names it in `ended_by`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The viewer.
    Initiator,
    /// The host.
    Target,
}

impl Side {
    fn wire(self) -> &'static str {
        match self {
            Side::Initiator => "initiator",
            Side::Target => "target",
        }
    }
}

/// Why `session.request` did not create a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The ID is unknown, offline, deleted or blocked (the server does not say which).
    Unavailable,
    /// The host already has a request or a session.
    Busy,
    /// The host turned incoming connections off.
    IncomingDisabled,
    /// This device has too many sessions.
    TooManySessions,
    RateLimited,
    /// The other computer's version is below the server's minimum.
    PeerOutdated,
    /// No answer from the server, or the signaling connection dropped.
    Network,
    /// Anything else (`code` from the server).
    Other(String),
}

impl RequestError {
    fn from_code(code: &str) -> Self {
        match code {
            "target_unavailable" => RequestError::Unavailable,
            "target_busy" => RequestError::Busy,
            "incoming_disabled" => RequestError::IncomingDisabled,
            "too_many_sessions" => RequestError::TooManySessions,
            "rate_limited" => RequestError::RateLimited,
            "peer_outdated" => RequestError::PeerOutdated,
            other => RequestError::Other(other.to_string()),
        }
    }

    pub fn session_end(&self) -> SessionEnd {
        match self {
            RequestError::Unavailable => SessionEnd::Offline,
            RequestError::Busy => SessionEnd::Busy,
            RequestError::IncomingDisabled => SessionEnd::IncomingDisabled,
            RequestError::TooManySessions => SessionEnd::TooManySessions,
            RequestError::RateLimited => SessionEnd::RateLimited,
            RequestError::PeerOutdated => SessionEnd::PeerOutdated,
            RequestError::Network => SessionEnd::Unreachable,
            RequestError::Other(code) => {
                SessionEnd::error(format!("the server refused the request: {code}"))
            }
        }
    }
}

/// Another device asks to view this screen.
pub struct IncomingRequest {
    pub channel: SignalingChannel,
    pub remote_id: Option<RemoteId>,
    pub name: Option<String>,
    /// How long the person here has to decide.
    pub accept_timeout: Duration,
}

struct Route {
    side: Side,
    tx: mpsc::Sender<SignalMessage>,
}

type Pending = oneshot::Sender<Result<SignalingChannel, RequestError>>;

#[derive(Default)]
struct Tables {
    /// Running sessions by server session id.
    routes: HashMap<String, Route>,
    /// `session.request`s waiting for `session.created`, by request id.
    pending: HashMap<String, Pending>,
}

struct Inner {
    outgoing: mpsc::UnboundedSender<String>,
    tables: Mutex<Tables>,
}

#[derive(Clone)]
pub struct SessionHub {
    inner: Arc<Inner>,
}

impl SessionHub {
    /// The hub and the queue of encoded messages for the WebSocket.
    pub fn new() -> (Self, mpsc::UnboundedReceiver<String>) {
        let (outgoing, rx) = mpsc::unbounded_channel();
        let hub = Self {
            inner: Arc::new(Inner {
                outgoing,
                tables: Mutex::new(Tables::default()),
            }),
        };
        (hub, rx)
    }

    fn tables(&self) -> MutexGuard<'_, Tables> {
        // The tables stay consistent even if a holder panicked: every update is one
        // insert or remove.
        self.inner
            .tables
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn push(&self, json: String) {
        let _ = self.inner.outgoing.send(json);
    }

    /// Viewer: asks the server to connect to `target` and waits for the session.
    pub async fn request(&self, target: RemoteId) -> Result<SignalingChannel, RequestError> {
        let remote_id = target.to_string();
        let (request_id, json) =
            protocol::encode("session.request", None, SessionRequest { remote_id: &remote_id })
                .map_err(|e| RequestError::Other(e.to_string()))?;
        let (tx, rx) = oneshot::channel();
        self.tables().pending.insert(request_id.clone(), tx);
        self.push(json);
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(RequestError::Network),
            Err(_) => {
                self.tables().pending.remove(&request_id);
                tracing::warn!("the server did not answer the session request in time");
                Err(RequestError::Network)
            }
        }
    }

    /// Handles a `session.*` or `permission.denied` message. Returns a new incoming
    /// request for the caller to hand to the host logic.
    pub fn dispatch(&self, message: &Incoming) -> Option<IncomingRequest> {
        match message.kind.as_str() {
            "session.created" => {
                self.on_created(message);
                None
            }
            "session.incoming" => self.on_incoming(message),
            "session.error" | "permission.denied" => {
                self.on_error(message);
                None
            }
            _ => {
                self.on_session_message(message);
                None
            }
        }
    }

    /// After a reconnect: ends the sessions the server no longer lists as active
    /// (it ends a session when a participant's signaling is gone for over 20 s).
    pub fn reconcile(&self, alive: &[String]) {
        let alive: HashSet<&str> = alive.iter().map(String::as_str).collect();
        let lost: Vec<(String, Route)> = {
            let mut tables = self.tables();
            let ids: Vec<String> = tables
                .routes
                .keys()
                .filter(|id| !alive.contains(id.as_str()))
                .cloned()
                .collect();
            ids.into_iter()
                .filter_map(|id| tables.routes.remove(&id).map(|r| (id, r)))
                .collect()
        };
        for (id, route) in lost {
            tracing::info!(session = %id, "the server no longer knows this session");
            let _ = route
                .tx
                .try_send(SignalMessage::Ended(SessionEnd::ConnectionLost));
        }
    }

    /// The signaling connection dropped: requests still waiting for `session.created`
    /// fail (the viewer may try again).
    pub fn fail_pending(&self) {
        let pending: Vec<Pending> = self.tables().pending.drain().map(|(_, p)| p).collect();
        for p in pending {
            let _ = p.send(Err(RequestError::Network));
        }
    }

    fn on_created(&self, message: &Incoming) {
        let Some(waiter) = message
            .request_id
            .as_ref()
            .and_then(|r| self.tables().pending.remove(r))
        else {
            tracing::debug!("session.created for an unknown request");
            return;
        };
        let created: SessionCreated = match message.payload() {
            Ok(c) => c,
            Err(e) => {
                let _ = waiter.send(Err(RequestError::Other(format!("session.created: {e}"))));
                return;
            }
        };
        let channel = self.open_route(created.session_id.clone(), Side::Initiator);
        if waiter.send(Ok(channel)).is_err() {
            // The viewer gave up meanwhile: withdraw the request.
            tracing::info!(session = %created.session_id, "request no longer wanted; cancelling");
            if let Ok((_, json)) = protocol::encode(
                "session.end",
                Some(&created.session_id),
                Reason {
                    reason: "user_ended",
                },
            ) {
                self.push(json);
            }
        }
    }

    fn on_incoming(&self, message: &Incoming) -> Option<IncomingRequest> {
        let incoming: SessionIncoming = match message.payload() {
            Ok(i) => i,
            Err(e) => {
                tracing::warn!("malformed session.incoming: {e}");
                return None;
            }
        };
        if self.tables().routes.contains_key(&incoming.session_id) {
            return None;
        }
        let channel = self.open_route(incoming.session_id.clone(), Side::Target);
        Some(IncomingRequest {
            channel,
            remote_id: RemoteId::parse(&incoming.initiator.remote_id).ok(),
            name: incoming.initiator.device_name.as_deref().and_then(sanitize_name),
            accept_timeout: incoming
                .accept_timeout_ms
                .map(Duration::from_millis)
                .unwrap_or(DEFAULT_ACCEPT_TIMEOUT)
                .min(Duration::from_secs(120)),
        })
    }

    fn on_error(&self, message: &Incoming) {
        let error: SessionError = message.payload().unwrap_or(SessionError {
            code: "unknown".into(),
            retry_after_ms: None,
        });
        let waiter = message
            .request_id
            .as_ref()
            .and_then(|r| self.tables().pending.remove(r));
        if let Some(waiter) = waiter {
            tracing::info!(code = %error.code, retry_after_ms = ?error.retry_after_ms, "session request refused");
            let _ = waiter.send(Err(RequestError::from_code(&error.code)));
            return;
        }
        tracing::warn!(
            kind = %message.kind,
            code = %error.code,
            request_id = ?message.request_id,
            session = ?message.session_id,
            "the server refused a session message"
        );
        let end = match error.code.as_str() {
            "session_not_found" | "session_ended" => SessionEnd::ConnectionLost,
            "invalid_sdp" => SessionEnd::error("the server refused the video connection description"),
            _ => return,
        };
        if let Some(id) = &message.session_id {
            self.deliver(id, vec![SignalMessage::Ended(end)], true);
        }
    }

    fn on_session_message(&self, message: &Incoming) {
        let Some(id) = &message.session_id else {
            tracing::debug!(kind = %message.kind, "session message without a session id");
            return;
        };
        let Some(side) = self.tables().routes.get(id).map(|r| r.side) else {
            tracing::debug!(kind = %message.kind, "message for a session that is no longer running");
            return;
        };
        let messages = inbound(message, side);
        self.deliver(id, messages, message.kind == "session.ended");
    }

    /// Hands messages to a session; `last` removes its route afterwards.
    fn deliver(&self, id: &str, messages: Vec<SignalMessage>, last: bool) {
        let mut tables = self.tables();
        let Some(route) = tables.routes.get(id) else {
            return;
        };
        let mut closed = last;
        for m in messages {
            match route.tx.try_send(m) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(m)) => {
                    tracing::warn!(kind = m.kind(), "session queue full; message dropped");
                }
                Err(mpsc::error::TrySendError::Closed(_)) => closed = true,
            }
        }
        if closed {
            tables.routes.remove(id);
        }
    }

    fn open_route(&self, session_id: String, side: Side) -> SignalingChannel {
        let (in_tx, in_rx) = mpsc::channel(ROUTE_QUEUE);
        let (out_tx, mut out_rx) = mpsc::channel::<SignalMessage>(ROUTE_QUEUE);
        self.tables()
            .routes
            .insert(session_id.clone(), Route { side, tx: in_tx });
        let hub = self.clone();
        let channel_session = session_id.clone();
        let forwarder = tokio::spawn(async move {
            // Removes the route when the session drops its channel (also on abort).
            let _guard = RouteGuard {
                hub: hub.clone(),
                session_id: session_id.clone(),
            };
            while let Some(message) = out_rx.recv().await {
                if let Some((request_id, json)) = outbound(&session_id, &message) {
                    tracing::debug!(kind = message.kind(), %request_id, session = %session_id, "session message queued");
                    hub.push(json);
                }
            }
        });
        SignalingChannel::relayed(channel_session, out_tx, in_rx, vec![forwarder])
    }
}

struct RouteGuard {
    hub: SessionHub,
    session_id: String,
}

impl Drop for RouteGuard {
    fn drop(&mut self) {
        self.hub.tables().routes.remove(&self.session_id);
    }
}

/// What the session sends → the server message `(request_id, json)`, if any.
fn outbound(session_id: &str, message: &SignalMessage) -> Option<(String, String)> {
    let sid = Some(session_id);
    let encoded = match message {
        SignalMessage::Accept { .. } => protocol::encode("session.accept", sid, Empty {}),
        // The server ends an unanswered request by itself (`accept_timeout`).
        SignalMessage::Reject {
            reason: RejectReason::Timeout,
        } => return None,
        SignalMessage::Reject {
            reason: RejectReason::Busy,
        } => protocol::encode("session.reject", sid, Reason { reason: "busy" }),
        SignalMessage::Reject { .. } => {
            protocol::encode("session.reject", sid, Reason { reason: "rejected" })
        }
        SignalMessage::Offer { sdp } => {
            protocol::encode("session.offer", sid, Sdp { sdp: sdp.clone() })
        }
        SignalMessage::Answer { sdp } => {
            protocol::encode("session.answer", sid, Sdp { sdp: sdp.clone() })
        }
        // An empty candidate must not be sent; it means nothing to the other side.
        SignalMessage::Candidate(c) if c.candidate.trim().is_empty() => return None,
        SignalMessage::Candidate(c) => protocol::encode("session.ice_candidate", sid, c),
        SignalMessage::CandidatesDone => protocol::encode("session.ice_complete", sid, Empty {}),
        SignalMessage::Connected(connection_type) => protocol::encode(
            "session.connected",
            sid,
            Connected {
                connection_type: *connection_type,
            },
        ),
        SignalMessage::Bye { reason } => protocol::encode(
            "session.end",
            sid,
            Reason {
                reason: match reason {
                    ByeReason::Ended => "user_ended",
                    ByeReason::Error => "connection_failed",
                },
            },
        ),
        SignalMessage::Hello { .. } | SignalMessage::IceServers(_) | SignalMessage::Ended(_) => {
            return None;
        }
    };
    match encoded {
        Ok(encoded) => Some(encoded),
        Err(e) => {
            tracing::error!(kind = message.kind(), "cannot encode a session message: {e}");
            None
        }
    }
}

/// A server message for a running session → what the session receives.
fn inbound(message: &Incoming, side: Side) -> Vec<SignalMessage> {
    match message.kind.as_str() {
        "session.accept" => match message.payload::<SessionAccepted>() {
            Ok(accepted) => {
                let mut out = vec![SignalMessage::IceServers(accepted.ice_servers.ice_servers)];
                if side == Side::Initiator {
                    match RemoteId::parse(&accepted.target.remote_id) {
                        Ok(remote_id) => out.push(SignalMessage::Accept {
                            remote_id,
                            name: accepted.target.device_name.unwrap_or_default(),
                        }),
                        Err(_) => out.push(SignalMessage::Ended(SessionEnd::error(
                            "the server sent an invalid Remote ID",
                        ))),
                    }
                }
                out
            }
            Err(e) => vec![SignalMessage::Ended(SessionEnd::error(format!(
                "malformed session.accept: {e}"
            )))],
        },
        "session.offer" => sdp(message)
            .map(|sdp| SignalMessage::Offer { sdp })
            .into_iter()
            .collect(),
        "session.answer" => sdp(message)
            .map(|sdp| SignalMessage::Answer { sdp })
            .into_iter()
            .collect(),
        "session.ice_complete" => vec![SignalMessage::CandidatesDone],
        "session.ice_candidate" => match message.payload() {
            Ok(c) => vec![SignalMessage::Candidate(c)],
            Err(e) => {
                tracing::debug!("malformed ICE candidate: {e}");
                Vec::new()
            }
        },
        "session.ended" => {
            let ended: SessionEnded = message.payload().unwrap_or(SessionEnded {
                reason: String::new(),
                ended_by: None,
            });
            tracing::info!(reason = %ended.reason, ended_by = ?ended.ended_by, "the server ended the session");
            vec![ended_message(&ended, side)]
        }
        "session.connected" => {
            tracing::info!(payload = %message.payload, "the server confirmed the connection");
            Vec::new()
        }
        other => {
            tracing::debug!(kind = other, "session message not used");
            Vec::new()
        }
    }
}

fn sdp(message: &Incoming) -> Option<String> {
    match message.payload::<Sdp>() {
        Ok(s) => Some(s.sdp),
        Err(e) => {
            tracing::warn!(kind = %message.kind, "malformed SDP message: {e}");
            None
        }
    }
}

/// `session.ended` → the message the session logic already understands.
fn ended_message(ended: &SessionEnded, side: Side) -> SignalMessage {
    let by_us = ended.ended_by.as_deref() == Some(side.wire());
    match ended.reason.as_str() {
        "rejected" => SignalMessage::Reject {
            reason: RejectReason::Declined,
        },
        "busy" => SignalMessage::Reject {
            reason: RejectReason::Busy,
        },
        "accept_timeout" => SignalMessage::Reject {
            reason: RejectReason::Timeout,
        },
        "cancelled" | "user_ended" if by_us => SignalMessage::Ended(SessionEnd::LocalEnded),
        "cancelled" | "user_ended" => SignalMessage::Bye {
            reason: ByeReason::Ended,
        },
        "connection_failed" => SignalMessage::Bye {
            reason: ByeReason::Error,
        },
        "negotiation_timeout" => SignalMessage::Ended(SessionEnd::NoDirectPath),
        "target_unreachable" => SignalMessage::Ended(SessionEnd::Offline),
        "peer_disconnected" => SignalMessage::Ended(SessionEnd::ConnectionLost),
        "max_duration" | "terminated" | "device_revoked" | "admin_terminated" => {
            SignalMessage::Ended(SessionEnd::Terminated)
        }
        other => SignalMessage::Ended(SessionEnd::error(format!(
            "the server ended the session ({other})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(json: &str) -> Incoming {
        Incoming::decode(json).unwrap()
    }

    fn sent(rx: &mut mpsc::UnboundedReceiver<String>) -> serde_json::Value {
        serde_json::from_str(&rx.try_recv().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn viewer_request_flow() {
        let (hub, mut out) = SessionHub::new();
        let requester = tokio::spawn({
            let hub = hub.clone();
            async move { hub.request(RemoteId::from_u32(839_245_761).unwrap()).await }
        });
        tokio::task::yield_now().await;
        let request = loop {
            if let Ok(json) = out.try_recv() {
                break serde_json::from_str::<serde_json::Value>(&json).unwrap();
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(request["type"], "session.request");
        assert_eq!(request["payload"]["remote_id"], "839245761");
        assert!(request.get("session_id").is_none());
        let rid = request["request_id"].as_str().unwrap().to_string();

        hub.dispatch(&msg(&format!(
            r#"{{"type":"session.created","request_id":"{rid}","session_id":"S","payload":{{"session_id":"S","state":"WAITING_ACCEPTANCE"}}}}"#
        )));
        let mut channel = requester.await.unwrap().unwrap();
        assert!(channel.via_server());

        hub.dispatch(&msg(
            r#"{"type":"session.accept","session_id":"S","payload":{"target":{"remote_id":"839245761","device_name":"Home"},
                "ice_servers":{"ice_servers":[{"urls":["stun:x:3478"]}]}}}"#,
        ));
        assert!(matches!(channel.recv().await, Some(SignalMessage::IceServers(s)) if s.len() == 1));
        assert!(matches!(channel.recv().await, Some(SignalMessage::Accept { name, .. }) if name == "Home"));

        hub.dispatch(&msg(r#"{"type":"session.offer","session_id":"S","payload":{"sdp":"v=0"}}"#));
        assert_eq!(channel.recv().await, Some(SignalMessage::Offer { sdp: "v=0".into() }));

        channel
            .send(SignalMessage::Answer { sdp: "v=0 a".into() })
            .await
            .unwrap();
        channel
            .send(SignalMessage::Connected(protocol::ConnectionType::Direct))
            .await
            .unwrap();
        tokio::task::yield_now().await;
        let answer = loop {
            if let Ok(json) = out.try_recv() {
                break serde_json::from_str::<serde_json::Value>(&json).unwrap();
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(answer["type"], "session.answer");
        assert_eq!(answer["session_id"], "S");
        assert_eq!(answer["payload"]["sdp"], "v=0 a");

        hub.dispatch(&msg(
            r#"{"type":"session.ended","session_id":"S","payload":{"reason":"user_ended","ended_by":"target"}}"#,
        ));
        // Connected went out before the end arrived.
        let connected = loop {
            if let Ok(json) = out.try_recv() {
                break serde_json::from_str::<serde_json::Value>(&json).unwrap();
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(connected["payload"]["connection_type"], "direct");
        assert_eq!(
            channel.recv().await,
            Some(SignalMessage::Bye {
                reason: ByeReason::Ended
            })
        );
        assert!(hub.tables().routes.is_empty());
    }

    #[tokio::test]
    async fn request_errors_map_to_session_ends() {
        let (hub, mut out) = SessionHub::new();
        let requester = tokio::spawn({
            let hub = hub.clone();
            async move { hub.request(RemoteId::from_u32(839_245_761).unwrap()).await }
        });
        let request = loop {
            if let Ok(json) = out.try_recv() {
                break serde_json::from_str::<serde_json::Value>(&json).unwrap();
            }
            tokio::task::yield_now().await;
        };
        let rid = request["request_id"].as_str().unwrap();
        hub.dispatch(&msg(&format!(
            r#"{{"type":"permission.denied","request_id":"{rid}","payload":{{"code":"incoming_disabled"}}}}"#
        )));
        let err = requester.await.unwrap().err().unwrap();
        assert_eq!(err, RequestError::IncomingDisabled);
        assert_eq!(err.session_end(), SessionEnd::IncomingDisabled);
        assert_eq!(
            RequestError::from_code("target_unavailable").session_end(),
            SessionEnd::Offline
        );
        assert_eq!(
            RequestError::from_code("peer_outdated").session_end(),
            SessionEnd::PeerOutdated
        );
    }

    #[tokio::test]
    async fn host_flow_and_reject_mapping() {
        let (hub, mut out) = SessionHub::new();
        let incoming = hub
            .dispatch(&msg(
                r#"{"type":"session.incoming","session_id":"H","payload":{"session_id":"H",
                    "initiator":{"remote_id":"512903784","device_name":"Office\u0007 PC","platform":"windows"},
                    "accept_timeout_ms":30000,"expires_at":"t"}}"#,
            ))
            .unwrap();
        assert_eq!(incoming.name.as_deref(), Some("Office PC"));
        assert_eq!(incoming.remote_id, RemoteId::parse("512903784").ok());
        assert_eq!(incoming.accept_timeout, Duration::from_secs(30));

        // A timeout is not sent: the server ends the request itself.
        incoming
            .channel
            .close_with(SignalMessage::Reject {
                reason: RejectReason::Timeout,
            })
            .await;
        assert!(out.try_recv().is_err());
        assert!(hub.tables().routes.is_empty());

        let incoming = hub
            .dispatch(&msg(
                r#"{"type":"session.incoming","session_id":"H2","payload":{"session_id":"H2","initiator":{"remote_id":"512903784"}}}"#,
            ))
            .unwrap();
        incoming
            .channel
            .close_with(SignalMessage::Reject {
                reason: RejectReason::Declined,
            })
            .await;
        let reject = sent(&mut out);
        assert_eq!(reject["type"], "session.reject");
        assert_eq!(reject["session_id"], "H2");
        assert_eq!(reject["payload"], serde_json::json!({"reason":"rejected"}));
    }

    #[tokio::test]
    async fn reconcile_ends_forgotten_sessions() {
        let (hub, _out) = SessionHub::new();
        let mut kept = hub
            .dispatch(&msg(
                r#"{"type":"session.incoming","session_id":"A","payload":{"session_id":"A","initiator":{"remote_id":"512903784"}}}"#,
            ))
            .unwrap()
            .channel;
        let mut lost = hub
            .dispatch(&msg(
                r#"{"type":"session.incoming","session_id":"B","payload":{"session_id":"B","initiator":{"remote_id":"512903784"}}}"#,
            ))
            .unwrap()
            .channel;
        hub.reconcile(&["A".to_string()]);
        assert_eq!(
            lost.recv().await,
            Some(SignalMessage::Ended(SessionEnd::ConnectionLost))
        );
        assert!(tokio::time::timeout(Duration::from_millis(20), kept.recv())
            .await
            .is_err());
    }

    #[test]
    fn server_end_reasons() {
        let end = |reason: &str, by: Option<&str>, side| {
            ended_message(
                &SessionEnded {
                    reason: reason.into(),
                    ended_by: by.map(String::from),
                },
                side,
            )
        };
        assert_eq!(
            end("accept_timeout", None, Side::Initiator),
            SignalMessage::Reject {
                reason: RejectReason::Timeout
            }
        );
        assert_eq!(
            end("user_ended", Some("target"), Side::Initiator),
            SignalMessage::Bye {
                reason: ByeReason::Ended
            }
        );
        assert_eq!(
            end("user_ended", Some("initiator"), Side::Initiator),
            SignalMessage::Ended(SessionEnd::LocalEnded)
        );
        assert_eq!(
            end("peer_disconnected", None, Side::Target),
            SignalMessage::Ended(SessionEnd::ConnectionLost)
        );
        assert_eq!(
            end("max_duration", None, Side::Target),
            SignalMessage::Ended(SessionEnd::Terminated)
        );
    }
}
