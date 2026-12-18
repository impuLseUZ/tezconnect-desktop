//! HTTP API of the server: registration and token refresh.

use std::error::Error as _;
use std::time::Duration;

use reqwest::header::RETRY_AFTER;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::protocol::IceServer;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(windows)]
const PLATFORM: &str = "windows";
#[cfg(target_os = "macos")]
const PLATFORM: &str = "macos";
#[cfg(all(not(windows), not(target_os = "macos")))]
const PLATFORM: &str = "linux";

#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// No usable response: DNS, TCP, TLS or a malformed body.
    Network { message: String, certificate: bool },
    /// The server answered with an error code.
    Http {
        status: u16,
        code: String,
        retry_after: Option<Duration>,
    },
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network { message, .. } => write!(f, "network: {message}"),
            ApiError::Http { status, code, .. } => write!(f, "HTTP {status} {code}"),
        }
    }
}

/// What this device tells the server about itself.
#[derive(Debug, Clone)]
pub struct DeviceProfile {
    pub name: String,
    pub os_version: String,
    pub client_version: String,
}

impl DeviceProfile {
    /// Applies the server's field rules (lengths, no control or bidi characters).
    pub fn new(name: &str, os_version: &str, client_version: &str) -> Self {
        let name = clean(name, 64);
        let os = clean(os_version, 64);
        let version: String = client_version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
            .take(32)
            .collect();
        Self {
            name: if name.is_empty() {
                "Computer".into()
            } else {
                name
            },
            os_version: if os.is_empty() { PLATFORM.into() } else { os },
            client_version: if version.is_empty() {
                "0".into()
            } else {
                version
            },
        }
    }
}

fn clean(text: &str, max: usize) -> String {
    let is_bidi = |c: char| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let kept: String = text
        .chars()
        .filter(|c| !c.is_control() && !is_bidi(*c))
        .collect();
    kept.trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

#[derive(Serialize)]
struct RegisterRequest<'a> {
    device_name: &'a str,
    platform: &'static str,
    os_version: &'a str,
    client_version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    enrollment_key: Option<&'a str>,
}

#[derive(Deserialize)]
pub struct RegisterResponse {
    pub device_id: String,
    pub remote_id: String,
    pub access_token: String,
    pub access_token_expires_in: u64,
    pub refresh_token: String,
}

#[derive(Serialize)]
struct RefreshRequest<'a> {
    refresh_token: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct IceServerList {
    pub ice_servers: Vec<IceServer>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}

#[derive(Debug, Serialize)]
struct SettingsRequest {
    allow_incoming: bool,
}

#[derive(Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub access_token_expires_in: u64,
    pub refresh_token: String,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    code: String,
}

pub struct Api {
    http: reqwest::Client,
    base: String,
}

impl Api {
    pub fn new(base: &str, client_version: &str) -> Result<Self, ApiError> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(format!("TezConnect/{client_version} ({PLATFORM})"))
            .build()
            .map_err(network)?;
        Ok(Self {
            http,
            base: base.to_string(),
        })
    }

    pub async fn register(
        &self,
        profile: &DeviceProfile,
        enrollment_key: Option<&str>,
    ) -> Result<RegisterResponse, ApiError> {
        self.post(
            "/devices/register",
            &RegisterRequest {
                device_name: &profile.name,
                platform: PLATFORM,
                os_version: &profile.os_version,
                client_version: &profile.client_version,
                enrollment_key,
            },
        )
        .await
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<TokenResponse, ApiError> {
        self.post("/auth/refresh", &RefreshRequest { refresh_token })
            .await
    }

    /// Tells the server whether this device accepts connection requests. With `false`
    /// the server refuses them before they reach this computer.
    pub async fn set_allow_incoming(&self, access_token: &str, allow: bool) -> Result<(), ApiError> {
        let request = self
            .http
            .put(format!("{}/devices/me/settings", self.base))
            .bearer_auth(access_token)
            .json(&SettingsRequest {
                allow_incoming: allow,
            });
        Self::send(request).await.map(|_| ())
    }

    /// A fresh STUN/TURN list for an accepted session (renewal before the TURN
    /// credentials expire).
    pub async fn ice_servers(
        &self,
        access_token: &str,
        session_id: &str,
    ) -> Result<IceServerList, ApiError> {
        let request = self
            .http
            .get(format!("{}/ice-servers", self.base))
            .bearer_auth(access_token)
            .query(&[("session_id", session_id)]);
        Self::send(request)
            .await?
            .json::<IceServerList>()
            .await
            .map_err(network)
    }

    async fn post<B: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<R, ApiError> {
        let request = self.http.post(format!("{}{path}", self.base)).json(body);
        Self::send(request)
            .await?
            .json::<R>()
            .await
            .map_err(network)
    }

    /// Sends a request; any non-2xx status becomes [`ApiError::Http`].
    async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, ApiError> {
        let response = request.send().await.map_err(network)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let code = response
            .json::<ErrorBody>()
            .await
            .map(|b| b.error.code)
            .unwrap_or_else(|_| format!("http_{}", status.as_u16()));
        Err(ApiError::Http {
            status: status.as_u16(),
            code,
            retry_after,
        })
    }
}

/// Network error with its full cause chain (the TLS reason is usually a few levels down).
fn network(err: reqwest::Error) -> ApiError {
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    let certificate = message.to_ascii_lowercase().contains("certificate");
    ApiError::Network {
        message,
        certificate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_follows_server_rules() {
        let p = DeviceProfile::new(" Office\u{202E}PC\n ", "Windows 11 Pro", "0.1.0 beta!");
        assert_eq!(p.name, "OfficePC");
        assert_eq!(p.client_version, "0.1.0beta");
        let p = DeviceProfile::new(&"x".repeat(100), "", "");
        assert_eq!(p.name.chars().count(), 64);
        assert_eq!(p.os_version, PLATFORM);
        assert_eq!(p.client_version, "0");
        assert_eq!(DeviceProfile::new("  ", "w", "1").name, "Computer");
    }

    #[test]
    fn register_body_has_only_documented_fields() {
        let body = serde_json::to_value(RegisterRequest {
            device_name: "Office PC",
            platform: "windows",
            os_version: "Windows 11",
            client_version: "0.1.0",
            enrollment_key: None,
        })
        .unwrap();
        assert_eq!(
            body,
            serde_json::json!({"device_name":"Office PC","platform":"windows","os_version":"Windows 11","client_version":"0.1.0"})
        );
    }

    #[test]
    fn responses_ignore_unknown_fields() {
        let r: RegisterResponse = serde_json::from_str(
            r#"{"device_id":"d","remote_id":"839245761","remote_id_display":"839 245 761","token_type":"Bearer",
                "access_token":"a","access_token_expires_in":600,"refresh_token":"rt_x",
                "refresh_token_expires_at":"2027-12-04T10:00:00Z","protocol_version":1,"heartbeat_interval_ms":15000}"#,
        )
        .unwrap();
        assert_eq!(r.remote_id, "839245761");
        assert_eq!(r.access_token_expires_in, 600);
    }
}
