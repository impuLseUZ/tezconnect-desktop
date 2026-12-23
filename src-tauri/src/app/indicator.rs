//! A small bar on top of every window while a session opened by the access password runs.
//! Nobody here accepted that session, so whoever comes back to this computer must see it
//! at once, and be able to end it, even with the main window in the tray.

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use super::{approval, window};
use crate::session::{Phase, SessionManager};

pub const INDICATOR_WINDOW: &str = "indicator";
const WIDTH: f64 = 460.0;
const HEIGHT: f64 = 44.0;
/// Distance from the top edge of the screen.
const TOP: f64 = 8.0;

/// Shows the bar, in the background: creating a window takes a moment and the session
/// goes on meanwhile. Without it the main window comes up, which has a bar of its own.
pub fn open(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = build(&app) {
            tracing::warn!("cannot open the session bar, showing the main window: {e}");
            window::show_main(&app);
        }
        // The session may have ended meanwhile.
        if !running(&app) {
            close(&app);
        }
    });
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    if app.get_webview_window(INDICATOR_WINDOW).is_some() {
        return Ok(());
    }
    let mut builder = WebviewWindowBuilder::new(app, INDICATOR_WINDOW, WebviewUrl::App("index.html".into()))
        .initialization_script("if (!location.hash.startsWith('#/indicator')) location.hash = '#/indicator';")
        .title("Tez Connect")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        // The person connected is typing somewhere else.
        .focused(false);
    if let Some(monitor) = app.primary_monitor()? {
        let scale = monitor.scale_factor();
        let origin = monitor.position().to_logical::<f64>(scale);
        let size = monitor.size().to_logical::<f64>(scale);
        builder = builder.position(origin.x + (size.width - WIDTH) / 2.0, origin.y + TOP);
    }
    if let Some(args) = approval::main_window_browser_args(app) {
        builder = builder.additional_browser_args(&args);
    }
    builder.build().map(|_| ())
}

fn running(app: &AppHandle) -> bool {
    let current = app.state::<SessionManager>().current().ok().flatten();
    current.is_some_and(|s| s.by_password && s.phase != Phase::Ended)
}

pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(INDICATOR_WINDOW)
        && let Err(e) = window.destroy()
    {
        tracing::debug!("cannot close the session bar: {e}");
    }
}
