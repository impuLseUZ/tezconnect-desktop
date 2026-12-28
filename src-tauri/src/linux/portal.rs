//! The screen and input of a Wayland desktop, through the system's own "share your
//! screen" window (xdg-desktop-portal). The person chooses there what is shared; the
//! desktop remembers the answer under a token, so it asks only the first time.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use ashpd::desktop::remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream};
use ashpd::desktop::{PersistMode, ResponseError, Session, SessionPortal};
use futures_util::StreamExt;

use crate::capture::MonitorInfo;
use crate::error::{AppError, AppResult};
use crate::server::credentials::vault;

/// Our own coordinates put the shared screens this far apart, because the portal need
/// not tell where they are and only ever wants a position within one of them.
const SPACING: i32 = 100_000;

static TOKEN_FILE: OnceLock<PathBuf> = OnceLock::new();
static CURRENT: Mutex<Weak<Desktop>> = Mutex::new(Weak::new());

/// Where the desktop's token is kept between starts of the program.
pub fn remember_in(file: PathBuf) {
    let _ = TOKEN_FILE.set(file);
}

/// Whether the desktop gave a token to share again without asking.
pub fn is_remembered() -> bool {
    stored_token().is_some()
}

fn stored_token() -> Option<String> {
    let token = std::fs::read_to_string(TOKEN_FILE.get()?).ok()?;
    Some(token.trim().to_owned()).filter(|t| !t.is_empty())
}

/// The desktop that is being shared now.
pub fn current() -> Option<Arc<Desktop>> {
    lock(&CURRENT).upgrade()
}

/// Why nothing is shared.
pub enum Refusal {
    /// The person said no, or the session ended before they answered.
    Declined,
    Failed(AppError),
}

impl From<ashpd::Error> for Refusal {
    fn from(e: ashpd::Error) -> Self {
        match e {
            ashpd::Error::Response(ResponseError::Cancelled) => Self::Declined,
            e => Self::Failed(failed(e)),
        }
    }
}

/// What the person agreed to share.
pub struct Desktop {
    cast: Screencast,
    access: Access,
    screens: Mutex<Vec<Screen>>,
    closed: Closed,
}

enum Access {
    Control { remote: RemoteDesktop, session: Arc<Session<RemoteDesktop>>, devices: DeviceType },
    /// Desktops without the remote control portal (Sway, Hyprland) only show the screen.
    View { session: Arc<Session<Screencast>> },
}

/// Learns that the desktop ended the session.
struct Closed {
    flag: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

/// One shared screen.
#[derive(Debug, Clone, PartialEq)]
struct Screen {
    /// Its PipeWire node, which is also how input names it.
    node: u32,
    /// Its size in the desktop's own units, in which input is given.
    logical: (f64, f64),
    /// The size of its pictures; the logical one until the first of them.
    pixels: (u32, u32),
    seen: bool,
}

impl Desktop {
    /// Asks the desktop to share its screens and waits for the person's answer, or
    /// until `given_up` is done.
    pub async fn open(given_up: impl Future<Output = ()>) -> Result<Arc<Self>, Refusal> {
        let cast = Screencast::new().await?;
        let mut access = match Access::control().await {
            Ok(access) => access,
            Err(e) => {
                tracing::warn!("this desktop offers no remote control, only its picture: {e}");
                Access::View { session: Arc::new(cast.create_session(Default::default()).await?) }
            }
        };
        let answer = tokio::select! {
            answer = access.ask(&cast) => answer.map_err(Refusal::from),
            () = given_up => Err(Refusal::Declined),
        };
        let (screens, closed) = match answer {
            Ok((streams, closed)) if !streams.is_empty() => (streams.iter().map(Screen::new).collect::<Vec<_>>(), closed),
            nothing => {
                access.close().await;
                return Err(nothing.err().unwrap_or(Refusal::Declined));
            }
        };
        tracing::info!(screens = screens.len(), control = access.can_control(), "the desktop shares its screen");
        let desktop = Arc::new(Self { cast, access, screens: Mutex::new(screens), closed });
        *lock(&CURRENT) = Arc::downgrade(&desktop);
        Ok(desktop)
    }

    pub async fn close(&self) {
        self.access.close().await;
    }

    /// Whether the person stopped the sharing from the desktop's own panel.
    pub fn is_closed(&self) -> bool {
        self.closed.flag.load(Ordering::Relaxed)
    }

    /// A connection to PipeWire that sees the shared screens only.
    pub async fn pipewire(&self) -> AppResult<std::os::fd::OwnedFd> {
        match &self.access {
            Access::Control { session, .. } => self.cast.open_pipe_wire_remote(session, Default::default()).await,
            Access::View { session } => self.cast.open_pipe_wire_remote(session, Default::default()).await,
        }
        .map_err(failed)
    }

    pub fn monitors(&self) -> Vec<MonitorInfo> {
        lock(&self.screens).iter().enumerate().map(|(index, screen)| screen.monitor(index)).collect()
    }

    /// The PipeWire node of the monitor with this id.
    pub fn node(&self, id: &str) -> Option<u32> {
        lock(&self.screens).iter().enumerate().find(|(index, _)| monitor_id(*index) == id).map(|(_, s)| s.node)
    }

    /// Notes the size of a screen's pictures.
    pub fn set_pixels(&self, node: u32, pixels: (u32, u32)) {
        if let Some(screen) = lock(&self.screens).iter_mut().find(|s| s.node == node) {
            screen.resize(pixels);
        }
    }

    /// Moves the pointer to a point of the coordinates `monitors` gives.
    pub async fn move_to(&self, x: i32, y: i32) -> AppResult<()> {
        let Access::Control { remote, session, .. } = &self.access else { return Ok(()) };
        let Some((node, x, y)) = to_screen(&lock(&self.screens), x, y) else { return Ok(()) };
        remote.notify_pointer_motion_absolute(session, node, x, y, Default::default()).await.map_err(failed)
    }

    /// Presses or releases a button or key by its Linux code.
    pub async fn press(&self, code: u16, down: bool, is_key: bool) -> AppResult<()> {
        let Access::Control { remote, session, devices } = &self.access else { return Ok(()) };
        let state = if down { KeyState::Pressed } else { KeyState::Released };
        let code = i32::from(code);
        if is_key && devices.contains(DeviceType::KEYBOARD) {
            remote.notify_keyboard_keycode(session, code, state, Default::default()).await.map_err(failed)
        } else if !is_key && devices.contains(DeviceType::POINTER) {
            remote.notify_pointer_button(session, code, state, Default::default()).await.map_err(failed)
        } else {
            Ok(())
        }
    }

    /// Turns the wheel; positive is up or right.
    pub async fn scroll(&self, horizontal: bool, notches: i32) -> AppResult<()> {
        let Access::Control { remote, session, .. } = &self.access else { return Ok(()) };
        let (axis, steps) = if horizontal { (Axis::Horizontal, notches) } else { (Axis::Vertical, -notches) };
        remote.notify_pointer_axis_discrete(session, axis, steps, Default::default()).await.map_err(failed)
    }
}

impl Access {
    async fn control() -> ashpd::Result<Self> {
        let remote = RemoteDesktop::new().await?;
        let session = Arc::new(remote.create_session(Default::default()).await?);
        Ok(Self::Control { remote, session, devices: DeviceType::empty() })
    }

    fn can_control(&self) -> bool {
        matches!(self, Self::Control { devices, .. } if !devices.is_empty())
    }

    /// Shows the desktop's window; gives the shared screens and what learns of their end.
    async fn ask(&mut self, cast: &Screencast) -> ashpd::Result<(Vec<Stream>, Closed)> {
        let token = stored_token();
        let token = token.as_deref();
        let keep = PersistMode::ExplicitlyRevoked;
        let embedded = cast.available_cursor_modes().await.is_ok_and(|modes| modes.contains(CursorMode::EMBEDDED));
        let sources = SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR)
            .set_multiple(true)
            .set_cursor_mode(embedded.then_some(CursorMode::EMBEDDED));

        let (streams, token, closed) = match self {
            Self::Control { remote, session, devices } => {
                let closed = Closed::watch(session);
                let session = &**session;
                let mut wanted = SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD | DeviceType::POINTER);
                if remote.version() >= 2 {
                    wanted = wanted.set_persist_mode(keep).set_restore_token(token);
                }
                remote.select_devices(session, wanted).await?.response()?;
                cast.select_sources(session, sources).await?.response()?;
                let answer = remote.start(session, None, Default::default()).await?.response()?;
                *devices = answer.devices();
                (answer.streams().to_vec(), answer.restore_token().map(str::to_owned), closed)
            }
            Self::View { session } => {
                let closed = Closed::watch(session);
                let session = &**session;
                let sources = if cast.version() >= 4 {
                    sources.set_persist_mode(keep).set_restore_token(token)
                } else {
                    sources
                };
                cast.select_sources(session, sources).await?.response()?;
                let answer = cast.start(session, None, Default::default()).await?.response()?;
                (answer.streams().to_vec(), answer.restore_token().map(str::to_owned), closed)
            }
        };
        // A token works once; every answer brings the next one.
        if let (Some(file), Some(token)) = (TOKEN_FILE.get(), token)
            && let Err(e) = vault::store(file, token.as_bytes())
        {
            tracing::warn!("the desktop will ask again next time: {e}");
        }
        Ok((streams, closed))
    }

    async fn close(&self) {
        let closed = match self {
            Self::Control { session, .. } => session.close().await,
            Self::View { session } => session.close().await,
        };
        if let Err(e) = closed {
            tracing::debug!("the shared desktop was closed already: {e}");
        }
    }
}

impl Closed {
    fn watch<T: SessionPortal + Send + Sync + 'static>(session: &Arc<Session<T>>) -> Self {
        let flag = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn({
            let (session, flag) = (Arc::clone(session), Arc::clone(&flag));
            async move {
                match session.receive_closed().await {
                    Ok(ends) => {
                        if std::pin::pin!(ends).next().await.is_some() {
                            flag.store(true, Ordering::Relaxed);
                        }
                    }
                    Err(e) => tracing::warn!("the end of the sharing will go unnoticed: {e}"),
                }
            }
        });
        Self { flag, task }
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Screen {
    fn new(stream: &Stream) -> Self {
        let (width, height) = stream.size().filter(|&(w, h)| w > 0 && h > 0).unwrap_or((0, 0));
        Self {
            node: stream.pipe_wire_node_id(),
            logical: (f64::from(width), f64::from(height)),
            pixels: (width as u32, height as u32),
            seen: false,
        }
    }

    fn resize(&mut self, pixels: (u32, u32)) {
        if self.logical.0 <= 0.0 {
            self.logical = (f64::from(pixels.0), f64::from(pixels.1));
        } else if self.seen && self.pixels != pixels {
            // Another resolution at the same scale.
            let scale = f64::from(self.pixels.0) / self.logical.0;
            self.logical = (f64::from(pixels.0) / scale, f64::from(pixels.1) / scale);
        }
        self.pixels = pixels;
        self.seen = true;
    }

    fn monitor(&self, index: usize) -> MonitorInfo {
        MonitorInfo {
            id: monitor_id(index),
            name: format!("Display {}", index + 1),
            x: index as i32 * SPACING,
            y: 0,
            width: self.pixels.0,
            height: self.pixels.1,
            is_primary: index == 0,
            scale: if self.logical.0 > 0.0 { (f64::from(self.pixels.0) / self.logical.0) as f32 } else { 1.0 },
        }
    }
}

fn monitor_id(index: usize) -> String {
    format!("screen-{}", index + 1)
}

/// The screen a point of our coordinates is on, and where on it in the desktop's units.
fn to_screen(screens: &[Screen], x: i32, y: i32) -> Option<(u32, f64, f64)> {
    let screen = screens.get(usize::try_from(x / SPACING).ok()?)?;
    let along = |at: i32, pixels: u32, logical: f64| {
        // The middle of the pixel, never the far edge, which is outside.
        (f64::from(at) + 0.5) * logical / f64::from(pixels.max(1))
    };
    let x = along(x % SPACING, screen.pixels.0, screen.logical.0);
    Some((screen.node, x, along(y, screen.pixels.1, screen.logical.1)))
}

fn failed(e: ashpd::Error) -> AppError {
    AppError::Platform(format!("the desktop does not share its screen: {e}"))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(node: u32, logical: (f64, f64), pixels: (u32, u32)) -> Screen {
        Screen { node, logical, pixels, seen: false }
    }

    #[test]
    fn points_are_given_in_the_units_of_their_screen() {
        let screens = [screen(41, (1920.0, 1080.0), (3840, 2160)), screen(57, (1280.0, 800.0), (1280, 800))];
        assert_eq!(to_screen(&screens, 0, 0), Some((41, 0.25, 0.25)));
        assert_eq!(to_screen(&screens, 3839, 2159), Some((41, 1919.75, 1079.75)));
        assert_eq!(to_screen(&screens, SPACING + 640, 400), Some((57, 640.5, 400.5)));
        assert_eq!(to_screen(&screens, 2 * SPACING, 0), None);
    }

    #[test]
    fn a_new_resolution_keeps_the_scale() {
        let mut s = screen(1, (1920.0, 1080.0), (1920, 1080));
        s.resize((3840, 2160));
        assert_eq!(s.logical, (1920.0, 1080.0));
        assert_eq!(s.monitor(1).scale, 2.0);
        s.resize((2560, 1440));
        assert_eq!((s.logical, s.pixels), ((1280.0, 720.0), (2560, 1440)));
        // Not every desktop tells the size beforehand.
        let mut unknown = screen(1, (0.0, 0.0), (0, 0));
        unknown.resize((1024, 768));
        assert_eq!(unknown.logical, (1024.0, 768.0));
    }
}
