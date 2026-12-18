use std::net::IpAddr;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::state::AppState;
use crate::utils::sync;

pub const STATUS_EVENT: &str = "network://status";
const POLL_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStatus {
    /// True when at least one non-loopback IPv4 LAN address is available.
    pub online: bool,
    pub lan_addresses: Vec<String>,
}

impl NetworkStatus {
    pub fn detect() -> Self {
        let mut lan_addresses: Vec<String> = match if_addrs::get_if_addrs() {
            Ok(ifaces) => ifaces
                .into_iter()
                .filter(|i| !i.is_loopback())
                .filter_map(|i| match i.ip() {
                    IpAddr::V4(v4) if !v4.is_link_local() && !v4.is_unspecified() => {
                        Some(v4.to_string())
                    }
                    _ => None,
                })
                .collect(),
            Err(e) => {
                tracing::warn!("cannot enumerate network interfaces: {e}");
                Vec::new()
            }
        };
        lan_addresses.sort();
        lan_addresses.dedup();
        Self {
            online: !lan_addresses.is_empty(),
            lan_addresses,
        }
    }
}

/// Polls interfaces and emits [`STATUS_EVENT`] whenever availability changes.
pub fn spawn_monitor<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(POLL_INTERVAL);
        loop {
            ticker.tick().await;
            let current = tauri::async_runtime::spawn_blocking(NetworkStatus::detect).await;
            let Ok(current) = current else { continue };
            let state = app.state::<AppState>();
            let changed = match sync::write(&state.network) {
                Ok(mut guard) if *guard != current => {
                    *guard = current.clone();
                    true
                }
                Ok(_) => false,
                Err(e) => {
                    tracing::error!("network status update failed: {e}");
                    false
                }
            };
            if changed {
                tracing::info!(online = current.online, addresses = ?current.lan_addresses, "network status changed");
                if let Err(e) = app.emit(STATUS_EVENT, &current) {
                    tracing::warn!("cannot emit network status: {e}");
                }
            }
        }
    });
}
