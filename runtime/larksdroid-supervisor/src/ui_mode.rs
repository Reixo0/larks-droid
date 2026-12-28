//! Android's night mode, which follows the host's dark or light theme.
//! `UiModeManager` keeps the setting across restarts, so one change is enough.

use std::process::Stdio;

use super::{ControlError, GameLimit, diagnostics};

pub(super) fn set_night(pid: u32, night: bool) -> Result<(), ControlError> {
    let value = if night { "yes" } else { "no" };
    let mut command = larksdroid_cpu_placement::command("/usr/bin/timeout");
    command
        .args(["--kill-after=1s", "10s", "/usr/bin/nsenter", "--target"])
        .arg(pid.to_string())
        .args([
            "--mount", "--uts", "--ipc", "--net", "--pid", "--cgroup", "--root", "--wd", "--env",
            "--", "/system/bin/cmd", "uimode", "night", value,
        ]);
    let output = diagnostics::capture_with_stdin(&mut command, Stdio::null())?;
    check_result(&output, value)
}

const MAX_MONET_PALETTE_BYTES: usize = 32_768;

pub(super) fn set_monet_palette(pid: u32, palette: &str) -> Result<(), ControlError> {
    if palette.is_empty()
        || palette.len() > MAX_MONET_PALETTE_BYTES
        || !palette.starts_with('{')
        || !palette.ends_with('}')
    {
        return Err(ControlError::Invalid("invalid Monet palette payload".into()));
    }
    let mut command = larksdroid_cpu_placement::command("/usr/bin/timeout");
    command
        .args(["--kill-after=1s", "10s", "/usr/bin/nsenter", "--target"])
        .arg(pid.to_string())
        .args([
            "--mount", "--uts", "--ipc", "--net", "--pid", "--cgroup", "--root", "--wd", "--env",
            "--", "/system/bin/settings", "put", "secure", "larksdroid_monet_palette", palette,
        ]);
    let _ = diagnostics::capture_with_stdin(&mut command, Stdio::null())?;
    Ok(())
}

/// The font sizes Android's own settings offer, in percent.
const FONT_SIZES: std::ops::RangeInclusive<u32> = 85..=200;
/// What Android's Bold text adds to every font weight.
const BOLD: &str = "300";

/// Gives Android's text the font size `size`, in percent, and its Bold text.
pub(super) fn set_text(pid: u32, size: u32, bold: bool) -> Result<(), ControlError> {
    let scale = font_scale(size)?;
    let weight = if bold { BOLD } else { "0" };
    for (table, key, value) in [
        ("system", "font_scale", scale.as_str()),
        ("secure", "font_weight_adjustment", weight),
    ] {
        put(pid, table, key, value)?;
        let kept = settings(pid, &["get", table, key])?;
        if !same_number(&kept, value) {
            return Err(ControlError::Invalid(format!(
                "Android did not keep {key} {value}: {}",
                kept.trim()
            )));
        }
    }
    Ok(())
}

/// Milliseconds a hold may take, and a message may be kept.
const HOLDS: std::ops::RangeInclusive<u32> = 100..=3000;
const ACTIONS: std::ops::RangeInclusive<u32> = 0..=120_000;

/// Android's own keys for the Accessibility settings that were picked.
fn accessibility_keys(
    hold: Option<u32>,
    action: Option<u32>,
    animations: Option<bool>,
) -> Result<Vec<(&'static str, &'static str, String)>, ControlError> {
    if hold.is_some_and(|hold| !HOLDS.contains(&hold))
        || action.is_some_and(|action| !ACTIONS.contains(&action))
    {
        return Err(ControlError::Invalid("accessibility time out of range".into()));
    }
    let mut keys = Vec::new();
    if let Some(hold) = hold {
        keys.push(("secure", "long_press_timeout", hold.to_string()));
    }
    if let Some(action) = action {
        for key in [
            "accessibility_interactive_ui_timeout_ms",
            "accessibility_non_interactive_ui_timeout_ms",
        ] {
            keys.push(("secure", key, action.to_string()));
        }
    }
    if let Some(animations) = animations {
        for key in [
            "window_animation_scale",
            "transition_animation_scale",
            "animator_duration_scale",
        ] {
            keys.push(("global", key, u8::from(animations).to_string()));
        }
    }
    Ok(keys)
}

pub(super) fn set_accessibility(
    pid: u32,
    hold: Option<u32>,
    action: Option<u32>,
    animations: Option<bool>,
) -> Result<(), ControlError> {
    for (table, key, value) in accessibility_keys(hold, action, animations)? {
        put(pid, table, key, &value)?;
        let kept = settings(pid, &["get", table, key])?;
        if !same_number(&kept, &value) {
            return Err(ControlError::Invalid(format!("Android did not keep {key}")));
        }
    }
    Ok(())
}

/// The heights a status bar may have, in tenths of a dp.
const STATUS_BARS: std::ops::RangeInclusive<u32> = 1..=960;
/// Room for a few hundred packages.
const MAX_FULL_SCREEN_BYTES: usize = 32_768;

/// Tells Android how tall the host's status bar is, in tenths of a dp, and
/// which packages fill the screen. LarksDroidScreen follows both.
pub(super) fn set_screen(
    pid: u32,
    status_bar: [u32; 2],
    full_screen: &[String],
) -> Result<(), ControlError> {
    let heights = status_heights(status_bar)?;
    let apps = full_screen.join(",");
    if apps.len() > MAX_FULL_SCREEN_BYTES {
        return Err(ControlError::Invalid("too many full screen apps".into()));
    }
    for (key, value) in [
        ("larksdroid_status_bar", heights.as_str()),
        ("larksdroid_full_screen_apps", apps.as_str()),
    ] {
        keep(pid, key, value)?;
    }
    Ok(())
}

/// Puts `value` in Android's secure settings and sees that it is there.
fn keep(pid: u32, key: &str, value: &str) -> Result<(), ControlError> {
    // `settings put` takes no empty value.
    if value.is_empty() {
        return settings(pid, &["delete", "secure", key]).map(drop);
    }
    put(pid, "secure", key, value)?;
    if settings(pid, &["get", "secure", key])?.trim() != value {
        return Err(ControlError::Invalid(format!("Android did not keep {key}")));
    }
    Ok(())
}

/// Below 30 % Android's own game mode does not go either.
const RESOLUTIONS: std::ops::RangeInclusive<u32> = 30..=100;
const FRAME_RATES: std::ops::RangeInclusive<u32> = 10..=240;

/// Tells Android which apps are held to a resolution or a frame rate.
/// LarksDroidGameLimits follows it.
pub(super) fn set_game_limits(pid: u32, limits: &[GameLimit]) -> Result<(), ControlError> {
    keep(pid, "larksdroid_game_limits", &game_limits(limits)?)
}

fn game_limits(limits: &[GameLimit]) -> Result<String, ControlError> {
    let mut entries = Vec::with_capacity(limits.len());
    for GameLimit { package, percent, fps } in limits {
        if !RESOLUTIONS.contains(percent) || (*fps != 0 && !FRAME_RATES.contains(fps)) {
            return Err(ControlError::Invalid(format!(
                "{package} cannot be held to {percent} % and {fps} fps"
            )));
        }
        entries.push(format!("{package}:{percent}:{fps}"));
    }
    let value = entries.join(",");
    if value.len() > MAX_FULL_SCREEN_BYTES {
        return Err(ControlError::Invalid("too many game limits".into()));
    }
    Ok(value)
}

fn status_heights(status_bar: [u32; 2]) -> Result<String, ControlError> {
    if status_bar.iter().any(|height| !STATUS_BARS.contains(height)) {
        return Err(ControlError::Invalid(format!(
            "status bar height {status_bar:?} is out of range"
        )));
    }
    let [portrait, landscape] = status_bar.map(|tenths| format!("{}.{}", tenths / 10, tenths % 10));
    Ok(format!("{portrait},{landscape}"))
}

/// Android writes a number back its own way: 1.30 as 1.3.
fn same_number(kept: &str, value: &str) -> bool {
    match (kept.trim().parse::<f32>(), value.parse::<f32>()) {
        (Ok(kept), Ok(value)) => (kept - value).abs() < 0.001,
        _ => false,
    }
}

fn font_scale(size: u32) -> Result<String, ControlError> {
    if !FONT_SIZES.contains(&size) {
        return Err(ControlError::Invalid(format!("font size {size}% is out of range")));
    }
    Ok(format!("{}.{:02}", size / 100, size % 100))
}

fn put(pid: u32, table: &str, key: &str, value: &str) -> Result<(), ControlError> {
    settings(pid, &["put", table, key, value]).map(drop)
}

fn settings(pid: u32, arguments: &[&str]) -> Result<String, ControlError> {
    let mut command = larksdroid_cpu_placement::command("/usr/bin/timeout");
    command
        .args(["--kill-after=1s", "10s", "/usr/bin/nsenter", "--target"])
        .arg(pid.to_string())
        .args([
            "--mount", "--uts", "--ipc", "--net", "--pid", "--cgroup", "--root", "--wd", "--env",
            "--", "/system/bin/settings",
        ])
        .args(arguments);
    Ok(diagnostics::capture_with_stdin(&mut command, Stdio::null())?)
}

fn check_result(output: &str, value: &str) -> Result<(), ControlError> {
    if output.lines().any(|line| line.trim() == format!("Night mode: {value}")) {
        Ok(())
    } else {
        Err(ControlError::Invalid(format!(
            "Android did not confirm night mode {value}: {}",
            output.trim()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GameLimit, accessibility_keys, check_result, font_scale, game_limits, same_number,
        status_heights,
    };

    #[test]
    fn a_font_size_is_androids_scale() {
        assert_eq!(font_scale(85).unwrap(), "0.85");
        assert_eq!(font_scale(200).unwrap(), "2.00");
        assert!(font_scale(20).is_err());
        assert!(same_number("1.3\n", "1.30"));
        assert!(!same_number("null\n", "1.00"));
    }

    #[test]
    fn accessibility_gives_only_what_was_picked() {
        assert!(accessibility_keys(None, None, None).unwrap().is_empty());
        let keys = accessibility_keys(Some(1000), None, Some(false)).unwrap();
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0], ("secure", "long_press_timeout", "1000".to_owned()));
        assert!(keys[1..].iter().all(|(table, _, value)| *table == "global" && value == "0"));
        assert!(accessibility_keys(Some(5), None, None).is_err());
        assert!(accessibility_keys(None, Some(999_999), None).is_err());
    }

    #[test]
    fn status_bar_heights_are_written_in_dp() {
        assert_eq!(status_heights([277, 480]).unwrap(), "27.7,48.0");
        assert!(status_heights([0, 280]).is_err());
        assert!(status_heights([280, 961]).is_err());
    }

    #[test]
    fn game_limits_are_one_line_within_what_android_takes() {
        let limit = |percent, fps| GameLimit { package: "a.b".into(), percent, fps };
        assert_eq!(game_limits(&[]).unwrap(), "");
        assert_eq!(game_limits(&[limit(70, 0), limit(100, 60)]).unwrap(), "a.b:70:0,a.b:100:60");
        for wrong in [limit(29, 0), limit(101, 0), limit(50, 5), limit(50, 1000)] {
            assert!(game_limits(&[wrong]).is_err());
        }
    }

    #[test]
    fn only_the_asked_mode_is_confirmed() {
        assert!(check_result("Night mode: yes\n", "yes").is_ok());
        assert!(check_result("Night mode: no\n", "yes").is_err());
        assert!(check_result("Error: unknown command\n", "no").is_err());
    }
}
