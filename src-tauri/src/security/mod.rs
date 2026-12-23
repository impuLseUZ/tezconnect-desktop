//! Protections around sessions: the verification code people compare, and limits on
//! incoming requests.

pub mod access;
pub mod password;
pub mod rate_limit;
pub mod verification;

pub use verification::{channel_id, verification_code};
