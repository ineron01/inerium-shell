//! SHA-256 asset manifest for tracking deployed built-in configs and assets.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
const MANIFEST_FILENAME: &str = "asset_manifest.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetManifest {
    pub schema_version: u32,
    /// Logical relative key (e.g. "config/mako/config") -> lowercase hex SHA-256 of deployed bytes.
    pub files: BTreeMap<String, String>,
}

impl Default for AssetManifest {
    fn default() -> Self {
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            files: BTreeMap::new(),
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn manifest_path(state_dir: &Path) -> PathBuf {
    state_dir.join(MANIFEST_FILENAME)
}

pub fn load_manifest(state_dir: &Path) -> AssetManifest {
    let path = manifest_path(state_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return AssetManifest::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_manifest(state_dir: &Path, manifest: &AssetManifest) -> Result<(), String> {
    fs::create_dir_all(state_dir).map_err(|e| format!("mkdir {}: {e}", state_dir.display()))?;
    let path = manifest_path(state_dir);
    let tmp = state_dir.join(format!(".{MANIFEST_FILENAME}.tmp.{}", std::process::id()));
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("serialize manifest: {e}"))?;
    fs::write(&tmp, format!("{json}\n"))
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), path.display())
    })?;
    Ok(())
}
