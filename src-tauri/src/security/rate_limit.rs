//! Limits how often connection requests may arrive over the LAN, so nobody can bury
//! this computer in approval prompts. (Through the server, the server limits requests.)
//!
//! A sliding window: at most [`PER_ADDRESS`] requests a minute from one address and
//! [`TOTAL`] from everyone together. A refused request is not counted.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};

pub const WINDOW: Duration = Duration::from_secs(60);
pub const PER_ADDRESS: usize = 5;
pub const TOTAL: usize = 30;

#[derive(Default)]
pub struct RequestLimiter {
    by_address: HashMap<IpAddr, VecDeque<Instant>>,
    all: VecDeque<Instant>,
}

/// Why a request was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Limited {
    Address,
    Total,
}

impl RequestLimiter {
    /// Counts a request from `address` at `now`, or refuses it.
    pub fn admit(&mut self, address: IpAddr, now: Instant) -> Result<(), Limited> {
        let recent = |t: &Instant| now.saturating_duration_since(*t) < WINDOW;
        self.all.retain(recent);
        self.by_address.retain(|_, times| {
            times.retain(recent);
            !times.is_empty()
        });
        if self.all.len() >= TOTAL {
            return Err(Limited::Total);
        }
        let times = self.by_address.entry(address).or_default();
        if times.len() >= PER_ADDRESS {
            return Err(Limited::Address);
        }
        times.push_back(now);
        self.all.push_back(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(last: u8) -> IpAddr {
        IpAddr::from([192, 168, 1, last])
    }

    #[test]
    fn one_address_gets_five_a_minute() {
        let mut limiter = RequestLimiter::default();
        let now = Instant::now();
        for _ in 0..PER_ADDRESS {
            assert_eq!(limiter.admit(ip(7), now), Ok(()));
        }
        assert_eq!(limiter.admit(ip(7), now), Err(Limited::Address));
        // Others are not affected.
        assert_eq!(limiter.admit(ip(8), now), Ok(()));
        // A minute later the address may ask again.
        assert_eq!(limiter.admit(ip(7), now + WINDOW), Ok(()));
    }

    #[test]
    fn everyone_together_gets_thirty_a_minute() {
        let mut limiter = RequestLimiter::default();
        let now = Instant::now();
        for i in 0..TOTAL {
            assert_eq!(limiter.admit(ip(i as u8), now), Ok(()));
        }
        assert_eq!(limiter.admit(ip(200), now), Err(Limited::Total));
        assert_eq!(limiter.admit(ip(200), now + WINDOW), Ok(()));
    }

    #[test]
    fn refused_requests_do_not_extend_the_wait() {
        let mut limiter = RequestLimiter::default();
        let now = Instant::now();
        for _ in 0..PER_ADDRESS {
            limiter.admit(ip(9), now).unwrap();
        }
        for s in 1..30 {
            assert!(limiter.admit(ip(9), now + Duration::from_secs(s)).is_err());
        }
        assert_eq!(limiter.admit(ip(9), now + WINDOW), Ok(()));
    }
}
