//! Connection to the Tez Connect server: registration, the encrypted login and the
//! signaling WebSocket that keeps this device online.
//!
//! [`connection::run`] is one long-running task. It publishes a [`ServerStatus`] as
//! `server://status`; the UI shows it next to the LAN state. Sessions through the
//! server are routed by the [`sessions::SessionHub`].

pub mod account;
pub mod api;
pub mod config;
pub mod connection;
pub mod credentials;
#[cfg(windows)]
pub mod dpapi;
pub mod protocol;
pub mod sessions;

use std::sync::{Arc, Mutex, RwLock};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Notify, mpsc};

use account::Account;
use sessions::SessionHub;

pub use config::{DEFAULT_SERVER_URL, ServerEndpoint};

pub const STATUS_EVENT: &str = "server://status";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerState {
    /// Registering, signing in or opening the WebSocket.
    Connecting,
    /// Registered and sending heartbeats: other devices can reach this one by ID.
    Online,
    /// Not connected; trying again at `retry_at_ms`.
    Retrying,
    /// Not connected and not retrying until the user asks (see `problem`).
    Stopped,
}

/// Why the device is not online. Shown to the user in their language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerProblem {
    /// No connection to the server (offline, DNS, firewall, server down).
    Network,
    /// The server's TLS certificate is not valid.
    Certificate,
    /// Too many attempts from this network; waiting as the server asked.
    RateLimited,
    /// The server refused a request (details in the log).
    Rejected,
    /// The administrator blocked this device.
    Blocked,
    /// The server registers only devices with a key, and this build has none.
    EnrollmentKey,
    /// Tez Connect with this login was started on another computer or profile.
    Superseded,
    /// The device was deleted on the server; connecting again registers a new ID.
    Deleted,
    /// The login could not be stored securely on this computer.
    Storage,
    /// The server address in settings is invalid.
    InvalidAddress,
    /// This version is below the server's minimum: update first.
    ClientOutdated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub state: ServerState,
    /// `host:port` of the server.
    pub address: String,
    pub problem: Option<ServerProblem>,
    pub retry_at_ms: Option<i64>,
}

/// Shared handle of the connection task, managed by Tauri.
pub struct ServerService {
    app: AppHandle,
    status: RwLock<ServerStatus>,
    restart: Notify,
    settings_changed: Notify,
    hub: SessionHub,
    /// Taken once by the connection task.
    outgoing: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    /// The account of the current server, shared with sessions (TURN renewal).
    account: RwLock<Option<Arc<Account>>>,
}

impl ServerService {
    pub fn new(app: AppHandle, address: String) -> Self {
        let (hub, outgoing) = SessionHub::new();
        Self {
            app,
            settings_changed: Notify::new(),
            hub,
            outgoing: Mutex::new(Some(outgoing)),
            account: RwLock::new(None),
            status: RwLock::new(ServerStatus {
                state: ServerState::Connecting,
                address,
                problem: None,
                retry_at_ms: None,
            }),
            restart: Notify::new(),
        }
    }

    pub fn status(&self) -> ServerStatus {
        match self.status.read() {
            Ok(s) => s.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Drops the current connection (or wait) and connects again right away, e.g. after
    /// the server address or computer name changed, or when the user presses "Retry".
    pub fn reconnect(&self) {
        self.restart.notify_one();
    }

    pub(crate) async fn restarted(&self) {
        self.restart.notified().await;
    }

    /// Whether other devices can reach this one through the server right now.
    pub fn is_online(&self) -> bool {
        self.status().state == ServerState::Online
    }

    pub fn hub(&self) -> &SessionHub {
        &self.hub
    }

    /// Settings the server keeps for this device changed (`allow_incoming`).
    pub fn sync_settings(&self) {
        self.settings_changed.notify_one();
    }

    pub(crate) async fn settings_changed(&self) {
        self.settings_changed.notified().await;
    }

    pub(crate) fn set_account(&self, account: Option<Arc<Account>>) {
        if let Ok(mut guard) = self.account.write() {
            *guard = account;
        }
    }

    /// Drops this computer's login on the server and connects again, which registers it
    /// as a new device with a new Remote ID. For a copied data folder (two computers with
    /// one ID). False when there is no server login to drop.
    pub async fn register_anew(&self) -> bool {
        let account = self.account.read().ok().and_then(|a| a.clone());
        let Some(account) = account else {
            return false;
        };
        tracing::warn!("the person here asked for a new Remote ID: registering this computer again");
        account.forget().await;
        self.reconnect();
        true
    }

    /// A fresh STUN/TURN list for a session through the server (`session_id` is the
    /// server's id). Used to renew TURN credentials before they expire.
    pub async fn ice_servers(&self, session_id: &str) -> Result<api::IceServerList, String> {
        let account = self
            .account
            .read()
            .ok()
            .and_then(|a| a.clone())
            .ok_or_else(|| "not signed in to the server".to_string())?;
        let (_, profile) = connection::current(&self.app).map_err(|e| e.to_string())?;
        account
            .ice_servers(&profile, session_id)
            .await
            .map_err(|e| e.to_string())
    }

    pub(crate) fn take_outgoing(&self) -> Option<mpsc::UnboundedReceiver<String>> {
        self.outgoing.lock().ok().and_then(|mut o| o.take())
    }

    pub(crate) fn set(&self, status: ServerStatus) {
        let changed = match self.status.write() {
            Ok(mut guard) if *guard != status => {
                *guard = status.clone();
                true
            }
            Ok(_) => false,
            Err(_) => false,
        };
        if changed {
            tracing::info!(state = ?status.state, problem = ?status.problem, "server status");
            if let Err(e) = self.app.emit(STATUS_EVENT, &status) {
                tracing::warn!("cannot emit server status: {e}");
            }
        }
    }
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(connection::run(app));
}
