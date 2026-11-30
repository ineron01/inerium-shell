use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use inerium_i18n::tr_fmt;

use super::sysfs::{cache_dir, config_dir, home_dir};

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
// WALLPAPERS
// -------------------------------------------------------------
#[derive(Clone, Debug)]
pub struct WallpaperItem {
    pub path: String,
    pub name: String,
    pub thumb_path: Option<String>,
}

#[derive(Clone, Debug)]
pub struct MonitorTarget {
    pub name: String,
    pub label: String,
    #[allow(dead_code)]
    pub is_laptop: bool,
}

pub fn list_connected_monitors() -> Vec<MonitorTarget> {
    let mut list = Vec::new();
    if let Ok(output) = Command::new("hyprctl").args(["monitors", "-j"]).output()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
            && let Some(arr) = val.as_array() {
                for item in arr {
                    if let Some(name) = item["name"].as_str() {
                        let is_laptop = name.starts_with("eDP")
                            || name.starts_with("LVDS")
                            || name.starts_with("DSI");
                        let label = if is_laptop {
                            format!("󰌢  {}", name)
                        } else {
                            format!("󰍹  {}", name)
                        };
                        list.push(MonitorTarget {
                            name: name.to_string(),
                            label,
                            is_laptop,
                        });
                    }
                }
            }
    list
}

pub(crate) fn parse_hyprctl_listactive(output: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = trimmed
            .split_once(':')
            .or_else(|| trimmed.split_once('='));
        if let Some((mon_raw, path_raw)) = parsed {
            let mon = mon_raw.trim().to_string();
            let path = path_raw.trim().to_string();
            if !mon.is_empty() && !path.is_empty() {
                map.insert(mon, path);
            }
        }
    }
    map
}

pub fn get_active_wallpapers() -> std::collections::HashMap<String, String> {
    let mut map = if let Ok(output) = Command::new("hyprctl").args(["hyprpaper", "listactive"]).output() {
        parse_hyprctl_listactive(&String::from_utf8_lossy(&output.stdout))
    } else {
        std::collections::HashMap::new()
    };

    if map.is_empty() {
        let conf_path = config_dir().join("hypr/hyprpaper.conf");
        if let Ok(content) = fs::read_to_string(conf_path) {
            let mut cur_mon = String::new();
            for line in content.lines() {
                let tr = line.trim();
                if tr.starts_with("monitor =") {
                    if let Some((_, val)) = tr.split_once('=') {
                        cur_mon = val.trim().to_string();
                    }
                } else if tr.starts_with("path =")
                    && let Some((_, val)) = tr.split_once('=')
                {
                    let p = val.trim().to_string();
                    if !cur_mon.is_empty() {
                        map.insert(cur_mon.clone(), p);
                    } else {
                        map.insert("fallback".to_string(), p);
                    }
                }
            }
        }
    }
    map
}

#[allow(dead_code)]
pub fn get_active_wallpaper() -> String {
    let map = get_active_wallpapers();
    map.values().next().cloned().unwrap_or_default()
}

pub fn inerium_wallpapers_dir() -> PathBuf {
    home_dir().join(".local/share/inerium/wallpapers")
}

pub fn custom_bg_cache_dir() -> PathBuf {
    cache_dir().join("inerium-custom-bg")
}

pub fn invalidate_wallpaper_thumb(filename: &std::ffi::OsStr) {
    let name = filename.to_string_lossy();
    let thumb = cache_dir()
        .join("inerium-wall-thumbs")
        .join(format!("{name}.160x90.png"));
    let _ = fs::remove_file(thumb);
}

fn ensure_wallpapers_dir_populated(dir: &Path) {
    let sentinel = dir.join(".wallpapers_initialized");
    if sentinel.exists() {
        return;
    }
    let _ = fs::create_dir_all(dir);
    let extra_dir = dir.join("extra");
    let _ = fs::create_dir_all(&extra_dir);

    let already_has_files = fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().any(|e| {
                let p = e.path();
                p.is_file()
                    && matches!(
                        p.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "webp"
                    )
            })
        })
        .unwrap_or(false);

    if !already_has_files {
        let home = home_dir();
        let brand_sources = [
            home.join(".local/share/inerium/shell/assets/wallpapers"),
            home.join(".local/share/inerium-shell/assets/wallpapers"),
            home.join("inerium-shell/assets/wallpapers"),
            home.join("Repos/inerium-shell/assets/wallpapers"),
            PathBuf::from("/usr/share/inerium/wallpapers"),
        ];
        for src in &brand_sources {
            if let Ok(entries) = fs::read_dir(src) {
                let mut copied = false;
                for entry in entries.flatten() {
                    let sp = entry.path();
                    let ext = sp.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
                    if sp.is_file()
                        && matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
                        && let Some(name) = sp.file_name()
                    {
                        let target = dir.join(name);
                        if !target.exists() && fs::copy(&sp, &target).is_ok() {
                            copied = true;
                        }
                    }
                }
                if copied {
                    break;
                }
            }
        }
    }

    let _ = fs::File::create(&sentinel);
}

fn generate_wallpaper_thumb(src: &Path, dst: &Path) -> bool {
    static THUMB_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let abs_src = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
    let src_arg = abs_src.to_string_lossy();
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = THUMB_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = dst.with_file_name(format!(".thumb.tmp.{pid}.{nanos}.{seq}.png"));
    let dst_arg = format!("png:{}", tmp_path.display());

    let ok = Command::new("magick")
        .arg(src_arg.as_ref())
        .arg("-resize")
        .arg("160x90^")
        .arg("-gravity")
        .arg("center")
        .arg("-extent")
        .arg("160x90")
        .arg(&dst_arg)
        .status()
        .is_ok_and(|s| s.success());

    if ok && fs::rename(&tmp_path, dst).is_ok() {
        true
    } else {
        let _ = fs::remove_file(&tmp_path);
        false
    }
}

pub fn list_available_wallpapers() -> Vec<WallpaperItem> {
    let mut items = Vec::new();
    let inerium_dir = inerium_wallpapers_dir();
    ensure_wallpapers_dir_populated(&inerium_dir);

    let thumb_base = cache_dir().join("inerium-wall-thumbs");
    let mut seen_names = std::collections::HashSet::new();

    if let Ok(entries) = fs::read_dir(&inerium_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
                if ["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) {
                    let filename = p.file_name().and_then(|f| f.to_str()).unwrap_or("").to_string();
                    if !seen_names.insert(filename.clone()) {
                        continue;
                    }
                    let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
                    let path_str = p.to_string_lossy().to_string();

                    let thumb_candidate = thumb_base.join(format!("{}.160x90.png", filename));
                    let thumb_path = if thumb_candidate.exists() || generate_wallpaper_thumb(&p, &thumb_candidate) {
                        Some(thumb_candidate.to_string_lossy().into_owned())
                    } else {
                        None
                    };

                    items.push(WallpaperItem {
                        path: path_str,
                        name,
                        thumb_path,
                    });
                }
            }
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items
}

pub fn set_wallpaper_async(path: String, monitor: Option<String>) {
    thread::spawn(move || {
        let mut cmd = Command::new("inerium-wallpaper");
        cmd.arg(&path);
        if let Some(ref mon) = monitor.filter(|m| m != "all") {
            cmd.arg(mon);
        }
        let _ = cmd.output();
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
        let _ = Command::new("inerium-dnd").arg("--toggle").output();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hyprctl_listactive_formats() {
        let output = "\
eDP-2: /home/ineron/.local/share/inerium/wallpapers/wall:01.png
HDMI-A-1 = /home/ineron/Pictures/bg=2.jpg
";
        let map = parse_hyprctl_listactive(output);
        assert_eq!(
            map.get("eDP-2").map(String::as_str),
            Some("/home/ineron/.local/share/inerium/wallpapers/wall:01.png")
        );
        assert_eq!(
            map.get("HDMI-A-1").map(String::as_str),
            Some("/home/ineron/Pictures/bg=2.jpg")
        );
    }
}
