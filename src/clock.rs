//! Local time: the offset from UTC, and text in the user's own 12 or 24 hour format.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
use windows::core::PCWSTR;

/// Seconds from 1601, where Windows file times start, to 1970.
const TO_1970: f64 = 11_644_473_600.0;

fn local(unix: f64) -> Option<SYSTEMTIME> {
    let ticks = ((unix + TO_1970) * 1e7) as u64;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

/// Seconds to add to a UTC time to get local time at that moment, with daylight saving included.
pub fn utc_offset(unix: f64) -> f64 {
    let unix = unix.floor();
    let mut ft = FILETIME::default();
    match local(unix) {
        Some(t) if unsafe { SystemTimeToFileTime(&t, &mut ft) }.is_ok() => {
            let ticks = (ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64;
            ticks as f64 / 1e7 - TO_1970 - unix
        }
        _ => 0.0,
    }
}

fn text(t: &SYSTEMTIME) -> String {
    let mut buf = [0u16; 32];
    let len = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(t), PCWSTR::null(), Some(&mut buf)) };
    String::from_utf16_lossy(&buf[..(len.max(1) - 1) as usize])
}

/// The local clock time of a Unix time.
pub fn at(unix: f64) -> String {
    local(unix).map_or("unknown time".into(), |t| text(&t))
}

/// A time of day given as minutes after midnight.
pub fn of_day(minutes: u32) -> String {
    text(&SYSTEMTIME { wHour: (minutes / 60) as u16, wMinute: (minutes % 60) as u16, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_797_465_600.0;

    #[test]
    fn offset_and_text_agree() {
        for hour in 0..24 {
            let t = NOW + hour as f64 * 3600.0;
            let offset = utc_offset(t);
            assert!(offset.abs() <= 14.0 * 3600.0 && (offset / 900.0).fract().abs() < 1e-6, "{offset}");
            let minutes = ((t + offset) / 60.0).rem_euclid(1440.0).round() as u32;
            assert_eq!(at(t), of_day(minutes % 1440));
        }
    }

    #[test]
    fn times_of_day_are_readable_and_differ() {
        assert!(of_day(7 * 60).contains('7') && of_day(7 * 60 + 30).contains("30"));
        assert_ne!(of_day(7 * 60), of_day(19 * 60));
    }
}
