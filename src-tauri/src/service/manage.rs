//! Installing and removing the service, and what is known about it.
//!
//! Installing runs this program once more as administrator. That copy puts itself into
//! Program Files, writes down for whom it works, and registers the service.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_SERVICE_DOES_NOT_EXIST, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
use windows::Win32::Security::{GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_PROCESS, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HRESULT, HSTRING, PCWSTR, PWSTR, w};

use super::ServiceState;
use super::pipe::{Owned, Pipe};
use super::wire::PROTOCOL;
use crate::error::{AppError, AppResult};

pub const SERVICE_ARG: &str = "--service";
pub const HELPER_ARG: &str = "--desktop-helper";
pub const INSTALL_ARG: &str = "--service-install";
/// Also used by the uninstaller (installer/hooks.nsh).
pub const REMOVE_ARG: &str = "--service-remove";

/// Also known to the uninstaller.
pub const NAME: PCWSTR = w!("TezConnectService");
pub(super) const PIPE: &str = r"\\.\pipe\uz.tezconnect.service";
const FOLDER: &str = "Tez Connect Service";
/// Not `tezconnect.exe`: the installer closes every process of that name.
const EXE: &str = "tezconnect-service.exe";
const CLIENT_FILE: &str = "client.json";
/// Longest time installing or removing may take after the administrator prompt.
const ELEVATED_FOR_MS: u32 = 60_000;
const SETTLE: Duration = Duration::from_secs(15);

/// For whom the service works. Lies next to it, where only administrators can write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Client {
    /// The program that may connect.
    pub app: PathBuf,
    /// The SID of the user it runs as.
    pub user: String,
    pub protocol: u32,
}

impl Client {
    pub(super) fn load(dir: &Path) -> AppResult<Self> {
        Ok(serde_json::from_slice(&std::fs::read(dir.join(CLIENT_FILE))?)?)
    }

    fn here() -> AppResult<Self> {
        Ok(Self { app: std::env::current_exe()?, user: current_user()?, protocol: PROTOCOL })
    }
}

/// `C:\Program Files\Tez Connect Service`, asked from Windows: a variable of the
/// environment could be set by anyone.
pub(super) fn folder() -> AppResult<PathBuf> {
    // SAFETY: the text is copied before it is freed.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        let text = text.map_err(|e| AppError::Platform(e.to_string()))?;
        Ok(PathBuf::from(text).join(FOLDER))
    }
}

/// The SID of the user this process runs as, in text form.
pub fn current_user() -> AppResult<String> {
    // SAFETY: the buffer is large enough for the longest SID and aligned for TOKEN_USER.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = Owned(token);
        let mut buffer = [0u64; 32];
        let size = std::mem::size_of_val(&buffer) as u32;
        let mut used = 0;
        GetTokenInformation(token.0, TokenUser, Some(buffer.as_mut_ptr().cast()), size, &mut used)?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text)?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        sid.map_err(|e| AppError::Platform(e.to_string()))
    }
}

struct Scm(SC_HANDLE);

impl Drop for Scm {
    fn drop(&mut self) {
        // SAFETY: the handle belongs to this value alone.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> windows::core::Result<Scm> {
    // SAFETY: plain call; the handle is owned by the result.
    unsafe { OpenSCManagerW(None, None, access) }.map(Scm)
}

/// `None`: there is no such service.
fn service(manager: &Scm, access: u32) -> windows::core::Result<Option<Scm>> {
    // SAFETY: valid handle and name; the handle is owned by the result.
    match unsafe { OpenServiceW(manager.0, NAME, access) } {
        Ok(handle) => Ok(Some(Scm(handle))),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_SERVICE_DOES_NOT_EXIST.0) => Ok(None),
        Err(e) => Err(e),
    }
}

fn status(service: &Scm) -> windows::core::Result<SERVICE_STATUS_PROCESS> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    // SAFETY: the bytes are those of `status`, a plain structure.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(
            (&raw mut status).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
        );
        QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed)?;
    }
    Ok(status)
}

fn installed() -> windows::core::Result<Option<SERVICE_STATUS_PROCESS>> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    service(&manager, SERVICE_QUERY_STATUS)?.map(|s| status(&s)).transpose()
}

/// Whether this copy can have the service: installed, so that its place stays the same
/// and an uninstaller takes the service away with it.
fn offered() -> bool {
    if crate::app::package::is_packaged() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let by_installer = exe.with_file_name("uninstall.exe").is_file();
    let for_everyone = folder().is_ok_and(|f| f.parent().is_some_and(|programs| exe.starts_with(programs)));
    cfg!(debug_assertions) || by_installer || for_everyone
}

pub fn state() -> ServiceState {
    if !offered() {
        return ServiceState::Unavailable;
    }
    match installed() {
        Ok(None) => ServiceState::Off,
        Ok(Some(status)) => {
            let ours = folder().and_then(|f| Client::load(&f)).ok() == Client::here().ok();
            let running = status.dwCurrentState == SERVICE_RUNNING;
            if ours && running { ServiceState::On } else { ServiceState::Repair }
        }
        Err(e) => {
            tracing::warn!("cannot ask Windows about the service: {e}");
            ServiceState::Unavailable
        }
    }
}

/// The process of the service, if it works for this copy of the program.
pub(super) fn running_process() -> Option<u32> {
    if state() != ServiceState::On {
        return None;
    }
    installed().ok().flatten().map(|s| s.dwProcessId).filter(|&id| id != 0)
}

/// Connects to the service and makes sure that it is the one Windows started: any
/// program can create a pipe with this name while the service does not run.
pub(super) fn open_pipe(process: u32, patience: Duration) -> Result<Pipe, String> {
    let pipe = super::link::open_patiently(PIPE, patience).map_err(|e| format!("cannot connect: {e}"))?;
    match pipe.server_process() {
        Ok(id) if id == process => Ok(pipe),
        _ => Err("another program answers in its place".into()),
    }
}

/// Turns the service on or off. Windows asks the person here for administrator rights;
/// blocks until they answered and the work is done.
pub fn set(on: bool) -> AppResult<()> {
    let parameters = if on { format!("{INSTALL_ARG} {}", current_user()?) } else { REMOVE_ARG.to_string() };
    match elevated(&parameters)? {
        0 => Ok(()),
        code => Err(AppError::invalid("serviceFailed", format!("the service was not changed (exit code {code})"))),
    }
}

/// Runs this program as administrator and returns its exit code.
fn elevated(parameters: &str) -> AppResult<u32> {
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    // SAFETY: ShellExecuteEx may use COM; every pointer outlives the call.
    unsafe {
        let _com = Com(CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok());
        let file = HSTRING::from(std::env::current_exe()?.as_os_str());
        let parameters = HSTRING::from(parameters);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut info) {
            if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Err(AppError::invalid("serviceDeclined", "administrator rights were not given"));
            }
            return Err(e.into());
        }
        let process = Owned(info.hProcess);
        if WaitForSingleObject(process.0, ELEVATED_FOR_MS) != WAIT_OBJECT_0 {
            return Err(AppError::invalid("serviceFailed", "changing the service takes too long"));
        }
        let mut code = 0;
        GetExitCodeProcess(process.0, &mut code)?;
        Ok(code)
    }
}

/// Runs as administrator: installs the service for the program this process was started
/// from and the user with this SID, or brings an existing one up to date.
pub fn install(user: &str) -> AppResult<()> {
    if !is_sid(user) {
        return Err(AppError::Internal("not a user".into()));
    }
    let source = std::env::current_exe()?;
    let dir = folder()?;
    let exe = dir.join(EXE);
    let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let existing = service(&manager, SERVICE_ALL_ACCESS)?;
    if let Some(service) = &existing {
        stop(service)?;
    }
    std::fs::create_dir_all(&dir)?;
    copy(&source, &exe)?;
    let client = Client { app: source, user: user.to_string(), protocol: PROTOCOL };
    std::fs::write(dir.join(CLIENT_FILE), serde_json::to_vec_pretty(&client)?)?;

    let command = HSTRING::from(format!("\"{}\" {SERVICE_ARG}", exe.display()));
    let title = w!("Tez Connect Service");
    // SAFETY: valid handles and texts that outlive the calls.
    let service = unsafe {
        match existing {
            Some(service) => {
                ChangeServiceConfigW(
                    service.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    &command,
                    None,
                    None,
                    None,
                    None,
                    None,
                    title,
                )?;
                service
            }
            None => Scm(CreateServiceW(
                manager.0,
                NAME,
                title,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                &command,
                None,
                None,
                None,
                None,
                None,
            )?),
        }
    };
    describe(&service)?;
    // SAFETY: valid handle.
    unsafe { StartServiceW(service.0, None)? };
    settle(&service, SERVICE_RUNNING)
}

fn describe(service: &Scm) -> windows::core::Result<()> {
    let mut text: Vec<u16> =
        "Lets Tez Connect show and control administrator windows, UAC prompts and the lock screen during a session."
            .encode_utf16()
            .chain([0])
            .collect();
    let description = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(text.as_mut_ptr()) };
    let mut restart = [SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5_000 }];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86_400,
        cActions: restart.len() as u32,
        lpsaActions: restart.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: each structure matches its level and outlives the call.
    unsafe {
        ChangeServiceConfig2W(service.0, SERVICE_CONFIG_DESCRIPTION, Some((&raw const description).cast()))?;
        ChangeServiceConfig2W(service.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some((&raw const failure).cast()))
    }
}

/// Runs as administrator: stops the service and takes it and its folder away.
pub fn remove() -> AppResult<()> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    if let Some(service) = service(&manager, SERVICE_ALL_ACCESS)? {
        stop(&service)?;
        // SAFETY: valid handle.
        unsafe { DeleteService(service.0)? };
    }
    let dir = folder()?;
    patiently(|| match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    })?;
    Ok(())
}

/// Runs as the service: takes itself out of the list of services. Its files stay, a
/// running program cannot delete itself.
pub(super) fn unregister() -> windows::core::Result<()> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    if let Some(service) = service(&manager, SERVICE_ALL_ACCESS)? {
        // SAFETY: valid handle.
        unsafe { DeleteService(service.0)? };
    }
    Ok(())
}

fn stop(service: &Scm) -> AppResult<()> {
    if status(service)?.dwCurrentState == SERVICE_STOPPED {
        return Ok(());
    }
    let mut last = SERVICE_STATUS::default();
    // SAFETY: valid handle and out-pointer. A service that is just stopping refuses.
    if let Err(e) = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut last) } {
        tracing::debug!("the service does not take the stop request: {e}");
    }
    settle(service, SERVICE_STOPPED)
}

fn settle(service: &Scm, wanted: SERVICE_STATUS_CURRENT_STATE) -> AppResult<()> {
    let started = Instant::now();
    while status(service)?.dwCurrentState != wanted {
        if started.elapsed() > SETTLE {
            return Err(AppError::Platform("the service does not start or stop".into()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    patiently(|| std::fs::copy(from, to).map(|_| ()))
}

/// The process of a stopped service, or a virus scanner, may hold its file a little longer.
fn patiently(mut work: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let started = Instant::now();
    loop {
        match work() {
            Err(_) if started.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(200)),
            result => return result,
        }
    }
}

fn is_sid(text: &str) -> bool {
    let mut sid = PSID::default();
    // SAFETY: valid text and out-pointer; the SID is freed.
    unsafe {
        let valid = text.starts_with("S-1-") && ConvertStringSidToSidW(&HSTRING::from(text), &mut sid).is_ok();
        if valid {
            LocalFree(Some(HLOCAL(sid.0)));
        }
        valid
    }
}

/// Reports what a process without a window did.
pub fn exit_code(what: &str, result: AppResult<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            // Read by whoever runs it from a terminal; there may be no log to write to.
            eprintln!("{what} the Tez Connect service failed: {e}");
            1
        }
    }
}

/// Logs of the service and its helper lie next to them and start anew each time.
pub(super) fn log_to(file: &str) {
    let opened = std::env::current_exe().and_then(|exe| std::fs::File::create(exe.with_file_name(file)));
    if let Ok(file) = opened {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .try_init();
    }
}

/// Closes a raw handle that no value owns.
pub(super) fn close(handle: HANDLE) {
    // SAFETY: the caller gives the handle up.
    let _ = unsafe { CloseHandle(handle) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sid_is_taken_as_the_user() {
        assert!(is_sid(&current_user().unwrap()));
        assert!(is_sid("S-1-5-18"));
        for bad in ["", "S-1-", "SY", "WD", "user", "S-1-5-18)(A;;GA;;;WD", "S-1-5-18 --x"] {
            assert!(!is_sid(bad), "{bad}");
        }
    }

    #[test]
    fn the_folder_is_in_program_files() {
        let folder = folder().unwrap();
        assert!(folder.is_absolute());
        assert_eq!(folder.file_name().unwrap(), FOLDER);
    }

    #[test]
    fn the_client_file_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let client = Client { app: r"C:\x\tezconnect.exe".into(), user: "S-1-5-18".into(), protocol: PROTOCOL };
        std::fs::write(dir.path().join(CLIENT_FILE), serde_json::to_vec(&client).unwrap()).unwrap();
        assert_eq!(Client::load(dir.path()).unwrap(), client);
        assert!(Client::load(&dir.path().join("none")).is_err());
    }
}
