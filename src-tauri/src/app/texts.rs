//! The few strings the Rust core shows itself (tray menu, native dialogs), in the
//! interface language. Everything else is translated in the UI (`src/locales`).

use tauri::{AppHandle, Manager};

use crate::state::AppState;
use crate::storage::settings::Language;

pub struct Texts {
    pub tray_show: &'static str,
    pub tray_quit: &'static str,
    pub pick_log_dir: &'static str,
    /// Title of the picker for files to send to the viewer.
    pub pick_files_to_send: &'static str,
    /// Title of the separate incoming-request window.
    pub request_window: &'static str,
}

/// The texts in the interface language currently set.
pub fn current(app: &AppHandle) -> Texts {
    let language = app
        .try_state::<AppState>()
        .and_then(|s| crate::utils::sync::read(&s.settings).ok().map(|s| s.language))
        .unwrap_or_default();
    texts(language)
}

pub fn texts(language: Language) -> Texts {
    match language {
        Language::Uz => Texts {
            tray_show: "Tez Connectni ochish",
            tray_quit: "Tez Connectdan chiqish",
            pick_log_dir: "Jurnallar papkasini tanlang",
            pick_files_to_send: "Yuboriladigan fayllarni tanlang",
            request_window: "Tez Connect — ulanish soʻrovi",
        },
        Language::Ru => Texts {
            tray_show: "Открыть Tez Connect",
            tray_quit: "Выйти из Tez Connect",
            pick_log_dir: "Выберите папку для журналов",
            pick_files_to_send: "Выберите файлы для отправки",
            request_window: "Tez Connect — запрос на подключение",
        },
        Language::En => Texts {
            tray_show: "Show Tez Connect",
            tray_quit: "Quit Tez Connect",
            pick_log_dir: "Choose log folder",
            pick_files_to_send: "Choose files to send",
            request_window: "Tez Connect — connection request",
        },
    }
}
