//! STUN/TURN message encoding and decoding (RFC 8489, RFC 8656): the header, the
//! attributes the TURN client uses, long-term credential integrity, FINGERPRINT and
//! ChannelData framing.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use super::crypto;

pub const MAGIC_COOKIE: u32 = 0x2112_A442;
pub const HEADER_LEN: usize = 20;
const FINGERPRINT_XOR: u32 = 0x5354_554E;

pub type TransactionId = [u8; 12];

/// STUN methods.
pub mod method {
    pub const BINDING: u16 = 0x001;
    pub const ALLOCATE: u16 = 0x003;
    pub const REFRESH: u16 = 0x004;
    pub const SEND: u16 = 0x006;
    pub const DATA: u16 = 0x007;
    pub const CREATE_PERMISSION: u16 = 0x008;
    pub const CHANNEL_BIND: u16 = 0x009;
}

/// Attribute types.
pub mod attr {
    pub const MAPPED_ADDRESS: u16 = 0x0001;
    pub const USERNAME: u16 = 0x0006;
    pub const MESSAGE_INTEGRITY: u16 = 0x0008;
    pub const ERROR_CODE: u16 = 0x0009;
    pub const CHANNEL_NUMBER: u16 = 0x000C;
    pub const LIFETIME: u16 = 0x000D;
    pub const XOR_PEER_ADDRESS: u16 = 0x0012;
    pub const DATA: u16 = 0x0013;
    pub const REALM: u16 = 0x0014;
    pub const NONCE: u16 = 0x0015;
    pub const XOR_RELAYED_ADDRESS: u16 = 0x0016;
    pub const REQUESTED_TRANSPORT: u16 = 0x0019;
    pub const XOR_MAPPED_ADDRESS: u16 = 0x0020;
    pub const FINGERPRINT: u16 = 0x8028;
}

/// REQUESTED-TRANSPORT value for UDP relaying (protocol number 17, RFFU zero).
pub const TRANSPORT_UDP: [u8; 4] = [17, 0, 0, 0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Request,
    Indication,
    Success,
    Error,
}

impl Class {
    fn bits(self) -> u16 {
        match self {
            Class::Request => 0b00,
            Class::Indication => 0b01,
            Class::Success => 0b10,
            Class::Error => 0b11,
        }
    }

    fn from_bits(bits: u16) -> Self {
        match bits {
            0b00 => Class::Request,
            0b01 => Class::Indication,
            0b10 => Class::Success,
            _ => Class::Error,
        }
    }
}

/// The 14-bit message type: method bits interleaved with the two class bits.
fn message_type(method: u16, class: Class) -> u16 {
    let c = class.bits();
    (method & 0x000F)
        | ((method & 0x0070) << 1)
        | ((method & 0x0F80) << 2)
        | ((c & 0b01) << 4)
        | ((c & 0b10) << 7)
}

fn split_type(t: u16) -> (u16, Class) {
    let method = (t & 0x000F) | ((t >> 1) & 0x0070) | ((t >> 2) & 0x0F80);
    let class = ((t >> 4) & 0b01) | ((t >> 7) & 0b10);
    (method, Class::from_bits(class))
}

/// Long-term credential key: MD5(username ":" realm ":" password) (RFC 8489 §9.2.2).
/// SASLprep is skipped: TURN REST usernames and passwords are plain ASCII.
pub fn long_term_key(username: &str, realm: &str, password: &str) -> [u8; 16] {
    crypto::md5(format!("{username}:{realm}:{password}").as_bytes())
}

/// Builds one STUN message attribute by attribute.
pub struct MessageBuilder {
    buf: Vec<u8>,
}

impl MessageBuilder {
    pub fn new(method: u16, class: Class, transaction: &TransactionId) -> Self {
        let mut buf = Vec::with_capacity(128);
        buf.extend_from_slice(&message_type(method, class).to_be_bytes());
        buf.extend_from_slice(&[0, 0]);
        buf.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        buf.extend_from_slice(transaction);
        Self { buf }
    }

    fn set_length(&mut self, len: usize) {
        let len = u16::try_from(len).unwrap_or(u16::MAX);
        self.buf[2..4].copy_from_slice(&len.to_be_bytes());
    }

    pub fn add(mut self, kind: u16, value: &[u8]) -> Self {
        let len = u16::try_from(value.len()).unwrap_or(u16::MAX);
        self.buf.extend_from_slice(&kind.to_be_bytes());
        self.buf.extend_from_slice(&len.to_be_bytes());
        self.buf.extend_from_slice(value);
        self.buf.resize(self.buf.len() + value.len().next_multiple_of(4) - value.len(), 0);
        let body = self.buf.len() - HEADER_LEN;
        self.set_length(body);
        self
    }

    pub fn add_xor_address(self, kind: u16, addr: SocketAddr) -> Self {
        let transaction: TransactionId = self.buf[8..20].try_into().expect("header");
        let value = encode_xor_address(addr, &transaction);
        self.add(kind, &value)
    }

    pub fn add_u32(self, kind: u16, value: u32) -> Self {
        self.add(kind, &value.to_be_bytes())
    }

    /// MESSAGE-INTEGRITY over everything so far (the length field already counting it).
    pub fn add_integrity(mut self, key: &[u8]) -> Self {
        let body = self.buf.len() - HEADER_LEN + 24;
        self.set_length(body);
        let mac = crypto::hmac_sha1(key, &self.buf);
        self.buf.extend_from_slice(&attr::MESSAGE_INTEGRITY.to_be_bytes());
        self.buf.extend_from_slice(&20u16.to_be_bytes());
        self.buf.extend_from_slice(&mac);
        self
    }

    pub fn add_fingerprint(mut self) -> Self {
        let body = self.buf.len() - HEADER_LEN + 8;
        self.set_length(body);
        let crc = crypto::crc32(&self.buf) ^ FINGERPRINT_XOR;
        self.buf.extend_from_slice(&attr::FINGERPRINT.to_be_bytes());
        self.buf.extend_from_slice(&4u16.to_be_bytes());
        self.buf.extend_from_slice(&crc.to_be_bytes());
        self
    }

    pub fn build(self) -> Vec<u8> {
        self.buf
    }
}

fn encode_xor_address(addr: SocketAddr, transaction: &TransactionId) -> Vec<u8> {
    let port = addr.port() ^ (MAGIC_COOKIE >> 16) as u16;
    let mut out = vec![0u8];
    match addr.ip() {
        IpAddr::V4(ip) => {
            out.push(0x01);
            out.extend_from_slice(&port.to_be_bytes());
            out.extend_from_slice(&(u32::from(ip) ^ MAGIC_COOKIE).to_be_bytes());
        }
        IpAddr::V6(ip) => {
            out.push(0x02);
            out.extend_from_slice(&port.to_be_bytes());
            let mut mask = [0u8; 16];
            mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
            mask[4..].copy_from_slice(transaction);
            out.extend(ip.octets().iter().zip(mask).map(|(a, m)| a ^ m));
        }
    }
    out
}

fn decode_address(value: &[u8], xor: Option<&TransactionId>) -> Option<SocketAddr> {
    if value.len() < 4 {
        return None;
    }
    let mut port = u16::from_be_bytes([value[2], value[3]]);
    if xor.is_some() {
        port ^= (MAGIC_COOKIE >> 16) as u16;
    }
    match value[1] {
        0x01 => {
            let raw: [u8; 4] = value.get(4..8)?.try_into().ok()?;
            let mut ip = u32::from_be_bytes(raw);
            if xor.is_some() {
                ip ^= MAGIC_COOKIE;
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port))
        }
        0x02 => {
            let mut raw: [u8; 16] = value.get(4..20)?.try_into().ok()?;
            if let Some(transaction) = xor {
                let mut mask = [0u8; 16];
                mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
                mask[4..].copy_from_slice(transaction);
                for (b, m) in raw.iter_mut().zip(mask) {
                    *b ^= m;
                }
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(raw)), port))
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct RawAttr {
    kind: u16,
    /// Offset of the attribute header in the message.
    at: usize,
    len: usize,
}

/// A decoded STUN message borrowing the datagram it came from.
#[derive(Debug)]
pub struct Message<'a> {
    raw: &'a [u8],
    pub method: u16,
    pub class: Class,
    pub transaction: TransactionId,
    attrs: Vec<RawAttr>,
}

/// Whether `data` starts like a STUN message (first two bits zero and the magic cookie).
pub fn is_stun(data: &[u8]) -> bool {
    data.len() >= HEADER_LEN
        && data[0] & 0xC0 == 0
        && u32::from_be_bytes([data[4], data[5], data[6], data[7]]) == MAGIC_COOKIE
}

impl<'a> Message<'a> {
    /// Parses exactly one message; trailing bytes beyond the declared length are ignored.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        if !is_stun(data) {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([data[2], data[3]]));
        if length % 4 != 0 || data.len() < HEADER_LEN + length {
            return None;
        }
        let raw = &data[..HEADER_LEN + length];
        let (method, class) = split_type(u16::from_be_bytes([data[0], data[1]]));
        let transaction: TransactionId = data[8..20].try_into().ok()?;
        let mut attrs = Vec::new();
        let mut at = HEADER_LEN;
        while at + 4 <= raw.len() {
            let kind = u16::from_be_bytes([raw[at], raw[at + 1]]);
            let len = usize::from(u16::from_be_bytes([raw[at + 2], raw[at + 3]]));
            if at + 4 + len > raw.len() {
                return None;
            }
            attrs.push(RawAttr { kind, at, len });
            at += 4 + len.next_multiple_of(4);
        }
        Some(Self { raw, method, class, transaction, attrs })
    }

    pub fn get(&self, kind: u16) -> Option<&'a [u8]> {
        self.attrs
            .iter()
            .find(|a| a.kind == kind)
            .map(|a| &self.raw[a.at + 4..a.at + 4 + a.len])
    }

    pub fn get_str(&self, kind: u16) -> Option<String> {
        self.get(kind).map(|v| String::from_utf8_lossy(v).into_owned())
    }

    pub fn get_u32(&self, kind: u16) -> Option<u32> {
        let v: [u8; 4] = self.get(kind)?.get(..4)?.try_into().ok()?;
        Some(u32::from_be_bytes(v))
    }

    pub fn xor_address(&self, kind: u16) -> Option<SocketAddr> {
        decode_address(self.get(kind)?, Some(&self.transaction))
    }

    /// XOR-MAPPED-ADDRESS, falling back to the legacy MAPPED-ADDRESS.
    pub fn mapped_address(&self) -> Option<SocketAddr> {
        self.xor_address(attr::XOR_MAPPED_ADDRESS)
            .or_else(|| decode_address(self.get(attr::MAPPED_ADDRESS)?, None))
    }

    /// ERROR-CODE as a number (401, 438, …).
    pub fn error_code(&self) -> Option<u16> {
        let v = self.get(attr::ERROR_CODE)?;
        if v.len() < 4 {
            return None;
        }
        Some(u16::from(v[2] & 0x07) * 100 + u16::from(v[3]))
    }

    /// Checks MESSAGE-INTEGRITY with `key`. A message without the attribute fails.
    pub fn verify_integrity(&self, key: &[u8]) -> bool {
        let Some(mi) = self.attrs.iter().find(|a| a.kind == attr::MESSAGE_INTEGRITY) else {
            return false;
        };
        if mi.len != 20 {
            return false;
        }
        let mut covered = self.raw[..mi.at].to_vec();
        let len = u16::try_from(mi.at - HEADER_LEN + 24).unwrap_or(u16::MAX);
        covered[2..4].copy_from_slice(&len.to_be_bytes());
        let expected = crypto::hmac_sha1(key, &covered);
        let got = &self.raw[mi.at + 4..mi.at + 24];
        // Constant time is not needed for a client checking server replies, but cheap.
        expected.iter().zip(got).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    /// Checks FINGERPRINT when present (absent is accepted).
    pub fn fingerprint_ok(&self) -> bool {
        let Some(fp) = self.attrs.iter().find(|a| a.kind == attr::FINGERPRINT) else {
            return true;
        };
        if fp.len != 4 || fp.at + 8 != self.raw.len() {
            return false;
        }
        let value = u32::from_be_bytes(self.raw[fp.at + 4..fp.at + 8].try_into().expect("4"));
        crypto::crc32(&self.raw[..fp.at]) ^ FINGERPRINT_XOR == value
    }
}

/// ChannelData message (RFC 8656 §12.4). Over TCP the message is padded to 4 bytes.
pub fn encode_channel_data(channel: u16, data: &[u8], pad: bool) -> Vec<u8> {
    let len = u16::try_from(data.len()).unwrap_or(u16::MAX);
    let mut out = Vec::with_capacity(4 + data.len() + 3);
    out.extend_from_slice(&channel.to_be_bytes());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
    if pad {
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// Whether the first byte belongs to a ChannelData message (channel 0x4000–0x4FFF).
pub fn is_channel_data(data: &[u8]) -> bool {
    data.len() >= 4 && (0x40..=0x4F).contains(&data[0])
}

/// `(channel, payload)` of a ChannelData message.
pub fn decode_channel_data(data: &[u8]) -> Option<(u16, &[u8])> {
    if !is_channel_data(data) {
        return None;
    }
    let channel = u16::from_be_bytes([data[0], data[1]]);
    let len = usize::from(u16::from_be_bytes([data[2], data[3]]));
    Some((channel, data.get(4..4 + len)?))
}

/// Which way to reach a TURN server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnTransport {
    Udp,
    Tcp,
    Tls,
}

impl TurnTransport {
    pub fn label(self) -> &'static str {
        match self {
            TurnTransport::Udp => "udp",
            TurnTransport::Tcp => "tcp",
            TurnTransport::Tls => "tls",
        }
    }
}

/// A TURN server entry from a `turn:`/`turns:` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnUrl {
    pub host: String,
    pub port: u16,
    pub transport: TurnTransport,
}

/// `turn:host[:port][?transport=udp|tcp]` and `turns:host[:port][?transport=tcp]`.
/// IPv6 literals are skipped (the relay is IPv4 only).
pub fn parse_turn_url(url: &str) -> Option<TurnUrl> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("turns:") {
        (true, r)
    } else {
        (false, url.strip_prefix("turn:")?)
    };
    let (address, query) = match rest.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (rest, None),
    };
    if address.is_empty() || address.starts_with('[') {
        return None;
    }
    let transport_param = query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .find_map(|kv| kv.strip_prefix("transport="))
        .map(str::to_ascii_lowercase);
    let transport = match (secure, transport_param.as_deref()) {
        (true, None | Some("tcp")) => TurnTransport::Tls,
        (false, None | Some("udp")) => TurnTransport::Udp,
        (false, Some("tcp")) => TurnTransport::Tcp,
        _ => return None,
    };
    let default_port = if secure { 5349 } else { 3478 };
    let (host, port) = match address.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (address, default_port),
    };
    if host.is_empty() {
        return None;
    }
    Some(TurnUrl { host: host.to_string(), port, transport })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn message_type_round_trip() {
        assert_eq!(message_type(method::BINDING, Class::Request), 0x0001);
        assert_eq!(message_type(method::BINDING, Class::Success), 0x0101);
        assert_eq!(message_type(method::ALLOCATE, Class::Error), 0x0113);
        assert_eq!(message_type(method::SEND, Class::Indication), 0x0016);
        assert_eq!(message_type(method::DATA, Class::Indication), 0x0017);
        for m in [1, 3, 4, 6, 7, 8, 9, 0xABC] {
            for c in [Class::Request, Class::Indication, Class::Success, Class::Error] {
                assert_eq!(split_type(message_type(m, c)), (m, c));
            }
        }
    }

    /// RFC 5769 §2.4: request with long-term authentication.
    #[test]
    fn long_term_integrity_matches_rfc5769() {
        let username = "\u{30DE}\u{30C8}\u{30EA}\u{30C3}\u{30AF}\u{30B9}";
        let key = long_term_key(username, "example.org", "TheMatrIX");
        assert_eq!(key.to_vec(), unhex("e8ca7ad59d5eb0518e312911d2dab2a9"));
        let transaction: TransactionId =
            unhex("78ad3433c6ad72c029da412e").try_into().unwrap();
        let message = MessageBuilder::new(method::BINDING, Class::Request, &transaction)
            .add(attr::USERNAME, username.as_bytes())
            .add(attr::NONCE, b"f//499k954d6OL34oL9FSTvy64sA")
            .add(attr::REALM, b"example.org")
            .add_integrity(&key)
            .build();
        let expected = unhex(
            "00010060 2112a442 78ad3433 c6ad72c0 29da412e
             00060012 e3839ee3 8388e383 aae38383 e382afe3 82b90000
             0015001c 662f2f34 39396b39 35346436 4f4c3334 6f4c3946 53547679 36347341
             0014000b 6578616d 706c652e 6f726700
             00080014 f6702465 6dd64a3e 02b8e071 2e85c9a2 8ca89666",
        );
        assert_eq!(message, expected);
        let parsed = Message::parse(&expected).unwrap();
        assert!(parsed.verify_integrity(&key));
        assert!(!parsed.verify_integrity(b"wrong"));
        assert_eq!(parsed.get_str(attr::REALM).as_deref(), Some("example.org"));
    }

    /// RFC 5769 §2.1: short-term integrity plus FINGERPRINT (padding with spaces).
    #[test]
    fn fingerprint_matches_rfc5769() {
        let sample = unhex(
            "00010058 2112a442 b7e7a701 bc34d686 fa87dfae
             80220010 5354554e 20746573 7420636c 69656e74
             00240004 6e0001ff
             80290008 932ff9b1 51263b36
             00060009 6576746a 3a683676 59202020
             00080014 9aeaa70c bfd8cb56 781ef2b5 b2d3f249 c1b571a2
             80280004 e57a3bcf",
        );
        let parsed = Message::parse(&sample).unwrap();
        assert!(parsed.fingerprint_ok());
        assert!(parsed.verify_integrity(b"VOkJxbRl1RmTxUk/WvJxBt"));
        let mut broken = sample.clone();
        broken[30] ^= 1;
        assert!(!Message::parse(&broken).unwrap().fingerprint_ok());
    }

    #[test]
    fn builder_adds_a_valid_fingerprint() {
        let t = [9u8; 12];
        let m = MessageBuilder::new(method::REFRESH, Class::Request, &t)
            .add_u32(attr::LIFETIME, 0)
            .add_integrity(b"key")
            .add_fingerprint()
            .build();
        let parsed = Message::parse(&m).unwrap();
        assert_eq!((parsed.method, parsed.class), (method::REFRESH, Class::Request));
        assert_eq!(parsed.get_u32(attr::LIFETIME), Some(0));
        assert!(parsed.fingerprint_ok());
        // Integrity is computed before FINGERPRINT and still verifies with it present.
        assert!(parsed.verify_integrity(b"key"));
    }

    #[test]
    fn xor_addresses_round_trip() {
        let t = [3u8; 12];
        for addr in ["93.184.216.34:57448", "[2001:db8::1]:3478"] {
            let addr: SocketAddr = addr.parse().unwrap();
            let m = MessageBuilder::new(method::SEND, Class::Indication, &t)
                .add_xor_address(attr::XOR_PEER_ADDRESS, addr)
                .build();
            assert_eq!(Message::parse(&m).unwrap().xor_address(attr::XOR_PEER_ADDRESS), Some(addr));
        }
    }

    #[test]
    fn rejects_malformed_messages() {
        assert!(Message::parse(&[0u8; 10]).is_none());
        let mut m = MessageBuilder::new(method::BINDING, Class::Request, &[0; 12])
            .add(attr::USERNAME, b"abc")
            .build();
        assert!(Message::parse(&m).is_some());
        // Declared length longer than the data.
        m[3] += 4;
        assert!(Message::parse(&m).is_none());
        // Not a multiple of 4.
        m[3] -= 3;
        assert!(Message::parse(&m).is_none());
    }

    #[test]
    fn error_code_value() {
        let m = MessageBuilder::new(method::ALLOCATE, Class::Error, &[1; 12])
            .add(attr::ERROR_CODE, &[0, 0, 4, 38])
            .build();
        assert_eq!(Message::parse(&m).unwrap().error_code(), Some(438));
    }

    #[test]
    fn channel_data_round_trip() {
        let udp = encode_channel_data(0x4001, b"hello", false);
        assert_eq!(udp.len(), 9);
        assert_eq!(decode_channel_data(&udp), Some((0x4001, &b"hello"[..])));
        let tcp = encode_channel_data(0x4001, b"hello", true);
        assert_eq!(tcp.len(), 12);
        assert_eq!(decode_channel_data(&tcp), Some((0x4001, &b"hello"[..])));
        assert!(!is_channel_data(&[0x00, 0x01, 0, 0]));
        assert_eq!(decode_channel_data(&[0x40, 0x01, 0, 9, 1]), None);
    }

    #[test]
    fn parses_turn_urls() {
        let u = parse_turn_url("turn:go.tezconnect.uz:3478?transport=udp").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.transport), ("go.tezconnect.uz", 3478, TurnTransport::Udp));
        let u = parse_turn_url("turn:go.tezconnect.uz:3478?transport=tcp").unwrap();
        assert_eq!(u.transport, TurnTransport::Tcp);
        let u = parse_turn_url("turns:go.tezconnect.uz:5349?transport=tcp").unwrap();
        assert_eq!((u.port, u.transport), (5349, TurnTransport::Tls));
        let u = parse_turn_url("turn:example.org").unwrap();
        assert_eq!((u.port, u.transport), (3478, TurnTransport::Udp));
        assert_eq!(parse_turn_url("turns:example.org").unwrap().port, 5349);
        assert!(parse_turn_url("stun:example.org").is_none());
        assert!(parse_turn_url("turns:x?transport=udp").is_none());
        assert!(parse_turn_url("turn:[::1]:3478").is_none());
        assert!(parse_turn_url("turn:x:port").is_none());
    }
}
