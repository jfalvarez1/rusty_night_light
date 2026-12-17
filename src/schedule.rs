//! Decides the temperature from the time, the config and the user's overrides. No Windows calls.

use crate::color::{NEUTRAL, blend};
use crate::config::Config;
use crate::solar::{self, Offset, Sun};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Active,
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

/// The usual time between looks at the clock, in seconds.
pub const RELAXED: f64 = 30.0;

/// Length of the fade in seconds. An instant one still takes a second, so it has a middle to land on.
fn window(cfg: &Config) -> f64 {
    (cfg.transition_minutes as f64 * 60.0).max(1.0)
}

/// What the time of day alone asks for, ignoring overrides.
pub fn scheduled(now: f64, cfg: &Config, offset: Offset) -> u32 {
    let dark = 1.0 - solar::daylight(now, cfg.source(), offset, window(cfg));
    let eased = dark * dark * (3.0 - 2.0 * dark);
    blend(cfg.day_kelvin, cfg.night_kelvin, eased)
}

/// Priority: off, paused, fullscreen app, then the schedule.
pub fn resolve(now: f64, scheduled: u32, c: &Controls) -> (u32, Status) {
    match c.paused(now) {
        _ if !c.enabled => (NEUTRAL, Status::Off),
        Some(until) => (NEUTRAL, Status::Paused(until)),
        None if c.fullscreen => (NEUTRAL, Status::Fullscreen),
        None => (scheduled, Status::Active),
    }
}

/// When a "pause until sunrise" should end: after the morning fade, so the tint does not flash back on.
/// None if there is no sunrise soon, as in a polar night.
pub fn sunrise_pause_end(now: f64, cfg: &Config, offset: Offset) -> Option<f64> {
    let half = window(cfg) / 2.0;
    // Looks back half a window, because a sunrise that just passed may still be fading.
    let sunrise = solar::upcoming(now - half, cfg.source(), offset).into_iter().find(|e| e.kind == Sun::Sunrise)?;
    Some(sunrise.at + half)
}

/// Seconds until the app should look at the clock again: in time for the start of a fade, and often
/// enough during a short one that it has no visible steps.
pub fn pace(now: f64, cfg: &Config, offset: Offset) -> f64 {
    let window = window(cfg);
    let light = solar::daylight(now, cfg.source(), offset, window);
    let wait = if light > 0.0 && light < 1.0 {
        window / 100.0
    } else {
        let next = solar::upcoming(now, cfg.source(), offset).first().map(|e| e.at - window / 2.0 - now);
        next.filter(|wait| *wait >= 0.0).unwrap_or(RELAXED)
    };
    wait.clamp(1.0, RELAXED)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: f64 = 1_797_465_600.0 + 17.0 * 3600.0; // New York, 2026-12-17 17:00 UTC
    const MIDNIGHT: f64 = NOON + 12.0 * 3600.0;

    fn cfg() -> Config {
        Config { location: Some((40.7128, -74.0060)), ..Config::default() }
    }

    fn scheduled(now: f64, cfg: &Config) -> u32 {
        super::scheduled(now, cfg, |_| -5.0 * 3600.0)
    }

    fn sunrise_pause_end(now: f64, cfg: &Config) -> Option<f64> {
        super::sunrise_pause_end(now, cfg, |_| -5.0 * 3600.0)
    }

    fn on() -> Controls {
        Controls { enabled: true, pause_until: None, fullscreen: false }
    }

    #[test]
    fn follows_the_sun() {
        assert_eq!(scheduled(NOON, &cfg()), 6500);
        assert_eq!(scheduled(MIDNIGHT, &cfg()), 3400);
        let sunset = solar::upcoming(NOON, cfg().source(), |_| 0.0)[0].at;
        assert_eq!(scheduled(sunset, &cfg()), blend(6500, 3400, 0.5));
    }

    #[test]
    fn evening_fade_only_ever_gets_warmer_in_small_steps() {
        let mut prev = 6500;
        for s in (0..12 * 3600).step_by(30) {
            let k = scheduled(NOON + s as f64, &cfg());
            assert!(k <= prev && prev - k < 150, "{prev} -> {k}");
            prev = k;
        }
        assert_eq!(prev, 3400);
    }

    #[test]
    fn without_a_location_night_is_seven_to_seven() {
        let c = Config::default();
        // NOON is 12:00 local time in these tests.
        let at = |hour: f64| scheduled(NOON + (hour - 12.0) * 3600.0, &c);
        assert_eq!((at(12.0), at(18.5), at(19.5), at(30.5), at(31.5)), (6500, 6500, 3400, 3400, 6500));
        assert_eq!((at(19.0), at(31.0)), (blend(6500, 3400, 0.5), blend(6500, 3400, 0.5)));
    }

    #[test]
    fn own_times_replace_the_location_when_chosen() {
        // New York's sun sets at 16:30 that day.
        let at_six = NOON + 6.0 * 3600.0;
        assert_eq!(scheduled(at_six, &cfg()), 3400);
        let own = Config { use_location: false, sunrise: 6 * 60, sunset: 21 * 60 + 15, ..cfg() };
        assert_eq!(scheduled(at_six, &own), 6500);
        assert_eq!(scheduled(NOON + 10.0 * 3600.0, &own), 3400);
        let end = sunrise_pause_end(MIDNIGHT, &own).unwrap();
        assert_eq!(end, MIDNIGHT + 6.0 * 3600.0 + 22.5 * 60.0);
    }

    #[test]
    fn a_fade_of_zero_minutes_switches_at_the_event() {
        let c = Config { transition_minutes: 0, ..Config::default() };
        let at = |hour: f64, seconds: f64| scheduled(NOON + (hour - 12.0) * 3600.0 + seconds, &c);
        assert_eq!((at(19.0, -1.0), at(19.0, 1.0)), (6500, 3400));
        assert_eq!((at(31.0, -1.0), at(31.0, 1.0)), (3400, 6500));
    }

    #[test]
    fn every_fade_is_smooth_and_starts_on_time() {
        let sunset = NOON + 7.0 * 3600.0;
        for minutes in [0, 1, 5, 15, 45, 180] {
            let c = Config { transition_minutes: minutes, night_kelvin: 2000, ..Config::default() };
            let (mut t, mut prev, mut first) = (NOON, 6500, None);
            while t < MIDNIGHT {
                let wait = pace(t, &c, |_| -5.0 * 3600.0);
                assert!((1.0..=30.0).contains(&wait), "{minutes} min: waits {wait}s");
                t += wait;
                let k = scheduled(t, &c);
                if k < 6500 {
                    first.get_or_insert(t);
                }
                let step = 1e6 / k as f64 - 1e6 / prev as f64;
                // The app spreads a larger step over a second, so those are smooth if they are a second apart.
                assert!(step < 8.0 || wait == 1.0, "{minutes} min: jumps {step} mireds at {}s", t - sunset);
                prev = k;
            }
            assert_eq!(prev, 2000);
            let late = first.unwrap() - (sunset - minutes as f64 * 30.0);
            assert!(minutes > 5 || late <= 10.0, "{minutes} min: {late}s late");
        }
    }

    #[test]
    fn rests_between_fades() {
        for hour in [0.0, 3.0, 10.0, 15.0] {
            assert_eq!(pace(NOON + hour * 3600.0, &Config::default(), |_| -5.0 * 3600.0), 30.0);
        }
    }

    #[test]
    fn overrides_go_neutral_in_priority_order() {
        let until = MIDNIGHT + 60.0;
        let all = Controls { enabled: false, pause_until: Some(until), fullscreen: true };
        let night = 3400;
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
        assert_eq!(resolve(NOON, 5000, &off).0, 6500);
    }

    #[test]
    fn pause_expires_by_itself() {
        let c = Controls { pause_until: Some(MIDNIGHT), ..on() };
        assert_eq!(c.paused(MIDNIGHT - 1.0), Some(MIDNIGHT));
        assert_eq!(c.paused(MIDNIGHT), None);
        assert_eq!(resolve(MIDNIGHT, 3400, &c), (3400, Status::Active));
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
        assert_eq!(scheduled(end + 1.0, &cfg()), 6500);
        assert!(scheduled(end - 60.0, &cfg()) < 6500);
        let polar_night = Config { location: Some((69.6492, 18.9553)), ..Config::default() };
        assert_eq!(sunrise_pause_end(MIDNIGHT, &polar_night), None);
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
