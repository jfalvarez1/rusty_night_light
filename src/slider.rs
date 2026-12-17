//! The night warmth slider: a small dark window that sends each new temperature to the app as it moves.

use std::cell::Cell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::color;
use crate::tray::wide;

/// Sent to the owner with the temperature to show now.
pub const WM_PREVIEW: u32 = WM_APP + 4;
/// Sent to the owner once, with the temperature to save, or 0 to change nothing.
pub const WM_PREVIEW_END: u32 = WM_APP + 5;

const CLASS: PCWSTR = w!("NightLightSlider");

const STEP: u32 = 50;
const BIG_STEP: u32 = 250;
/// The warm end of the slider. config.toml accepts warmer values.
const WARM_END: u32 = 2000;

// Sizes at 100% scaling.
const WIDTH: i32 = 320;
const HEIGHT: i32 = 112;
const MARGIN: i32 = 20;
const TRACK_Y: i32 = 58;

const BACKGROUND: u32 = 0x2B2B2B;
const BLOCKED: u32 = 0x454545;
const THUMB: u32 = 0xF3F3F3;
const TEXT: u32 = 0xFFFFFF;
const NOTE: u32 = 0xB4B4B4;

thread_local! {
    static OPEN: Cell<Option<(HWND, State)>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct State {
    kelvin: u32,
    warm_end: u32,
    cool_end: u32,
    /// The warmest temperature Windows accepts, or 0 if it has not refused any.
    limit: u32,
    changed: bool,
    dragging: bool,
    dpi: i32,
}

impl State {
    fn new(night: u32, day: u32, limit: Option<u32>, dpi: i32) -> Self {
        let mut s = State {
            kelvin: night,
            warm_end: WARM_END.min(night),
            cool_end: day,
            limit: 0,
            changed: false,
            dragging: false,
            dpi,
        };
        s.limit_to(limit);
        s
    }

    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    /// The left (cool) and right (warm) ends of the track in pixels.
    fn track(&self) -> (f64, f64) {
        (self.px(MARGIN + 4) as f64, self.px(WIDTH - MARGIN - 4) as f64)
    }

    fn kelvin_at(&self, x: f64) -> f64 {
        let (left, right) = self.track();
        let warmth = ((x - left) / (right - left)).clamp(0.0, 1.0);
        self.cool_end as f64 - warmth * (self.cool_end - self.warm_end) as f64
    }

    fn x_of(&self, kelvin: u32) -> f64 {
        let (left, right) = self.track();
        let range = (self.cool_end - self.warm_end).max(1) as f64;
        left + (right - left) * (self.cool_end - kelvin) as f64 / range
    }

    /// Moves to the nearest step that Windows and the settings allow.
    fn set(&mut self, kelvin: f64) {
        let step = (kelvin / STEP as f64).round() as u32 * STEP;
        let kelvin = step.max(self.warm_end).max(self.limit).min(self.cool_end);
        self.changed |= kelvin != self.kelvin;
        self.kelvin = kelvin;
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let k = self.kelvin as f64;
        match key {
            VK_RIGHT | VK_UP => self.set(k - STEP as f64),
            VK_LEFT | VK_DOWN => self.set(k + STEP as f64),
            VK_PRIOR => self.set(k - BIG_STEP as f64),
            VK_NEXT => self.set(k + BIG_STEP as f64),
            VK_HOME => self.set(self.cool_end as f64),
            VK_END => self.set(self.warm_end as f64),
            _ => {}
        }
    }

    fn limit_to(&mut self, limit: Option<u32>) {
        self.limit = limit.unwrap_or(0).min(self.cool_end);
        self.kelvin = self.kelvin.max(self.limit);
    }
}

/// `over` on top of `under`, both 0xRRGGBB, with `amount` from 0 to 1.
fn mix(under: u32, over: u32, amount: f64) -> u32 {
    [16, 8, 0].iter().fold(0, |out, shift| {
        let (u, o) = ((under >> shift & 0xFF) as f64, (over >> shift & 0xFF) as f64);
        out | ((u + (o - u) * amount).round() as u32) << shift
    })
}

fn tint(kelvin: f64) -> u32 {
    color::strengths(kelvin).iter().fold(0, |out, v| out << 8 | (v * 255.0).round() as u32)
}

/// Draws everything except the text, as 0xRRGGBB pixels in rows from the top.
fn draw(s: &State, width: usize, out: &mut [u32]) {
    let unit = s.dpi as f64 / 96.0;
    let (left, right) = s.track();
    let (cy, thumb) = (s.px(TRACK_Y) as f64, s.x_of(s.kelvin));
    let centre = tint(s.kelvin as f64);
    // How much of a pixel is covered, from its distance outside the edge of a shape.
    let cover = |outside: f64| (0.5 - outside).clamp(0.0, 1.0);
    let scale: Vec<u32> = (0..width)
        .map(|x| {
            let k = s.kelvin_at(x as f64 + 0.5);
            if k < s.limit as f64 { BLOCKED } else { tint(k) }
        })
        .collect();
    for (y, row) in out.chunks_mut(width).enumerate() {
        row.fill(BACKGROUND);
        let dy = y as f64 + 0.5 - cy;
        if dy.abs() > 12.0 * unit {
            continue;
        }
        for (x, pixel) in row.iter_mut().enumerate() {
            let px = x as f64 + 0.5;
            let from_track = (px - px.clamp(left, right)).hypot(dy);
            let from_thumb = (px - thumb).hypot(dy);
            let mut c = mix(BACKGROUND, scale[x], cover(from_track - 3.0 * unit));
            c = mix(c, THUMB, cover(from_thumb - 9.5 * unit));
            *pixel = mix(c, centre, cover(from_thumb - 5.5 * unit));
        }
    }
}

/// Opens the slider near the point `at`, in screen pixels, and starts the preview.
pub fn open(owner: HWND, at: (i32, i32), night: u32, day: u32, limit: Option<u32>) -> windows::core::Result<()> {
    unsafe {
        if let Some((hwnd, _)) = OPEN.get() {
            let _ = SetForegroundWindow(hwnd);
            return Ok(());
        }
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // Registering again when the slider is reopened fails harmlessly.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(slider_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        // Created at the point first, because its position decides which scaling applies.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST, CLASS, w!("Night warmth"), WS_POPUP, at.0, at.1, 1, 1,
            Some(owner), None, Some(instance), None,
        )?;
        let state = State::new(night, day, limit, GetDpiForWindow(hwnd).max(96) as i32);
        OPEN.set(Some((hwnd, state)));

        let (round, edge) = (DWMWCP_ROUND, COLORREF(BLOCKED));
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const edge).cast(), 4);

        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        let (w, h, gap, area) = (state.px(WIDTH), state.px(HEIGHT), state.px(12), info.rcWork);
        let x = (at.0 - w / 2).min(area.right - w - gap).max(area.left + gap);
        let y = (at.1 - h - gap).min(area.bottom - h - gap).max(area.top + gap);
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hwnd);
        preview(hwnd);
        Ok(())
    }
}

/// Tells an open slider how warm Windows lets it go.
pub fn show_limit(limit: Option<u32>) {
    if let Some((hwnd, mut s)) = OPEN.get()
        && s.limit != limit.unwrap_or(0)
    {
        s.limit_to(limit);
        OPEN.set(Some((hwnd, s)));
        unsafe { _ = InvalidateRect(Some(hwnd), None, false) };
    }
}

fn tell_owner(hwnd: HWND, msg: u32, kelvin: u32) {
    unsafe {
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            SendMessageW(owner, msg, Some(WPARAM(kelvin as usize)), None);
        }
    }
}

fn preview(hwnd: HWND) {
    if let Some((_, s)) = OPEN.get() {
        tell_owner(hwnd, WM_PREVIEW, s.kelvin);
        unsafe { _ = InvalidateRect(Some(hwnd), None, false) };
    }
}

fn change(hwnd: HWND, f: impl FnOnce(&mut State)) {
    if let Some((_, mut s)) = OPEN.get() {
        let before = s.kelvin;
        f(&mut s);
        OPEN.set(Some((hwnd, s)));
        if s.kelvin != before {
            preview(hwnd);
        }
    }
}

/// Ends the preview, once, however the window goes away.
fn end(hwnd: HWND, save: bool) {
    if let Some((_, s)) = OPEN.take() {
        tell_owner(hwnd, WM_PREVIEW_END, if save && s.changed { s.kelvin } else { 0 });
    }
}

fn close(hwnd: HWND, save: bool) {
    end(hwnd, save);
    unsafe { _ = DestroyWindow(hwnd) };
}

unsafe extern "system" fn slider_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let word = |v: usize| v as u16 as i16 as i32;
    let x = word(lp.0 as usize) as f64;
    match msg {
        WM_PAINT => unsafe { paint(hwnd) },
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN => {
            let y = word(lp.0 as usize >> 16);
            change(hwnd, |s| {
                if (y - s.px(TRACK_Y)).abs() <= s.px(16) {
                    unsafe { SetCapture(hwnd) };
                    s.dragging = true;
                    s.set(s.kelvin_at(x));
                }
            });
        }
        WM_MOUSEMOVE => change(hwnd, |s| {
            s.dragging &= wp.0 as u32 & MK_LBUTTON.0 != 0;
            if s.dragging {
                s.set(s.kelvin_at(x));
            }
        }),
        WM_LBUTTONUP => unsafe { _ = ReleaseCapture() },
        WM_CAPTURECHANGED => change(hwnd, |s| s.dragging = false),
        WM_MOUSEWHEEL => change(hwnd, |s| {
            s.set(s.kelvin as f64 - (word(wp.0 >> 16) / 120 * STEP as i32) as f64);
        }),
        WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
            VK_ESCAPE => close(hwnd, false),
            VK_RETURN => close(hwnd, true),
            key => change(hwnd, |s| s.key(key)),
        },
        // Closing also deactivates the window, but by then the preview has ended.
        WM_ACTIVATE if wp.0 as u16 as u32 == WA_INACTIVE && OPEN.get().is_some() => close(hwnd, true),
        WM_DESTROY => end(hwnd, false),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let screen = BeginPaint(hwnd, &mut ps);
        if let Some((_, s)) = OPEN.get() {
            let (w, h) = (s.px(WIDTH), s.px(HEIGHT));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = CreateCompatibleDC(Some(screen));
            let mut bits = std::ptr::null_mut();
            if let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, bitmap.into());
                draw(&s, w as usize, std::slice::from_raw_parts_mut(bits.cast(), (w * h) as usize));
                write_text(dc, &s);
                let _ = BitBlt(screen, 0, 0, w, h, Some(dc), 0, 0, SRCCOPY);
                SelectObject(dc, old);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(dc);
            // Never drawn, but screen readers can read it.
            let _ = SetWindowTextW(hwnd, PCWSTR(wide(&format!("Night warmth {}K", s.kelvin)).as_ptr()));
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe fn write_text(dc: HDC, s: &State) {
    let value = format!("{}K", s.kelvin);
    let note = if s.kelvin == s.limit {
        format!("Windows allows no warmer than {value}")
    } else {
        "Click away to save, Esc to cancel".into()
    };
    let lines = [
        ("Night warmth", 14, 15, FW_SEMIBOLD, TEXT, DT_LEFT),
        (&value, 14, 15, FW_SEMIBOLD, TEXT, DT_RIGHT),
        (&note, 80, 12, FW_NORMAL, NOTE, DT_LEFT),
    ];
    unsafe {
        SetBkMode(dc, TRANSPARENT);
        for (text, top, size, weight, colour, side) in lines {
            let font = CreateFontW(
                -s.px(size), 0, 0, 0, weight.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
            );
            let old = SelectObject(dc, font.into());
            SetTextColor(dc, COLORREF(colour));
            let mut area = RECT { left: s.px(MARGIN), top: s.px(top), right: s.px(WIDTH - MARGIN), bottom: s.px(top + 22) };
            let mut text: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(dc, &mut text, &mut area, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | side);
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State::new(3400, 6500, None, 96)
    }

    #[test]
    fn warmer_is_to_the_right_and_positions_round_trip() {
        let s = state();
        let (left, right) = s.track();
        assert_eq!((s.x_of(6500), s.x_of(2000)), (left, right));
        for k in (2000..=6500).step_by(50) {
            assert!((s.kelvin_at(s.x_of(k)) - k as f64).abs() < 0.01, "{k}");
        }
    }

    #[test]
    fn dragging_snaps_to_steps_and_stops_at_the_ends() {
        let mut s = state();
        assert!(!s.changed);
        s.set(3012.0);
        assert!(s.kelvin == 3000 && s.changed);
        s.set(s.kelvin_at(-500.0));
        assert_eq!(s.kelvin, 6500);
        s.set(s.kelvin_at(9999.0));
        assert_eq!(s.kelvin, 2000);
    }

    #[test]
    fn never_goes_past_the_day_setting_or_hides_a_warmer_saved_value() {
        let mut s = State::new(1500, 5020, None, 96);
        assert_eq!((s.kelvin, s.warm_end), (1500, 1500));
        s.set(9000.0);
        assert_eq!(s.kelvin, 5020);
        let mut flat = State::new(1000, 1000, None, 96);
        flat.set(flat.kelvin_at(100.0));
        assert_eq!(flat.kelvin, 1000);
    }

    #[test]
    fn stops_where_windows_refuses_without_counting_as_a_change() {
        let mut s = State::new(2700, 6500, None, 96);
        s.limit_to(Some(3250));
        assert!(s.kelvin == 3250 && !s.changed);
        s.key(VK_END);
        assert!(s.kelvin == 3250 && !s.changed);
        s.set(2000.0);
        assert!(s.kelvin == 3250 && !s.changed);
        s.key(VK_LEFT);
        assert!(s.kelvin == 3300 && s.changed);
        s.limit_to(None);
        s.set(2000.0);
        assert_eq!(s.kelvin, 2000);
    }

    #[test]
    fn keys_move_the_slider() {
        let mut s = state();
        for (key, want) in [
            (VK_RIGHT, 3350), (VK_UP, 3300), (VK_LEFT, 3350), (VK_DOWN, 3400),
            (VK_PRIOR, 3150), (VK_NEXT, 3400), (VK_HOME, 6500), (VK_END, 2000), (VK_A, 2000),
        ] {
            s.key(key);
            assert_eq!(s.kelvin, want, "{key:?}");
        }
    }

    #[test]
    fn draws_the_thumb_a_colour_scale_and_the_blocked_part() {
        for dpi in [96, 144] {
            let mut s = State::new(3400, 6500, Some(3250), dpi);
            let (w, h) = (s.px(WIDTH) as usize, s.px(HEIGHT) as usize);
            let mut out = vec![0; w * h];
            draw(&s, w, &mut out);
            let row = s.px(TRACK_Y) as usize * w;
            let at = |x: f64| out[row + x as usize];
            assert_eq!(out[0], BACKGROUND);
            assert_eq!(out[w * h - 1], BACKGROUND);
            assert_eq!(at(s.x_of(2500)), BLOCKED);
            let cool = at(s.x_of(6300));
            let warm = at(s.x_of(4000));
            assert!(cool & 0xFF > 0xE0 && warm & 0xFF < 0xC0 && warm >> 16 == 0xFF, "{cool:06x} {warm:06x}");
            let thumb = row - s.px(8) as usize * w + s.x_of(3400) as usize;
            assert_eq!(out[thumb], THUMB);
            s.set(5000.0);
            draw(&s, w, &mut out);
            assert_eq!(out[thumb], BACKGROUND);
        }
    }
}
