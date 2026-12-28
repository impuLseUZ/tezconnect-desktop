//! The host side of a session: a str0m `Rtc` that sends one H.264 video track (and
//! opens the `input` data channel for stage 4), plus everything it talks over: the UDP
//! sockets of this computer's addresses and, through the server, TURN relays.
//!
//! Where the system's WebView has no WebRTC (Linux) the same type is also the viewer's
//! side: [`HostPeer::viewer`] answers offers and reports the video it receives as
//! [`PeerEvent::Video`] (see `crate::viewer`).
//!
//! str0m is sans-I/O: this type owns the sockets and feeds packets and timeouts into
//! the engine. Every mutation is followed by a full drain of `poll_output` (str0m's
//! single-mutation invariant) — see [`HostPeer::drain`].
//!
//! Candidates (sessions through the server):
//! * host — every LAN address, in the offer at once;
//! * server-reflexive — STUN from the same sockets, retried for about 4 s, answers are
//!   picked out of the received datagrams by transaction id; the mapped address from a
//!   TURN allocation stands in when STUN gives nothing;
//! * relayed — own TURN allocations over UDP (from the ICE sockets), TCP and TLS.
//!
//! The offer goes out immediately; later candidates are reported as
//! [`PeerEvent::LocalCandidate`] for trickling, then [`PeerEvent::GatheringComplete`].

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::bwe::{Bitrate, BweKind};
use str0m::channel::{ChannelData, ChannelId};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, KeyframeRequest, KeyframeRequestKind, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, CandidateKind, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::stun;
use super::turn::codec::{self, Message, method};
use super::turn::transport::{self, TurnLink, TurnNet};
use super::turn::{AllocEvent, Allocation, Credentials, TurnTransport, TurnUrl, parse_turn_url, relayable};
use crate::encoder::{EncodedFrame, MIN_BITRATE_BPS};
use crate::error::{AppError, AppResult};
use crate::files::FILES_CHANNEL;
use crate::server::protocol::IceServer;

/// Label of the data channel that carries keyboard and mouse events.
pub const INPUT_CHANNEL: &str = "input";
/// Data accepted by all channels together before it is acknowledged. Above the
/// 128 KiB default, so a file in flight (at most [`FILES_HIGH_WATER`]) and a long
/// clipboard message both fit and leave room for the mouse.
const SCTP_MAX_BUFFERED: usize = 4 * 1024 * 1024;
/// File bytes are queued only while the `files` channel holds less than this…
const FILES_HIGH_WATER: usize = 1024 * 1024;
/// …and the session hears again ([`PeerEvent::FilesWritable`]) below this.
const FILES_LOW_WATER: usize = 256 * 1024;
/// H.264 Constrained Baseline, level 3.1 in SDP. Levels are asymmetric, so the encoder
/// may use a higher level for large screens.
const H264_PROFILE_LEVEL_ID: u32 = 0x42e01f;
const H264_PT: u8 = 108;
const H264_RTX_PT: u8 = 109;
const UDP_BUFFER: usize = 2048;
/// Highest padding floor while the screen is still (see `set_desired_bitrate`).
const PADDING_FLOOR_BPS: u32 = 2_000_000;
/// Upper bound of due timeouts handled in one drain, so a busy engine cannot starve
/// the rest of the session loop.
const MAX_IMMEDIATE_TIMEOUTS: u32 = 1024;
/// STUN: total time per gathering round and the pauses between repeats.
const STUN_BUDGET: Duration = Duration::from_secs(4);
const STUN_RETRIES: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];
/// Gathering is reported complete after this even if a relay is still being set up.
const GATHER_CAP: Duration = Duration::from_secs(8);
/// UDP relays are allocated from at most this many local sockets.
const MAX_UDP_RELAYS: usize = 2;

/// A UDP datagram received on one of our sockets.
pub struct Datagram {
    pub at: Instant,
    pub source: SocketAddr,
    pub destination: SocketAddr,
    pub data: Vec<u8>,
}

/// A local candidate to trickle to the viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalCandidate {
    /// `candidate:…` line without the ufrag extension.
    pub candidate: String,
    pub ufrag: String,
    pub mid: String,
    pub kind: &'static str,
}

/// Something the session should react to.
#[derive(Debug, Clone, PartialEq)]
pub enum PeerEvent {
    /// ICE and DTLS are up; media can flow.
    Connected,
    /// ICE lost the path to the viewer (it may come back).
    Disconnected,
    /// ICE found a path again after `Disconnected`.
    Reconnected,
    /// The viewer asked for a keyframe (PLI/FIR) — its decoder lost the picture.
    KeyframeRequest,
    /// New estimate of the bitrate the network can carry towards the viewer.
    Estimate(u64),
    /// Periodic transport statistics.
    Stats(NetStats),
    /// A candidate found after the offer (server sessions trickle it).
    LocalCandidate(LocalCandidate),
    /// This gathering round is over (server sessions send `ice_complete`).
    GatheringComplete,
    /// The viewer opened the `input` data channel; the host may now tell it whether
    /// control is allowed.
    InputOpen,
    /// One message on the `input` channel from the viewer (not yet validated).
    Input(Vec<u8>),
    /// The `input` channel closed.
    InputClosed,
    /// The viewer opened the `files` data channel.
    FilesOpen,
    /// A text message on the `files` channel (not yet validated).
    FilesText(Vec<u8>),
    /// A binary message on the `files` channel: bytes of a file.
    FilesData(Vec<u8>),
    /// The `files` channel has room again.
    FilesWritable,
    /// The `files` channel closed.
    FilesClosed,
    /// The engine shut down (DTLS closed).
    Closed,
    /// Viewer only: one H.264 access unit (Annex-B) from the host.
    Video(VideoUnit),
}

/// Video as it arrives at the viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoUnit {
    pub data: Vec<u8>,
    /// False when packets before it were lost: the decoder needs a new keyframe.
    pub contiguous: bool,
}

/// Transport statistics for the session overlay and logs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetStats {
    pub rtt_ms: Option<f32>,
    pub loss_percent: Option<f32>,
    pub estimate_bps: Option<u64>,
    pub bytes_sent: u64,
    /// Viewer only, as are the two below: what arrived.
    pub bytes_received: u64,
    /// Loss of what arrived, in percent.
    pub loss_in_percent: Option<f32>,
    pub jitter_ms: Option<f32>,
    pub nacks: u64,
    pub plis: u64,
    pub packets_sent: u64,
    pub send_drops: u64,
    /// Selected candidate pair, e.g. `relay 93.184.216.34:51000 → srflx 1.2.3.4:49108`.
    pub path: Option<String>,
}

/// Hidden test switches.
#[derive(Debug, Clone, Copy, Default)]
pub struct PeerOptions {
    /// Offer relayed candidates only (`NEXDESK_HOST_RELAY_ONLY=1`).
    pub relay_only: bool,
}

/// Everything the peer receives: datagrams, TURN stream messages, gathering results.
pub enum NetInput {
    Datagram(Datagram),
    Turn(TurnNet),
    Gather(GatherMsg),
}

/// Results of the background part of gathering (DNS, TCP/TLS connections).
pub enum GatherMsg {
    StunServers(Vec<SocketAddr>),
    /// Allocate UDP relays at this server from the ICE sockets.
    UdpTurnServer(SocketAddr),
    Link(TurnLink),
    LinkFailed { transport: TurnTransport, error: String },
}

/// The receiving ends the session task waits on.
pub struct PeerInputs {
    datagrams: mpsc::Receiver<Datagram>,
    turn: mpsc::Receiver<TurnNet>,
    gather: mpsc::UnboundedReceiver<GatherMsg>,
}

impl PeerInputs {
    pub async fn recv(&mut self) -> Option<NetInput> {
        tokio::select! {
            biased;
            Some(d) = self.datagrams.recv() => Some(NetInput::Datagram(d)),
            Some(t) = self.turn.recv() => Some(NetInput::Turn(t)),
            Some(g) = self.gather.recv() => Some(NetInput::Gather(g)),
            else => None,
        }
    }
}

enum RelayLink {
    /// Allocated from ICE socket `n` (shared with host candidates).
    Udp(usize),
    Stream(TurnLink),
}

struct Relay {
    link: RelayLink,
    alloc: Allocation,
    /// The relayed candidate once allocated.
    candidate: Option<Candidate>,
}

impl Relay {
    fn transport(&self) -> TurnTransport {
        self.alloc.transport()
    }

    fn relay_addr(&self) -> Option<SocketAddr> {
        self.candidate.as_ref().map(Candidate::addr)
    }

    fn pending(&self) -> bool {
        !self.alloc.is_allocated() && !self.alloc.is_finished()
    }
}

struct StunQuery {
    socket: usize,
    server: SocketAddr,
    sends: usize,
    next_at: Instant,
    expires: Instant,
}

/// One gathering round (session start or ICE restart).
struct Gathering {
    started: Instant,
    stun: HashMap<[u8; 12], StunQuery>,
    /// The STUN server list arrived (possibly empty).
    stun_known: bool,
    /// TURN servers whose connection result is still to come.
    links_pending: usize,
    complete: bool,
}

pub struct HostPeer {
    rtc: Rtc,
    sockets: Vec<Arc<UdpSocket>>,
    socket_addrs: Vec<SocketAddr>,
    readers: Vec<JoinHandle<()>>,
    /// The video track; the viewer learns it from the offer.
    video: Option<Mid>,
    mid: String,
    pt: Option<Pt>,
    pending: Option<SdpPendingOffer>,
    timeout: Instant,
    connected: bool,
    ice_lost: bool,
    stats: NetStats,
    options: PeerOptions,
    turn_tx: mpsc::Sender<TurnNet>,
    gather_tx: mpsc::UnboundedSender<GatherMsg>,
    gather_tasks: Vec<JoinHandle<()>>,
    ice: Vec<IceServer>,
    credentials: Option<Credentials>,
    gathering: Option<Gathering>,
    srflx: Vec<(SocketAddr, SocketAddr)>,
    relays: Vec<Relay>,
    next_link: usize,
    remote_kinds: HashMap<SocketAddr, &'static str>,
    remote_ips: HashSet<IpAddr>,
    selected: Option<(SocketAddr, SocketAddr)>,
    /// The `input` data channel, once open.
    input_channel: Option<ChannelId>,
    /// The `files` data channel, once open.
    files_channel: Option<ChannelId>,
    out: Vec<PeerEvent>,
}

async fn bind_sockets(ips: &[IpAddr]) -> AppResult<Vec<Arc<UdpSocket>>> {
    let mut sockets = Vec::new();
    for ip in ips {
        match UdpSocket::bind(SocketAddr::new(*ip, 0)).await {
            Ok(s) => sockets.push(Arc::new(s)),
            Err(e) => tracing::warn!(%ip, "cannot open a UDP socket: {e}"),
        }
    }
    if sockets.is_empty() {
        return Err(AppError::Platform(
            "no usable local network address for the video connection".into(),
        ));
    }
    Ok(sockets)
}

fn spawn_reader(socket: Arc<UdpSocket>, tx: mpsc::Sender<Datagram>) -> AppResult<JoinHandle<()>> {
    let destination = socket.local_addr()?;
    Ok(tokio::spawn(async move {
        let mut buf = vec![0u8; UDP_BUFFER];
        loop {
            match socket.recv_from(&mut buf).await {
                Ok((n, source)) => {
                    let datagram = Datagram {
                        at: Instant::now(),
                        source,
                        destination,
                        data: buf[..n].to_vec(),
                    };
                    if tx.send(datagram).await.is_err() {
                        break;
                    }
                }
                // Windows reports an earlier ICMP "port unreachable" as a receive error.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                Err(e) => {
                    tracing::warn!(%destination, "UDP receive failed: {e}");
                    break;
                }
            }
        }
    }))
}

fn kind_label(kind: CandidateKind) -> &'static str {
    match kind {
        CandidateKind::Host => "host",
        CandidateKind::ServerReflexive => "srflx",
        CandidateKind::PeerReflexive => "prflx",
        CandidateKind::Relayed => "relay",
    }
}

/// `candidate:…` without str0m's ` ufrag …` extension (the ufrag travels separately).
fn candidate_line(c: &Candidate) -> String {
    let line = c.to_sdp_string();
    match line.find(" ufrag ") {
        Some(i) => line[..i].to_string(),
        None => line,
    }
}

/// The first `a=mid:` of an SDP (BUNDLE: every candidate belongs to it).
fn first_mid(sdp: &str) -> String {
    sdp.lines()
        .find_map(|l| l.trim().strip_prefix("a=mid:"))
        .unwrap_or("0")
        .to_string()
}

/// The credentials and one URL per transport from the session's ICE servers.
fn turn_servers(ice: &[IceServer]) -> Option<(Credentials, Vec<TurnUrl>)> {
    for server in ice {
        let (Some(username), Some(password)) = (&server.username, &server.credential) else {
            continue;
        };
        let mut urls: Vec<TurnUrl> = Vec::new();
        for url in server.urls.iter().filter_map(|u| parse_turn_url(u)) {
            if !urls.iter().any(|u| u.transport == url.transport) {
                urls.push(url);
            }
        }
        if !urls.is_empty() {
            let credentials = Credentials { username: username.clone(), password: password.clone() };
            return Some((credentials, urls));
        }
    }
    None
}

impl HostPeer {
    /// Opens the sockets and creates the offer with the host candidates.
    /// Returns the peer, the offer SDP and the inputs to wait on.
    pub async fn new(
        lan_ips: &[IpAddr],
        initial_bitrate: u32,
        options: PeerOptions,
    ) -> AppResult<(Self, String, PeerInputs)> {
        let (mut peer, inputs) = Self::open(lan_ips, Some(initial_bitrate), options).await?;
        let mut change = peer.rtc.sdp_api();
        let video = change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        change.add_channel(INPUT_CHANNEL.into());
        change.add_channel(FILES_CHANNEL.into());
        let (offer, pending) = change
            .apply()
            .ok_or_else(|| AppError::Internal("WebRTC offer has no changes".into()))?;
        let offer = offer.to_sdp_string();
        peer.video = Some(video);
        peer.mid = first_mid(&offer);
        peer.pending = Some(pending);
        peer.drain()?;
        Ok((peer, offer, inputs))
    }

    /// The viewer's end: opens the sockets and waits for the host's offer
    /// ([`HostPeer::answer`]).
    pub async fn viewer(lan_ips: &[IpAddr], options: PeerOptions) -> AppResult<(Self, PeerInputs)> {
        Self::open(lan_ips, None, options).await
    }

    /// Sockets, engine and local candidates; `bitrate` turns on bandwidth estimation for
    /// the side that sends video.
    async fn open(
        lan_ips: &[IpAddr],
        bitrate: Option<u32>,
        options: PeerOptions,
    ) -> AppResult<(Self, PeerInputs)> {
        let sockets = bind_sockets(lan_ips).await?;
        let socket_addrs = sockets
            .iter()
            .map(|s| s.local_addr())
            .collect::<std::io::Result<Vec<_>>>()?;

        let mut config = Rtc::builder()
            .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
            .clear_codecs()
            .enable_bwe(bitrate.map(|b| Bitrate::bps(u64::from(b))))
            .set_sctp_max_buffered_amount(SCTP_MAX_BUFFERED)
            .set_stats_interval(Some(Duration::from_secs(1)));
        config.codec_config().add_h264(
            H264_PT.into(),
            Some(H264_RTX_PT.into()),
            true,
            H264_PROFILE_LEVEL_ID,
        );
        let now = Instant::now();
        let mut rtc = config.build(now);

        if !options.relay_only {
            for addr in &socket_addrs {
                let candidate = Candidate::host(*addr, "udp")
                    .map_err(|e| AppError::Internal(format!("ICE candidate {addr}: {e}")))?;
                rtc.add_local_candidate(candidate);
            }
        }

        let (tx, datagrams) = mpsc::channel(256);
        let mut readers = Vec::with_capacity(sockets.len());
        for socket in &sockets {
            readers.push(spawn_reader(Arc::clone(socket), tx.clone())?);
        }
        let (turn_tx, turn) = mpsc::channel(256);
        let (gather_tx, gather) = mpsc::unbounded_channel();

        let peer = Self {
            rtc,
            sockets,
            socket_addrs,
            readers,
            video: None,
            mid: "0".into(),
            pt: None,
            pending: None,
            timeout: now,
            connected: false,
            ice_lost: false,
            stats: NetStats::default(),
            options,
            turn_tx,
            gather_tx,
            gather_tasks: Vec::new(),
            ice: Vec::new(),
            credentials: None,
            gathering: None,
            srflx: Vec::new(),
            relays: Vec::new(),
            next_link: 0,
            remote_kinds: HashMap::new(),
            remote_ips: HashSet::new(),
            selected: None,
            input_channel: None,
            files_channel: None,
            out: Vec::new(),
        };
        if options.relay_only {
            tracing::info!("relay-only mode: local addresses are not offered");
        } else {
            tracing::info!(host = ?peer.socket_addrs, "host candidates");
        }
        Ok((peer, PeerInputs { datagrams, turn, gather }))
    }

    /// Viewer: answers the host's offer, the first one or an ICE restart. Local
    /// candidates known by now are in the answer; [`HostPeer::start_gathering`] or
    /// [`HostPeer::regather`] finds the others.
    pub fn answer(&mut self, offer: &str) -> AppResult<(String, Vec<PeerEvent>)> {
        let parsed = SdpOffer::from_sdp_string(offer)
            .map_err(|e| AppError::validation(format!("invalid offer from the host: {e}")))?;
        let restart = !self.remote_kinds.is_empty() || self.connected;
        let answer = self
            .rtc
            .sdp_api()
            .accept_offer(parsed)
            .map_err(|e| AppError::Platform(format!("the host's offer was not accepted: {e}")))?
            .to_sdp_string();
        self.mid = first_mid(offer);
        if restart {
            // Reaching "connected" again is reported as `Reconnected`.
            self.ice_lost = true;
            self.remote_kinds.clear();
            self.remote_ips.clear();
            self.selected = None;
        }
        self.note_candidates(offer);
        Ok((answer, self.drain()?))
    }

    /// Viewer, after answering an ICE restart: replaces the relays if there are new TURN
    /// credentials, and looks again for what is missing.
    pub fn regather(&mut self, fresh_relays: bool) -> AppResult<Vec<PeerEvent>> {
        if fresh_relays {
            let now = Instant::now();
            for index in 0..self.relays.len() {
                if let Some(c) = self.relays[index].candidate.take() {
                    self.rtc.direct_api().invalidate_candidate(&c);
                }
                self.relays[index].alloc.close(now);
                self.pump_relay(index, now);
            }
            self.relays.clear();
        }
        self.gather_missing();
        self.drain()
    }

    /// Viewer: asks the host for a keyframe (a decoder that lost the picture).
    pub fn request_keyframe(&mut self) -> AppResult<Vec<PeerEvent>> {
        if let Some(mut writer) = self.video.and_then(|mid| self.rtc.writer(mid))
            && let Err(e) = writer.request_keyframe(None, KeyframeRequestKind::Pli)
        {
            tracing::debug!("cannot ask for a keyframe: {e}");
        }
        self.drain()
    }

    /// Starts gathering server-reflexive and relayed candidates (sessions through the
    /// server). Results arrive as [`PeerEvent::LocalCandidate`].
    pub fn start_gathering(&mut self, ice: &[IceServer]) {
        self.ice = ice.to_vec();
        let turn = turn_servers(ice);
        self.credentials = turn.as_ref().map(|(c, _)| c.clone());
        self.gather(!self.options.relay_only, true);
        if turn.is_none() {
            tracing::warn!("the server sent no TURN credentials; no relay for this session");
        }
    }

    /// One gathering round: STUN and/or TURN.
    fn gather(&mut self, stun: bool, turn: bool) {
        let now = Instant::now();
        let urls = if turn {
            turn_servers(&self.ice).map(|(_, urls)| urls).unwrap_or_default()
        } else {
            Vec::new()
        };
        tracing::info!(
            stun,
            turn = ?urls.iter().map(|u| u.transport.label()).collect::<Vec<_>>(),
            "gathering candidates"
        );
        self.gathering = Some(Gathering {
            started: now,
            stun: HashMap::new(),
            stun_known: !stun,
            links_pending: urls.len(),
            complete: false,
        });
        if stun {
            let ice = self.ice.clone();
            let tx = self.gather_tx.clone();
            self.gather_tasks.push(tokio::spawn(async move {
                let servers = stun::stun_servers(&ice).await;
                let _ = tx.send(GatherMsg::StunServers(servers));
            }));
        }
        for url in urls {
            let id = self.next_link;
            self.next_link += 1;
            let tx = self.gather_tx.clone();
            let turn_tx = self.turn_tx.clone();
            self.gather_tasks.push(tokio::spawn(async move {
                let Some(server) = transport::resolve(&url).await.into_iter().next() else {
                    let _ = tx.send(GatherMsg::LinkFailed {
                        transport: url.transport,
                        error: format!("cannot resolve {}", url.host),
                    });
                    return;
                };
                let msg = match url.transport {
                    TurnTransport::Udp => GatherMsg::UdpTurnServer(server),
                    _ => match transport::connect(id, &url, server, turn_tx).await {
                        Ok(link) => GatherMsg::Link(link),
                        Err(e) => GatherMsg::LinkFailed { transport: url.transport, error: e.to_string() },
                    },
                };
                let _ = tx.send(msg);
            }));
        }
        self.check_gathering(now);
    }

    pub fn accept_answer(&mut self, sdp: &str) -> AppResult<Vec<PeerEvent>> {
        let answer = SdpAnswer::from_sdp_string(sdp)
            .map_err(|e| AppError::validation(format!("invalid answer from the viewer: {e}")))?;
        let pending = self
            .pending
            .take()
            .ok_or_else(|| AppError::Internal("answer received twice".into()))?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| {
                AppError::Platform(format!("the viewer's answer was not accepted: {e}"))
            })?;
        self.pt = self.video.and_then(|mid| self.rtc.writer(mid)).and_then(|w| {
            w.payload_params()
                .find(|p| p.spec().codec == Codec::H264)
                .map(|p| p.pt())
        });
        if self.pt.is_none() {
            return Err(AppError::Platform(
                "the viewer cannot decode H.264 video".into(),
            ));
        }
        self.note_candidates(sdp);
        self.drain()
    }

    /// Remembers the other side's candidates listed in its SDP.
    fn note_candidates(&mut self, sdp: &str) {
        let now = Instant::now();
        for line in sdp.lines().filter_map(|l| l.trim().strip_prefix("a=")) {
            if line.starts_with("candidate:")
                && let Ok(c) = Candidate::from_sdp_string(line)
            {
                self.note_remote(&c, now);
            }
        }
    }

    /// Adds a candidate the viewer trickled through the server. Call after the answer
    /// was accepted (earlier ones are buffered by the session).
    pub fn add_remote_candidate(&mut self, line: &str) -> AppResult<Vec<PeerEvent>> {
        let line = line.trim().trim_start_matches("a=");
        match Candidate::from_sdp_string(line) {
            Ok(candidate) => {
                self.note_remote(&candidate, Instant::now());
                self.rtc.add_remote_candidate(candidate);
                self.drain()
            }
            Err(e) => {
                tracing::debug!("ignoring an unusable remote candidate: {e}");
                Ok(Vec::new())
            }
        }
    }

    /// Remembers a viewer candidate and lets the relays accept traffic from it.
    fn note_remote(&mut self, c: &Candidate, now: Instant) {
        self.remote_kinds.insert(c.addr(), kind_label(c.kind()));
        let ip = c.addr().ip();
        if self.remote_ips.insert(ip) {
            for index in 0..self.relays.len() {
                self.relays[index].alloc.add_permission(ip, now);
                self.pump_relay(index, now);
            }
        }
    }

    /// ICE restart: new credentials and a new offer. With `fresh_relays` the relays are
    /// released and allocated again (new TURN credentials); otherwise every current
    /// candidate is kept and only what is missing is gathered again.
    pub fn restart(&mut self, fresh_relays: bool) -> AppResult<(String, Vec<PeerEvent>)> {
        let now = Instant::now();
        let keep = !fresh_relays;
        if fresh_relays {
            for index in 0..self.relays.len() {
                self.relays[index].alloc.close(now);
                self.pump_relay(index, now);
            }
            self.relays.clear();
        }
        let mut api = self.rtc.sdp_api();
        api.ice_restart(keep);
        let (offer, pending) = api
            .apply()
            .ok_or_else(|| AppError::Internal("ICE restart produced no offer".into()))?;
        self.pending = Some(pending);
        // Reaching "connected" again is reported as `Reconnected`.
        self.ice_lost = true;
        self.remote_kinds.clear();
        self.remote_ips.clear();
        self.selected = None;

        if fresh_relays {
            // The local candidates were cleared: offer the known ones again by trickle.
            if !self.options.relay_only {
                for addr in self.socket_addrs.clone() {
                    if let Ok(c) = Candidate::host(addr, "udp") {
                        self.add_local(c);
                    }
                }
                for (base, mapped) in self.srflx.clone() {
                    if let Ok(c) = Candidate::server_reflexive(mapped, base, "udp") {
                        self.add_local(c);
                    }
                }
            }
            self.gather(false, true);
        } else {
            self.gather_missing();
        }
        let events = self.drain()?;
        Ok((offer.to_sdp_string(), events))
    }

    /// A gathering round for the candidates an ICE restart does not have already.
    fn gather_missing(&mut self) {
        let need_stun = !self.options.relay_only && self.srflx.is_empty();
        let need_turn = self.credentials.is_some()
            && !self.relays.iter().any(|r| r.alloc.is_allocated() || r.pending());
        if need_stun || need_turn {
            self.gather(need_stun, need_turn);
        } else {
            self.out.push(PeerEvent::GatheringComplete);
        }
    }

    /// Replaces the TURN credentials (renewal before they expire).
    pub fn update_ice_servers(&mut self, ice: &[IceServer]) {
        self.ice = ice.to_vec();
        self.credentials = turn_servers(ice).map(|(c, _)| c);
    }

    /// Whether the selected pair goes through a TURN relay (either side).
    pub fn is_relayed(&self) -> bool {
        self.selected.is_some_and(|(local, remote)| {
            self.local_kind(local) == "relay" || self.remote_kinds.get(&remote) == Some(&"relay")
        })
    }

    /// When the engine next needs [`HostPeer::handle_timeout`].
    pub fn deadline(&self) -> Instant {
        let mut at = self.timeout;
        if let Some(g) = &self.gathering {
            for q in g.stun.values() {
                at = at.min(q.next_at);
            }
            if !g.complete {
                at = at.min(g.started + GATHER_CAP);
            }
        }
        for r in &self.relays {
            if let Some(t) = r.alloc.poll_timeout() {
                at = at.min(t);
            }
        }
        at
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    pub fn handle_input(&mut self, input: NetInput) -> AppResult<Vec<PeerEvent>> {
        match input {
            NetInput::Datagram(d) => self.handle_datagram(d),
            NetInput::Turn(t) => {
                self.handle_turn(t);
                self.drain()
            }
            NetInput::Gather(g) => {
                self.handle_gather(g);
                self.drain()
            }
        }
    }

    fn handle_datagram(&mut self, d: Datagram) -> AppResult<Vec<PeerEvent>> {
        let now = Instant::now();
        let socket = self.socket_addrs.iter().position(|a| *a == d.destination);
        // TURN over UDP shares the ICE sockets: ChannelData and TURN methods go to the
        // relay, STUN answers to our gathering, everything else to str0m.
        if let Some(index) = socket {
            if codec::is_channel_data(&d.data) {
                self.feed_udp_relay(index, &d.data, now);
                return self.drain();
            }
            if codec::is_stun(&d.data) {
                let transaction: [u8; 12] = d.data[8..20].try_into().expect("STUN header");
                if self.gathering.as_ref().is_some_and(|g| g.stun.contains_key(&transaction)) {
                    self.on_stun_answer(transaction, &d.data, now);
                    return self.drain();
                }
                if let Some(m) = Message::parse(&d.data)
                    && matches!(
                        m.method,
                        method::ALLOCATE
                            | method::REFRESH
                            | method::CREATE_PERMISSION
                            | method::CHANNEL_BIND
                            | method::DATA
                    )
                {
                    self.feed_udp_relay(index, &d.data, now);
                    return self.drain();
                }
            }
        }
        let Ok(contents) = d.data.as_slice().try_into() else {
            // Not STUN/DTLS/RTP — stray traffic on our port.
            return Ok(Vec::new());
        };
        let input = Input::Receive(
            d.at,
            Receive {
                proto: Protocol::Udp,
                source: d.source,
                destination: d.destination,
                contents,
            },
        );
        if !self.rtc.accepts(&input) {
            return Ok(Vec::new());
        }
        self.rtc
            .handle_input(input)
            .map_err(|e| AppError::Platform(format!("WebRTC: {e}")))?;
        self.drain()
    }

    fn feed_udp_relay(&mut self, socket: usize, data: &[u8], now: Instant) {
        if let Some(index) = self
            .relays
            .iter()
            .position(|r| matches!(r.link, RelayLink::Udp(s) if s == socket))
        {
            self.relays[index].alloc.handle_input(data, now);
            self.pump_relay(index, now);
        }
    }

    fn handle_turn(&mut self, t: TurnNet) {
        let now = Instant::now();
        match t {
            TurnNet::Message { link, data } => {
                if let Some(index) = self.stream_relay(link) {
                    self.relays[index].alloc.handle_input(&data, now);
                    self.pump_relay(index, now);
                }
            }
            TurnNet::Closed { link, error } => {
                if let Some(index) = self.stream_relay(link) {
                    let relay = self.relays.remove(index);
                    tracing::warn!(transport = relay.transport().label(), "TURN connection lost: {error}");
                    if let Some(c) = &relay.candidate {
                        self.rtc.direct_api().invalidate_candidate(c);
                    }
                    self.check_gathering(now);
                }
            }
        }
    }

    fn stream_relay(&self, link: usize) -> Option<usize> {
        self.relays
            .iter()
            .position(|r| matches!(&r.link, RelayLink::Stream(l) if l.id == link))
    }

    fn handle_gather(&mut self, g: GatherMsg) {
        let now = Instant::now();
        match g {
            GatherMsg::StunServers(servers) => {
                if servers.is_empty() {
                    tracing::warn!("no usable STUN server for this session");
                }
                if let Some(gathering) = &mut self.gathering {
                    gathering.stun_known = true;
                    for (socket, addr) in self.socket_addrs.iter().enumerate() {
                        for server in &servers {
                            let transaction: [u8; 12] = rand::random();
                            send_udp(&self.sockets[socket], &stun::binding_request(&transaction), *server, *addr);
                            gathering.stun.insert(
                                transaction,
                                StunQuery {
                                    socket,
                                    server: *server,
                                    sends: 1,
                                    next_at: now + STUN_RETRIES[0],
                                    expires: gathering.started + STUN_BUDGET,
                                },
                            );
                        }
                    }
                }
            }
            GatherMsg::UdpTurnServer(server) => {
                self.link_done();
                if let Some(credentials) = self.credentials.clone() {
                    for socket in 0..self.sockets.len().min(MAX_UDP_RELAYS) {
                        let mut alloc = Allocation::new(TurnTransport::Udp, server, credentials.clone());
                        alloc.start(now);
                        self.relays.push(Relay { link: RelayLink::Udp(socket), alloc, candidate: None });
                        self.pump_relay(self.relays.len() - 1, now);
                    }
                }
            }
            GatherMsg::Link(link) => {
                self.link_done();
                if let Some(credentials) = self.credentials.clone() {
                    let mut alloc = Allocation::new(link.transport, link.server, credentials);
                    alloc.start(now);
                    self.relays.push(Relay { link: RelayLink::Stream(link), alloc, candidate: None });
                    self.pump_relay(self.relays.len() - 1, now);
                }
            }
            GatherMsg::LinkFailed { transport, error } => {
                self.link_done();
                tracing::warn!(transport = transport.label(), "cannot reach the TURN server: {error}");
            }
        }
        self.check_gathering(now);
    }

    fn link_done(&mut self) {
        if let Some(g) = &mut self.gathering {
            g.links_pending = g.links_pending.saturating_sub(1);
        }
    }

    fn on_stun_answer(&mut self, transaction: [u8; 12], data: &[u8], now: Instant) {
        let Some(gathering) = &mut self.gathering else { return };
        let Some(query) = gathering.stun.get(&transaction) else { return };
        let Some(mapped) = stun::parse_binding_response(data, &transaction) else { return };
        let socket = query.socket;
        let server = query.server;
        // One answer per socket is enough.
        gathering.stun.retain(|_, q| q.socket != socket);
        let base = self.socket_addrs[socket];
        if mapped == base {
            // No NAT towards the STUN server (e.g. it is on this network).
            tracing::info!(addr = %base, %server, "the STUN server sees this address unchanged");
        } else {
            self.add_srflx(base, mapped, "STUN");
        }
        self.check_gathering(now);
    }

    fn add_srflx(&mut self, base: SocketAddr, mapped: SocketAddr, source: &str) {
        if self.srflx.iter().any(|(b, m)| *b == base && *m == mapped) {
            return;
        }
        match Candidate::server_reflexive(mapped, base, "udp") {
            Ok(c) => {
                self.srflx.push((base, mapped));
                tracing::info!(%base, public = %mapped, source, "public video connection candidate");
                if !self.options.relay_only {
                    self.add_local(c);
                }
            }
            Err(e) => tracing::warn!(%mapped, "unusable public address: {e}"),
        }
    }

    /// Adds a local candidate to the engine and queues it for trickling.
    fn add_local(&mut self, c: Candidate) -> bool {
        let kind = kind_label(c.kind());
        let ufrag = self.rtc.direct_api().local_ice_credentials().ufrag;
        match self.rtc.add_local_candidate(c) {
            Some(added) => {
                let candidate = candidate_line(added);
                self.out.push(PeerEvent::LocalCandidate(LocalCandidate {
                    candidate,
                    ufrag,
                    mid: self.mid.clone(),
                    kind,
                }));
                true
            }
            None => false,
        }
    }

    /// Sends what an allocation queued and handles what it reported.
    fn pump_relay(&mut self, index: usize, now: Instant) {
        let mut events = Vec::new();
        {
            let relay = &mut self.relays[index];
            while let Some(bytes) = relay.alloc.poll_transmit() {
                match &relay.link {
                    RelayLink::Udp(socket) => {
                        send_udp(&self.sockets[*socket], &bytes, relay.alloc.server(), self.socket_addrs[*socket]);
                    }
                    RelayLink::Stream(link) => {
                        link.send(bytes);
                    }
                }
            }
            while let Some(event) = relay.alloc.poll_event() {
                events.push(event);
            }
        }
        for event in events {
            self.on_alloc_event(index, event, now);
        }
    }

    fn on_alloc_event(&mut self, index: usize, event: AllocEvent, now: Instant) {
        let transport = self.relays[index].transport();
        match event {
            AllocEvent::Allocated { relay, mapped, lifetime } => {
                // One reliable relay is enough: TCP and TLS reach the same server.
                if transport != TurnTransport::Udp
                    && self.relays.iter().any(|r| r.transport() != TurnTransport::Udp && r.candidate.is_some())
                {
                    tracing::info!(transport = transport.label(), %relay, "extra TURN relay released");
                    self.relays[index].alloc.close(now);
                    self.pump_relay(index, now);
                    return;
                }
                tracing::info!(
                    transport = transport.label(),
                    %relay,
                    lifetime_s = lifetime.as_secs(),
                    "TURN relay ready"
                );
                let local = match &self.relays[index].link {
                    RelayLink::Udp(socket) => self.socket_addrs[*socket],
                    RelayLink::Stream(link) => link.local,
                };
                match Candidate::relayed(relay, local, "udp") {
                    Ok(c) => {
                        self.relays[index].candidate = Some(c.clone());
                        self.add_local(c);
                    }
                    Err(e) => tracing::warn!(%relay, "unusable relay address: {e}"),
                }
                for ip in self.remote_ips.clone() {
                    self.relays[index].alloc.add_permission(ip, now);
                }
                // The relay's view of our address stands in for a lost STUN answer.
                if let (RelayLink::Udp(socket), Some(mapped)) = (&self.relays[index].link, mapped) {
                    let base = self.socket_addrs[*socket];
                    if mapped != base && !self.srflx.iter().any(|(b, _)| *b == base) {
                        self.add_srflx(base, mapped, "TURN");
                    }
                }
                self.pump_relay(index, now);
            }
            AllocEvent::Data { peer, data } => {
                let Some(relay_addr) = self.relays[index].relay_addr() else { return };
                let Ok(contents) = data.as_slice().try_into() else { return };
                let input = Input::Receive(
                    now,
                    Receive { proto: Protocol::Udp, source: peer, destination: relay_addr, contents },
                );
                if self.rtc.accepts(&input)
                    && let Err(e) = self.rtc.handle_input(input)
                {
                    tracing::debug!("relayed packet rejected: {e}");
                }
            }
            AllocEvent::PermissionDenied { ip, code } => {
                tracing::debug!(%ip, code, transport = transport.label(), "TURN permission refused");
            }
            AllocEvent::Failed { code, reason } => {
                let was_ready = self.relays[index].candidate.is_some();
                tracing::warn!(transport = transport.label(), ?code, was_ready, "TURN relay failed: {reason}");
                if let Some(c) = self.relays[index].candidate.take() {
                    self.rtc.direct_api().invalidate_candidate(&c);
                }
            }
            AllocEvent::Closed => {}
        }
        self.check_gathering(now);
    }

    /// Reports the end of the round once STUN and TURN have answered (or the cap passed).
    fn check_gathering(&mut self, now: Instant) {
        let relays_pending = self.relays.iter().any(Relay::pending);
        let Some(g) = &mut self.gathering else { return };
        if g.complete {
            return;
        }
        let stun_done = g.stun_known && g.stun.is_empty();
        let turn_done = g.links_pending == 0 && !relays_pending;
        let capped = now >= g.started + GATHER_CAP;
        if (stun_done && turn_done) || capped {
            g.complete = true;
            g.stun.clear();
            let srflx = self.srflx.len();
            let relays: Vec<String> = self
                .relays
                .iter()
                .filter_map(|r| r.relay_addr().map(|a| format!("{} {a}", r.transport().label())))
                .collect();
            tracing::info!(
                host = if self.options.relay_only { 0 } else { self.socket_addrs.len() },
                srflx,
                relay = ?relays,
                capped,
                "candidate gathering finished"
            );
            if srflx == 0 && !self.options.relay_only {
                tracing::warn!("no public address found (STUN and TURN gave none); remote viewers need a relay");
            }
            self.out.push(PeerEvent::GatheringComplete);
        }
    }

    fn gathering_timeouts(&mut self, now: Instant) {
        let Some(g) = &mut self.gathering else { return };
        let mut resend = Vec::new();
        g.stun.retain(|transaction, q| {
            if q.next_at > now {
                return true;
            }
            if now >= q.expires {
                return false;
            }
            if q.sends <= STUN_RETRIES.len() {
                resend.push((*transaction, q.socket, q.server));
                q.next_at = STUN_RETRIES
                    .get(q.sends)
                    .map(|d| now + *d)
                    .unwrap_or(q.expires)
                    .min(q.expires);
                q.sends += 1;
            } else {
                q.next_at = q.expires;
            }
            true
        });
        for (transaction, socket, server) in resend {
            send_udp(&self.sockets[socket], &stun::binding_request(&transaction), server, self.socket_addrs[socket]);
        }
    }

    pub fn handle_timeout(&mut self) -> AppResult<Vec<PeerEvent>> {
        let now = Instant::now();
        self.gathering_timeouts(now);
        for index in 0..self.relays.len() {
            self.relays[index].alloc.handle_timeout(now);
            self.pump_relay(index, now);
        }
        self.relays.retain(|r| !r.alloc.is_finished());
        self.check_gathering(now);
        self.rtc
            .handle_input(Input::Timeout(now))
            .map_err(|e| AppError::Platform(format!("WebRTC: {e}")))?;
        self.drain()
    }

    /// Sends one encoded frame. Frames before the connection is up are skipped.
    pub fn write_frame(&mut self, frame: EncodedFrame) -> AppResult<Vec<PeerEvent>> {
        let Some(pt) = self.pt else {
            return Ok(Vec::new());
        };
        if !self.connected {
            return Ok(Vec::new());
        }
        let Some(writer) = self.video.and_then(|mid| self.rtc.writer(mid)) else {
            return Ok(Vec::new());
        };
        let rtp_ticks = u64::try_from(frame.pts_us).unwrap_or(0) * 9 / 100; // µs → 90 kHz
        let latency = Duration::from_micros(u64::try_from(frame.latency_us).unwrap_or(0));
        let now = Instant::now();
        let wallclock = now.checked_sub(latency).unwrap_or(now);
        writer
            .write(
                pt,
                wallclock,
                MediaTime::new(rtp_ticks, Frequency::NINETY_KHZ),
                frame.data,
            )
            .map_err(|e| AppError::Platform(format!("cannot send video: {e}")))?;
        self.drain()
    }

    /// Sends a text message to the viewer on the `input` channel. False when the channel
    /// is not open or its buffer is full.
    pub fn send_input_message(&mut self, text: &str) -> AppResult<(bool, Vec<PeerEvent>)> {
        let sent = match self.input_channel.and_then(|id| self.rtc.channel(id)) {
            Some(mut channel) => channel
                .write(false, text.as_bytes())
                .map_err(|e| AppError::Platform(format!("cannot send on the input channel: {e}")))?,
            None => false,
        };
        Ok((sent, self.drain()?))
    }

    /// Sends one message on the `files` channel. False when the channel is not open or
    /// all channels together hold too much.
    pub fn send_files_message(&mut self, binary: bool, data: &[u8]) -> AppResult<(bool, Vec<PeerEvent>)> {
        let sent = match self.files_channel.and_then(|id| self.rtc.channel(id)) {
            Some(mut channel) => channel
                .write(binary, data)
                .map_err(|e| AppError::Platform(format!("cannot send on the files channel: {e}")))?,
            None => false,
        };
        Ok((sent, self.drain()?))
    }

    /// Whether more file bytes may be queued now.
    pub fn files_writable(&mut self) -> bool {
        match self.files_channel.and_then(|id| self.rtc.channel(id)) {
            Some(mut channel) => channel.buffered_amount() < FILES_HIGH_WATER,
            None => false,
        }
    }

    /// Tells the estimator what the encoder would like to send.
    ///
    /// A still desktop produces almost no data, and the estimate would sink with it;
    /// the next burst of activity would then start blurry. Padding up to a modest floor
    /// keeps the estimate warm (Chrome does the same for screen sharing).
    pub fn set_desired_bitrate(&mut self, desired: u32) -> AppResult<Vec<PeerEvent>> {
        let floor = (desired / 2).clamp(MIN_BITRATE_BPS, PADDING_FLOOR_BPS);
        self.rtc.bwe().set_bitrate(
            Bitrate::bps(u64::from(floor)),
            Bitrate::bps(u64::from(desired)),
        );
        self.drain()
    }

    /// Starts a graceful WebRTC shutdown (DTLS close notify) and releases the relays.
    pub fn close(&mut self) {
        if let Err(e) = self.rtc.close() {
            tracing::debug!("WebRTC close: {e}");
        }
        let now = Instant::now();
        for index in 0..self.relays.len() {
            self.relays[index].alloc.close(now);
            self.pump_relay(index, now);
        }
        let _ = self.drain();
    }

    fn local_kind(&self, addr: SocketAddr) -> &'static str {
        if self.socket_addrs.contains(&addr) {
            "host"
        } else if self.relays.iter().any(|r| r.relay_addr() == Some(addr)) {
            "relay"
        } else if self.srflx.iter().any(|(_, m)| *m == addr) {
            "srflx"
        } else {
            "?"
        }
    }

    /// Drives the engine until it only waits for time or input: sends every queued
    /// datagram and collects events.
    fn drain(&mut self) -> AppResult<Vec<PeerEvent>> {
        let mut events = std::mem::take(&mut self.out);
        let mut immediate = 0;
        loop {
            let output = self
                .rtc
                .poll_output()
                .map_err(|e| AppError::Platform(format!("WebRTC: {e}")))?;
            match output {
                Output::Timeout(t) => {
                    // The pacer asks for an immediate timeout after every packet. Going
                    // through an OS timer for that costs several milliseconds per packet
                    // on Windows and caps the send rate, so due timeouts are fed at once.
                    let now = Instant::now();
                    if t <= now && immediate < MAX_IMMEDIATE_TIMEOUTS {
                        immediate += 1;
                        self.rtc
                            .handle_input(Input::Timeout(now))
                            .map_err(|e| AppError::Platform(format!("WebRTC: {e}")))?;
                        continue;
                    }
                    self.timeout = t;
                    events.append(&mut self.out);
                    return Ok(events);
                }
                Output::Transmit(t) => {
                    if let Some(socket) = self.socket_addrs.iter().position(|a| *a == t.source) {
                        // Non-blocking send; a full socket buffer drops the packet, which
                        // NACK/PLI recover — same as loss on the wire.
                        match self.sockets[socket].try_send_to(&t.contents, t.destination) {
                            Ok(_) => self.stats.packets_sent += 1,
                            Err(e) => {
                                self.stats.send_drops += 1;
                                if e.kind() != std::io::ErrorKind::WouldBlock {
                                    tracing::debug!(to = %t.destination, "UDP send failed: {e}");
                                }
                            }
                        }
                    } else if let Some(index) =
                        self.relays.iter().position(|r| r.relay_addr() == Some(t.source))
                    {
                        // The server would refuse private addresses anyway.
                        if !relayable(t.destination.ip()) {
                            continue;
                        }
                        let now = Instant::now();
                        if let Some(bytes) = self.relays[index].alloc.wrap(t.destination, &t.contents, now) {
                            let relay = &self.relays[index];
                            let sent = match &relay.link {
                                // Media like direct sends: a full buffer drops the packet.
                                RelayLink::Udp(socket) => self.sockets[*socket]
                                    .try_send_to(&bytes, relay.alloc.server())
                                    .is_ok(),
                                RelayLink::Stream(link) => link.send(bytes),
                            };
                            if sent {
                                self.stats.packets_sent += 1;
                            } else {
                                self.stats.send_drops += 1;
                            }
                        }
                        self.pump_relay(index, now);
                    }
                }
                Output::Event(event) => self.on_event(event, &mut events),
            }
        }
    }

    fn on_event(&mut self, event: Event, out: &mut Vec<PeerEvent>) {
        match event {
            Event::Connected => {
                self.connected = true;
                out.push(PeerEvent::Connected);
            }
            Event::IceConnectionStateChange(state) => {
                tracing::info!(?state, "ICE state");
                match state {
                    IceConnectionState::Disconnected => {
                        self.ice_lost = true;
                        out.push(PeerEvent::Disconnected);
                    }
                    IceConnectionState::Connected | IceConnectionState::Completed
                        if self.ice_lost =>
                    {
                        self.ice_lost = false;
                        out.push(PeerEvent::Reconnected);
                    }
                    _ => {}
                }
            }
            Event::KeyframeRequest(KeyframeRequest { .. }) => out.push(PeerEvent::KeyframeRequest),
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                self.stats.estimate_bps = Some(estimate.as_u64());
                out.push(PeerEvent::Estimate(estimate.as_u64()));
            }
            Event::PeerStats(s) => {
                if let Some(rtt) = s.rtt {
                    self.stats.rtt_ms = Some(rtt.as_secs_f32() * 1000.0);
                }
                if let Some(loss) = s.egress_loss_fraction {
                    self.stats.loss_percent = Some(loss * 100.0);
                }
                if let Some(bwe) = s.bwe_tx {
                    self.stats.estimate_bps = Some(bwe.as_u64());
                }
                self.stats.bytes_sent = s.peer_bytes_tx;
                self.stats.bytes_received = s.peer_bytes_rx;
                self.stats.loss_in_percent = s.ingress_loss_fraction.map(|l| l * 100.0);
                let selected = s.selected_candidate_pair.map(|p| (p.local.addr, p.remote.addr));
                if let Some((local, remote)) = selected {
                    let path = format!(
                        "{} {local} → {} {remote}",
                        self.local_kind(local),
                        self.remote_kinds.get(&remote).copied().unwrap_or("prflx")
                    );
                    if self.selected != selected {
                        tracing::info!(%path, "selected candidate pair");
                    }
                    self.stats.path = Some(path);
                }
                self.selected = selected.or(self.selected);
                out.push(PeerEvent::Stats(self.stats.clone()));
            }
            Event::MediaEgressStats(s) => {
                self.stats.nacks = s.nacks;
                self.stats.plis = s.plis + s.firs;
                if let Some(rtt) = s.rtt {
                    self.stats.rtt_ms = Some(rtt.as_secs_f32() * 1000.0);
                }
            }
            Event::MediaIngressStats(s) => {
                self.stats.jitter_ms = Some(s.jitter as f32 / 90.0);
            }
            Event::MediaAdded(m) if m.kind == MediaKind::Video && self.video.is_none() => {
                self.video = Some(m.mid);
            }
            Event::MediaData(m) if Some(m.mid) == self.video => {
                out.push(PeerEvent::Video(VideoUnit { data: m.data.to_vec(), contiguous: m.contiguous }));
            }
            Event::ChannelOpen(id, label) => {
                tracing::info!(%label, "data channel open");
                if label == INPUT_CHANNEL {
                    self.input_channel = Some(id);
                    out.push(PeerEvent::InputOpen);
                } else if label == FILES_CHANNEL {
                    self.files_channel = Some(id);
                    if let Some(mut channel) = self.rtc.channel(id) {
                        channel.set_buffered_amount_low_threshold(FILES_LOW_WATER);
                    }
                    out.push(PeerEvent::FilesOpen);
                }
            }
            Event::ChannelData(ChannelData { id, data, .. }) if Some(id) == self.input_channel => {
                out.push(PeerEvent::Input(data));
            }
            Event::ChannelData(ChannelData { id, binary, data }) if Some(id) == self.files_channel => {
                out.push(if binary { PeerEvent::FilesData(data) } else { PeerEvent::FilesText(data) });
            }
            Event::ChannelBufferedAmountLow(id) if Some(id) == self.files_channel => {
                out.push(PeerEvent::FilesWritable);
            }
            Event::ChannelClose(id) if Some(id) == self.input_channel => {
                tracing::info!("input data channel closed");
                self.input_channel = None;
                out.push(PeerEvent::InputClosed);
            }
            Event::ChannelClose(id) if Some(id) == self.files_channel => {
                tracing::info!("files data channel closed");
                self.files_channel = None;
                out.push(PeerEvent::FilesClosed);
            }
            Event::Closed => out.push(PeerEvent::Closed),
            _ => {}
        }
    }
}

/// Sends a control datagram (STUN, TURN). A socket the reactor has not seen writable
/// yet (just opened) reports `WouldBlock`; then the send waits in a task instead of
/// dropping the packet.
fn send_udp(socket: &Arc<UdpSocket>, data: &[u8], to: SocketAddr, from: SocketAddr) {
    match socket.try_send_to(data, to) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            let socket = Arc::clone(socket);
            let data = data.to_vec();
            tokio::spawn(async move {
                if let Err(e) = socket.send_to(&data, to).await {
                    tracing::debug!(%from, %to, "UDP send failed: {e}");
                }
            });
        }
        Err(e) => tracing::debug!(%from, %to, "UDP send failed: {e}"),
    }
}

impl Drop for HostPeer {
    fn drop(&mut self) {
        for reader in &self.readers {
            reader.abort();
        }
        for task in &self.gather_tasks {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ice() -> Vec<IceServer> {
        serde_json::from_str(
            r#"[{"urls":["stun:go.tezconnect.uz:3478"]},
                {"urls":["turn:go.tezconnect.uz:3478?transport=udp",
                         "turn:go.tezconnect.uz:3478?transport=tcp",
                         "turns:go.tezconnect.uz:5349?transport=tcp"],
                 "username":"1796500000:device","credential":"pw"}]"#,
        )
        .unwrap()
    }

    #[test]
    fn picks_credentials_and_one_url_per_transport() {
        let (credentials, urls) = turn_servers(&ice()).unwrap();
        assert_eq!(credentials.username, "1796500000:device");
        let transports: Vec<_> = urls.iter().map(|u| u.transport).collect();
        assert_eq!(transports, [TurnTransport::Udp, TurnTransport::Tcp, TurnTransport::Tls]);
        assert!(turn_servers(&ice()[..1]).is_none(), "STUN alone gives no relay");
    }

    #[test]
    fn candidate_line_drops_the_ufrag_extension() {
        let c = Candidate::host("192.168.1.9:5000".parse().unwrap(), "udp").unwrap();
        let line = candidate_line(&c);
        assert!(line.starts_with("candidate:"));
        assert!(line.ends_with("typ host"));
        assert_eq!(first_mid("v=0\r\na=mid:1\r\na=mid:2\r\n"), "1");
        assert_eq!(first_mid("v=0\r\n"), "0");
    }

    #[tokio::test]
    async fn offer_carries_host_candidates_unless_relay_only() {
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let (_peer, offer, _inputs) =
            HostPeer::new(&[ip], 1_000_000, PeerOptions::default()).await.unwrap();
        assert!(offer.contains("typ host"));
        let (_peer, offer, _inputs) =
            HostPeer::new(&[ip], 1_000_000, PeerOptions { relay_only: true }).await.unwrap();
        assert!(!offer.contains("a=candidate"));
    }

    /// Two peers on this computer: the viewer's answers what the host's offers, video,
    /// messages and keyframe requests cross, and an ICE restart keeps all of it going.
    #[tokio::test]
    async fn the_viewers_end_receives_video_and_messages() {
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let (mut host, offer, mut host_in) =
            HostPeer::new(&[ip], 4_000_000, PeerOptions::default()).await.unwrap();
        let (mut viewer, mut viewer_in) = HostPeer::viewer(&[ip], PeerOptions::default()).await.unwrap();
        let (answer, _) = viewer.answer(&offer).unwrap();
        host.accept_answer(&answer).unwrap();

        // A keyframe over several packets: SPS, PPS and a slice.
        let mut picture = vec![0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1f, 0xaa, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1, 0x65];
        picture.extend((0..5000u32).map(|i| (i % 251) as u8 | 1));

        let mut seen: Vec<PeerEvent> = Vec::new();
        let mut at_host: Vec<PeerEvent> = Vec::new();
        let mut pts = 0i64;
        let mut restarted = false;
        let mut after_restart = 0;
        let until = Instant::now() + Duration::from_secs(20);
        while after_restart < 3 {
            assert!(Instant::now() < until, "viewer: {} events, host: {at_host:?}", seen.len());
            let tick = Instant::now() + Duration::from_millis(20);
            tokio::select! {
                Some(i) = host_in.recv() => at_host.extend(host.handle_input(i).unwrap()),
                Some(i) = viewer_in.recv() => {
                    let events = viewer.handle_input(i).unwrap();
                    let video = events.iter().any(|e| matches!(e, PeerEvent::Video(v) if v.data == picture));
                    if events.contains(&PeerEvent::InputOpen) {
                        assert!(viewer.send_input_message("hello").unwrap().0);
                    }
                    seen.extend(events);
                    if video {
                        // It may learn of the restart's success here as well.
                        seen.extend(viewer.request_keyframe().unwrap());
                    }
                    after_restart += usize::from(video && seen.contains(&PeerEvent::Reconnected));
                }
                () = tokio::time::sleep_until(host.deadline().into()) => at_host.extend(host.handle_timeout().unwrap()),
                () = tokio::time::sleep_until(viewer.deadline().into()) => seen.extend(viewer.handle_timeout().unwrap()),
                () = tokio::time::sleep_until(tick.into()) => {}
            }
            if host.is_connected() {
                pts += 1;
                if pts % 5 == 0 {
                    let frame = EncodedFrame { data: picture.clone(), keyframe: true, pts_us: pts * 20_000, latency_us: 0 };
                    host.write_frame(frame).unwrap();
                }
            }
            let talked = at_host.contains(&PeerEvent::Input(b"hello".to_vec()))
                && at_host.contains(&PeerEvent::KeyframeRequest);
            if talked && !restarted {
                restarted = true;
                let (offer, _) = host.restart(false).unwrap();
                let (answer, _) = viewer.answer(&offer).unwrap();
                viewer.regather(false).unwrap();
                host.accept_answer(&answer).unwrap();
            }
        }
        assert!(seen.contains(&PeerEvent::Connected) && seen.contains(&PeerEvent::FilesOpen));
        assert!(!viewer.is_relayed());
    }

    /// STUN answers on the ICE socket become a trickled srflx candidate.
    #[tokio::test]
    async fn stun_answer_on_the_ice_socket_adds_a_public_candidate() {
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let (mut peer, _offer, mut inputs) =
            HostPeer::new(&[ip], 1_000_000, PeerOptions::default()).await.unwrap();
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();
        peer.ice = Vec::new();
        peer.gathering = Some(Gathering {
            started: Instant::now(),
            stun: HashMap::new(),
            stun_known: false,
            links_pending: 0,
            complete: false,
        });
        peer.handle_input(NetInput::Gather(GatherMsg::StunServers(vec![server_addr]))).unwrap();

        // Answer with a "public" mapping different from the socket address.
        let mut buf = [0u8; 64];
        let (n, from) = server.recv_from(&mut buf).await.unwrap();
        assert_eq!(n, 20);
        let mut reply = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        reply.extend_from_slice(&buf[8..20]);
        let mapped: SocketAddr = "203.0.113.7:40000".parse().unwrap();
        let SocketAddr::V4(v4) = mapped else { panic!() };
        reply.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01]);
        reply.extend_from_slice(&(v4.port() ^ 0x2112).to_be_bytes());
        reply.extend_from_slice(&(u32::from(*v4.ip()) ^ 0x2112_A442).to_be_bytes());
        server.send_to(&reply, from).await.unwrap();

        let input = inputs.recv().await.unwrap();
        let events = peer.handle_input(input).unwrap();
        let candidate = events.iter().find_map(|e| match e {
            PeerEvent::LocalCandidate(c) => Some(c.clone()),
            _ => None,
        });
        let candidate = candidate.expect("srflx candidate");
        assert_eq!(candidate.kind, "srflx");
        assert!(candidate.candidate.contains("203.0.113.7 40000 typ srflx"));
        assert!(!candidate.ufrag.is_empty());
        assert!(events.contains(&PeerEvent::GatheringComplete));
    }
}
