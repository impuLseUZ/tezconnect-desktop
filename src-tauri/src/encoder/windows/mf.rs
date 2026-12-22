//! H.264 encoding with Media Foundation transforms (MFTs).
//!
//! Order of preference:
//! 1. Hardware MFTs (NVIDIA NVENC, Intel Quick Sync, AMD AMF) fed with NV12 GPU
//!    textures through an `IMFDXGIDeviceManager` — zero-copy. These are asynchronous
//!    and signal readiness with `METransformNeedInput` / `METransformHaveOutput`.
//! 2. The Microsoft software H.264 encoder (synchronous), fed from system memory.
//!    Used when no hardware encoder accepts our settings.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PWSTR};

use crate::capture::windows::d3d::GpuDevice;
use crate::encoder::h264;
use crate::encoder::{EncodedFrame, EncoderConfig, EncoderInfo};
use crate::error::{AppError, AppResult, Context};

/// `eAVEncH264VProfile_Base`; used when Constrained Baseline is rejected.
const PROFILE_BASELINE: u32 = 66;

/// How long to wait for a hardware encoder to finish its last frames. It normally takes
/// a few milliseconds.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Keeps Media Foundation initialized while an encoder exists.
struct MfRuntime;

impl MfRuntime {
    fn start() -> AppResult<Self> {
        // SAFETY: MFStartup is reference counted and may be called from any thread.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(MfRuntime)
    }
}

impl Drop for MfRuntime {
    fn drop(&mut self) {
        // SAFETY: balances the successful MFStartup above.
        let _ = unsafe { MFShutdown() };
    }
}

enum Output {
    Frame(EncodedFrame),
    NeedInput,
    StreamChanged,
}

pub struct MfH264Encoder {
    transform: IMFTransform,
    codec_api: Option<ICodecAPI>,
    /// Present for asynchronous (hardware) MFTs.
    events: Option<IMFMediaEventGenerator>,
    activate: Option<IMFActivate>,
    _device_manager: Option<IMFDXGIDeviceManager>,
    gpu: GpuDevice,
    /// System-memory path only: CPU-readable copy of the NV12 frame.
    staging: Option<ID3D11Texture2D>,
    gpu_input: bool,
    provides_samples: bool,
    output_buffer_size: u32,
    input_credits: u32,
    sequence_header: Option<Vec<u8>>,
    pending: VecDeque<(i64, Instant)>,
    epoch: Instant,
    pub info: EncoderInfo,
    pub config: EncoderConfig,
    // Declared last so it is dropped after every MF object above.
    _runtime: MfRuntime,
}

impl MfH264Encoder {
    /// Tries every hardware H.264 encoder. `Ok(None)` means none could be used.
    pub fn new_hardware(
        gpu: &GpuDevice,
        config: EncoderConfig,
        epoch: Instant,
    ) -> AppResult<Option<Self>> {
        let runtime = MfRuntime::start()?;
        for activate in hardware_encoders()? {
            let name = friendly_name(&activate).unwrap_or_else(|| "Hardware H.264 encoder".into());
            match Self::init_hardware(gpu, config, epoch, &activate, &name) {
                Ok(mut encoder) => {
                    encoder.activate = Some(activate);
                    tracing::info!(encoder = %name, ?config, "hardware encoder ready");
                    return Ok(Some(encoder));
                }
                Err(e) => {
                    tracing::warn!(encoder = %name, "hardware encoder rejected settings: {e}");
                    // SAFETY: releases the transform created by ActivateObject.
                    let _ = unsafe { activate.ShutdownObject() };
                }
            }
        }
        drop(runtime);
        Ok(None)
    }

    pub fn new_software(gpu: &GpuDevice, config: EncoderConfig, epoch: Instant) -> AppResult<Self> {
        let runtime = MfRuntime::start()?;
        // SAFETY: standard in-process COM activation of a system MFT.
        let transform: IMFTransform = unsafe { CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| {
                AppError::Platform(format!(
                    "the Windows H.264 encoder is unavailable (on Windows N editions install the Media Feature Pack): {e}"
                ))
            })?;
        let codec_api = transform.cast::<ICodecAPI>().ok();
        apply_codec_settings(codec_api.as_ref(), &config);
        set_media_types(&transform, &config)?;
        apply_codec_settings(codec_api.as_ref(), &config);
        let staging = Some(create_staging(gpu, config.width, config.height)?);
        let mut encoder = Self::assemble(
            transform,
            codec_api,
            None,
            None,
            gpu,
            staging,
            false,
            config,
            epoch,
            EncoderInfo {
                name: "Microsoft H.264 software encoder".into(),
                hardware: false,
            },
            runtime,
        )?;
        encoder.start_streaming()?;
        tracing::info!(?config, "software encoder ready");
        Ok(encoder)
    }

    fn init_hardware(
        gpu: &GpuDevice,
        config: EncoderConfig,
        epoch: Instant,
        activate: &IMFActivate,
        name: &str,
    ) -> AppResult<Self> {
        let runtime = MfRuntime::start()?;
        // SAFETY: COM calls on valid interfaces; out-pointers live for each call.
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let attributes = transform.GetAttributes()?;
            let is_async = attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 1;
            if is_async {
                attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            }
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);

            let mut reset_token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut manager)?;
            let manager = manager
                .ok_or_else(|| AppError::Platform("DXGI device manager was not created".into()))?;
            manager.ResetDevice(&gpu.device, reset_token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let codec_api = transform.cast::<ICodecAPI>().ok();
            apply_codec_settings(codec_api.as_ref(), &config);
            set_media_types(&transform, &config)?;
            apply_codec_settings(codec_api.as_ref(), &config);

            let events = if is_async {
                Some(transform.cast::<IMFMediaEventGenerator>()?)
            } else {
                None
            };
            let mut encoder = Self::assemble(
                transform,
                codec_api,
                events,
                Some(manager),
                gpu,
                None,
                true,
                config,
                epoch,
                EncoderInfo {
                    name: name.to_string(),
                    hardware: true,
                },
                runtime,
            )?;
            encoder.start_streaming()?;
            Ok(encoder)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        transform: IMFTransform,
        codec_api: Option<ICodecAPI>,
        events: Option<IMFMediaEventGenerator>,
        manager: Option<IMFDXGIDeviceManager>,
        gpu: &GpuDevice,
        staging: Option<ID3D11Texture2D>,
        gpu_input: bool,
        config: EncoderConfig,
        epoch: Instant,
        info: EncoderInfo,
        runtime: MfRuntime,
    ) -> AppResult<Self> {
        // SAFETY: plain COM calls on a configured transform.
        let (stream_info, sequence_header) = unsafe {
            let stream_info = transform.GetOutputStreamInfo(0)?;
            let header = transform
                .GetOutputCurrentType(0)
                .ok()
                .and_then(|t| read_blob(&t, &MF_MT_MPEG_SEQUENCE_HEADER));
            (stream_info, header)
        };
        Ok(Self {
            transform,
            codec_api,
            events,
            activate: None,
            _device_manager: manager,
            gpu: gpu.clone(),
            staging,
            gpu_input,
            provides_samples: stream_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                != 0,
            output_buffer_size: stream_info.cbSize.max(config.width * config.height),
            input_credits: 0,
            sequence_header,
            pending: VecDeque::new(),
            epoch,
            info,
            config,
            _runtime: runtime,
        })
    }

    fn start_streaming(&mut self) -> AppResult<()> {
        // SAFETY: standard streaming start messages.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .context("begin streaming")?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .context("start of stream")?;
        }
        Ok(())
    }

    /// True when the encoder can take another frame right now.
    pub fn ready_for_input(&mut self) -> bool {
        self.events.is_none() || self.input_credits > 0
    }

    /// Collects finished frames (asynchronous encoders) without submitting input.
    pub fn poll(&mut self) -> AppResult<Vec<EncodedFrame>> {
        let mut frames = Vec::new();
        let Some(events) = self.events.clone() else {
            return Ok(frames);
        };
        loop {
            // SAFETY: non-blocking event query on a valid generator.
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                Err(e) => return Err(e).context("GetEvent"),
            };
            // SAFETY: valid event object.
            let kind = MF_EVENT_TYPE(unsafe { event.GetType()? } as i32);
            if kind == METransformNeedInput {
                self.input_credits += 1;
            } else if kind == METransformHaveOutput {
                // Exactly one ProcessOutput per HaveOutput event; a second call returns
                // E_UNEXPECTED. A format change is followed by a fresh event.
                if let Output::Frame(f) = self.process_output()? {
                    frames.push(f);
                }
            }
        }
        Ok(frames)
    }

    /// Submits one NV12 frame. Returns frames that became ready (synchronous encoders
    /// return the encoded frame immediately; asynchronous ones via later [`poll`]s).
    pub fn encode(
        &mut self,
        nv12: &ID3D11Texture2D,
        captured_at: Instant,
        keyframe: bool,
    ) -> AppResult<Vec<EncodedFrame>> {
        if keyframe {
            self.force_keyframe();
        }
        let pts = i64::try_from(captured_at.saturating_duration_since(self.epoch).as_nanos() / 100)
            .unwrap_or(i64::MAX);
        let sample = if self.gpu_input {
            self.gpu_sample(nv12).context("wrap NV12 texture")?
        } else {
            self.memory_sample(nv12).context("copy NV12 to memory")?
        };
        // SAFETY: valid sample and transform.
        unsafe {
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(10_000_000 / i64::from(self.config.fps.max(1)))?;
            self.transform
                .ProcessInput(0, &sample, 0)
                .context("ProcessInput")?;
        }
        self.pending.push_back((pts, captured_at));
        while self.pending.len() > 64 {
            self.pending.pop_front();
        }

        if self.events.is_some() {
            self.input_credits = self.input_credits.saturating_sub(1);
            self.poll()
        } else {
            let mut frames = Vec::new();
            loop {
                match self.process_output()? {
                    Output::Frame(f) => frames.push(f),
                    Output::StreamChanged => continue,
                    Output::NeedInput => break,
                }
            }
            Ok(frames)
        }
    }

    pub fn force_keyframe(&self) {
        if let Some(api) = &self.codec_api {
            // SAFETY: VARIANT outlives the call.
            if let Err(e) =
                unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) }
            {
                tracing::debug!("force keyframe not supported: {e}");
            }
        }
    }

    /// Changes the target bitrate while encoding (used by bandwidth adaptation).
    pub fn set_bitrate(&mut self, bitrate_bps: u32) {
        if let Some(api) = &self.codec_api {
            // SAFETY: VARIANT outlives the call.
            match unsafe {
                api.SetValue(
                    &CODECAPI_AVEncCommonMeanBitRate,
                    &VARIANT::from(bitrate_bps),
                )
            } {
                Ok(()) => self.config.bitrate_bps = bitrate_bps,
                Err(e) => tracing::debug!("bitrate change rejected: {e}"),
            }
        }
    }

    fn gpu_sample(&self, nv12: &ID3D11Texture2D) -> AppResult<IMFSample> {
        // SAFETY: wraps a GPU texture of our device in an MF buffer.
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, nv12, 0, false)?;
            if let Ok(buffer_2d) = buffer.cast::<IMF2DBuffer>() {
                let length = buffer_2d.GetContiguousLength()?;
                buffer.SetCurrentLength(length)?;
            }
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            Ok(sample)
        }
    }

    fn memory_sample(&self, nv12: &ID3D11Texture2D) -> AppResult<IMFSample> {
        let staging = self.staging.as_ref().ok_or_else(|| {
            AppError::Internal("staging texture missing for software encoder".into())
        })?;
        let (w, h) = (self.config.width as usize, self.config.height as usize);
        let size = w * h * 3 / 2;
        // SAFETY: the staging texture is CPU-readable NV12 of exactly (w, h); every row
        // copy stays inside both the mapped source (RowPitch ≥ w) and the destination.
        unsafe {
            let context = &self.gpu.context;
            context.CopyResource(staging, nv12);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let buffer = MFCreateMemoryBuffer(size as u32);
            let result = buffer.and_then(|buffer| {
                let mut dst: *mut u8 = std::ptr::null_mut();
                buffer.Lock(&mut dst, None, None)?;
                let pitch = mapped.RowPitch as usize;
                let src = mapped.pData as *const u8;
                for row in 0..h {
                    std::ptr::copy_nonoverlapping(src.add(row * pitch), dst.add(row * w), w);
                }
                let src_uv = src.add(pitch * h);
                let dst_uv = dst.add(w * h);
                for row in 0..h / 2 {
                    std::ptr::copy_nonoverlapping(src_uv.add(row * pitch), dst_uv.add(row * w), w);
                }
                buffer.Unlock()?;
                buffer.SetCurrentLength(size as u32)?;
                Ok(buffer)
            });
            context.Unmap(staging, 0);
            let buffer = result?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            Ok(sample)
        }
    }

    fn process_output(&mut self) -> AppResult<Output> {
        // SAFETY: MFT_OUTPUT_DATA_BUFFER ownership follows the MF contract: we pass an
        // optional sample in and take ownership of whatever comes back.
        unsafe {
            let provided = if self.provides_samples {
                None
            } else {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(self.output_buffer_size)?)?;
                Some(sample)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(provided),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            let [buffer] = buffers;
            let sample = ManuallyDrop::into_inner(buffer.pSample);
            drop(ManuallyDrop::into_inner(buffer.pEvents));

            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    return Ok(Output::NeedInput);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let new_type = self.transform.GetOutputAvailableType(0, 0)?;
                    self.transform.SetOutputType(0, &new_type, 0)?;
                    if let Some(header) = read_blob(&new_type, &MF_MT_MPEG_SEQUENCE_HEADER) {
                        self.sequence_header = Some(header);
                    }
                    return Ok(Output::StreamChanged);
                }
                Err(e) => return Err(e).context("ProcessOutput"),
            }

            let Some(sample) = sample else {
                return Ok(Output::NeedInput);
            };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let mut data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            buffer.Unlock()?;

            let keyframe = sample
                .GetUINT32(&MFSampleExtension_CleanPoint)
                .map(|v| v != 0)
                .unwrap_or(false)
                || h264::contains_nal(&data, h264::NAL_IDR);
            if keyframe && !h264::contains_nal(&data, h264::NAL_SPS) {
                if self.sequence_header.is_none() {
                    self.sequence_header = self
                        .transform
                        .GetOutputCurrentType(0)
                        .ok()
                        .and_then(|t| read_blob(&t, &MF_MT_MPEG_SEQUENCE_HEADER));
                }
                if let Some(header) = &self.sequence_header {
                    let mut with_header = header.clone();
                    with_header.extend_from_slice(&data);
                    data = with_header;
                }
            }

            let pts = sample.GetSampleTime().unwrap_or(0);
            let captured_at = self.take_pending(pts);
            let now = Instant::now();
            let latency_us = captured_at
                .map(|t| {
                    i64::try_from(now.saturating_duration_since(t).as_micros()).unwrap_or(i64::MAX)
                })
                .unwrap_or(0);
            Ok(Output::Frame(EncodedFrame {
                data,
                keyframe,
                pts_us: pts / 10,
                latency_us,
            }))
        }
    }

    /// Waits until an asynchronous encoder has finished every frame it was given; the
    /// frames themselves are thrown away. False when it did not say so in time.
    fn drain(&mut self) -> bool {
        let Some(events) = self.events.clone() else {
            return true;
        };
        // SAFETY: plain message to a valid transform.
        if let Err(e) = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) } {
            tracing::debug!("encoder drain refused: {e}");
            return false;
        }
        let deadline = Instant::now() + DRAIN_TIMEOUT;
        while Instant::now() < deadline {
            // SAFETY: non-blocking event query on a valid generator.
            match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT).and_then(|e| e.GetType()) } {
                Ok(kind) => {
                    let kind = MF_EVENT_TYPE(kind as i32);
                    if kind == METransformDrainComplete {
                        return true;
                    }
                    if kind == METransformHaveOutput
                        && let Err(e) = self.process_output()
                    {
                        tracing::debug!("last encoder output lost: {e}");
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => {
                    tracing::debug!("encoder events ended while draining: {e}");
                    return false;
                }
            }
        }
        false
    }

    fn take_pending(&mut self, pts: i64) -> Option<Instant> {
        while let Some(&(t, at)) = self.pending.front() {
            self.pending.pop_front();
            if t == pts {
                return Some(at);
            }
            if t > pts {
                break;
            }
        }
        None
    }
}

impl Drop for MfH264Encoder {
    fn drop(&mut self) {
        // A hardware encoder works on the last frames on threads of its own. Released
        // before it is done, NVIDIA's touches freed memory there and takes the whole
        // program down (`capture_bench --restarts` shows it), so it has to finish first.
        // SAFETY: end-of-stream notification on a valid transform.
        let _ = unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
        };
        let drained = self.drain();
        // SAFETY: flush and shutdown messages, MFT shutdown on valid objects.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if !drained {
                // Still busy: a little memory left behind is better than a crash.
                tracing::warn!(encoder = %self.info.name, "the encoder did not finish in time; left as is");
                std::mem::forget(self.transform.clone());
                return;
            }
            if let Some(activate) = &self.activate {
                let _ = activate.ShutdownObject();
            }
        }
    }
}

fn hardware_encoders() -> AppResult<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: MFTEnumEx allocates `list` with CoTaskMemAlloc; we take each element and
    // free the array afterwards.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut list,
            &mut count,
        )?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let items = std::slice::from_raw_parts_mut(list, count as usize);
        let activates = items.iter_mut().filter_map(Option::take).collect();
        CoTaskMemFree(Some(list as *const _));
        Ok(activates)
    }
}

fn friendly_name(activate: &IMFActivate) -> Option<String> {
    let mut value = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: GetAllocatedString allocates with CoTaskMemAlloc; freed below.
    unsafe {
        activate
            .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut value, &mut len)
            .ok()?;
        let name = value.to_string().ok();
        CoTaskMemFree(Some(value.0 as *const _));
        name
    }
}

fn read_blob(attributes: &IMFMediaType, key: &GUID) -> Option<Vec<u8>> {
    // SAFETY: buffer is sized from GetBlobSize.
    unsafe {
        let size = attributes.GetBlobSize(key).ok()?;
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        attributes.GetBlob(key, &mut data, None).ok()?;
        Some(data)
    }
}

fn set_codec(api: &ICodecAPI, key: &GUID, value: VARIANT, label: &str) {
    // SAFETY: VARIANT outlives the call.
    if let Err(e) = unsafe { api.SetValue(key, &value) } {
        tracing::debug!("encoder does not accept {label}: {e}");
    }
}

/// Low-latency CBR with no B-frames. Unsupported properties are skipped.
fn apply_codec_settings(api: Option<&ICodecAPI>, config: &EncoderConfig) {
    let Some(api) = api else { return };
    set_codec(
        api,
        &CODECAPI_AVEncCommonRateControlMode,
        VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
        "CBR",
    );
    set_codec(
        api,
        &CODECAPI_AVEncCommonMeanBitRate,
        VARIANT::from(config.bitrate_bps),
        "bitrate",
    );
    set_codec(
        api,
        &CODECAPI_AVLowLatencyMode,
        VARIANT::from(true),
        "low latency",
    );
    set_codec(
        api,
        &CODECAPI_AVEncMPVGOPSize,
        VARIANT::from(config.gop),
        "GOP size",
    );
    set_codec(
        api,
        &CODECAPI_AVEncMPVDefaultBPictureCount,
        VARIANT::from(0u32),
        "B-frames",
    );
}

fn video_type(subtype: &GUID, config: &EncoderConfig) -> AppResult<IMFMediaType> {
    // SAFETY: attribute setters on a fresh media type.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT64(
            &MF_MT_FRAME_SIZE,
            (u64::from(config.width) << 32) | u64::from(config.height),
        )?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(config.fps.max(1)) << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

fn set_media_types(transform: &IMFTransform, config: &EncoderConfig) -> AppResult<()> {
    // SAFETY: media types are fully initialized before being set.
    unsafe {
        let output = video_type(&MFVideoFormat_H264, config)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate_bps)?;
        // Ask the encoder to signal BT.709 studio range in the SPS (VUI) so decoders do
        // not guess the colour matrix. Encoders that ignore these keep working.
        set_bt709(&output);
        output.SetUINT32(
            &MF_MT_MPEG2_PROFILE,
            eAVEncH264VProfile_ConstrainedBase.0 as u32,
        )?;
        if transform.SetOutputType(0, &output, 0).is_err() {
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, PROFILE_BASELINE)?;
            transform.SetOutputType(0, &output, 0)?;
        }

        let input = video_type(&MFVideoFormat_NV12, config)?;
        set_bt709(&input);
        transform.SetInputType(0, &input, 0)?;
    }
    Ok(())
}

/// Matches the converter output: BT.709 primaries, transfer and matrix, 16–235 range.
fn set_bt709(media_type: &IMFMediaType) {
    // SAFETY: attribute setters on a valid media type; failures are harmless.
    unsafe {
        let _ = media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
        let _ = media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
        let _ = media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
        let _ = media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
    }
}

fn create_staging(gpu: &GpuDevice, width: u32, height: u32) -> AppResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: valid descriptor and out-pointer.
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut texture))?
    };
    texture.ok_or_else(|| AppError::Platform("staging texture was not created".into()))
}
