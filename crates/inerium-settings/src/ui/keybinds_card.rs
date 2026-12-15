#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::process::Command;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{
    AlertDialog, Align, Box, Button, Entry, EventControllerKey, Label, Orientation, PolicyType,
    PropagationPhase, ScrolledWindow, SearchEntry, Switch, Window, gdk, gio, glib,
};
use serde::Deserialize;

use crate::i18n::{Lang, tr};
use crate::model::{
    CustomKeybind, KeybindOverride, KeybindOverridesConfig, ParsedDefaultBind, SetupPaths,
    canonical_combo_key, fallback_bind_description, gdk_event_to_hypr_combo,
    load_keybinds_overrides, parse_keybinds_lua, resolve_hardware_key, save_keybinds_overrides,
};
use crate::system::hyprctl_reload;
use crate::ui::StatusCallback;

type ReloadSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

#[derive(Clone)]
struct KeybindsCtx {
    paths: SetupPaths,
    overrides: Rc<RefCell<KeybindOverridesConfig>>,
    defaults: Rc<RefCell<Vec<ParsedDefaultBind>>>,
    binds: Rc<RefCell<Vec<DisplayBind>>>,
    reload: ReloadSlot,
    status_cb: StatusCallback,
    lang: Lang,
}

impl KeybindsCtx {
    fn trigger_reload(&self) {
        if let Some(cb) = self.reload.borrow().as_ref() {
            cb();
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HyprBind {
    pub modmask: u32,
    pub key: String,
    pub keycode: i32,
    pub mouse: bool,
    pub submap: String,
    pub description: String,
    pub dispatcher: String,
    pub arg: String,
    pub locked: bool,
    pub repeat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindSource {
    Default {
        original_combo: String,
        action_lua: String,
        modified: bool,
    },
    Custom {
        id: String,
        command: String,
    },
    ReadOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayBind {
    pub display_combo: String,
    pub hypr_combo: String,
    pub canonical_combo: String,
    pub description: String,
    pub action_detail: String,
    pub submap: String,
    pub locked: bool,
    pub repeating: bool,
    pub source: BindSource,
}

pub struct BindDescInput<'a> {
    pub override_or_custom: Option<&'a str>,
    pub live: Option<&'a str>,
    pub default: Option<&'a str>,
    pub dispatcher: &'a str,
    pub arg: &'a str,
    pub combo: &'a str,
    pub fallback_action: &'a str,
}

pub struct DefaultOverrideEdit<'a> {
    pub original_combo: &'a str,
    pub default_desc: &'a str,
    pub new_combo: &'a str,
    pub new_desc: &'a str,
    pub action_lua: &'a str,
    pub locked: bool,
    pub repeating: bool,
}

pub struct CustomBindEdit<'a> {
    pub existing_id: Option<&'a str>,
    pub combo: &'a str,
    pub command: &'a str,
    pub description: &'a str,
    pub locked: bool,
    pub repeating: bool,
}

struct LoadedKeybindsPayload {
    live_error: Option<String>,
    overrides_cfg: KeybindOverridesConfig,
    parsed_defaults: Vec<ParsedDefaultBind>,
    display_binds: Vec<DisplayBind>,
}

fn make_display_bind(
    display_combo: String,
    hypr_combo: String,
    description: String,
    action_detail: String,
    locked: bool,
    repeating: bool,
    source: BindSource,
) -> DisplayBind {
    let canonical_combo = canonical_combo_key(&hypr_combo);
    DisplayBind {
        display_combo,
        hypr_combo,
        canonical_combo,
        description,
        action_detail,
        submap: String::new(),
        locked,
        repeating,
        source,
    }
}

fn normalize_key_name(raw_key: &str, keycode: i32) -> String {
    let key = if raw_key.is_empty() && keycode > 0 {
        format!("code:{keycode}")
    } else {
        raw_key.to_string()
    };

    if let Some(code_str) = key.strip_prefix("code:")
        && let Ok(code) = code_str.parse::<i32>()
    {
        return match code {
            10..=18 => (code - 9).to_string(),
            19 => "0".to_string(),
            82 => "KP -".to_string(),
            86 => "KP +".to_string(),
            _ => key,
        };
    }

    match key.as_str() {
        "mouse:272" => "LMB".to_string(),
        "mouse:273" => "RMB".to_string(),
        "mouse_up" => "Wheel Up".to_string(),
        "mouse_down" => "Wheel Down".to_string(),
        _ => key,
    }
}

pub fn format_bind_combo(bind: &HyprBind) -> String {
    let mut parts: Vec<String> = Vec::new();
    if (bind.modmask & 64) != 0 {
        parts.push("Super".to_string());
    }
    if (bind.modmask & 4) != 0 {
        parts.push("Ctrl".to_string());
    }
    if (bind.modmask & 8) != 0 {
        parts.push("Alt".to_string());
    }
    if (bind.modmask & 1) != 0 {
        parts.push("Shift".to_string());
    }

    let key = normalize_key_name(&bind.key, bind.keycode);
    if !key.is_empty() {
        parts.push(key);
    }

    parts.join(" + ")
}

pub fn format_combo_display(raw: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for seg in raw.split('+') {
        let token = seg.trim();
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_uppercase().as_str() {
            "SUPER" | "WIN" | "META" | "MOD4" => parts.push("Super".to_string()),
            "CONTROL" | "CTRL" => parts.push("Ctrl".to_string()),
            "ALT" | "MOD1" => parts.push("Alt".to_string()),
            "SHIFT" => parts.push("Shift".to_string()),
            _ => parts.push(normalize_key_name(token, 0)),
        }
    }
    parts.join(" + ")
}

pub fn format_bind_action(bind: &HyprBind) -> String {
    let desc = bind.description.trim();
    if !desc.is_empty() {
        return desc.to_string();
    }

    let is_hl_lua_dsp = bind.dispatcher.starts_with("HL.Dispatcher(");
    let disp_name = if is_hl_lua_dsp {
        bind.dispatcher
            .strip_prefix("HL.Dispatcher(")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(&bind.dispatcher)
    } else {
        bind.dispatcher.as_str()
    };

    let arg = bind.arg.trim();
    let is_bare_lua_ref =
        is_hl_lua_dsp && !arg.is_empty() && arg.chars().all(|c| c.is_ascii_digit());
    if !arg.is_empty() && !is_bare_lua_ref {
        format!("{disp_name} {arg}")
    } else {
        disp_name.to_string()
    }
}

pub fn resolve_bind_description(input: BindDescInput<'_>, lang: Lang) -> String {
    for candidate in [input.override_or_custom, input.live, input.default] {
        if let Some(d) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            return d.to_string();
        }
    }
    if let Some(d) = fallback_bind_description(input.dispatcher, input.arg, input.combo, lang) {
        return d.to_string();
    }
    input.fallback_action.trim().to_string()
}

pub fn merge_keybinds_data(
    live_binds: Option<&[HyprBind]>,
    parsed_defaults: &[ParsedDefaultBind],
    cfg: &KeybindOverridesConfig,
    lang: Lang,
) -> Vec<DisplayBind> {
    let defaults_by_canon: HashMap<String, &ParsedDefaultBind> = parsed_defaults
        .iter()
        .map(|d| (canonical_combo_key(&d.combo), d))
        .collect();

    let overrides_by_orig: HashMap<String, &KeybindOverride> = cfg
        .overrides
        .iter()
        .map(|o| (canonical_combo_key(&o.original_combo), o))
        .collect();
    let overrides_by_new: HashMap<String, &KeybindOverride> = cfg
        .overrides
        .iter()
        .map(|o| (canonical_combo_key(&o.new_combo), o))
        .collect();
    let customs_by_canon: HashMap<String, &CustomKeybind> = cfg
        .custom
        .iter()
        .map(|c| (canonical_combo_key(&c.combo), c))
        .collect();

    let mut out = Vec::new();
    let mut seen_canons: HashSet<String> = HashSet::new();
    let mut seen_override_origs: HashSet<String> = HashSet::new();
    let mut seen_custom_ids: HashSet<String> = HashSet::new();

    if let Some(live) = live_binds {
        for bind in live {
            let display_combo = format_bind_combo(bind);
            let canon = canonical_combo_key(&display_combo);
            let submap = bind.submap.trim().to_string();
            let raw_action = format_bind_action(bind);
            let live_action_detail = format!("{} {}", bind.dispatcher, bind.arg).trim().to_string();

            if !submap.is_empty() {
                let desc = resolve_bind_description(
                    BindDescInput {
                        override_or_custom: None,
                        live: Some(&bind.description),
                        default: None,
                        dispatcher: &bind.dispatcher,
                        arg: &bind.arg,
                        combo: &display_combo,
                        fallback_action: &raw_action,
                    },
                    lang,
                );
                let mut item = make_display_bind(
                    display_combo.clone(),
                    display_combo,
                    desc,
                    live_action_detail,
                    bind.locked,
                    bind.repeat,
                    BindSource::ReadOnly,
                );
                item.submap = submap;
                out.push(item);
                continue;
            }

            if let Some(cust) = customs_by_canon.get(&canon)
                && !seen_custom_ids.contains(&cust.id)
            {
                seen_custom_ids.insert(cust.id.clone());
                seen_canons.insert(canon);
                let desc = resolve_bind_description(
                    BindDescInput {
                        override_or_custom: Some(&cust.description),
                        live: Some(&bind.description),
                        default: None,
                        dispatcher: &bind.dispatcher,
                        arg: &bind.arg,
                        combo: &cust.combo,
                        fallback_action: &cust.command,
                    },
                    lang,
                );
                out.push(make_display_bind(
                    format_combo_display(&cust.combo),
                    cust.combo.clone(),
                    desc,
                    cust.command.clone(),
                    cust.locked || bind.locked,
                    cust.repeating || bind.repeat,
                    BindSource::Custom {
                        id: cust.id.clone(),
                        command: cust.command.clone(),
                    },
                ));
                continue;
            }

            if let Some(ovr) = overrides_by_new.get(&canon) {
                let orig_canon = canonical_combo_key(&ovr.original_combo);
                if !seen_override_origs.contains(&orig_canon) {
                    let default_desc = defaults_by_canon.get(&orig_canon).map(|d| d.description.as_str());
                    seen_override_origs.insert(orig_canon);
                    seen_canons.insert(canon);
                    let desc = resolve_bind_description(
                        BindDescInput {
                            override_or_custom: Some(&ovr.description),
                            live: Some(&bind.description),
                            default: default_desc,
                            dispatcher: &bind.dispatcher,
                            arg: &bind.arg,
                            combo: &ovr.new_combo,
                            fallback_action: &raw_action,
                        },
                        lang,
                    );
                    out.push(make_display_bind(
                        format_combo_display(&ovr.new_combo),
                        ovr.new_combo.clone(),
                        desc,
                        ovr.action_lua.clone(),
                        ovr.locked || bind.locked,
                        ovr.repeating || bind.repeat,
                        BindSource::Default {
                            original_combo: ovr.original_combo.clone(),
                            action_lua: ovr.action_lua.clone(),
                            modified: true,
                        },
                    ));
                    continue;
                }
            }

            // Skip stale original_combo if an active override moved it to a different combo
            if let Some(ovr) = overrides_by_orig.get(&canon)
                && canonical_combo_key(&ovr.new_combo) != canon
            {
                continue;
            }

            if let Some(def) = defaults_by_canon.get(&canon)
                && !seen_canons.contains(&canon)
            {
                seen_canons.insert(canon);
                let desc = resolve_bind_description(
                    BindDescInput {
                        override_or_custom: None,
                        live: Some(&bind.description),
                        default: Some(&def.description),
                        dispatcher: &bind.dispatcher,
                        arg: &bind.arg,
                        combo: &def.combo,
                        fallback_action: &raw_action,
                    },
                    lang,
                );
                out.push(make_display_bind(
                    display_combo,
                    def.combo.clone(),
                    desc,
                    def.action_lua.clone(),
                    bind.locked || def.locked,
                    bind.repeat || def.repeating,
                    BindSource::Default {
                        original_combo: def.combo.clone(),
                        action_lua: def.action_lua.clone(),
                        modified: false,
                    },
                ));
                continue;
            }

            seen_canons.insert(canon);
            let desc = resolve_bind_description(
                BindDescInput {
                    override_or_custom: None,
                    live: Some(&bind.description),
                    default: None,
                    dispatcher: &bind.dispatcher,
                    arg: &bind.arg,
                    combo: &display_combo,
                    fallback_action: &raw_action,
                },
                lang,
            );
            out.push(make_display_bind(
                display_combo.clone(),
                display_combo,
                desc,
                live_action_detail,
                bind.locked,
                bind.repeat,
                BindSource::ReadOnly,
            ));
        }
    } else {
        for def in parsed_defaults {
            let canon = canonical_combo_key(&def.combo);
            if overrides_by_orig.contains_key(&canon) || !seen_canons.insert(canon) {
                continue;
            }
            let desc = resolve_bind_description(
                BindDescInput {
                    override_or_custom: None,
                    live: None,
                    default: Some(&def.description),
                    dispatcher: "",
                    arg: "",
                    combo: &def.combo,
                    fallback_action: &def.action_lua,
                },
                lang,
            );
            out.push(make_display_bind(
                format_combo_display(&def.combo),
                def.combo.clone(),
                desc,
                def.action_lua.clone(),
                def.locked,
                def.repeating,
                BindSource::Default {
                    original_combo: def.combo.clone(),
                    action_lua: def.action_lua.clone(),
                    modified: false,
                },
            ));
        }
    }

    for ovr in &cfg.overrides {
        let orig_canon = canonical_combo_key(&ovr.original_combo);
        let new_canon = canonical_combo_key(&ovr.new_combo);
        if seen_override_origs.contains(&orig_canon) || seen_canons.contains(&new_canon) {
            continue;
        }
        seen_override_origs.insert(orig_canon.clone());
        seen_canons.insert(new_canon);

        let default_desc = defaults_by_canon.get(&orig_canon).map(|d| d.description.as_str());
        let desc = resolve_bind_description(
            BindDescInput {
                override_or_custom: Some(&ovr.description),
                live: None,
                default: default_desc,
                dispatcher: "",
                arg: "",
                combo: &ovr.new_combo,
                fallback_action: &ovr.action_lua,
            },
            lang,
        );
        out.push(make_display_bind(
            format_combo_display(&ovr.new_combo),
            ovr.new_combo.clone(),
            desc,
            ovr.action_lua.clone(),
            ovr.locked,
            ovr.repeating,
            BindSource::Default {
                original_combo: ovr.original_combo.clone(),
                action_lua: ovr.action_lua.clone(),
                modified: true,
            },
        ));
    }

    for cust in &cfg.custom {
        let canon = canonical_combo_key(&cust.combo);
        if seen_custom_ids.contains(&cust.id) || seen_canons.contains(&canon) {
            continue;
        }
        seen_custom_ids.insert(cust.id.clone());
        seen_canons.insert(canon);

        let desc = resolve_bind_description(
            BindDescInput {
                override_or_custom: Some(&cust.description),
                live: None,
                default: None,
                dispatcher: "",
                arg: "",
                combo: &cust.combo,
                fallback_action: &cust.command,
            },
            lang,
        );
        out.push(make_display_bind(
            format_combo_display(&cust.combo),
            cust.combo.clone(),
            desc,
            cust.command.clone(),
            cust.locked,
            cust.repeating,
            BindSource::Custom {
                id: cust.id.clone(),
                command: cust.command.clone(),
            },
        ));
    }

    out
}

pub fn filter_display_binds<'a>(binds: &'a [DisplayBind], query: &str) -> Vec<&'a DisplayBind> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .collect();
    if words.is_empty() {
        return binds.iter().collect();
    }

    binds
        .iter()
        .filter(|bind| {
            let display_combo = bind.display_combo.to_lowercase();
            let hypr_combo = bind.hypr_combo.to_lowercase();
            let description = bind.description.to_lowercase();
            let action = bind.action_detail.to_lowercase();
            let submap = bind.submap.to_lowercase();
            let tags = match &bind.source {
                BindSource::Custom { .. } => "custom свой",
                BindSource::Default { modified: true, .. } => "modified изменён изменен",
                BindSource::Default {
                    modified: false, ..
                }
                | BindSource::ReadOnly => "",
            };
            let locked_tag = if bind.locked { "locked" } else { "" };

            words.iter().all(|w| {
                display_combo.contains(w)
                    || hypr_combo.contains(w)
                    || description.contains(w)
                    || action.contains(w)
                    || submap.contains(w)
                    || tags.contains(w.as_str())
                    || locked_tag.contains(w.as_str())
            })
        })
        .collect()
}

pub fn find_combo_conflict(
    binds: &[DisplayBind],
    candidate_combo: &str,
    self_canonical_combo: Option<&str>,
) -> Option<String> {
    let cand = canonical_combo_key(candidate_combo);
    if cand.is_empty() {
        return None;
    }

    for bind in binds {
        if !bind.submap.trim().is_empty() {
            continue;
        }
        if bind.canonical_combo == cand && self_canonical_combo != Some(cand.as_str()) {
            let label = if !bind.description.trim().is_empty() {
                bind.description.trim()
            } else if !bind.action_detail.trim().is_empty() {
                bind.action_detail.trim()
            } else {
                bind.display_combo.trim()
            };
            return Some(label.to_string());
        }
    }

    None
}

pub fn apply_default_override(cfg: &mut KeybindOverridesConfig, edit: &DefaultOverrideEdit<'_>) {
    let orig_canon = canonical_combo_key(edit.original_combo);
    let new_canon = canonical_combo_key(edit.new_combo);
    let trimmed_desc = edit.new_desc.trim();
    let trimmed_default_desc = edit.default_desc.trim();

    cfg.overrides
        .retain(|o| canonical_combo_key(&o.original_combo) != orig_canon);

    if new_canon == orig_canon
        && (trimmed_desc.is_empty() || trimmed_desc == trimmed_default_desc)
    {
        return;
    }

    let final_desc = if trimmed_desc.is_empty() {
        trimmed_default_desc.to_string()
    } else {
        trimmed_desc.to_string()
    };

    cfg.overrides.push(KeybindOverride {
        original_combo: edit.original_combo.to_string(),
        new_combo: edit.new_combo.trim().to_string(),
        action_lua: edit.action_lua.to_string(),
        description: final_desc,
        locked: edit.locked,
        repeating: edit.repeating,
    });
}

pub fn upsert_custom_bind(cfg: &mut KeybindOverridesConfig, edit: &CustomBindEdit<'_>) {
    let clean_combo = edit.combo.trim().to_string();
    let clean_cmd = edit.command.trim().to_string();
    let clean_desc = edit.description.trim().to_string();

    if let Some(id) = edit.existing_id
        && let Some(slot) = cfg.custom.iter_mut().find(|c| c.id == id)
    {
        slot.combo = clean_combo;
        slot.command = clean_cmd;
        slot.description = clean_desc;
        slot.locked = edit.locked;
        slot.repeating = edit.repeating;
        return;
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut id = format!("custom-{ts}");
    let mut suffix = 1usize;
    while cfg.custom.iter().any(|c| c.id == id) {
        id = format!("custom-{ts}-{suffix}");
        suffix = suffix.saturating_add(1);
    }

    cfg.custom.push(CustomKeybind {
        id,
        combo: clean_combo,
        command: clean_cmd,
        description: clean_desc,
        locked: edit.locked,
        repeating: edit.repeating,
    });
}

fn load_binds_bg() -> Result<Vec<HyprBind>, String> {
    if let Ok(binds) = inerium_tools::ipc::hyprland::query_json::<Vec<HyprBind>>("binds") {
        return Ok(binds);
    }

    let output = Command::new("hyprctl")
        .args(["-j", "binds"])
        .output()
        .map_err(|e| format!("Failed to run hyprctl -j binds: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("hyprctl -j binds failed: {}", stderr.trim()));
    }

    serde_json::from_slice::<Vec<HyprBind>>(&output.stdout)
        .map_err(|e| format!("Failed to parse Hyprland binds JSON: {e}"))
}

fn load_all_keybinds_bg(paths: &SetupPaths, lang: Lang) -> LoadedKeybindsPayload {
    let (live_binds, live_error) = match load_binds_bg() {
        Ok(b) => (Some(b), None),
        Err(e) => (None, Some(e)),
    };

    let parsed_defaults = fs::read_to_string(paths.keybinds_lua_path())
        .map(|raw| parse_keybinds_lua(&raw))
        .unwrap_or_default();

    let overrides_cfg = load_keybinds_overrides(paths);
    let display_binds = merge_keybinds_data(
        live_binds.as_deref(),
        &parsed_defaults,
        &overrides_cfg,
        lang,
    );

    LoadedKeybindsPayload {
        live_error,
        overrides_cfg,
        parsed_defaults,
        display_binds,
    }
}

fn open_file_bg(path: &std::path::Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }
    if Command::new("gio").arg("open").arg(path).spawn().is_ok() {
        return Ok(());
    }
    Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))
}

fn clear_box_children(container: &Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn make_row_action_btn(icon: &str, tooltip: &str, danger: bool) -> Button {
    let btn = Button::with_label(icon);
    btn.add_css_class("flat-btn");
    btn.add_css_class("kbd-action-btn");
    if danger {
        btn.add_css_class("btn-danger");
    }
    btn.set_valign(Align::Center);
    btn.set_tooltip_text(Some(tooltip));
    btn
}

fn set_recording_ui(btn: &Button, active: bool, lang: Lang) {
    if active {
        crate::ui::set_icon_button(
            btn,
            "󰌌",
            tr(
                lang,
                "Press keys… (Esc to cancel)",
                "Нажмите клавиши… (Esc — отмена)",
            ),
        );
        btn.add_css_class("kbd-capture-recording");
    } else {
        crate::ui::set_icon_button(btn, "󰌌", tr(lang, "Record shortcut", "Записать комбинацию"));
        btn.remove_css_class("kbd-capture-recording");
    }
}

fn persist_cfg_change(
    ctx: KeybindsCtx,
    next_cfg: KeybindOverridesConfig,
    success_msg: &'static str,
    on_done: impl FnOnce(bool) + 'static,
) {
    glib::MainContext::default().spawn_local(async move {
        let paths_bg = ctx.paths.clone();
        let cfg_bg = next_cfg.clone();
        let res = gio::spawn_blocking(move || -> Result<Result<(), String>, String> {
            save_keybinds_overrides(&paths_bg, &cfg_bg)?;
            Ok(hyprctl_reload())
        })
        .await;

        match res {
            Ok(Ok(reload_res)) => {
                *ctx.overrides.borrow_mut() = next_cfg;
                ctx.trigger_reload();
                match reload_res {
                    Ok(()) => ctx.status_cb.ok(success_msg),
                    Err(e) => {
                        let msg = match ctx.lang {
                            Lang::En => format!("Saved, but Hyprland reload failed: {e}"),
                            Lang::Ru => {
                                format!("Сохранено, но ошибка перезагрузки Hyprland: {e}")
                            }
                        };
                        ctx.status_cb.warn(&msg);
                    }
                }
                on_done(true);
            }
            Ok(Err(save_err)) => {
                ctx.status_cb.error(&save_err);
                on_done(false);
            }
            Err(_) => {
                ctx.status_cb.error(tr(
                    ctx.lang,
                    "Background save task failed",
                    "Ошибка фонового сохранения",
                ));
                on_done(false);
            }
        }
    });
}

#[derive(Clone)]
enum ModalMode {
    EditDefault {
        original_combo: String,
        current_combo: String,
        action_lua: String,
        default_desc: String,
        initial_desc: String,
        locked: bool,
        repeating: bool,
    },
    CreateCustom,
    EditCustom {
        id: String,
        current_combo: String,
        command: String,
        description: String,
        locked: bool,
        repeating: bool,
    },
}

fn open_keybind_modal(parent_anchor: &Box, mode: ModalMode, ctx: &KeybindsCtx) {
    let lang = ctx.lang;
    let is_custom = matches!(
        mode,
        ModalMode::CreateCustom | ModalMode::EditCustom { .. }
    );
    let title = match &mode {
        ModalMode::EditDefault { .. } => tr(lang, "Edit Keybind", "Редактировать комбинацию"),
        ModalMode::CreateCustom => tr(lang, "Add Custom Keybind", "Добавить свой хоткей"),
        ModalMode::EditCustom { .. } => tr(lang, "Edit Custom Keybind", "Редактировать свой хоткей"),
    };

    let win = Window::builder()
        .title(title)
        .modal(true)
        .default_width(460)
        .resizable(false)
        .css_classes(["setup-window"])
        .build();

    if let Some(parent_win) = parent_anchor.root().and_downcast::<Window>() {
        win.set_transient_for(Some(&parent_win));
    }

    let shell = Box::new(Orientation::Vertical, 10);
    shell.add_css_class("setup-shell");
    shell.set_margin_top(6);
    shell.set_margin_bottom(6);
    shell.set_margin_start(6);
    shell.set_margin_end(6);

    let card = Box::new(Orientation::Vertical, 12);
    card.add_css_class("setup-card");

    let heading = Label::new(Some(title));
    heading.add_css_class("card-title");
    heading.set_xalign(0.0);
    card.append(&heading);

    let initial_combo = match &mode {
        ModalMode::EditDefault { current_combo, .. } => current_combo.clone(),
        ModalMode::CreateCustom => String::new(),
        ModalMode::EditCustom { current_combo, .. } => current_combo.clone(),
    };
    let self_canon = (!initial_combo.trim().is_empty()).then(|| canonical_combo_key(&initial_combo));
    let captured_combo: Rc<RefCell<String>> = Rc::new(RefCell::new(initial_combo.clone()));
    let recording: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    // Shortcut capture
    let shortcut_lbl = Label::new(Some(tr(lang, "Shortcut", "Комбинация клавиш")));
    shortcut_lbl.add_css_class("section-label");
    shortcut_lbl.set_xalign(0.0);
    card.append(&shortcut_lbl);

    let capture_row = Box::new(Orientation::Horizontal, 8);
    capture_row.set_valign(Align::Center);

    let pill_text = if initial_combo.trim().is_empty() {
        tr(lang, "Not set", "Не задано").to_string()
    } else {
        format_combo_display(&initial_combo)
    };
    let combo_pill = Label::new(Some(&pill_text));
    combo_pill.add_css_class("kbd-pill");
    combo_pill.set_valign(Align::Center);
    combo_pill.set_hexpand(true);
    combo_pill.set_xalign(0.0);
    capture_row.append(&combo_pill);

    let record_btn = crate::ui::icon_button("󰌌", tr(lang, "Record shortcut", "Записать комбинацию"));
    record_btn.add_css_class("btn-secondary");
    capture_row.append(&record_btn);
    card.append(&capture_row);

    let conflict_lbl = Label::new(None);
    conflict_lbl.add_css_class("kbd-conflict-warn");
    conflict_lbl.set_xalign(0.0);
    conflict_lbl.set_wrap(true);
    conflict_lbl.set_visible(false);
    card.append(&conflict_lbl);

    // Description
    let desc_lbl = Label::new(Some(tr(lang, "Description", "Описание")));
    desc_lbl.add_css_class("section-label");
    desc_lbl.set_xalign(0.0);
    card.append(&desc_lbl);

    let desc_entry = Entry::new();
    desc_entry.add_css_class("setup-entry");
    match &mode {
        ModalMode::EditDefault { initial_desc, .. } => {
            desc_entry.set_text(initial_desc);
            desc_entry.set_placeholder_text(Some(tr(
                lang,
                "Label shown in keybinds list",
                "Подпись в списке хоткеев",
            )));
        }
        ModalMode::CreateCustom => {
            desc_entry.set_placeholder_text(Some(tr(
                lang,
                "Label shown in keybinds list (e.g. Open Firefox)",
                "Подпись в списке хоткеев (например, Открыть Firefox)",
            )));
        }
        ModalMode::EditCustom { description, .. } => {
            desc_entry.set_text(description);
            desc_entry.set_placeholder_text(Some(tr(
                lang,
                "Label shown in keybinds list (e.g. Open Firefox)",
                "Подпись в списке хоткеев (например, Открыть Firefox)",
            )));
        }
    }
    card.append(&desc_entry);

    // Custom-only fields
    let command_entry = Entry::new();
    command_entry.add_css_class("setup-entry");
    let locked_switch = Switch::new();
    locked_switch.set_valign(Align::Center);
    let repeat_switch = Switch::new();
    repeat_switch.set_valign(Align::Center);

    if is_custom {
        let cmd_lbl = Label::new(Some(tr(lang, "Command", "Команда")));
        cmd_lbl.add_css_class("section-label");
        cmd_lbl.set_xalign(0.0);
        card.append(&cmd_lbl);

        command_entry.set_placeholder_text(Some("uwsm app -- firefox"));
        if let ModalMode::EditCustom {
            command,
            locked,
            repeating,
            ..
        } = &mode
        {
            command_entry.set_text(command);
            locked_switch.set_active(*locked);
            repeat_switch.set_active(*repeating);
        }
        card.append(&command_entry);

        for (lbl_text, sw) in [
            (
                tr(lang, "Work on lockscreen", "Работать на экране блокировки"),
                &locked_switch,
            ),
            (
                tr(lang, "Repeat while held", "Повторять при удержании"),
                &repeat_switch,
            ),
        ] {
            let row = Box::new(Orientation::Horizontal, 8);
            let lbl = Label::new(Some(lbl_text));
            lbl.add_css_class("card-meta");
            lbl.set_hexpand(true);
            lbl.set_xalign(0.0);
            row.append(&lbl);
            row.append(sw);
            card.append(&row);
        }
    }

    // Footer
    let footer = Box::new(Orientation::Horizontal, 8);
    footer.set_halign(Align::End);
    footer.set_margin_top(4);

    let cancel_btn = Button::with_label(tr(lang, "Cancel", "Отмена"));
    cancel_btn.add_css_class("btn-secondary");
    footer.append(&cancel_btn);

    let save_btn = crate::ui::icon_button("󰄬", tr(lang, "Save", "Сохранить"));
    save_btn.add_css_class("btn-primary");
    footer.append(&save_btn);
    card.append(&footer);

    shell.append(&card);
    win.set_child(Some(&shell));

    let refresh_modal_state = {
        let captured_combo = Rc::clone(&captured_combo);
        let binds_state = Rc::clone(&ctx.binds);
        let self_canon = self_canon.clone();
        let conflict_weak = conflict_lbl.downgrade();
        let save_weak = save_btn.downgrade();
        let cmd_weak = command_entry.downgrade();

        Rc::new(move || {
            let combo_str = captured_combo.borrow().clone();
            let has_combo = !combo_str.trim().is_empty();

            if let Some(cl) = conflict_weak.upgrade() {
                if has_combo {
                    let binds = binds_state.borrow();
                    if let Some(other) =
                        find_combo_conflict(&binds, &combo_str, self_canon.as_deref())
                    {
                        let msg = match lang {
                            Lang::En => format!("Conflicts with: {other}"),
                            Lang::Ru => format!("Конфликт с: {other}"),
                        };
                        cl.set_text(&msg);
                        cl.set_visible(true);
                    } else {
                        cl.set_visible(false);
                    }
                } else {
                    cl.set_visible(false);
                }
            }

            if let Some(sb) = save_weak.upgrade() {
                let cmd_ok = !is_custom
                    || cmd_weak
                        .upgrade()
                        .is_some_and(|e| !e.text().trim().is_empty());
                sb.set_sensitive(has_combo && cmd_ok);
            }
        })
    };

    refresh_modal_state();

    if is_custom {
        let refresh_cb = Rc::clone(&refresh_modal_state);
        command_entry.connect_changed(move |_| refresh_cb());
    }

    // Record toggle
    {
        let recording = Rc::clone(&recording);
        let rec_btn_weak = record_btn.downgrade();
        record_btn.connect_clicked(move |_| {
            let next = !recording.get();
            recording.set(next);
            if let Some(btn) = rec_btn_weak.upgrade() {
                set_recording_ui(&btn, next, lang);
            }
        });
    }

    // Capture-phase key controller
    {
        let recording = Rc::clone(&recording);
        let captured_combo = Rc::clone(&captured_combo);
        let pill_weak = combo_pill.downgrade();
        let rec_btn_weak = record_btn.downgrade();
        let win_weak = win.downgrade();
        let refresh_cb = Rc::clone(&refresh_modal_state);

        let key_ctrl = EventControllerKey::new();
        key_ctrl.set_propagation_phase(PropagationPhase::Capture);
        key_ctrl.connect_key_pressed(move |controller, key, keycode, state| {
            let mods_active = state.intersects(
                gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SHIFT_MASK,
            );

            if !recording.get() {
                if key == gdk::Key::Escape && !mods_active {
                    if let Some(w) = win_weak.upgrade() {
                        w.close();
                    }
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            if key == gdk::Key::Escape && !mods_active {
                recording.set(false);
                if let Some(btn) = rec_btn_weak.upgrade() {
                    set_recording_ui(&btn, false, lang);
                }
                return glib::Propagation::Stop;
            }

            let display = controller
                .widget()
                .map(|w| w.display())
                .or_else(gdk::Display::default);
            let effective_key = resolve_hardware_key(display.as_ref(), keycode, key);

            if let Some(new_combo) = gdk_event_to_hypr_combo(state, effective_key) {
                *captured_combo.borrow_mut() = new_combo.clone();
                if let Some(pill) = pill_weak.upgrade() {
                    pill.set_text(&format_combo_display(&new_combo));
                }
                recording.set(false);
                if let Some(btn) = rec_btn_weak.upgrade() {
                    set_recording_ui(&btn, false, lang);
                }
                refresh_cb();
            }

            glib::Propagation::Stop
        });
        win.add_controller(key_ctrl);
    }

    // Cancel
    {
        let win_weak = win.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
        });
    }

    // Save
    {
        let ctx = ctx.clone();
        let captured_combo = Rc::clone(&captured_combo);
        let win_weak = win.downgrade();
        let save_weak = save_btn.downgrade();
        let cancel_weak = cancel_btn.downgrade();
        let desc_weak = desc_entry.downgrade();
        let cmd_weak = command_entry.downgrade();
        let locked_weak = locked_switch.downgrade();
        let repeat_weak = repeat_switch.downgrade();

        save_btn.connect_clicked(move |_| {
            let combo_str = captured_combo.borrow().trim().to_string();
            if combo_str.is_empty() {
                return;
            }
            let desc_str = desc_weak
                .upgrade()
                .map(|e| e.text().to_string())
                .unwrap_or_default();

            let mut next_cfg = ctx.overrides.borrow().clone();
            match &mode {
                ModalMode::EditDefault {
                    original_combo,
                    action_lua,
                    default_desc,
                    locked,
                    repeating,
                    ..
                } => {
                    apply_default_override(
                        &mut next_cfg,
                        &DefaultOverrideEdit {
                            original_combo,
                            default_desc,
                            new_combo: &combo_str,
                            new_desc: &desc_str,
                            action_lua,
                            locked: *locked,
                            repeating: *repeating,
                        },
                    );
                }
                ModalMode::CreateCustom | ModalMode::EditCustom { .. } => {
                    let cmd_str = cmd_weak
                        .upgrade()
                        .map(|e| e.text().trim().to_string())
                        .unwrap_or_default();
                    if cmd_str.is_empty() {
                        return;
                    }
                    let existing_id = match &mode {
                        ModalMode::EditCustom { id, .. } => Some(id.as_str()),
                        _ => None,
                    };
                    let locked = locked_weak.upgrade().is_some_and(|s| s.is_active());
                    let repeating = repeat_weak.upgrade().is_some_and(|s| s.is_active());
                    upsert_custom_bind(
                        &mut next_cfg,
                        &CustomBindEdit {
                            existing_id,
                            combo: &combo_str,
                            command: &cmd_str,
                            description: &desc_str,
                            locked,
                            repeating,
                        },
                    );
                }
            }

            if let Some(sb) = save_weak.upgrade() {
                sb.set_sensitive(false);
            }
            if let Some(cb) = cancel_weak.upgrade() {
                cb.set_sensitive(false);
            }

            let win_weak = win_weak.clone();
            let save_weak = save_weak.clone();
            let cancel_weak = cancel_weak.clone();
            persist_cfg_change(
                ctx.clone(),
                next_cfg,
                tr(
                    lang,
                    "Keybind saved and Hyprland reloaded",
                    "Комбинация сохранена, Hyprland перезагружен",
                ),
                move |ok| {
                    if ok {
                        if let Some(w) = win_weak.upgrade() {
                            w.close();
                        }
                    } else {
                        if let Some(sb) = save_weak.upgrade() {
                            sb.set_sensitive(true);
                        }
                        if let Some(cb) = cancel_weak.upgrade() {
                            cb.set_sensitive(true);
                        }
                    }
                },
            );
        });
    }

    win.present();
}

fn render_bind_rows(
    card_anchor: &Box,
    list_box: &Box,
    count_lbl: &Label,
    query: &str,
    ctx: &KeybindsCtx,
) {
    let lang = ctx.lang;
    let binds = ctx.binds.borrow();
    clear_box_children(list_box);

    let filtered = filter_display_binds(&binds, query);
    count_lbl.set_text(&format!("{} / {}", filtered.len(), binds.len()));

    if filtered.is_empty() {
        let empty_lbl = Label::new(Some(tr(
            lang,
            "No matching keybindings found",
            "Подходящие комбинации клавиш не найдены",
        )));
        empty_lbl.add_css_class("card-muted");
        empty_lbl.set_xalign(0.0);
        empty_lbl.set_margin_top(6);
        empty_lbl.set_margin_bottom(6);
        list_box.append(&empty_lbl);
        return;
    }

    for bind in filtered {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("kbd-row");
        row.set_valign(Align::Center);

        let combo_lbl = Label::new(Some(if bind.display_combo.is_empty() {
            "—"
        } else {
            &bind.display_combo
        }));
        combo_lbl.add_css_class("kbd-pill");
        combo_lbl.set_valign(Align::Center);
        row.append(&combo_lbl);

        let desc_text = if bind.description.is_empty() {
            bind.action_detail.as_str()
        } else {
            bind.description.as_str()
        };
        let action_lbl = Label::new(Some(desc_text));
        action_lbl.add_css_class("card-meta");
        action_lbl.set_hexpand(true);
        action_lbl.set_xalign(0.0);
        action_lbl.set_ellipsize(EllipsizeMode::End);

        let tooltip = match &bind.source {
            BindSource::ReadOnly => tr(
                lang,
                "Managed in keybinds.lua / user.lua",
                "Управляется в keybinds.lua / user.lua",
            )
            .to_string(),
            BindSource::Custom { command, .. } if desc_text != command => {
                format!("{desc_text}\n{command}")
            }
            _ => desc_text.to_string(),
        };
        action_lbl.set_tooltip_text(Some(&tooltip));
        row.append(&action_lbl);

        if !bind.submap.is_empty() {
            let sub_badge = Label::new(Some(&bind.submap));
            sub_badge.add_css_class("kbd-badge");
            sub_badge.set_valign(Align::Center);
            row.append(&sub_badge);
        }

        if bind.locked {
            let lock_badge = Label::new(Some("locked"));
            lock_badge.add_css_class("kbd-badge");
            lock_badge.set_valign(Align::Center);
            row.append(&lock_badge);
        }

        match &bind.source {
            BindSource::Default {
                original_combo,
                action_lua,
                modified,
            } => {
                if *modified {
                    let mod_badge = Label::new(Some(tr(lang, "Modified", "Изменён")));
                    mod_badge.add_css_class("kbd-badge");
                    mod_badge.add_css_class("kbd-badge-modified");
                    mod_badge.set_valign(Align::Center);
                    row.append(&mod_badge);
                }

                let edit_btn = make_row_action_btn(
                    "󰏫",
                    tr(
                        lang,
                        "Change shortcut / label",
                        "Изменить комбинацию / подпись",
                    ),
                    false,
                );
                {
                    let card_anchor = card_anchor.clone();
                    let original_combo = original_combo.clone();
                    let current_combo = bind.hypr_combo.clone();
                    let action_lua = action_lua.clone();
                    let initial_desc = bind.description.clone();
                    let locked = bind.locked;
                    let repeating = bind.repeating;
                    let ctx = ctx.clone();

                    edit_btn.connect_clicked(move |_| {
                        let orig_canon = canonical_combo_key(&original_combo);
                        let default_desc = ctx
                            .defaults
                            .borrow()
                            .iter()
                            .find(|d| canonical_combo_key(&d.combo) == orig_canon)
                            .map(|d| d.description.clone())
                            .unwrap_or_default();

                        open_keybind_modal(
                            &card_anchor,
                            ModalMode::EditDefault {
                                original_combo: original_combo.clone(),
                                current_combo: current_combo.clone(),
                                action_lua: action_lua.clone(),
                                default_desc,
                                initial_desc: initial_desc.clone(),
                                locked,
                                repeating,
                            },
                            &ctx,
                        );
                    });
                }
                row.append(&edit_btn);

                if *modified {
                    let reset_btn = make_row_action_btn(
                        "⟲",
                        tr(
                            lang,
                            "Restore default shortcut",
                            "Вернуть стандартную комбинацию",
                        ),
                        false,
                    );
                    let original_combo = original_combo.clone();
                    let ctx = ctx.clone();
                    reset_btn.connect_clicked(move |btn| {
                        btn.set_sensitive(false);
                        let btn_weak = btn.downgrade();
                        let orig_canon = canonical_combo_key(&original_combo);
                        let mut next_cfg = ctx.overrides.borrow().clone();
                        next_cfg
                            .overrides
                            .retain(|o| canonical_combo_key(&o.original_combo) != orig_canon);

                        persist_cfg_change(
                            ctx.clone(),
                            next_cfg,
                            tr(
                                lang,
                                "Default shortcut restored",
                                "Стандартная комбинация восстановлена",
                            ),
                            move |ok| {
                                if !ok && let Some(b) = btn_weak.upgrade() {
                                    b.set_sensitive(true);
                                }
                            },
                        );
                    });
                    row.append(&reset_btn);
                }
            }
            BindSource::Custom { id, command } => {
                let cust_badge = Label::new(Some(tr(lang, "Custom", "Свой")));
                cust_badge.add_css_class("kbd-badge");
                cust_badge.add_css_class("kbd-badge-custom");
                cust_badge.set_valign(Align::Center);
                row.append(&cust_badge);

                let edit_btn = make_row_action_btn(
                    "󰏫",
                    tr(lang, "Edit custom shortcut", "Редактировать свой хоткей"),
                    false,
                );
                {
                    let card_anchor = card_anchor.clone();
                    let id = id.clone();
                    let current_combo = bind.hypr_combo.clone();
                    let command = command.clone();
                    let description = bind.description.clone();
                    let locked = bind.locked;
                    let repeating = bind.repeating;
                    let ctx = ctx.clone();

                    edit_btn.connect_clicked(move |_| {
                        open_keybind_modal(
                            &card_anchor,
                            ModalMode::EditCustom {
                                id: id.clone(),
                                current_combo: current_combo.clone(),
                                command: command.clone(),
                                description: description.clone(),
                                locked,
                                repeating,
                            },
                            &ctx,
                        );
                    });
                }
                row.append(&edit_btn);

                let del_btn = make_row_action_btn(
                    "󰆴",
                    tr(lang, "Delete custom shortcut", "Удалить свой хоткей"),
                    true,
                );
                {
                    let id = id.clone();
                    let ctx = ctx.clone();
                    del_btn.connect_clicked(move |btn| {
                        btn.set_sensitive(false);
                        let btn_weak = btn.downgrade();
                        let mut next_cfg = ctx.overrides.borrow().clone();
                        next_cfg.custom.retain(|c| c.id != id);

                        persist_cfg_change(
                            ctx.clone(),
                            next_cfg,
                            tr(lang, "Custom shortcut deleted", "Свой хоткей удалён"),
                            move |ok| {
                                if !ok && let Some(b) = btn_weak.upgrade() {
                                    b.set_sensitive(true);
                                }
                            },
                        );
                    });
                }
                row.append(&del_btn);
            }
            BindSource::ReadOnly => {}
        }

        list_box.append(&row);
    }
}

pub fn build_keybinds_card(paths: &SetupPaths, status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let head = Box::new(Orientation::Vertical, 6);
    let title_box = Box::new(Orientation::Vertical, 2);
    title_box.set_hexpand(true);

    let title = Label::new(Some(tr(
        lang,
        "Active Keybindings",
        "Активные горячие клавиши",
    )));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title_box.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Customize shortcuts or add custom commands",
        "Настройка комбинаций клавиш и добавление своих команд",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    title_box.append(&sub);
    head.append(&title_box);

    let head_actions = Box::new(Orientation::Horizontal, 6);
    head_actions.set_halign(Align::Start);

    let add_btn = crate::ui::icon_button("󰐕", tr(lang, "Add", "Добавить"));
    add_btn.add_css_class("btn-primary");
    head_actions.append(&add_btn);

    let refresh_btn = crate::ui::icon_button("󰑐", tr(lang, "Refresh", "Обновить"));
    refresh_btn.add_css_class("flat-btn");
    head_actions.append(&refresh_btn);

    let open_btn = crate::ui::icon_button(
        "󰌌",
        tr(lang, "Open keybinds.lua", "Открыть keybinds.lua"),
    );
    open_btn.add_css_class("flat-btn");
    head_actions.append(&open_btn);

    let reset_all_btn = crate::ui::icon_button("⟲", tr(lang, "Reset all", "Сбросить всё"));
    reset_all_btn.add_css_class("flat-btn");
    reset_all_btn.set_visible(false);
    head_actions.append(&reset_all_btn);

    head.append(&head_actions);
    card.append(&head);

    let search_row = Box::new(Orientation::Horizontal, 8);
    search_row.set_valign(Align::Center);

    let search_entry = SearchEntry::new();
    search_entry.add_css_class("kbd-search");
    search_entry.set_hexpand(true);
    search_entry.set_placeholder_text(Some(tr(
        lang,
        "Search shortcuts, descriptions, or dispatchers...",
        "Поиск по клавишам, описаниям и командам...",
    )));
    search_row.append(&search_entry);

    let count_lbl = Label::new(Some("0 / 0"));
    count_lbl.add_css_class("card-muted");
    count_lbl.set_valign(Align::Center);
    search_row.append(&count_lbl);
    card.append(&search_row);

    let list_box = Box::new(Orientation::Vertical, 4);
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .min_content_height(240)
        .max_content_height(360)
        .child(&list_box)
        .build();
    card.append(&scroll);

    let ctx = KeybindsCtx {
        paths: paths.clone(),
        overrides: Rc::new(RefCell::new(KeybindOverridesConfig::default())),
        defaults: Rc::new(RefCell::new(Vec::new())),
        binds: Rc::new(RefCell::new(Vec::new())),
        reload: Rc::new(RefCell::new(None)),
        status_cb: status_cb.clone(),
        lang,
    };
    let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let reload_fn: Rc<dyn Fn()> = {
        let card_weak = card.downgrade();
        let list_weak = list_box.downgrade();
        let count_weak = count_lbl.downgrade();
        let search_weak = search_entry.downgrade();
        let refresh_weak = refresh_btn.downgrade();
        let reset_weak = reset_all_btn.downgrade();
        let generation = Rc::clone(&generation);
        let ctx = ctx.clone();

        Rc::new(move || {
            let next_gen = generation.get().wrapping_add(1);
            generation.set(next_gen);

            if let Some(btn) = refresh_weak.upgrade() {
                btn.set_sensitive(false);
            }

            let card_weak = card_weak.clone();
            let list_weak = list_weak.clone();
            let count_weak = count_weak.clone();
            let search_weak = search_weak.clone();
            let refresh_weak = refresh_weak.clone();
            let reset_weak = reset_weak.clone();
            let generation = Rc::clone(&generation);
            let ctx = ctx.clone();

            glib::MainContext::default().spawn_local(async move {
                let paths_bg = ctx.paths.clone();
                let res = gio::spawn_blocking(move || load_all_keybinds_bg(&paths_bg, lang)).await;

                if generation.get() != next_gen {
                    return;
                }
                if let Some(btn) = refresh_weak.upgrade() {
                    btn.set_sensitive(true);
                }

                match res {
                    Ok(payload) => {
                        if let Some(err) = payload.live_error {
                            ctx.status_cb.error(&err);
                        }
                        let has_changes = !payload.overrides_cfg.overrides.is_empty()
                            || !payload.overrides_cfg.custom.is_empty();
                        if let Some(rb) = reset_weak.upgrade() {
                            rb.set_visible(has_changes);
                        }

                        *ctx.overrides.borrow_mut() = payload.overrides_cfg;
                        *ctx.defaults.borrow_mut() = payload.parsed_defaults;
                        *ctx.binds.borrow_mut() = payload.display_binds;

                        if let (Some(anchor), Some(lb), Some(cl), Some(se)) = (
                            card_weak.upgrade(),
                            list_weak.upgrade(),
                            count_weak.upgrade(),
                            search_weak.upgrade(),
                        ) {
                            render_bind_rows(&anchor, &lb, &cl, &se.text(), &ctx);
                        }
                    }
                    Err(_) => {
                        ctx.status_cb.error(tr(
                            lang,
                            "Background keybind query failed",
                            "Ошибка фонового запроса хоткеев",
                        ));
                    }
                }
            });
        })
    };
    *ctx.reload.borrow_mut() = Some(Rc::clone(&reload_fn));

    {
        let card_weak = card.downgrade();
        let list_weak = list_box.downgrade();
        let count_weak = count_lbl.downgrade();
        let ctx = ctx.clone();
        search_entry.connect_search_changed(move |entry| {
            if let (Some(anchor), Some(lb), Some(cl)) = (
                card_weak.upgrade(),
                list_weak.upgrade(),
                count_weak.upgrade(),
            ) {
                render_bind_rows(&anchor, &lb, &cl, &entry.text(), &ctx);
            }
        });
    }

    {
        let card_weak = card.downgrade();
        let ctx = ctx.clone();
        add_btn.connect_clicked(move |_| {
            if let Some(anchor) = card_weak.upgrade() {
                open_keybind_modal(&anchor, ModalMode::CreateCustom, &ctx);
            }
        });
    }

    {
        let ctx = ctx.clone();
        refresh_btn.connect_clicked(move |_| ctx.trigger_reload());
    }

    {
        let keybinds_path = paths.keybinds_lua_path();
        let status_cb = status_cb.clone();
        open_btn.connect_clicked(move |_| {
            let p = keybinds_path.clone();
            let status_cb = status_cb.clone();
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || open_file_bg(&p)).await;
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => status_cb.error(&err),
                    Err(_) => status_cb.error(tr(
                        lang,
                        "Failed to launch editor",
                        "Не удалось запустить редактор",
                    )),
                }
            });
        });
    }

    {
        let card_weak = card.downgrade();
        let ctx = ctx.clone();
        reset_all_btn.connect_clicked(move |_| {
            let success_msg = tr(
                lang,
                "All keybind overrides reset",
                "Все переопределения хоткеев сброшены",
            );
            let parent_win = card_weak
                .upgrade()
                .and_then(|c| c.root().and_downcast::<Window>());

            if let Some(win) = parent_win {
                let dialog = AlertDialog::builder()
                    .message(tr(
                        lang,
                        "Reset all keybind overrides?",
                        "Сбросить все переопределения хоткеев?",
                    ))
                    .detail(tr(
                        lang,
                        "All modified shortcuts and custom keybinds will be removed.",
                        "Все изменённые комбинации и пользовательские хоткеи будут удалены.",
                    ))
                    .buttons([
                        tr(lang, "Cancel", "Отмена"),
                        tr(lang, "Reset all", "Сбросить всё"),
                    ])
                    .cancel_button(0)
                    .default_button(1)
                    .modal(true)
                    .build();

                let ctx_c = ctx.clone();
                dialog.choose(Some(&win), gio::Cancellable::NONE, move |choice| {
                    if choice == Ok(1) {
                        persist_cfg_change(
                            ctx_c.clone(),
                            KeybindOverridesConfig::default(),
                            success_msg,
                            |_| {},
                        );
                    }
                });
            } else {
                persist_cfg_change(
                    ctx.clone(),
                    KeybindOverridesConfig::default(),
                    success_msg,
                    |_| {},
                );
            }
        });
    }

    {
        let generation = Rc::clone(&generation);
        let ctx = ctx.clone();
        card.connect_destroy(move |_| {
            generation.set(generation.get().wrapping_add(1));
            ctx.binds.borrow_mut().clear();
            ctx.defaults.borrow_mut().clear();
            *ctx.reload.borrow_mut() = None;
        });
    }

    ctx.trigger_reload();
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hypr_bind_json_with_and_without_description() {
        let raw = r#"[
            {
                "locked": false,
                "mouse": false,
                "release": false,
                "repeat": false,
                "modmask": 64,
                "submap": "",
                "key": "Space",
                "keycode": 0,
                "description": "",
                "dispatcher": "HL.Dispatcher(exec_cmd)",
                "arg": "7"
            },
            {
                "locked": true,
                "mouse": false,
                "release": false,
                "repeat": true,
                "modmask": 65,
                "submap": "resize",
                "key": "Tab",
                "keycode": 0,
                "description": "Toggle window switcher",
                "dispatcher": "HL.Dispatcher(exec_cmd)",
                "arg": "10"
            }
        ]"#;

        let binds: Vec<HyprBind> = serde_json::from_str(raw).expect("valid JSON");
        assert_eq!(binds.len(), 2);

        assert_eq!(format_bind_action(&binds[0]), "exec_cmd");
        assert_eq!(format_bind_action(&binds[1]), "Toggle window switcher");
        assert!(binds[1].locked);
        assert_eq!(binds[1].submap, "resize");
    }

    #[test]
    fn test_format_bind_combo_variants() {
        let digit_bind = HyprBind {
            modmask: 64 | 1,
            key: "code:10".to_string(),
            ..Default::default()
        };
        assert_eq!(format_bind_combo(&digit_bind), "Super + Shift + 1");

        let zero_bind = HyprBind {
            modmask: 64,
            key: "code:19".to_string(),
            ..Default::default()
        };
        assert_eq!(format_bind_combo(&zero_bind), "Super + 0");

        let mouse_bind = HyprBind {
            modmask: 64,
            key: "mouse:272".to_string(),
            mouse: true,
            ..Default::default()
        };
        assert_eq!(format_bind_combo(&mouse_bind), "Super + LMB");

        let media_bind = HyprBind {
            modmask: 0,
            key: "XF86AudioRaiseVolume".to_string(),
            ..Default::default()
        };
        assert_eq!(format_bind_combo(&media_bind), "XF86AudioRaiseVolume");
    }

    #[test]
    fn test_filter_display_binds_multi_word_case_insensitive() {
        let mut monitor_bind = make_display_bind(
            "Super + Ctrl + 2".to_string(),
            "SUPER + CONTROL + code:11".to_string(),
            "Focus monitor 2".to_string(),
            "HL.Dispatcher(focus)".to_string(),
            false,
            false,
            BindSource::ReadOnly,
        );
        monitor_bind.submap = "monitors".to_string();

        let binds = vec![
            make_display_bind(
                "Super + Space".to_string(),
                "SUPER + Space".to_string(),
                "Toggle application launcher".to_string(),
                "HL.Dispatcher(exec_cmd)".to_string(),
                false,
                false,
                BindSource::ReadOnly,
            ),
            monitor_bind,
        ];

        let res1 = filter_display_binds(&binds, "SUPER launcher");
        assert_eq!(res1.len(), 1);
        assert_eq!(res1[0].display_combo, "Super + Space");

        let res2 = filter_display_binds(&binds, "ctrl MONITORS 2");
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].display_combo, "Super + Ctrl + 2");

        let res_all = filter_display_binds(&binds, "   ");
        assert_eq!(res_all.len(), 2);
    }

    #[test]
    fn test_merge_keybinds_defaults_overrides_and_custom() {
        let live = vec![
            HyprBind {
                modmask: 64,
                key: "X".to_string(),
                dispatcher: "HL.Dispatcher(close)".to_string(),
                ..Default::default()
            },
            HyprBind {
                modmask: 64,
                key: "Return".to_string(),
                description: "".to_string(),
                dispatcher: "HL.Dispatcher(exec_cmd)".to_string(),
                arg: "5".to_string(),
                ..Default::default()
            },
            HyprBind {
                modmask: 64,
                key: "mouse:272".to_string(),
                mouse: true,
                description: "Drag window".to_string(),
                dispatcher: "movewindow".to_string(),
                ..Default::default()
            },
        ];

        let defaults = vec![
            ParsedDefaultBind {
                combo: "SUPER + Q".to_string(),
                action_lua: "hl.dsp.window.close()".to_string(),
                description: "Close active window".to_string(),
                locked: false,
                repeating: false,
            },
            ParsedDefaultBind {
                combo: "SUPER + Return".to_string(),
                action_lua: "hl.dsp.exec_cmd(launchPrefix .. TERMINAL)".to_string(),
                description: "Launch terminal".to_string(),
                locked: false,
                repeating: false,
            },
        ];

        let cfg = KeybindOverridesConfig {
            overrides: vec![KeybindOverride {
                original_combo: "SUPER + Q".to_string(),
                new_combo: "SUPER + X".to_string(),
                action_lua: "hl.dsp.window.close()".to_string(),
                description: "My close key".to_string(),
                locked: false,
                repeating: false,
            }],
            custom: vec![CustomKeybind {
                id: "c1".to_string(),
                combo: "SUPER + F12".to_string(),
                command: "kitty -e btop".to_string(),
                description: "System monitor".to_string(),
                locked: true,
                repeating: false,
            }],
        };

        let merged = merge_keybinds_data(Some(&live), &defaults, &cfg, Lang::En);
        assert_eq!(merged.len(), 4);

        assert_eq!(merged[0].display_combo, "Super + X");
        assert_eq!(merged[0].description, "My close key");
        assert!(matches!(
            merged[0].source,
            BindSource::Default { modified: true, .. }
        ));

        assert_eq!(merged[1].display_combo, "Super + Return");
        assert_eq!(merged[1].description, "Launch terminal");
        assert!(matches!(
            merged[1].source,
            BindSource::Default {
                modified: false,
                ..
            }
        ));

        assert_eq!(merged[2].display_combo, "Super + LMB");
        assert_eq!(merged[2].source, BindSource::ReadOnly);

        assert_eq!(merged[3].display_combo, "Super + F12");
        assert_eq!(merged[3].description, "System monitor");
        assert!(merged[3].locked);
        assert!(matches!(merged[3].source, BindSource::Custom { .. }));

        assert_eq!(filter_display_binds(&merged, "modified").len(), 1);
        assert_eq!(filter_display_binds(&merged, "custom").len(), 1);
    }

    #[test]
    fn test_merge_keybinds_deduplicates_duplicate_live_combos_against_override_and_custom() {
        let live = vec![
            HyprBind {
                modmask: 64,
                key: "X".to_string(),
                dispatcher: "HL.Dispatcher(close)".to_string(),
                ..Default::default()
            },
            HyprBind {
                modmask: 64,
                key: "X".to_string(),
                dispatcher: "exec".to_string(),
                arg: "other".to_string(),
                ..Default::default()
            },
            HyprBind {
                modmask: 64,
                key: "F12".to_string(),
                dispatcher: "exec".to_string(),
                arg: "kitty".to_string(),
                ..Default::default()
            },
            HyprBind {
                modmask: 64,
                key: "F12".to_string(),
                dispatcher: "exec".to_string(),
                arg: "alacritty".to_string(),
                ..Default::default()
            },
        ];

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
                id: "c1".to_string(),
                combo: "SUPER + F12".to_string(),
                command: "kitty".to_string(),
                description: "Term".to_string(),
                locked: false,
                repeating: false,
            }],
        };

        let merged = merge_keybinds_data(Some(&live), &[], &cfg, Lang::En);
        let override_count = merged
            .iter()
            .filter(|b| matches!(b.source, BindSource::Default { modified: true, .. }))
            .count();
        let custom_count = merged
            .iter()
            .filter(|b| matches!(b.source, BindSource::Custom { .. }))
            .count();

        assert_eq!(override_count, 1);
        assert_eq!(custom_count, 1);
    }

    #[test]
    fn test_conflict_detection_and_description_priority() {
        let binds = vec![
            make_display_bind(
                "Super + Q".to_string(),
                "SUPER + Q".to_string(),
                "Close window".to_string(),
                "hl.dsp.window.close()".to_string(),
                false,
                false,
                BindSource::Default {
                    original_combo: "SUPER + Q".to_string(),
                    action_lua: "hl.dsp.window.close()".to_string(),
                    modified: false,
                },
            ),
            make_display_bind(
                "Super + W".to_string(),
                "SUPER + W".to_string(),
                "Open browser".to_string(),
                "firefox".to_string(),
                false,
                false,
                BindSource::Custom {
                    id: "c1".to_string(),
                    command: "firefox".to_string(),
                },
            ),
        ];

        assert_eq!(
            find_combo_conflict(&binds, "Super + w", Some("SUPER+Q")).as_deref(),
            Some("Open browser")
        );
        assert_eq!(
            find_combo_conflict(&binds, "SUPER + Q", Some("SUPER+Q")),
            None
        );

        assert_eq!(
            resolve_bind_description(
                BindDescInput {
                    override_or_custom: Some("Custom label"),
                    live: Some("Live label"),
                    default: Some("Default label"),
                    dispatcher: "HL.Dispatcher(close)",
                    arg: "",
                    combo: "SUPER + Q",
                    fallback_action: "close",
                },
                Lang::En,
            ),
            "Custom label"
        );
        assert_eq!(
            resolve_bind_description(
                BindDescInput {
                    override_or_custom: Some("  "),
                    live: Some("Live label"),
                    default: Some("Default label"),
                    dispatcher: "HL.Dispatcher(close)",
                    arg: "",
                    combo: "SUPER + Q",
                    fallback_action: "close",
                },
                Lang::En,
            ),
            "Live label"
        );
        assert_eq!(
            resolve_bind_description(
                BindDescInput {
                    override_or_custom: None,
                    live: None,
                    default: Some("Default label"),
                    dispatcher: "HL.Dispatcher(close)",
                    arg: "",
                    combo: "SUPER + Q",
                    fallback_action: "close",
                },
                Lang::En,
            ),
            "Default label"
        );
        assert_eq!(
            resolve_bind_description(
                BindDescInput {
                    override_or_custom: None,
                    live: None,
                    default: None,
                    dispatcher: "HL.Dispatcher(close)",
                    arg: "",
                    combo: "SUPER + Q",
                    fallback_action: "close",
                },
                Lang::Ru,
            ),
            "Закрыть окно"
        );
    }

    #[test]
    fn test_apply_default_override_removes_when_restored_to_original() {
        let mut cfg = KeybindOverridesConfig::default();
        apply_default_override(
            &mut cfg,
            &DefaultOverrideEdit {
                original_combo: "SUPER + Q",
                default_desc: "Close active window",
                new_combo: "SUPER + X",
                new_desc: "Close active window",
                action_lua: "hl.dsp.window.close()",
                locked: false,
                repeating: false,
            },
        );
        assert_eq!(cfg.overrides.len(), 1);

        apply_default_override(
            &mut cfg,
            &DefaultOverrideEdit {
                original_combo: "SUPER + Q",
                default_desc: "Close active window",
                new_combo: "Super + q",
                new_desc: "Close active window",
                action_lua: "hl.dsp.window.close()",
                locked: false,
                repeating: false,
            },
        );
        assert!(cfg.overrides.is_empty());
    }
}
