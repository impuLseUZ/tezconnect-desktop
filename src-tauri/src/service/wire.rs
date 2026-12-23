//! Messages between the program and the helper: a kind byte, a length and the body.

use serde::{Deserialize, Serialize};

use super::pipe::Pipe;
use crate::input::RawInput;

/// Raised whenever the two sides would no longer understand each other: the service in
/// Program Files stays as it is when the program updates itself.
pub const PROTOCOL: u32 = 1;

const JSON: u8 = 0;
const PICTURE: u8 = 1;
const MAX_JSON: usize = 1024 * 1024;
/// Width or height of a picture at most.
const MAX_SIDE: u32 = 16384;

/// Program → helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum ToHelper {
    /// Apply these on the desktop that takes input now.
    Input { actions: Vec<RawInput> },
    /// Send pictures of this monitor whenever another desktop covers the user's own.
    Show { monitor: String },
}

/// Helper → program.
#[derive(Debug, PartialEq)]
pub enum ToApp {
    Note(Note),
    Picture { width: u32, height: u32, bgra: Vec<u8> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum Note {
    /// The helper is ready. `secure`: a UAC prompt, the lock screen or a screen saver
    /// is shown instead of the user's desktop.
    Desktop { secure: bool },
    /// Windows did not take some input.
    Refused,
}

fn bad(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string())
}

fn write(pipe: &Pipe, kind: u8, parts: &[&[u8]]) -> std::io::Result<()> {
    let length: usize = parts.iter().map(|p| p.len()).sum();
    let length = u32::try_from(length).map_err(|_| bad("message too long"))?;
    let mut head = [kind, 0, 0, 0, 0];
    head[1..].copy_from_slice(&length.to_le_bytes());
    pipe.write_all(&head)?;
    for part in parts {
        pipe.write_all(part)?;
    }
    Ok(())
}

fn head(pipe: &Pipe) -> std::io::Result<(u8, usize)> {
    let mut head = [0u8; 5];
    pipe.read_exact(&mut head)?;
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
    Ok((head[0], length as usize))
}

fn read_json<T: for<'a> Deserialize<'a>>(pipe: &Pipe, length: usize) -> std::io::Result<T> {
    if length > MAX_JSON {
        return Err(bad("message too long"));
    }
    let mut body = vec![0; length];
    pipe.read_exact(&mut body)?;
    // The text of the error could quote keys that were typed.
    serde_json::from_slice(&body).map_err(|_| bad("not a known message"))
}

pub fn send_to_helper(pipe: &Pipe, message: &ToHelper) -> std::io::Result<()> {
    write(pipe, JSON, &[&serde_json::to_vec(message)?])
}

pub fn read_from_app(pipe: &Pipe) -> std::io::Result<ToHelper> {
    match head(pipe)? {
        (JSON, length) => read_json(pipe, length),
        _ => Err(bad("not a known kind of message")),
    }
}

pub fn send_note(pipe: &Pipe, note: Note) -> std::io::Result<()> {
    write(pipe, JSON, &[&serde_json::to_vec(&note)?])
}

pub fn send_picture(pipe: &Pipe, width: u32, height: u32, bgra: &[u8]) -> std::io::Result<()> {
    write(pipe, PICTURE, &[&width.to_le_bytes(), &height.to_le_bytes(), bgra])
}

pub fn read_from_helper(pipe: &Pipe) -> std::io::Result<ToApp> {
    match head(pipe)? {
        (JSON, length) => Ok(ToApp::Note(read_json(pipe, length)?)),
        (PICTURE, length) => {
            let mut size = [0u8; 8];
            if length < size.len() {
                return Err(bad("picture without a size"));
            }
            pipe.read_exact(&mut size)?;
            let width = u32::from_le_bytes([size[0], size[1], size[2], size[3]]);
            let height = u32::from_le_bytes([size[4], size[5], size[6], size[7]]);
            let sides = 1..=MAX_SIDE;
            if !sides.contains(&width)
                || !sides.contains(&height)
                || width as usize * height as usize * 4 != length - size.len()
            {
                return Err(bad("picture of a wrong size"));
            }
            let mut bgra = vec![0; length - size.len()];
            pipe.read_exact(&mut bgra)?;
            Ok(ToApp::Picture { width, height, bgra })
        }
        _ => Err(bad("not a known kind of message")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keymap::scan_code;
    use crate::service::pipe::tests::pair;

    #[test]
    fn messages_arrive_as_sent() {
        let (server, client) = pair("wire");
        let input = ToHelper::Input {
            actions: vec![
                RawInput::MoveTo { x: -5, y: 7 },
                RawInput::Key { key: scan_code("KeyA").unwrap(), down: true },
            ],
        };
        let sent = input.clone();
        let app = std::thread::spawn(move || {
            send_to_helper(&client, &sent).unwrap();
            [read_from_helper(&client).unwrap(), read_from_helper(&client).unwrap()]
        });
        assert_eq!(read_from_app(&server).unwrap(), input);
        send_note(&server, Note::Desktop { secure: true }).unwrap();
        // Larger than the pipe's buffer.
        let bgra = vec![9; 1200 * 1000 * 4];
        send_picture(&server, 1200, 1000, &bgra).unwrap();
        assert_eq!(
            app.join().unwrap(),
            [ToApp::Note(Note::Desktop { secure: true }), ToApp::Picture { width: 1200, height: 1000, bgra }]
        );
    }

    #[test]
    fn nonsense_is_refused() {
        let (server, client) = pair("nonsense");
        client.write_all(&[0, 255, 255, 255, 255]).unwrap();
        assert!(read_from_app(&server).is_err());
        let (server, client) = pair("nonsense-picture");
        // 3 × 3 pixels announced, one sent.
        write(&server, PICTURE, &[&3u32.to_le_bytes(), &3u32.to_le_bytes(), &[0; 4]]).unwrap();
        assert!(read_from_helper(&client).is_err());
    }
}
