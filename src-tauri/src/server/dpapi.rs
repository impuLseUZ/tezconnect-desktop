//! Windows DPAPI: encrypts data so that only the current Windows user on this computer
//! can decrypt it. Used for the server refresh token.

use crate::error::AppResult;

/// Extra secret mixed into the encryption so other programs of the same user cannot
/// decrypt the blob by simply calling `CryptUnprotectData` without knowing it.
#[cfg(windows)]
const ENTROPY: &[u8] = b"uz.tezconnect.nexdesk/server-credentials/v1";

#[cfg(windows)]
pub fn protect(plain: &[u8]) -> AppResult<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData};
    use windows::core::PCWSTR;

    let input = blob(plain);
    let entropy = blob(ENTROPY);
    let mut output = empty_blob();
    // SAFETY: the input blobs point to live slices for the duration of the call; the
    // output is allocated by Windows and released in `take`.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
        Ok(take(output))
    }
}

#[cfg(windows)]
pub fn unprotect(sealed: &[u8]) -> AppResult<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData};

    let input = blob(sealed);
    let entropy = blob(ENTROPY);
    let mut output = empty_blob();
    // SAFETY: as in `protect`.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
        Ok(take(output))
    }
}

#[cfg(windows)]
fn blob(data: &[u8]) -> windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
    windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

#[cfg(windows)]
fn empty_blob() -> windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
    windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    }
}

/// Copies a DPAPI output blob and frees the Windows allocation.
///
/// # Safety
/// `blob` must come from a successful `CryptProtectData` / `CryptUnprotectData` call.
#[cfg(windows)]
unsafe fn take(blob: windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB) -> Vec<u8> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    if blob.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        let bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        // Wipe before freeing: for `unprotect` this buffer holds the plaintext.
        std::ptr::write_bytes(blob.pbData, 0, blob.cbData as usize);
        let _ = LocalFree(Some(HLOCAL(blob.pbData.cast())));
        bytes
    }
}

#[cfg(not(windows))]
pub fn protect(_plain: &[u8]) -> AppResult<Vec<u8>> {
    Err(crate::error::AppError::Platform(
        "secure credential storage is only implemented on Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn unprotect(_sealed: &[u8]) -> AppResult<Vec<u8>> {
    protect(&[])
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let sealed = protect(b"rt_secret").unwrap();
        assert!(!sealed.windows(9).any(|w| w == b"rt_secret"));
        assert_eq!(unprotect(&sealed).unwrap(), b"rt_secret");
    }

    #[test]
    fn tampered_blob_is_rejected() {
        let mut sealed = protect(b"rt_secret").unwrap();
        let last = sealed.len() - 1;
        sealed[last] ^= 0xff;
        assert!(unprotect(&sealed).is_err());
    }
}
