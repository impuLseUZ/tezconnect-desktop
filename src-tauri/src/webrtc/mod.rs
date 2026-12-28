//! WebRTC transport. The host side runs in Rust on str0m (DTLS-SRTP, ICE, H.264
//! packetization, TWCC + GCC bandwidth estimation and pacing); the viewer side is the
//! WebView's `RTCPeerConnection` (see `src/lib/viewerPeer.ts`), and on Linux, whose
//! WebView has none, the same Rust peer (see `crate::viewer`).

pub mod bitrate;
pub mod host;
pub mod stun;
pub mod turn;

pub use bitrate::BitrateController;
pub use host::{Datagram, HostPeer, NetStats, PeerEvent, PeerInputs, PeerOptions, VideoUnit};
