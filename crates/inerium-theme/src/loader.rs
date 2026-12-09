//! Theme discovery, directory scanning, and TOML deserialization.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::model::ThemeConfig;

pub const EMBEDDED_DRAGON: &str = include_str!("../../../themes/kanagawa-dragon.toml");
pub const EMBEDDED_INERIUM_LIGHT: &str = include_str!("../../../themes/inerium-light.toml");

/// Deserializes a theme from TOML string.
pub fn parse_theme_toml(content: &str) -> Result<ThemeConfig, String> {
    toml::from_str::<ThemeConfig>(content).map_err(|e| format!("Failed to parse theme TOML: {e}"))
}

/// Serializes a theme configuration into pretty TOML with a trailing newline.
pub fn serialize_theme_toml(theme: &ThemeConfig) -> Result<String, String> {
    let mut out = toml::to_string_pretty(theme)
        .map_err(|e| format!("Failed to serialize theme TOML: {e}"))?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Atomically writes a theme TOML file, refusing to overwrite symlinks.
pub fn save_theme_toml_to(path: &Path, theme: &ThemeConfig) -> Result<(), String> {
    if path.is_symlink() {
        return Err(format!(
            "Refusing to overwrite symlinked theme file: {}",
            path.display()
        ));
    }
    let content = serialize_theme_toml(theme)?;
    crate::apply::atomic_write(path, &content)
        .map_err(|e| format!("Failed to write theme file {}: {e}", path.display()))
}

pub fn get_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn scan_dir_for_themes(dir: &Path, map: &mut BTreeMap<String, ThemeConfig>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.extension().is_some_and(|e| e == "toml")
                && let Ok(content) = fs::read_to_string(&path)
                && let Ok(c) = parse_theme_toml(&content)
            {
                map.insert(c.theme.id.clone(), c);
            }
        }
    }
}

pub fn get_user_themes_dir() -> PathBuf {
    get_home().join(".config/inerium/themes")
}

pub fn get_available_theme_roots() -> Vec<PathBuf> {
    vec![get_user_themes_dir()]
}

pub fn load_available_themes() -> BTreeMap<String, ThemeConfig> {
    let mut map = BTreeMap::new();
    let user_dir = get_user_themes_dir();
    if user_dir.exists() {
        scan_dir_for_themes(&user_dir, &mut map);
        return map;
    }

    // Embedded fallbacks when ~/.config/inerium/themes does not exist yet
    if let Ok(c) = parse_theme_toml(EMBEDDED_DRAGON) {
        map.insert(c.theme.id.clone(), c);
    }
    if let Ok(c) = parse_theme_toml(EMBEDDED_INERIUM_LIGHT) {
        map.insert(c.theme.id.clone(), c);
    }

    map
}

pub fn is_valid_theme_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn resolve_theme_alias(input_id: &str) -> &str {
    match input_id {
        "dark" | "dragon" => "kanagawa-dragon",
        "light" => "inerium-light",
        "lotus" => "kanagawa-lotus",
        "wave" => "kanagawa-wave",
        "mocha" => "catppuccin-mocha",
        "latte" => "catppuccin-latte",
        "tokyo" | "tokyonight" => "tokyo-night",
        "gruvbox" => "gruvbox-dark",
        other => other,
    }
}

pub fn get_current_theme_id() -> String {
    let home = get_home();
    let cur_json = home.join(".config/inerium/current.json");
    if let Ok(content) = fs::read_to_string(&cur_json)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
        && let Some(id) = val.get("id").and_then(|v| v.as_str())
    {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    // Fallback: gsettings color-scheme
    if let Ok(output) = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
    {
        let s = String::from_utf8_lossy(&output.stdout);
        if s.contains("prefer-light") {
            return "inerium-light".to_string();
        }
    }

    "kanagawa-dragon".to_string()
}

pub fn load_theme_by_id(id: &str) -> Result<ThemeConfig, String> {
    let resolved = resolve_theme_alias(id);
    let available = load_available_themes();
    available.get(resolved).cloned().ok_or_else(|| {
        inerium_i18n::tr("Theme '{}' not found.", "Тема '{}' не найдена.").replace("{}", resolved)
    })
}

pub fn resolve_status_theme<'a>(
    cur_id: &str,
    all_themes: &'a BTreeMap<String, ThemeConfig>,
) -> Option<&'a ThemeConfig> {
    let resolved = resolve_theme_alias(cur_id);
    all_themes
        .get(resolved)
        .or_else(|| all_themes.get(cur_id))
        .or_else(|| all_themes.get("kanagawa-dragon"))
}

pub fn resolve_toggle_target_id(
    cur_id: &str,
    all_themes: &BTreeMap<String, ThemeConfig>,
    active_themes: &BTreeMap<String, ThemeConfig>,
) -> &'static str {
    let cur_theme = resolve_status_theme(cur_id, all_themes);
    let is_dark = cur_theme.map(|t| t.theme.variant == "dark").unwrap_or(true);

    if is_dark {
        if active_themes.contains_key("inerium-light") {
            "inerium-light"
        } else {
            "kanagawa-lotus"
        }
    } else {
        "kanagawa-dragon"
    }
}

/// Resolves a theme by ID or alias and applies it.
pub fn set_theme_by_id(id: &str) -> Result<ThemeConfig, String> {
    let input_id = id.trim().to_lowercase();
    let target_id = resolve_theme_alias(&input_id);
    let target = load_theme_by_id(target_id)?;
    crate::apply::apply_theme(&target);
    Ok(target)
}

/// Toggles between dark and light variants of the active theme and applies it.
pub fn toggle_theme() -> Result<ThemeConfig, String> {
    let cur_id = get_current_theme_id();
    let active_themes = load_available_themes();
    let target_id = resolve_toggle_target_id(&cur_id, &active_themes, &active_themes);

    let target = active_themes
        .get(target_id)
        .cloned()
        .ok_or_else(|| format!("target palette '{target_id}' not found"))?;

    crate::apply::apply_theme(&target);
    Ok(target)
}

pub fn get_fallback_theme(dark: bool) -> ThemeConfig {
    let id = if dark { "kanagawa-dragon" } else { "inerium-light" };
    load_theme_by_id(id).unwrap_or_else(|_| {
        let raw = if dark { EMBEDDED_DRAGON } else { EMBEDDED_INERIUM_LIGHT };
        parse_theme_toml(raw).expect("Embedded fallback theme must be valid TOML")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scan_dir_respects_deleted_themes() {
        let temp_base = std::env::temp_dir().join(format!("inerium-test-theme-{}", std::process::id()));
        let user_dir = temp_base.join("themes");
        let _ = fs::create_dir_all(&user_dir);

        let mut cfg = parse_theme_toml(EMBEDDED_DRAGON).unwrap();
        cfg.theme.id = "custom-test".to_string();
        let theme_file = user_dir.join("custom-test.toml");
        fs::write(&theme_file, toml::to_string(&cfg).unwrap()).unwrap();

        let mut map = BTreeMap::new();
        scan_dir_for_themes(&user_dir, &mut map);
        assert!(map.contains_key("custom-test"));

        let _ = fs::remove_file(&theme_file);
        let mut map_after = BTreeMap::new();
        scan_dir_for_themes(&user_dir, &mut map_after);
        assert!(!map_after.contains_key("custom-test"));

        let _ = fs::remove_dir_all(&temp_base);
    }

    #[test]
    fn test_all_bundled_themes_validity() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let themes_dir = repo_root.join("themes");

        let mut theme_paths = vec![themes_dir.join("template.toml.example")];

        for entry in fs::read_dir(&themes_dir).expect("read themes dir").flatten() {
            if entry.path().extension().is_some_and(|e| e == "toml") {
                theme_paths.push(entry.path());
            }
        }

        assert!(theme_paths.len() >= 10, "Expected at least 10 themes to validate");

        for path in theme_paths {
            let filename = path.file_name().unwrap().to_string_lossy();
            let content = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("Failed to read theme file {}: {e}", path.display()));

            let theme = parse_theme_toml(&content)
                .unwrap_or_else(|e| panic!("Failed to parse theme {}: {e}", path.display()));

            // 1. Meta validation
            assert!(!theme.theme.id.trim().is_empty(), "Empty id in {filename}");
            assert!(!theme.theme.name.trim().is_empty(), "Empty name in {filename}");
            assert!(!theme.theme.author.trim().is_empty(), "Empty author in {filename}");
            assert!(
                theme.theme.variant == "dark" || theme.theme.variant == "light",
                "Variant must be dark or light in {filename}, got: {}",
                theme.theme.variant
            );

            // 2. Typography validation: standard font size must be 11.0
            let typo = theme.typography.as_ref().unwrap_or_else(|| panic!("Missing typography in {filename}"));
            assert_eq!(
                typo.get_size(),
                11.0,
                "Font size in {filename} must be 11.0, got: {}",
                typo.get_size()
            );
            assert!(!typo.get_ui_font().is_empty(), "Empty UI font in {filename}");
            assert!(!typo.get_mono_font().is_empty(), "Empty Mono font in {filename}");

            // 3. Palette validation: verify required colors are not empty
            assert!(!theme.palette.bg_canvas.is_empty(), "Empty bg_canvas in {filename}");
            assert!(!theme.palette.bg_surface.is_empty(), "Empty bg_surface in {filename}");
            assert!(!theme.palette.border_subtle.is_empty(), "Empty border_subtle in {filename}");
            assert!(!theme.palette.border_active.is_empty(), "Empty border_active in {filename}");
            assert!(!theme.palette.text_primary.is_empty(), "Empty text_primary in {filename}");
            assert!(!theme.palette.text_heading.is_empty(), "Empty text_heading in {filename}");
            assert!(!theme.palette.accent_green.is_empty(), "Empty accent_green in {filename}");
            assert!(!theme.palette.accent_blue.is_empty(), "Empty accent_blue in {filename}");
            assert!(!theme.palette.accent_amber.is_empty(), "Empty accent_amber in {filename}");
            assert!(!theme.palette.accent_red.is_empty(), "Empty accent_red in {filename}");
            assert!(!theme.palette.accent_aqua.is_empty(), "Empty accent_aqua in {filename}");
            assert!(!theme.palette.accent_purple.is_empty(), "Empty accent_purple in {filename}");

            // 4. Emitter validation: make sure emitters do not panic
            let _adwaita = crate::emit::emit_libadwaita_css(&theme);
            let _gtk_vars = crate::emit::emit_gtk_vars(&theme);
            let _rofi = crate::emit::emit_rofi_rasi(&theme);
            let kitty = crate::emit::emit_kitty_conf(&theme);
            let _mako = crate::emit::emit_mako_config(&theme);
            let _hypr = crate::emit::emit_hyprland_lua(&theme);
            let _qtct = crate::emit::emit_qtct_colors(&theme);
            let _kde = crate::emit::emit_kde_colors(&theme);

            assert!(kitty.contains("font_size 11.0"), "Kitty config for {filename} should emit font_size 11.0");
        }
    }

    #[test]
    fn test_serialize_and_save_theme_toml_roundtrip() {
        let base = parse_theme_toml(EMBEDDED_DRAGON).expect("embedded dragon must parse");
        let serialized = serialize_theme_toml(&base).expect("serialize_theme_toml must succeed");
        assert!(serialized.ends_with('\n'));

        let parsed = parse_theme_toml(&serialized).expect("roundtrip parse must succeed");
        assert_eq!(parsed.theme.id, base.theme.id);
        assert_eq!(parsed.theme.name, base.theme.name);
        assert_eq!(parsed.palette.bg_canvas, base.palette.bg_canvas);
        assert_eq!(parsed.palette.accent_blue, base.palette.accent_blue);

        let temp_base = std::env::temp_dir().join(format!(
            "inerium-test-save-theme-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&temp_base);
        let file_path = temp_base.join("roundtrip.toml");

        save_theme_toml_to(&file_path, &base).expect("save_theme_toml_to must succeed");
        let on_disk = fs::read_to_string(&file_path).expect("read saved theme");
        assert_eq!(on_disk, serialized);

        #[cfg(unix)]
        {
            let link_path = temp_base.join("linked.toml");
            let _ = std::os::unix::fs::symlink(&file_path, &link_path);
            let err = save_theme_toml_to(&link_path, &base).unwrap_err();
            assert!(err.contains("symlink"));
        }

        let _ = fs::remove_dir_all(&temp_base);
    }
}
