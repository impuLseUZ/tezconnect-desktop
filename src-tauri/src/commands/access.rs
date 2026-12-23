//! Access by password: the setting on this computer, and the viewer's answer to another
//! one's question. Passwords come in from the interface and go no further: they are
//! neither logged nor kept.

use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::security::access::PasswordAccess;
use crate::security::password;
use crate::session::SessionManager;
use crate::session::gate::{hex, unhex};

/// Whether this computer can be reached with a password.
#[tauri::command]
pub fn get_password_access(access: State<'_, PasswordAccess>) -> bool {
    access.is_on()
}

/// Sets or replaces the access password, which turns access by password on.
#[tauri::command]
pub async fn set_access_password(app: AppHandle, password: String) -> AppResult<()> {
    blocking(move || app.state::<PasswordAccess>().set(&password)).await?;
    tracing::info!("access by password: a password was set");
    Ok(())
}

#[tauri::command]
pub fn turn_off_password_access(access: State<'_, PasswordAccess>) -> AppResult<()> {
    access.turn_off()?;
    tracing::info!("access by password: turned off");
    Ok(())
}

/// Viewer: proves to the host of this session that the person here knows its password.
/// `salt` and `nonce` come from the host's question.
#[tauri::command]
pub async fn prove_password(
    app: AppHandle,
    session_id: Uuid,
    password: String,
    salt: String,
    nonce: String,
) -> AppResult<String> {
    let bad = || AppError::Internal("the other computer sent an unusable password question".into());
    let salt = unhex(&salt).ok_or_else(bad)?;
    let nonce = unhex(&nonce).ok_or_else(bad)?;
    let channel = app
        .state::<SessionManager>()
        .channel(session_id)
        .ok_or_else(|| AppError::invalid("sessionEnded", "This session has already ended"))?;
    let proof = blocking(move || password::prove(&password, &salt, &nonce, &channel)).await?;
    Ok(hex(&proof))
}

/// The hash is slow on purpose; it must not hold up the interface or the network.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> AppResult<T> + Send + 'static) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| AppError::Internal(format!("the password task failed: {e}")))?
}
