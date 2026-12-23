//! Windows Graphics Capture of one monitor.
//!
//! Frames arrive on a WinRT thread-pool thread. Each accepted frame is copied (on the
//! GPU) into a texture owned by us and published to a [`FrameSlot`] that always holds
//! only the newest frame — the encoder never works through a backlog, which keeps
//! latency low. Frames arriving faster than the configured FPS are dropped here.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{IInspectable, Interface};

use super::SendCom;
use super::d3d::GpuDevice;
use crate::error::{AppError, AppResult};

const PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const POOL_BUFFERS: i32 = 2;

/// Newest captured frame. Cloning is cheap (COM reference).
#[derive(Clone)]
pub struct LatestFrame {
    /// BGRA texture owned by the capture; overwritten by later frames (GPU-ordered).
    pub texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub captured_at: Instant,
}

/// Why a capture stopped producing frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEnd {
    MonitorDisconnected,
    Failed(String),
}

#[derive(Default)]
struct SlotState {
    frame: Option<LatestFrame>,
    ended: Option<CaptureEnd>,
}

/// Single-slot mailbox between the capture callback and the encoder thread.
#[derive(Default)]
pub struct FrameSlot {
    state: Mutex<SlotState>,
    ready: Condvar,
    published: AtomicU64,
}

impl FrameSlot {
    fn lock(&self) -> MutexGuard<'_, SlotState> {
        // A panic while holding this lock cannot leave the state half-updated (plain
        // assignments only), so recovering the guard is safe.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn publish(&self, frame: LatestFrame) {
        self.lock().frame = Some(frame);
        self.published.fetch_add(1, Ordering::Relaxed);
        self.ready.notify_all();
    }

    fn end(&self, reason: CaptureEnd) {
        let mut s = self.lock();
        if s.ended.is_none() {
            s.ended = Some(reason);
        }
        drop(s);
        self.ready.notify_all();
    }

    /// Waits up to `timeout` for a frame newer than `after_seq`.
    pub fn wait_newer(
        &self,
        after_seq: u64,
        timeout: Duration,
    ) -> Result<Option<LatestFrame>, CaptureEnd> {
        let guard = self.lock();
        let (guard, _) = self
            .ready
            .wait_timeout_while(guard, timeout, |s| {
                s.ended.is_none() && s.frame.as_ref().is_none_or(|f| f.seq <= after_seq)
            })
            .unwrap_or_else(|p| p.into_inner());
        if let Some(end) = &guard.ended {
            return Err(end.clone());
        }
        Ok(guard.frame.as_ref().filter(|f| f.seq > after_seq).cloned())
    }

    /// Total frames published so far (for FPS statistics).
    pub fn published(&self) -> u64 {
        self.published.load(Ordering::Relaxed)
    }
}

struct HandlerState {
    size: SizeInt32,
    target: Option<ID3D11Texture2D>,
    last_accepted: Option<i64>,
    seq: u64,
}

/// A running capture. Dropping it stops capture and releases all WinRT/D3D resources.
pub struct WgcCapture {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: i64,
    closed_token: i64,
    pub slot: Arc<FrameSlot>,
    pub width: u32,
    pub height: u32,
}

impl WgcCapture {
    pub fn is_supported() -> bool {
        GraphicsCaptureSession::IsSupported().unwrap_or(false)
    }

    pub fn start(gpu: &GpuDevice, monitor: HMONITOR, fps: u32) -> AppResult<Self> {
        if !Self::is_supported() {
            return Err(AppError::Platform(
                "Screen capture requires Windows 10 version 1903 or later".into(),
            ));
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: `monitor` is a live handle obtained from EnumDisplayMonitors.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &gpu.winrt,
            PIXEL_FORMAT,
            POOL_BUFFERS,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let slot = Arc::new(FrameSlot::default());

        let min_interval = 10_000_000i64 / i64::from(fps.max(1));
        let state = Arc::new(Mutex::new(HandlerState {
            size,
            target: None,
            last_accepted: None,
            seq: 0,
        }));
        let gpu_shared = Arc::new(SendCom(gpu.clone()));

        let frame_token = {
            let slot = Arc::clone(&slot);
            let state = Arc::clone(&state);
            let gpu = Arc::clone(&gpu_shared);
            pool.FrameArrived(
                &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                    move |pool, _| {
                        let Some(pool) = pool.as_ref() else {
                            return Ok(());
                        };
                        if let Err(e) = on_frame(pool, &gpu.0, &state, &slot, min_interval) {
                            tracing::warn!("capture frame handling failed: {e}");
                        }
                        Ok(())
                    },
                ),
            )?
        };

        let closed_token = {
            let slot = Arc::clone(&slot);
            item.Closed(
                &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                    tracing::warn!("capture item closed (monitor disconnected or mode change)");
                    slot.end(CaptureEnd::MonitorDisconnected);
                    Ok(())
                }),
            )?
        };

        session.SetIsCursorCaptureEnabled(true)?;
        // Windows 11+: hide the yellow capture border. Windows 10 always shows it.
        if let Err(e) = session.SetIsBorderRequired(false) {
            tracing::debug!("capture border cannot be disabled on this Windows version: {e}");
        }
        // Windows 11 24H2+: let the system pace frames to our FPS as well.
        let _ = session.SetMinUpdateInterval(TimeSpan {
            Duration: min_interval,
        });
        session.StartCapture()?;
        tracing::info!(
            width = size.Width,
            height = size.Height,
            fps,
            "screen capture started"
        );

        Ok(Self {
            item,
            pool,
            session,
            frame_token,
            closed_token,
            slot,
            width: size.Width.max(0) as u32,
            height: size.Height.max(0) as u32,
        })
    }
}

fn on_frame(
    pool: &Direct3D11CaptureFramePool,
    gpu: &GpuDevice,
    state: &Mutex<HandlerState>,
    slot: &FrameSlot,
    min_interval: i64,
) -> AppResult<()> {
    let frame = pool.TryGetNextFrame()?;
    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());

    let size = frame.ContentSize()?;
    if size.Width <= 0 || size.Height <= 0 {
        return Ok(());
    }
    if size != st.size {
        // Resolution or orientation changed: rebuild the pool; next frame has the new size.
        tracing::info!(
            width = size.Width,
            height = size.Height,
            "capture size changed"
        );
        st.size = size;
        st.target = None;
        pool.Recreate(&gpu.winrt, PIXEL_FORMAT, POOL_BUFFERS, size)?;
        return Ok(());
    }

    // Drop frames that arrive faster than the FPS limit (10% tolerance for jitter).
    let t = frame.SystemRelativeTime()?.Duration;
    if let Some(last) = st.last_accepted
        && t - last < min_interval * 9 / 10
    {
        return Ok(());
    }
    st.last_accepted = Some(t);

    let surface = frame.Surface()?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    // SAFETY: the surface wraps a D3D11 texture on our device.
    let source: ID3D11Texture2D = unsafe { access.GetInterface()? };

    let (width, height) = (size.Width as u32, size.Height as u32);
    if st.target.is_none() {
        st.target = Some(create_target(gpu, width, height)?);
    }
    let Some(target) = st.target.clone() else {
        return Ok(());
    };
    // SAFETY: both textures belong to the same device and have identical size/format.
    unsafe { gpu.context.CopyResource(&target, &source) };
    frame.Close()?;

    st.seq += 1;
    slot.publish(LatestFrame {
        texture: target,
        width,
        height,
        seq: st.seq,
        captured_at: Instant::now(),
    });
    Ok(())
}

pub fn create_target(gpu: &GpuDevice, width: u32, height: u32) -> AppResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: valid descriptor and out-pointer.
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut texture))?
    };
    texture.ok_or_else(|| AppError::Platform("capture texture was not created".into()))
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
        self.slot.end(CaptureEnd::Failed("capture stopped".into()));
        tracing::info!("screen capture stopped");
    }
}
