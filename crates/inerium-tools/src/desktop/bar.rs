#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Configuration and IPC client for `inerium-bar` (`~/.config/inerium/bar.toml`).

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// List of all 18 built-in `inerium-bar` modules.
pub const BUILTIN_MODULES: &[&str] = &[
    "launcher",
    "workspaces",
    "window",
    "hwmon",
    "mpris",
    "clock",
    "tray",
    "layout",
    "audio",
    "network",
    "hotspot",
    "bluetooth",
    "battery",
    "notifications",
    "dnd",
    "control",
    "power",
    "spacer",
];

/// Supported distribution icons: `(id, glyph, label)`.
pub const DISTRO_ICONS: &[(&str, &str, &str)] = &[
    ("cachyos", "", "CachyOS"),
    ("arch", "󰣇", "Arch Linux"),
    ("arch-classic", "", "Arch Linux (Classic)"),
    ("endeavouros", "", "EndeavourOS"),
    ("manjaro", "", "Manjaro Linux"),
    ("garuda", "", "Garuda Linux"),
    ("artix", "", "Artix Linux"),
    ("archcraft", "", "Archcraft"),
    ("arcolinux", "", "ArcoLinux"),
    ("blackarch", "", "BlackArch"),
    ("tux", "", "Linux (Tux)"),
];

/// Minimum allowed signed offset (in pixels) between the bar and tiled windows.
pub const WINDOW_GAP_MIN: i32 = -32;
/// Maximum allowed signed offset (in pixels) between the bar and tiled windows.
pub const WINDOW_GAP_MAX: i32 = 32;

/// Screen edge where the bar is anchored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarPosition {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl BarPosition {
    /// Returns `true` when the bar is anchored to the left or right screen edge.
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Global bar geometry and appearance settings (`[bar]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarGeneralConfig {
    pub position: BarPosition,
    pub height: u32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub window_gap: i32,
    pub margin_x: i32,
    pub spacing: i32,
    pub distro_icon: String,
}

impl Default for BarGeneralConfig {
    fn default() -> Self {
        Self {
            position: BarPosition::Top,
            height: 32,
            margin_top: 4,
            margin_bottom: 4,
            window_gap: 4,
            margin_x: 4,
            spacing: 4,
            distro_icon: "auto".to_string(),
        }
    }
}

impl BarGeneralConfig {
    /// Clamps numeric geometry values to safe bounds.
    pub fn normalized(mut self) -> Self {
        self.height = self.height.clamp(24, 64);
        self.margin_top = self.margin_top.clamp(0, 32);
        self.margin_bottom = self.margin_bottom.clamp(0, 32);
        self.window_gap = self.window_gap.clamp(WINDOW_GAP_MIN, WINDOW_GAP_MAX);
        self.margin_x = self.margin_x.clamp(0, 64);
        self.spacing = self.spacing.clamp(0, 24);
        let trimmed_icon = self.distro_icon.trim();
        self.distro_icon = if trimmed_icon.is_empty() {
            "auto".to_string()
        } else {
            trimmed_icon.to_string()
        };
        self
    }
}

/// Module group definition (`[groups.<name>]`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BarGroupConfig {
    pub modules: Vec<String>,
}

/// Per-output overrides (`[outputs."<connector>"]`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputOverrideConfig {
    pub enabled: Option<bool>,
    pub position: Option<BarPosition>,
    pub height: Option<u32>,
    pub margin_top: Option<i32>,
    pub margin_bottom: Option<i32>,
    pub window_gap: Option<i32>,
    pub margin_x: Option<i32>,
    pub left: Option<Vec<String>>,
    pub center: Option<Vec<String>>,
    pub right: Option<Vec<String>>,
}

impl OutputOverrideConfig {
    /// Clamps any present numeric override fields to safe bounds.
    pub fn normalized(mut self) -> Self {
        self.height = self.height.map(|v| v.clamp(24, 64));
        self.margin_top = self.margin_top.map(|v| v.clamp(0, 32));
        self.margin_bottom = self.margin_bottom.map(|v| v.clamp(0, 32));
        self.window_gap = self
            .window_gap
            .map(|v| v.clamp(WINDOW_GAP_MIN, WINDOW_GAP_MAX));
        self.margin_x = self.margin_x.map(|v| v.clamp(0, 64));
        self
    }
}

/// Effective bar configuration resolved for a specific Wayland output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedOutputBar {
    pub enabled: bool,
    pub position: BarPosition,
    pub height: u32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub window_gap: i32,
    pub margin_x: i32,
    pub spacing: i32,
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
}

/// Icon mapping for `format-icons` / `format_icons` in `[modules.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FormatIcons {
    /// Ordered icon ramp mapped linearly across `0..=100%`.
    Scale(Vec<String>),
    /// Key-value map for named states or workspace IDs (`"default"` acts as fallback).
    Map(BTreeMap<String, String>),
}

impl FormatIcons {
    /// Picks an icon for a `0..=100` percentage value.
    pub fn pick_by_percent(&self, pct: u32) -> Option<&str> {
        match self {
            Self::Scale(items) => {
                if items.is_empty() {
                    return None;
                }
                let clamped = pct.min(100) as usize;
                let idx = (clamped * items.len().saturating_sub(1) + 50) / 100;
                items.get(idx).map(String::as_str)
            }
            Self::Map(map) => {
                let key = pct.to_string();
                map.get(&key)
                    .or_else(|| map.get("default"))
                    .map(String::as_str)
            }
        }
    }

    /// Picks an icon by named state/key (falling back to `"default"`).
    pub fn pick_by_key(&self, key: &str) -> Option<&str> {
        match self {
            Self::Map(map) => map
                .get(key)
                .or_else(|| map.get("default"))
                .map(String::as_str),
            Self::Scale(items) => items.first().map(String::as_str),
        }
    }
}

/// Renders a bar module `format` template in a single pass over `{placeholder}` tokens.
pub fn render_module_template(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(open) = rest.find('{') {
        if let Some(prefix) = rest.get(..open) {
            out.push_str(prefix);
        }
        let after_open = rest.get(open + 1..).unwrap_or("");
        if let Some(close) = after_open.find('}') {
            let key = after_open.get(..close).unwrap_or("");
            if let Some((_, val)) = vars.iter().find(|(k, _)| *k == key) {
                out.push_str(val);
            } else if let Some(raw) = rest.get(open..open + 1 + close + 1) {
                out.push_str(raw);
            }
            rest = after_open.get(close + 1..).unwrap_or("");
        } else {
            if let Some(tail) = rest.get(open..) {
                out.push_str(tail);
            }
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Per-module options and pointer/scroll actions (`[modules.<name>]`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinModuleConfig {
    pub title_max_len: Option<usize>,
    pub ignored_players: Vec<String>,
    pub show_seconds: Option<bool>,
    pub detailed: Option<bool>,
    pub format: Option<String>,
    #[serde(alias = "format-icons")]
    pub format_icons: Option<FormatIcons>,
    pub show_empty: Option<bool>,
    pub persistent: Option<Vec<i32>>,
    pub on_click: Option<String>,
    pub on_click_right: Option<String>,
    pub on_click_middle: Option<String>,
    pub on_scroll_up: Option<String>,
    pub on_scroll_down: Option<String>,
}

/// Output format for custom script modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomReturnType {
    #[default]
    Text,
    Json,
}

/// Custom script module definition (`[custom.<name>]`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomModuleConfig {
    pub exec: String,
    pub interval: Option<u64>,
    pub return_type: CustomReturnType,
    #[serde(default, deserialize_with = "deserialize_optional_signal")]
    pub signal: Option<String>,
    pub format: Option<String>,
    pub tooltip: Option<String>,
    pub on_click: Option<String>,
    pub on_click_right: Option<String>,
    pub on_click_middle: Option<String>,
    pub on_scroll_up: Option<String>,
    pub on_scroll_down: Option<String>,
}

fn deserialize_optional_signal<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    struct SignalVisitor;

    impl<'de> serde::de::Visitor<'de> for SignalVisitor {
        type Value = Option<String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a string, integer, or null for custom module signal")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(None)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(None)
        }

        fn visit_some<D2>(self, deserializer: D2) -> Result<Self::Value, D2::Error>
        where
            D2: Deserializer<'de>,
        {
            deserializer.deserialize_any(SignalValueVisitor).map(Some)
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(Some(v.to_string()))
        }

        fn visit_string<E>(self, v: String) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(Some(v))
        }

        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(Some(v.to_string()))
        }

        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(Some(v.to_string()))
        }
    }

    struct SignalValueVisitor;

    impl<'de> serde::de::Visitor<'de> for SignalValueVisitor {
        type Value = String;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a string or integer")
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(v.to_string())
        }

        fn visit_string<E>(self, v: String) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(v)
        }

        fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(v.to_string())
        }

        fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(v.to_string())
        }
    }

    deserializer.deserialize_option(SignalVisitor)
}

/// Root configuration for `inerium-bar` (`~/.config/inerium/bar.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub bar: BarGeneralConfig,
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
    pub groups: BTreeMap<String, BarGroupConfig>,
    pub outputs: BTreeMap<String, OutputOverrideConfig>,
    pub modules: BTreeMap<String, BuiltinModuleConfig>,
    pub custom: BTreeMap<String, CustomModuleConfig>,
}

fn default_bar_groups() -> BTreeMap<String, BarGroupConfig> {
    let mut groups = BTreeMap::new();
    groups.insert(
        "status".to_string(),
        BarGroupConfig {
            modules: vec![
                "layout".to_string(),
                "audio".to_string(),
                "network".to_string(),
                "hotspot".to_string(),
                "bluetooth".to_string(),
                "battery".to_string(),
            ],
        },
    );
    groups.insert(
        "session".to_string(),
        BarGroupConfig {
            modules: vec![
                "notifications".to_string(),
                "control".to_string(),
                "power".to_string(),
            ],
        },
    );
    groups
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            bar: BarGeneralConfig::default(),
            left: vec![
                "launcher".to_string(),
                "workspaces".to_string(),
                "hwmon".to_string(),
                "mpris".to_string(),
            ],
            center: vec!["clock".to_string()],
            right: vec![
                "tray".to_string(),
                "group/status".to_string(),
                "group/session".to_string(),
            ],
            groups: default_bar_groups(),
            outputs: BTreeMap::new(),
            modules: BTreeMap::new(),
            custom: BTreeMap::new(),
        }
    }
}

impl BarConfig {
    /// Clamps numeric fields across global settings and per-output overrides,
    /// and ensures default groups (`status`, `session`) are present if omitted.
    pub fn normalized(mut self) -> Self {
        self.bar = self.bar.normalized();
        for (name, group) in default_bar_groups() {
            self.groups.entry(name).or_insert(group);
        }
        for override_cfg in self.outputs.values_mut() {
            let taken = std::mem::take(override_cfg);
            *override_cfg = taken.normalized();
        }
        self
    }

    /// Resolves effective bar geometry and module layout for `connector`.
    pub fn resolve_for_output(&self, connector: &str) -> ResolvedOutputBar {
        let base = self.bar.clone().normalized();
        let ov = self.outputs.get(connector);
        ResolvedOutputBar {
            enabled: ov.and_then(|o| o.enabled).unwrap_or(true),
            position: ov.and_then(|o| o.position).unwrap_or(base.position),
            height: ov
                .and_then(|o| o.height)
                .map(|v| v.clamp(24, 64))
                .unwrap_or(base.height),
            margin_top: ov
                .and_then(|o| o.margin_top)
                .map(|v| v.clamp(0, 32))
                .unwrap_or(base.margin_top),
            margin_bottom: ov
                .and_then(|o| o.margin_bottom)
                .map(|v| v.clamp(0, 32))
                .unwrap_or(base.margin_bottom),
            window_gap: ov
                .and_then(|o| o.window_gap)
                .map(|v| v.clamp(WINDOW_GAP_MIN, WINDOW_GAP_MAX))
                .unwrap_or(base.window_gap),
            margin_x: ov
                .and_then(|o| o.margin_x)
                .map(|v| v.clamp(0, 64))
                .unwrap_or(base.margin_x),
            spacing: base.spacing,
            left: ov
                .and_then(|o| o.left.clone())
                .unwrap_or_else(|| self.left.clone()),
            center: ov
                .and_then(|o| o.center.clone())
                .unwrap_or_else(|| self.center.clone()),
            right: ov
                .and_then(|o| o.right.clone())
                .unwrap_or_else(|| self.right.clone()),
        }
    }
}

/// Parsed output of a Waybar-compatible custom JSON module.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CustomJsonOutput {
    pub text: String,
    pub tooltip: Option<String>,
    pub classes: Vec<String>,
    pub alt: Option<String>,
    pub percentage: Option<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WaybarClassField {
    Single(String),
    List(Vec<String>),
}

#[derive(Debug, Deserialize)]
struct RawCustomJson {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    tooltip: Option<String>,
    #[serde(default)]
    class: Option<WaybarClassField>,
    #[serde(default)]
    alt: Option<String>,
    #[serde(default)]
    percentage: Option<f64>,
}

/// Parses a Waybar-compatible JSON line emitted by a `[custom.*]` script.
pub fn parse_custom_json(raw: &str) -> Result<CustomJsonOutput, String> {
    let parsed: RawCustomJson =
        serde_json::from_str(raw).map_err(|e| format!("Failed to parse custom JSON: {e}"))?;

    let classes = match parsed.class {
        Some(WaybarClassField::Single(s)) => s
            .split_whitespace()
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect(),
        Some(WaybarClassField::List(items)) => items
            .into_iter()
            .flat_map(|item| {
                item.split_whitespace()
                    .filter(|c| !c.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect(),
        None => Vec::new(),
    };

    let percentage = parsed.percentage.and_then(|p| {
        if p.is_nan() {
            None
        } else {
            Some(p.round().clamp(0.0, 100.0) as u8)
        }
    });

    Ok(CustomJsonOutput {
        text: parsed.text.unwrap_or_default(),
        tooltip: parsed.tooltip,
        classes,
        alt: parsed.alt,
        percentage,
    })
}

/// Resolves a distro icon glyph by ID or alias (case-insensitive).
pub fn resolve_distro_glyph(key: &str) -> Option<&'static str> {
    match key.trim().to_ascii_lowercase().as_str() {
        "cachyos" | "cachy" => Some(""),
        "arch" | "archlinux" => Some("󰣇"),
        "arch-classic" | "classic" => Some(""),
        "endeavouros" | "endeavour" | "eos" => Some(""),
        "manjaro" => Some(""),
        "garuda" => Some(""),
        "artix" => Some(""),
        "archcraft" => Some(""),
        "arcolinux" | "arco" => Some(""),
        "blackarch" => Some(""),
        "tux" | "linux" => Some(""),
        _ => None,
    }
}

/// Extracts the normalized `ID` value from `/etc/os-release` content, defaulting to `"arch"`.
pub fn detect_distro_id_from_os_release(content: &str) -> String {
    content
        .lines()
        .find_map(|line| {
            let trimmed = line.trim();
            let val = trimmed.strip_prefix("ID=")?;
            let unquoted = val.trim().trim_matches('"').trim_matches('\'').trim();
            if unquoted.is_empty() {
                None
            } else {
                Some(unquoted.to_ascii_lowercase())
            }
        })
        .unwrap_or_else(|| "arch".to_string())
}

/// Resolves the effective launcher glyph for `configured` (reads `/etc/os-release` for `"auto"`).
pub fn resolve_effective_distro_glyph(configured: &str) -> &'static str {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        let os_id = fs::read_to_string("/etc/os-release")
            .ok()
            .map(|content| detect_distro_id_from_os_release(&content))
            .unwrap_or_else(|| "arch".to_string());
        return resolve_distro_glyph(&os_id).unwrap_or("󰣇");
    }
    resolve_distro_glyph(trimmed).unwrap_or("󰣇")
}

/// Returns the default path to `bar.toml` (`~/.config/inerium/bar.toml`).
pub fn bar_toml_path() -> PathBuf {
    inerium_hw::sysfs::config_dir().join("inerium/bar.toml")
}

/// Returns the default path to `bar.css` (`~/.config/inerium/bar.css`).
pub fn bar_css_path() -> PathBuf {
    inerium_hw::sysfs::config_dir().join("inerium/bar.css")
}

/// Parses and normalizes a `BarConfig` from a TOML string.
pub fn parse_bar_toml(raw: &str) -> Result<BarConfig, String> {
    let cfg: BarConfig =
        toml::from_str(raw).map_err(|e| format!("Failed to parse bar.toml: {e}"))?;
    Ok(cfg.normalized())
}

/// Loads `BarConfig` from `path`, returning `(Default, None)` if missing or `(Default, Some(err))` on error.
pub fn load_bar_config_from(path: &Path) -> (BarConfig, Option<String>) {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => return (BarConfig::default(), None),
        Err(err) => {
            return (
                BarConfig::default(),
                Some(format!("Failed to read {}: {err}", path.display())),
            );
        }
    };

    match parse_bar_toml(&raw) {
        Ok(cfg) => (cfg, None),
        Err(err) => (BarConfig::default(), Some(err)),
    }
}

/// Loads `BarConfig` from the default `bar.toml` path.
pub fn load_bar_config() -> (BarConfig, Option<String>) {
    load_bar_config_from(&bar_toml_path())
}

/// Atomically writes `cfg` as TOML to `path` via a unique temporary file in the same directory.
pub fn save_bar_config_to(path: &Path, cfg: &BarConfig) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create config directory {}: {e}", parent.display()))?;

    let normalized = cfg.clone().normalized();
    let toml_str = toml::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize BarConfig: {e}"))?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bar.toml");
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

/// Saves `cfg` to the default `bar.toml` path.
pub fn save_bar_config(cfg: &BarConfig) -> Result<(), String> {
    save_bar_config_to(&bar_toml_path(), cfg)
}

/// Updates `bar.distro_icon` in `path` (creates a default config if the file does not exist).
pub fn update_bar_distro_icon_in(path: &Path, distro_id: &str) -> Result<(), String> {
    let mut cfg = match fs::read_to_string(path) {
        Ok(raw) => parse_bar_toml(&raw)?,
        Err(err) if err.kind() == ErrorKind::NotFound => BarConfig::default(),
        Err(err) => return Err(format!("Failed to read {}: {err}", path.display())),
    };
    cfg.bar.distro_icon = distro_id.trim().to_string();
    save_bar_config_to(path, &cfg)
}

/// Returns the IPC socket path for `inerium-bar`.
pub fn bar_sock_path() -> PathBuf {
    crate::sys::runtime_dir().join("inerium-bar.sock")
}

/// Sends a single-line command to `inerium-bar.sock` with 300 ms read/write timeouts.
pub fn send_bar_command(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() || trimmed.contains(['\n', '\r']) {
        return false;
    }
    let Ok(mut stream) = UnixStream::connect(bar_sock_path()) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    let payload = format!("{trimmed}\n");
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    stream.read(&mut buf).is_ok_and(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "inerium_bar_test_{label}_{}_{}",
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn default_config_and_normalization_clamp() {
        let def = BarConfig::default();
        assert_eq!(def.bar.position, BarPosition::Top);
        assert_eq!(def.bar.height, 32);
        assert_eq!(def.bar.margin_top, 4);
        assert_eq!(def.bar.margin_bottom, 4);
        assert_eq!(def.bar.window_gap, 4);
        assert_eq!(def.bar.margin_x, 4);
        assert_eq!(def.bar.spacing, 4);
        assert_eq!(def.bar.distro_icon, "auto");
        assert_eq!(
            def.left,
            vec!["launcher", "workspaces", "hwmon", "mpris"]
        );
        assert_eq!(def.center, vec!["clock"]);
        assert_eq!(
            def.right,
            vec!["tray", "group/status", "group/session"]
        );
        assert_eq!(
            def.groups.get("status").map(|g| g.modules.as_slice()),
            Some(
                &[
                    "layout".to_string(),
                    "audio".to_string(),
                    "network".to_string(),
                    "hotspot".to_string(),
                    "bluetooth".to_string(),
                    "battery".to_string(),
                ][..]
            )
        );
        assert_eq!(
            def.groups.get("session").map(|g| g.modules.as_slice()),
            Some(
                &[
                    "notifications".to_string(),
                    "control".to_string(),
                    "power".to_string()
                ][..]
            )
        );
        assert_eq!(BUILTIN_MODULES.len(), 18);

        let mut extreme = BarConfig::default();
        extreme.bar.height = 10;
        extreme.bar.margin_top = -5;
        extreme.bar.margin_bottom = 99;
        extreme.bar.window_gap = -99;
        extreme.bar.margin_x = 120;
        extreme.bar.spacing = -2;
        extreme.bar.distro_icon = "   ".to_string();

        let clamped = extreme.normalized();
        assert_eq!(clamped.bar.height, 24);
        assert_eq!(clamped.bar.margin_top, 0);
        assert_eq!(clamped.bar.margin_bottom, 32);
        assert_eq!(clamped.bar.window_gap, WINDOW_GAP_MIN);
        assert_eq!(clamped.bar.margin_x, 64);
        assert_eq!(clamped.bar.spacing, 0);
        assert_eq!(clamped.bar.distro_icon, "auto");

        let mut upper = BarConfig::default();
        upper.bar.height = 200;
        upper.bar.window_gap = 99;
        upper.bar.margin_x = -10;
        upper.bar.spacing = 100;
        let upper_clamped = upper.normalized();
        assert_eq!(upper_clamped.bar.height, 64);
        assert_eq!(upper_clamped.bar.window_gap, WINDOW_GAP_MAX);
        assert_eq!(upper_clamped.bar.margin_x, 0);
        assert_eq!(upper_clamped.bar.spacing, 24);
    }

    #[test]
    fn partial_toml_preserves_default_layout_and_groups() {
        let raw = r#"
[bar]
position = "bottom"
"#;
        let cfg = parse_bar_toml(raw).expect("partial TOML should parse");
        assert_eq!(cfg.bar.position, BarPosition::Bottom);
        assert_eq!(cfg.bar.height, 32);
        assert_eq!(cfg.bar.window_gap, 4);
        assert_eq!(cfg.bar.distro_icon, "auto");
        assert_eq!(cfg.left, BarConfig::default().left);
        assert_eq!(cfg.center, BarConfig::default().center);
        assert_eq!(cfg.right, BarConfig::default().right);
        assert_eq!(cfg.groups, BarConfig::default().groups);
    }

    #[test]
    fn partial_groups_preserve_defaults_and_respect_explicit_override() {
        let raw_custom = r#"
[groups.custom_island]
modules = ["hwmon", "mpris"]
"#;
        let cfg_custom = parse_bar_toml(raw_custom).expect("partial groups TOML should parse");
        assert_eq!(
            cfg_custom.groups.get("custom_island").map(|g| g.modules.as_slice()),
            Some(&["hwmon".to_string(), "mpris".to_string()][..])
        );
        assert_eq!(
            cfg_custom.groups.get("status"),
            BarConfig::default().groups.get("status")
        );
        assert_eq!(
            cfg_custom.groups.get("session"),
            BarConfig::default().groups.get("session")
        );

        let raw_override = r#"
[groups.status]
modules = ["audio"]
"#;
        let cfg_override = parse_bar_toml(raw_override).expect("status override TOML should parse");
        assert_eq!(
            cfg_override.groups.get("status").map(|g| g.modules.as_slice()),
            Some(&["audio".to_string()][..])
        );
        assert_eq!(
            cfg_override.groups.get("session"),
            BarConfig::default().groups.get("session")
        );
    }

    #[test]
    fn output_override_resolves_only_specified_fields() {
        let raw = r#"
[bar]
position = "top"
height = 36
window_gap = -4
margin_x = 12

[outputs."HDMI-A-1"]
position = "bottom"
height = 100
window_gap = -10
center = ["clock", "mpris"]
"#;
        let cfg = parse_bar_toml(raw).expect("output override TOML should parse");
        let hdmi = cfg.resolve_for_output("HDMI-A-1");
        assert_eq!(hdmi.position, BarPosition::Bottom);
        assert_eq!(hdmi.height, 64);
        assert_eq!(hdmi.window_gap, -10);
        assert_eq!(hdmi.margin_x, 12);
        assert_eq!(hdmi.margin_top, 4);
        assert_eq!(hdmi.left, cfg.left);
        assert_eq!(hdmi.center, vec!["clock", "mpris"]);
        assert_eq!(hdmi.right, cfg.right);

        let dp = cfg.resolve_for_output("DP-1");
        assert_eq!(dp.position, BarPosition::Top);
        assert_eq!(dp.height, 36);
        assert_eq!(dp.window_gap, -4);
        assert_eq!(dp.center, cfg.center);
    }

    #[test]
    fn custom_modules_support_numeric_and_string_signal() {
        let raw = r#"
[custom.weather]
exec = "curl -s wttr.in"
interval = 600
return_type = "json"
signal = 8

[custom.updates]
exec = "checkupdates-stream"
return_type = "text"
signal = "custom-sig"
"#;
        let cfg = parse_bar_toml(raw).expect("custom modules should parse");
        let weather = cfg.custom.get("weather").expect("weather present");
        assert_eq!(weather.return_type, CustomReturnType::Json);
        assert_eq!(weather.interval, Some(600));
        assert_eq!(weather.signal.as_deref(), Some("8"));

        let updates = cfg.custom.get("updates").expect("updates present");
        assert_eq!(updates.return_type, CustomReturnType::Text);
        assert_eq!(updates.interval, None);
        assert_eq!(updates.signal.as_deref(), Some("custom-sig"));
    }

    #[test]
    fn broken_toml_returns_default_with_error() {
        let dir = unique_temp_dir("broken");
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("bar.toml");
        fs::write(&path, "[bar\nheight = ???").expect("write broken toml");

        let (cfg, err) = load_bar_config_from(&path);
        assert_eq!(cfg, BarConfig::default());
        assert!(err.is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = unique_temp_dir("roundtrip");
        let path = dir.join("inerium/bar.toml");

        let mut cfg = BarConfig::default();
        cfg.bar.position = BarPosition::Bottom;
        cfg.bar.height = 40;
        cfg.bar.window_gap = -8;
        cfg.bar.distro_icon = "cachyos".to_string();

        save_bar_config_to(&path, &cfg).expect("save should succeed");
        let (loaded, err) = load_bar_config_from(&path);
        assert_eq!(err, None);
        assert_eq!(loaded, cfg);

        update_bar_distro_icon_in(&path, "endeavouros").expect("update distro should succeed");
        let (updated, err2) = load_bar_config_from(&path);
        assert_eq!(err2, None);
        assert_eq!(updated.bar.distro_icon, "endeavouros");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_custom_json_variants() {
        let single_class = parse_custom_json(
            r#"{"text":"75%","tooltip":"Battery","class":"charging","alt":"ac","percentage":120}"#,
        )
        .expect("single class JSON");
        assert_eq!(single_class.text, "75%");
        assert_eq!(single_class.tooltip.as_deref(), Some("Battery"));
        assert_eq!(single_class.classes, vec!["charging"]);
        assert_eq!(single_class.alt.as_deref(), Some("ac"));
        assert_eq!(single_class.percentage, Some(100));

        let multi_class = parse_custom_json(
            r#"{"text":"Warn","class":["critical","blinking"],"percentage":-10}"#,
        )
        .expect("array class JSON");
        assert_eq!(multi_class.classes, vec!["critical", "blinking"]);
        assert_eq!(multi_class.percentage, Some(0));

        let minimal = parse_custom_json(r#"{"text":"ok"}"#).expect("minimal JSON");
        assert_eq!(minimal.text, "ok");
        assert_eq!(minimal.classes, Vec::<String>::new());
        assert_eq!(minimal.percentage, None);

        assert!(parse_custom_json("{not valid json").is_err());
    }

    #[test]
    fn distro_detection_and_glyph_aliases() {
        assert_eq!(
            detect_distro_id_from_os_release("NAME=\"CachyOS\"\nID=cachyos\n"),
            "cachyos"
        );
        assert_eq!(
            detect_distro_id_from_os_release("ID=\"EndeavourOS\"\n"),
            "endeavouros"
        );
        assert_eq!(detect_distro_id_from_os_release("NAME=\"Unknown\"\n"), "arch");

        assert_eq!(resolve_distro_glyph("cachy"), Some(""));
        assert_eq!(resolve_distro_glyph("archlinux"), Some("󰣇"));
        assert_eq!(resolve_distro_glyph("classic"), Some(""));
        assert_eq!(resolve_distro_glyph("EOS"), Some(""));
        assert_eq!(resolve_distro_glyph("arco"), Some(""));
        assert_eq!(resolve_distro_glyph("linux"), Some(""));
        assert_eq!(resolve_distro_glyph("unknown-distro"), None);
    }

    #[test]
    fn bar_position_vertical_variants_and_roundtrip() {
        assert!(!BarPosition::Top.is_vertical());
        assert!(!BarPosition::Bottom.is_vertical());
        assert!(BarPosition::Left.is_vertical());
        assert!(BarPosition::Right.is_vertical());

        let raw = r#"
[bar]
position = "left"
height = 44
margin_x = 6
margin_top = 8
margin_bottom = 10

[outputs."DP-1"]
position = "right"
height = 48
"#;
        let cfg = parse_bar_toml(raw).expect("vertical bar TOML should parse");
        assert_eq!(cfg.bar.position, BarPosition::Left);
        assert!(cfg.bar.position.is_vertical());
        assert_eq!(cfg.bar.height, 44);

        let dp = cfg.resolve_for_output("DP-1");
        assert_eq!(dp.position, BarPosition::Right);
        assert!(dp.position.is_vertical());
        assert_eq!(dp.height, 48);
        assert_eq!(dp.margin_x, 6);
        assert_eq!(dp.margin_top, 8);
        assert_eq!(dp.margin_bottom, 10);

        let serialized = toml::to_string(&cfg).expect("serialize vertical bar config");
        let reparsed = parse_bar_toml(&serialized).expect("reparse serialized vertical bar config");
        assert_eq!(reparsed, cfg);
    }

    #[test]
    fn format_icons_and_template_rendering() {
        let raw = r#"
[modules.battery]
format = "{icon} {percent}%"
format-icons = ["󰁺", "󰁽", "󰁿", "󰂁", "󰁹"]

[modules.network]
format = "{icon} {name}"
[modules.network.format_icons]
wifi = "󰤨"
ethernet = "󰈀"
default = "󰤭"

[modules.workspaces]
show_empty = false
persistent = [1, 2, 5]

[outputs."DP-2"]
enabled = false
"#;
        let cfg = parse_bar_toml(raw).expect("parse format_icons and workspaces");
        let bat = cfg.modules.get("battery").expect("battery module");
        assert_eq!(bat.format.as_deref(), Some("{icon} {percent}%"));
        let bat_icons = bat.format_icons.as_ref().expect("battery format_icons");
        assert_eq!(bat_icons.pick_by_percent(0), Some("󰁺"));
        assert_eq!(bat_icons.pick_by_percent(50), Some("󰁿"));
        assert_eq!(bat_icons.pick_by_percent(100), Some("󰁹"));

        let net = cfg.modules.get("network").expect("network module");
        let net_icons = net.format_icons.as_ref().expect("network format_icons");
        assert_eq!(net_icons.pick_by_key("wifi"), Some("󰤨"));
        assert_eq!(net_icons.pick_by_key("unknown"), Some("󰤭"));

        let ws = cfg.modules.get("workspaces").expect("workspaces module");
        assert_eq!(ws.show_empty, Some(false));
        assert_eq!(ws.persistent, Some(vec![1, 2, 5]));

        assert!(!cfg.resolve_for_output("DP-2").enabled);
        assert!(cfg.resolve_for_output("eDP-2").enabled);

        assert_eq!(
            render_module_template("{icon} {title} ({class})", &[
                ("icon", "󰈹"),
                ("title", "{class} literal"),
                ("class", "firefox"),
            ]),
            "󰈹 {class} literal (firefox)"
        );
    }
}
