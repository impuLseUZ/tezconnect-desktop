//! Pictures of a Wayland screen, which the desktop hands over through PipeWire. A thread
//! of its own receives and converts them; the pipeline takes the newest one.

use std::os::fd::OwnedFd;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamState};
use spa::buffer::ChunkFlags;
use spa::param::ParamType;
use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use spa::param::video::{VideoFormat, VideoInfoRaw};
use spa::pod::{ChoiceValue, Object, Pod, Property, Value, object, property};
use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Rectangle, SpaTypes};

use super::CaptureEnd;
use super::i420::{I420, Pixels};
use crate::error::{AppError, AppResult};

/// How long the first picture may take.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// Fits the encoder's limits: gives the size of the stream for a screen of this size.
pub type FitSize = fn(u32, u32) -> (u32, u32);

pub struct PipeWireCapture {
    shared: Arc<Shared>,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
    /// The size of the screen's own pictures.
    pub size: (u32, u32),
    interval: Duration,
    due: Instant,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    news: Condvar,
}

#[derive(Default)]
struct Slot {
    /// The newest picture and the size it had before it was fitted.
    picture: Option<(I420, (u32, u32))>,
    fresh: bool,
    end: Option<CaptureEnd>,
}

impl PipeWireCapture {
    /// Receives the pictures of `node` over `remote`; returns when the first one is here.
    pub fn start(remote: OwnedFd, node: u32, fps: u32, fit: FitSize) -> AppResult<Self> {
        let shared = Arc::new(Shared::default());
        let (quit, quit_rx) = pw::channel::channel();
        let thread = std::thread::Builder::new().name("pipewire".into()).spawn({
            let shared = Arc::clone(&shared);
            move || {
                if let Err(e) = receive(remote, node, fps, fit, &shared, quit_rx) {
                    shared.finish(CaptureEnd::Failed(format!("PipeWire: {e}")));
                }
            }
        })?;
        let mut capture = Self {
            shared,
            quit,
            thread: Some(thread),
            size: (0, 0),
            interval: Duration::from_secs(1) / fps.max(1),
            due: Instant::now(),
        };
        capture.size = capture.first_size()?;
        Ok(capture)
    }

    fn first_size(&self) -> AppResult<(u32, u32)> {
        let (slot, _) = self
            .shared
            .news
            .wait_timeout_while(self.shared.lock(), START_TIMEOUT, |s| s.picture.is_none() && s.end.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        match (&slot.picture, &slot.end) {
            (Some((_, size)), _) => Ok(*size),
            (None, Some(CaptureEnd::Failed(e))) => Err(AppError::Platform(e.clone())),
            (None, _) => Err(AppError::Platform("the desktop sent no picture of its screen".into())),
        }
    }

    /// Waits for the next frame's time and at most one frame longer; true when there is a
    /// new picture, now in `picture`.
    pub fn next(&mut self, picture: &mut I420) -> Result<bool, CaptureEnd> {
        let now = Instant::now();
        std::thread::sleep(self.due.saturating_duration_since(now));
        let (mut slot, _) = self
            .shared
            .news
            .wait_timeout_while(self.shared.lock(), self.interval, |s| !s.fresh && s.end.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        self.due = (self.due + self.interval).max(Instant::now());
        if let Some(end) = &slot.end {
            return Err(end.clone());
        }
        if !std::mem::take(&mut slot.fresh) {
            return Ok(false);
        }
        let Some((newest, size)) = &mut slot.picture else { return Ok(false) };
        if *size != self.size {
            return Err(CaptureEnd::Changed);
        }
        std::mem::swap(newest, picture);
        Ok(true)
    }
}

impl Drop for PipeWireCapture {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finish(&self, end: CaptureEnd) {
        self.lock().end.get_or_insert(end);
        self.news.notify_all();
    }

    /// Takes a picture over; `spare` becomes one to draw the next into.
    fn show(&self, spare: &mut I420, size: (u32, u32)) {
        let mut slot = self.lock();
        let last = slot.picture.replace((std::mem::replace(spare, I420::new(0, 0)), size));
        if let Some((last, _)) = last {
            *spare = last;
        }
        slot.fresh = true;
        drop(slot);
        self.news.notify_all();
    }
}

/// What the stream's callbacks work with.
struct Receiver {
    shared: Arc<Shared>,
    format: VideoInfoRaw,
    fit: FitSize,
    spare: I420,
}

fn receive(
    remote: OwnedFd,
    node: u32,
    fps: u32,
    fit: FitSize,
    shared: &Arc<Shared>,
    quit: pw::channel::Receiver<()>,
) -> Result<(), pw::Error> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.clone();
        move |()| main_loop.quit()
    });
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(remote, None)?;
    let stream = pw::stream::StreamBox::new(
        &core,
        "Tez Connect",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let receiver = Receiver { shared: Arc::clone(shared), format: VideoInfoRaw::default(), fit, spare: I420::new(0, 0) };
    let _listener = stream
        .add_local_listener_with_user_data(receiver)
        .state_changed(|_, receiver, old, new| {
            tracing::debug!(?old, ?new, "PipeWire stream");
            match new {
                StreamState::Error(e) => {
                    tracing::warn!("PipeWire: {e}");
                    // Once it ran, this is how a stream learns that its screen is gone.
                    receiver.shared.finish(match old {
                        StreamState::Paused | StreamState::Streaming => CaptureEnd::MonitorDisconnected,
                        _ => CaptureEnd::Failed(format!("PipeWire: {e}")),
                    });
                }
                StreamState::Unconnected => receiver.shared.finish(CaptureEnd::MonitorDisconnected),
                _ => {}
            }
        })
        .param_changed(|stream, receiver, id, param| {
            let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) else { return };
            if let Err(e) = receiver.format.parse(param) {
                tracing::warn!("PipeWire sent a format that cannot be read: {e}");
                return;
            }
            let size = receiver.format.size();
            tracing::info!(width = size.width, height = size.height, format = ?receiver.format.format(), "PipeWire format");
            let buffers = pod(memory_buffers());
            if let Some(buffers) = Pod::from_bytes(&buffers)
                && let Err(e) = stream.update_params(&mut [buffers])
            {
                tracing::warn!("PipeWire: {e}");
            }
        })
        .process(|stream, receiver| {
            // Only the newest picture counts.
            let mut newest = None;
            while let Some(buffer) = stream.dequeue_buffer() {
                newest = Some(buffer);
            }
            if let Some(data) = newest.as_mut().and_then(|b| b.datas_mut().first_mut()) {
                receiver.take(data);
            }
        })
        .register()?;

    let format = pod(wanted_format(fps));
    let format = Pod::from_bytes(&format).ok_or(pw::Error::CreationFailed)?;
    stream.connect(
        Direction::Input,
        Some(node),
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut [format],
    )?;
    main_loop.run();
    Ok(())
}

impl Receiver {
    fn take(&mut self, data: &mut spa::buffer::Data) {
        let chunk = data.chunk();
        // Sent when only something beside the picture changed.
        if chunk.size() == 0 || chunk.flags().contains(ChunkFlags::CORRUPTED) {
            return;
        }
        let (offset, stride) = (chunk.offset() as usize, chunk.stride());
        let Rectangle { width, height } = self.format.size();
        let (w, h) = (width as usize, height as usize);
        let stride = usize::try_from(stride).ok().filter(|&s| s > 0).unwrap_or(w * 4);
        let Some(pixels) = data.data().and_then(|all| all.get(offset..)) else { return };
        if w == 0 || h == 0 || stride < w * 4 || pixels.len() < stride * (h - 1) + w * 4 {
            tracing::debug!(w, h, stride, len = pixels.len(), "a picture that is not whole");
            return;
        }
        let red_first = matches!(self.format.format(), VideoFormat::RGBx | VideoFormat::RGBA);
        let (to_w, to_h) = (self.fit)(width, height);
        if (self.spare.width, self.spare.height) != (to_w as usize, to_h as usize) {
            self.spare = I420::new(to_w as usize, to_h as usize);
        }
        self.spare.fill(&Pixels { data: pixels, stride, width: w, height: h, red_first });
        self.shared.show(&mut self.spare, (width, height));
    }
}

/// Four-byte pixels of any size, as often as the screen changes up to `fps`.
fn wanted_format(fps: u32) -> Object {
    let rate = |num| Fraction { num, denom: 1 };
    object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        property!(FormatProperties::MediaType, Id, MediaType::Video),
        property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
        ),
        property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle { width: 1920, height: 1080 },
            Rectangle { width: 1, height: 1 },
            Rectangle { width: 16384, height: 16384 }
        ),
        property!(FormatProperties::VideoFramerate, Choice, Range, Fraction, rate(0), rate(0), rate(fps)),
        property!(FormatProperties::VideoMaxFramerate, Choice, Range, Fraction, rate(fps), rate(1), rate(fps)),
    )
}

/// Buffers in ordinary memory: ones on the graphics card could not be read directly.
fn memory_buffers() -> Object {
    let kinds = (1 << spa::sys::SPA_DATA_MemPtr) | (1 << spa::sys::SPA_DATA_MemFd);
    let kinds = Choice(ChoiceFlags::empty(), ChoiceEnum::Flags { default: kinds, flags: vec![] });
    Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![Property::new(spa::sys::SPA_PARAM_BUFFERS_dataType, Value::Choice(ChoiceValue::Int(kinds)))],
    }
}

fn pod(object: Object) -> Vec<u8> {
    let out = std::io::Cursor::new(Vec::new());
    match spa::pod::serialize::PodSerializer::serialize(out, &Value::Object(object)) {
        Ok((out, _)) => out.into_inner(),
        Err(e) => {
            tracing::warn!("PipeWire parameters: {e:?}");
            Vec::new()
        }
    }
}
