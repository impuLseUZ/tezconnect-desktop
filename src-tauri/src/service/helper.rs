//! The helper: a SYSTEM process in the user's Windows session that lives as long as one
//! remote session. It applies input on whatever desktop is in front, and sends pictures
//! while that is not the user's own (Tez Connect captures that one itself).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

use super::desktop::{Followed, Grabber};
use super::pipe::{Owned, Pipe};
use super::wire::{self, Note, ToHelper};
use crate::capture::windows::monitors;
use crate::error::{AppError, AppResult};
use crate::input::{Rect, send_input};

/// How often the desktop in front is looked at, and copied while it is not the user's.
const EVERY: Duration = Duration::from_millis(100);

/// `service` and `pipe`: the process and the handle value to take the pipe from.
pub fn main(service: &str, pipe: &str) -> i32 {
    super::manage::log_to("helper.log");
    // Positions and sizes in real pixels, like the program's.
    // SAFETY: called before anything that depends on it.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    match take_pipe(service, pipe) {
        Ok(pipe) => {
            serve(pipe);
            0
        }
        Err(e) => {
            tracing::error!("the helper cannot take over the connection: {e}");
            1
        }
    }
}

fn take_pipe(service: &str, pipe: &str) -> AppResult<Pipe> {
    let bad = |_| AppError::Internal("unusable arguments".into());
    let service: u32 = service.parse().map_err(bad)?;
    let pipe: isize = pipe.parse().map_err(bad)?;
    let mut own = HANDLE::default();
    // SAFETY: valid handles and out-pointer. Only a process with the service's rights
    // can do this: anyone else is refused by OpenProcess.
    unsafe {
        let service = Owned(OpenProcess(PROCESS_DUP_HANDLE, false, service)?);
        DuplicateHandle(
            service.0,
            HANDLE(pipe as *mut _),
            GetCurrentProcess(),
            &mut own,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )?;
    }
    Ok(Pipe::from_handle(own))
}

/// Works for the program at the other end until it goes away.
pub fn serve(pipe: Pipe) {
    let pipe = Arc::new(pipe);
    // Notes and pictures come from two threads.
    let writing = Arc::new(Mutex::new(()));
    let monitor = Arc::new(Mutex::new(None::<String>));
    let watcher = {
        let (pipe, writing, monitor) = (Arc::clone(&pipe), Arc::clone(&writing), Arc::clone(&monitor));
        std::thread::spawn(move || watch(&pipe, &writing, &monitor))
    };

    let mut desktop = Followed::default();
    loop {
        match wire::read_from_app(&pipe) {
            Ok(ToHelper::Input { actions }) => {
                if let Err(e) = desktop.follow() {
                    tracing::warn!("cannot reach the desktop in front: {e}");
                }
                if send_input(&actions).is_err() {
                    let _writing = writing.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = wire::send_note(&pipe, Note::Refused);
                }
            }
            Ok(ToHelper::Show { monitor: id }) => {
                *monitor.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
            }
            Err(e) => {
                tracing::info!("the program is gone: {e}");
                break;
            }
        }
    }
    // The watcher's next write fails; its waiting one ends here.
    pipe.disconnect();
    pipe.cancel();
    let _ = watcher.join();
}

/// Tells which desktop is in front and sends its picture while it is not the user's.
/// Ends when the pipe does.
fn watch(pipe: &Pipe, writing: &Mutex<()>, monitor: &Mutex<Option<String>>) {
    let mut desktop = Followed::default();
    let mut told = None;
    let mut grabber: Option<Grabber> = None;
    let mut picture = Vec::new();
    loop {
        match desktop.follow() {
            Ok(true) => {
                tracing::info!(desktop = desktop.name(), "another desktop is in front");
                // Its device context belongs to the desktop before.
                grabber = None;
                picture.clear();
            }
            Ok(false) => {}
            Err(e) => tracing::debug!("cannot reach the desktop in front: {e}"),
        }
        let secure = desktop.is_secure();
        {
            let _writing = writing.lock().unwrap_or_else(PoisonError::into_inner);
            // Said again every time, so that this thread notices when the pipe is gone.
            if wire::send_note(pipe, Note::Desktop { secure }).is_err() {
                return;
            }
        }
        if told.replace(secure) != Some(secure) {
            tracing::info!(secure, "told the program");
        }
        if secure {
            let id = monitor.lock().unwrap_or_else(PoisonError::into_inner).clone();
            match grab(&mut grabber, id.as_deref(), &mut picture) {
                Ok(Some(area)) => {
                    let _writing = writing.lock().unwrap_or_else(PoisonError::into_inner);
                    if wire::send_picture(pipe, area.width, area.height, &picture).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!("no picture of this desktop: {e}");
                    grabber = None;
                }
            }
        }
        std::thread::sleep(EVERY);
    }
}

/// Copies the wanted monitor; `None` when nothing changed or none is wanted yet.
fn grab(grabber: &mut Option<Grabber>, id: Option<&str>, picture: &mut Vec<u8>) -> AppResult<Option<Rect>> {
    let Some(id) = id else { return Ok(None) };
    let monitors = monitors::enumerate()?;
    let monitor = crate::capture::choose_monitor(&monitors, Some(id))
        .ok_or_else(|| AppError::Platform("no monitor".into()))?;
    let area = Rect { x: monitor.x, y: monitor.y, width: monitor.width, height: monitor.height };
    if grabber.as_ref().is_none_or(|g| g.area() != area) {
        *grabber = Some(Grabber::new(area)?);
        picture.clear();
    }
    let Some(grabber) = grabber else { return Ok(None) };
    Ok(grabber.grab(picture)?.then_some(area))
}
