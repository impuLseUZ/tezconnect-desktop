//! The viewer's connection where the WebView has no WebRTC (see `crate::viewer`). The
//! interface uses these through `src/lib/nativePeer.ts`.

use std::net::IpAddr;

use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request, Response};
use tauri::{AppHandle, State};

use super::clipboard::viewing;
use super::session::{MAX_CANDIDATE_LEN, MAX_SDP_LEN};
use crate::error::{AppError, AppResult};
use crate::input::protocol::MAX_CLIPBOARD_MESSAGE_BYTES;
use crate::network::status::NetworkStatus;
use crate::server::protocol::IceServer;
use crate::viewer::{NativeViewer, ViewerEvent, ViewerOptions};

/// Header of `native_viewer_send_bytes` with the connection's number.
const VIEWER_HEADER: &str = "x-viewer";

/// Opens the viewer's end of a session; `events` carries [`ViewerEvent`]s and, as raw
/// bytes, pieces of files. Returns its number for the other calls.
#[tauri::command]
pub async fn native_viewer_open(
    app: AppHandle,
    viewer: State<'_, NativeViewer>,
    ice_servers: Vec<IceServer>,
    trickle: bool,
    relay_only: bool,
    events: Channel<InvokeResponseBody>,
) -> AppResult<u32> {
    if !viewing(&app)? {
        return Err(AppError::Internal("no session to view".into()));
    }
    let lan_ips: Vec<IpAddr> = NetworkStatus::detect()
        .lan_addresses
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect();
    let emit = move |event: ViewerEvent| {
        let body = match event {
            ViewerEvent::FileBytes(bytes) => InvokeResponseBody::Raw(bytes),
            event => match serde_json::to_string(&event) {
                Ok(json) => InvokeResponseBody::Json(json),
                Err(e) => {
                    tracing::warn!("cannot report a viewer event: {e}");
                    return true;
                }
            },
        };
        events.send(body).is_ok()
    };
    let options = ViewerOptions { ice: ice_servers, trickle, relay_only };
    // The interface closes it when the session ends; this covers a reload in between.
    let alive = move || viewing(&app).unwrap_or(false);
    viewer.open(&lan_ips, options, emit, alive).await
}

/// The SDP answer to an offer of the host.
#[tauri::command]
pub async fn native_viewer_answer(
    viewer: State<'_, NativeViewer>,
    id: u32,
    offer: String,
) -> AppResult<String> {
    if offer.is_empty() || offer.len() > MAX_SDP_LEN {
        return Err(AppError::invalid("badAnswer", "The video connection description is invalid"));
    }
    viewer.answer(id, offer).await
}

/// A candidate of the host.
#[tauri::command]
pub fn native_viewer_candidate(
    viewer: State<'_, NativeViewer>,
    id: u32,
    candidate: String,
) -> AppResult<()> {
    if candidate.len() > MAX_CANDIDATE_LEN {
        return Err(AppError::invalid("badCandidate", "The connection candidate is invalid"));
    }
    viewer.add_candidate(id, candidate)
}

/// New STUN/TURN credentials, for the next ICE restart.
#[tauri::command]
pub fn native_viewer_ice_servers(
    viewer: State<'_, NativeViewer>,
    id: u32,
    ice_servers: Vec<IceServer>,
) -> AppResult<()> {
    viewer.set_ice_servers(id, ice_servers)
}

/// Messages for the host's `input` channel, in order.
#[tauri::command]
pub fn native_viewer_input(
    viewer: State<'_, NativeViewer>,
    id: u32,
    messages: Vec<String>,
) -> AppResult<()> {
    if messages.iter().any(|m| m.len() > MAX_CLIPBOARD_MESSAGE_BYTES) {
        return Err(AppError::validation("input message too long"));
    }
    viewer.send_input(id, messages)
}

/// A text message for the `files` channel; false when the channel is closed.
#[tauri::command]
pub async fn native_viewer_send_text(
    viewer: State<'_, NativeViewer>,
    id: u32,
    text: String,
) -> AppResult<bool> {
    viewer.send_file(id, false, text.into_bytes()).await
}

/// Bytes of a file for the `files` channel (raw body, the number in `x-viewer`).
#[tauri::command]
pub async fn native_viewer_send_bytes(
    request: Request<'_>,
    viewer: State<'_, NativeViewer>,
) -> AppResult<bool> {
    let id = request
        .headers()
        .get(VIEWER_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u32>().ok());
    let (Some(id), InvokeBody::Raw(data)) = (id, request.body()) else {
        return Err(AppError::validation("file bytes expected"));
    };
    viewer.send_file(id, true, data.clone()).await
}

/// The newest picture (raw, see `crate::viewer::decoder::Picture`); empty when none came
/// for a while.
#[tauri::command]
pub async fn native_viewer_picture(viewer: State<'_, NativeViewer>, id: u32) -> AppResult<Response> {
    Ok(Response::new(viewer.picture(id).await?.unwrap_or_default()))
}

#[tauri::command]
pub fn native_viewer_close(viewer: State<'_, NativeViewer>, id: u32) {
    viewer.close(id);
}
