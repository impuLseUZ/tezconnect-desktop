//! Text in the clipboard, shared with the other computer during a session.
//!
//! While mouse and keyboard control is allowed, text copied on one side becomes the
//! clipboard text on the other, both ways ([`ClipboardSync`]). Only plain text; what was
//! copied before sharing started is never sent, and text that password managers mark
//! as private is skipped. The text itself is never written to the log.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
use x11 as platform;

/// Longest text shared, in UTF-8 bytes.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

/// How often the clipboard is checked for a change (only a counter is read).
const POLL: Duration = Duration::from_millis(300);

/// Something new was copied on this computer (also the viewer's `clipboard://copied`
/// event: `{"kind":"text","text":…}` or `{"kind":"tooLarge"}`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", content = "text", rename_all = "camelCase")]
pub enum Copied {
    /// Text to send to the other computer.
    Text(String),
    /// Text longer than [`MAX_TEXT_BYTES`]: not sent.
    TooLarge,
}

/// What the clipboard holds, as read by the platform code.
#[derive(Debug, PartialEq, Eq)]
enum Content {
    Text(String),
    TooLarge,
    /// Marked private by the app that copied it (password managers).
    Private,
    /// Not text (a picture, files) or empty.
    Other,
}

/// Remembers the last text that went either way, so text just received from the other
/// computer is not sent back to it when it shows up in the clipboard here.
#[derive(Default)]
struct Echo {
    last: Option<u64>,
}

impl Echo {
    fn received(&mut self, text: &str) {
        self.last = Some(digest(text));
    }

    /// Text copied here: whether it is news for the other computer.
    fn copied(&mut self, text: &str) -> bool {
        let digest = digest(text);
        if self.last == Some(digest) {
            return false;
        }
        self.last = Some(digest);
        true
    }
}

fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

enum Command {
    Write(String),
}

/// Watches the clipboard here and writes text from the other computer into it, on a
/// thread of its own. Stops when dropped.
pub struct ClipboardSync {
    commands: Sender<Command>,
}

impl ClipboardSync {
    /// Starts watching; `on_copied` runs on the watcher thread for each new copy here.
    pub fn start(mut on_copied: impl FnMut(Copied) + Send + 'static) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                // Whatever is in the clipboard now was copied before sharing started.
                let mut seen = platform::change_count();
                let mut echo = Echo::default();
                let mut private_logged = false;
                loop {
                    match rx.recv_timeout(POLL) {
                        Ok(Command::Write(text)) => {
                            echo.received(&text);
                            match platform::write(&text) {
                                Ok(()) => tracing::info!(chars = text.chars().count(), "clipboard: text from the other computer"),
                                Err(e) => tracing::warn!("clipboard: cannot put the text from the other computer here: {e}"),
                            }
                            seen = platform::change_count();
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            let now = platform::change_count();
                            if now == seen {
                                continue;
                            }
                            seen = now;
                            match platform::read() {
                                Ok(Content::Text(text)) => {
                                    if echo.copied(&text) {
                                        tracing::info!(chars = text.chars().count(), "clipboard: text copied here is sent");
                                        on_copied(Copied::Text(text));
                                    }
                                }
                                Ok(Content::TooLarge) => {
                                    tracing::info!("clipboard: the text copied here is too long to send");
                                    on_copied(Copied::TooLarge);
                                }
                                Ok(Content::Private) if !private_logged => {
                                    private_logged = true;
                                    tracing::info!("clipboard: text marked private by the app that copied it is not sent");
                                }
                                Ok(Content::Private | Content::Other) => {}
                                Err(e) => tracing::debug!("clipboard: cannot read: {e}"),
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self { commands })
    }

    /// Puts text from the other computer into the clipboard here.
    pub fn write(&self, text: String) {
        let _ = self.commands.send(Command::Write(text));
    }
}

/// The viewer's side: its interface turns sharing on while the host allows control,
/// sends what [`COPIED_EVENT`] reports and hands over the host's text.
#[derive(Default)]
pub struct ViewerClipboard {
    sync: std::sync::Mutex<Option<ClipboardSync>>,
}

/// Event with a [`Copied`] on the viewer's computer.
pub const COPIED_EVENT: &str = "clipboard://copied";

impl ViewerClipboard {
    /// Turns sharing on (with what to do on each copy here) or off.
    pub fn set(&self, on: Option<Box<dyn FnMut(Copied) + Send>>) -> std::io::Result<()> {
        let mut sync = self
            .sync
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match on {
            Some(on_copied) if sync.is_none() => {
                *sync = Some(ClipboardSync::start(on_copied)?);
                tracing::info!("clipboard sharing started");
            }
            None if sync.is_some() => {
                *sync = None;
                tracing::info!("clipboard sharing stopped");
            }
            _ => {}
        }
        Ok(())
    }

    /// Text from the host; false when sharing is off.
    pub fn write(&self, text: String) -> bool {
        let sync = self
            .sync
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match sync.as_ref() {
            Some(sync) => {
                sync.write(text);
                true
            }
            None => false,
        }
    }
}

/// Other platforms have no clipboard access yet: nothing is read or written.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use super::Content;

    pub fn change_count() -> u64 {
        0
    }

    pub fn read() -> std::io::Result<Content> {
        Ok(Content::Other)
    }

    pub fn write(_text: &str) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_received_is_not_sent_back() {
        let mut echo = Echo::default();
        echo.received("from there");
        assert!(!echo.copied("from there"));
        assert!(echo.copied("typed here"));
        assert!(!echo.copied("typed here"));
        assert!(echo.copied("from there"));
    }
}
