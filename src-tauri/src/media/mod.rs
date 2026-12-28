//! Media pipeline: capture → colour conversion → H.264 encoding → sink.
//!
//! The pipeline runs on its own OS thread and never blocks the UI or the async runtime.
//! Consumers implement [`MediaSink`]: the stage-2 local preview streams frames to the
//! WebView; stage 3 will feed the same frames into a WebRTC video track.

pub mod stats;

#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
mod linux;

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use serde::Serialize;

use crate::capture::{MonitorInfo, choose_monitor};
use crate::encoder::{EncodedFrame, EncoderInfo};
use crate::error::{AppError, AppResult};
use crate::service::Elevated;
use crate::storage::settings::VideoQuality;

pub use stats::PipelineStats;

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Monitor to capture; `None` = primary.
    pub monitor_id: Option<String>,
    pub fps: u32,
    pub quality: VideoQuality,
    /// Pictures of UAC prompts and the lock screen, where the service runs.
    pub elevated: Elevated,
}

/// Describes the encoded stream. Sent before the first frame and again whenever the
/// stream is re-initialised (resolution change, encoder restart).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfo {
    /// RFC 6381 codec string, e.g. `avc1.42E028`.
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    pub encoder: EncoderInfo,
    pub monitor: MonitorInfo,
    pub gpu: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "message")]
pub enum EndReason {
    /// Stopped on request.
    Stopped,
    /// The captured display was disconnected or switched off.
    MonitorDisconnected,
    /// The consumer went away (e.g. the preview window was closed).
    SinkClosed,
    Error(String),
}

/// Receives pipeline output on the pipeline thread. Returning `false` from
/// `on_stream`/`on_frame` stops the pipeline.
pub trait MediaSink: Send + 'static {
    fn on_stream(&mut self, info: &StreamInfo) -> bool;
    fn on_frame(&mut self, frame: &EncodedFrame) -> bool;
    fn on_stats(&mut self, stats: &PipelineStats);
    fn on_ended(&mut self, reason: &EndReason);
}

/// Shared control flags between the handle and the pipeline thread.
#[derive(Default)]
pub struct PipelineControl {
    pub stop: AtomicBool,
    pub keyframe: AtomicBool,
    /// Requested bitrate in bit/s; 0 = keep current.
    pub bitrate: AtomicU32,
    /// Monitor to switch to (its id); `None` = keep current.
    monitor: Mutex<Option<String>>,
}

impl PipelineControl {
    /// The monitor to switch to, if another one than `current` was asked for.
    fn take_switch(&self, current: &str) -> Option<String> {
        let mut wanted = match self.monitor.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        wanted.take().filter(|id| id != current)
    }
}

/// How sharing one monitor ended.
enum Next {
    End(EndReason),
    /// Go on with the monitor with this id.
    Switch(String),
}

/// Shares one monitor after another until the pipeline ends: the one asked for, then
/// whichever `share` is told to switch to. A monitor that was disconnected is replaced
/// by the primary one, and one that gives no picture by the one shown before it.
/// `share` sets its flag once a picture was delivered.
fn follow_monitor(
    first: Option<String>,
    mut list: impl FnMut() -> AppResult<Vec<MonitorInfo>>,
    mut share: impl FnMut(&MonitorInfo, &mut bool) -> AppResult<Next>,
) -> AppResult<EndReason> {
    let mut wanted = first;
    let mut previous: Option<String> = None;
    let mut gone: Option<String> = None;
    loop {
        let mut monitors = list()?;
        if let Some(id) = gone.take() {
            // Windows may still list it for a moment.
            monitors.retain(|m| m.id != id);
            if monitors.is_empty() {
                return Ok(EndReason::MonitorDisconnected);
            }
        }
        let monitor = choose_monitor(&monitors, wanted.as_deref())
            .cloned()
            .ok_or_else(|| AppError::Platform("No display found to capture".into()))?;
        let mut delivered = false;
        match share(&monitor, &mut delivered) {
            Ok(Next::Switch(id)) => {
                tracing::info!(from = %monitor.id, to = %id, "switching to another monitor");
                previous = Some(monitor.id);
                wanted = Some(id);
            }
            Ok(Next::End(EndReason::MonitorDisconnected)) => {
                tracing::warn!(monitor = %monitor.id, "the shared monitor was disconnected");
                gone = Some(monitor.id);
                wanted = None;
                previous = None;
            }
            Ok(Next::End(reason)) => return Ok(reason),
            Err(e) if !delivered && previous.is_some() => {
                tracing::warn!(monitor = %monitor.id, "cannot share this monitor, going back: {e}");
                wanted = previous.take();
            }
            Err(e) => return Err(e),
        }
    }
}

/// Owns a running pipeline. Dropping it stops the pipeline and waits for the thread.
pub struct PipelineHandle {
    control: Arc<PipelineControl>,
    thread: Option<JoinHandle<()>>,
}

impl PipelineHandle {
    pub fn request_keyframe(&self) {
        self.control.keyframe.store(true, Ordering::Relaxed);
    }

    pub fn set_bitrate(&self, bitrate_bps: u32) {
        self.control.bitrate.store(bitrate_bps, Ordering::Relaxed);
    }

    /// Goes on with another monitor (an id from [`monitors`]), without a new session.
    pub fn set_monitor(&self, id: String) {
        match self.control.monitor.lock() {
            Ok(mut guard) => *guard = Some(id),
            Err(poisoned) => *poisoned.into_inner() = Some(id),
        }
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Stops the pipeline and blocks until its thread exits.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("media pipeline thread panicked");
        }
    }
}

impl Drop for PipelineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts capturing and encoding on a dedicated thread.
pub fn start(config: PipelineConfig, sink: impl MediaSink) -> AppResult<PipelineHandle> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let control = Arc::new(PipelineControl::default());
        let thread_control = Arc::clone(&control);
        #[cfg(windows)]
        let body = move || windows::run(config, sink, thread_control);
        #[cfg(target_os = "macos")]
        let body = move || macos::run(config, sink, thread_control);
        #[cfg(target_os = "linux")]
        let body = move || linux::run(config, sink, thread_control);
        let thread = std::thread::Builder::new()
            .name("nexdesk-media".into())
            .spawn(body)
            .map_err(|e| AppError::Internal(format!("cannot start media thread: {e}")))?;
        Ok(PipelineHandle {
            control,
            thread: Some(thread),
        })
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (config, sink);
        Err(AppError::Platform(
            "Screen capture is not available on this platform".into(),
        ))
    }
}

/// Lists displays that can be captured.
pub fn monitors() -> AppResult<Vec<MonitorInfo>> {
    #[cfg(windows)]
    {
        crate::capture::windows::monitors::enumerate()
    }
    #[cfg(target_os = "macos")]
    {
        crate::capture::macos::monitors()
    }
    #[cfg(target_os = "linux")]
    {
        crate::capture::x11::monitors()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        Err(AppError::Platform(
            "Screen capture is not available on this platform".into(),
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.into(),
            name: id.into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: primary,
            scale: 1.0,
        }
    }

    /// Runs `follow_monitor` with scripted endings; returns the monitors shared in order.
    fn follow(
        monitors: &[MonitorInfo],
        script: Vec<(bool, AppResult<Next>)>,
    ) -> (Vec<String>, AppResult<EndReason>) {
        let mut shown = Vec::new();
        let mut script = script.into_iter();
        let end = follow_monitor(
            None,
            || Ok(monitors.to_vec()),
            |m, delivered| {
                shown.push(m.id.clone());
                let (picture, next) = script.next().expect("shared more often than expected");
                *delivered = picture;
                next
            },
        );
        (shown, end)
    }

    fn broken() -> AppResult<Next> {
        Err(AppError::Platform("no picture".into()))
    }

    #[test]
    fn switches_and_falls_back() {
        let two = [mon("a", true), mon("b", false)];
        let stop = || Ok(Next::End(EndReason::Stopped));
        // Primary first, then the one asked for.
        let (shown, end) = follow(&two, vec![(true, Ok(Next::Switch("b".into()))), (true, stop())]);
        assert_eq!(shown, ["a", "b"]);
        assert_eq!(end.unwrap(), EndReason::Stopped);
        // The new one gives no picture: back to the one before.
        let (shown, end) = follow(
            &two,
            vec![(true, Ok(Next::Switch("b".into()))), (false, broken()), (true, stop())],
        );
        assert_eq!(shown, ["a", "b", "a"]);
        assert!(end.is_ok());
        // It worked and failed later: that ends the pipeline.
        let (shown, end) = follow(&two, vec![(true, Ok(Next::Switch("b".into()))), (true, broken())]);
        assert_eq!(shown, ["a", "b"]);
        assert!(end.is_err());
        // The very first one gives no picture.
        assert!(follow(&two, vec![(false, broken())]).1.is_err());
    }

    #[test]
    fn a_disconnected_monitor_is_replaced_if_there_is_another() {
        let gone = || Ok(Next::End(EndReason::MonitorDisconnected));
        let two = [mon("a", true), mon("b", false)];
        let (shown, end) = follow(&two, vec![(true, gone()), (true, Ok(Next::End(EndReason::Stopped)))]);
        assert_eq!(shown, ["a", "b"]);
        assert_eq!(end.unwrap(), EndReason::Stopped);
        let (shown, end) = follow(&two[..1], vec![(true, gone())]);
        assert_eq!(shown, ["a"]);
        assert_eq!(end.unwrap(), EndReason::MonitorDisconnected);
    }

    #[test]
    fn a_switch_to_the_same_monitor_is_ignored() {
        let control = PipelineControl::default();
        assert_eq!(control.take_switch("a"), None);
        *control.monitor.lock().unwrap() = Some("a".into());
        assert_eq!(control.take_switch("a"), None);
        *control.monitor.lock().unwrap() = Some("b".into());
        assert_eq!(control.take_switch("a").as_deref(), Some("b"));
        assert_eq!(control.take_switch("a"), None);
    }
}
