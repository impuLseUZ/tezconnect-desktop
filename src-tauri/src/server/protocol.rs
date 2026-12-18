//! Signaling protocol v1 of the server: the JSON envelope and the payloads of the
//! connection-level messages. Field names are snake_case on the wire.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 1;

/// Envelope of a client message. The server rejects unknown fields, so this carries
/// exactly the documented ones.
#[derive(Serialize)]
struct Outgoing<'a, P: Serialize> {
    protocol_version: u32,
    #[serde(rename = "type")]
    kind: &'a str,
    request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<&'a str>,
    payload: P,
}

/// Encodes a client message with a fresh request id. Returns `(request_id, json)`.
pub fn encode<P: Serialize>(
    kind: &str,
    session_id: Option<&str>,
    payload: P,
) -> Result<(String, String), serde_json::Error> {
    let request_id = Uuid::new_v4().to_string();
    let json = serde_json::to_string(&Outgoing {
        protocol_version: PROTOCOL_VERSION,
        kind,
        request_id: request_id.clone(),
        session_id,
        payload,
    })?;
    Ok((request_id, json))
}

/// A server message. Unknown fields are ignored: v1 may add optional ones.
#[derive(Debug, Deserialize)]
pub struct Incoming {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub payload: serde_json::Value,
}

impl Incoming {
    pub fn decode(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn payload<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        T::deserialize(&self.payload)
    }
}

/// Empty payload `{}`.
#[derive(Serialize)]
pub struct Empty {}

#[derive(Serialize)]
pub struct Authenticate<'a> {
    pub access_token: &'a str,
}

#[derive(Serialize)]
pub struct Register<'a> {
    pub device_name: &'a str,
    pub os_version: &'a str,
    pub client_version: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct AuthRequired {
    #[serde(default)]
    pub supported_versions: Vec<u32>,
}

#[derive(Debug, Deserialize)]
pub struct AuthFailed {
    pub code: String,
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct Registered {
    pub remote_id: String,
    pub heartbeat_interval_ms: u64,
    pub heartbeat_timeout_ms: u64,
    #[serde(default)]
    pub active_sessions: Vec<ActiveSession>,
}

/// A session that survived a signaling reconnect.
#[derive(Debug, Clone, Deserialize)]
pub struct ActiveSession {
    pub session_id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Deserialize)]
pub struct Disconnect {
    pub reason: String,
    #[serde(default)]
    pub reconnect: bool,
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct ErrorPayload {
    pub code: String,
    #[serde(default)]
    pub message: Option<String>,
}

// ---- Sessions (`session.*`) ----

/// One STUN or TURN server, shaped like the browser's `RTCIceServer`. TURN entries carry
/// short-lived credentials: never log them.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

impl std::fmt::Debug for IceServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The username is "<expiry>:<device uuid>": only the expiry is shown.
        f.debug_struct("IceServer")
            .field("urls", &self.urls)
            .field("expires", &self.expiry())
            .field("credential", &self.credential.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl IceServer {
    /// Unix time the TURN credential stops working (TURN REST usernames start with it).
    pub fn expiry(&self) -> Option<u64> {
        self.username.as_deref()?.split(':').next()?.parse().ok()
    }
}

/// The earliest TURN credential expiry in a server list.
pub fn credential_expiry(ice: &[IceServer]) -> Option<u64> {
    ice.iter().filter_map(IceServer::expiry).min()
}

#[derive(Debug, Clone, Deserialize)]
pub struct IceServers {
    #[serde(default)]
    pub ice_servers: Vec<IceServer>,
}

/// A trickled ICE candidate (`session.ice_candidate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IceCandidate {
    pub candidate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdp_mid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdp_m_line_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username_fragment: Option<String>,
}

/// How the WebRTC connection runs, as reported in `session.connected`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionType {
    Direct,
    Relay,
    #[default]
    Unknown,
}

#[derive(Serialize)]
pub struct SessionRequest<'a> {
    pub remote_id: &'a str,
}

#[derive(Serialize)]
pub struct Reason<'a> {
    pub reason: &'a str,
}

#[derive(Serialize, Deserialize)]
pub struct Sdp {
    pub sdp: String,
}

#[derive(Serialize)]
pub struct Connected {
    pub connection_type: ConnectionType,
}

/// A device as the server describes it in session messages.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Party {
    #[serde(default)]
    pub remote_id: String,
    #[serde(default)]
    pub device_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SessionCreated {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
pub struct SessionIncoming {
    pub session_id: String,
    pub initiator: Party,
    #[serde(default)]
    pub accept_timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct SessionAccepted {
    #[serde(default)]
    pub target: Party,
    pub ice_servers: IceServers,
}

#[derive(Debug, Deserialize)]
pub struct SessionEnded {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub ended_by: Option<String>,
}

/// Payload of `session.error` and `permission.denied`.
#[derive(Debug, Deserialize)]
pub struct SessionError {
    pub code: String,
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_shape() {
        let (id, json) = encode("device.heartbeat", None, Empty {}).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"protocol_version":1,"type":"device.heartbeat","request_id":id,"payload":{}})
        );
        assert!(Uuid::parse_str(&id).is_ok());

        let (_, json) = encode("session.end", Some("s-1"), Empty {}).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["session_id"], "s-1");
    }

    #[test]
    fn request_ids_are_unique() {
        let (a, _) = encode("device.heartbeat", None, Empty {}).unwrap();
        let (b, _) = encode("device.heartbeat", None, Empty {}).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn decodes_server_messages_with_unknown_fields() {
        let msg = Incoming::decode(
            r#"{"protocol_version":1,"type":"device.registered","request_id":"r","session_id":null,
                "payload":{"device_id":"d","remote_id":"839245761","remote_id_display":"839 245 761","status":"online",
                "heartbeat_interval_ms":15000,"heartbeat_timeout_ms":45000,"server_time":"t","active_sessions":[],"future":1},
                "new_top_level":true}"#,
        )
        .unwrap();
        assert_eq!(msg.kind, "device.registered");
        let registered: Registered = msg.payload().unwrap();
        assert_eq!(registered.heartbeat_interval_ms, 15000);
        assert_eq!(registered.remote_id, "839245761");

        let msg = Incoming::decode(
            r#"{"type":"device.disconnect","payload":{"reason":"server_shutdown","reconnect":true,"retry_after_ms":2000}}"#,
        )
        .unwrap();
        let d: Disconnect = msg.payload().unwrap();
        assert!(d.reconnect);
        assert_eq!(d.retry_after_ms, Some(2000));
    }

    #[test]
    fn session_payloads_follow_the_docs() {
        let msg = Incoming::decode(
            r#"{"type":"session.accept","session_id":"S","payload":{"session_id":"S","state":"ACCEPTED",
                "initiator":{"remote_id":"512903784","device_name":"Office PC"},
                "target":{"remote_id":"839245761","remote_id_display":"839 245 761","device_name":"Home"},
                "negotiation_timeout_ms":45000,
                "ice_servers":{"ice_servers":[{"urls":["stun:go.tezconnect.uz:3478"]},
                  {"urls":["turn:go.tezconnect.uz:3478?transport=udp"],"username":"u","credential":"c"}],
                  "expires_in":21600,"expires_at":"t"}}}"#,
        )
        .unwrap();
        let a: SessionAccepted = msg.payload().unwrap();
        assert_eq!(a.target.device_name.as_deref(), Some("Home"));
        assert_eq!(a.ice_servers.ice_servers.len(), 2);
        let turn = serde_json::to_value(&a.ice_servers.ice_servers[1]).unwrap();
        assert_eq!(turn["credential"], "c");
        let stun = serde_json::to_value(&a.ice_servers.ice_servers[0]).unwrap();
        assert!(stun.get("username").is_none());
        assert!(!format!("{:?}", a.ice_servers.ice_servers[1]).contains("\"c\""));

        let (_, json) = encode("session.connected", Some("S"), Connected {
            connection_type: ConnectionType::Relay,
        })
        .unwrap();
        assert!(json.contains(r#""payload":{"connection_type":"relay"}"#));

        let c: IceCandidate = serde_json::from_str(
            r#"{"candidate":"candidate:1 1 udp 1 1.2.3.4 5 typ host","sdp_mid":"","sdp_m_line_index":0}"#,
        )
        .unwrap();
        assert_eq!(c.sdp_mid.as_deref(), Some(""));
    }
}
