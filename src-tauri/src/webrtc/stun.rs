//! STUN Binding (RFC 8489) pieces for the host's server-reflexive candidate: the public
//! address and port the NAT maps the host's UDP socket to.
//!
//! str0m does not gather candidates itself. The host's peer sends these requests from
//! the very sockets str0m uses and picks the answers out of the received datagrams by
//! transaction id (see `webrtc::host`), retrying while the offer is already out.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use crate::server::protocol::IceServer;

const MAGIC_COOKIE: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const DEFAULT_STUN_PORT: u16 = 3478;
/// How long resolving the STUN host names may take.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(3);

/// IPv4 addresses of the `stun:` servers in the session's ICE configuration.
/// TURN entries are skipped: the host only needs its public mapping.
pub async fn stun_servers(ice: &[IceServer]) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for url in ice.iter().flat_map(|s| s.urls.iter()) {
        let Some((host, port)) = parse_stun_url(url) else {
            continue;
        };
        match tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((host.as_str(), port)))
            .await
        {
            Ok(Ok(addrs)) => out.extend(addrs.filter(SocketAddr::is_ipv4)),
            Ok(Err(e)) => tracing::warn!(%host, "cannot resolve the STUN server: {e}"),
            Err(_) => tracing::warn!(%host, "resolving the STUN server timed out"),
        }
    }
    out.dedup();
    out
}

/// `stun:host[:port][?query]` → `(host, port)`. `stuns:` (TLS) is not used for UDP.
fn parse_stun_url(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("stun:")?;
    let rest = rest.split('?').next()?;
    if rest.is_empty() {
        return None;
    }
    // IPv6 literals ("[::1]:3478") are skipped: the host's sockets are IPv4.
    if rest.starts_with('[') {
        return None;
    }
    match rest.rsplit_once(':') {
        Some((host, port)) => Some((host.to_string(), port.parse().ok()?)),
        None => Some((rest.to_string(), DEFAULT_STUN_PORT)),
    }
}

pub(crate) fn binding_request(transaction: &[u8; 12]) -> [u8; 20] {
    let mut out = [0u8; 20];
    out[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    // Message length 0: no attributes.
    out[4..8].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
    out[8..20].copy_from_slice(transaction);
    out
}

/// The mapped address from a Binding success response to `transaction`.
pub(crate) fn parse_binding_response(data: &[u8], transaction: &[u8; 12]) -> Option<SocketAddr> {
    if data.len() < 20
        || u16::from_be_bytes([data[0], data[1]]) != BINDING_SUCCESS
        || u32::from_be_bytes([data[4], data[5], data[6], data[7]]) != MAGIC_COOKIE
        || &data[8..20] != transaction
    {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([data[2], data[3]]));
    let body = data.get(20..20 + length)?;
    let mut mapped = None;
    let mut offset = 0;
    while offset + 4 <= body.len() {
        let kind = u16::from_be_bytes([body[offset], body[offset + 1]]);
        let len = usize::from(u16::from_be_bytes([body[offset + 2], body[offset + 3]]));
        let value = body.get(offset + 4..offset + 4 + len)?;
        match kind {
            ATTR_XOR_MAPPED_ADDRESS => {
                if let Some(addr) = ipv4_attribute(value, true) {
                    return Some(addr);
                }
            }
            ATTR_MAPPED_ADDRESS => mapped = mapped.or_else(|| ipv4_attribute(value, false)),
            _ => {}
        }
        // Attributes are padded to 4 bytes.
        offset += 4 + len.div_ceil(4) * 4;
    }
    mapped
}

fn ipv4_attribute(value: &[u8], xor: bool) -> Option<SocketAddr> {
    // reserved(1) family(1) port(2) address(4); family 0x01 = IPv4.
    if value.len() < 8 || value[1] != 0x01 {
        return None;
    }
    let mut port = u16::from_be_bytes([value[2], value[3]]);
    let mut ip = u32::from_be_bytes([value[4], value[5], value[6], value[7]]);
    if xor {
        port ^= (MAGIC_COOKIE >> 16) as u16;
        ip ^= MAGIC_COOKIE;
    }
    Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stun_urls() {
        assert_eq!(
            parse_stun_url("stun:go.tezconnect.uz:3478"),
            Some(("go.tezconnect.uz".into(), 3478))
        );
        assert_eq!(
            parse_stun_url("stun:example.org?transport=udp"),
            Some(("example.org".into(), 3478))
        );
        assert_eq!(parse_stun_url("turn:go.tezconnect.uz:3478?transport=udp"), None);
        assert_eq!(parse_stun_url("stuns:x:5349"), None);
        assert_eq!(parse_stun_url("stun:[::1]:3478"), None);
        assert_eq!(parse_stun_url("stun:x:notaport"), None);
    }

    /// Example from RFC 5769 §2.2 (IPv4 response): 192.0.2.1:32853.
    #[test]
    fn parses_rfc5769_response() {
        let transaction: [u8; 12] = [
            0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae,
        ];
        let mut response = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        response.extend_from_slice(&transaction);
        // XOR-MAPPED-ADDRESS
        response.extend_from_slice(&[
            0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43,
        ]);
        assert_eq!(
            parse_binding_response(&response, &transaction),
            Some("192.0.2.1:32853".parse().unwrap())
        );
        // A response to another transaction is ignored.
        assert_eq!(parse_binding_response(&response, &[0u8; 12]), None);
        // Truncated attributes are rejected.
        assert_eq!(
            parse_binding_response(&response[..response.len() - 2], &transaction),
            None
        );
    }

    #[test]
    fn request_shape() {
        let r = binding_request(&[7u8; 12]);
        assert_eq!(&r[0..4], &[0x00, 0x01, 0x00, 0x00]);
        assert_eq!(&r[4..8], &[0x21, 0x12, 0xa4, 0x42]);
        assert_eq!(&r[8..20], &[7u8; 12]);
    }
}
