#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

static PASSWD_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn run_cmd_timeout(timeout_secs: u64, program: &str, args: &[&str]) -> std::io::Result<Output> {
    let secs = timeout_secs.to_string();
    Command::new("timeout")
        .env("LC_ALL", "C")
        .arg(&secs)
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
}

pub fn run_nmcli(timeout_secs: u64, args: &[&str]) -> std::io::Result<Output> {
    run_cmd_timeout(timeout_secs, "nmcli", args)
}

pub fn run_iw(args: &[&str]) -> std::io::Result<Output> {
    run_cmd_timeout(2, "iw", args)
}

pub struct PasswdFileGuard {
    path: PathBuf,
}

impl PasswdFileGuard {
    #[allow(dead_code)]
    pub fn create(key: &str, secret: &str) -> Result<Self, String> {
        Self::create_entries(&[(key, secret)])
    }

    pub fn create_entries(entries: &[(&str, &str)]) -> Result<Self, String> {
        if entries.is_empty() {
            return Err("Credential entries must not be empty".to_string());
        }
        let mut content = String::new();
        for &(key, secret) in entries {
            if key.is_empty() {
                return Err("Credential key must not be empty".to_string());
            }
            if key.contains('\n') || key.contains('\r') {
                return Err("Credential key must not contain newline characters".to_string());
            }
            if secret.contains('\n') || secret.contains('\r') {
                return Err("Password must not contain newline characters".to_string());
            }
            content.push_str(key);
            content.push(':');
            content.push_str(secret);
            content.push('\n');
        }
        let base_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let seq = PASSWD_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = base_dir.join(format!("inerium-nm-pw-{pid}-{seq}.tmp"));

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("Failed to create temporary credential file: {e}"))?;

        if let Err(e) = file.write_all(content.as_bytes()) {
            let _ = fs::remove_file(&path);
            return Err(format!("Failed to write temporary credential file: {e}"));
        }
        let _ = file.flush();
        Ok(Self { path })
    }

    pub fn path_str(&self) -> &str {
        self.path.to_str().unwrap_or("")
    }
}

impl Drop for PasswdFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn has_wifi_device_in(net_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(net_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().join("wireless").exists() || name.starts_with("wl") {
            return true;
        }
    }
    false
}

pub fn has_wifi_device() -> bool {
    has_wifi_device_in(Path::new("/sys/class/net"))
}

pub fn list_wifi_interfaces_in(net_dir: &Path) -> Vec<String> {
    let mut ifaces = Vec::new();
    if let Ok(entries) = fs::read_dir(net_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().join("wireless").exists() || name.starts_with("wl") {
                ifaces.push(name);
            }
        }
    }
    ifaces.sort();
    ifaces
}

pub fn list_wifi_interfaces() -> Vec<String> {
    list_wifi_interfaces_in(Path::new("/sys/class/net"))
}

pub fn is_wifi_enabled() -> bool {
    if !has_wifi_device() {
        return false;
    }
    if let Ok(output) = run_nmcli(3, &["radio", "wifi"])
        && output.status.success()
    {
        return String::from_utf8_lossy(&output.stdout).trim() == "enabled";
    }
    false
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

pub fn parse_wifi_connection_meta(raw: &str) -> (bool, Option<String>) {
    let mut lines = raw.lines();
    let mode = lines.next().unwrap_or("").trim();
    let ssid_raw = lines.next().unwrap_or("").trim_end_matches('\r');
    let is_ap = mode == "ap";
    let ssid = if ssid_raw.is_empty() {
        None
    } else {
        Some(ssid_raw.to_string())
    };
    (is_ap, ssid)
}

pub fn get_wifi_connection_meta(uuid: &str) -> (bool, Option<String>) {
    let Ok(out) = run_nmcli(
        3,
        &[
            "-g",
            "802-11-wireless.mode,802-11-wireless.ssid",
            "connection",
            "show",
            "uuid",
            uuid,
        ],
    ) else {
        return (false, None);
    };
    if !out.status.success() {
        return (false, None);
    }
    parse_wifi_connection_meta(&String::from_utf8_lossy(&out.stdout))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiConnStatus {
    pub active_ssid: Option<String>,
    pub connecting_ssid: Option<String>,
}

pub fn get_wifi_connection_status() -> WifiConnStatus {
    let mut active = None;
    let mut connecting = None;
    if let Ok(out) = run_nmcli(3, &["-t", "-f", "UUID,TYPE,STATE,NAME", "connection", "show", "--active"])
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let parts = split_nmcli_escaped(line);
            if let [uuid, kind, state, fallback_name, ..] = parts.as_slice()
                && (kind == "802-11-wireless" || kind == "wifi")
            {
                let uuid = uuid.trim();
                let state = state.trim();
                let fallback_name = fallback_name.trim();
                if uuid.is_empty() {
                    continue;
                }
                let (is_ap, real_ssid) = get_wifi_connection_meta(uuid);
                if is_ap {
                    continue;
                }
                let ssid = real_ssid.unwrap_or_else(|| fallback_name.to_string());
                if !ssid.is_empty() {
                    if state == "activated" {
                        active = Some(ssid);
                    } else if state == "activating" {
                        connecting = Some(ssid);
                    }
                }
            }
        }
    }
    WifiConnStatus {
        active_ssid: active,
        connecting_ssid: connecting,
    }
}

pub fn get_active_wifi_ssid() -> Option<String> {
    get_wifi_connection_status().active_ssid
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NetworkConnectivity {
    Full,
    Portal,
    Limited,
    #[default]
    Unknown,
}

impl NetworkConnectivity {
    fn from_nmcli(raw: &str) -> Self {
        match raw.trim() {
            "full" => Self::Full,
            "portal" => Self::Portal,
            "limited" => Self::Limited,
            _ => Self::Unknown,
        }
    }

    pub fn needs_portal_login(self) -> bool {
        matches!(self, Self::Portal | Self::Limited)
    }
}

fn has_tcp_internet_reachability() -> bool {
    const PROBES: [([u8; 4], u16); 3] = [
        ([1, 1, 1, 1], 443),
        ([8, 8, 8, 8], 53),
        ([77, 88, 8, 8], 443),
    ];
    let timeout = Duration::from_millis(1200);
    PROBES.iter().any(|&(ip, port)| {
        let addr = SocketAddr::from((ip, port));
        TcpStream::connect_timeout(&addr, timeout).is_ok()
    })
}

pub fn get_network_connectivity() -> NetworkConnectivity {
    if let Ok(out) = run_nmcli(3, &["-t", "-f", "CONNECTIVITY", "general"])
        && out.status.success()
    {
        let conn = NetworkConnectivity::from_nmcli(&String::from_utf8_lossy(&out.stdout));
        if conn == NetworkConnectivity::Limited && has_tcp_internet_reachability() {
            return NetworkConnectivity::Full;
        }
        return conn;
    }
    NetworkConnectivity::Unknown
}

pub fn refresh_network_connectivity() -> NetworkConnectivity {
    if let Ok(out) = run_nmcli(5, &["networking", "connectivity", "check"])
        && out.status.success()
    {
        let conn = NetworkConnectivity::from_nmcli(&String::from_utf8_lossy(&out.stdout));
        if conn == NetworkConnectivity::Limited && has_tcp_internet_reachability() {
            return NetworkConnectivity::Full;
        }
        return conn;
    }
    get_network_connectivity()
}

pub fn open_captive_portal() {
    let mut cmd = Command::new("xdg-open");
    cmd.arg("http://detectportal.firefox.com/canonical.html")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = super::spawn_reaped(cmd);
}

pub fn notify_network_changed() {
    let _ = inerium_tools::bar::send_bar_command("refresh network");
}

pub fn set_wifi_enabled_sync(enable: bool) {
    let val = if enable { "on" } else { "off" };
    let _ = run_nmcli(5, &["radio", "wifi", val]);
    notify_network_changed();
}

pub fn toggle_wifi(enable: bool) {
    thread::spawn(move || {
        set_wifi_enabled_sync(enable);
    });
}

pub fn is_wifi_device_ready() -> bool {
    if let Ok(out) = run_nmcli(3, &["-t", "-f", "TYPE,STATE", "dev", "status"])
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let parts = split_nmcli_escaped(line);
            if let [kind, state, ..] = parts.as_slice()
                && kind == "wifi"
            {
                let state = state.trim();
                if state != "unavailable" && state != "unmanaged" {
                    return true;
                }
            }
        }
    }
    false
}

pub fn wait_for_wifi_ready(timeout: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        if is_wifi_device_ready() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    is_wifi_device_ready()
}

pub fn is_hotspot_active() -> bool {
    // 1. Check AP mode via iw (1 ms) on sorted Wi-Fi interfaces
    for iface in list_wifi_interfaces() {
        if let Ok(out) = run_iw(&["dev", &iface, "info"])
            && out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("type AP")
        {
            return true;
        }
    }

    // 2. Fallback: check active Wi-Fi connection mode == ap via nmcli
    if let Ok(out) = run_nmcli(3, &["-t", "-f", "UUID,TYPE", "connection", "show", "--active"])
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let parts = split_nmcli_escaped(line);
            if let [uuid, kind, ..] = parts.as_slice()
                && (kind == "802-11-wireless" || kind == "wifi")
            {
                let uuid = uuid.trim();
                if !uuid.is_empty() && get_wifi_connection_meta(uuid).0 {
                    return true;
                }
            }
        }
    }

    false
}

pub fn has_bluetooth() -> bool {
    fs::read_dir("/sys/class/bluetooth")
        .map(|mut rd| rd.next().is_some())
        .unwrap_or(false)
}

pub fn is_bluetooth_rfkill_unblocked() -> bool {
    if !has_bluetooth() {
        return false;
    }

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

pub fn is_bluetooth_enabled() -> bool {
    if !is_bluetooth_rfkill_unblocked() {
        return false;
    }

    // Check bluetoothctl show with external timeout
    if let Ok(output) = Command::new("timeout")
        .args(["2", "bluetoothctl", "show"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
    {
        return String::from_utf8_lossy(&output.stdout).contains("Powered: yes");
    }
    false
}

pub fn wait_for_bluetooth_ready(timeout: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        if is_bluetooth_enabled() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    is_bluetooth_enabled()
}

pub fn set_bluetooth_enabled_sync(enable: bool) {
    if enable {
        let _ = Command::new("timeout")
            .args(["2", "rfkill", "unblock", "bluetooth"])
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output();
        for _ in 0..10 {
            if let Ok(out) = Command::new("timeout")
                .args(["2", "bluetoothctl", "show"])
                .env("LC_ALL", "C.UTF-8")
                .stdin(Stdio::null())
                .output()
                && String::from_utf8_lossy(&out.stdout).contains("Powered: yes")
            {
                break;
            }
            let _ = Command::new("timeout")
                .args(["2", "bluetoothctl", "power", "on"])
                .env("LC_ALL", "C.UTF-8")
                .stdin(Stdio::null())
                .output();
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    } else {
        let _ = Command::new("timeout")
            .args(["2", "bluetoothctl", "power", "off"])
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output();
    }
    let _ = inerium_tools::bar::send_bar_command("refresh bluetooth");
}

pub fn toggle_bluetooth(enable: bool) {
    thread::spawn(move || {
        set_bluetooth_enabled_sync(enable);
    });
}

#[derive(Clone, Debug, Default)]
pub struct ActiveWifiDetails {
    pub ip: String,
    pub gateway: String,
    pub band: String,
    pub freq_mhz: u32,
    pub signal_dbm: i32,
}

pub fn parse_active_wifi_details(iw_text: &str, nm_text: &str) -> Option<ActiveWifiDetails> {
    if !iw_text.contains("Connected to") {
        return None;
    }

    let mut freq_mhz = 0;
    let mut signal_dbm = 0;

    for line in iw_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("freq:") {
            let f_str = rest.trim();
            if let Some(f_val) = f_str.split('.').next().and_then(|s| s.parse::<u32>().ok()) {
                freq_mhz = f_val;
            }
        } else if let Some(rest) = trimmed.strip_prefix("signal:") {
            let s_str = rest.trim();
            if let Some(s_val) = s_str.split_whitespace().next().and_then(|s| s.parse::<i32>().ok()) {
                signal_dbm = s_val;
            }
        }
    }

    let band = if freq_mhz >= 5900 {
        "6 GHz".to_string()
    } else if freq_mhz >= 4900 {
        "5 GHz".to_string()
    } else if freq_mhz > 0 {
        "2.4 GHz".to_string()
    } else {
        String::new()
    };

    let mut ip = String::new();
    let mut ip6 = String::new();
    let mut gateway = String::new();

    for line in nm_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("IP4.ADDRESS") {
            if let Some((_, val)) = trimmed.split_once(':') {
                let clean_ip = val.split('/').next().unwrap_or(val).trim();
                if !clean_ip.is_empty() && ip.is_empty() {
                    ip = clean_ip.to_string();
                }
            }
        } else if trimmed.starts_with("IP6.ADDRESS") {
            if let Some((_, val)) = trimmed.split_once(':') {
                let clean_ip6 = val.split('/').next().unwrap_or(val).trim();
                if !clean_ip6.is_empty() && !clean_ip6.starts_with("fe80:") && ip6.is_empty() {
                    ip6 = clean_ip6.to_string();
                }
            }
        } else if let Some(val) = trimmed.strip_prefix("IP4.GATEWAY:") {
            let clean_gw = val.trim();
            if !clean_gw.is_empty() {
                gateway = clean_gw.to_string();
            }
        }
    }
    if ip.is_empty() && !ip6.is_empty() {
        ip = ip6;
    }

    Some(ActiveWifiDetails {
        ip,
        gateway,
        band,
        freq_mhz,
        signal_dbm,
    })
}

pub fn get_active_wifi_details_for(
    hotspot_active: bool,
    active_ssid: Option<&str>,
) -> Option<ActiveWifiDetails> {
    if hotspot_active || active_ssid.is_none() {
        return None;
    }

    let ifaces = list_wifi_interfaces();
    let up_iface = ifaces.iter().find(|name| {
        fs::read_to_string(Path::new("/sys/class/net").join(name).join("operstate"))
            .map(|s| s.trim() == "up")
            .unwrap_or(false)
    });
    let iface = up_iface.or_else(|| ifaces.first())?;

    let out = run_iw(&["dev", iface, "link"]).ok()?;
    let iw_text = String::from_utf8_lossy(&out.stdout);

    let nm_text = run_nmcli(3, &["-t", "-f", "IP4.ADDRESS,IP4.GATEWAY,IP6.ADDRESS", "dev", "show", iface])
        .map(|nm_out| String::from_utf8_lossy(&nm_out.stdout).into_owned())
        .unwrap_or_default();

    parse_active_wifi_details(&iw_text, &nm_text)
}

#[allow(dead_code)]
pub fn get_active_wifi_details() -> Option<ActiveWifiDetails> {
    let hotspot = is_hotspot_active();
    let active_ssid = get_active_wifi_ssid();
    get_active_wifi_details_for(hotspot, active_ssid.as_deref())
}

pub fn set_connection_autoconnect(uuid: &str, enable: bool) -> bool {
    let val = if enable { "yes" } else { "no" };
    run_nmcli(5, &["connection", "modify", "uuid", uuid, "connection.autoconnect", val])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn delete_connection(uuid: &str) -> bool {
    run_nmcli(5, &["connection", "delete", "uuid", uuid])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn get_bluetooth_device_meta(mac: &str) -> (bool, Option<u8>, Option<String>) {
    let mut trusted = false;
    let mut battery = None;
    let mut icon = None;

    if let Ok(out) = Command::new("timeout")
        .args(["2", "bluetoothctl", "info", mac])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("Trusted:") {
                trusted = trimmed.contains("yes");
            } else if let Some(rest) = trimmed.strip_prefix("Icon:") {
                let val = rest.trim();
                if !val.is_empty() {
                    icon = Some(val.to_string());
                }
            } else if trimmed.starts_with("Battery Percentage:") {
                if let Some((_, rest)) = trimmed.split_once('(')
                    && let Some((num_str, _)) = rest.split_once(')')
                    && let Ok(pct) = num_str.trim().parse::<u8>()
                {
                    battery = Some(pct);
                } else if let Some(rest) = trimmed.strip_prefix("Battery Percentage:") {
                    let cleaned = rest.trim().trim_end_matches('%');
                    if let Ok(pct) = cleaned.parse::<u8>() {
                        battery = Some(pct);
                    }
                }
            }
        }
    }

    (trusted, battery, icon)
}

pub fn set_bluetooth_trusted(mac: &str, trust: bool) -> bool {
    let cmd = if trust { "trust" } else { "untrust" };
    Command::new("timeout")
        .args(["2", "bluetoothctl", cmd, mac])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn remove_bluetooth_device(mac: &str) -> bool {
    Command::new("timeout")
        .args(["2", "bluetoothctl", "remove", mac])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn find_wifi_connection_uuid_by_ssid(ssid: &str) -> Option<String> {
    let out = run_nmcli(3, &["-t", "-f", "UUID,TYPE,NAME", "connection", "show"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut name_fallback = None;
    for line in text.lines() {
        let parts = split_nmcli_escaped(line);
        if let [uuid, kind, name, ..] = parts.as_slice()
            && (kind == "802-11-wireless" || kind == "wifi")
        {
            let uuid = uuid.trim();
            let name = name.trim();
            if uuid.is_empty() {
                continue;
            }
            let (is_ap, real_ssid) = get_wifi_connection_meta(uuid);
            if is_ap {
                continue;
            }
            if let Some(real_ssid) = real_ssid {
                if real_ssid == ssid {
                    return Some(uuid.to_string());
                }
            } else if name == ssid && name_fallback.is_none() {
                name_fallback = Some(uuid.to_string());
            }
        }
    }
    name_fallback
}

fn extract_uuid_from_nmcli_add(stdout: &str) -> Option<String> {
    for part in stdout.split('(') {
        if let Some((candidate, _)) = part.split_once(')') {
            let c = candidate.trim();
            if c.len() == 36 && c.chars().filter(|&ch| ch == '-').count() == 4 {
                return Some(c.to_string());
            }
        }
    }
    None
}

pub fn clean_nmcli_error(raw: &str) -> String {
    let mut cleaned_lines = Vec::new();
    for line in raw.lines() {
        let without_hint = match line.split_once("Hint:") {
            Some((before, _)) if before.is_empty() || before.ends_with(char::is_whitespace) => {
                before
            }
            _ => line,
        };
        let normalized = without_hint.split_whitespace().collect::<Vec<_>>().join(" ");
        if !normalized.is_empty() {
            cleaned_lines.push(normalized);
        }
    }
    cleaned_lines.join("\n")
}

fn nmcli_error_message(out: &Output) -> String {
    let err_msg = clean_nmcli_error(&String::from_utf8_lossy(&out.stderr));
    if err_msg.is_empty() {
        clean_nmcli_error(&String::from_utf8_lossy(&out.stdout))
    } else {
        err_msg
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EapMethod {
    #[default]
    PeapMschapv2,
    TtlsPap,
    TtlsMschapv2,
}

impl EapMethod {
    pub fn eap_str(&self) -> &'static str {
        match self {
            Self::PeapMschapv2 => "peap",
            Self::TtlsPap | Self::TtlsMschapv2 => "ttls",
        }
    }

    pub fn phase2_auth_str(&self) -> &'static str {
        match self {
            Self::PeapMschapv2 | Self::TtlsMschapv2 => "mschapv2",
            Self::TtlsPap => "pap",
        }
    }
}

fn push_enterprise_common_args(
    args: &mut Vec<String>,
    identity: &str,
    anonymous_identity: Option<&str>,
    eap: EapMethod,
    no_ca_cert: bool,
    clear_empty_anon: bool,
) {
    args.extend([
        "wifi-sec.key-mgmt".to_string(),
        "wpa-eap".to_string(),
        "802-1x.eap".to_string(),
        eap.eap_str().to_string(),
        "802-1x.phase2-auth".to_string(),
        eap.phase2_auth_str().to_string(),
        "802-1x.identity".to_string(),
        identity.to_string(),
        "802-1x.password-flags".to_string(),
        "0".to_string(),
    ]);
    let trimmed_anon = anonymous_identity.map(str::trim).filter(|s| !s.is_empty());
    if let Some(anon) = trimmed_anon {
        args.push("802-1x.anonymous-identity".to_string());
        args.push(anon.to_string());
    } else if clear_empty_anon {
        args.push("802-1x.anonymous-identity".to_string());
        args.push(String::new());
    }
    if no_ca_cert {
        args.push("802-1x.ca-cert".to_string());
        args.push(String::new());
        args.push("802-1x.system-ca-certs".to_string());
        args.push("no".to_string());
    } else {
        args.push("802-1x.system-ca-certs".to_string());
        args.push("yes".to_string());
    }
}

pub fn build_enterprise_modify_args(
    uuid: &str,
    identity: &str,
    anonymous_identity: Option<&str>,
    eap: EapMethod,
    no_ca_cert: bool,
) -> Vec<String> {
    let mut args = vec![
        "connection".to_string(),
        "modify".to_string(),
        "uuid".to_string(),
        uuid.to_string(),
        "wifi-sec.psk".to_string(),
        String::new(),
        "802-1x.password".to_string(),
        String::new(),
    ];
    push_enterprise_common_args(&mut args, identity, anonymous_identity, eap, no_ca_cert, true);
    args
}

pub fn build_enterprise_add_args(
    ssid: &str,
    identity: &str,
    anonymous_identity: Option<&str>,
    eap: EapMethod,
    no_ca_cert: bool,
) -> Vec<String> {
    let mut args = vec![
        "connection".to_string(),
        "add".to_string(),
        "type".to_string(),
        "wifi".to_string(),
        "con-name".to_string(),
        ssid.to_string(),
        "ifname".to_string(),
        "*".to_string(),
        "ssid".to_string(),
        ssid.to_string(),
    ];
    push_enterprise_common_args(&mut args, identity, anonymous_identity, eap, no_ca_cert, false);
    args
}

fn activate_connection_with_secrets(
    uuid: &str,
    secrets: &[(&str, &str)],
) -> Result<(), String> {
    let _guard = if secrets.is_empty() {
        None
    } else {
        Some(PasswdFileGuard::create_entries(secrets)?)
    };
    let mut args = vec!["--wait", "15", "connection", "up", "uuid", uuid];
    if let Some(ref g) = _guard {
        args.push("passwd-file");
        args.push(g.path_str());
    }
    match run_nmcli(18, &args) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(nmcli_error_message(&out)),
        Err(e) => Err(e.to_string()),
    }
}

pub fn connect_enterprise_wifi(
    ssid: &str,
    identity: &str,
    anonymous_identity: Option<&str>,
    password: &str,
    eap: EapMethod,
    no_ca_cert: bool,
) -> Result<(), String> {
    let existing_uuid = find_wifi_connection_uuid_by_ssid(ssid);
    let existed = existing_uuid.is_some();

    let uuid = if let Some(uuid) = existing_uuid {
        let mod_args = build_enterprise_modify_args(&uuid, identity, anonymous_identity, eap, no_ca_cert);
        let mod_refs: Vec<&str> = mod_args.iter().map(String::as_str).collect();
        let out = run_nmcli(5, &mod_refs).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(nmcli_error_message(&out));
        }
        uuid
    } else {
        let add_args = build_enterprise_add_args(ssid, identity, anonymous_identity, eap, no_ca_cert);
        let add_refs: Vec<&str> = add_args.iter().map(String::as_str).collect();
        let out = run_nmcli(5, &add_refs).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(nmcli_error_message(&out));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        extract_uuid_from_nmcli_add(&stdout)
            .or_else(|| find_wifi_connection_uuid_by_ssid(ssid))
            .ok_or_else(|| "Failed to resolve UUID for created 802.1X profile".to_string())?
    };

    let res = activate_connection_with_secrets(
        &uuid,
        &[("802-1x.identity", identity), ("802-1x.password", password)],
    );
    if res.is_err() && !existed {
        let _ = delete_connection(&uuid);
    }
    res
}

pub fn key_mgmt_for_security(security: &str) -> &'static str {
    if (security.contains("WPA3") && !security.contains("WPA2") && !security.contains("WPA1"))
        || (security.contains("SAE") && !security.contains("WPA2"))
    {
        "sae"
    } else {
        "wpa-psk"
    }
}

pub fn build_psk_modify_args(uuid: &str, security: &str) -> Vec<String> {
    vec![
        "connection".to_string(),
        "modify".to_string(),
        "uuid".to_string(),
        uuid.to_string(),
        "wifi-sec.key-mgmt".to_string(),
        key_mgmt_for_security(security).to_string(),
        "wifi-sec.psk".to_string(),
        String::new(),
        "wifi-sec.psk-flags".to_string(),
        "0".to_string(),
    ]
}

pub fn connect_psk_wifi(ssid: &str, password: &str, security: &str) -> Result<(), String> {
    let existing_uuid = find_wifi_connection_uuid_by_ssid(ssid);
    let existed = existing_uuid.is_some();

    let uuid = if let Some(uuid) = existing_uuid {
        let mod_args = build_psk_modify_args(&uuid, security);
        let mod_refs: Vec<&str> = mod_args.iter().map(String::as_str).collect();
        let out = run_nmcli(5, &mod_refs).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(nmcli_error_message(&out));
        }
        uuid
    } else {
        let key_mgmt = key_mgmt_for_security(security);
        let add_args = [
            "connection",
            "add",
            "type",
            "wifi",
            "con-name",
            ssid,
            "ifname",
            "*",
            "ssid",
            ssid,
            "wifi-sec.key-mgmt",
            key_mgmt,
        ];
        let out = run_nmcli(5, &add_args).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(nmcli_error_message(&out));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        extract_uuid_from_nmcli_add(&stdout)
            .or_else(|| find_wifi_connection_uuid_by_ssid(ssid))
            .ok_or_else(|| "Failed to resolve UUID for created Wi-Fi profile".to_string())?
    };

    let res = activate_connection_with_secrets(&uuid, &[("802-11-wireless-security.psk", password)]);
    if res.is_err() && !existed {
        let _ = delete_connection(&uuid);
    }
    res
}

pub fn connect_open_wifi(ssid: &str) -> Result<(), String> {
    let existing_uuid = find_wifi_connection_uuid_by_ssid(ssid);
    let existed = existing_uuid.is_some();

    let uuid = if let Some(uuid) = existing_uuid {
        uuid
    } else {
        let add_args = [
            "connection",
            "add",
            "type",
            "wifi",
            "con-name",
            ssid,
            "ifname",
            "*",
            "ssid",
            ssid,
        ];
        let out = run_nmcli(5, &add_args).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(nmcli_error_message(&out));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        extract_uuid_from_nmcli_add(&stdout)
            .or_else(|| find_wifi_connection_uuid_by_ssid(ssid))
            .ok_or_else(|| "Failed to resolve UUID for created Wi-Fi profile".to_string())?
    };

    let res = activate_connection_with_secrets(&uuid, &[]);
    if res.is_err() && !existed {
        let _ = delete_connection(&uuid);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_active_wifi_details() {
        let nm_sample = "IP4.ADDRESS[1]:192.168.1.42/24\nIP4.GATEWAY:192.168.1.1\n";

        let iw_5g = "Connected to aa:bb:cc:dd:ee:ff (on wlan0)\n\tSSID: Home5G\n\tfreq: 5180.0\n\tsignal: -54 dBm\n";
        let d5 = parse_active_wifi_details(iw_5g, nm_sample).expect("expected 5 GHz details");
        assert_eq!(d5.ip, "192.168.1.42");
        assert_eq!(d5.gateway, "192.168.1.1");
        assert_eq!(d5.band, "5 GHz");
        assert_eq!(d5.freq_mhz, 5180);
        assert_eq!(d5.signal_dbm, -54);

        let iw_24g = "Connected to 11:22:33:44:55:66 (on wlan0)\n\tSSID: Home24\n\tfreq: 2437\n\tsignal: -67 dBm\n";
        let d24 = parse_active_wifi_details(iw_24g, nm_sample).expect("expected 2.4 GHz details");
        assert_eq!(d24.band, "2.4 GHz");
        assert_eq!(d24.freq_mhz, 2437);
        assert_eq!(d24.signal_dbm, -67);

        let iw_6g = "Connected to 77:88:99:aa:bb:cc (on wlan0)\n\tSSID: Home6E\n\tfreq: 6115.0\n\tsignal: -48 dBm\n";
        let d6 = parse_active_wifi_details(iw_6g, nm_sample).expect("expected 6 GHz details");
        assert_eq!(d6.band, "6 GHz");
        assert_eq!(d6.freq_mhz, 6115);
        assert_eq!(d6.signal_dbm, -48);

        let iw_hotspot = "Not connected.\n";
        assert!(parse_active_wifi_details(iw_hotspot, "").is_none());
    }

    #[test]
    fn test_battery_percentage_parsing() {
        let sample_out = "Device 14:6C:27:15:FB:4F\n\tName: Redmi Buds 6 Active\n\tTrusted: yes\n\tBattery Percentage: 0x55 (85)\n";
        let mut trusted = false;
        let mut battery = None;
        for line in sample_out.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("Trusted:") {
                trusted = trimmed.contains("yes");
            } else if trimmed.starts_with("Battery Percentage:")
                && let Some((_, rest)) = trimmed.split_once('(')
                && let Some((num_str, _)) = rest.split_once(')')
                && let Ok(pct) = num_str.trim().parse::<u8>()
            {
                battery = Some(pct);
            }
        }
        assert!(trusted);
        assert_eq!(battery, Some(85));
    }

    #[test]
    fn test_split_nmcli_escaped_ssid() {
        let line = "*:My\\:WiFi\\\\\\:Net:80:WPA2";
        let fields = split_nmcli_escaped(line);
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0], "*");
        assert_eq!(fields[1], "My:WiFi\\:Net");
        assert_eq!(fields[2], "80");
        assert_eq!(fields[3], "WPA2");

        let special = "1234-uuid:802-11-wireless:-dash\\:alice's Network";
        let fields2 = split_nmcli_escaped(special);
        assert_eq!(fields2.len(), 3);
        assert_eq!(fields2[2], "-dash:alice's Network");
    }

    #[test]
    fn test_has_wifi_device_and_sorted_interfaces() {
        let dir = std::env::temp_dir().join(format!("inerium-shell-net-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("eth0")).unwrap();
        assert!(!has_wifi_device_in(&dir));

        fs::create_dir_all(dir.join("wlan1/wireless")).unwrap();
        fs::create_dir_all(dir.join("wlan0/wireless")).unwrap();
        assert!(has_wifi_device_in(&dir));
        assert_eq!(list_wifi_interfaces_in(&dir), vec!["wlan0", "wlan1"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_passwd_file_guard_creates_0600_and_removes_on_drop() {
        let path_copy;
        {
            let guard = PasswdFileGuard::create("802-11-wireless-security.psk", "s3cr3tPass!")
                .expect("passwd file should be created");
            path_copy = PathBuf::from(guard.path_str());
            assert!(path_copy.exists());
            let content = fs::read_to_string(&path_copy).unwrap();
            assert_eq!(content, "802-11-wireless-security.psk:s3cr3tPass!\n");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&path_copy).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
        assert!(!path_copy.exists());

        assert!(PasswdFileGuard::create("802-11-wireless-security.psk", "bad\npass").is_err());
        assert!(PasswdFileGuard::create("802-11-wireless-security.psk", "bad\rpass").is_err());
    }

    #[test]
    fn test_key_mgmt_for_security_and_parse_meta() {
        assert_eq!(key_mgmt_for_security("WPA3"), "sae");
        assert_eq!(key_mgmt_for_security("SAE"), "sae");
        assert_eq!(key_mgmt_for_security("WPA2 WPA3"), "wpa-psk");
        assert_eq!(key_mgmt_for_security("WPA2"), "wpa-psk");

        assert_eq!(
            parse_wifi_connection_meta("ap\nInerium-Hotspot\n"),
            (true, Some("Inerium-Hotspot".to_string()))
        );
        assert_eq!(
            parse_wifi_connection_meta("infrastructure\nHome WiFi\n"),
            (false, Some("Home WiFi".to_string()))
        );
        assert_eq!(parse_wifi_connection_meta("\n\n"), (false, None));
    }

    fn pair_exists(args: &[String], key: &str, val: &str) -> bool {
        args.windows(2).any(|w| w[0] == key && w[1] == val)
    }

    fn key_exists(args: &[String], key: &str) -> bool {
        args.iter().any(|a| a == key)
    }

    #[test]
    fn test_passwd_file_guard_create_entries_multiline_and_validation() {
        let path_copy;
        {
            let guard = PasswdFileGuard::create_entries(&[
                ("802-1x.identity", "alice@corp.local"),
                ("802-1x.password", "s3cr3t:Pass!"),
            ])
            .expect("multi-entry passwd file should be created");
            path_copy = PathBuf::from(guard.path_str());
            assert!(path_copy.exists());
            let content = fs::read_to_string(&path_copy).unwrap();
            assert_eq!(
                content,
                "802-1x.identity:alice@corp.local\n802-1x.password:s3cr3t:Pass!\n"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&path_copy).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
        assert!(!path_copy.exists());

        assert!(PasswdFileGuard::create_entries(&[]).is_err());
        assert!(PasswdFileGuard::create_entries(&[("", "secret")]).is_err());
        assert!(PasswdFileGuard::create_entries(&[("bad\nkey", "secret")]).is_err());
        assert!(PasswdFileGuard::create_entries(&[("bad\rkey", "secret")]).is_err());
        assert!(
            PasswdFileGuard::create_entries(&[
                ("802-1x.identity", "alice"),
                ("802-1x.password", "bad\npass"),
            ])
            .is_err()
        );
        assert!(
            PasswdFileGuard::create_entries(&[
                ("802-1x.identity", "alice\r"),
                ("802-1x.password", "pass"),
            ])
            .is_err()
        );
    }

    #[test]
    fn test_eap_method_strings() {
        assert_eq!(EapMethod::default(), EapMethod::PeapMschapv2);
        assert_eq!(EapMethod::PeapMschapv2.eap_str(), "peap");
        assert_eq!(EapMethod::PeapMschapv2.phase2_auth_str(), "mschapv2");
        assert_eq!(EapMethod::TtlsPap.eap_str(), "ttls");
        assert_eq!(EapMethod::TtlsPap.phase2_auth_str(), "pap");
        assert_eq!(EapMethod::TtlsMschapv2.eap_str(), "ttls");
        assert_eq!(EapMethod::TtlsMschapv2.phase2_auth_str(), "mschapv2");
    }

    #[test]
    fn test_build_enterprise_modify_args() {
        let methods = [
            (EapMethod::PeapMschapv2, "peap", "mschapv2"),
            (EapMethod::TtlsPap, "ttls", "pap"),
            (EapMethod::TtlsMschapv2, "ttls", "mschapv2"),
        ];

        for (method, eap, phase2) in methods {
            let args_with_anon = build_enterprise_modify_args(
                "uuid-1234",
                "alice@corp.local",
                Some("  anon@corp.local  "),
                method,
                false,
            );
            assert_eq!(
                &args_with_anon[..4],
                &["connection", "modify", "uuid", "uuid-1234"]
            );
            assert!(pair_exists(&args_with_anon, "wifi-sec.key-mgmt", "wpa-eap"));
            assert!(pair_exists(&args_with_anon, "wifi-sec.psk", ""));
            assert!(pair_exists(&args_with_anon, "802-1x.password", ""));
            assert!(pair_exists(&args_with_anon, "802-1x.eap", eap));
            assert!(pair_exists(&args_with_anon, "802-1x.phase2-auth", phase2));
            assert!(pair_exists(
                &args_with_anon,
                "802-1x.identity",
                "alice@corp.local"
            ));
            assert!(pair_exists(&args_with_anon, "802-1x.password-flags", "0"));
            assert!(pair_exists(
                &args_with_anon,
                "802-1x.anonymous-identity",
                "anon@corp.local"
            ));
            assert!(pair_exists(
                &args_with_anon,
                "802-1x.system-ca-certs",
                "yes"
            ));
            assert!(!key_exists(&args_with_anon, "802-1x.ca-cert"));

            let args_no_ca =
                build_enterprise_modify_args("uuid-1234", "alice", Some("   "), method, true);
            assert!(pair_exists(&args_no_ca, "802-1x.anonymous-identity", ""));
            assert!(pair_exists(&args_no_ca, "802-1x.ca-cert", ""));
            assert!(pair_exists(&args_no_ca, "802-1x.system-ca-certs", "no"));
        }
    }

    #[test]
    fn test_build_enterprise_add_args() {
        let methods = [
            (EapMethod::PeapMschapv2, "peap", "mschapv2"),
            (EapMethod::TtlsPap, "ttls", "pap"),
            (EapMethod::TtlsMschapv2, "ttls", "mschapv2"),
        ];

        for (method, eap, phase2) in methods {
            let args_no_anon =
                build_enterprise_add_args("CorpWiFi", "alice@corp.local", None, method, false);
            assert_eq!(
                &args_no_anon[..10],
                &[
                    "connection",
                    "add",
                    "type",
                    "wifi",
                    "con-name",
                    "CorpWiFi",
                    "ifname",
                    "*",
                    "ssid",
                    "CorpWiFi",
                ]
            );
            assert!(pair_exists(&args_no_anon, "wifi-sec.key-mgmt", "wpa-eap"));
            assert!(pair_exists(&args_no_anon, "802-1x.eap", eap));
            assert!(pair_exists(&args_no_anon, "802-1x.phase2-auth", phase2));
            assert!(pair_exists(
                &args_no_anon,
                "802-1x.identity",
                "alice@corp.local"
            ));
            assert!(pair_exists(&args_no_anon, "802-1x.password-flags", "0"));
            assert!(!key_exists(&args_no_anon, "802-1x.anonymous-identity"));
            assert!(pair_exists(&args_no_anon, "802-1x.system-ca-certs", "yes"));
            assert!(!key_exists(&args_no_anon, "802-1x.ca-cert"));

            let args_with_anon_no_ca = build_enterprise_add_args(
                "CorpWiFi",
                "alice",
                Some("anonymous@corp.local"),
                method,
                true,
            );
            assert!(pair_exists(
                &args_with_anon_no_ca,
                "802-1x.anonymous-identity",
                "anonymous@corp.local"
            ));
            assert!(pair_exists(&args_with_anon_no_ca, "802-1x.ca-cert", ""));
            assert!(pair_exists(
                &args_with_anon_no_ca,
                "802-1x.system-ca-certs",
                "no"
            ));
        }
    }

    #[test]
    fn test_clean_nmcli_error() {
        let multiline = "Error: Connection activation failed: Secrets were required, but not provided.\n\nHint: use 'journalctl -xe NM_CONNECTION=1234' to get more details.\n";
        assert_eq!(
            clean_nmcli_error(multiline),
            "Error: Connection activation failed: Secrets were required, but not provided."
        );

        let inline = "Error:   Connection activation failed:   The Wi-Fi network could not be found.   Hint: use 'journalctl -xe' for more details.";
        assert_eq!(
            clean_nmcli_error(inline),
            "Error: Connection activation failed: The Wi-Fi network could not be found."
        );

        let multi_error = "Error: First line.\n\n  \n  Hint: ignore this\nError:   Second   line.  \n";
        assert_eq!(
            clean_nmcli_error(multi_error),
            "Error: First line.\nError: Second line."
        );
    }

    #[test]
    fn test_network_connectivity_needs_portal_login() {
        assert!(!NetworkConnectivity::Full.needs_portal_login());
        assert!(NetworkConnectivity::Portal.needs_portal_login());
        assert!(NetworkConnectivity::Limited.needs_portal_login());
        assert!(!NetworkConnectivity::Unknown.needs_portal_login());
    }

    #[test]
    fn test_build_psk_modify_args() {
        let wpa2 = build_psk_modify_args("uuid-wpa2", "WPA2");
        assert_eq!(
            &wpa2[..4],
            &["connection", "modify", "uuid", "uuid-wpa2"]
        );
        assert!(pair_exists(&wpa2, "wifi-sec.key-mgmt", "wpa-psk"));
        assert!(pair_exists(&wpa2, "wifi-sec.psk", ""));
        assert!(pair_exists(&wpa2, "wifi-sec.psk-flags", "0"));

        let wpa3 = build_psk_modify_args("uuid-wpa3", "WPA3 SAE");
        assert!(pair_exists(&wpa3, "wifi-sec.key-mgmt", "sae"));
        assert!(pair_exists(&wpa3, "wifi-sec.psk", ""));
        assert!(pair_exists(&wpa3, "wifi-sec.psk-flags", "0"));
    }
}
