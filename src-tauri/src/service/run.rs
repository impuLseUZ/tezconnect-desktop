//! The service process. It waits at the pipe, makes sure that Tez Connect is at the
//! other end and starts a helper in that program's Windows session.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HANDLE, NO_ERROR};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityAnonymous, SetTokenInformation, TOKEN_ALL_ACCESS, TokenPrimary, TokenSessionId,
};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, GetCurrentProcessId, INFINITE, OpenProcess,
    OpenProcessToken, PROCESS_INFORMATION, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::core::{HSTRING, PWSTR};

use super::manage::{self, Client, HELPER_ARG};
use super::pipe::{Owned, Pipe};
use super::wire::PROTOCOL;
use crate::error::{AppError, AppResult};

const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const ERROR_SERVICE_SPECIFIC_ERROR: u32 = 1066;

/// Where to report the state; set once when the service starts.
static STATUS: AtomicIsize = AtomicIsize::new(0);
/// The helper at work, for stopping it with the service. 0: none.
static HELPER: AtomicIsize = AtomicIsize::new(0);

/// Hands this process over to the service manager; returns when the service stopped.
pub fn dispatch() -> i32 {
    let mut name: Vec<u16> = "TezConnectService".encode_utf16().chain([0]).collect();
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the table and the name outlive the call, which returns at the very end.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("this is started by Windows as a service: {e}");
            1
        }
    }
}

unsafe extern "system" fn service_main(_count: u32, _args: *mut PWSTR) {
    manage::log_to("service.log");
    // SAFETY: the handler is a plain function and lives as long as the process.
    let handle = match unsafe { RegisterServiceCtrlHandlerExW(manage::NAME, Some(on_control), None) } {
        Ok(handle) => handle,
        Err(e) => {
            tracing::error!("cannot talk to the service manager: {e}");
            return;
        }
    };
    STATUS.store(handle.0 as isize, Ordering::SeqCst);
    report(SERVICE_START_PENDING, 0);
    let result = manage::folder().and_then(|dir| Client::load(&dir)).and_then(|client| {
        if !client.app.exists() {
            // Tez Connect was uninstalled in a way that left the service behind.
            tracing::warn!("Tez Connect is no longer here: the service removes itself");
            manage::unregister()?;
            return Ok(());
        }
        if client.protocol != PROTOCOL {
            return Err(AppError::Internal("installed by another version".into()));
        }
        serve(&client)
    });
    match result {
        Ok(()) => report(SERVICE_STOPPED, 0),
        Err(e) => {
            tracing::error!("the service ends: {e}");
            report(SERVICE_STOPPED, 1);
        }
    }
}

unsafe extern "system" fn on_control(
    control: u32,
    _event: u32,
    _data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            tracing::info!("stopping");
            let helper = HELPER.swap(0, Ordering::SeqCst);
            if helper != 0 {
                // SAFETY: the handle is open as long as it stands in HELPER.
                let _ = unsafe { TerminateProcess(HANDLE(helper as *mut _), 0) };
            }
            report(SERVICE_STOPPED, 0);
            // Nothing is left to save; the thread at the pipe would wait forever.
            std::process::exit(0);
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR.0,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

fn report(state: SERVICE_STATUS_CURRENT_STATE, error: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWin32ExitCode: if error == 0 { NO_ERROR.0 } else { ERROR_SERVICE_SPECIFIC_ERROR },
        dwServiceSpecificExitCode: error,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_START_PENDING { 10_000 } else { 0 },
    };
    let handle = SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as *mut _);
    // SAFETY: the handle came from RegisterServiceCtrlHandlerExW.
    if let Err(e) = unsafe { SetServiceStatus(handle, &status) } {
        tracing::warn!("cannot report the state: {e}");
    }
}

/// One program at a time, until the service is stopped.
fn serve(client: &Client) -> AppResult<()> {
    // Kept open the whole time, so that nobody else can take the name in between.
    let pipe = Pipe::create(manage::PIPE, &client.user)?;
    report(SERVICE_RUNNING, 0);
    tracing::info!(app = %client.app.display(), "ready");
    loop {
        pipe.accept()?;
        match admit(&pipe, client) {
            Ok(session) => {
                if let Err(e) = help(&pipe, session) {
                    tracing::error!("no helper for this session: {e}");
                }
            }
            Err(e) => tracing::warn!("refused: {e}"),
        }
        pipe.disconnect();
    }
}

/// Whether Tez Connect is at the other end; returns its Windows session.
fn admit(pipe: &Pipe, client: &Client) -> AppResult<u32> {
    let (process, session) = pipe.client()?;
    let image = image(process)?;
    if !same_file(&image, &client.app) {
        return Err(AppError::Platform(format!("{} is not Tez Connect", image.display())));
    }
    if session == 0 {
        return Err(AppError::Platform("there is no desktop in session 0".into()));
    }
    Ok(session)
}

fn image(process: u32) -> windows::core::Result<PathBuf> {
    let mut buffer = vec![0u16; 32 * 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer is as long as stated.
    unsafe {
        let process = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process)?);
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length)?;
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize])))
}

fn same_file(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    plain(a) == plain(b)
        || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if plain(&a) == plain(&b))
}

/// Runs a helper in the Windows session until the program goes away.
fn help(pipe: &Pipe, session: u32) -> AppResult<()> {
    let exe = std::env::current_exe()?;
    // SAFETY: plain call.
    let own = unsafe { GetCurrentProcessId() };
    let mut command: Vec<u16> = format!("\"{}\" {HELPER_ARG} {own} {}", exe.display(), pipe.handle().0 as isize)
        .encode_utf16()
        .chain([0])
        .collect();
    let mut desktop: Vec<u16> = r"winsta0\default".encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: every pointer outlives the calls; the handles are closed below.
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)?;
        let own = Owned(own);
        let mut token = HANDLE::default();
        DuplicateTokenEx(own.0, TOKEN_ALL_ACCESS, None, SecurityAnonymous, TokenPrimary, &mut token)?;
        let token = Owned(token);
        SetTokenInformation(
            token.0,
            TokenSessionId,
            (&raw const session).cast(),
            std::mem::size_of::<u32>() as u32,
        )?;
        CreateProcessAsUserW(
            Some(token.0),
            &HSTRING::from(exe.as_os_str()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            None,
            &startup,
            &mut started,
        )?;
        manage::close(started.hThread);
        HELPER.store(started.hProcess.0 as isize, Ordering::SeqCst);
        tracing::info!(session, process = started.dwProcessId, "helper started");
        WaitForSingleObject(started.hProcess, INFINITE);
        // The stop request may be using the handle right now; then this process ends anyway.
        if HELPER.swap(0, Ordering::SeqCst) != 0 {
            manage::close(started.hProcess);
        }
        tracing::info!("helper ended");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::pipe::tests::pair;

    #[test]
    fn only_the_registered_program_is_admitted() {
        let (server, _client) = pair("admit");
        let here = Client { app: std::env::current_exe().unwrap(), user: String::new(), protocol: PROTOCOL };
        let other = Client { app: r"C:\Windows\explorer.exe".into(), ..here.clone() };
        assert!(admit(&server, &other).is_err());
        // Tests on a build server may run in session 0, where there is no desktop.
        let session = server.client().unwrap().1;
        assert_eq!(admit(&server, &here).ok(), Some(session).filter(|&s| s != 0));
    }

    #[test]
    fn paths_are_compared_as_windows_does() {
        assert!(same_file(Path::new(r"C:\A\tezconnect.exe"), Path::new(r"\\?\c:\a\TezConnect.exe")));
        assert!(!same_file(Path::new(r"C:\A\tezconnect.exe"), Path::new(r"C:\B\tezconnect.exe")));
    }
}
