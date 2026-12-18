//! Minimal H.264 Annex-B helpers: NAL splitting, parameter-set detection and the
//! RFC 6381 codec string (`avc1.PPCCLL`) needed by WebCodecs and SDP.

pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;

/// Iterates over NAL units (without start codes) in an Annex-B buffer.
pub fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (k, &start) in starts.iter().enumerate() {
        let mut end = starts
            .get(k + 1)
            .map(|&next| next - 3)
            .unwrap_or(data.len());
        // A 4-byte start code leaves one extra zero before the next 00 00 01.
        while end > start && data[end - 1] == 0 && k + 1 < starts.len() {
            end -= 1;
        }
        if end > start {
            units.push(&data[start..end]);
        }
    }
    units.into_iter()
}

pub fn nal_type(nal: &[u8]) -> Option<u8> {
    nal.first().map(|b| b & 0x1f)
}

pub fn contains_nal(data: &[u8], kind: u8) -> bool {
    nal_units(data).any(|n| nal_type(n) == Some(kind))
}

pub fn find_sps(data: &[u8]) -> Option<&[u8]> {
    nal_units(data).find(|n| nal_type(n) == Some(NAL_SPS))
}

/// `avc1.PPCCLL` from an SPS NAL unit (header byte included).
pub fn codec_string(sps: &[u8]) -> Option<String> {
    if sps.len() < 4 || nal_type(sps) != Some(NAL_SPS) {
        return None;
    }
    Some(format!("avc1.{:02X}{:02X}{:02X}", sps[1], sps[2], sps[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPS (constrained baseline, level 4.0), PPS, IDR slice, with mixed start codes.
    const SAMPLE: &[u8] = &[
        0, 0, 0, 1, 0x67, 0x42, 0xE0, 0x28, 0xAA, //
        0, 0, 1, 0x68, 0xCE, 0x38, 0x80, //
        0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x10,
    ];

    #[test]
    fn splits_nal_units() {
        let units: Vec<_> = nal_units(SAMPLE).collect();
        assert_eq!(units.len(), 3);
        assert_eq!(nal_type(units[0]), Some(NAL_SPS));
        assert_eq!(nal_type(units[1]), Some(NAL_PPS));
        assert_eq!(nal_type(units[2]), Some(NAL_IDR));
        assert_eq!(units[1], &[0x68, 0xCE, 0x38, 0x80]);
        // Trailing zero bytes inside the last NAL are payload, not padding.
        assert_eq!(units[2], &[0x65, 0x88, 0x84, 0x00, 0x10]);
    }

    #[test]
    fn detects_parameter_sets_and_codec_string() {
        assert!(contains_nal(SAMPLE, NAL_SPS));
        assert!(contains_nal(SAMPLE, NAL_IDR));
        assert!(!contains_nal(&SAMPLE[16..], NAL_SPS));
        let sps = find_sps(SAMPLE).unwrap();
        assert_eq!(codec_string(sps).as_deref(), Some("avc1.42E028"));
        assert_eq!(codec_string(&[0x68, 1, 2, 3]), None);
    }

    #[test]
    fn empty_and_garbage_input() {
        assert_eq!(nal_units(&[]).count(), 0);
        assert_eq!(nal_units(&[1, 2, 3, 4]).count(), 0);
    }
}
