//! The access password: whoever knows it may connect without anyone answering here.
//!
//! The password itself never leaves the computer it is typed on, and is not kept here
//! either. The scheme is the one of SCRAM (RFC 5802) with Argon2id:
//!
//! ```text
//! client key = HMAC(Argon2id(password, salt), CONTEXT)
//! kept here  = salt, SHA-256(client key)                    ("stored key")
//! proof      = client key XOR HMAC(stored key, nonce + channel)
//! ```
//!
//! `channel` is made of both DTLS fingerprints of this connection ([`super::channel_id`]),
//! so a proof caught by someone in the middle is worth nothing on another connection. The
//! cost of Argon2id is fixed here, not told by the other side, so a false host cannot ask
//! for a cheap one.

use argon2::{Algorithm, Argon2, Params, Version};
use ring::hmac;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::webrtc::turn::crypto::sha256;

pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_PASSWORD_CHARS: usize = 128;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 32;
pub const KEY_LEN: usize = 32;

/// Argon2id: 64 MiB, 3 passes. A fraction of a second for a person, a lot for guessing.
const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;

const CLIENT_KEY_CONTEXT: &[u8] = b"tezconnect-access-client-key-v1";
const PROOF_CONTEXT: &[u8] = b"tezconnect-access-proof-v1";

type Key = [u8; KEY_LEN];

/// What is kept instead of the password. Checking a proof needs nothing more.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verifier {
    version: u32,
    pub salt: [u8; SALT_LEN],
    stored_key: Key,
}

const VERIFIER_VERSION: u32 = 1;

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Verifier(<redacted>)")
    }
}

impl Verifier {
    pub fn new(password: &str) -> AppResult<Self> {
        let chars = password.chars().count();
        if !(MIN_PASSWORD_CHARS..=MAX_PASSWORD_CHARS).contains(&chars) {
            return Err(AppError::invalid(
                "passwordLength",
                format!("The password must have {MIN_PASSWORD_CHARS} to {MAX_PASSWORD_CHARS} characters"),
            ));
        }
        let salt: [u8; SALT_LEN] = rand::random();
        Ok(Self { version: VERIFIER_VERSION, salt, stored_key: sha256(&client_key(password, &salt)?) })
    }

    pub fn from_json(bytes: &[u8]) -> AppResult<Self> {
        let verifier: Self = serde_json::from_slice(bytes)?;
        if verifier.version != VERIFIER_VERSION {
            return Err(AppError::Internal(format!("unknown password format {}", verifier.version)));
        }
        Ok(verifier)
    }

    /// Whether `proof` was made with the right password for this nonce and connection.
    pub fn check(&self, proof: &Key, nonce: &[u8; NONCE_LEN], channel: &Key) -> bool {
        let client_key = xor(proof, &mask(&self.stored_key, nonce, channel));
        same(&sha256(&client_key), &self.stored_key)
    }
}

/// The viewer's side: proves that the person here knows the password.
pub fn prove(password: &str, salt: &[u8; SALT_LEN], nonce: &[u8; NONCE_LEN], channel: &Key) -> AppResult<Key> {
    let key = client_key(password, salt)?;
    Ok(xor(&key, &mask(&sha256(&key), nonce, channel)))
}

fn client_key(password: &str, salt: &[u8; SALT_LEN]) -> AppResult<Key> {
    let failed = |e: argon2::Error| AppError::Internal(format!("Argon2: {e}"));
    let params = Params::new(MEMORY_KIB, PASSES, 1, Some(KEY_LEN)).map_err(failed)?;
    let mut salted = [0u8; KEY_LEN];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut salted)
        .map_err(failed)?;
    Ok(mac(&salted, &[CLIENT_KEY_CONTEXT]))
}

fn mask(stored_key: &Key, nonce: &[u8; NONCE_LEN], channel: &Key) -> Key {
    mac(stored_key, &[PROOF_CONTEXT, nonce, channel])
}

fn mac(key: &Key, parts: &[&[u8]]) -> Key {
    let mut context = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    parts.iter().for_each(|part| context.update(part));
    let mut out = [0u8; KEY_LEN];
    out.copy_from_slice(context.sign().as_ref());
    out
}

fn xor(a: &Key, b: &Key) -> Key {
    std::array::from_fn(|i| a[i] ^ b[i])
}

/// Compares without stopping at the first difference.
fn same(a: &Key, b: &Key) -> bool {
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: [u8; NONCE_LEN] = [7; NONCE_LEN];
    const CHANNEL: Key = [9; KEY_LEN];

    #[test]
    fn the_right_password_and_only_it_is_accepted() {
        let verifier = Verifier::new("верный пароль").unwrap();
        let proof = prove("верный пароль", &verifier.salt, &NONCE, &CHANNEL).unwrap();
        assert!(verifier.check(&proof, &NONCE, &CHANNEL));
        let wrong = prove("Верный пароль", &verifier.salt, &NONCE, &CHANNEL).unwrap();
        assert!(!verifier.check(&wrong, &NONCE, &CHANNEL));
        assert!(!verifier.check(&[0; KEY_LEN], &NONCE, &CHANNEL));
    }

    #[test]
    fn a_proof_works_once_and_on_one_connection() {
        let verifier = Verifier::new("12345678").unwrap();
        let proof = prove("12345678", &verifier.salt, &NONCE, &CHANNEL).unwrap();
        assert!(!verifier.check(&proof, &[8; NONCE_LEN], &CHANNEL));
        assert!(!verifier.check(&proof, &NONCE, &[1; KEY_LEN]));
    }

    #[test]
    fn what_is_kept_is_not_enough_to_connect() {
        let verifier = Verifier::new("12345678").unwrap();
        // Someone who read the file knows the stored key, not the client key.
        let forged = xor(&verifier.stored_key, &mask(&verifier.stored_key, &NONCE, &CHANNEL));
        assert!(!verifier.check(&forged, &NONCE, &CHANNEL));
    }

    #[test]
    fn same_password_twice_is_kept_differently() {
        assert_ne!(Verifier::new("12345678").unwrap(), Verifier::new("12345678").unwrap());
    }

    #[test]
    fn length_is_checked_in_characters() {
        assert!(Verifier::new("семьбук").is_err());
        assert!(Verifier::new(&"а".repeat(MAX_PASSWORD_CHARS + 1)).is_err());
    }

    #[test]
    fn survives_saving_and_hides_itself_in_logs() {
        let verifier = Verifier::new("12345678").unwrap();
        let json = serde_json::to_vec(&verifier).unwrap();
        assert_eq!(Verifier::from_json(&json).unwrap(), verifier);
        assert!(Verifier::from_json(b"{}").is_err());
        assert_eq!(format!("{verifier:?}"), "Verifier(<redacted>)");
    }
}
