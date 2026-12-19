//! macOS screen capture with ScreenCaptureKit (macOS 12.3+).
//!
//! The stream scales the display to the encoder's size and delivers NV12
//! (`420v`) pixel buffers, which VideoToolbox encodes without a copy. Frames arrive on
//! a dispatch queue; the newest one waits in a [`FrameSlot`] for the pipeline thread,
//! older ones are dropped, as on Windows.
//!
//! Displays are listed with Core Graphics, which needs no permission. Their rectangles
//! are in points (the global display space `CGEvent` uses), so the input mapping lines
//! up with the mouse; `scale` is pixels per point.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFDictionary, CFNumber, CFNumberType, CFRetained};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin,
    CGDisplayIsMain, CGDisplayMode,
    CGGetActiveDisplayList,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};

use super::MonitorInfo;
use crate::error::{AppError, AppResult};

/// How long macOS may take to list shareable content or start the stream.
const START_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// Buffers ScreenCaptureKit may hand out before reusing them. The pipeline holds the
/// newest one and the encoder a few more, so the default of 3 would stall the stream.
const QUEUE_DEPTH: isize = 8;
/// `SCFrameStatusComplete`: the frame carries a new picture.
const FRAME_STATUS_COMPLETE: i64 = 0;
/// `SCStreamErrorUserDeclined`: Screen Recording is not allowed for this app.
const ERROR_USER_DECLINED: isize = -3801;

/// Lists the active displays.
pub fn monitors() -> AppResult<Vec<MonitorInfo>> {
    let mut ids = [0 as CGDirectDisplayID; 16];
    let mut count = 0u32;
    // SAFETY: the buffer holds 16 ids and `count` receives how many were written.
    let error = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if error.0 != 0 {
        return Err(AppError::Platform(format!(
            "cannot list displays (CGError {})",
            error.0
        )));
    }
    let mut list = Vec::with_capacity(count as usize);
    let mut external = 0;
    for &id in ids.iter().take(count as usize) {
        let bounds = CGDisplayBounds(id);
        let mode = CGDisplayCopyDisplayMode(id);
        let pixel_width = CGDisplayMode::pixel_width(mode.as_deref());
        let points_width = bounds.size.width.max(1.0);
        let builtin = CGDisplayIsBuiltin(id);
        let name = if builtin {
            "Built-in display".to_owned()
        } else {
            external += 1;
            format!("Display {external}")
        };
        list.push(MonitorInfo {
            id: id.to_string(),
            name,
            x: bounds.origin.x.round() as i32,
            y: bounds.origin.y.round() as i32,
            width: bounds.size.width.round() as u32,
            height: bounds.size.height.round() as u32,
            is_primary: CGDisplayIsMain(id),
            scale: if pixel_width > 0 { (pixel_width as f64 / points_width) as f32 } else { 1.0 },
        });
    }
    Ok(list)
}

/// The size of a display in pixels.
pub fn pixel_size(monitor: &MonitorInfo) -> (u32, u32) {
    let id = display_id(monitor);
    let mode = id.and_then(|id| CGDisplayCopyDisplayMode(id));
    let width = CGDisplayMode::pixel_width(mode.as_deref()) as u32;
    let height = CGDisplayMode::pixel_height(mode.as_deref()) as u32;
    if width > 0 && height > 0 {
        (width, height)
    } else {
        let scale = f64::from(monitor.scale.max(1.0));
        (
            (f64::from(monitor.width) * scale) as u32,
            (f64::from(monitor.height) * scale) as u32,
        )
    }
}

fn display_id(monitor: &MonitorInfo) -> Option<CGDirectDisplayID> {
    monitor.id.parse().ok()
}

/// A captured frame: an IOSurface-backed NV12 pixel buffer.
#[derive(Clone)]
pub struct LatestFrame {
    pub buffer: PixelBuffer,
    pub seq: u64,
    pub captured_at: Instant,
    pub width: u32,
    pub height: u32,
}

/// A retained `CVPixelBuffer` that may move between threads. Core Video buffers are
/// reference counted with atomic operations and their pixels are not touched here.
#[derive(Clone)]
pub struct PixelBuffer(pub CFRetained<CVPixelBuffer>);

// SAFETY: see the type's documentation; Core Video objects are thread safe.
unsafe impl Send for PixelBuffer {}
// SAFETY: as above; the buffer is only read (handed to VideoToolbox).
unsafe impl Sync for PixelBuffer {}

/// Why the capture stopped on its own.
#[derive(Debug, Clone)]
pub enum CaptureEnd {
    MonitorDisconnected,
    Failed(String),
}

#[derive(Default)]
struct SlotState {
    latest: Option<LatestFrame>,
    ended: Option<CaptureEnd>,
}

/// The newest frame, handed from the capture queue to the pipeline thread.
#[derive(Default)]
pub struct FrameSlot {
    state: Mutex<SlotState>,
    changed: Condvar,
    published: AtomicU64,
}

impl FrameSlot {
    /// Frames published so far.
    pub fn published(&self) -> u64 {
        self.published.load(Ordering::Relaxed)
    }

    fn publish(&self, buffer: PixelBuffer) {
        let width = CVPixelBufferGetWidth(&buffer.0) as u32;
        let height = CVPixelBufferGetHeight(&buffer.0) as u32;
        let seq = self.published.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut state) = self.state.lock() {
            state.latest = Some(LatestFrame {
                buffer,
                seq,
                captured_at: Instant::now(),
                width,
                height,
            });
        }
        self.changed.notify_all();
    }

    fn end(&self, reason: CaptureEnd) {
        if let Ok(mut state) = self.state.lock() {
            state.ended.get_or_insert(reason);
        }
        self.changed.notify_all();
    }

    /// Waits up to `timeout` for a frame newer than `seq`.
    pub fn wait_newer(&self, seq: u64, timeout: Duration) -> Result<Option<LatestFrame>, CaptureEnd> {
        let Ok(state) = self.state.lock() else {
            return Err(CaptureEnd::Failed("capture state poisoned".into()));
        };
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |s| {
                s.ended.is_none() && s.latest.as_ref().is_none_or(|f| f.seq <= seq)
            })
            .map_err(|_| CaptureEnd::Failed("capture state poisoned".into()))?;
        if let Some(end) = &state.ended {
            return Err(end.clone());
        }
        Ok(state.latest.as_ref().filter(|f| f.seq > seq).cloned())
    }
}

struct OutputIvars {
    slot: Arc<FrameSlot>,
    display: CGDirectDisplayID,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class adds no Drop and
    // only reads its ivars.
    #[unsafe(super(NSObject))]
    #[name = "TezConnectScreenOutput"]
    #[ivars = OutputIvars]
    struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Screen || !is_complete(sample) {
                return;
            }
            // SAFETY: the sample buffer is valid for the duration of the callback.
            if let Some(image) = unsafe { sample.image_buffer() } {
                self.ivars().slot.publish(PixelBuffer(image));
            }
        }
    }

    unsafe impl SCStreamDelegate for StreamOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            let ivars = self.ivars();
            let gone = monitors()
                .map(|list| !list.iter().any(|m| display_id(m) == Some(ivars.display)))
                .unwrap_or(false);
            let reason = if gone {
                CaptureEnd::MonitorDisconnected
            } else {
                CaptureEnd::Failed(describe(error))
            };
            tracing::warn!(?reason, "screen capture stopped");
            ivars.slot.end(reason);
        }
    }
);

impl StreamOutput {
    fn new(slot: Arc<FrameSlot>, display: CGDirectDisplayID) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars { slot, display });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Whether a sample carries a new picture (`SCFrameStatusComplete`). Idle, blank and
/// suspended frames repeat nothing worth encoding.
fn is_complete(sample: &CMSampleBuffer) -> bool {
    // SAFETY: reads the sample's own attachments; the array, dictionary and number are
    // Core Foundation objects owned by the sample for the duration of the callback.
    unsafe {
        let Some(attachments) = sample.sample_attachments_array(false) else {
            return true;
        };
        if attachments.count() < 1 {
            return true;
        }
        let dict = attachments.value_at_index(0) as *const CFDictionary;
        let Some(dict) = dict.as_ref() else {
            return true;
        };
        let key: *const NSString = SCStreamFrameInfoStatus;
        let value = dict.value(key.cast()) as *const CFNumber;
        let Some(number) = value.as_ref() else {
            return true;
        };
        let mut status: i64 = FRAME_STATUS_COMPLETE;
        number.value(CFNumberType::SInt64Type, (&mut status as *mut i64).cast());
        status == FRAME_STATUS_COMPLETE
    }
}

fn describe(error: &NSError) -> String {
    if error.code() == ERROR_USER_DECLINED {
        return "Screen Recording is not allowed for Tez Connect. Allow it in System Settings → \
                Privacy & Security → Screen Recording, then restart Tez Connect."
            .into();
    }
    format!("{} (code {})", error.localizedDescription(), error.code())
}

/// Moves an Objective-C object out of a completion handler. The objects passed here
/// are immutable results that ScreenCaptureKit hands over and never touches again.
struct Handoff<T>(T);
// SAFETY: see the type's documentation.
unsafe impl<T> Send for Handoff<T> {}

/// A running capture of one display. Dropping it stops the stream.
pub struct ScreenCapture {
    pub slot: Arc<FrameSlot>,
    stream: Retained<SCStream>,
    _output: Retained<StreamOutput>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl ScreenCapture {
    /// Captures `monitor` scaled to `width × height` pixels at up to `fps` frames a
    /// second.
    pub fn start(monitor: &MonitorInfo, width: u32, height: u32, fps: u32) -> AppResult<Self> {
        let id = display_id(monitor)
            .ok_or_else(|| AppError::Platform(format!("unknown display {}", monitor.id)))?;
        let display = find_display(id)?;

        let slot = Arc::new(FrameSlot::default());
        let output = StreamOutput::new(Arc::clone(&slot), id);
        let queue = DispatchQueue::new("uz.tezconnect.capture", None);

        // SAFETY: plain Objective-C calls on objects created here; the arguments are
        // valid for the duration of each call.
        let stream = unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::new(),
            );
            let config = SCStreamConfiguration::new();
            config.setWidth(width as usize);
            config.setHeight(height as usize);
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            config.setMinimumFrameInterval(CMTime::new(1, fps.max(1) as i32));
            config.setQueueDepth(QUEUE_DEPTH);
            config.setShowsCursor(true);
            let delegate = ProtocolObject::<dyn SCStreamDelegate>::from_ref(&*output);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(delegate),
            );
            let sink = ProtocolObject::<dyn SCStreamOutput>::from_ref(&*output);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    sink,
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|e| AppError::Platform(format!("cannot add stream output: {}", describe(&e))))?;
            stream
        };

        let (tx, rx) = mpsc::channel::<Option<String>>();
        let done = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes a valid error or null.
            let message = unsafe { error.as_ref() }.map(describe);
            let _ = tx.send(message);
        });
        // SAFETY: the stream is configured; the block lives until called.
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        match rx.recv_timeout(START_TIMEOUT) {
            Ok(None) => {}
            Ok(Some(message)) => return Err(AppError::Platform(message)),
            Err(_) => {
                return Err(AppError::Platform(
                    "macOS did not start the screen capture in time".into(),
                ));
            }
        }
        tracing::info!(display = id, width, height, fps, "screen capture started");
        Ok(Self {
            slot,
            stream,
            _output: output,
            _queue: queue,
        })
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::channel::<()>();
        let done = RcBlock::new(move |_error: *mut NSError| {
            let _ = tx.send(());
        });
        // SAFETY: stopping a started stream; the block lives until called.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        if rx.recv_timeout(STOP_TIMEOUT).is_err() {
            tracing::warn!("screen capture did not confirm the stop in time");
        }
    }
}

/// The ScreenCaptureKit display for a Core Graphics display id. Listing shareable
/// content is where macOS checks the Screen Recording permission.
fn find_display(id: CGDirectDisplayID) -> AppResult<Retained<SCDisplay>> {
    let (tx, rx) = mpsc::channel::<Result<Handoff<Retained<SCShareableContent>>, String>>();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes valid objects or null.
        let result = match unsafe { (Retained::retain(content), error.as_ref()) } {
            (Some(content), _) => Ok(Handoff(content)),
            (None, Some(error)) => Err(describe(error)),
            (None, None) => Err("macOS returned no shareable content".into()),
        };
        let _ = tx.send(result);
    });
    // SAFETY: the block lives until called.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    let content = match rx.recv_timeout(START_TIMEOUT) {
        Ok(Ok(Handoff(content))) => content,
        Ok(Err(message)) => return Err(AppError::Platform(message)),
        Err(_) => {
            return Err(AppError::Platform(
                "macOS did not list the displays in time".into(),
            ));
        }
    };
    // SAFETY: reading properties of the returned content.
    let displays = unsafe { content.displays() };
    displays
        .iter()
        // SAFETY: reading a property.
        .find(|d| unsafe { d.displayID() } == id)
        .ok_or_else(|| AppError::Platform("the display is no longer connected".into()))
}

