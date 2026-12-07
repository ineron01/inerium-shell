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
    "inerium-settings",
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
    "inerium-settings",
    "inerium-setup",
    "inerium-polkit",
    "dolphin-convert",
    "inerium-camera",
    "inerium-greeter",
    "msi-fan-regulator",
    "hypr-ipc-bridge",
    "inerium-battery",
    "inerium-bluetooth",
    "inerium-clipboard",
    "inerium-clock",
    "inerium-dnd",
    "inerium-hotspot",
    "inerium-hwmon",
    "inerium-layout",
    "inerium-network",
    "inerium-osd-watcher",
    "inerium-popup",
    "inerium-updates",
    "inerium-wallpaper",
    "inerium-theme",
    "set-wallpaper",
    "inerium-askpass",
    "inerium-browser",
    "hypr-screenshot",
    "inerium-toggle-bluetooth",
    "inerium-toggle-network",
    "inerium-abi-check",
    "inerium-desktop-indexer",
    "phone-webcam",
    "phone-webcam-gui",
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

/// Finds the byte index of the first Lua `--` comment outside `'...'` and `"..."` string literals.
fn find_lua_comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for (pos, ch) in line.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch == '-' && bytes.get(pos + 1).copied() == Some(b'-') {
            return Some(pos);
        }
    }
    None
}

/// Returns `true` if any non-comment Lua code portion (before `--` outside strings) references `inerium-setup`.
pub fn autostart_lua_has_legacy_setup(content: &str) -> bool {
    content.lines().any(|line| {
        let code = match find_lua_comment_start(line) {
            Some(idx) => line.split_at(idx).0,
            None => line,
        };
        code.contains("inerium-setup")
    })
}

/// Replaces `inerium-setup` with `inerium-settings` only in non-comment Lua code (before `--` outside strings).
pub fn patch_autostart_lua_setup(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    for (idx, line) in content.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if let Some(comment_idx) = find_lua_comment_start(line) {
            let (code, comment) = line.split_at(comment_idx);
            out.push_str(&code.replace("inerium-setup", "inerium-settings"));
            out.push_str(comment);
        } else {
            out.push_str(&line.replace("inerium-setup", "inerium-settings"));
        }
    }
    if content.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Checks if `uwsm/env` has active (non-comment) `SUDO_ASKPASS` or `SSH_ASKPASS`
/// pointing to `$HOME/.local/bin/inerium-askpass` or `${HOME}/.local/bin/inerium-askpass`.
pub fn uwsm_env_has_legacy_askpass(content: &str) -> bool {
    content.lines().any(|line| legacy_askpass_key(line).is_some())
}

fn legacy_askpass_key(line: &str) -> Option<&'static str> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let rest = trimmed
        .strip_prefix("export")
        .map(str::trim_start)
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed);
    let (key, val) = rest.split_once('=')?;
    let key_name = match key.trim() {
        "SUDO_ASKPASS" => "SUDO_ASKPASS",
        "SSH_ASKPASS" => "SSH_ASKPASS",
        _ => return None,
    };
    let val = val.trim();
    if val.contains("$HOME/.local/bin/inerium-askpass")
        || val.contains("${HOME}/.local/bin/inerium-askpass")
    {
        Some(key_name)
    } else {
        None
    }
}

/// Replaces legacy `$HOME/.local/bin/inerium-askpass` assignments with PATH-based lookup.
pub fn patch_uwsm_env_askpass(content: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in content.lines() {
        match legacy_askpass_key(line) {
            Some("SUDO_ASKPASS") => out.push(
                "export SUDO_ASKPASS=\"$(command -v inerium-askpass || echo /usr/bin/inerium-askpass)\""
                    .to_string(),
            ),
            Some("SSH_ASKPASS") => out.push(
                "export SSH_ASKPASS=\"$(command -v inerium-askpass || echo /usr/bin/inerium-askpass)\""
                    .to_string(),
            ),
            _ => out.push(line.to_string()),
        }
    }
    let mut joined = out.join("\n");
    if content.ends_with('\n') && !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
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
            if local_path.exists() || local_path.is_symlink() {
                shadowed.push((name.to_string(), sys_path.clone(), local_path));
            }
        }
    }
    shadowed
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                let _ = out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Returns `true` only if `path` is a symlink pointing into `home/Repos` or a git+Cargo repo.
pub fn is_dev_repo_symlink(path: &Path, home: &Path) -> bool {
    if !path.is_symlink() {
        return false;
    }
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| match fs::read_link(path) {
        Ok(target) if target.is_relative() => {
            let joined = path.parent().map(|p| p.join(&target)).unwrap_or(target);
            normalize_lexical(&joined)
        }
        Ok(target) => normalize_lexical(&target),
        Err(_) => path.to_path_buf(),
    });
    if resolved.starts_with(home.join("Repos")) {
        return true;
    }
    let mut cur = resolved.parent();
    while let Some(dir) = cur {
        if dir.join(".git").exists() && dir.join("Cargo.toml").is_file() {
            return true;
        }
        cur = dir.parent();
    }
    false
}

/// Removes a shadowed file/symlink unless it is in `/usr/local/` or a dev repo symlink.
pub fn clean_shadow_path(path: &Path, home: &Path) -> Result<bool, String> {
    if path.starts_with("/usr/local") && !path.starts_with(home) {
        return Ok(false);
    }
    if is_dev_repo_symlink(path, home) {
        return Ok(false);
    }
    fs::remove_file(path).map_err(|e| format!("remove {}: {e}", path.display()))?;
    Ok(true)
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

fn check_shadowing(home: &Path, fix: bool, counters: &mut CheckCounters) {
    let usr_bin = Path::new("/usr/bin");
    let local_bin = home.join(".local/bin");
    let usr_local_bin = Path::new("/usr/local/bin");

    let bin_shadows = detect_shadowed_items(
        SHADOW_CHECK_BINS,
        usr_bin,
        &[local_bin.as_path(), usr_local_bin],
    );
    for (name, sys_p, loc_p) in &bin_shadows {
        if fix {
            match clean_shadow_path(loc_p, home) {
                Ok(true) => counters.ok(&format!(
                    "{}: {} ({} '{}')",
                    tr("Removed binary shadow", "Удалена тень бинарника"),
                    loc_p.display(),
                    tr("shadows", "перекрывал"),
                    name
                )),
                Ok(false) => counters.warn(&format!(
                    "{}: {} ({})",
                    tr("Protected binary shadow kept", "Защищённая тень бинарника сохранена"),
                    loc_p.display(),
                    tr("dev repo symlink or /usr/local", "симлинк из ~/Repos или /usr/local")
                )),
                Err(e) => counters.fail(&e),
            }
        } else {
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
    }

    let sys_units = Path::new("/usr/lib/systemd/user");
    let user_units = home.join(".config/systemd/user");
    let unit_shadows = detect_shadowed_items(
        SHADOW_CHECK_UNITS,
        sys_units,
        &[user_units.as_path()],
    );
    let mut unit_removed = false;
    for (name, sys_p, loc_p) in &unit_shadows {
        if fix {
            match clean_shadow_path(loc_p, home) {
                Ok(true) => {
                    unit_removed = true;
                    counters.ok(&format!(
                        "{}: {} ({} '{}')",
                        tr("Removed unit shadow", "Удалена тень systemd-юнита"),
                        loc_p.display(),
                        tr("overrides", "перекрывал"),
                        name
                    ));
                }
                Ok(false) => counters.warn(&format!(
                    "{}: {} ({})",
                    tr("Protected unit shadow kept", "Защищённая тень юнита сохранена"),
                    loc_p.display(),
                    tr("dev repo symlink", "симлинк из ~/Repos")
                )),
                Err(e) => counters.fail(&e),
            }
        } else {
            counters.warn(&format!(
                "{}: {} -> {} ({} '{}')",
                tr("Unit shadow", "Тень systemd-юнита"),
                loc_p.display(),
                sys_p.display(),
                tr("overrides packaged unit", "перекрывает пакетный юнит"),
                name
            ));
        }
    }

    if unit_removed {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
    }

    let sys_settings_desktop = Path::new("/usr/share/applications/inerium-settings.desktop");
    let loc_setup_desktop = inerium_hw::sysfs::data_dir().join("applications/inerium-setup.desktop");
    let desktop_shadow_exists =
        sys_settings_desktop.exists() && (loc_setup_desktop.exists() || loc_setup_desktop.is_symlink());
    if desktop_shadow_exists {
        if fix {
            match clean_shadow_path(&loc_setup_desktop, home) {
                Ok(true) => counters.ok(&format!(
                    "{}: {}",
                    tr("Removed legacy desktop file", "Удалён устаревший desktop-файл"),
                    loc_setup_desktop.display()
                )),
                Ok(false) => counters.warn(&format!(
                    "{}: {} ({})",
                    tr("Protected legacy desktop file kept", "Защищённый устаревший desktop-файл сохранён"),
                    loc_setup_desktop.display(),
                    tr("dev repo symlink", "симлинк из ~/Repos")
                )),
                Err(e) => counters.fail(&e),
            }
        } else {
            counters.warn(&format!(
                "{}: {} ({})",
                tr("Legacy desktop shadow", "Устаревший теневой desktop-файл"),
                loc_setup_desktop.display(),
                tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
            ));
        }
    }

    if bin_shadows.is_empty() && unit_shadows.is_empty() && !desktop_shadow_exists {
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
        } else if fix && mako_cfg.is_symlink() {
            counters.warn(&format!(
                "{} ({})",
                mako_cfg.display(),
                tr(
                    "symlink is not edited automatically",
                    "симлинк не редактируется автоматически"
                )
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
        if let Some(root) = super::init::resolve_asset_root() {
            match super::init::configs::zone1_needs_sync(&root, cfg_dir) {
                Ok(false) => counters.ok(tr(
                    "Hyprland technical layer is up to date (~/.config/hypr/inerium/*.lua)",
                    "Технический слой Hyprland актуален (~/.config/hypr/inerium/*.lua)",
                )),
                Ok(true) if hypr_rules.is_symlink() => counters.warn(&format!(
                    "{} ({})",
                    hypr_rules.display(),
                    tr(
                        "Zone 1 is outdated, but symlink is not edited automatically",
                        "Zone 1 устарел, но симлинк не редактируется автоматически"
                    )
                )),
                Ok(true) if fix => match super::init::configs::sync_zone1(&root, cfg_dir, false) {
                    Ok(_) => counters.ok(tr(
                        "Updated Hyprland technical layer (~/.config/hypr/inerium/*.lua)",
                        "Обновлён технический слой Hyprland (~/.config/hypr/inerium/*.lua)",
                    )),
                    Err(e) => counters.fail(&e),
                },
                Ok(true) => counters.warn(&format!(
                    "{} ({})",
                    tr(
                        "Hyprland technical layer (~/.config/hypr/inerium/*.lua) is outdated",
                        "Технический слой Hyprland (~/.config/hypr/inerium/*.lua) устарел"
                    ),
                    tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
                )),
                Err(e) => counters.warn(&e),
            }
        } else {
            counters.ok(tr(
                "Hyprland technical layer exists (~/.config/hypr/inerium/rules.lua)",
                "Технический слой Hyprland присутствует (~/.config/hypr/inerium/rules.lua)",
            ));
        }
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

    // 2b. Hyprland autostart.lua legacy inerium-setup -> inerium-settings
    let autostart_lua = cfg_dir.join("hypr/config/autostart.lua");
    if autostart_lua.exists()
        && let Ok(content) = fs::read_to_string(&autostart_lua)
        && autostart_lua_has_legacy_setup(&content)
    {
        if fix && autostart_lua.is_symlink() {
            counters.warn(&format!(
                "{} ({})",
                autostart_lua.display(),
                tr(
                    "symlink is not edited automatically",
                    "симлинк не редактируется автоматически"
                )
            ));
        } else if fix {
            match backup_file(&autostart_lua) {
                Ok(bak) => {
                    let patched = patch_autostart_lua_setup(&content);
                    if let Err(e) = fs::write(&autostart_lua, patched) {
                        counters.fail(&format!(
                            "{} {}: {e}",
                            tr("Failed to update", "Не удалось обновить"),
                            autostart_lua.display()
                        ));
                    } else {
                        counters.ok(&format!(
                            "{} {} ({}: {})",
                            tr("Migrated inerium-setup -> inerium-settings in", "Мигрирован inerium-setup -> inerium-settings в"),
                            autostart_lua.display(),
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
                autostart_lua.display(),
                tr(
                    "references legacy 'inerium-setup'",
                    "содержит устаревший вызов 'inerium-setup'"
                ),
                tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
            ));
        }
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

    // 4. UWSM env legacy askpass paths
    let uwsm_env = cfg_dir.join("uwsm/env");
    if uwsm_env.exists() && let Ok(content) = fs::read_to_string(&uwsm_env) {
        if uwsm_env_has_legacy_askpass(&content) {
            if fix && !uwsm_env.is_symlink() {
                match backup_file(&uwsm_env) {
                    Ok(bak) => {
                        let patched = patch_uwsm_env_askpass(&content);
                        if let Err(e) = fs::write(&uwsm_env, patched) {
                            counters.fail(&format!(
                                "{} {}: {e}",
                                tr("Failed to update", "Не удалось обновить"),
                                uwsm_env.display()
                            ));
                        } else {
                            counters.ok(&format!(
                                "{} {} ({}: {})",
                                tr("Updated askpass paths in", "Обновлены пути askpass в"),
                                uwsm_env.display(),
                                tr("backup", "бэкап"),
                                bak.display()
                            ));
                        }
                    }
                    Err(e) => counters.fail(&e),
                }
            } else if fix && uwsm_env.is_symlink() {
                counters.warn(&format!(
                    "{} ({})",
                    uwsm_env.display(),
                    tr(
                        "symlink is not edited automatically",
                        "симлинк не редактируется автоматически"
                    )
                ));
            } else {
                counters.warn(&format!(
                    "{} {} ({})",
                    uwsm_env.display(),
                    tr(
                        "contains legacy $HOME/.local/bin/inerium-askpass path",
                        "содержит устаревший путь $HOME/.local/bin/inerium-askpass"
                    ),
                    tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
                ));
            }
        } else {
            counters.ok(tr(
                "UWSM env askpass paths are up to date",
                "Пути askpass в UWSM env актуальны",
            ));
        }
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
        check_shadowing(&home, fix, &mut counters);
        check_config_bridges(&cfg_dir, fix, &mut counters);
        check_systemd_units(fix, &mut counters);

        let state_dir = super::init::state_dir();
        match super::init::read_state_version(&state_dir) {
            Some(v) if v >= super::init::CURRENT_STATE_VERSION => {
                counters.ok(&format!(
                    "{}: v{v}",
                    tr("State schema version", "Версия схемы состояния")
                ));
            }
            _ if fix && counters.fail == 0 => {
                match super::init::write_state_version(
                    &state_dir,
                    super::init::CURRENT_STATE_VERSION,
                    false,
                ) {
                    Ok(()) => counters.ok(&format!(
                        "{}: v{}",
                        tr("Updated state schema version to", "Обновлена версия схемы состояния до"),
                        super::init::CURRENT_STATE_VERSION
                    )),
                    Err(e) => counters.fail(&e),
                }
            }
            _ => counters.warn(&format!(
                "{} ({})",
                tr(
                    "State schema version missing or outdated",
                    "Версия схемы состояния отсутствует или устарела"
                ),
                tr("run 'inerium check --fix'", "запустите 'inerium check --fix'")
            )),
        }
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

    #[test]
    fn test_uwsm_env_legacy_askpass_detection_and_patch() {
        let sample = "\
# comment about SUDO_ASKPASS=$HOME/.local/bin/inerium-askpass
export EDITOR=nvim
export SUDO_ASKPASS=\"$HOME/.local/bin/inerium-askpass\"
SSH_ASKPASS=${HOME}/.local/bin/inerium-askpass
export PATH=\"$HOME/.local/bin:$PATH\"
";
        assert!(uwsm_env_has_legacy_askpass(sample));

        let patched = patch_uwsm_env_askpass(sample);
        assert!(!uwsm_env_has_legacy_askpass(&patched));
        assert!(patched.contains("# comment about SUDO_ASKPASS=$HOME/.local/bin/inerium-askpass"));
        assert!(patched.contains("export EDITOR=nvim"));
        assert!(patched.contains("export PATH=\"$HOME/.local/bin:$PATH\""));
        assert!(patched.contains(
            "export SUDO_ASKPASS=\"$(command -v inerium-askpass || echo /usr/bin/inerium-askpass)\""
        ));
        assert!(patched.contains(
            "export SSH_ASKPASS=\"$(command -v inerium-askpass || echo /usr/bin/inerium-askpass)\""
        ));
    }

    #[test]
    fn test_is_dev_repo_symlink_and_clean_shadow_path() {
        let base = std::env::temp_dir().join(format!("inerium-shadow-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        let dev_bin = home.join("Repos/inerium-shell/target/release/inerium-ctl");
        let ext_bin = base.join("opt/inerium-ctl");
        let local_bin = home.join(".local/bin");

        fs::create_dir_all(dev_bin.parent().unwrap()).unwrap();
        fs::create_dir_all(ext_bin.parent().unwrap()).unwrap();
        fs::create_dir_all(&local_bin).unwrap();
        fs::write(&dev_bin, b"dev").unwrap();
        fs::write(&ext_bin, b"ext").unwrap();

        let sym_dev = local_bin.join("inerium-ctl-dev");
        let sym_ext = local_bin.join("inerium-ctl-ext");
        let reg_file = local_bin.join("inerium-ctl-reg");
        std::os::unix::fs::symlink(&dev_bin, &sym_dev).unwrap();
        std::os::unix::fs::symlink(&ext_bin, &sym_ext).unwrap();
        fs::write(&reg_file, b"reg").unwrap();

        assert!(is_dev_repo_symlink(&sym_dev, &home));
        assert!(!is_dev_repo_symlink(&sym_ext, &home));
        assert!(!is_dev_repo_symlink(&reg_file, &home));

        assert!(!clean_shadow_path(&sym_dev, &home).unwrap());
        assert!(sym_dev.is_symlink(), "dev repo symlink must be preserved");

        assert!(clean_shadow_path(&sym_ext, &home).unwrap());
        assert!(!sym_ext.exists() && !sym_ext.is_symlink());

        assert!(clean_shadow_path(&reg_file, &home).unwrap());
        assert!(!reg_file.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_autostart_lua_legacy_setup_detection_and_patch() {
        let sample = "\
-- legacy comment: inerium-setup --first-login
hl.exec_once(\"inerium-setup --first-login\") -- keep inerium-setup in comment
hl.exec_cmd(\"uwsm app -- inerium-setup --autostart\")
hl.exec_cmd(\"uwsm app -- inerium-setup --autostart\") -- keep inerium-setup in comment
hl.exec_cmd(\"echo \\\"quoted\\\" -- inerium-setup\") -- comment inerium-setup
hl.exec_once(\"waybar\")
";
        assert!(autostart_lua_has_legacy_setup(sample));

        let patched = patch_autostart_lua_setup(sample);
        assert!(!autostart_lua_has_legacy_setup(&patched));
        assert!(patched.contains("-- legacy comment: inerium-setup --first-login"));
        assert!(patched.contains("hl.exec_once(\"inerium-settings --first-login\") -- keep inerium-setup in comment"));
        assert!(patched.contains("hl.exec_cmd(\"uwsm app -- inerium-settings --autostart\")\n"));
        assert!(patched.contains("hl.exec_cmd(\"uwsm app -- inerium-settings --autostart\") -- keep inerium-setup in comment"));
        assert!(patched.contains("hl.exec_cmd(\"echo \\\"quoted\\\" -- inerium-settings\") -- comment inerium-setup"));
        assert!(patched.contains("hl.exec_once(\"waybar\")"));
        assert!(patched.ends_with('\n'));
    }
}
