//! Marks a received file as coming from another computer, as browsers do with
//! downloads: Windows then asks before running a program from it (SmartScreen,
//! Office Protected View), macOS shows its Gatekeeper check.

use std::path::Path;

/// Best effort: a file system without the mark (FAT on a USB stick) keeps the file as is.
pub fn downloaded(path: &Path) {
    if let Err(e) = platform::mark(path) {
        tracing::debug!("received file not marked as downloaded: {e}");
    }
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    /// The `Zone.Identifier` stream with zone 3 (Internet), the "Mark of the Web".
    pub fn mark(path: &Path) -> std::io::Result<()> {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;

    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSDictionary, NSString, NSURL, NSURLQuarantinePropertiesKey};

    /// The quarantine properties (`com.apple.quarantine`) with this app as the agent.
    pub fn mark(path: &Path) -> std::io::Result<()> {
        autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let keys = [
                NSString::from_str("LSQuarantineAgentName"),
                NSString::from_str("LSQuarantineType"),
            ];
            let values = [
                NSString::from_str("Tez Connect"),
                NSString::from_str("LSQuarantineTypeOtherDownload"),
            ];
            let properties = NSDictionary::from_retained_objects(
                &keys.iter().map(|k| &**k).collect::<Vec<_>>(),
                &values,
            );
            // SAFETY: the value is a dictionary of strings, as this key expects.
            unsafe {
                url.setResourceValue_forKey_error(Some(&properties), NSURLQuarantinePropertiesKey)
            }
            .map_err(|e| std::io::Error::other(e.localizedDescription().to_string()))
        })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn mark(_path: &std::path::Path) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn writes_the_zone_stream() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("setup.exe");
        std::fs::write(&file, b"MZ").unwrap();
        super::downloaded(&file);
        let mut stream = file.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let text = std::fs::read_to_string(stream).unwrap();
        assert!(text.contains("ZoneId=3"));
        assert_eq!(std::fs::read(&file).unwrap(), b"MZ");
    }
}
