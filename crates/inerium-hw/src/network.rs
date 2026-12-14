#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Synchronous network interface discovery, `nmcli` / `iw` runners, and parsers.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::sysfs::read_sysfs_str;

/// Runs `program` with `args` under `timeout <timeout_secs>` and `LC_ALL=C`.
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

/// Runs `nmcli` with `args` under a timeout.
pub fn run_nmcli(timeout_secs: u64, args: &[&str]) -> std::io::Result<Output> {
    run_cmd_timeout(timeout_secs, "nmcli", args)
}

/// Runs `iw` with `args` under a 2-second timeout.
pub fn run_iw(args: &[&str]) -> std::io::Result<Output> {
    run_cmd_timeout(2, "iw", args)
}

/// Splits a terse `nmcli -t` line on unescaped `:`, unescaping `\:` and `\\`.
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

/// Returns `(interface_name, path)` entries in `net_dir` sorted by name.
pub fn sorted_net_entries(net_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(net_dir) else {
        return Vec::new();
    };
    let mut list: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, entry.path())
        })
        .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

fn is_wifi_entry(name: &str, path: &Path) -> bool {
    path.join("wireless").exists() || name.starts_with("wl")
}

/// Lists sorted Wi-Fi interface names discovered in `net_dir`.
pub fn list_wifi_interfaces_in(net_dir: &Path) -> Vec<String> {
    sorted_net_entries(net_dir)
        .into_iter()
        .filter(|(name, path)| is_wifi_entry(name, path))
        .map(|(name, _)| name)
        .collect()
}

/// Lists sorted Wi-Fi interface names discovered in `/sys/class/net`.
pub fn list_wifi_interfaces() -> Vec<String> {
    list_wifi_interfaces_in(Path::new("/sys/class/net"))
}

/// Returns the primary Wi-Fi interface in `net_dir`, preferring `wireless/` over `wl*`.
pub fn primary_wifi_interface_in(net_dir: &Path) -> Option<String> {
    let entries = sorted_net_entries(net_dir);
    if let Some((name, _)) = entries
        .iter()
        .find(|(_, path)| path.join("wireless").exists())
    {
        return Some(name.clone());
    }
    entries
        .into_iter()
        .find(|(name, _)| name.starts_with("wl"))
        .map(|(name, _)| name)
}

/// Returns the primary Wi-Fi interface in `/sys/class/net`.
pub fn primary_wifi_interface() -> Option<String> {
    primary_wifi_interface_in(Path::new("/sys/class/net"))
}

/// Returns `true` if `net_dir` contains at least one Wi-Fi interface.
pub fn has_wifi_device_in(net_dir: &Path) -> bool {
    sorted_net_entries(net_dir)
        .iter()
        .any(|(name, path)| is_wifi_entry(name, path))
}

/// Returns `true` if `/sys/class/net` contains at least one Wi-Fi interface.
pub fn has_wifi_device() -> bool {
    has_wifi_device_in(Path::new("/sys/class/net"))
}

/// Returns `true` if any Ethernet (`en*` / `eth*`) interface in `net_dir` has `carrier == 1`.
pub fn has_ethernet_carrier_in(net_dir: &Path) -> bool {
    sorted_net_entries(net_dir).into_iter().any(|(name, path)| {
        (name.starts_with("en") || name.starts_with("eth"))
            && read_sysfs_str(&path.join("carrier")) == "1"
    })
}

/// Returns `true` if any Ethernet interface in `/sys/class/net` has `carrier == 1`.
pub fn has_ethernet_carrier() -> bool {
    has_ethernet_carrier_in(Path::new("/sys/class/net"))
}

/// Returns `true` if `iw dev <iface> info` output indicates AP mode (`type AP`).
pub fn parse_iw_info_is_ap(iw_text: &str) -> bool {
    iw_text.lines().any(|line| line.trim() == "type AP")
}

/// Extracts the non-empty SSID from `iw dev <iface> info` output.
pub fn parse_iw_info_ssid(iw_text: &str) -> Option<String> {
    iw_text
        .lines()
        .find_map(|line| line.trim().strip_prefix("ssid "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Queries `iw dev <iface> info` stdout if the command succeeds.
pub fn query_iw_info(iface: &str) -> Option<String> {
    let out = run_iw(&["dev", iface, "info"]).ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_net_dir(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "inerium_net_test_{}_{}_{}",
            label,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_split_nmcli_escaped() {
        assert_eq!(
            split_nmcli_escaped(r"uuid-1:My\:WiFi\\Net:802-11-wireless"),
            vec!["uuid-1", r"My:WiFi\Net", "802-11-wireless"]
        );
        assert_eq!(
            split_nmcli_escaped(r"a:b\:c\:d:e\x\\"),
            vec!["a", "b:c:d", r"e\x\"]
        );
        assert_eq!(split_nmcli_escaped(r"trailing\"), vec![r"trailing\"]);
    }

    #[test]
    fn test_nonexistent_net_dir() {
        let missing = Path::new("/nonexistent/inerium/sys/class/net");
        assert!(sorted_net_entries(missing).is_empty());
        assert!(list_wifi_interfaces_in(missing).is_empty());
        assert_eq!(primary_wifi_interface_in(missing), None);
        assert!(!has_wifi_device_in(missing));
        assert!(!has_ethernet_carrier_in(missing));
    }

    #[test]
    fn test_wifi_discovery_and_primary_priority() {
        let dir = temp_net_dir("wifi");
        let lo = dir.join("lo");
        let wl_only = dir.join("wl0");
        let wlan_with_dir = dir.join("ath0");
        fs::create_dir_all(&lo).unwrap();
        fs::create_dir_all(&wl_only).unwrap();
        fs::create_dir_all(wlan_with_dir.join("wireless")).unwrap();

        assert!(has_wifi_device_in(&dir));
        assert_eq!(
            list_wifi_interfaces_in(&dir),
            vec!["ath0".to_string(), "wl0".to_string()]
        );
        // wireless/ dir takes priority over wl* prefix
        assert_eq!(primary_wifi_interface_in(&dir), Some("ath0".to_string()));

        // Without wireless/, fall back to wl*
        fs::remove_dir_all(&wlan_with_dir).unwrap();
        assert_eq!(primary_wifi_interface_in(&dir), Some("wl0".to_string()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_ethernet_carrier_in() {
        let dir = temp_net_dir("eth");
        let enp = dir.join("enp3s0");
        let eth = dir.join("eth0");
        let wlan = dir.join("wlan0");
        fs::create_dir_all(&enp).unwrap();
        fs::create_dir_all(&eth).unwrap();
        fs::create_dir_all(&wlan).unwrap();

        fs::write(enp.join("carrier"), "0\n").unwrap();
        fs::write(wlan.join("carrier"), "1\n").unwrap();
        assert!(!has_ethernet_carrier_in(&dir));

        fs::write(eth.join("carrier"), "1\n").unwrap();
        assert!(has_ethernet_carrier_in(&dir));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_iw_info() {
        let ap_output = "\
Interface wlan0
\tifindex 3
\tssid IneriumHotspot
\ttype AP
\twiphy 0
";
        assert!(parse_iw_info_is_ap(ap_output));
        assert_eq!(
            parse_iw_info_ssid(ap_output),
            Some("IneriumHotspot".to_string())
        );

        let managed_output = "\
Interface wlan0
\tssid   
\ttype managed
";
        assert!(!parse_iw_info_is_ap(managed_output));
        assert_eq!(parse_iw_info_ssid(managed_output), None);
    }
}
