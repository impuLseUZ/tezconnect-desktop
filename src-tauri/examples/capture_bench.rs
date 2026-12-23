//! Screen capture + H.264 encoding benchmark (Windows).
//!
//! Runs the same media pipeline the app uses and prints per-second statistics and a
//! summary. Use it to measure FPS, latency, bitrate, CPU and memory on real hardware.
//!
//! ```text
//! cargo run --release --example capture_bench -- [--seconds 20] [--fps 30]
//!     [--quality auto|speed|balanced|quality] [--monitor "\\.\DISPLAY1"] [--out D:\path\capture.h264]
//! ```
//! `--restarts N` instead starts and stops the pipeline N times, as sessions do, to
//! check that ending a session never takes the program down.
//! `--switches N` goes round all monitors N times within one pipeline (a single monitor is
//! started again each time).
//! `--out` writes the raw Annex-B stream (playable with `ffplay -f h264 file.h264` or VLC).
//! Nothing is written unless `--out` is given.

use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use nexdesk_lib::encoder::EncodedFrame;
use nexdesk_lib::media::{self, EndReason, MediaSink, PipelineConfig, PipelineStats, StreamInfo};
use nexdesk_lib::storage::settings::VideoQuality;

enum Msg {
    Stream(StreamInfo),
    Stats(PipelineStats),
    Frame(usize, bool),
    Ended(EndReason),
}

struct BenchSink {
    tx: mpsc::Sender<Msg>,
    out: Option<std::fs::File>,
}

impl MediaSink for BenchSink {
    fn on_stream(&mut self, info: &StreamInfo) -> bool {
        self.tx.send(Msg::Stream(info.clone())).is_ok()
    }
    fn on_frame(&mut self, frame: &EncodedFrame) -> bool {
        if let Some(out) = &mut self.out
            && let Err(e) = out.write_all(&frame.data)
        {
            eprintln!("cannot write output file: {e}");
            return false;
        }
        self.tx
            .send(Msg::Frame(frame.data.len(), frame.keyframe))
            .is_ok()
    }
    fn on_stats(&mut self, stats: &PipelineStats) {
        let _ = self.tx.send(Msg::Stats(stats.clone()));
    }
    fn on_ended(&mut self, reason: &EndReason) {
        let _ = self.tx.send(Msg::Ended(reason.clone()));
    }
}

struct Args {
    seconds: u64,
    fps: u32,
    quality: VideoQuality,
    monitor: Option<String>,
    out: Option<std::path::PathBuf>,
    restarts: u32,
    switches: u32,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        seconds: 20,
        fps: 30,
        quality: VideoQuality::Auto,
        monitor: None,
        out: None,
        restarts: 0,
        switches: 0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--seconds" => args.seconds = value()?.parse().map_err(|_| "invalid --seconds")?,
            "--fps" => args.fps = value()?.parse().map_err(|_| "invalid --fps")?,
            "--restarts" => args.restarts = value()?.parse().map_err(|_| "invalid --restarts")?,
            "--switches" => args.switches = value()?.parse().map_err(|_| "invalid --switches")?,
            "--monitor" => args.monitor = Some(value()?),
            "--out" => args.out = Some(value()?.into()),
            "--quality" => {
                args.quality = match value()?.as_str() {
                    "auto" => VideoQuality::Auto,
                    "speed" => VideoQuality::Speed,
                    "balanced" => VideoQuality::Balanced,
                    "quality" => VideoQuality::Quality,
                    other => return Err(format!("unknown quality {other}")),
                }
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if !(5..=60).contains(&args.fps) {
        return Err("--fps must be 5..60".into());
    }
    Ok(args)
}

/// Goes round all monitors within one pipeline and checks that each one's picture comes.
fn switch_many(args: &Args) -> Result<(), String> {
    let monitors = media::monitors().map_err(|e| e.to_string())?;
    if monitors.is_empty() {
        return Err("no monitors".into());
    }
    if monitors.len() == 1 {
        println!("one monitor only: each switch starts it again");
    }
    let (tx, rx) = mpsc::channel();
    let config = PipelineConfig {
        monitor_id: None,
        elevated: Default::default(),
        fps: args.fps,
        quality: args.quality,
    };
    let handle = media::start(config, BenchSink { tx, out: None }).map_err(|e| e.to_string())?;
    let mut slowest = Duration::ZERO;
    for round in 0..=args.switches {
        let wanted = &monitors[round as usize % monitors.len()];
        let asked = Instant::now();
        if round > 0 {
            // An unknown id means the primary monitor, but not "the one already shown".
            handle.set_monitor(if monitors.len() > 1 { wanted.id.clone() } else { format!("again {round}") });
        }
        let mut shown = false;
        loop {
            match rx.recv_timeout(Duration::from_secs(8)) {
                Ok(Msg::Stream(info)) => shown = info.monitor.id == wanted.id,
                Ok(Msg::Frame(..)) if shown => break,
                Ok(Msg::Ended(reason)) => return Err(format!("round {round}: ended early: {reason:?}")),
                Ok(_) => {}
                Err(e) => return Err(format!("round {round}: no picture from {}: {e}", wanted.id)),
            }
        }
        slowest = slowest.max(asked.elapsed());
        println!("round {round}: {} {}x{} after {} ms", wanted.id, wanted.width, wanted.height, asked.elapsed().as_millis());
    }
    handle.stop();
    println!("{} switches, slowest {} ms", args.switches, slowest.as_millis());
    Ok(())
}

/// Starts the pipeline, stops it while frames are still being encoded, and again.
fn restart_many(args: &Args) {
    let mut slowest = Duration::ZERO;
    for round in 1..=args.restarts {
        let (tx, rx) = mpsc::channel();
        let config = PipelineConfig {
            monitor_id: args.monitor.clone(),
            elevated: Default::default(),
            fps: args.fps,
            quality: args.quality,
        };
        let handle = match media::start(config, BenchSink { tx, out: None }) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("cannot start pipeline: {e}");
                std::process::exit(1);
            }
        };
        // Stop at a different moment of the encoder's work each time.
        let wanted = 1 + round % 7;
        let mut frames = 0;
        let mut encoder = String::new();
        let give_up = Instant::now() + Duration::from_secs(8);
        while frames < wanted {
            // A still screen gives one frame a second; a keyframe request gives one now.
            handle.request_keyframe();
            match rx.recv_timeout(Duration::from_millis(15)) {
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < give_up => {}
                Ok(Msg::Frame(..)) => frames += 1,
                Ok(Msg::Stream(info)) => encoder = info.encoder.name,
                Ok(Msg::Stats(_)) => {}
                Ok(Msg::Ended(reason)) => {
                    eprintln!("round {round}: ended early: {reason:?}");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("round {round}: no frames: {e}");
                    std::process::exit(1);
                }
            }
        }
        for step in 0..round % 5 {
            handle.request_keyframe();
            std::thread::sleep(Duration::from_millis(u64::from(3 + step * 7)));
        }
        let stopping = Instant::now();
        handle.stop();
        let took = stopping.elapsed();
        slowest = slowest.max(took);
        println!("round {round}: {frames} frames, {encoder}, stopped in {} ms", took.as_millis());
    }
    println!("{} restarts without a crash; slowest stop {} ms", args.restarts, slowest.as_millis());
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,nexdesk_lib=info")),
        )
        .init();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    #[cfg(windows)]
    // SAFETY: process-wide DPI awareness, set before any window/monitor query. Matches
    // what the Tauri app does, so monitor sizes are physical pixels.
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    #[cfg(windows)]
    // SAFETY: the app's main thread runs in a single-threaded COM apartment (the window
    // needs it), so the pipeline thread is tested next to one here as well.
    unsafe {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    match media::monitors() {
        Ok(list) => {
            println!("Displays:");
            for m in &list {
                println!(
                    "  {:<14} {}x{} at ({},{}) scale {:.2}{}",
                    m.id,
                    m.width,
                    m.height,
                    m.x,
                    m.y,
                    m.scale,
                    if m.is_primary { "  [primary]" } else { "" }
                );
            }
        }
        Err(e) => {
            eprintln!("cannot list displays: {e}");
            std::process::exit(1);
        }
    }

    if args.switches > 0 {
        if let Err(e) = switch_many(&args) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    if args.restarts > 0 {
        restart_many(&args);
        return;
    }

    let out = match &args.out {
        Some(path) => match std::fs::File::create(path) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("cannot create {}: {e}", path.display());
                std::process::exit(1);
            }
        },
        None => None,
    };

    let (tx, rx) = mpsc::channel();
    let config = PipelineConfig {
        monitor_id: args.monitor.clone(),
        elevated: Default::default(),
        fps: args.fps,
        quality: args.quality,
    };
    let handle = match media::start(config, BenchSink { tx, out }) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("cannot start pipeline: {e}");
            std::process::exit(1);
        }
    };

    let deadline = Instant::now() + Duration::from_secs(args.seconds);
    let mut snapshots: Vec<PipelineStats> = Vec::new();
    let (mut frames, mut bytes, mut keyframes) = (0u64, 0u64, 0u64);
    let mut ended = None;
    println!("\n  sec  cap_fps  enc_fps  kbit/s  lat_avg  lat_max  cpu%   mem_MB");
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Msg::Stream(info)) => println!(
                "Stream: {} {}x{} @{} fps, target {} kbit/s, encoder \"{}\" ({}), GPU {}",
                info.codec,
                info.width,
                info.height,
                info.fps,
                info.bitrate_bps / 1000,
                info.encoder.name,
                if info.encoder.hardware {
                    "hardware"
                } else {
                    "software"
                },
                info.gpu
            ),
            Ok(Msg::Stats(s)) => {
                println!(
                    "  {:>3}  {:>7.1}  {:>7.1}  {:>6}  {:>6.1}ms {:>6.1}ms {:>5.1}  {:>6}",
                    snapshots.len() + 1,
                    s.capture_fps,
                    s.encode_fps,
                    s.bitrate_kbps,
                    s.latency_avg_ms,
                    s.latency_max_ms,
                    s.cpu_percent,
                    s.memory_mb
                );
                snapshots.push(s);
            }
            Ok(Msg::Frame(len, key)) => {
                frames += 1;
                bytes += len as u64;
                keyframes += u64::from(key);
            }
            Ok(Msg::Ended(reason)) => {
                ended = Some(reason);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    handle.stop();

    // Skip the first second (encoder warm-up) in averages.
    let steady: Vec<&PipelineStats> = snapshots.iter().skip(1).collect();
    let avg = |f: fn(&PipelineStats) -> f32| {
        if steady.is_empty() {
            0.0
        } else {
            steady.iter().map(|s| f(s)).sum::<f32>() / steady.len() as f32
        }
    };
    println!("\nSummary ({} s):", args.seconds);
    println!(
        "  frames encoded   {frames} ({keyframes} keyframes), {:.1} MB",
        bytes as f64 / 1e6
    );
    println!("  capture FPS      {:.1}", avg(|s| s.capture_fps));
    println!("  encode FPS       {:.1}", avg(|s| s.encode_fps));
    println!(
        "  bitrate          {:.0} kbit/s",
        avg(|s| s.bitrate_kbps as f32)
    );
    println!(
        "  latency avg      {:.1} ms (capture → encoded)",
        avg(|s| s.latency_avg_ms)
    );
    println!(
        "  latency max      {:.1} ms",
        steady
            .iter()
            .map(|s| s.latency_max_ms)
            .fold(0.0f32, f32::max)
    );
    println!(
        "  process CPU      {:.1} % of all cores",
        avg(|s| s.cpu_percent)
    );
    if let (Some(first), Some(last)) = (steady.first(), steady.last()) {
        println!(
            "  memory           {} MB → {} MB",
            first.memory_mb, last.memory_mb
        );
    }
    if let Some(reason) = ended {
        println!("  ended early: {reason:?}");
        std::process::exit(1);
    }
}
