//! Host: one log line per minute of sharing, for long-running checks (the one-hour soak
//! test): is the frame rate steady, does memory grow, does the network hold up.

use crate::media::PipelineStats;
use crate::webrtc::NetStats;

/// Per-second samples in one summary.
pub const SAMPLES_PER_SUMMARY: u32 = 60;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct MinuteSummary {
    pub samples: u32,
    pub fps_avg: f32,
    pub fps_min: f32,
    pub bitrate_kbps_avg: u32,
    pub latency_ms_max: f32,
    pub cpu_avg: f32,
    pub cpu_max: f32,
    pub memory_mb: u32,
    pub rtt_ms_avg: Option<f32>,
    pub loss_percent_max: Option<f32>,
}

#[derive(Default)]
pub struct SummaryWindow {
    samples: u32,
    fps_sum: f32,
    fps_min: Option<f32>,
    bitrate_sum: u64,
    latency_max: f32,
    cpu_sum: f32,
    cpu_max: f32,
    memory: u32,
    rtt_sum: f32,
    rtt_samples: u32,
    loss_max: Option<f32>,
}

impl SummaryWindow {
    /// Adds one second; returns the summary when a minute is complete.
    pub fn add(&mut self, stats: &PipelineStats, net: &NetStats) -> Option<MinuteSummary> {
        self.samples += 1;
        self.fps_sum += stats.encode_fps;
        self.fps_min = Some(self.fps_min.map_or(stats.encode_fps, |m| m.min(stats.encode_fps)));
        self.bitrate_sum += u64::from(stats.bitrate_kbps);
        self.latency_max = self.latency_max.max(stats.latency_max_ms);
        self.cpu_sum += stats.cpu_percent;
        self.cpu_max = self.cpu_max.max(stats.cpu_percent);
        self.memory = stats.memory_mb;
        if let Some(rtt) = net.rtt_ms {
            self.rtt_sum += rtt;
            self.rtt_samples += 1;
        }
        if let Some(loss) = net.loss_percent {
            self.loss_max = Some(self.loss_max.map_or(loss, |m| m.max(loss)));
        }
        (self.samples >= SAMPLES_PER_SUMMARY).then(|| self.take())
    }

    fn take(&mut self) -> MinuteSummary {
        let n = self.samples.max(1);
        let summary = MinuteSummary {
            samples: self.samples,
            fps_avg: self.fps_sum / n as f32,
            fps_min: self.fps_min.unwrap_or(0.0),
            bitrate_kbps_avg: (self.bitrate_sum / u64::from(n)) as u32,
            latency_ms_max: self.latency_max,
            cpu_avg: self.cpu_sum / n as f32,
            cpu_max: self.cpu_max,
            memory_mb: self.memory,
            rtt_ms_avg: (self.rtt_samples > 0).then_some(self.rtt_sum / self.rtt_samples as f32),
            loss_percent_max: self.loss_max,
        };
        *self = Self::default();
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_of_samples_gives_one_summary() {
        let mut w = SummaryWindow::default();
        let net = NetStats { rtt_ms: Some(20.0), loss_percent: Some(0.5), ..NetStats::default() };
        let mut out = None;
        for i in 0..SAMPLES_PER_SUMMARY {
            let stats = PipelineStats {
                encode_fps: if i == 10 { 12.0 } else { 30.0 },
                bitrate_kbps: 4000,
                latency_max_ms: if i == 5 { 41.0 } else { 9.0 },
                cpu_percent: 10.0,
                memory_mb: 180 + i,
                ..PipelineStats::default()
            };
            let r = w.add(&stats, &net);
            if i + 1 < SAMPLES_PER_SUMMARY {
                assert!(r.is_none());
            }
            out = r;
        }
        let s = out.unwrap();
        assert_eq!(s.samples, 60);
        assert_eq!(s.fps_min, 12.0);
        assert!((s.fps_avg - (59.0 * 30.0 + 12.0) / 60.0).abs() < 0.01);
        assert_eq!(s.bitrate_kbps_avg, 4000);
        assert_eq!(s.latency_ms_max, 41.0);
        assert_eq!(s.memory_mb, 239);
        assert_eq!(s.rtt_ms_avg, Some(20.0));
        assert_eq!(s.loss_percent_max, Some(0.5));
        // The window starts over.
        assert!(w.add(&PipelineStats::default(), &NetStats::default()).is_none());
    }
}
