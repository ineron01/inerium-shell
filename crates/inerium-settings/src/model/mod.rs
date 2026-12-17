pub mod apps;
pub mod cursor_fonts;
pub mod hardware;
pub mod keybinds;
pub mod locale;
pub mod monitors;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub use apps::*;
pub use cursor_fonts::*;
pub use hardware::*;
pub use keybinds::*;
pub use locale::*;
pub use monitors::*;

#[derive(Debug, Clone)]
pub struct SetupPaths {
    #[allow(dead_code)]
    pub home: PathBuf,
    pub config_home: PathBuf,
    pub state_home: PathBuf,
}

impl SetupPaths {
    pub fn from_env() -> Self {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string()));
        let config_home = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let state_home = std::env::var("XDG_STATE_HOME")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));
        Self {
            home,
            config_home,
            state_home,
        }
    }

    pub fn hypr_dir(&self) -> PathBuf {
        self.config_home.join("hypr")
    }

    pub fn workspaces_count_path(&self) -> PathBuf {
        self.hypr_dir().join("config/workspaces_count")
    }

    pub fn workspaces_lua_path(&self) -> PathBuf {
        self.hypr_dir().join("config/workspaces.lua")
    }

    pub fn monitors_local_path(&self) -> PathBuf {
        self.hypr_dir().join("config/monitors_local.lua")
    }

    pub fn monitors_lua_path(&self) -> PathBuf {
        self.hypr_dir().join("config/monitors.lua")
    }

    pub fn inputs_local_path(&self) -> PathBuf {
        self.hypr_dir().join("config/inputs_local.lua")
    }

    pub fn input_lua_path(&self) -> PathBuf {
        self.hypr_dir().join("config/input.lua")
    }

    pub fn keybinds_lua_path(&self) -> PathBuf {
        self.hypr_dir().join("config/keybinds.lua")
    }

    pub fn keybinds_overrides_json_path(&self) -> PathBuf {
        self.config_home.join("inerium/keybinds_overrides.json")
    }

    pub fn keybinds_overrides_lua_path(&self) -> PathBuf {
        self.config_home.join("hypr/config/keybinds_overrides.lua")
    }

    pub fn variables_lua_path(&self) -> PathBuf {
        self.hypr_dir().join("config/variables.lua")
    }

    pub fn hypridle_local_conf_path(&self) -> PathBuf {
        self.hypr_dir().join("hypridle_local.conf")
    }

    pub fn hypridle_dropin_path(&self) -> PathBuf {
        self.config_home
            .join("systemd/user/hypridle.service.d/local.conf")
    }

    pub fn locale_conf_path(&self) -> PathBuf {
        self.config_home.join("locale.conf")
    }

    pub fn hyprlock_i18n_conf_path(&self) -> PathBuf {
        self.hypr_dir().join("hyprlock-i18n.conf")
    }

    pub fn binds_local_path(&self) -> PathBuf {
        self.hypr_dir().join("config/binds_local.lua")
    }

    pub fn user_dirs_path(&self) -> PathBuf {
        self.config_home.join("user-dirs.dirs")
    }

    pub fn user_dirs_locale_path(&self) -> PathBuf {
        self.config_home.join("user-dirs.locale")
    }

    pub fn setup_done_path(&self) -> PathBuf {
        self.state_home.join("inerium/setup.done")
    }
}

pub fn mark_setup_done(paths: &SetupPaths) -> Result<(), String> {
    atomic_write(&paths.setup_done_path(), "done\n")
}

pub fn reset_all_markers(paths: &SetupPaths) -> Result<(), String> {
    let setup_done = paths.setup_done_path();
    if setup_done.exists() || setup_done.is_symlink() {
        fs::remove_file(&setup_done)
            .map_err(|e| format!("Failed to remove {}: {e}", setup_done.display()))?;
    }
    let legacy_first_login = paths.state_home.join("inerium/first-login");
    if legacy_first_login.exists() && !legacy_first_login.is_symlink() {
        fs::remove_dir_all(&legacy_first_login)
            .map_err(|e| format!("Failed to remove {}: {e}", legacy_first_login.display()))?;
    }
    Ok(())
}

pub fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    let resolved = if let Ok(canon) = path.canonicalize() {
        canon
    } else {
        let mut curr = path.to_path_buf();
        let mut depth = 0;
        while curr.is_symlink() && depth < 16 {
            depth += 1;
            match std::fs::read_link(&curr) {
                Ok(target) => {
                    curr = if target.is_relative() {
                        curr.parent().map(|p| p.join(&target)).unwrap_or(target)
                    } else {
                        target
                    };
                    if let Ok(canon) = curr.canonicalize() {
                        curr = canon;
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        curr
    };
    let path = &resolved;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("inerium"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = fs::File::create(&tmp_path)
        .map_err(|e| format!("Failed creating {}: {e}", tmp_path.display()))?;
    if let Err(e) = file.write_all(content.as_bytes()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed writing {}: {e}", tmp_path.display()));
    }
    if let Err(e) = file.sync_all() {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed syncing {}: {e}", tmp_path.display()));
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed renaming to {}: {e}", path.display()));
    }
    Ok(())
}

fn strip_lua_comment(line: &str) -> &str {
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let bytes = line.as_bytes();
    let mut idx = 0;
    for (pos, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quote.is_some() {
            if ch == '\\' {
                escaped = true;
            } else if Some(ch) == in_quote {
                in_quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
        } else if ch == '-' && bytes.get(pos + 1) == Some(&b'-') {
            return &line[..pos];
        }
        idx = pos + ch.len_utf8();
    }
    let _ = idx;
    line
}

fn unescape_lua_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn extract_lua_field(block: &str, key: &str) -> Option<String> {
    for line in block.lines() {
        let code = strip_lua_comment(line).trim();
        let Some((lhs, rhs)) = code.split_once('=') else {
            continue;
        };
        let lhs_clean = lhs.trim().trim_start_matches("[\"").trim_end_matches("\"]");
        if lhs_clean != key {
            continue;
        }
        let val = rhs.trim().trim_end_matches(',').trim();
        if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
            return Some(unescape_lua_string(&val[1..val.len() - 1]));
        }
        return Some(val.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspaces_count_parses_and_clamps() {
        assert_eq!(parse_workspaces_count("5\n"), 5);
        assert_eq!(parse_workspaces_count(" 9 "), 9);
        assert_eq!(parse_workspaces_count("0"), 3);
        assert_eq!(parse_workspaces_count("12"), 3);
        assert_eq!(parse_workspaces_count("abc"), 3);
    }

    #[test]
    fn hypr_monitors_json_parses_and_generates_lua() {
        let json = r#"[
            {
                "name": "eDP-2",
                "description": "Laptop Panel",
                "width": 1920,
                "height": 1080,
                "refreshRate": 144.003,
                "x": 0,
                "y": 216,
                "scale": 1.25,
                "focused": true,
                "vrr": false,
                "disabled": false,
                "availableModes": ["1920x1080@144.00Hz", "1920x1080@60.02Hz"]
            },
            {
                "name": "HDMI-A-1",
                "description": "External",
                "width": 1920,
                "height": 1080,
                "refreshRate": 60.0,
                "x": 1536,
                "y": 0,
                "scale": 1.0,
                "focused": false,
                "vrr": true,
                "disabled": false,
                "availableModes": ["1920x1080@60.00Hz"]
            }
        ]"#;

        let live = parse_hypr_monitors_json(json).expect("valid monitor json");
        assert_eq!(live.len(), 2);

        let mut merged = merge_monitors(&live, &[]);
        assert_eq!(merged[0].output, "eDP-2");
        assert_eq!(merged[0].mode, "1920x1080@144.00Hz");
        assert_eq!(merged[0].position, "0x216");
        assert_eq!(merged[1].output, "HDMI-A-1");
        assert!(merged[1].vrr);

        apply_layout_preset(&mut merged, &live, LayoutPreset::HorizontalBottom);
        assert_eq!(merged[0].position, "0x216");
        assert_eq!(merged[1].position, "1536x0");

        let lua = generate_monitors_lua(&merged);
        assert!(lua.contains("output   = \"eDP-2\""));
        assert!(lua.contains("scale    = 1.25"));
        assert!(lua.contains("vrr      = 1"));
        assert!(lua.contains("output   = \"\""));

        let reparsed = parse_monitors_lua(&lua);
        assert_eq!(reparsed, merged);
    }

    #[test]
    fn inputs_and_hypridle_roundtrip() {
        let inputs = InputOverrides {
            kb_layout: "us,ru,ua".to_string(),
            kb_options: "grp:alt_shift_toggle".to_string(),
            natural_scroll: true,
            tap_to_click: false,
            disable_while_typing: true,
            sensitivity: 0.25,
            accel_profile: "flat".to_string(),
            scroll_factor: 1.2,
        };
        let lua = generate_inputs_lua(&inputs);
        let parsed = parse_inputs_lua(&lua);
        assert_eq!(parsed.kb_layout, inputs.kb_layout);
        assert_eq!(parsed.kb_options, inputs.kb_options);
        assert_eq!(parsed.natural_scroll, inputs.natural_scroll);
        assert_eq!(parsed.tap_to_click, inputs.tap_to_click);
        assert_eq!(parsed.disable_while_typing, inputs.disable_while_typing);
        assert!((parsed.sensitivity - inputs.sensitivity).abs() < 0.01);
        assert_eq!(parsed.accel_profile, inputs.accel_profile);
        assert!((parsed.scroll_factor - inputs.scroll_factor).abs() < 0.01);

        let fallback_base = InputOverrides {
            kb_layout: "de".to_string(),
            kb_options: "grp:caps_toggle".to_string(),
            sensitivity: -0.5,
            ..InputOverrides::default()
        };
        // Partial Lua without sensitivity or kb_options
        let partial_lua = "hl.config({\n    input = {\n        kb_layout = \"fr\",\n    },\n})\n";
        let fallback_parsed = parse_inputs_lua_with_fallback(partial_lua, fallback_base);
        assert_eq!(fallback_parsed.kb_layout, "fr");
        assert_eq!(fallback_parsed.kb_options, "grp:caps_toggle");
        assert_eq!(fallback_parsed.sensitivity, -0.5);

        let idle = IdleConfig {
            enabled: true,
            dim_secs: 180,
            lock_secs: 300,
            dpms_secs: 480,
        };
        let conf = generate_hypridle_conf(&idle);
        assert!(conf.contains("timeout = 180"));
        assert!(conf.contains("timeout = 300"));
        assert!(conf.contains("timeout = 480"));
        assert_eq!(parse_hypridle_conf(&conf), idle);

        let disabled_idle = IdleConfig {
            enabled: false,
            ..idle
        };
        let disabled_conf = generate_hypridle_conf(&disabled_idle);
        assert!(!disabled_conf.contains("listener {"));
        assert_eq!(parse_hypridle_conf(&disabled_conf), disabled_idle);

        let raw_laptop = r#"
# Auto-generated by inerium-desktop (laptop chassis, gitignored)
listener {
    timeout = 150
    on-timeout = brightnessctl -s set 20%
}
listener {
    timeout = 300
    on-timeout = loginctl lock-session
}
listener {
    timeout = 330
    on-timeout = hyprctl dispatch dpms off
}
"#;
        assert_eq!(
            parse_hypridle_conf(raw_laptop),
            IdleConfig {
                enabled: true,
                dim_secs: 150,
                lock_secs: 300,
                dpms_secs: 330,
            }
        );

        let raw_desktop = r#"
# Auto-generated by inerium-desktop (desktop chassis, gitignored)
listener {
    timeout = 600
    on-timeout = loginctl lock-session
}
listener {
    timeout = 900
    on-timeout = hyprctl dispatch dpms off
}
"#;
        assert_eq!(
            parse_hypridle_conf(raw_desktop),
            IdleConfig {
                enabled: true,
                dim_secs: 0,
                lock_secs: 600,
                dpms_secs: 900,
            }
        );
    }

    #[test]
    fn markers_and_atomic_write_in_tempdir() {
        let base = std::env::temp_dir().join(format!("inerium_setup_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let paths = SetupPaths {
            home: base.clone(),
            config_home: base.join(".config"),
            state_home: base.join(".local/state"),
        };

        write_workspaces_count(&paths.workspaces_count_path(), 6).unwrap();
        assert_eq!(read_workspaces_count(&paths.workspaces_count_path()), 6);

        mark_setup_done(&paths).unwrap();
        assert!(paths.setup_done_path().exists());

        reset_all_markers(&paths).unwrap();
        assert!(!paths.setup_done_path().exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn atomic_write_preserves_symlinks() {
        let base = std::env::temp_dir().join(format!("inerium_symlink_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let target_file = base.join("real_target.txt");
        fs::write(&target_file, "original").unwrap();

        let symlink_file = base.join("symlink_target.txt");
        std::os::unix::fs::symlink(&target_file, &symlink_file).unwrap();

        atomic_write(&symlink_file, "updated_content").unwrap();

        assert!(symlink_file.is_symlink(), "symlink must still be a symlink");
        assert_eq!(fs::read_to_string(&symlink_file).unwrap(), "updated_content");
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "updated_content");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn generate_inputs_lua_preserves_standard_gestures() {
        let inputs = InputOverrides::default();
        let lua = generate_inputs_lua(&inputs);
        assert!(lua.contains("hl.gesture({\n    fingers   = 4,\n    direction = \"horizontal\",\n    action    = \"workspace\",\n})"));
        assert!(lua.contains("hl.gesture({\n    fingers   = 3,\n    direction = \"down\",\n    action    = \"close\",\n})"));
        assert!(lua.contains("hl.gesture({\n    fingers   = 3,\n    direction = \"up\",\n    action    = \"fullscreen\",\n})"));
        assert!(lua.contains("hl.gesture({\n    fingers   = 3,\n    direction = \"left\",\n    action    = \"float\",\n})"));
    }

    #[test]
    fn extract_and_preserve_custom_gestures() {
        let sample_lua = r#"-- Custom input
hl.config({
    input = {
        kb_layout = "us",
    },
})

hl.gesture({
    fingers   = 3,
    direction = "down",
    action    = "special:custom",
})
"#;
        let extracted = extract_gestures_lua(sample_lua);
        assert!(extracted.is_some());
        let gestures = extracted.unwrap();
        assert!(gestures.contains("action    = \"special:custom\""));

        let inputs = InputOverrides::default();
        let generated = generate_inputs_lua_with_gestures(&inputs, &gestures);
        assert!(generated.contains("action    = \"special:custom\""));
        assert!(!generated.contains("action    = \"workspace\""));
    }

    #[test]
    fn extract_lua_field_handles_escapes_and_comments_in_strings() {
        let block = r#"
    output = "eDP-1 -- primary", -- trailing comment
    path   = "C:\\Users\\test\nline",
    note   = "quoted \"val\" -- keep"
"#;
        assert_eq!(
            extract_lua_field(block, "output"),
            Some("eDP-1 -- primary".to_string())
        );
        assert_eq!(
            extract_lua_field(block, "path"),
            Some("C:\\Users\\test\nline".to_string())
        );
        assert_eq!(
            extract_lua_field(block, "note"),
            Some("quoted \"val\" -- keep".to_string())
        );
    }

    #[test]
    fn merge_for_save_preserves_disconnected_monitor_and_hz_tolerance() {
        let live = vec![HyprMonitor {
            name: "eDP-2".to_string(),
            description: "Panel".to_string(),
            width: 1920,
            height: 1080,
            refresh_rate: 144.03,
            x: 0,
            y: 0,
            scale: 1.0,
            focused: true,
            vrr: false,
            disabled: false,
            available_modes: vec!["1920x1080@144.00Hz".to_string()],
        }];
        let active = merge_monitors(&live, &[]);
        assert_eq!(active[0].mode, "1920x1080@144.00Hz");

        let saved = vec![
            active[0].clone(),
            MonitorConfig {
                output: "HDMI-A-1".to_string(),
                mode: "2560x1440@75.00Hz".to_string(),
                position: "1920x0".to_string(),
                scale: 1.0,
                vrr: true,
            },
        ];
        let for_save = merge_for_save(&active, &saved);
        assert_eq!(for_save.len(), 2);
        assert_eq!(for_save[1].output, "HDMI-A-1");
        let lua = generate_monitors_lua(&for_save);
        let reparsed = parse_monitors_lua(&lua);
        assert_eq!(reparsed, for_save);
    }

    #[test]
    fn workspaces_lua_single_and_multi_monitor_roundtrip() {
        // 1. Single monitor: compact rules without hardcoded monitor name
        let single = vec![MonitorWorkspaces {
            output: "eDP-2".to_string(),
            count: 4,
        }];
        let lua_single = generate_workspaces_lua(&single, &[]);
        assert!(!lua_single.contains("monitor ="));
        assert!(lua_single.contains("hl.workspace_rule({ workspace = 1, default = true, persistent = true })"));
        assert!(lua_single.contains("hl.workspace_rule({ workspace = 4, persistent = true })"));

        let parsed_single = parse_workspaces_lua(&lua_single);
        assert!(!parsed_single.is_legacy);
        assert_eq!(parsed_single.unassigned_count, Some(4));
        assert!(parsed_single.per_monitor.is_empty());
        assert!(parsed_single.custom_blocks.is_empty());

        // 2. Multi-monitor: grouped by `-- <monitor>` comment with sequential workspace numbers
        let multi = vec![
            MonitorWorkspaces {
                output: "eDP-2".to_string(),
                count: 3,
            },
            MonitorWorkspaces {
                output: "HDMI-A-1".to_string(),
                count: 2,
            },
        ];
        assert_eq!(
            workspace_ranges(&multi),
            vec![("eDP-2".to_string(), 1, 3), ("HDMI-A-1".to_string(), 4, 5)]
        );
        let lua_multi = generate_workspaces_lua(&multi, &[]);
        assert!(lua_multi.contains("-- eDP-2\nhl.workspace_rule({ workspace = 1, monitor = \"eDP-2\", default = true, persistent = true })"));
        assert!(lua_multi.contains("hl.workspace_rule({ workspace = 3, monitor = \"eDP-2\", persistent = true })"));
        assert!(lua_multi.contains("-- HDMI-A-1\nhl.workspace_rule({ workspace = 4, monitor = \"HDMI-A-1\", default = true, persistent = true })"));
        assert!(lua_multi.contains("hl.workspace_rule({ workspace = 5, monitor = \"HDMI-A-1\", persistent = true })"));

        let parsed_multi = parse_workspaces_lua(&lua_multi);
        assert_eq!(
            parsed_multi.per_monitor,
            vec![("eDP-2".to_string(), 3), ("HDMI-A-1".to_string(), 2)]
        );
        assert_eq!(parsed_multi.unassigned_count, None);
        assert!(parsed_multi.custom_blocks.is_empty());

        let lua_multi_2 = generate_workspaces_lua(&multi, &parsed_multi.custom_blocks);
        assert_eq!(lua_multi_2, lua_multi);
    }

    #[test]
    fn workspaces_lua_preserves_custom_rules_and_matches_desc_monitors() {
        let sample = r#"-- Workspace rules (Custom header)
-- Wiki: https://wiki.hypr.land/Configuring/Workspace-Rules/

-- Laptop internal display (Workspaces 1-3)
hl.workspace_rule({ workspace = 1, monitor = "desc:Chimei Innolux Corporation 0x1521", default = true, persistent = true })
hl.workspace_rule({ workspace = 2, monitor = "desc:Chimei Innolux Corporation 0x1521", persistent = true })
hl.workspace_rule({ workspace = 3, monitor = "desc:Chimei Innolux Corporation 0x1521", persistent = true })

-- External display HDMI (Workspaces 4-5)
hl.workspace_rule({ workspace = 4, monitor = "HDMI-A-1", default = true, persistent = true })
hl.workspace_rule({ workspace = 5, monitor = "HDMI-A-1", persistent = true })

-- Dedicated gaming workspace
hl.workspace_rule({ workspace = "name:gaming", monitor = PRIMARY_MONITOR })
hl.workspace_rule({ workspace = 9, monitor = "HDMI-A-1", gapsout = 0 })
hl.workspace_rule({ workspace = "special:music", on_created_empty = "spotify" })
"#;

        let parsed = parse_workspaces_lua(sample);
        assert_eq!(
            parsed.per_monitor,
            vec![
                ("desc:Chimei Innolux Corporation 0x1521".to_string(), 3),
                ("HDMI-A-1".to_string(), 2),
            ]
        );
        assert_eq!(parsed.custom_blocks.len(), 3);
        assert!(parsed.custom_blocks[0].contains("-- Dedicated gaming workspace"));
        assert!(parsed.custom_blocks[0].contains("workspace = \"name:gaming\""));
        assert!(parsed.custom_blocks[1].contains("gapsout = 0"));
        assert!(parsed.custom_blocks[2].contains("special:music"));

        let live = vec![
            HyprMonitor {
                name: "eDP-2".to_string(),
                description: "Chimei Innolux Corporation 0x1521".to_string(),
                width: 1920,
                height: 1080,
                refresh_rate: 144.0,
                x: 0,
                y: 0,
                scale: 1.0,
                focused: true,
                vrr: false,
                disabled: false,
                available_modes: vec![],
            },
            HyprMonitor {
                name: "HDMI-A-1".to_string(),
                description: "External".to_string(),
                width: 1920,
                height: 1080,
                refresh_rate: 60.0,
                x: 1920,
                y: 0,
                scale: 1.0,
                focused: false,
                vrr: false,
                disabled: false,
                available_modes: vec![],
            },
        ];

        let resolved = resolve_monitor_workspaces(&live, &parsed, None);
        assert_eq!(
            resolved,
            vec![
                MonitorWorkspaces {
                    output: "eDP-2".to_string(),
                    count: 3,
                },
                MonitorWorkspaces {
                    output: "HDMI-A-1".to_string(),
                    count: 2,
                },
            ]
        );

        let regen = generate_workspaces_lua(&resolved, &parsed.custom_blocks);
        // Second round-trip does not duplicate `-- Custom workspace rules` or lose any custom block
        let reparsed = parse_workspaces_lua(&regen);
        assert_eq!(reparsed.custom_blocks, parsed.custom_blocks);
        let regen2 = generate_workspaces_lua(&resolved, &reparsed.custom_blocks);
        assert_eq!(regen2, regen);
    }

    #[test]
    fn workspaces_lua_parses_legacy_workspaces_count_template() {
        let legacy_lua = r#"-- Universal workspace configuration
local count = 3
local home = os.getenv("HOME") or ""
local count_file = home .. "/.config/hypr/config/workspaces_count"
local f = io.open(count_file, "r")
if f then
    local content = f:read("*all")
    f:close()
    local n = tonumber(content and content:match("%d+"))
    if n and n >= 1 and n <= 10 then
        count = n
    end
end

for i = 1, count do
    if i == 1 then
        hl.workspace_rule({ workspace = 1, default = true, persistent = true })
    else
        hl.workspace_rule({ workspace = i, persistent = true })
    end
end
"#;
        let parsed = parse_workspaces_lua(legacy_lua);
        assert!(parsed.is_legacy);
        assert_eq!(parsed.unassigned_count, Some(3));
        assert!(parsed.custom_blocks.is_empty());

        let live = vec![HyprMonitor {
            name: "eDP-2".to_string(),
            description: "Panel".to_string(),
            width: 1920,
            height: 1080,
            refresh_rate: 60.0,
            x: 0,
            y: 0,
            scale: 1.0,
            focused: true,
            vrr: false,
            disabled: false,
            available_modes: vec![],
        }];
        let resolved = resolve_monitor_workspaces(&live, &parsed, Some(5));
        assert_eq!(
            resolved,
            vec![MonitorWorkspaces {
                output: "eDP-2".to_string(),
                count: 5,
            }]
        );
        // Without workspaces_count file, falls back to `local count = 3` from legacy script
        let resolved_no_file = resolve_monitor_workspaces(&live, &parsed, None);
        assert_eq!(resolved_no_file[0].count, 3);
        // When parsed from missing/empty Lua with legacy_count = Some(5), fallback uses 5
        let resolved_missing =
            resolve_monitor_workspaces(&live, &ParsedWorkspacesLua::default(), Some(5));
        assert_eq!(resolved_missing[0].count, 5);

        // Legacy script with CRLF, UTF-8 comments, and trailing custom rule
        let legacy_crlf = concat!(
            "-- Рабочие столы (workspaces_count)\r\n",
            "local count = 4\r\n",
            "for i = 1, count do\r\n",
            "    if i == 1 then\r\n",
            "        hl.workspace_rule({ workspace = 1, default = true })\r\n",
            "    end\r\n",
            "end\r\n",
            "-- Комментарий UTF-8\r\n",
            "hl.workspace_rule({ workspace = 9, name = \"notes\" })\r\n",
        );
        let parsed_crlf = parse_workspaces_lua(legacy_crlf);
        assert!(parsed_crlf.is_legacy);
        assert_eq!(parsed_crlf.unassigned_count, Some(4));
        assert_eq!(parsed_crlf.custom_blocks.len(), 1);
        assert!(parsed_crlf.custom_blocks[0].contains("Комментарий UTF-8"));
        assert!(parsed_crlf.custom_blocks[0].contains("name = \"notes\""));
    }
}
