#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use inerium_i18n::tr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorTarget {
    pub name: String,
    pub label: String,
    pub is_laptop: bool,
}

#[derive(serde::Deserialize)]
struct MonitorInfo {
    name: String,
}

pub fn get_hyprpaper_conf_path() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".config/hypr/hyprpaper.conf")
    } else {
        PathBuf::from(".config/hypr/hyprpaper.conf")
    }
}

pub fn get_connected_monitors() -> Vec<String> {
    if let Ok(monitors) = crate::ipc::hyprland::query_json::<Vec<MonitorInfo>>("monitors") {
        return monitors.into_iter().map(|m| m.name).collect();
    }
    Vec::new()
}

pub fn list_connected_monitors() -> Vec<MonitorTarget> {
    let Ok(monitors) = crate::ipc::hyprland::query_json::<Vec<MonitorInfo>>("monitors") else {
        return Vec::new();
    };
    monitors
        .into_iter()
        .map(|m| {
            let is_laptop =
                m.name.starts_with("eDP") || m.name.starts_with("LVDS") || m.name.starts_with("DSI");
            let label = if is_laptop {
                format!("󰌢  {}", m.name)
            } else {
                format!("󰍹  {}", m.name)
            };
            MonitorTarget {
                name: m.name,
                label,
                is_laptop,
            }
        })
        .collect()
}

pub fn parse_hyprctl_listactive(output: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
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

pub fn get_active_wallpapers() -> BTreeMap<String, String> {
    let mut map = match Command::new("hyprctl")
        .args(["hyprpaper", "listactive"])
        .output()
    {
        Ok(output) if output.status.success() => {
            parse_hyprctl_listactive(&String::from_utf8_lossy(&output.stdout))
        }
        _ => BTreeMap::new(),
    };

    if map.is_empty()
        && let Ok(content) = fs::read_to_string(get_hyprpaper_conf_path())
    {
        let (mut mon_map, fallback) = parse_hyprpaper_conf(&content);
        if let Some(fb) = fallback {
            mon_map.entry("fallback".to_string()).or_insert(fb);
        }
        map = mon_map;
    }
    map
}

pub fn inerium_wallpapers_dir() -> PathBuf {
    inerium_hw::sysfs::data_dir().join("inerium/wallpapers")
}

pub fn inerium_extra_wallpapers_dir() -> PathBuf {
    inerium_wallpapers_dir().join("extra")
}

pub fn custom_bg_cache_dir() -> PathBuf {
    inerium_hw::sysfs::cache_dir().join("inerium-custom-bg")
}

fn is_wallpaper_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp"
        )
    })
}

pub fn scan_wallpapers(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen_canon = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut results = Vec::new();

    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_wallpaper_ext(&path) {
                continue;
            }
            let canon = path.canonicalize().unwrap_or_else(|_| path.clone());
            if !seen_canon.insert(canon) {
                continue;
            }
            let Some(fname) = path.file_name().map(|n| n.to_os_string()) else {
                continue;
            };
            if !seen_names.insert(fname) {
                continue;
            }
            results.push(path);
        }
    }

    results.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    results
}

pub fn ensure_default_wallpapers(dest_dir: &Path) {
    let sentinel = dest_dir.join(".wallpapers_initialized");
    if sentinel.exists() {
        return;
    }
    let _ = fs::create_dir_all(dest_dir);
    let _ = fs::create_dir_all(dest_dir.join("extra"));

    let already_has_files = fs::read_dir(dest_dir)
        .map(|entries| {
            entries.flatten().any(|e| {
                let p = e.path();
                p.is_file() && is_wallpaper_ext(&p)
            })
        })
        .unwrap_or(false);

    if !already_has_files {
        for src in inerium_hw::asset_search_dirs("wallpapers") {
            if src == dest_dir {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&src) {
                let mut copied = false;
                for entry in entries.flatten() {
                    let sp = entry.path();
                    if sp.is_file()
                        && is_wallpaper_ext(&sp)
                        && let Some(name) = sp.file_name()
                    {
                        let target = dest_dir.join(name);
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

pub fn parse_hyprpaper_conf(content: &str) -> (BTreeMap<String, String>, Option<String>) {
    let mut mon_map = BTreeMap::new();
    let mut fallback = None;

    let mut in_block = false;
    let mut cur_mon = String::new();
    let mut cur_path = String::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("wallpaper") && trimmed.contains('{') {
            in_block = true;
            cur_mon.clear();
            cur_path.clear();
            continue;
        }
        if in_block {
            if trimmed.contains('}') {
                in_block = false;
                if !cur_path.is_empty() {
                    if cur_mon.is_empty() {
                        fallback = Some(cur_path.clone());
                    } else {
                        mon_map.insert(cur_mon.clone(), cur_path.clone());
                    }
                }
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if key == "monitor" {
                    cur_mon = val.to_string();
                } else if key == "path" {
                    cur_path = val.to_string();
                }
            }
        }
    }

    (mon_map, fallback)
}

pub fn get_current_wallpapers() -> BTreeMap<String, String> {
    let conf_path = get_hyprpaper_conf_path();
    let content = fs::read_to_string(conf_path).unwrap_or_default();
    let (mon_map, _) = parse_hyprpaper_conf(&content);
    mon_map
}

pub fn serialize_hyprpaper_conf(mon_map: &BTreeMap<String, String>, fallback: Option<&str>) -> String {
    let mut out = String::from("# Auto-generated by inerium-wallpaper\n");
    for (mon, path) in mon_map {
        out.push_str(&format!(
            "wallpaper {{\n    monitor = {}\n    path = {}\n    fit_mode = cover\n}}\n\n",
            mon, path
        ));
    }
    let fb = fallback.or_else(|| mon_map.values().next().map(|s| s.as_str())).unwrap_or("");
    if !fb.is_empty() {
        out.push_str(&format!(
            "wallpaper {{\n    monitor = \n    path = {}\n    fit_mode = cover\n}}\n\n",
            fb
        ));
    }
    out.push_str("splash = false\n");
    out
}

pub fn write_hyprpaper_conf(path: &Path, mon_map: &BTreeMap<String, String>, fallback: Option<&str>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = serialize_hyprpaper_conf(mon_map, fallback);
    let tmp_path = path.with_extension(format!("tmp.{}", std::process::id()));
    let res = (|| -> io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

pub fn apply_wallpaper(image_path: &Path, target_monitor: Option<&str>, notify: bool) -> Result<(), String> {
    if !image_path.exists() {
        return Err(format!("Wallpaper image not found: {}", image_path.display()));
    }
    let abs_path = image_path.canonicalize().map_err(|e| e.to_string())?;
    let path_str = abs_path.to_str().ok_or_else(|| "Invalid UTF-8 in image path".to_string())?;
    if path_str.contains('\n') || path_str.contains('\r') || path_str.contains(',') {
        return Err(format!(
            "Wallpaper path contains unsupported characters (newline or comma): {path_str}"
        ));
    }

    let conf_path = get_hyprpaper_conf_path();
    let existing_content = fs::read_to_string(&conf_path).unwrap_or_default();
    let (mut mon_map, mut fallback) = parse_hyprpaper_conf(&existing_content);

    let connected = get_connected_monitors();
    let target = target_monitor.unwrap_or("all").trim();

    let notify_title = if target.eq_ignore_ascii_case("all") {
        let targets = if !connected.is_empty() {
            connected
        } else {
            mon_map.keys().cloned().collect()
        };
        let mut applied_any = targets.is_empty();
        let mut last_err = String::new();
        for mon in &targets {
            match Command::new("hyprctl")
                .args(["hyprpaper", "wallpaper", &format!("{mon},{path_str}")])
                .output()
            {
                Ok(out) if out.status.success() => {
                    applied_any = true;
                    mon_map.insert(mon.clone(), path_str.to_string());
                }
                Ok(out) => {
                    last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                }
                Err(e) => {
                    last_err = e.to_string();
                }
            }
        }
        if !applied_any {
            return Err(if last_err.is_empty() {
                "Failed to apply wallpaper via hyprctl hyprpaper".to_string()
            } else {
                format!("Failed to apply wallpaper via hyprctl hyprpaper: {last_err}")
            });
        }
        fallback = Some(path_str.to_string());
        tr("Wallpaper updated (all displays)", "Обои обновлены (все экраны)").to_string()
    } else {
        let out = Command::new("hyprctl")
            .args(["hyprpaper", "wallpaper", &format!("{target},{path_str}")])
            .output()
            .map_err(|e| format!("Failed to invoke hyprctl hyprpaper: {e}"))?;
        if !out.status.success() {
            let err_msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err_msg.is_empty() {
                format!("hyprctl hyprpaper failed for monitor {target}")
            } else {
                format!("hyprctl hyprpaper failed for monitor {target}: {err_msg}")
            });
        }
        mon_map.insert(target.to_string(), path_str.to_string());

        // Mirror eDP-2 <-> eDP-1 if alternate connector is present
        if target == "eDP-2" && (mon_map.contains_key("eDP-1") || connected.contains(&"eDP-1".to_string())) {
            mon_map.insert("eDP-1".to_string(), path_str.to_string());
        } else if target == "eDP-1" && (mon_map.contains_key("eDP-2") || connected.contains(&"eDP-2".to_string())) {
            mon_map.insert("eDP-2".to_string(), path_str.to_string());
        }

        if fallback.is_none() {
            fallback = Some(path_str.to_string());
        }
        format!("{} ({target})", tr("Wallpaper updated", "Обои обновлены"))
    };

    write_hyprpaper_conf(&conf_path, &mon_map, fallback.as_deref())
        .map_err(|e| format!("Failed writing hyprpaper.conf: {e}"))?;

    if notify {
        let filename = abs_path.file_name().and_then(|f| f.to_str()).unwrap_or("image");
        let _ = Command::new("notify-send")
            .args(["-a", tr("Wallpaper", "Обои"), "-i", path_str, &notify_title, filename])
            .output();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_and_serialize_hyprpaper_conf() {
        let sample = r#"
# Sample config
wallpaper {
    monitor = DP-1
    path = /home/user/wall1.png
    fit_mode = cover
}

wallpaper {
    monitor = HDMI-A-1
    path = /home/user/wall2.png
    fit_mode = cover
}

wallpaper {
    monitor = 
    path = /home/user/fallback.png
    fit_mode = cover
}

splash = false
"#;
        let (mon_map, fallback) = parse_hyprpaper_conf(sample);
        assert_eq!(mon_map.get("DP-1").map(|s| s.as_str()), Some("/home/user/wall1.png"));
        assert_eq!(mon_map.get("HDMI-A-1").map(|s| s.as_str()), Some("/home/user/wall2.png"));
        assert_eq!(fallback.as_deref(), Some("/home/user/fallback.png"));

        let serialized = serialize_hyprpaper_conf(&mon_map, fallback.as_deref());
        assert!(serialized.contains("monitor = DP-1"));
        assert!(serialized.contains("monitor = HDMI-A-1"));
        assert!(serialized.contains("path = /home/user/fallback.png"));
        assert!(serialized.contains("splash = false"));
    }

    #[test]
    fn test_parse_hyprctl_listactive_formats() {
        let output = "\
eDP-2: /home/user/.local/share/inerium/wallpapers/wall:01.png
HDMI-A-1 = /home/user/Pictures/bg=2.jpg
";
        let map = parse_hyprctl_listactive(output);
        assert_eq!(
            map.get("eDP-2").map(String::as_str),
            Some("/home/user/.local/share/inerium/wallpapers/wall:01.png")
        );
        assert_eq!(
            map.get("HDMI-A-1").map(String::as_str),
            Some("/home/user/Pictures/bg=2.jpg")
        );
    }

    #[test]
    fn test_scan_wallpapers_in_tempdir() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "inerium-wall-scan-{}-{}",
            std::process::id(),
            nanos
        ));
        let dir_a = base.join("a");
        let dir_b = base.join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        fs::write(dir_a.join("zeta.PNG"), b"1").unwrap();
        fs::write(dir_a.join("alpha.jpg"), b"2").unwrap();
        fs::write(dir_a.join("ignore.txt"), b"3").unwrap();
        // Duplicate filename in dir_b should be deduplicated
        fs::write(dir_b.join("alpha.jpg"), b"dup").unwrap();
        fs::write(dir_b.join("beta.webp"), b"4").unwrap();

        let scanned = scan_wallpapers(&[dir_a.clone(), dir_b, dir_a]);
        let names: Vec<_> = scanned
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
            .collect();
        assert_eq!(names, vec!["alpha.jpg", "beta.webp", "zeta.PNG"]);

        let _ = fs::remove_dir_all(&base);
    }
}
