# Night Light

A tiny blue light filter for Windows 11, written in Rust. It sits in the system tray, warms the screen
after sunset and returns it to normal after sunrise. It works straight away with day from 07:00 to 19:00.
Set your own times, or add your coordinates to follow the real sun, with no network access and no
Windows location service.

![The night warmth slider, set to 3400K](docs/slider.png)

It changes the graphics card's gamma ramp rather than drawing an overlay, so black stays black.

## Download

Get `night_light.exe` from the [latest release](https://github.com/jfalvarez1/rusty_night_light/releases/latest),
put it anywhere and run it. Nothing needs installing. No window opens: look for the moon in the system
tray, which may be behind the `^` arrow.

The exe is not code-signed, so Windows may warn you before running it. GitHub builds it from this source
and the release notes give its SHA-256. It has not been tested on Windows 10.

## Build it yourself

```powershell
cargo build --release
```

The result is one file, `target\release\night_light.exe`.

## Commands

| Command | Effect |
|---|---|
| `night_light` | Start in the system tray |
| `night_light --install-startup` | Start when you sign in (your account only, `HKCU\...\Run`) |
| `night_light --remove-startup` | Undo that |
| `night_light --reset` | Put every display back to normal colour |

Run `--install-startup` again if you move the exe.

## Tray menu

Left-click or right-click the moon. It is amber while the schedule is in charge, and grey while the
tint is off or paused. `Ctrl+Alt+Shift+N` turns the tint on or off. If it is paused, the shortcut
resumes it.

"Schedule" sets when the tint comes and goes:

- **Sunrise and sunset at my location** follows the real sun. It appears once `lat` and `lon` are set;
  until then, "Add my location" opens `config.toml`.
- **Day from ... to ...** uses the same two times every day. "Set sunrise" and "Set sunset" change them,
  and choosing a time switches to this. For a time that is not listed, edit `config.toml`.
- **Fade** is how gradual the change is, from instant to 2 hours. Half of it falls before the sunrise or
  sunset time and half after.

"Until sunrise" lasts until the morning fade has finished, so the tint does not come back briefly.

"Night warmth" opens a slider. The screen follows it as you move it, even in daytime or while paused.
Click away or press Enter to save, or press Esc to cancel; the screen then returns to the schedule.
The arrow keys, Page Up, Page Down, Home, End and the mouse wheel work too. The slider covers 2000K to
`day_kelvin`, and the part Windows refuses turns grey once you reach it.

The menu is always dark. Windows has no documented way to ask for that, so a future version of Windows
may show it light again. The app's few message boxes are still light.

## Settings

A `config.toml` next to the exe is used if there is one, otherwise `%APPDATA%\NightLight\config.toml`.
Saved changes are picked up within about 35 seconds, or as soon as you switch windows. If the file
has a mistake, the app keeps the previous settings and shows the problem in the menu.

| Setting | Default | Meaning |
|---|---|---|
| `lat`, `lon` | not set | Optional. Decimal degrees. South and west are negative |
| `sunrise`, `sunset` | `"07:00"`, `"19:00"` | 24-hour local times, used when there is no location |
| `use_location` | true | `false` uses those two times even when a location is set |
| `day_kelvin` | 6500 | Daytime temperature, 1000 to 6500. 6500 is no tint |
| `night_kelvin` | 3400 | Night temperature, 1000 to 6500 |
| `transition_minutes` | 45 | Length of the fade, centred on sunset and sunrise (0 to 180). 0 is instant |
| `pause_fullscreen` | true | Remove the tint while a fullscreen app is showing |
| `fullscreen_ignore` | `[]` | Fullscreen apps that keep the tint, such as `["vlc.exe"]` |
| `hotkey` | `Ctrl+Alt+Shift+N` | Letters, digits or F1 to F24 with Ctrl, Alt, Shift or Win. `""` for none |

Windows reports games, fullscreen video and other fullscreen apps alike, so all of them pause the
tint unless you list them.

## Games and anti-cheat

Night Light changes the colours of the display through a standard Windows function. It does not:

- put code into a game, or read or change a game's memory or files
- use a driver or need administrator rights
- simulate mouse or keyboard input
- draw over a game, apart from its own menu and slider when you open them, and Windows notifications

It never opens another program's process unless `fullscreen_ignore` has entries. Then, while the screen is
tinted, it asks Windows for the exe name of each fullscreen app, once for as long as that app stays in
front. The access it asks for does not allow reading the app's memory.

**This is not a guarantee.** No anti-cheat maker has approved Night Light, it has not been tested next to
one, and anti-cheats can make mistakes. Some games also have their own rules about colour tools. In 2023
the makers of Escape from Tarkov blocked a tool called DWM_lut and
[said that using similar tools could lead to a ban](https://www.gamepressure.com/newsroom/escape-from-tarkov-devs-threaten-ban-for-tinkering-with-brightnes/zc50cd).
If in doubt, choose Quit in the menu before you play. Turning the tint off or pausing it leaves the app
running.

## Very warm temperatures

Windows refuses very warm gamma ramps by default. On the PC this was built on, 3300K was accepted and
3200K was refused. When that happens the app uses the warmest temperature Windows accepts, and the
menu shows "Windows limits warmth to ...".

People commonly lift the limit with the registry value below. The app never sets it for you, and it
was **not tested** while building this. Run it in an administrator terminal, then restart Windows:

```powershell
reg add "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ICM" /v GdiIcmGammaRange /t REG_DWORD /d 256 /f
```

To undo it:

```powershell
reg delete "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ICM" /v GdiIcmGammaRange /f
```

## Getting the screen back

The exe runs as two processes. The first is a guard that only waits. If the app crashes or is
force-killed, the guard restores the screen. If the guard is killed, the app starts a new one.

If both are killed at the same moment, the tint stays until you start the app again or run
`night_light --reset`. These commands do that: `taskkill /F /IM night_light.exe`,
`Stop-Process -Name night_light`, and "End process tree" on the guard. Use Quit in the menu instead.

## Measured cost

Both processes together, on Windows 11 build 26300 with one 2560x1440 display, 2026-12-17:

| State | Private working set | CPU time |
|---|---|---|
| Idle, day | 2.71 MB | 0 ms in 60 s |
| Idle, tinted | 2.82 MB | 0 ms in 120 s |
| After opening the menu five times | 3.03 MB | 0 ms in 20 s |
| After using the slider five times as well | 3.21 MB | 16 ms in 20 s |
| After 40 display changes as well | 3.21 MB | 0 ms in 10 s |

Total working set is higher (about 21 MB idle) because it counts Windows DLLs shared with every other
program. Windows counts CPU time in steps of about 16 ms, so 0 means less than one step.

## Limits

- **HDR:** Microsoft says gamma ramps have undefined behaviour in HDR, so displays with HDR on are
  left alone. The menu says how many. Some SDR displays with automatic colour management may be
  treated the same way; that is not confirmed.
- **Not tested:** more than one display, HDR switched on, a real game, real sleep and wake, and a
  real sign-out (the Windows messages for sign-out and display changes were simulated).
- **Calibrated displays:** the app never touches an untinted display, but after a tint it returns to
  plain linear gamma, not to a calibration curve.
- **Built-in Night light:** turn the Windows one off, or both will tint the screen.
- **Screenshots** do not show the tint, because it is applied after the image is drawn.

## Code

| File | Job |
|---|---|
| `solar.rs`, `color.rs`, `schedule.rs` | Sun times, Kelvin to ramp, and what to show when. No Windows calls |
| `config.rs` | Reading, checking and editing `config.toml` |
| `clock.rs` | Local time and the 12 or 24 hour clock |
| `gamma.rs` | Writing and verifying ramps, HDR check, crash restore |
| `slider.rs` | The warmth slider window |
| `guard.rs` | The second process |
| `fullscreen.rs`, `tray.rs`, `startup.rs` | Fullscreen check, tray icon and menu, start with Windows |
| `app.rs`, `main.rs` | Hidden window and message loop, command line |

`cargo test` checks the sun times against US Naval Observatory data and the gamma logic against a
fake driver. Pushing a tag such as `v0.1.0` makes GitHub build, test and publish a release.

## Licence

[MIT](LICENSE). Each release also lists the licences of the Rust crates it includes.
