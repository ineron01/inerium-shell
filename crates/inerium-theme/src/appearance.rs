#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Hyprland appearance geometry configuration and accent color override model.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::ThemeConfig;

const DEFAULT_GAPS_IN: u32 = 4;
const DEFAULT_GAPS_OUT: u32 = 4;
const DEFAULT_BORDER_SIZE: u32 = 1;
const DEFAULT_ROUNDING: u32 = 10;
const DEFAULT_BLUR_ENABLED: bool = true;
const DEFAULT_BLUR_SIZE: u32 = 6;
const DEFAULT_BLUR_PASSES: u32 = 3;
const DEFAULT_ACTIVE_OPACITY: f32 = 0.96;
const DEFAULT_INACTIVE_OPACITY: f32 = 0.88;
pub const DEFAULT_BORDER_GRADIENT: bool = true;
pub const DEFAULT_BORDER_GRADIENT_ANGLE: u16 = 45;

fn default_border_gradient() -> bool {
    DEFAULT_BORDER_GRADIENT
}

fn default_border_gradient_angle() -> u16 {
    DEFAULT_BORDER_GRADIENT_ANGLE
}

/// Persistent user appearance overrides for Hyprland geometry and theme accent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub gaps_in: u32,
    pub gaps_out: u32,
    pub border_size: u32,
    pub rounding: u32,
    pub blur_enabled: bool,
    pub blur_size: u32,
    pub blur_passes: u32,
    pub active_opacity: f32,
    pub inactive_opacity: f32,
    #[serde(default)]
    pub accent_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub font_ui: Option<String>,
    #[serde(default)]
    pub font_mono: Option<String>,
    #[serde(default)]
    pub font_size: Option<f32>,
    #[serde(default)]
    pub cursor_theme: Option<String>,
    #[serde(default)]
    pub cursor_size: Option<u32>,
    #[serde(default = "default_border_gradient")]
    pub border_gradient: bool,
    #[serde(default = "default_border_gradient_angle")]
    pub border_gradient_angle: u16,
    #[serde(default)]
    pub border_secondary_overrides: BTreeMap<String, String>,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            gaps_in: DEFAULT_GAPS_IN,
            gaps_out: DEFAULT_GAPS_OUT,
            border_size: DEFAULT_BORDER_SIZE,
            rounding: DEFAULT_ROUNDING,
            blur_enabled: DEFAULT_BLUR_ENABLED,
            blur_size: DEFAULT_BLUR_SIZE,
            blur_passes: DEFAULT_BLUR_PASSES,
            active_opacity: DEFAULT_ACTIVE_OPACITY,
            inactive_opacity: DEFAULT_INACTIVE_OPACITY,
            accent_overrides: BTreeMap::new(),
            font_ui: None,
            font_mono: None,
            font_size: None,
            cursor_theme: None,
            cursor_size: None,
            border_gradient: DEFAULT_BORDER_GRADIENT,
            border_gradient_angle: DEFAULT_BORDER_GRADIENT_ANGLE,
            border_secondary_overrides: BTreeMap::new(),
        }
    }
}

/// Validates and normalizes a font family name, rejecting empty or unsafe characters.
pub fn normalize_font_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("*/")
        || trimmed.chars().any(|c| {
            c.is_control() || matches!(c, '"' | '\'' | ';' | '\\' | ',' | '=')
        })
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Validates and normalizes a cursor theme name, rejecting empty, path-traversal, or unsafe characters.
pub fn normalize_cursor_theme(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '/' | '\\' | '"' | '\'' | ';' | '=')
        })
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Validates and normalizes `#RGB` or `#RRGGBB` (with or without `#`) into lowercase `#rrggbb`.
pub fn normalize_accent_hex(raw: &str) -> Option<String> {
    if raw.chars().any(|c| c.is_control()) {
        return None;
    }
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut chars = hex.chars();
    match hex.len() {
        3 => {
            let (Some(r), Some(g), Some(b)) = (chars.next(), chars.next(), chars.next()) else {
                return None;
            };
            let r = r.to_ascii_lowercase();
            let g = g.to_ascii_lowercase();
            let b = b.to_ascii_lowercase();
            Some(format!("#{r}{r}{g}{g}{b}{b}"))
        }
        6 => Some(format!("#{}", hex.to_ascii_lowercase())),
        _ => None,
    }
}

fn clamp_opacity(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

impl AppearanceConfig {
    /// Returns a copy with all numeric fields clamped to safe ranges and accents normalized.
    pub fn normalized(&self) -> Self {
        let accent_overrides = self
            .accent_overrides
            .iter()
            .filter(|(id, _)| crate::loader::is_valid_theme_id(id))
            .filter_map(|(id, val)| normalize_accent_hex(val).map(|hex| (id.clone(), hex)))
            .collect();

        let border_secondary_overrides = self
            .border_secondary_overrides
            .iter()
            .filter_map(|(id, val)| {
                let trimmed_id = id.trim();
                if trimmed_id.is_empty() || !crate::loader::is_valid_theme_id(trimmed_id) {
                    return None;
                }
                normalize_accent_hex(val).map(|hex| (trimmed_id.to_string(), hex))
            })
            .collect();

        Self {
            gaps_in: self.gaps_in.clamp(0, 24),
            gaps_out: self.gaps_out.clamp(0, 32),
            border_size: self.border_size.clamp(0, 6),
            rounding: self.rounding.clamp(0, 24),
            blur_enabled: self.blur_enabled,
            blur_size: self.blur_size.clamp(1, 16),
            blur_passes: self.blur_passes.clamp(1, 6),
            active_opacity: clamp_opacity(self.active_opacity, 0.70, 1.00, DEFAULT_ACTIVE_OPACITY),
            inactive_opacity: clamp_opacity(
                self.inactive_opacity,
                0.60,
                1.00,
                DEFAULT_INACTIVE_OPACITY,
            ),
            accent_overrides,
            font_ui: self.font_ui.as_deref().and_then(normalize_font_name),
            font_mono: self.font_mono.as_deref().and_then(normalize_font_name),
            font_size: self
                .font_size
                .filter(|v| v.is_finite())
                .map(|v| (v.clamp(8.0, 18.0) * 2.0).round() / 2.0),
            cursor_theme: self
                .cursor_theme
                .as_deref()
                .and_then(normalize_cursor_theme),
            cursor_size: self.cursor_size.map(|s| s.clamp(16, 64)),
            border_gradient: self.border_gradient,
            border_gradient_angle: self.border_gradient_angle.min(360),
            border_secondary_overrides,
        }
    }

    /// Returns the configured accent override for the given theme ID.
    pub fn accent_for_theme(&self, theme_id: &str) -> Option<&str> {
        self.accent_overrides.get(theme_id).map(String::as_str)
    }
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/appearance.toml`.
pub fn appearance_toml_path() -> PathBuf {
    crate::loader::config_root().join("inerium/appearance.toml")
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/generated`.
pub fn generated_dir() -> PathBuf {
    crate::loader::config_root().join("inerium/generated")
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/generated/theme-vars.css`.
pub fn theme_vars_css_path() -> PathBuf {
    generated_dir().join("theme-vars.css")
}

/// Returns legacy `<XDG_CONFIG_HOME|~/.config>/inerium/theme-vars.css`.
pub fn legacy_theme_vars_css_path() -> PathBuf {
    crate::loader::config_root().join("inerium/theme-vars.css")
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/generated/appearance.css`.
pub fn appearance_css_path() -> PathBuf {
    generated_dir().join("appearance.css")
}

/// Returns legacy `<XDG_CONFIG_HOME|~/.config>/inerium/appearance.css`.
pub fn legacy_appearance_css_path() -> PathBuf {
    crate::loader::config_root().join("inerium/appearance.css")
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/generated/appearance.lua`.
pub fn appearance_lua_path() -> PathBuf {
    generated_dir().join("appearance.lua")
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/generated/colors.lua`.
pub fn hypr_colors_lua_path() -> PathBuf {
    generated_dir().join("colors.lua")
}

/// Reads the primary CSS file if non-empty, otherwise falls back to the legacy path.
pub fn read_css_with_fallback(primary: &Path, legacy: &Path) -> Option<String> {
    for path in [primary, legacy] {
        if let Ok(content) = std::fs::read_to_string(path)
            && !content.trim().is_empty()
        {
            return Some(content);
        }
    }
    None
}

/// Reads `generated/theme-vars.css` with fallback to legacy `inerium/theme-vars.css`.
pub fn read_theme_vars_css() -> Option<String> {
    read_css_with_fallback(&theme_vars_css_path(), &legacy_theme_vars_css_path())
}

/// Reads `generated/appearance.css` with fallback to legacy `inerium/appearance.css`.
pub fn read_appearance_css() -> Option<String> {
    read_css_with_fallback(&appearance_css_path(), &legacy_appearance_css_path())
}

/// Parses an appearance TOML string and normalizes all fields.
pub fn parse_appearance_toml(raw: &str) -> Result<AppearanceConfig, String> {
    toml::from_str::<AppearanceConfig>(raw)
        .map(|cfg| cfg.normalized())
        .map_err(|e| format!("Failed to parse appearance TOML: {e}"))
}

/// Loads appearance configuration from `path`, falling back to defaults on missing or invalid TOML.
pub fn load_appearance_config_from(path: &Path) -> AppearanceConfig {
    match std::fs::read_to_string(path) {
        Ok(content) => match parse_appearance_toml(&content) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!(
                    "[inerium-theme] warning: invalid appearance config at {}: {e}",
                    path.display()
                );
                AppearanceConfig::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AppearanceConfig::default(),
        Err(e) => {
            eprintln!(
                "[inerium-theme] warning: failed to read appearance config at {}: {e}",
                path.display()
            );
            AppearanceConfig::default()
        }
    }
}

/// Loads appearance configuration from `appearance_toml_path()`.
pub fn load_appearance_config() -> AppearanceConfig {
    load_appearance_config_from(&appearance_toml_path())
}

/// Normalizes and atomically writes appearance configuration to `path`.
pub fn save_appearance_config_to(path: &Path, cfg: &AppearanceConfig) -> Result<(), String> {
    let normalized = cfg.normalized();
    let content = toml::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize appearance TOML: {e}"))?;
    crate::apply::atomic_write(path, &content)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Normalizes and atomically writes appearance configuration to `appearance_toml_path()`.
pub fn save_appearance_config(cfg: &AppearanceConfig) -> Result<(), String> {
    save_appearance_config_to(&appearance_toml_path(), cfg)
}

/// Applies the theme-ID-matched accent override to a cloned theme, or borrows `theme` unchanged.
pub fn apply_accent_override<'a>(
    theme: &'a ThemeConfig,
    cfg: &AppearanceConfig,
) -> Cow<'a, ThemeConfig> {
    let Some(hex) = cfg
        .accent_for_theme(&theme.theme.id)
        .and_then(normalize_accent_hex)
    else {
        return Cow::Borrowed(theme);
    };

    let mut overridden = theme.clone();
    overridden.palette.accent_primary = Some(hex.clone());
    overridden.palette.slider_fill = Some(hex.clone());
    overridden.palette.border_active = hex.clone();
    overridden.palette.border_active_secondary = Some(hex);
    Cow::Owned(overridden)
}

/// Applies accent and typography overrides from `cfg` onto `theme`, borrowing when nothing applies.
pub fn apply_appearance_overrides<'a>(
    theme: &'a ThemeConfig,
    cfg: &AppearanceConfig,
) -> Cow<'a, ThemeConfig> {
    let mut cow = apply_accent_override(theme, cfg);
    let norm = cfg.normalized();
    let secondary_override = norm.border_secondary_overrides.get(&theme.theme.id);
    let has_typography =
        norm.font_ui.is_some() || norm.font_mono.is_some() || norm.font_size.is_some();

    if !has_typography && secondary_override.is_none() {
        return cow;
    }

    let owned = cow.to_mut();
    if let Some(hex) = secondary_override {
        owned.palette.border_active_secondary = Some(hex.clone());
    }
    if has_typography {
        let typo = owned
            .typography
            .get_or_insert_with(crate::model::Typography::default);
        if let Some(ui) = norm.font_ui {
            typo.font_ui = Some(ui);
        }
        if let Some(mono) = norm.font_mono {
            typo.font_mono = Some(mono);
        }
        if let Some(size) = norm.font_size {
            typo.font_size = Some(size);
        }
    }
    cow
}

/// Generates Hyprland Lua configuration (`hl.config(...)`) for geometry and blur settings.
pub fn emit_appearance_lua(cfg: &AppearanceConfig) -> String {
    let c = cfg.normalized();
    let blur_enabled = if c.blur_enabled { "true" } else { "false" };
    let active_border = if c.border_gradient {
        format!(
            "{{\n                colors = {{ border_active_2, border_active_1 }},\n                angle = {},\n            }}",
            c.border_gradient_angle
        )
    } else {
        "border_active_1".to_string()
    };
    format!(
        "-- Generated by inerium-theme. Do not edit manually.\n\
local border_active_1 = INERIUM_BORDER_ACTIVE or INERIUM_DRAGON_GRAY or INERIUM_BORDER or \"rgba(727169ff)\"\n\
local border_active_2 = INERIUM_BORDER_ACTIVE_SECONDARY or border_active_1\n\
hl.config({{\n\
    general = {{\n\
        gaps_in = {},\n\
        gaps_out = {},\n\
        border_size = {},\n\
        col = {{\n\
            active_border = {},\n\
        }},\n\
    }},\n\
    decoration = {{\n\
        rounding = {},\n\
        active_opacity = {:.2},\n\
        inactive_opacity = {:.2},\n\
        blur = {{\n\
            enabled = {},\n\
            size = {},\n\
            passes = {},\n\
        }},\n\
    }},\n\
}})\n",
        c.gaps_in,
        c.gaps_out,
        c.border_size,
        active_border,
        c.rounding,
        c.active_opacity,
        c.inactive_opacity,
        blur_enabled,
        c.blur_size,
        c.blur_passes,
    )
}

/// Atomically writes generated `appearance.lua` to `path`.
pub fn write_appearance_lua_to(path: &Path, cfg: &AppearanceConfig) -> Result<(), String> {
    let lua = emit_appearance_lua(cfg);
    crate::apply::atomic_write(path, &lua)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Atomically writes generated `appearance.lua` to `appearance_lua_path()`.
pub fn write_appearance_lua(cfg: &AppearanceConfig) -> Result<(), String> {
    write_appearance_lua_to(&appearance_lua_path(), cfg)
}

/// Generates CSS overrides for bar/popup/card rounding and opacity without full theme regeneration.
pub fn emit_appearance_css(cfg: &AppearanceConfig) -> String {
    let c = cfg.normalized();
    let bar_island_r = c.rounding.min(16);
    let bar_item_r = bar_island_r.saturating_sub(3).min(12);
    let popup_r = if c.rounding == 0 {
        0
    } else {
        (c.rounding + 6).min(24)
    };
    let card_r = if c.rounding == 0 {
        0
    } else {
        (c.rounding + 4).min(20)
    };
    let bar_alpha = c.active_opacity.clamp(0.70, 1.00);
    let popup_alpha = (c.active_opacity + 0.02).clamp(0.72, 1.00);

    format!(
        "/* Generated by inerium-theme. Do not edit manually. */\n\
.bar-island {{ border-radius: {bar_island_r}px; background-color: alpha(@cc_surface, {bar_alpha:.2}); }}\n\
.bar-item, .ws-btn, .tray-item {{ border-radius: {bar_item_r}px; }}\n\
.calendar-popup, .popup-container, .cc, .osd-container {{ border-radius: {popup_r}px; background-color: alpha(@cc_bg, {popup_alpha:.2}); }}\n\
.cc-tile, .cc-card, .media-card {{ border-radius: {card_r}px; }}\n"
    )
}

/// Atomically writes generated `appearance.css` to `path`.
pub fn write_appearance_css_to(path: &Path, cfg: &AppearanceConfig) -> Result<(), String> {
    let css = emit_appearance_css(cfg);
    crate::apply::atomic_write(path, &css)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Atomically writes generated `appearance.css` to `appearance_css_path()`.
pub fn write_appearance_css(cfg: &AppearanceConfig) -> Result<(), String> {
    write_appearance_css_to(&appearance_css_path(), cfg)
}

/// Builds a single-line `hyprctl eval` Lua snippet for live geometry and blur updates.
pub fn build_hyprctl_eval_code(cfg: &AppearanceConfig) -> String {
    let c = cfg.normalized();
    let blur_enabled = if c.blur_enabled { "true" } else { "false" };
    let active_border = if c.border_gradient {
        format!(
            "{{ colors = {{ b2, b1 }}, angle = {} }}",
            c.border_gradient_angle
        )
    } else {
        "b1".to_string()
    };
    format!(
        "local b1 = INERIUM_BORDER_ACTIVE or INERIUM_DRAGON_GRAY or INERIUM_BORDER or \"rgba(727169ff)\"; local b2 = INERIUM_BORDER_ACTIVE_SECONDARY or b1; hl.config({{ general = {{ gaps_in = {}, gaps_out = {}, border_size = {}, col = {{ active_border = {} }} }}, decoration = {{ rounding = {}, active_opacity = {:.2}, inactive_opacity = {:.2}, blur = {{ enabled = {}, size = {}, passes = {} }} }} }})",
        c.gaps_in,
        c.gaps_out,
        c.border_size,
        active_border,
        c.rounding,
        c.active_opacity,
        c.inactive_opacity,
        blur_enabled,
        c.blur_size,
        c.blur_passes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::{parse_theme_toml, EMBEDDED_DRAGON, EMBEDDED_INERIUM_LIGHT};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn make_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "inerium-theme-appearance-{label}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_defaults_clamping_and_nan() {
        let def = AppearanceConfig::default();
        assert_eq!(def.gaps_in, 4);
        assert_eq!(def.gaps_out, 4);
        assert_eq!(def.border_size, 1);
        assert_eq!(def.rounding, 10);
        assert!(def.blur_enabled);
        assert_eq!(def.blur_size, 6);
        assert_eq!(def.blur_passes, 3);
        assert!((def.active_opacity - 0.96).abs() < 1e-6);
        assert!((def.inactive_opacity - 0.88).abs() < 1e-6);
        assert!(def.accent_overrides.is_empty());

        let mut raw_overrides = BTreeMap::new();
        raw_overrides.insert("dragon".to_string(), "#ABC".to_string());
        raw_overrides.insert("lotus".to_string(), "invalid".to_string());
        raw_overrides.insert("../escape".to_string(), "#112233".to_string());

        let extreme = AppearanceConfig {
            gaps_in: 100,
            gaps_out: 999,
            border_size: 42,
            rounding: 50,
            blur_enabled: false,
            blur_size: 0,
            blur_passes: 99,
            active_opacity: f32::NAN,
            inactive_opacity: f32::INFINITY,
            accent_overrides: raw_overrides,
            ..Default::default()
        }
        .normalized();

        assert_eq!(extreme.gaps_in, 24);
        assert_eq!(extreme.gaps_out, 32);
        assert_eq!(extreme.border_size, 6);
        assert_eq!(extreme.rounding, 24);
        assert!(!extreme.blur_enabled);
        assert_eq!(extreme.blur_size, 1);
        assert_eq!(extreme.blur_passes, 6);
        assert!((extreme.active_opacity - 0.96).abs() < 1e-6);
        assert!((extreme.inactive_opacity - 0.88).abs() < 1e-6);
        assert_eq!(extreme.accent_for_theme("dragon"), Some("#aabbcc"));
        assert_eq!(extreme.accent_for_theme("lotus"), None);
        assert_eq!(extreme.accent_for_theme("../escape"), None);

        let low_high = AppearanceConfig {
            active_opacity: 0.10,
            inactive_opacity: 1.50,
            ..Default::default()
        }
        .normalized();
        assert!((low_high.active_opacity - 0.70).abs() < 1e-6);
        assert!((low_high.inactive_opacity - 1.00).abs() < 1e-6);
    }

    #[test]
    fn test_graceful_fallback_on_broken_toml() {
        let dir = make_temp_dir("broken");
        let path = dir.join("appearance.toml");
        std::fs::write(&path, "gaps_in = [not a valid number\n").unwrap();

        let loaded = load_appearance_config_from(&path);
        assert_eq!(loaded, AppearanceConfig::default());

        let missing = load_appearance_config_from(&dir.join("nonexistent.toml"));
        assert_eq!(missing, AppearanceConfig::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_deprecated_accent_fields_ignored() {
        let legacy_toml = r##"
gaps_in = 8
rounding = 12
accent_dark = "#ff5500"
accent_light = "#0088ff"
"##;
        let parsed = parse_appearance_toml(legacy_toml).unwrap();
        assert_eq!(parsed.gaps_in, 8);
        assert_eq!(parsed.rounding, 12);
        assert!(parsed.accent_overrides.is_empty());
    }

    #[test]
    fn test_save_and_load_roundtrip() {
        let dir = make_temp_dir("roundtrip");
        let path = dir.join("appearance.toml");

        let mut overrides = BTreeMap::new();
        overrides.insert("dragon".to_string(), "7FB4CA".to_string());
        overrides.insert("inerium-light".to_string(), "#1E66F5".to_string());

        let cfg = AppearanceConfig {
            gaps_in: 6,
            gaps_out: 12,
            border_size: 2,
            rounding: 14,
            blur_enabled: false,
            blur_size: 8,
            blur_passes: 4,
            active_opacity: 0.92,
            inactive_opacity: 0.80,
            accent_overrides: overrides,
            ..Default::default()
        };

        save_appearance_config_to(&path, &cfg).unwrap();
        let loaded = load_appearance_config_from(&path);
        assert_eq!(loaded, cfg.normalized());
        assert_eq!(loaded.accent_for_theme("dragon"), Some("#7fb4ca"));
        assert_eq!(loaded.accent_for_theme("inerium-light"), Some("#1e66f5"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_normalize_accent_hex() {
        assert_eq!(normalize_accent_hex("#abc").as_deref(), Some("#aabbcc"));
        assert_eq!(normalize_accent_hex("aabbcc").as_deref(), Some("#aabbcc"));
        assert_eq!(normalize_accent_hex("#AABBCC").as_deref(), Some("#aabbcc"));
        assert_eq!(normalize_accent_hex(" 0F8 ").as_deref(), Some("#00ff88"));

        assert_eq!(normalize_accent_hex(""), None);
        assert_eq!(normalize_accent_hex("#12345678"), None);
        assert_eq!(normalize_accent_hex("#12345"), None);
        assert_eq!(normalize_accent_hex("#ggg"), None);
        assert_eq!(normalize_accent_hex("not-hex"), None);
        assert_eq!(normalize_accent_hex("#abc\n"), None);
    }

    #[test]
    fn test_apply_accent_override_per_theme() {
        let dark = parse_theme_toml(EMBEDDED_DRAGON).unwrap();
        let mut other_dark = dark.clone();
        other_dark.theme.id = "other-dark".to_string();
        let light = parse_theme_toml(EMBEDDED_INERIUM_LIGHT).unwrap();

        let mut overrides = BTreeMap::new();
        overrides.insert(dark.theme.id.clone(), "#ff5500".to_string());
        let cfg_dragon_only = AppearanceConfig {
            accent_overrides: overrides,
            ..Default::default()
        };

        let dark_out = apply_accent_override(&dark, &cfg_dragon_only);
        assert!(matches!(dark_out, Cow::Owned(_)));
        assert_eq!(dark_out.palette.accent_primary.as_deref(), Some("#ff5500"));
        assert_eq!(dark_out.palette.slider_fill.as_deref(), Some("#ff5500"));
        assert_eq!(dark_out.palette.border_active, "#ff5500");
        assert_eq!(
            dark_out.palette.border_active_secondary.as_deref(),
            Some("#ff5500")
        );

        // Another theme with the same "dark" variant must remain untouched
        let other_dark_out = apply_accent_override(&other_dark, &cfg_dragon_only);
        assert!(matches!(other_dark_out, Cow::Borrowed(_)));
        assert_eq!(
            other_dark_out.palette.accent_primary,
            other_dark.palette.accent_primary
        );

        // Light theme must also remain borrowed/untouched
        let light_untouched = apply_accent_override(&light, &cfg_dragon_only);
        assert!(matches!(light_untouched, Cow::Borrowed(_)));
        assert_eq!(
            light_untouched.palette.accent_primary,
            light.palette.accent_primary
        );
    }

    #[test]
    fn test_emit_appearance_lua_and_eval_code() {
        let cfg = AppearanceConfig {
            gaps_in: 5,
            gaps_out: 10,
            border_size: 2,
            rounding: 12,
            blur_enabled: false,
            blur_size: 7,
            blur_passes: 4,
            active_opacity: 0.95,
            inactive_opacity: 0.85,
            accent_overrides: BTreeMap::new(),
            ..Default::default()
        };

        let lua = emit_appearance_lua(&cfg);
        assert!(lua.contains("hl.config({"));
        assert!(lua.contains("gaps_in = 5,"));
        assert!(lua.contains("gaps_out = 10,"));
        assert!(lua.contains("border_size = 2,"));
        assert!(lua.contains("rounding = 12,"));
        assert!(lua.contains("active_opacity = 0.95,"));
        assert!(lua.contains("inactive_opacity = 0.85,"));
        assert!(lua.contains("enabled = false,"));
        assert!(lua.contains("size = 7,"));
        assert!(lua.contains("passes = 4,"));
        assert!(lua.contains("active_border = {"));
        assert!(!lua.contains("inactive_border"));
        assert!(!lua.contains("shadow"));
        assert!(!lua.contains("fullscreen_opacity"));
        assert!(!lua.contains("dim_special"));

        let eval = build_hyprctl_eval_code(&cfg);
        assert!(!eval.contains('\n'));
        assert!(eval.contains("hl.config({"));
        assert!(eval.contains("gaps_in = 5"));
        assert!(eval.contains("gaps_out = 10"));
        assert!(eval.contains("border_size = 2"));
        assert!(eval.contains("rounding = 12"));
        assert!(eval.contains("active_opacity = 0.95"));
        assert!(eval.contains("inactive_opacity = 0.85"));
        assert!(eval.contains("enabled = false"));
        assert!(eval.contains("size = 7"));
        assert!(eval.contains("passes = 4"));
    }

    #[test]
    fn test_emit_appearance_css() {
        let zero_cfg = AppearanceConfig {
            rounding: 0,
            active_opacity: 0.80,
            ..Default::default()
        };
        let zero_css = emit_appearance_css(&zero_cfg);
        assert!(zero_css.contains(
            ".bar-island { border-radius: 0px; background-color: alpha(@cc_surface, 0.80); }"
        ));
        assert!(zero_css.contains(".bar-item, .ws-btn, .tray-item { border-radius: 0px; }"));
        assert!(zero_css.contains(
            ".calendar-popup, .popup-container, .cc, .osd-container { border-radius: 0px; background-color: alpha(@cc_bg, 0.82); }"
        ));
        assert!(zero_css.contains(".cc-tile, .cc-card, .media-card { border-radius: 0px; }"));

        let def_css = emit_appearance_css(&AppearanceConfig::default());
        assert!(def_css.contains(
            ".bar-island { border-radius: 10px; background-color: alpha(@cc_surface, 0.96); }"
        ));
        assert!(def_css.contains(".bar-item, .ws-btn, .tray-item { border-radius: 7px; }"));
        assert!(def_css.contains(
            ".calendar-popup, .popup-container, .cc, .osd-container { border-radius: 16px; background-color: alpha(@cc_bg, 0.98); }"
        ));
        assert!(def_css.contains(".cc-tile, .cc-card, .media-card { border-radius: 14px; }"));
    }

    #[test]
    fn test_read_css_with_fallback_priority() {
        let dir = make_temp_dir("css-fallback");
        let generated = dir.join("generated.css");
        let legacy = dir.join("legacy.css");

        // Neither exists -> None
        assert_eq!(read_css_with_fallback(&generated, &legacy), None);

        // Only legacy exists -> returns legacy
        std::fs::write(&legacy, "@define-color bg #111111;\n").unwrap();
        assert_eq!(
            read_css_with_fallback(&generated, &legacy).as_deref(),
            Some("@define-color bg #111111;\n")
        );

        // Generated exists but is empty/whitespace -> falls back to legacy
        std::fs::write(&generated, "   \n\t ").unwrap();
        assert_eq!(
            read_css_with_fallback(&generated, &legacy).as_deref(),
            Some("@define-color bg #111111;\n")
        );

        // Generated has content -> takes priority over legacy
        std::fs::write(&generated, "@define-color bg #222222;\n").unwrap();
        assert_eq!(
            read_css_with_fallback(&generated, &legacy).as_deref(),
            Some("@define-color bg #222222;\n")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_font_and_cursor_reject_unsafe_inputs() {
        assert_eq!(normalize_font_name("  Inter  ").as_deref(), Some("Inter"));
        assert_eq!(
            normalize_font_name("JetBrainsMono Nerd Font").as_deref(),
            Some("JetBrainsMono Nerd Font")
        );
        assert!(normalize_font_name("   ").is_none());
        assert!(normalize_font_name("Inter;rm -rf").is_none());
        assert!(normalize_font_name("Inter\"Bold").is_none());
        assert!(normalize_font_name("Inter/*comment*/").is_none());
        assert!(normalize_font_name("Inter=10").is_none());

        assert_eq!(
            normalize_cursor_theme("  Bibata-Modern-Ice  ").as_deref(),
            Some("Bibata-Modern-Ice")
        );
        assert!(normalize_cursor_theme("").is_none());
        assert!(normalize_cursor_theme("bad theme").is_none());
        assert!(normalize_cursor_theme("../evil").is_none());
        assert!(normalize_cursor_theme("a/b").is_none());
        assert!(normalize_cursor_theme("a=b").is_none());
    }

    #[test]
    fn appearance_config_font_cursor_normalization_and_toml_roundtrip() {
        let cfg = AppearanceConfig {
            font_ui: Some("  Inter  ".to_string()),
            font_mono: Some("bad;font".to_string()),
            font_size: Some(11.3),
            cursor_theme: Some("Bibata-Modern-Classic".to_string()),
            cursor_size: Some(80),
            ..Default::default()
        };
        let norm = cfg.normalized();
        assert_eq!(norm.font_ui.as_deref(), Some("Inter"));
        assert!(norm.font_mono.is_none());
        assert_eq!(norm.font_size, Some(11.5));
        assert_eq!(norm.cursor_theme.as_deref(), Some("Bibata-Modern-Classic"));
        assert_eq!(norm.cursor_size, Some(64));

        let toml_str = toml::to_string_pretty(&norm).unwrap();
        let parsed: AppearanceConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed, norm);

        // Backward compatibility with legacy appearance.toml without font/cursor keys
        let legacy: AppearanceConfig = toml::from_str("gaps_in = 6\n").unwrap();
        assert_eq!(legacy.gaps_in, 6);
        assert!(legacy.font_ui.is_none());
        assert!(legacy.cursor_theme.is_none());
    }

    #[test]
    fn apply_appearance_overrides_borrows_without_overrides_and_preserves_base_fields() {
        let mut theme = crate::loader::get_fallback_theme(true);
        theme.typography = Some(crate::model::Typography {
            font_ui: Some("Cantarell".to_string()),
            font_mono: Some("Fira Code".to_string()),
            font_size: Some(10.0),
        });

        let empty_cfg = AppearanceConfig::default();
        assert!(matches!(
            apply_appearance_overrides(&theme, &empty_cfg),
            Cow::Borrowed(_)
        ));

        let partial_cfg = AppearanceConfig {
            font_ui: Some("Inter".to_string()),
            font_size: Some(12.2),
            ..Default::default()
        };
        let overridden = apply_appearance_overrides(&theme, &partial_cfg);
        assert!(matches!(overridden, Cow::Owned(_)));
        let typo = overridden.typography.as_ref().unwrap();
        assert_eq!(typo.font_ui.as_deref(), Some("Inter"));
        assert_eq!(typo.font_mono.as_deref(), Some("Fira Code"));
        assert_eq!(typo.font_size, Some(12.0));
    }

    #[test]
    fn legacy_appearance_toml_defaults_border_gradient_fields() {
        let legacy: AppearanceConfig = toml::from_str("gaps_in = 8\n").unwrap();
        assert!(legacy.border_gradient);
        assert_eq!(legacy.border_gradient_angle, 45);
        assert!(legacy.border_secondary_overrides.is_empty());
    }

    #[test]
    fn normalized_clamps_border_gradient_angle_and_filters_secondary_overrides() {
        let mut overrides = BTreeMap::new();
        overrides.insert(" kanagawa-dragon ".to_string(), "#ABC".to_string());
        overrides.insert("invalid theme".to_string(), "#112233".to_string());
        overrides.insert("nord".to_string(), "not-a-hex".to_string());

        let cfg = AppearanceConfig {
            border_gradient: false,
            border_gradient_angle: 720,
            border_secondary_overrides: overrides,
            ..Default::default()
        };
        let norm = cfg.normalized();
        assert!(!norm.border_gradient);
        assert_eq!(norm.border_gradient_angle, 360);
        assert_eq!(
            norm.border_secondary_overrides.get("kanagawa-dragon").map(String::as_str),
            Some("#aabbcc")
        );
        assert_eq!(norm.border_secondary_overrides.len(), 1);
    }

    #[test]
    fn apply_appearance_overrides_applies_border_secondary_only_for_matching_theme() {
        let theme = crate::loader::get_fallback_theme(true);
        let mut overrides = BTreeMap::new();
        overrides.insert(theme.theme.id.clone(), "ff00aa".to_string());

        let cfg = AppearanceConfig {
            border_secondary_overrides: overrides,
            ..Default::default()
        };
        let applied = apply_appearance_overrides(&theme, &cfg);
        assert!(matches!(applied, Cow::Owned(_)));
        assert_eq!(
            applied.palette.border_active_secondary.as_deref(),
            Some("#ff00aa")
        );

        let mut other_overrides = BTreeMap::new();
        other_overrides.insert("other-theme-id".to_string(), "#112233".to_string());
        let other_cfg = AppearanceConfig {
            border_secondary_overrides: other_overrides,
            ..Default::default()
        };
        assert!(matches!(
            apply_appearance_overrides(&theme, &other_cfg),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn emit_lua_and_hyprctl_eval_reflect_border_gradient_setting() {
        let grad_cfg = AppearanceConfig {
            border_gradient: true,
            border_gradient_angle: 135,
            ..Default::default()
        };
        let lua_grad = emit_appearance_lua(&grad_cfg);
        assert!(lua_grad.contains("colors = { border_active_2, border_active_1 }"));
        assert!(lua_grad.contains("angle = 135"));

        let eval_grad = build_hyprctl_eval_code(&grad_cfg);
        assert!(eval_grad.contains("colors = { b2, b1 }, angle = 135"));

        let solid_cfg = AppearanceConfig {
            border_gradient: false,
            border_gradient_angle: 135,
            ..Default::default()
        };
        let lua_solid = emit_appearance_lua(&solid_cfg);
        assert!(lua_solid.contains("active_border = border_active_1,"));
        assert!(!lua_solid.contains("angle ="));

        let eval_solid = build_hyprctl_eval_code(&solid_cfg);
        assert!(eval_solid.contains("col = { active_border = b1 }"));
        assert!(!eval_solid.contains("angle ="));
    }
}
