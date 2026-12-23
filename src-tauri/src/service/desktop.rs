//! The desktop that takes input now: following it, and pictures of it.
//!
//! A Windows session has several desktops: "Default" with the user's windows,
//! "Winlogon" with UAC prompts and the lock screen, one for the screen saver. Only a
//! thread attached to the desktop in front can send input to it or copy its picture.

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, HDESK, OpenInputDesktop,
    SetThreadDesktop, UOI_NAME,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HICON, ICONINFO,
};

use crate::error::{AppError, AppResult};
use crate::input::Rect;

/// Everything a thread needs to act on a desktop (`GENERIC_ALL`).
const ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0x1000_0000);
const USERS_OWN: &str = "Default";

/// The desktop this thread is attached to.
#[derive(Default)]
pub struct Followed {
    current: Option<(HDESK, String)>,
}

impl Followed {
    /// Attaches this thread to the desktop that takes input now. Returns whether that is
    /// another one than before.
    pub fn follow(&mut self) -> windows::core::Result<bool> {
        // SAFETY: the handle is closed here or kept in `current`; this thread has no
        // windows or hooks, which would keep it from changing desktops.
        unsafe {
            let desktop = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, ACCESS)?;
            let name = name(desktop);
            if self.current.as_ref().is_some_and(|(_, current)| *current == name) {
                let _ = CloseDesktop(desktop);
                return Ok(false);
            }
            if let Err(e) = SetThreadDesktop(desktop) {
                let _ = CloseDesktop(desktop);
                return Err(e);
            }
            if let Some((old, _)) = self.current.replace((desktop, name)) {
                let _ = CloseDesktop(old);
            }
            Ok(true)
        }
    }

    /// Whether something else than the user's own desktop is in front.
    pub fn is_secure(&self) -> bool {
        self.current.as_ref().is_some_and(|(_, name)| !name.eq_ignore_ascii_case(USERS_OWN))
    }

    pub fn name(&self) -> &str {
        self.current.as_ref().map_or("", |(_, name)| name)
    }
}

fn name(desktop: HDESK) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: the buffer is as long as stated.
    let read = unsafe {
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(buffer.as_mut_ptr().cast()),
            std::mem::size_of_val(&buffer) as u32,
            None,
        )
    };
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    if read.is_ok() { String::from_utf16_lossy(&buffer[..end]) } else { String::new() }
}

/// Copies one monitor of the desktop this thread is attached to.
pub struct Grabber {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    bits: *mut u32,
    area: Rect,
}

impl Grabber {
    pub fn new(area: Rect) -> AppResult<Self> {
        // SAFETY: every object goes into `grabber` at once, whose Drop releases it.
        unsafe {
            let screen = GetDC(None);
            let mut grabber = Self {
                screen,
                memory: CreateCompatibleDC(Some(screen)),
                bitmap: HBITMAP::default(),
                bits: std::ptr::null_mut(),
                area,
            };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: area.width as i32,
                    // Negative: the first row is the top one.
                    biHeight: -(area.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            grabber.bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            if bits.is_null() || grabber.memory.is_invalid() {
                return Err(AppError::Platform("cannot copy this desktop".into()));
            }
            grabber.bits = bits.cast();
            SelectObject(grabber.memory, grabber.bitmap.into());
            Ok(grabber)
        }
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    /// Copies the monitor with the pointer into `into` (BGRA). Returns whether anything
    /// changed since what `into` held.
    pub fn grab(&mut self, into: &mut Vec<u8>) -> AppResult<bool> {
        let Rect { x, y, width, height } = self.area;
        let pixels = width as usize * height as usize;
        // SAFETY: the bitmap has width × height pixels of 4 bytes and lives as long as
        // `self`; GdiFlush finishes drawing before they are read.
        let picture = unsafe {
            BitBlt(self.memory, 0, 0, width as i32, height as i32, Some(self.screen), x, y, SRCCOPY | CAPTUREBLT)?;
            self.draw_pointer();
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts_mut(self.bits, pixels);
            for pixel in pixels.iter_mut() {
                // GDI leaves the alpha byte empty.
                *pixel |= 0xFF00_0000;
            }
            std::slice::from_raw_parts(self.bits.cast::<u8>(), pixels.len() * 4)
        };
        if into.as_slice() == picture {
            return Ok(false);
        }
        into.clear();
        into.extend_from_slice(picture);
        Ok(true)
    }

    fn draw_pointer(&self) {
        // SAFETY: valid structures; the bitmaps GetIconInfo makes are deleted.
        unsafe {
            let mut cursor = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
            if GetCursorInfo(&mut cursor).is_err() || cursor.flags.0 & CURSOR_SHOWING.0 == 0 {
                return;
            }
            let icon = HICON(cursor.hCursor.0);
            let mut info = ICONINFO::default();
            if GetIconInfo(icon, &mut info).is_err() {
                return;
            }
            let _ = DeleteObject(info.hbmMask.into());
            let _ = DeleteObject(info.hbmColor.into());
            let x = cursor.ptScreenPos.x - self.area.x - info.xHotspot as i32;
            let y = cursor.ptScreenPos.y - self.area.y - info.yHotspot as i32;
            let _ = DrawIconEx(self.memory, x, y, icon, 0, 0, 0, None, DI_NORMAL);
        }
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        // SAFETY: releases what `new` made; the bitmap goes after the DC it is in.
        unsafe {
            let _ = DeleteDC(self.memory);
            let _ = DeleteObject(self.bitmap.into());
            ReleaseDC(None::<HWND>, self.screen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a desktop in front (a locked computer has none for the tests' user).
    #[test]
    fn copies_the_desktop_in_front() {
        std::thread::spawn(|| {
            let mut followed = Followed::default();
            let Ok(changed) = followed.follow() else { return };
            assert!(changed);
            assert!(!followed.follow().unwrap());
            assert!(!followed.name().is_empty());
            let mut grabber = Grabber::new(Rect { x: 0, y: 0, width: 64, height: 48 }).unwrap();
            let mut picture = Vec::new();
            if grabber.grab(&mut picture).is_err() {
                return;
            }
            assert_eq!(picture.len(), 64 * 48 * 4);
            assert!(picture.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
        })
        .join()
        .unwrap();
    }
}
