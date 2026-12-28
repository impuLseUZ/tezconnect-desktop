//! Remote session commands. The session logic lives in `crate::session`.

use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::input::grab::{GrabbedKey, KEY_EVENT, KeyGrab};
use crate::commands::clipboard::viewing;
use crate::session::{
    SessionCommand, SessionManager, SessionSnapshot, ViewerReport, WebCandidate, viewer,
};
use crate::state::AppState;
use crate::utils::sync;

/// Largest SDP accepted from the WebView.
pub(super) const MAX_SDP_LEN: usize = 32 * 1024;

/// The running session, or the last one that ended (to show how it ended).
#[tauri::command]
pub fn get_session(sessions: State<'_, SessionManager>) -> AppResult<Option<SessionSnapshot>> {
    sessions.current()
}

/// Starts connecting to a device by Remote ID or IPv4 address.
#[tauri::command]
pub fn connect_to_device(app: AppHandle, target: String) -> AppResult<SessionSnapshot> {
    viewer::start(&app, &target)
}

/// Host: accept or decline the pending request. `allow_control` (mouse and keyboard)
/// defaults to off when not given.
#[tauri::command]
pub fn respond_to_request(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    accept: bool,
    allow_control: Option<bool>,
) -> AppResult<()> {
    let allow_control = accept && allow_control.unwrap_or(false);
    tracing::info!(%session_id, accept, allow_control, "connection request answered");
    sessions.command(session_id, SessionCommand::Respond { accept, allow_control })
}

/// Host: allow or withdraw mouse and keyboard control during the session.
#[tauri::command]
pub fn set_remote_control(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    allowed: bool,
) -> AppResult<()> {
    tracing::info!(%session_id, allowed, "remote control changed by the person here");
    sessions.command(session_id, SessionCommand::SetControl(allowed))
}

/// Host: share another monitor (its place in the session's `monitors`).
#[tauri::command]
pub fn share_monitor(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    index: usize,
) -> AppResult<()> {
    sessions.command(session_id, SessionCommand::SetMonitor(index))
}

/// Viewer: the WebView's SDP answer.
#[tauri::command]
pub fn send_session_answer(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    sdp: String,
) -> AppResult<()> {
    if sdp.is_empty() || sdp.len() > MAX_SDP_LEN {
        return Err(AppError::invalid(
            "badAnswer",
            "The video connection description is invalid",
        ));
    }
    sessions.command(session_id, SessionCommand::Answer(sdp))
}

/// Largest candidate line accepted from the WebView (the server allows 1 KiB).
pub(super) const MAX_CANDIDATE_LEN: usize = 1024;

/// Viewer: a candidate the WebView gathered.
#[tauri::command]
pub fn send_session_candidate(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    candidate: WebCandidate,
) -> AppResult<()> {
    if candidate.candidate.trim().is_empty() || candidate.candidate.len() > MAX_CANDIDATE_LEN {
        return Err(AppError::invalid("badCandidate", "The connection candidate is invalid"));
    }
    sessions.command(session_id, SessionCommand::Candidate(candidate.into()))
}

/// Viewer: the WebView finished gathering candidates.
#[tauri::command]
pub fn send_session_candidates_done(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
) -> AppResult<()> {
    sessions.command(session_id, SessionCommand::CandidatesDone)
}

/// Viewer: the WebView's `RTCPeerConnection` connected or failed.
#[tauri::command]
pub fn report_viewer_state(
    sessions: State<'_, SessionManager>,
    session_id: Uuid,
    report: ViewerReport,
) -> AppResult<()> {
    sessions.command(session_id, SessionCommand::Viewer(report))
}

/// Viewer: take the whole keyboard, system shortcuts included, while the remote picture
/// has the focus (`keys://captured` events). Returns whether it is taken: never while not
/// viewing, with the setting off, or on a system other than Windows.
#[tauri::command]
pub fn set_key_capture(
    app: AppHandle,
    grab: State<'_, KeyGrab>,
    state: State<'_, AppState>,
    on: bool,
) -> AppResult<bool> {
    let enabled = sync::read(&state.settings)?.send_system_keys;
    let deliver = (on && enabled && viewing(&app)?).then_some(move |key: GrabbedKey| {
        // The interface turns this off when the session ends; this covers a reload.
        viewing(&app).unwrap_or(false) && app.emit(KEY_EVENT, key).is_ok()
    });
    grab.set(deliver)
        .map_err(|e| AppError::Platform(format!("cannot take the keyboard: {e}")))
}

/// Ends (or cancels) the session from this side.
#[tauri::command]
pub fn end_session(sessions: State<'_, SessionManager>, session_id: Uuid) -> AppResult<()> {
    tracing::info!(%session_id, "ending session");
    sessions.command(session_id, SessionCommand::End)
}
