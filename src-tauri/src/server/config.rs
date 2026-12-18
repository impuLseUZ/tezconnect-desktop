//! Where the Tez Connect server is and how the client identifies itself to it.

use reqwest::Url;

use crate::error::{AppError, AppResult};

/// Production server. The address is a setting (dev / prod), this is only its default.
pub const DEFAULT_SERVER_URL: &str = "https://go.tezconnect.uz:3477";

/// Registration key for servers in `enrollment_key` mode. Supplied by the build
/// environment (`TEZCONNECT_ENROLLMENT_KEY`), never stored in the repository.
pub const ENROLLMENT_KEY: Option<&str> = option_env!("TEZCONNECT_ENROLLMENT_KEY");

/// A validated server address and the URLs derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEndpoint {
    /// `https://host:port`, also the key credentials are stored under.
    pub origin: String,
    /// Base of the HTTP API, `…/api/v1`.
    pub api: String,
    /// Signaling WebSocket, `wss://…/api/v1/ws`.
    pub ws: String,
    /// `host:port` for display.
    pub display: String,
}

impl ServerEndpoint {
    /// Accepts `https://host[:port]` (a trailing slash is fine). Plain `http://` is only
    /// allowed for a server on this computer during development.
    pub fn parse(input: &str) -> AppResult<Self> {
        let malformed = || {
            AppError::invalid(
                "serverUrl",
                "Server address must look like https://server:port",
            )
        };
        let trimmed = input.trim().trim_end_matches('/');
        let url = Url::parse(trimmed).map_err(|_| malformed())?;
        let host = url
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(malformed)?;
        let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let secure = match url.scheme() {
            "https" => true,
            "http" if local => false,
            "http" => {
                return Err(AppError::invalid(
                    "serverUrlInsecure",
                    "Server address must start with https://",
                ));
            }
            _ => return Err(malformed()),
        };
        let extra = !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/");
        if extra {
            return Err(malformed());
        }
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        let origin = format!("{}://{authority}", url.scheme());
        let ws_scheme = if secure { "wss" } else { "ws" };
        Ok(Self {
            api: format!("{origin}/api/v1"),
            ws: format!("{ws_scheme}://{authority}/api/v1/ws"),
            display: authority,
            origin,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_address() {
        let e = ServerEndpoint::parse(DEFAULT_SERVER_URL).unwrap();
        assert_eq!(e.origin, "https://go.tezconnect.uz:3477");
        assert_eq!(e.api, "https://go.tezconnect.uz:3477/api/v1");
        assert_eq!(e.ws, "wss://go.tezconnect.uz:3477/api/v1/ws");
        assert_eq!(e.display, "go.tezconnect.uz:3477");
    }

    #[test]
    fn normalizes_input() {
        let e = ServerEndpoint::parse("  HTTPS://Go.TezConnect.uz:3477/ ").unwrap();
        assert_eq!(e.origin, "https://go.tezconnect.uz:3477");
        let e = ServerEndpoint::parse("https://example.com:443").unwrap();
        assert_eq!(e.origin, "https://example.com");
    }

    #[test]
    fn plain_http_only_for_this_computer() {
        let e = ServerEndpoint::parse("http://127.0.0.1:8080").unwrap();
        assert_eq!(e.ws, "ws://127.0.0.1:8080/api/v1/ws");
        assert!(ServerEndpoint::parse("http://localhost:8080").is_ok());
        assert!(ServerEndpoint::parse("http://go.tezconnect.uz:3477").is_err());
    }

    #[test]
    fn rejects_other_shapes() {
        for bad in [
            "",
            "go.tezconnect.uz",
            "ftp://go.tezconnect.uz",
            "https://go.tezconnect.uz/api/v1",
            "https://user:pw@go.tezconnect.uz",
            "https://go.tezconnect.uz/?x=1",
        ] {
            assert!(
                ServerEndpoint::parse(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }
}
