#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod clock;
mod color;
mod config;
mod fullscreen;
mod gamma;
mod guard;
mod schedule;
mod slider;
mod solar;
mod startup;
mod tray;

use std::process::ExitCode;

use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::{PCWSTR, w};

const USAGE: &str = "Night Light

  night_light                    start in the system tray
  night_light --install-startup  start when you sign in (current user only)
  night_light --remove-startup   stop starting when you sign in
  night_light --reset            put every display back to normal colour";

fn print(result: Result<String, String>) -> ExitCode {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(text) => {
            eprintln!("{text}");
            ExitCode::FAILURE
        }
    }
}

fn show_error(result: Result<(), String>) -> ExitCode {
    let Err(text) = result else { return ExitCode::SUCCESS };
    unsafe {
        let text = tray::wide(&text);
        MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Night Light"), MB_OK | MB_ICONERROR);
    }
    ExitCode::FAILURE
}

fn reset() -> Result<String, String> {
    if !gamma::restore_all() {
        return Err("At least one display did not confirm the reset.".into());
    }
    let note = if app::already_running() { " Night Light is running and may tint them again." } else { "" };
    Ok(format!("All displays are back to normal colour.{note}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pid = || args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0);
    match args.first().map(String::as_str) {
        None if app::already_running() => {
            app::say_already_running();
            ExitCode::SUCCESS
        }
        None => show_error(guard::start_app()),
        Some("--app") => match show_error(app::run(pid())) {
            // A failing exit code makes the guard keep trying to restore the screen.
            _ if gamma::still_tinted() => ExitCode::from(2),
            code => code,
        },
        Some("--guard") => {
            guard::watch(pid());
            ExitCode::SUCCESS
        }
        Some("--install-startup") => print(startup::install()),
        Some("--remove-startup") => print(startup::remove()),
        Some("--reset") => print(reset()),
        Some("--help" | "-h") => print(Ok(USAGE.into())),
        Some(other) => print(Err(format!("Unknown option {other}\n\n{USAGE}"))),
    }
}
