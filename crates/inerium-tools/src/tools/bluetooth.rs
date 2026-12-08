//! Inerium Dragon — Native Rust Bluetooth Provider for Waybar
//! - Fast sysfs & rfkill checking
//! - Watch mode: Streams bluetooth status, reacts to SIGUSR1
//! - Tooltip: Rich Pango markup with adapter status and connected devices

use std::fs;
use std::io::{self, Write};
use std::os::unix::io::IntoRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use inerium_i18n::tr;
use inerium_tools::format::{escape_json, escape_pango};
use inerium_tools::ipc::{PidRegistry, SelfPipe};
use inerium_tools::sys::posix::{posix_poll, PollFd, POLLERR, POLLHUP, POLLIN};

#[derive(Debug, PartialEq, Eq)]
enum BtState {
    NoAdapter,
    PoweredOff,
    PoweredOnNoDev,
    Connected(Vec<String>),
}

fn has_bluetooth() -> bool {
    fs::read_dir("/sys/class/bluetooth")
        .map(|mut rd| rd.next().is_some())
        .unwrap_or(false)
}

fn is_rfkill_unblocked() -> bool {
    let mut found_bt = false;
    let mut any_unblocked = false;
    if let Ok(entries) = fs::read_dir("/sys/class/rfkill") {
        for entry in entries.flatten() {
            let tpath = entry.path().join("type");
            if let Ok(t) = fs::read_to_string(&tpath)
                && t.trim() == "bluetooth"
            {
                found_bt = true;
                let spath = entry.path().join("state");
                if let Ok(s) = fs::read_to_string(&spath)
                    && s.trim() != "0"
                {
                    any_unblocked = true;
                }
            }
        }
    }
    if found_bt { any_unblocked } else { true }
}

fn parse_connected_devices_str(text: &str) -> Vec<String> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[0] == "Device" {
            devices.push(parts[2..].join(" "));
        }
    }
    devices
}

fn get_bt_state() -> BtState {
    if !has_bluetooth() {
        return BtState::NoAdapter;
    }

    if !is_rfkill_unblocked() {
        return BtState::PoweredOff;
    }

    // Check if controller is powered
    let is_powered = Command::new("timeout")
        .env("LC_ALL", "C.UTF-8")
        .args(["2", "bluetoothctl", "show"])
        .stdin(Stdio::null())
        .output()
        .map(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Powered: yes"))
        .unwrap_or(false);

    if !is_powered {
        return BtState::PoweredOff;
    }

    // Check connected devices
    if let Ok(output) = Command::new("timeout")
        .env("LC_ALL", "C.UTF-8")
        .args(["2", "bluetoothctl", "devices", "Connected"])
        .stdin(Stdio::null())
        .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        let devices = parse_connected_devices_str(&text);
        if !devices.is_empty() {
            return BtState::Connected(devices);
        }
    }

    BtState::PoweredOnNoDev
}

fn short_device_name(name: &str) -> String {
    if name.chars().count() > 12 {
        format!("{}…", name.chars().take(11).collect::<String>())
    } else {
        name.to_string()
    }
}

fn format_status() -> String {
    match get_bt_state() {
        BtState::NoAdapter => String::new(),
        BtState::PoweredOff => "󰂲".to_string(),
        BtState::PoweredOnNoDev => "󰂯".to_string(),
        BtState::Connected(devices) => {
            let short = short_device_name(&devices[0]);
            if devices.len() > 1 {
                format!("󰂱 {} +{}", short, devices.len() - 1)
            } else {
                format!("󰂱 {}", short)
            }
        }
    }
}

fn format_tooltip_for(state: &BtState) -> String {
    match state {
        BtState::NoAdapter => String::new(),
        BtState::PoweredOff => {
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#c4746e' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰂲 Bluetooth is disabled", "󰂲 Bluetooth выключен"),
                tr("Adapter is turned off", "Адаптер отключен"),
                tr("LMB: Devices · RMB: Toggle · MMB: Bluetooth Manager", "ЛКМ: Устройства · ПКМ: Вкл/выкл · СКМ: Диспетчер Bluetooth")
            )
        }
        BtState::PoweredOnNoDev => {
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#8ba4b0' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰂯 Bluetooth active", "󰂯 Bluetooth активен"),
                tr("No connected devices", "Нет подключенных устройств"),
                tr("LMB: Devices · RMB: Toggle · MMB: Bluetooth Manager", "ЛКМ: Устройства · ПКМ: Вкл/выкл · СКМ: Диспетчер Bluetooth")
            )
        }
        BtState::Connected(devices) => {
            let dev_block = if devices.len() == 1 {
                format!(
                    "<span color='#727169'>{}</span> <span color='#e6e2cc'>{}</span>",
                    tr("Device:", "Устройство:"),
                    escape_pango(&devices[0])
                )
            } else {
                let list = devices
                    .iter()
                    .map(|d| format!("• {}", escape_pango(d)))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!(
                    "<span color='#727169'>{}</span>\n<span color='#e6e2cc'>{}</span>",
                    tr("Devices:", "Устройства:"),
                    list
                )
            };
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#7fb4ca' weight='bold'>{}</span>\n\
                {}\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰂱 Connected", "󰂱 Подключено"),
                dev_block,
                tr("LMB: Devices · RMB: Toggle · MMB: Bluetooth Manager", "ЛКМ: Устройства · ПКМ: Вкл/выкл · СКМ: Диспетчер Bluetooth")
            )
        }
    }
}

fn format_tooltip() -> String {
    format_tooltip_for(&get_bt_state())
}

fn format_json_for(state: &BtState) -> String {
    let (class, text) = match state {
        BtState::NoAdapter => {
            return "{\"text\":\"\",\"tooltip\":\"\",\"class\":\"none\"}".to_string();
        }
        BtState::PoweredOff => ("off", "󰂲".to_string()),
        BtState::PoweredOnNoDev => ("on", "󰂯".to_string()),
        BtState::Connected(devices) => {
            let short = devices
                .first()
                .map(|d| short_device_name(d))
                .unwrap_or_default();
            let label = if devices.len() > 1 {
                format!("󰂱 {} +{}", escape_pango(&short), devices.len() - 1)
            } else {
                format!("󰂱 {}", escape_pango(&short))
            };
            ("connected", label)
        }
    };
    let tooltip = format_tooltip_for(state);
    format!(
        "{{\"text\":\"{}\",\"tooltip\":\"{}\",\"class\":\"{}\"}}",
        escape_json(&text),
        escape_json(&tooltip),
        class
    )
}

fn format_json() -> String {
    let state = get_bt_state();
    format_json_for(&state)
}

struct DbusMonitorGuard {
    child: Child,
    fd: i32,
}

impl Drop for DbusMonitorGuard {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.fd);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_dbus_monitor() -> Option<DbusMonitorGuard> {
    let mut cmd = Command::new("dbus-monitor");
    cmd.args([
        "--system",
        "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',arg0='org.bluez.Adapter1'",
        "type='signal',sender='org.bluez',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',arg0='org.bluez.Device1'",
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.bluez'",
    ]);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }

    match cmd.spawn() {
        Ok(mut child) => {
            if let Some(stdout) = child.stdout.take() {
                let fd = stdout.into_raw_fd();
                unsafe {
                    let flags = libc::fcntl(fd, libc::F_GETFL, 0);
                    libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
                Some(DbusMonitorGuard { child, fd })
            } else {
                let _ = child.kill();
                let _ = child.wait();
                None
            }
        }
        Err(_) => None,
    }
}

fn drain_fd(fd: i32) -> bool {
    let mut buf = [0u8; 1024];
    loop {
        let ret = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if ret == 0 {
            return true;
        }
        if ret < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return false;
        }
    }
}

fn watch_mode(waybar: bool) {
    let reg = PidRegistry::new("bluetooth");
    let _pid_guard = reg.register();

    let self_pipe = match SelfPipe::new() {
        Ok(sp) => sp,
        Err(e) => {
            eprintln!("Failed to setup self-pipe: {e}");
            return;
        }
    };

    let stdout = io::stdout();
    let mut handle = stdout.lock();
    let mut dbus_proc: Option<DbusMonitorGuard> = if has_bluetooth() {
        spawn_dbus_monitor()
    } else {
        None
    };
    let mut last_output = String::new();

    loop {
        let current = if waybar { format_json() } else { format_status() };
        if current != last_output {
            if writeln!(handle, "{}", current).is_err() || handle.flush().is_err() {
                break;
            }
            last_output = current;
        }

        let mut fds = Vec::with_capacity(2);
        fds.push(PollFd {
            fd: self_pipe.read_fd(),
            events: POLLIN,
            revents: 0,
        });

        let dbus_fd_opt = dbus_proc.as_ref().map(|g| g.fd);
        if let Some(fd) = dbus_fd_opt {
            fds.push(PollFd {
                fd,
                events: POLLIN,
                revents: 0,
            });
        }

        let timeout_ms = if dbus_proc.is_some() { 15000 } else { 5000 };
        match posix_poll(&mut fds, timeout_ms) {
            Ok(n) if n > 0 => {
                // Check self_pipe for SIGUSR1 / Lang reinit
                if (fds[0].revents & POLLIN) != 0 {
                    self_pipe.drain();
                    inerium_i18n::Lang::reinit();
                }

                // Check dbus-monitor fd
                if fds.len() > 1 {
                    let rev = fds[1].revents;
                    if (rev & (POLLERR | POLLHUP)) != 0 {
                        // Monitor process exited or closed (Drop cleans up child and fd)
                        dbus_proc.take();
                    } else if (rev & POLLIN) != 0
                        && let Some(guard) = dbus_proc.as_ref()
                    {
                        let fd_val = guard.fd;
                        let eof = drain_fd(fd_val) || {
                            // Debounce 150ms to coalesce burst of DBus signals
                            std::thread::sleep(Duration::from_millis(150));
                            drain_fd(fd_val)
                        };
                        if eof {
                            dbus_proc.take();
                        }
                    }
                }
            }
            Ok(_) => {
                // Heartbeat timeout: if bluetooth is present and dbus_proc died, attempt respawn
                if dbus_proc.is_none() && has_bluetooth() {
                    dbus_proc = spawn_dbus_monitor();
                }
            }
            Err(e) if e.raw_os_error() == Some(libc::EINTR) => {
                if self_pipe.drain_if_ready() {
                    inerium_i18n::Lang::reinit();
                }
                continue;
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn is_controller_powered() -> bool {
    Command::new("timeout")
        .env("LC_ALL", "C")
        .args(["2", "bluetoothctl", "show"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Powered: yes"))
}

fn toggle_bluetooth() {
    if !has_bluetooth() {
        return;
    }
    let notify = |icon: &str, body: &str| {
        let _ = Command::new("notify-send")
            .args(["-a", "Bluetooth", "-i", icon, "Bluetooth", body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    };

    if is_controller_powered() {
        let _ = Command::new("timeout")
            .env("LC_ALL", "C")
            .args(["3", "bluetoothctl", "power", "off"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        notify(
            "bluetooth-disabled",
            tr("Bluetooth adapter powered off", "Модуль Bluetooth выключен"),
        );
    } else {
        let _ = Command::new("rfkill")
            .args(["unblock", "bluetooth"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        for _ in 0..10 {
            if is_controller_powered() {
                break;
            }
            let _ = Command::new("timeout")
                .env("LC_ALL", "C")
                .args(["2", "bluetoothctl", "power", "on"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            std::thread::sleep(Duration::from_millis(100));
        }

        notify(
            "bluetooth-active",
            tr("Bluetooth adapter powered on", "Модуль Bluetooth включен"),
        );
    }

    let _ = inerium_tools::bar::send_bar_command("refresh bluetooth");
}

pub fn run(args: &[String]) {
    if args.iter().any(|a| a == "--toggle") {
        toggle_bluetooth();
        return;
    }
    if args.iter().any(|a| a == "--tooltip") {
        println!("{}", format_tooltip());
        return;
    }
    if args.iter().any(|a| a == "--waybar") {
        watch_mode(true);
        return;
    }
    if args.iter().any(|a| a == "--watch") {
        let waybar = args.iter().any(|a| a == "--json" || a == "--waybar");
        watch_mode(waybar);
        return;
    }

    println!("{}", format_status());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_tooltip_escaping() {
        let state = BtState::Connected(vec!["Device <A & B> \"Pro\" 'Special'".to_string()]);
        let tt = format_tooltip_for(&state);
        assert!(tt.contains("&lt;A &amp; B&gt; &quot;Pro&quot; &apos;Special&apos;"));
    }

    #[test]
    fn test_format_json_escaping() {
        let state = BtState::Connected(vec!["A & <B>".to_string()]);
        let json = format_json_for(&state);
        assert!(json.contains("A &amp; &lt;B&gt;"));
    }

    #[test]
    fn test_parse_connected_devices_ignores_errors_and_collects_all() {
        assert!(parse_connected_devices_str("No default controller available\n").is_empty());
        let multi = "Device AA:BB:CC:DD:EE:01 Sony WH-1000XM5\nDevice 11:22:33:44:55:66 Logitech MX Master\n";
        let devs = parse_connected_devices_str(multi);
        assert_eq!(devs, vec!["Sony WH-1000XM5", "Logitech MX Master"]);

        let state = BtState::Connected(devs);
        let json = format_json_for(&state);
        assert!(json.contains("+1"));
        let tt = format_tooltip_for(&state);
        assert!(tt.contains("Sony WH-1000XM5"));
        assert!(tt.contains("Logitech MX Master"));
    }
}
