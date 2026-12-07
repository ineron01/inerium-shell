#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

use inerium_hw::BacklightBackend;

pub const DEFAULT_VOLUME_STEP: u8 = 5;
pub const DEFAULT_BRIGHTNESS_STEP: u8 = 5;
pub const MIN_STEP: u8 = 1;
pub const MAX_STEP: u8 = 50;
pub const VOLUME_MIN: u32 = 0;
pub const VOLUME_MAX: u32 = 150;
pub const BRIGHTNESS_MIN: u32 = 5;
pub const BRIGHTNESS_MAX: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsdCommand {
    VolumeUp(u8),
    VolumeDown(u8),
    VolumeMute,
    MicMute,
    BrightnessUp(u8),
    BrightnessDown(u8),
    Custom { icon: String, message: String },
}

pub fn clamp_volume(pct: i32) -> u32 {
    pct.clamp(VOLUME_MIN as i32, VOLUME_MAX as i32) as u32
}

pub fn clamp_brightness(pct: i32) -> u32 {
    pct.clamp(BRIGHTNESS_MIN as i32, BRIGHTNESS_MAX as i32) as u32
}

pub fn parse_step(raw: &str) -> Result<u8, String> {
    let trimmed = raw.trim();
    let no_sign = trimmed
        .strip_prefix('+')
        .or_else(|| trimmed.strip_prefix('-'))
        .unwrap_or(trimmed);
    let no_pct = no_sign.strip_suffix('%').unwrap_or(no_sign).trim();
    if no_pct.is_empty() {
        return Err(format!("Invalid step: '{raw}'"));
    }
    let val: u32 = no_pct
        .parse()
        .map_err(|_| format!("Invalid step: '{raw}'"))?;
    if val == 0 {
        return Err("Step must be greater than 0".to_string());
    }
    let clamped = val.clamp(u32::from(MIN_STEP), u32::from(MAX_STEP)) as u8;
    Ok(clamped)
}

fn parse_optional_step<S: AsRef<str>>(rest: &[S], default: u8) -> Result<u8, String> {
    match rest.first() {
        None => Ok(default),
        Some(step_arg) if rest.len() == 1 => parse_step(step_arg.as_ref()),
        Some(_) => Err("Too many arguments for osd command".to_string()),
    }
}

fn ensure_no_extra_args<S: AsRef<str>>(rest: &[S], cmd: &str) -> Result<(), String> {
    if rest.is_empty() {
        Ok(())
    } else {
        Err(format!("Unexpected arguments for '{cmd}'"))
    }
}

fn validate_no_control_chars(s: &str, field: &str) -> Result<(), String> {
    if s.contains('\n') || s.contains('\r') {
        return Err(format!("{field} must not contain newline characters"));
    }
    Ok(())
}

pub fn parse_osd_args<S: AsRef<str>>(args: &[S]) -> Result<OsdCommand, String> {
    let Some((first, rest)) = args.split_first() else {
        return Err("Missing osd subcommand".to_string());
    };
    let subcmd = first.as_ref();
    match subcmd {
        "volume-up" | "vol-up" => Ok(OsdCommand::VolumeUp(parse_optional_step(
            rest,
            DEFAULT_VOLUME_STEP,
        )?)),
        "volume-down" | "vol-down" => Ok(OsdCommand::VolumeDown(parse_optional_step(
            rest,
            DEFAULT_VOLUME_STEP,
        )?)),
        "volume-mute" | "vol-mute" => {
            ensure_no_extra_args(rest, subcmd)?;
            Ok(OsdCommand::VolumeMute)
        }
        "mic-mute" => {
            ensure_no_extra_args(rest, subcmd)?;
            Ok(OsdCommand::MicMute)
        }
        "brightness-up" | "br-up" => Ok(OsdCommand::BrightnessUp(parse_optional_step(
            rest,
            DEFAULT_BRIGHTNESS_STEP,
        )?)),
        "brightness-down" | "br-down" => Ok(OsdCommand::BrightnessDown(parse_optional_step(
            rest,
            DEFAULT_BRIGHTNESS_STEP,
        )?)),
        "custom" => {
            let Some((icon_raw, msg_parts)) = rest.split_first() else {
                return Err("Usage: osd custom <icon> <message...>".to_string());
            };
            let icon_raw_str = icon_raw.as_ref();
            validate_no_control_chars(icon_raw_str, "icon")?;
            let icon = icon_raw_str.trim();
            if icon.chars().any(char::is_whitespace) {
                return Err("Custom OSD icon must not contain whitespace".to_string());
            }
            if icon.is_empty() {
                return Err("Custom OSD icon cannot be empty".to_string());
            }

            let joined = msg_parts
                .iter()
                .map(|s| s.as_ref())
                .collect::<Vec<_>>()
                .join(" ");
            validate_no_control_chars(&joined, "message")?;
            let message = joined.trim();
            if message.is_empty() {
                return Err("Custom OSD message cannot be empty".to_string());
            }

            Ok(OsdCommand::Custom {
                icon: icon.to_string(),
                message: message.to_string(),
            })
        }
        other => Err(format!("Unknown osd subcommand: '{other}'")),
    }
}

pub fn parse_osd_socket_line(line: &str) -> Result<OsdCommand, String> {
    let trimmed = line.trim_end_matches(&[' ', '\t'][..]);
    validate_no_control_chars(trimmed, "line")?;
    let trimmed = trimmed.trim();
    let body = trimmed
        .strip_prefix("osd")
        .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or(trimmed);

    if body.is_empty() {
        return Err("Empty osd command".to_string());
    }

    let mut parts = body.splitn(2, char::is_whitespace);
    let subcmd = parts.next().unwrap_or("");
    let rest = parts.next().map(str::trim_start).unwrap_or("");

    if subcmd == "custom" {
        let mut custom_parts = rest.splitn(2, char::is_whitespace);
        let icon_raw = custom_parts.next().unwrap_or("");
        let msg_raw = custom_parts.next().unwrap_or("");
        validate_no_control_chars(icon_raw, "icon")?;
        validate_no_control_chars(msg_raw, "message")?;
        let icon = icon_raw.trim();
        let message = msg_raw.trim();
        if icon.is_empty() || message.is_empty() {
            return Err("Usage: osd custom <icon> <message...>".to_string());
        }
        return Ok(OsdCommand::Custom {
            icon: icon.to_string(),
            message: message.to_string(),
        });
    }

    let tokens: Vec<&str> = body.split_whitespace().collect();
    parse_osd_args(&tokens)
}

pub fn format_socket_command(cmd: &OsdCommand) -> String {
    match cmd {
        OsdCommand::VolumeUp(step) => format!("osd volume-up {step}"),
        OsdCommand::VolumeDown(step) => format!("osd volume-down {step}"),
        OsdCommand::VolumeMute => "osd volume-mute".to_string(),
        OsdCommand::MicMute => "osd mic-mute".to_string(),
        OsdCommand::BrightnessUp(step) => format!("osd brightness-up {step}"),
        OsdCommand::BrightnessDown(step) => format!("osd brightness-down {step}"),
        OsdCommand::Custom { icon, message } => format!("osd custom {icon} {message}"),
    }
}

fn print_osd_help() {
    println!("Usage: inerium-ctl osd <SUBCOMMAND> [ARGS...]");
    println!();
    println!("Subcommands:");
    println!("    volume-up|vol-up [step]         Increase volume (default: 5%, range: 1..=50)");
    println!("    volume-down|vol-down [step]     Decrease volume (default: 5%, range: 1..=50)");
    println!("    volume-mute|vol-mute            Toggle audio sink mute");
    println!("    mic-mute                        Toggle audio source mute");
    println!("    brightness-up|br-up [step]      Increase brightness (default: 5%, range: 1..=50)");
    println!("    brightness-down|br-down [step]  Decrease brightness (default: 5%, range: 1..=50)");
    println!("    custom <icon> <message...>      Show custom OSD notification");
}

fn send_to_socket(cmd: &OsdCommand) -> bool {
    let sock_path = crate::sys::runtime_dir().join("inerium-popups.sock");
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));

    let msg = format!("{}\n", format_socket_command(cmd));
    if stream.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let _ = stream.read(&mut buf);
    true
}

fn run_wpctl(args: &[&str]) -> Result<(), String> {
    let status = Command::new("wpctl")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .args(args)
        .status()
        .map_err(|e| format!("Failed to run wpctl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wpctl exited with status {status}"))
    }
}

fn run_brightnessctl(dev_name: Option<&str>, arg: &str) -> Result<(), String> {
    let mut cmd = Command::new("brightnessctl");
    cmd.env("LC_ALL", "C").stdin(Stdio::null());
    if let Some(dev) = dev_name {
        cmd.args(["-d", dev]);
    }
    let status = cmd
        .args(["-q", "s", arg])
        .status()
        .map_err(|e| format!("Failed to run brightnessctl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("brightnessctl exited with status {status}"))
    }
}

fn execute_fallback(cmd: &OsdCommand) -> Result<(), String> {
    match cmd {
        OsdCommand::VolumeUp(step) => {
            let arg = format!("{step}%+");
            run_wpctl(&["set-volume", "-l", "1.5", "@DEFAULT_AUDIO_SINK@", &arg])
        }
        OsdCommand::VolumeDown(step) => {
            let arg = format!("{step}%-");
            run_wpctl(&["set-volume", "-l", "1.5", "@DEFAULT_AUDIO_SINK@", &arg])
        }
        OsdCommand::VolumeMute => {
            run_wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        }
        OsdCommand::MicMute => {
            run_wpctl(&["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
        }
        OsdCommand::BrightnessUp(step) => {
            let backend = BacklightBackend::probe();
            if !backend.has_backlight() {
                return Ok(());
            }
            let arg = format!("+{step}%");
            run_brightnessctl(backend.dev_name.as_deref(), &arg)
        }
        OsdCommand::BrightnessDown(step) => {
            let backend = BacklightBackend::probe();
            if !backend.has_backlight() {
                return Ok(());
            }
            let cur = backend.get_brightness() as i32;
            let target = clamp_brightness(cur - i32::from(*step));
            let arg = format!("{target}%");
            run_brightnessctl(backend.dev_name.as_deref(), &arg)
        }
        OsdCommand::Custom { .. } => Ok(()),
    }
}

pub fn run_osd(args: &[String]) -> Result<(), String> {
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        print_osd_help();
        return Ok(());
    }

    let cmd = parse_osd_args(args)?;
    if send_to_socket(&cmd) {
        return Ok(());
    }
    execute_fallback(&cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_volume() {
        assert_eq!(clamp_volume(-10), 0);
        assert_eq!(clamp_volume(0), 0);
        assert_eq!(clamp_volume(75), 75);
        assert_eq!(clamp_volume(150), 150);
        assert_eq!(clamp_volume(200), 150);
    }

    #[test]
    fn test_clamp_brightness() {
        assert_eq!(clamp_brightness(0), 5);
        assert_eq!(clamp_brightness(4), 5);
        assert_eq!(clamp_brightness(5), 5);
        assert_eq!(clamp_brightness(50), 50);
        assert_eq!(clamp_brightness(120), 100);
    }

    #[test]
    fn test_parse_step() {
        assert_eq!(parse_step("5"), Ok(5));
        assert_eq!(parse_step("+2"), Ok(2));
        assert_eq!(parse_step("-3"), Ok(3));
        assert_eq!(parse_step("10%"), Ok(10));
        assert_eq!(parse_step("+15%"), Ok(15));
        assert_eq!(parse_step("99"), Ok(50));
        assert!(parse_step("0").is_err());
        assert!(parse_step("0%").is_err());
        assert!(parse_step("abc").is_err());
        assert!(parse_step("").is_err());
    }

    #[test]
    fn test_parse_osd_args_all_variants() {
        assert_eq!(parse_osd_args(&["volume-up"]), Ok(OsdCommand::VolumeUp(5)));
        assert_eq!(parse_osd_args(&["vol-up", "+2"]), Ok(OsdCommand::VolumeUp(2)));
        assert_eq!(
            parse_osd_args(&["volume-down", "10%"]),
            Ok(OsdCommand::VolumeDown(10))
        );
        assert_eq!(
            parse_osd_args(&["vol-down", "99"]),
            Ok(OsdCommand::VolumeDown(50))
        );
        assert_eq!(parse_osd_args(&["volume-mute"]), Ok(OsdCommand::VolumeMute));
        assert_eq!(parse_osd_args(&["vol-mute"]), Ok(OsdCommand::VolumeMute));
        assert_eq!(parse_osd_args(&["mic-mute"]), Ok(OsdCommand::MicMute));
        assert_eq!(
            parse_osd_args(&["brightness-up"]),
            Ok(OsdCommand::BrightnessUp(5))
        );
        assert_eq!(
            parse_osd_args(&["br-up", "12"]),
            Ok(OsdCommand::BrightnessUp(12))
        );
        assert_eq!(
            parse_osd_args(&["brightness-down"]),
            Ok(OsdCommand::BrightnessDown(5))
        );
        assert_eq!(
            parse_osd_args(&["br-down", "10%"]),
            Ok(OsdCommand::BrightnessDown(10))
        );
        assert_eq!(
            parse_osd_args(&["custom", "keyboard", "RU", "·", "Русский"]),
            Ok(OsdCommand::Custom {
                icon: "keyboard".to_string(),
                message: "RU · Русский".to_string(),
            })
        );
    }

    #[test]
    fn test_parse_osd_args_errors() {
        assert!(parse_osd_args::<&str>(&[]).is_err());
        assert!(parse_osd_args(&["volume-up", "0"]).is_err());
        assert!(parse_osd_args(&["volume-up", "5", "extra"]).is_err());
        assert!(parse_osd_args(&["volume-mute", "5"]).is_err());
        assert!(parse_osd_args(&["custom", "icon"]).is_err());
        assert!(parse_osd_args(&["custom", "icon\n", "msg"]).is_err());
        assert!(parse_osd_args(&["custom", "icon", "msg\r"]).is_err());
        assert!(parse_osd_args(&["custom", "my icon", "msg"]).is_err());
    }

    #[test]
    fn test_socket_roundtrip() {
        let cases = vec![
            OsdCommand::VolumeUp(5),
            OsdCommand::VolumeDown(10),
            OsdCommand::VolumeMute,
            OsdCommand::MicMute,
            OsdCommand::BrightnessUp(15),
            OsdCommand::BrightnessDown(5),
            OsdCommand::Custom {
                icon: "preferences-desktop-keyboard".to_string(),
                message: "RU · Русский".to_string(),
            },
        ];

        for cmd in cases {
            let line = format_socket_command(&cmd);
            assert!(!line.contains('\n'));
            let parsed = parse_osd_socket_line(&line);
            assert_eq!(parsed, Ok(cmd));
        }
    }

    #[test]
    fn test_parse_osd_socket_line_without_prefix_and_rejects_newlines() {
        assert_eq!(
            parse_osd_socket_line("custom icon  Hello   World "),
            Ok(OsdCommand::Custom {
                icon: "icon".to_string(),
                message: "Hello   World".to_string(),
            })
        );
        assert!(parse_osd_socket_line("osd custom icon bad\nmsg").is_err());
        assert!(parse_osd_socket_line("osd custom icon\r msg").is_err());
    }
}
