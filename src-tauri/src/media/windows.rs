//! Windows implementation of the media pipeline thread.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::stats::{ProcessMonitor, StatsWindow};
use super::{EndReason, MediaSink, Next, PipelineConfig, PipelineControl, StreamInfo, follow_monitor};
use crate::capture::windows::d3d::GpuDevice;
use crate::capture::windows::monitors;
use crate::capture::windows::wgc::{CaptureEnd, LatestFrame, WgcCapture, create_target};
use crate::capture::MonitorInfo;
use crate::encoder::windows::mf::MfH264Encoder;
use crate::encoder::windows::nv12::Nv12Converter;
use crate::encoder::{EncodedFrame, EncoderConfig, fit_even, h264, target_bitrate};
use crate::error::{AppError, AppResult, Context};
use crate::service::Picture;

/// Largest frame for hardware encoders (H.264 level 5.1 limit).
const MAX_HW: (u32, u32) = (4096, 2304);
/// The software encoder is CPU-bound; keep it at 1080p.
const MAX_SW: (u32, u32) = (1920, 1080);
/// NV12 textures in flight between converter and encoder.
const NV12_RING: usize = 4;
/// How long the screen may stay unchanged before the last frame is re-sent, so a
/// viewer that joins or recovers still gets a picture.
const IDLE_REFRESH: Duration = Duration::from_secs(1);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
/// The service's helper starts together with the picture.
const HELPER_START_TIMEOUT: Duration = Duration::from_secs(4);
/// The helper looks at the desktop ten times a second.
const HELPER_NOTICE_TIMEOUT: Duration = Duration::from_millis(400);
/// How long the capture may take to work again once the user's desktop is back.
const CAPTURE_RETURN_TIMEOUT: Duration = Duration::from_secs(5);
const ENCODER_READY_TIMEOUT: Duration = Duration::from_millis(250);
/// Diagnostic switch: `NEXDESK_FORCE_SOFTWARE_ENCODER=1` skips hardware encoders.
pub const FORCE_SOFTWARE_ENV: &str = "NEXDESK_FORCE_SOFTWARE_ENCODER";

struct ComGuard;

impl ComGuard {
    fn init() -> AppResult<Self> {
        // SAFETY: initializes COM for this thread; balanced in Drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(ComGuard)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: balances CoInitializeEx on the same thread.
        unsafe { CoUninitialize() };
    }
}

/// Encoder state for one capture resolution.
struct EncodeChain {
    converter: Nv12Converter,
    encoder: MfH264Encoder,
    source_size: (u32, u32),
    announced: bool,
    /// Frames returned synchronously by `encode`, delivered on the next `deliver`.
    pending: Vec<EncodedFrame>,
}

pub fn run(config: PipelineConfig, mut sink: impl MediaSink, control: Arc<PipelineControl>) {
    let reason = match ComGuard::init() {
        Ok(_com) => match run_inner(&config, &mut sink, &control) {
            Ok(reason) => reason,
            Err(e) => {
                tracing::error!("media pipeline failed: {e}");
                EndReason::Error(e.to_string())
            }
        },
        Err(e) => EndReason::Error(e.to_string()),
    };
    tracing::info!(?reason, "media pipeline ended");
    sink.on_ended(&reason);
}

fn run_inner(
    config: &PipelineConfig,
    sink: &mut impl MediaSink,
    control: &PipelineControl,
) -> AppResult<EndReason> {
    let run = Run {
        config,
        control,
        gpu: &GpuDevice::new()?,
        epoch: Instant::now(),
    };
    let mut process = ProcessMonitor::new();
    follow_monitor(config.monitor_id.clone(), monitors::enumerate, |monitor, delivered| {
        share(&run, monitor, sink, &mut process, delivered)
    })
}

/// What stays the same when another monitor is shared.
struct Run<'a> {
    config: &'a PipelineConfig,
    control: &'a PipelineControl,
    gpu: &'a GpuDevice,
    /// Frame times count from here, so they keep growing across monitors.
    epoch: Instant,
}

/// Where the picture of a monitor comes from: the capture of the user's desktop, or the
/// service's helper while a UAC prompt, the lock screen or a screen saver covers it.
struct Source<'a> {
    run: &'a Run<'a>,
    monitor: &'a MonitorInfo,
    /// `None` while the capture cannot run, which happens on a covered desktop only.
    capture: Option<WgcCapture>,
    last_seq: u64,
    /// Pictures of captures that ended and from the helper.
    counted: u64,
    /// The last picture from the helper, while the desktop is covered.
    covered: Option<u64>,
    /// Since when the capture fails to start again.
    failing: Option<Instant>,
}

impl<'a> Source<'a> {
    fn start(run: &'a Run<'a>, monitor: &'a MonitorInfo) -> AppResult<Self> {
        let capture = match Self::capture(run, monitor) {
            Ok(capture) => Some(capture),
            Err(e) if run.config.elevated.wait_secure(HELPER_START_TIMEOUT) => {
                tracing::info!("no capture on a locked computer: {e}");
                None
            }
            Err(e) => return Err(e),
        };
        Ok(Self { run, monitor, capture, last_seq: 0, counted: 0, covered: None, failing: None })
    }

    fn capture(run: &Run<'_>, monitor: &MonitorInfo) -> AppResult<WgcCapture> {
        WgcCapture::start(run.gpu, monitors::find_handle(&monitor.id)?, run.config.fps)
    }

    fn published(&self) -> u64 {
        self.counted + self.capture.as_ref().map_or(0, |c| c.slot.published())
    }

    fn end_capture(&mut self) {
        self.counted = self.published();
        self.capture = None;
        self.last_seq = 0;
    }

    /// Waits up to `timeout` for a new picture.
    fn next(&mut self, timeout: Duration) -> Result<Option<LatestFrame>, CaptureEnd> {
        let elevated = &self.run.config.elevated;
        if elevated.secure() {
            let after = self.covered.unwrap_or(0);
            self.covered = Some(after);
            let Some(picture) = elevated.picture(after, timeout) else { return Ok(None) };
            self.covered = Some(picture.seq);
            self.counted += 1;
            return upload(self.run.gpu, &picture).map(Some).map_err(|e| CaptureEnd::Failed(e.to_string()));
        }
        if self.covered.take().is_some() {
            // The user's desktop may not change by itself: take its last picture again.
            self.last_seq = 0;
        }
        let Some(capture) = &self.capture else {
            let since = *self.failing.get_or_insert_with(Instant::now);
            match Self::capture(self.run, self.monitor) {
                Ok(capture) => {
                    self.capture = Some(capture);
                    self.failing = None;
                }
                Err(e) if since.elapsed() > CAPTURE_RETURN_TIMEOUT => return Err(CaptureEnd::Failed(e.to_string())),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
            return Ok(None);
        };
        match capture.slot.wait_newer(self.last_seq, timeout) {
            Ok(Some(frame)) => {
                self.last_seq = frame.seq;
                Ok(Some(frame))
            }
            Ok(None) => Ok(None),
            // The capture may end a moment before the helper tells why.
            Err(end) if elevated.wait_secure(HELPER_NOTICE_TIMEOUT) => {
                tracing::info!(?end, "the capture ended on a covered desktop");
                self.end_capture();
                Ok(None)
            }
            Err(end) => Err(end),
        }
    }
}

/// Puts a picture from the helper where the encoder takes it from.
fn upload(gpu: &GpuDevice, picture: &Picture) -> AppResult<LatestFrame> {
    let texture = create_target(gpu, picture.width, picture.height)?;
    // SAFETY: the picture has width × height pixels of 4 bytes (checked on receipt).
    unsafe {
        gpu.context.UpdateSubresource(&texture, 0, None, picture.bgra.as_ptr().cast(), picture.width * 4, 0);
    }
    Ok(LatestFrame {
        texture,
        width: picture.width,
        height: picture.height,
        seq: picture.seq,
        captured_at: Instant::now(),
    })
}

/// Captures and encodes one monitor until it is told to stop or switch.
fn share(
    run: &Run<'_>,
    monitor: &MonitorInfo,
    sink: &mut impl MediaSink,
    process: &mut ProcessMonitor,
    delivered: &mut bool,
) -> AppResult<Next> {
    let Run {
        config,
        control,
        gpu,
        epoch,
    } = *run;
    config.elevated.show(&monitor.id);
    let mut source = Source::start(run, monitor)?;

    let mut chain: Option<EncodeChain> = None;
    let mut last_frame: Option<LatestFrame> = None;
    let mut last_submit = Instant::now();
    let mut window = StatsWindow::new(source.published());
    let started = Instant::now();

    loop {
        if control.stop.load(Ordering::Relaxed) {
            return Ok(Next::End(EndReason::Stopped));
        }
        if let Some(id) = control.take_switch(&monitor.id) {
            return Ok(Next::Switch(id));
        }

        if let Some(c) = chain.as_mut() {
            let bitrate = control.bitrate.swap(0, Ordering::Relaxed);
            if bitrate > 0 {
                c.encoder.set_bitrate(bitrate);
            }
            let frames = c.encoder.poll()?;
            if !deliver(c, frames, sink, monitor, gpu, &mut window) {
                return Ok(Next::End(EndReason::SinkClosed));
            }
            *delivered |= c.announced;
        }

        let ready = chain.as_mut().is_none_or(|c| c.encoder.ready_for_input());
        if !ready {
            std::thread::sleep(Duration::from_millis(1));
        } else {
            match source.next(Duration::from_millis(4)) {
                Err(CaptureEnd::MonitorDisconnected) => return Ok(Next::End(EndReason::MonitorDisconnected)),
                Err(CaptureEnd::Failed(e)) => return Err(AppError::Platform(e)),
                Ok(Some(frame)) => {
                    let force_key = control.keyframe.swap(false, Ordering::Relaxed);
                    submit(
                        &mut chain,
                        &frame,
                        frame.captured_at,
                        force_key,
                        config,
                        gpu,
                        epoch,
                    )?;
                    last_submit = Instant::now();
                    last_frame = Some(frame);
                }
                Ok(None) => {
                    let wants_key = control.keyframe.load(Ordering::Relaxed);
                    if let Some(frame) = &last_frame
                        && (wants_key || last_submit.elapsed() >= IDLE_REFRESH)
                    {
                        control.keyframe.store(false, Ordering::Relaxed);
                        submit(
                            &mut chain,
                            frame,
                            Instant::now(),
                            wants_key,
                            config,
                            gpu,
                            epoch,
                        )?;
                        last_submit = Instant::now();
                    } else if last_frame.is_none() && started.elapsed() > FIRST_FRAME_TIMEOUT {
                        return Err(AppError::Platform(
                            "The display produced no picture. Is it switched on?".into(),
                        ));
                    }
                }
            }
            if let Some(c) = chain.as_mut() {
                let frames = c.encoder.poll()?;
                if !deliver(c, frames, sink, monitor, gpu, &mut window) {
                    return Ok(Next::End(EndReason::SinkClosed));
                }
                *delivered |= c.announced;
            }
        }

        if window.elapsed() >= Duration::from_secs(1) {
            let size = chain
                .as_ref()
                .map(|c| c.converter.out_size)
                .unwrap_or((0, 0));
            let target = chain
                .as_ref()
                .map(|c| c.encoder.config.bitrate_bps)
                .unwrap_or(0);
            let mut snapshot = window.snapshot(source.published(), size, target);
            let (cpu, memory) = process.sample();
            snapshot.cpu_percent = cpu;
            snapshot.memory_mb = memory;
            sink.on_stats(&snapshot);
            window = StatsWindow::new(source.published());
        }
    }
}

fn submit(
    chain: &mut Option<EncodeChain>,
    frame: &LatestFrame,
    captured_at: Instant,
    force_key: bool,
    config: &PipelineConfig,
    gpu: &GpuDevice,
    epoch: Instant,
) -> AppResult<()> {
    let size = (frame.width, frame.height);
    if chain.as_ref().is_none_or(|c| c.source_size != size) {
        // Release the old encoder before creating a new one (hardware sessions are limited).
        *chain = None;
        *chain = Some(build_chain(size, config, gpu, epoch)?);
    }
    let Some(c) = chain.as_mut() else {
        return Ok(());
    };
    // Asynchronous encoders accept input only after signalling METransformNeedInput;
    // a freshly created one needs a moment before the first request arrives.
    let deadline = Instant::now() + ENCODER_READY_TIMEOUT;
    while !c.encoder.ready_for_input() {
        let frames = c.encoder.poll()?;
        c.pending.extend(frames);
        if Instant::now() >= deadline {
            tracing::debug!("encoder not ready; frame skipped");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let nv12 = c
        .converter
        .convert(&frame.texture)
        .context("convert to NV12")?;
    // The very first frame of a chain must be a keyframe.
    let keyframe = force_key || !c.announced;
    let frames = c
        .encoder
        .encode(&nv12, captured_at, keyframe)
        .context("encode")?;
    c.pending.extend(frames);
    Ok(())
}

fn build_chain(
    source: (u32, u32),
    config: &PipelineConfig,
    gpu: &GpuDevice,
    epoch: Instant,
) -> AppResult<EncodeChain> {
    let fps = config.fps;
    let make_config = |(w, h): (u32, u32)| EncoderConfig {
        width: w,
        height: h,
        fps,
        bitrate_bps: target_bitrate(w, h, fps, config.quality),
        gop: fps.saturating_mul(5).max(30),
    };

    let force_software = std::env::var_os(FORCE_SOFTWARE_ENV).is_some_and(|v| v == "1");
    if !force_software {
        let hw_size = fit_even(source.0, source.1, MAX_HW.0, MAX_HW.1);
        if let Some(encoder) = MfH264Encoder::new_hardware(gpu, make_config(hw_size), epoch)? {
            let converter = Nv12Converter::new(gpu, source, hw_size, fps, NV12_RING)?;
            return Ok(EncodeChain {
                converter,
                encoder,
                source_size: source,
                announced: false,
                pending: Vec::new(),
            });
        }
        tracing::warn!("no usable hardware H.264 encoder; falling back to software encoding");
    } else {
        tracing::warn!("{FORCE_SOFTWARE_ENV}=1: using the software encoder");
    }
    let sw_size = fit_even(source.0, source.1, MAX_SW.0, MAX_SW.1);
    let encoder = MfH264Encoder::new_software(gpu, make_config(sw_size), epoch)?;
    let converter = Nv12Converter::new(gpu, source, sw_size, fps, NV12_RING)?;
    Ok(EncodeChain {
        converter,
        encoder,
        source_size: source,
        announced: false,
        pending: Vec::new(),
    })
}

/// Sends frames to the sink, announcing the stream before its first keyframe.
/// Returns `false` when the sink asked to stop.
fn deliver(
    chain: &mut EncodeChain,
    frames: Vec<EncodedFrame>,
    sink: &mut impl MediaSink,
    monitor: &MonitorInfo,
    gpu: &GpuDevice,
    window: &mut StatsWindow,
) -> bool {
    let mut all = std::mem::take(&mut chain.pending);
    all.extend(frames);

    for frame in all {
        if !chain.announced {
            let Some(codec) = h264::find_sps(&frame.data).and_then(h264::codec_string) else {
                // Not decodable without parameter sets; wait for the first keyframe.
                continue;
            };
            let info = StreamInfo {
                codec,
                width: chain.converter.out_size.0,
                height: chain.converter.out_size.1,
                fps: chain.encoder.config.fps,
                bitrate_bps: chain.encoder.config.bitrate_bps,
                encoder: chain.encoder.info.clone(),
                monitor: monitor.clone(),
                gpu: gpu.adapter_name.clone(),
            };
            tracing::info!(codec = %info.codec, width = info.width, height = info.height, encoder = %info.encoder.name, "stream started");
            if !sink.on_stream(&info) {
                return false;
            }
            chain.announced = true;
        }
        window.record(&frame);
        if !sink.on_frame(&frame) {
            return false;
        }
    }
    true
}
