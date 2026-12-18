//! Splits a TURN TCP/TLS byte stream into whole messages (RFC 8656 §12.5): STUN messages
//! carry their own length, ChannelData messages are padded to a multiple of four bytes.
//! A read may end anywhere, so incomplete data waits for the next read.

use super::codec::HEADER_LEN;

/// A complete message from the stream: a STUN message or a ChannelData message
/// (without the TCP padding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame(pub Vec<u8>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramingError;

#[derive(Default)]
pub struct StreamFramer {
    buf: Vec<u8>,
}

/// Messages larger than this cannot come from a sane TURN server.
const MAX_BUFFERED: usize = 256 * 1024;

impl StreamFramer {
    pub fn push(&mut self, data: &[u8]) -> Result<(), FramingError> {
        if self.buf.len() + data.len() > MAX_BUFFERED {
            return Err(FramingError);
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }

    /// The next complete message, `Ok(None)` while more bytes are needed, or an error when
    /// the stream is not TURN (the connection should be dropped).
    pub fn next_frame(&mut self) -> Result<Option<Frame>, FramingError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = usize::from(u16::from_be_bytes([self.buf[2], self.buf[3]]));
        let (message, consumed) = match self.buf[0] >> 6 {
            // STUN: two zero bits, a 20-byte header and a body of `len` bytes.
            0b00 => {
                if len % 4 != 0 {
                    return Err(FramingError);
                }
                (HEADER_LEN + len, HEADER_LEN + len)
            }
            // ChannelData: 4-byte header, payload, padding to 4 over TCP.
            0b01 => (4 + len, (4 + len).next_multiple_of(4)),
            _ => return Err(FramingError),
        };
        if self.buf.len() < consumed {
            return Ok(None);
        }
        let frame = self.buf[..message].to_vec();
        self.buf.drain(..consumed);
        Ok(Some(Frame(frame)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::codec::{Class, MessageBuilder, attr, encode_channel_data, method};
    use super::*;

    fn stun() -> Vec<u8> {
        MessageBuilder::new(method::BINDING, Class::Success, &[1; 12])
            .add(attr::USERNAME, b"abcde")
            .build()
    }

    #[test]
    fn splits_messages_across_arbitrary_reads() {
        let a = stun();
        let b = encode_channel_data(0x4000, b"xyz", true); // 3 bytes + 1 padding
        let c = encode_channel_data(0x4001, b"0123", true);
        let stream: Vec<u8> = [a.clone(), b.clone(), c.clone()].concat();
        // Every split point, byte by byte as the worst case.
        for chunk in [1, 2, 3, 5, 7, stream.len()] {
            let mut framer = StreamFramer::default();
            let mut frames = Vec::new();
            for piece in stream.chunks(chunk) {
                framer.push(piece).unwrap();
                while let Some(f) = framer.next_frame().unwrap() {
                    frames.push(f.0);
                }
            }
            assert_eq!(frames, vec![a.clone(), b[..7].to_vec(), c.clone()], "chunk {chunk}");
        }
    }

    #[test]
    fn waits_for_padding_of_channel_data() {
        let mut framer = StreamFramer::default();
        let b = encode_channel_data(0x4000, b"xyz", true);
        framer.push(&b[..7]).unwrap();
        // The payload is complete but the padding byte is not here yet.
        assert_eq!(framer.next_frame(), Ok(None));
        framer.push(&b[7..]).unwrap();
        assert_eq!(framer.next_frame(), Ok(Some(Frame(b[..7].to_vec()))));
    }

    #[test]
    fn rejects_garbage() {
        let mut framer = StreamFramer::default();
        framer.push(&[0xFF, 0, 0, 0]).unwrap();
        assert_eq!(framer.next_frame(), Err(FramingError));
        let mut framer = StreamFramer::default();
        framer.push(&[0x00, 0x01, 0x00, 0x03]).unwrap();
        assert_eq!(framer.next_frame(), Err(FramingError));
    }
}
