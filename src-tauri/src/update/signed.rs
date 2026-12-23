//! The signature on an update. Whoever can change the website, or stands between it and
//! this computer, still cannot make Tez Connect install anything: an installer is
//! accepted only with an Ed25519 signature by the project's own key, which is kept
//! outside the website (`scripts/sign-update.mjs` makes the signatures).
//!
//! The signature covers the platform, version, size and SHA-256, so a genuine but
//! older installer cannot be passed off as a new version.

use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Ed25519 public key, in hex. The private one is in the repository's secrets.
const PUBLIC_KEY: &str = include_str!("public-key.txt");
/// Nothing Tez Connect ships comes near this.
const MAX_INSTALLER_BYTES: u64 = 300 * 1024 * 1024;

/// The `installer` part of the manifest: the file itself, not a download page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Installer {
    pub url: String,
    pub size: u64,
    /// Lower-case hex.
    pub sha256: String,
    /// Lower-case hex.
    pub signature: String,
}

impl Installer {
    /// Checks that the project's key signed this installer as `version`.
    pub fn verify(&self, platform: &str, version: &str) -> Result<(), String> {
        self.verify_with(PUBLIC_KEY.trim(), platform, version)
    }

    fn verify_with(&self, public_key: &str, platform: &str, version: &str) -> Result<(), String> {
        if self.size == 0 || self.size > MAX_INSTALLER_BYTES {
            return Err("the installer has an impossible size".into());
        }
        let key = from_hex(public_key).ok_or("the public key is broken")?;
        let signature = from_hex(&self.signature).ok_or("the signature is not hex")?;
        let text = format!("tezconnect-update-v1\n{platform}\n{version}\n{}\n{}\n", self.size, self.sha256);
        UnparsedPublicKey::new(&ED25519, key)
            .verify(text.as_bytes(), &signature)
            .map_err(|_| "the installer is not signed by Tez Connect".to_string())
    }
}

/// Size and SHA-256 of a download, compared with what was signed.
#[derive(Default)]
pub struct FileCheck {
    hash: Sha256,
    size: u64,
}

impl FileCheck {
    pub fn add(&mut self, bytes: &[u8]) {
        self.hash.update(bytes);
        self.size += bytes.len() as u64;
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn finish(self, installer: &Installer) -> Result<(), String> {
        if self.size != installer.size {
            return Err(format!("the installer has {} bytes instead of {}", self.size, installer.size));
        }
        let hash: String = self.hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if hash != installer.sha256 {
            return Err("the installer is not the one that was signed".into());
        }
        Ok(())
    }
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by `scripts/sign-update.mjs` with a key that exists only for this test.
    const TEST_KEY: &str = "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";
    const FILE: &[u8] = b"not really an installer";

    fn installer() -> Installer {
        Installer {
            url: "https://tezconnect.uz/downloads/x.exe".into(),
            size: 23,
            sha256: "110499c3d4d34a94a1ea70ae7e7353d32708e043bc0ccee13ec9fbdb7a9d20b1".into(),
            signature: "9b0544379ed0588c2d99bb8575e01f7ae5fc9d4cf6686637e16662c1b69bf01bf2a74200ed6c3d873089e8d0ff8a943aa3fb4bed7ea8394450ede9afea1a5c0d".into(),
        }
    }

    #[test]
    fn accepts_what_the_script_signed_and_nothing_else() {
        let good = installer();
        assert_eq!(good.verify_with(TEST_KEY, "windows", "9.9.9"), Ok(()));
        assert!(good.verify_with(TEST_KEY, "windows", "9.9.10").is_err());
        assert!(good.verify_with(TEST_KEY, "macos", "9.9.9").is_err());
        // Another key: the one built into the program did not sign the test file.
        assert!(good.verify("windows", "9.9.9").is_err());
        assert!(Installer { size: 24, ..good.clone() }.verify_with(TEST_KEY, "windows", "9.9.9").is_err());
        assert!(Installer { sha256: "0".repeat(64), ..good.clone() }.verify_with(TEST_KEY, "windows", "9.9.9").is_err());
        for signature in ["", "zz", "abc", "00", "жж"] {
            let bad = Installer { signature: signature.into(), ..good.clone() };
            assert!(bad.verify_with(TEST_KEY, "windows", "9.9.9").is_err(), "{signature}");
        }
    }

    #[test]
    fn the_built_in_key_is_a_key() {
        assert_eq!(from_hex(PUBLIC_KEY.trim()).map(|k| k.len()), Some(32));
    }

    #[test]
    fn a_changed_file_is_refused() {
        let check = |parts: &[&[u8]]| {
            let mut c = FileCheck::default();
            parts.iter().for_each(|p| c.add(p));
            c.finish(&installer())
        };
        assert_eq!(check(&[&FILE[..5], &FILE[5..]]), Ok(()));
        assert!(check(&[b"not really an installeR"]).is_err());
        assert!(check(&[&FILE[..5]]).is_err());
    }
}
