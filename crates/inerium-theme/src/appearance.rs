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
    pub accent_dark: Option<String>,
    pub accent_light: Option<String>,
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
            accent_dark: None,
            accent_light: None,
        }
    }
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
            accent_dark: self.accent_dark.as_deref().and_then(normalize_accent_hex),
            accent_light: self.accent_light.as_deref().and_then(normalize_accent_hex),
        }
    }

    /// Returns the configured accent override for the given theme variant (`"light"` vs `"dark"`).
    pub fn accent_for_variant(&self, variant: &str) -> Option<&str> {
        if variant.eq_ignore_ascii_case("light") {
            self.accent_light.as_deref()
        } else {
            self.accent_dark.as_deref()
        }
    }
}

fn config_root() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::loader::get_home().join(".config"))
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/appearance.toml`.
pub fn appearance_toml_path() -> PathBuf {
    config_root().join("inerium/appearance.toml")
}

/// Returns `<XDG_CONFIG_HOME|~/.config>/inerium/hypr/appearance.lua`.
pub fn appearance_lua_path() -> PathBuf {
    config_root().join("inerium/hypr/appearance.lua")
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

/// Applies the variant-matched accent override to a cloned theme, or borrows `theme` unchanged.
pub fn apply_accent_override<'a>(
    theme: &'a ThemeConfig,
    cfg: &AppearanceConfig,
) -> Cow<'a, ThemeConfig> {
    let Some(hex) = cfg
        .accent_for_variant(&theme.theme.variant)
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

/// Generates Hyprland Lua configuration (`hl.config(...)`) for geometry and blur settings.
pub fn emit_appearance_lua(cfg: &AppearanceConfig) -> String {
    let c = cfg.normalized();
    let blur_enabled = if c.blur_enabled { "true" } else { "false" };
    format!(
        "-- Generated by inerium-theme. Do not edit manually.\n\
hl.config({{\n\
    general = {{\n\
        gaps_in = {},\n\
        gaps_out = {},\n\
        border_size = {},\n\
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

/// Builds a `hyprctl --batch` command string for live geometry and blur updates.
pub fn build_hyprctl_batch_args(cfg: &AppearanceConfig) -> String {
    let c = cfg.normalized();
    let blur_enabled = if c.blur_enabled { "true" } else { "false" };
    format!(
        "keyword general:gaps_in {} ; \
keyword general:gaps_out {} ; \
keyword general:border_size {} ; \
keyword decoration:rounding {} ; \
keyword decoration:active_opacity {:.2} ; \
keyword decoration:inactive_opacity {:.2} ; \
keyword decoration:blur:enabled {} ; \
keyword decoration:blur:size {} ; \
keyword decoration:blur:passes {}",
        c.gaps_in,
        c.gaps_out,
        c.border_size,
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
        assert_eq!(def.accent_dark, None);
        assert_eq!(def.accent_light, None);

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
            accent_dark: Some("#ABC".to_string()),
            accent_light: Some("invalid".to_string()),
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
        assert_eq!(extreme.accent_dark.as_deref(), Some("#aabbcc"));
        assert_eq!(extreme.accent_light, None);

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
    fn test_save_and_load_roundtrip() {
        let dir = make_temp_dir("roundtrip");
        let path = dir.join("appearance.toml");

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
            accent_dark: Some("7FB4CA".to_string()),
            accent_light: Some("#1E66F5".to_string()),
        };

        save_appearance_config_to(&path, &cfg).unwrap();
        let loaded = load_appearance_config_from(&path);
        assert_eq!(loaded, cfg.normalized());
        assert_eq!(loaded.accent_dark.as_deref(), Some("#7fb4ca"));
        assert_eq!(loaded.accent_light.as_deref(), Some("#1e66f5"));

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
    fn test_apply_accent_override_per_variant() {
        let dark = parse_theme_toml(EMBEDDED_DRAGON).unwrap();
        let light = parse_theme_toml(EMBEDDED_INERIUM_LIGHT).unwrap();

        let cfg_dark_only = AppearanceConfig {
            accent_dark: Some("#ff5500".to_string()),
            accent_light: None,
            ..Default::default()
        };

        let dark_out = apply_accent_override(&dark, &cfg_dark_only);
        assert!(matches!(dark_out, Cow::Owned(_)));
        assert_eq!(dark_out.palette.accent_primary.as_deref(), Some("#ff5500"));
        assert_eq!(dark_out.palette.slider_fill.as_deref(), Some("#ff5500"));
        assert_eq!(dark_out.palette.border_active, "#ff5500");
        assert_eq!(
            dark_out.palette.border_active_secondary.as_deref(),
            Some("#ff5500")
        );

        // Light theme must remain borrowed/untouched when only accent_dark is set
        let light_untouched = apply_accent_override(&light, &cfg_dark_only);
        assert!(matches!(light_untouched, Cow::Borrowed(_)));
        assert_eq!(
            light_untouched.palette.accent_primary,
            light.palette.accent_primary
        );

        let cfg_light_only = AppearanceConfig {
            accent_dark: None,
            accent_light: Some("#0088ff".to_string()),
            ..Default::default()
        };
        let light_out = apply_accent_override(&light, &cfg_light_only);
        assert!(matches!(light_out, Cow::Owned(_)));
        assert_eq!(
            light_out.palette.accent_primary.as_deref(),
            Some("#0088ff")
        );
        assert_eq!(light_out.palette.slider_fill.as_deref(), Some("#0088ff"));
        assert_eq!(light_out.palette.border_active, "#0088ff");
        assert_eq!(
            light_out.palette.border_active_secondary.as_deref(),
            Some("#0088ff")
        );
    }

    #[test]
    fn test_emit_appearance_lua_and_batch_args() {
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
            accent_dark: None,
            accent_light: None,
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
        assert!(!lua.contains("col"));
        assert!(!lua.contains("shadow"));
        assert!(!lua.contains("fullscreen_opacity"));
        assert!(!lua.contains("dim_special"));

        let batch = build_hyprctl_batch_args(&cfg);
        assert!(batch.contains("keyword general:gaps_in 5"));
        assert!(batch.contains("keyword general:gaps_out 10"));
        assert!(batch.contains("keyword general:border_size 2"));
        assert!(batch.contains("keyword decoration:rounding 12"));
        assert!(batch.contains("keyword decoration:active_opacity 0.95"));
        assert!(batch.contains("keyword decoration:inactive_opacity 0.85"));
        assert!(batch.contains("keyword decoration:blur:enabled false"));
        assert!(batch.contains("keyword decoration:blur:size 7"));
        assert!(batch.contains("keyword decoration:blur:passes 4"));
    }
}
