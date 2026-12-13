use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn try_send(sock_path: &Path, msg: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));

    if stream.write_all(msg.as_bytes()).is_ok() {
        let mut buf = [0u8; 16];
        let _ = stream.read(&mut buf);
        return true;
    }
    false
}

/// Send a command string to the `inerium-popups.sock` daemon, starting the
/// systemd user service on demand if the socket is not yet listening.
pub fn send_popup_command(cmd: &str) -> Result<(), String> {
    let sock_path = crate::sys::runtime_dir().join("inerium-popups.sock");
    let msg = format!("{cmd}\n");

    if try_send(&sock_path, &msg) {
        return Ok(());
    }

    // Fallback: start daemon via systemd and retry connection
    let _ = Command::new("systemctl")
        .args(["--user", "start", "inerium-popups.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        if try_send(&sock_path, &msg) {
            return Ok(());
        }
    }

    Err(format!("failed to connect to {}", sock_path.display()))
}

pub fn run(args: &[String]) {
    let popup_args: &[String] = args.get(1..).unwrap_or(&[]);
    if popup_args.is_empty() {
        eprintln!("Usage: inerium-popup <popup_name> [args...]");
        std::process::exit(1);
    }

    if let Err(e) = send_popup_command(&popup_args.join(" ")) {
        eprintln!("inerium-popup: {e}");
        std::process::exit(1);
    }
}
