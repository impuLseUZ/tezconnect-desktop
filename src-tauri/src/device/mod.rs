//! Device identity (persistent Remote ID) and system information.

pub mod identity;
pub mod info;
pub mod remote_id;

pub use identity::{DeviceIdentity, IdSource};

/// Emitted when this device's Remote ID changed (the server assigned one).
pub const CHANGED_EVENT: &str = "device://changed";
pub use remote_id::RemoteId;
