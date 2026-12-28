//! X11 clipboard: plain text of the `CLIPBOARD` selection.
//!
//! There is no store to put text into: the program that copied it hands it out for as
//! long as it runs. So one thread with a hidden window lives until the program ends; it
//! counts the changes, asks other programs for their text and answers for ours. In a
//! Wayland session the compositor passes text between X11 and Wayland programs.

use std::io;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, GetPropertyReply, PropMode,
    Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::{Content, MAX_TEXT_BYTES};
use crate::error::{AppError, AppResult};
use crate::linux::{X11Context, connect};

/// How long another program may take to hand over what it copied.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        UTF8_STRING,
        INCR,
        PLAIN_TEXT: b"text/plain;charset=utf-8",
        // Set by password managers (a KDE convention others follow).
        PASSWORD_HINT: b"x-kde-passwordManagerHint",
        TRANSFER: b"TEZ_CONNECT_CLIPBOARD",
    }
}

static CLIPBOARD: OnceLock<Option<Clipboard>> = OnceLock::new();

fn clipboard() -> io::Result<&'static Clipboard> {
    CLIPBOARD
        .get_or_init(|| Clipboard::open().inspect_err(|e| tracing::warn!("clipboard: {e}")).ok())
        .as_ref()
        .ok_or_else(|| io::Error::other("no clipboard"))
}

/// Changes every time anything is copied.
pub fn change_count() -> u64 {
    clipboard().map(Clipboard::change_count).unwrap_or(0)
}

pub fn read() -> io::Result<Content> {
    clipboard()?.read()
}

pub fn write(text: &str) -> io::Result<()> {
    clipboard()?.write(text.to_owned())
}

enum Command {
    Read(mpsc::Sender<AppResult<Content>>),
    Write(String, mpsc::Sender<AppResult<()>>),
}

struct Clipboard {
    conn: Arc<RustConnection>,
    window: Window,
    wake: Atom,
    commands: mpsc::Sender<Command>,
    changes: Arc<AtomicU64>,
}

impl Clipboard {
    fn open() -> AppResult<Self> {
        let (conn, screen) = connect()?;
        let atoms = Atoms::new(&conn).x11("clipboard")?.reply().x11("clipboard")?;
        conn.xfixes_query_version(5, 0).x11("XFixes")?.reply().x11("XFixes")?;
        let window = conn.generate_id().x11("clipboard")?;
        let root = conn.setup().roots[screen].root;
        let events = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        conn.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, x11rb::COPY_FROM_PARENT, &events)
            .x11("clipboard")?
            .check()
            .x11("clipboard")?;
        let changes = SelectionEventMask::SET_SELECTION_OWNER
            | SelectionEventMask::SELECTION_WINDOW_DESTROY
            | SelectionEventMask::SELECTION_CLIENT_CLOSE;
        conn.xfixes_select_selection_input(window, atoms.CLIPBOARD, changes)
            .x11("clipboard")?
            .check()
            .x11("clipboard")?;
        let conn = Arc::new(conn);
        let (commands, rx) = mpsc::channel();
        let count = Arc::new(AtomicU64::new(1));
        let mut worker = Worker { conn: Arc::clone(&conn), window, atoms, changes: Arc::clone(&count), own: None };
        std::thread::Builder::new()
            .name("x11-clipboard".into())
            .spawn(move || {
                if let Err(e) = worker.run(&rx) {
                    tracing::warn!("clipboard sharing is over: {e}");
                }
            })
            .map_err(AppError::from)?;
        Ok(Self { conn, window, wake: atoms.TRANSFER, commands, changes: count })
    }

    fn change_count(&self) -> u64 {
        self.changes.load(Ordering::Relaxed)
    }

    fn read(&self) -> io::Result<Content> {
        self.ask(Command::Read)
    }

    fn write(&self, text: String) -> io::Result<()> {
        self.ask(|reply| Command::Write(text, reply))
    }

    fn ask<T>(&self, command: impl FnOnce(mpsc::Sender<AppResult<T>>) -> Command) -> io::Result<T> {
        let (reply, answer) = mpsc::channel();
        self.commands.send(command(reply)).map_err(io::Error::other)?;
        // The thread waits for the X server: a message to its window wakes it.
        let wake = ClientMessageEvent::new(32, self.window, self.wake, [0u32; 5]);
        self.conn.send_event(false, self.window, EventMask::NO_EVENT, wake).map_err(io::Error::other)?;
        self.conn.flush().map_err(io::Error::other)?;
        answer.recv().map_err(io::Error::other)?.map_err(io::Error::other)
    }
}

struct Worker {
    conn: Arc<RustConnection>,
    window: Window,
    atoms: Atoms,
    changes: Arc<AtomicU64>,
    /// Text we hand out: the clipboard is ours.
    own: Option<String>,
}

impl Worker {
    /// Ends when the X server or the last [`Clipboard`] is gone.
    fn run(&mut self, commands: &mpsc::Receiver<Command>) -> AppResult<()> {
        loop {
            let event = self.conn.wait_for_event().x11("clipboard")?;
            self.on_event(event)?;
            loop {
                match commands.try_recv() {
                    Ok(Command::Read(reply)) => {
                        let _ = reply.send(self.read());
                    }
                    Ok(Command::Write(text, reply)) => {
                        let _ = reply.send(self.write(text));
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
        }
    }

    fn on_event(&mut self, event: Event) -> AppResult<()> {
        match event {
            Event::XfixesSelectionNotify(e) => {
                self.changes.fetch_add(1, Ordering::Relaxed);
                if e.owner != self.window {
                    self.own = None;
                }
                Ok(())
            }
            Event::SelectionRequest(request) => self.hand_out(&request),
            _ => Ok(()),
        }
    }

    fn write(&mut self, text: String) -> AppResult<()> {
        self.own = Some(text);
        self.conn
            .set_selection_owner(self.window, self.atoms.CLIPBOARD, x11rb::CURRENT_TIME)
            .x11("clipboard")?;
        let owner = self.conn.get_selection_owner(self.atoms.CLIPBOARD).x11("clipboard")?.reply().x11("clipboard")?;
        // The change is counted before the caller looks at the counter.
        while let Some(event) = self.conn.poll_for_event().x11("clipboard")? {
            self.on_event(event)?;
        }
        if owner.owner != self.window {
            return Err(AppError::Platform("another program took the clipboard".into()));
        }
        Ok(())
    }

    /// Answers a program that pastes our text.
    fn hand_out(&self, request: &SelectionRequestEvent) -> AppResult<()> {
        // Old programs name no property: the target's name is meant.
        let property = if request.property == x11rb::NONE { request.target } else { request.property };
        let (to, atoms) = (request.requestor, &self.atoms);
        let given = match &self.own {
            Some(_) if request.target == atoms.TARGETS => {
                let targets = [atoms.TARGETS, atoms.UTF8_STRING, atoms.PLAIN_TEXT];
                self.conn.change_property32(PropMode::REPLACE, to, property, AtomEnum::ATOM, &targets).x11("paste")?;
                true
            }
            Some(text) if request.target == atoms.UTF8_STRING || request.target == atoms.PLAIN_TEXT => {
                self.conn
                    .change_property8(PropMode::REPLACE, to, property, request.target, text.as_bytes())
                    .x11("paste")?;
                true
            }
            _ => false,
        };
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: to,
            selection: request.selection,
            target: request.target,
            property: if given { property } else { x11rb::NONE },
        };
        self.conn.send_event(false, to, EventMask::NO_EVENT, answer).x11("paste")?;
        self.conn.flush().x11("paste")
    }

    fn read(&mut self) -> AppResult<Content> {
        if let Some(text) = &self.own {
            return Ok(Content::Text(text.clone()));
        }
        let Some(targets) = self.fetch(self.atoms.TARGETS)? else {
            return Ok(Content::Other);
        };
        let targets: Vec<Atom> = targets.value32().map(Iterator::collect).unwrap_or_default();
        if targets.contains(&self.atoms.PASSWORD_HINT) {
            return Ok(Content::Private);
        }
        let Some(kind) = [self.atoms.UTF8_STRING, self.atoms.PLAIN_TEXT].into_iter().find(|t| targets.contains(t))
        else {
            return Ok(Content::Other);
        };
        let Some(first) = self.fetch(kind)? else {
            return Ok(Content::Other);
        };
        let bytes = if first.type_ == self.atoms.INCR {
            match self.pieces()? {
                Some(bytes) => bytes,
                None => return Ok(Content::TooLarge),
            }
        } else if first.bytes_after > 0 || first.value.len() > MAX_TEXT_BYTES {
            return Ok(Content::TooLarge);
        } else {
            first.value
        };
        Ok(match String::from_utf8(bytes) {
            Ok(text) if !text.is_empty() => Content::Text(text),
            _ => Content::Other,
        })
    }

    /// Asks the clipboard's owner for `target`; `None` when it has nothing like that.
    fn fetch(&mut self, target: Atom) -> AppResult<Option<GetPropertyReply>> {
        let (window, atoms) = (self.window, self.atoms);
        self.conn.delete_property(window, atoms.TRANSFER).x11("clipboard")?;
        self.conn
            .convert_selection(window, atoms.CLIPBOARD, target, atoms.TRANSFER, x11rb::CURRENT_TIME)
            .x11("clipboard")?;
        let answer = self.wait_for(|event| match event {
            Event::SelectionNotify(e) if e.requestor == window && e.target == target => Some(e.property),
            _ => None,
        })?;
        if answer == x11rb::NONE { Ok(None) } else { self.take_property().map(Some) }
    }

    /// Long text comes piece by piece, each once the one before was taken; an empty one
    /// is the end. `None` when it is longer than we take.
    fn pieces(&mut self) -> AppResult<Option<Vec<u8>>> {
        let (window, transfer) = (self.window, self.atoms.TRANSFER);
        let mut bytes = Vec::new();
        loop {
            self.wait_for(|event| match event {
                Event::PropertyNotify(e) if e.window == window && e.atom == transfer => {
                    (e.state == Property::NEW_VALUE).then_some(())
                }
                _ => None,
            })?;
            let piece = self.take_property()?;
            if piece.value.is_empty() {
                return Ok(Some(bytes));
            }
            bytes.extend(piece.value);
            if bytes.len() > MAX_TEXT_BYTES || piece.bytes_after > 0 {
                return Ok(None);
            }
        }
    }

    /// Reads and removes what was put into our window.
    fn take_property(&self) -> AppResult<GetPropertyReply> {
        let words = MAX_TEXT_BYTES as u32 / 4 + 1;
        self.conn
            .get_property(true, self.window, self.atoms.TRANSFER, AtomEnum::ANY, 0, words)
            .x11("clipboard")?
            .reply()
            .x11("clipboard")
    }

    /// Goes on answering others until `wanted` finds what it looks for.
    fn wait_for<T>(&mut self, wanted: impl Fn(&Event) -> Option<T>) -> AppResult<T> {
        let until = Instant::now() + ANSWER_TIMEOUT;
        self.conn.flush().x11("clipboard")?;
        while Instant::now() < until {
            match self.conn.poll_for_event().x11("clipboard")? {
                Some(event) => match wanted(&event) {
                    Some(found) => return Ok(found),
                    None => self.on_event(event)?,
                },
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        Err(AppError::Platform("the program that copied does not answer".into()))
    }
}

/// These need an X server (CI runs them under Xvfb) and are skipped without one.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_from_one_program_to_another() {
        if !crate::linux::can_host() {
            return;
        }
        let (here, there) = (Clipboard::open().unwrap(), Clipboard::open().unwrap());
        let before = there.change_count();
        here.write("Салом, dunyo — 你好".into()).unwrap();
        assert!(here.change_count() > 1);
        let until = Instant::now() + Duration::from_secs(5);
        while there.change_count() == before {
            assert!(Instant::now() < until, "the change went unnoticed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(there.read().unwrap(), Content::Text("Салом, dunyo — 你好".into()));

        // The other one copies: ours is not handed out any more.
        there.write("x".repeat(MAX_TEXT_BYTES)).unwrap();
        let taken = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(5));
            here.read().unwrap() == Content::Text("x".repeat(MAX_TEXT_BYTES))
        });
        assert!(taken);
        there.write("y".repeat(MAX_TEXT_BYTES + 1)).unwrap();
        let too_large = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(5));
            here.read().unwrap() == Content::TooLarge
        });
        assert!(too_large);
    }
}
