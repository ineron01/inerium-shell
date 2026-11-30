use std::fs;
use std::path::{Path, PathBuf};

use eyre::{Context, Result};
use serde::{Deserialize, Serialize};

fn default_helper_path() -> String {
    env!("POLKIT_AGENT_HELPER_PATH").into()
}

fn default_socket_path() -> String {
    env!("POLKIT_AGENT_SOCKET_PATH").into()
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct SystemConfig {
    #[serde(default = "default_helper_path")]
    helper_path: String,
    #[serde(default = "default_socket_path")]
    socket_path: String,
}

impl SystemConfig {
    pub fn from_file() -> Result<Self> {
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")));

        let candidates = [
            xdg_config_home
                .as_ref()
                .map(|c| c.join("inerium-polkit/config.toml")),
            xdg_config_home
                .as_ref()
                .map(|c| c.join("inerium/polkit.toml")),
            Some(PathBuf::from("/usr/local/etc/inerium-polkit/config.toml")),
            Some(PathBuf::from("/etc/inerium-polkit/config.toml")),
        ];

        for path in candidates.into_iter().flatten() {
            if path.exists() {
                tracing::info!("using configuration file found at {}", path.display());
                let raw = fs::read_to_string(&path)
                    .with_context(|| format!("failed to read {}", path.display()))?;
                return toml::from_str(&raw)
                    .with_context(|| format!("failed to parse {}", path.display()));
            }
        }

        tracing::info!("no configuration file found, using default configuration instead");
        Ok(Self::default())
    }

    pub fn get_helper_path(&self) -> &str {
        &self.helper_path
    }

    pub fn get_socket_path(&self) -> &str {
        &self.socket_path
    }
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            helper_path: default_helper_path(),
            socket_path: default_socket_path(),
        }
    }
}
