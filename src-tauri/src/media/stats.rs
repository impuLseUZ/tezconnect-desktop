use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::encoder::EncodedFrame;

/// Once-per-second snapshot of pipeline performance.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStats {
    /// Frames delivered by the capture API after FPS limiting.
    pub capture_fps: f32,
    /// Frames produced by the encoder.
    pub encode_fps: f32,
    pub bitrate_kbps: u32,
    /// Capture-to-encoded latency.
    pub latency_avg_ms: f32,
    pub latency_max_ms: f32,
    pub keyframes: u32,
    /// Whole-process CPU usage normalized to 0–100 % of all logical cores.
    pub cpu_percent: f32,
    pub memory_mb: u32,
    pub width: u32,
    pub height: u32,
    pub bitrate_target_kbps: u32,
}

/// Accumulates counters between two snapshots.
pub struct StatsWindow {
    started: Instant,
    frames: u32,
    bytes: u64,
    latency_sum_us: i64,
    latency_max_us: i64,
    keyframes: u32,
    captured_at_start: u64,
}

impl StatsWindow {
    pub fn new(captured_so_far: u64) -> Self {
        Self {
            started: Instant::now(),
            frames: 0,
            bytes: 0,
            latency_sum_us: 0,
            latency_max_us: 0,
            keyframes: 0,
            captured_at_start: captured_so_far,
        }
    }

    pub fn record(&mut self, frame: &EncodedFrame) {
        self.frames += 1;
        self.bytes += frame.data.len() as u64;
        self.latency_sum_us += frame.latency_us;
        self.latency_max_us = self.latency_max_us.max(frame.latency_us);
        if frame.keyframe {
            self.keyframes += 1;
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Builds the snapshot; process figures are filled in by the caller.
    pub fn snapshot(
        &self,
        captured_so_far: u64,
        size: (u32, u32),
        target_bps: u32,
    ) -> PipelineStats {
        let secs = self.started.elapsed().as_secs_f32().max(0.001);
        let captured = captured_so_far.saturating_sub(self.captured_at_start);
        PipelineStats {
            capture_fps: captured as f32 / secs,
            encode_fps: self.frames as f32 / secs,
            bitrate_kbps: ((self.bytes * 8) as f32 / secs / 1000.0) as u32,
            latency_avg_ms: if self.frames > 0 {
                self.latency_sum_us as f32 / self.frames as f32 / 1000.0
            } else {
                0.0
            },
            latency_max_ms: self.latency_max_us as f32 / 1000.0,
            keyframes: self.keyframes,
            cpu_percent: 0.0,
            memory_mb: 0,
            width: size.0,
            height: size.1,
            bitrate_target_kbps: target_bps / 1000,
        }
    }
}

/// CPU and memory of the NexDesk process (all threads, including WebView-independent work).
pub struct ProcessMonitor {
    system: System,
    pid: Option<Pid>,
    cores: f32,
}

impl Default for ProcessMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessMonitor {
    pub fn new() -> Self {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get() as f32)
            .unwrap_or(1.0);
        let mut monitor = Self {
            system: System::new(),
            pid: sysinfo::get_current_pid().ok(),
            cores,
        };
        monitor.sample(); // prime the CPU counters
        monitor
    }

    /// Returns (cpu %, memory MB) since the previous call.
    pub fn sample(&mut self) -> (f32, u32) {
        let Some(pid) = self.pid else { return (0.0, 0) };
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        match self.system.process(pid) {
            Some(p) => (
                p.cpu_usage() / self.cores,
                (p.memory() / (1024 * 1024)) as u32,
            ),
            None => (0.0, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_computes_rates() {
        let mut w = StatsWindow::new(10);
        for i in 0..3 {
            w.record(&EncodedFrame {
                data: vec![0; 1000],
                keyframe: i == 0,
                pts_us: 0,
                latency_us: 4000 * (i + 1),
            });
        }
        let s = w.snapshot(13, (1920, 1080), 4_000_000);
        assert_eq!(s.keyframes, 1);
        assert!((s.latency_avg_ms - 8.0).abs() < 0.01);
        assert!((s.latency_max_ms - 12.0).abs() < 0.01);
        assert_eq!(
            (s.width, s.height, s.bitrate_target_kbps),
            (1920, 1080, 4000)
        );
        assert!(s.encode_fps > 0.0 && s.capture_fps > 0.0);
    }
}
