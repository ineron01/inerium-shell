use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use inerium_tools::bar::BarPosition;

const IPC_READ_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const POPUP_IO_TIMEOUT: Duration = Duration::from_millis(300);
const POPUP_RETRY_DELAY: Duration = Duration::from_millis(100);
const POPUP_MAX_RETRIES: usize = 20;

/// Commands accepted by the `inerium-bar.sock` Unix domain socket server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarIpcCommand {
    ReloadBar,
    ReloadTheme,
    ReloadAppearance,
    ReloadLocale,
    Hide(Option<String>),
    Show(Option<String>),
    Toggle(Option<String>),
    Signal(String),
    Refresh(String),
}

/// Parses a single-line IPC command received over `inerium-bar.sock`.
pub fn parse_bar_ipc_command(line: &str) -> Option<BarIpcCommand> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((cmd, arg)) = trimmed.split_once(char::is_whitespace) {
        let arg = arg.trim();
        if arg.is_empty() {
            return None;
        }
        match cmd {
            "signal" => Some(BarIpcCommand::Signal(arg.to_string())),
            "refresh" => Some(BarIpcCommand::Refresh(arg.to_string())),
            "hide" if !arg.chars().any(char::is_whitespace) => {
                Some(BarIpcCommand::Hide(Some(arg.to_string())))
            }
            "show" if !arg.chars().any(char::is_whitespace) => {
                Some(BarIpcCommand::Show(Some(arg.to_string())))
            }
            "toggle" if !arg.chars().any(char::is_whitespace) => {
                Some(BarIpcCommand::Toggle(Some(arg.to_string())))
            }
            _ => None,
        }
    } else if let Some((cmd, target)) = trimmed.split_once(':') {
        let output = target.trim();
        if output.is_empty() {
            return None;
        }
        match cmd {
            "hide" => Some(BarIpcCommand::Hide(Some(output.to_string()))),
            "show" => Some(BarIpcCommand::Show(Some(output.to_string()))),
            "toggle" => Some(BarIpcCommand::Toggle(Some(output.to_string()))),
            _ => None,
        }
    } else {
        match trimmed {
            "reload-bar" => Some(BarIpcCommand::ReloadBar),
            "reload-theme" => Some(BarIpcCommand::ReloadTheme),
            "reload-appearance" => Some(BarIpcCommand::ReloadAppearance),
            "reload-locale" => Some(BarIpcCommand::ReloadLocale),
            "hide" => Some(BarIpcCommand::Hide(None)),
            "show" => Some(BarIpcCommand::Show(None)),
            "toggle" => Some(BarIpcCommand::Toggle(None)),
            _ => None,
        }
    }
}

/// Single-threaded Unix domain socket server for `inerium-bar` IPC commands.
pub struct BarIpcServer {
    sock_path: PathBuf,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl BarIpcServer {
    /// Starts listening on `inerium_tools::bar::bar_sock_path()` in a background thread.
    pub fn start(tx: async_channel::Sender<BarIpcCommand>) -> Option<Self> {
        let sock_path = inerium_tools::bar::bar_sock_path();
        if let Some(parent) = sock_path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&sock_path);

        let listener = UnixListener::bind(&sock_path).ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);

        let handle = std::thread::spawn(move || {
            for stream_res in listener.incoming() {
                if stop_thread.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream_res else {
                    continue;
                };
                if stop_thread.load(Ordering::SeqCst) {
                    break;
                }

                let _ = stream.set_read_timeout(Some(IPC_READ_WRITE_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IPC_READ_WRITE_TIMEOUT));

                let mut line = String::new();
                let read_ok = {
                    let mut reader = BufReader::new(&stream);
                    reader.read_line(&mut line).is_ok()
                };

                if read_ok && !line.is_empty() {
                    let reply: &[u8] = if let Some(cmd) = parse_bar_ipc_command(&line) {
                        if tx.send_blocking(cmd).is_ok() {
                            b"OK\n"
                        } else {
                            b"ERR\n"
                        }
                    } else {
                        b"ERR\n"
                    };
                    let _ = stream.write_all(reply);
                }
            }
        });

        Some(Self {
            sock_path,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for BarIpcServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);

        // Wake the blocking `accept()` call with a short dummy connection.
        if let Ok(stream) = UnixStream::connect(&self.sock_path) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
        }

        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.sock_path);
    }
}

/// Anchor coordinate along the bar axis for positioning popups.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupCoord {
    X(i32),
    Y(i32),
}

/// Formats a single-line command for `inerium-popups.sock`.
///
/// Omits `--monitor` when `monitor` is empty or contains whitespace.
pub fn format_popup_command(
    view: &str,
    coord: Option<PopupCoord>,
    monitor: Option<&str>,
    edge: BarPosition,
) -> String {
    let mut parts = vec![view.trim().to_string()];
    match coord {
        Some(PopupCoord::X(x_pos)) => parts.push(format!("--x {x_pos}")),
        Some(PopupCoord::Y(y_pos)) => parts.push(format!("--y {y_pos}")),
        None => {}
    }
    if let Some(mon) = monitor.map(str::trim)
        && !mon.is_empty()
        && !mon.chars().any(char::is_whitespace)
    {
        parts.push(format!("--monitor {mon}"));
    }
    let edge_str = match edge {
        BarPosition::Top => "top",
        BarPosition::Bottom => "bottom",
        BarPosition::Left => "left",
        BarPosition::Right => "right",
    };
    parts.push(format!("--edge {edge_str}"));
    parts.join(" ")
}

fn try_send_popup_line(sock_path: &Path, payload: &[u8]) -> bool {
    let Ok(mut stream) = UnixStream::connect(sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(POPUP_IO_TIMEOUT));
    let _ = stream.set_read_timeout(Some(POPUP_IO_TIMEOUT));
    if stream.write_all(payload).is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    let _ = stream.read(&mut buf);
    true
}

/// Sends an anchored popup command to `$XDG_RUNTIME_DIR/inerium-popups.sock` off the GTK main thread.
///
/// If the socket is unavailable, starts `inerium-popups.service` and retries up to 20 times.
#[allow(dead_code)]
pub fn send_popup_command_anchored_async(
    view: &str,
    coord: Option<PopupCoord>,
    monitor: Option<&str>,
    edge: BarPosition,
) {
    let cmd = format_popup_command(view, coord, monitor, edge);
    if cmd.trim().is_empty() || cmd.contains(['\n', '\r']) {
        return;
    }

    std::thread::spawn(move || {
        let sock_path = inerium_tools::sys::runtime_dir().join("inerium-popups.sock");
        let payload = format!("{cmd}\n");
        if try_send_popup_line(&sock_path, payload.as_bytes()) {
            return;
        }

        let _ = Command::new("systemctl")
            .args(["--user", "start", "inerium-popups.service"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        for _ in 0..POPUP_MAX_RETRIES {
            std::thread::sleep(POPUP_RETRY_DELAY);
            if try_send_popup_line(&sock_path, payload.as_bytes()) {
                return;
            }
        }
    });
}

/// Sends a popup command with an optional horizontal X anchor off the GTK main thread.
#[allow(dead_code)]
pub fn send_popup_command_async(
    view: &str,
    x: Option<i32>,
    monitor: Option<&str>,
    edge: BarPosition,
) {
    send_popup_command_anchored_async(view, x.map(PopupCoord::X), monitor, edge);
}

/// Executes a shell command via `sh -c` in a background thread without blocking GTK or leaving zombies.
#[allow(dead_code)]
pub fn spawn_shell_action(cmd: &str) {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    let owned = trimmed.to_string();
    std::thread::spawn(move || {
        if let Ok(mut child) = Command::new("sh")
            .args(["-c", &owned])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = child.wait();
        }
    });
}

/// Sends a desktop error notification via `notify-send` in a background thread.
pub fn notify_bar_error(summary: &str, body: &str) {
    let summary = summary.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        if let Ok(mut child) = Command::new("notify-send")
            .args([
                "-a",
                "Inerium Bar",
                "-u",
                "normal",
                "-i",
                "dialog-warning",
                &summary,
                &body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = child.wait();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_commands_and_whitespace() {
        assert_eq!(
            parse_bar_ipc_command("reload-bar"),
            Some(BarIpcCommand::ReloadBar)
        );
        assert_eq!(
            parse_bar_ipc_command("  reload-theme \n"),
            Some(BarIpcCommand::ReloadTheme)
        );
        assert_eq!(
            parse_bar_ipc_command("  reload-appearance \n"),
            Some(BarIpcCommand::ReloadAppearance)
        );
        assert_eq!(
            parse_bar_ipc_command("\treload-locale\r\n"),
            Some(BarIpcCommand::ReloadLocale)
        );
        assert_eq!(
            parse_bar_ipc_command("signal custom-1"),
            Some(BarIpcCommand::Signal("custom-1".to_string()))
        );
        assert_eq!(
            parse_bar_ipc_command("  signal   my_sig  \n"),
            Some(BarIpcCommand::Signal("my_sig".to_string()))
        );
        assert_eq!(
            parse_bar_ipc_command("refresh weather"),
            Some(BarIpcCommand::Refresh("weather".to_string()))
        );
        assert_eq!(
            parse_bar_ipc_command("refresh   cpu-temp  "),
            Some(BarIpcCommand::Refresh("cpu-temp".to_string()))
        );
        assert_eq!(parse_bar_ipc_command("hide"), Some(BarIpcCommand::Hide(None)));
        assert_eq!(parse_bar_ipc_command("show"), Some(BarIpcCommand::Show(None)));
        assert_eq!(
            parse_bar_ipc_command("toggle"),
            Some(BarIpcCommand::Toggle(None))
        );
        assert_eq!(
            parse_bar_ipc_command("hide:eDP-2"),
            Some(BarIpcCommand::Hide(Some("eDP-2".to_string())))
        );
        assert_eq!(
            parse_bar_ipc_command("show:HDMI-A-1"),
            Some(BarIpcCommand::Show(Some("HDMI-A-1".to_string())))
        );
        assert_eq!(
            parse_bar_ipc_command("toggle:DP-1"),
            Some(BarIpcCommand::Toggle(Some("DP-1".to_string())))
        );
    }

    #[test]
    fn parse_rejects_empty_args_and_unknown_commands() {
        assert_eq!(parse_bar_ipc_command(""), None);
        assert_eq!(parse_bar_ipc_command("   \n"), None);
        assert_eq!(parse_bar_ipc_command("signal"), None);
        assert_eq!(parse_bar_ipc_command("signal   "), None);
        assert_eq!(parse_bar_ipc_command("refresh"), None);
        assert_eq!(parse_bar_ipc_command("refresh \t "), None);
        assert_eq!(parse_bar_ipc_command("hide:"), None);
        assert_eq!(parse_bar_ipc_command("show:  "), None);
        assert_eq!(parse_bar_ipc_command("toggle:"), None);
        assert_eq!(parse_bar_ipc_command("reload-bar extra"), None);
        assert_eq!(parse_bar_ipc_command("unknown-cmd"), None);
    }

    #[test]
    fn format_popup_command_variants() {
        assert_eq!(
            format_popup_command(
                "calendar",
                Some(PopupCoord::X(640)),
                Some("eDP-2"),
                BarPosition::Top
            ),
            "calendar --x 640 --monitor eDP-2 --edge top"
        );
        assert_eq!(
            format_popup_command("control-center", None, None, BarPosition::Bottom),
            "control-center --edge bottom"
        );
        assert_eq!(
            format_popup_command(
                "audio",
                Some(PopupCoord::X(120)),
                Some(""),
                BarPosition::Top
            ),
            "audio --x 120 --edge top"
        );
        assert_eq!(
            format_popup_command(
                "audio",
                Some(PopupCoord::X(120)),
                Some("HDMI A 1"),
                BarPosition::Bottom
            ),
            "audio --x 120 --edge bottom"
        );
        assert_eq!(
            format_popup_command("  network ", None, Some(" DP-1 "), BarPosition::Top),
            "network --monitor DP-1 --edge top"
        );
        assert_eq!(
            format_popup_command(
                "audio",
                Some(PopupCoord::Y(420)),
                Some("eDP-2"),
                BarPosition::Left
            ),
            "audio --y 420 --monitor eDP-2 --edge left"
        );
        assert_eq!(
            format_popup_command(
                "bluetooth",
                Some(PopupCoord::Y(180)),
                Some("DP-1"),
                BarPosition::Right
            ),
            "bluetooth --y 180 --monitor DP-1 --edge right"
        );
    }
}
