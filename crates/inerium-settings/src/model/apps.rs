#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use inerium_tools::desktop::{command_in_path, parse_lua_string_var};

use super::SetupPaths;
use crate::i18n::Lang;

pub const TERMINAL_CANDIDATES: &[(&str, &str)] = &[
    ("kitty", "Kitty"),
    ("alacritty", "Alacritty"),
    ("foot", "Foot"),
    ("ghostty", "Ghostty"),
    ("wezterm", "WezTerm"),
    ("konsole", "Konsole"),
    ("gnome-terminal", "GNOME Terminal"),
];

pub const FILE_MANAGER_CANDIDATES: &[(&str, &str)] = &[
    ("dolphin", "Dolphin"),
    ("thunar", "Thunar"),
    ("nautilus", "Nautilus"),
    ("nemo", "Nemo"),
    ("pcmanfm", "PCManFM"),
];

pub const EDITOR_CANDIDATES: &[(&str, &str)] = &[
    ("gnome-text-editor --new-window", "GNOME Text Editor"),
    ("kate", "Kate"),
    ("code", "VS Code"),
    ("codium", "VSCodium"),
    ("zed", "Zed"),
    ("mousepad", "Mousepad"),
    ("geany", "Geany"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserEntry {
    pub desktop_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariablesApps {
    pub terminal: String,
    pub file_manager: String,
    pub editor: String,
}

impl Default for VariablesApps {
    fn default() -> Self {
        Self {
            terminal: "kitty".to_string(),
            file_manager: "dolphin".to_string(),
            editor: "gnome-text-editor --new-window".to_string(),
        }
    }
}

/// Parses `TERMINAL`, `FILE_MANAGER`, and `EDITOR` from `variables.lua`, falling back to defaults.
pub fn parse_variables_lua(content: &str) -> VariablesApps {
    let defaults = VariablesApps::default();
    VariablesApps {
        terminal: parse_lua_string_var(content, "TERMINAL")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(defaults.terminal),
        file_manager: parse_lua_string_var(content, "FILE_MANAGER")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(defaults.file_manager),
        editor: parse_lua_string_var(content, "EDITOR")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(defaults.editor),
    }
}

fn format_lua_assignment(lhs: &str, value: &str) -> String {
    let escaped = super::escape_lua_string(value);
    if lhs.ends_with(' ') || lhs.ends_with('\t') {
        format!("{lhs}= \"{escaped}\"")
    } else {
        format!("{lhs} = \"{escaped}\"")
    }
}

/// Surgically updates `TERMINAL`, `FILE_MANAGER`, and `EDITOR` in `variables.lua` without altering other variables or comments.
pub fn patch_variables_lua(content: &str, apps: &VariablesApps) -> String {
    let mut seen_terminal = false;
    let mut seen_file_manager = false;
    let mut seen_editor = false;
    let mut lines: Vec<String> = Vec::new();

    for line in content.lines() {
        let code = super::strip_lua_comment(line);
        if let Some((lhs, _)) = code.split_once('=') {
            match lhs.trim() {
                "TERMINAL" => {
                    seen_terminal = true;
                    lines.push(format_lua_assignment(lhs, &apps.terminal));
                    continue;
                }
                "FILE_MANAGER" => {
                    seen_file_manager = true;
                    lines.push(format_lua_assignment(lhs, &apps.file_manager));
                    continue;
                }
                "EDITOR" => {
                    seen_editor = true;
                    lines.push(format_lua_assignment(lhs, &apps.editor));
                    continue;
                }
                _ => {}
            }
        }
        lines.push(line.to_string());
    }

    if !seen_terminal {
        lines.push(format!(
            "TERMINAL = \"{}\"",
            super::escape_lua_string(&apps.terminal)
        ));
    }
    if !seen_file_manager {
        lines.push(format!(
            "FILE_MANAGER = \"{}\"",
            super::escape_lua_string(&apps.file_manager)
        ));
    }
    if !seen_editor {
        lines.push(format!(
            "EDITOR = \"{}\"",
            super::escape_lua_string(&apps.editor)
        ));
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn parse_browser_desktop(content: &str, desktop_id: &str, lang: Lang) -> Option<BrowserEntry> {
    let mut in_entry = false;
    let mut hidden = false;
    let mut no_display = false;
    let mut is_browser = false;
    let mut name_en: Option<String> = None;
    let mut name_ru: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if line == "[Desktop Entry]" {
                in_entry = true;
                continue;
            } else if in_entry {
                break;
            } else {
                continue;
            }
        }
        if !in_entry {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "Hidden" if val.eq_ignore_ascii_case("true") => hidden = true,
            "NoDisplay" if val.eq_ignore_ascii_case("true") => no_display = true,
            "Categories" => {
                if val.split(';').any(|c| c.trim() == "WebBrowser") {
                    is_browser = true;
                }
            }
            "MimeType" => {
                if val.split(';').any(|m| {
                    matches!(
                        m.trim(),
                        "x-scheme-handler/https" | "x-scheme-handler/http"
                    )
                }) {
                    is_browser = true;
                }
            }
            "Name[ru]" if !val.is_empty() => name_ru = Some(val.to_string()),
            "Name" if !val.is_empty() => name_en = Some(val.to_string()),
            _ => {}
        }
    }

    if hidden || no_display || !is_browser {
        return None;
    }

    let name = match lang {
        Lang::Ru => name_ru.or(name_en),
        Lang::En => name_en,
    }
    .unwrap_or_else(|| desktop_id.to_string());

    Some(BrowserEntry {
        desktop_id: desktop_id.to_string(),
        name,
    })
}

/// Scans `*.desktop` files in `dirs` for web browsers, respecting XDG directory precedence.
pub fn scan_browsers_in(dirs: &[PathBuf], lang: Lang) -> Vec<BrowserEntry> {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut entries: Vec<BrowserEntry> = Vec::new();

    for dir in dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        for item in read_dir.flatten() {
            let path = item.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !file_name.ends_with(".desktop") {
                continue;
            }
            if file_name == "inerium-browser.desktop" || file_name.ends_with("-direct.desktop") {
                continue;
            }
            if !seen_ids.insert(file_name.to_string()) {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            if let Some(entry) = parse_browser_desktop(&content, file_name, lang) {
                entries.push(entry);
            }
        }
    }

    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.desktop_id.cmp(&b.desktop_id))
    });
    entries
}

/// Discovers installed web browsers across standard XDG application directories.
pub fn discover_browsers(lang: Lang) -> Vec<BrowserEntry> {
    let mut dirs = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }

    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for base in std::env::split_paths(&data_dirs) {
            dirs.push(base.join("applications"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/local/share/applications"));
        dirs.push(PathBuf::from("/usr/share/applications"));
    }

    scan_browsers_in(&dirs, lang)
}

/// Queries the current default web browser `.desktop` ID via `xdg-settings`.
pub fn get_default_browser() -> Option<String> {
    let output = Command::new("xdg-settings")
        .args(["get", "default-web-browser"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() || !val.ends_with(".desktop") {
        None
    } else {
        Some(val)
    }
}

/// Sets the default web browser `.desktop` ID via `xdg-settings`.
pub fn set_default_browser(desktop_id: &str) -> Result<(), String> {
    let output = Command::new("xdg-settings")
        .args(["set", "default-web-browser", desktop_id])
        .output()
        .map_err(|e| format!("Failed to run xdg-settings: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(format!("xdg-settings exited with {}", output.status))
        } else {
            Err(format!("xdg-settings failed: {stderr}"))
        }
    }
}

/// Filters candidate `(command, label)` pairs to installed executables while preserving `current`.
pub fn detect_installed_options(
    candidates: &[(&str, &str)],
    current: &str,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for &(cmd, label) in candidates {
        let Some(bin) = cmd.split_whitespace().next() else {
            continue;
        };
        if command_in_path(bin) {
            out.push((cmd.to_string(), label.to_string()));
        }
    }
    let current_trimmed = current.trim();
    if !current_trimmed.is_empty() && !out.iter().any(|(cmd, _)| cmd == current_trimmed) {
        out.push((current_trimmed.to_string(), current_trimmed.to_string()));
    }
    out
}

/// Patches `variables.lua` with `apps`, validates Lua syntax, writes atomically, and reloads Hyprland.
pub fn save_variables_apps(paths: &SetupPaths, apps: &VariablesApps) -> Result<(), String> {
    let vars_path = paths.variables_lua_path();
    let existing = match fs::read_to_string(&vars_path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            "-- Hyprland default applications\n".to_string()
        }
        Err(e) => return Err(format!("Failed reading {}: {e}", vars_path.display())),
    };

    let patched = patch_variables_lua(&existing, apps);
    crate::system::validate_lua_syntax(&patched)?;
    super::atomic_write(&vars_path, &patched)?;
    crate::system::hyprctl_reload()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "inerium_settings_{prefix}_{}_{id}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn patch_variables_lua_preserves_other_vars_and_comments() {
        let src = "\
-- Hyprland default applications

PRIMARY_MONITOR = \"HDMI-A-1\"
TERMINAL     = \"kitty\"
FILE_MANAGER = \"dolphin\"
BROWSER      = \"inerium-browser\"
EDITOR       = \"gnome-text-editor --new-window\"
CALCULATOR   = \"gnome-calculator\"
";
        let apps = VariablesApps {
            terminal: "alacritty".to_string(),
            file_manager: "thunar".to_string(),
            editor: "kate".to_string(),
        };
        let patched = patch_variables_lua(src, &apps);
        assert!(patched.contains("-- Hyprland default applications\n"));
        assert!(patched.contains("PRIMARY_MONITOR = \"HDMI-A-1\"\n"));
        assert!(patched.contains("BROWSER      = \"inerium-browser\"\n"));
        assert!(patched.contains("CALCULATOR   = \"gnome-calculator\"\n"));
        assert!(patched.contains("TERMINAL     = \"alacritty\"\n"));
        assert!(patched.contains("FILE_MANAGER = \"thunar\"\n"));
        assert!(patched.contains("EDITOR       = \"kate\"\n"));
        assert!(patched.ends_with('\n'));
    }

    #[test]
    fn patch_variables_lua_appends_missing_keys_and_escapes() {
        let src = "-- Only monitor\nPRIMARY_MONITOR = \"DP-1\"\n";
        let apps = VariablesApps {
            terminal: r#"kitty --title "My\Term""#.to_string(),
            file_manager: "dolphin".to_string(),
            editor: "code".to_string(),
        };
        let patched = patch_variables_lua(src, &apps);
        assert!(patched.contains("PRIMARY_MONITOR = \"DP-1\"\n"));
        assert!(patched.contains(r#"TERMINAL = "kitty --title \"My\\Term\"""#));
        assert!(patched.contains("FILE_MANAGER = \"dolphin\"\n"));
        assert!(patched.contains("EDITOR = \"code\"\n"));
    }

    #[test]
    fn scan_browsers_in_filters_and_respects_xdg_priority() {
        let high = TempDirGuard::new("browsers_high");
        let low = TempDirGuard::new("browsers_low");

        fs::write(
            high.0.join("firefox.desktop"),
            "[Desktop Entry]\nName=Firefox High\nName[ru]=Файрфокс\nCategories=Network;WebBrowser;\n",
        )
        .expect("write firefox high");
        fs::write(
            low.0.join("firefox.desktop"),
            "[Desktop Entry]\nName=Firefox Low\nCategories=Network;WebBrowser;\n",
        )
        .expect("write firefox low");
        fs::write(
            low.0.join("chromium.desktop"),
            "[Desktop Entry]\nName=Chromium\nMimeType=x-scheme-handler/https;text/html;\n",
        )
        .expect("write chromium");
        fs::write(
            low.0.join("hidden.desktop"),
            "[Desktop Entry]\nName=Hidden Browser\nHidden=true\nCategories=WebBrowser;\n",
        )
        .expect("write hidden");
        fs::write(
            low.0.join("nodisplay.desktop"),
            "[Desktop Entry]\nName=NoDisplay Browser\nNoDisplay=true\nCategories=WebBrowser;\n",
        )
        .expect("write nodisplay");
        fs::write(
            low.0.join("app-direct.desktop"),
            "[Desktop Entry]\nName=Direct App\nCategories=WebBrowser;\n",
        )
        .expect("write direct");
        fs::write(
            low.0.join("inerium-browser.desktop"),
            "[Desktop Entry]\nName=Inerium Browser\nCategories=WebBrowser;\n",
        )
        .expect("write inerium-browser");

        let dirs = vec![high.0.clone(), low.0.clone()];
        let ru = scan_browsers_in(&dirs, Lang::Ru);
        assert_eq!(
            ru,
            vec![
                BrowserEntry {
                    desktop_id: "chromium.desktop".to_string(),
                    name: "Chromium".to_string(),
                },
                BrowserEntry {
                    desktop_id: "firefox.desktop".to_string(),
                    name: "Файрфокс".to_string(),
                },
            ]
        );

        let en = scan_browsers_in(&dirs, Lang::En);
        assert_eq!(
            en,
            vec![
                BrowserEntry {
                    desktop_id: "chromium.desktop".to_string(),
                    name: "Chromium".to_string(),
                },
                BrowserEntry {
                    desktop_id: "firefox.desktop".to_string(),
                    name: "Firefox High".to_string(),
                },
            ]
        );
    }
}
