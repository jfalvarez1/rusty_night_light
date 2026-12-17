//! Tray icon, balloon messages, menu contents and the text they show.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCSTR, PCWSTR, w};

use crate::clock;
use crate::schedule::Status;
use crate::solar::{Event, Sun};

pub const WM_TRAY: u32 = WM_APP + 1;

pub const TOGGLE: u32 = 1;
pub const FULLSCREEN: u32 = 2;
pub const OPEN_CONFIG: u32 = 3;
pub const QUIT: u32 = 4;
pub const EXPLAIN_LIMIT: u32 = 5;
pub const PAUSE_15: u32 = 10;
pub const PAUSE_60: u32 = 11;
pub const PAUSE_SUNRISE: u32 = 12;
pub const RESUME: u32 = 13;
pub const WARMTH: u32 = 6;
pub const FOLLOW_LOCATION: u32 = 7;
pub const FOLLOW_TIMES: u32 = 8;
/// A time in the Sunrise or Sunset menu has one of these plus its minutes after midnight.
pub const SUNRISE: u32 = 2000;
pub const SUNSET: u32 = 4000;
/// A length in the Fade menu has this plus its minutes.
pub const FADE: u32 = 6000;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn copy_text(to: &mut [u16], s: &str) {
    to.fill(0);
    let room = to.len() - 1;
    for (slot, c) in to[..room].iter_mut().zip(s.encode_utf16()) {
        *slot = c;
    }
}

/// For example "3400K - sunrise 07:12" or "6500K (off) - sunset 17:32".
pub fn headline(kelvin: u32, status: Status, next: Option<Event>, clock: impl Fn(f64) -> String) -> String {
    let note = match status {
        Status::Active => String::new(),
        Status::Off => " (off)".into(),
        Status::Paused(until) => format!(" (paused until {})", clock(until)),
        Status::Fullscreen => " (fullscreen app)".into(),
    };
    let sun = match next {
        Some(Event { at, kind: Sun::Sunrise }) => format!("sunrise {}", clock(at)),
        Some(Event { at, kind: Sun::Sunset }) => format!("sunset {}", clock(at)),
        None => "no sunrise or sunset soon".into(),
    };
    format!("{kelvin}K{note} - {sun}")
}

fn fade_name(minutes: u32) -> String {
    match minutes {
        0 => "Instant".into(),
        1 => "1 minute".into(),
        60 => "1 hour".into(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

/// Everything the menu needs, gathered before it opens.
pub struct MenuState {
    pub headline: String,
    pub problem: Option<String>,
    pub limit: Option<u32>,
    pub untintable: usize,
    pub has_location: bool,
    pub follows_location: bool,
    pub sunrise: u32,
    pub sunset: u32,
    pub fade: u32,
    pub on: bool,
    pub paused: bool,
    pub can_pause_to_sunrise: bool,
    pub night_kelvin: u32,
    pub pause_fullscreen: bool,
    pub hotkey: Option<String>,
}

/// Windows has no documented call for dark menus. These two uxtheme exports have numbers but no names;
/// if a future Windows drops them, the menu is light again.
pub fn use_dark_menus() {
    const FORCE_DARK: i32 = 2;
    unsafe {
        let Ok(theme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let export = |number: usize| GetProcAddress(theme, PCSTR(number as *const u8));
        if let (Some(set_app_mode), Some(refresh_menus)) = (export(135), export(136)) {
            let set_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_app_mode);
            set_app_mode(FORCE_DARK);
            refresh_menus();
        }
    }
}

pub fn build_menu(s: &MenuState) -> windows::core::Result<HMENU> {
    let add = |menu: HMENU, id: u32, text: &str, checked: bool, enabled: bool| unsafe {
        let mut flags = MF_STRING;
        if checked {
            flags |= MF_CHECKED;
        }
        if !enabled {
            flags |= MF_GRAYED;
        }
        AppendMenuW(menu, flags, id as usize, PCWSTR(wide(&text.replace('&', "&&")).as_ptr()))
    };
    let line = |menu: HMENU| unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
    let submenu = |menu: HMENU, text: &str, sub: HMENU| unsafe {
        AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide(text).as_ptr()))
    };

    unsafe {
        let menu = CreatePopupMenu()?;
        add(menu, 0, &s.headline, false, false)?;
        if let Some(problem) = &s.problem {
            add(menu, OPEN_CONFIG, &format!("Fix config.toml: {problem}"), false, true)?;
        }
        if let Some(limit) = s.limit.filter(|l| s.night_kelvin < *l) {
            add(menu, EXPLAIN_LIMIT, &format!("Windows limits warmth to {limit}K..."), false, true)?;
        }
        if s.untintable > 0 {
            let text = format!("No tint on {} display(s): HDR is on or not supported", s.untintable);
            add(menu, 0, &text, false, false)?;
        }
        line(menu)?;

        let hotkey = s.hotkey.as_ref().map_or(String::new(), |h| format!("\t{h}"));
        add(menu, TOGGLE, &format!("On{hotkey}"), s.on, true)?;

        let pause = CreatePopupMenu()?;
        let can_pause = s.on || s.paused;
        if s.paused {
            add(pause, RESUME, "Resume now", false, true)?;
            line(pause)?;
        }
        add(pause, PAUSE_15, "15 minutes", false, can_pause)?;
        add(pause, PAUSE_60, "1 hour", false, can_pause)?;
        add(pause, PAUSE_SUNRISE, "Until sunrise", false, can_pause && s.can_pause_to_sunrise)?;
        submenu(menu, "Pause", pause)?;

        let schedule = CreatePopupMenu()?;
        if s.has_location {
            add(schedule, FOLLOW_LOCATION, "Sunrise and sunset at my location", s.follows_location, true)?;
        } else {
            add(schedule, OPEN_CONFIG, "Add my location...", false, true)?;
        }
        let times = format!("Day from {} to {}", clock::of_day(s.sunrise), clock::of_day(s.sunset));
        add(schedule, FOLLOW_TIMES, &times, !s.follows_location, true)?;
        line(schedule)?;
        let sides = [("Set sunrise", SUNRISE, s.sunrise, 4..10), ("Set sunset", SUNSET, s.sunset, 16..24)];
        for (name, id, now, hours) in sides {
            let list = CreatePopupMenu()?;
            for minutes in hours.flat_map(|h| [h * 60, h * 60 + 30]) {
                add(list, id + minutes, &clock::of_day(minutes), minutes == now, true)?;
            }
            line(list)?;
            add(list, OPEN_CONFIG, "Another time...", false, true)?;
            submenu(schedule, name, list)?;
        }
        let fade = CreatePopupMenu()?;
        for minutes in [0, 5, 15, 30, 45, 60, 90, 120] {
            add(fade, FADE + minutes, &fade_name(minutes), minutes == s.fade, true)?;
        }
        submenu(schedule, &format!("Fade ({})", fade_name(s.fade)), fade)?;
        submenu(menu, "Schedule", schedule)?;

        add(menu, WARMTH, &format!("Night warmth ({}K)...", s.night_kelvin), false, true)?;
        add(menu, FULLSCREEN, "Pause for fullscreen apps", s.pause_fullscreen, true)?;
        line(menu)?;
        add(menu, OPEN_CONFIG, "Open config.toml", false, true)?;
        add(menu, QUIT, "Quit", false, true)?;
        Ok(menu)
    }
}

pub struct Tray {
    hwnd: HWND,
    amber: HICON,
    grey: HICON,
    added: bool,
    shown: (bool, String),
}

impl Tray {
    pub fn new(hwnd: HWND) -> Self {
        Tray {
            hwnd,
            amber: moon([255, 176, 64]),
            grey: moon([150, 150, 150]),
            added: false,
            shown: (false, "Night Light".into()),
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: if self.shown.0 { self.amber } else { self.grey },
            ..Default::default()
        };
        copy_text(&mut d.szTip, &self.shown.1);
        d
    }

    /// Also used after Explorer restarts. Retried on each tick, as the taskbar may not be ready.
    /// Adding fails if the icon is already there, so then it is updated instead.
    pub fn add(&mut self) {
        let mut d = self.data();
        unsafe {
            self.added = Shell_NotifyIconW(NIM_ADD, &d).as_bool()
                || Shell_NotifyIconW(NIM_MODIFY, &d).as_bool();
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    pub fn update(&mut self, lit: bool, text: String) {
        let next = (lit, format!("Night Light: {text}"));
        let changed = next != self.shown;
        self.shown = next;
        if !self.added {
            self.add();
        } else if changed {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data());
            }
        }
    }

    pub fn say(&self, text: &str) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
        copy_text(&mut d.szInfoTitle, "Night Light");
        copy_text(&mut d.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = DestroyIcon(self.amber);
            let _ = DestroyIcon(self.grey);
        }
    }
}

/// Opacity 0 to 255 of a crescent moon, rows from top to bottom.
fn crescent(size: usize) -> Vec<u8> {
    const SUB: usize = 4;
    let inside = |x: f64, y: f64, cx: f64, cy: f64, r: f64| (x - cx).powi(2) + (y - cy).powi(2) < r * r;
    let at = |i: usize, s: usize| (i as f64 + (s as f64 + 0.5) / SUB as f64) / size as f64;
    let mut out = Vec::with_capacity(size * size);
    for py in 0..size {
        for px in 0..size {
            let hits = (0..SUB * SUB)
                .filter(|s| {
                    let (x, y) = (at(px, s % SUB), at(py, s / SUB));
                    inside(x, y, 0.48, 0.52, 0.46) && !inside(x, y, 0.68, 0.34, 0.38)
                })
                .count();
            out.push((hits * 255 / (SUB * SUB)) as u8);
        }
    }
    out
}

fn moon([r, g, b]: [u8; 3]) -> HICON {
    unsafe {
        let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()).clamp(16, 64) as usize;
        let alpha = crescent(size);
        // Icon image format: BITMAPINFOHEADER, BGRA rows bottom-up, then a 1-bit mask left empty.
        let mask = size.div_ceil(32) * 4 * size;
        let mut bits = Vec::with_capacity(40 + size * size * 4 + mask);
        for field in [40u32, size as u32, size as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            bits.extend(field.to_le_bytes());
        }
        for row in alpha.chunks(size).rev() {
            for a in row {
                bits.extend([b, g, r, *a]);
            }
        }
        bits.resize(bits.len() + mask, 0);
        let side = size as i32;
        CreateIconFromResourceEx(&bits, true, 0x0003_0000, side, side, LR_DEFAULTCOLOR)
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(v: f64) -> String {
        format!("<{v}>")
    }

    #[test]
    fn headlines() {
        let rise = Some(Event { at: 7.0, kind: Sun::Sunrise });
        let set = Some(Event { at: 9.0, kind: Sun::Sunset });
        assert_eq!(headline(3400, Status::Active, rise, t), "3400K - sunrise <7>");
        assert_eq!(headline(6500, Status::Off, set, t), "6500K (off) - sunset <9>");
        assert_eq!(headline(6500, Status::Paused(8.0), set, t), "6500K (paused until <8>) - sunset <9>");
        assert_eq!(headline(6500, Status::Fullscreen, rise, t), "6500K (fullscreen app) - sunrise <7>");
        assert_eq!(headline(6500, Status::Active, None, t), "6500K - no sunrise or sunset soon");
    }

    #[test]
    fn fade_names() {
        let names = [0, 1, 5, 60, 90, 120].map(fade_name);
        assert_eq!(names, ["Instant", "1 minute", "5 minutes", "1 hour", "90 minutes", "2 hours"]);
    }

    #[test]
    fn long_text_is_cut_and_terminated() {
        let mut buf = [7u16; 4];
        copy_text(&mut buf, "abcdef");
        assert_eq!(buf, ['a' as u16, 'b' as u16, 'c' as u16, 0]);
        copy_text(&mut buf, "x");
        assert_eq!(buf, ['x' as u16, 0, 0, 0]);
    }

    #[test]
    fn the_icon_is_a_crescent_and_windows_accepts_it() {
        let a = crescent(16);
        assert!(a.contains(&255) && a[0] == 0 && a[5 * 16 + 11] == 0 && a[9 * 16 + 3] == 255);
        assert!(!moon([255, 176, 64]).is_invalid());
    }
}
