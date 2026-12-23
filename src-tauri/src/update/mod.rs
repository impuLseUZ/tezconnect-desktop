//! "A new version is available": reads a small manifest from the Tez Connect website
//! (`latest.json`) at start and every few hours, and tells the interface when there is
//! a newer version or this one is below the minimum. An installed copy
//! on Windows can also replace itself ([`install`]) when the section names a signed
//! installer ([`signed`]); otherwise the person opens the download page. While the website has no manifest (404,
//! no network), nothing is shown.
//!
//! One section per platform; each build reads its own (`windows`, `macos`, `linux`) and
//! ignores the others, so a platform without a section stays quiet:
//!
//! ```json
//! {"windows": {"latest": "0.3.0", "minimum": "0.2.0",
//!              "url": "https://tezconnect.uz/downloads/TezConnect_0.3.0_x64-setup.exe",
//!              "sha256": "…", "notes": {"ru": "…", "uz": "…", "en": "…"},
//!              "published_at": "2026-12-20",
//!              "installer": {"url": "https://tezconnect.uz/downloads/…-setup.exe",
//!                            "size": 1, "sha256": "…", "signature": "…"}},
//!  "macos":   {"latest": "0.3.0", "url": "https://tezconnect.uz/downloads/TezConnect_0.3.0_aarch64.dmg"}}
//! ```

pub mod install;
pub mod signed;
pub mod version;

use std::collections::BTreeMap;
use std::sync::RwLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Notify;

use crate::utils::time::now_ms;
use signed::Installer;
use version::compare;

/// Where the manifest lives.
pub const MANIFEST_URL: &str = "https://tezconnect.uz/download/latest.json";
pub const STATUS_EVENT: &str = "update://status";
/// The download link must lead to this site (or a subdomain of it).
const ALLOWED_HOST: &str = "tezconnect.uz";
/// This build's section of the manifest.
#[cfg(windows)]
const PLATFORM: Platform = Platform::Windows;
#[cfg(target_os = "macos")]
const PLATFORM: Platform = Platform::Macos;
#[cfg(not(any(windows, target_os = "macos")))]
const PLATFORM: Platform = Platform::Linux;
const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How often a waiting update looks whether nobody is using the program.
const QUIET_EVERY: Duration = Duration::from_secs(300);
/// An installer that fails, fails right away; after this it is closing this program.
const INSTALLER_GRACE: Duration = Duration::from_millis(1500);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_NOTE_CHARS: usize = 500;

/// What the interface shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// This build's version.
    pub current: String,
    /// From the last manifest that was read; `None` while there is none.
    pub latest: Option<String>,
    pub minimum: Option<String>,
    /// Download page or file (always `https://…tezconnect.uz/…`).
    pub url: Option<String>,
    /// What is new, by interface language (`ru`, `uz`, `en`).
    pub notes: BTreeMap<String, String>,
    /// A newer version than this one exists.
    pub available: bool,
    /// This version is below the minimum: the person must update.
    pub required: bool,
    /// When the manifest was last read successfully.
    pub checked_at_ms: Option<i64>,
    /// The program can install the newer version itself.
    pub installable: bool,
    pub install: InstallState,
    /// The signed installer of `latest`.
    #[serde(skip)]
    installer: Option<Installer>,
}

/// How far an update that was started has come.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum InstallState {
    #[default]
    Idle,
    Downloading { percent: u8 },
    /// The installer is starting; this program is about to close.
    Installing,
    Failed { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl Platform {
    pub fn name(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Macos => "macos",
            Platform::Linux => "linux",
        }
    }
}

/// Unknown sections (future platforms) and fields are ignored.
#[derive(Debug, Deserialize)]
struct Manifest {
    windows: Option<PlatformEntry>,
    macos: Option<PlatformEntry>,
    linux: Option<PlatformEntry>,
}

#[derive(Debug, Deserialize)]
struct PlatformEntry {
    latest: String,
    minimum: Option<String>,
    url: String,
    #[serde(default)]
    notes: BTreeMap<String, String>,
    /// Optional, and ignored when it is not in order: the download page still works.
    installer: Option<serde_json::Value>,
}

/// The installer of a newer version, if the project's key signed it.
fn signed_installer(entry: &PlatformEntry, platform: Platform) -> Option<Installer> {
    let installer: Installer = match serde_json::from_value(entry.installer.clone()?) {
        Ok(installer) => installer,
        Err(e) => {
            tracing::warn!("the update's installer is not described properly: {e}");
            return None;
        }
    };
    if !allowed_url(&installer.url) {
        tracing::warn!("the update's installer is not on tezconnect.uz");
        return None;
    }
    match installer.verify(platform.name(), &entry.latest) {
        Ok(()) => Some(installer),
        Err(e) => {
            tracing::warn!(version = %entry.latest, "update refused: {e}");
            None
        }
    }
}

/// Reads this build's section of a manifest and compares it with `current`. Errors
/// describe what is wrong with it (or that there is no section for this platform).
pub fn evaluate(manifest: &[u8], current: &str, checked_at_ms: i64) -> Result<UpdateStatus, String> {
    evaluate_for(PLATFORM, manifest, current, checked_at_ms)
}

fn evaluate_for(platform: Platform, manifest: &[u8], current: &str, checked_at_ms: i64) -> Result<UpdateStatus, String> {
    if manifest.len() > MAX_MANIFEST_BYTES {
        return Err("the manifest is too large".into());
    }
    let manifest: Manifest = serde_json::from_slice(manifest).map_err(|e| format!("not a manifest: {e}"))?;
    let entry = match platform {
        Platform::Windows => manifest.windows,
        Platform::Macos => manifest.macos,
        Platform::Linux => manifest.linux,
    }
    .ok_or_else(|| format!("the manifest has no \"{}\" section", platform.name()))?;
    if !version::is_valid(&entry.latest) || entry.minimum.as_deref().is_some_and(|m| !version::is_valid(m)) {
        return Err("the manifest has an invalid version".into());
    }
    if !allowed_url(&entry.url) {
        return Err("the download link does not lead to tezconnect.uz over HTTPS".into());
    }
    let available = compare(&entry.latest, current).is_gt();
    let installer = if available { signed_installer(&entry, platform) } else { None };
    let notes = entry
        .notes
        .into_iter()
        .filter(|(lang, _)| matches!(lang.as_str(), "ru" | "uz" | "en"))
        .map(|(lang, text)| (lang, text.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_NOTE_CHARS).collect()))
        .collect();
    let required = entry.minimum.as_deref().is_some_and(|m| compare(current, m).is_lt());
    Ok(UpdateStatus {
        current: current.to_string(),
        latest: Some(entry.latest),
        minimum: entry.minimum,
        url: Some(entry.url),
        notes,
        available,
        required,
        checked_at_ms: Some(checked_at_ms),
        installable: installer.is_some() && install::replaceable(),
        install: InstallState::Idle,
        installer,
    })
}

/// `https://tezconnect.uz/...` or `https://<sub>.tezconnect.uz/...`, nothing else.
fn allowed_url(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && (host == ALLOWED_HOST || host.ends_with(&format!(".{ALLOWED_HOST}")))
}

/// The update check, shared with the commands.
pub struct UpdateService {
    status: RwLock<UpdateStatus>,
    check_now: Notify,
}

impl UpdateService {
    pub fn new() -> Self {
        Self {
            status: RwLock::new(UpdateStatus {
                current: crate::input::APP_VERSION.to_string(),
                ..UpdateStatus::default()
            }),
            check_now: Notify::new(),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.read().map(|s| s.clone()).unwrap_or_default()
    }

    fn write<T>(&self, change: impl FnOnce(&mut UpdateStatus) -> T) -> T {
        let mut status = match self.status.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        change(&mut status)
    }

    /// Takes the result of a check; returns whether something new was learned. An
    /// update that is being installed goes on.
    fn learned(&self, mut found: UpdateStatus) -> bool {
        self.write(|status| {
            found.install = status.install.clone();
            let changed = status.latest != found.latest
                || status.required != found.required
                || status.url != found.url
                || status.installable != found.installable;
            *status = found;
            changed
        })
    }

    /// Claims the installation: the installer to use, unless there is none or it is
    /// already under way.
    fn claim(&self) -> Option<Installer> {
        self.write(|status| {
            let busy = matches!(status.install, InstallState::Downloading { .. } | InstallState::Installing);
            if busy || !status.installable {
                return None;
            }
            let installer = status.installer.clone()?;
            status.install = InstallState::Downloading { percent: 0 };
            Some(installer)
        })
    }

    /// Asks the background task to check right away.
    pub fn check_now(&self) {
        self.check_now.notify_one();
    }
}

impl Default for UpdateService {
    fn default() -> Self {
        Self::new()
    }
}

/// Starts the background check. Not when installed from the Microsoft Store: the Store
/// delivers updates itself.
pub fn spawn(app: AppHandle) {
    if crate::app::package::is_packaged() {
        tracing::info!("installed as a package (Microsoft Store): updates come from the Store");
        return;
    }
    if install::replaceable() {
        tauri::async_runtime::spawn(install_when_quiet(app.clone()));
    }
    tauri::async_runtime::spawn(async move {
        let service = app.state::<UpdateService>();
        let http = match client().timeout(REQUEST_TIMEOUT).build() {
            Ok(http) => http,
            Err(e) => {
                tracing::warn!("update checks are unavailable: {e}");
                return;
            }
        };
        let mut wait = FIRST_CHECK;
        loop {
            let asked = tokio::select! {
                _ = tokio::time::sleep(wait) => false,
                _ = service.check_now.notified() => true,
            };
            wait = CHECK_EVERY;
            // With automatic checks off, the site is asked only when the person presses "Check".
            if !asked && !automatic_checks_on(&app) {
                continue;
            }
            match fetch(&http).await.and_then(|bytes| {
                evaluate(&bytes, crate::input::APP_VERSION, now_ms())
            }) {
                Ok(status) => {
                    if service.learned(status.clone()) {
                        tracing::info!(
                            latest = ?status.latest,
                            minimum = ?status.minimum,
                            available = status.available,
                            required = status.required,
                            installable = status.installable,
                            "update check"
                        );
                    }
                    let _ = app.emit(STATUS_EVENT, service.status());
                }
                // The website may not publish a manifest yet: stay quiet.
                Err(e) => tracing::debug!("update check: {e}"),
            }
        }
    });
}

fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(REQUEST_TIMEOUT)
        .user_agent(format!("TezConnect/{} ({})", crate::input::APP_VERSION, PLATFORM.name()))
}

/// Downloads and installs the newer version, then this program closes and the new one
/// starts. Refused during a session. `quiet`: nobody asked, so nothing is shown.
pub async fn install(app: &AppHandle, quiet: bool) -> Result<(), InstallRefused> {
    let service = app.state::<UpdateService>();
    if session_running(app) {
        return Err(InstallRefused::Session);
    }
    let installer = service.claim().ok_or(InstallRefused::Unavailable)?;
    let set = |state: InstallState| {
        service.write(|s| s.install = state);
        let _ = app.emit(STATUS_EVENT, service.status());
    };
    set(InstallState::Downloading { percent: 0 });
    tracing::info!(quiet, size = installer.size, "downloading the update");
    let result = async {
        let http = client().build().map_err(|e| e.to_string())?;
        let dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("update");
        let path = install::download(&http, &installer, &dir, |percent| {
            set(InstallState::Downloading { percent });
        })
        .await?;
        // Someone may have connected during the download.
        if session_running(app) {
            return Ok(false);
        }
        set(InstallState::Installing);
        let mut started = install::start(&path, &installer, quiet)?;
        tokio::time::sleep(INSTALLER_GRACE).await;
        match started.try_wait() {
            Ok(Some(status)) => Err(format!("the installer ended with {status}")),
            _ => Ok(true),
        }
    }
    .await;
    match result {
        Ok(true) => {
            tracing::info!("the installer is running; closing for the update");
            app.exit(0);
            Ok(())
        }
        Ok(false) => {
            set(InstallState::Idle);
            Err(InstallRefused::Session)
        }
        Err(message) => {
            tracing::warn!("the update was not installed: {message}");
            set(InstallState::Failed { message });
            Ok(())
        }
    }
}

/// Why an update was not even started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallRefused {
    /// It would cut off the session.
    Session,
    /// There is no signed installer for this copy, or it is already being installed.
    Unavailable,
}

fn session_running(app: &AppHandle) -> bool {
    use crate::session::{Phase, SessionManager};
    app.state::<SessionManager>()
        .current()
        .is_ok_and(|s| s.is_some_and(|s| s.phase != Phase::Ended))
}

/// Installs a newer version by itself while the window is closed to the tray and no
/// session runs. Tries each version once; after a failure the person decides.
async fn install_when_quiet(app: AppHandle) {
    let mut tried: Option<String> = None;
    loop {
        tokio::time::sleep(QUIET_EVERY).await;
        let status = app.state::<UpdateService>().status();
        let wanted = status.installable && status.install == InstallState::Idle && status.latest != tried;
        if !wanted || !automatic_install_on(&app) || session_running(&app) || window_shown(&app) {
            continue;
        }
        tried = status.latest;
        if let Err(InstallRefused::Session) = install(&app, true).await {
            tried = None;
        }
    }
}

fn window_shown(app: &AppHandle) -> bool {
    app.get_webview_window(crate::app::window::MAIN_WINDOW)
        .is_some_and(|w| w.is_visible().unwrap_or(true))
}

fn automatic_install_on(app: &AppHandle) -> bool {
    let state = app.state::<crate::state::AppState>();
    crate::utils::sync::read(&state.settings).is_ok_and(|s| s.check_updates && s.install_updates)
}

fn automatic_checks_on(app: &AppHandle) -> bool {
    let state = app.state::<crate::state::AppState>();
    crate::utils::sync::read(&state.settings).is_ok_and(|s| s.check_updates)
}

async fn fetch(http: &reqwest::Client) -> Result<Vec<u8>, String> {
    let response = http.get(MANIFEST_URL).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    if response.content_length().is_some_and(|n| n > MAX_MANIFEST_BYTES as u64) {
        return Err("the manifest is too large".into());
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(latest: &str, minimum: &str, url: &str) -> Vec<u8> {
        format!(
            r#"{{"windows":{{"latest":"{latest}","minimum":"{minimum}","url":"{url}",
            "notes":{{"ru":"Исправления","uz":"Tuzatishlar","en":"Fixes","de":"ignored"}}}}}}"#
        )
        .into_bytes()
    }

    /// The tests' manifests describe Windows; on any build machine they are read as
    /// Windows would read them.
    fn windows(manifest: &[u8], current: &str, at: i64) -> Result<UpdateStatus, String> {
        evaluate_for(Platform::Windows, manifest, current, at)
    }

    const URL: &str = "https://tezconnect.uz/download/windows/TezConnect-0.3.0-setup.exe";

    #[test]
    fn newer_version_available() {
        let s = windows(&manifest("0.3.0", "0.1.0", URL), "0.2.0", 1).unwrap();
        assert!(s.available);
        assert!(!s.required);
        assert_eq!(s.latest.as_deref(), Some("0.3.0"));
        assert_eq!(s.notes.len(), 3);
        assert_eq!(s.checked_at_ms, Some(1));
    }

    #[test]
    fn up_to_date_and_below_minimum() {
        let s = windows(&manifest("0.2.0", "0.1.0", URL), "0.2.0", 1).unwrap();
        assert!(!s.available && !s.required);
        let s = windows(&manifest("0.4.0", "0.3.0", URL), "0.2.0", 1).unwrap();
        assert!(s.available && s.required);
        // A newer build than the site knows is not "required" either.
        let s = windows(&manifest("0.2.0", "0.2.0", URL), "0.10.0", 1).unwrap();
        assert!(!s.available && !s.required);
    }

    #[test]
    fn links_must_lead_to_the_site_over_https() {
        for bad in [
            "http://tezconnect.uz/x.exe",
            "https://tezconnect.uz.evil.example/x.exe",
            "https://evil.example/tezconnect.uz",
            "https://user@tezconnect.uz/x.exe",
            "file:///C:/x.exe",
        ] {
            assert!(windows(&manifest("0.3.0", "0.1.0", bad), "0.2.0", 1).is_err(), "{bad}");
        }
        assert!(windows(&manifest("0.3.0", "0.1.0", "https://dl.tezconnect.uz/x.exe"), "0.2.0", 1).is_ok());
    }

    #[test]
    fn each_platform_reads_its_own_section() {
        let both = br#"{"windows":{"latest":"0.3.0","url":"https://tezconnect.uz/downloads/TezConnect_0.3.0_x64-setup.exe"},
                        "macos":{"latest":"0.2.1","url":"https://tezconnect.uz/downloads/TezConnect_0.2.1_aarch64.dmg"},
                        "ios":{"latest":"9.9.9","url":"https://tezconnect.uz/"}}"#;
        let win = evaluate_for(Platform::Windows, both, "0.2.0", 1).unwrap();
        assert_eq!(win.latest.as_deref(), Some("0.3.0"));
        assert!(win.url.unwrap().ends_with(".exe"));
        let mac = evaluate_for(Platform::Macos, both, "0.2.0", 1).unwrap();
        assert_eq!(mac.latest.as_deref(), Some("0.2.1"));
        assert!(mac.url.unwrap().ends_with(".dmg"));
        // No section for this platform: an error the check logs quietly, nothing shown.
        let windows_only = br#"{"windows":{"latest":"0.3.0","url":"https://tezconnect.uz/x.exe"}}"#;
        let err = evaluate_for(Platform::Macos, windows_only, "0.2.0", 1).unwrap_err();
        assert!(err.contains("\"macos\""), "{err}");
    }

    #[test]
    fn an_installer_without_our_signature_only_leaves_the_link() {
        let with = |installer: &str| {
            format!(r#"{{"windows":{{"latest":"0.4.0","url":"{URL}","installer":{installer}}}}}"#).into_bytes()
        };
        let sha = "0".repeat(64);
        let sig = "0".repeat(128);
        for installer in [
            "5".to_string(),
            r#"{"url":"https://tezconnect.uz/x.exe"}"#.into(),
            format!(r#"{{"url":"https://tezconnect.uz/x.exe","size":5,"sha256":"{sha}","signature":"{sig}"}}"#),
            format!(r#"{{"url":"https://evil.example/x.exe","size":5,"sha256":"{sha}","signature":"{sig}"}}"#),
        ] {
            let s = windows(&with(&installer), "0.3.0", 1).unwrap();
            assert!(s.available && !s.installable && s.installer.is_none(), "{installer}");
        }
    }

    #[test]
    fn an_update_is_claimed_once() {
        let service = UpdateService::new();
        assert!(service.claim().is_none());
        let installer = Installer { url: URL.into(), size: 1, sha256: String::new(), signature: String::new() };
        let found = UpdateStatus {
            latest: Some("0.4.0".into()),
            installable: true,
            installer: Some(installer),
            ..UpdateStatus::default()
        };
        assert!(service.learned(found.clone()));
        assert!(service.claim().is_some());
        assert!(service.claim().is_none());
        // A check in the meantime does not forget the running installation.
        assert!(!service.learned(found));
        assert!(service.claim().is_none());
        service.write(|s| s.install = InstallState::Failed { message: "no".into() });
        assert!(service.claim().is_some());
    }

    #[test]
    fn broken_manifests_are_refused() {
        assert!(windows(b"<html>404</html>", "0.2.0", 1).is_err());
        assert!(evaluate_for(Platform::Windows, br#"{"macos":{"latest":"1.0.0","url":"https://tezconnect.uz/"}}"#, "0.2.0", 1).is_err());
        assert!(windows(&manifest("latest!", "0.1.0", URL), "0.2.0", 1).is_err());
        assert!(windows(&vec![b' '; MAX_MANIFEST_BYTES + 1], "0.2.0", 1).is_err());
    }
}
