use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::core::BOOL;

use crate::capture::MonitorInfo;

/// `MONITORINFOF_PRIMARY` from WinUser.h (lives in a windows-crate feature we do not otherwise need).
const MONITORINFOF_PRIMARY: u32 = 1;
use crate::error::{AppError, AppResult};

unsafe extern "system" fn collect(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: `data` is the `&mut Vec<HMONITOR>` passed to EnumDisplayMonitors below,
    // which outlives the synchronous enumeration.
    let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    list.push(monitor);
    BOOL(1)
}

fn handles() -> AppResult<Vec<HMONITOR>> {
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only writes into `list` during this call.
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut list as *mut _ as isize),
        )
    };
    if ok.as_bool() {
        Ok(list)
    } else {
        Err(AppError::Platform("cannot enumerate monitors".into()))
    }
}

fn describe(handle: HMONITOR) -> Option<(String, MonitorInfo)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is a properly sized MONITORINFOEXW.
    let ok = unsafe { GetMonitorInfoW(handle, &mut info as *mut _ as *mut MONITORINFO) };
    if !ok.as_bool() {
        return None;
    }
    let len = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    let device = String::from_utf16_lossy(&info.szDevice[..len]);
    let r = info.monitorInfo.rcMonitor;
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    // SAFETY: valid monitor handle and out-pointers.
    let scale = match unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
    {
        Ok(()) => dpi_x as f32 / 96.0,
        Err(_) => 1.0,
    };
    let monitor = MonitorInfo {
        id: device.clone(),
        name: String::new(),
        x: r.left,
        y: r.top,
        width: (r.right - r.left).max(0) as u32,
        height: (r.bottom - r.top).max(0) as u32,
        is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        scale,
    };
    Some((device, monitor))
}

/// All active monitors, primary first, then left-to-right.
pub fn enumerate() -> AppResult<Vec<MonitorInfo>> {
    let mut monitors: Vec<MonitorInfo> = handles()?
        .into_iter()
        .filter_map(describe)
        .map(|(_, m)| m)
        .collect();
    monitors.sort_by_key(|m| (!m.is_primary, m.x, m.y));
    for (i, m) in monitors.iter_mut().enumerate() {
        m.name = format!("Display {}", i + 1);
    }
    Ok(monitors)
}

/// Resolves a monitor id from [`enumerate`] to a live handle.
pub fn find_handle(id: &str) -> AppResult<HMONITOR> {
    handles()?
        .into_iter()
        .find(|h| describe(*h).is_some_and(|(device, _)| device == id))
        .ok_or_else(|| {
            AppError::invalid("displayGone", "The selected display is no longer connected")
        })
}
