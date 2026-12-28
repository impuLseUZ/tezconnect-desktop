//! One running Tez Connect per Windows user and data profile.
//!
//! Two copies on the same data fight over it: both log in to the server with the same
//! device credentials, the server revokes one login, and that copy registers the
//! computer again under a new Remote ID. So a second launch only asks the running copy
//! to show its window, then exits.
//!
//! On Windows: one named event; the first copy creates it and waits on it, a later
//! launch finds it already exists, signals it and quits. On Linux: a socket used the same
//! way. On a Mac: a locked file.
//! Profiles (`NEXDESK_PROFILE`) have their own, so two profiles still run side by side
//! for testing.

/// Outcome of [`claim`].
pub enum Claim {
    /// This is the only copy. Keep the instance for the life of the process.
    First(Instance),
    /// Another copy runs and has been asked to show itself.
    AlreadyRunning,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn event_name(profile: Option<&str>) -> String {
    // "Local\" keeps it per Windows session: each signed-in user has their own copy.
    format!("Local\\uz.tezconnect.nexdesk.instance.{}", profile.unwrap_or("default"))
}

#[cfg(windows)]
pub use imp::{Instance, claim};

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
    use windows::core::HSTRING;

    use super::{Claim, event_name};

    /// The named event of the running copy. Never closed: it lives as long as the process.
    pub struct Instance(HANDLE);

    // A kernel handle may be used from any thread.
    unsafe impl Send for Instance {}

    /// Claims this profile for this process, or signals the copy that already has it.
    pub fn claim(profile: Option<&str>) -> windows::core::Result<Claim> {
        let name = HSTRING::from(event_name(profile));
        // Auto-reset: each signal wakes the watcher once.
        let handle = unsafe { CreateEventW(None, false, false, &name)? };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // Our handle to the other copy's event is closed when this process exits.
            unsafe { SetEvent(handle)? };
            return Ok(Claim::AlreadyRunning);
        }
        Ok(Claim::First(Instance(handle)))
    }

    impl Instance {
        /// Calls `on_launch` whenever Tez Connect is started again while this copy runs.
        pub fn watch(self, on_launch: impl Fn() + Send + 'static) {
            let spawned = std::thread::Builder::new()
                .name("single-instance".into())
                .spawn(move || {
                    // Move the whole `Instance` (it is `Send`), not just its raw handle.
                    let instance = self;
                    while unsafe { WaitForSingleObject(instance.0, INFINITE) } == WAIT_OBJECT_0 {
                        on_launch();
                    }
                });
            if let Err(e) = spawned {
                // The claim still holds (the handle stays open); only the window will not
                // come forward on a second launch.
                tracing::warn!("cannot watch for further launches: {e}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use socket::{Instance, claim};

/// Linux: a socket in the abstract namespace. The name is free again as soon as the
/// process is gone, however it ended.
#[cfg(target_os = "linux")]
mod socket {
    use std::io::ErrorKind;
    use std::os::linux::fs::MetadataExt;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};

    use super::Claim;

    /// Listens for further launches.
    pub struct Instance(UnixListener);

    /// Claims this profile for this process, or signals the copy that already has it.
    pub fn claim(profile: Option<&str>) -> std::io::Result<Claim> {
        // Other people on this computer have copies of their own.
        let user = std::fs::metadata("/proc/self")?.st_uid();
        let name = format!("uz.tezconnect.nexdesk.{user}.{}", profile.unwrap_or("default"));
        let address = SocketAddr::from_abstract_name(name)?;
        match UnixListener::bind_addr(&address) {
            Ok(listener) => Ok(Claim::First(Instance(listener))),
            Err(e) if e.kind() == ErrorKind::AddrInUse => {
                // Connecting is the whole message.
                UnixStream::connect_addr(&address)?;
                Ok(Claim::AlreadyRunning)
            }
            Err(e) => Err(e),
        }
    }

    impl Instance {
        /// Calls `on_launch` whenever Tez Connect is started again while this copy runs.
        pub fn watch(self, on_launch: impl Fn() + Send + 'static) {
            let spawned = std::thread::Builder::new().name("single-instance".into()).spawn(move || {
                for launch in self.0.incoming() {
                    match launch {
                        Ok(_) => on_launch(),
                        Err(e) => {
                            tracing::debug!("a further launch got lost: {e}");
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                    }
                }
            });
            if let Err(e) = spawned {
                tracing::warn!("cannot watch for further launches: {e}");
            }
        }
    }
}

/// macOS: an exclusive lock on a file in the user's temporary folder, held for the life
/// of the process. The running copy needs no signal: the system brings it forward when
/// the app is opened again from Finder or the Dock.
#[cfg(not(any(windows, target_os = "linux")))]
pub struct Instance {
    _lock: std::fs::File,
}

#[cfg(not(any(windows, target_os = "linux")))]
impl Instance {
    pub fn watch(self, _on_launch: impl Fn() + Send + 'static) {
        // Kept until the process exits; the lock goes with it.
        std::mem::forget(self);
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn claim(profile: Option<&str>) -> std::io::Result<Claim> {
    use std::fs::{File, TryLockError};

    // $TMPDIR is per user on macOS.
    let name = format!("uz.tezconnect.nexdesk.instance.{}.lock", profile.unwrap_or("default"));
    let path = std::env::temp_dir().join(name);
    let file = File::options().create(true).truncate(false).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Claim::First(Instance { _lock: file })),
        Err(TryLockError::WouldBlock) => Ok(Claim::AlreadyRunning),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_second_claim_signals_the_first() {
        let profile = format!("test-{}", std::process::id());
        let Claim::First(instance) = claim(Some(&profile)).unwrap() else {
            panic!("the first claim must win");
        };
        let (tx, rx) = mpsc::channel();
        instance.watch(move || {
            let _ = tx.send(());
        });
        assert!(matches!(claim(Some(&profile)).unwrap(), Claim::AlreadyRunning));
        rx.recv_timeout(Duration::from_secs(2)).expect("the first copy was not told");
        // Another profile is independent.
        assert!(matches!(claim(Some(&format!("{profile}-b"))).unwrap(), Claim::First(_)));
    }

    #[cfg(windows)]
    #[test]
    fn names_are_per_profile() {
        assert_eq!(event_name(None), "Local\\uz.tezconnect.nexdesk.instance.default");
        assert_eq!(event_name(Some("peer-b")), "Local\\uz.tezconnect.nexdesk.instance.peer-b");
    }
}
