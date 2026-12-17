use std::fs;
use std::path::Path;

use serde::Deserialize;

use super::{escape_lua_string, extract_lua_field};

pub const MIN_WORKSPACES_PER_MONITOR: u8 = 1;
pub const MAX_WORKSPACES_PER_MONITOR: u8 = 9;
pub const DEFAULT_WORKSPACES_PER_MONITOR: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorWorkspaces {
    pub output: String,
    pub count: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedWorkspacesLua {
    pub per_monitor: Vec<(String, u8)>,
    pub unassigned_count: Option<u8>,
    pub is_legacy: bool,
    pub custom_blocks: Vec<String>,
}

pub fn parse_workspaces_count(raw: &str) -> u8 {
    raw.trim()
        .lines()
        .next()
        .and_then(|l| l.trim().parse::<u8>().ok())
        .filter(|&v| (MIN_WORKSPACES_PER_MONITOR..=MAX_WORKSPACES_PER_MONITOR).contains(&v))
        .unwrap_or(DEFAULT_WORKSPACES_PER_MONITOR)
}

pub fn read_workspaces_count(path: &Path) -> u8 {
    fs::read_to_string(path)
        .map(|s| parse_workspaces_count(&s))
        .unwrap_or(DEFAULT_WORKSPACES_PER_MONITOR)
}

#[cfg(test)]
pub fn write_workspaces_count(path: &Path, count: u8) -> Result<(), String> {
    if !(MIN_WORKSPACES_PER_MONITOR..=MAX_WORKSPACES_PER_MONITOR).contains(&count) {
        return Err(format!("Workspaces count must be 1..=9, got {count}"));
    }
    super::atomic_write(path, &format!("{count}\n"))
}

fn is_boilerplate_ws_comment(trimmed: &str) -> bool {
    trimmed == "-- Workspace rules"
        || trimmed == "-- Universal workspace configuration"
        || trimmed == "-- Wiki: https://wiki.hypr.land/Configuring/Workspace-Rules/"
        || trimmed == "-- Custom workspace rules"
}

fn split_top_level_csv(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0usize;

    for (idx, ch) in input.char_indices() {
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
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let seg = input[start..idx].trim();
                if !seg.is_empty() {
                    parts.push(seg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn parse_lua_quoted_string(val: &str) -> Option<String> {
    let trimmed = val.trim();
    let mut chars = trimmed.chars();
    let quote = chars.next().filter(|&c| c == '"' || c == '\'')?;
    let mut out = String::new();
    let mut escaped = false;
    let mut closed = false;
    for ch in chars.by_ref() {
        if escaped {
            match ch {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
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
            // Ensure no trailing tokens after closing quote
            if !chars.as_str().trim().is_empty() {
                return None;
            }
            break;
        } else {
            out.push(ch);
        }
    }
    closed.then_some(out)
}

#[derive(Debug)]
struct ManagedWsRule {
    monitor: Option<String>,
}

fn try_parse_managed_workspace_rule(stmt: &str) -> Option<ManagedWsRule> {
    let trimmed = super::strip_lua_comment(stmt).trim();
    let after_call = trimmed.strip_prefix("hl.workspace_rule")?.trim();
    let inner_paren = after_call.strip_prefix('(')?.strip_suffix(')')?.trim();
    let inner_table = inner_paren.strip_prefix('{')?.strip_suffix('}')?.trim();

    let mut has_workspace = false;
    let mut monitor: Option<String> = None;

    for entry in split_top_level_csv(inner_table) {
        let (raw_k, raw_v) = entry.split_once('=')?;
        let key = raw_k.trim();
        let val = raw_v.trim();
        match key {
            "workspace" => {
                let n = val.parse::<u16>().ok()?;
                if n == 0 {
                    return None;
                }
                has_workspace = true;
            }
            "monitor" => {
                let mon = parse_lua_quoted_string(val)?;
                if mon.trim().is_empty() {
                    return None;
                }
                monitor = Some(mon);
            }
            "default" | "persistent" => {
                if val != "true" && val != "false" {
                    return None;
                }
            }
            _ => return None,
        }
    }

    has_workspace.then_some(ManagedWsRule { monitor })
}

fn update_delimiters(line: &str, paren_depth: &mut i32, brace_depth: &mut i32) {
    let code = super::strip_lua_comment(line);
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in code.chars() {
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
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' => *paren_depth += 1,
            ')' => *paren_depth -= 1,
            '{' => *brace_depth += 1,
            '}' => *brace_depth -= 1,
            _ => {}
        }
    }
}

fn push_custom_block(custom_blocks: &mut Vec<String>, comments: &mut Vec<String>, body: &str) {
    let mut lines: Vec<String> = std::mem::take(comments);
    lines.push(body.to_string());
    custom_blocks.push(lines.join("\n"));
}

fn bump_monitor_count(per_monitor: &mut Vec<(String, u8)>, name: String) {
    if let Some((_, count)) = per_monitor.iter_mut().find(|(k, _)| k == &name) {
        *count = count.saturating_add(1);
    } else {
        per_monitor.push((name, 1));
    }
}

pub fn parse_workspaces_lua(content: &str) -> ParsedWorkspacesLua {
    let mut parsed = ParsedWorkspacesLua::default();

    // Handle legacy `workspaces_count` loop script cleanly while preserving any trailing custom lines
    if content.contains("workspaces_count") && content.contains("for i = 1, count do") {
        parsed.is_legacy = true;
        for line in content.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("local count =")
                && let Ok(n) = rest.trim().parse::<u8>()
            {
                parsed.unassigned_count = Some(
                    n.clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR),
                );
                break;
            }
        }
        let mut lines = content.lines();
        let mut depth = 0i32;
        let mut in_for_loop = false;
        let mut found_end = false;
        for line in &mut lines {
            let code = super::strip_lua_comment(line).trim();
            if !in_for_loop {
                if code.contains("for i = 1, count do") {
                    in_for_loop = true;
                    depth = 1;
                }
                continue;
            }
            if code.starts_with("for ") || code.starts_with("if ") {
                depth += 1;
            } else if code == "end" {
                depth -= 1;
                if depth <= 0 {
                    found_end = true;
                    break;
                }
            }
        }
        if found_end {
            let tail = lines.collect::<Vec<_>>().join("\n");
            let tail_trimmed = tail.trim();
            if !tail_trimmed.is_empty() {
                let tail_parsed = parse_workspaces_lua(tail_trimmed);
                parsed.custom_blocks = tail_parsed.custom_blocks;
            }
        }
        return parsed;
    }

    let lines: Vec<&str> = content.lines().collect();
    let mut i = 0usize;
    let mut pending_comments: Vec<String> = Vec::new();
    let mut unassigned: u8 = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with("--") {
            if !is_boilerplate_ws_comment(trimmed) {
                pending_comments.push(lines[i].to_string());
            }
            i += 1;
            continue;
        }

        // Collect a complete statement (handling multi-line `hl.workspace_rule({ ... })` or blocks)
        let mut stmt_lines = vec![lines[i].to_string()];
        let mut paren_depth = 0i32;
        let mut brace_depth = 0i32;
        update_delimiters(lines[i], &mut paren_depth, &mut brace_depth);
        while (paren_depth > 0 || brace_depth > 0) && i + 1 < lines.len() {
            i += 1;
            stmt_lines.push(lines[i].to_string());
            update_delimiters(lines[i], &mut paren_depth, &mut brace_depth);
        }
        let stmt = stmt_lines.join("\n");

        if let Some(rule) = try_parse_managed_workspace_rule(&stmt) {
            pending_comments.clear();
            match rule.monitor {
                Some(mon) => bump_monitor_count(&mut parsed.per_monitor, mon),
                None => unassigned = unassigned.saturating_add(1),
            }
        } else {
            push_custom_block(&mut parsed.custom_blocks, &mut pending_comments, &stmt);
        }

        i += 1;
    }

    if !pending_comments.is_empty() {
        parsed.custom_blocks.push(pending_comments.join("\n"));
    }

    if unassigned > 0 {
        parsed.unassigned_count = Some(unassigned);
    }

    parsed
}

pub fn resolve_monitor_workspaces(
    live: &[HyprMonitor],
    parsed: &ParsedWorkspacesLua,
    legacy_count: Option<u8>,
) -> Vec<MonitorWorkspaces> {
    let fallback = if parsed.is_legacy {
        legacy_count.or(parsed.unassigned_count)
    } else {
        parsed.unassigned_count.or(legacy_count)
    }
    .unwrap_or(DEFAULT_WORKSPACES_PER_MONITOR)
    .clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR);

    let active_live: Vec<&HyprMonitor> = live.iter().filter(|m| !m.disabled).collect();
    if active_live.is_empty() {
        if !parsed.per_monitor.is_empty() {
            return parsed
                .per_monitor
                .iter()
                .map(|(output, count)| MonitorWorkspaces {
                    output: output.clone(),
                    count: (*count).clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR),
                })
                .collect();
        }
        return vec![MonitorWorkspaces {
            output: String::new(),
            count: fallback,
        }];
    }

    active_live
        .into_iter()
        .map(|m| {
            let desc_key = (!m.description.trim().is_empty())
                .then(|| format!("desc:{}", m.description.trim()));
            let count = parsed
                .per_monitor
                .iter()
                .find(|(k, _)| {
                    k == &m.name || desc_key.as_ref().is_some_and(|dk| k == dk)
                })
                .map(|(_, c)| *c)
                .unwrap_or(fallback)
                .clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR);
            MonitorWorkspaces {
                output: m.name.clone(),
                count,
            }
        })
        .collect()
}

pub fn workspace_ranges(allocations: &[MonitorWorkspaces]) -> Vec<(String, u16, u16)> {
    let mut next_ws: u16 = 1;
    allocations
        .iter()
        .map(|alloc| {
            let count = u16::from(
                alloc
                    .count
                    .clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR),
            );
            let start = next_ws;
            let end = start + count - 1;
            next_ws = end + 1;
            (alloc.output.clone(), start, end)
        })
        .collect()
}

pub fn generate_workspaces_lua(
    allocations: &[MonitorWorkspaces],
    custom_blocks: &[String],
) -> String {
    let mut out = String::from(
        "-- Workspace rules\n-- Wiki: https://wiki.hypr.land/Configuring/Workspace-Rules/\n",
    );

    if allocations.len() <= 1 {
        let count = allocations
            .first()
            .map(|a| a.count)
            .unwrap_or(DEFAULT_WORKSPACES_PER_MONITOR)
            .clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR);
        out.push('\n');
        for ws in 1..=count {
            if ws == 1 {
                out.push_str(
                    "hl.workspace_rule({ workspace = 1, default = true, persistent = true })\n",
                );
            } else {
                out.push_str(&format!(
                    "hl.workspace_rule({{ workspace = {ws}, persistent = true }})\n"
                ));
            }
        }
    } else {
        let mut next_ws: u16 = 1;
        for alloc in allocations {
            let count = alloc
                .count
                .clamp(MIN_WORKSPACES_PER_MONITOR, MAX_WORKSPACES_PER_MONITOR);
            let mon_escaped = escape_lua_string(alloc.output.trim());
            out.push_str(&format!("\n-- {}\n", alloc.output.trim()));
            for offset in 0..count {
                let ws_num = next_ws;
                next_ws += 1;
                if offset == 0 {
                    out.push_str(&format!(
                        "hl.workspace_rule({{ workspace = {ws_num}, monitor = \"{mon_escaped}\", default = true, persistent = true }})\n"
                    ));
                } else {
                    out.push_str(&format!(
                        "hl.workspace_rule({{ workspace = {ws_num}, monitor = \"{mon_escaped}\", persistent = true }})\n"
                    ));
                }
            }
        }
    }

    let non_empty_custom: Vec<&str> = custom_blocks
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !non_empty_custom.is_empty() {
        out.push_str("\n-- Custom workspace rules\n");
        for block in non_empty_custom {
            out.push_str(block);
            out.push('\n');
        }
    }

    out
}

// ============================================================================
// Monitors & monitors_local.lua
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HyprMonitor {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub refresh_rate: f64,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub vrr: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub available_modes: Vec<String>,
}

fn default_scale() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorConfig {
    pub output: String,
    pub mode: String,
    pub position: String,
    pub scale: f64,
    pub vrr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutPreset {
    Auto,
    HorizontalTop,
    HorizontalBottom,
    Vertical,
}

pub fn parse_hypr_monitors_json(raw: &str) -> Result<Vec<HyprMonitor>, String> {
    serde_json::from_str::<Vec<HyprMonitor>>(raw)
        .map_err(|e| format!("Failed parsing hyprctl monitors JSON: {e}"))
}

pub fn format_scale(scale: f64) -> String {
    let rounded = (scale * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 0.005 {
        format!("{:.1}", rounded.round())
    } else {
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').to_string()
    }
}

pub fn parse_mode_dimensions(mode: &str, fallback_w: u32, fallback_h: u32) -> (u32, u32) {
    let res_part = mode.split('@').next().unwrap_or("");
    if let Some((w_str, h_str)) = res_part.split_once('x')
        && let (Ok(w), Ok(h)) = (w_str.trim().parse::<u32>(), h_str.trim().parse::<u32>())
        && w > 0
        && h > 0
    {
        return (w, h);
    }
    (fallback_w.max(640), fallback_h.max(480))
}

pub fn apply_layout_preset(
    configs: &mut [MonitorConfig],
    live: &[HyprMonitor],
    preset: LayoutPreset,
) {
    if preset == LayoutPreset::Auto {
        for cfg in configs.iter_mut() {
            cfg.position = "auto".to_string();
        }
        return;
    }

    let logical_sizes: Vec<(i32, i32)> = configs
        .iter()
        .map(|cfg| {
            let live_m = live.iter().find(|m| m.name == cfg.output);
            let (fw, fh) = live_m.map(|m| (m.width, m.height)).unwrap_or((1920, 1080));
            let (pw, ph) = parse_mode_dimensions(&cfg.mode, fw, fh);
            let scale = if cfg.scale > 0.1 { cfg.scale } else { 1.0 };
            (
                ((pw as f64) / scale).round() as i32,
                ((ph as f64) / scale).round() as i32,
            )
        })
        .collect();

    let max_h = logical_sizes.iter().map(|&(_, h)| h).max().unwrap_or(1080);
    let mut cursor_x = 0i32;
    let mut cursor_y = 0i32;

    for (cfg, &(lw, lh)) in configs.iter_mut().zip(logical_sizes.iter()) {
        match preset {
            LayoutPreset::Auto => {}
            LayoutPreset::HorizontalTop => {
                cfg.position = format!("{cursor_x}x0");
                cursor_x += lw;
            }
            LayoutPreset::HorizontalBottom => {
                let y = (max_h - lh).max(0);
                cfg.position = format!("{cursor_x}x{y}");
                cursor_x += lw;
            }
            LayoutPreset::Vertical => {
                cfg.position = format!("0x{cursor_y}");
                cursor_y += lh;
            }
        }
    }
}

pub fn generate_monitors_lua(monitors: &[MonitorConfig]) -> String {
    let mut out = String::from(
        "-- Monitor configuration\n-- Wiki: https://wiki.hypr.land/Configuring/Monitors/\n\n",
    );

    for m in monitors {
        if m.output.trim().is_empty() {
            continue;
        }
        let scale_str = format_scale(m.scale);
        let vrr_val = if m.vrr { 1 } else { 0 };
        out.push_str(&format!(
            "hl.monitor({{\n    output   = \"{}\",\n    mode     = \"{}\",\n    position = \"{}\",\n    scale    = {},\n    vrr      = {},\n}})\n\n",
            escape_lua_string(m.output.trim()),
            escape_lua_string(m.mode.trim()),
            escape_lua_string(m.position.trim()),
            scale_str,
            vrr_val
        ));
    }

    out.push_str(
        "-- Universal fallback for newly connected displays\nhl.monitor({\n    output   = \"\",\n    mode     = \"preferred\",\n    position = \"auto\",\n    scale    = 1.0,\n})\n",
    );
    out
}

pub fn parse_monitors_lua(content: &str) -> Vec<MonitorConfig> {
    let mut result = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("hl.monitor(") {
        let after = &rest[start + "hl.monitor(".len()..];
        let Some(end) = after.find("})") else {
            break;
        };
        let block = &after[..end];
        if let Some(output) = extract_lua_field(block, "output")
            && !output.is_empty()
        {
            let mode = extract_lua_field(block, "mode").unwrap_or_else(|| "preferred".to_string());
            let position =
                extract_lua_field(block, "position").unwrap_or_else(|| "auto".to_string());
            let scale = extract_lua_field(block, "scale")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|&v| (0.5..=4.0).contains(&v))
                .unwrap_or(1.0);
            let vrr = extract_lua_field(block, "vrr")
                .map(|v| v == "1" || v == "true")
                .unwrap_or(false);
            result.push(MonitorConfig {
                output,
                mode,
                position,
                scale,
                vrr,
            });
        }
        rest = &after[end + 2..];
    }
    result
}

pub fn is_valid_monitor_position(pos: &str) -> bool {
    let trimmed = pos.trim();
    if trimmed == "auto" {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("auto-") {
        return !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
    }
    if let Some((x, y)) = trimmed.split_once('x') {
        return x.parse::<i32>().is_ok() && y.parse::<i32>().is_ok();
    }
    false
}

pub fn merge_monitors(live: &[HyprMonitor], saved: &[MonitorConfig]) -> Vec<MonitorConfig> {
    live.iter()
        .filter(|m| !m.disabled)
        .map(|m| {
            if let Some(s) = saved.iter().find(|s| s.output == m.name) {
                s.clone()
            } else {
                let current_mode = if m.width > 0 && m.height > 0 && m.refresh_rate > 1.0 {
                    let prefix = format!("{}x{}@", m.width, m.height);
                    m.available_modes
                        .iter()
                        .filter_map(|mode| {
                            let hz_str = mode.strip_prefix(&prefix)?.trim_end_matches("Hz");
                            let hz = hz_str.parse::<f64>().ok()?;
                            let diff = (hz - m.refresh_rate).abs();
                            (diff <= 0.05).then_some((diff, mode))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, mode)| mode.clone())
                        .unwrap_or_else(|| "preferred".to_string())
                } else {
                    "preferred".to_string()
                };
                MonitorConfig {
                    output: m.name.clone(),
                    mode: current_mode,
                    position: format!("{}x{}", m.x, m.y),
                    scale: m.scale,
                    vrr: m.vrr,
                }
            }
        })
        .collect()
}

/// Preserves saved configurations for temporarily disconnected/disabled monitors
/// when writing `monitors.lua`.
pub fn merge_for_save(active: &[MonitorConfig], saved: &[MonitorConfig]) -> Vec<MonitorConfig> {
    let mut merged = active.to_vec();
    for s in saved {
        if !s.output.trim().is_empty() && !merged.iter().any(|a| a.output == s.output) {
            merged.push(s.clone());
        }
    }
    merged
}
