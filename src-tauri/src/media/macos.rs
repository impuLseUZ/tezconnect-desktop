//! macOS implementation of the media pipeline thread: ScreenCaptureKit delivers NV12
//! frames already scaled to the stream size, VideoToolbox encodes them.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::stats::{ProcessMonitor, StatsWindow};
use super::{EndReason, MediaSink, Next, PipelineConfig, PipelineControl, StreamInfo, follow_monitor};
use crate::capture::macos::{CaptureEnd, LatestFrame, ScreenCapture, monitors, pixel_size};
use crate::capture::MonitorInfo;
use crate::encoder::macos::VtH264Encoder;
use crate::encoder::{EncodedFrame, EncoderConfig, fit_even, h264, target_bitrate};
use crate::error::{AppError, AppResult};

/// Largest frame for the hardware encoder (H.264 level 5.1 limit), as on Windows.
const MAX_SIZE: (u32, u32) = (4096, 2304);
/// How long the screen may stay unchanged before the last frame is re-sent, so a
/// viewer that joins or recovers still gets a picture.
const IDLE_REFRESH: Duration = Duration::from_secs(1);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);

pub fn run(config: PipelineConfig, mut sink: impl MediaSink, control: std::sync::Arc<PipelineControl>) {
    let reason = match run_inner(&config, &mut sink, &control) {
        Ok(reason) => reason,
        Err(e) => {
            tracing::error!("media pipeline failed: {e}");
            EndReason::Error(e.to_string())
        }
    };
    tracing::info!(?reason, "media pipeline ended");
    sink.on_ended(&reason);
}

struct Chain {
    encoder: VtH264Encoder,
    size: (u32, u32),
    announced: bool,
}

fn run_inner(
    config: &PipelineConfig,
    sink: &mut impl MediaSink,
    control: &PipelineControl,
) -> AppResult<EndReason> {
    let run = Run {
        config,
        control,
        gpu: gpu_name(),
        epoch: Instant::now(),
    };
    let mut process = ProcessMonitor::new();
    follow_monitor(config.monitor_id.clone(), monitors, |monitor, delivered| {
        share(&run, monitor, sink, &mut process, delivered)
    })
}

/// What stays the same when another display is shared.
struct Run<'a> {
    config: &'a PipelineConfig,
    control: &'a PipelineControl,
    gpu: String,
    /// Frame times count from here, so they keep growing across displays.
    epoch: Instant,
}

/// Captures and encodes one display until it is told to stop or switch.
fn share(
    run: &Run<'_>,
    monitor: &MonitorInfo,
    sink: &mut impl MediaSink,
    process: &mut ProcessMonitor,
    delivered: &mut bool,
) -> AppResult<Next> {
    let (config, control, epoch) = (run.config, run.control, run.epoch);
    let (pixel_w, pixel_h) = pixel_size(monitor);
    let (width, height) = fit_even(pixel_w, pixel_h, MAX_SIZE.0, MAX_SIZE.1);
    let capture = ScreenCapture::start(monitor, width, height, config.fps)?;

    let mut chain: Option<Chain> = None;
    let mut last_frame: Option<LatestFrame> = None;
    let mut last_seq = 0u64;
    let mut last_submit = Instant::now();
    let mut window = StatsWindow::new(capture.slot.published());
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
        }

        match capture.slot.wait_newer(last_seq, Duration::from_millis(4)) {
            Err(CaptureEnd::MonitorDisconnected) => return Ok(Next::End(EndReason::MonitorDisconnected)),
            Err(CaptureEnd::Failed(e)) => return Err(AppError::Platform(e)),
            Ok(Some(frame)) => {
                last_seq = frame.seq;
                let force_key = control.keyframe.swap(false, Ordering::Relaxed);
                submit(&mut chain, &frame, frame.captured_at, force_key, config, epoch)?;
                last_submit = Instant::now();
                last_frame = Some(frame);
            }
            Ok(None) => {
                let wants_key = control.keyframe.load(Ordering::Relaxed);
                if let Some(frame) = &last_frame
                    && (wants_key || last_submit.elapsed() >= IDLE_REFRESH)
                {
                    control.keyframe.store(false, Ordering::Relaxed);
                    submit(&mut chain, frame, Instant::now(), wants_key, config, epoch)?;
                    last_submit = Instant::now();
                } else if last_frame.is_none() && started.elapsed() > FIRST_FRAME_TIMEOUT {
                    return Err(AppError::Platform(
                        "The display produced no picture. Is Screen Recording allowed for Tez Connect?"
                            .into(),
                    ));
                }
            }
        }

        if let Some(c) = chain.as_mut() {
            let frames = c.encoder.poll();
            if !deliver(c, frames, sink, monitor, &run.gpu, &mut window) {
                return Ok(Next::End(EndReason::SinkClosed));
            }
            *delivered |= c.announced;
        }

        if window.elapsed() >= Duration::from_secs(1) {
            let size = chain.as_ref().map(|c| c.size).unwrap_or((0, 0));
            let target = chain
                .as_ref()
                .map(|c| c.encoder.config.bitrate_bps)
                .unwrap_or(0);
            let mut snapshot = window.snapshot(capture.slot.published(), size, target);
            let (cpu, memory) = process.sample();
            snapshot.cpu_percent = cpu;
            snapshot.memory_mb = memory;
            sink.on_stats(&snapshot);
            window = StatsWindow::new(capture.slot.published());
        }
    }
}

fn submit(
    chain: &mut Option<Chain>,
    frame: &LatestFrame,
    captured_at: Instant,
    force_key: bool,
    config: &PipelineConfig,
    epoch: Instant,
) -> AppResult<()> {
    let size = (frame.width & !1, frame.height & !1);
    if chain.as_ref().is_none_or(|c| c.size != size) {
        // Release the old session before creating a new one.
        *chain = None;
        let fps = config.fps;
        let encoder = VtH264Encoder::new(
            EncoderConfig {
                width: size.0,
                height: size.1,
                fps,
                bitrate_bps: target_bitrate(size.0, size.1, fps, config.quality),
                gop: fps.saturating_mul(5).max(30),
            },
            epoch,
        )?;
        *chain = Some(Chain {
            encoder,
            size,
            announced: false,
        });
    }
    let Some(c) = chain.as_mut() else {
        return Ok(());
    };
    // The very first frame of a chain must be a keyframe.
    let keyframe = force_key || !c.announced;
    c.encoder.encode(&frame.buffer.0, captured_at, keyframe)
}

/// Sends frames to the sink, announcing the stream before its first keyframe.
/// Returns `false` when the sink asked to stop.
fn deliver(
    chain: &mut Chain,
    frames: Vec<EncodedFrame>,
    sink: &mut impl MediaSink,
    monitor: &MonitorInfo,
    gpu: &str,
    window: &mut StatsWindow,
) -> bool {
    for frame in frames {
        if !chain.announced {
            let Some(codec) = h264::find_sps(&frame.data).and_then(h264::codec_string) else {
                // Not decodable without parameter sets; wait for the first keyframe.
                continue;
            };
            let info = StreamInfo {
                codec,
                width: chain.size.0,
                height: chain.size.1,
                fps: chain.encoder.config.fps,
                bitrate_bps: chain.encoder.config.bitrate_bps,
                encoder: chain.encoder.info.clone(),
                monitor: monitor.clone(),
                gpu: gpu.to_owned(),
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

/// The chip name ("Apple M2"); the GPU is part of it on Apple silicon.
fn gpu_name() -> String {
    let mut system = sysinfo::System::new();
    system.refresh_cpu_all();
    system
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_owned())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "Mac".into())
}
