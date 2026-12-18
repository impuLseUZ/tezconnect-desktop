use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::Interface;

use crate::error::{AppError, AppResult};

/// One hardware D3D11 device shared by capture, colour conversion and the encoder, so
/// frames stay on the GPU end to end.
#[derive(Clone)]
pub struct GpuDevice {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// WinRT wrapper required by Windows Graphics Capture.
    pub winrt: IDirect3DDevice,
    pub adapter_name: String,
}

impl GpuDevice {
    pub fn new() -> AppResult<Self> {
        let mut device = None;
        let mut context = None;
        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
        ];
        // SAFETY: out-pointers are valid for the duration of the call.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device: ID3D11Device =
            device.ok_or_else(|| AppError::Platform("D3D11 device was not created".into()))?;
        let context =
            context.ok_or_else(|| AppError::Platform("D3D11 context was not created".into()))?;

        // Capture callbacks, the converter and Media Foundation use the immediate context
        // from different threads; this makes D3D serialize those calls.
        let mt: ID3D10Multithread = device.cast()?;
        // SAFETY: plain COM call on a valid interface.
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }

        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` is a valid DXGI device.
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
        let winrt: IDirect3DDevice = inspectable.cast()?;

        // SAFETY: plain COM calls on valid interfaces.
        let adapter_name = unsafe {
            dxgi.GetAdapter()
                .and_then(|a| a.GetDesc())
                .map(|d| {
                    let len = d
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(d.Description.len());
                    String::from_utf16_lossy(&d.Description[..len])
                })
                .unwrap_or_else(|_| "Unknown GPU".into())
        };
        tracing::info!(adapter = %adapter_name, "D3D11 device created");
        Ok(Self {
            device,
            context,
            winrt,
            adapter_name,
        })
    }
}
