//! Finding a NexDesk device on the LAN by its Remote ID (mDNS / DNS-SD).
//!
//! Every running instance advertises `<remote id>._nexdesk._tcp.local.` with its
//! signaling port and TXT records `id`, `name` and `v` (protocol version).

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};

use super::PROTOCOL_VERSION;
use crate::device::RemoteId;
use crate::error::{AppError, AppResult};
use crate::utils::sync;

pub const SERVICE_TYPE: &str = "_nexdesk._tcp.local.";

/// A device found on the LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundDevice {
    pub remote_id: RemoteId,
    pub name: Option<String>,
    pub addrs: Vec<SocketAddr>,
}

pub struct Discovery {
    daemon: ServiceDaemon,
    registered: Mutex<Option<String>>,
    /// One browse at a time: `stop_browse` would end the other one too.
    browsing: Mutex<()>,
}

fn mdns_error(e: mdns_sd::Error) -> AppError {
    AppError::Platform(format!("local network discovery: {e}"))
}

impl Discovery {
    pub fn start() -> AppResult<Self> {
        let daemon = ServiceDaemon::new().map_err(mdns_error)?;
        // LAN signaling is IPv4-only in the MVP.
        if let Err(e) = daemon.disable_interface(IfKind::IPv6) {
            tracing::debug!("cannot disable IPv6 for mDNS: {e}");
        }
        Ok(Self {
            daemon,
            registered: Mutex::new(None),
            browsing: Mutex::new(()),
        })
    }

    /// Advertises this device (replacing an earlier advertisement).
    pub fn advertise(&self, id: RemoteId, name: &str, port: u16) -> AppResult<()> {
        let instance = id.to_string();
        let host = format!("nexdesk-{instance}.local.");
        // TXT values are limited to 255 bytes in total per entry; names are ≤ 64 chars.
        let name: String = name.chars().take(64).collect();
        let version = PROTOCOL_VERSION.to_string();
        let props = [
            ("id", instance.as_str()),
            ("name", name.as_str()),
            ("v", version.as_str()),
        ];
        let info = ServiceInfo::new(SERVICE_TYPE, &instance, &host, "", port, &props[..])
            .map_err(mdns_error)?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();

        let mut registered = sync::lock(&self.registered)?;
        if let Some(previous) = registered.take()
            && let Err(e) = self.daemon.unregister(&previous)
        {
            tracing::debug!("cannot withdraw old mDNS advertisement: {e}");
        }
        self.daemon.register(info).map_err(mdns_error)?;
        tracing::info!(%fullname, port, "advertising on the local network");
        *registered = Some(fullname);
        Ok(())
    }

    /// Looks for `id` on the LAN. Blocking; call from a blocking task.
    /// Returns `Ok(None)` when nothing answered within `timeout`.
    pub fn resolve(&self, id: RemoteId, timeout: Duration) -> AppResult<Option<FoundDevice>> {
        let _browsing = sync::lock(&self.browsing)?;
        let receiver = self.daemon.browse(SERVICE_TYPE).map_err(mdns_error)?;
        let deadline = Instant::now() + timeout;
        let wanted = id.to_string();
        let mut found = None;

        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let event = match receiver.recv_timeout(left) {
                Ok(e) => e,
                Err(_) => break,
            };
            let ServiceEvent::ServiceResolved(service) = event else {
                continue;
            };
            if service.get_property_val_str("id") != Some(wanted.as_str()) {
                continue;
            }
            let addrs: BTreeSet<SocketAddr> = service
                .get_addresses_v4()
                .into_iter()
                .filter(|ip| !ip.is_link_local() && !ip.is_unspecified())
                .map(|ip| SocketAddr::new(IpAddr::V4(ip), service.get_port()))
                .collect();
            if addrs.is_empty() {
                continue;
            }
            found = Some(FoundDevice {
                remote_id: id,
                name: service
                    .get_property_val_str("name")
                    .and_then(super::protocol::sanitize_name),
                addrs: addrs.into_iter().collect(),
            });
            break;
        }

        if let Err(e) = self.daemon.stop_browse(SERVICE_TYPE) {
            tracing::debug!("cannot stop mDNS browse: {e}");
        }
        Ok(found)
    }

    /// Other computers on the LAN that advertise `id` — this computer's own ID. Usually
    /// a copied Tez Connect data folder (a cloned disk). Blocking; listens for `listen`.
    pub fn find_twins(&self, id: RemoteId, own: &[IpAddr], listen: Duration) -> AppResult<Vec<IpAddr>> {
        let _browsing = sync::lock(&self.browsing)?;
        let receiver = self.daemon.browse(SERVICE_TYPE).map_err(mdns_error)?;
        let deadline = Instant::now() + listen;
        let wanted = id.to_string();
        let mut seen: Vec<Vec<IpAddr>> = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Ok(event) = receiver.recv_timeout(left) else { break };
            if let ServiceEvent::ServiceResolved(service) = event
                && service.get_property_val_str("id") == Some(wanted.as_str())
            {
                seen.push(service.get_addresses_v4().into_iter().map(IpAddr::V4).collect());
            }
        }
        if let Err(e) = self.daemon.stop_browse(SERVICE_TYPE) {
            tracing::debug!("cannot stop mDNS browse: {e}");
        }
        Ok(twin_addresses(&seen, own))
    }

    pub fn shutdown(&self) {
        if let Ok(mut registered) = sync::lock(&self.registered)
            && let Some(name) = registered.take()
        {
            let _ = self.daemon.unregister(&name);
        }
        let _ = self.daemon.shutdown();
    }
}

/// Addresses of advertisements with this computer's ID that are not this computer: none
/// of their addresses is one of ours.
fn twin_addresses(advertisements: &[Vec<IpAddr>], own: &[IpAddr]) -> Vec<IpAddr> {
    let mut twins: Vec<IpAddr> = advertisements
        .iter()
        .filter(|addrs| !addrs.is_empty() && !addrs.iter().any(|a| own.contains(a)))
        .flat_map(|addrs| addrs.iter().copied())
        .filter(|a| !a.is_loopback() && !a.is_unspecified())
        .collect();
    twins.sort();
    twins.dedup();
    twins
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_advertisement_is_not_a_twin() {
        let own = [IpAddr::from([192, 168, 30, 30]), IpAddr::from([10, 0, 0, 5])];
        let ours = vec![IpAddr::from([192, 168, 30, 30])];
        let other = vec![IpAddr::from([192, 168, 30, 77])];
        assert_eq!(twin_addresses(std::slice::from_ref(&ours), &own), Vec::<IpAddr>::new());
        assert_eq!(twin_addresses(&[ours, other.clone(), other], &own), vec![IpAddr::from([192, 168, 30, 77])]);
        assert!(twin_addresses(&[Vec::new()], &own).is_empty());
    }

    /// Uses real multicast on this machine's interfaces, so it is opt-in:
    /// `cargo test -- --ignored discovery`.
    #[test]
    #[ignore = "needs a network interface with multicast"]
    fn advertise_and_resolve_on_this_machine() {
        let host = Discovery::start().unwrap();
        let id = RemoteId::generate();
        host.advertise(id, "Discovery test", 47_899).unwrap();

        let viewer = Discovery::start().unwrap();
        let found = viewer
            .resolve(id, Duration::from_secs(5))
            .unwrap()
            .expect("the advertised ID should be found");
        assert_eq!(found.remote_id, id);
        assert_eq!(found.name.as_deref(), Some("Discovery test"));
        assert!(found.addrs.iter().all(|a| a.port() == 47_899));
        assert!(!found.addrs.is_empty());

        // Someone else's ID is not found.
        let missing = viewer
            .resolve(RemoteId::generate(), Duration::from_millis(1500))
            .unwrap();
        assert!(missing.is_none());
        host.shutdown();
        viewer.shutdown();
    }
}
