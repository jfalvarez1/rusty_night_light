//! Is a fullscreen app showing, and is it one the user wants tinted anyway?

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

/// `ignore` holds lowercase exe names that keep the tint.
pub fn active(ignore: &[String]) -> bool {
    let state = unsafe { SHQueryUserNotificationState() };
    matches!(state, Ok(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN))
        && (ignore.is_empty() || should_pause(&fullscreen_exes(), ignore))
}

/// Pauses unless every fullscreen app found is on the ignore list.
fn should_pause(exes: &[Option<String>], ignore: &[String]) -> bool {
    exes.is_empty() || exes.iter().any(|e| e.as_ref().is_none_or(|name| !ignore.contains(name)))
}

/// Owners of the windows that fill a display. A fullscreen window need not have the focus, for
/// example a video on one display while the user types on another, so each display is checked.
fn fullscreen_exes() -> Vec<Option<String>> {
    unsafe extern "system" fn on_monitor(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
        unsafe {
            let found = &mut *(data.0 as *mut Vec<HWND>);
            let m = *rect;
            let centre = POINT { x: (m.left + m.right) / 2, y: (m.top + m.bottom) / 2 };
            let top = GetAncestor(WindowFromPoint(centre), GA_ROOT);
            let mut w = RECT::default();
            if GetWindowRect(top, &mut w).is_ok()
                && w.left <= m.left && w.top <= m.top && w.right >= m.right && w.bottom >= m.bottom
                && owner(top) != owner(GetShellWindow())
            {
                found.push(top);
            }
            true.into()
        }
    }
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(on_monitor), LPARAM(&raw mut windows as isize));
        if windows.is_empty() {
            windows.push(GetForegroundWindow());
        }
    }
    windows.into_iter().map(|w| exe_name(owner(w))).collect()
}

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

fn exe_name(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let text = PWSTR(path.as_mut_ptr());
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, text, &mut len);
        let _ = CloseHandle(process);
        found.ok()?;
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    path.rsplit('\\').next().map(str::to_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_unless_every_fullscreen_app_is_ignored() {
        let ignore = ["vlc.exe".to_string()];
        let app = |n: &str| Some(n.to_string());
        assert!(!should_pause(&[app("vlc.exe")], &ignore));
        assert!(should_pause(&[app("game.exe")], &ignore));
        assert!(should_pause(&[app("vlc.exe"), app("game.exe")], &ignore));
        assert!(should_pause(&[None], &ignore));
        assert!(should_pause(&[], &ignore));
    }

    #[test]
    fn finds_this_process_by_name() {
        let name = exe_name(std::process::id()).unwrap();
        assert!(name.starts_with("night_light") && name.ends_with(".exe"), "{name}");
    }
}
