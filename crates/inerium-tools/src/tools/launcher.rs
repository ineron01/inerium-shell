#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

const LAUNCHER_USAGE: &str = "Usage: inerium-ctl launcher [drun|window|clipboard|clipboard-images]";
const TOGGLE_ROFI_USAGE: &str = "Usage: inerium-ctl toggle-rofi <drun|window>";

/// Validate and format a launcher mode into an `inerium-popups.sock` IPC command.
pub fn format_launcher_ipc_command(mode: &str) -> Result<String, String> {
    let normalized = mode.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "drun" | "window" | "clipboard" | "clipboard-images" => {
            Ok(format!("launcher {normalized}"))
        }
        _ => Err(LAUNCHER_USAGE.to_string()),
    }
}

/// Dispatch `inerium-ctl launcher [mode]` to the native `inerium-shell` launcher.
pub fn run_launcher(args: &[String]) -> Result<(), String> {
    let mode = match args {
        [] => "drun",
        [arg] => {
            if arg == "-h" || arg == "--help" {
                println!("{LAUNCHER_USAGE}");
                return Ok(());
            }
            arg.as_str()
        }
        _ => return Err(LAUNCHER_USAGE.to_string()),
    };

    let cmd = format_launcher_ipc_command(mode)?;
    super::popup::send_popup_command(&cmd)
}

/// Compatibility alias for legacy `inerium-ctl toggle-rofi <drun|window>` bindings.
pub fn run_toggle_rofi(args: &[String]) -> Result<(), String> {
    match args {
        [arg] if arg == "drun" || arg == "window" => run_launcher(args),
        _ => Err(TOGGLE_ROFI_USAGE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_launcher_ipc_command_accepts_all_valid_modes() {
        assert_eq!(
            format_launcher_ipc_command("drun").as_deref(),
            Ok("launcher drun")
        );
        assert_eq!(
            format_launcher_ipc_command("window").as_deref(),
            Ok("launcher window")
        );
        assert_eq!(
            format_launcher_ipc_command("clipboard").as_deref(),
            Ok("launcher clipboard")
        );
        assert_eq!(
            format_launcher_ipc_command("clipboard-images").as_deref(),
            Ok("launcher clipboard-images")
        );
    }

    #[test]
    fn format_launcher_ipc_command_normalizes_case_and_whitespace() {
        assert_eq!(
            format_launcher_ipc_command("  DRUN  ").as_deref(),
            Ok("launcher drun")
        );
        assert_eq!(
            format_launcher_ipc_command("\tClipboard-Images\n").as_deref(),
            Ok("launcher clipboard-images")
        );
    }

    #[test]
    fn format_launcher_ipc_command_rejects_invalid_modes() {
        assert!(format_launcher_ipc_command("").is_err());
        assert!(format_launcher_ipc_command("run").is_err());
        assert!(format_launcher_ipc_command("drun extra").is_err());
    }
}
