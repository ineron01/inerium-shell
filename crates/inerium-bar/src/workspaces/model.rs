use std::collections::{BTreeMap, HashMap, HashSet};

use inerium_tools::bar::{BuiltinModuleConfig, render_module_template};
use serde::Deserialize;

/// Relevant events parsed from Hyprland's `socket2` event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HyprEvent {
    Workspace(String),
    WorkspaceV2 { key: String, name: String },
    FocusedMon { monitor: String, workspace: String },
    FocusedMonV2 { monitor: String, key: String },
    CreateWorkspace(String),
    CreateWorkspaceV2 { key: String, name: String },
    DestroyWorkspace(String),
    DestroyWorkspaceV2 { key: String, name: String },
    MoveWorkspace { workspace: String, monitor: String },
    MoveWorkspaceV2 { key: String, workspace: String, monitor: String },
    RenameWorkspace { key: String, name: String },
    ActiveSpecial { name: String, monitor: String },
    ActiveSpecialV2 { key: String, name: String, monitor: String },
    Urgent { address: String },
    ActiveLayout(String),
    WindowChanged,
    TopologyChanged,
}

/// Parses a single line from Hyprland's `socket2`, returning `None` for noisy/irrelevant events.
pub fn parse_hypr_event(line: &str) -> Option<HyprEvent> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let (event, data) = trimmed.split_once(">>")?;

    match event {
        "workspace" => Some(HyprEvent::Workspace(data.to_string())),
        "workspacev2" => {
            let (key, name) = parse_key_and_name(data)?;
            Some(HyprEvent::WorkspaceV2 { key, name })
        }
        "focusedmon" => {
            let (monitor, workspace) = data.split_once(',')?;
            Some(HyprEvent::FocusedMon {
                monitor: monitor.to_string(),
                workspace: workspace.to_string(),
            })
        }
        "focusedmonv2" => {
            let (monitor, key) = data.split_once(',')?;
            Some(HyprEvent::FocusedMonV2 {
                monitor: monitor.to_string(),
                key: key.trim().to_string(),
            })
        }
        "createworkspace" => Some(HyprEvent::CreateWorkspace(data.to_string())),
        "createworkspacev2" => {
            let (key, name) = parse_key_and_name(data)?;
            Some(HyprEvent::CreateWorkspaceV2 { key, name })
        }
        "destroyworkspace" => Some(HyprEvent::DestroyWorkspace(data.to_string())),
        "destroyworkspacev2" => {
            let (key, name) = parse_key_and_name(data)?;
            Some(HyprEvent::DestroyWorkspaceV2 { key, name })
        }
        "moveworkspace" => {
            let (workspace, monitor) = data.split_once(',')?;
            Some(HyprEvent::MoveWorkspace {
                workspace: workspace.to_string(),
                monitor: monitor.to_string(),
            })
        }
        "moveworkspacev2" => {
            let (key, rest) = data.split_once(',')?;
            let (workspace, monitor) = rest.rsplit_once(',')?;
            Some(HyprEvent::MoveWorkspaceV2 {
                key: key.trim().to_string(),
                workspace: workspace.to_string(),
                monitor: monitor.to_string(),
            })
        }
        "renameworkspace" => {
            let (key, name) = parse_key_and_name(data)?;
            Some(HyprEvent::RenameWorkspace { key, name })
        }
        "activespecial" => {
            let (name, monitor) = data.split_once(',')?;
            Some(HyprEvent::ActiveSpecial {
                name: name.to_string(),
                monitor: monitor.to_string(),
            })
        }
        "activespecialv2" => {
            let (key, rest) = data.split_once(',')?;
            let (name, monitor) = rest.rsplit_once(',')?;
            Some(HyprEvent::ActiveSpecialV2 {
                key: key.trim().to_string(),
                name: name.to_string(),
                monitor: monitor.to_string(),
            })
        }
        "urgent" => Some(HyprEvent::Urgent {
            address: data.trim().to_string(),
        }),
        "activelayout" => Some(HyprEvent::ActiveLayout(data.to_string())),
        "openwindow" | "closewindow" | "movewindow" | "movewindowv2" => {
            Some(HyprEvent::WindowChanged)
        }
        "monitoradded" | "monitoraddedv2" | "monitorremoved" | "monitorremovedv2"
        | "configreloaded" => Some(HyprEvent::TopologyChanged),
        _ => None,
    }
}

fn parse_key_and_name(data: &str) -> Option<(String, String)> {
    let (key, name) = data.split_once(',')?;
    Some((key.trim().to_string(), name.to_string()))
}

/// Computes the canonical string key for a Hyprland workspace across v0.57+ and legacy payloads.
pub fn workspace_key(id: Option<i32>, address: Option<&str>, name: Option<&str>) -> Option<String> {
    if let Some(addr) = address.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(addr.to_string());
    }
    if let Some(n) = id
        && n > 0
    {
        return Some(n.to_string());
    }
    if let Some(raw_name) = name.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(raw_name.strip_prefix("name:").unwrap_or(raw_name).to_string());
    }
    if let Some(n) = id {
        return Some(n.to_string());
    }
    None
}

/// Lightweight workspace reference embedded in Hyprland `j/monitors` and `j/clients`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawWorkspaceRef {
    #[serde(default)]
    pub(crate) address: String,
    #[serde(default)]
    pub(crate) id: Option<i32>,
    #[serde(default)]
    pub(crate) name: String,
}

impl RawWorkspaceRef {
    pub(crate) fn canonical_key(&self) -> Option<String> {
        workspace_key(self.id, Some(&self.address), Some(&self.name))
    }

    fn is_non_empty_special(&self) -> Option<String> {
        let key = self.canonical_key()?;
        // Legacy Hyprland emits {"id": 0, "name": ""} when no special workspace is open.
        if key == "0" && self.name.trim().is_empty() && self.address.trim().is_empty() {
            return None;
        }
        Some(key)
    }
}

/// UI-ready representation of a single Hyprland workspace on a monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceItem {
    pub key: String,
    pub id: Option<i32>,
    pub name: String,
    pub label: String,
    pub monitor: String,
    pub windows: u32,
    pub is_active: bool,
    pub is_urgent: bool,
    pub is_special: bool,
}

/// Immutable snapshot of all monitors and their sorted workspaces.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceSnapshot {
    pub by_monitor: BTreeMap<String, Vec<WorkspaceItem>>,
    pub focused_monitor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWorkspace {
    #[serde(default)]
    address: String,
    #[serde(default)]
    id: Option<i32>,
    #[serde(default, rename = "type")]
    ws_type: String,
    name: String,
    monitor: String,
    #[serde(default)]
    windows: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMonitor {
    name: String,
    #[serde(default)]
    focused: bool,
    active_workspace: Option<RawWorkspaceRef>,
    special_workspace: Option<RawWorkspaceRef>,
}

/// Computes the button display label for a workspace.
pub fn workspace_display_label(id: Option<i32>, name: &str, is_special: bool) -> String {
    if is_special {
        let short = name.strip_prefix("special:").unwrap_or(name).trim();
        return if short.is_empty() || short == "special" {
            "\u{f05b2}".to_string()
        } else {
            format!("\u{f05b2} {short}")
        };
    }
    if name == "gaming" || name == "name:gaming" {
        return "\u{f02b4}".to_string();
    }
    if let Some(v) = id
        && v > 0
    {
        return v.to_string();
    }
    name.strip_prefix("name:").unwrap_or(name).to_string()
}

/// Parses the concatenated JSON response from `[[BATCH]]j/workspaces ; j/monitors`.
pub fn parse_batch_snapshot(
    buf: &[u8],
    urgent_keys: &HashSet<String>,
) -> Result<WorkspaceSnapshot, String> {
    let mut stream = serde_json::Deserializer::from_slice(buf).into_iter::<serde_json::Value>();

    let ws_val = stream
        .next()
        .ok_or_else(|| "Missing workspaces JSON in batch response".to_string())?
        .map_err(|e| format!("Invalid workspaces JSON: {e}"))?;
    let mon_val = stream
        .next()
        .ok_or_else(|| "Missing monitors JSON in batch response".to_string())?
        .map_err(|e| format!("Invalid monitors JSON: {e}"))?;

    let raw_workspaces: Vec<RawWorkspace> = serde_json::from_value(ws_val)
        .map_err(|e| format!("Failed to decode workspaces array: {e}"))?;
    let raw_monitors: Vec<RawMonitor> = serde_json::from_value(mon_val)
        .map_err(|e| format!("Failed to decode monitors array: {e}"))?;

    let mut focused_monitor: Option<String> = None;
    let mut active_by_monitor: HashMap<String, String> = HashMap::new();
    let mut open_special_by_monitor: Vec<(String, String, RawWorkspaceRef)> = Vec::new();
    let mut by_monitor: BTreeMap<String, Vec<WorkspaceItem>> = BTreeMap::new();

    for mon in raw_monitors {
        if mon.focused && focused_monitor.is_none() {
            focused_monitor = Some(mon.name.clone());
        }
        if let Some(aw) = mon.active_workspace
            && let Some(key) = aw.canonical_key()
        {
            active_by_monitor.insert(mon.name.clone(), key);
        }
        if let Some(sw) = mon.special_workspace
            && let Some(key) = sw.is_non_empty_special()
        {
            open_special_by_monitor.push((mon.name.clone(), key, sw));
        }
        by_monitor.entry(mon.name).or_default();
    }

    let mut special_workspaces: Vec<(String, RawWorkspace)> = Vec::new();

    for ws in raw_workspaces {
        let Some(key) = workspace_key(ws.id, Some(&ws.address), Some(&ws.name)) else {
            continue;
        };
        let is_special = ws.ws_type == "special"
            || ws.name.starts_with("special:")
            || ws.address.starts_with("special:");

        if is_special {
            special_workspaces.push((key, ws));
            continue;
        }

        let is_active = active_by_monitor.get(&ws.monitor).map(String::as_str) == Some(key.as_str());
        let is_focused_mon = focused_monitor.as_deref() == Some(ws.monitor.as_str());
        let is_urgent = urgent_keys.contains(&key) && !(is_active && is_focused_mon);
        let label = workspace_display_label(ws.id, &ws.name, false);

        by_monitor
            .entry(ws.monitor.clone())
            .or_default()
            .push(WorkspaceItem {
                key,
                id: ws.id,
                name: ws.name,
                label,
                monitor: ws.monitor,
                windows: ws.windows,
                is_active,
                is_urgent,
                is_special: false,
            });
    }

    let mut placed_special_keys: HashSet<String> = HashSet::new();

    for (mon_name, special_key, sw_ref) in open_special_by_monitor {
        let matched = special_workspaces.iter().find(|(k, _)| k == &special_key);
        let (id, name, windows) = if let Some((_, ws)) = matched {
            let resolved_name = if ws.name.is_empty() {
                sw_ref.name
            } else {
                ws.name.clone()
            };
            (ws.id.or(sw_ref.id), resolved_name, ws.windows)
        } else {
            (sw_ref.id, sw_ref.name, 0)
        };

        placed_special_keys.insert(special_key.clone());
        let is_focused_mon = focused_monitor.as_deref() == Some(mon_name.as_str());
        let is_urgent = urgent_keys.contains(&special_key) && !is_focused_mon;
        let label = workspace_display_label(id, &name, true);

        by_monitor
            .entry(mon_name.clone())
            .or_default()
            .push(WorkspaceItem {
                key: special_key,
                id,
                name,
                label,
                monitor: mon_name,
                windows,
                is_active: true,
                is_urgent,
                is_special: true,
            });
    }

    for (key, ws) in special_workspaces {
        if placed_special_keys.contains(&key) || ws.windows == 0 {
            continue;
        }
        let is_urgent = urgent_keys.contains(&key);
        let label = workspace_display_label(ws.id, &ws.name, true);

        by_monitor
            .entry(ws.monitor.clone())
            .or_default()
            .push(WorkspaceItem {
                key,
                id: ws.id,
                name: ws.name,
                label,
                monitor: ws.monitor,
                windows: ws.windows,
                is_active: false,
                is_urgent,
                is_special: true,
            });
    }

    for items in by_monitor.values_mut() {
        items.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    }

    Ok(WorkspaceSnapshot {
        by_monitor,
        focused_monitor,
    })
}

fn sort_key(item: &WorkspaceItem) -> (u8, i32, &str) {
    if item.is_special {
        (2, 0, item.name.as_str())
    } else if let Some(id) = item.id
        && id > 0
    {
        (0, id, item.name.as_str())
    } else {
        (1, 0, item.name.as_str())
    }
}

/// Applies `[modules.workspaces]` options (`persistent`, `show_empty`, `format`, `format_icons`)
/// to the workspaces list for `connector`.
pub fn apply_workspaces_config(
    snapshot: &WorkspaceSnapshot,
    connector: &str,
    cfg: Option<&BuiltinModuleConfig>,
) -> Vec<WorkspaceItem> {
    let mut items = snapshot
        .by_monitor
        .get(connector)
        .cloned()
        .unwrap_or_default();

    let Some(cfg) = cfg else {
        return items;
    };

    let persistent: &[i32] = cfg.persistent.as_deref().unwrap_or(&[]);
    if !persistent.is_empty() {
        let other_ids: HashSet<i32> = snapshot
            .by_monitor
            .iter()
            .filter(|(mon, _)| mon.as_str() != connector)
            .flat_map(|(_, ws_list)| ws_list.iter())
            .filter(|ws| !ws.is_special)
            .filter_map(|ws| ws.id)
            .collect();

        for &ws_id in persistent {
            if ws_id <= 0 || other_ids.contains(&ws_id) {
                continue;
            }
            if !items.iter().any(|it| !it.is_special && it.id == Some(ws_id)) {
                let name = ws_id.to_string();
                let label = workspace_display_label(Some(ws_id), &name, false);
                items.push(WorkspaceItem {
                    key: name.clone(),
                    id: Some(ws_id),
                    name,
                    label,
                    monitor: connector.to_string(),
                    windows: 0,
                    is_active: false,
                    is_urgent: false,
                    is_special: false,
                });
            }
        }
        items.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    }

    if cfg.show_empty == Some(false) {
        items.retain(|it| {
            it.windows > 0
                || it.is_active
                || it.is_urgent
                || it.is_special
                || it.id.is_some_and(|id| persistent.contains(&id))
        });
    }

    let tpl_opt = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if tpl_opt.is_some() || cfg.format_icons.is_some() {
        for item in &mut items {
            let id_str = item.id.map(|n| n.to_string()).unwrap_or_default();
            let name_str = item.name.strip_prefix("name:").unwrap_or(&item.name);
            let state_key = if item.is_urgent {
                "urgent"
            } else if item.is_active {
                "active"
            } else if item.windows == 0 {
                "empty"
            } else {
                "occupied"
            };
            let matched_icon = cfg.format_icons.as_ref().and_then(|fi| {
                if let inerium_tools::bar::FormatIcons::Map(map) = fi {
                    map.get(&id_str)
                        .or_else(|| map.get(name_str))
                        .or_else(|| map.get(state_key))
                        .or_else(|| map.get("default"))
                        .map(String::as_str)
                } else {
                    fi.pick_by_key(state_key)
                }
            });
            let icon = matched_icon.unwrap_or(item.label.as_str());
            if let Some(tpl) = tpl_opt {
                item.label = render_module_template(
                    tpl,
                    &[
                        ("id", &id_str),
                        ("name", name_str),
                        ("icon", icon),
                        ("text", &item.label),
                        ("count", &item.windows.to_string()),
                    ],
                );
            } else if let Some(ico) = matched_icon {
                item.label = ico.to_string();
            }
        }
    }

    items
}

fn escape_lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' | '\n' | '\0' => {}
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds a Hyprland Lua dispatch command to focus the given workspace.
pub fn build_focus_workspace_cmd(id: Option<i32>, name: &str) -> String {
    if let Some(n) = id
        && n > 0
    {
        format!("dispatch hl.dsp.focus({{ workspace = {n} }})")
    } else {
        let clean = name.strip_prefix("name:").unwrap_or(name);
        let escaped = escape_lua_str(clean);
        format!("dispatch hl.dsp.focus({{ workspace = \"name:{escaped}\" }})")
    }
}

/// Builds a Hyprland Lua dispatch command to toggle a special workspace on `monitor`.
pub fn build_toggle_special_cmd(
    monitor: &str,
    focused_monitor: Option<&str>,
    special_name: &str,
) -> String {
    let clean = special_name.strip_prefix("special:").unwrap_or(special_name).trim();
    let toggle_cmd = if clean.is_empty() || clean == "special" {
        "dispatch hl.dsp.workspace.toggle_special()".to_string()
    } else {
        let escaped = escape_lua_str(clean);
        format!("dispatch hl.dsp.workspace.toggle_special(\"{escaped}\")")
    };

    if focused_monitor != Some(monitor) {
        let escaped_mon = escape_lua_str(monitor);
        format!(
            "[[BATCH]]dispatch hl.dsp.focus({{ monitor = \"{escaped_mon}\" }}) ; {toggle_cmd}"
        )
    } else {
        toggle_cmd
    }
}

/// Builds a Hyprland Lua dispatch command to step workspace (`m+1` / `m-1`) on `monitor`.
pub fn build_scroll_workspace_cmd(
    monitor: &str,
    focused_monitor: Option<&str>,
    next: bool,
) -> String {
    let step = if next { "m+1" } else { "m-1" };
    if focused_monitor != Some(monitor) {
        let escaped_mon = escape_lua_str(monitor);
        format!(
            "[[BATCH]]dispatch hl.dsp.focus({{ monitor = \"{escaped_mon}\" }}) ; dispatch hl.dsp.focus({{ workspace = \"{step}\" }})"
        )
    } else {
        format!("dispatch hl.dsp.focus({{ workspace = \"{step}\" }})")
    }
}

/// Returns `true` when Hyprland's IPC response consists exclusively of one or more `"ok"` tokens.
pub fn is_hypr_ok_response(resp: &str) -> bool {
    let compact: String = resp.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        return false;
    }
    let mut rest = compact.as_str();
    while let Some(next) = rest.strip_prefix("ok") {
        rest = next;
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_socket2_events_and_filter_noise() {
        assert_eq!(
            parse_hypr_event("workspace>>2\n"),
            Some(HyprEvent::Workspace("2".to_string()))
        );
        assert_eq!(
            parse_hypr_event("workspacev2>>3,3\n"),
            Some(HyprEvent::WorkspaceV2 {
                key: "3".to_string(),
                name: "3".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("workspacev2>>gaming,gaming\n"),
            Some(HyprEvent::WorkspaceV2 {
                key: "gaming".to_string(),
                name: "gaming".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("createworkspace>>gaming\n"),
            Some(HyprEvent::CreateWorkspace("gaming".to_string()))
        );
        assert_eq!(
            parse_hypr_event("createworkspacev2>>special:special,special:special\n"),
            Some(HyprEvent::CreateWorkspaceV2 {
                key: "special:special".to_string(),
                name: "special:special".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("destroyworkspace>>4\n"),
            Some(HyprEvent::DestroyWorkspace("4".to_string()))
        );
        assert_eq!(
            parse_hypr_event("destroyworkspacev2>>4,4\n"),
            Some(HyprEvent::DestroyWorkspaceV2 {
                key: "4".to_string(),
                name: "4".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("moveworkspacev2>>gaming,gaming,HDMI-A-1\n"),
            Some(HyprEvent::MoveWorkspaceV2 {
                key: "gaming".to_string(),
                workspace: "gaming".to_string(),
                monitor: "HDMI-A-1".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("urgent>>55aabbcc\n"),
            Some(HyprEvent::Urgent {
                address: "55aabbcc".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("focusedmon>>eDP-2,2\n"),
            Some(HyprEvent::FocusedMon {
                monitor: "eDP-2".to_string(),
                workspace: "2".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("focusedmonv2>>eDP-2,gaming\n"),
            Some(HyprEvent::FocusedMonV2 {
                monitor: "eDP-2".to_string(),
                key: "gaming".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("activespecial>>special:special,eDP-2\n"),
            Some(HyprEvent::ActiveSpecial {
                name: "special:special".to_string(),
                monitor: "eDP-2".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("activespecial>>,eDP-2\n"),
            Some(HyprEvent::ActiveSpecial {
                name: String::new(),
                monitor: "eDP-2".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("activespecialv2>>special:special,special:special,eDP-2\n"),
            Some(HyprEvent::ActiveSpecialV2 {
                key: "special:special".to_string(),
                name: "special:special".to_string(),
                monitor: "eDP-2".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("activespecialv2>>,,eDP-2\n"),
            Some(HyprEvent::ActiveSpecialV2 {
                key: String::new(),
                name: String::new(),
                monitor: "eDP-2".to_string()
            })
        );

        assert_eq!(
            parse_hypr_event("activelayout>>at-translated,Russian\n"),
            Some(HyprEvent::ActiveLayout("at-translated,Russian".to_string()))
        );

        // Noise events must be ignored
        assert_eq!(parse_hypr_event("windowtitle>>55aabbcc\n"), None);
        assert_eq!(parse_hypr_event("openlayer>>waybar\n"), None);
        assert_eq!(parse_hypr_event("closelayer>>waybar\n"), None);
        assert_eq!(parse_hypr_event("activewindow>>kitty,zsh\n"), None);
        assert_eq!(parse_hypr_event("activewindowv2>>55aabbcc\n"), None);
    }

    #[test]
    fn parse_batch_snapshot_hyprland_057_named_gaming_and_monitors() {
        let batch = br#"
        [
            {"address": "3", "id": 3, "type": "normal", "name": "3", "monitor": "eDP-2", "windows": 0},
            {"address": "1", "id": 1, "type": "normal", "name": "1", "monitor": "eDP-2", "windows": 2},
            {"address": "gaming", "id": null, "type": "named", "name": "gaming", "monitor": "eDP-2", "windows": 1},
            {"address": "4", "id": 4, "type": "normal", "name": "4", "monitor": "HDMI-A-1", "windows": 3},
            {"address": "5", "id": 5, "type": "normal", "name": "5", "monitor": "HDMI-A-1", "windows": 1}
        ]
        [
            {"name": "eDP-2", "focused": true, "activeWorkspace": {"address": "gaming", "type": "named", "name": "gaming"}, "specialWorkspace": {"address": "", "type": "", "name": ""}},
            {"name": "HDMI-A-1", "focused": false, "activeWorkspace": {"address": "4", "id": 4, "type": "normal", "name": "4"}, "specialWorkspace": {"address": "", "type": "", "name": ""}}
        ]
        "#;

        let mut urgent = HashSet::new();
        urgent.insert("gaming".to_string()); // active on focused monitor -> cleared
        urgent.insert("5".to_string()); // unfocused monitor -> stays urgent

        let snap = parse_batch_snapshot(batch, &urgent).expect("valid batch");
        assert_eq!(snap.focused_monitor.as_deref(), Some("eDP-2"));

        let edp = snap.by_monitor.get("eDP-2").expect("eDP-2 present");
        let edp_keys: Vec<&str> = edp.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(edp_keys, vec!["1", "3", "gaming"]);
        assert!(edp[2].is_active);
        assert!(!edp[2].is_urgent);
        assert!(!edp[2].is_special);
        assert_eq!(edp[2].label, "\u{f02b4}");

        let hdmi = snap.by_monitor.get("HDMI-A-1").expect("HDMI-A-1 present");
        let hdmi_keys: Vec<&str> = hdmi.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(hdmi_keys, vec!["4", "5"]);
        assert!(hdmi[0].is_active);
        assert!(hdmi[1].is_urgent);
    }

    #[test]
    fn parse_batch_snapshot_open_empty_special_keeps_normal_active() {
        let batch = br#"
        [
            {"address": "1", "id": 1, "type": "normal", "name": "1", "monitor": "eDP-2", "windows": 1},
            {"address": "special:special", "type": "special", "name": "special:special", "monitor": "eDP-2", "windows": 0}
        ]
        [
            {"name": "eDP-2", "focused": true, "activeWorkspace": {"address": "1", "id": 1, "type": "normal", "name": "1"}, "specialWorkspace": {"address": "special:special", "type": "special", "name": "special:special"}}
        ]
        "#;

        let snap = parse_batch_snapshot(batch, &HashSet::new()).expect("valid batch");
        let edp = snap.by_monitor.get("eDP-2").expect("eDP-2 present");
        assert_eq!(edp.len(), 2);
        assert_eq!(edp[0].key, "1");
        assert!(edp[0].is_active);
        assert!(!edp[0].is_special);

        assert_eq!(edp[1].key, "special:special");
        assert!(edp[1].is_active);
        assert!(edp[1].is_special);
        assert_eq!(edp[1].windows, 0);
        assert_eq!(edp[1].label, "\u{f05b2}");
    }

    #[test]
    fn parse_batch_snapshot_closed_special_with_windows_is_visible_inactive() {
        let batch = br#"
        [
            {"address": "1", "id": 1, "type": "normal", "name": "1", "monitor": "eDP-2", "windows": 1},
            {"address": "special:special", "type": "special", "name": "special:special", "monitor": "eDP-2", "windows": 2}
        ]
        [
            {"name": "eDP-2", "focused": true, "activeWorkspace": {"address": "1", "id": 1, "type": "normal", "name": "1"}, "specialWorkspace": {"address": "", "type": "", "name": ""}}
        ]
        "#;

        let snap = parse_batch_snapshot(batch, &HashSet::new()).expect("valid batch");
        let edp = snap.by_monitor.get("eDP-2").expect("eDP-2 present");
        assert_eq!(edp.len(), 2);
        assert!(edp[0].is_active);
        assert!(!edp[1].is_active);
        assert!(edp[1].is_special);
        assert_eq!(edp[1].windows, 2);
        assert_eq!(edp[1].label, "\u{f05b2}");
    }

    #[test]
    fn parse_batch_snapshot_closed_empty_special_is_hidden() {
        let batch = br#"
        [
            {"address": "1", "id": 1, "type": "normal", "name": "1", "monitor": "eDP-2", "windows": 1},
            {"address": "special:special", "type": "special", "name": "special:special", "monitor": "eDP-2", "windows": 0}
        ]
        [
            {"name": "eDP-2", "focused": true, "activeWorkspace": {"address": "1", "id": 1, "type": "normal", "name": "1"}, "specialWorkspace": {"address": "", "type": "", "name": ""}}
        ]
        "#;

        let snap = parse_batch_snapshot(batch, &HashSet::new()).expect("valid batch");
        let edp = snap.by_monitor.get("eDP-2").expect("eDP-2 present");
        assert_eq!(edp.len(), 1);
        assert_eq!(edp[0].key, "1");
    }

    #[test]
    fn parse_batch_snapshot_named_special_and_legacy_json() {
        let batch = br#"
        [
            {"id": -1337, "name": "gaming", "monitor": "eDP-2", "windows": 1},
            {"id": -98, "name": "special:magic", "monitor": "eDP-2", "windows": 3},
            {"id": 2, "name": "2", "monitor": "eDP-2", "windows": 1}
        ]
        [
            {"name": "eDP-2", "focused": true, "activeWorkspace": {"id": 2, "name": "2"}, "specialWorkspace": {"id": 0, "name": ""}}
        ]
        "#;

        let snap = parse_batch_snapshot(batch, &HashSet::new()).expect("valid legacy batch");
        let edp = snap.by_monitor.get("eDP-2").expect("eDP-2 present");
        let keys: Vec<&str> = edp.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(keys, vec!["2", "gaming", "special:magic"]);
        assert!(edp[0].is_active);
        assert_eq!(edp[1].label, "\u{f02b4}");
        assert!(!edp[1].is_special);
        assert!(edp[2].is_special);
        assert!(!edp[2].is_active);
        assert_eq!(edp[2].label, "\u{f05b2} magic");
    }

    #[test]
    fn build_focus_cmds() {
        assert_eq!(
            build_focus_workspace_cmd(Some(3), "3"),
            "dispatch hl.dsp.focus({ workspace = 3 })"
        );
        assert_eq!(
            build_focus_workspace_cmd(None, "gaming"),
            "dispatch hl.dsp.focus({ workspace = \"name:gaming\" })"
        );
        assert_eq!(
            build_focus_workspace_cmd(Some(-1337), "name:gaming"),
            "dispatch hl.dsp.focus({ workspace = \"name:gaming\" })"
        );
        assert_eq!(
            build_focus_workspace_cmd(Some(-10), "a\"b\\c\n"),
            "dispatch hl.dsp.focus({ workspace = \"name:a\\\"b\\\\c\" })"
        );
    }

    #[test]
    fn build_toggle_special_cmds() {
        assert_eq!(
            build_toggle_special_cmd("eDP-2", Some("eDP-2"), "special:special"),
            "dispatch hl.dsp.workspace.toggle_special()"
        );
        assert_eq!(
            build_toggle_special_cmd("eDP-2", Some("eDP-2"), "special:magic"),
            "dispatch hl.dsp.workspace.toggle_special(\"magic\")"
        );
        assert_eq!(
            build_toggle_special_cmd("HDMI-A-1", Some("eDP-2"), "special:special"),
            "[[BATCH]]dispatch hl.dsp.focus({ monitor = \"HDMI-A-1\" }) ; dispatch hl.dsp.workspace.toggle_special()"
        );
        assert_eq!(
            build_toggle_special_cmd("HDMI-A-1", None, "special:magic"),
            "[[BATCH]]dispatch hl.dsp.focus({ monitor = \"HDMI-A-1\" }) ; dispatch hl.dsp.workspace.toggle_special(\"magic\")"
        );
    }

    #[test]
    fn build_scroll_cmds() {
        assert_eq!(
            build_scroll_workspace_cmd("eDP-2", Some("eDP-2"), true),
            "dispatch hl.dsp.focus({ workspace = \"m+1\" })"
        );
        assert_eq!(
            build_scroll_workspace_cmd("eDP-2", Some("eDP-2"), false),
            "dispatch hl.dsp.focus({ workspace = \"m-1\" })"
        );
        assert_eq!(
            build_scroll_workspace_cmd("HDMI-A-1", Some("eDP-2"), true),
            "[[BATCH]]dispatch hl.dsp.focus({ monitor = \"HDMI-A-1\" }) ; dispatch hl.dsp.focus({ workspace = \"m+1\" })"
        );
        assert_eq!(
            build_scroll_workspace_cmd("HDMI-A-1", None, false),
            "[[BATCH]]dispatch hl.dsp.focus({ monitor = \"HDMI-A-1\" }) ; dispatch hl.dsp.focus({ workspace = \"m-1\" })"
        );
    }

    #[test]
    fn hypr_ok_response_checks() {
        assert!(is_hypr_ok_response("ok"));
        assert!(is_hypr_ok_response("ok\nok\n"));
        assert!(is_hypr_ok_response("okok"));
        assert!(!is_hypr_ok_response(""));
        assert!(!is_hypr_ok_response("   \n"));
        assert!(!is_hypr_ok_response("Invalid dispatcher"));
        assert!(!is_hypr_ok_response("ok err"));
    }

    #[test]
    fn apply_workspaces_config_handles_persistent_show_empty_and_format() {
        let mut by_monitor = BTreeMap::new();
        by_monitor.insert(
            "eDP-1".to_string(),
            vec![
                WorkspaceItem {
                    key: "1".to_string(),
                    id: Some(1),
                    name: "1".to_string(),
                    label: "1".to_string(),
                    monitor: "eDP-1".to_string(),
                    windows: 2,
                    is_active: true,
                    is_urgent: false,
                    is_special: false,
                },
                WorkspaceItem {
                    key: "2".to_string(),
                    id: Some(2),
                    name: "2".to_string(),
                    label: "2".to_string(),
                    monitor: "eDP-1".to_string(),
                    windows: 0,
                    is_active: false,
                    is_urgent: false,
                    is_special: false,
                },
            ],
        );
        let snap = WorkspaceSnapshot {
            by_monitor,
            focused_monitor: Some("eDP-1".to_string()),
        };

        let mut map = BTreeMap::new();
        map.insert("1".to_string(), "一".to_string());
        map.insert("default".to_string(), "•".to_string());
        let cfg = BuiltinModuleConfig {
            show_empty: Some(false),
            persistent: Some(vec![3]),
            format: Some("{icon} ({count})".to_string()),
            format_icons: Some(inerium_tools::bar::FormatIcons::Map(map)),
            ..Default::default()
        };

        let items = apply_workspaces_config(&snap, "eDP-1", Some(&cfg));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, Some(1));
        assert_eq!(items[0].label, "一 (2)");
        assert_eq!(items[1].id, Some(3));
        assert_eq!(items[1].label, "• (0)");
    }
}
