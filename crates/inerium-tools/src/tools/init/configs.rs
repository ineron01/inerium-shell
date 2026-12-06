//! Config & asset deployment for `inerium init` (3-zone ownership model).

use std::fs;
use std::path::Path;

fn copy_if_missing(src: &Path, dst: &Path, dry_run: bool) -> Result<bool, String> {
    if dst.exists() || dst.is_symlink() {
        if dry_run {
            println!("[SKIP existing] {}", dst.display());
        }
        return Ok(false);
    }
    if dry_run {
        println!("[CREATE] {} -> {}", src.display(), dst.display());
        return Ok(true);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    fs::copy(src, dst).map_err(|e| format!("copy {} -> {}: {e}", src.display(), dst.display()))?;
    Ok(true)
}

fn render_template_if_missing(
    tpl: &Path,
    dst: &Path,
    home: &Path,
    dry_run: bool,
) -> Result<(), String> {
    if !tpl.is_file() {
        return Ok(());
    }
    if dst.exists() || dst.is_symlink() {
        if dry_run {
            println!("[SKIP existing] {}", dst.display());
        }
        return Ok(());
    }
    if dry_run {
        println!("[CREATE] {} -> {} (template)", tpl.display(), dst.display());
        return Ok(());
    }
    let raw = fs::read_to_string(tpl).map_err(|e| format!("read {}: {e}", tpl.display()))?;
    let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
    let rendered = raw
        .replace("__HOME__", &home.display().to_string())
        .replace("__USER__", &user);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    fs::write(dst, rendered).map_err(|e| format!("write {}: {e}", dst.display()))?;
    Ok(())
}

/// Zone 1: Synchronizes `~/.config/hypr/inerium/*.lua` from the asset root without `.bak`.
pub fn sync_zone1(root: &Path, cfg_dir: &Path, dry_run: bool) -> Result<usize, String> {
    let src_dir = root.join("config/hypr/inerium");
    if !src_dir.is_dir() {
        return Err(format!("Zone 1 source directory not found: {}", src_dir.display()));
    }
    let dst_dir = cfg_dir.join("hypr/inerium");
    if !dry_run {
        fs::create_dir_all(&dst_dir).map_err(|e| format!("mkdir {}: {e}", dst_dir.display()))?;
    }

    let mut updated = 0usize;
    let entries = fs::read_dir(&src_dir).map_err(|e| format!("read {}: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        if !src.is_file() || src.extension().is_none_or(|e| e != "lua") {
            continue;
        }
        let dst = dst_dir.join(entry.file_name());
        if dst.is_symlink() {
            if dry_run {
                println!("[SKIP symlink] {}", dst.display());
            }
            continue;
        }
        let differs = !dst.exists()
            || fs::read(&src).ok() != fs::read(&dst).ok();
        if differs {
            updated += 1;
            if dry_run {
                println!("[UPDATE Zone 1] {} -> {}", src.display(), dst.display());
            } else {
                fs::copy(&src, &dst)
                    .map_err(|e| format!("copy {} -> {}: {e}", src.display(), dst.display()))?;
            }
        }
    }
    Ok(updated)
}

/// Checks whether any Zone 1 file (`hypr/inerium/*.lua`) is missing or differs from the asset root.
pub fn zone1_needs_sync(root: &Path, cfg_dir: &Path) -> Result<bool, String> {
    let src_dir = root.join("config/hypr/inerium");
    if !src_dir.is_dir() {
        return Err(format!("Zone 1 source directory not found: {}", src_dir.display()));
    }
    let dst_dir = cfg_dir.join("hypr/inerium");
    let entries = fs::read_dir(&src_dir).map_err(|e| format!("read {}: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        if !src.is_file() || src.extension().is_none_or(|e| e != "lua") {
            continue;
        }
        let dst = dst_dir.join(entry.file_name());
        let src_bytes = fs::read(&src).map_err(|e| format!("read {}: {e}", src.display()))?;
        match fs::read(&dst) {
            Ok(dst_bytes) if dst_bytes == src_bytes => {}
            _ => return Ok(true),
        }
    }
    Ok(false)
}

pub struct Zone3Result {
    pub waybar_created: bool,
    pub input_created: bool,
    pub monitors_created: bool,
}

/// Zone 3: Copies user-owned configs only if the destination file does not exist.
pub fn deploy_zone3_configs(
    root: &Path,
    cfg_dir: &Path,
    home: &Path,
    dry_run: bool,
) -> Result<Zone3Result, String> {
    let cfg_src = root.join("config");

    let static_files = [
        "environment.d/10-theme.conf",
        "gtk-3.0/gtk.css",
        "gtk-3.0/settings.ini",
        "gtk-4.0/gtk.css",
        "gtk-4.0/settings.ini",
        "kitty/kitty.conf",
        "mako/config",
        "mako/colors",
        "uwsm/env",
        "uwsm/env-hyprland",
        "waybar/colors.css",
        "btop/btop.conf",
        "fish/config.fish",
        "kdeglobals",
        "dolphinrc",
        "swayosd/style.css",
        "hypr/hyprland.lua",
        "hypr/hyprlock.conf",
        "hypr/hypridle.conf",
        "hypr/xdph.conf",
    ];
    for rel in static_files {
        let src = cfg_src.join(rel);
        if src.is_file() {
            copy_if_missing(&src, &cfg_dir.join(rel), dry_run)?;
        }
    }

    let waybar_created = copy_if_missing(
        &cfg_src.join("waybar/config.jsonc"),
        &cfg_dir.join("waybar/config.jsonc"),
        dry_run,
    )?;
    let _ = copy_if_missing(
        &cfg_src.join("waybar/style.css"),
        &cfg_dir.join("waybar/style.css"),
        dry_run,
    )?;

    // Globbed directories
    let glob_dirs = [
        ("kitty/themes", "conf"),
        ("rofi", "rasi"),
        ("fish/functions", "fish"),
        ("qt5ct/colors", "conf"),
        ("qt6ct/colors", "conf"),
    ];
    for (rel_dir, ext) in glob_dirs {
        let sdir = cfg_src.join(rel_dir);
        if let Ok(entries) = fs::read_dir(&sdir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().is_some_and(|e| e == ext) {
                    copy_if_missing(&p, &cfg_dir.join(rel_dir).join(entry.file_name()), dry_run)?;
                }
            }
        }
    }

    // Hyprland user config/*.lua
    let mut input_created = false;
    let mut monitors_created = false;
    let hypr_cfg_src = cfg_src.join("hypr/config");
    if let Ok(entries) = fs::read_dir(&hypr_cfg_src) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().is_some_and(|e| e == "lua") {
                let name = entry.file_name();
                let created = copy_if_missing(&p, &cfg_dir.join("hypr/config").join(&name), dry_run)?;
                if name == "input.lua" {
                    input_created = created;
                } else if name == "monitors.lua" {
                    monitors_created = created;
                }
            }
        }
    }

    // Templates (rendered only if destination missing)
    let templates = [
        ("qt5ct/qt5ct.conf.template", "qt5ct/qt5ct.conf"),
        ("qt6ct/qt6ct.conf.template", "qt6ct/qt6ct.conf"),
        ("swayosd/config.toml.template", "swayosd/config.toml"),
        ("hypr/hyprpaper.conf.template", "hypr/hyprpaper.conf"),
    ];
    for (tpl_rel, dst_rel) in templates {
        render_template_if_missing(&cfg_src.join(tpl_rel), &cfg_dir.join(dst_rel), home, dry_run)?;
    }

    // first-login.d scripts (excluding addon-managed steps)
    let fl_src = root.join("first-login.d");
    if fl_src.is_dir() && let Ok(entries) = fs::read_dir(&fl_src) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if matches!(name_s.as_ref(), "10-github" | "20-gdrive" | "30-novpn") {
                continue;
            }
            if p.is_file() {
                copy_if_missing(&p, &cfg_dir.join("inerium/first-login.d").join(&name), dry_run)?;
            }
        }
    }

    Ok(Zone3Result {
        waybar_created,
        input_created,
        monitors_created,
    })
}

/// Deploys optional addon configs and first-login steps only when their tools are installed.
pub fn deploy_conditional_addons<F>(
    root: &Path,
    cfg_dir: &Path,
    dry_run: bool,
    has_cmd: F,
) -> Result<(), String>
where
    F: Fn(&str) -> bool,
{
    if has_cmd("gh") {
        let src = root.join("first-login.d/10-github");
        if src.is_file() {
            copy_if_missing(&src, &cfg_dir.join("inerium/first-login.d/10-github"), dry_run)?;
        }
    }

    if has_cmd("rclone") {
        let items = [
            ("first-login.d/20-gdrive", "inerium/first-login.d/20-gdrive"),
            ("config/rclone/filter.txt", "rclone/filter.txt"),
            ("config/systemd/user/gdrive.service", "systemd/user/gdrive.service"),
        ];
        for (src_rel, dst_rel) in items {
            let src = root.join(src_rel);
            if src.is_file() {
                copy_if_missing(&src, &cfg_dir.join(dst_rel), dry_run)?;
            }
        }
    }

    if has_cmd("novpn") {
        let src = root.join("first-login.d/30-novpn");
        if src.is_file() {
            copy_if_missing(&src, &cfg_dir.join("inerium/first-login.d/30-novpn"), dry_run)?;
        }
    }

    Ok(())
}

/// Deploys one-shot themes, wallpapers (by sentinel), and KDE color schemes.
pub fn deploy_assets_with_sentinels(
    root: &Path,
    cfg_dir: &Path,
    data_dir: &Path,
    dry_run: bool,
) -> Result<(), String> {
    // 1. Themes (~/.config/inerium/themes/ with .themes_initialized)
    let themes_dst = cfg_dir.join("inerium/themes");
    let themes_sentinel = themes_dst.join(".themes_initialized");
    let legacy_sentinel = data_dir.join("inerium/.themes_initialized");

    if !themes_sentinel.exists() && !legacy_sentinel.exists() {
        let themes_src = root.join("themes");
        if themes_src.is_dir() {
            if !dry_run {
                fs::create_dir_all(&themes_dst)
                    .map_err(|e| format!("mkdir {}: {e}", themes_dst.display()))?;
            }
            if let Ok(entries) = fs::read_dir(&themes_src) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    let name = entry.file_name();
                    if p.is_file()
                        && (p.extension().is_some_and(|e| e == "toml")
                            || name == "template.toml.example")
                    {
                        copy_if_missing(&p, &themes_dst.join(name), dry_run)?;
                    }
                }
            }
            if dry_run {
                println!("[CREATE] {}", themes_sentinel.display());
            } else {
                fs::write(&themes_sentinel, b"")
                    .map_err(|e| format!("write {}: {e}", themes_sentinel.display()))?;
            }
        }
    } else if dry_run {
        println!("[SKIP existing] themes initialized ({})", themes_dst.display());
    }

    // 2. Wallpapers (~/.local/share/inerium/wallpapers/ with .wallpapers_initialized)
    let walls_dst = data_dir.join("inerium/wallpapers");
    let walls_sentinel = walls_dst.join(".wallpapers_initialized");
    if !walls_sentinel.exists() {
        let walls_src = [root.join("assets/wallpapers"), root.join("wallpapers")]
            .into_iter()
            .find(|p| p.is_dir());
        if let Some(src_dir) = walls_src {
            if !dry_run {
                fs::create_dir_all(&walls_dst)
                    .map_err(|e| format!("mkdir {}: {e}", walls_dst.display()))?;
            }
            if let Ok(entries) = fs::read_dir(&src_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        copy_if_missing(&p, &walls_dst.join(entry.file_name()), dry_run)?;
                    }
                }
            }
            if dry_run {
                println!("[CREATE] {}", walls_sentinel.display());
            } else {
                fs::write(&walls_sentinel, b"")
                    .map_err(|e| format!("write {}: {e}", walls_sentinel.display()))?;
            }
        }
    } else if dry_run {
        println!("[SKIP existing] wallpapers initialized ({})", walls_dst.display());
    }

    // 3. KDE color-schemes (never overwrite existing)
    let cs_dst = data_dir.join("color-schemes");
    let cs_src = [
        root.join("local/share/color-schemes"),
        root.join("color-schemes"),
    ]
    .into_iter()
    .find(|p| p.is_dir());
    if let Some(src_dir) = cs_src && let Ok(entries) = fs::read_dir(&src_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().is_some_and(|e| e == "colors") {
                copy_if_missing(&p, &cs_dst.join(entry.file_name()), dry_run)?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deploy_conditional_addons() {
        let base = std::env::temp_dir().join(format!("inerium-addons-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");

        for rel in [
            "first-login.d/10-github",
            "first-login.d/20-gdrive",
            "first-login.d/30-novpn",
            "config/rclone/filter.txt",
            "config/systemd/user/gdrive.service",
        ] {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"test\n").unwrap();
        }

        // 1. None installed -> nothing deployed
        let cfg_none = base.join("cfg_none");
        deploy_conditional_addons(&root, &cfg_none, false, |_| false).unwrap();
        assert!(!cfg_none.join("inerium/first-login.d/10-github").exists());
        assert!(!cfg_none.join("inerium/first-login.d/20-gdrive").exists());
        assert!(!cfg_none.join("inerium/first-login.d/30-novpn").exists());
        assert!(!cfg_none.join("rclone/filter.txt").exists());
        assert!(!cfg_none.join("systemd/user/gdrive.service").exists());

        // 2. Only rclone installed -> only rclone assets deployed
        let cfg_rclone = base.join("cfg_rclone");
        deploy_conditional_addons(&root, &cfg_rclone, false, |c| c == "rclone").unwrap();
        assert!(cfg_rclone.join("inerium/first-login.d/20-gdrive").is_file());
        assert!(cfg_rclone.join("rclone/filter.txt").is_file());
        assert!(cfg_rclone.join("systemd/user/gdrive.service").is_file());
        assert!(!cfg_rclone.join("inerium/first-login.d/10-github").exists());
        assert!(!cfg_rclone.join("inerium/first-login.d/30-novpn").exists());

        // 3. gh + novpn installed -> only 10-github & 30-novpn deployed
        let cfg_gh_novpn = base.join("cfg_gh_novpn");
        deploy_conditional_addons(&root, &cfg_gh_novpn, false, |c| matches!(c, "gh" | "novpn"))
            .unwrap();
        assert!(cfg_gh_novpn.join("inerium/first-login.d/10-github").is_file());
        assert!(cfg_gh_novpn.join("inerium/first-login.d/30-novpn").is_file());
        assert!(!cfg_gh_novpn.join("inerium/first-login.d/20-gdrive").exists());
        assert!(!cfg_gh_novpn.join("rclone/filter.txt").exists());
        assert!(!cfg_gh_novpn.join("systemd/user/gdrive.service").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_sync_zone1_and_needs_sync_symlink_protection() {
        let base = std::env::temp_dir().join(format!("inerium-z1-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");
        let cfg = base.join("cfg");
        let src_z1 = root.join("config/hypr/inerium");
        let dst_z1 = cfg.join("hypr/inerium");
        fs::create_dir_all(&src_z1).unwrap();
        fs::create_dir_all(&dst_z1).unwrap();

        let src_rules = src_z1.join("rules.lua");
        let src_extra = src_z1.join("extra.lua");
        fs::write(&src_rules, b"-- new rules\n").unwrap();
        fs::write(&src_extra, b"-- extra\n").unwrap();

        assert!(zone1_needs_sync(&root, &cfg).unwrap());

        let updated = sync_zone1(&root, &cfg, false).unwrap();
        assert_eq!(updated, 2);
        assert!(!zone1_needs_sync(&root, &cfg).unwrap());

        // Replace rules.lua with a symlink pointing to a different content
        let sym_target = base.join("custom_rules.lua");
        fs::write(&sym_target, b"-- custom symlinked rules\n").unwrap();
        let dst_rules = dst_z1.join("rules.lua");
        fs::remove_file(&dst_rules).unwrap();
        std::os::unix::fs::symlink(&sym_target, &dst_rules).unwrap();

        assert!(zone1_needs_sync(&root, &cfg).unwrap());
        let updated_after = sync_zone1(&root, &cfg, false).unwrap();
        assert_eq!(updated_after, 0);
        assert!(dst_rules.is_symlink());
        assert_eq!(fs::read(&sym_target).unwrap(), b"-- custom symlinked rules\n");

        let _ = fs::remove_dir_all(&base);
    }
}
