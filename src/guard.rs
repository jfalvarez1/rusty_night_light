//! The guard is a second, sleeping copy of the exe. It starts the app, waits for it to die, and
//! restores the screen if the app did not exit cleanly. As the app's parent it survives a kill of
//! the app's whole process tree.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::*;

use crate::gamma;

const RESPAWN_GAP: Duration = Duration::from_secs(10);

fn restore_with_retries() {
    for _ in 0..10 {
        if gamma::restore_tinted_displays() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn this_exe(role: &str) -> std::io::Result<Command> {
    let mut c = Command::new(std::env::current_exe()?);
    c.args([role, &std::process::id().to_string()]);
    Ok(c)
}

/// Normal start: run the app as a child and stay behind to guard it.
pub fn start_app() -> Result<(), String> {
    let status = this_exe("--app")
        .and_then(|mut c| c.status())
        .map_err(|e| format!("Night Light could not start: {e}"))?;
    if !status.success() {
        restore_with_retries();
    }
    Ok(())
}

fn open(pid: u32) -> Option<OwnedHandle> {
    let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    unsafe { OpenProcess(access, false, pid).ok().map(|h| OwnedHandle::from_raw_handle(h.0)) }
}

/// Replacement guard, started by the app when the original guard dies.
pub fn watch(app: u32) {
    let mut code = 1;
    if let Some(process) = open(app) {
        let h = HANDLE(process.as_raw_handle());
        unsafe {
            if WaitForSingleObject(h, INFINITE) == WAIT_OBJECT_0 {
                let _ = GetExitCodeProcess(h, &mut code);
            }
        }
    }
    if code != 0 {
        restore_with_retries();
    }
}

/// The app's view of its guard.
pub struct Guard {
    process: Option<OwnedHandle>,
    started: Instant,
}

impl Guard {
    pub fn attach(pid: u32) -> Self {
        Guard { process: open(pid), started: Instant::now() }
    }

    pub fn handle(&self) -> Option<HANDLE> {
        self.process.as_ref().map(|p| HANDLE(p.as_raw_handle()))
    }

    pub fn lost(&mut self) {
        self.process = None;
    }

    /// Starts a new guard if there is none, at most once per gap so it cannot spin.
    pub fn ensure(&mut self) {
        if self.process.is_none() && self.started.elapsed() >= RESPAWN_GAP {
            self.started = Instant::now();
            self.process = this_exe("--guard").and_then(|mut c| c.spawn()).ok().map(OwnedHandle::from);
        }
    }
}
