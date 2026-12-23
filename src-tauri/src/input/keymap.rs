//! `KeyboardEvent.code` (a key's physical position) → PC keyboard scan code.
//!
//! Scan codes name keys by position, not by the character they type, so the host's own
//! layout decides the character: Russian on the host types Russian whatever layout
//! the viewer uses. Codes are scan code set 1; `extended` keys carry the E0 prefix.

use serde::{Deserialize, Serialize};

/// A key as Windows `SendInput` takes it with `KEYEVENTF_SCANCODE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScanCode {
    pub code: u16,
    pub extended: bool,
}

const fn key(code: u16) -> Option<ScanCode> {
    Some(ScanCode { code, extended: false })
}

const fn ext(code: u16) -> Option<ScanCode> {
    Some(ScanCode { code, extended: true })
}

/// The scan code for a `KeyboardEvent.code`, or `None` for keys that cannot be sent
/// this way (Pause, browser and launcher keys, unknown names).
pub fn scan_code(code: &str) -> Option<ScanCode> {
    match code {
        "Escape" => key(0x01),
        "Digit1" => key(0x02),
        "Digit2" => key(0x03),
        "Digit3" => key(0x04),
        "Digit4" => key(0x05),
        "Digit5" => key(0x06),
        "Digit6" => key(0x07),
        "Digit7" => key(0x08),
        "Digit8" => key(0x09),
        "Digit9" => key(0x0A),
        "Digit0" => key(0x0B),
        "Minus" => key(0x0C),
        "Equal" => key(0x0D),
        "Backspace" => key(0x0E),
        "Tab" => key(0x0F),
        "KeyQ" => key(0x10),
        "KeyW" => key(0x11),
        "KeyE" => key(0x12),
        "KeyR" => key(0x13),
        "KeyT" => key(0x14),
        "KeyY" => key(0x15),
        "KeyU" => key(0x16),
        "KeyI" => key(0x17),
        "KeyO" => key(0x18),
        "KeyP" => key(0x19),
        "BracketLeft" => key(0x1A),
        "BracketRight" => key(0x1B),
        "Enter" => key(0x1C),
        "ControlLeft" => key(0x1D),
        "KeyA" => key(0x1E),
        "KeyS" => key(0x1F),
        "KeyD" => key(0x20),
        "KeyF" => key(0x21),
        "KeyG" => key(0x22),
        "KeyH" => key(0x23),
        "KeyJ" => key(0x24),
        "KeyK" => key(0x25),
        "KeyL" => key(0x26),
        "Semicolon" => key(0x27),
        "Quote" => key(0x28),
        "Backquote" => key(0x29),
        "ShiftLeft" => key(0x2A),
        "Backslash" => key(0x2B),
        "KeyZ" => key(0x2C),
        "KeyX" => key(0x2D),
        "KeyC" => key(0x2E),
        "KeyV" => key(0x2F),
        "KeyB" => key(0x30),
        "KeyN" => key(0x31),
        "KeyM" => key(0x32),
        "Comma" => key(0x33),
        "Period" => key(0x34),
        "Slash" => key(0x35),
        "ShiftRight" => key(0x36),
        "NumpadMultiply" => key(0x37),
        "AltLeft" => key(0x38),
        "Space" => key(0x39),
        "CapsLock" => key(0x3A),
        "F1" => key(0x3B),
        "F2" => key(0x3C),
        "F3" => key(0x3D),
        "F4" => key(0x3E),
        "F5" => key(0x3F),
        "F6" => key(0x40),
        "F7" => key(0x41),
        "F8" => key(0x42),
        "F9" => key(0x43),
        "F10" => key(0x44),
        "ScrollLock" => key(0x46),
        "Numpad7" => key(0x47),
        "Numpad8" => key(0x48),
        "Numpad9" => key(0x49),
        "NumpadSubtract" => key(0x4A),
        "Numpad4" => key(0x4B),
        "Numpad5" => key(0x4C),
        "Numpad6" => key(0x4D),
        "NumpadAdd" => key(0x4E),
        "Numpad1" => key(0x4F),
        "Numpad2" => key(0x50),
        "Numpad3" => key(0x51),
        "Numpad0" => key(0x52),
        "NumpadDecimal" => key(0x53),
        "IntlBackslash" => key(0x56),
        "F11" => key(0x57),
        "F12" => key(0x58),
        "NumpadEqual" => key(0x59),
        "F13" => key(0x64),
        "F14" => key(0x65),
        "F15" => key(0x66),
        "F16" => key(0x67),
        "F17" => key(0x68),
        "F18" => key(0x69),
        "F19" => key(0x6A),
        "F20" => key(0x6B),
        "F21" => key(0x6C),
        "F22" => key(0x6D),
        "F23" => key(0x6E),
        "KanaMode" => key(0x70),
        "IntlRo" => key(0x73),
        "F24" => key(0x76),
        "Convert" => key(0x79),
        "NonConvert" => key(0x7B),
        "IntlYen" => key(0x7D),
        "NumpadComma" => key(0x7E),
        // E0-prefixed keys.
        "MediaTrackPrevious" => ext(0x10),
        "MediaTrackNext" => ext(0x19),
        "NumpadEnter" => ext(0x1C),
        "ControlRight" => ext(0x1D),
        "AudioVolumeMute" => ext(0x20),
        "MediaPlayPause" => ext(0x22),
        "MediaStop" => ext(0x24),
        "AudioVolumeDown" => ext(0x2E),
        "AudioVolumeUp" => ext(0x30),
        "NumpadDivide" => ext(0x35),
        "PrintScreen" => ext(0x37),
        "AltRight" => ext(0x38),
        "NumLock" => ext(0x45),
        "Home" => ext(0x47),
        "ArrowUp" => ext(0x48),
        "PageUp" => ext(0x49),
        "ArrowLeft" => ext(0x4B),
        "ArrowRight" => ext(0x4D),
        "End" => ext(0x4F),
        "ArrowDown" => ext(0x50),
        "PageDown" => ext(0x51),
        "Insert" => ext(0x52),
        "Delete" => ext(0x53),
        "MetaLeft" => ext(0x5B),
        "MetaRight" => ext(0x5C),
        "ContextMenu" => ext(0x5D),
        _ => None,
    }
}

/// Every name [`scan_code`] knows.
const NAMES: &[&str] = &[
    "Escape", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
    "Digit9", "Digit0", "Minus", "Equal", "Backspace", "Tab", "KeyQ", "KeyW", "KeyE", "KeyR",
    "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP", "BracketLeft", "BracketRight", "Enter",
    "ControlLeft", "KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL",
    "Semicolon", "Quote", "Backquote", "ShiftLeft", "Backslash", "KeyZ", "KeyX", "KeyC", "KeyV",
    "KeyB", "KeyN", "KeyM", "Comma", "Period", "Slash", "ShiftRight", "NumpadMultiply",
    "AltLeft", "Space", "CapsLock", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10",
    "ScrollLock", "Numpad7", "Numpad8", "Numpad9", "NumpadSubtract", "Numpad4", "Numpad5",
    "Numpad6", "NumpadAdd", "Numpad1", "Numpad2", "Numpad3", "Numpad0", "NumpadDecimal",
    "IntlBackslash", "F11", "F12", "NumpadEqual", "F13", "F14", "F15", "F16", "F17", "F18",
    "F19", "F20", "F21", "F22", "F23", "KanaMode", "IntlRo", "F24", "Convert", "NonConvert",
    "IntlYen", "NumpadComma", "MediaTrackPrevious", "MediaTrackNext", "NumpadEnter",
    "ControlRight", "AudioVolumeMute", "MediaPlayPause", "MediaStop", "AudioVolumeDown",
    "AudioVolumeUp", "NumpadDivide", "PrintScreen", "AltRight", "NumLock", "Home", "ArrowUp",
    "PageUp", "ArrowLeft", "ArrowRight", "End", "ArrowDown", "PageDown", "Insert", "Delete",
    "MetaLeft", "MetaRight", "ContextMenu",
];

/// The `KeyboardEvent.code` of a scan code: [`scan_code`] the other way round.
pub fn code_name(key: ScanCode) -> Option<&'static str> {
    NAMES.iter().copied().find(|name| scan_code(name) == Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_codes_match_both_ways() {
        for name in NAMES {
            let key = scan_code(name).unwrap_or_else(|| panic!("{name} has no scan code"));
            assert_eq!(code_name(key), Some(*name));
        }
        // Each line of the table above has its name in the list.
        let table = include_str!("keymap.rs").split("#[cfg(test)]").next().unwrap();
        let lines = table.lines().filter(|l| l.contains("\" => key(") || l.contains("\" => ext("));
        assert_eq!(lines.count(), NAMES.len());
    }

    #[test]
    fn letters_digits_and_modifiers() {
        assert_eq!(scan_code("KeyA"), key(0x1E));
        assert_eq!(scan_code("KeyZ"), key(0x2C));
        assert_eq!(scan_code("Digit0"), key(0x0B));
        assert_eq!(scan_code("ShiftLeft"), key(0x2A));
        assert_eq!(scan_code("F12"), key(0x58));
    }

    #[test]
    fn the_extended_twins_differ_from_the_main_keys() {
        assert_eq!(scan_code("ControlRight"), ext(0x1D));
        assert_eq!(scan_code("ControlLeft"), key(0x1D));
        assert_eq!(scan_code("NumpadEnter"), ext(0x1C));
        assert_eq!(scan_code("Enter"), key(0x1C));
        // The arrows share codes with the numpad digits; only the prefix tells them apart.
        assert_eq!(scan_code("ArrowUp"), ext(0x48));
        assert_eq!(scan_code("Numpad8"), key(0x48));
        assert_eq!(scan_code("Delete"), ext(0x53));
        assert_eq!(scan_code("NumpadDecimal"), key(0x53));
    }

    #[test]
    fn unknown_keys_are_skipped() {
        assert_eq!(scan_code("Pause"), None);
        assert_eq!(scan_code("BrowserBack"), None);
        assert_eq!(scan_code("keya"), None);
        assert_eq!(scan_code(""), None);
    }
}
