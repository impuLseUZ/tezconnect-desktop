//! PC scan codes → Linux key codes (`linux/input-event-codes.h`), which X11 and the
//! Wayland portal name keys by.

use super::keymap::ScanCode;

/// The Linux key code for a key; `None` for keys Linux has no code for.
pub fn key_code(key: ScanCode) -> Option<u16> {
    let ScanCode { code, extended } = key;
    if !extended {
        return Some(match code {
            // Linux took its first codes from the same table.
            0x01..=0x53 | 0x56..=0x58 => code,
            0x59 => 117,                       // KEY_KPEQUAL
            0x64..=0x6E => code - 0x64 + 183,  // KEY_F13…KEY_F23
            0x76 => 194,                       // KEY_F24
            0x70 => 93,                        // KEY_KATAKANAHIRAGANA
            0x73 => 89,                        // KEY_RO
            0x79 => 92,                        // KEY_HENKAN
            0x7B => 94,                        // KEY_MUHENKAN
            0x7D => 124,                       // KEY_YEN
            0x7E => 121,                       // KEY_KPCOMMA
            _ => return None,
        });
    }
    Some(match code {
        0x10 => 165, // KEY_PREVIOUSSONG
        0x19 => 163, // KEY_NEXTSONG
        0x1C => 96,  // KEY_KPENTER
        0x1D => 97,  // KEY_RIGHTCTRL
        0x20 => 113, // KEY_MUTE
        0x22 => 164, // KEY_PLAYPAUSE
        0x24 => 166, // KEY_STOPCD
        0x2E => 114, // KEY_VOLUMEDOWN
        0x30 => 115, // KEY_VOLUMEUP
        0x35 => 98,  // KEY_KPSLASH
        0x37 => 99,  // KEY_SYSRQ
        0x38 => 100, // KEY_RIGHTALT
        0x45 => 69,  // KEY_NUMLOCK
        0x47 => 102, // KEY_HOME
        0x48 => 103, // KEY_UP
        0x49 => 104, // KEY_PAGEUP
        0x4B => 105, // KEY_LEFT
        0x4D => 106, // KEY_RIGHT
        0x4F => 107, // KEY_END
        0x50 => 108, // KEY_DOWN
        0x51 => 109, // KEY_PAGEDOWN
        0x52 => 110, // KEY_INSERT
        0x53 => 111, // KEY_DELETE
        0x5B => 125, // KEY_LEFTMETA
        0x5C => 126, // KEY_RIGHTMETA
        0x5D => 127, // KEY_COMPOSE
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keymap::scan_code;

    #[test]
    fn every_ordinary_key_has_a_code_of_its_own() {
        let known = [
            ("KeyA", 30), ("Enter", 28), ("NumpadEnter", 96), ("F11", 87), ("F24", 194), ("IntlBackslash", 86),
            ("ControlRight", 97), ("AltRight", 100), ("MetaLeft", 125), ("ArrowUp", 103), ("Numpad8", 72),
            ("Delete", 111), ("ContextMenu", 127), ("NumLock", 69), ("PrintScreen", 99),
        ];
        let mut seen = std::collections::HashSet::new();
        for (name, code) in known {
            assert_eq!(key_code(scan_code(name).unwrap()), Some(code), "{name}");
            assert!(seen.insert(code));
        }
    }
}
