//! Protections around sessions: the verification code people compare, and limits on
//! incoming requests.

pub mod rate_limit;
pub mod verification;

pub use verification::verification_code;
