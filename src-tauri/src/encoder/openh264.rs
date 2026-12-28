//! H.264 in software (OpenH264) for Linux hosts: works the same on every computer,
//! whatever its graphics driver offers.

use std::time::Instant;

use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig as Settings, FrameRate, FrameType, IntraFramePeriod, Profile,
    QpRange, RateControlMode, UsageType, VuiConfig,
};
use openh264::formats::YUVSource;
use openh264::{OpenH264API, Timestamp};
use openh264_sys2::{ENCODER_OPTION_BITRATE, ENCODER_OPTION_MAX_BITRATE, SBitrateInfo, SPATIAL_LAYER_0};

use super::{EncodedFrame, EncoderConfig, EncoderInfo};
use crate::capture::i420::I420;
use crate::error::{AppError, AppResult};

/// Longest and shortest side OpenH264 takes.
pub const MAX_SIDES: (u32, u32) = (3840, 2160);

pub struct SoftwareEncoder {
    encoder: Encoder,
    pub config: EncoderConfig,
    pub info: EncoderInfo,
    epoch: Instant,
    /// The bitrate the encoder works with; `config` has the wanted one.
    applied_bps: u32,
}

fn failed(e: impl std::fmt::Display) -> AppError {
    AppError::Platform(format!("video encoder: {e}"))
}

impl SoftwareEncoder {
    /// Frame times count from `epoch`.
    pub fn new(config: EncoderConfig, epoch: Instant) -> AppResult<Self> {
        let settings = Settings::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .profile(Profile::Baseline)
            .complexity(Complexity::Low)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(config.bitrate_bps))
            .max_frame_rate(FrameRate::from_hz(config.fps as f32))
            .intra_frame_period(IntraFramePeriod::from_num_frames(config.gop))
            // Coarser pictures while a lot moves, not fewer: 0.3 s without one feels broken.
            .qp(QpRange::new(10, 51))
            .skip_frames(false)
            .vui(VuiConfig::bt709());
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), settings).map_err(failed)?;
        let info = EncoderInfo { name: "OpenH264".into(), hardware: false };
        Ok(Self { encoder, applied_bps: config.bitrate_bps, config, info, epoch })
    }

    /// Encodes one picture; `None` when the encoder made nothing of it.
    pub fn encode(&mut self, picture: &I420, captured_at: Instant, keyframe: bool) -> AppResult<Option<EncodedFrame>> {
        if keyframe {
            self.encoder.force_intra_frame();
        }
        let pts = captured_at.saturating_duration_since(self.epoch);
        let stream = self
            .encoder
            .encode_at(picture, Timestamp::from_millis(pts.as_millis() as u64))
            .map_err(failed)?;
        let kind = stream.frame_type();
        let data = stream.to_vec();
        // Only now, because it takes settings from its first picture on.
        if self.applied_bps != self.config.bitrate_bps {
            self.apply_bitrate();
        }
        if data.is_empty() || kind == FrameType::Skip {
            return Ok(None);
        }
        Ok(Some(EncodedFrame {
            data,
            keyframe: kind == FrameType::IDR,
            pts_us: pts.as_micros() as i64,
            latency_us: captured_at.elapsed().as_micros() as i64,
        }))
    }

    /// Counts from the picture after the next one.
    pub fn set_bitrate(&mut self, bitrate_bps: u32) {
        self.config.bitrate_bps = bitrate_bps;
    }

    fn apply_bitrate(&mut self) {
        let bitrate_bps = self.config.bitrate_bps;
        let up = bitrate_bps > std::mem::replace(&mut self.applied_bps, bitrate_bps);
        let mut info = SBitrateInfo {
            // The only layer: for "all" of them the limits would not follow.
            iLayer: SPATIAL_LAYER_0,
            iBitrate: i32::try_from(bitrate_bps).unwrap_or(i32::MAX),
        };
        // The limit must never be below the target.
        let order = if up {
            [ENCODER_OPTION_MAX_BITRATE, ENCODER_OPTION_BITRATE]
        } else {
            [ENCODER_OPTION_BITRATE, ENCODER_OPTION_MAX_BITRATE]
        };
        for option in order {
            // SAFETY: both options read one `SBitrateInfo`, which outlives the call.
            let result = unsafe { self.encoder.raw_api().set_option(option, (&raw mut info).cast()) };
            if result != 0 {
                tracing::debug!(option, result, "the encoder refused a new bitrate");
            }
        }
    }
}

impl YUVSource for I420 {
    fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn strides(&self) -> (usize, usize, usize) {
        (self.width, self.width / 2, self.width / 2)
    }

    fn y(&self) -> &[u8] {
        self.planes().0
    }

    fn u(&self) -> &[u8] {
        self.planes().1
    }

    fn v(&self) -> &[u8] {
        self.planes().2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder::h264;

    fn config(bitrate_bps: u32) -> EncoderConfig {
        EncoderConfig { width: 1280, height: 720, fps: 30, bitrate_bps, gop: 150 }
    }

    /// Faint noise: lost in coarse pictures, dear in fine ones.
    fn noise(seed: u32) -> I420 {
        let mut picture = I420::new(1280, 720);
        let mut n = seed | 1;
        for p in &mut picture.data {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *p = 120 + (n >> 24) as u8 / 16;
        }
        picture
    }

    #[test]
    fn starts_with_a_keyframe_browsers_accept_and_makes_more_on_request() {
        let mut encoder = SoftwareEncoder::new(config(4_000_000), Instant::now()).unwrap();
        let picture = I420::new(1280, 720);
        let mut keys = Vec::new();
        for n in 0..6 {
            if let Some(frame) = encoder.encode(&picture, Instant::now(), n == 4).unwrap() {
                if n == 0 {
                    let codec = h264::find_sps(&frame.data).and_then(h264::codec_string).unwrap();
                    assert!(codec.to_lowercase().starts_with("avc1.42"), "{codec}");
                }
                assert_eq!(frame.keyframe, h264::find_sps(&frame.data).is_some());
                keys.push((n, frame.keyframe));
            }
        }
        assert!(keys.contains(&(0, true)) && keys.contains(&(4, true)) && keys.contains(&(5, false)), "{keys:?}");
    }

    #[test]
    fn the_bitrate_can_go_down_and_up_again() {
        let mut encoder = SoftwareEncoder::new(config(8_000_000), Instant::now()).unwrap();
        let start = Instant::now();
        let second = |encoder: &mut SoftwareEncoder, from: u32| -> usize {
            (0..30)
                .filter_map(|n| {
                    let at = start + std::time::Duration::from_millis(u64::from(from + n) * 33);
                    encoder.encode(&noise(from + n), at, false).unwrap()
                })
                .map(|f| f.data.len() * 8)
                .sum()
        };
        second(&mut encoder, 0);
        encoder.set_bitrate(1_000_000);
        second(&mut encoder, 30);
        let low = second(&mut encoder, 60);
        encoder.set_bitrate(8_000_000);
        second(&mut encoder, 90);
        let high = second(&mut encoder, 120);
        assert!(low * 3 < high, "{low} and {high} bits a second");
    }
}
