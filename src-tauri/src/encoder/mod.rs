//! Video encoding.
//!
//! The Windows implementation converts captured BGRA textures to NV12 on the GPU and
//! encodes H.264 with Media Foundation (hardware MFT first, Microsoft software MFT as
//! fallback); the macOS one encodes ScreenCaptureKit's NV12 buffers with VideoToolbox;
//! the Linux one encodes on the CPU with OpenH264.
//! Output is an Annex-B byte stream, which both WebCodecs (preview) and
//! WebRTC packetizers (stage 3) consume directly.

pub mod h264;

#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
pub mod openh264;

use serde::Serialize;

use crate::storage::settings::VideoQuality;

/// One encoded access unit (Annex-B, start-code delimited NAL units).
#[derive(Debug, Clone)]
pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// Presentation time in microseconds since the pipeline started.
    pub pts_us: i64,
    /// Time from frame capture to encoded output, in microseconds.
    pub latency_us: i64,
}

/// Which encoder ended up being used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderInfo {
    pub name: String,
    pub hardware: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u32,
    /// Distance between periodic keyframes, in frames.
    pub gop: u32,
}

pub const MIN_BITRATE_BPS: u32 = 500_000;
pub const MAX_BITRATE_BPS: u32 = 40_000_000;

/// Initial target bitrate for a resolution, frame rate and quality preference.
/// Desktop content compresses well; ~0.07 bits per pixel per frame gives crisp text at
/// 1080p30 (~4.4 Mbit/s). `Auto` starts balanced; stage 3 adapts it to the network.
pub fn target_bitrate(width: u32, height: u32, fps: u32, quality: VideoQuality) -> u32 {
    let bits_per_pixel = match quality {
        VideoQuality::Speed => 0.045,
        VideoQuality::Auto | VideoQuality::Balanced => 0.07,
        VideoQuality::Quality => 0.11,
    };
    let raw = f64::from(width) * f64::from(height) * f64::from(fps.max(1)) * bits_per_pixel;
    (raw as u32).clamp(MIN_BITRATE_BPS, MAX_BITRATE_BPS)
}

/// Fits `width × height` inside `max_w × max_h` keeping the aspect ratio, and rounds
/// both sides down to even numbers (required by NV12 / 4:2:0).
pub fn fit_even(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let scale = (f64::from(max_w) / f64::from(width.max(1)))
        .min(f64::from(max_h) / f64::from(height.max(1)))
        .min(1.0);
    let w = ((f64::from(width) * scale) as u32) & !1;
    let h = ((f64::from(height) * scale) as u32) & !1;
    (w.max(2), h.max(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_scales_with_quality_and_is_clamped() {
        let balanced = target_bitrate(1920, 1080, 30, VideoQuality::Balanced);
        assert!((4_000_000..5_000_000).contains(&balanced), "{balanced}");
        assert!(target_bitrate(1920, 1080, 30, VideoQuality::Speed) < balanced);
        assert!(target_bitrate(1920, 1080, 30, VideoQuality::Quality) > balanced);
        assert_eq!(
            target_bitrate(320, 200, 5, VideoQuality::Speed),
            MIN_BITRATE_BPS
        );
        assert_eq!(
            target_bitrate(7680, 4320, 60, VideoQuality::Quality),
            MAX_BITRATE_BPS
        );
    }

    #[test]
    fn fit_even_keeps_aspect_and_parity() {
        assert_eq!(fit_even(1920, 1080, 4096, 2304), (1920, 1080));
        assert_eq!(fit_even(3840, 2160, 1920, 1080), (1920, 1080));
        assert_eq!(fit_even(1366, 767, 4096, 2304), (1366, 766));
        let (w, h) = fit_even(5120, 1440, 1920, 1080);
        assert_eq!((w, h), (1920, 540));
    }
}
