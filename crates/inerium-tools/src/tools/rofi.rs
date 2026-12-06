#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Rofi process classification and toggle/single-instance management.

use std::borrow::Cow;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::sys::posix::{SIGTERM, posix_getpid, posix_getuid, posix_kill};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RofiKind {
    Askpass,
    Drun,
    Window,
    Clipboard,
    ClipboardImages,
    Other,
}

/// Classify a `/proc/<pid>/cmdline` NUL-delimited buffer into a [`RofiKind`].
pub fn classify_rofi_cmdline(raw: &[u8]) -> Option<RofiKind> {
    let mut parts: Vec<Cow<'_, str>> = raw
        .split(|&b| b == 0)
        .map(String::from_utf8_lossy)
        .collect();
    while parts.last().is_some_and(|s| s.is_empty()) {
        parts.pop();
    }

    let first = parts.first()?;
    let basename = Path::new(first.as_ref())
        .file_name()
        .and_then(|n| n.to_str())?;
    if basename != "rofi" {
        return None;
    }

    let rest = parts.get(1..).unwrap_or(&[]);

    // Askpass protection has highest priority.
    if rest
        .iter()
        .any(|arg| arg.as_ref() == "-password" || arg.contains("askpass.rasi"))
    {
        return Some(RofiKind::Askpass);
    }

    for (idx, arg) in rest.iter().enumerate() {
        let mode = if arg.as_ref() == "-show" {
            rest.get(idx + 1).map(AsRef::as_ref)
        } else {
            arg.strip_prefix("-show=")
        };
        match mode {
            Some("drun") => return Some(RofiKind::Drun),
            Some("window") => return Some(RofiKind::Window),
            _ => {}
        }
    }

    if rest.iter().any(|arg| arg.contains("clipboard-grid.rasi")) {
        return Some(RofiKind::ClipboardImages);
    }
    if rest.iter().any(|arg| arg.contains("clipboard.rasi")) {
        return Some(RofiKind::Clipboard);
    }

    Some(RofiKind::Other)
}

/// Close all active non-askpass `rofi` instances owned by the current user.
///
/// Returns `true` if at least one closed instance matched `target` (toggle-off),
/// or `false` if no matching instance was running (waiting up to 300ms for
/// other closed `rofi` instances to exit so Wayland releases its grab).
pub fn toggle_or_close_other_rofi(target: RofiKind) -> bool {
    let my_pid = posix_getpid();
    let my_uid = posix_getuid();

    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };

    let mut killed_pids = Vec::new();
    let mut found_target = false;

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = name.parse::<i32>() else {
            continue;
        };
        if pid <= 0 || pid == my_pid {
            continue;
        }

        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.uid() != my_uid {
            continue;
        }

        let Ok(raw) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let Some(kind) = classify_rofi_cmdline(&raw) else {
            continue;
        };
        if kind == RofiKind::Askpass {
            continue;
        }

        if posix_kill(pid, SIGTERM).is_ok() {
            killed_pids.push(pid);
            if kind == target {
                found_target = true;
            }
        }
    }

    if found_target {
        return true;
    }

    if !killed_pids.is_empty() {
        let step = Duration::from_millis(20);
        let max_wait = Duration::from_millis(300);
        let start = Instant::now();
        while start.elapsed() < max_wait {
            killed_pids.retain(|&pid| posix_kill(pid, 0).is_ok());
            if killed_pids.is_empty() {
                break;
            }
            thread::sleep(step);
        }
    }

    false
}

/// Entry point for `inerium-ctl toggle-rofi <drun|window>`.
pub fn run_toggle_rofi(args: &[String]) -> Result<(), String> {
    if args.len() != 1 {
        return Err("Usage: inerium-ctl toggle-rofi <drun|window>".to_string());
    }
    let Some(mode) = args.first().map(String::as_str) else {
        return Err("Usage: inerium-ctl toggle-rofi <drun|window>".to_string());
    };
    let target = match mode {
        "drun" => RofiKind::Drun,
        "window" => RofiKind::Window,
        _ => return Err("Usage: inerium-ctl toggle-rofi <drun|window>".to_string()),
    };

    if toggle_or_close_other_rofi(target) {
        return Ok(());
    }

    let err = Command::new("rofi").args(["-show", mode]).exec();
    Err(format!("Failed to exec rofi -show {mode}: {err}"))
}

#[cfg(test)]
mod tests {
    use super::{RofiKind, classify_rofi_cmdline};

    #[test]
    fn classify_drun() {
        assert_eq!(
            classify_rofi_cmdline(b"rofi\0-show\0drun\0"),
            Some(RofiKind::Drun)
        );
    }

    #[test]
    fn classify_window_equals_syntax() {
        assert_eq!(
            classify_rofi_cmdline(b"/usr/bin/rofi\0-show=window\0"),
            Some(RofiKind::Window)
        );
    }

    #[test]
    fn classify_askpass() {
        assert_eq!(
            classify_rofi_cmdline(
                b"rofi\0-dmenu\0-password\0-theme\0/home/u/.config/rofi/askpass.rasi\0"
            ),
            Some(RofiKind::Askpass)
        );
    }

    #[test]
    fn classify_clipboard() {
        assert_eq!(
            classify_rofi_cmdline(b"rofi\0-dmenu\0-theme\0/home/u/.config/rofi/clipboard.rasi\0"),
            Some(RofiKind::Clipboard)
        );
    }

    #[test]
    fn classify_clipboard_images() {
        assert_eq!(
            classify_rofi_cmdline(
                b"rofi\0-dmenu\0-theme\0/home/u/.config/rofi/clipboard-grid.rasi\0"
            ),
            Some(RofiKind::ClipboardImages)
        );
    }

    #[test]
    fn classify_other() {
        assert_eq!(
            classify_rofi_cmdline(b"rofi\0-dmenu\0-p\0custom\0"),
            Some(RofiKind::Other)
        );
    }

    #[test]
    fn classify_non_rofi_argv0() {
        assert_eq!(
            classify_rofi_cmdline(b"kitty\0-e\0rofi\0-show\0drun\0"),
            None
        );
    }

    #[test]
    fn classify_empty_buffer() {
        assert_eq!(classify_rofi_cmdline(b""), None);
    }
}
