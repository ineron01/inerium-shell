#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Synchronous PipeWire/WirePlumber (`wpctl`) volume parsing and control helpers.

use std::process::{Command, Stdio};

fn run_wpctl_status(args: &[&str]) -> Result<(), String> {
    let status = Command::new("timeout")
        .env("LC_ALL", "C.UTF-8")
        .arg("2")
        .arg("wpctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("Failed to execute wpctl: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("wpctl exited with status: {status}"))
    }
}

/// Parses `wpctl get-volume <target>` output into `(volume_percent, is_muted)`.
pub fn parse_wpctl_volume(raw: &str) -> Option<(u32, bool)> {
    let line = raw.lines().find(|l| l.contains("Volume:"))?;
    let after = line.split("Volume:").nth(1)?;
    let token = after.split_whitespace().next()?;
    let val: f64 = token.parse().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let pct = (val * 100.0).round() as u32;
    let muted = line.contains("MUTED");
    Some((pct, muted))
}

/// Queries current `(volume_percent, is_muted)` for `target` via `wpctl get-volume`.
pub fn get_volume_state(target: &str) -> Option<(u32, bool)> {
    let output = Command::new("timeout")
        .env("LC_ALL", "C.UTF-8")
        .args(["2", "wpctl", "get-volume", target])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_wpctl_volume(&stdout)
}

/// Sets absolute volume for `target`, clamping `pct` to `0..=max_pct`.
pub fn set_volume_sync(target: &str, pct: u32, max_pct: u32) -> Result<(), String> {
    let clamped = pct.min(max_pct);
    let val = format!("{:.2}", clamped as f64 / 100.0);
    run_wpctl_status(&["set-volume", target, &val])
}

/// Adjusts volume for `target` by `delta_pct` percent, capped by `limit`.
pub fn adjust_volume_step_sync(target: &str, delta_pct: i32, limit: f32) -> Result<(), String> {
    if delta_pct == 0 {
        return Ok(());
    }
    let limit_arg = format!("{limit:.2}");
    let step_arg = if delta_pct > 0 {
        format!("{}%+", delta_pct.unsigned_abs())
    } else {
        format!("{}%-", delta_pct.unsigned_abs())
    };
    run_wpctl_status(&["set-volume", "-l", &limit_arg, target, &step_arg])
}

/// Toggles mute state for `target`.
pub fn toggle_mute_sync(target: &str) -> Result<(), String> {
    run_wpctl_status(&["set-mute", target, "toggle"])
}

/// Sets the default PipeWire node by numeric `id`.
pub fn set_default_sync(id: u32) -> Result<(), String> {
    let id_str = id.to_string();
    run_wpctl_status(&["set-default", &id_str])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_wpctl_volume_normal() {
        assert_eq!(parse_wpctl_volume("Volume: 0.45\n"), Some((45, false)));
    }

    #[test]
    fn test_parse_wpctl_volume_zero() {
        assert_eq!(parse_wpctl_volume("Volume: 0.00"), Some((0, false)));
    }

    #[test]
    fn test_parse_wpctl_volume_over_100() {
        assert_eq!(parse_wpctl_volume("Volume: 1.35"), Some((135, false)));
    }

    #[test]
    fn test_parse_wpctl_volume_bracketed_muted() {
        assert_eq!(
            parse_wpctl_volume("Volume: 0.60 [MUTED]\n"),
            Some((60, true))
        );
    }

    #[test]
    fn test_parse_wpctl_volume_bare_muted() {
        assert_eq!(parse_wpctl_volume("Volume: 0.25 MUTED"), Some((25, true)));
    }

    #[test]
    fn test_parse_wpctl_volume_negative() {
        assert_eq!(parse_wpctl_volume("Volume: -0.10"), None);
    }

    #[test]
    fn test_parse_wpctl_volume_nan_and_text() {
        assert_eq!(parse_wpctl_volume("Volume: NaN"), None);
        assert_eq!(parse_wpctl_volume("Volume: inf"), None);
        assert_eq!(parse_wpctl_volume("Volume: invalid"), None);
    }

    #[test]
    fn test_parse_wpctl_volume_empty() {
        assert_eq!(parse_wpctl_volume(""), None);
        assert_eq!(parse_wpctl_volume("No volume here"), None);
    }
}
