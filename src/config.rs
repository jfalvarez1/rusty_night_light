//! config.toml: location, parsing, validation, and single-line edits that keep the user's comments.

use std::path::{Path, PathBuf};
use toml::Value;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_F1,
};

use crate::color::{NEUTRAL, WARMEST};
use crate::solar::Source;

pub const TEMPLATE: &str = r#"# Night Light settings. Changes are picked up shortly after you save.

# Optional: your location in decimal degrees, to follow the real sunrise and sunset.
# North and east are positive, south and west are negative.
# Remove the leading # and use your own values.
# lat = 51.4779
# lon = 0.0

# Sunrise and sunset when there is no location, as 24-hour local times.
sunrise = "07:00"
sunset = "19:00"

# Use false to follow the two times above even when a location is set.
use_location = true

# Colour temperatures in Kelvin. Lower is warmer; 6500 is no tint.
day_kelvin = 6500
night_kelvin = 3400

# Length of the fade in minutes, centred on sunset and sunrise. 0 switches at once.
transition_minutes = 45

# Remove the tint while a fullscreen app or game is in front.
pause_fullscreen = true

# Fullscreen apps that should keep the tint, for example ["vlc.exe", "mpv.exe"].
fullscreen_ignore = []

# Global on/off shortcut. Use "" for none.
hotkey = "Ctrl+Alt+Shift+N"
"#;

#[derive(Clone, Debug, PartialEq)]
pub struct Hotkey {
    pub modifiers: HOT_KEY_MODIFIERS,
    pub key: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub location: Option<(f64, f64)>,
    pub use_location: bool,
    /// Minutes after midnight, local time.
    pub sunrise: u32,
    pub sunset: u32,
    pub day_kelvin: u32,
    pub night_kelvin: u32,
    pub transition_minutes: u32,
    pub pause_fullscreen: bool,
    pub fullscreen_ignore: Vec<String>,
    pub hotkey: Option<Hotkey>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            location: None,
            use_location: true,
            sunrise: 7 * 60,
            sunset: 19 * 60,
            day_kelvin: NEUTRAL,
            night_kelvin: 3400,
            transition_minutes: 45,
            pause_fullscreen: true,
            fullscreen_ignore: Vec::new(),
            hotkey: parse_hotkey("Ctrl+Alt+Shift+N").ok().flatten(),
        }
    }
}

impl Config {
    pub fn source(&self) -> Source {
        match self.location {
            Some((lat, lon)) if self.use_location => Source::Location(lat, lon),
            _ => Source::Fixed { rise: self.sunrise, set: self.sunset },
        }
    }
}

fn number(key: &str, v: &Value, min: f64, max: f64) -> Result<f64, String> {
    v.as_float()
        .or(v.as_integer().map(|i| i as f64))
        .filter(|n| (min..=max).contains(n))
        .ok_or(format!("{key} must be a number from {min} to {max}"))
}

fn whole(key: &str, v: &Value, min: u32, max: u32) -> Result<u32, String> {
    v.as_integer()
        .and_then(|i| u32::try_from(i).ok())
        .filter(|n| (min..=max).contains(n))
        .ok_or(format!("{key} must be a whole number from {min} to {max}"))
}

fn yes_no(key: &str, v: &Value) -> Result<bool, String> {
    v.as_bool().ok_or(format!("{key} must be true or false"))
}

/// "19:30" as minutes after midnight.
fn time(key: &str, v: &Value) -> Result<u32, String> {
    let part = |s: &str, max: u32| {
        let digits = s.bytes().all(|b| b.is_ascii_digit());
        s.parse::<u32>().ok().filter(|n| digits && *n <= max)
    };
    let minutes = match v {
        Value::String(s) => s
            .split_once(':')
            .filter(|(_, m)| m.len() == 2)
            .and_then(|(h, m)| Some(part(h, 23)? * 60 + part(m, 59)?)),
        // TOML has its own time type, for a time written without quotes.
        Value::Datetime(d) if d.date.is_none() && d.offset.is_none() => {
            d.time.map(|t| t.hour as u32 * 60 + t.minute as u32)
        }
        _ => None,
    };
    minutes.ok_or(format!("{key} must be a 24-hour time like \"19:30\""))
}

pub fn parse(text: &str) -> Result<Config, String> {
    let text = text.trim_start_matches('\u{feff}');
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        let line = e.span().map_or(1, |s| text[..s.start].matches('\n').count() + 1);
        format!("line {line}: {}", e.message())
    })?;

    let mut c = Config::default();
    let (mut lat, mut lon) = (None, None);
    for (key, v) in &table {
        match key.as_str() {
            "lat" => lat = Some(number(key, v, -90.0, 90.0)?),
            "lon" => lon = Some(number(key, v, -180.0, 180.0)?),
            "day_kelvin" => c.day_kelvin = whole(key, v, WARMEST, NEUTRAL)?,
            "night_kelvin" => c.night_kelvin = whole(key, v, WARMEST, NEUTRAL)?,
            "transition_minutes" => c.transition_minutes = whole(key, v, 0, 180)?,
            "use_location" => c.use_location = yes_no(key, v)?,
            "sunrise" => c.sunrise = time(key, v)?,
            "sunset" => c.sunset = time(key, v)?,
            "pause_fullscreen" => c.pause_fullscreen = yes_no(key, v)?,
            "fullscreen_ignore" => {
                c.fullscreen_ignore = v
                    .as_array()
                    .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_lowercase)).collect())
                    .ok_or("fullscreen_ignore must be a list like [\"vlc.exe\"]")?
            }
            "hotkey" => c.hotkey = parse_hotkey(v.as_str().ok_or("hotkey must be text in quotes")?)?,
            _ => return Err(format!("unknown setting {key}")),
        }
    }
    c.location = match (lat, lon) {
        (Some(lat), Some(lon)) => Some((lat, lon)),
        (None, None) => None,
        (Some(_), None) => return Err("lat is set but lon is missing".into()),
        (None, Some(_)) => return Err("lon is set but lat is missing".into()),
    };
    if c.night_kelvin > c.day_kelvin {
        return Err("night_kelvin must not be higher than day_kelvin".into());
    }
    if c.sunrise == c.sunset {
        return Err("sunrise and sunset must be different".into());
    }
    Ok(c)
}

/// "Ctrl+Alt+N" style text. An empty string means no hotkey.
pub fn parse_hotkey(text: &str) -> Result<Option<Hotkey>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let bad = || format!("hotkey \"{text}\" should look like Ctrl+Alt+Shift+N (letters, digits, F1 to F24)");
    let (mut modifiers, mut key) = (HOT_KEY_MODIFIERS(0), None);
    for part in text.split('+').map(|p| p.trim().to_ascii_uppercase()) {
        match part.as_str() {
            "CTRL" => modifiers |= MOD_CONTROL,
            "ALT" => modifiers |= MOD_ALT,
            "SHIFT" => modifiers |= MOD_SHIFT,
            "WIN" => modifiers |= MOD_WIN,
            _ if key.is_some() => return Err(bad()),
            p if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => {
                key = Some((p.as_bytes()[0] as u32, part))
            }
            p => {
                let n: u32 = p.strip_prefix('F').and_then(|n| n.parse().ok()).ok_or_else(bad)?;
                if !(1..=24).contains(&n) {
                    return Err(bad());
                }
                key = Some((VK_F1.0 as u32 + n - 1, part));
            }
        }
    }
    let (key, name) = key.ok_or_else(bad)?;
    if modifiers.0 == 0 {
        return Err(bad());
    }
    let mut text = String::new();
    for (flag, label) in [(MOD_WIN, "Win+"), (MOD_CONTROL, "Ctrl+"), (MOD_ALT, "Alt+"), (MOD_SHIFT, "Shift+")] {
        if modifiers.contains(flag) {
            text += label;
        }
    }
    Ok(Some(Hotkey { modifiers, key, text: text + &name }))
}

/// Replaces the value of a top-level `key`, keeping every other line and any trailing comment.
pub fn with_value(text: &str, key: &str, value: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    let mut found = false;
    for line in text.split_inclusive('\n') {
        match line.split_once('=') {
            Some((k, rest)) if !found && k.trim_start_matches('\u{feff}').trim() == key => {
                found = true;
                let tail = rest.find('#').map_or_else(
                    || rest[rest.trim_end().len()..].to_string(),
                    |hash| format!("  {}", &rest[hash..]),
                );
                out += &format!("{key} = {value}{tail}");
            }
            _ => out += line,
        }
    }
    if !found {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out += &format!("{key} = {value}\n");
    }
    out
}

/// A config.toml next to the exe wins; otherwise %APPDATA%\NightLight\config.toml.
pub fn locate() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the exe folder: {e}"))?;
    let local = exe.with_file_name("config.toml");
    if local.is_file() {
        return Ok(local);
    }
    let appdata = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
    Ok(Path::new(&appdata).join("NightLight").join("config.toml"))
}

/// Validates the edited text before replacing the file, and replaces it in one step.
pub fn save_value(path: &Path, key: &str, value: &str) -> Result<(), String> {
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    let text = with_value(&std::fs::read_to_string(path).map_err(io)?, key, value);
    parse(&text)?;
    let temp = path.with_extension("toml.new");
    std::fs::write(&temp, text).map_err(io)?;
    std::fs::rename(&temp, path).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_the_defaults_without_a_location() {
        assert_eq!(parse(TEMPLATE).unwrap(), Config::default());
        assert_eq!(parse("").unwrap(), Config::default());
    }

    #[test]
    fn reads_every_setting() {
        let c = parse(
            "lat = -33\nlon = 151.2\nday_kelvin = 6000\nnight_kelvin = 2700\ntransition_minutes = 30\n\
             pause_fullscreen = false\nfullscreen_ignore = [\"VLC.exe\"]\nhotkey = \"\"\n\
             use_location = false\nsunrise = \"6:05\"\nsunset = \"23:59\"",
        )
        .unwrap();
        assert_eq!(c.location, Some((-33.0, 151.2)));
        assert_eq!((c.use_location, c.sunrise, c.sunset), (false, 365, 1439));
        assert_eq!((c.day_kelvin, c.night_kelvin, c.transition_minutes), (6000, 2700, 30));
        assert!(!c.pause_fullscreen);
        assert_eq!(c.fullscreen_ignore, ["vlc.exe"]);
        assert_eq!(c.hotkey, None);
    }

    #[test]
    fn uses_the_location_only_if_there_is_one_and_it_is_wanted() {
        let fixed = Source::Fixed { rise: 420, set: 1140 };
        assert_eq!(parse("").unwrap().source(), fixed);
        assert_eq!(parse("lat = 1\nlon = 2").unwrap().source(), Source::Location(1.0, 2.0));
        assert_eq!(parse("lat = 1\nlon = 2\nuse_location = false").unwrap().source(), fixed);
    }

    #[test]
    fn rejects_bad_values_and_names_the_key() {
        for (text, key) in [
            ("lat = 91\nlon = 0", "lat"),
            ("lat = 0\nlon = 181", "lon"),
            ("lat = nan\nlon = 0", "lat"),
            ("lat = 10", "lon"),
            ("lon = 10", "lat"),
            ("night_kelvin = 900", "night_kelvin"),
            ("night_kelvin = \"warm\"", "night_kelvin"),
            ("day_kelvin = 7000", "day_kelvin"),
            ("day_kelvin = 3000", "night_kelvin"),
            ("transition_minutes = -1", "transition_minutes"),
            ("transition_minutes = 181", "transition_minutes"),
            ("pause_fullscreen = 1", "pause_fullscreen"),
            ("use_location = \"no\"", "use_location"),
            ("sunrise = \"24:00\"", "sunrise"),
            ("sunrise = \"7\"", "sunrise"),
            ("sunset = \"19:60\"", "sunset"),
            ("sunset = \"7:5\"", "sunset"),
            ("sunset = \"7:00 PM\"", "sunset"),
            ("sunset = \"+7:00\"", "sunset"),
            ("sunset = 19", "sunset"),
            ("sunrise = \"19:00\"", "different"),
            ("fullscreen_ignore = [1]", "fullscreen_ignore"),
            ("hotkey = \"Ctrl+Banana\"", "hotkey"),
            ("nigth_kelvin = 3400", "nigth_kelvin"),
            ("lat = = 1", "line 1"),
        ] {
            let e = parse(text).expect_err(text);
            assert!(e.contains(key), "{text:?} gave {e:?}");
        }
    }

    #[test]
    fn a_fade_of_zero_minutes_is_allowed() {
        assert_eq!(parse("transition_minutes = 0").unwrap().transition_minutes, 0);
    }

    #[test]
    fn accepts_a_time_without_quotes() {
        assert_eq!(parse("sunset = 19:30:00").unwrap().sunset, 19 * 60 + 30);
        assert_eq!(parse("sunset = 19:30").unwrap().sunset, 19 * 60 + 30);
        assert!(parse("sunset = 2026-12-17").unwrap_err().contains("sunset"));
        assert!(parse("sunset = 2026-12-17T19:30:00Z").unwrap_err().contains("sunset"));
    }

    #[test]
    fn accepts_a_notepad_byte_order_mark() {
        assert_eq!(parse("\u{feff}night_kelvin = 3000").unwrap().night_kelvin, 3000);
    }

    #[test]
    fn parses_hotkeys() {
        let h = parse_hotkey(" ctrl + ALT+shift+n ").unwrap().unwrap();
        assert_eq!(h.modifiers, MOD_CONTROL | MOD_ALT | MOD_SHIFT);
        assert_eq!(h.key, 'N' as u32);
        assert_eq!(h.text, "Ctrl+Alt+Shift+N");
        assert_eq!(parse_hotkey("Win+F12").unwrap().unwrap().key, 0x7B);
        assert_eq!(parse_hotkey("Win+F12").unwrap().unwrap().modifiers, MOD_WIN);
        assert_eq!(parse_hotkey("").unwrap(), None);
        for bad in ["N", "Ctrl+", "Ctrl+Alt", "Ctrl+N+M", "Ctrl+F25", "Ctrl+F0", "Ctrl+é"] {
            assert!(parse_hotkey(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn edits_one_line_and_keeps_the_rest() {
        let text = "# night_kelvin = 1\r\nnight_kelvin_note = 1\r\n  night_kelvin=3400  # mine\r\nlat = 1.0\r\n";
        assert_eq!(
            with_value(text, "night_kelvin", "2700"),
            "# night_kelvin = 1\r\nnight_kelvin_note = 1\r\nnight_kelvin = 2700  # mine\r\nlat = 1.0\r\n"
        );
    }

    #[test]
    fn edits_a_first_line_that_follows_a_byte_order_mark() {
        let text = with_value("\u{feff}night_kelvin = 3400\n", "night_kelvin", "2700");
        assert_eq!(parse(&text).unwrap().night_kelvin, 2700);
    }

    #[test]
    fn adds_a_missing_key() {
        assert_eq!(with_value("lat = 1.0", "night_kelvin", "2700"), "lat = 1.0\nnight_kelvin = 2700\n");
        assert_eq!(with_value("", "night_kelvin", "2700"), "night_kelvin = 2700\n");
    }

    #[test]
    fn saving_refuses_a_change_that_would_break_the_file() {
        let path = std::env::temp_dir().join(format!("night_light_test_{}.toml", std::process::id()));
        std::fs::write(&path, "day_kelvin = 3000\nnight_kelvin = 2700\n").unwrap();
        assert!(save_value(&path, "night_kelvin", "4000").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "day_kelvin = 3000\nnight_kelvin = 2700\n");
        save_value(&path, "night_kelvin", "2800").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "day_kelvin = 3000\nnight_kelvin = 2800\n");
        std::fs::remove_file(&path).unwrap();
    }
}
