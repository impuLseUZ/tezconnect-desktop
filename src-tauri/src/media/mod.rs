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

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use serde::Serialize;

use crate::capture::MonitorInfo;
use crate::encoder::{EncodedFrame, EncoderInfo};
use crate::error::{AppError, AppResult};
use crate::storage::settings::VideoQuality;

pub use stats::PipelineStats;

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    /// Monitor to capture; `None` = primary.
    pub monitor_id: Option<String>,
    pub fps: u32,
    pub quality: VideoQuality,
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
    #[cfg(any(windows, target_os = "macos"))]
    {
        let control = Arc::new(PipelineControl::default());
        let thread_control = Arc::clone(&control);
        #[cfg(windows)]
        let body = move || windows::run(config, sink, thread_control);
        #[cfg(target_os = "macos")]
        let body = move || macos::run(config, sink, thread_control);
        let thread = std::thread::Builder::new()
            .name("nexdesk-media".into())
            .spawn(body)
            .map_err(|e| AppError::Internal(format!("cannot start media thread: {e}")))?;
        Ok(PipelineHandle {
            control,
            thread: Some(thread),
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Err(AppError::Platform(
            "Screen capture is not available on this platform".into(),
        ))
    }
}
