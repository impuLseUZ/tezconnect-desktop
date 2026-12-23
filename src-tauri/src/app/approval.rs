//! The separate window for an incoming request: small, centred, on top of every other
//! window, so the person here sees it even when Tez Connect sits in the tray or behind
//! other programs. It shows the same request as the main window would (route
//! `#/approval`) and closes as soon as the request is answered or expires. Closing it
//! declines the request.

use tauri::{AppHandle, Manager, UserAttentionType, WebviewUrl, WebviewWindowBuilder};

use super::window::MAIN_WINDOW;

pub const APPROVAL_WINDOW: &str = "approval";
const WIDTH: f64 = 440.0;
const HEIGHT: f64 = 436.0;
/// With the line about the access password.
const HEIGHT_WITH_PASSWORD: f64 = 484.0;

/// Opens (or brings forward) the request window. False if it could not be created; the
/// main window then shows the request instead.
pub fn open(app: &AppHandle, title: &str, password_possible: bool) -> bool {
    let height = if password_possible { HEIGHT_WITH_PASSWORD } else { HEIGHT };
    if let Some(window) = app.get_webview_window(APPROVAL_WINDOW) {
        let _ = window.set_title(title);
        let _ = window.show();
        let _ = window.set_focus();
        return true;
    }
    let mut builder = WebviewWindowBuilder::new(app, APPROVAL_WINDOW, WebviewUrl::App("index.html".into()))
        // The page is the same app; this routes it to the request view before it loads.
        .initialization_script("if (!location.hash.startsWith('#/approval')) location.hash = '#/approval';")
        .title(title)
        .inner_size(WIDTH, height)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .always_on_top(true)
        .center()
        .focused(true);
    // Every webview of the app must share the WebView2 environment, so the same browser
    // arguments as the main window.
    if let Some(args) = main_window_browser_args(app) {
        builder = builder.additional_browser_args(&args);
    }
    match builder.build() {
        Ok(window) => {
            if let Err(e) = window.request_user_attention(Some(UserAttentionType::Critical)) {
                tracing::debug!("cannot flash the request window: {e}");
            }
            true
        }
        Err(e) => {
            tracing::warn!("cannot open the request window, using the main window: {e}");
            false
        }
    }
}

/// Removes the request window (without the "closing declines" path).
pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(APPROVAL_WINDOW)
        && let Err(e) = window.destroy()
    {
        tracing::debug!("cannot close the request window: {e}");
    }
}

pub(super) fn main_window_browser_args(app: &AppHandle) -> Option<String> {
    app.config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_WINDOW)
        .and_then(|w| w.additional_browser_args.clone())
}

/// Closes the request window when the approval step ends, however it ends.
pub struct ApprovalWindowGuard {
    app: AppHandle,
}

impl ApprovalWindowGuard {
    pub fn new(app: &AppHandle) -> Self {
        Self { app: app.clone() }
    }
}

impl Drop for ApprovalWindowGuard {
    fn drop(&mut self) {
        close(&self.app);
    }
}
