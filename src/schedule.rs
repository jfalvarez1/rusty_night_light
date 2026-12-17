//! Decides the temperature from the time, the config and the user's overrides. No Windows calls.

use crate::color::{NEUTRAL, blend};
use crate::config::Config;
use crate::solar::{self, Sun};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Active,
    NoLocation,
    Off,
    Paused(f64),
    Fullscreen,
}

#[derive(Clone, Copy, Debug)]
pub struct Controls {
    pub enabled: bool,
    pub pause_until: Option<f64>,
    pub fullscreen: bool,
}

impl Controls {
    /// The hotkey and the menu's On item: resumes if paused, otherwise flips on/off.
    pub fn toggle(&mut self, now: f64) {
        self.enabled = !self.enabled || self.paused(now).is_some();
        self.pause_until = None;
    }

    pub fn paused(&self, now: f64) -> Option<f64> {
        self.pause_until.filter(|until| now < *until)
    }
}

fn window(cfg: &Config) -> f64 {
    cfg.transition_minutes as f64 * 60.0
}

/// What the sun alone asks for, ignoring overrides. None until a location is configured.
pub fn scheduled(now: f64, cfg: &Config) -> Option<u32> {
    let (lat, lon) = cfg.location?;
    let dark = 1.0 - solar::daylight(now, lat, lon, window(cfg));
    let eased = dark * dark * (3.0 - 2.0 * dark);
    Some(blend(cfg.day_kelvin, cfg.night_kelvin, eased))
}

/// Priority: no location, off, paused, fullscreen app, then the schedule.
pub fn resolve(now: f64, scheduled: Option<u32>, c: &Controls) -> (u32, Status) {
    match scheduled {
        None => (NEUTRAL, Status::NoLocation),
        Some(_) if !c.enabled => (NEUTRAL, Status::Off),
        Some(kelvin) => match c.paused(now) {
            Some(until) => (NEUTRAL, Status::Paused(until)),
            None if c.fullscreen => (NEUTRAL, Status::Fullscreen),
            None => (kelvin, Status::Active),
        },
    }
}

/// When a "pause until sunrise" should end: after the morning fade, so the tint does not flash back on.
pub fn sunrise_pause_end(now: f64, cfg: &Config) -> Option<f64> {
    let (lat, lon) = cfg.location?;
    let half = window(cfg) / 2.0;
    // Looks back half a window, because a sunrise that just passed may still be fading.
    let sunrise = solar::upcoming(now - half, lat, lon).into_iter().find(|e| e.kind == Sun::Sunrise)?;
    Some(sunrise.at + half)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: f64 = 1_797_465_600.0 + 17.0 * 3600.0; // New York, 2026-12-17 17:00 UTC
    const MIDNIGHT: f64 = NOON + 12.0 * 3600.0;

    fn cfg() -> Config {
        Config { location: Some((40.7128, -74.0060)), ..Config::default() }
    }

    fn on() -> Controls {
        Controls { enabled: true, pause_until: None, fullscreen: false }
    }

    #[test]
    fn follows_the_sun() {
        assert_eq!(scheduled(NOON, &cfg()), Some(6500));
        assert_eq!(scheduled(MIDNIGHT, &cfg()), Some(3400));
        let sunset = solar::upcoming(NOON, 40.7128, -74.0060)[0].at;
        assert_eq!(scheduled(sunset, &cfg()), Some(blend(6500, 3400, 0.5)));
    }

    #[test]
    fn evening_fade_only_ever_gets_warmer_in_small_steps() {
        let mut prev = 6500;
        for s in (0..12 * 3600).step_by(30) {
            let k = scheduled(NOON + s as f64, &cfg()).unwrap();
            assert!(k <= prev && prev - k < 150, "{prev} -> {k}");
            prev = k;
        }
        assert_eq!(prev, 3400);
    }

    #[test]
    fn no_location_is_neutral() {
        let c = Config::default();
        assert_eq!(scheduled(MIDNIGHT, &c), None);
        assert_eq!(resolve(MIDNIGHT, None, &on()), (NEUTRAL, Status::NoLocation));
    }

    #[test]
    fn overrides_go_neutral_in_priority_order() {
        let until = MIDNIGHT + 60.0;
        let all = Controls { enabled: false, pause_until: Some(until), fullscreen: true };
        let night = Some(3400);
        assert_eq!(resolve(MIDNIGHT, night, &on()), (3400, Status::Active));
        assert_eq!(resolve(MIDNIGHT, night, &all), (NEUTRAL, Status::Off));
        assert_eq!(resolve(MIDNIGHT, night, &Controls { enabled: true, ..all }), (NEUTRAL, Status::Paused(until)));
        assert_eq!(
            resolve(MIDNIGHT, night, &Controls { enabled: true, pause_until: None, ..all }),
            (NEUTRAL, Status::Fullscreen)
        );
    }

    #[test]
    fn overrides_restore_6500_even_if_the_day_setting_is_warmer() {
        let off = Controls { enabled: false, ..on() };
        assert_eq!(resolve(NOON, Some(5000), &off).0, 6500);
    }

    #[test]
    fn pause_expires_by_itself() {
        let c = Controls { pause_until: Some(MIDNIGHT), ..on() };
        assert_eq!(c.paused(MIDNIGHT - 1.0), Some(MIDNIGHT));
        assert_eq!(c.paused(MIDNIGHT), None);
        assert_eq!(resolve(MIDNIGHT, Some(3400), &c), (3400, Status::Active));
    }

    #[test]
    fn toggle_resumes_a_pause_before_it_turns_off() {
        let mut c = Controls { pause_until: Some(MIDNIGHT + 60.0), ..on() };
        c.toggle(MIDNIGHT);
        assert!(c.enabled && c.pause_until.is_none());
        c.toggle(MIDNIGHT);
        assert!(!c.enabled);
        c.toggle(MIDNIGHT);
        assert!(c.enabled);
    }

    #[test]
    fn pause_until_sunrise_ends_in_full_daylight() {
        let end = sunrise_pause_end(MIDNIGHT, &cfg()).unwrap();
        assert!(end > MIDNIGHT && end - MIDNIGHT < 86400.0);
        assert_eq!(scheduled(end + 1.0, &cfg()), Some(6500));
        assert!(scheduled(end - 60.0, &cfg()).unwrap() < 6500);
        assert_eq!(sunrise_pause_end(MIDNIGHT, &Config::default()), None);
    }

    #[test]
    fn pause_until_sunrise_during_the_morning_fade_means_this_morning() {
        let sunrise = sunrise_pause_end(MIDNIGHT, &cfg()).unwrap() - 22.5 * 60.0;
        for minutes in [-20.0, -1.0, 1.0, 20.0] {
            let now = sunrise + minutes * 60.0;
            let left = sunrise_pause_end(now, &cfg()).unwrap() - now;
            assert!(left > 0.0 && left < 3600.0, "{minutes} min: {left}s");
        }
        let after = sunrise + 23.0 * 60.0;
        assert!(sunrise_pause_end(after, &cfg()).unwrap() - after > 80_000.0);
    }
}
