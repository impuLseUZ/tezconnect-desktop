//! This device's login on one server: registers once, keeps the refresh token in the
//! encrypted store and hands out access tokens.
//!
//! All token work happens under one async mutex, so two refreshes with the same refresh
//! token can never run at once (the server would treat the second as theft and revoke
//! the login). A rotated refresh token is saved before the new access token is used.

use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use super::api::{Api, ApiError, DeviceProfile, IceServerList};
use super::config::ENROLLMENT_KEY;
use super::credentials::{CredentialStore, Credentials};
use crate::device::RemoteId;

/// Refresh codes meaning the login is gone for good: only a new registration helps.
const LOGIN_LOST: &[&str] = &[
    "invalid_refresh_token",
    "refresh_token_expired",
    "refresh_token_revoked",
    "refresh_token_reused",
    "token_revoked",
    "invalid_token",
];

#[derive(Debug, Clone, PartialEq)]
pub enum AccountError {
    Network {
        message: String,
        certificate: bool,
    },
    /// Wait this long before asking again.
    RateLimited(Duration),
    /// The administrator blocked this device.
    Blocked,
    /// The server only registers devices with a key this build does not have.
    EnrollmentKey,
    /// This version is below the server's minimum.
    ClientOutdated,
    /// Any other refusal; the code is for the log.
    Rejected(String),
    /// The encrypted credential file could not be written.
    Storage(String),
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountError::Network { message, .. } => write!(f, "network: {message}"),
            AccountError::RateLimited(d) => write!(f, "rate limited for {}s", d.as_secs()),
            AccountError::Blocked => write!(f, "device blocked"),
            AccountError::EnrollmentKey => write!(f, "registration needs an enrollment key"),
            AccountError::ClientOutdated => write!(f, "the server needs a newer version of this program"),
            AccountError::Rejected(code) => write!(f, "rejected: {code}"),
            AccountError::Storage(m) => write!(f, "credential storage: {m}"),
        }
    }
}

impl From<ApiError> for AccountError {
    fn from(err: ApiError) -> Self {
        match err {
            ApiError::Network {
                message,
                certificate,
            } => AccountError::Network {
                message,
                certificate,
            },
            ApiError::Http {
                status: 429,
                retry_after,
                ..
            } => AccountError::RateLimited(retry_after.unwrap_or(Duration::from_secs(60))),
            ApiError::Http { code, .. } if code == "device_blocked" => AccountError::Blocked,
            ApiError::Http { code, .. } if code == "invalid_enrollment_key" => {
                AccountError::EnrollmentKey
            }
            ApiError::Http { code, .. } if code == "client_outdated" => AccountError::ClientOutdated,
            ApiError::Http { code, .. } => AccountError::Rejected(code),
        }
    }
}

/// A usable access token and the Remote ID it belongs to.
#[derive(Debug, Clone)]
pub struct Login {
    pub access_token: String,
    pub remote_id: RemoteId,
}

struct AccessToken {
    token: String,
    expires: Instant,
}

#[derive(Default)]
struct Inner {
    loaded: bool,
    credentials: Option<Credentials>,
    access: Option<AccessToken>,
}

pub struct Account {
    api: Api,
    store: CredentialStore,
    origin: String,
    inner: Mutex<Inner>,
}

impl Account {
    pub fn new(api: Api, store: CredentialStore, origin: String) -> Self {
        Self {
            api,
            store,
            origin,
            inner: Mutex::new(Inner::default()),
        }
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Returns an access token valid for at least `min_valid`, registering the device
    /// first if it has no login on this server yet.
    pub async fn login(
        &self,
        profile: &DeviceProfile,
        min_valid: Duration,
    ) -> Result<Login, AccountError> {
        let mut inner = self.inner.lock().await;
        if !inner.loaded {
            inner.credentials = self
                .store
                .load(&self.origin)
                .map_err(|e| AccountError::Storage(e.to_string()))?;
            inner.loaded = true;
        }
        let Some(credentials) = inner.credentials.clone() else {
            return self.register(&mut inner, profile).await;
        };
        if let Some(access) = &inner.access
            && access.expires > Instant::now() + min_valid
        {
            return Ok(Login {
                access_token: access.token.clone(),
                remote_id: credentials.remote_id,
            });
        }

        let started = Instant::now();
        match self.api.refresh(&credentials.refresh_token).await {
            Ok(tokens) => {
                let next = Credentials {
                    refresh_token: tokens.refresh_token,
                    ..credentials
                };
                // Saved before the access token is handed out: if this fails, the
                // rotated refresh token would be lost on restart.
                self.store
                    .save(&self.origin, &next)
                    .map_err(|e| AccountError::Storage(e.to_string()))?;
                let remote_id = next.remote_id;
                inner.credentials = Some(next);
                inner.access = Some(AccessToken {
                    token: tokens.access_token.clone(),
                    expires: started + Duration::from_secs(tokens.access_token_expires_in),
                });
                Ok(Login {
                    access_token: tokens.access_token,
                    remote_id,
                })
            }
            Err(ApiError::Http { status, code, .. })
                if status == 401 || LOGIN_LOST.contains(&code.as_str()) =>
            {
                tracing::warn!(
                    code,
                    old_id = %credentials.remote_id.formatted(),
                    "the server no longer accepts this device's login; registering again (the Remote ID will change)"
                );
                inner.credentials = None;
                inner.access = None;
                if let Err(e) = self.store.remove(&self.origin) {
                    tracing::warn!("cannot remove the old server login: {e}");
                }
                self.register(&mut inner, profile).await
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Stores on the server whether this device accepts connection requests.
    pub async fn set_allow_incoming(
        &self,
        profile: &DeviceProfile,
        allow: bool,
    ) -> Result<(), AccountError> {
        let login = self.login(profile, Duration::from_secs(30)).await?;
        match self.api.set_allow_incoming(&login.access_token, allow).await {
            Err(ApiError::Http { status: 401, .. }) => {
                // The token was revoked early; one more try with a fresh one.
                self.invalidate_access().await;
                let login = self.login(profile, Duration::from_secs(30)).await?;
                Ok(self.api.set_allow_incoming(&login.access_token, allow).await?)
            }
            other => Ok(other?),
        }
    }

    /// A fresh STUN/TURN list for an accepted session.
    pub async fn ice_servers(
        &self,
        profile: &DeviceProfile,
        session_id: &str,
    ) -> Result<IceServerList, AccountError> {
        let login = self.login(profile, Duration::from_secs(30)).await?;
        match self.api.ice_servers(&login.access_token, session_id).await {
            Err(ApiError::Http { status: 401, .. }) => {
                self.invalidate_access().await;
                let login = self.login(profile, Duration::from_secs(30)).await?;
                Ok(self.api.ice_servers(&login.access_token, session_id).await?)
            }
            other => Ok(other?),
        }
    }

    /// Forgets the cached access token, so the next `login` refreshes it.
    pub async fn invalidate_access(&self) {
        self.inner.lock().await.access = None;
    }

    /// The server deleted this device: drop the stored login. The next `login`
    /// registers a new device.
    pub async fn forget(&self) {
        let mut inner = self.inner.lock().await;
        inner.credentials = None;
        inner.access = None;
        inner.loaded = true;
        if let Err(e) = self.store.remove(&self.origin) {
            tracing::warn!("cannot remove the server login: {e}");
        }
    }

    async fn register(
        &self,
        inner: &mut Inner,
        profile: &DeviceProfile,
    ) -> Result<Login, AccountError> {
        tracing::info!(server = %self.origin, "registering this device on the server");
        let started = Instant::now();
        let response = self.api.register(profile, ENROLLMENT_KEY).await?;
        let remote_id = RemoteId::parse(&response.remote_id)
            .map_err(|_| AccountError::Rejected("server sent an invalid Remote ID".into()))?;
        let credentials = Credentials {
            device_id: response.device_id,
            remote_id,
            refresh_token: response.refresh_token,
        };
        self.store
            .save(&self.origin, &credentials)
            .map_err(|e| AccountError::Storage(e.to_string()))?;
        tracing::info!(remote_id = %remote_id.formatted(), "registered on the server");
        inner.credentials = Some(credentials);
        inner.access = Some(AccessToken {
            token: response.access_token.clone(),
            expires: started + Duration::from_secs(response.access_token_expires_in),
        });
        Ok(Login {
            access_token: response.access_token,
            remote_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_errors_map_to_account_errors() {
        let http = |status, code: &str, retry| ApiError::Http {
            status,
            code: code.into(),
            retry_after: retry,
        };
        assert_eq!(
            AccountError::from(http(429, "rate_limited", Some(Duration::from_secs(7)))),
            AccountError::RateLimited(Duration::from_secs(7))
        );
        assert_eq!(
            AccountError::from(http(403, "device_blocked", None)),
            AccountError::Blocked
        );
        assert_eq!(
            AccountError::from(http(403, "invalid_enrollment_key", None)),
            AccountError::EnrollmentKey
        );
        assert_eq!(
            AccountError::from(http(400, "invalid_field", None)),
            AccountError::Rejected("invalid_field".into())
        );
    }
}
