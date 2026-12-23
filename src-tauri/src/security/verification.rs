//! Session verification code: six digits both people read out to each other.
//!
//! WebRTC encrypts with DTLS, and each side checks the other's certificate against the
//! fingerprint in the SDP it received. The SDP travels through the signaling path (the
//! Tez Connect server, or the LAN), so whoever controls that path could put their own
//! fingerprints in and sit in the middle. They cannot make both sides compute the same
//! code, though: the host would hash its fingerprint with the attacker's, the viewer the
//! attacker's with its own. Matching codes mean nobody is in between.
//!
//! Both sides derive the code from the same two SDPs (the host's offer and the viewer's
//! answer), in Rust, with this one function.

use crate::webrtc::turn::crypto::sha256;

/// Domain separation: the hash is used for nothing else.
const CONTEXT: &str = "tezconnect-verification-v1";

const CHANNEL_CONTEXT: &str = "tezconnect-channel-v1";

/// The verification code ("482 913") for a session whose host offered `offer_sdp` and
/// whose viewer answered `answer_sdp`; `None` if either has no DTLS fingerprint.
pub fn verification_code(offer_sdp: &str, answer_sdp: &str) -> Option<String> {
    let host = fingerprint(offer_sdp)?;
    let viewer = fingerprint(answer_sdp)?;
    let digest = sha256(format!("{CONTEXT}\n{host}\n{viewer}").as_bytes());
    let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    Some(format!("{:03} {:03}", n / 1000, n % 1000))
}

/// Names one encrypted connection by both certificates, for proofs that must not work on
/// another one ([`super::password`]); `None` if either SDP has no DTLS fingerprint.
pub fn channel_id(offer_sdp: &str, answer_sdp: &str) -> Option<[u8; 32]> {
    let host = fingerprint(offer_sdp)?;
    let viewer = fingerprint(answer_sdp)?;
    Some(sha256(format!("{CHANNEL_CONTEXT}\n{host}\n{viewer}").as_bytes()))
}

/// The first `a=fingerprint:` of an SDP, normalized ("sha-256 AB:CD:…") so both sides
/// hash the same text whatever spelling each engine uses.
fn fingerprint(sdp: &str) -> Option<String> {
    sdp.lines().find_map(|line| {
        let value = line.trim().strip_prefix("a=fingerprint:")?;
        let (hash, hex) = value.trim().split_once(' ')?;
        let hex = hex.trim();
        let valid = !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit() || c == ':');
        valid.then(|| format!("{} {}", hash.to_ascii_lowercase(), hex.to_ascii_uppercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "a=fingerprint:sha-256 12:AB:34:CD:56:EF:78:90:12:AB:34:CD:56:EF:78:90:12:AB:34:CD:56:EF:78:90:12:AB:34:CD:56:EF:78:90";
    const VIEWER: &str = "a=fingerprint:sha-256 98:76:54:32:10:FE:DC:BA:98:76:54:32:10:FE:DC:BA:98:76:54:32:10:FE:DC:BA:98:76:54:32:10:FE:DC:BA";
    const OTHER: &str = "a=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF";

    fn sdp(fingerprint_line: &str) -> String {
        format!("v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n{fingerprint_line}\r\na=setup:actpass\r\n")
    }

    #[test]
    fn six_digits_in_two_groups() {
        let code = verification_code(&sdp(HOST), &sdp(VIEWER)).unwrap();
        assert_eq!(code.len(), 7);
        assert!(code.chars().enumerate().all(|(i, c)| if i == 3 { c == ' ' } else { c.is_ascii_digit() }));
    }

    #[test]
    fn both_sides_agree_whatever_the_spelling() {
        let host_view = verification_code(&sdp(HOST), &sdp(VIEWER));
        // The viewer's engine may write the hash name in capitals and the hex in lower case.
        let respell = |line: &str| {
            let hex = line.rsplit(' ').next().unwrap().to_ascii_lowercase();
            format!("a=fingerprint:SHA-256  {hex} ")
        };
        let viewer_view = verification_code(&sdp(&respell(HOST)), &sdp(&respell(VIEWER)));
        assert!(host_view.is_some());
        assert_eq!(host_view, viewer_view);
    }

    #[test]
    fn a_swapped_fingerprint_changes_the_code() {
        let genuine = verification_code(&sdp(HOST), &sdp(VIEWER));
        // A man in the middle: each side sees the attacker's certificate instead of the peer's.
        let at_host = verification_code(&sdp(HOST), &sdp(OTHER));
        let at_viewer = verification_code(&sdp(OTHER), &sdp(VIEWER));
        assert_ne!(genuine, at_host);
        assert_ne!(genuine, at_viewer);
        assert_ne!(at_host, at_viewer);
    }

    #[test]
    fn a_channel_is_the_same_on_both_sides_and_only_there() {
        let id = channel_id(&sdp(HOST), &sdp(VIEWER));
        assert!(id.is_some());
        assert_eq!(id, channel_id(&sdp(&HOST.to_lowercase()), &sdp(VIEWER)));
        assert_ne!(id, channel_id(&sdp(HOST), &sdp(OTHER)));
        assert_ne!(id, channel_id(&sdp(OTHER), &sdp(VIEWER)));
    }

    #[test]
    fn roles_matter() {
        assert_ne!(
            verification_code(&sdp(HOST), &sdp(VIEWER)),
            verification_code(&sdp(VIEWER), &sdp(HOST))
        );
    }

    #[test]
    fn no_fingerprint_no_code() {
        assert_eq!(verification_code("v=0\r\n", &sdp(VIEWER)), None);
        assert_eq!(verification_code(&sdp(HOST), &sdp("a=fingerprint:sha-256 not-hex!")), None);
    }
}
