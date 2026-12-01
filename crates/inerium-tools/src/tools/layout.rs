//! Inerium Dragon — Native Rust Keyboard Layout Watcher for Waybar

use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;

use inerium_i18n::tr;
use crate::format::escape_json;
use crate::ipc::hyprland::{get_socket2, query_json, send_command};
use crate::ipc::{PidRegistry, SelfPipe};
use crate::sys::posix::{posix_poll, PollFd, POLLERR, POLLHUP, POLLIN};

fn keymap_to_code(km: &str) -> String {
    let lower = km.to_ascii_lowercase();
    if lower.contains("russian") || km.contains("RU") {
        return "RU".to_string();
    }
    if lower.contains("english") || km.contains("US") || km.contains("GB") {
        return "EN".to_string();
    }
    if lower.contains("ukrainian") || km.contains("UA") {
        return "UA".to_string();
    }
    if lower.contains("german") || km.contains("DE") {
        return "DE".to_string();
    }
    if lower.contains("french") || km.contains("FR") {
        return "FR".to_string();
    }
    if lower.contains("spanish") || km.contains("ES") {
        return "ES".to_string();
    }
    if lower.contains("polish") || km.contains("PL") {
        return "PL".to_string();
    }
    let letters: String = km
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(2)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if letters.len() == 2 {
        letters
    } else {
        "EN".to_string()
    }
}

fn parse_active_layout_event(ev: &str) -> String {
    let layout_name = ev.split_once(',').map(|(_, l)| l).unwrap_or(ev);
    keymap_to_code(layout_name)
}

fn get_current_layout() -> String {
    if let Ok(val) = query_json::<serde_json::Value>("devices")
        && let Some(keyboards) = val.get("keyboards").and_then(|v| v.as_array())
    {
        let mut fallback_km: Option<&str> = None;
        for kb in keyboards {
            let km = kb.get("active_keymap").and_then(|v| v.as_str()).unwrap_or("");
            if km.is_empty() {
                continue;
            }
            if kb.get("main").and_then(|v| v.as_bool()) == Some(true) {
                return keymap_to_code(km);
            }
            if fallback_km.is_none() {
                fallback_km = Some(km);
            }
        }
        if let Some(km) = fallback_km {
            return keymap_to_code(km);
        }
    }
    "EN".to_string()
}

fn switch_keyboards() {
    let _ = send_command("switchxkblayout all next");
}

fn format_output(layout: &str, waybar: bool) -> String {
    if waybar {
        let long_name = match layout {
            "RU" => tr("Russian (RU)", "Русская (RU)").to_string(),
            "EN" => "English (EN)".to_string(),
            "UA" => tr("Ukrainian (UA)", "Украинская (UA)").to_string(),
            "DE" => tr("German (DE)", "Немецкая (DE)").to_string(),
            "FR" => tr("French (FR)", "Французская (FR)").to_string(),
            "ES" => tr("Spanish (ES)", "Испанская (ES)").to_string(),
            "PL" => tr("Polish (PL)", "Польская (PL)").to_string(),
            other => other.to_string(),
        };
        let tooltip = format!(
            "{}: {}\n{}",
            tr("Keyboard layout", "Раскладка"),
            long_name,
            tr("LMB: Switch", "ЛКМ: Переключить")
        );
        format!(
            "{{\"text\":\"{}\",\"tooltip\":\"{}\",\"class\":\"{}\"}}",
            escape_json(layout),
            escape_json(&tooltip),
            layout.to_lowercase()
        )
    } else {
        layout.to_string()
    }
}

pub fn run(args: &[String]) {
    if args.iter().any(|a| a == "--switch") {
        switch_keyboards();
        println!("{}", get_current_layout());
        return;
    }

    let waybar = args.iter().any(|a| a == "--waybar" || a == "--json");
    let stream_mode = waybar || args.iter().any(|a| a == "--watch" || a == "--stream");

    let mut current = get_current_layout();
    if !stream_mode {
        println!("{}", format_output(&current, waybar));
        std::io::stdout().flush().ok();
        return;
    }

    let reg = PidRegistry::new("layout");
    let _pid_guard = reg.register();
    let self_pipe = match SelfPipe::new() {
        Ok(sp) => sp,
        Err(e) => {
            eprintln!("Failed to setup self-pipe: {e}");
            return;
        }
    };

    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let write_line = |handle: &mut std::io::StdoutLock<'_>, layout: &str| -> bool {
        writeln!(handle, "{}", format_output(layout, waybar)).is_ok() && handle.flush().is_ok()
    };

    if !write_line(&mut handle, &current) {
        return;
    }

    let mut read_buf = Vec::with_capacity(1024);

    'outer: loop {
        if let Some(s2) = get_socket2()
            && let Ok(mut stream) = UnixStream::connect(&s2)
        {
            let sock_fd = stream.as_raw_fd();
            let _ = stream.set_nonblocking(true);
            read_buf.clear();
            let refreshed = get_current_layout();
            if refreshed != current {
                current = refreshed;
                if !write_line(&mut handle, &current) {
                    break 'outer;
                }
            }

            'inner: loop {
                let mut fds = [
                    PollFd {
                        fd: self_pipe.read_fd(),
                        events: POLLIN,
                        revents: 0,
                    },
                    PollFd {
                        fd: sock_fd,
                        events: POLLIN,
                        revents: 0,
                    },
                ];

                match posix_poll(&mut fds, -1) {
                    Ok(n) if n > 0 => {
                        // Check for SIGUSR1 / locale reload
                        if (fds[0].revents & POLLIN) != 0 {
                            self_pipe.drain();
                            inerium_i18n::Lang::reinit();
                            current = get_current_layout();
                            if !write_line(&mut handle, &current) {
                                break 'outer;
                            }
                        }

                        // Check for socket events
                        let rev = fds[1].revents;
                        if (rev & (POLLERR | POLLHUP)) != 0 {
                            break 'inner;
                        }

                        if (rev & POLLIN) != 0 {
                            let mut chunk = [0u8; 512];
                            match stream.read(&mut chunk) {
                                Ok(0) => break 'inner,
                                Ok(bytes_read) => {
                                    read_buf.extend_from_slice(&chunk[..bytes_read]);
                                    while let Some(pos) = read_buf.iter().position(|&b| b == b'\n') {
                                        let line = String::from_utf8_lossy(&read_buf[..pos]);
                                        if let Some(ev) = line.strip_prefix("activelayout>>") {
                                            let new_layout = parse_active_layout_event(ev);
                                            if new_layout != current {
                                                current = new_layout;
                                                if !write_line(&mut handle, &current) {
                                                    break 'outer;
                                                }
                                            }
                                        }
                                        read_buf.drain(..=pos);
                                    }
                                }
                                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                                Err(_) => break 'inner,
                            }
                        }
                    }
                    Ok(_) => continue,
                    Err(e) if e.raw_os_error() == Some(libc::EINTR) => {
                        if self_pipe.drain_if_ready() {
                            inerium_i18n::Lang::reinit();
                            current = get_current_layout();
                            if !write_line(&mut handle, &current) {
                                break 'outer;
                            }
                        }
                    }
                    Err(_) => break 'inner,
                }
            }
        }

        // Wait before reconnecting to Hyprland socket
        if self_pipe.wait_event(2000) {
            inerium_i18n::Lang::reinit();
            current = get_current_layout();
            if !write_line(&mut handle, &current) {
                break 'outer;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_layout_event_ignores_device_name_with_ru() {
        assert_eq!(parse_active_layout_event("custom-RU-keyboard,English (US)"), "EN");
        assert_eq!(parse_active_layout_event("corne-ru,Russian"), "RU");
        assert_eq!(parse_active_layout_event("kbd,Russian (legacy)"), "RU");
        assert_eq!(parse_active_layout_event("kbd,Ukrainian"), "UA");
        assert_eq!(
            parse_active_layout_event("at-translated-set-2-keyboard,English (US, intl., with dead keys)"),
            "EN"
        );
        assert_eq!(parse_active_layout_event("kbd,Russian (phonetic, Winkeys)"), "RU");
    }
}
