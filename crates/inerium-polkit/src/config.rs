use std::fs;
use std::path::{Path, PathBuf};

use eyre::{Context, Result};
use serde::{Deserialize, Serialize};

const HELPER_PATH_CANDIDATES: &[&str] = &[
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
    "/usr/lib/x86_64-linux-gnu/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-1/polkit-agent-helper-1",
];

fn resolve_helper_path_with(
    build_override: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> String {
    if let Some(override_path) = build_override.map(str::trim).filter(|s| !s.is_empty()) {
        return override_path.to_string();
    }
    for candidate in HELPER_PATH_CANDIDATES {
        if exists(candidate) {
            return (*candidate).to_string();
        }
    }
    "/usr/lib/polkit-1/polkit-agent-helper-1".to_string()
}

fn default_helper_path() -> String {
    resolve_helper_path_with(option_env!("POLKIT_AGENT_HELPER_PATH"), |p| {
        Path::new(p).is_file()
    })
}

fn default_socket_path() -> String {
    option_env!("POLKIT_AGENT_SOCKET_PATH")
        .unwrap_or("/run/polkit/agent-helper.socket")
        .to_string()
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

#[cfg(test)]
mod tests {
    use super::resolve_helper_path_with;

    #[test]
    fn resolve_helper_path_respects_build_override() {
        let res = resolve_helper_path_with(Some("  /custom/polkit-helper  "), |_| false);
        assert_eq!(res, "/custom/polkit-helper");
    }

    #[test]
    fn resolve_helper_path_picks_first_existing_candidate() {
        let res = resolve_helper_path_with(Some("   "), |p| {
            p == "/usr/libexec/polkit-agent-helper-1"
                || p == "/usr/libexec/polkit-1/polkit-agent-helper-1"
        });
        assert_eq!(res, "/usr/libexec/polkit-agent-helper-1");
    }

    #[test]
    fn resolve_helper_path_falls_back_when_none_exist() {
        let res = resolve_helper_path_with(None, |_| false);
        assert_eq!(res, "/usr/lib/polkit-1/polkit-agent-helper-1");
    }
}
