use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;

/// Relevant events parsed from Hyprland's `socket2` event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HyprEvent {
    Workspace(String),
    WorkspaceV2 { id: i32, name: String },
    FocusedMon { monitor: String, workspace: String },
    FocusedMonV2 { monitor: String, workspace_id: i32 },
    CreateWorkspace(String),
    CreateWorkspaceV2 { id: i32, name: String },
    DestroyWorkspace(String),
    DestroyWorkspaceV2 { id: i32, name: String },
    MoveWorkspace { workspace: String, monitor: String },
    MoveWorkspaceV2 { id: i32, workspace: String, monitor: String },
    RenameWorkspace { id: i32, name: String },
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
            let (id, name) = parse_id_and_name(data)?;
            Some(HyprEvent::WorkspaceV2 { id, name })
        }
        "focusedmon" => {
            let (monitor, workspace) = data.split_once(',')?;
            Some(HyprEvent::FocusedMon {
                monitor: monitor.to_string(),
                workspace: workspace.to_string(),
            })
        }
        "focusedmonv2" => {
            let (monitor, id_str) = data.split_once(',')?;
            let workspace_id = id_str.trim().parse::<i32>().ok()?;
            Some(HyprEvent::FocusedMonV2 {
                monitor: monitor.to_string(),
                workspace_id,
            })
        }
        "createworkspace" => Some(HyprEvent::CreateWorkspace(data.to_string())),
        "createworkspacev2" => {
            let (id, name) = parse_id_and_name(data)?;
            Some(HyprEvent::CreateWorkspaceV2 { id, name })
        }
        "destroyworkspace" => Some(HyprEvent::DestroyWorkspace(data.to_string())),
        "destroyworkspacev2" => {
            let (id, name) = parse_id_and_name(data)?;
            Some(HyprEvent::DestroyWorkspaceV2 { id, name })
        }
        "moveworkspace" => {
            let (workspace, monitor) = data.split_once(',')?;
            Some(HyprEvent::MoveWorkspace {
                workspace: workspace.to_string(),
                monitor: monitor.to_string(),
            })
        }
        "moveworkspacev2" => {
            let (id_str, rest) = data.split_once(',')?;
            let id = id_str.trim().parse::<i32>().ok()?;
            let (workspace, monitor) = rest.rsplit_once(',')?;
            Some(HyprEvent::MoveWorkspaceV2 {
                id,
                workspace: workspace.to_string(),
                monitor: monitor.to_string(),
            })
        }
        "renameworkspace" => {
            let (id, name) = parse_id_and_name(data)?;
            Some(HyprEvent::RenameWorkspace { id, name })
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

fn parse_id_and_name(data: &str) -> Option<(i32, String)> {
    let (id_str, name) = data.split_once(',')?;
    let id = id_str.trim().parse::<i32>().ok()?;
    Some((id, name.to_string()))
}

/// UI-ready representation of a single Hyprland workspace on a monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceItem {
    pub id: i32,
    pub name: String,
    pub label: String,
    pub monitor: String,
    pub windows: u32,
    pub is_active: bool,
    pub is_urgent: bool,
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
    id: i32,
    name: String,
    monitor: String,
    #[serde(default)]
    windows: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawActiveWorkspace {
    id: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMonitor {
    name: String,
    #[serde(default)]
    focused: bool,
    active_workspace: Option<RawActiveWorkspace>,
}

/// Computes the button display label for a workspace.
pub fn workspace_display_label(id: i32, name: &str) -> String {
    if name == "gaming" || name == "name:gaming" {
        return "\u{f02b4}".to_string();
    }
    if id > 0 {
        return id.to_string();
    }
    name.strip_prefix("name:").unwrap_or(name).to_string()
}

/// Parses the concatenated JSON response from `[[BATCH]]j/workspaces ; j/monitors`.
pub fn parse_batch_snapshot(
    buf: &[u8],
    urgent_ids: &HashSet<i32>,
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
    let mut active_by_monitor: HashMap<String, i32> = HashMap::new();
    let mut by_monitor: BTreeMap<String, Vec<WorkspaceItem>> = BTreeMap::new();

    for mon in raw_monitors {
        if mon.focused && focused_monitor.is_none() {
            focused_monitor = Some(mon.name.clone());
        }
        if let Some(aw) = mon.active_workspace {
            active_by_monitor.insert(mon.name.clone(), aw.id);
        }
        by_monitor.entry(mon.name).or_default();
    }

    for ws in raw_workspaces {
        if ws.name.starts_with("special:") {
            continue;
        }

        let is_active = active_by_monitor.get(&ws.monitor).copied() == Some(ws.id);
        let is_focused_mon = focused_monitor.as_deref() == Some(ws.monitor.as_str());
        let is_urgent = urgent_ids.contains(&ws.id) && !(is_active && is_focused_mon);
        let label = workspace_display_label(ws.id, &ws.name);

        by_monitor
            .entry(ws.monitor.clone())
            .or_default()
            .push(WorkspaceItem {
                id: ws.id,
                name: ws.name,
                label,
                monitor: ws.monitor,
                windows: ws.windows,
                is_active,
                is_urgent,
            });
    }

    for items in by_monitor.values_mut() {
        items.sort_by(|a, b| match (a.id > 0, b.id > 0) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (true, true) => a.id.cmp(&b.id),
            (false, false) => a.name.cmp(&b.name),
        });
    }

    Ok(WorkspaceSnapshot {
        by_monitor,
        focused_monitor,
    })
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
pub fn build_focus_workspace_cmd(id: i32, name: &str) -> String {
    if id > 0 {
        format!("dispatch hl.dsp.focus({{ workspace = {id} }})")
    } else {
        let clean = name.strip_prefix("name:").unwrap_or(name);
        let escaped = escape_lua_str(clean);
        format!("dispatch hl.dsp.focus({{ workspace = \"name:{escaped}\" }})")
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
                id: 3,
                name: "3".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("createworkspace>>gaming\n"),
            Some(HyprEvent::CreateWorkspace("gaming".to_string()))
        );
        assert_eq!(
            parse_hypr_event("createworkspacev2>>-1337,gaming\n"),
            Some(HyprEvent::CreateWorkspaceV2 {
                id: -1337,
                name: "gaming".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("destroyworkspace>>4\n"),
            Some(HyprEvent::DestroyWorkspace("4".to_string()))
        );
        assert_eq!(
            parse_hypr_event("destroyworkspacev2>>4,4\n"),
            Some(HyprEvent::DestroyWorkspaceV2 {
                id: 4,
                name: "4".to_string()
            })
        );
        assert_eq!(
            parse_hypr_event("moveworkspacev2>>5,5,HDMI-A-1\n"),
            Some(HyprEvent::MoveWorkspaceV2 {
                id: 5,
                workspace: "5".to_string(),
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
            parse_hypr_event("focusedmonv2>>HDMI-A-1,4\n"),
            Some(HyprEvent::FocusedMonV2 {
                monitor: "HDMI-A-1".to_string(),
                workspace_id: 4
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
    fn parse_batch_snapshot_two_monitors_gaming_and_special() {
        let batch = br#"
        [
            {"id": 3, "name": "3", "monitor": "eDP-2", "windows": 0},
            {"id": 1, "name": "1", "monitor": "eDP-2", "windows": 2},
            {"id": 2, "name": "2", "monitor": "eDP-2", "windows": 1},
            {"id": -1337, "name": "gaming", "monitor": "eDP-2", "windows": 1},
            {"id": -98, "name": "special:scratch", "monitor": "eDP-2", "windows": 1},
            {"id": 6, "name": "6", "monitor": "HDMI-A-1", "windows": 0},
            {"id": 4, "name": "4", "monitor": "HDMI-A-1", "windows": 3},
            {"id": 5, "name": "5", "monitor": "HDMI-A-1", "windows": 1}
        ]
        [
            {"name": "eDP-2", "focused": true, "activeWorkspace": {"id": 2, "name": "2"}},
            {"name": "HDMI-A-1", "focused": false, "activeWorkspace": {"id": 4, "name": "4"}}
        ]
        "#;

        let mut urgent = HashSet::new();
        urgent.insert(2); // active on focused monitor -> must be cleared
        urgent.insert(5); // on unfocused monitor -> must remain urgent

        let snap = parse_batch_snapshot(batch, &urgent).expect("valid batch");
        assert_eq!(snap.focused_monitor.as_deref(), Some("eDP-2"));

        let edp = snap.by_monitor.get("eDP-2").expect("eDP-2 present");
        let edp_ids: Vec<i32> = edp.iter().map(|w| w.id).collect();
        assert_eq!(edp_ids, vec![1, 2, 3, -1337]);
        assert!(edp[1].is_active);
        assert!(!edp[1].is_urgent);
        assert_eq!(edp[2].windows, 0);
        assert_eq!(edp[3].label, "\u{f02b4}");

        let hdmi = snap.by_monitor.get("HDMI-A-1").expect("HDMI-A-1 present");
        let hdmi_ids: Vec<i32> = hdmi.iter().map(|w| w.id).collect();
        assert_eq!(hdmi_ids, vec![4, 5, 6]);
        assert!(hdmi[0].is_active);
        assert!(hdmi[1].is_urgent);
        assert_eq!(hdmi[2].windows, 0);
    }

    #[test]
    fn build_focus_cmds() {
        assert_eq!(
            build_focus_workspace_cmd(3, "3"),
            "dispatch hl.dsp.focus({ workspace = 3 })"
        );
        assert_eq!(
            build_focus_workspace_cmd(-1337, "gaming"),
            "dispatch hl.dsp.focus({ workspace = \"name:gaming\" })"
        );
        assert_eq!(
            build_focus_workspace_cmd(-1337, "name:gaming"),
            "dispatch hl.dsp.focus({ workspace = \"name:gaming\" })"
        );
        assert_eq!(
            build_focus_workspace_cmd(-10, "a\"b\\c\n"),
            "dispatch hl.dsp.focus({ workspace = \"name:a\\\"b\\\\c\" })"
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
}
