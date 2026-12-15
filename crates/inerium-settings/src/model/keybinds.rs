use std::fs;

use serde::{Deserialize, Serialize};

use crate::i18n::Lang;

use super::{SetupPaths, atomic_write};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindOverridesConfig {
    pub overrides: Vec<KeybindOverride>,
    pub custom: Vec<CustomKeybind>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindOverride {
    pub original_combo: String,
    pub new_combo: String,
    pub action_lua: String,
    pub description: String,
    pub locked: bool,
    pub repeating: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomKeybind {
    pub id: String,
    pub combo: String,
    pub command: String,
    pub description: String,
    pub locked: bool,
    pub repeating: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedDefaultBind {
    pub combo: String,
    pub action_lua: String,
    pub description: String,
    pub locked: bool,
    pub repeating: bool,
}

pub fn escape_lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_lua_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('0') => out.push('\0'),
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

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_string(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start.saturating_add(1);
    while let Some(&b) = bytes.get(i) {
        if b == b'\\' {
            i = i.saturating_add(2);
            continue;
        }
        if b == quote {
            return i.saturating_add(1);
        }
        i = i.saturating_add(1);
    }
    bytes.len()
}

fn skip_comment(bytes: &[u8], start: usize) -> usize {
    // Assumes bytes.get(start..start+2) == Some(b"--")
    if bytes.get(start.saturating_add(2)..start.saturating_add(4)) == Some(b"[[") {
        let mut i = start.saturating_add(4);
        while let Some(&b) = bytes.get(i) {
            if b == b']' && bytes.get(i.saturating_add(1)) == Some(&b']') {
                return i.saturating_add(2);
            }
            i = i.saturating_add(1);
        }
        return bytes.len();
    }
    let mut i = start.saturating_add(2);
    while let Some(&b) = bytes.get(i) {
        if b == b'\n' {
            return i.saturating_add(1);
        }
        i = i.saturating_add(1);
    }
    bytes.len()
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i = i.saturating_add(1);
        } else if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            i = skip_comment(bytes, i);
        } else {
            break;
        }
    }
    i
}

fn find_matching_delim(bytes: &[u8], open_idx: usize, open: u8, close: u8) -> Option<usize> {
    if bytes.get(open_idx) != Some(&open) {
        return None;
    }
    let mut depth: usize = 1;
    let mut i = open_idx.saturating_add(1);
    while let Some(&b) = bytes.get(i) {
        if b == b'"' || b == b'\'' {
            i = skip_string(bytes, i, b);
            continue;
        }
        if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            i = skip_comment(bytes, i);
            continue;
        }
        if b == open {
            depth = depth.saturating_add(1);
        } else if b == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i);
            }
        }
        i = i.saturating_add(1);
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut paren_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if b == b'"' || b == b'\'' {
            i = skip_string(bytes, i, b);
            continue;
        }
        if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            i = skip_comment(bytes, i);
            continue;
        }
        match b {
            b'(' => paren_depth = paren_depth.saturating_add(1),
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b'{' => brace_depth = brace_depth.saturating_add(1),
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b'[' => bracket_depth = bracket_depth.saturating_add(1),
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b',' if paren_depth == 0 && brace_depth == 0 && bracket_depth == 0 => {
                if let Some(seg) = s.get(start..i) {
                    parts.push(seg.trim());
                }
                start = i.saturating_add(1);
            }
            _ => {}
        }
        i = i.saturating_add(1);
    }

    if let Some(tail) = s.get(start..) {
        let trimmed = tail.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }

    parts
}

fn parse_lua_string_literal(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    let bytes = trimmed.as_bytes();
    let first = *bytes.first()?;
    if first != b'"' && first != b'\'' {
        return None;
    }
    let end = skip_string(bytes, 0, first);
    if end != bytes.len() || end < 2 {
        return None;
    }
    if bytes.get(end.saturating_sub(1)) != Some(&first) {
        return None;
    }
    let inner = trimmed.get(1..end.saturating_sub(1))?;
    Some(unescape_lua_literal(inner))
}

fn extract_local_string(content: &str, var_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        let Some(after_local) = trimmed.strip_prefix("local") else {
            continue;
        };
        if !after_local.starts_with(char::is_whitespace) {
            continue;
        }
        let after_ws = after_local.trim_start();
        let Some(after_var) = after_ws.strip_prefix(var_name) else {
            continue;
        };
        let after_var_ws = after_var.trim_start();
        let Some(after_eq) = after_var_ws.strip_prefix('=') else {
            continue;
        };
        let rhs = after_eq.trim_start();
        let bytes = rhs.as_bytes();
        let quote = match bytes.first() {
            Some(&b'"') => b'"',
            Some(&b'\'') => b'\'',
            _ => continue,
        };
        let end = skip_string(bytes, 0, quote);
        if end >= 2
            && bytes.get(end.saturating_sub(1)) == Some(&quote)
            && let Some(inner) = rhs.get(1..end.saturating_sub(1))
        {
            return Some(unescape_lua_literal(inner));
        }
    }
    None
}

fn resolve_keys_expr(expr: &str, main_mod: &str) -> Option<String> {
    let bytes = expr.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut paren_depth: usize = 0;
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if b == b'"' || b == b'\'' {
            i = skip_string(bytes, i, b);
            continue;
        }
        if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            i = skip_comment(bytes, i);
            continue;
        }
        if b == b'(' {
            paren_depth = paren_depth.saturating_add(1);
        } else if b == b')' {
            paren_depth = paren_depth.saturating_sub(1);
        } else if b == b'.' && bytes.get(i.saturating_add(1)) == Some(&b'.') && paren_depth == 0 {
            let seg = expr.get(start..i)?.trim();
            parts.push(seg);
            i = i.saturating_add(2);
            start = i;
            continue;
        }
        i = i.saturating_add(1);
    }
    let tail = expr.get(start..)?.trim();
    parts.push(tail);

    let mut out = String::new();
    for part in parts {
        if part == "mainMod" {
            out.push_str(main_mod);
        } else {
            let lit = parse_lua_string_literal(part)?;
            out.push_str(&lit);
        }
    }

    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn contains_ident(haystack: &str, ident: &str) -> bool {
    let bytes = haystack.as_bytes();
    let needle = ident.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'"' || b == b'\'' {
            i = skip_string(bytes, i, b);
            continue;
        }
        if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            i = skip_comment(bytes, i);
            continue;
        }
        if bytes.get(i..i.saturating_add(needle.len())) == Some(needle) {
            let prev_ok = i
                .checked_sub(1)
                .and_then(|p| bytes.get(p))
                .is_none_or(|&pb| !is_ident_byte(pb));
            let next_ok = bytes
                .get(i.saturating_add(needle.len()))
                .is_none_or(|&nb| !is_ident_byte(nb));
            if prev_ok && next_ok {
                return true;
            }
        }
        i = i.saturating_add(1);
    }
    false
}

fn parse_opts_table(opts_expr: &str) -> (String, bool, bool) {
    let trimmed = opts_expr.trim();
    let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return (String::new(), false, false);
    };

    let mut description = String::new();
    let mut locked = false;
    let mut repeating = false;

    for entry in split_top_level_commas(inner) {
        let Some((key_raw, val_raw)) = entry.split_once('=') else {
            continue;
        };
        let key = key_raw.trim();
        let val = val_raw.trim();
        match key {
            "description" | "desc" => {
                if let Some(s) = parse_lua_string_literal(val) {
                    description = s;
                }
            }
            "locked" => {
                locked = val == "true";
            }
            "repeating" => {
                repeating = val == "true";
            }
            _ => {}
        }
    }

    (description, locked, repeating)
}

pub fn parse_keybinds_lua(content: &str) -> Vec<ParsedDefaultBind> {
    let main_mod = extract_local_string(content, "mainMod").unwrap_or_else(|| "SUPER".to_string());
    let _launch_prefix = extract_local_string(content, "launchPrefix")
        .unwrap_or_else(|| "uwsm app -- ".to_string());

    let bytes = content.as_bytes();
    let target = b"hl.bind";
    let mut binds = Vec::new();
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if b == b'"' || b == b'\'' {
            i = skip_string(bytes, i, b);
            continue;
        }
        if b == b'-' && bytes.get(i.saturating_add(1)) == Some(&b'-') {
            i = skip_comment(bytes, i);
            continue;
        }
        if bytes.get(i..i.saturating_add(target.len())) == Some(target) {
            let prev_ok = i
                .checked_sub(1)
                .and_then(|p| bytes.get(p))
                .is_none_or(|&pb| !is_ident_byte(pb) && pb != b'.');
            let after_target = i.saturating_add(target.len());
            let next_ok = bytes
                .get(after_target)
                .is_none_or(|&nb| !is_ident_byte(nb));

            if prev_ok && next_ok {
                let open_idx = skip_ws_and_comments(bytes, after_target);
                if bytes.get(open_idx) == Some(&b'(')
                    && let Some(close_idx) = find_matching_delim(bytes, open_idx, b'(', b')')
                {
                    if let Some(inner) = content.get(open_idx.saturating_add(1)..close_idx) {
                        let args = split_top_level_commas(inner);
                        if (args.len() == 2 || args.len() == 3)
                            && let (Some(keys_expr), Some(action_expr)) =
                                (args.first().copied(), args.get(1).copied())
                            && let Some(combo) = resolve_keys_expr(keys_expr, &main_mod)
                        {
                            let lower_combo = combo.to_ascii_lowercase();
                            let is_mouse = lower_combo.contains("mouse:")
                                || lower_combo.contains("mouse_up")
                                || lower_combo.contains("mouse_down");
                            let has_local_helper = contains_ident(action_expr, "zoomfunction")
                                || contains_ident(action_expr, "digitCode");

                            if !is_mouse && !action_expr.is_empty() && !has_local_helper {
                                let (description, locked, repeating) = args
                                    .get(2)
                                    .copied()
                                    .map(parse_opts_table)
                                    .unwrap_or_default();
                                binds.push(ParsedDefaultBind {
                                    combo,
                                    action_lua: action_expr.to_string(),
                                    description,
                                    locked,
                                    repeating,
                                });
                            }
                        }
                    }
                    i = close_idx.saturating_add(1);
                    continue;
                }
            }
        }
        i = i.saturating_add(1);
    }

    binds
}

pub fn canonical_combo_key(combo: &str) -> String {
    let mut has_super = false;
    let mut has_control = false;
    let mut has_alt = false;
    let mut has_shift = false;
    let mut keys = Vec::new();

    for raw in combo.split('+') {
        let token = raw.trim().to_ascii_uppercase();
        if token.is_empty() {
            continue;
        }
        match token.as_str() {
            "SUPER" | "WIN" | "META" | "MOD4" | "SUPER_L" | "SUPER_R" => has_super = true,
            "CONTROL" | "CTRL" | "CONTROL_L" | "CONTROL_R" => has_control = true,
            "ALT" | "MOD1" | "ALT_L" | "ALT_R" => has_alt = true,
            "SHIFT" | "SHIFT_L" | "SHIFT_R" => has_shift = true,
            _ => keys.push(token),
        }
    }

    let mut out = Vec::new();
    if has_super {
        out.push("SUPER".to_string());
    }
    if has_control {
        out.push("CONTROL".to_string());
    }
    if has_alt {
        out.push("ALT".to_string());
    }
    if has_shift {
        out.push("SHIFT".to_string());
    }
    out.extend(keys);
    out.join("+")
}

fn is_standalone_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "Super_L"
            | "Super_R"
            | "Hyper_L"
            | "Hyper_R"
            | "Meta_L"
            | "Meta_R"
            | "Control_L"
            | "Control_R"
            | "Alt_L"
            | "Alt_R"
            | "Shift_L"
            | "Shift_R"
            | "ISO_Level3_Shift"
            | "ISO_Level5_Shift"
            | "ISO_Next_Group"
            | "ISO_Prev_Group"
            | "ISO_First_Group"
            | "ISO_Last_Group"
            | "Mode_switch"
            | "Arabic_switch"
            | "Caps_Lock"
            | "Num_Lock"
            | "Scroll_Lock"
            | "VoidSymbol"
    )
}

pub fn build_hypr_combo(
    super_mod: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    raw_key: &str,
) -> Option<String> {
    let trimmed = raw_key.trim();
    if trimmed.is_empty() || is_standalone_modifier_key(trimmed) {
        return None;
    }

    let normalized_key = if trimmed.len() == 1 {
        let ch = trimmed.chars().next()?;
        if ch.is_ascii_alphabetic() {
            ch.to_ascii_uppercase().to_string()
        } else {
            trimmed.to_string()
        }
    } else if trimmed.eq_ignore_ascii_case("space") {
        "Space".to_string()
    } else if trimmed == "ISO_Left_Tab" {
        "Tab".to_string()
    } else {
        trimmed.to_string()
    };

    let mut parts = Vec::new();
    if super_mod {
        parts.push("SUPER");
    }
    if ctrl {
        parts.push("CONTROL");
    }
    if alt {
        parts.push("ALT");
    }
    if shift {
        parts.push("SHIFT");
    }
    parts.push(&normalized_key);

    Some(parts.join(" + "))
}

fn is_non_character_key(key: gdk4::Key) -> bool {
    key.to_unicode()
        .is_none_or(|c| c.is_control() || c == ' ')
        || key.name().is_some_and(|n| n.starts_with("KP_"))
}

/// Resolves a layout-independent canonical `gdk4::Key` from `(group, level, key)`
/// keymap entries, preserving non-character/functional/media `fallback_key`s.
pub fn resolve_canonical_key_from_entries(
    entries: &[(i32, i32, gdk4::Key)],
    fallback_key: gdk4::Key,
) -> gdk4::Key {
    if is_non_character_key(fallback_key) {
        return fallback_key;
    }

    let ascii_level0 = |&&(group, level, key): &&(i32, i32, gdk4::Key)| {
        level == 0
            && group >= 0
            && key.to_unicode().is_some_and(|c| c.is_ascii_graphic())
    };

    if let Some(&(_, _, key)) = entries
        .iter()
        .filter(ascii_level0)
        .find(|&&(group, _, _)| group == 0)
    {
        return key;
    }

    if let Some(&(_, _, key)) = entries
        .iter()
        .filter(ascii_level0)
        .min_by_key(|&&(group, _, _)| group)
    {
        return key;
    }

    if let Some(&(_, _, key)) = entries
        .iter()
        .find(|&&(group, level, _)| group == 0 && level == 0)
    {
        return key;
    }

    fallback_key
}

/// Resolves a hardware `keycode` to a canonical `gdk4::Key` using `display.map_keycode`.
pub fn resolve_hardware_key(
    display: Option<&gdk4::Display>,
    keycode: u32,
    fallback_key: gdk4::Key,
) -> gdk4::Key {
    use gdk4::prelude::DisplayExtManual;

    let Some(display) = display else {
        return fallback_key;
    };
    let Some(mapped) = display.map_keycode(keycode) else {
        return fallback_key;
    };
    let entries: Vec<(i32, i32, gdk4::Key)> = mapped
        .into_iter()
        .map(|(km, key)| (km.group(), km.level(), key))
        .collect();
    resolve_canonical_key_from_entries(&entries, fallback_key)
}

pub fn gdk_event_to_hypr_combo(state: gdk4::ModifierType, key: gdk4::Key) -> Option<String> {
    if matches!(
        key,
        gdk4::Key::ISO_Next_Group
            | gdk4::Key::ISO_Prev_Group
            | gdk4::Key::ISO_First_Group
            | gdk4::Key::ISO_Last_Group
            | gdk4::Key::Mode_switch
            | gdk4::Key::ISO_Level3_Shift
            | gdk4::Key::ISO_Level5_Shift
    ) {
        return None;
    }
    let super_mod = state.contains(gdk4::ModifierType::SUPER_MASK);
    let ctrl = state.contains(gdk4::ModifierType::CONTROL_MASK);
    let alt = state.contains(gdk4::ModifierType::ALT_MASK);
    let shift = state.contains(gdk4::ModifierType::SHIFT_MASK);
    let raw_key = key.name()?;
    build_hypr_combo(super_mod, ctrl, alt, shift, raw_key.as_str())
}

pub fn fallback_bind_description(
    dispatcher: &str,
    arg: &str,
    combo: &str,
    lang: Lang,
) -> Option<&'static str> {
    let dsp_lower = dispatcher.trim().to_ascii_lowercase();
    let dsp = dsp_lower
        .strip_prefix("hl.dispatcher(")
        .and_then(|s| s.strip_suffix(')'))
        .map(str::trim)
        .unwrap_or(dsp_lower.as_str());
    let canon = canonical_combo_key(combo);

    match canon.as_str() {
        "XF86AUDIORAISEVOLUME" => {
            return Some(match lang {
                Lang::En => "Raise audio volume",
                Lang::Ru => "Увеличить громкость",
            });
        }
        "XF86AUDIOLOWERVOLUME" => {
            return Some(match lang {
                Lang::En => "Lower audio volume",
                Lang::Ru => "Уменьшить громкость",
            });
        }
        "XF86AUDIOMUTE" => {
            return Some(match lang {
                Lang::En => "Toggle audio mute",
                Lang::Ru => "Выключить / включить звук",
            });
        }
        "XF86AUDIOMICMUTE" => {
            return Some(match lang {
                Lang::En => "Toggle microphone mute",
                Lang::Ru => "Выключить / включить микрофон",
            });
        }
        "XF86MONBRIGHTNESSUP" => {
            return Some(match lang {
                Lang::En => "Increase display brightness",
                Lang::Ru => "Увеличить яркость экрана",
            });
        }
        "XF86MONBRIGHTNESSDOWN" => {
            return Some(match lang {
                Lang::En => "Decrease display brightness",
                Lang::Ru => "Уменьшить яркость экрана",
            });
        }
        "PRINT" => {
            return Some(match lang {
                Lang::En => "Capture area screenshot",
                Lang::Ru => "Скриншот области",
            });
        }
        "SHIFT+PRINT" => {
            return Some(match lang {
                Lang::En => "Capture fullscreen screenshot",
                Lang::Ru => "Скриншот всего экрана",
            });
        }
        "ALT+TAB" => {
            return Some(match lang {
                Lang::En => "Cycle to next window",
                Lang::Ru => "Следующее окно",
            });
        }
        _ => {}
    }

    match dsp {
        "close" | "killactive" => Some(match lang {
            Lang::En => "Close window",
            Lang::Ru => "Закрыть окно",
        }),
        "forcekillactive" => Some(match lang {
            Lang::En => "Force kill window",
            Lang::Ru => "Принудительно закрыть окно",
        }),
        "fullscreen" => Some(match lang {
            Lang::En => "Fullscreen",
            Lang::Ru => "На весь экран",
        }),
        "toggle_floating" | "togglefloating" => Some(match lang {
            Lang::En => "Toggle floating",
            Lang::Ru => "Плавающий режим",
        }),
        "togglesplit" | "layoutmsg" if arg.trim().eq_ignore_ascii_case("togglesplit") || dsp == "togglesplit" => {
            Some(match lang {
                Lang::En => "Toggle split",
                Lang::Ru => "Переключить разделение",
            })
        }
        "toggle_special" | "togglespecialworkspace" => Some(match lang {
            Lang::En => "Scratchpad",
            Lang::Ru => "Скрэтчпад",
        }),
        _ => None,
    }
}

fn format_bind_opts(description: &str, locked: bool, repeating: bool) -> String {
    let mut fields = Vec::new();
    if locked {
        fields.push("locked = true".to_string());
    }
    if repeating {
        fields.push("repeating = true".to_string());
    }
    if !description.is_empty() {
        fields.push(format!(
            "description = \"{}\"",
            escape_lua_string(description)
        ));
    }
    if fields.is_empty() {
        String::new()
    } else {
        format!(", {{ {} }}", fields.join(", "))
    }
}

pub fn generate_keybinds_overrides_lua(cfg: &KeybindOverridesConfig) -> String {
    if cfg.overrides.is_empty() && cfg.custom.is_empty() {
        return "-- Managed by inerium-settings (Zone C; no active keybind overrides)\n"
            .to_string();
    }

    let mut out = String::new();
    out.push_str("-- Managed by inerium-settings (Zone C; do not edit manually)\n");
    out.push_str("local ok_vars, vars = pcall(require, \"config.variables\")\n");
    out.push_str("if not ok_vars then vars = {} end\n");
    out.push_str("local launchPrefix = \"uwsm app -- \"\n");

    if !cfg.overrides.is_empty() {
        out.push('\n');
        for ovr in &cfg.overrides {
            out.push_str(&format!(
                "pcall(hl.unbind, \"{}\")\n",
                escape_lua_string(&ovr.original_combo)
            ));
            let opts = format_bind_opts(&ovr.description, ovr.locked, ovr.repeating);
            out.push_str(&format!(
                "pcall(hl.bind, \"{}\", {}{})\n",
                escape_lua_string(&ovr.new_combo),
                ovr.action_lua.trim(),
                opts
            ));
        }
    }

    if !cfg.custom.is_empty() {
        out.push('\n');
        for cust in &cfg.custom {
            let opts = format_bind_opts(&cust.description, cust.locked, cust.repeating);
            out.push_str(&format!(
                "pcall(hl.bind, \"{}\", hl.dsp.exec_cmd(\"{}\"){})\n",
                escape_lua_string(&cust.combo),
                escape_lua_string(&cust.command),
                opts
            ));
        }
    }

    out
}

pub fn load_keybinds_overrides(paths: &SetupPaths) -> KeybindOverridesConfig {
    let json_path = paths.keybinds_overrides_json_path();
    let Ok(raw) = fs::read_to_string(&json_path) else {
        return KeybindOverridesConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_keybinds_overrides(
    paths: &SetupPaths,
    cfg: &KeybindOverridesConfig,
) -> Result<(), String> {
    let json_str = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed serializing keybinds_overrides.json: {e}"))?;
    atomic_write(
        &paths.keybinds_overrides_json_path(),
        &format!("{json_str}\n"),
    )?;

    let lua = generate_keybinds_overrides_lua(cfg);
    atomic_write(&paths.keybinds_overrides_lua_path(), &lua)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parse_keybinds_lua_handles_defaults_multiline_and_skips_unsafe() {
        let sample = r#"
local mainMod = "SUPER"
local launchPrefix = "uwsm app -- "

local function digitCode(d)
    return "code:" .. (d == 0 and 19 or (9 + d))
end

-- Simple bind
hl.bind(mainMod .. " + Q", hl.dsp.window.close(), { description = "Close active window" })

-- Multiline bind with opts
hl.bind(
    "XF86AudioRaiseVolume",
    hl.dsp.exec_cmd("inerium-ctl osd volume-up"),
    {
        locked = true,
        repeating = true,
        description = "Raise audio volume"
    }
)

-- Loop with digitCode (must be skipped)
for i = 1, 9 do
    hl.bind(mainMod .. " + " .. digitCode(i), hl.dsp.focus({ workspace = i }), { description = "Switch" })
end

-- Mouse binds (must be skipped)
hl.bind(mainMod .. " + mouse:272", hl.dsp.window.drag(), { description = "Drag window" })
hl.bind(mainMod .. " + mouse_up", hl.dsp.focus({ workspace = "m+1" }), { description = "Next ws" })
hl.bind(mainMod .. " + SHIFT + mouse_down", hl.dsp.window.move({ monitor = "+1" }), { description = "Next mon" })

-- File-local zoomfunction (must be skipped)
hl.bind(mainMod .. " + Minus", function() zoomfunction(-0.3) end, { repeating = true, description = "Zoom out" })

-- Global variable reference in action
hl.bind(mainMod .. " + Return", hl.dsp.exec_cmd(launchPrefix .. TERMINAL), { description = "Launch terminal" })
"#;

        let parsed = parse_keybinds_lua(sample);
        assert_eq!(parsed.len(), 3);

        assert_eq!(parsed[0].combo, "SUPER + Q");
        assert_eq!(parsed[0].action_lua, "hl.dsp.window.close()");
        assert_eq!(parsed[0].description, "Close active window");
        assert!(!parsed[0].locked);
        assert!(!parsed[0].repeating);

        assert_eq!(parsed[1].combo, "XF86AudioRaiseVolume");
        assert_eq!(
            parsed[1].action_lua,
            "hl.dsp.exec_cmd(\"inerium-ctl osd volume-up\")"
        );
        assert_eq!(parsed[1].description, "Raise audio volume");
        assert!(parsed[1].locked);
        assert!(parsed[1].repeating);

        assert_eq!(parsed[2].combo, "SUPER + Return");
        assert_eq!(
            parsed[2].action_lua,
            "hl.dsp.exec_cmd(launchPrefix .. TERMINAL)"
        );
    }

    #[test]
    fn canonical_combo_key_normalizes_case_spacing_and_aliases() {
        assert_eq!(canonical_combo_key("SUPER + Q"), "SUPER+Q");
        assert_eq!(canonical_combo_key("Super + q"), "SUPER+Q");
        assert_eq!(
            canonical_combo_key("Ctrl+Shift+Escape"),
            "CONTROL+SHIFT+ESCAPE"
        );
        assert_eq!(
            canonical_combo_key("win + alt + shift + space"),
            "SUPER+ALT+SHIFT+SPACE"
        );
        assert_eq!(
            canonical_combo_key("Shift + Meta + k"),
            "SUPER+SHIFT+K"
        );
    }

    #[test]
    fn build_hypr_combo_rejects_standalone_modifiers_and_normalizes_keys() {
        assert_eq!(build_hypr_combo(true, false, false, false, "Super_L"), None);
        assert_eq!(build_hypr_combo(false, true, false, false, "Control_R"), None);
        assert_eq!(build_hypr_combo(false, false, true, false, "Alt_L"), None);
        assert_eq!(build_hypr_combo(false, false, false, true, "Shift_L"), None);
        assert_eq!(
            build_hypr_combo(false, false, false, false, "ISO_Level3_Shift"),
            None
        );
        assert_eq!(build_hypr_combo(true, false, false, false, "Caps_Lock"), None);
        assert_eq!(build_hypr_combo(true, false, false, false, ""), None);

        assert_eq!(
            build_hypr_combo(true, false, false, true, "k").as_deref(),
            Some("SUPER + SHIFT + K")
        );
        assert_eq!(
            build_hypr_combo(true, false, false, false, "space").as_deref(),
            Some("SUPER + Space")
        );
        assert_eq!(
            build_hypr_combo(false, false, false, false, "XF86AudioRaiseVolume").as_deref(),
            Some("XF86AudioRaiseVolume")
        );
        assert_eq!(
            build_hypr_combo(true, true, false, false, "Return").as_deref(),
            Some("SUPER + CONTROL + Return")
        );
    }

    #[test]
    fn generate_keybinds_overrides_lua_handles_empty_overrides_custom_and_escaping() {
        let empty = KeybindOverridesConfig::default();
        let empty_lua = generate_keybinds_overrides_lua(&empty);
        assert!(empty_lua.contains("no active keybind overrides"));
        assert!(!empty_lua.contains("hl.bind"));

        let cfg = KeybindOverridesConfig {
            overrides: vec![KeybindOverride {
                original_combo: "SUPER + Q".to_string(),
                new_combo: "SUPER + W".to_string(),
                action_lua: "hl.dsp.window.close()".to_string(),
                description: "Close \"active\" window".to_string(),
                locked: true,
                repeating: false,
            }],
            custom: vec![CustomKeybind {
                id: "c1".to_string(),
                combo: "SUPER + SHIFT + K".to_string(),
                command: "notify-send \"hi\"\nline2\\path".to_string(),
                description: "Test\tcustom".to_string(),
                locked: false,
                repeating: true,
            }],
        };

        let lua = generate_keybinds_overrides_lua(&cfg);
        assert!(lua.contains("local ok_vars, vars = pcall(require, \"config.variables\")"));
        assert!(lua.contains("local launchPrefix = \"uwsm app -- \""));
        assert!(lua.contains("pcall(hl.unbind, \"SUPER + Q\")"));
        assert!(lua.contains(
            "pcall(hl.bind, \"SUPER + W\", hl.dsp.window.close(), { locked = true, description = \"Close \\\"active\\\" window\" })"
        ));
        assert!(lua.contains(
            "pcall(hl.bind, \"SUPER + SHIFT + K\", hl.dsp.exec_cmd(\"notify-send \\\"hi\\\"\\nline2\\\\path\"), { repeating = true, description = \"Test\\tcustom\" })"
        ));
    }

    #[test]
    fn save_and_load_keybinds_overrides_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "inerium_keybinds_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let paths = SetupPaths {
            home: PathBuf::from(&dir),
            config_home: dir.join("config"),
            state_home: dir.join("state"),
        };

        let cfg = KeybindOverridesConfig {
            overrides: vec![KeybindOverride {
                original_combo: "SUPER + Q".to_string(),
                new_combo: "SUPER + X".to_string(),
                action_lua: "hl.dsp.window.close()".to_string(),
                description: "Close".to_string(),
                locked: false,
                repeating: false,
            }],
            custom: vec![CustomKeybind {
                id: "1".to_string(),
                combo: "SUPER + F12".to_string(),
                command: "kitty".to_string(),
                description: "Terminal".to_string(),
                locked: true,
                repeating: false,
            }],
        };

        save_keybinds_overrides(&paths, &cfg).unwrap();
        let loaded = load_keybinds_overrides(&paths);
        assert_eq!(loaded, cfg);

        let lua_written = fs::read_to_string(paths.keybinds_overrides_lua_path()).unwrap();
        assert!(lua_written.contains("pcall(hl.unbind, \"SUPER + Q\")"));
        assert!(lua_written.contains("pcall(hl.bind, \"SUPER + F12\", hl.dsp.exec_cmd(\"kitty\")"));

        // Saving empty config resets Lua to clean comment
        save_keybinds_overrides(&paths, &KeybindOverridesConfig::default()).unwrap();
        let empty_lua = fs::read_to_string(paths.keybinds_overrides_lua_path()).unwrap();
        assert!(!empty_lua.contains("hl.bind"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_keybinds_lua_handles_trailing_commas_in_multiline_calls_and_tables() {
        let sample = r#"
local mainMod = "SUPER"
hl.bind(
    mainMod .. " + K",
    hl.dsp.exec_cmd("kitty"),
    {
        locked = true,
        description = "Launch kitty",
    },
)
"#;
        let parsed = parse_keybinds_lua(sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].combo, "SUPER + K");
        assert_eq!(parsed[0].action_lua, "hl.dsp.exec_cmd(\"kitty\")");
        assert_eq!(parsed[0].description, "Launch kitty");
        assert!(parsed[0].locked);
        assert!(!parsed[0].repeating);
    }

    #[test]
    fn fallback_bind_description_unwraps_hl_dispatcher() {
        assert_eq!(
            fallback_bind_description("HL.Dispatcher(close)", "", "SUPER + Q", Lang::En),
            Some("Close window")
        );
        assert_eq!(
            fallback_bind_description("HL.Dispatcher(close)", "", "SUPER + Q", Lang::Ru),
            Some("Закрыть окно")
        );
        assert_eq!(
            fallback_bind_description("HL.Dispatcher(fullscreen)", "", "SUPER + F", Lang::En),
            Some("Fullscreen")
        );
        assert_eq!(
            fallback_bind_description("HL.Dispatcher(fullscreen)", "", "SUPER + F", Lang::Ru),
            Some("На весь экран")
        );
    }

    #[test]
    fn resolve_canonical_key_handles_en_ru_and_ru_en_layouts() {
        let entries_en_ru = [
            (0, 0, gdk4::Key::m),
            (0, 1, gdk4::Key::M),
            (1, 0, gdk4::Key::Cyrillic_softsign),
            (1, 1, gdk4::Key::Cyrillic_SOFTSIGN),
        ];
        let resolved = resolve_canonical_key_from_entries(&entries_en_ru, gdk4::Key::Cyrillic_softsign);
        assert_eq!(resolved, gdk4::Key::m);
        assert_eq!(
            gdk_event_to_hypr_combo(gdk4::ModifierType::SUPER_MASK, resolved).as_deref(),
            Some("SUPER + M")
        );
        assert_eq!(
            gdk_event_to_hypr_combo(
                gdk4::ModifierType::SUPER_MASK | gdk4::ModifierType::SHIFT_MASK,
                resolved
            )
            .as_deref(),
            Some("SUPER + SHIFT + M")
        );

        let entries_ru_en = [
            (0, 0, gdk4::Key::Cyrillic_softsign),
            (0, 1, gdk4::Key::Cyrillic_SOFTSIGN),
            (1, 0, gdk4::Key::m),
            (1, 1, gdk4::Key::M),
        ];
        let resolved_ru_first =
            resolve_canonical_key_from_entries(&entries_ru_en, gdk4::Key::Cyrillic_softsign);
        assert_eq!(resolved_ru_first, gdk4::Key::m);
    }

    #[test]
    fn resolve_canonical_key_maps_cyrillic_punctuation_to_ascii_keysym() {
        let entries = [
            (0, 0, gdk4::Key::bracketleft),
            (0, 1, gdk4::Key::braceleft),
            (1, 0, gdk4::Key::Cyrillic_ha),
            (1, 1, gdk4::Key::Cyrillic_HA),
        ];
        let resolved = resolve_canonical_key_from_entries(&entries, gdk4::Key::Cyrillic_ha);
        assert_eq!(resolved, gdk4::Key::bracketleft);
        assert_eq!(
            gdk_event_to_hypr_combo(gdk4::ModifierType::SUPER_MASK, resolved).as_deref(),
            Some("SUPER + bracketleft")
        );
    }

    #[test]
    fn resolve_canonical_key_preserves_non_character_and_media_keys() {
        let entries = [(0, 0, gdk4::Key::m), (1, 0, gdk4::Key::Cyrillic_softsign)];
        for special in [
            gdk4::Key::Return,
            gdk4::Key::Escape,
            gdk4::Key::F1,
            gdk4::Key::AudioRaiseVolume,
        ] {
            assert_eq!(resolve_canonical_key_from_entries(&entries, special), special);
        }
    }

    #[test]
    fn gdk_event_to_hypr_combo_ignores_layout_switch_keys() {
        for key in [
            gdk4::Key::ISO_Next_Group,
            gdk4::Key::ISO_Prev_Group,
            gdk4::Key::ISO_First_Group,
            gdk4::Key::ISO_Last_Group,
            gdk4::Key::Mode_switch,
            gdk4::Key::ISO_Level3_Shift,
        ] {
            assert_eq!(
                gdk_event_to_hypr_combo(gdk4::ModifierType::ALT_MASK, key),
                None
            );
        }
    }
}
