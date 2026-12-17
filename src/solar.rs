//! NOAA solar position equations. All times are Unix seconds in UTC.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sun {
    Sunrise,
    Sunset,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub at: f64,
    pub kind: Sun,
}

const DAY: f64 = 86400.0;
/// Sun's centre at rise and set: 34' of refraction plus a 16' radius, as NOAA uses.
const HORIZON: f64 = -0.833;

/// Declination in radians and equation of time in seconds.
fn sun(t: f64) -> (f64, f64) {
    let c = (t / DAY + 2440587.5 - 2451545.0) / 36525.0;
    let mean_lon = (280.46646 + c * (36000.76983 + c * 0.0003032)).rem_euclid(360.0).to_radians();
    let anomaly = (357.52911 + c * (35999.05029 - 0.0001537 * c)).to_radians();
    let ecc = 0.016708634 - c * (0.000042037 + 0.0000001267 * c);
    let centre = anomaly.sin() * (1.914602 - c * (0.004817 + 0.000014 * c))
        + (2.0 * anomaly).sin() * (0.019993 - 0.000101 * c)
        + (3.0 * anomaly).sin() * 0.000289;
    let node = (125.04 - 1934.136 * c).to_radians();
    let app_lon = (mean_lon.to_degrees() + centre - 0.00569 - 0.00478 * node.sin()).to_radians();
    let tilt = 23.0 + (26.0 + (21.448 - c * (46.815 + c * (0.00059 - c * 0.001813))) / 60.0) / 60.0;
    let tilt = (tilt + 0.00256 * node.cos()).to_radians();

    let declination = (tilt.sin() * app_lon.sin()).asin();
    let y = (tilt / 2.0).tan().powi(2);
    let eq_time = y * (2.0 * mean_lon).sin() - 2.0 * ecc * anomaly.sin()
        + 4.0 * ecc * y * anomaly.sin() * (2.0 * mean_lon).cos()
        - 0.5 * y * y * (4.0 * mean_lon).sin()
        - 1.25 * ecc * ecc * (2.0 * anomaly).sin();
    (declination, eq_time.to_degrees() * 240.0)
}

enum Daytime {
    Between(f64, f64),
    AllDay(f64),
    None,
}

fn daytime(index: i64, lat: f64, lon: f64) -> Daytime {
    let mean_noon = index as f64 * DAY + DAY / 2.0 - lon * 240.0;
    let noon = mean_noon - sun(mean_noon).1;
    let lat = lat.to_radians();
    let half = |t: f64| {
        let (dec, eq) = sun(t);
        let cos = (HORIZON.to_radians().sin() - lat.sin() * dec.sin()) / (lat.cos() * dec.cos());
        (cos, mean_noon - eq)
    };
    let (cos, _) = half(noon);
    if cos <= -1.0 {
        return Daytime::AllDay(noon);
    }
    if cos >= 1.0 {
        return Daytime::None;
    }
    let solve = |sign: f64| {
        let mut t = noon + sign * cos.acos().to_degrees() * 240.0;
        for _ in 0..3 {
            let (c, n) = half(t);
            t = n + sign * c.clamp(-1.0, 1.0).acos().to_degrees() * 240.0;
        }
        t
    };
    Daytime::Between(solve(-1.0), solve(1.0))
}

fn days_around(t: f64, lon: f64) -> std::ops::RangeInclusive<i64> {
    let today = ((t + lon * 240.0) / DAY).floor() as i64;
    today - 1..=today + 2
}

/// 1.0 in full daylight, 0.0 at night, linear across a window centred on each sunrise and sunset.
pub fn daylight(t: f64, lat: f64, lon: f64, window: f64) -> f64 {
    days_around(t, lon)
        .map(|d| {
            let (rise, set) = match daytime(d, lat, lon) {
                Daytime::Between(rise, set) => (rise, set),
                Daytime::AllDay(noon) => (noon - DAY / 2.0 - window, noon + DAY / 2.0 + window),
                Daytime::None => return 0.0,
            };
            (((t - rise) / window).min((set - t) / window) + 0.5).clamp(0.0, 1.0)
        })
        .fold(0.0, f64::max)
}

/// Sunrises and sunsets after `t`, soonest first. Empty during polar day or night.
pub fn upcoming(t: f64, lat: f64, lon: f64) -> Vec<Event> {
    days_around(t, lon)
        .filter_map(|d| match daytime(d, lat, lon) {
            Daytime::Between(rise, set) => Some((rise, set)),
            _ => None,
        })
        .flat_map(|(rise, set)| {
            [Event { at: rise, kind: Sun::Sunrise }, Event { at: set, kind: Sun::Sunset }]
        })
        .filter(|e| e.at > t)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: f64 = 45.0 * 60.0;

    fn unix(y: i64, m: i64, d: i64, hh: i64, mm: i64) -> f64 {
        let y2 = if m <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2 - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        ((era * 146097 + doe - 719468) * 86400 + hh * 3600 + mm * 60) as f64
    }

    #[test]
    fn unix_helper_is_right() {
        assert_eq!(unix(1970, 1, 1, 0, 0), 0.0);
        assert_eq!(unix(2026, 12, 17, 0, 0), 1_797_465_600.0);
    }

    // Reference times: US Naval Observatory, aa.usno.navy.mil/api/rstt/oneday, tz=0, read 2026-12-17.
    // They are rounded to the minute, so 90 s allows for rounding plus the NOAA approximation.
    #[test]
    fn matches_us_naval_observatory() {
        let cases = [
            ("Greenwich Jun", 51.4779, 0.0, (2026, 6, 21), (3, 43), (20, 21)),
            ("Greenwich Dec", 51.4779, 0.0, (2026, 12, 21), (8, 3), (15, 53)),
            ("New York Mar", 40.7128, -74.0060, (2026, 3, 20), (10, 59), (23, 8)),
            ("New York Dec", 40.7128, -74.0060, (2026, 12, 17), (12, 14), (21, 30)),
            ("Sydney Jan", -33.8688, 151.2093, (2026, 1, 15), (19, 0), (9, 9)),
            ("Equator Sep", 0.0, -78.5, (2026, 9, 22), (11, 3), (23, 10)),
            ("Reykjavik Jun", 64.1466, -21.9426, (2026, 6, 10), (3, 4), (23, 52)),
        ];
        for (name, lat, lon, (y, m, d), rise, set) in cases {
            let start = unix(y, m, d, 0, 5);
            let events = upcoming(start, lat, lon);
            for (kind, (hh, mm)) in [(Sun::Sunrise, rise), (Sun::Sunset, set)] {
                let want = unix(y, m, d, hh, mm);
                let got = events.iter().find(|e| e.kind == kind).unwrap_or_else(|| panic!("{name}: no {kind:?}"));
                let off = got.at - want;
                assert!(off.abs() <= 90.0, "{name} {kind:?}: off by {off:.0}s");
            }
        }
    }

    #[test]
    fn upcoming_is_sorted_and_in_the_future() {
        for hour in 0..48 {
            let t = unix(2026, 1, 15, hour, 0);
            let ev = upcoming(t, -33.8688, 151.2093);
            assert!(ev.len() >= 2);
            assert!(ev.iter().all(|e| e.at > t));
            assert!(ev.windows(2).all(|w| w[0].at < w[1].at && w[0].kind != w[1].kind));
            assert!(ev[0].at - t < 86400.0);
        }
    }

    #[test]
    fn polar_day_and_night_are_constant_with_no_events() {
        for hour in 0..48 {
            let (june, dec) = (unix(2026, 6, 21, hour, 0), unix(2026, 12, 21, hour, 0));
            assert_eq!(daylight(june, 69.6492, 18.9553, WINDOW), 1.0);
            assert_eq!(daylight(dec, 69.6492, 18.9553, WINDOW), 0.0);
            assert!(upcoming(june, 69.6492, 18.9553).is_empty());
            assert!(upcoming(dec, 69.6492, 18.9553).is_empty());
        }
    }

    #[test]
    fn window_is_centred_on_each_event() {
        for e in upcoming(unix(2026, 12, 17, 0, 0), 40.7128, -74.0060) {
            let at = |dt: f64| daylight(e.at + dt, 40.7128, -74.0060, WINDOW);
            let (before, after) = if e.kind == Sun::Sunrise { (0.0, 1.0) } else { (1.0, 0.0) };
            assert!((at(0.0) - 0.5).abs() < 0.001);
            assert!((at(-WINDOW / 2.0 - 1.0) - before).abs() < 0.001);
            assert!((at(WINDOW / 2.0 + 1.0) - after).abs() < 0.001);
        }
    }

    #[test]
    fn daylight_never_jumps_all_year_at_any_latitude() {
        let start = unix(2026, 1, 1, 0, 0);
        for lat in [-90.0, -66.5, -33.0, 0.0, 51.0, 65.7, 66.6, 69.6, 90.0] {
            let mut prev = daylight(start, lat, 18.9, WINDOW);
            for step in 1..(365 * 24 * 12) {
                let d = daylight(start + step as f64 * 300.0, lat, 18.9, WINDOW);
                assert!((0.0..=1.0).contains(&d), "lat {lat}: {d}");
                assert!((d - prev).abs() < 0.25, "lat {lat} step {step}: {prev} -> {d}");
                prev = d;
            }
        }
    }
}
