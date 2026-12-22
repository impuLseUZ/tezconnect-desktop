//! The viewer's clipboard sharing; the host side runs inside its session.

use tauri::{AppHandle, Emitter, Manager, State};

use crate::clipboard::{COPIED_EVENT, MAX_TEXT_BYTES, ViewerClipboard};
use crate::error::{AppError, AppResult};
use crate::session::{Phase, Role, SessionManager};
use crate::state::AppState;
use crate::utils::sync;

/// Whether this computer is viewing another one right now. `Negotiating` counts: the
/// host's "control allowed" can arrive before the interface reports the connection.
pub(crate) fn viewing(app: &AppHandle) -> AppResult<bool> {
    let current = app.state::<SessionManager>().current()?;
    Ok(current.is_some_and(|s| {
        s.role == Role::Viewer && matches!(s.phase, Phase::Negotiating | Phase::Active)
    }))
}

/// Turns sharing on while the host allows control (the interface calls it), off
/// otherwise. Returns whether it is on: never while not viewing or with the setting off.
#[tauri::command]
pub fn set_clipboard_sharing(
    app: AppHandle,
    clipboard: State<'_, ViewerClipboard>,
    on: bool,
) -> AppResult<bool> {
    let enabled = sync::read(&app.state::<AppState>().settings)?.share_clipboard;
    let on = on && enabled && viewing(&app)?;
    let handler: Option<Box<dyn FnMut(crate::clipboard::Copied) + Send>> = if on {
        let app = app.clone();
        Some(Box::new(move |copied| {
            // The interface turns sharing off when the session ends; this covers a
            // reload in between.
            if !viewing(&app).unwrap_or(false) {
                return;
            }
            if let Err(e) = app.emit(COPIED_EVENT, &copied) {
                tracing::debug!("cannot report a copy to the interface: {e}");
            }
        }))
    } else {
        None
    };
    clipboard
        .set(handler)
        .map_err(|e| AppError::Platform(format!("cannot share the clipboard: {e}")))?;
    Ok(on)
}

/// Text the host copied, for the clipboard here; ignored while sharing is off.
#[tauri::command]
pub fn write_clipboard(
    app: AppHandle,
    clipboard: State<'_, ViewerClipboard>,
    text: String,
) -> AppResult<()> {
    if text.is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
        return Err(AppError::invalid(
            "clipboardText",
            "Clipboard text is empty, too long or has a NUL",
        ));
    }
    if !viewing(&app)? {
        clipboard.set(None).ok();
        return Ok(());
    }
    if !clipboard.write(text) {
        tracing::debug!("clipboard text from the host ignored: sharing is off");
    }
    Ok(())
}
