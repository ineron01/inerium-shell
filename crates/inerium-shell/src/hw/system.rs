use std::fs;
use std::process::Command;
use std::thread;

use inerium_i18n::tr_fmt;

// -------------------------------------------------------------
// IDLE INHIBITOR (HYPRIDLE)
// -------------------------------------------------------------
pub fn is_hypridle_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "hypridle.service"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
        .unwrap_or(false)
}

pub fn toggle_hypridle(enable: bool) {
    let action = if enable { "start" } else { "stop" };
    thread::spawn(move || {
        let _ = Command::new("systemctl")
            .args(["--user", action, "hypridle.service"])
            .output();
    });
}

// -------------------------------------------------------------
// DND (Mako Notifications)
// -------------------------------------------------------------
pub fn is_dnd_active() -> bool {
    if let Ok(output) = Command::new("makoctl").arg("mode").output() {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let l = line.trim();
            if l == "dnd" || l == "do-not-disturb" {
                return true;
            }
        }
    }
    false
}

pub fn toggle_dnd() {
    thread::spawn(|| {
        inerium_tools::tools::dnd::toggle_dnd();
        let _ = inerium_tools::bar::send_bar_command("refresh dnd");
    });
}

// -------------------------------------------------------------
// SYSTEM PACKAGE UPDATES
// -------------------------------------------------------------
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, Default)]
pub struct SystemUpdates {
    pub total: usize,
    pub repo: usize,
    pub aur: usize,
    pub timestamp: u64,
    pub sample_packages: Vec<String>,
}

pub fn get_updates_info() -> SystemUpdates {
    let cache_path = inerium_tools::sys::runtime_dir().join("inerium-updates-cache.json");

    let mut cache: Option<SystemUpdates> = None;
    let mut need_refresh = false;

    if let Ok(data) = fs::read_to_string(&cache_path) {
        if let Ok(parsed) = serde_json::from_str::<SystemUpdates>(&data) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if now.saturating_sub(parsed.timestamp) > 2700 {
                need_refresh = true;
            }
            cache = Some(parsed);
        } else {
            need_refresh = true;
        }
    } else {
        need_refresh = true;
    }

    if need_refresh {
        thread::spawn(|| {
            let _ = Command::new("inerium-updates").arg("--check").output();
        });
    }

    cache.unwrap_or_default()
}

// -------------------------------------------------------------
// SYSTEM META (Uptime, Hostname)
// -------------------------------------------------------------
pub fn get_hostname() -> String {
    if let Ok(s) = fs::read_to_string("/etc/hostname") {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    "inerium-desktop".to_string()
}

pub fn get_uptime_line() -> String {
    if let Ok(s) = fs::read_to_string("/proc/uptime")
        && let Some(sec_str) = s.split_whitespace().next()
            && let Ok(sec) = sec_str.parse::<f64>() {
                let s_total = sec as u64;
                let hrs = s_total / 3600;
                let mins = (s_total % 3600) / 60;
                return tr_fmt!("uptime {}h {}m", "аптайм {}ч {}м", hrs, mins);
            }
    tr_fmt!("uptime 0h 0m", "аптайм 0ч 0м")
}
