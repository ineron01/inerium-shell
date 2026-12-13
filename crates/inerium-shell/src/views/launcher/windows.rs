#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use serde::Deserialize;

use super::search::{expand_query_variants, score_text_match};

/// Hyprland window entry for the window switcher mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEntry {
    pub address: String,
    pub title: String,
    pub class: String,
    pub initial_class: String,
    pub workspace_id: i32,
    pub workspace_name: String,
    pub focus_history_id: i32,
    pub floating: bool,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RawWorkspace {
    id: Option<i32>,
    name: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RawHyprClient {
    address: String,
    title: String,
    class: String,
    #[serde(rename = "initialClass")]
    initial_class: String,
    workspace: RawWorkspace,
    #[serde(rename = "focusHistoryID")]
    focus_history_id: i32,
    floating: bool,
    mapped: bool,
}

fn convert_clients(raw_clients: Vec<RawHyprClient>) -> Vec<WindowEntry> {
    raw_clients
        .into_iter()
        .filter(|c| {
            c.mapped
                && !c.address.trim().is_empty()
                && !(c.title.trim().is_empty() && c.class.trim().is_empty())
        })
        .map(|c| WindowEntry {
            address: c.address,
            title: c.title,
            class: c.class,
            initial_class: c.initial_class,
            workspace_id: c.workspace.id.unwrap_or(0),
            workspace_name: c.workspace.name,
            focus_history_id: c.focus_history_id,
            floating: c.floating,
        })
        .collect()
}

/// Parses `hyprctl clients -j` JSON into a filtered list of [`WindowEntry`].
#[allow(dead_code)]
pub fn parse_hypr_clients_json(raw: &str) -> Result<Vec<WindowEntry>, String> {
    let raw_clients: Vec<RawHyprClient> =
        serde_json::from_str(raw).map_err(|e| format!("Failed to parse Hyprland clients: {e}"))?;
    Ok(convert_clients(raw_clients))
}

/// Queries live Hyprland windows via IPC.
pub fn list_windows() -> Vec<WindowEntry> {
    let Ok(val) = inerium_tools::ipc::hyprland::query_json::<serde_json::Value>("clients") else {
        return Vec::new();
    };
    let Ok(raw_clients) = serde_json::from_value::<Vec<RawHyprClient>>(val) else {
        return Vec::new();
    };
    convert_clients(raw_clients)
}

#[inline]
const fn empty_query_rank(focus_history_id: i32) -> i32 {
    if focus_history_id <= 0 {
        i32::MAX
    } else {
        focus_history_id
    }
}

/// Filters and sorts windows by search score (or MRU with previous window first when query is empty).
pub fn filter_and_sort_windows<'a>(
    windows: &'a [WindowEntry],
    query: &str,
) -> Vec<&'a WindowEntry> {
    let variants = expand_query_variants(query);
    if variants.is_empty() {
        let mut list: Vec<&'a WindowEntry> = windows.iter().collect();
        list.sort_by(|a, b| {
            empty_query_rank(a.focus_history_id)
                .cmp(&empty_query_rank(b.focus_history_id))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                .then_with(|| a.address.cmp(&b.address))
        });
        return list;
    }

    let mut scored: Vec<(u32, &'a WindowEntry)> = Vec::new();
    for win in windows {
        let secondary = [
            win.class.as_str(),
            win.initial_class.as_str(),
            win.workspace_name.as_str(),
        ];
        if let Some(score) = score_text_match(&variants, &win.title, &secondary) {
            scored.push((score, win));
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.focus_history_id.cmp(&b.1.focus_history_id))
            .then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase()))
            .then_with(|| a.1.address.cmp(&b.1.address))
    });

    scored.into_iter().map(|(_, win)| win).collect()
}

/// Validates and normalizes a Hyprland window address, returning the `hl.dsp.focus` IPC command.
pub fn build_focus_window_cmd(address: &str) -> Result<String, String> {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return Err("Empty window address".to_string());
    }

    let hex_part = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);

    if hex_part.is_empty() || !hex_part.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("Invalid window address: {address}"));
    }

    let normalized = format!("0x{}", hex_part.to_ascii_lowercase());
    Ok(format!(
        "dispatch hl.dsp.focus({{ window = \"address:{normalized}\" }})"
    ))
}

/// Focuses the Hyprland window identified by `address`.
pub fn focus_window(address: &str) -> Result<(), String> {
    let cmd = build_focus_window_cmd(address)?;
    inerium_tools::ipc::hyprland::send_command(&cmd).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hypr_clients_json_filters_and_handles_missing_workspace_id() {
        let json = r#"[
            {
                "address": "0x55f4b9c530e0",
                "mapped": true,
                "workspace": { "id": 4, "name": "4" },
                "floating": false,
                "class": "org.telegram.desktop",
                "initialClass": "org.telegram.desktop",
                "title": "Telegram",
                "focusHistoryID": 1
            },
            {
                "address": "0x55f4b9c530e1",
                "mapped": true,
                "workspace": { "name": "special:scratch" },
                "floating": true,
                "class": "kitty",
                "initialClass": "kitty",
                "title": "htop",
                "focusHistoryID": 0
            },
            {
                "address": "0x55f4b9c530e2",
                "mapped": false,
                "workspace": { "id": 1, "name": "1" },
                "class": "ghost",
                "title": "Unmapped"
            },
            {
                "address": "0x55f4b9c530e3",
                "mapped": true,
                "workspace": { "id": 1, "name": "1" },
                "class": "",
                "title": ""
            }
        ]"#;

        let parsed = parse_hypr_clients_json(json).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].address, "0x55f4b9c530e0");
        assert_eq!(parsed[0].workspace_id, 4);
        assert_eq!(parsed[1].address, "0x55f4b9c530e1");
        assert_eq!(parsed[1].workspace_id, 0);
        assert_eq!(parsed[1].workspace_name, "special:scratch");
        assert!(parsed[1].floating);
    }

    #[test]
    fn test_filter_and_sort_windows_mru_and_layout_search() {
        let windows = vec![
            WindowEntry {
                address: "0x1".to_string(),
                title: "Current Editor".to_string(),
                class: "code".to_string(),
                initial_class: "code".to_string(),
                workspace_id: 1,
                workspace_name: "1".to_string(),
                focus_history_id: 0,
                floating: false,
            },
            WindowEntry {
                address: "0x2".to_string(),
                title: "Older Browser".to_string(),
                class: "google-chrome".to_string(),
                initial_class: "google-chrome".to_string(),
                workspace_id: 2,
                workspace_name: "2".to_string(),
                focus_history_id: 2,
                floating: false,
            },
            WindowEntry {
                address: "0x3".to_string(),
                title: "Telegram Desktop".to_string(),
                class: "org.telegram.desktop".to_string(),
                initial_class: "org.telegram.desktop".to_string(),
                workspace_id: 3,
                workspace_name: "3".to_string(),
                focus_history_id: 1,
                floating: false,
            },
        ];

        // Empty query: focus_history_id == 1 first, 0 (active) last.
        let empty = filter_and_sort_windows(&windows, "");
        assert_eq!(empty.len(), 3);
        assert_eq!(empty[0].address, "0x3");
        assert_eq!(empty[1].address, "0x2");
        assert_eq!(empty[2].address, "0x1");

        // Layout-inverted query ("еудупкфь" -> "telegram") finds Telegram window.
        let filtered = filter_and_sort_windows(&windows, "еудупкфь");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].address, "0x3");
    }

    #[test]
    fn test_build_focus_window_cmd_validation() {
        assert_eq!(
            build_focus_window_cmd("55F4B9C530E0").unwrap(),
            "dispatch hl.dsp.focus({ window = \"address:0x55f4b9c530e0\" })"
        );
        assert_eq!(
            build_focus_window_cmd("0x55f4b9c530e0").unwrap(),
            "dispatch hl.dsp.focus({ window = \"address:0x55f4b9c530e0\" })"
        );
        assert!(build_focus_window_cmd("").is_err());
        assert!(build_focus_window_cmd("0x123\nquit").is_err());
        assert!(build_focus_window_cmd("0x123\"}) ; exec").is_err());
        assert!(build_focus_window_cmd("0x").is_err());
    }
}
