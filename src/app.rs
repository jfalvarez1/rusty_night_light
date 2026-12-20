//! The tray app: one hidden window, one thread, asleep unless Windows sends a message.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::{CreateMutexW, INFINITE, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{NIN_SELECT, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::color::{self, NEUTRAL};
use crate::config::{self, Config, Hotkey};
use crate::fullscreen::Fullscreen;
use crate::gamma::{self, Gamma};
use crate::guard::Guard;
use crate::schedule::{self, Controls, Status};
use crate::tray::{self, MenuState, Tray, WM_TRAY, wide};
use crate::{clock, slider, solar};

const MUTEX: PCWSTR = w!("Local\\NightLightTray");
const CLASS: PCWSTR = w!("NightLightTray");

const WM_MISSED: u32 = WM_APP + 2;
const WM_FOREGROUND: u32 = WM_APP + 3;

const TICK: usize = 1;
const POLL: usize = 2;
const FADE: usize = 3;
const SETTLE: usize = 4;

const FADE_SECONDS: f64 = 1.0;
/// Jumps larger than this many mireds are faded instead of applied at once.
const FADE_ABOVE: f64 = 8.0;

const HOTKEY: i32 = 1;

/// Enter or Space on the tray icon. The windows crate does not define it.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

static ENDING: AtomicBool = AtomicBool::new(false);
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct Fade {
    from: u32,
    to: u32,
    start: Instant,
}

struct App {
    hwnd: HWND,
    path: PathBuf,
    modified: Option<SystemTime>,
    cfg: Config,
    problem: Option<String>,
    controls: Controls,
    status: Status,
    fullscreen: Fullscreen,
    gamma: Gamma,
    shown: u32,
    fade: Option<Fade>,
    /// Shown instead of the schedule while the warmth slider is open.
    preview: Option<u32>,
    polling: bool,
    /// Milliseconds between looks at the clock.
    tick: u32,
    hotkey: Option<Hotkey>,
    tray: Tray,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Runs `f` on the app, unless Windows re-entered us while it was busy; then treats it as a
/// missed display change, the event that needs the most done.
fn with_app<R>(hwnd: HWND, f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut app) => app.as_mut().map(f),
        Err(_) => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_MISSED, WPARAM(0), LPARAM(0));
            }
            None
        }
    })
}

impl App {
    fn new(hwnd: HWND, path: PathBuf) -> Self {
        let gamma = Gamma::new();
        let mut app = App {
            hwnd,
            path,
            modified: None,
            cfg: Config::default(),
            problem: None,
            controls: Controls { enabled: true, pause_until: None, fullscreen: false },
            status: Status::Active,
            fullscreen: Fullscreen::default(),
            shown: gamma.shown(),
            gamma,
            fade: None,
            preview: None,
            polling: false,
            tick: 0,
            hotkey: None,
            tray: Tray::new(hwnd),
        };
        app.tray.add();
        app.load_config();
        app
    }

    fn load_config(&mut self) {
        self.modified = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        let loaded = std::fs::read_to_string(&self.path).map_err(|e| e.to_string());
        match loaded.and_then(|text| config::parse(&text)) {
            Ok(cfg) => {
                self.cfg = cfg;
                self.problem = None;
            }
            Err(e) => {
                self.tray.say(&format!("config.toml was not loaded: {e}"));
                self.problem = Some(e);
            }
        }
        if self.hotkey != self.cfg.hotkey {
            self.register_hotkey();
        }
    }

    fn reload_if_saved(&mut self) {
        let modified = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if modified.is_some() && modified != self.modified {
            self.load_config();
        }
    }

    fn register_hotkey(&mut self) {
        unsafe {
            if self.hotkey.is_some() {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY);
            }
            self.hotkey = self.cfg.hotkey.clone();
            if let Some(h) = &self.hotkey
                && RegisterHotKey(Some(self.hwnd), HOTKEY, h.modifiers | MOD_NOREPEAT, h.key).is_err()
            {
                self.tray.say(&format!(
                    "{} is used by another app. Choose another hotkey in config.toml.",
                    h.text
                ));
                self.hotkey = None;
            }
        }
    }

    fn save(&mut self, key: &str, value: &str) -> bool {
        let saved = config::save_value(&self.path, key, value);
        match &saved {
            Ok(()) => self.load_config(),
            Err(e) => self.tray.say(&format!("Could not save config.toml: {e}")),
        }
        saved.is_ok()
    }

    fn set_tick(&mut self, seconds: f64) {
        let ms = (seconds * 1000.0).ceil() as u32;
        if ms != self.tick {
            self.tick = ms;
            unsafe { SetCoalescableTimer(Some(self.hwnd), TICK, ms, None, ms / 6) };
        }
    }

    fn set_polling(&mut self, on: bool) {
        if on != self.polling {
            self.polling = on;
            unsafe {
                if on {
                    SetCoalescableTimer(Some(self.hwnd), POLL, 5_000, None, 1_000);
                } else {
                    let _ = KillTimer(Some(self.hwnd), POLL);
                }
            }
        }
    }

    /// Works out the right temperature and moves towards it. `force` rewrites an unchanged tint.
    fn update(&mut self, force: bool) {
        if ENDING.load(Ordering::Relaxed) {
            return;
        }
        let now = now();
        self.controls.pause_until = self.controls.paused(now);
        let scheduled = schedule::scheduled(now, &self.cfg, clock::utc_offset);
        let watch = self.cfg.pause_fullscreen
            && self.controls.enabled
            && self.controls.pause_until.is_none()
            && scheduled < NEUTRAL;
        self.set_polling(watch);
        self.controls.fullscreen = watch && self.fullscreen.active(&self.cfg.fullscreen_ignore);

        let (goal, status) = schedule::resolve(now, scheduled, &self.controls);
        self.status = status;
        self.set_tick(match status {
            Status::Active => schedule::pace(now, &self.cfg, clock::utc_offset),
            _ => schedule::RELAXED,
        });
        self.go_to(self.preview.unwrap_or(goal), force);
        let text = self.headline(goal);
        self.tray.update(status == Status::Active, text);
    }

    fn go_to(&mut self, goal: u32, force: bool) {
        if self.fade.as_ref().is_some_and(|f| f.to == goal) {
            return;
        }
        let gap = (1e6 / self.shown as f64 - 1e6 / goal as f64).abs();
        if gap > FADE_ABOVE {
            self.fade = Some(Fade { from: self.shown, to: goal, start: Instant::now() });
            unsafe { SetTimer(Some(self.hwnd), FADE, 30, None) };
        } else {
            self.jump_to(goal, force);
        }
    }

    fn jump_to(&mut self, kelvin: u32, force: bool) {
        self.end_fade();
        self.shown = kelvin;
        self.gamma.show(kelvin, force);
        slider::show_limit(self.gamma.limit());
    }

    /// Fades to the first temperature, then follows the slider without delay.
    fn preview(&mut self, kelvin: u32) {
        if ENDING.load(Ordering::Relaxed) {
            return;
        }
        if self.preview.replace(kelvin).is_some() {
            self.jump_to(kelvin, false);
        } else {
            self.update(false);
        }
    }

    fn end_preview(&mut self, save: u32) {
        self.preview = None;
        if save > 0 {
            self.save("night_kelvin", &save.to_string());
        }
        self.update(false);
    }

    fn end_fade(&mut self) {
        if self.fade.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), FADE);
            }
        }
    }

    fn step_fade(&mut self) {
        let Some(f) = &self.fade else { return };
        let done = f.start.elapsed().as_secs_f64() / FADE_SECONDS;
        self.shown = color::blend(f.from, f.to, done);
        if done >= 1.0 {
            self.end_fade();
        }
        self.gamma.show(self.shown, false);
        slider::show_limit(self.gamma.limit());
    }

    fn headline(&self, goal: u32) -> String {
        let next = solar::upcoming(now(), self.cfg.source(), clock::utc_offset).first().copied();
        let kelvin = goal.max(self.gamma.limit().unwrap_or(0));
        tray::headline(kelvin, self.status, next, clock::at)
    }

    fn displays_changed(&mut self) {
        self.gamma.refresh();
        self.update(true);
        unsafe { SetTimer(Some(self.hwnd), SETTLE, 2_000, None) };
    }

    fn menu_state(&mut self) -> MenuState {
        self.reload_if_saved();
        self.update(false);
        let goal = self.fade.as_ref().map_or(self.shown, |f| f.to);
        let paused = self.controls.pause_until.is_some();
        MenuState {
            headline: self.headline(goal),
            problem: self.problem.clone(),
            limit: self.gamma.limit(),
            untintable: self.gamma.untintable(),
            has_location: self.cfg.location.is_some(),
            follows_location: self.cfg.location.is_some() && self.cfg.use_location,
            sunrise: self.cfg.sunrise,
            sunset: self.cfg.sunset,
            fade: self.cfg.transition_minutes,
            on: self.controls.enabled && !paused,
            paused,
            can_pause_to_sunrise: schedule::sunrise_pause_end(now(), &self.cfg, clock::utc_offset).is_some(),
            night_kelvin: self.cfg.night_kelvin,
            pause_fullscreen: self.cfg.pause_fullscreen,
            hotkey: self.hotkey.as_ref().map(|h| h.text.clone()),
        }
    }

    /// Without a location there is no choice to save, and a saved "no" would ignore one added later.
    fn follow_location(&mut self, yes: bool) {
        if self.cfg.location.is_some() && self.cfg.use_location != yes {
            self.save("use_location", if yes { "true" } else { "false" });
        }
        self.update(false);
    }

    /// Choosing a time also switches to the chosen times.
    fn set_time(&mut self, key: &str, minutes: u32) {
        if self.save(key, &format!("\"{:02}:{:02}\"", minutes / 60, minutes % 60)) {
            self.follow_location(false);
        }
    }

    fn pause(&mut self, until: Option<f64>) {
        self.controls.pause_until = until;
        self.update(false);
    }

    fn toggle(&mut self) {
        self.controls.toggle(now());
        self.update(false);
    }
}

fn open_menu(hwnd: HWND, x: i32, y: i32) {
    if MENU_OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    let chosen = with_app(hwnd, App::menu_state).and_then(|s| tray::build_menu(&s).ok()).map(|menu| unsafe {
        // The menu only closes on an outside click if its owner is in front.
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let id = TrackPopupMenuEx(menu, flags.0, x, y, hwnd, None).0;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        id as u32
    });
    MENU_OPEN.store(false, Ordering::Relaxed);
    if let Some(id) = chosen {
        command(hwnd, id, (x, y));
    }
}

fn command(hwnd: HWND, id: u32, at: (i32, i32)) {
    match id {
        tray::TOGGLE => _ = with_app(hwnd, App::toggle),
        tray::RESUME => _ = with_app(hwnd, |a| a.pause(None)),
        tray::PAUSE_15 => _ = with_app(hwnd, |a| a.pause(Some(now() + 15.0 * 60.0))),
        tray::PAUSE_60 => _ = with_app(hwnd, |a| a.pause(Some(now() + 3600.0))),
        tray::PAUSE_SUNRISE => {
            _ = with_app(hwnd, |a| a.pause(schedule::sunrise_pause_end(now(), &a.cfg, clock::utc_offset)))
        }
        tray::FULLSCREEN => {
            _ = with_app(hwnd, |a| {
                a.save("pause_fullscreen", if a.cfg.pause_fullscreen { "false" } else { "true" });
                a.update(false);
            })
        }
        tray::FOLLOW_LOCATION => _ = with_app(hwnd, |a| a.follow_location(true)),
        tray::FOLLOW_TIMES => _ = with_app(hwnd, |a| a.follow_location(false)),
        tray::SUNRISE..tray::SUNSET => _ = with_app(hwnd, |a| a.set_time("sunrise", id - tray::SUNRISE)),
        tray::SUNSET..tray::FADE => _ = with_app(hwnd, |a| a.set_time("sunset", id - tray::SUNSET)),
        tray::FADE.. => {
            _ = with_app(hwnd, |a| {
                a.save("transition_minutes", &(id - tray::FADE).to_string());
                a.update(false);
            })
        }
        tray::WARMTH => {
            // Opened outside `with_app`, because the slider calls back into the app.
            let now = with_app(hwnd, |a| (a.cfg.night_kelvin, a.cfg.day_kelvin, a.gamma.limit()));
            if let Some((night, day, limit)) = now
                && let Err(e) = slider::open(hwnd, at, night, day, limit)
            {
                with_app(hwnd, |a| a.tray.say(&format!("The slider did not open: {}", e.message())));
            }
        }
        tray::OPEN_CONFIG => {
            if let Some(path) = with_app(hwnd, |a| a.path.clone()) {
                open_in_editor(hwnd, &path);
            }
        }
        tray::EXPLAIN_LIMIT => explain_limit(hwnd),
        tray::QUIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

/// Always Notepad, because Windows has no default program for .toml files.
fn open_in_editor(hwnd: HWND, path: &Path) {
    let file = wide(&format!("\"{}\"", path.display()));
    let result = unsafe {
        ShellExecuteW(
            None, w!("open"), w!("notepad.exe"), PCWSTR(file.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        with_app(hwnd, |a| a.tray.say(&format!("Notepad did not open. Edit {}", path.display())));
    }
}

fn explain_limit(hwnd: HWND) {
    unsafe {
        MessageBoxW(
            Some(hwnd),
            w!("Windows refuses very warm colours by default, so Night Light is using the warmest \
                one it accepts.\n\nMany people lift this limit with a registry value. Night Light \
                never changes it for you. To do it yourself, run this in an administrator terminal \
                and then restart Windows:\n\n\
                reg add \"HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ICM\" \
                /v GdiIcmGammaRange /t REG_DWORD /d 256 /f\n\n\
                To undo it, delete the GdiIcmGammaRange value.\n\n\
                Press Ctrl+C to copy this message."),
            w!("Night Light"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

unsafe extern "system" fn on_foreground(
    _: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32,
) {
    unsafe {
        if let Ok(hwnd) = FindWindowW(CLASS, PCWSTR::null()) {
            let _ = PostMessageW(Some(hwnd), WM_FOREGROUND, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let word = |v: isize| v as u16 as i16 as i32;
    match msg {
        WM_TIMER => {
            match wp.0 {
                TICK => _ = with_app(hwnd, |a| {
                    a.gamma.refresh_if_stale();
                    a.reload_if_saved();
                    a.update(true);
                }),
                POLL => _ = with_app(hwnd, |a| a.update(false)),
                FADE => _ = with_app(hwnd, App::step_fade),
                SETTLE => {
                    unsafe { _ = KillTimer(Some(hwnd), SETTLE) };
                    _ = with_app(hwnd, |a| {
                        a.gamma.refresh();
                        a.update(true);
                    });
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_TIMECHANGE => _ = with_app(hwnd, |a| a.update(false)),
        WM_FOREGROUND => _ = with_app(hwnd, |a| {
            a.reload_if_saved();
            a.update(false);
        }),
        WM_HOTKEY => _ = with_app(hwnd, App::toggle),
        slider::WM_PREVIEW => _ = with_app(hwnd, |a| a.preview(wp.0 as u32)),
        slider::WM_PREVIEW_END => _ = with_app(hwnd, |a| a.end_preview(wp.0 as u32)),
        WM_TRAY => {
            if matches!(lp.0 as u16 as u32, WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT) {
                open_menu(hwnd, word(wp.0 as isize), word((wp.0 >> 16) as isize));
            }
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE | WM_MISSED => _ = with_app(hwnd, App::displays_changed),
        WM_POWERBROADCAST => {
            let display_on = || unsafe {
                (lp.0 as *const POWERBROADCAST_SETTING).as_ref().is_some_and(|s| s.Data[0] == 1)
            };
            match wp.0 as u32 {
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => _ = with_app(hwnd, App::displays_changed),
                PBT_POWERSETTINGCHANGE if display_on() => _ = with_app(hwnd, App::displays_changed),
                _ => {}
            }
            return LRESULT(1);
        }
        WM_WTSSESSION_CHANGE if matches!(wp.0 as u32, WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT) => {
            _ = with_app(hwnd, App::displays_changed)
        }
        WM_ENDSESSION => {
            if wp.0 != 0 {
                ENDING.store(true, Ordering::Relaxed);
                gamma::restore_if_tinted();
                unsafe { _ = DestroyWindow(hwnd) };
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            ENDING.store(true, Ordering::Relaxed);
            match APP.with(|cell| cell.try_borrow_mut().map(|mut app| app.take())) {
                Ok(app) => drop(app),
                Err(_) => gamma::restore_if_tinted(),
            }
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => _ = with_app(hwnd, |a| a.tray.add()),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub fn already_running() -> bool {
    unsafe {
        OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, MUTEX).map(|h| CloseHandle(h)).is_ok()
    }
}

pub fn say_already_running() {
    unsafe {
        MessageBoxW(
            None,
            w!("Night Light is already running. Look for the moon icon in the system tray."),
            w!("Night Light"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn create_window() -> windows::core::Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // A hidden top-level window: message-only windows do not get display or power broadcasts.
        CreateWindowExW(
            WS_EX_TOOLWINDOW, CLASS, w!("Night Light"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None,
        )
    }
}

/// The tray process. Returns once the user quits or Windows shuts down.
pub fn run(guard: u32) -> Result<(), String> {
    let _mutex = unsafe { CreateMutexW(None, false, MUTEX) }.map_err(|e| e.message())?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    gamma::restore_on_crash();
    let mut guard = Guard::attach(guard);

    let path = config::locate()?;
    let first_run = !path.exists();
    if first_run {
        let write = || {
            std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
            std::fs::write(&path, config::TEMPLATE)
        };
        write().map_err(|e| format!("{}: {e}", path.display()))?;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        tray::use_dark_menus();
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        let hwnd = create_window().map_err(|e| e.message())?;
        let mut app = App::new(hwnd, path);
        app.update(false);
        if first_run {
            let (set, rise) = (clock::of_day(app.cfg.sunset), clock::of_day(app.cfg.sunrise));
            app.tray.say(&format!("Warming the screen from {set} to {rise}. Click the moon to change that."));
        }
        APP.with(|cell| *cell.borrow_mut() = Some(app));

        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT,
        );
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        let _ = RegisterPowerSettingNotification(
            HANDLE(hwnd.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        let mut msg = MSG::default();
        loop {
            guard.ensure();
            let watched = guard.handle();
            let woke = MsgWaitForMultipleObjectsEx(
                watched.as_ref().map(std::slice::from_ref), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE,
            );
            if watched.is_some() && (woke == WAIT_OBJECT_0 || woke == WAIT_FAILED) {
                guard.lost();
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                DispatchMessageW(&msg);
            }
        }
    }
}
