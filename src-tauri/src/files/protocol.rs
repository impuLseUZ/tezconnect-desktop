//! Messages on the `files` data channel, in both directions.
//!
//! Text messages are JSON objects tagged by `"t"`; the bytes of a file follow its
//! `file` message as binary messages, in order, and belong to the one file being
//! received (each side sends one file at a time). Messages about one's own file
//! (`file`, `end`, `cancel`) and about the other side's file (`saved`, `refused`)
//! have different names, so the ids of the two directions never mix.

use serde::{Deserialize, Serialize};

/// Longest text message accepted; a file message with a long name stays well below.
pub const MAX_MESSAGE_BYTES: usize = 2048;
/// Longest file name accepted, in characters (most file systems allow 255).
pub const MAX_NAME_CHARS: usize = 255;
/// Largest file size accepted: what a JavaScript number holds exactly.
pub const MAX_FILE_SIZE: u64 = (1 << 53) - 1;

/// Why a file was not taken, or no longer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefuseReason {
    /// File transfer is not possible now: control is not allowed or the setting is off.
    Off,
    /// The file could not be saved (no space, no access).
    Error,
    /// The person on the receiving side stopped it.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum FileMessage {
    /// Sender: a file starts; its bytes follow.
    File { id: u32, name: String, size: u64 },
    /// Sender: all bytes of the file were sent.
    End { id: u32 },
    /// Sender: stopped sending the file.
    Cancel { id: u32 },
    /// Receiver: the file was saved.
    Saved { id: u32 },
    /// Receiver: the file was not taken or not saved.
    Refused { id: u32, reason: RefuseReason },
}

impl FileMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Parses and checks one text message; `None` for anything malformed.
pub fn parse(data: &[u8]) -> Option<FileMessage> {
    if data.len() > MAX_MESSAGE_BYTES {
        return None;
    }
    let message: FileMessage = serde_json::from_slice(data).ok()?;
    if let FileMessage::File { name, size, .. } = &message {
        let chars = name.chars().count();
        if chars == 0 || chars > MAX_NAME_CHARS || *size > MAX_FILE_SIZE || name.contains('\0') {
            return None;
        }
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let messages = [
            FileMessage::File {
                id: 1,
                name: "отчёт.pdf".into(),
                size: 12,
            },
            FileMessage::End { id: 1 },
            FileMessage::Cancel { id: 2 },
            FileMessage::Saved { id: 3 },
            FileMessage::Refused {
                id: 4,
                reason: RefuseReason::Off,
            },
        ];
        for m in messages {
            assert_eq!(parse(m.to_json().as_bytes()), Some(m));
        }
        assert_eq!(
            FileMessage::Refused {
                id: 4,
                reason: RefuseReason::Cancelled
            }
            .to_json(),
            r#"{"t":"refused","id":4,"reason":"cancelled"}"#
        );
        assert_eq!(
            FileMessage::File {
                id: 1,
                name: "a".into(),
                size: 2
            }
            .to_json(),
            r#"{"t":"file","id":1,"name":"a","size":2}"#
        );
    }

    #[test]
    fn refuses_odd_messages() {
        assert_eq!(parse(br#"{"t":"file","id":1,"name":"","size":1}"#), None);
        assert_eq!(
            parse(br#"{"t":"file","id":1,"name":"a\u0000b","size":1}"#),
            None
        );
        assert_eq!(
            parse(br#"{"t":"file","id":1,"name":"a","size":9007199254740992}"#),
            None
        );
        assert_eq!(parse(br#"{"t":"file","id":-1,"name":"a","size":1}"#), None);
        assert_eq!(parse(br#"{"t":"end"}"#), None);
        assert_eq!(parse(br#"{"t":"saved","id":1,"extra":true}"#), None);
        assert_eq!(parse(br#"{"t":"refused","id":1,"reason":"maybe"}"#), None);
        assert_eq!(parse(b"not json"), None);
        let long = format!(
            r#"{{"t":"file","id":1,"name":"{}","size":1}}"#,
            "a".repeat(256)
        );
        assert_eq!(parse(long.as_bytes()), None);
    }
}
