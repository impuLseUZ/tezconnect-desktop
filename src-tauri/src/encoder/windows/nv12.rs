//! BGRA → NV12 colour conversion (and optional downscaling) on the GPU using the
//! D3D11 video processor. No pixel data touches the CPU.

use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::core::{BOOL, Interface};

use crate::capture::windows::d3d::GpuDevice;
use crate::error::{AppError, AppResult};

/// Input: full-range RGB (bit 1 = 0).
const COLOR_SPACE_RGB_FULL: u32 = 0;
/// Output: BT.709 matrix (bit 2) with studio range 16–235 (bits 4–5 = 1).
const COLOR_SPACE_YUV_709_STUDIO: u32 = (1 << 2) | (1 << 4);

pub struct Nv12Converter {
    video_context: ID3D11VideoContext,
    video_device: ID3D11VideoDevice,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    outputs: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
    /// Cached input view, keyed by the source texture's COM pointer.
    input: Option<(usize, ID3D11VideoProcessorInputView)>,
    pub in_size: (u32, u32),
    pub out_size: (u32, u32),
}

impl Nv12Converter {
    /// `ring` output textures are rotated so the encoder can still hold earlier ones.
    pub fn new(
        gpu: &GpuDevice,
        in_size: (u32, u32),
        out_size: (u32, u32),
        fps: u32,
        ring: usize,
    ) -> AppResult<Self> {
        let video_device: ID3D11VideoDevice = gpu.device.cast()?;
        let video_context: ID3D11VideoContext = gpu.context.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: fps.max(1),
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: in_size.0,
            InputHeight: in_size.1,
            OutputFrameRate: rate,
            OutputWidth: out_size.0,
            OutputHeight: out_size.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: valid descriptors; all objects belong to the same device.
        unsafe {
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamColorSpace(
                &processor,
                0,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: COLOR_SPACE_RGB_FULL,
                },
            );
            video_context.VideoProcessorSetOutputColorSpace(
                &processor,
                &D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: COLOR_SPACE_YUV_709_STUDIO,
                },
            );

            let mut outputs = Vec::with_capacity(ring);
            for _ in 0..ring.max(1) {
                let texture = create_nv12(gpu, out_size)?;
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut view = None;
                video_device.CreateVideoProcessorOutputView(
                    &texture,
                    &enumerator,
                    &desc,
                    Some(&mut view),
                )?;
                let view = view.ok_or_else(|| {
                    AppError::Platform("video output view was not created".into())
                })?;
                outputs.push((texture, view));
            }

            Ok(Self {
                video_context,
                video_device,
                enumerator,
                processor,
                outputs,
                next: 0,
                input: None,
                in_size,
                out_size,
            })
        }
    }

    /// Converts `source` (BGRA, `in_size`) into the next NV12 texture of the ring.
    pub fn convert(&mut self, source: &ID3D11Texture2D) -> AppResult<ID3D11Texture2D> {
        let key = source.as_raw() as usize;
        if self.input.as_ref().is_none_or(|(k, _)| *k != key) {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut view = None;
            // SAFETY: `source` is a BGRA texture on the same device.
            unsafe {
                self.video_device.CreateVideoProcessorInputView(
                    source,
                    &self.enumerator,
                    &desc,
                    Some(&mut view),
                )?;
            }
            let view =
                view.ok_or_else(|| AppError::Platform("video input view was not created".into()))?;
            self.input = Some((key, view));
        }
        let Some((_, input_view)) = &self.input else {
            return Err(AppError::Internal("input view missing".into()));
        };

        let (texture, output_view) = &self.outputs[self.next];
        self.next = (self.next + 1) % self.outputs.len();

        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            pInputSurface: ManuallyDrop::new(Some(input_view.clone())),
            ..Default::default()
        };
        // SAFETY: views and processor are valid; the stream array lives for the call.
        let result = unsafe {
            self.video_context.VideoProcessorBlt(
                &self.processor,
                output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        // SAFETY: releases the reference cloned into the stream descriptor above.
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        result?;
        Ok(texture.clone())
    }
}

fn create_nv12(gpu: &GpuDevice, (width, height): (u32, u32)) -> AppResult<ID3D11Texture2D> {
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
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: valid descriptor and out-pointer.
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut texture))?
    };
    texture.ok_or_else(|| AppError::Platform("NV12 texture was not created".into()))
}
