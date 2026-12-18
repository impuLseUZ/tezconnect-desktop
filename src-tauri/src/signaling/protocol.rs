//! Signaling messages and their wire format.
//!
//! Each message is one JSON object, tagged by `type`. On TCP every message is framed as
//! a 4-byte big-endian length followed by that many bytes of UTF-8 JSON.
//!
//! Variants marked `#[serde(skip)]` never travel over the LAN: the server transport
//! ([`crate::server::sessions`]) produces and consumes them, and a LAN peer cannot send
//! them (decoding fails like for any unknown type).

use serde::{Deserialize, Serialize};

use crate::device::RemoteId;
use crate::server::protocol::{ConnectionType, IceCandidate, IceServer};
use crate::session::SessionEnd;

/// Largest accepted frame. SDP with a handful of candidates is a few KB.
pub const MAX_FRAME_LEN: usize = 64 * 1024;
/// Longest accepted computer name; longer names are cut.
pub const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SignalMessage {
    /// Viewer → host, first message: who is asking.
    Hello {
        protocol: u32,
        /// The viewer's own Remote ID.
        remote_id: RemoteId,
        /// The viewer's computer name.
        name: String,
        /// The ID the viewer meant to reach; `None` when connecting by IP address.
        target_id: Option<RemoteId>,
        app_version: String,
    },
    /// Host → viewer: the person at the host accepted. Carries the host's identity.
    Accept { remote_id: RemoteId, name: String },
    /// Host → viewer: the request was not accepted.
    Reject { reason: RejectReason },
    /// Host → viewer: WebRTC offer (the host creates the media).
    Offer { sdp: String },
    /// Viewer → host: WebRTC answer.
    Answer { sdp: String },
    /// Either side: the session ends.
    Bye { reason: ByeReason },
    /// Server → this side: STUN/TURN servers for this session (after acceptance).
    #[serde(skip)]
    IceServers(Vec<IceServer>),
    /// A trickled ICE candidate of the other side (server only).
    #[serde(skip)]
    Candidate(IceCandidate),
    /// No more trickled candidates from this side (server only, `session.ice_complete`).
    #[serde(skip)]
    CandidatesDone,
    /// Viewer → server: the WebRTC connection is up (server only).
    #[serde(skip)]
    Connected(ConnectionType),
    /// Server → this side: the server ended the session for a reason the LAN
    /// messages do not express.
    #[serde(skip)]
    Ended(SessionEnd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RejectReason {
    /// The person at the host declined.
    Declined,
    /// Nobody answered within the approval time.
    Timeout,
    /// The host already has a session or a pending request.
    Busy,
    /// The host's ID is not the one the viewer asked for.
    WrongId,
    /// Different protocol version.
    Incompatible,
    /// The request was malformed or arrived too slowly.
    BadRequest,
    /// The host does not accept connection requests (turned off in its settings).
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ByeReason {
    /// Ended by the user (also used when the viewer cancels a pending request).
    Ended,
    /// Ended because something failed on the sender's side.
    Error,
}

impl SignalMessage {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Short name for logs (never logs SDP or names).
    pub fn kind(&self) -> &'static str {
        match self {
            SignalMessage::Hello { .. } => "hello",
            SignalMessage::Accept { .. } => "accept",
            SignalMessage::Reject { .. } => "reject",
            SignalMessage::Offer { .. } => "offer",
            SignalMessage::Answer { .. } => "answer",
            SignalMessage::Bye { .. } => "bye",
            SignalMessage::IceServers(_) => "iceServers",
            SignalMessage::Candidate(_) => "candidate",
            SignalMessage::CandidatesDone => "candidatesDone",
            SignalMessage::Connected(_) => "connected",
            SignalMessage::Ended(_) => "ended",
        }
    }
}

/// Makes a computer name received from the network safe to display: trims, removes
/// control characters and limits the length. Empty results become `None`.
pub fn sanitize_name(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(v: u32) -> RemoteId {
        RemoteId::from_u32(v).unwrap()
    }

    #[test]
    fn hello_round_trip_and_wire_shape() {
        let msg = SignalMessage::Hello {
            protocol: 1,
            remote_id: id(839_245_761),
            name: "Office PC".into(),
            target_id: Some(id(123_456_789)),
            app_version: "0.1.0".into(),
        };
        let bytes = msg.encode().unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["type"], "hello");
        assert_eq!(json["remoteId"], "839245761");
        assert_eq!(json["targetId"], "123456789");
        assert_eq!(SignalMessage::decode(&bytes).unwrap(), msg);
    }

    #[test]
    fn reject_and_bye_use_camel_case() {
        let json = String::from_utf8(
            SignalMessage::Reject {
                reason: RejectReason::WrongId,
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(json, r#"{"type":"reject","reason":"wrongId"}"#);
        let bye = SignalMessage::decode(br#"{"type":"bye","reason":"ended"}"#).unwrap();
        assert_eq!(
            bye,
            SignalMessage::Bye {
                reason: ByeReason::Ended
            }
        );
    }

    #[test]
    fn rejects_invalid_ids_and_unknown_types() {
        assert!(
            SignalMessage::decode(
                br#"{"type":"hello","protocol":1,"remoteId":"012345678","name":"x","targetId":null,"appVersion":"1"}"#
            )
            .is_err()
        );
        assert!(SignalMessage::decode(br#"{"type":"exec","cmd":"calc"}"#).is_err());
    }

    #[test]
    fn internal_messages_never_cross_the_lan() {
        assert!(SignalMessage::decode(br#"{"type":"ended"}"#).is_err());
        assert!(SignalMessage::decode(br#"{"type":"iceServers"}"#).is_err());
        assert!(SignalMessage::Connected(ConnectionType::Direct).encode().is_err());
        assert!(SignalMessage::CandidatesDone.encode().is_err());
        assert!(SignalMessage::decode(br#"{"type":"candidatesDone"}"#).is_err());
    }

    #[test]
    fn names_are_sanitized() {
        assert_eq!(sanitize_name("  Office\u{0}PC\n "), Some("OfficePC".into()));
        assert_eq!(sanitize_name(" \t "), None);
        assert_eq!(
            sanitize_name(&"x".repeat(200)).map(|s| s.chars().count()),
            Some(MAX_NAME_CHARS)
        );
    }
}
