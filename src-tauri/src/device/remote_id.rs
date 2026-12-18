use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

/// Nine-digit numeric device identifier, e.g. `839 245 761`.
///
/// Generated locally from a CSPRNG (never derived from hardware such as the MAC address).
/// Global uniqueness will be enforced by the future signaling server; locally we avoid
/// collisions with IDs already seen on the LAN.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RemoteId(u32);

impl RemoteId {
    pub const MIN: u32 = 100_000_000;
    pub const MAX: u32 = 999_999_999;

    /// Random ID. `rand::random_range` uses the thread-local ChaCha CSPRNG seeded from the OS.
    pub fn generate() -> Self {
        RemoteId(rand::random_range(Self::MIN..=Self::MAX))
    }

    /// Random ID that does not collide with any of `taken`.
    pub fn generate_excluding(taken: &HashSet<RemoteId>) -> Self {
        loop {
            let id = Self::generate();
            if !taken.contains(&id) {
                return id;
            }
        }
    }

    /// Parses user input. Spaces and dashes are ignored: `839 245 761`, `839-245-761`.
    pub fn parse(input: &str) -> AppResult<Self> {
        let digits: String = input
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '\u{a0}'))
            .collect();
        if digits.len() != 9 || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(AppError::invalid(
                "remoteIdDigits",
                "Remote ID must contain exactly 9 digits",
            ));
        }
        let value: u32 = digits.parse().map_err(|_| {
            AppError::invalid("remoteIdDigits", "Remote ID must contain exactly 9 digits")
        })?;
        Self::from_u32(value)
    }

    pub fn from_u32(value: u32) -> AppResult<Self> {
        if (Self::MIN..=Self::MAX).contains(&value) {
            Ok(RemoteId(value))
        } else {
            Err(AppError::invalid(
                "remoteIdLeadingZero",
                "Remote ID must be 9 digits and not start with 0",
            ))
        }
    }

    pub fn as_u32(self) -> u32 {
        self.0
    }

    /// Grouped form for display: `839 245 761`.
    pub fn formatted(self) -> String {
        let s = self.0.to_string();
        format!("{} {} {}", &s[0..3], &s[3..6], &s[6..9])
    }
}

impl fmt::Display for RemoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Debug for RemoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RemoteId({})", self.formatted())
    }
}

// Serialized as a plain digit string so JavaScript never deals with number precision
// or loses the grouping semantics.
impl Serialize for RemoteId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for RemoteId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        RemoteId::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ids_are_in_range() {
        for _ in 0..10_000 {
            let id = RemoteId::generate();
            assert!((RemoteId::MIN..=RemoteId::MAX).contains(&id.as_u32()));
            assert_eq!(id.to_string().len(), 9);
        }
    }

    #[test]
    fn parse_accepts_grouped_input() {
        let id = RemoteId::parse("839 245 761").unwrap();
        assert_eq!(id.as_u32(), 839_245_761);
        assert_eq!(RemoteId::parse("839-245-761").unwrap(), id);
        assert_eq!(id.formatted(), "839 245 761");
    }

    #[test]
    fn parse_rejects_invalid_input() {
        for bad in [
            "",
            "12345678",
            "1234567890",
            "012345678",
            "12a456789",
            "１２３４５６７８９",
        ] {
            assert!(RemoteId::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn serde_uses_digit_string() {
        let id = RemoteId::parse("839245761").unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"839245761\"");
        let back: RemoteId = serde_json::from_str("\"839245761\"").unwrap();
        assert_eq!(back, id);
        assert!(serde_json::from_str::<RemoteId>("\"000000001\"").is_err());
    }

    #[test]
    fn generate_excluding_avoids_taken() {
        let taken: HashSet<_> = (0..50).map(|_| RemoteId::generate()).collect();
        let id = RemoteId::generate_excluding(&taken);
        assert!(!taken.contains(&id));
    }
}
