//! One TURN allocation as a sans-I/O state machine (RFC 8656): it never touches a
//! socket. The owner feeds it bytes from the server and the clock, and takes from it
//! the bytes to send and the events (relay address, data from peers, failures).
//!
//! Covers: Allocate with the long-term credential challenge (401 → retry with
//! USERNAME/REALM/NONCE/MESSAGE-INTEGRITY), stale nonces (438 → retry), Refresh before
//! the lifetime ends, CreatePermission per peer IP (refreshed every 4 minutes, 403 for
//! addresses the server refuses is reported and otherwise ignored), ChannelBind for
//! peers the agent talks to (Send/Data indications until the channel is bound), and
//! Refresh with LIFETIME 0 when closing.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use super::codec::{
    Class, Message, MessageBuilder, TRANSPORT_UDP, TransactionId, TurnTransport, attr,
    decode_channel_data, encode_channel_data, is_channel_data, long_term_key, method,
};

/// UDP retransmission: RTO starts at 500 ms and doubles (RFC 8489 §6.2.1).
const INITIAL_RTO: Duration = Duration::from_millis(500);
const MAX_UDP_ATTEMPTS: u32 = 6;
/// Reliable transports get one answer window instead of retransmissions.
const RELIABLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Permissions live 5 minutes on the server; refresh a minute early.
const PERMISSION_REFRESH: Duration = Duration::from_secs(240);
/// Channel bindings live 10 minutes.
const CHANNEL_REFRESH: Duration = Duration::from_secs(540);
/// How long a closing allocation waits for the final Refresh answer.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Stale-nonce retries per request before giving up.
const MAX_NONCE_RETRIES: u32 = 3;
const FIRST_CHANNEL: u16 = 0x4000;
const LAST_CHANNEL: u16 = 0x4FFF;

#[derive(Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The username carries the device UUID and the password is a secret.
        f.write_str("Credentials { .. }")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AllocEvent {
    /// The relay is ready. `mapped` is this client's public address as the server sees
    /// it (a fallback server-reflexive candidate).
    Allocated {
        relay: SocketAddr,
        mapped: Option<SocketAddr>,
        lifetime: Duration,
    },
    /// The allocation could not be created or was lost. `code` is the STUN error code.
    Failed { code: Option<u16>, reason: String },
    /// Data relayed from a peer.
    Data { peer: SocketAddr, data: Vec<u8> },
    /// The server refused a permission (403 for private addresses is expected).
    PermissionDenied { ip: IpAddr, code: u16 },
    /// Closed after `close()`.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Allocating,
    Allocated,
    Closing,
    Closed,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
enum Request {
    Allocate,
    Refresh { lifetime: u32 },
    Permission { ip: IpAddr },
    ChannelBind { peer: SocketAddr, number: u16 },
}

struct Pending {
    request: Request,
    bytes: Vec<u8>,
    attempts: u32,
    rto: Duration,
    next_at: Instant,
    nonce_retries: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    Requested,
    Active,
    Denied,
}

struct Permission {
    grant: Grant,
    refresh_at: Instant,
}

struct Channel {
    number: u16,
    bound: bool,
    failed: bool,
    refresh_at: Instant,
}

pub struct Allocation {
    transport: TurnTransport,
    server: SocketAddr,
    credentials: Credentials,
    realm: Option<String>,
    nonce: Option<String>,
    key: Option<[u8; 16]>,
    state: State,
    relay: Option<SocketAddr>,
    refresh_at: Option<Instant>,
    close_deadline: Option<Instant>,
    pending: HashMap<TransactionId, Pending>,
    permissions: HashMap<IpAddr, Permission>,
    channels: HashMap<SocketAddr, Channel>,
    peers_by_channel: HashMap<u16, SocketAddr>,
    next_channel: u16,
    outbox: VecDeque<Vec<u8>>,
    events: VecDeque<AllocEvent>,
}

impl Allocation {
    pub fn new(transport: TurnTransport, server: SocketAddr, credentials: Credentials) -> Self {
        Self {
            transport,
            server,
            credentials,
            realm: None,
            nonce: None,
            key: None,
            state: State::Idle,
            relay: None,
            refresh_at: None,
            close_deadline: None,
            pending: HashMap::new(),
            permissions: HashMap::new(),
            channels: HashMap::new(),
            peers_by_channel: HashMap::new(),
            next_channel: FIRST_CHANNEL,
            outbox: VecDeque::new(),
            events: VecDeque::new(),
        }
    }

    pub fn transport(&self) -> TurnTransport {
        self.transport
    }

    pub fn server(&self) -> SocketAddr {
        self.server
    }

    pub fn relay(&self) -> Option<SocketAddr> {
        self.relay
    }

    pub fn is_allocated(&self) -> bool {
        self.state == State::Allocated
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, State::Closed | State::Failed)
    }

    /// Sends the first (unauthenticated) Allocate: the server answers 401 with its realm
    /// and nonce.
    pub fn start(&mut self, now: Instant) {
        if self.state == State::Idle {
            self.state = State::Allocating;
            self.send_request(Request::Allocate, now, 0);
        }
    }

    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.outbox.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<AllocEvent> {
        self.events.pop_front()
    }

    pub fn poll_timeout(&self) -> Option<Instant> {
        if self.is_finished() {
            return None;
        }
        let pending = self.pending.values().map(|p| p.next_at);
        let permissions = self
            .permissions
            .values()
            .filter(|p| p.grant == Grant::Active)
            .map(|p| p.refresh_at);
        let channels = self
            .channels
            .values()
            .filter(|c| c.bound)
            .map(|c| c.refresh_at);
        pending
            .chain(permissions)
            .chain(channels)
            .chain(self.refresh_at)
            .chain(self.close_deadline)
            .min()
    }

    pub fn handle_timeout(&mut self, now: Instant) {
        if self.is_finished() {
            return;
        }
        if self.close_deadline.is_some_and(|t| t <= now) {
            self.finish_close();
            return;
        }
        // Retransmissions and request timeouts.
        let due: Vec<TransactionId> = self
            .pending
            .iter()
            .filter(|(_, p)| p.next_at <= now)
            .map(|(t, _)| *t)
            .collect();
        for transaction in due {
            let Some(mut p) = self.pending.remove(&transaction) else { continue };
            let reliable = self.transport != TurnTransport::Udp;
            if !reliable && p.attempts < MAX_UDP_ATTEMPTS {
                p.attempts += 1;
                p.rto *= 2;
                p.next_at = now + p.rto;
                self.outbox.push_back(p.bytes.clone());
                self.pending.insert(transaction, p);
            } else {
                self.on_request_failed(p.request, None, "no answer from the TURN server", now);
            }
        }
        if self.state != State::Allocated {
            return;
        }
        if self.refresh_at.is_some_and(|t| t <= now) {
            self.refresh_at = None;
            self.send_request(Request::Refresh { lifetime: 600 }, now, 0);
        }
        let permissions: Vec<IpAddr> = self
            .permissions
            .iter()
            .filter(|(_, p)| p.grant == Grant::Active && p.refresh_at <= now)
            .map(|(ip, _)| *ip)
            .collect();
        for ip in permissions {
            if let Some(p) = self.permissions.get_mut(&ip) {
                p.grant = Grant::Requested;
            }
            self.send_request(Request::Permission { ip }, now, 0);
        }
        let channels: Vec<(SocketAddr, u16)> = self
            .channels
            .iter()
            .filter(|(_, c)| c.bound && c.refresh_at <= now)
            .map(|(peer, c)| (*peer, c.number))
            .collect();
        for (peer, number) in channels {
            if let Some(c) = self.channels.get_mut(&peer) {
                // Keep using the channel while the refresh is in flight.
                c.refresh_at = now + CHANNEL_REFRESH;
            }
            self.send_request(Request::ChannelBind { peer, number }, now, 0);
        }
    }

    /// Asks the server to accept traffic from `ip`. Idempotent; addresses the server is
    /// known to refuse (private, loopback, its own) are skipped.
    pub fn add_permission(&mut self, ip: IpAddr, now: Instant) {
        if !relayable(ip) || ip == self.server.ip() || self.permissions.contains_key(&ip) {
            return;
        }
        self.permissions.insert(
            ip,
            Permission { grant: Grant::Requested, refresh_at: now + PERMISSION_REFRESH },
        );
        if self.state == State::Allocated {
            self.send_request(Request::Permission { ip }, now, 0);
        }
    }

    /// Wraps `data` for `peer`: ChannelData once the channel is bound, a Send indication
    /// before that. Starts the permission and channel binding on first use. `None` when
    /// the allocation is not usable.
    pub fn wrap(&mut self, peer: SocketAddr, data: &[u8], now: Instant) -> Option<Vec<u8>> {
        if self.state != State::Allocated {
            return None;
        }
        self.add_permission(peer.ip(), now);
        if let Some(c) = self.channels.get(&peer)
            && c.bound
            && !c.failed
        {
            return Some(encode_channel_data(c.number, data, self.pad()));
        }
        if !self.channels.contains_key(&peer) && self.next_channel <= LAST_CHANNEL {
            let number = self.next_channel;
            self.next_channel += 1;
            self.channels.insert(
                peer,
                Channel { number, bound: false, failed: false, refresh_at: now + CHANNEL_REFRESH },
            );
            self.peers_by_channel.insert(number, peer);
            self.send_request(Request::ChannelBind { peer, number }, now, 0);
        }
        let transaction: TransactionId = rand::random();
        Some(
            MessageBuilder::new(method::SEND, Class::Indication, &transaction)
                .add_xor_address(attr::XOR_PEER_ADDRESS, peer)
                .add(attr::DATA, data)
                .add_fingerprint()
                .build(),
        )
    }

    /// Releases the allocation (Refresh with LIFETIME 0). `Closed` follows.
    pub fn close(&mut self, now: Instant) {
        match self.state {
            State::Allocated => {
                self.state = State::Closing;
                self.pending.clear();
                self.refresh_at = None;
                self.close_deadline = Some(now + CLOSE_TIMEOUT);
                self.send_request(Request::Refresh { lifetime: 0 }, now, 0);
            }
            State::Idle | State::Allocating => {
                self.pending.clear();
                self.finish_close();
            }
            _ => {}
        }
    }

    /// One message from the server: STUN or ChannelData.
    pub fn handle_input(&mut self, data: &[u8], now: Instant) {
        if is_channel_data(data) {
            if let Some((number, payload)) = decode_channel_data(data)
                && let Some(peer) = self.peers_by_channel.get(&number)
            {
                self.events.push_back(AllocEvent::Data { peer: *peer, data: payload.to_vec() });
            }
            return;
        }
        let Some(message) = Message::parse(data) else { return };
        if !message.fingerprint_ok() {
            return;
        }
        if message.class == Class::Indication {
            if message.method == method::DATA
                && let (Some(peer), Some(payload)) =
                    (message.xor_address(attr::XOR_PEER_ADDRESS), message.get(attr::DATA))
            {
                self.events.push_back(AllocEvent::Data { peer, data: payload.to_vec() });
            }
            return;
        }
        let Some(pending) = self.pending.remove(&message.transaction) else { return };
        match message.class {
            Class::Success => {
                // Authenticated answers must carry valid integrity.
                if let Some(key) = self.key
                    && !message.verify_integrity(&key)
                {
                    self.pending.insert(message.transaction, pending);
                    return;
                }
                self.on_success(pending.request, &message, now);
            }
            Class::Error => self.on_error(pending, &message, now),
            _ => {}
        }
    }

    fn pad(&self) -> bool {
        self.transport != TurnTransport::Udp
    }

    fn send_request(&mut self, request: Request, now: Instant, nonce_retries: u32) {
        let transaction: TransactionId = rand::random();
        let bytes = self.encode(&request, &transaction);
        let (rto, next_at) = if self.transport == TurnTransport::Udp {
            (INITIAL_RTO, now + INITIAL_RTO)
        } else {
            (RELIABLE_TIMEOUT, now + RELIABLE_TIMEOUT)
        };
        self.outbox.push_back(bytes.clone());
        self.pending.insert(
            transaction,
            Pending { request, bytes, attempts: 1, rto, next_at, nonce_retries },
        );
    }

    fn encode(&self, request: &Request, transaction: &TransactionId) -> Vec<u8> {
        let builder = match request {
            Request::Allocate => MessageBuilder::new(method::ALLOCATE, Class::Request, transaction)
                .add(attr::REQUESTED_TRANSPORT, &TRANSPORT_UDP),
            Request::Refresh { lifetime } => {
                MessageBuilder::new(method::REFRESH, Class::Request, transaction)
                    .add_u32(attr::LIFETIME, *lifetime)
            }
            Request::Permission { ip } => {
                MessageBuilder::new(method::CREATE_PERMISSION, Class::Request, transaction)
                    .add_xor_address(attr::XOR_PEER_ADDRESS, SocketAddr::new(*ip, 0))
            }
            Request::ChannelBind { peer, number } => {
                let mut value = number.to_be_bytes().to_vec();
                value.extend_from_slice(&[0, 0]);
                MessageBuilder::new(method::CHANNEL_BIND, Class::Request, transaction)
                    .add(attr::CHANNEL_NUMBER, &value)
                    .add_xor_address(attr::XOR_PEER_ADDRESS, *peer)
            }
        };
        match (&self.key, &self.realm, &self.nonce) {
            (Some(key), Some(realm), Some(nonce)) => builder
                .add(attr::USERNAME, self.credentials.username.as_bytes())
                .add(attr::REALM, realm.as_bytes())
                .add(attr::NONCE, nonce.as_bytes())
                .add_integrity(key)
                .add_fingerprint()
                .build(),
            _ => builder.add_fingerprint().build(),
        }
    }

    fn on_success(&mut self, request: Request, message: &Message<'_>, now: Instant) {
        match request {
            Request::Allocate => {
                let Some(relay) = message.xor_address(attr::XOR_RELAYED_ADDRESS) else {
                    self.fail(None, "the TURN server sent no relay address");
                    return;
                };
                let lifetime =
                    Duration::from_secs(u64::from(message.get_u32(attr::LIFETIME).unwrap_or(600)));
                self.state = State::Allocated;
                self.relay = Some(relay);
                self.schedule_refresh(lifetime, now);
                self.events.push_back(AllocEvent::Allocated {
                    relay,
                    mapped: message.mapped_address(),
                    lifetime,
                });
                // Permissions asked for before the allocation existed.
                let waiting: Vec<IpAddr> = self
                    .permissions
                    .iter()
                    .filter(|(_, p)| p.grant == Grant::Requested)
                    .map(|(ip, _)| *ip)
                    .collect();
                for ip in waiting {
                    self.send_request(Request::Permission { ip }, now, 0);
                }
            }
            Request::Refresh { lifetime: 0 } => self.finish_close(),
            Request::Refresh { .. } => {
                let lifetime =
                    Duration::from_secs(u64::from(message.get_u32(attr::LIFETIME).unwrap_or(600)));
                self.schedule_refresh(lifetime, now);
            }
            Request::Permission { ip } => {
                if let Some(p) = self.permissions.get_mut(&ip) {
                    p.grant = Grant::Active;
                    p.refresh_at = now + PERMISSION_REFRESH;
                }
            }
            Request::ChannelBind { peer, .. } => {
                if let Some(c) = self.channels.get_mut(&peer) {
                    c.bound = true;
                    c.refresh_at = now + CHANNEL_REFRESH;
                }
            }
        }
    }

    fn on_error(&mut self, pending: Pending, message: &Message<'_>, now: Instant) {
        let code = message.error_code();
        match code {
            // The challenge: learn realm and nonce, then retry authenticated (once).
            Some(401) if self.key.is_none() => {
                let (Some(realm), Some(nonce)) =
                    (message.get_str(attr::REALM), message.get_str(attr::NONCE))
                else {
                    self.on_request_failed(pending.request, code, "401 without realm", now);
                    return;
                };
                self.key = Some(long_term_key(
                    &self.credentials.username,
                    &realm,
                    &self.credentials.password,
                ));
                self.realm = Some(realm);
                self.nonce = Some(nonce);
                self.send_request(pending.request, now, pending.nonce_retries);
            }
            // Stale nonce: take the new one and repeat the request.
            Some(438) if pending.nonce_retries < MAX_NONCE_RETRIES => {
                if let Some(nonce) = message.get_str(attr::NONCE) {
                    self.nonce = Some(nonce);
                }
                if let Some(realm) = message.get_str(attr::REALM)
                    && self.realm.as_deref() != Some(realm.as_str())
                {
                    self.key = Some(long_term_key(
                        &self.credentials.username,
                        &realm,
                        &self.credentials.password,
                    ));
                    self.realm = Some(realm);
                }
                self.send_request(pending.request, now, pending.nonce_retries + 1);
            }
            _ => self.on_request_failed(pending.request, code, "refused by the TURN server", now),
        }
    }

    fn on_request_failed(&mut self, request: Request, code: Option<u16>, reason: &str, now: Instant) {
        match request {
            Request::Allocate => self.fail(code, reason),
            Request::Refresh { lifetime: 0 } => self.finish_close(),
            Request::Refresh { .. } => {
                // A lost refresh is retried once a little later; a refusal ends the relay.
                if code.is_none() && self.state == State::Allocated {
                    self.refresh_at = Some(now + Duration::from_secs(5));
                } else {
                    self.fail(code, "the TURN server refused to extend the relay");
                }
            }
            Request::Permission { ip } => match code {
                Some(code) => {
                    if let Some(p) = self.permissions.get_mut(&ip) {
                        p.grant = Grant::Denied;
                    }
                    self.events.push_back(AllocEvent::PermissionDenied { ip, code });
                }
                // No answer: forget it so the next use asks again.
                None => {
                    self.permissions.remove(&ip);
                }
            },
            Request::ChannelBind { peer, .. } => {
                // Fall back to Send/Data indications for this peer.
                if let Some(c) = self.channels.get_mut(&peer) {
                    c.failed = true;
                    c.bound = false;
                }
            }
        }
    }

    fn schedule_refresh(&mut self, lifetime: Duration, now: Instant) {
        let lead = Duration::from_secs(60).min(lifetime / 2);
        self.refresh_at = Some(now + lifetime.saturating_sub(lead));
    }

    fn fail(&mut self, code: Option<u16>, reason: &str) {
        if self.is_finished() {
            return;
        }
        self.state = State::Failed;
        self.pending.clear();
        self.refresh_at = None;
        self.events.push_back(AllocEvent::Failed { code, reason: reason.to_string() });
    }

    fn finish_close(&mut self) {
        if self.is_finished() {
            return;
        }
        self.state = State::Closed;
        self.pending.clear();
        self.close_deadline = None;
        self.refresh_at = None;
        self.events.push_back(AllocEvent::Closed);
    }
}

/// Whether coturn would relay to `ip` (its `denied-peer-ip` list covers these ranges).
pub fn relayable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xC0) == 64)
                || (o[0] == 198 && (o[1] & 0xFE) == 18)
                || o[0] >= 240)
        }
        // The relay is IPv4 only.
        IpAddr::V6(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::codec::{Message, MessageBuilder, long_term_key};
    use super::*;

    const USER: &str = "1796500000:device";
    const PASS: &str = "secret";
    const REALM: &str = "go.tezconnect.uz";

    fn server() -> SocketAddr {
        "93.184.216.34:3478".parse().unwrap()
    }

    fn relay() -> SocketAddr {
        "93.184.216.34:50000".parse().unwrap()
    }

    fn alloc(transport: TurnTransport) -> Allocation {
        Allocation::new(
            transport,
            server(),
            Credentials { username: USER.into(), password: PASS.into() },
        )
    }

    fn key() -> [u8; 16] {
        long_term_key(USER, REALM, PASS)
    }

    /// The server's side: answers a request with an error carrying realm and nonce.
    fn error(request: &[u8], code: u16, nonce: &str) -> Vec<u8> {
        let m = Message::parse(request).unwrap();
        MessageBuilder::new(m.method, Class::Error, &m.transaction)
            .add(attr::ERROR_CODE, &[0, 0, (code / 100) as u8, (code % 100) as u8])
            .add(attr::REALM, REALM.as_bytes())
            .add(attr::NONCE, nonce.as_bytes())
            .add_fingerprint()
            .build()
    }

    fn success(request: &[u8], extra: impl FnOnce(MessageBuilder) -> MessageBuilder) -> Vec<u8> {
        let m = Message::parse(request).unwrap();
        extra(MessageBuilder::new(m.method, Class::Success, &m.transaction))
            .add_integrity(&key())
            .add_fingerprint()
            .build()
    }

    fn allocate_success(request: &[u8]) -> Vec<u8> {
        success(request, |b| {
            b.add_xor_address(attr::XOR_RELAYED_ADDRESS, relay())
                .add_xor_address(attr::XOR_MAPPED_ADDRESS, "203.0.113.9:40000".parse().unwrap())
                .add_u32(attr::LIFETIME, 600)
        })
    }

    /// Runs the challenge and returns an allocated allocation.
    fn allocated(transport: TurnTransport, now: Instant) -> Allocation {
        let mut a = alloc(transport);
        a.start(now);
        let first = a.poll_transmit().unwrap();
        a.handle_input(&error(&first, 401, "nonce-1"), now);
        let second = a.poll_transmit().unwrap();
        a.handle_input(&allocate_success(&second), now);
        assert!(matches!(a.poll_event(), Some(AllocEvent::Allocated { .. })));
        a
    }

    #[test]
    fn allocate_answers_the_challenge() {
        let now = Instant::now();
        let mut a = alloc(TurnTransport::Udp);
        a.start(now);
        let first = a.poll_transmit().unwrap();
        let m = Message::parse(&first).unwrap();
        assert_eq!((m.method, m.class), (method::ALLOCATE, Class::Request));
        assert!(m.get(attr::MESSAGE_INTEGRITY).is_none());
        assert_eq!(m.get(attr::REQUESTED_TRANSPORT), Some(&TRANSPORT_UDP[..]));

        a.handle_input(&error(&first, 401, "nonce-1"), now);
        let second = a.poll_transmit().unwrap();
        let m = Message::parse(&second).unwrap();
        assert_eq!(m.get_str(attr::USERNAME).as_deref(), Some(USER));
        assert_eq!(m.get_str(attr::REALM).as_deref(), Some(REALM));
        assert_eq!(m.get_str(attr::NONCE).as_deref(), Some("nonce-1"));
        assert!(m.verify_integrity(&key()));
        assert!(m.fingerprint_ok());

        a.handle_input(&allocate_success(&second), now);
        assert_eq!(
            a.poll_event(),
            Some(AllocEvent::Allocated {
                relay: relay(),
                mapped: Some("203.0.113.9:40000".parse().unwrap()),
                lifetime: Duration::from_secs(600),
            })
        );
        assert_eq!(a.relay(), Some(relay()));
    }

    #[test]
    fn stale_nonce_is_retried_with_the_new_nonce() {
        let now = Instant::now();
        let mut a = alloc(TurnTransport::Tcp);
        a.start(now);
        let first = a.poll_transmit().unwrap();
        a.handle_input(&error(&first, 401, "nonce-1"), now);
        let second = a.poll_transmit().unwrap();
        a.handle_input(&error(&second, 438, "nonce-2"), now);
        let third = a.poll_transmit().unwrap();
        let m = Message::parse(&third).unwrap();
        assert_eq!(m.get_str(attr::NONCE).as_deref(), Some("nonce-2"));
        assert_ne!(Message::parse(&second).unwrap().transaction, m.transaction);
        a.handle_input(&allocate_success(&third), now);
        assert!(matches!(a.poll_event(), Some(AllocEvent::Allocated { .. })));
    }

    #[test]
    fn wrong_credentials_fail_with_401() {
        let now = Instant::now();
        let mut a = alloc(TurnTransport::Udp);
        a.start(now);
        let first = a.poll_transmit().unwrap();
        a.handle_input(&error(&first, 401, "n"), now);
        let second = a.poll_transmit().unwrap();
        a.handle_input(&error(&second, 401, "n"), now);
        assert!(matches!(a.poll_event(), Some(AllocEvent::Failed { code: Some(401), .. })));
        assert!(a.is_finished());
    }

    #[test]
    fn forged_success_is_ignored() {
        let now = Instant::now();
        let mut a = alloc(TurnTransport::Udp);
        a.start(now);
        let first = a.poll_transmit().unwrap();
        a.handle_input(&error(&first, 401, "n"), now);
        let second = a.poll_transmit().unwrap();
        let m = Message::parse(&second).unwrap();
        let forged = MessageBuilder::new(m.method, Class::Success, &m.transaction)
            .add_xor_address(attr::XOR_RELAYED_ADDRESS, relay())
            .add_integrity(b"not the key")
            .build();
        a.handle_input(&forged, now);
        assert_eq!(a.poll_event(), None);
        // The real answer still works.
        a.handle_input(&allocate_success(&second), now);
        assert!(matches!(a.poll_event(), Some(AllocEvent::Allocated { .. })));
    }

    #[test]
    fn udp_requests_are_retransmitted_then_fail() {
        let start = Instant::now();
        let mut a = alloc(TurnTransport::Udp);
        a.start(start);
        let first = a.poll_transmit().unwrap();
        let mut last = start;
        for _ in 1..MAX_UDP_ATTEMPTS {
            let now = a.poll_timeout().unwrap();
            assert!(now > last, "back-off grows");
            last = now;
            a.handle_timeout(now);
            assert_eq!(a.poll_transmit().as_deref(), Some(&first[..]));
        }
        a.handle_timeout(a.poll_timeout().unwrap());
        assert!(matches!(a.poll_event(), Some(AllocEvent::Failed { code: None, .. })));
    }

    #[test]
    fn permissions_skip_private_addresses_and_report_403() {
        let now = Instant::now();
        let mut a = allocated(TurnTransport::Udp, now);
        a.add_permission("192.168.1.9".parse().unwrap(), now);
        a.add_permission("93.184.216.34".parse().unwrap(), now);
        assert!(a.poll_transmit().is_none(), "private and own addresses are not asked for");
        let public: IpAddr = "1.2.3.4".parse().unwrap();
        a.add_permission(public, now);
        let req = a.poll_transmit().unwrap();
        let m = Message::parse(&req).unwrap();
        assert_eq!(m.method, method::CREATE_PERMISSION);
        assert_eq!(m.xor_address(attr::XOR_PEER_ADDRESS).unwrap().ip(), public);
        a.handle_input(&error(&req, 403, "n"), now);
        assert_eq!(a.poll_event(), Some(AllocEvent::PermissionDenied { ip: public, code: 403 }));
        assert!(a.is_allocated(), "a refused permission does not end the relay");
    }

    #[test]
    fn send_indication_until_the_channel_is_bound() {
        let now = Instant::now();
        let mut a = allocated(TurnTransport::Udp, now);
        let peer: SocketAddr = "1.2.3.4:49108".parse().unwrap();
        let wire = a.wrap(peer, b"stun-check", now).unwrap();
        let send = Message::parse(&wire).unwrap();
        assert_eq!((send.method, send.class), (method::SEND, Class::Indication));
        assert_eq!(send.xor_address(attr::XOR_PEER_ADDRESS), Some(peer));
        assert_eq!(send.get(attr::DATA), Some(&b"stun-check"[..]));

        // Permission and channel binding went out.
        let permission = a.poll_transmit().unwrap();
        let bind = a.poll_transmit().unwrap();
        assert_eq!(Message::parse(&permission).unwrap().method, method::CREATE_PERMISSION);
        assert_eq!(Message::parse(&bind).unwrap().method, method::CHANNEL_BIND);
        a.handle_input(&success(&permission, |b| b), now);
        a.handle_input(&success(&bind, |b| b), now);

        let wire = a.wrap(peer, b"media", now).unwrap();
        assert_eq!(decode_channel_data(&wire), Some((FIRST_CHANNEL, &b"media"[..])));

        // Data from the peer, both ways it can arrive.
        a.handle_input(&encode_channel_data(FIRST_CHANNEL, b"back", false), now);
        assert_eq!(a.poll_event(), Some(AllocEvent::Data { peer, data: b"back".to_vec() }));
        let indication = MessageBuilder::new(method::DATA, Class::Indication, &[5; 12])
            .add_xor_address(attr::XOR_PEER_ADDRESS, peer)
            .add(attr::DATA, b"ind")
            .build();
        a.handle_input(&indication, now);
        assert_eq!(a.poll_event(), Some(AllocEvent::Data { peer, data: b"ind".to_vec() }));
    }

    #[test]
    fn channel_data_is_padded_over_tcp() {
        let now = Instant::now();
        let mut a = allocated(TurnTransport::Tls, now);
        let peer: SocketAddr = "1.2.3.4:49108".parse().unwrap();
        a.wrap(peer, b"x", now).unwrap();
        let _permission = a.poll_transmit().unwrap();
        let bind = a.poll_transmit().unwrap();
        a.handle_input(&success(&bind, |b| b), now);
        let wire = a.wrap(peer, b"abcde", now).unwrap();
        assert_eq!(wire.len(), 12);
    }

    #[test]
    fn refreshes_before_the_lifetime_ends_and_releases_on_close() {
        let now = Instant::now();
        let mut a = allocated(TurnTransport::Udp, now);
        let refresh_at = a.poll_timeout().unwrap();
        assert_eq!(refresh_at, now + Duration::from_secs(540));
        a.handle_timeout(refresh_at);
        let refresh = a.poll_transmit().unwrap();
        let m = Message::parse(&refresh).unwrap();
        assert_eq!(m.method, method::REFRESH);
        assert_eq!(m.get_u32(attr::LIFETIME), Some(600));
        // A stale nonce on refresh is retried too.
        a.handle_input(&error(&refresh, 438, "nonce-3"), refresh_at);
        let retry = a.poll_transmit().unwrap();
        assert_eq!(Message::parse(&retry).unwrap().get_str(attr::NONCE).as_deref(), Some("nonce-3"));
        a.handle_input(&success(&retry, |b| b.add_u32(attr::LIFETIME, 600)), refresh_at);
        assert!(a.is_allocated());

        a.close(refresh_at);
        let release = a.poll_transmit().unwrap();
        assert_eq!(Message::parse(&release).unwrap().get_u32(attr::LIFETIME), Some(0));
        a.handle_input(&success(&release, |b| b.add_u32(attr::LIFETIME, 0)), refresh_at);
        assert_eq!(a.poll_event(), Some(AllocEvent::Closed));
        assert!(a.is_finished());
    }

    #[test]
    fn close_without_answer_finishes_after_a_timeout() {
        let now = Instant::now();
        let mut a = allocated(TurnTransport::Udp, now);
        a.close(now);
        let deadline = now + CLOSE_TIMEOUT;
        a.handle_timeout(deadline);
        assert_eq!(a.poll_event(), Some(AllocEvent::Closed));
    }

    #[test]
    fn relayable_addresses() {
        for ip in ["10.0.0.1", "172.16.5.4", "192.168.1.30", "100.64.0.1", "127.0.0.1", "169.254.1.1", "0.1.2.3", "198.18.0.1"] {
            assert!(!relayable(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.2.3.4", "8.8.8.8", "100.128.0.1"] {
            assert!(relayable(ip.parse().unwrap()), "{ip}");
        }
    }
}
