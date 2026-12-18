//! Turns bandwidth estimates into encoder bitrate changes.
//!
//! The estimator (GCC over TWCC feedback) reports the bitrate the network can carry.
//! The encoder gets a share of it, never more than the quality ceiling. Decreases apply
//! at once (congestion must be relieved quickly); increases are spaced out so the
//! encoder is not reconfigured on every small fluctuation.

use std::time::{Duration, Instant};

use crate::encoder::MIN_BITRATE_BPS;

/// Share of the estimate given to video; the rest covers RTP/RTCP overhead and
/// retransmissions.
const HEADROOM: f64 = 0.85;
const MIN_INCREASE_INTERVAL: Duration = Duration::from_secs(1);
/// Relative changes smaller than these are ignored.
const DECREASE_THRESHOLD: f64 = 0.95;
const INCREASE_THRESHOLD: f64 = 1.10;

#[derive(Debug)]
pub struct BitrateController {
    ceiling: u32,
    current: u32,
    last_increase: Option<Instant>,
}

impl BitrateController {
    pub fn new(initial: u32, ceiling: u32) -> Self {
        let ceiling = ceiling.max(MIN_BITRATE_BPS);
        Self {
            ceiling,
            current: initial.clamp(MIN_BITRATE_BPS, ceiling),
            last_increase: None,
        }
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    pub fn ceiling(&self) -> u32 {
        self.ceiling
    }

    /// Changes the quality ceiling (new resolution or frame rate). Returns the new
    /// encoder bitrate if it had to be lowered.
    pub fn set_ceiling(&mut self, ceiling: u32) -> Option<u32> {
        self.ceiling = ceiling.max(MIN_BITRATE_BPS);
        if self.current > self.ceiling {
            self.current = self.ceiling;
            return Some(self.current);
        }
        None
    }

    /// Feeds a new estimate. Returns the bitrate to apply to the encoder, if it changed.
    pub fn on_estimate(&mut self, estimate_bps: u64, now: Instant) -> Option<u32> {
        let wanted = (estimate_bps as f64 * HEADROOM)
            .clamp(f64::from(MIN_BITRATE_BPS), f64::from(self.ceiling)) as u32;
        let current = f64::from(self.current);
        let wanted_f = f64::from(wanted);

        if wanted_f < current * DECREASE_THRESHOLD {
            self.current = wanted;
            return Some(wanted);
        }
        let spaced = self
            .last_increase
            .is_none_or(|t| now.duration_since(t) >= MIN_INCREASE_INTERVAL);
        let reaches_ceiling = wanted == self.ceiling && self.current < self.ceiling;
        if (wanted_f > current * INCREASE_THRESHOLD || reaches_ceiling) && spaced {
            self.current = wanted;
            self.last_increase = Some(now);
            return Some(wanted);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decreases_immediately_and_respects_floor() {
        let now = Instant::now();
        let mut c = BitrateController::new(4_000_000, 8_000_000);
        assert_eq!(c.on_estimate(2_000_000, now), Some(1_700_000));
        assert_eq!(c.on_estimate(1_990_000, now), None, "tiny change ignored");
        assert_eq!(c.on_estimate(10_000, now), Some(MIN_BITRATE_BPS));
    }

    #[test]
    fn increases_are_spaced_and_capped() {
        let t0 = Instant::now();
        let mut c = BitrateController::new(2_000_000, 5_000_000);
        assert_eq!(c.on_estimate(4_000_000, t0), Some(3_400_000));
        assert_eq!(
            c.on_estimate(5_000_000, t0 + Duration::from_millis(300)),
            None,
            "too soon after the last increase"
        );
        assert_eq!(
            c.on_estimate(50_000_000, t0 + Duration::from_secs(2)),
            Some(5_000_000)
        );
        assert_eq!(c.on_estimate(60_000_000, t0 + Duration::from_secs(4)), None);
    }

    #[test]
    fn lowering_the_ceiling_lowers_the_bitrate() {
        let mut c = BitrateController::new(6_000_000, 8_000_000);
        assert_eq!(c.set_ceiling(3_000_000), Some(3_000_000));
        assert_eq!(c.set_ceiling(9_000_000), None);
        assert_eq!(c.current(), 3_000_000);
    }
}
