//! This device's login on the server (device id, Remote ID, refresh token), keyed by
//! server address, one store per data profile: a DPAPI-encrypted file on Windows, the
//! login Keychain on macOS.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::device::RemoteId;
use crate::error::AppResult;

const FILE_VERSION: u32 = 1;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credentials {
    pub device_id: String,
    pub remote_id: RemoteId,
    pub refresh_token: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("device_id", &self.device_id)
            .field("remote_id", &self.remote_id)
            .field("refresh_token", &"<redacted>")
            .finish()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct CredentialFile {
    version: u32,
    /// Server origin (`https://host:port`) → login on that server.
    servers: BTreeMap<String, Credentials>,
}

/// Protected credential store. Not safe for use by two processes at once; each data
/// profile (and so each running instance) has its own.
pub struct CredentialStore {
    path: PathBuf,
}

impl CredentialStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self, origin: &str) -> AppResult<Option<Credentials>> {
        Ok(self.read()?.servers.remove(origin))
    }

    /// Stores (replaces) the login for `origin`. The file is replaced atomically.
    pub fn save(&self, origin: &str, credentials: &Credentials) -> AppResult<()> {
        let mut file = self.read()?;
        file.servers.insert(origin.to_string(), credentials.clone());
        self.write(&file)
    }

    pub fn remove(&self, origin: &str) -> AppResult<()> {
        let mut file = self.read()?;
        if file.servers.remove(origin).is_some() {
            self.write(&file)?;
        }
        Ok(())
    }

    fn read(&self) -> AppResult<CredentialFile> {
        let empty = || CredentialFile {
            version: FILE_VERSION,
            ..CredentialFile::default()
        };
        let parsed = match vault::load(&self.path) {
            Ok(None) => return Ok(empty()),
            Ok(Some(plain)) => serde_json::from_slice::<CredentialFile>(&plain).map_err(Into::into),
            Err(e) => Err(e),
        };
        match parsed {
            Ok(file) => Ok(file),
            Err(e) => {
                // Unreadable (copied from another account, damaged): put it aside instead
                // of failing forever; the device registers again.
                tracing::error!("server credentials are unreadable ({e}); setting them aside");
                vault::set_aside(&self.path)?;
                Ok(empty())
            }
        }
    }

    fn write(&self, file: &CredentialFile) -> AppResult<()> {
        vault::store(&self.path, &serde_json::to_vec(file)?)
    }
}

/// Where the login is kept, per platform. The same JSON either way.
#[cfg(windows)]
pub(crate) mod vault {
    use std::fs;
    use std::io::Write;
    use std::path::Path;

    use super::super::dpapi;
    use crate::error::{AppError, AppResult};
    use crate::utils::time::now_ms;

    /// A DPAPI-encrypted file, readable only by this Windows account on this computer.
    pub fn load(path: &Path) -> AppResult<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(sealed) => dpapi::unprotect(&sealed).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn store(path: &Path, plain: &[u8]) -> AppResult<()> {
        let dir = path
            .parent()
            .ok_or_else(|| AppError::Internal(format!("path has no parent: {}", path.display())))?;
        fs::create_dir_all(dir)?;
        let sealed = dpapi::protect(plain)?;
        // Replaced atomically.
        let tmp = path.with_extension("dat.tmp");
        {
            let mut out = fs::File::create(&tmp)?;
            out.write_all(&sealed)?;
            out.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn remove(path: &Path) -> AppResult<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn set_aside(path: &Path) -> AppResult<()> {
        let backup = path.with_extension(format!("corrupt-{}.dat", now_ms()));
        tracing::warn!("unreadable credentials moved to {}", backup.display());
        fs::rename(path, &backup)?;
        Ok(())
    }
}

/// An item in the login Keychain (which encrypts it), named after the data profile's
/// credential path so profiles stay apart.
#[cfg(target_os = "macos")]
pub(crate) mod vault {
    use std::path::Path;

    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    use crate::error::{AppError, AppResult};

    const SERVICE: &str = "uz.tezconnect.nexdesk.server-login";
    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25300;

    fn account(path: &Path) -> String {
        path.display().to_string()
    }

    fn keychain(e: security_framework::base::Error) -> AppError {
        AppError::Platform(format!("Keychain: {e} ({})", e.code()))
    }

    pub fn load(path: &Path) -> AppResult<Option<Vec<u8>>> {
        match get_generic_password(SERVICE, &account(path)) {
            Ok(plain) => Ok(Some(plain)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(keychain(e)),
        }
    }

    pub fn store(path: &Path, plain: &[u8]) -> AppResult<()> {
        set_generic_password(SERVICE, &account(path), plain).map_err(keychain)
    }

    pub fn remove(path: &Path) -> AppResult<()> {
        set_aside(path)
    }

    pub fn set_aside(path: &Path) -> AppResult<()> {
        match delete_generic_password(SERVICE, &account(path)) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(e) => Err(keychain(e)),
        }
    }
}

/// Linux: a file only this user can read, like an SSH key. It is not encrypted: a
/// keyring is not there on every desktop, and a login that depends on one would fail
/// without it (docs/SECURITY.md).
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) mod vault {
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::Path;

    use crate::error::{AppError, AppResult};
    use crate::utils::time::now_ms;

    pub fn load(path: &Path) -> AppResult<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(plain) => Ok(Some(plain)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn store(path: &Path, plain: &[u8]) -> AppResult<()> {
        let dir = path
            .parent()
            .ok_or_else(|| AppError::Internal(format!("path has no parent: {}", path.display())))?;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        // Replaced atomically. The mode counts only for a new file, so no old one is reused.
        let tmp = path.with_extension("dat.tmp");
        remove(&tmp)?;
        {
            let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
            out.write_all(plain)?;
            out.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn remove(path: &Path) -> AppResult<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn set_aside(path: &Path) -> AppResult<()> {
        let backup = path.with_extension(format!("corrupt-{}.dat", now_ms()));
        tracing::warn!("unreadable credentials moved to {}", backup.display());
        fs::rename(path, &backup)?;
        Ok(())
    }
}

// Not on a Mac: there the store is the real login Keychain.
#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use std::fs;

    use super::*;

    fn creds(token: &str) -> Credentials {
        Credentials {
            device_id: "01938f6e".into(),
            remote_id: RemoteId::from_u32(839_245_761).unwrap(),
            refresh_token: token.into(),
        }
    }

    #[test]
    fn stores_per_server_and_encrypts() {
        let dir = tempfile::tempdir().unwrap();
        let store = CredentialStore::new(dir.path().join("server-credentials.dat"));
        assert_eq!(store.load("https://a").unwrap(), None);
        store.save("https://a", &creds("rt_one")).unwrap();
        store.save("https://b", &creds("rt_two")).unwrap();
        store.save("https://a", &creds("rt_three")).unwrap();
        assert_eq!(store.load("https://a").unwrap(), Some(creds("rt_three")));
        assert_eq!(store.load("https://b").unwrap(), Some(creds("rt_two")));

        let path = dir.path().join("server-credentials.dat");
        #[cfg(windows)]
        assert!(!fs::read(&path).unwrap().windows(6).any(|w| w == b"rt_two"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        store.remove("https://a").unwrap();
        assert_eq!(store.load("https://a").unwrap(), None);
    }

    #[test]
    fn unreadable_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server-credentials.dat");
        fs::write(&path, b"not a login").unwrap();
        let store = CredentialStore::new(path.clone());
        assert_eq!(store.load("https://a").unwrap(), None);
        assert!(!path.exists());
    }

    #[test]
    fn debug_hides_the_token() {
        assert!(!format!("{:?}", creds("rt_secret")).contains("rt_secret"));
    }
}
