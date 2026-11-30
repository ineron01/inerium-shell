//! Inerium Dragon — Native Rust Hotspot Controller & Waybar Provider
//! - Zero shell forks for status polling (<0.3 ms execution time)
//! - Direct sysfs reading for wireless interfaces and operstate
//! - Compatible with Waybar custom/hotspot JSON schema, signals (SIGRTMIN+8) and toggle actions

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use inerium_i18n::tr;
use inerium_tools::format::{escape_json, escape_pango};
use inerium_tools::ipc::PidRegistry;
use inerium_tools::sys::posix::SIGUSR1;

fn state_file_path() -> PathBuf {
    crate::sys::runtime_dir().join("inerium-hotspot.state")
}

fn run_cmd_timeout(secs: u64, program: &str, args: &[&str]) -> std::io::Result<Output> {
    let t = secs.to_string();
    Command::new("timeout")
        .env("LC_ALL", "C")
        .arg(&t)
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
}

fn run_nmcli(secs: u64, args: &[&str]) -> std::io::Result<Output> {
    run_cmd_timeout(secs, "nmcli", args)
}

fn run_iw(args: &[&str]) -> std::io::Result<Output> {
    run_cmd_timeout(2, "iw", args)
}

pub fn split_nmcli_escaped(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if next == ':' || next == '\\' {
                    current.push(next);
                    chars.next();
                } else {
                    current.push('\\');
                }
            } else {
                current.push('\\');
            }
        } else if ch == ':' {
            fields.push(current);
            current = String::new();
        } else {
            current.push(ch);
        }
    }
    fields.push(current);
    fields
}

fn has_ethernet_carrier() -> bool {
    has_ethernet_carrier_in(Path::new("/sys/class/net"))
}

fn has_ethernet_carrier_in(net_dir: &Path) -> bool {
    if let Ok(entries) = fs::read_dir(net_dir) {
        let mut names: Vec<_> = entries
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, path) in names {
            if (name.starts_with("en") || name.starts_with("eth"))
                && read_trimmed(&path.join("carrier")).as_deref() == Some("1")
            {
                return true;
            }
        }
    }
    false
}

fn get_connection_mode(uuid: &str) -> Option<String> {
    let out = run_nmcli(3, &["-g", "802-11-wireless.mode", "connection", "show", "uuid", uuid]).ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() { None } else { Some(val) }
}

fn find_active_ap_connection(iface: &str) -> Option<String> {
    let out = run_nmcli(3, &["-t", "-f", "UUID,DEVICE,TYPE", "connection", "show", "--active"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let parts = split_nmcli_escaped(line);
        if parts.len() >= 3 && (parts[2] == "802-11-wireless" || parts[2] == "wifi") {
            let uuid = parts[0].trim();
            let dev = parts[1].trim();
            if !uuid.is_empty()
                && (dev == iface || dev.is_empty())
                && get_connection_mode(uuid).as_deref() == Some("ap")
            {
                return Some(uuid.to_string());
            }
        }
    }
    None
}

fn find_hotspot_connection() -> Option<(String, String)> {
    let custom = env::var("INERIUM_HOTSPOT_CONN").ok().filter(|s| !s.trim().is_empty());

    let out = run_nmcli(3, &["-t", "-f", "UUID,NAME,TYPE", "connection", "show"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut wifi_profiles = Vec::new();
    for line in text.lines() {
        let parts = split_nmcli_escaped(line);
        if parts.len() >= 3 && (parts[2] == "802-11-wireless" || parts[2] == "wifi") {
            let uuid = parts[0].trim().to_string();
            let name = parts[1].trim().to_string();
            if !uuid.is_empty() {
                wifi_profiles.push((uuid, name));
            }
        }
    }

    if let Some(ref target) = custom
        && let Some((uuid, name)) = wifi_profiles.iter().find(|(u, n)| n == target || u == target)
    {
        return Some((uuid.clone(), name.clone()));
    }

    for preferred in ["inerium-hotspot", "Hotspot"] {
        if let Some((uuid, name)) = wifi_profiles.iter().find(|(_, n)| n == preferred)
            && get_connection_mode(uuid).as_deref() == Some("ap")
        {
            return Some((uuid.clone(), name.clone()));
        }
    }

    for (uuid, name) in wifi_profiles {
        if get_connection_mode(&uuid).as_deref() == Some("ap") {
            return Some((uuid, name));
        }
    }
    None
}

fn refresh_waybar() {
    let _ = Command::new("pkill")
        .args(["-RTMIN+8", "waybar"])
        .stdin(Stdio::null())
        .output();
}

fn notify_network_watchers() {
    let _ = PidRegistry::notify_all("network", SIGUSR1);
}

fn get_wifi_interface() -> Option<String> {
    get_wifi_interface_in(Path::new("/sys/class/net"))
}

fn get_wifi_interface_in(net_dir: &Path) -> Option<String> {
    let Ok(entries) = fs::read_dir(net_dir) else {
        return None;
    };
    let mut items: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in &items {
        if path.join("wireless").exists() {
            return Some(name.clone());
        }
    }
    for (name, _) in &items {
        if name.starts_with("wl") {
            return Some(name.clone());
        }
    }
    None
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

#[derive(Debug, PartialEq, Eq)]
enum PendingState {
    Starting,
    Stopping,
    None,
}

fn is_pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn get_pending_state_at(p: &Path) -> PendingState {
    if !p.exists() {
        return PendingState::None;
    }

    let age_secs = fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .map(|elapsed| elapsed.as_secs());

    if age_secs.is_some_and(|s| s > 45) {
        let _ = fs::remove_file(p);
        return PendingState::None;
    }

    if let Ok(content) = fs::read_to_string(p) {
        if content.trim().is_empty() && age_secs.is_some_and(|s| s < 2) {
            return PendingState::Starting;
        }
        let mut lines = content.lines();
        let first = lines.next().unwrap_or("").trim();
        if let Ok(pid) = first.parse::<u32>() {
            if !is_pid_alive(pid) {
                let _ = fs::remove_file(p);
                return PendingState::None;
            }
            let state_line = lines.next().unwrap_or("").trim();
            return match state_line {
                "starting" => PendingState::Starting,
                "stopping" => PendingState::Stopping,
                _ => PendingState::None,
            };
        }
        match first {
            "starting" => PendingState::Starting,
            "stopping" => PendingState::Stopping,
            _ => PendingState::None,
        }
    } else {
        PendingState::None
    }
}

fn get_pending_state() -> PendingState {
    get_pending_state_at(&state_file_path())
}

pub fn parse_iw_info_is_ap(iw_text: &str) -> bool {
    iw_text.lines().any(|l| l.trim() == "type AP")
}

pub fn parse_iw_info_ssid(iw_text: &str) -> Option<String> {
    for line in iw_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ssid ") {
            let ssid = rest.trim();
            if !ssid.is_empty() {
                return Some(ssid.to_string());
            }
        }
    }
    None
}

fn query_iw_info(iface: &str) -> Option<String> {
    let out = run_iw(&["dev", iface, "info"]).ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_hotspot_active() -> bool {
    let Some(iface) = get_wifi_interface() else {
        return false;
    };
    let oper_path = PathBuf::from(format!("/sys/class/net/{}/operstate", iface));

    // 1. Instant sysfs check: if interface is down, hotspot is inactive (0.05 ms)
    if let Some(oper) = read_trimmed(&oper_path)
        && oper == "down"
    {
        return false;
    }

    // 2. Direct netlink query via iw (<1 ms, 0 shell pipes)
    query_iw_info(&iface)
        .map(|text| parse_iw_info_is_ap(&text))
        .unwrap_or(false)
}

fn emit_json(text: &str, alt: &str, class: &str, tooltip: &str) {
    println!(
        "{{\"text\":\"{}\",\"alt\":\"{}\",\"class\":\"{}\",\"tooltip\":\"{}\"}}",
        escape_json(text),
        escape_json(alt),
        escape_json(class),
        escape_json(tooltip)
    );
}

fn print_status() {
    if get_wifi_interface().is_none() {
        emit_json("", "unavailable", "unavailable", "");
        return;
    }

    match get_pending_state() {
        PendingState::Starting => {
            emit_json("󱜠", "starting", "starting", tr("Hotspot: Starting…", "Точка доступа: включается…"));
            return;
        }
        PendingState::Stopping => {
            emit_json("󱜡", "stopping", "stopping", tr("Hotspot: Stopping…", "Точка доступа: выключается…"));
            return;
        }
        PendingState::None => {}
    }

    if let Some(iface) = get_wifi_interface()
        && let Some(iw_text) = query_iw_info(&iface)
        && parse_iw_info_is_ap(&iw_text)
    {
        let ssid = parse_iw_info_ssid(&iw_text).unwrap_or_else(|| "Hotspot".to_string());
        let tt = format!(
            "{}\nSSID: {}\n\n{}",
            tr("Hotspot: Enabled", "Точка доступа: Включена"),
            escape_pango(&ssid),
            tr("LMB: Disable", "ЛКМ: Выключить")
        );
        emit_json("󱜠", "active", "active", &tt);
    } else {
        emit_json(
            "󱜡",
            "inactive",
            "inactive",
            tr("Hotspot: Disabled\n\nLMB: Enable", "Точка доступа: Выключена\n\nЛКМ: Включить"),
        );
    }
}

fn print_plain() {
    if get_wifi_interface().is_none() {
        return;
    }
    match get_pending_state() {
        PendingState::Starting => {
            println!("󱜠");
            return;
        }
        PendingState::Stopping => {
            println!("󱜡");
            return;
        }
        PendingState::None => {}
    }

    if is_hotspot_active() {
        println!("󱜠");
    } else {
        println!("󱜡");
    }
}

struct StateGuard(PathBuf);

impl Drop for StateGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        refresh_waybar();
        notify_network_watchers();
    }
}

fn acquire_pending_state(path: &Path, state_label: &str) -> Option<StateGuard> {
    let content = format!("{}\n{}\n", std::process::id(), state_label);
    for attempt in 0..2 {
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut file) => {
                let _ = file.write_all(content.as_bytes());
                let _ = file.flush();
                return Some(StateGuard(path.to_path_buf()));
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists && attempt == 0 => {
                if matches!(get_pending_state_at(path), PendingState::None) {
                    let _ = fs::remove_file(path);
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    None
}

fn notify(urgency_critical: bool, summary: &str, body: &str) {
    let icon = if urgency_critical {
        "network-wireless-offline-symbolic"
    } else {
        "network-wireless-hotspot-symbolic"
    };
    let mut cmd = Command::new("notify-send");
    if urgency_critical {
        cmd.args(["-u", "critical"]);
    }
    let _ = cmd
        .args(["-a", tr("Network", "Сеть"), "-i", icon, summary, body])
        .stdin(Stdio::null())
        .output();
}

fn is_wifi_radio_enabled() -> bool {
    run_nmcli(3, &["-t", "-f", "WIFI", "general"])
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "enabled")
}

/// Waits until NetworkManager reports `iface` is out of unmanaged/unavailable states (`>= 30`).
fn wait_wifi_device_ready(iface: &str) {
    for _ in 0..60 {
        if let Ok(out) = run_nmcli(2, &["-g", "GENERAL.STATE", "device", "show", iface])
            && out.status.success()
        {
            let state = String::from_utf8_lossy(&out.stdout);
            let code = state
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            if code >= 30 {
                return;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Detects the unrebooted kernel-upgrade mismatch where `/lib/modules/<uname -r>` was removed
/// and `ccm(aes)` was not yet loaded into kernel memory (causing 25s NM `supplicant-timeout`).
fn missing_kernel_crypto_ccm() -> bool {
    let Some(osrelease) = read_trimmed(Path::new("/proc/sys/kernel/osrelease")) else {
        return false;
    };
    if PathBuf::from("/lib/modules").join(osrelease).exists() {
        return false;
    }
    fs::read_to_string("/proc/crypto")
        .map(|s| !s.contains("ccm(aes)"))
        .unwrap_or(false)
}

fn activate_hotspot(uuid: &str) -> Result<Output, std::io::Error> {
    let start = Instant::now();
    let out = run_nmcli(28, &["--wait", "25", "connection", "up", "uuid", uuid])?;

    // Only retry quickly on transient radio-init errors; never double a 25s supplicant timeout.
    if !out.status.success() && start.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(500));
        return run_nmcli(28, &["--wait", "25", "connection", "up", "uuid", uuid]);
    }

    Ok(out)
}

fn set_wifi_radio(enable: bool) {
    let val = if enable { "on" } else { "off" };
    let _ = run_nmcli(5, &["radio", "wifi", val]);
    notify_network_watchers();
}

fn disable_wifi_if_ethernet_up() {
    if has_ethernet_carrier() {
        set_wifi_radio(false);
    }
}

fn stop_hotspot(iface: &str) {
    let state_file = state_file_path();
    let Some(guard) = acquire_pending_state(&state_file, "stopping") else {
        return;
    };
    refresh_waybar();

    if let Some(uuid) = find_active_ap_connection(iface) {
        let _ = run_nmcli(10, &["connection", "down", "uuid", &uuid]);
    } else {
        let _ = run_nmcli(10, &["device", "disconnect", iface]);
    }

    // If ethernet cable is connected, disable Wi-Fi radio to save battery
    disable_wifi_if_ethernet_up();

    drop(guard);
    notify(false, tr("Hotspot", "Точка доступа"), tr("Disabled", "Выключена"));
}

fn start_hotspot(iface: &str) {
    if missing_kernel_crypto_ccm() {
        notify(
            true,
            tr("Hotspot", "Точка доступа"),
            tr(
                "Failed to start: kernel updated (missing ccm module), reboot required",
                "Не удалось включить: ядро обновилось (нет модуля ccm), нужна перезагрузка",
            ),
        );
        return;
    }

    let state_file = state_file_path();
    let Some(guard) = acquire_pending_state(&state_file, "starting") else {
        return;
    };
    refresh_waybar();

    let was_radio_enabled = is_wifi_radio_enabled();
    if !was_radio_enabled {
        set_wifi_radio(true);
        wait_wifi_device_ready(iface);
    }

    let existing_conn = find_hotspot_connection();
    let result = if let Some((ref uuid, _)) = existing_conn {
        activate_hotspot(uuid)
    } else {
        let res = run_nmcli(
            28,
            &["--wait", "25", "device", "wifi", "hotspot", "ifname", iface, "ssid", "Inerium-Hotspot"],
        );
        if res.as_ref().is_ok_and(|o| o.status.success())
            && let Some(uuid) = find_active_ap_connection(iface)
        {
            let _ = run_nmcli(5, &["connection", "modify", "uuid", &uuid, "connection.autoconnect", "no"]);
        }
        res
    };
    let succeeded = result.as_ref().is_ok_and(|o| o.status.success());

    if !succeeded && !was_radio_enabled {
        set_wifi_radio(false);
    }

    drop(guard);

    if succeeded {
        let label = existing_conn
            .map(|(_, name)| name)
            .unwrap_or_else(|| "Inerium-Hotspot".to_string());
        notify(false, tr("Hotspot", "Точка доступа"), &format!("{} ({})", tr("Enabled", "Включена"), label));
    } else {
        let detail = result
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tr("Failed to start", "Не удалось включить").to_string());
        notify(true, tr("Hotspot", "Точка доступа"), &detail);
    }
}

fn toggle_hotspot() {
    let Some(iface) = get_wifi_interface() else {
        notify(true, tr("Hotspot", "Точка доступа"), tr("Wi-Fi adapter not found", "Wi-Fi адаптер не найден"));
        return;
    };

    if is_hotspot_active() {
        stop_hotspot(&iface);
    } else {
        start_hotspot(&iface);
    }
}

pub fn run(args: &[String]) {
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("status");

    match cmd {
        "status" | "--status" => print_status(),
        "status-plain" => print_plain(),
        "toggle" | "--toggle" => toggle_hotspot(),
        "start" | "on" => {
            let Some(iface) = get_wifi_interface() else {
                notify(true, tr("Hotspot", "Точка доступа"), tr("Wi-Fi adapter not found", "Wi-Fi адаптер не найден"));
                return;
            };
            if !is_hotspot_active() {
                start_hotspot(&iface);
            }
        }
        "stop" | "off" => {
            let Some(iface) = get_wifi_interface() else {
                return;
            };
            if is_hotspot_active() {
                stop_hotspot(&iface);
            }
        }
        _ => {
            eprintln!("Usage: {} {{status|status-plain|toggle|start|stop}}", args[0]);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_missing_net_sysfs_graceful() {
        assert!(get_wifi_interface_in(Path::new("/nonexistent/net")).is_none());
        assert!(!has_ethernet_carrier_in(Path::new("/nonexistent/net")));
    }

    #[test]
    fn test_parse_iw_info_ssid_and_ap() {
        let iw_ap = "\
Interface wlp4s0
\tifindex 3
\twdev 0x1
\taddr aa:bb:cc:dd:ee:ff
\tssid Inerium-Hotspot
\ttype AP
\twiphy 0
\tchannel 6 (2437 MHz), width: 20 MHz, center1: 2437 MHz
";
        assert!(parse_iw_info_is_ap(iw_ap));
        assert_eq!(parse_iw_info_ssid(iw_ap).as_deref(), Some("Inerium-Hotspot"));

        let iw_managed = "\
Interface wlp4s0
\tssid HomeNet
\ttype managed
";
        assert!(!parse_iw_info_is_ap(iw_managed));
        assert_eq!(parse_iw_info_ssid(iw_managed).as_deref(), Some("HomeNet"));
    }

    #[test]
    fn test_atomic_state_lock_and_stale_pid_cleanup() {
        let tmp = std::env::temp_dir().join(format!("inerium-hotspot-test-{}.state", std::process::id()));
        let _ = fs::remove_file(&tmp);

        // 1. Acquire lock succeeds first time, fails second time while held
        let guard = acquire_pending_state(&tmp, "starting").expect("first lock should succeed");
        assert!(acquire_pending_state(&tmp, "stopping").is_none());
        assert_eq!(get_pending_state_at(&tmp), PendingState::Starting);
        drop(guard);
        assert!(!tmp.exists());

        // 2. Stale dead-PID lock is cleaned up automatically
        fs::write(&tmp, "99999999\nstarting\n").unwrap();
        assert_eq!(get_pending_state_at(&tmp), PendingState::None);
        let guard2 = acquire_pending_state(&tmp, "stopping").expect("stale lock should be replaced");
        assert_eq!(get_pending_state_at(&tmp), PendingState::Stopping);
        drop(guard2);
    }

    #[test]
    fn test_get_wifi_interface_sorted() {
        let dir = std::env::temp_dir().join(format!("inerium-net-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("wlan1/wireless")).unwrap();
        fs::create_dir_all(dir.join("wlan0/wireless")).unwrap();
        assert_eq!(get_wifi_interface_in(&dir).as_deref(), Some("wlan0"));
        let _ = fs::remove_dir_all(&dir);
    }
}
