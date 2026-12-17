//! Desktop utilities: folder opening, wallpapers, and desktop integration.

pub mod bar;
pub mod control_center;
pub mod launcher;
pub mod night_light;
pub mod notifications;
pub mod quick_share;
pub mod wallpaper;

pub use launcher::{
    LauncherConfig, launcher_toml_path, load_launcher_config, load_launcher_config_from,
    parse_launcher_toml, save_launcher_config, save_launcher_config_to,
};

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

pub use quick_share::{
    QuickShareClient, detect_quick_share_client, is_quick_share_kio_enabled, launch_quick_share,
    set_quick_share_kio_enabled, sync_quick_share_kio_if_enabled,
};
pub use wallpaper::{
    MonitorTarget, apply_wallpaper, custom_bg_cache_dir, ensure_default_wallpapers,
    get_active_wallpapers, get_connected_monitors, get_current_wallpapers, get_hyprpaper_conf_path,
    inerium_extra_wallpapers_dir, inerium_wallpapers_dir, list_connected_monitors,
    parse_hyprctl_listactive, parse_hyprpaper_conf, scan_wallpapers, serialize_hyprpaper_conf,
    write_hyprpaper_conf,
};

/// Opens a directory in the user's default desktop handler (file manager or terminal).
pub fn open_folder(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("Directory does not exist: {}", path.display()));
    }

    // Prefer gio open if available (clean DBus activation without zombie processes)
    if let Ok(mut child) = Command::new("gio").arg("open").arg(path).spawn() {
        let _ = child.wait();
        return Ok(());
    }

    // Standard fallback to xdg-open
    Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map_err(|e| format!("Failed to open directory {}: {e}", path.display()))?;

    Ok(())
}

/// Returns whether `path` is a regular file with any executable permission bit set.
pub fn is_executable_file(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

/// Checks whether a command name or path resolves to an executable file.
pub fn command_in_path(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.contains('/') {
        return is_executable_file(Path::new(name));
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| is_executable_file(&dir.join(name)))
}

/// Strips a `--` Lua line comment outside single- or double-quoted string literals.
fn strip_lua_comment(line: &str) -> &str {
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let bytes = line.as_bytes();
    for (pos, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        } else if ch == '-' && bytes.get(pos.saturating_add(1)) == Some(&b'-') {
            return line.get(..pos).unwrap_or("");
        }
    }
    line
}

/// Parses a top-level Lua string variable assignment (e.g. `TERMINAL = "kitty"`).
pub fn parse_lua_string_var(content: &str, key: &str) -> Option<String> {
    let mut result = None;
    for line in content.lines() {
        let code = strip_lua_comment(line).trim();
        let Some((lhs, rhs)) = code.split_once('=') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let val = rhs.trim();
        let mut chars = val.chars();
        let Some(quote) = chars.next().filter(|&c| c == '"' || c == '\'') else {
            continue;
        };
        let mut out = String::new();
        let mut escaped = false;
        let mut closed = false;
        for ch in chars {
            if escaped {
                match ch {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                closed = true;
                break;
            } else {
                out.push(ch);
            }
        }
        if closed {
            result = Some(out);
        }
    }
    result
}

/// Resolves the preferred terminal emulator using `$TERMINAL`, `variables.lua`, and fallbacks.
pub fn resolve_terminal_with_vars(
    env_terminal: Option<&str>,
    vars_terminal: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    if let Some(term) = env_terminal.map(str::trim).filter(|s| !s.is_empty())
        && exists(term)
    {
        return Some(term.to_string());
    }
    if let Some(vars_bin) = vars_terminal
        .and_then(|s| s.split_whitespace().next())
        .filter(|s| !s.is_empty())
        && exists(vars_bin)
    {
        return Some(vars_bin.to_string());
    }
    for candidate in ["kitty", "xdg-terminal-exec"] {
        if exists(candidate) {
            return Some(candidate.to_string());
        }
    }
    None
}

/// Resolves the preferred terminal emulator using an explicit `$TERMINAL` value and existence predicate.
pub fn resolve_terminal_from(
    env_terminal: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    resolve_terminal_with_vars(env_terminal, None, exists)
}

/// Resolves the preferred terminal emulator from `$TERMINAL` or `variables.lua`, falling back to `kitty` or `xdg-terminal-exec`.
pub fn resolve_terminal() -> Option<String> {
    let env_term = std::env::var("TERMINAL").ok();
    let vars_path = inerium_hw::sysfs::config_dir().join("hypr/config/variables.lua");
    let vars_term = std::fs::read_to_string(vars_path)
        .ok()
        .and_then(|content| parse_lua_string_var(&content, "TERMINAL"));
    resolve_terminal_with_vars(env_term.as_deref(), vars_term.as_deref(), command_in_path)
}

/// Builds terminal-specific CLI arguments to execute `exec_args` with an optional window title.
pub fn build_terminal_args(term: &str, title: Option<&str>, exec_args: &[&str]) -> Vec<String> {
    let basename = Path::new(term)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(term);

    let mut args = Vec::new();
    match basename {
        "xdg-terminal-exec" => {}
        "kitty" => {
            if let Some(t) = title {
                args.push("--title".to_string());
                args.push(t.to_string());
            }
            args.push("-e".to_string());
        }
        "wezterm" => {
            args.push("start".to_string());
            args.push("--".to_string());
        }
        "gnome-terminal" => {
            args.push("--".to_string());
        }
        _ => {
            args.push("-e".to_string());
        }
    }
    args.extend(exec_args.iter().map(|s| (*s).to_string()));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_open_folder_nonexistent() {
        let nonexistent = Path::new("/nonexistent_path_inerium_test_12345");
        assert!(open_folder(nonexistent).is_err());
    }

    #[test]
    fn test_resolve_terminal_from() {
        assert_eq!(
            resolve_terminal_from(Some("  alacritty  "), |t| t == "alacritty" || t == "kitty"),
            Some("alacritty".to_string())
        );
        assert_eq!(
            resolve_terminal_from(Some("missing"), |t| t == "kitty" || t == "xdg-terminal-exec"),
            Some("kitty".to_string())
        );
        assert_eq!(
            resolve_terminal_from(Some(""), |t| t == "xdg-terminal-exec"),
            Some("xdg-terminal-exec".to_string())
        );
        assert_eq!(resolve_terminal_from(None, |_| false), None);
    }

    #[test]
    fn test_parse_lua_string_var() {
        let src = r#"
-- TERMINAL = "foot"
TERMINAL     = "alacritty" -- inline comment
EDITOR       = 'gnome-text-editor --new-window'
QUOTED       = "foo \"bar\" \\ baz"
"#;
        assert_eq!(
            parse_lua_string_var(src, "TERMINAL"),
            Some("alacritty".to_string())
        );
        assert_eq!(
            parse_lua_string_var(src, "EDITOR"),
            Some("gnome-text-editor --new-window".to_string())
        );
        assert_eq!(
            parse_lua_string_var(src, "QUOTED"),
            Some(r#"foo "bar" \ baz"#.to_string())
        );
        assert_eq!(parse_lua_string_var(src, "MISSING"), None);
    }

    #[test]
    fn test_resolve_terminal_with_vars_priority() {
        assert_eq!(
            resolve_terminal_with_vars(
                Some("wezterm"),
                Some("alacritty"),
                |t| matches!(t, "wezterm" | "alacritty" | "kitty" | "xdg-terminal-exec"),
            ),
            Some("wezterm".to_string())
        );
        assert_eq!(
            resolve_terminal_with_vars(
                None,
                Some("alacritty --working-directory ~"),
                |t| matches!(t, "alacritty" | "kitty" | "xdg-terminal-exec"),
            ),
            Some("alacritty".to_string())
        );
        assert_eq!(
            resolve_terminal_with_vars(
                Some("missing-env"),
                Some("missing-vars"),
                |t| matches!(t, "kitty" | "xdg-terminal-exec"),
            ),
            Some("kitty".to_string())
        );
        assert_eq!(
            resolve_terminal_with_vars(
                None,
                Some("missing-vars"),
                |t| t == "xdg-terminal-exec",
            ),
            Some("xdg-terminal-exec".to_string())
        );
    }

    #[test]
    fn test_build_terminal_args() {
        assert_eq!(
            build_terminal_args("kitty", Some("Inerium Update"), &["sh", "-c", "paru"]),
            vec!["--title", "Inerium Update", "-e", "sh", "-c", "paru"]
        );
        assert_eq!(
            build_terminal_args("/usr/bin/xdg-terminal-exec", Some("Title"), &["sh", "-c", "paru"]),
            vec!["sh", "-c", "paru"]
        );
        assert_eq!(
            build_terminal_args("alacritty", Some("Title"), &["sh", "-c", "paru"]),
            vec!["-e", "sh", "-c", "paru"]
        );
        assert_eq!(
            build_terminal_args("wezterm", None, &["sh", "-c", "paru"]),
            vec!["start", "--", "sh", "-c", "paru"]
        );
    }
}
