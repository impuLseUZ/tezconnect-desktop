//! Network side of a TURN allocation: one task per server connection that only moves
//! bytes. Messages from the server go to the session as [`TurnNet`]; bytes for the
//! server are queued on the link. The protocol itself lives in `allocation`.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;

use super::codec::{TurnTransport, TurnUrl};
use super::framing::StreamFramer;

/// Connecting to the server (TCP handshake, TLS handshake) may take this long.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const READ_BUFFER: usize = 16 * 1024;
/// Messages waiting to be written. Media beyond this is dropped (like UDP loss) rather
/// than delayed behind a slow connection.
const WRITE_QUEUE: usize = 512;
/// A write that cannot finish in this time means the connection is dead.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// What a link reports to the session.
#[derive(Debug)]
pub enum TurnNet {
    /// One whole message (STUN or ChannelData) from the server.
    Message { link: usize, data: Vec<u8> },
    /// The connection is gone; the allocation on it is lost.
    Closed { link: usize, error: String },
}

/// One connection to a TURN server.
pub struct TurnLink {
    pub id: usize,
    pub transport: TurnTransport,
    pub server: SocketAddr,
    /// Local address the server is reached from (the relayed candidate's base).
    pub local: SocketAddr,
    tx: mpsc::Sender<Vec<u8>>,
    reader: JoinHandle<()>,
}

impl TurnLink {
    /// Queues bytes for the server. False when the queue is full or the link is closed.
    pub fn send(&self, data: Vec<u8>) -> bool {
        self.tx.try_send(data).is_ok()
    }
}

impl Drop for TurnLink {
    fn drop(&mut self) {
        // The writer ends by itself once `tx` is gone, after writing what is queued
        // (the final Refresh that releases the allocation).
        self.reader.abort();
    }
}

/// Opens a link of `url`'s transport to `server` (an address `url.host` resolved to).
pub async fn connect(
    id: usize,
    url: &TurnUrl,
    server: SocketAddr,
    events: mpsc::Sender<TurnNet>,
) -> io::Result<TurnLink> {
    match url.transport {
        TurnTransport::Udp => connect_udp(id, server, events).await,
        TurnTransport::Tcp => {
            let stream = tcp(server).await?;
            let local = stream.local_addr()?;
            Ok(spawn_stream(id, TurnTransport::Tcp, server, local, stream, events))
        }
        TurnTransport::Tls => {
            let stream = tcp(server).await?;
            let local = stream.local_addr()?;
            let name = ServerName::try_from(url.host.clone())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            // Certificate and host name are always verified (Mozilla roots).
            let connector = TlsConnector::from(crate::server::connection::tls_config());
            let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, stream))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out"))??;
            Ok(spawn_stream(id, TurnTransport::Tls, server, local, tls, events))
        }
    }
}

async fn tcp(server: SocketAddr) -> io::Result<TcpStream> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(server))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TCP connect timed out"))??;
    stream.set_nodelay(true)?;
    Ok(stream)
}

async fn connect_udp(
    id: usize,
    server: SocketAddr,
    events: mpsc::Sender<TurnNet>,
) -> io::Result<TurnLink> {
    let socket = Arc::new(UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)).await?);
    let local = socket.local_addr()?;
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(WRITE_QUEUE);

    let writer_socket = socket.clone();
    tokio::spawn(async move {
        while let Some(data) = rx.recv().await {
            // A full send buffer drops the datagram, like loss on the wire.
            if let Err(e) = writer_socket.send_to(&data, server).await
                && e.kind() != io::ErrorKind::WouldBlock
            {
                tracing::debug!(%server, "TURN datagram not sent: {e}");
            }
        }
    });
    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; READ_BUFFER];
        loop {
            match socket.recv_from(&mut buf).await {
                // Not filtered by source: on the server's own network replies can come
                // from its private address. The allocation checks transaction ids and
                // message integrity.
                Ok((n, _from)) => {
                    let message = TurnNet::Message { link: id, data: buf[..n].to_vec() };
                    if events.send(message).await.is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(e) => {
                    let _ = events.send(TurnNet::Closed { link: id, error: e.to_string() }).await;
                    break;
                }
            }
        }
    });
    Ok(TurnLink {
        id,
        transport: TurnTransport::Udp,
        server,
        local,
        tx,
        reader,
    })
}

fn spawn_stream<S>(
    id: usize,
    transport: TurnTransport,
    server: SocketAddr,
    local: SocketAddr,
    stream: S,
    events: mpsc::Sender<TurnNet>,
) -> TurnLink
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut read, mut write) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(WRITE_QUEUE);
    tokio::spawn(async move {
        while let Some(data) = rx.recv().await {
            match tokio::time::timeout(WRITE_TIMEOUT, write.write_all(&data)).await {
                Ok(Ok(())) => {}
                _ => return,
            }
        }
        let _ = tokio::time::timeout(WRITE_TIMEOUT, write.shutdown()).await;
    });
    let reader = tokio::spawn(async move {
        let mut framer = StreamFramer::default();
        let mut buf = vec![0u8; READ_BUFFER];
        let error = loop {
            match read.read(&mut buf).await {
                Ok(0) => break "the TURN server closed the connection".to_string(),
                Ok(n) => {
                    if framer.push(&buf[..n]).is_err() {
                        break "oversized message from the TURN server".to_string();
                    }
                    loop {
                        match framer.next_frame() {
                            Ok(Some(frame)) => {
                                let message = TurnNet::Message { link: id, data: frame.0 };
                                if events.send(message).await.is_err() {
                                    return;
                                }
                            }
                            Ok(None) => break,
                            Err(_) => {
                                let _ = events
                                    .send(TurnNet::Closed {
                                        link: id,
                                        error: "the TURN stream is not TURN".into(),
                                    })
                                    .await;
                                return;
                            }
                        }
                    }
                }
                Err(e) => break e.to_string(),
            }
        };
        let _ = events.send(TurnNet::Closed { link: id, error }).await;
    });
    TurnLink { id, transport, server, local, tx, reader }
}

/// Resolves `url.host` to IPv4 addresses (the relay is IPv4 only).
pub async fn resolve(url: &TurnUrl) -> Vec<SocketAddr> {
    match tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((url.host.as_str(), url.port)),
    )
    .await
    {
        Ok(Ok(addrs)) => {
            let mut out: Vec<SocketAddr> = addrs.filter(SocketAddr::is_ipv4).collect();
            out.dedup();
            out
        }
        Ok(Err(e)) => {
            tracing::warn!(host = %url.host, "cannot resolve the TURN server: {e}");
            Vec::new()
        }
        Err(_) => {
            tracing::warn!(host = %url.host, "resolving the TURN server timed out");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webrtc::turn::codec::{Class, MessageBuilder, attr, encode_channel_data, method};

    fn url(transport: TurnTransport) -> TurnUrl {
        TurnUrl { host: "127.0.0.1".into(), port: 0, transport }
    }

    #[tokio::test]
    async fn udp_link_round_trip() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let link = connect(3, &url(TurnTransport::Udp), addr, tx).await.unwrap();
        assert!(link.send(b"ping".to_vec()));
        let mut buf = [0u8; 16];
        let (n, from) = server.recv_from(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"ping");
        server.send_to(b"pong", from).await.unwrap();
        match rx.recv().await.unwrap() {
            TurnNet::Message { link, data } => assert_eq!((link, data.as_slice()), (3, &b"pong"[..])),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn tcp_link_splits_the_stream_into_messages() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stun = MessageBuilder::new(method::BINDING, Class::Success, &[2; 12])
            .add(attr::USERNAME, b"abc")
            .build();
        let channel = encode_channel_data(0x4000, b"xyz", true);
        let wire = [stun.clone(), channel.clone()].concat();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut got = [0u8; 4];
            s.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"abcd");
            // Deliberately cut in awkward places.
            for piece in wire.chunks(5) {
                s.write_all(piece).await.unwrap();
                s.flush().await.unwrap();
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        let (tx, mut rx) = mpsc::channel(8);
        let link = connect(1, &url(TurnTransport::Tcp), addr, tx).await.unwrap();
        link.send(b"abcd".to_vec());
        let mut frames = Vec::new();
        while frames.len() < 2 {
            if let TurnNet::Message { data, .. } = rx.recv().await.unwrap() {
                frames.push(data);
            }
        }
        assert_eq!(frames, vec![stun, channel[..7].to_vec()]);
        server.await.unwrap();
        // The server hung up.
        assert!(matches!(rx.recv().await, Some(TurnNet::Closed { link: 1, .. })));
    }
}
