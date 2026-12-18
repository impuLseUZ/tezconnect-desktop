use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime};

use crate::app::texts::texts;
use crate::app::window;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::storage::settings::Language;
use crate::utils::sync;

const MENU_SHOW: &str = "tray-show";
const MENU_QUIT: &str = "tray-quit";

/// Tray menu entries, kept so their text can follow the interface language.
pub struct TrayMenu<R: Runtime> {
    show: MenuItem<R>,
    quit: MenuItem<R>,
}

/// Renames the tray menu entries after the interface language changed.
pub fn set_language<R: Runtime>(app: &AppHandle<R>, language: Language) {
    if let Some(menu) = app.try_state::<TrayMenu<R>>() {
        let t = texts(language);
        if let Err(e) = menu
            .show
            .set_text(t.tray_show)
            .and(menu.quit.set_text(t.tray_quit))
        {
            tracing::warn!("cannot update tray menu text: {e}");
        }
    }
}

fn tooltip_text<R: Runtime>(app: &AppHandle<R>) -> String {
    match app.try_state::<AppState>() {
        Some(s) => format!("Tez Connect — ID {}", s.remote_id().formatted()),
        None => "Tez Connect".to_string(),
    }
}

/// Updates the tray tooltip after the Remote ID changed.
pub fn refresh_tooltip<R: Runtime>(app: &AppHandle<R>) {
    if let Some(tray) = app.tray_by_id(TRAY_ID)
        && let Err(e) = tray.set_tooltip(Some(tooltip_text(app)))
    {
        tracing::warn!("cannot update the tray tooltip: {e}");
    }
}

const TRAY_ID: &str = "main-tray";

pub fn create<R: Runtime>(app: &AppHandle<R>) -> AppResult<()> {
    let language = app
        .try_state::<AppState>()
        .and_then(|s| sync::read(&s.settings).ok().map(|s| s.language))
        .unwrap_or_default();
    let t = texts(language);
    let show = MenuItem::with_id(app, MENU_SHOW, t.tray_show, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, t.tray_quit, true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&show, &separator, &quit])?;

    let tooltip = tooltip_text(app);
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| AppError::Internal("application icon is missing".into()))?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_SHOW => window::show_main(app),
            MENU_QUIT => {
                tracing::info!("quit requested from tray");
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                window::show_main(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TrayMenu { show, quit });
    Ok(())
}
