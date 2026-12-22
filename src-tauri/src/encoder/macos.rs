//! H.264 encoding with VideoToolbox (the Mac's hardware encoder).
//!
//! Settings match the Windows encoder: Constrained Baseline (what the viewer's
//! WebRTC decoder is offered), no B-frames, real-time rate control. VideoToolbox emits
//! AVCC (length-prefixed NAL units with the parameter sets kept apart); the output is
//! rewritten to Annex-B with SPS/PPS in front of every keyframe, the same stream shape
//! as Media Foundation's.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Mutex;
use std::time::Instant;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    kCMVideoCodecType_H264,
};
use objc2_core_video::CVPixelBuffer;
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionCopyProperty, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime,
    kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_Baseline_AutoLevel,
    kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel,
    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder,
    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
};

use super::{EncodedFrame, EncoderConfig, EncoderInfo};
use crate::error::{AppError, AppResult};

const START_CODE: [u8; 4] = [0, 0, 0, 1];
/// Microsecond timescale for presentation times.
const TIMESCALE: i32 = 1_000_000;

/// What the output callback needs; boxed so its address stays put for VideoToolbox.
struct Shared {
    epoch: Instant,
    out: Mutex<Vec<EncodedFrame>>,
}

/// Per-frame data passed through VideoToolbox to the output callback.
struct FrameMeta {
    captured_at: Instant,
}

pub struct VtH264Encoder {
    session: CFRetained<VTCompressionSession>,
    shared: Box<Shared>,
    pub config: EncoderConfig,
    pub info: EncoderInfo,
}

// SAFETY: a compression session may be used from any thread; this one is used from
// the pipeline thread only, and the callback touches nothing but `Shared`'s mutex.
unsafe impl Send for VtH264Encoder {}

impl VtH264Encoder {
    pub fn new(config: EncoderConfig, epoch: Instant) -> AppResult<Self> {
        let shared = Box::new(Shared {
            epoch,
            out: Mutex::new(Vec::new()),
        });
        // Low-latency rate control (macOS 11.3+) keeps frames small and even; some
        // older Intel Macs refuse it, so fall back to the plain hardware encoder.
        let session = match create_session(&config, &shared, true) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("low-latency H.264 encoder unavailable ({e}); using the standard one");
                create_session(&config, &shared, false)?
            }
        };
        let hardware = is_hardware(&session);
        let info = EncoderInfo {
            name: "VideoToolbox H.264".into(),
            hardware,
        };
        tracing::info!(
            width = config.width,
            height = config.height,
            fps = config.fps,
            bitrate = config.bitrate_bps,
            hardware,
            "H.264 encoder ready"
        );
        Ok(Self {
            session,
            shared,
            config,
            info,
        })
    }

    pub fn set_bitrate(&mut self, bitrate_bps: u32) {
        if bitrate_bps == self.config.bitrate_bps {
            return;
        }
        let value = CFNumber::new_i32(bitrate_bps as i32);
        // SAFETY: setting a documented property on a live session.
        let status = unsafe {
            VTSessionSetProperty(
                &self.session,
                kVTCompressionPropertyKey_AverageBitRate,
                Some(&value),
            )
        };
        if status == 0 {
            self.config.bitrate_bps = bitrate_bps;
        } else {
            tracing::debug!(status, "encoder refused the new bitrate");
        }
    }

    /// Queues a frame. Encoded output arrives through [`VtH264Encoder::poll`].
    pub fn encode(&mut self, buffer: &CVPixelBuffer, captured_at: Instant, keyframe: bool) -> AppResult<()> {
        let pts_us = captured_at
            .saturating_duration_since(self.shared.epoch)
            .as_micros() as i64;
        let meta = Box::into_raw(Box::new(FrameMeta { captured_at }));
        let force_key = keyframe.then(|| {
            CFDictionary::<CFString, CFType>::from_slices(
                &[unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }],
                &[CFBoolean::new(true).as_ref()],
            )
        });
        // SAFETY: the buffer is a valid pixel buffer; `meta` is reclaimed by the
        // callback, or below when the frame is not accepted.
        let status = unsafe {
            self.session.encode_frame(
                buffer,
                CMTime::new(pts_us, TIMESCALE),
                CMTime::new(1, self.config.fps.max(1) as i32),
                force_key.as_deref().map(|d| d.as_opaque()),
                meta.cast(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            // SAFETY: VideoToolbox did not take the frame, so the callback never runs.
            drop(unsafe { Box::from_raw(meta) });
            return Err(AppError::Platform(format!(
                "VTCompressionSessionEncodeFrame failed (OSStatus {status})"
            )));
        }
        Ok(())
    }

    /// Frames encoded since the last call.
    pub fn poll(&mut self) -> Vec<EncodedFrame> {
        self.shared
            .out
            .lock()
            .map(|mut out| std::mem::take(&mut *out))
            .unwrap_or_default()
    }
}

impl Drop for VtH264Encoder {
    fn drop(&mut self) {
        // SAFETY: flushes and tears down the session; after `invalidate` the callback
        // no longer runs, so `shared` may be freed.
        unsafe {
            self.session.complete_frames(CMTime::new(0, 0));
            self.session.invalidate();
        }
    }
}

fn create_session(
    config: &EncoderConfig,
    shared: &Shared,
    low_latency: bool,
) -> AppResult<CFRetained<VTCompressionSession>> {
    let t = CFBoolean::new(true);
    // SAFETY: the keys are VideoToolbox's static constants.
    let spec = unsafe {
        if low_latency {
            CFDictionary::<CFString, CFType>::from_slices(
                &[
                    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder,
                    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
                ],
                &[t.as_ref(), t.as_ref()],
            )
        } else {
            CFDictionary::<CFString, CFType>::from_slices(
                &[kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder],
                &[t.as_ref()],
            )
        }
    };
    let mut raw: *mut VTCompressionSession = ptr::null_mut();
    // SAFETY: `shared` outlives the session (the encoder invalidates the session before
    // dropping `shared`); `raw` receives a +1 reference on success.
    let status = unsafe {
        VTCompressionSession::create(
            None,
            config.width as i32,
            config.height as i32,
            kCMVideoCodecType_H264,
            Some(spec.as_opaque()),
            None,
            None,
            Some(output_callback),
            (shared as *const Shared).cast_mut().cast(),
            NonNull::from(&mut raw),
        )
    };
    let Some(raw) = NonNull::new(raw).filter(|_| status == 0) else {
        return Err(AppError::Platform(format!(
            "VTCompressionSessionCreate failed (OSStatus {status})"
        )));
    };
    // SAFETY: `create` returned an owned reference.
    let session = unsafe { CFRetained::from_raw(raw) };

    let set = |key: &CFString, value: &CFType| -> i32 {
        // SAFETY: setting a documented property on a live session.
        unsafe { VTSessionSetProperty(&session, key, Some(value)) }
    };
    // SAFETY: the keys are VideoToolbox's static constants.
    unsafe {
        set(kVTCompressionPropertyKey_RealTime, t.as_ref());
        set(kVTCompressionPropertyKey_AllowFrameReordering, CFBoolean::new(false).as_ref());
        if set(
            kVTCompressionPropertyKey_ProfileLevel,
            kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel.as_ref(),
        ) != 0
        {
            set(
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_Baseline_AutoLevel.as_ref(),
            );
        }
        set(
            kVTCompressionPropertyKey_AverageBitRate,
            CFNumber::new_i32(config.bitrate_bps as i32).as_ref(),
        );
        set(
            kVTCompressionPropertyKey_ExpectedFrameRate,
            CFNumber::new_i32(config.fps as i32).as_ref(),
        );
        set(
            kVTCompressionPropertyKey_MaxKeyFrameInterval,
            CFNumber::new_i32(config.gop as i32).as_ref(),
        );
        session.prepare_to_encode_frames();
    }
    Ok(session)
}

fn is_hardware(session: &VTCompressionSession) -> bool {
    let mut value: *const c_void = ptr::null();
    // SAFETY: copies a documented boolean property; the result is released below.
    let status = unsafe {
        VTSessionCopyProperty(
            session,
            kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
            None,
            (&mut value as *mut *const c_void).cast(),
        )
    };
    let Some(value) = NonNull::new(value.cast_mut()).filter(|_| status == 0) else {
        // Apple silicon and every Mac VideoToolbox runs on here encode H.264 in hardware.
        return true;
    };
    // SAFETY: the copied property is an owned CFBoolean.
    let flag: CFRetained<CFBoolean> = unsafe { CFRetained::from_raw(value.cast()) };
    flag.as_bool()
}

/// Called by VideoToolbox for every frame it was given, on its own thread.
unsafe extern "C-unwind" fn output_callback(
    refcon: *mut c_void,
    frame_refcon: *mut c_void,
    status: i32,
    _flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    // SAFETY: `frame_refcon` is the box `encode` leaked for this frame.
    let meta = unsafe { Box::from_raw(frame_refcon.cast::<FrameMeta>()) };
    // SAFETY: `refcon` is the encoder's `Shared`, alive while the session is.
    let Some(shared) = (unsafe { refcon.cast::<Shared>().as_ref() }) else {
        return;
    };
    if status != 0 {
        tracing::debug!(status, "frame not encoded");
        return;
    }
    // SAFETY: a null sample means the frame was dropped.
    let Some(sample) = (unsafe { sample.as_ref() }) else {
        return;
    };
    match annex_b(sample) {
        Some((data, keyframe)) => {
            let pts_us = meta.captured_at.saturating_duration_since(shared.epoch).as_micros() as i64;
            let frame = EncodedFrame {
                data,
                keyframe,
                pts_us,
                latency_us: meta.captured_at.elapsed().as_micros() as i64,
            };
            if let Ok(mut out) = shared.out.lock() {
                out.push(frame);
            }
        }
        None => tracing::debug!("encoded frame could not be read"),
    }
}

/// The sample as Annex-B, and whether it is a keyframe.
fn annex_b(sample: &CMSampleBuffer) -> Option<(Vec<u8>, bool)> {
    // SAFETY: reading the encoded bytes of a valid sample.
    let avcc = unsafe {
        let block = sample.data_buffer()?;
        let len = block.data_length();
        let mut bytes = vec![0u8; len];
        let status = block.copy_data_bytes(0, len, NonNull::new(bytes.as_mut_ptr().cast())?);
        if status != 0 {
            return None;
        }
        bytes
    };
    let nals = split_avcc(&avcc)?;
    let keyframe = nals.iter().any(|n| n.first().is_some_and(|b| b & 0x1F == 5));
    let mut out = Vec::with_capacity(avcc.len() + 64);
    if keyframe {
        // SAFETY: reading the format description of a valid sample.
        let format = unsafe { sample.format_description() }?;
        for set in parameter_sets(&format) {
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(&set);
        }
    }
    for nal in nals {
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(nal);
    }
    Some((out, keyframe))
}

/// SPS and PPS from an H.264 format description.
fn parameter_sets(format: &CMFormatDescription) -> Vec<Vec<u8>> {
    let mut count = 0usize;
    // SAFETY: asks only for the number of parameter sets.
    let status = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            format,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut count,
            ptr::null_mut(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    (0..count)
        .filter_map(|i| {
            let mut data: *const u8 = ptr::null();
            let mut size = 0usize;
            // SAFETY: the returned pointer stays valid while `format` lives; copied at once.
            let status = unsafe {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    format,
                    i,
                    &mut data,
                    &mut size,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            (status == 0 && !data.is_null())
                // SAFETY: `data` points at `size` bytes owned by `format`.
                .then(|| unsafe { std::slice::from_raw_parts(data, size) }.to_vec())
        })
        .collect()
}

/// Splits 4-byte length-prefixed NAL units. `None` if a length runs past the end.
pub(crate) fn split_avcc(data: &[u8]) -> Option<Vec<&[u8]>> {
    let mut nals = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_be_bytes(*len) as usize;
        if len > tail.len() {
            return None;
        }
        let (nal, next) = tail.split_at(len);
        if !nal.is_empty() {
            nals.push(nal);
        }
        rest = next;
    }
    Some(nals)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avcc_splits_into_nal_units() {
        let data = [0, 0, 0, 2, 0x65, 0xAA, 0, 0, 0, 1, 0x41];
        let nals = split_avcc(&data).unwrap();
        assert_eq!(nals, vec![&[0x65, 0xAA][..], &[0x41][..]]);
        assert!(split_avcc(&[0, 0, 0, 5, 1]).is_none());
        assert_eq!(split_avcc(&[]).unwrap().len(), 0);
    }
}
