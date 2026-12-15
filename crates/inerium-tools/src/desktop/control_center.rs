#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

//! Control Center visibility configuration (`~/.config/inerium/control_center.toml`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const DEFAULT_SECTIONS_ORDER: &[&str] = &["tiles", "sliders", "power"];
pub const DEFAULT_TILES_ORDER: &[&str] = &["wifi", "bluetooth", "dnd", "mic"];
pub const DEFAULT_HEADER_ORDER: &[&str] =
    &["quick_share", "settings", "autolock", "lock", "power"];
pub const EXTRA_BUILTIN_TILES: &[&str] = &[
    "notifications",
    "autolock",
    "night_light",
    "theme",
    "quick_share",
    "settings",
    "lock",
    "power",
];

fn default_true() -> bool {
    true
}

fn default_header_order() -> Vec<String> {
    DEFAULT_HEADER_ORDER
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Returns `true` if `id` is an opt-in extra built-in Control Center tile.
pub fn is_extra_builtin_tile(id: &str) -> bool {
    EXTRA_BUILTIN_TILES.contains(&id)
}

/// Packs tiles into a 2-column grid of rows according to each item's span (`1` or `2`).
pub fn pack_tile_rows<T>(items: &[T], mut span_of: impl FnMut(&T) -> u8) -> Vec<Vec<&T>> {
    let mut rows: Vec<Vec<&T>> = Vec::new();
    let mut current_row: Vec<&T> = Vec::with_capacity(2);

    for item in items {
        let span = if span_of(item) >= 2 { 2 } else { 1 };
        if span == 2 {
            if !current_row.is_empty() {
                rows.push(std::mem::replace(&mut current_row, Vec::with_capacity(2)));
            }
            rows.push(vec![item]);
        } else {
            current_row.push(item);
            if current_row.len() >= 2 {
                rows.push(std::mem::replace(&mut current_row, Vec::with_capacity(2)));
            }
        }
    }

    if !current_row.is_empty() {
        rows.push(current_row);
    }

    rows
}

/// User-defined quick action tile in Control Center (`[custom_tiles.<id>]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTileConfig {
    pub label: String,
    pub icon: String,
    pub command: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for CustomTileConfig {
    fn default() -> Self {
        Self {
            label: String::new(),
            icon: String::new(),
            command: String::new(),
            enabled: true,
        }
    }
}

/// Sanitizes an arbitrary string into a valid `[custom_tiles.<id>]` identifier
/// (lowercase ASCII alphanumeric plus `-` and `_`, falling back to `"tile"`).
pub fn sanitize_custom_tile_id(raw: &str) -> String {
    let mut slug = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch == '_' {
            if !slug.is_empty() && !slug.ends_with(['-', '_']) {
                slug.push(ch);
            }
        } else if !slug.is_empty() && !slug.ends_with(['-', '_']) {
            slug.push('-');
        }
    }
    while slug.ends_with(['-', '_']) {
        slug.pop();
    }
    if slug.is_empty() {
        "tile".to_string()
    } else {
        slug
    }
}

/// Formats a `custom_tiles` entry ID as a `tiles_order` key (`"custom/<id>"`).
pub fn custom_tile_key(id: &str) -> String {
    format!("custom/{id}")
}

/// Extracts the `<id>` from a `"custom/<id>"` tile key.
pub fn parse_custom_tile_key(key: &str) -> Option<&str> {
    key.strip_prefix("custom/")
}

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

/// Normalizes `tiles_order` against `DEFAULT_TILES_ORDER`, opt-in `EXTRA_BUILTIN_TILES`,
/// and `custom_tiles`.
pub fn normalize_tiles_order(
    raw: &[String],
    custom_tiles: &BTreeMap<String, CustomTileConfig>,
) -> Vec<String> {
    let mut out = Vec::with_capacity(DEFAULT_TILES_ORDER.len() + custom_tiles.len());
    for item in raw {
        let trimmed = item.trim();
        let lower = trimmed.to_ascii_lowercase();
        if DEFAULT_TILES_ORDER.iter().any(|&d| d == lower) || is_extra_builtin_tile(&lower) {
            if !out.iter().any(|e| e == &lower) {
                out.push(lower);
            }
            continue;
        }
        if let Some(cid) = parse_custom_tile_key(trimmed)
            && custom_tiles.contains_key(cid)
        {
            let key = custom_tile_key(cid);
            if !out.iter().any(|e| e == &key) {
                out.push(key);
            }
        } else if let Some(cid) = parse_custom_tile_key(&lower)
            && custom_tiles.contains_key(cid)
        {
            let key = custom_tile_key(cid);
            if !out.iter().any(|e| e == &key) {
                out.push(key);
            }
        }
    }
    for &d in DEFAULT_TILES_ORDER {
        if !out.iter().any(|e| e == d) {
            out.push(d.to_string());
        }
    }
    for id in custom_tiles.keys() {
        let key = custom_tile_key(id);
        if !out.iter().any(|e| e == &key) {
            out.push(key);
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

    // Layout ordering & tile spans
    pub sections_order: Vec<String>,
    pub tiles_order: Vec<String>,
    #[serde(default = "default_header_order")]
    pub header_order: Vec<String>,
    #[serde(default)]
    pub tile_spans: BTreeMap<String, u8>,

    // User-defined custom quick tiles
    #[serde(default)]
    pub custom_tiles: BTreeMap<String, CustomTileConfig>,
}

impl ControlCenterConfig {
    /// Returns the column span (`1` or `2`) for tile `id`.
    pub fn tile_span(&self, id: &str) -> u8 {
        if self.tile_spans.get(id).copied().is_some_and(|s| s >= 2) {
            2
        } else {
            1
        }
    }

    /// Sets the column span for tile `id` (`>= 2` stores `2`; `<= 1` removes the entry).
    pub fn set_tile_span(&mut self, id: &str, span: u8) {
        if span >= 2 {
            self.tile_spans.insert(id.to_string(), 2);
        } else {
            self.tile_spans.remove(id);
        }
    }

    /// Normalizes ordering lists and `tile_spans` against canonical defaults and `custom_tiles`.
    pub fn normalized(mut self) -> Self {
        self.sections_order = normalize_order_list(&self.sections_order, DEFAULT_SECTIONS_ORDER);
        self.header_order = normalize_order_list(&self.header_order, DEFAULT_HEADER_ORDER);
        self.tiles_order = normalize_tiles_order(&self.tiles_order, &self.custom_tiles);

        let mut clean_spans = BTreeMap::new();
        for (raw_key, &span) in &self.tile_spans {
            if span < 2 {
                continue;
            }
            let trimmed = raw_key.trim();
            let lower = trimmed.to_ascii_lowercase();
            let canonical = if self.tiles_order.iter().any(|k| k == &lower) {
                Some(lower)
            } else if self.tiles_order.iter().any(|k| k == trimmed) {
                Some(trimmed.to_string())
            } else {
                None
            };
            if let Some(key) = canonical {
                clean_spans.insert(key, 2);
            }
        }
        self.tile_spans = clean_spans;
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
            header_order: default_header_order(),
            tile_spans: BTreeMap::new(),
            custom_tiles: BTreeMap::new(),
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

    #[test]
    fn sanitize_and_key_helpers_work() {
        assert_eq!(sanitize_custom_tile_id("  My Terminal_1! "), "my-terminal_1");
        assert_eq!(sanitize_custom_tile_id("---"), "tile");
        assert_eq!(sanitize_custom_tile_id(""), "tile");
        assert_eq!(sanitize_custom_tile_id("Терминал"), "tile");
        assert_eq!(custom_tile_key("term"), "custom/term");
        assert_eq!(parse_custom_tile_key("custom/term"), Some("term"));
        assert_eq!(parse_custom_tile_key("wifi"), None);
    }

    #[test]
    fn legacy_toml_without_custom_tiles_parses_with_default_order() {
        let raw = r#"
show_wifi = true
show_dnd = false
tiles_order = ["dnd", "wifi", "mic", "bluetooth"]
"#;
        let cfg = parse_control_center_toml(raw).expect("legacy TOML should parse");
        assert!(cfg.custom_tiles.is_empty());
        assert_eq!(cfg.tiles_order, vec!["dnd", "wifi", "mic", "bluetooth"]);
        assert_eq!(cfg.sections_order, vec!["tiles", "sliders", "power"]);
    }

    #[test]
    fn normalized_preserves_interleaved_custom_tiles_and_prunes_dangling() {
        let mut custom_tiles = BTreeMap::new();
        custom_tiles.insert(
            "term".to_string(),
            CustomTileConfig {
                label: "Terminal".to_string(),
                icon: "󰆍".to_string(),
                command: "kitty".to_string(),
                enabled: true,
            },
        );
        custom_tiles.insert(
            "shot".to_string(),
            CustomTileConfig {
                label: "Screenshot".to_string(),
                icon: "󰹑".to_string(),
                command: "hypr-screenshot".to_string(),
                enabled: false,
            },
        );

        let cfg = ControlCenterConfig {
            tiles_order: vec![
                "custom/term".to_string(),
                "wifi".to_string(),
                "custom/missing".to_string(),
                "unknown".to_string(),
                "custom/term".to_string(),
                "mic".to_string(),
            ],
            custom_tiles,
            ..ControlCenterConfig::default()
        }
        .normalized();

        assert_eq!(
            cfg.tiles_order,
            vec![
                "custom/term",
                "wifi",
                "mic",
                "bluetooth",
                "dnd",
                "custom/shot",
            ]
        );
    }

    #[test]
    fn toml_roundtrip_with_custom_tiles() {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir =
            std::env::temp_dir().join(format!("inerium_cc_custom_{}_{seq}", std::process::id()));
        let file_path = temp_dir.join("inerium/control_center.toml");

        let mut custom_tiles = BTreeMap::new();
        custom_tiles.insert(
            "term".to_string(),
            CustomTileConfig {
                label: "Terminal".to_string(),
                icon: "󰆍".to_string(),
                command: "uwsm app -- kitty".to_string(),
                enabled: true,
            },
        );

        let cfg = ControlCenterConfig {
            tiles_order: vec![
                "wifi".to_string(),
                "custom/term".to_string(),
                "bluetooth".to_string(),
                "dnd".to_string(),
                "mic".to_string(),
            ],
            custom_tiles,
            ..ControlCenterConfig::default()
        };

        save_control_center_config_to(&file_path, &cfg).expect("save should succeed");
        let loaded = load_control_center_config_from(&file_path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn pack_tile_rows_handles_1x_and_2x_combinations() {
        let empty: Vec<(&str, u8)> = Vec::new();
        assert!(pack_tile_rows(&empty, |(_, s)| *s).is_empty());

        let only_1x = [("a", 1u8), ("b", 1), ("c", 1), ("d", 1)];
        let packed_1x: Vec<Vec<&str>> = pack_tile_rows(&only_1x, |(_, s)| *s)
            .into_iter()
            .map(|r| r.into_iter().map(|(id, _)| *id).collect())
            .collect();
        assert_eq!(packed_1x, vec![vec!["a", "b"], vec!["c", "d"]]);

        let mixed = [("a", 1u8), ("b", 2), ("c", 1), ("d", 1), ("e", 2)];
        let packed_mixed: Vec<Vec<&str>> = pack_tile_rows(&mixed, |(_, s)| *s)
            .into_iter()
            .map(|r| r.into_iter().map(|(id, _)| *id).collect())
            .collect();
        assert_eq!(
            packed_mixed,
            vec![vec!["a"], vec!["b"], vec!["c", "d"], vec!["e"]]
        );

        let only_2x = [("a", 2u8), ("b", 3)];
        let packed_2x: Vec<Vec<&str>> = pack_tile_rows(&only_2x, |(_, s)| *s)
            .into_iter()
            .map(|r| r.into_iter().map(|(id, _)| *id).collect())
            .collect();
        assert_eq!(packed_2x, vec![vec!["a"], vec!["b"]]);
    }

    #[test]
    fn normalized_preserves_extra_tiles_and_cleans_spans_and_header_order() {
        let mut custom_tiles = BTreeMap::new();
        custom_tiles.insert(
            "term".to_string(),
            CustomTileConfig {
                label: "Terminal".to_string(),
                icon: "󰆍".to_string(),
                command: "kitty".to_string(),
                enabled: true,
            },
        );

        let mut tile_spans = BTreeMap::new();
        tile_spans.insert("wifi".to_string(), 5);
        tile_spans.insert("notifications".to_string(), 2);
        tile_spans.insert("mic".to_string(), 1);
        tile_spans.insert("theme".to_string(), 2); // not in tiles_order -> pruned
        tile_spans.insert("custom/missing".to_string(), 2);
        tile_spans.insert("custom/term".to_string(), 2);

        let cfg = ControlCenterConfig {
            tiles_order: vec![
                "notifications".to_string(),
                "wifi".to_string(),
                "NOTIFICATIONS".to_string(),
                "custom/term".to_string(),
            ],
            header_order: vec![
                " POWER ".to_string(),
                "bogus".to_string(),
                "power".to_string(),
                "settings".to_string(),
            ],
            tile_spans,
            custom_tiles,
            ..ControlCenterConfig::default()
        }
        .normalized();

        assert_eq!(
            cfg.tiles_order,
            vec![
                "notifications",
                "wifi",
                "custom/term",
                "bluetooth",
                "dnd",
                "mic",
            ]
        );
        // Other EXTRA_BUILTIN_TILES must NOT be auto-appended
        for extra in EXTRA_BUILTIN_TILES {
            if *extra != "notifications" {
                assert!(!cfg.tiles_order.iter().any(|t| t == extra));
            }
        }

        assert_eq!(
            cfg.header_order,
            vec!["power", "settings", "quick_share", "autolock", "lock"]
        );

        assert_eq!(cfg.tile_span("wifi"), 2);
        assert_eq!(cfg.tile_span("notifications"), 2);
        assert_eq!(cfg.tile_span("custom/term"), 2);
        assert_eq!(cfg.tile_span("mic"), 1);
        assert!(!cfg.tile_spans.contains_key("mic"));
        assert!(!cfg.tile_spans.contains_key("theme"));
        assert!(!cfg.tile_spans.contains_key("custom/missing"));
    }

    #[test]
    fn old_toml_without_tile_spans_and_header_order_is_backward_compatible() {
        let raw = r#"
show_updates = false
show_dnd = true
tiles_order = ["dnd", "mic", "wifi", "bluetooth"]
"#;
        let mut cfg = parse_control_center_toml(raw).expect("legacy TOML should parse");
        assert!(!cfg.show_updates);
        assert_eq!(
            cfg.header_order,
            vec!["quick_share", "settings", "autolock", "lock", "power"]
        );
        assert!(cfg.tile_spans.is_empty());
        assert_eq!(cfg.tile_span("dnd"), 1);

        cfg.set_tile_span("dnd", 2);
        assert_eq!(cfg.tile_span("dnd"), 2);
        assert_eq!(cfg.tile_spans.get("dnd").copied(), Some(2));
        cfg.set_tile_span("dnd", 1);
        assert_eq!(cfg.tile_span("dnd"), 1);
        assert!(!cfg.tile_spans.contains_key("dnd"));
    }
}
