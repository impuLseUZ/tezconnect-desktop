//! NexDesk desktop client — Rust core.
//!
//! Module map (see docs/ARCHITECTURE.md):
//! - `app`      — startup, tray, window lifecycle
//! - `capture`  — monitor enumeration and screen capture (WGC on Windows)
//! - `commands` — thin Tauri IPC handlers
//! - `device`   — persistent Remote ID and system info
//! - `encoder`  — GPU NV12 conversion and H.264 (Media Foundation)
//! - `input`    — remote control: input protocol, key and position mapping, SendInput
//! - `media`    — capture → encode pipeline on its own thread
//! - `network`  — LAN availability
//! - `security` — session verification code, access password, limits on incoming requests
//! - `server`   — Tez Connect server: registration, login, signaling WebSocket
//! - `service`  — optional Windows service: UAC prompts, administrator windows, lock screen
//! - `session`  — remote sessions (host/viewer), approval, history
//! - `signaling`— LAN TCP signaling and mDNS discovery
//! - `storage`  — JSON persistence: settings, history, paths
//! - `update`   — "new version available" from the website's latest.json
//! - `utils`    — logging, time, lock helpers
//! - `viewer`   — viewing where the WebView has no WebRTC (Linux): H.264 decoding, pictures
//! - `webrtc`   — WebRTC peer (str0m) and bitrate adaptation

pub mod app;
pub mod capture;
pub mod clipboard;
pub mod commands;
pub mod device;
pub mod encoder;
pub mod error;
pub mod files;
pub mod input;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod media;
pub mod network;
pub mod security;
pub mod server;
pub mod service;
pub mod session;
pub mod signaling;
pub mod state;
pub mod storage;
pub mod update;
pub mod utils;
pub mod viewer;
pub mod webrtc;

pub fn run() {
    // The Windows service, its helper and its installer are this same program.
    if let Some(code) = service::run_from_args() {
        std::process::exit(code);
    }
    // A second copy on the same data would log in with the same credentials and make
    // the server revoke this one (see app::single_instance): show the running copy instead.
    let profile = storage::paths::read_profile().ok().flatten();
    let instance = match app::single_instance::claim(profile.as_deref()) {
        Ok(app::single_instance::Claim::First(instance)) => Some(instance),
        Ok(app::single_instance::Claim::AlreadyRunning) => return,
        Err(e) => {
            eprintln!("cannot check for another running copy of Tez Connect: {e}");
            None
        }
    };

    let result = tauri::Builder::default()
        // The Windows Run entry keeps its original name so existing autostart registrations
        // made before the rename to Tez Connect are still found and toggled.
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .args([app::AUTOSTART_ARG])
                .app_name("NexDesk")
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            app::bootstrap::setup(app)?;
            if let Some(instance) = instance {
                let handle = app.handle().clone();
                instance.watch(move || {
                    tracing::info!("Tez Connect was started again; showing the running copy");
                    app::window::show_main(&handle);
                });
            }
            Ok(())
        })
        .on_window_event(app::window::on_event)
        .invoke_handler(tauri::generate_handler![
            commands::access::get_password_access,
            commands::access::set_access_password,
            commands::access::turn_off_password_access,
            commands::access::prove_password,
            commands::app::get_app_info,
            commands::app::open_log_dir,
            commands::app::open_link,
            commands::app::pick_log_dir,
            commands::app::read_log,
            commands::app::log_ui_event,
            commands::app::get_host_permissions,
            commands::app::get_screen_consent,
            commands::app::ask_screen_consent,
            commands::app::get_service_state,
            commands::app::set_service,
            commands::app::request_host_permission,
            commands::clipboard::set_clipboard_sharing,
            commands::clipboard::write_clipboard,
            commands::files::pick_files_to_send,
            commands::files::cancel_file_transfer,
            commands::files::receive_file_start,
            commands::files::receive_file_write,
            commands::files::receive_file_finish,
            commands::files::receive_file_abort,
            commands::files::reveal_received_file,
            commands::device::get_device_overview,
            commands::device::validate_remote_id,
            commands::settings::get_settings,
            commands::settings::update_settings,
            commands::history::list_history,
            commands::history::delete_history_entry,
            commands::history::clear_history,
            commands::preview::list_monitors,
            commands::preview::start_preview,
            commands::preview::stop_preview,
            commands::preview::request_preview_keyframe,
            commands::session::get_session,
            commands::session::connect_to_device,
            commands::session::respond_to_request,
            commands::session::set_remote_control,
            commands::session::share_monitor,
            commands::session::send_session_answer,
            commands::session::send_session_candidate,
            commands::session::send_session_candidates_done,
            commands::session::report_viewer_state,
            commands::session::set_key_capture,
            commands::session::end_session,
            commands::viewer::native_viewer_open,
            commands::viewer::native_viewer_answer,
            commands::viewer::native_viewer_candidate,
            commands::viewer::native_viewer_ice_servers,
            commands::viewer::native_viewer_input,
            commands::viewer::native_viewer_send_text,
            commands::viewer::native_viewer_send_bytes,
            commands::viewer::native_viewer_picture,
            commands::viewer::native_viewer_close,
            commands::server::get_server_status,
            commands::server::reconnect_server,
            commands::server::request_new_remote_id,
            commands::update::get_update_status,
            commands::update::check_for_updates,
            commands::update::open_update_download,
            commands::update::install_update,
        ])
        .build(tauri::generate_context!());

    let result = result.map(|app| {
        app.run(|handle, event| {
            if let tauri::RunEvent::Exit = event {
                session::listener::shutdown(handle);
            }
        })
    });

    if let Err(e) = result {
        tracing::error!("Tez Connect terminated with an error: {e}");
        eprintln!("Tez Connect terminated with an error: {e}");
        std::process::exit(1);
    }
}
