//! H.264 decoding for [`crate::viewer`]: OpenH264 (Cisco), built into the Linux program,
//! so watching does not depend on which codecs the system has installed.

/// A decoded picture as the interface takes it: a header of three little-endian `u32`
/// (width, height, 0) and then the Y, U and V planes (4:2:0) without gaps between lines.
pub struct Picture {
    pub packed: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub const HEADER_LEN: usize = 12;

#[cfg(target_os = "linux")]
pub use imp::{Decoder, NAME};

#[cfg(target_os = "linux")]
mod imp {
    use openh264::decoder::{DecodeOptions, Decoder as OpenH264, Flush};
    use openh264::formats::YUVSource;

    use super::{HEADER_LEN, Picture};
    use crate::error::{AppError, AppResult};

    pub const NAME: &str = "OpenH264";

    pub struct Decoder(OpenH264);

    impl Decoder {
        pub fn new() -> AppResult<Self> {
            OpenH264::new()
                .map(Self)
                .map_err(|e| AppError::Platform(format!("cannot start the video decoder: {e}")))
        }

        /// Decodes one access unit; `None` when it gives no picture.
        pub fn decode(&mut self, unit: &[u8]) -> Result<Option<Picture>, openh264::Error> {
            // The hosts send no reordered frames, so nothing ever waits to be flushed.
            let options = DecodeOptions::new().flush_after_decode(Flush::NoFlush);
            let Some(yuv) = self.0.decode_with_options(unit, options)? else {
                return Ok(None);
            };
            let (width, height) = yuv.dimensions();
            let (half_w, half_h) = (width / 2, height / 2);
            let strides = yuv.strides();
            let mut packed = Vec::with_capacity(HEADER_LEN + width * height * 3 / 2);
            for n in [width as u32, height as u32, 0] {
                packed.extend_from_slice(&n.to_le_bytes());
            }
            for (plane, stride, w, h) in [
                (yuv.y(), strides.0, width, height),
                (yuv.u(), strides.1, half_w, half_h),
                (yuv.v(), strides.2, half_w, half_h),
            ] {
                for line in plane.chunks(stride).take(h) {
                    packed.extend_from_slice(&line[..w]);
                }
            }
            Ok(Some(Picture { packed, width: width as u32, height: height as u32 }))
        }
    }
}

/// Elsewhere the WebView decodes the video itself.
#[cfg(not(target_os = "linux"))]
pub use none::{Decoder, NAME};

#[cfg(not(target_os = "linux"))]
mod none {
    use super::Picture;
    use crate::error::{AppError, AppResult};

    pub const NAME: &str = "";

    pub struct Decoder(std::convert::Infallible);

    impl Decoder {
        pub fn new() -> AppResult<Self> {
            Err(AppError::Platform("the WebView shows the video on this system".into()))
        }

        pub fn decode(&mut self, _unit: &[u8]) -> Result<Option<Picture>, String> {
            match self.0 {}
        }
    }
}
