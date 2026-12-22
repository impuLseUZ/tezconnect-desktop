//! Windows clipboard: Unicode text through the Win32 clipboard API.

use std::io;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::core::w;

use super::{Content, MAX_TEXT_BYTES};

/// `CF_UNICODETEXT`: UTF-16 text ending with a NUL.
const CF_UNICODETEXT: u32 = 13;

/// Another program may hold the clipboard open for a moment.
const OPEN_ATTEMPTS: u32 = 10;
const OPEN_RETRY: Duration = Duration::from_millis(15);

/// Changes every time anything is copied.
pub fn change_count() -> u64 {
    u64::from(unsafe { GetClipboardSequenceNumber() })
}

pub fn read() -> io::Result<Content> {
    // Password managers (KeePass, 1Password and others) add this format to say that
    // clipboard history and sync tools must leave the text alone.
    let private =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    if private != 0 && unsafe { IsClipboardFormatAvailable(private) }.is_ok() {
        return Ok(Content::Private);
    }
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
        return Ok(Content::Other);
    }
    let _open = Opened::new()?;
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }.map_err(io::Error::other)?;
    let global = HGLOBAL(handle.0);
    let data = unsafe { GlobalLock(global) }.cast::<u16>();
    if data.is_null() {
        return Err(io::Error::last_os_error());
    }
    let units = unsafe { GlobalSize(global) } / 2;
    let text = {
        // SAFETY: the block is locked and `GlobalSize` bytes long.
        let all = unsafe { std::slice::from_raw_parts(data, units) };
        let len = all.iter().position(|&u| u == 0).unwrap_or(units);
        // Every UTF-16 unit is at least one UTF-8 byte.
        if len > MAX_TEXT_BYTES {
            None
        } else {
            Some(String::from_utf16_lossy(&all[..len]))
        }
    };
    // Fails with "no error" once the lock count reaches zero.
    let _ = unsafe { GlobalUnlock(global) };
    Ok(match text {
        Some(text) if text.len() > MAX_TEXT_BYTES => Content::TooLarge,
        Some(text) if text.is_empty() => Content::Other,
        Some(text) => Content::Text(text),
        None => Content::TooLarge,
    })
}

pub fn write(text: &str) -> io::Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let _open = Opened::new()?;
    unsafe { EmptyClipboard() }.map_err(io::Error::other)?;
    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) }.map_err(io::Error::other)?;
    let data = unsafe { GlobalLock(global) }.cast::<u16>();
    if data.is_null() {
        let e = io::Error::last_os_error();
        let _ = unsafe { GlobalFree(Some(global)) };
        return Err(e);
    }
    // SAFETY: the block was allocated for exactly `wide.len()` units and is locked.
    unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), data, wide.len()) };
    let _ = unsafe { GlobalUnlock(global) };
    // On success the clipboard owns the memory.
    if let Err(e) = unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(global.0))) } {
        let _ = unsafe { GlobalFree(Some(global)) };
        return Err(io::Error::other(e));
    }
    Ok(())
}

/// The clipboard, open until dropped.
struct Opened;

impl Opened {
    fn new() -> io::Result<Self> {
        let mut last = None;
        for _ in 0..OPEN_ATTEMPTS {
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Self),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(OPEN_RETRY);
        }
        Err(io::Error::other(
            last.map_or_else(|| "busy".to_string(), |e| e.to_string()),
        ))
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the real clipboard (never changes it); prints only the kind and length.
    #[test]
    #[ignore = "reads this computer's clipboard"]
    fn reads_the_clipboard_here() {
        let before = change_count();
        let content = read().expect("the clipboard can be read");
        let kind = match &content {
            Content::Text(text) => format!("text, {} bytes", text.len()),
            other => format!("{other:?}"),
        };
        println!("clipboard: {kind}; change count {before}");
        assert_eq!(change_count(), before, "reading must not change the clipboard");
    }
}
