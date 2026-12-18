//! Windows capture backend: D3D11 device, monitor enumeration and Windows Graphics Capture.

pub mod d3d;
pub mod monitors;
pub mod wgc;

/// Wrapper that lets free-threaded COM/WinRT objects cross into event handlers that
/// require `Send`.
///
/// SAFETY: only used for D3D11 devices created with multithread protection enabled
/// (`ID3D10Multithread::SetMultithreadProtected(true)`), their immediate contexts, and
/// agile WinRT objects. Those are documented as safe to use from any thread.
pub struct SendCom<T>(pub T);
unsafe impl<T> Send for SendCom<T> {}
unsafe impl<T> Sync for SendCom<T> {}
