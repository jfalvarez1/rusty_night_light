//! Applies ramps to every display, and puts linear gamma back however the process ends.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
};
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};
use windows::core::{BOOL, PCWSTR, w};

use crate::color::{self, NEUTRAL, Ramp, TOLERANCE};

type DeviceName = [u16; 32];

static TINTED: AtomicBool = AtomicBool::new(false);

/// What one display is showing and what it will accept.
#[derive(Default)]
struct Panel {
    hdr: bool,
    applied: Option<u32>,
    floor: u32,
    refuses_tint: bool,
}

impl Panel {
    fn tinted(&self) -> bool {
        self.applied.is_some_and(|k| k < NEUTRAL)
    }

    /// Returns false if the display needs to be looked up again.
    fn show(&mut self, kelvin: u32, force: bool, write: impl Fn(&Ramp) -> bool) -> bool {
        let goal = if self.hdr { NEUTRAL } else { kelvin.max(self.floor) };
        if goal == NEUTRAL {
            // An untinted display is never written to, so calibration curves survive.
            if self.tinted() {
                if !write(&color::ramp(NEUTRAL)) {
                    return false;
                }
                self.applied = Some(NEUTRAL);
            }
            return true;
        }
        if !force && (self.refuses_tint || self.applied == Some(goal)) {
            return true;
        }
        if write(&color::ramp(goal)) {
            self.applied = Some(goal);
            self.refuses_tint = false;
            return true;
        }
        if self.refuses_tint {
            return true;
        }
        if self.applied.is_some_and(|k| k <= goal) {
            // This display took an equal or warmer ramp before, so this is not a warmth limit.
            return false;
        }
        // Refused ramps leave the screen unchanged, so stepping cooler does not flicker.
        for k in ((goal / 50 + 1) * 50..NEUTRAL).step_by(50) {
            if write(&color::ramp(k)) {
                // Ask for the goal once more: if it works now, the refusal was only a hiccup.
                let hiccup = write(&color::ramp(goal));
                self.floor = if hiccup { 0 } else { k };
                self.applied = Some(if hiccup { goal } else { k });
                return true;
            }
        }
        self.refuses_tint = true;
        true
    }
}

struct Monitor {
    name: DeviceName,
    dc: HDC,
    panel: Panel,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
        }
    }
}

#[derive(Default)]
pub struct Gamma {
    monitors: Vec<Monitor>,
    stale: bool,
}

impl Gamma {
    pub fn new() -> Self {
        let mut g = Gamma::default();
        g.refresh();
        g
    }

    /// Looks the displays up again. State is read back from each display, so a driver reset or a
    /// tint left behind by a killed copy is noticed.
    pub fn refresh(&mut self) {
        let old = std::mem::take(&mut self.monitors);
        let hdr = hdr_displays();
        each_display(&mut |name, dc| {
            let before = old.iter().find(|m| m.name == *name).and_then(|m| m.panel.applied);
            let applied = read(dc).and_then(|r| color::identify(&r, TOLERANCE)).or(before);
            let panel = Panel { hdr: hdr.contains(name), applied, ..Panel::default() };
            self.monitors.push(Monitor { name: *name, dc, panel });
            Keep::Open
        });
        self.stale = false;
        self.note_tint();
    }

    pub fn refresh_if_stale(&mut self) {
        if self.stale || self.monitors.is_empty() {
            self.refresh();
        }
    }

    pub fn show(&mut self, kelvin: u32, force: bool) {
        for m in &mut self.monitors {
            let dc = m.dc;
            if !m.panel.show(kelvin, force, |r| write(dc, r)) {
                self.stale = true;
            }
        }
        self.note_tint();
    }

    /// The warmest temperature currently on any display.
    pub fn shown(&self) -> u32 {
        self.monitors.iter().filter_map(|m| m.panel.applied).min().unwrap_or(NEUTRAL)
    }

    /// The warmest temperature Windows will accept, if it has refused something warmer.
    pub fn limit(&self) -> Option<u32> {
        self.monitors.iter().map(|m| m.panel.floor).max().filter(|k| *k > 0)
    }

    pub fn untintable(&self) -> usize {
        self.monitors.iter().filter(|m| m.panel.hdr || m.panel.refuses_tint).count()
    }

    fn note_tint(&self) {
        TINTED.store(self.monitors.iter().any(|m| m.panel.tinted()), Ordering::Relaxed);
    }
}

impl Drop for Gamma {
    fn drop(&mut self) {
        self.show(NEUTRAL, true);
        if self.stale {
            restore_all();
        }
    }
}

enum Keep {
    Open,
    Closed,
}

type Visit<'a> = &'a mut dyn FnMut(&DeviceName, HDC) -> Keep;

/// Calls `visit` with a device context for each active display.
fn each_display(visit: Visit) {
    unsafe extern "system" fn on_monitor(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        unsafe {
            let visit = &mut *(data.0 as *mut Visit);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(m, (&raw mut info).cast()).as_bool() {
                let mut name = info.szDevice;
                let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
                name[end..].fill(0);
                let dc = CreateDCW(w!("DISPLAY"), PCWSTR(name.as_ptr()), PCWSTR::null(), None);
                if !dc.is_invalid() && matches!(visit(&name, dc), Keep::Closed) {
                    let _ = DeleteDC(dc);
                }
            }
            true.into()
        }
    }
    let mut visit = visit;
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(on_monitor), LPARAM(&raw mut visit as isize));
    }
}

fn read(dc: HDC) -> Option<Ramp> {
    let mut r: Ramp = [[0; 256]; 3];
    unsafe { GetDeviceGammaRamp(dc, r.as_mut_ptr().cast()) }.as_bool().then_some(r)
}

/// Windows can report success for a ramp it ignored, so only a matching read-back counts.
fn write(dc: HDC, want: &Ramp) -> bool {
    unsafe { SetDeviceGammaRamp(dc, want.as_ptr().cast()) }.as_bool()
        && read(dc).is_some_and(|got| color::same(&got, want, TOLERANCE))
}

/// Writes linear gamma to the chosen displays, using no app state so it is safe after a crash.
/// True if there is a display and every chosen one confirmed it.
fn restore_where(chosen: impl Fn(HDC) -> bool) -> bool {
    let linear = color::ramp(NEUTRAL);
    let (mut found, mut confirmed) = (false, true);
    each_display(&mut |_, dc| {
        found = true;
        if chosen(dc) {
            confirmed &= write(dc, &linear);
        }
        Keep::Closed
    });
    let done = found && confirmed;
    if done {
        TINTED.store(false, Ordering::Relaxed);
    }
    done
}

pub fn restore_all() -> bool {
    restore_where(|_| true)
}

/// For the guard, which cannot know what the dead app had tinted.
pub fn restore_tinted_displays() -> bool {
    restore_where(|dc| needs_restore(read(dc)))
}

/// Whether a display may still hold this app's tint. Linear ramps and calibration curves do not.
/// Looser than `TOLERANCE`, so that every ramp `write` could have accepted is recognised.
fn needs_restore(current: Option<Ramp>) -> bool {
    current.is_none_or(|r| color::identify(&r, 4 * TOLERANCE).is_some_and(|k| k < NEUTRAL))
}

pub fn still_tinted() -> bool {
    TINTED.load(Ordering::Relaxed)
}

pub fn restore_if_tinted() {
    if still_tinted() {
        restore_all();
    }
}

/// Restores the screen on a panic or an unhandled exception, before the process dies.
pub fn restore_on_crash() {
    unsafe extern "system" fn on_exception(_: *const EXCEPTION_POINTERS) -> i32 {
        restore_if_tinted();
        EXCEPTION_CONTINUE_SEARCH
    }
    std::panic::set_hook(Box::new(|_| restore_if_tinted()));
    unsafe {
        SetUnhandledExceptionFilter(Some(on_exception));
    }
}

fn hdr_displays() -> Vec<DeviceName> {
    let (mut paths, mut modes) = (Vec::new(), Vec::new());
    let (mut np, mut nm) = (0, 0);
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return Vec::new();
        }
        paths.resize(np as usize, DISPLAYCONFIG_PATH_INFO::default());
        modes.resize(nm as usize, DISPLAYCONFIG_MODE_INFO::default());
        let (p, m) = (paths.as_mut_ptr(), modes.as_mut_ptr());
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, p, &mut nm, m, None) != ERROR_SUCCESS {
            return Vec::new();
        }
    }
    paths.truncate(np as usize);
    paths.iter().filter(|p| hdr_on(p)).filter_map(source_name).collect()
}

fn hdr_on(path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    const ENABLED: u32 = 1 << 1;
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
    info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
    info.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
    info.header.adapterId = path.targetInfo.adapterId;
    info.header.id = path.targetInfo.id;
    unsafe { DisplayConfigGetDeviceInfo(&mut info.header) == 0 && info.Anonymous.value & ENABLED != 0 }
}

fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<DeviceName> {
    let mut info = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    info.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    info.header.adapterId = path.sourceInfo.adapterId;
    info.header.id = path.sourceInfo.id;
    (unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } == 0).then_some(info.viewGdiDeviceName)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Stands in for a driver that refuses any ramp whose blue tops out below `min_blue`.
    struct Driver {
        min_blue: u16,
        writes: RefCell<Vec<u16>>,
    }

    impl Driver {
        fn new(min_blue: u16) -> Self {
            Driver { min_blue, writes: RefCell::default() }
        }
        fn write(&self, r: &Ramp) -> bool {
            self.writes.borrow_mut().push(r[2][255]);
            r[2][255] >= self.min_blue
        }
        fn count(&self) -> usize {
            self.writes.borrow().len()
        }
    }

    #[test]
    fn never_writes_to_an_untinted_display() {
        let d = Driver::new(0);
        for applied in [None, Some(NEUTRAL)] {
            let mut p = Panel { applied, ..Panel::default() };
            assert!(p.show(NEUTRAL, true, |r| d.write(r)));
        }
        assert_eq!(d.count(), 0);
    }

    #[test]
    fn tints_reapplies_when_forced_and_goes_back_to_linear() {
        let d = Driver::new(0);
        let mut p = Panel::default();
        p.show(3400, false, |r| d.write(r));
        p.show(3400, false, |r| d.write(r));
        assert_eq!(d.count(), 1);
        p.show(3400, true, |r| d.write(r));
        assert_eq!(d.count(), 2);
        p.show(NEUTRAL, false, |r| d.write(r));
        assert_eq!((p.applied, *d.writes.borrow().last().unwrap()), (Some(NEUTRAL), 65535));
    }

    // Close to the real line measured on this PC: blue 32728 was accepted and 32269 refused.
    #[test]
    fn finds_the_warmest_accepted_temperature_once() {
        let d = Driver::new(32700);
        let mut p = Panel::default();
        assert!(p.show(2700, false, |r| d.write(r)));
        assert_eq!((p.floor, p.applied), (3250, Some(3250)));
        let n = d.count();
        p.show(2700, true, |r| d.write(r));
        assert_eq!(d.count(), n + 1);
        p.show(4000, false, |r| d.write(r));
        assert_eq!(p.applied, Some(4000));
    }

    #[test]
    fn a_passing_failure_is_not_mistaken_for_a_limit() {
        let mut p = Panel { applied: Some(3400), ..Panel::default() };
        assert!(!p.show(3400, true, |_| false));
        assert_eq!((p.floor, p.refuses_tint), (0, false));

        let calls = RefCell::new(0);
        let mut p = Panel { applied: Some(3500), ..Panel::default() };
        assert!(p.show(3450, false, |_| {
            *calls.borrow_mut() += 1;
            *calls.borrow() > 1
        }));
        assert_eq!((p.floor, p.applied), (0, Some(3450)));
    }

    #[test]
    fn a_display_that_refuses_everything_is_only_tried_once_per_tick() {
        let d = Driver::new(u16::MAX);
        let mut p = Panel::default();
        assert!(p.show(3400, false, |r| d.write(r)));
        let n = d.count();
        p.show(3400, false, |r| d.write(r));
        assert!(p.refuses_tint && d.count() == n && p.applied.is_none());
        p.show(3400, true, |r| d.write(r));
        assert!(p.refuses_tint && d.count() == n + 1 && p.applied.is_none());
        p.show(3400, true, |_| true);
        assert!(!p.refuses_tint && p.applied == Some(3400));
    }

    #[test]
    fn the_guard_only_restores_displays_that_may_hold_our_tint() {
        assert!(!needs_restore(Some(color::ramp(NEUTRAL))));
        assert!(needs_restore(None));
        for k in (2000..6400).step_by(100) {
            // The furthest a driver can round a ramp and still have had it accepted by `write`.
            let mut r = color::ramp(k);
            for (n, v) in r.iter_mut().flatten().enumerate() {
                *v = if n % 2 == 0 { v.saturating_add(512) } else { v.saturating_sub(512) };
            }
            assert!(needs_restore(Some(r)), "{k}");
        }
        let curve = color::ramp(NEUTRAL).map(|ch| ch.map(|v| ((v as f64 / 65535.0).powf(1.2) * 65535.0) as u16));
        assert!(!needs_restore(Some(curve)));
    }

    #[test]
    fn hdr_displays_are_untinted_and_then_left_alone() {
        let d = Driver::new(0);
        let mut p = Panel { hdr: true, applied: Some(3400), ..Panel::default() };
        p.show(3400, true, |r| d.write(r));
        p.show(3400, true, |r| d.write(r));
        assert_eq!(*d.writes.borrow(), [65535]);
    }

    #[test]
    fn a_failed_restore_is_retried() {
        let mut p = Panel { applied: Some(3400), ..Panel::default() };
        assert!(!p.show(NEUTRAL, false, |_| false));
        assert!(p.tinted());
        assert!(p.show(NEUTRAL, false, |_| true));
        assert!(!p.tinted());
    }
}
