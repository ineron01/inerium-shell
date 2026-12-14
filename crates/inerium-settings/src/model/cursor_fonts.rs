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
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use inerium_theme::{
    load_appearance_config, normalize_cursor_theme, normalize_font_name, save_appearance_config,
};

use super::SetupPaths;

pub const DEFAULT_CURSOR_THEME: &str = "Bibata-Modern-Ice";
pub const DEFAULT_CURSOR_SIZE: u32 = 24;
pub const CURSOR_SIZE_PRESETS: &[u32] = &[16, 20, 24, 28, 32, 36, 48, 64];

pub fn cursor_search_dirs() -> Vec<PathBuf> {
    vec![
        inerium_hw::sysfs::data_dir().join("icons"),
        inerium_hw::sysfs::home_dir().join(".icons"),
        PathBuf::from("/usr/local/share/icons"),
        PathBuf::from("/usr/share/icons"),
    ]
}

pub fn scan_cursor_themes_in(dirs: &[PathBuf]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut themes = Vec::new();

    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || !path.join("cursors").is_dir() {
                continue;
            }
            let Some(raw_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(name) = normalize_cursor_theme(raw_name) else {
                continue;
            };
            if seen.insert(name.clone()) {
                themes.push(name);
            }
        }
    }

    themes.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    themes
}

pub fn discover_cursor_themes() -> Vec<String> {
    scan_cursor_themes_in(&cursor_search_dirs())
}

fn parse_env_var_value(content: &str, key: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        if let Some(rest) = body.strip_prefix(key)
            && let Some(val) = rest.trim_start().strip_prefix('=')
        {
            let unquoted = val
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_string();
            if !unquoted.is_empty() {
                return Some(unquoted);
            }
        }
    }
    None
}

fn parse_ini_key_in_section(content: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == section;
            continue;
        }
        if !in_section || trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';')
        {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(key)
            && let Some(val) = rest.trim_start().strip_prefix('=')
        {
            let cleaned = val.trim().to_string();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

pub fn read_current_cursor_settings(paths: &SetupPaths) -> (String, u32) {
    let cfg = load_appearance_config();
    let mut theme = cfg.cursor_theme;
    let mut size = cfg.cursor_size;

    if (theme.is_none() || size.is_none())
        && let Ok(env_content) = fs::read_to_string(paths.config_home.join("uwsm/env-hyprland"))
    {
        if theme.is_none() {
            theme = parse_env_var_value(&env_content, "HYPRCURSOR_THEME")
                .and_then(|v| normalize_cursor_theme(&v));
        }
        if size.is_none() {
            size = parse_env_var_value(&env_content, "HYPRCURSOR_SIZE")
                .and_then(|v| v.parse::<u32>().ok())
                .map(|s| s.clamp(16, 64));
        }
    }

    if (theme.is_none() || size.is_none())
        && let Ok(gtk_content) = fs::read_to_string(paths.config_home.join("gtk-3.0/settings.ini"))
    {
        if theme.is_none() {
            theme = parse_ini_key_in_section(&gtk_content, "[Settings]", "gtk-cursor-theme-name")
                .and_then(|v| normalize_cursor_theme(&v));
        }
        if size.is_none() {
            size = parse_ini_key_in_section(&gtk_content, "[Settings]", "gtk-cursor-theme-size")
                .and_then(|v| v.parse::<u32>().ok())
                .map(|s| s.clamp(16, 64));
        }
    }

    (
        theme.unwrap_or_else(|| DEFAULT_CURSOR_THEME.to_string()),
        size.unwrap_or(DEFAULT_CURSOR_SIZE).clamp(16, 64),
    )
}

pub fn write_regular_config(path: &Path, content: &str) -> Result<bool, String> {
    if path.is_symlink() {
        return Ok(false);
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("inerium"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = fs::File::create(&tmp_path)
        .map_err(|e| format!("Failed creating {}: {e}", tmp_path.display()))?;
    if let Err(e) = file.write_all(content.as_bytes()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed writing {}: {e}", tmp_path.display()));
    }
    if let Err(e) = file.sync_all() {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed syncing {}: {e}", tmp_path.display()));
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed renaming to {}: {e}", path.display()));
    }
    Ok(true)
}

pub fn patch_env_cursor_file(content: &str, theme: &str, size: u32, with_export: bool) -> String {
    let prefix = if with_export { "export " } else { "" };
    let size_str = size.to_string();
    let targets = [
        ("HYPRCURSOR_THEME", format!("{prefix}HYPRCURSOR_THEME=\"{theme}\"")),
        ("HYPRCURSOR_SIZE", format!("{prefix}HYPRCURSOR_SIZE=\"{size_str}\"")),
        ("XCURSOR_THEME", format!("{prefix}XCURSOR_THEME=\"{theme}\"")),
        ("XCURSOR_SIZE", format!("{prefix}XCURSOR_SIZE=\"{size_str}\"")),
    ];
    let mut seen = [false; 4];
    let mut out = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let mut replaced = false;
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            for (idx, (key, formatted)) in targets.iter().enumerate() {
                if let Some(rest) = body.strip_prefix(key)
                    && rest.trim_start().starts_with('=')
                {
                    out.push(formatted.clone());
                    if let Some(flag) = seen.get_mut(idx) {
                        *flag = true;
                    }
                    replaced = true;
                    break;
                }
            }
        }
        if !replaced {
            out.push(line.to_string());
        }
    }

    for (idx, (_, formatted)) in targets.iter().enumerate() {
        if !seen.get(idx).copied().unwrap_or(false) {
            out.push(formatted.clone());
        }
    }

    if out.is_empty() {
        String::new()
    } else {
        out.join("\n") + "\n"
    }
}

fn patch_ini_section_pairs(content: &str, section: &str, pairs: &[(&str, String)]) -> String {
    let mut out = Vec::new();
    let mut in_target = false;
    let mut found_section = false;
    let mut seen = vec![false; pairs.len()];

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_target {
                for (idx, (k, v)) in pairs.iter().enumerate() {
                    if !seen.get(idx).copied().unwrap_or(false) {
                        out.push(format!("{k}={v}"));
                    }
                }
                in_target = false;
            }
            if trimmed == section {
                in_target = true;
                found_section = true;
            }
            out.push(line.to_string());
            continue;
        }

        if in_target && !trimmed.is_empty() && !trimmed.starts_with('#') && !trimmed.starts_with(';')
        {
            let mut replaced = false;
            for (idx, (k, v)) in pairs.iter().enumerate() {
                if let Some(rest) = trimmed.strip_prefix(k)
                    && rest.trim_start().starts_with('=')
                {
                    out.push(format!("{k}={v}"));
                    if let Some(flag) = seen.get_mut(idx) {
                        *flag = true;
                    }
                    replaced = true;
                    break;
                }
            }
            if replaced {
                continue;
            }
        }

        out.push(line.to_string());
    }

    if in_target {
        for (idx, (k, v)) in pairs.iter().enumerate() {
            if !seen.get(idx).copied().unwrap_or(false) {
                out.push(format!("{k}={v}"));
            }
        }
    } else if !found_section {
        if !out.is_empty() && !out.last().is_some_and(|l| l.is_empty()) {
            out.push(String::new());
        }
        out.push(section.to_string());
        for (k, v) in pairs {
            out.push(format!("{k}={v}"));
        }
    }

    out.join("\n") + "\n"
}

pub fn patch_gtk_cursor_ini(content: &str, theme: &str, size: u32) -> String {
    patch_ini_section_pairs(
        content,
        "[Settings]",
        &[
            ("gtk-cursor-theme-name", theme.to_string()),
            ("gtk-cursor-theme-size", size.to_string()),
        ],
    )
}

pub fn patch_kcminputrc(content: &str, theme: &str, size: u32) -> String {
    patch_ini_section_pairs(
        content,
        "[Mouse]",
        &[
            ("cursorTheme", theme.to_string()),
            ("cursorSize", size.to_string()),
        ],
    )
}

pub fn patch_autostart_cursor_lua(content: &str, theme: &str, size: u32) -> String {
    let needle = "hyprctl setcursor ";
    let mut out = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("--") {
            out.push(line.to_string());
            continue;
        }
        if let Some(start) = line.find(needle) {
            let after_needle = start + needle.len();
            let rest = line.get(after_needle..).unwrap_or("");
            let mut end_offset = 0usize;
            let mut tokens = 0usize;
            let mut in_token = false;
            for (idx, ch) in rest.char_indices() {
                if ch == '"' || ch == '\'' || ch == ';' || ch == '&' || ch == ')' {
                    end_offset = idx;
                    break;
                }
                if ch.is_whitespace() {
                    if in_token {
                        in_token = false;
                        if tokens >= 2 {
                            end_offset = idx;
                            break;
                        }
                    }
                } else if !in_token {
                    in_token = true;
                    tokens += 1;
                }
                end_offset = idx + ch.len_utf8();
            }
            let prefix = line.get(..start).unwrap_or("");
            let suffix = rest.get(end_offset..).unwrap_or("");
            out.push(format!("{prefix}{needle}{theme} {size}{suffix}"));
        } else {
            out.push(line.to_string());
        }
    }

    if out.is_empty() {
        String::new()
    } else {
        out.join("\n") + "\n"
    }
}

fn spawn_quiet(cmd: &str, args: &[&str]) {
    let _ = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn apply_cursor_settings(paths: &SetupPaths, theme: &str, size: u32) -> Result<(), String> {
    let valid_theme = normalize_cursor_theme(theme)
        .ok_or_else(|| format!("Invalid cursor theme name: {theme}"))?;
    let valid_size = size.clamp(16, 64);

    let mut appearance = load_appearance_config();
    appearance.cursor_theme = Some(valid_theme.clone());
    appearance.cursor_size = Some(valid_size);
    save_appearance_config(&appearance)?;

    let env_hypr = paths.config_home.join("uwsm/env-hyprland");
    if env_hypr.exists() || env_hypr.parent().is_some_and(|p| p.exists()) {
        let existing = fs::read_to_string(&env_hypr).unwrap_or_default();
        let patched = patch_env_cursor_file(&existing, &valid_theme, valid_size, true);
        let _ = write_regular_config(&env_hypr, &patched)?;
    }

    let env_d = paths.config_home.join("environment.d/10-theme.conf");
    let existing_env_d = fs::read_to_string(&env_d).unwrap_or_default();
    let patched_env_d = patch_env_cursor_file(&existing_env_d, &valid_theme, valid_size, false);
    let _ = write_regular_config(&env_d, &patched_env_d)?;

    for sub in ["gtk-3.0/settings.ini", "gtk-4.0/settings.ini"] {
        let gtk_path = paths.config_home.join(sub);
        let existing = fs::read_to_string(&gtk_path).unwrap_or_default();
        let patched = patch_gtk_cursor_ini(&existing, &valid_theme, valid_size);
        let _ = write_regular_config(&gtk_path, &patched)?;
    }

    let kcm_path = paths.config_home.join("kcminputrc");
    let existing_kcm = fs::read_to_string(&kcm_path).unwrap_or_default();
    let patched_kcm = patch_kcminputrc(&existing_kcm, &valid_theme, valid_size);
    let _ = write_regular_config(&kcm_path, &patched_kcm)?;

    let autostart_path = paths.hypr_dir().join("config/autostart.lua");
    if autostart_path.is_file()
        && let Ok(existing_lua) = fs::read_to_string(&autostart_path)
    {
        let patched_lua = patch_autostart_cursor_lua(&existing_lua, &valid_theme, valid_size);
        if patched_lua != existing_lua && crate::system::validate_lua_syntax(&patched_lua).is_ok() {
            let _ = write_regular_config(&autostart_path, &patched_lua)?;
        }
    }

    let size_str = valid_size.to_string();
    spawn_quiet("hyprctl", &["setcursor", &valid_theme, &size_str]);
    spawn_quiet(
        "gsettings",
        &["set", "org.gnome.desktop.interface", "cursor-theme", &valid_theme],
    );
    spawn_quiet(
        "gsettings",
        &["set", "org.gnome.desktop.interface", "cursor-size", &size_str],
    );

    let env_args = [
        format!("HYPRCURSOR_THEME={valid_theme}"),
        format!("HYPRCURSOR_SIZE={size_str}"),
        format!("XCURSOR_THEME={valid_theme}"),
        format!("XCURSOR_SIZE={size_str}"),
    ];
    spawn_quiet(
        "systemctl",
        &[
            "--user",
            "set-environment",
            &env_args[0],
            &env_args[1],
            &env_args[2],
            &env_args[3],
        ],
    );
    spawn_quiet(
        "dbus-update-activation-environment",
        &[
            "--systemd",
            &env_args[0],
            &env_args[1],
            &env_args[2],
            &env_args[3],
        ],
    );

    Ok(())
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn is_archive_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_lowercase();
    [
        ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst", ".zip",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn collect_cursor_dirs(root: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > 2 {
        return;
    }
    let root_is_real_dir = fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_dir());
    if !root_is_real_dir {
        return;
    }
    let cursors_is_real_dir =
        fs::symlink_metadata(root.join("cursors")).is_ok_and(|m| m.file_type().is_dir());
    if cursors_is_real_dir
        && let Some(raw_name) = root.file_name().and_then(|n| n.to_str())
        && let Some(valid) = normalize_cursor_theme(raw_name)
    {
        out.push((valid, root.to_path_buf()));
        return;
    }
    if depth == 2 {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            collect_cursor_dirs(&entry.path(), depth + 1, out);
        }
    }
}

fn is_safe_relative_symlink_target(target: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    !target
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
}

fn copy_dir_safe(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Failed creating {}: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("Failed reading {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed reading dir entry: {e}"))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&src_path)
            .map_err(|e| format!("Failed stat {}: {e}", src_path.display()))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            if let Ok(target) = fs::read_link(&src_path)
                && is_safe_relative_symlink_target(&target)
            {
                let _ = symlink(&target, &dst_path);
            }
        } else if ft.is_dir() {
            copy_dir_safe(&src_path, &dst_path)?;
        } else if ft.is_file() {
            fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("Failed copying {}: {e}", src_path.display()))?;
        }
    }
    Ok(())
}

pub fn install_cursor_pack_from(
    source: &Path,
    dest_icons_dir: &Path,
) -> Result<Vec<String>, String> {
    let mut _temp_guard: Option<TempDirGuard> = None;
    let search_root = if source.is_dir() {
        source.to_path_buf()
    } else if source.is_file() && is_archive_path(source) {
        let tmp_dir = std::env::temp_dir().join(format!(
            "inerium-cursor-pack-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&tmp_dir)
            .map_err(|e| format!("Failed creating temp dir {}: {e}", tmp_dir.display()))?;
        let guard = TempDirGuard(tmp_dir.clone());

        let status = Command::new("bsdtar")
            .arg("-xf")
            .arg(source)
            .arg("-C")
            .arg(&tmp_dir)
            .arg("--no-same-owner")
            .arg("--no-same-permissions")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("Failed running bsdtar: {e}"))?;
        if !status.success() {
            return Err("Failed extracting cursor archive with bsdtar".to_string());
        }
        _temp_guard = Some(guard);
        tmp_dir
    } else {
        return Err(format!("Unsupported cursor source: {}", source.display()));
    };

    let mut found = Vec::new();
    collect_cursor_dirs(&search_root, 0, &mut found);
    if found.is_empty() {
        return Err("No valid cursor themes (with cursors/ directory) found".to_string());
    }

    fs::create_dir_all(dest_icons_dir)
        .map_err(|e| format!("Failed creating {}: {e}", dest_icons_dir.display()))?;

    let mut installed = Vec::new();
    let mut seen = HashSet::new();
    for (name, theme_src) in found {
        if !seen.insert(name.clone()) {
            continue;
        }
        let dest_theme = dest_icons_dir.join(&name);
        if let Ok(meta) = fs::symlink_metadata(&dest_theme)
            && meta.file_type().is_symlink()
        {
            return Err(format!(
                "Refusing to overwrite symlinked cursor theme {}",
                dest_theme.display()
            ));
        }

        let staging = dest_icons_dir.join(format!(".{name}.staging.{}", std::process::id()));
        if staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        if let Err(e) = copy_dir_safe(&theme_src, &staging) {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
        if dest_theme.exists()
            && let Err(e) = fs::remove_dir_all(&dest_theme)
        {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("Failed removing {}: {e}", dest_theme.display()));
        }
        if let Err(e) = fs::rename(&staging, &dest_theme) {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("Failed installing {}: {e}", dest_theme.display()));
        }
        installed.push(name);
    }

    installed.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    Ok(installed)
}

pub fn install_cursor_pack(source: &Path) -> Result<Vec<String>, String> {
    install_cursor_pack_from(source, &inerium_hw::sysfs::data_dir().join("icons"))
}

pub fn parse_fc_list_families(raw: &str) -> Vec<String> {
    let mut by_lower: BTreeMap<String, String> = BTreeMap::new();
    for line in raw.lines() {
        for part in line.split(',') {
            let Some(valid) = normalize_font_name(part) else {
                continue;
            };
            let key = valid.to_lowercase();
            by_lower.entry(key).or_insert(valid);
        }
    }
    by_lower.into_values().collect()
}

fn run_fc_list(args: &[&str]) -> Vec<String> {
    let Ok(output) = Command::new("fc-list")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    parse_fc_list_families(&raw)
}

pub fn discover_fonts() -> (Vec<String>, Vec<String>) {
    let ui_fonts = run_fc_list(&[":", "family"]);
    let mono_fonts = run_fc_list(&[":spacing=100", "family"]);
    (ui_fonts, mono_fonts)
}

pub fn apply_font_settings(
    font_ui: Option<String>,
    font_mono: Option<String>,
    font_size: Option<f32>,
) -> Result<(), String> {
    let mut appearance = load_appearance_config();
    appearance.font_ui = font_ui;
    appearance.font_mono = font_mono;
    appearance.font_size = font_size;
    save_appearance_config(&appearance)?;

    let current_id = inerium_theme::get_current_theme_id();
    inerium_theme::set_theme_by_id(&current_id).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "inerium-cf-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn scan_cursor_themes_in_deduplicates_and_ignores_non_cursor_dirs() {
        let root = unique_temp_dir("scan");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(dir_a.join("Bibata-Modern-Ice/cursors")).unwrap();
        fs::create_dir_all(dir_a.join("NotACursorTheme")).unwrap();
        fs::create_dir_all(dir_b.join("Adwaita/cursors")).unwrap();
        fs::create_dir_all(dir_b.join("Bibata-Modern-Ice/cursors")).unwrap();

        let found = scan_cursor_themes_in(&[dir_a, dir_b]);
        assert_eq!(found, vec!["Adwaita", "Bibata-Modern-Ice"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn patch_env_cursor_file_handles_export_and_plain() {
        let raw = "# Comment\nexport HYPRCURSOR_THEME=\"Old\"\nexport OTHER=\"1\"\n";
        let with_exp = patch_env_cursor_file(raw, "Bibata-Modern-Ice", 24, true);
        assert!(with_exp.contains("# Comment\n"));
        assert!(with_exp.contains("export HYPRCURSOR_THEME=\"Bibata-Modern-Ice\"\n"));
        assert!(with_exp.contains("export HYPRCURSOR_SIZE=\"24\"\n"));
        assert!(with_exp.contains("export XCURSOR_THEME=\"Bibata-Modern-Ice\"\n"));
        assert!(with_exp.contains("export XCURSOR_SIZE=\"24\"\n"));
        assert!(with_exp.contains("export OTHER=\"1\"\n"));

        let plain = patch_env_cursor_file("XCURSOR_SIZE=\"32\"\n", "Adwaita", 20, false);
        assert!(plain.contains("HYPRCURSOR_THEME=\"Adwaita\"\n"));
        assert!(plain.contains("HYPRCURSOR_SIZE=\"20\"\n"));
        assert!(plain.contains("XCURSOR_THEME=\"Adwaita\"\n"));
        assert!(plain.contains("XCURSOR_SIZE=\"20\"\n"));
    }

    #[test]
    fn patch_gtk_kcminputrc_and_autostart_lua() {
        let gtk = patch_gtk_cursor_ini("[Settings]\ngtk-theme-name=Dark\n", "Bibata", 28);
        assert!(gtk.contains("gtk-cursor-theme-name=Bibata\n"));
        assert!(gtk.contains("gtk-cursor-theme-size=28\n"));

        let kcm = patch_kcminputrc("[Keyboard]\nNumLock=0\n", "Bibata", 28);
        assert!(kcm.contains("[Mouse]\ncursorTheme=Bibata\ncursorSize=28\n"));

        let lua_in = "\
-- hyprctl setcursor OldTheme 99
hl.exec_once(\"hyprctl setcursor OldTheme 24\")
hl.exec_once(\"waybar\")
";
        let lua_out = patch_autostart_cursor_lua(lua_in, "Bibata-Modern-Ice", 32);
        assert!(lua_out.contains("-- hyprctl setcursor OldTheme 99\n"));
        assert!(lua_out.contains("hl.exec_once(\"hyprctl setcursor Bibata-Modern-Ice 32\")\n"));
        assert!(lua_out.contains("hl.exec_once(\"waybar\")\n"));
        assert!(crate::system::validate_lua_syntax(&lua_out).is_ok());
    }

    #[test]
    fn write_regular_config_refuses_symlink() {
        let root = unique_temp_dir("symlink");
        let target = root.join("real.conf");
        let link = root.join("link.conf");
        fs::write(&target, "original\n").unwrap();
        symlink(&target, &link).unwrap();

        let written = write_regular_config(&link, "overwritten\n").unwrap();
        assert!(!written);
        assert_eq!(fs::read_to_string(&target).unwrap(), "original\n");

        let regular = root.join("regular.conf");
        assert!(write_regular_config(&regular, "hello\n").unwrap());
        assert_eq!(fs::read_to_string(&regular).unwrap(), "hello\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_cursor_pack_from_installs_and_guards_symlinks() {
        let root = unique_temp_dir("install");
        let src_theme = root.join("src/CustomCursor");
        fs::create_dir_all(src_theme.join("cursors")).unwrap();
        fs::write(src_theme.join("cursors/left_ptr"), b"cursor-data").unwrap();
        symlink("left_ptr", src_theme.join("cursors/arrow")).unwrap();

        let dest = root.join("dest");
        let installed = install_cursor_pack_from(&src_theme, &dest).unwrap();
        assert_eq!(installed, vec!["CustomCursor"]);
        assert!(dest.join("CustomCursor/cursors/left_ptr").is_file());
        assert!(dest.join("CustomCursor/cursors/arrow").is_symlink());

        // Refuses to overwrite a symlinked destination theme
        let evil_target = root.join("evil_target");
        fs::create_dir_all(&evil_target).unwrap();
        let symlinked_dest = root.join("dest_sym");
        fs::create_dir_all(&symlinked_dest).unwrap();
        symlink(&evil_target, symlinked_dest.join("CustomCursor")).unwrap();
        assert!(install_cursor_pack_from(&src_theme, &symlinked_dest).is_err());

        // Fails on empty directory without cursors/
        let empty = root.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(install_cursor_pack_from(&empty, &dest).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_fc_list_families_splits_dedups_and_filters() {
        let raw = "\
Inter,Inter Variable
inter
JetBrainsMono Nerd Font,JetBrainsMono NF
Bad;Font
  ,
Roboto
";
        let families = parse_fc_list_families(raw);
        assert_eq!(
            families,
            vec![
                "Inter",
                "Inter Variable",
                "JetBrainsMono Nerd Font",
                "JetBrainsMono NF",
                "Roboto",
            ]
        );
    }
}
