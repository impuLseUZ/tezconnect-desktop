//! Linux implementation of the media pipeline thread: the screen's pixels are converted
//! and encoded on the CPU, one frame after the other.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::stats::{ProcessMonitor, StatsWindow};
use super::{EndReason, MediaSink, Next, PipelineConfig, PipelineControl, StreamInfo, follow_monitor};
use crate::capture::i420::I420;
use crate::capture::x11::{X11Capture, monitors};
use crate::capture::{CaptureEnd, MonitorInfo};
use crate::encoder::openh264::{MAX_SIDES, SoftwareEncoder};
use crate::encoder::{EncodedFrame, EncoderConfig, fit_even, h264, target_bitrate};
use crate::error::{AppError, AppResult};

/// How long the screen may stay unchanged before the last picture is sent again, so a
/// viewer that joins or recovers still gets one.
const IDLE_REFRESH: Duration = Duration::from_secs(1);

pub fn run(config: PipelineConfig, mut sink: impl MediaSink, control: Arc<PipelineControl>) {
    let run = Run { config, control, cpu: cpu_name(), epoch: Instant::now() };
    let mut process = ProcessMonitor::new();
    let result = follow_monitor(run.config.monitor_id.clone(), monitors, |monitor, delivered| {
        share(&run, monitor, &mut sink, &mut process, delivered)
    });
    let reason = result.unwrap_or_else(|e| {
        tracing::error!("media pipeline failed: {e}");
        EndReason::Error(e.to_string())
    });
    tracing::info!(?reason, "media pipeline ended");
    sink.on_ended(&reason);
}

/// What stays the same when another monitor is shared.
struct Run {
    config: PipelineConfig,
    control: Arc<PipelineControl>,
    cpu: String,
    /// Frame times count from here, so they keep growing across monitors.
    epoch: Instant,
}

/// Captures and encodes one monitor until it is told to stop or switch.
fn share(
    run: &Run,
    monitor: &MonitorInfo,
    sink: &mut impl MediaSink,
    process: &mut ProcessMonitor,
    delivered: &mut bool,
) -> AppResult<Next> {
    let (config, control) = (&run.config, &*run.control);
    let (width, height) = stream_size(monitor);
    let mut capture = X11Capture::start(monitor, config.fps)?;
    let mut encoder = SoftwareEncoder::new(
        EncoderConfig {
            width,
            height,
            fps: config.fps,
            bitrate_bps: target_bitrate(width, height, config.fps, config.quality),
            gop: config.fps.saturating_mul(5).max(30),
        },
        run.epoch,
    )?;
    let mut picture = I420::new(width as usize, height as usize);
    let mut captured = 0u64;
    let mut window = StatsWindow::new(captured);
    let mut sent_at = Instant::now();
    // The last picture is still to be sent: the encoder made nothing of it.
    let mut owed = false;

    loop {
        if control.stop.load(Ordering::Relaxed) {
            return Ok(Next::End(EndReason::Stopped));
        }
        if let Some(id) = control.take_switch(&monitor.id) {
            return Ok(Next::Switch(id));
        }
        let bitrate = control.bitrate.swap(0, Ordering::Relaxed);
        if bitrate > 0 {
            encoder.set_bitrate(bitrate);
        }

        let changed = match capture.next(&mut picture) {
            Ok(changed) => changed,
            // Moved or resized: the same monitor again, from the start.
            Err(CaptureEnd::Changed) => return Ok(Next::Switch(monitor.id.clone())),
            Err(CaptureEnd::MonitorDisconnected) => return Ok(Next::End(EndReason::MonitorDisconnected)),
            Err(CaptureEnd::Failed(e)) => return Err(AppError::Platform(e)),
        };
        captured += u64::from(changed);
        let keyframe = control.keyframe.swap(false, Ordering::Relaxed);
        if (changed || owed || keyframe || sent_at.elapsed() >= IDLE_REFRESH) && captured > 0 {
            let frame = encoder.encode(&picture, Instant::now(), keyframe || !*delivered)?;
            owed = frame.is_none();
            if let Some(frame) = frame {
                sent_at = Instant::now();
                if !deliver(&frame, &encoder, sink, monitor, &run.cpu, delivered) {
                    return Ok(Next::End(EndReason::SinkClosed));
                }
                window.record(&frame);
            }
        }

        if window.elapsed() >= Duration::from_secs(1) {
            let mut snapshot = window.snapshot(captured, (width, height), encoder.config.bitrate_bps);
            (snapshot.cpu_percent, snapshot.memory_mb) = process.sample();
            sink.on_stats(&snapshot);
            window = StatsWindow::new(captured);
        }
    }
}

/// The monitor's size, made smaller if the encoder does not take it.
fn stream_size(monitor: &MonitorInfo) -> (u32, u32) {
    let (long, short) = MAX_SIDES;
    let (max_w, max_h) = if monitor.width >= monitor.height { (long, short) } else { (short, long) };
    fit_even(monitor.width, monitor.height, max_w, max_h)
}

/// Hands a frame to the sink, announcing the stream before its first one. Returns
/// `false` when the sink asked to stop.
fn deliver(
    frame: &EncodedFrame,
    encoder: &SoftwareEncoder,
    sink: &mut impl MediaSink,
    monitor: &MonitorInfo,
    cpu: &str,
    announced: &mut bool,
) -> bool {
    if !*announced {
        let Some(codec) = h264::find_sps(&frame.data).and_then(h264::codec_string) else {
            // Not decodable without parameter sets; wait for the first keyframe.
            return true;
        };
        let info = StreamInfo {
            codec,
            width: encoder.config.width,
            height: encoder.config.height,
            fps: encoder.config.fps,
            bitrate_bps: encoder.config.bitrate_bps,
            encoder: encoder.info.clone(),
            monitor: monitor.clone(),
            gpu: cpu.to_owned(),
        };
        tracing::info!(codec = %info.codec, width = info.width, height = info.height, encoder = %info.encoder.name, "stream started");
        if !sink.on_stream(&info) {
            return false;
        }
        *announced = true;
    }
    sink.on_frame(frame)
}

/// Pictures are made on the processor here, so that is what the statistics name.
fn cpu_name() -> String {
    let mut system = sysinfo::System::new();
    system.refresh_cpu_all();
    system
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_owned())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "CPU".into())
}
