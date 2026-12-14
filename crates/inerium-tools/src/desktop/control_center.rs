#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

//! Control Center visibility configuration (`~/.config/inerium/control_center.toml`).

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const DEFAULT_SECTIONS_ORDER: &[&str] = &["tiles", "sliders", "power"];
pub const DEFAULT_TILES_ORDER: &[&str] = &["wifi", "bluetooth", "dnd", "mic"];

/// Normalizes an ordering list against canonical `defaults`:
/// trims and ASCII-lowercases entries, keeps only known IDs from `defaults`,
/// deduplicates preserving first occurrence, and appends any missing defaults.
pub fn normalize_order_list(raw: &[String], defaults: &[&str]) -> Vec<String> {
    let mut out = Vec::with_capacity(defaults.len());
    for item in raw {
        let norm = item.trim().to_ascii_lowercase();
        if defaults.iter().any(|&d| d == norm) && !out.iter().any(|e| e == &norm) {
            out.push(norm);
        }
    }
    for &d in defaults {
        if !out.iter().any(|e| e == d) {
            out.push(d.to_string());
        }
    }
    out
}

/// Visibility configuration for Control Center widgets and sections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlCenterConfig {
    // Header
    pub show_updates: bool,
    pub show_quick_share: bool,
    pub show_settings: bool,
    pub show_autolock: bool,
    pub show_lock: bool,
    pub show_power: bool,

    // Quick tiles
    pub show_wifi: bool,
    pub show_bluetooth: bool,
    pub show_dnd: bool,
    pub show_mic: bool,

    // Sliders & light
    pub show_volume: bool,
    pub show_brightness: bool,
    pub show_ddc: bool,
    pub show_night_light: bool,

    // Power & cooling
    pub show_power_profiles: bool,
    pub show_fan_telemetry: bool,
    pub show_cooler_boost: bool,
    pub show_battery_limit: bool,

    // Layout ordering
    pub sections_order: Vec<String>,
    pub tiles_order: Vec<String>,
}

impl ControlCenterConfig {
    /// Normalizes `sections_order` and `tiles_order` against canonical defaults.
    pub fn normalized(mut self) -> Self {
        self.sections_order = normalize_order_list(&self.sections_order, DEFAULT_SECTIONS_ORDER);
        self.tiles_order = normalize_order_list(&self.tiles_order, DEFAULT_TILES_ORDER);
        self
    }
}

impl Default for ControlCenterConfig {
    fn default() -> Self {
        Self {
            show_updates: true,
            show_quick_share: true,
            show_settings: true,
            show_autolock: true,
            show_lock: true,
            show_power: true,
            show_wifi: true,
            show_bluetooth: true,
            show_dnd: true,
            show_mic: true,
            show_volume: true,
            show_brightness: true,
            show_ddc: true,
            show_night_light: true,
            show_power_profiles: true,
            show_fan_telemetry: true,
            show_cooler_boost: true,
            show_battery_limit: true,
            sections_order: DEFAULT_SECTIONS_ORDER.iter().map(|s| (*s).to_string()).collect(),
            tiles_order: DEFAULT_TILES_ORDER.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}

/// Returns the default path to `control_center.toml`.
pub fn control_center_toml_path() -> PathBuf {
    inerium_hw::sysfs::config_dir().join("inerium/control_center.toml")
}

/// Parses a `ControlCenterConfig` from a TOML string and normalizes order lists.
pub fn parse_control_center_toml(raw: &str) -> Result<ControlCenterConfig, String> {
    toml::from_str::<ControlCenterConfig>(raw)
        .map(ControlCenterConfig::normalized)
        .map_err(|e| format!("Failed to parse control_center.toml: {e}"))
}

/// Loads `ControlCenterConfig` from `path`, falling back to `Default` on missing/invalid files.
pub fn load_control_center_config_from(path: &Path) -> ControlCenterConfig {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => return ControlCenterConfig::default(),
        Err(err) => {
            eprintln!(
                "inerium-tools: failed to read {}: {err}; using default ControlCenterConfig",
                path.display()
            );
            return ControlCenterConfig::default();
        }
    };

    match parse_control_center_toml(&raw) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!(
                "inerium-tools: {err} ({}); using default ControlCenterConfig",
                path.display()
            );
            ControlCenterConfig::default()
        }
    }
}

/// Loads `ControlCenterConfig` from the default config path.
pub fn load_control_center_config() -> ControlCenterConfig {
    load_control_center_config_from(&control_center_toml_path())
}

/// Atomically writes `cfg` as TOML to `path` via a unique temporary file in the same directory.
pub fn save_control_center_config_to(path: &Path, cfg: &ControlCenterConfig) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create config directory {}: {e}", parent.display()))?;

    let normalized = cfg.clone().normalized();
    let toml_str = toml::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize ControlCenterConfig: {e}"))?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("control_center.toml");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(toml_str.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save {}: {err}", path.display()));
    }

    Ok(())
}

/// Saves `cfg` to the default `control_center.toml` path.
pub fn save_control_center_config(cfg: &ControlCenterConfig) -> Result<(), String> {
    save_control_center_config_to(&control_center_toml_path(), cfg)
}

/// Sends `reload-config\n` to `inerium-popups.sock` with 300 ms read/write timeouts.
pub fn send_reload_config() -> bool {
    let sock_path = crate::sys::runtime_dir().join("inerium-popups.sock");
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    if stream.write_all(b"reload-config\n").is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    stream.read(&mut buf).is_ok_and(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_enables_all_17_fields() {
        let cfg = ControlCenterConfig::default();
        assert!(cfg.show_updates);
        assert!(cfg.show_quick_share);
        assert!(cfg.show_settings);
        assert!(cfg.show_autolock);
        assert!(cfg.show_lock);
        assert!(cfg.show_power);
        assert!(cfg.show_wifi);
        assert!(cfg.show_bluetooth);
        assert!(cfg.show_dnd);
        assert!(cfg.show_mic);
        assert!(cfg.show_volume);
        assert!(cfg.show_brightness);
        assert!(cfg.show_ddc);
        assert!(cfg.show_night_light);
        assert!(cfg.show_power_profiles);
        assert!(cfg.show_fan_telemetry);
        assert!(cfg.show_cooler_boost);
        assert!(cfg.show_battery_limit);
    }

    #[test]
    fn partial_toml_preserves_defaults_for_omitted_fields() {
        let raw = "show_dnd = false\nshow_power = false\n";
        let cfg = parse_control_center_toml(raw).expect("partial TOML should parse");
        assert!(!cfg.show_dnd);
        assert!(!cfg.show_power);
        assert!(cfg.show_updates);
        assert!(cfg.show_quick_share);
        assert!(cfg.show_settings);
        assert!(cfg.show_autolock);
        assert!(cfg.show_lock);
        assert!(cfg.show_wifi);
        assert!(cfg.show_bluetooth);
        assert!(cfg.show_mic);
        assert!(cfg.show_volume);
        assert!(cfg.show_brightness);
        assert!(cfg.show_ddc);
        assert!(cfg.show_night_light);
        assert!(cfg.show_power_profiles);
        assert!(cfg.show_fan_telemetry);
        assert!(cfg.show_cooler_boost);
        assert!(cfg.show_battery_limit);
    }

    #[test]
    fn invalid_toml_and_missing_file_return_default() {
        assert!(parse_control_center_toml("not valid toml = [").is_err());

        let missing = Path::new("/nonexistent_inerium_test_dir_12345/control_center.toml");
        assert_eq!(load_control_center_config_from(missing), ControlCenterConfig::default());

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir = std::env::temp_dir().join(format!("inerium_cc_invalid_{}_{seq}", std::process::id()));
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let bad_file = temp_dir.join("control_center.toml");
        fs::write(&bad_file, "show_dnd = [broken").expect("write invalid TOML");

        let loaded = load_control_center_config_from(&bad_file);
        assert_eq!(loaded, ControlCenterConfig::default());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn save_and_load_roundtrip_in_temp_dir() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir = std::env::temp_dir().join(format!("inerium_cc_roundtrip_{}_{seq}", std::process::id()));
        let file_path = temp_dir.join("inerium/control_center.toml");

        let cfg = ControlCenterConfig {
            show_updates: false,
            show_ddc: false,
            show_cooler_boost: false,
            ..ControlCenterConfig::default()
        };

        save_control_center_config_to(&file_path, &cfg).expect("save should succeed");
        let loaded = load_control_center_config_from(&file_path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn old_toml_without_order_fields_uses_default_orders() {
        let raw = "show_wifi = false\nshow_night_light = false\n";
        let cfg = parse_control_center_toml(raw).expect("old TOML should parse");
        assert!(!cfg.show_wifi);
        assert!(!cfg.show_night_light);
        assert_eq!(cfg.sections_order, vec!["tiles", "sliders", "power"]);
        assert_eq!(cfg.tiles_order, vec!["wifi", "bluetooth", "dnd", "mic"]);
    }

    #[test]
    fn normalize_order_list_deduplicates_filters_unknown_and_appends_missing() {
        let raw = vec![
            "  POWER ".to_string(),
            "".to_string(),
            "unknown_section".to_string(),
            "power".to_string(),
            "tiles".to_string(),
        ];
        assert_eq!(
            normalize_order_list(&raw, DEFAULT_SECTIONS_ORDER),
            vec!["power", "tiles", "sliders"]
        );

        let tiles_raw = vec!["MIC".to_string(), "bogus".to_string(), "mic".to_string()];
        assert_eq!(
            normalize_order_list(&tiles_raw, DEFAULT_TILES_ORDER),
            vec!["mic", "wifi", "bluetooth", "dnd"]
        );
    }

    #[test]
    fn save_and_load_roundtrip_preserves_custom_orders() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir =
            std::env::temp_dir().join(format!("inerium_cc_order_{}_{seq}", std::process::id()));
        let file_path = temp_dir.join("inerium/control_center.toml");

        let cfg = ControlCenterConfig {
            sections_order: vec![
                "power".to_string(),
                "tiles".to_string(),
                "sliders".to_string(),
            ],
            tiles_order: vec![
                "mic".to_string(),
                "dnd".to_string(),
                "wifi".to_string(),
                "bluetooth".to_string(),
            ],
            ..ControlCenterConfig::default()
        };

        save_control_center_config_to(&file_path, &cfg).expect("save should succeed");
        let loaded = load_control_center_config_from(&file_path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
