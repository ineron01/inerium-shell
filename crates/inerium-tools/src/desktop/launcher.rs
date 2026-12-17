#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Configuration model and persistence for the native launcher (`~/.config/inerium/launcher.toml`).

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const DEFAULT_WIDTH: i32 = 640;
pub const MIN_WIDTH: i32 = 420;
pub const MAX_WIDTH: i32 = 1100;

pub const DEFAULT_HEIGHT: i32 = 480;
pub const MIN_HEIGHT: i32 = 300;
pub const MAX_HEIGHT: i32 = 900;

pub const DEFAULT_DRUN_LIMIT: usize = 60;
pub const MIN_DRUN_LIMIT: usize = 10;
pub const MAX_DRUN_LIMIT: usize = 300;

pub const DEFAULT_SHOW_ACTIONS: bool = true;

fn default_width() -> i32 {
    DEFAULT_WIDTH
}

fn default_height() -> i32 {
    DEFAULT_HEIGHT
}

fn default_drun_limit() -> usize {
    DEFAULT_DRUN_LIMIT
}

fn default_true() -> bool {
    DEFAULT_SHOW_ACTIONS
}

/// Configuration for the native launcher popup (`~/.config/inerium/launcher.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    #[serde(default = "default_width")]
    pub width: i32,
    #[serde(default = "default_height")]
    pub height: i32,
    #[serde(default = "default_drun_limit")]
    pub drun_limit: usize,
    #[serde(default = "default_true")]
    pub show_actions: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            drun_limit: DEFAULT_DRUN_LIMIT,
            show_actions: DEFAULT_SHOW_ACTIONS,
        }
    }
}

impl LauncherConfig {
    /// Clamps numeric launcher settings into valid bounds.
    pub fn normalized(mut self) -> Self {
        self.width = self.width.clamp(MIN_WIDTH, MAX_WIDTH);
        self.height = self.height.clamp(MIN_HEIGHT, MAX_HEIGHT);
        self.drun_limit = self.drun_limit.clamp(MIN_DRUN_LIMIT, MAX_DRUN_LIMIT);
        self
    }
}

/// Returns the default path to `launcher.toml`.
pub fn launcher_toml_path() -> PathBuf {
    inerium_hw::sysfs::config_dir().join("inerium/launcher.toml")
}

/// Parses a `LauncherConfig` from TOML and normalizes limits.
pub fn parse_launcher_toml(raw: &str) -> Result<LauncherConfig, String> {
    toml::from_str::<LauncherConfig>(raw)
        .map(LauncherConfig::normalized)
        .map_err(|e| format!("Failed to parse launcher.toml: {e}"))
}

/// Loads `LauncherConfig` from `path`, falling back to `Default` on missing/invalid files.
pub fn load_launcher_config_from(path: &Path) -> LauncherConfig {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => return LauncherConfig::default(),
        Err(err) => {
            eprintln!(
                "inerium-tools: failed to read {}: {err}; using default LauncherConfig",
                path.display()
            );
            return LauncherConfig::default();
        }
    };

    match parse_launcher_toml(&raw) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!(
                "inerium-tools: {err} ({}); using default LauncherConfig",
                path.display()
            );
            LauncherConfig::default()
        }
    }
}

/// Loads `LauncherConfig` from the default config path.
pub fn load_launcher_config() -> LauncherConfig {
    load_launcher_config_from(&launcher_toml_path())
}

fn ensure_not_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("Refusing to write through symlink: {}", path.display()))
        }
        Ok(_) | Err(_) => Ok(()),
    }
}

/// Atomically writes `cfg` as TOML to `path` via a unique temporary file in the same directory.
pub fn save_launcher_config_to(path: &Path, cfg: &LauncherConfig) -> Result<(), String> {
    ensure_not_symlink(path)?;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create config directory {}: {e}", parent.display()))?;

    let normalized = cfg.clone().normalized();
    let toml_str = toml::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize LauncherConfig: {e}"))?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("launcher.toml");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(toml_str.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save {}: {err}", path.display()));
    }

    if let Err(err) = ensure_not_symlink(path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save {}: {err}", path.display()));
    }

    Ok(())
}

/// Saves `cfg` to the default `launcher.toml` path.
pub fn save_launcher_config(cfg: &LauncherConfig) -> Result<(), String> {
    save_launcher_config_to(&launcher_toml_path(), cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn make_temp_dir(label: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "inerium-launcher-cfg-test-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn launcher_config_defaults_and_clamping() {
        let def = LauncherConfig::default();
        assert_eq!(def.width, 640);
        assert_eq!(def.height, 480);
        assert_eq!(def.drun_limit, 60);
        assert!(def.show_actions);

        let clamped = parse_launcher_toml(
            r#"
width = 100
height = 2000
drun_limit = 5
show_actions = false
"#,
        )
        .expect("parse valid toml");
        assert_eq!(clamped.width, 420);
        assert_eq!(clamped.height, 900);
        assert_eq!(clamped.drun_limit, 10);
        assert!(!clamped.show_actions);

        let upper = parse_launcher_toml(
            r#"
width = 9999
height = 10
drun_limit = 999
"#,
        )
        .expect("parse valid toml");
        assert_eq!(upper.width, 1100);
        assert_eq!(upper.height, 300);
        assert_eq!(upper.drun_limit, 300);
        assert!(upper.show_actions);
    }

    #[test]
    fn launcher_config_save_load_and_symlink_guard() {
        let dir = make_temp_dir("roundtrip");
        let cfg_path = dir.join("launcher.toml");

        assert_eq!(load_launcher_config_from(&cfg_path), LauncherConfig::default());

        let custom = LauncherConfig {
            width: 820,
            height: 600,
            drun_limit: 120,
            show_actions: false,
        };
        save_launcher_config_to(&cfg_path, &custom).expect("save launcher config");
        let loaded = load_launcher_config_from(&cfg_path);
        assert_eq!(loaded, custom);

        let target = dir.join("target.toml");
        fs::write(&target, "keep").expect("write target");
        let link = dir.join("link.toml");
        symlink(&target, &link).expect("create symlink");
        assert!(save_launcher_config_to(&link, &custom).is_err());
        assert_eq!(fs::read_to_string(&target).expect("read target"), "keep");

        let _ = fs::remove_dir_all(&dir);
    }
}
