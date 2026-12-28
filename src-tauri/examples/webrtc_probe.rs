//! WebRTC probe: shares this screen over the real NexDesk host stack (WGC capture →
//! H.264 → str0m) to a browser page on the same computer, without the app UI or the
//! approval step. Used to check interoperability with Chromium/WebView2 and to watch
//! bandwidth estimation.
//!
//! ```text
//! cargo run --release --example webrtc_probe -- --seconds 60
//! ```
//! Then open the printed http://127.0.0.1:<port>/ URL in Edge or Chrome and press Start.
//! The page listens only on 127.0.0.1; the video itself goes over the LAN address.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nexdesk_lib::encoder::{EncodedFrame, MAX_BITRATE_BPS, target_bitrate};
use nexdesk_lib::media::{self, EndReason, MediaSink, PipelineConfig, PipelineStats, StreamInfo};
use nexdesk_lib::network::status::NetworkStatus;
use nexdesk_lib::storage::settings::VideoQuality;
use nexdesk_lib::webrtc::{BitrateController, HostPeer, PeerEvent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

const PAGE: &str = include_str!("webrtc_probe.html");

enum Media {
    Stream(StreamInfo),
    Frame(EncodedFrame),
    Stats(PipelineStats),
    Ended(EndReason),
}

struct Sink(mpsc::Sender<Media>, Arc<AtomicBool>, bool);

impl MediaSink for Sink {
    fn on_stream(&mut self, info: &StreamInfo) -> bool {
        self.0.blocking_send(Media::Stream(info.clone())).is_ok()
    }
    fn on_frame(&mut self, frame: &EncodedFrame) -> bool {
        if self.2 && !frame.keyframe {
            return true;
        }
        match self.0.try_send(Media::Frame(frame.clone())) {
            Ok(()) => {
                self.2 = false;
                true
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.2 = true;
                self.1.store(true, Ordering::Relaxed);
                true
            }
            Err(_) => false,
        }
    }
    fn on_stats(&mut self, stats: &PipelineStats) {
        let _ = self.0.try_send(Media::Stats(stats.clone()));
    }
    fn on_ended(&mut self, reason: &EndReason) {
        let _ = self.0.blocking_send(Media::Ended(reason.clone()));
    }
}

/// Requests from the HTTP side to the session loop.
enum Request {
    Offer(oneshot::Sender<Result<String, String>>),
    Answer(String, oneshot::Sender<Result<(), String>>),
}

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,str0m=warn,dimpl=warn".into()),
        )
        .init();
    let seconds: u64 = arg("--seconds").and_then(|s| s.parse().ok()).unwrap_or(60);
    let port: u16 = arg("--port").and_then(|s| s.parse().ok()).unwrap_or(0);

    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot open the probe page port: {e}");
            std::process::exit(1);
        }
    };
    let addr = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    println!(
        "Open http://127.0.0.1:{addr}/ and press Start (runs for {seconds} s after connecting)."
    );

    let (req_tx, req_rx) = mpsc::channel::<Request>(4);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let tx = req_tx.clone();
            tokio::spawn(async move {
                if let Err(e) = serve(stream, tx).await {
                    eprintln!("http: {e}");
                }
            });
        }
    });

    run_session(req_rx, Duration::from_secs(seconds)).await;
}

async fn serve(mut stream: TcpStream, tx: mpsc::Sender<Request>) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 128 * 1024 {
            return Ok(());
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let length: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    while buf.len() < header_end + length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[header_end..]).to_string();
    let first = head.lines().next().unwrap_or_default().to_string();

    let (status, content_type, payload) = if first.starts_with("GET / ") {
        ("200 OK", "text/html; charset=utf-8", PAGE.to_string())
    } else if first.starts_with("POST /offer ") {
        let (otx, orx) = oneshot::channel();
        let _ = tx.send(Request::Offer(otx)).await;
        match orx.await {
            Ok(Ok(sdp)) => ("200 OK", "application/sdp", sdp),
            Ok(Err(e)) => ("500 Internal Server Error", "text/plain", e),
            Err(_) => ("503 Service Unavailable", "text/plain", "busy".into()),
        }
    } else if first.starts_with("POST /answer ") {
        let (otx, orx) = oneshot::channel();
        let _ = tx.send(Request::Answer(body, otx)).await;
        match orx.await {
            Ok(Ok(())) => ("200 OK", "text/plain", "ok".into()),
            Ok(Err(e)) => ("400 Bad Request", "text/plain", e),
            Err(_) => ("503 Service Unavailable", "text/plain", "busy".into()),
        }
    } else {
        ("404 Not Found", "text/plain", "not found".into())
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

/// Splits an Annex-B H.264 file into access units (frames may have several slices).
fn access_units(data: &[u8]) -> Vec<(Vec<u8>, bool)> {
    use nexdesk_lib::encoder::h264::{NAL_IDR, nal_type, nal_units};
    let mut units = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut has_slice = false;
    let mut key = false;
    for nal in nal_units(data) {
        let kind = nal_type(nal).unwrap_or(0);
        // A slice with first_mb_in_slice == 0 (ue(v) "1" bit) begins a new picture.
        let first_slice = matches!(kind, 1 | 5) && nal.get(1).is_some_and(|b| b & 0x80 != 0);
        let starts_new = has_slice && (matches!(kind, 6..=9) || first_slice);
        if starts_new {
            units.push((std::mem::take(&mut current), key));
            has_slice = false;
            key = false;
        }
        if kind == 9 {
            continue; // access unit delimiters are not needed over RTP
        }
        current.extend_from_slice(&[0, 0, 0, 1]);
        current.extend_from_slice(nal);
        if kind == 1 || kind == NAL_IDR {
            has_slice = true;
            key |= kind == NAL_IDR;
        }
    }
    if has_slice {
        units.push((current, key));
    }
    units
}

/// Sends a looping H.264 file at 30 fps through the real WebRTC path.
async fn feed_file(path: String, tx: mpsc::Sender<Media>) {
    let data = match std::fs::read(&path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("cannot read {path}: {e}");
            return;
        }
    };
    let units = access_units(&data);
    println!("sending {} frames from {path} in a loop", units.len());
    let mut pts_us: i64 = 0;
    let mut ticker = tokio::time::interval(Duration::from_micros(33_333));
    loop {
        for (au, keyframe) in &units {
            ticker.tick().await;
            let frame = EncodedFrame {
                data: au.clone(),
                keyframe: *keyframe,
                pts_us,
                latency_us: 0,
            };
            pts_us += 33_333;
            if tx.send(Media::Frame(frame)).await.is_err() {
                return;
            }
        }
    }
}

async fn run_session(mut requests: mpsc::Receiver<Request>, duration: Duration) {
    // Wait for the page to ask for an offer.
    let reply = loop {
        match requests.recv().await {
            Some(Request::Offer(reply)) => break reply,
            Some(Request::Answer(_, reply)) => {
                let _ = reply.send(Err("ask for an offer first".into()));
            }
            None => return,
        }
    };
    let ips: Vec<IpAddr> = NetworkStatus::detect()
        .lan_addresses
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect();
    let (mut peer, offer, mut inputs) = match HostPeer::new(&ips, 3_000_000, nexdesk_lib::webrtc::PeerOptions::default()).await {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(Err(e.to_string()));
            eprintln!("cannot create peer: {e}");
            return;
        }
    };
    let _ = reply.send(Ok(offer));

    let (media_tx, mut media_rx) = mpsc::channel::<Media>(6);
    let mut media_tx = Some(media_tx);
    let want_key = Arc::new(AtomicBool::new(false));
    let mut pipeline: Option<media::PipelineHandle> = None;
    let mut controller = BitrateController::new(3_000_000, MAX_BITRATE_BPS);
    let mut connected_at: Option<Instant> = None;
    let mut last_net = None;
    let mut written: u32 = 0;
    let mut write_errors: u32 = 0;
    let started = Instant::now();

    loop {
        if want_key.swap(false, Ordering::Relaxed)
            && let Some(p) = &pipeline
        {
            p.request_keyframe();
        }
        if connected_at.is_some_and(|t| t.elapsed() > duration)
            || (connected_at.is_none() && started.elapsed() > Duration::from_secs(120))
        {
            println!("probe finished");
            break;
        }
        let deadline = tokio::time::Instant::from_std(peer.deadline());
        let events = tokio::select! {
            Some(req) = requests.recv() => match req {
                Request::Answer(sdp, reply) => {
                    let r = peer.accept_answer(&sdp);
                    let _ = reply.send(r.as_ref().map(|_| ()).map_err(|e| e.to_string()));
                    r.unwrap_or_default()
                }
                Request::Offer(reply) => {
                    let _ = reply.send(Err("a session is already running".into()));
                    Vec::new()
                }
            },
            Some(d) = inputs.recv() => peer.handle_input(d).unwrap_or_else(|e| { eprintln!("{e}"); Vec::new() }),
            _ = tokio::time::sleep_until(deadline) => peer.handle_timeout().unwrap_or_else(|e| { eprintln!("{e}"); Vec::new() }),
            Some(m) = media_rx.recv() => match m {
                Media::Frame(f) => match peer.write_frame(f) {
                    Ok(ev) => { written += 1; ev }
                    Err(e) => { write_errors += 1; if write_errors < 5 { eprintln!("write: {e}"); } Vec::new() }
                },
                Media::Stream(info) => {
                    let ceiling = target_bitrate(info.width, info.height, info.fps, VideoQuality::Quality);
                    controller.set_ceiling(ceiling);
                    let ev = peer.set_desired_bitrate(ceiling).unwrap_or_default();
                    if let Some(p) = &pipeline { p.set_bitrate(controller.current()); }
                    println!("stream {}x{} {} via {} (hardware: {}), ceiling {} kbit/s", info.width, info.height, info.codec, info.encoder.name, info.encoder.hardware, ceiling / 1000);
                    ev
                }
                Media::Stats(s) => {
                    println!(
                        "encode {:>4.1} fps | sent {:>6} kbit/s | encoder target {:>6} kbit/s | {}",
                        s.encode_fps, s.bitrate_kbps, controller.current() / 1000,
                        last_net.as_ref().map(|n: &nexdesk_lib::webrtc::NetStats| format!(
                            "estimate {} kbit/s, rtt {} ms, loss {} %, path {}",
                            n.estimate_bps.map(|b| (b / 1000).to_string()).unwrap_or("-".into()),
                            n.rtt_ms.map(|r| format!("{r:.1}")).unwrap_or("-".into()),
                            n.loss_percent.map(|l| format!("{l:.1}")).unwrap_or("-".into()),
                            n.path.clone().unwrap_or("-".into()))).unwrap_or_default()
                    );
                    Vec::new()
                }
                Media::Ended(reason) => { println!("pipeline ended: {reason:?}"); break; }
            },
        };
        for event in events {
            match event {
                PeerEvent::Connected => {
                    println!(
                        "connected after {:.0} ms; starting capture",
                        started.elapsed().as_millis()
                    );
                    connected_at = Some(Instant::now());
                    if let (Some(path), Some(tx)) = (arg("--file"), media_tx.as_ref()) {
                        // Synthetic picture instead of the screen (see `feed_file`).
                        let tx = tx.clone();
                        media_tx = None;
                        tokio::spawn(feed_file(path, tx));
                    } else if let Some(tx) = media_tx.take() {
                        match media::start(
                            PipelineConfig {
                                monitor_id: None,
                                elevated: Default::default(),
                                fps: 30,
                                quality: VideoQuality::Auto,
                            },
                            Sink(tx, Arc::clone(&want_key), false),
                        ) {
                            Ok(h) => pipeline = Some(h),
                            Err(e) => {
                                eprintln!("capture failed: {e}");
                                return;
                            }
                        }
                    }
                }
                PeerEvent::KeyframeRequest => {
                    if let Some(p) = &pipeline {
                        p.request_keyframe();
                    }
                }
                PeerEvent::Estimate(bps) => {
                    if let Some(b) = controller.on_estimate(bps, Instant::now()) {
                        println!(
                            "  estimate {} kbit/s → encoder {} kbit/s",
                            bps / 1000,
                            b / 1000
                        );
                        if let Some(p) = &pipeline {
                            p.set_bitrate(b);
                        }
                    }
                }
                PeerEvent::Stats(n) => {
                    println!(
                        "net | frames written {written}/s (errors {write_errors}) | udp sent {} dropped {} | estimate {} kbit/s | rtt {} ms | loss {} % | sent {} KB total | nacks {} plis {}",
                        n.packets_sent,
                        n.send_drops,
                        n.estimate_bps
                            .map(|b| (b / 1000).to_string())
                            .unwrap_or("-".into()),
                        n.rtt_ms.map(|r| format!("{r:.1}")).unwrap_or("-".into()),
                        n.loss_percent
                            .map(|l| format!("{l:.1}"))
                            .unwrap_or("-".into()),
                        n.bytes_sent / 1024,
                        n.nacks,
                        n.plis,
                    );
                    written = 0;
                    last_net = Some(n);
                }
                PeerEvent::Disconnected => println!("ICE disconnected"),
                PeerEvent::Reconnected => println!("ICE reconnected"),
                // LAN only: everything is in the offer.
                PeerEvent::LocalCandidate(_)
                | PeerEvent::GatheringComplete
                | PeerEvent::InputOpen
                | PeerEvent::Input(_)
                | PeerEvent::InputClosed
                | PeerEvent::FilesOpen
                | PeerEvent::FilesText(_)
                | PeerEvent::FilesData(_)
                | PeerEvent::FilesWritable
                | PeerEvent::FilesClosed => {}
                PeerEvent::Video(_) => {}
                PeerEvent::Closed => {
                    println!("viewer closed the connection");
                    peer.close();
                    return;
                }
            }
        }
    }
    peer.close();
    if let Some(p) = pipeline {
        let _ = tokio::task::spawn_blocking(move || p.stop()).await;
    }
}
