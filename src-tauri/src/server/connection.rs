//! The signaling WebSocket: sign in, register, send heartbeats, reconnect.
//!
//! Reconnect policy (server docs, §4.4): after a network error or a server-initiated
//! disconnect with `reconnect: true`, wait `retry_after_ms` if given, otherwise back off
//! 1 s → 30 s with ±30 % jitter. `superseded`, `blocked`, `deleted`, `client_outdated`,
//! a blocked device or a missing enrollment key stop the loop until the user asks to connect again.
//!
//! While online, the loop also forwards session messages both ways (see
//! [`super::sessions`]) and keeps the server's `allow_incoming` in step with settings.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use super::account::{Account, AccountError};
use super::api::{Api, DeviceProfile};
use super::credentials::CredentialStore;
use super::protocol::{
    self, AuthFailed, AuthRequired, Authenticate, Disconnect, Empty, ErrorPayload, Incoming,
    Register, Registered,
};
use super::{ServerEndpoint, ServerProblem, ServerService, ServerState, ServerStatus};
use crate::device::{self, RemoteId};
use crate::error::AppResult;
use crate::session::{SessionManager, host};
use crate::state::AppState;
use crate::utils::sync;
use crate::utils::time::now_ms;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Each handshake step must finish within this time (the server allows 10 s).
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Refresh the access token before connecting if it expires sooner than this.
const TOKEN_MARGIN: Duration = Duration::from_secs(60);
/// The server never sends frames over 64 KiB; anything much larger is a fault.
const MAX_MESSAGE: usize = 128 * 1024;
/// This version is below the server's `MIN_CLIENT_VERSION` (server 0.3.0+).
const CLIENT_OUTDATED: &str = "client_outdated";
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// How one connection attempt ended.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Try again after `after` (or the back-off when `None`).
    Retry {
        after: Option<Duration>,
        problem: Option<ServerProblem>,
    },
    /// Wait until the user asks to connect again.
    Stop(ServerProblem),
}

impl Outcome {
    fn network() -> Self {
        Outcome::Retry {
            after: None,
            problem: Some(ServerProblem::Network),
        }
    }

    fn rejected() -> Self {
        Outcome::Retry {
            after: None,
            problem: Some(ServerProblem::Rejected),
        }
    }

    fn now() -> Self {
        Outcome::Retry {
            after: Some(Duration::ZERO),
            problem: None,
        }
    }
}

struct Backoff {
    next: Duration,
}

impl Backoff {
    fn new() -> Self {
        Self { next: BACKOFF_MIN }
    }

    fn reset(&mut self) {
        self.next = BACKOFF_MIN;
    }

    /// Current delay with ±30 % jitter; doubles the next one up to the maximum.
    fn next(&mut self) -> Duration {
        let base = self.next;
        self.next = (self.next * 2).min(BACKOFF_MAX);
        base.mul_f64(rand::random_range(0.7..=1.3))
    }
}

/// Runs for the lifetime of the app.
pub async fn run(app: AppHandle) {
    let service = app.state::<ServerService>();
    let Some(mut outgoing) = service.take_outgoing() else {
        tracing::error!("the server connection task is already running");
        return;
    };
    let mut backoff = Backoff::new();
    let mut account: Option<Arc<Account>> = None;
    // `allow_incoming` as last stored on the current server.
    let mut synced_allow: Option<bool> = None;
    // Immediate retries (token refresh) allowed in a row before backing off.
    let mut quick_retries = 0u32;

    loop {
        let (endpoint, profile) = match current(&app) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("server address is invalid: {e}");
                service.set(status(
                    &service,
                    ServerState::Stopped,
                    None,
                    Some(ServerProblem::InvalidAddress),
                    None,
                ));
                service.restarted().await;
                continue;
            }
        };
        if account.as_deref().map(Account::origin) != Some(endpoint.origin.as_str()) {
            synced_allow = None;
            let state = app.state::<AppState>();
            account = match Api::new(&endpoint.api, &profile.client_version) {
                Ok(api) => Some(Arc::new(Account::new(
                    api,
                    CredentialStore::new(state.paths.server_credentials_file()),
                    endpoint.origin.clone(),
                ))),
                Err(e) => {
                    tracing::error!("cannot create the HTTP client: {e}");
                    None
                }
            };
        }
        service.set_account(account.clone());
        let Some(account_ref) = account.as_deref() else {
            service.set(status(
                &service,
                ServerState::Stopped,
                Some(&endpoint),
                Some(ServerProblem::Network),
                None,
            ));
            service.restarted().await;
            continue;
        };

        service.set(status(
            &service,
            ServerState::Connecting,
            Some(&endpoint),
            None,
            None,
        ));
        let mut online = false;
        let link = Link {
            account: account_ref,
            endpoint: &endpoint,
            profile: &profile,
        };
        let outcome = tokio::select! {
            outcome = connect_once(&app, &service, &link, &mut outgoing, &mut synced_allow, &mut online) => outcome,
            _ = service.restarted() => {
                tracing::info!("reconnecting to the server on request");
                service.hub().fail_pending();
                backoff.reset();
                quick_retries = 0;
                continue;
            }
        };
        service.hub().fail_pending();
        if online {
            backoff.reset();
            quick_retries = 0;
        }
        tracing::info!(?outcome, "server connection ended");

        match outcome {
            Outcome::Stop(problem) => {
                service.set(status(
                    &service,
                    ServerState::Stopped,
                    Some(&endpoint),
                    Some(problem),
                    None,
                ));
                service.restarted().await;
                backoff.reset();
                quick_retries = 0;
            }
            Outcome::Retry { after, problem } => {
                let delay = match after {
                    Some(d) if quick_retries < 2 => {
                        quick_retries += 1;
                        d
                    }
                    Some(d) => d.max(backoff.next()),
                    None => backoff.next(),
                };
                let retry_at = now_ms() + delay.as_millis() as i64;
                service.set(status(
                    &service,
                    ServerState::Retrying,
                    Some(&endpoint),
                    problem,
                    Some(retry_at),
                ));
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = service.restarted() => {
                        backoff.reset();
                        quick_retries = 0;
                    }
                }
            }
        }
    }
}

fn status(
    service: &ServerService,
    state: ServerState,
    endpoint: Option<&ServerEndpoint>,
    problem: Option<ServerProblem>,
    retry_at_ms: Option<i64>,
) -> ServerStatus {
    ServerStatus {
        state,
        address: endpoint
            .map(|e| e.display.clone())
            .unwrap_or_else(|| service.status().address),
        problem,
        retry_at_ms,
    }
}

/// Server address and the device description from the current settings.
pub(crate) fn current(app: &AppHandle) -> AppResult<(ServerEndpoint, DeviceProfile)> {
    let state = app.state::<AppState>();
    let settings = sync::read(&state.settings)?.clone();
    let endpoint = ServerEndpoint::parse(&settings.server_url)?;
    let profile = DeviceProfile::new(
        &settings.effective_computer_name(&state.system.host_name),
        &state.system.os_version,
        &app.package_info().version.to_string(),
    );
    Ok((endpoint, profile))
}

/// What one connection attempt works with.
struct Link<'a> {
    account: &'a Account,
    endpoint: &'a ServerEndpoint,
    profile: &'a DeviceProfile,
}

/// One connection: sign in, register, then heartbeats and session messages until
/// something ends it.
async fn connect_once(
    app: &AppHandle,
    service: &ServerService,
    link: &Link<'_>,
    outgoing: &mut mpsc::UnboundedReceiver<String>,
    synced_allow: &mut Option<bool>,
    online: &mut bool,
) -> Outcome {
    let Link {
        account,
        endpoint,
        profile,
    } = *link;
    let login = match account.login(profile, TOKEN_MARGIN).await {
        Ok(login) => login,
        Err(e) => {
            tracing::warn!("cannot sign in to the server: {e}");
            return account_outcome(e);
        }
    };
    adopt_remote_id(app, login.remote_id);
    sync_allow_incoming(app, link, synced_allow).await;

    let mut ws = match open(&endpoint.ws).await {
        Ok(ws) => ws,
        Err(outcome) => return outcome,
    };

    // auth.required → auth.authenticate → auth.success
    let first = match expect(&mut ws).await {
        Ok(m) => m,
        Err(o) => return o,
    };
    if first.kind != "auth.required" {
        return unexpected(app, account, first).await;
    }
    let required: AuthRequired = first.payload().unwrap_or(AuthRequired {
        supported_versions: Vec::new(),
    });
    if !required.supported_versions.is_empty()
        && !required
            .supported_versions
            .contains(&protocol::PROTOCOL_VERSION)
    {
        tracing::error!(versions = ?required.supported_versions, "the server does not support protocol v1");
        return Outcome::Stop(ServerProblem::Rejected);
    }
    let auth = Authenticate {
        access_token: &login.access_token,
    };
    if let Err(o) = send(&mut ws, "auth.authenticate", None, auth).await {
        return o;
    }
    let reply = match expect(&mut ws).await {
        Ok(m) => m,
        Err(o) => return o,
    };
    match reply.kind.as_str() {
        "auth.success" => {}
        "auth.failed" => {
            let failed: AuthFailed = reply.payload().unwrap_or(AuthFailed {
                code: "unknown".into(),
                retry_after_ms: None,
            });
            return auth_failed(account, failed).await;
        }
        _ => return unexpected(app, account, reply).await,
    }

    // device.register → device.registered
    let register = Register {
        device_name: &profile.name,
        os_version: &profile.os_version,
        client_version: &profile.client_version,
    };
    if let Err(o) = send(&mut ws, "device.register", None, register).await {
        return o;
    }
    let reply = match expect(&mut ws).await {
        Ok(m) => m,
        Err(o) => return o,
    };
    let registered: Registered = match reply.kind.as_str() {
        "device.registered" => match reply.payload() {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("malformed device.registered: {e}");
                return Outcome::rejected();
            }
        },
        _ => return unexpected(app, account, reply).await,
    };
    if let Ok(id) = RemoteId::parse(&registered.remote_id) {
        adopt_remote_id(app, id);
    }
    if !registered.active_sessions.is_empty() {
        tracing::info!(
            count = registered.active_sessions.len(),
            "sessions survived the reconnect"
        );
    }
    let alive: Vec<String> = registered
        .active_sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    service.hub().reconcile(&alive);

    *online = true;
    service.set(status(
        service,
        ServerState::Online,
        Some(endpoint),
        None,
        None,
    ));
    tracing::info!(
        server = %endpoint.display,
        heartbeat_ms = registered.heartbeat_interval_ms,
        "online on the server"
    );

    let interval = Duration::from_millis(registered.heartbeat_interval_ms.clamp(1_000, 60_000));
    let silence = Duration::from_millis(registered.heartbeat_timeout_ms.clamp(5_000, 300_000));
    let mut heartbeat = tokio::time::interval_at(Instant::now() + interval, interval);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_seen = Instant::now();

    loop {
        tokio::select! {
            frame = ws.next() => {
                last_seen = Instant::now();
                match frame {
                    // Pings are answered by tungstenite while the stream is being read.
                    Some(Ok(Message::Text(text))) => match Incoming::decode(&text) {
                        Ok(message) => {
                            if let Some(outcome) = handle(app, account, &message).await {
                                let _ = ws.close(None).await;
                                return outcome;
                            }
                        }
                        Err(e) => tracing::warn!("malformed message from the server: {e}"),
                    },
                    Some(Ok(Message::Close(frame))) => {
                        tracing::info!(?frame, "the server closed the connection");
                        return Outcome::network();
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return ws_outcome(e),
                    None => return Outcome::network(),
                }
            }
            _ = heartbeat.tick() => {
                if let Err(o) = send(&mut ws, "device.heartbeat", None, Empty {}).await {
                    return o;
                }
            }
            Some(json) = outgoing.recv() => {
                if let Err(e) = ws.send(Message::text(json)).await {
                    return ws_outcome(e);
                }
            }
            _ = service.settings_changed() => sync_allow_incoming(app, link, synced_allow).await,
            _ = tokio::time::sleep_until(last_seen + silence) => {
                tracing::warn!("no message from the server for {}s; reconnecting", silence.as_secs());
                return Outcome::network();
            }
        }
    }
}

/// Stores the "allow incoming connections" setting on the server when it differs from
/// what was stored last. A failure is logged and retried on the next connection.
async fn sync_allow_incoming(app: &AppHandle, link: &Link<'_>, synced: &mut Option<bool>) {
    let wanted = crate::app::can_host()
        && sync::read(&app.state::<AppState>().settings)
            .map(|s| s.allow_incoming)
            .unwrap_or(true);
    if *synced == Some(wanted) {
        return;
    }
    match link.account.set_allow_incoming(link.profile, wanted).await {
        Ok(()) => {
            tracing::info!(allow_incoming = wanted, "incoming-connection setting stored on the server");
            *synced = Some(wanted);
        }
        Err(e) => tracing::warn!("cannot store the incoming-connection setting on the server: {e}"),
    }
}

/// Handles a message after registration. `Some` ends the connection.
async fn handle(app: &AppHandle, account: &Account, message: &Incoming) -> Option<Outcome> {
    let kind = message.kind.as_str();
    if kind.starts_with("session.") || kind == "permission.denied" {
        let service = app.state::<ServerService>();
        if let Some(request) = service.hub().dispatch(message) {
            tauri::async_runtime::spawn(host::handle_server_incoming(app.clone(), request));
        }
        return None;
    }
    match kind {
        "device.status" => None,
        "device.disconnect" => {
            let d: Disconnect = message.payload().unwrap_or(Disconnect {
                reason: "unknown".into(),
                reconnect: true,
                retry_after_ms: None,
            });
            Some(disconnect_outcome(account, d).await)
        }
        "error" => {
            let e: Result<ErrorPayload, _> = message.payload();
            match e {
                // Sent instead of `device.registered`; the connection closes right after it.
                Ok(e) if e.code == CLIENT_OUTDATED => {
                    tracing::warn!(message = ?e.message, "this version is too old for the server");
                    return Some(Outcome::Stop(ServerProblem::ClientOutdated));
                }
                Ok(e) => {
                    tracing::warn!(code = %e.code, message = ?e.message, "the server rejected a message")
                }
                Err(_) => tracing::warn!("the server rejected a message"),
            }
            None
        }
        other => {
            tracing::debug!(kind = other, "server message not handled yet");
            None
        }
    }
}

async fn disconnect_outcome(account: &Account, d: Disconnect) -> Outcome {
    tracing::info!(reason = %d.reason, reconnect = d.reconnect, "the server is disconnecting this device");
    match d.reason.as_str() {
        "superseded" => Outcome::Stop(ServerProblem::Superseded),
        "blocked" => Outcome::Stop(ServerProblem::Blocked),
        CLIENT_OUTDATED => Outcome::Stop(ServerProblem::ClientOutdated),
        "deleted" => {
            account.forget().await;
            Outcome::Stop(ServerProblem::Deleted)
        }
        "credentials_revoked" => {
            account.invalidate_access().await;
            Outcome::now()
        }
        _ => Outcome::Retry {
            after: d.retry_after_ms.map(Duration::from_millis),
            problem: None,
        },
    }
}

async fn auth_failed(account: &Account, failed: AuthFailed) -> Outcome {
    tracing::warn!(code = %failed.code, "server sign-in failed");
    match failed.code.as_str() {
        "token_expired" | "invalid_token" | "token_revoked" => {
            account.invalidate_access().await;
            Outcome::now()
        }
        "device_blocked" => Outcome::Stop(ServerProblem::Blocked),
        "rate_limited" => Outcome::Retry {
            after: failed.retry_after_ms.map(Duration::from_millis),
            problem: Some(ServerProblem::RateLimited),
        },
        _ => Outcome::rejected(),
    }
}

/// A message that should not arrive at this point of the handshake.
async fn unexpected(app: &AppHandle, account: &Account, message: Incoming) -> Outcome {
    if let Some(outcome) = handle(app, account, &message).await {
        return outcome;
    }
    tracing::error!(kind = %message.kind, "unexpected message during the server handshake");
    Outcome::rejected()
}

fn account_outcome(err: AccountError) -> Outcome {
    match err {
        AccountError::Network { certificate, .. } => Outcome::Retry {
            after: None,
            problem: Some(if certificate {
                ServerProblem::Certificate
            } else {
                ServerProblem::Network
            }),
        },
        AccountError::RateLimited(d) => Outcome::Retry {
            after: Some(d),
            problem: Some(ServerProblem::RateLimited),
        },
        AccountError::Blocked => Outcome::Stop(ServerProblem::Blocked),
        AccountError::EnrollmentKey => Outcome::Stop(ServerProblem::EnrollmentKey),
        AccountError::ClientOutdated => Outcome::Stop(ServerProblem::ClientOutdated),
        AccountError::Rejected(_) => Outcome::rejected(),
        AccountError::Storage(_) => Outcome::Stop(ServerProblem::Storage),
    }
}

fn ws_outcome(err: tungstenite::Error) -> Outcome {
    let text = err.to_string();
    tracing::warn!("server connection error: {text}");
    match err {
        tungstenite::Error::Tls(_) if text.to_ascii_lowercase().contains("certificate") => {
            Outcome::Retry {
                after: None,
                problem: Some(ServerProblem::Certificate),
            }
        }
        tungstenite::Error::Http(response) if response.status().as_u16() == 429 => Outcome::Retry {
            after: None,
            problem: Some(ServerProblem::RateLimited),
        },
        _ => Outcome::network(),
    }
}

/// TLS settings: Mozilla's root certificates, certificate checks always on.
pub(crate) fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            // ring, like the HTTP client: aws-lc-rs would need CMake and NASM to build.
            // rustls deprecates ring only for lacking post-quantum key exchange.
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("ring supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

async fn open(url: &str) -> Result<Socket, Outcome> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let connect = tokio_tungstenite::connect_async_tls_with_config(
        url,
        Some(config),
        // TCP_NODELAY: small signaling messages must not wait for Nagle's algorithm.
        true,
        Some(Connector::Rustls(tls_config())),
    );
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(e)) => Err(ws_outcome(e)),
        Err(_) => {
            tracing::warn!("connecting to the server timed out");
            Err(Outcome::network())
        }
    }
}

/// Next server message within the handshake step time.
async fn expect(ws: &mut Socket) -> Result<Incoming, Outcome> {
    let deadline = Instant::now() + STEP_TIMEOUT;
    loop {
        let frame = match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(frame) => frame,
            Err(_) => {
                tracing::warn!("the server did not answer in time");
                return Err(Outcome::network());
            }
        };
        match frame {
            Some(Ok(Message::Text(text))) => match Incoming::decode(&text) {
                Ok(message) => return Ok(message),
                Err(e) => tracing::warn!("malformed message from the server: {e}"),
            },
            Some(Ok(Message::Close(frame))) => {
                tracing::info!(?frame, "the server closed the connection");
                return Err(Outcome::network());
            }
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(ws_outcome(e)),
            None => return Err(Outcome::network()),
        }
    }
}

async fn send<P: Serialize>(
    ws: &mut Socket,
    kind: &str,
    session_id: Option<&str>,
    payload: P,
) -> Result<(), Outcome> {
    let (_, json) = protocol::encode(kind, session_id, payload).map_err(|e| {
        tracing::error!("cannot encode {kind}: {e}");
        Outcome::rejected()
    })?;
    ws.send(Message::text(json)).await.map_err(ws_outcome)
}

/// Makes the server-assigned Remote ID this device's ID everywhere.
fn adopt_remote_id(app: &AppHandle, id: RemoteId) {
    let state = app.state::<AppState>();
    let changed = match state.identity.write() {
        Ok(mut identity) => match identity.adopt_server_id(&state.paths.device_file(), id) {
            Ok(changed) => changed,
            Err(e) => {
                tracing::warn!("cannot save the Remote ID: {e}");
                true
            }
        },
        Err(_) => false,
    };
    if changed {
        if let Some(sessions) = app.try_state::<SessionManager>() {
            sessions.refresh_advertisement();
        }
        crate::app::tray::refresh_tooltip(app);
        if let Err(e) = app.emit(device::CHANGED_EVENT, ()) {
            tracing::warn!("cannot emit device change: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_with_jitter_and_caps() {
        let mut b = Backoff::new();
        let first = b.next();
        assert!(first >= Duration::from_millis(700) && first <= Duration::from_millis(1300));
        for _ in 0..10 {
            b.next();
        }
        let capped = b.next();
        assert!(capped >= Duration::from_secs(21) && capped <= Duration::from_secs(39));
        b.reset();
        assert!(b.next() <= Duration::from_millis(1300));
    }

    #[test]
    fn account_errors_decide_retry_or_stop() {
        assert_eq!(
            account_outcome(AccountError::Blocked),
            Outcome::Stop(ServerProblem::Blocked)
        );
        assert_eq!(
            account_outcome(AccountError::EnrollmentKey),
            Outcome::Stop(ServerProblem::EnrollmentKey)
        );
        // HTTP 403 from registration: retrying cannot help until the program is updated.
        assert_eq!(
            account_outcome(
                crate::server::api::ApiError::Http {
                    status: 403,
                    code: CLIENT_OUTDATED.into(),
                    retry_after: None
                }
                .into()
            ),
            Outcome::Stop(ServerProblem::ClientOutdated)
        );
        assert_eq!(
            account_outcome(AccountError::Network {
                message: "x".into(),
                certificate: true
            }),
            Outcome::Retry {
                after: None,
                problem: Some(ServerProblem::Certificate)
            }
        );
        assert_eq!(
            account_outcome(AccountError::RateLimited(Duration::from_secs(5))),
            Outcome::Retry {
                after: Some(Duration::from_secs(5)),
                problem: Some(ServerProblem::RateLimited)
            }
        );
    }
}
