//! Session signaling: how two NexDesk instances find each other and exchange the
//! messages that set up a WebRTC session (hello, approval, SDP, bye).
//!
//! The session layer only sees a [`SignalingChannel`] — a pair of typed message queues.
//! It runs over a LAN TCP connection ([`lan_tcp`], found by mDNS [`discovery`]) or over
//! the Tez Connect server's WebSocket ([`crate::server::sessions`]).

pub mod discovery;
pub mod lan_tcp;
pub mod protocol;

use std::net::SocketAddr;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::error::{AppError, AppResult};

pub use protocol::{ByeReason, RejectReason, SignalMessage};

/// Version of the signaling protocol. Peers with a different version are rejected
/// with [`RejectReason::Incompatible`].
pub const PROTOCOL_VERSION: u32 = 1;

/// Default TCP port of the LAN signaling listener.
pub const DEFAULT_PORT: u16 = 47800;

/// A bidirectional, ordered, reliable message channel to one peer.
///
/// Dropping the channel closes the underlying connection.
pub struct SignalingChannel {
    /// The other side's address; `None` when the channel runs through the server.
    peer: Option<SocketAddr>,
    /// The server's id of the session, for channels through the server.
    server_session: Option<String>,
    tx: mpsc::Sender<SignalMessage>,
    rx: mpsc::Receiver<SignalMessage>,
    tasks: Vec<JoinHandle<()>>,
}

impl SignalingChannel {
    pub(crate) fn new(
        peer: SocketAddr,
        tx: mpsc::Sender<SignalMessage>,
        rx: mpsc::Receiver<SignalMessage>,
        tasks: Vec<JoinHandle<()>>,
    ) -> Self {
        Self {
            peer: Some(peer),
            server_session: None,
            tx,
            rx,
            tasks,
        }
    }

    /// A channel relayed by the Tez Connect server. The last task must be the one that
    /// forwards outgoing messages (see [`SignalingChannel::close_with`]).
    pub(crate) fn relayed(
        session_id: String,
        tx: mpsc::Sender<SignalMessage>,
        rx: mpsc::Receiver<SignalMessage>,
        tasks: Vec<JoinHandle<()>>,
    ) -> Self {
        Self {
            peer: None,
            server_session: Some(session_id),
            tx,
            rx,
            tasks,
        }
    }

    /// Network address of the other side (LAN only).
    pub fn peer(&self) -> Option<SocketAddr> {
        self.peer
    }

    /// Whether messages go through the Tez Connect server.
    pub fn via_server(&self) -> bool {
        self.peer.is_none()
    }

    /// The server's session id (sessions through the server only).
    pub fn server_session(&self) -> Option<&str> {
        self.server_session.as_deref()
    }

    pub async fn send(&self, message: SignalMessage) -> AppResult<()> {
        self.tx.send(message).await.map_err(|_| {
            AppError::Platform("the connection to the other computer was closed".into())
        })
    }

    /// Next message, or `None` once the connection is closed or broken.
    /// Cancel-safe: can be used inside `tokio::select!`.
    pub async fn recv(&mut self) -> Option<SignalMessage> {
        self.rx.recv().await
    }

    /// Sends a final message and waits (briefly) until it has been written, then closes.
    pub async fn close_with(mut self, message: SignalMessage) {
        let _ = self.tx.send(message).await;
        // Dropping the sender lets the writer task flush and shut the socket down.
        let (dead_tx, _) = mpsc::channel(1);
        drop(std::mem::replace(&mut self.tx, dead_tx));
        if let Some(writer) = self.tasks.pop() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), writer).await;
        }
    }
}

impl Drop for SignalingChannel {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
