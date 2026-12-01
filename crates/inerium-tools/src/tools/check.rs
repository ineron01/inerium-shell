//! System diagnostics (`inerium check [--fix]`, `inerium abi`).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use inerium_i18n::tr;

const INERIUM_BINS: &[&str] = &[
    "inerium-ctl",
    "inerium-shell",
    "inerium-setup",
    "inerium-polkit",
    "dolphin-convert",
    "inerium-camera",
    "inerium-greeter",
    "msi-fan-regulator",
];

const SHADOW_CHECK_BINS: &[&str] = &[
    "inerium",
    "inerium-ctl",
    "inerium-shell",
    "inerium-setup",
    "inerium-polkit",
    "dolphin-convert",
    "inerium-camera",
    "inerium-greeter",
    "msi-fan-regulator",
];

const CORE_USER_UNITS: &[&str] = &[
    "waybar.service",
    "mako.service",
    "hypr-ipc-bridge.service",
    "inerium-polkit.service",
    "inerium-popups.service",
    "inerium-osd-watcher.service",
];

const SHADOW_CHECK_UNITS: &[&str] = &[
    "waybar.service",
    "mako.service",
    "hypr-ipc-bridge.service",
    "inerium-polkit.service",
    "inerium-popups.service",
    "inerium-osd-watcher.service",
    "inerium-updates.service",
    "inerium-desktop-indexer.service",
    "inerium-camera-bridge.service",
];

#[derive(Default)]
struct CheckCounters {
    ok: usize,
    warn: usize,
    fail: usize,
}

impl CheckCounters {
    fn ok(&mut self, msg: &str) {
        self.ok += 1;
        println!("[OK]   {msg}");
    }

    fn warn(&mut self, msg: &str) {
        self.warn += 1;
        println!("[WARN] {msg}");
    }

    fn fail(&mut self, msg: &str) {
        self.fail += 1;
        eprintln!("[FAIL] {msg}");
    }
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn backup_file(path: &Path) -> Result<PathBuf, String> {
    let ts = unix_timestamp();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let bak = path.with_file_name(format!("{name}.bak.{ts}"));
    fs::copy(path, &bak).map_err(|e| format!("failed to backup {}: {e}", path.display()))?;
    Ok(bak)
}

/// Checks if mako config contains an active `include=` directive pointing to `mako/colors`.
pub fn mako_has_colors_include(content: &str) -> bool {
    content.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#')
            && trimmed.starts_with("include")
            && trimmed
                .split_once('=')
                .is_some_and(|(k, v)| k.trim() == "include" && v.contains("mako/colors"))
    })
}

/// Inserts `include=~/.config/mako/colors` at the end of the global section (before first `[section]`).
pub fn insert_mako_colors_include(content: &str) -> String {
    let include_line = "include=~/.config/mako/colors";
    let mut out = Vec::new();
    let mut inserted = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if !inserted && trimmed.starts_with('[') && trimmed.ends_with(']') {
            if out.last().is_some_and(|l: &&str| !l.trim().is_empty()) {
                out.push("");
            }
            out.push(include_line);
            out.push("");
            inserted = true;
        }
        out.push(line);
    }

    if !inserted {
        if out.last().is_some_and(|l: &&str| !l.trim().is_empty()) {
            out.push("");
        }
        out.push(include_line);
    }

    let mut joined = out.join("\n");
    if content.ends_with('\n') || !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Checks if `hyprland.lua` loads `inerium.rules` (ignoring Lua line comments).
pub fn hyprland_lua_has_inerium_rules(content: &str) -> bool {
    content.lines().any(|line| {
        let code = line.split("--").next().unwrap_or("").trim();
        !code.is_empty() && (code.contains("inerium.rules") || code.contains("inerium/rules"))
    })
}

/// Finds items present in both `system_dir` and any of `local_dirs`.
pub fn detect_shadowed_items(
    names: &[&str],
    system_dir: &Path,
    local_dirs: &[&Path],
) -> Vec<(String, PathBuf, PathBuf)> {
    let mut shadowed = Vec::new();
    for &name in names {
        let sys_path = system_dir.join(name);
        if !sys_path.exists() {
            continue;
        }
        for local_dir in local_dirs {
            let local_path = local_dir.join(name);
            if local_path.exists() {
                shadowed.push((name.to_string(), sys_path.clone(), local_path));
            }
        }
    }
    shadowed
}

fn check_abi(home: &Path, counters: &mut CheckCounters) {
    let search_dirs = [
        PathBuf::from("/usr/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".local/bin"),
    ];

    let mut seen_canon = HashSet::new();
    let mut checked = 0usize;

    for dir in &search_dirs {
        for &bin in INERIUM_BINS {
            let path = dir.join(bin);
            if !path.is_file() {
                continue;
            }
            let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen_canon.insert(canon) {
                continue;
            }
            checked += 1;

            let Ok(out) = Command::new("ldd").arg("-r").arg(&path).output() else {
                counters.warn(&format!("ldd failed to run on {}", path.display()));
                continue;
            };

            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let bad_lines: Vec<&str> = combined
                .lines()
                .filter(|l| l.contains("not found") || l.contains("undefined symbol"))
                .collect();

            if bad_lines.is_empty() {
                counters.ok(&format!("ABI: {}", path.display()));
            } else {
                counters.fail(&format!(
                    "ABI breakage in {}: {}",
                    path.display(),
                    bad_lines.join("; ")
                ));
            }
        }
    }

    if checked == 0 {
        counters.warn(tr(
            "ABI: no Inerium binaries found in /usr/bin, /usr/local/bin, or ~/.local/bin",
            "ABI: бинарники Inerium не найдены в /usr/bin, /usr/local/bin и ~/.local/bin",
        ));
    }
}

fn check_shadowing(home: &Path, counters: &mut CheckCounters) {
    let usr_bin = Path::new("/usr/bin");
    let local_bin = home.join(".local/bin");
    let usr_local_bin = Path::new("/usr/local/bin");

    let bin_shadows = detect_shadowed_items(
        SHADOW_CHECK_BINS,
        usr_bin,
        &[local_bin.as_path(), usr_local_bin],
    );
    for (name, sys_p, loc_p) in &bin_shadows {
        counters.warn(&format!(
            "{}: {} ({}) -> {} ({} '{}')",
            tr("Binary shadow", "Тень бинарника"),
            loc_p.display(),
            tr("local", "локальный"),
            sys_p.display(),
            tr("shadows pacman/AUR binary", "перекрывает пакетный бинарник из pacman/AUR"),
            name
        ));
    }

    let sys_units = Path::new("/usr/lib/systemd/user");
    let user_units = home.join(".config/systemd/user");
    let unit_shadows = detect_shadowed_items(
        SHADOW_CHECK_UNITS,
        sys_units,
        &[user_units.as_path()],
    );
    for (name, sys_p, loc_p) in &unit_shadows {
        counters.warn(&format!(
            "{}: {} -> {} ({} '{}')",
            tr("Unit shadow", "Тень systemd-юнита"),
            loc_p.display(),
            sys_p.display(),
            tr("overrides packaged unit", "перекрывает пакетный юнит"),
            name
        ));
    }

    if bin_shadows.is_empty() && unit_shadows.is_empty() {
        counters.ok(tr(
            "Shadowing: no local overrides shadowing system packages",
            "Тени: локальных перекрытий системных пакетов не обнаружено",
        ));
    }
}

fn check_config_bridges(cfg_dir: &Path, fix: bool, counters: &mut CheckCounters) {
    // 1. Mako config include
    let mako_cfg = cfg_dir.join("mako/config");
    if !mako_cfg.exists() {
        counters.warn(&format!("{} {}", tr("Missing", "Отсутствует"), mako_cfg.display()));
    } else if let Ok(content) = fs::read_to_string(&mako_cfg) {
        if mako_has_colors_include(&content) {
            counters.ok(tr(
                "Mako config includes ~/.config/mako/colors",
                "Конфиг Mako подключает ~/.config/mako/colors",
            ));
        } else if fix {
            match backup_file(&mako_cfg) {
                Ok(bak) => {
                    let patched = insert_mako_colors_include(&content);
                    if let Err(e) = fs::write(&mako_cfg, patched) {
                        counters.fail(&format!(
                            "{} {}: {e}",
                            tr("Failed to update", "Не удалось обновить"),
                            mako_cfg.display()
                        ));
                    } else {
                        counters.ok(&format!(
                            "{} {} ({}: {})",
                            tr("Added include=~/.config/mako/colors to", "Добавлен include=~/.config/mako/colors в"),
                            mako_cfg.display(),
                            tr("backup", "бэкап"),
                            bak.display()
                        ));
                    }
                }
                Err(e) => counters.fail(&e),
            }
        } else {
            counters.warn(&format!(
                "{} {} ({})",
                mako_cfg.display(),
                tr(
                    "missing 'include=~/.config/mako/colors'",
                    "не содержит 'include=~/.config/mako/colors'"
                ),
                tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
            ));
        }
    }

    // 2. Hyprland technical layer (Zone 1)
    let hypr_rules = cfg_dir.join("hypr/inerium/rules.lua");
    if hypr_rules.exists() {
        counters.ok(tr(
            "Hyprland technical layer exists (~/.config/hypr/inerium/rules.lua)",
            "Технический слой Hyprland присутствует (~/.config/hypr/inerium/rules.lua)",
        ));
    } else if fix {
        if let Some(root) = super::init::resolve_asset_root() {
            match super::init::configs::sync_zone1(&root, cfg_dir, false) {
                Ok(_) if hypr_rules.exists() => counters.ok(tr(
                    "Restored Hyprland technical layer (~/.config/hypr/inerium/*.lua)",
                    "Восстановлен технический слой Hyprland (~/.config/hypr/inerium/*.lua)",
                )),
                Ok(_) => counters.fail(&format!(
                    "{} {}",
                    tr("Missing", "Отсутствует"),
                    hypr_rules.display()
                )),
                Err(e) => counters.fail(&e),
            }
        } else {
            counters.fail(tr(
                "Missing ~/.config/hypr/inerium/rules.lua and asset root not found",
                "Отсутствует ~/.config/hypr/inerium/rules.lua и не найден каталог ассетов",
            ));
        }
    } else {
        counters.fail(&format!(
            "{} {} ({})",
            tr("Missing", "Отсутствует"),
            hypr_rules.display(),
            tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
        ));
    }

    let hypr_main = cfg_dir.join("hypr/hyprland.lua");
    if !hypr_main.exists() {
        counters.warn(&format!("{} {}", tr("Missing", "Отсутствует"), hypr_main.display()));
    } else if let Ok(content) = fs::read_to_string(&hypr_main) {
        if hyprland_lua_has_inerium_rules(&content) {
            counters.ok(tr(
                "Hyprland config loads inerium.rules",
                "Конфиг Hyprland подключает inerium.rules",
            ));
        } else {
            counters.warn(&format!(
                "{} {}; {}:\n       safe_require(\"inerium.rules\")",
                hypr_main.display(),
                tr("does not load inerium.rules", "не подключает inerium.rules"),
                tr("add this line manually", "добавьте эту строку вручную")
            ));
        }
    }

    // 3. Active theme & generated color files
    let theme_files = [
        cfg_dir.join("inerium/current.json"),
        cfg_dir.join("mako/colors"),
        cfg_dir.join("waybar/colors.css"),
        cfg_dir.join("hypr/config/colors.lua"),
    ];
    let missing_theme: Vec<&PathBuf> = theme_files.iter().filter(|p| !p.exists()).collect();
    if missing_theme.is_empty() {
        counters.ok(tr(
            "Theme state & generated color files present",
            "Состояние темы и сгенерированные цветовые файлы присутствуют",
        ));
    } else if fix {
        let cur_id = inerium_theme::get_current_theme_id();
        match inerium_theme::set_theme_by_id(&cur_id) {
            Ok(_) => counters.ok(&format!(
                "{} '{cur_id}'",
                tr("Regenerated theme files for", "Перегенерированы файлы темы для")
            )),
            Err(e) => counters.fail(&format!(
                "{}: {e}",
                tr("Failed to regenerate theme files", "Не удалось перегенерировать файлы темы")
            )),
        }
    } else {
        let list = missing_theme
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        counters.warn(&format!(
            "{}: {list} ({})",
            tr("Missing generated theme files", "Отсутствуют сгенерированные файлы темы"),
            tr("run 'inerium check --fix' or 'inerium-theme reload'", "запустите 'inerium check --fix' или 'inerium-theme reload'")
        ));
    }
}

fn check_systemd_units(fix: bool, counters: &mut CheckCounters) {
    for &unit in CORE_USER_UNITS {
        let Ok(out) = Command::new("systemctl")
            .args(["--user", "is-enabled", unit])
            .output()
        else {
            counters.warn(&format!(
                "{} {unit}",
                tr("systemctl --user unavailable while checking", "systemctl --user недоступен при проверке")
            ));
            return;
        };

        let status = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() || status == "enabled" || status == "static" {
            counters.ok(&format!("systemd --user: {unit} ({status})"));
        } else if fix {
            let en = Command::new("systemctl")
                .args(["--user", "enable", unit])
                .status();
            if en.is_ok_and(|s| s.success()) {
                counters.ok(&format!(
                    "systemd --user: {} {unit}",
                    tr("enabled", "включён")
                ));
            } else {
                counters.warn(&format!(
                    "systemd --user: {} {unit}",
                    tr("failed to enable", "не удалось включить")
                ));
            }
        } else {
            counters.warn(&format!(
                "systemd --user: {unit} -> '{status}' ({}: systemctl --user enable {unit})",
                tr("enable with", "включите командой")
            ));
        }
    }
}

pub fn run_check(fix: bool, abi_only: bool) -> i32 {
    let home = inerium_hw::sysfs::home_dir();
    let cfg_dir = inerium_hw::sysfs::config_dir();
    let mut counters = CheckCounters::default();

    println!(
        "{}",
        if abi_only {
            tr("=== Inerium ABI Check ===", "=== Проверка ABI Inerium ===")
        } else if fix {
            tr("=== Inerium System Check (--fix) ===", "=== Диагностика Inerium (--fix) ===")
        } else {
            tr("=== Inerium System Check ===", "=== Диагностика системы Inerium ===")
        }
    );

    check_abi(&home, &mut counters);

    if !abi_only {
        check_shadowing(&home, &mut counters);
        check_config_bridges(&cfg_dir, fix, &mut counters);
        check_systemd_units(fix, &mut counters);
    }

    println!(
        "\n{}: {} OK, {} WARN, {} FAIL",
        tr("Summary", "Итог"),
        counters.ok,
        counters.warn,
        counters.fail
    );

    if counters.fail > 0 { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mako_include_detection_and_insertion() {
        let without = "width=360\nanchor=top-right\n\n[urgency=low]\ndefault-timeout=3000\n";
        assert!(!mako_has_colors_include(without));

        let patched = insert_mako_colors_include(without);
        assert!(mako_has_colors_include(&patched));
        let inc_idx = patched.find("include=~/.config/mako/colors").unwrap();
        let sec_idx = patched.find("[urgency=low]").unwrap();
        assert!(inc_idx < sec_idx, "include must appear before first section");

        let no_sections = "width=360\nanchor=top-right\n";
        let patched_eof = insert_mako_colors_include(no_sections);
        assert!(mako_has_colors_include(&patched_eof));

        let commented = "# include=~/.config/mako/colors\nwidth=360\n";
        assert!(!mako_has_colors_include(commented));
    }

    #[test]
    fn test_hyprland_lua_detects_inerium_rules_ignoring_comments() {
        assert!(hyprland_lua_has_inerium_rules("safe_require(\"inerium.rules\")\n"));
        assert!(hyprland_lua_has_inerium_rules("require('inerium/rules')\n"));
        assert!(!hyprland_lua_has_inerium_rules("-- safe_require(\"inerium.rules\")\nsafe_require(\"config.keybinds\")\n"));
    }

    #[test]
    fn test_detect_shadowed_items_in_tempdirs() {
        let base = std::env::temp_dir().join(format!("inerium-check-test-{}", std::process::id()));
        let sys = base.join("usr_bin");
        let loc = base.join("local_bin");
        let _ = fs::create_dir_all(&sys);
        let _ = fs::create_dir_all(&loc);

        fs::write(sys.join("inerium-ctl"), b"").unwrap();
        fs::write(loc.join("inerium-ctl"), b"").unwrap();
        fs::write(sys.join("inerium-shell"), b"").unwrap();

        let shadows = detect_shadowed_items(&["inerium-ctl", "inerium-shell"], &sys, &[loc.as_path()]);
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].0, "inerium-ctl");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_check_fix_restores_zone1_rules_from_repo() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let base = std::env::temp_dir().join(format!("inerium-check-z1-{}", std::process::id()));
        let cfg = base.join("config");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&cfg).unwrap();

        assert!(!cfg.join("hypr/inerium/rules.lua").exists());
        super::super::init::configs::sync_zone1(repo_root, &cfg, false).unwrap();
        assert!(cfg.join("hypr/inerium/rules.lua").is_file());

        let _ = fs::remove_dir_all(&base);
    }
}
