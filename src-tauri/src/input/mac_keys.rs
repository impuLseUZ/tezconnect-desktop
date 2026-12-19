//! PC scan code (what the viewer's key turns into, see [`super::keymap`]) → macOS
//! virtual key code (`kVK_*` in Carbon's `Events.h`), for the macOS injector.
//!
//! Both name keys by position, so the Mac's own layout decides the character, as on
//! Windows. Platform-neutral so the table is tested on every build.

use super::keymap::ScanCode;

/// Modifier keys and the `CGEventFlags` bit each one holds down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Shift,
    Control,
    Option,
    Command,
}

impl Modifier {
    /// The modifier a macOS key code is, if any.
    pub fn of(mac_key: u16) -> Option<Self> {
        match mac_key {
            0x38 | 0x3C => Some(Modifier::Shift),
            0x3B | 0x3E => Some(Modifier::Control),
            0x3A | 0x3D => Some(Modifier::Option),
            0x37 | 0x36 => Some(Modifier::Command),
            _ => None,
        }
    }

    /// `kCGEventFlagMask*` bit.
    pub fn flag(self) -> u64 {
        match self {
            Modifier::Shift => 0x0002_0000,
            Modifier::Control => 0x0004_0000,
            Modifier::Option => 0x0008_0000,
            Modifier::Command => 0x0010_0000,
        }
    }
}

/// The macOS key code for a scan code, or `None` for keys a Mac has no virtual key for
/// (Print Screen, Scroll Lock, media keys).
pub fn mac_key_code(key: ScanCode) -> Option<u16> {
    let code = if key.extended {
        match key.code {
            0x1C => 0x4C, // NumpadEnter → kVK_ANSI_KeypadEnter
            0x1D => 0x3E, // ControlRight → kVK_RightControl
            0x20 => 0x4A, // AudioVolumeMute → kVK_Mute
            0x2E => 0x49, // AudioVolumeDown → kVK_VolumeDown
            0x30 => 0x48, // AudioVolumeUp → kVK_VolumeUp
            0x35 => 0x4B, // NumpadDivide → kVK_ANSI_KeypadDivide
            0x38 => 0x3D, // AltRight → kVK_RightOption
            0x45 => 0x47, // NumLock → kVK_ANSI_KeypadClear (where Macs have it)
            0x47 => 0x73, // Home
            0x48 => 0x7E, // ArrowUp
            0x49 => 0x74, // PageUp
            0x4B => 0x7B, // ArrowLeft
            0x4D => 0x7C, // ArrowRight
            0x4F => 0x77, // End
            0x50 => 0x7D, // ArrowDown
            0x51 => 0x79, // PageDown
            0x52 => 0x72, // Insert → kVK_Help
            0x53 => 0x75, // Delete → kVK_ForwardDelete
            0x5B => 0x37, // MetaLeft → kVK_Command
            0x5C => 0x36, // MetaRight → kVK_RightCommand
            0x5D => 0x6E, // ContextMenu → kVK_ContextualMenu
            _ => return None,
        }
    } else {
        match key.code {
            0x01 => 0x35, // Escape
            0x02 => 0x12, // Digit1
            0x03 => 0x13,
            0x04 => 0x14,
            0x05 => 0x15,
            0x06 => 0x17, // Digit5
            0x07 => 0x16, // Digit6
            0x08 => 0x1A, // Digit7
            0x09 => 0x1C, // Digit8
            0x0A => 0x19, // Digit9
            0x0B => 0x1D, // Digit0
            0x0C => 0x1B, // Minus
            0x0D => 0x18, // Equal
            0x0E => 0x33, // Backspace → kVK_Delete
            0x0F => 0x30, // Tab
            0x10 => 0x0C, // KeyQ
            0x11 => 0x0D, // KeyW
            0x12 => 0x0E, // KeyE
            0x13 => 0x0F, // KeyR
            0x14 => 0x11, // KeyT
            0x15 => 0x10, // KeyY
            0x16 => 0x20, // KeyU
            0x17 => 0x22, // KeyI
            0x18 => 0x1F, // KeyO
            0x19 => 0x23, // KeyP
            0x1A => 0x21, // BracketLeft
            0x1B => 0x1E, // BracketRight
            0x1C => 0x24, // Enter → kVK_Return
            0x1D => 0x3B, // ControlLeft → kVK_Control
            0x1E => 0x00, // KeyA
            0x1F => 0x01, // KeyS
            0x20 => 0x02, // KeyD
            0x21 => 0x03, // KeyF
            0x22 => 0x05, // KeyG
            0x23 => 0x04, // KeyH
            0x24 => 0x26, // KeyJ
            0x25 => 0x28, // KeyK
            0x26 => 0x25, // KeyL
            0x27 => 0x29, // Semicolon
            0x28 => 0x27, // Quote
            0x29 => 0x32, // Backquote → kVK_ANSI_Grave
            0x2A => 0x38, // ShiftLeft
            0x2B => 0x2A, // Backslash
            0x2C => 0x06, // KeyZ
            0x2D => 0x07, // KeyX
            0x2E => 0x08, // KeyC
            0x2F => 0x09, // KeyV
            0x30 => 0x0B, // KeyB
            0x31 => 0x2D, // KeyN
            0x32 => 0x2E, // KeyM
            0x33 => 0x2B, // Comma
            0x34 => 0x2F, // Period
            0x35 => 0x2C, // Slash
            0x36 => 0x3C, // ShiftRight
            0x37 => 0x43, // NumpadMultiply
            0x38 => 0x3A, // AltLeft → kVK_Option
            0x39 => 0x31, // Space
            0x3A => 0x39, // CapsLock
            0x3B => 0x7A, // F1
            0x3C => 0x78, // F2
            0x3D => 0x63, // F3
            0x3E => 0x76, // F4
            0x3F => 0x60, // F5
            0x40 => 0x61, // F6
            0x41 => 0x62, // F7
            0x42 => 0x64, // F8
            0x43 => 0x65, // F9
            0x44 => 0x6D, // F10
            0x47 => 0x59, // Numpad7
            0x48 => 0x5B, // Numpad8
            0x49 => 0x5C, // Numpad9
            0x4A => 0x4E, // NumpadSubtract
            0x4B => 0x56, // Numpad4
            0x4C => 0x57, // Numpad5
            0x4D => 0x58, // Numpad6
            0x4E => 0x45, // NumpadAdd
            0x4F => 0x53, // Numpad1
            0x50 => 0x54, // Numpad2
            0x51 => 0x55, // Numpad3
            0x52 => 0x52, // Numpad0
            0x53 => 0x41, // NumpadDecimal
            0x56 => 0x0A, // IntlBackslash → kVK_ISO_Section
            0x57 => 0x67, // F11
            0x58 => 0x6F, // F12
            0x59 => 0x51, // NumpadEqual
            0x64 => 0x69, // F13
            0x65 => 0x6B, // F14
            0x66 => 0x71, // F15
            0x67 => 0x6A, // F16
            0x68 => 0x40, // F17
            0x69 => 0x4F, // F18
            0x6A => 0x50, // F19
            0x6B => 0x5A, // F20
            0x70 => 0x68, // KanaMode → kVK_JIS_Kana
            0x73 => 0x5E, // IntlRo → kVK_JIS_Underscore
            0x79 => 0x68, // Convert → kVK_JIS_Kana
            0x7B => 0x66, // NonConvert → kVK_JIS_Eisu
            0x7D => 0x5D, // IntlYen → kVK_JIS_Yen
            0x7E => 0x5F, // NumpadComma → kVK_JIS_KeypadComma
            _ => return None,
        }
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keymap::scan_code;

    fn mac(code: &str) -> Option<u16> {
        scan_code(code).and_then(mac_key_code)
    }

    #[test]
    fn letters_digits_and_editing_keys() {
        assert_eq!(mac("KeyA"), Some(0x00));
        assert_eq!(mac("KeyC"), Some(0x08));
        assert_eq!(mac("KeyV"), Some(0x09));
        assert_eq!(mac("KeyQ"), Some(0x0C));
        assert_eq!(mac("Digit1"), Some(0x12));
        assert_eq!(mac("Digit0"), Some(0x1D));
        assert_eq!(mac("Enter"), Some(0x24));
        assert_eq!(mac("Backspace"), Some(0x33));
        assert_eq!(mac("Delete"), Some(0x75));
        assert_eq!(mac("Escape"), Some(0x35));
    }

    #[test]
    fn arrows_and_numpad_share_scan_codes_but_not_mac_keys() {
        assert_eq!(mac("ArrowUp"), Some(0x7E));
        assert_eq!(mac("Numpad8"), Some(0x5B));
        assert_eq!(mac("NumpadEnter"), Some(0x4C));
        assert_eq!(mac("Enter"), Some(0x24));
    }

    #[test]
    fn modifiers_map_to_mac_modifiers() {
        assert_eq!(mac("MetaLeft").and_then(Modifier::of), Some(Modifier::Command));
        assert_eq!(mac("MetaRight").and_then(Modifier::of), Some(Modifier::Command));
        assert_eq!(mac("ControlLeft").and_then(Modifier::of), Some(Modifier::Control));
        assert_eq!(mac("ControlRight").and_then(Modifier::of), Some(Modifier::Control));
        assert_eq!(mac("AltLeft").and_then(Modifier::of), Some(Modifier::Option));
        assert_eq!(mac("AltRight").and_then(Modifier::of), Some(Modifier::Option));
        assert_eq!(mac("ShiftLeft").and_then(Modifier::of), Some(Modifier::Shift));
        assert_eq!(mac("ShiftRight").and_then(Modifier::of), Some(Modifier::Shift));
        assert_eq!(mac("KeyA").and_then(Modifier::of), None);
    }

    #[test]
    fn keys_without_a_mac_twin_are_skipped() {
        assert_eq!(mac("PrintScreen"), None);
        assert_eq!(mac("ScrollLock"), None);
        assert_eq!(mac("MediaPlayPause"), None);
    }

    #[test]
    fn no_two_pc_keys_land_on_one_mac_key_by_accident() {
        // Convert and KanaMode both mean "Kana" on a Mac keyboard; every other key is unique.
        let codes = [
            "Escape", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7",
            "Digit8", "Digit9", "Digit0", "Minus", "Equal", "Backspace", "Tab", "KeyQ", "KeyW",
            "KeyE", "KeyR", "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP", "BracketLeft",
            "BracketRight", "Enter", "ControlLeft", "KeyA", "KeyS", "KeyD", "KeyF", "KeyG",
            "KeyH", "KeyJ", "KeyK", "KeyL", "Semicolon", "Quote", "Backquote", "ShiftLeft",
            "Backslash", "KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM", "Comma",
            "Period", "Slash", "ShiftRight", "AltLeft", "Space", "CapsLock", "F1", "F2", "F3",
            "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "ArrowUp", "ArrowDown",
            "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown", "Delete",
            "MetaLeft", "MetaRight", "AltRight", "ControlRight", "Numpad0", "Numpad5",
            "NumpadEnter", "NumpadAdd",
        ];
        let mut seen = std::collections::HashMap::new();
        for code in codes {
            let mac_code = mac(code).unwrap_or_else(|| panic!("{code} has no Mac key"));
            if let Some(other) = seen.insert(mac_code, code) {
                panic!("{code} and {other} both map to {mac_code:#x}");
            }
        }
    }
}
