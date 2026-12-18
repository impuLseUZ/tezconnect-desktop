//! LAN signaling over TCP: length-prefixed JSON frames.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::SignalingChannel;
use super::protocol::{MAX_FRAME_LEN, SignalMessage};
use crate::error::{AppError, AppResult};

/// How many ports after the preferred one are tried when it is taken (e.g. a second
/// NexDesk profile on the same computer).
pub const PORT_ATTEMPTS: u16 = 10;
const QUEUE: usize = 16;

/// Reads one frame. `Ok(None)` = the peer closed the connection cleanly.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match reader.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {len} bytes is outside the allowed range"),
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, body: &[u8]) -> io::Result<()> {
    if body.is_empty() || body.len() > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "message is too large to send",
        ));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "message is too large"))?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await
}

/// Wraps an accepted or connected TCP stream into a [`SignalingChannel`].
pub fn channel_from_stream(stream: TcpStream) -> io::Result<SignalingChannel> {
    let peer = stream.peer_addr()?;
    stream.set_nodelay(true)?;
    let (mut read_half, mut write_half) = stream.into_split();
    let (in_tx, in_rx) = mpsc::channel::<SignalMessage>(QUEUE);
    let (out_tx, mut out_rx) = mpsc::channel::<SignalMessage>(QUEUE);

    let reader = tokio::spawn(async move {
        loop {
            match read_frame(&mut read_half).await {
                Ok(Some(body)) => match SignalMessage::decode(&body) {
                    Ok(message) => {
                        tracing::debug!(%peer, kind = message.kind(), "signal received");
                        if in_tx.send(message).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        // A peer speaking something else is disconnected rather than ignored.
                        tracing::warn!(%peer, "invalid signaling message, closing: {e}");
                        break;
                    }
                },
                Ok(None) => break,
                Err(e) => {
                    tracing::debug!(%peer, "signaling connection ended: {e}");
                    break;
                }
            }
        }
    });

    let writer = tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            let body = match message.encode() {
                Ok(b) => b,
                Err(e) => {
                    tracing::error!("cannot encode signaling message: {e}");
                    continue;
                }
            };
            tracing::debug!(%peer, kind = message.kind(), "signal sent");
            if let Err(e) = write_frame(&mut write_half, &body).await {
                tracing::debug!(%peer, "cannot send signaling message: {e}");
                break;
            }
        }
        let _ = write_half.shutdown().await;
    });

    // Order matters: `close_with` waits for the last task (the writer).
    Ok(SignalingChannel::new(
        peer,
        out_tx,
        in_rx,
        vec![reader, writer],
    ))
}

/// Connects to the first reachable address.
pub async fn connect(addrs: &[SocketAddr], timeout: Duration) -> AppResult<SignalingChannel> {
    let mut last_error = String::from("no address to connect to");
    for addr in addrs {
        match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                tracing::info!(%addr, "signaling connection established");
                return channel_from_stream(stream).map_err(AppError::from);
            }
            Ok(Err(e)) => {
                tracing::info!(%addr, "cannot connect: {e}");
                last_error = e.to_string();
            }
            Err(_) => {
                tracing::info!(%addr, "connection attempt timed out");
                last_error = "timed out".into();
            }
        }
    }
    Err(AppError::Platform(last_error))
}

/// Binds the listener on all IPv4 interfaces, trying the next ports if the preferred one
/// is in use. Returns the listener and the port it got.
pub async fn bind(preferred: u16) -> io::Result<(TcpListener, u16)> {
    let mut last_error = None;
    for offset in 0..PORT_ATTEMPTS {
        let Some(port) = preferred.checked_add(offset) else {
            break;
        };
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await {
            Ok(listener) => {
                let port = listener.local_addr()?.port();
                return Ok((listener, port));
            }
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                tracing::info!(port, "signaling port is in use, trying the next one");
                last_error = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::other("no free port")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::RemoteId;
    use crate::signaling::{ByeReason, RejectReason};

    #[tokio::test]
    async fn frames_round_trip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        write_frame(&mut a, b"{\"x\":1}").await.unwrap();
        drop(a);
        assert_eq!(read_frame(&mut b).await.unwrap().unwrap(), b"{\"x\":1}");
        assert!(read_frame(&mut b).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn oversized_frames_are_refused() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(&(u32::MAX).to_be_bytes()).await.unwrap();
        assert!(read_frame(&mut b).await.is_err());
        assert!(
            write_frame(&mut a, &vec![b'x'; MAX_FRAME_LEN + 1])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn channel_over_loopback() {
        let (listener, port) = bind(0).await.unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ch = channel_from_stream(stream).unwrap();
            let hello = ch.recv().await.unwrap();
            assert_eq!(hello.kind(), "hello");
            ch.send(SignalMessage::Reject {
                reason: RejectReason::Busy,
            })
            .await
            .unwrap();
            // The client says bye and closes; we see the bye, then the end.
            assert_eq!(
                ch.recv().await,
                Some(SignalMessage::Bye {
                    reason: ByeReason::Ended
                })
            );
            assert_eq!(ch.recv().await, None);
        });

        let addr: SocketAddr = (Ipv4Addr::LOCALHOST, port).into();
        let mut client = connect(&[addr], Duration::from_secs(2)).await.unwrap();
        client
            .send(SignalMessage::Hello {
                protocol: 1,
                remote_id: RemoteId::from_u32(839_245_761).unwrap(),
                name: "Test".into(),
                target_id: None,
                app_version: "0".into(),
            })
            .await
            .unwrap();
        assert_eq!(
            client.recv().await,
            Some(SignalMessage::Reject {
                reason: RejectReason::Busy
            })
        );
        client
            .close_with(SignalMessage::Bye {
                reason: ByeReason::Ended,
            })
            .await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn connect_reports_unreachable() {
        // Bind and immediately drop to get a port with nothing listening.
        let (listener, port) = bind(0).await.unwrap();
        drop(listener);
        let addr: SocketAddr = (Ipv4Addr::LOCALHOST, port).into();
        assert!(connect(&[addr], Duration::from_secs(2)).await.is_err());
    }
}
