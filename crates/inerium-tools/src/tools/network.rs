//! Inerium Dragon — Native Rust Network Provider for Waybar
//! - Instant sysfs checking for Ethernet (eno1) and Wi-Fi (wlp4s0/wl*)
//! - Zero subprocess execution overhead (direct POSIX getifaddrs() system call)
//! - Watch mode: Streams network updates, reacts to SIGUSR1
//! - Tooltip: Rich Pango markup with interface name, IP address, state

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use inerium_i18n::tr;
use inerium_tools::format::{escape_json, escape_pango};
use inerium_tools::ipc::{PidRegistry, SelfPipe};
use inerium_tools::sys::posix::get_interface_ipv4;

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn sorted_net_entries(net_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(net_dir) else {
        return Vec::new();
    };
    let mut items: Vec<_> = entries
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
}

fn is_iface_ap_mode(iface: &str) -> bool {
    if let Ok(out) = Command::new("timeout")
        .env("LC_ALL", "C")
        .args(["1", "iw", "dev", iface, "info"])
        .stdin(Stdio::null())
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| l.trim() == "type AP");
    }
    false
}

fn is_wifi_radio_enabled() -> bool {
    // 1. Check rfkill subsystem: enabled if at least one wlan rfkill is unblocked
    let mut found_wlan_rfkill = false;
    if let Ok(entries) = fs::read_dir("/sys/class/rfkill") {
        let mut rfkill_paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        rfkill_paths.sort();
        for path in rfkill_paths {
            if let Some(t) = read_trimmed(&path.join("type"))
                && t == "wlan"
            {
                found_wlan_rfkill = true;
                let soft = read_trimmed(&path.join("soft")).unwrap_or_default();
                let hard = read_trimmed(&path.join("hard")).unwrap_or_default();
                if soft != "1" && hard != "1" {
                    return true;
                }
            }
        }
    }
    if found_wlan_rfkill {
        return false;
    }

    // 2. Fallback: check wl* interface IFF_UP flag (0x1)
    for (name, path) in sorted_net_entries(Path::new("/sys/class/net")) {
        if (name.starts_with("wl") || path.join("wireless").exists())
            && let Some(flags_str) = read_trimmed(&path.join("flags"))
            && let Ok(flags) = u32::from_str_radix(flags_str.trim_start_matches("0x"), 16)
        {
            return (flags & 0x1) != 0;
        }
    }

    false
}

#[derive(Debug, PartialEq, Eq)]
enum NetState {
    Ethernet(String),
    WifiConnected(String),
    WifiSearching(String),
    WifiDisabled(String),
    Disconnected,
}

fn detect_network_in(
    net_dir: &Path,
    has_ip: &dyn Fn(&str) -> bool,
    is_ap: &dyn Fn(&str) -> bool,
    radio_enabled: &dyn Fn() -> bool,
) -> NetState {
    let entries = sorted_net_entries(net_dir);
    let mut eth_up_with_ip: Option<String> = None;
    let mut eth_up_no_ip: Option<String> = None;

    // 1. Check Ethernet first; return immediately on active IP without calling is_ap()
    for (name, path) in &entries {
        if name.starts_with("en") || name.starts_with("eth") {
            let carrier = read_trimmed(&path.join("carrier")).unwrap_or_default();
            let oper = read_trimmed(&path.join("operstate")).unwrap_or_default();
            if carrier == "1" && oper == "up" {
                if has_ip(name) {
                    if eth_up_with_ip.is_none() {
                        eth_up_with_ip = Some(name.clone());
                    }
                } else if eth_up_no_ip.is_none() {
                    eth_up_no_ip = Some(name.clone());
                }
            }
        }
    }

    if let Some(eth) = eth_up_with_ip {
        return NetState::Ethernet(eth);
    }

    // 2. Check Wi-Fi interfaces (excluding active AP/hotspot interfaces)
    let mut wifi_connected: Option<String> = None;
    let mut wifi_searching: Option<String> = None;
    let mut wifi_client_iface: Option<String> = None;

    for (name, path) in &entries {
        if name.starts_with("wl") || path.join("wireless").exists() {
            let oper = read_trimmed(&path.join("operstate")).unwrap_or_default();
            let carrier = read_trimmed(&path.join("carrier")).unwrap_or_default();
            let link_up = oper == "up" || (oper == "unknown" && carrier == "1");
            if link_up {
                if is_ap(name) {
                    continue;
                }
                if has_ip(name) {
                    if wifi_connected.is_none() {
                        wifi_connected = Some(name.clone());
                    }
                } else if wifi_searching.is_none() {
                    wifi_searching = Some(name.clone());
                }
            }
            if wifi_client_iface.is_none() {
                wifi_client_iface = Some(name.clone());
            }
        }
    }

    if let Some(wifi) = wifi_connected {
        return NetState::WifiConnected(wifi);
    }

    if let Some(eth) = eth_up_no_ip {
        return NetState::Ethernet(eth);
    }

    if let Some(wifi) = wifi_searching {
        return NetState::WifiSearching(wifi);
    }

    if let Some(iface) = wifi_client_iface {
        if radio_enabled() {
            return NetState::WifiSearching(iface);
        } else {
            return NetState::WifiDisabled(iface);
        }
    }

    NetState::Disconnected
}

fn detect_network() -> NetState {
    detect_network_with_ap(&is_iface_ap_mode)
}

fn detect_network_with_ap(is_ap: &dyn Fn(&str) -> bool) -> NetState {
    detect_network_in(
        Path::new("/sys/class/net"),
        &|iface| get_interface_ipv4(iface).is_some(),
        is_ap,
        &is_wifi_radio_enabled,
    )
}

fn format_status_for(state: &NetState) -> &'static str {
    match state {
        NetState::Ethernet(_) => "󰈀 Eth",
        NetState::WifiConnected(_) => "󰤨 WiFi",
        NetState::WifiSearching(_) => "󰤩 WiFi",
        NetState::WifiDisabled(_) | NetState::Disconnected => "󰤭",
    }
}

fn format_status() -> &'static str {
    format_status_for(&detect_network())
}

fn get_ip_address(iface: &str) -> Option<String> {
    get_interface_ipv4(iface)
}

fn format_tooltip_for(state: &NetState) -> String {
    match state {
        NetState::Ethernet(iface) => {
            let ip = get_ip_address(iface).unwrap_or_else(|| tr("Acquiring...", "Получение...").to_string());
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#87a987' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span> <span color='#e6e2cc'>{}</span>\n\
                <span color='#727169'>{}</span>   <span color='#8ba4b0'>{}</span>\n\
                <span color='#727169'>{}</span>     <span color='#87a987'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰈀 Ethernet", "󰈀 Проводная сеть"),
                tr("Interface:", "Интерфейс:"),
                escape_pango(iface),
                tr("IP Address:", "IP-адрес:"),
                ip,
                tr("Status:", "Статус:"),
                tr("Connected", "Подключено"),
                tr("LMB: Networks & Wi-Fi · RMB: Toggle · MMB: Connection Settings", "ЛКМ: Сети и Wi-Fi · ПКМ: Вкл/выкл · СКМ: Настройка соединений")
            )
        }
        NetState::WifiConnected(iface) => {
            let ip = get_ip_address(iface).unwrap_or_else(|| tr("Acquiring...", "Получение...").to_string());
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#7fb4ca' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span> <span color='#e6e2cc'>{}</span>\n\
                <span color='#727169'>{}</span>   <span color='#8ba4b0'>{}</span>\n\
                <span color='#727169'>{}</span>     <span color='#87a987'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰤨 Wireless Network", "󰤨 Беспроводная сеть"),
                tr("Interface:", "Интерфейс:"),
                escape_pango(iface),
                tr("IP Address:", "IP-адрес:"),
                ip,
                tr("Status:", "Статус:"),
                tr("Online", "В сети"),
                tr("LMB: Networks & Wi-Fi · RMB: Toggle · MMB: Connection Settings", "ЛКМ: Сети и Wi-Fi · ПКМ: Вкл/выкл · СКМ: Настройка соединений")
            )
        }
        NetState::WifiSearching(iface) => {
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#e6c384' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span> <span color='#e6e2cc'>{}</span>\n\
                <span color='#727169'>{}</span>     <span color='#e6c384'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰤩 Wireless Network", "󰤩 Беспроводная сеть"),
                tr("Interface:", "Интерфейс:"),
                escape_pango(iface),
                tr("Status:", "Статус:"),
                tr("Searching / Connecting...", "Поиск сетей / Подключение..."),
                tr("LMB: Networks & Wi-Fi · RMB: Toggle · MMB: Connection Settings", "ЛКМ: Сети и Wi-Fi · ПКМ: Вкл/выкл · СКМ: Настройка соединений")
            )
        }
        NetState::WifiDisabled(iface) => {
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#c4746e' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span> <span color='#e6e2cc'>{}</span>\n\
                <span color='#727169'>{}</span>     <span color='#c4746e'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰤭 Wi-Fi Disabled", "󰤭 Wi-Fi выключен"),
                tr("Interface:", "Интерфейс:"),
                escape_pango(iface),
                tr("Status:", "Статус:"),
                tr("Radio off", "Модуль выключен"),
                tr("LMB: Networks & Wi-Fi · RMB: Turn On · MMB: Connection Settings", "ЛКМ: Сети и Wi-Fi · ПКМ: Включить · СКМ: Настройка соединений")
            )
        }
        NetState::Disconnected => {
            format!(
                "<span font_desc='JetBrainsMono Nerd Font 10.5'>\
                <span color='#c4746e' weight='bold'>{}</span>\n\
                <span color='#727169'>{}</span>\n\
                <span color='#727169' size='small'>{}</span>\
                </span>",
                tr("󰤭 Network Disconnected", "󰤭 Сеть отключена"),
                tr("Interfaces inactive", "Интерфейсы не активны"),
                tr("LMB: Networks & Wi-Fi · MMB: Connection Settings", "ЛКМ: Сети и Wi-Fi · СКМ: Настройка соединений")
            )
        }
    }
}

fn format_tooltip() -> String {
    format_tooltip_for(&detect_network())
}

fn format_json_for(state: &NetState) -> String {
    let text = format_status_for(state);
    let tooltip = format_tooltip_for(state);
    let class = match state {
        NetState::Ethernet(_) => "ethernet",
        NetState::WifiConnected(_) => "wifi",
        NetState::WifiSearching(_) => "connecting",
        NetState::WifiDisabled(_) | NetState::Disconnected => "disconnected",
    };
    format!(
        "{{\"text\":\"{}\",\"tooltip\":\"{}\",\"class\":\"{}\"}}",
        escape_json(text),
        escape_json(&tooltip),
        class
    )
}

fn watch_mode(waybar: bool) {
    let reg = PidRegistry::new("network");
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
    let mut last_output = String::new();

    #[derive(PartialEq, Eq)]
    struct ApCacheKey {
        iface: String,
        operstate: String,
        has_ip: bool,
    }
    let ap_cache: std::cell::RefCell<Option<(ApCacheKey, bool, std::time::Instant)>> =
        std::cell::RefCell::new(None);
    const AP_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30);

    loop {
        let state = detect_network_with_ap(&|iface| {
            let operstate = read_trimmed(&PathBuf::from(format!("/sys/class/net/{iface}/operstate")))
                .unwrap_or_default();
            let has_ip = get_interface_ipv4(iface).is_some();
            let key = ApCacheKey {
                iface: iface.to_string(),
                operstate,
                has_ip,
            };
            let now = std::time::Instant::now();
            if let Some((ref cached_key, cached_val, ts)) = *ap_cache.borrow()
                && *cached_key == key
                && now.duration_since(ts) < AP_CACHE_TTL
            {
                return cached_val;
            }
            let val = is_iface_ap_mode(iface);
            *ap_cache.borrow_mut() = Some((key, val, now));
            val
        });
        let timeout_ms = match &state {
            NetState::WifiSearching(_) => 500,
            _ => 3000,
        };

        let current = if waybar {
            format_json_for(&state)
        } else {
            format_status_for(&state).to_string()
        };

        if current != last_output {
            if writeln!(handle, "{}", current).is_err() || handle.flush().is_err() {
                break;
            }
            last_output = current;
        }

        if self_pipe.wait_event(timeout_ms) {
            inerium_i18n::Lang::reinit();
            *ap_cache.borrow_mut() = None;
        }
    }
}

fn notify_desktop(app: &str, icon: &str, summary: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", app, "-i", icon, summary, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn toggle_network() {
    let mut eth_if: Option<String> = None;
    for (name, path) in sorted_net_entries(Path::new("/sys/class/net")) {
        if (name.starts_with("en") || name.starts_with("eth"))
            && read_trimmed(&path.join("carrier")).as_deref() == Some("1")
        {
            eth_if = Some(name);
            break;
        }
    }

    if let Some(iface) = eth_if {
        let is_connected = Command::new("timeout")
            .env("LC_ALL", "C")
            .args(["3", "nmcli", "-t", "-f", "DEVICE,STATE", "dev"])
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| {
                let prefix = format!("{iface}:");
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.strip_prefix(&prefix).is_some_and(|s| s.trim() == "connected"))
            });

        if is_connected {
            let _ = Command::new("timeout")
                .env("LC_ALL", "C")
                .args(["5", "nmcli", "dev", "disconnect", &iface])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let body = inerium_i18n::tr_fmt!(
                "Cable connected, interface {} disconnected",
                "Кабель подключен, интерфейс {} отключен",
                iface
            );
            notify_desktop(
                tr("Network", "Сеть"),
                "network-offline",
                tr("Ethernet Network", "Сеть Ethernet"),
                &body,
            );
        } else {
            let _ = Command::new("timeout")
                .env("LC_ALL", "C")
                .args(["5", "nmcli", "dev", "connect", &iface])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let body = inerium_i18n::tr_fmt!(
                "Interface {} connected",
                "Интерфейс {} подключен",
                iface
            );
            notify_desktop(
                tr("Network", "Сеть"),
                "network-transmit-receive",
                tr("Ethernet Network", "Сеть Ethernet"),
                &body,
            );
        }
    } else {
        let wifi_enabled = Command::new("timeout")
            .env("LC_ALL", "C")
            .args(["3", "nmcli", "radio", "wifi"])
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "enabled");

        if wifi_enabled {
            let _ = Command::new("timeout")
                .env("LC_ALL", "C")
                .args(["5", "nmcli", "radio", "wifi", "off"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            notify_desktop(
                tr("Network", "Сеть"),
                "network-wireless-offline",
                tr("Wireless Network", "Беспроводная сеть"),
                tr("Wi-Fi radio disabled", "Wi-Fi модуль выключен"),
            );
        } else {
            let _ = Command::new("timeout")
                .env("LC_ALL", "C")
                .args(["5", "nmcli", "radio", "wifi", "on"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            notify_desktop(
                tr("Network", "Сеть"),
                "network-wireless-signal-excellent",
                tr("Wireless Network", "Беспроводная сеть"),
                tr("Wi-Fi radio enabled, scanning...", "Wi-Fi модуль включен, поиск сетей..."),
            );
        }
    }

    let _ = inerium_tools::bar::send_bar_command("refresh network");
}

pub fn run(args: &[String]) {
    if args.iter().any(|a| a == "--toggle") {
        toggle_network();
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
    fn test_sorted_interfaces_and_wifi_searching_without_ip() {
        let dir = std::env::temp_dir().join(format!("inerium-tools-net-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("wlan1/wireless")).unwrap();
        fs::write(dir.join("wlan1/operstate"), "up\n").unwrap();
        fs::create_dir_all(dir.join("wlan0/wireless")).unwrap();
        fs::write(dir.join("wlan0/operstate"), "up\n").unwrap();

        // 1. Both up, neither has IP -> WifiSearching("wlan0") (deterministic sort)
        let state_no_ip = detect_network_in(&dir, &|_| false, &|_| false, &|| true);
        assert_eq!(state_no_ip, NetState::WifiSearching("wlan0".to_string()));

        // 2. wlan0 is AP mode, wlan1 has no IP -> WifiSearching("wlan1") (no false WifiConnected)
        let state_ap = detect_network_in(&dir, &|i| i == "wlan0", &|i| i == "wlan0", &|| true);
        assert_eq!(state_ap, NetState::WifiSearching("wlan1".to_string()));

        // 3. wlan0 has IP and is managed -> WifiConnected("wlan0")
        let state_ip = detect_network_in(&dir, &|i| i == "wlan0", &|_| false, &|| true);
        assert_eq!(state_ip, NetState::WifiConnected("wlan0".to_string()));

        // 4. Single AP-mode Wi-Fi interface without Ethernet -> Disconnected (no 500ms WifiSearching loop)
        let dir_ap = std::env::temp_dir().join(format!("inerium-tools-net-ap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir_ap);
        fs::create_dir_all(dir_ap.join("wlan0/wireless")).unwrap();
        fs::write(dir_ap.join("wlan0/operstate"), "up\n").unwrap();
        let state_only_ap = detect_network_in(&dir_ap, &|_| true, &|_| true, &|| true);
        assert_eq!(state_only_ap, NetState::Disconnected);

        // 5. Ethernet with IP returns Ethernet immediately without calling is_ap()
        fs::create_dir_all(dir_ap.join("eno1")).unwrap();
        fs::write(dir_ap.join("eno1/carrier"), "1\n").unwrap();
        fs::write(dir_ap.join("eno1/operstate"), "up\n").unwrap();
        let ap_called = std::cell::Cell::new(false);
        let state_eth = detect_network_in(
            &dir_ap,
            &|i| i == "eno1",
            &|_| {
                ap_called.set(true);
                false
            },
            &|| true,
        );
        assert_eq!(state_eth, NetState::Ethernet("eno1".to_string()));
        assert!(!ap_called.get());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir_ap);
    }
}
