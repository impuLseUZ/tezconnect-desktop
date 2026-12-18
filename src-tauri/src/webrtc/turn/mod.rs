//! TURN client for the host (RFC 8656). str0m has no TURN support, so the host
//! allocates its own relays on the session's TURN server — over UDP, TCP and TLS — and
//! offers them as relayed ICE candidates. Like AnyDesk's relay fallback, this works
//! when the host sits behind a NAT the viewer cannot reach, including hosts on the
//! TURN server's own network whose STUN mapping is a private address.
//!
//! `allocation` is the protocol state machine (no I/O), `transport` moves its bytes
//! over the network.

pub mod allocation;
pub mod codec;
pub(crate) mod crypto;
pub mod framing;
pub mod transport;

pub use allocation::{AllocEvent, Allocation, Credentials, relayable};
pub use codec::{TurnTransport, TurnUrl, parse_turn_url};
pub use transport::{TurnLink, TurnNet};
