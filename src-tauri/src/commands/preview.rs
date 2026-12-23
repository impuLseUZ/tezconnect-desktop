//! Local screen preview: captures and encodes this computer's screen exactly as a
//! remote viewer would receive it, and streams the H.264 frames to the WebView, which
//! decodes them with WebCodecs. Used to check capture quality and performance.

use serde::Serialize;
use tauri::State;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::capture::MonitorInfo;
use crate::encoder::EncodedFrame;
use crate::error::AppResult;
use crate::media::{
    self, EndReason, MediaSink, PipelineConfig, PipelineHandle, PipelineStats, StreamInfo,
};
use crate::state::AppState;
use crate::utils::sync;

/// Binary frame header: flags (1) + reserved (3) + pts in µs (8, little endian).
pub const FRAME_HEADER_LEN: usize = 12;
const FLAG_KEYFRAME: u8 = 1;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum PreviewEvent {
    Stream { info: StreamInfo },
    Stats { stats: PipelineStats },
    Ended { reason: EndReason },
}

pub fn encode_frame_packet(frame: &EncodedFrame) -> Vec<u8> {
    let mut packet = Vec::with_capacity(FRAME_HEADER_LEN + frame.data.len());
    packet.push(if frame.keyframe { FLAG_KEYFRAME } else { 0 });
    packet.extend_from_slice(&[0, 0, 0]);
    packet.extend_from_slice(&frame.pts_us.to_le_bytes());
    packet.extend_from_slice(&frame.data);
    packet
}

struct PreviewSink {
    frames: Channel<InvokeResponseBody>,
    events: Channel<PreviewEvent>,
}

impl MediaSink for PreviewSink {
    fn on_stream(&mut self, info: &StreamInfo) -> bool {
        self.events
            .send(PreviewEvent::Stream { info: info.clone() })
            .is_ok()
    }

    fn on_frame(&mut self, frame: &EncodedFrame) -> bool {
        self.frames
            .send(InvokeResponseBody::Raw(encode_frame_packet(frame)))
            .is_ok()
    }

    fn on_stats(&mut self, stats: &PipelineStats) {
        let _ = self.events.send(PreviewEvent::Stats {
            stats: stats.clone(),
        });
    }

    fn on_ended(&mut self, reason: &EndReason) {
        let _ = self.events.send(PreviewEvent::Ended {
            reason: reason.clone(),
        });
    }
}

/// Stops a pipeline off the async runtime (joining waits for encoder shutdown).
async fn stop_handle(handle: Option<PipelineHandle>) {
    if let Some(handle) = handle {
        let _ = tauri::async_runtime::spawn_blocking(move || handle.stop()).await;
    }
}

#[tauri::command]
pub async fn list_monitors() -> AppResult<Vec<MonitorInfo>> {
    tauri::async_runtime::spawn_blocking(media::monitors)
        .await
        .map_err(|e| crate::error::AppError::Internal(e.to_string()))?
}

#[tauri::command]
pub async fn start_preview(
    state: State<'_, AppState>,
    monitor_id: Option<String>,
    frames: Channel<InvokeResponseBody>,
    events: Channel<PreviewEvent>,
) -> AppResult<()> {
    let previous = sync::lock(&state.preview)?.take();
    stop_handle(previous).await;

    let settings = sync::read(&state.settings)?.clone();
    let config = PipelineConfig {
        monitor_id,
        fps: settings.max_fps,
        quality: settings.video_quality,
        elevated: Default::default(),
    };
    tracing::info!(?config, "starting local preview");
    let handle = media::start(config, PreviewSink { frames, events })?;
    *sync::lock(&state.preview)? = Some(handle);
    Ok(())
}

#[tauri::command]
pub async fn stop_preview(state: State<'_, AppState>) -> AppResult<()> {
    let handle = sync::lock(&state.preview)?.take();
    stop_handle(handle).await;
    Ok(())
}

#[tauri::command]
pub fn request_preview_keyframe(state: State<'_, AppState>) -> AppResult<()> {
    if let Some(handle) = sync::lock(&state.preview)?.as_ref() {
        handle.request_keyframe();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_layout() {
        let frame = EncodedFrame {
            data: vec![0, 0, 0, 1, 0x65],
            keyframe: true,
            pts_us: 0x0102,
            latency_us: 0,
        };
        let p = encode_frame_packet(&frame);
        assert_eq!(p.len(), FRAME_HEADER_LEN + 5);
        assert_eq!(p[0], FLAG_KEYFRAME);
        assert_eq!(i64::from_le_bytes(p[4..12].try_into().unwrap()), 0x0102);
        assert_eq!(&p[12..], &[0, 0, 0, 1, 0x65]);
    }
}
