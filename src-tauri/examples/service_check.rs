//! Installs the Windows service, checks what it does, and removes it again. Needs an
//! administrator and a desktop; the build server runs it (.github/workflows).
//!
//! ```powershell
//! cargo run --example service_check
//! ```
//!
//! It covers the screen for a moment with an empty desktop, which stands in for a UAC
//! prompt: to the service both are "not the user's desktop".

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    if let Some(code) = nexdesk_lib::service::run_from_args() {
        std::process::exit(code);
    }
    if std::env::args().nth(1).as_deref() == Some(check::INTRUDER) {
        std::process::exit(check::intruder());
    }
    let result = check::all();
    // Always taken away again, also after a failure.
    let removed = nexdesk_lib::service::manage::remove();
    match (result, removed) {
        (Ok(()), Ok(())) => println!("all is well"),
        (result, removed) => {
            eprintln!("check: {result:?}; removing: {removed:?}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
mod check {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    use nexdesk_lib::capture::windows::monitors;
    use nexdesk_lib::input::RawInput;
    use nexdesk_lib::service::{Elevated, ServiceState, manage};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, CreateDesktopW, DESKTOP_CONTROL_FLAGS, HDESK, OpenInputDesktop, SetThreadDesktop, SwitchDesktop,
        DESKTOP_ACCESS_FLAGS,
    };
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    use windows::core::w;

    pub const INTRUDER: &str = "--intruder";
    const ALL: u32 = 0x1000_0000;

    type Outcome = Result<(), String>;

    fn within(limit: Duration, what: &str, mut check: impl FnMut() -> bool) -> Outcome {
        let started = Instant::now();
        while !check() {
            if started.elapsed() > limit {
                return Err(format!("not in time: {what}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("ok: {what} ({} ms)", started.elapsed().as_millis());
        Ok(())
    }

    fn pointer_goes_to(elevated: &Elevated, x: i32, y: i32, what: &str) -> Outcome {
        within(Duration::from_secs(5), what, || {
            elevated.send_input(&[RawInput::MoveTo { x, y }]);
            std::thread::sleep(Duration::from_millis(50));
            let mut at = POINT::default();
            let read = unsafe { GetCursorPos(&mut at) };
            read.is_ok() && (at.x - x).abs() <= 1 && (at.y - y).abs() <= 1
        })
    }

    pub fn all() -> Outcome {
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let text = |e: &dyn std::fmt::Display| e.to_string();
        if manage::state() != ServiceState::Off {
            return Err("there is a service already; this check would replace it".into());
        }
        let user = manage::current_user().map_err(|e| text(&e))?;
        manage::install(&user).map_err(|e| text(&e))?;
        println!("ok: installed");
        if manage::state() != ServiceState::On {
            return Err(format!("the service is {:?}", manage::state()));
        }
        // Again over a running one, as "repair" does.
        manage::install(&user).map_err(|e| text(&e))?;
        println!("ok: installed again");

        let monitor = monitors::enumerate().map_err(|e| text(&e))?.into_iter().next().ok_or("no monitor")?;
        for round in 1..=2 {
            let elevated = Elevated::connect();
            elevated.show(&monitor.id);
            within(Duration::from_secs(10), "the helper answers", || elevated.send_input(&[]))?;
            pointer_goes_to(&elevated, 100 + round, 120, "input on the user's desktop")?;
            covered(&elevated, (monitor.width, monitor.height))?;
            // Dropped here: the next round needs a new helper.
        }

        // The same program from another place is not the one the service works for.
        let own = std::env::current_exe().map_err(|e| text(&e))?;
        let copy = own.with_file_name("service_check_intruder.exe");
        std::fs::copy(own, &copy).map_err(|e| text(&e))?;
        let status = std::process::Command::new(&copy).arg(INTRUDER).status();
        let _ = std::fs::remove_file(&copy);
        if !status.map_err(|e| text(&e))?.success() {
            return Err("another program was let in".into());
        }
        println!("ok: another program is refused");
        Ok(())
    }

    /// Puts an empty desktop in front and back.
    fn covered(elevated: &Elevated, size: (u32, u32)) -> Outcome {
        struct Back(HDESK, HDESK);
        impl Drop for Back {
            fn drop(&mut self) {
                unsafe {
                    let _ = SwitchDesktop(self.0);
                    let _ = CloseDesktop(self.1);
                    let _ = CloseDesktop(self.0);
                }
            }
        }
        let access = DESKTOP_ACCESS_FLAGS(ALL);
        let elevated_here = elevated.clone();
        // A thread of its own: it attaches itself to the other desktop.
        std::thread::spawn(move || -> Outcome {
            let text = |e: windows::core::Error| e.to_string();
            let elevated = elevated_here;
            let _back = unsafe {
                let before = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, access).map_err(text)?;
                let other =
                    CreateDesktopW(w!("TezConnectCheck"), None, None, DESKTOP_CONTROL_FLAGS(0), ALL, None).map_err(text)?;
                let back = Back(before, other);
                SetThreadDesktop(other).map_err(text)?;
                SwitchDesktop(other).map_err(text)?;
                back
            };
            within(Duration::from_secs(3), "the other desktop is noticed", || elevated.secure())?;
            let picture = elevated.picture(0, Duration::from_secs(5)).ok_or("no picture of the other desktop")?;
            if (picture.width, picture.height) != size {
                return Err(format!("a picture of {}x{}", picture.width, picture.height));
            }
            println!("ok: its picture arrives, {}x{}", picture.width, picture.height);
            pointer_goes_to(&elevated, 210, 230, "input on the other desktop")?;
            unsafe { SetThreadDesktop(_back.0) }.map_err(text)
        })
        .join()
        .map_err(|_| "the check panicked".to_string())??;
        within(Duration::from_secs(3), "the user's desktop is back", || !elevated.secure())
    }

    /// Connects as a program the service does not know; 0 when it was sent away.
    pub fn intruder() -> i32 {
        let started = Instant::now();
        let mut pipe = loop {
            let opened = std::fs::File::options()
                .read(true)
                .access_mode(0x0012_019B)
                .open(r"\\.\pipe\uz.tezconnect.service");
            match opened {
                Ok(pipe) => break pipe,
                Err(e) if started.elapsed() > Duration::from_secs(5) => {
                    eprintln!("cannot even connect: {e}");
                    return 2;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        // Tez Connect would hear from the helper; anyone else gets a closed pipe.
        match pipe.read(&mut [0; 1]) {
            Ok(1..) => 1,
            _ => 0,
        }
    }
}
