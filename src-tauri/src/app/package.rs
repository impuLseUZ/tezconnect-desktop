//! Running as an MSIX package (installed from the Microsoft Store).
//!
//! A packaged app differs in a few places: Windows starts it at sign-in through the
//! package's `StartupTask` (a Run-key entry written from inside a package is invisible to
//! Windows), and the Store delivers updates, so the website's update notice is not
//! shown. Everything else (data folder, logs, single instance) works the same; MSIX
//! redirects the data folder transparently.

/// The `TaskId` of the startup task in `AppxManifest.xml`.
#[cfg(windows)]
const STARTUP_TASK_ID: &str = "TezConnectStartup";

/// Whether this process runs with a package identity (installed as MSIX).
pub fn is_packaged() -> bool {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        static PACKAGED: OnceLock<bool> = OnceLock::new();
        *PACKAGED.get_or_init(|| {
            use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
            use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
            let mut length = 0u32;
            // With no buffer this reports the length needed, or that there is no package.
            let result = unsafe { GetCurrentPackageFullName(&mut length, None) };
            result != APPMODEL_ERROR_NO_PACKAGE
        })
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether Windows started this packaged app at sign-in (its startup task).
pub fn launched_at_startup() -> bool {
    #[cfg(windows)]
    {
        use windows::ApplicationModel::Activation::ActivationKind;
        use windows::ApplicationModel::AppInstance;
        if !is_packaged() {
            return false;
        }
        AppInstance::GetActivatedEventArgs()
            .and_then(|args| args.Kind())
            .is_ok_and(|kind| kind == ActivationKind::StartupTask)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Start at sign-in through the package's startup task.
#[cfg(windows)]
pub mod startup {
    use windows::ApplicationModel::{StartupTask, StartupTaskState};
    use windows::core::HSTRING;

    use super::STARTUP_TASK_ID;
    use crate::error::{AppError, AppResult};

    fn task() -> AppResult<StartupTask> {
        Ok(StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK_ID))?.join()?)
    }

    fn on(state: StartupTaskState) -> bool {
        state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy
    }

    pub fn is_enabled() -> AppResult<bool> {
        Ok(on(task()?.State()?))
    }

    pub fn set(enabled: bool) -> AppResult<()> {
        let task = task()?;
        if !enabled {
            task.Disable()?;
            return Ok(());
        }
        let state = task.RequestEnableAsync()?.join()?;
        if on(state) {
            return Ok(());
        }
        // The person turned it off in Task Manager → Startup apps, or a policy forbids it:
        // only they can turn it back on there.
        let by_policy = state == StartupTaskState::DisabledByPolicy;
        Err(AppError::invalid(
            if by_policy { "startupByPolicy" } else { "startupDisabledByUser" },
            "Windows does not let Tez Connect start at sign-in",
        ))
    }
}
