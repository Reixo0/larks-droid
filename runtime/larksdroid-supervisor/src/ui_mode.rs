//! Android's night mode, which follows the host's dark or light theme.
//! `UiModeManager` keeps the setting across restarts, so one change is enough.

use std::process::Stdio;

use super::{ControlError, diagnostics};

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

const MAX_MONET_PALETTE_BYTES: usize = 16_384;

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
    use super::{check_result, font_scale, same_number};

    #[test]
    fn a_font_size_is_androids_scale() {
        assert_eq!(font_scale(85).unwrap(), "0.85");
        assert_eq!(font_scale(200).unwrap(), "2.00");
        assert!(font_scale(20).is_err());
        assert!(same_number("1.3\n", "1.30"));
        assert!(!same_number("null\n", "1.00"));
    }

    #[test]
    fn only_the_asked_mode_is_confirmed() {
        assert!(check_result("Night mode: yes\n", "yes").is_ok());
        assert!(check_result("Night mode: no\n", "yes").is_err());
        assert!(check_result("Error: unknown command\n", "no").is_err());
    }
}
