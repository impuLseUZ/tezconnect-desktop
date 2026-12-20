//! macOS clipboard: plain text on the general `NSPasteboard`.
//!
//! AppKit is already linked by the window code, so the class is looked up at run time
//! instead of adding a crate for it.

use std::io;

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSArray, NSString};

use super::{Content, MAX_TEXT_BYTES};

/// `NSPasteboardTypeString`.
const PLAIN_TEXT: &str = "public.utf8-plain-text";
/// Types password managers add so clipboard tools leave the text alone (nspasteboard.org).
const PRIVATE_TYPES: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];

fn pasteboard() -> io::Result<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSPasteboard")
        .ok_or_else(|| io::Error::other("NSPasteboard is not available"))?;
    let board: Option<Retained<AnyObject>> = unsafe { msg_send![class, generalPasteboard] };
    board.ok_or_else(|| io::Error::other("no general pasteboard"))
}

/// Changes every time anything is copied.
pub fn change_count() -> u64 {
    autoreleasepool(|_| {
        let Ok(board) = pasteboard() else { return 0 };
        let count: isize = unsafe { msg_send![&*board, changeCount] };
        count as u64
    })
}

pub fn read() -> io::Result<Content> {
    autoreleasepool(|_| {
        let board = pasteboard()?;
        let types: Option<Retained<NSArray<NSString>>> = unsafe { msg_send![&*board, types] };
        let Some(types) = types else {
            return Ok(Content::Other);
        };
        let names: Vec<String> = types.iter().map(|t| t.to_string()).collect();
        if names.iter().any(|n| PRIVATE_TYPES.contains(&n.as_str())) {
            return Ok(Content::Private);
        }
        if !names.iter().any(|n| n == PLAIN_TEXT) {
            return Ok(Content::Other);
        }
        let kind = NSString::from_str(PLAIN_TEXT);
        let text: Option<Retained<NSString>> = unsafe { msg_send![&*board, stringForType: &*kind] };
        let Some(text) = text else {
            return Ok(Content::Other);
        };
        // Every UTF-16 unit is at least one UTF-8 byte.
        if text.length() > MAX_TEXT_BYTES {
            return Ok(Content::TooLarge);
        }
        let text = text.to_string();
        Ok(if text.len() > MAX_TEXT_BYTES {
            Content::TooLarge
        } else if text.is_empty() {
            Content::Other
        } else {
            Content::Text(text)
        })
    })
}

pub fn write(text: &str) -> io::Result<()> {
    autoreleasepool(|_| {
        let board = pasteboard()?;
        let _: isize = unsafe { msg_send![&*board, clearContents] };
        let kind = NSString::from_str(PLAIN_TEXT);
        let value = NSString::from_str(text);
        let ok: bool = unsafe { msg_send![&*board, setString: &*value, forType: &*kind] };
        if ok {
            Ok(())
        } else {
            Err(io::Error::other("the pasteboard did not take the text"))
        }
    })
}
