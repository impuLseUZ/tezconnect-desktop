//! Starts the LAN signaling listener and the mDNS advertisement, then hands every
//! incoming connection to [`super::host::handle_incoming`].

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use super::{LanService, SessionManager, host, local_name};
use crate::network::status::NetworkStatus;
use crate::security::rate_limit::RequestLimiter;
use crate::signaling::discovery::Discovery;
use crate::signaling::lan_tcp;
use crate::signaling::{RejectReason, SignalMessage};
use crate::state::AppState;
use crate::utils::sync;

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let manager = app.state::<SessionManager>();
        let preferred = sync::read(&state.settings)
            .map(|s| s.lan_port)
            .unwrap_or(crate::signaling::DEFAULT_PORT);

        let (listener, port) = match lan_tcp::bind(preferred).await {
            Ok(v) => v,
            Err(e) => {
                tracing::error!(preferred, "cannot start the LAN listener: {e}");
                manager.set_lan(LanService {
                    port: None,
                    discoverable: false,
                    error: Some(format!("Incoming connections are unavailable: {e}")),
                    duplicate_id_at: Vec::new(),
                });
                return;
            }
        };
        tracing::info!(port, "listening for connection requests");

        let mut lan = LanService {
            port: Some(port),
            discoverable: false,
            error: None,
            duplicate_id_at: Vec::new(),
        };
        match Discovery::start() {
            Ok(discovery) => {
                let discovery = Arc::new(discovery);
                match discovery.advertise(state.remote_id(), &local_name(&state), port) {
                    Ok(()) => lan.discoverable = true,
                    Err(e) => {
                        tracing::warn!("cannot advertise on the LAN: {e}");
                        lan.error = Some(e.to_string());
                    }
                }
                // Kept even if advertising failed: looking up other devices may still work.
                manager.set_discovery(Arc::clone(&discovery));
                tauri::async_runtime::spawn(watch_for_twins(app.clone(), discovery));
            }
            Err(e) => {
                tracing::warn!("LAN discovery is unavailable: {e}");
                lan.error = Some(e.to_string());
            }
        }
        manager.set_lan(lan);

        let mut limiter = RequestLimiter::default();
        loop {
            match listener.accept().await {
                Ok((stream, address)) => {
                    tracing::info!(%address, "incoming connection");
                    let admitted = limiter.admit(address.ip(), std::time::Instant::now());
                    match lan_tcp::channel_from_stream(stream) {
                        Ok(channel) if admitted.is_err() => {
                            tracing::warn!(%address, reason = ?admitted, "too many connection requests: refused");
                            tauri::async_runtime::spawn(channel.close_with(SignalMessage::Reject {
                                reason: RejectReason::Busy,
                            }));
                        }
                        Ok(channel) => {
                            tauri::async_runtime::spawn(host::handle_incoming(
                                app.clone(),
                                channel,
                            ));
                        }
                        Err(e) => tracing::warn!(%address, "cannot use incoming connection: {e}"),
                    }
                }
                Err(e) => {
                    tracing::warn!("accepting a connection failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }
        }
    });
}

/// First look for another computer with this ID shortly after start, then this often.
const TWIN_CHECK_FIRST: Duration = Duration::from_secs(20);
const TWIN_CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
const TWIN_LISTEN: Duration = Duration::from_secs(3);

/// Warns (in the UI and the log) when another computer on the LAN uses this computer's
/// ID — a copied data folder. Connections by ID would then reach either of them.
async fn watch_for_twins(app: AppHandle, discovery: Arc<Discovery>) {
    tokio::time::sleep(TWIN_CHECK_FIRST).await;
    loop {
        let id = app.state::<AppState>().remote_id();
        let own: Vec<IpAddr> = NetworkStatus::detect()
            .lan_addresses
            .iter()
            .filter_map(|a| a.parse().ok())
            .collect();
        let finder = Arc::clone(&discovery);
        let found = tokio::task::spawn_blocking(move || finder.find_twins(id, &own, TWIN_LISTEN)).await;
        match found {
            Ok(Ok(twins)) => {
                let twins: Vec<String> = twins.iter().map(ToString::to_string).collect();
                let manager = app.state::<SessionManager>();
                let mut lan = manager.lan();
                if lan.duplicate_id_at != twins {
                    if twins.is_empty() {
                        tracing::info!("no other computer on the LAN uses this ID any more");
                    } else {
                        tracing::warn!(id = %id.formatted(), at = ?twins, "another computer on the LAN uses this computer's ID");
                    }
                    lan.duplicate_id_at = twins;
                    manager.set_lan(lan);
                    let _ = app.emit(crate::device::CHANGED_EVENT, ());
                }
            }
            Ok(Err(e)) => tracing::debug!("cannot look for computers with the same ID: {e}"),
            Err(e) => tracing::debug!("looking for computers with the same ID failed: {e}"),
        }
        tokio::time::sleep(TWIN_CHECK_EVERY).await;
    }
}

/// Withdraws the mDNS advertisement on exit so other devices stop seeing this one.
pub fn shutdown(app: &AppHandle) {
    if let Some(discovery) = app
        .try_state::<SessionManager>()
        .and_then(|m| m.discovery())
    {
        discovery.shutdown();
    }
}
