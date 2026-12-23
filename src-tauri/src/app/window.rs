use tauri::{AppHandle, Manager, Runtime, Window, WindowEvent};

use crate::session::{SessionCommand, SessionManager};
use crate::state::AppState;
use crate::utils::sync;

pub const MAIN_WINDOW: &str = "main";

pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    match app.get_webview_window(MAIN_WINDOW) {
        Some(w) => {
            let _ = w.unminimize();
            if let Err(e) = w.show() {
                tracing::warn!("cannot show main window: {e}");
            }
            let _ = w.set_focus();
        }
        None => tracing::error!("main window is missing"),
    }
}

/// Window lifecycle: optionally hide to tray instead of exiting; closing the request
/// window declines the request.
pub fn on_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.label() == super::approval::APPROVAL_WINDOW {
            decline_pending(window);
            return;
        }
        if window.label() == super::indicator::INDICATOR_WINDOW {
            // It goes away with the session, not before.
            api.prevent_close();
            return;
        }
        if window.label() != MAIN_WINDOW {
            return;
        }
        let close_to_tray = window
            .try_state::<AppState>()
            .and_then(|s| sync::read(&s.settings).ok().map(|s| s.close_to_tray))
            .unwrap_or(false);
        if close_to_tray {
            api.prevent_close();
            if let Err(e) = window.hide() {
                tracing::warn!("cannot hide window: {e}");
            }
        }
    }
}

/// The person closed the request window instead of answering: that is a "no".
fn decline_pending<R: Runtime>(window: &Window<R>) {
    let Some(sessions) = window.try_state::<SessionManager>() else {
        return;
    };
    let pending = sessions.current().ok().flatten().filter(|s| {
        s.role == crate::session::Role::Host && s.phase == crate::session::Phase::AwaitingApproval
    });
    if let Some(s) = pending {
        tracing::info!(session_id = %s.id, "request window closed: declining");
        let _ = sessions.command(
            s.id,
            SessionCommand::Respond {
                accept: false,
                allow_control: false,
            },
        );
    }
}
