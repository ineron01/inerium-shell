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
use std::process::Command;
use std::rc::Rc;

use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Label, Orientation, PolicyType, ScrolledWindow, SearchEntry, glib,
};
use serde::Deserialize;

use crate::i18n::{Lang, tr};
use crate::model::SetupPaths;
use crate::ui::StatusCallback;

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
    let is_bare_lua_ref = is_hl_lua_dsp && !arg.is_empty() && arg.chars().all(|c| c.is_ascii_digit());
    if !arg.is_empty() && !is_bare_lua_ref {
        format!("{disp_name} {arg}")
    } else {
        disp_name.to_string()
    }
}

pub fn filter_binds<'a>(binds: &'a [HyprBind], query: &str) -> Vec<&'a HyprBind> {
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
            let combo = format_bind_combo(bind).to_lowercase();
            let action = format_bind_action(bind).to_lowercase();
            let submap = bind.submap.to_lowercase();
            let dispatcher = bind.dispatcher.to_lowercase();

            words.iter().all(|w| {
                combo.contains(w)
                    || action.contains(w)
                    || submap.contains(w)
                    || dispatcher.contains(w)
            })
        })
        .collect()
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

fn open_file_bg(path: &std::path::Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }

    let gio_res = Command::new("gio").arg("open").arg(path).spawn();
    if gio_res.is_ok() {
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

fn render_bind_rows(
    list_box: &Box,
    count_lbl: &Label,
    binds: &[HyprBind],
    query: &str,
    lang: Lang,
) {
    clear_box_children(list_box);

    let filtered = filter_binds(binds, query);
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

        let combo = format_bind_combo(bind);
        let combo_lbl = Label::new(Some(if combo.is_empty() { "—" } else { &combo }));
        combo_lbl.add_css_class("kbd-pill");
        combo_lbl.set_valign(Align::Center);
        row.append(&combo_lbl);

        let action = format_bind_action(bind);
        let action_lbl = Label::new(Some(&action));
        action_lbl.add_css_class("card-meta");
        action_lbl.set_hexpand(true);
        action_lbl.set_xalign(0.0);
        action_lbl.set_ellipsize(EllipsizeMode::End);
        action_lbl.set_tooltip_text(Some(&action));
        row.append(&action_lbl);

        let mut badges: Vec<String> = Vec::new();
        if !bind.submap.trim().is_empty() {
            badges.push(bind.submap.trim().to_string());
        }
        if bind.locked {
            badges.push("locked".to_string());
        }
        if !badges.is_empty() {
            let badge_lbl = Label::new(Some(&badges.join(" · ")));
            badge_lbl.add_css_class("kbd-badge");
            badge_lbl.set_valign(Align::Center);
            row.append(&badge_lbl);
        }

        list_box.append(&row);
    }
}

pub fn build_keybinds_card(paths: &SetupPaths, status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    // Header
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
        "Live shortcuts from Hyprland",
        "Активные комбинации клавиш из Hyprland",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    title_box.append(&sub);
    head.append(&title_box);

    let head_actions = Box::new(Orientation::Horizontal, 6);
    head_actions.set_halign(Align::Start);

    let refresh_btn = Button::builder()
        .label(tr(lang, "󰑐 Refresh", "󰑐 Обновить"))
        .build();
    refresh_btn.add_css_class("flat-btn");
    head_actions.append(&refresh_btn);

    let open_btn = Button::builder()
        .label(tr(lang, "󰌌 Open keybinds.lua", "󰌌 Открыть keybinds.lua"))
        .build();
    open_btn.add_css_class("flat-btn");
    head_actions.append(&open_btn);

    head.append(&head_actions);
    card.append(&head);

    // Search bar + counter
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

    // Scrollable list
    let list_box = Box::new(Orientation::Vertical, 4);
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .min_content_height(240)
        .max_content_height(340)
        .child(&list_box)
        .build();
    card.append(&scroll);

    // State
    let binds_state: Rc<RefCell<Vec<HyprBind>>> = Rc::new(RefCell::new(Vec::new()));
    let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let trigger_reload = {
        let list_weak = list_box.downgrade();
        let count_weak = count_lbl.downgrade();
        let search_weak = search_entry.downgrade();
        let refresh_weak = refresh_btn.downgrade();
        let binds_state = Rc::clone(&binds_state);
        let generation = Rc::clone(&generation);
        let status_cb = status_cb.clone();

        Rc::new(move || {
            let next_gen = generation.get().wrapping_add(1);
            generation.set(next_gen);

            if let Some(btn) = refresh_weak.upgrade() {
                btn.set_sensitive(false);
            }

            let list_weak = list_weak.clone();
            let count_weak = count_weak.clone();
            let search_weak = search_weak.clone();
            let refresh_weak = refresh_weak.clone();
            let binds_state = Rc::clone(&binds_state);
            let generation = Rc::clone(&generation);
            let status_cb = status_cb.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(load_binds_bg).await;

                if generation.get() != next_gen {
                    return;
                }

                if let Some(btn) = refresh_weak.upgrade() {
                    btn.set_sensitive(true);
                }

                match res {
                    Ok(Ok(loaded)) => {
                        *binds_state.borrow_mut() = loaded;
                        if let (Some(lb), Some(cl), Some(se)) = (
                            list_weak.upgrade(),
                            count_weak.upgrade(),
                            search_weak.upgrade(),
                        ) {
                            let binds = binds_state.borrow();
                            render_bind_rows(&lb, &cl, &binds, &se.text(), lang);
                        }
                    }
                    Ok(Err(err)) => {
                        status_cb.error(&err);
                    }
                    Err(_) => {
                        status_cb.error(tr(
                            lang,
                            "Background keybind query failed",
                            "Ошибка фонового запроса хоткеев",
                        ));
                    }
                }
            });
        })
    };

    // Search changed
    {
        let list_weak = list_box.downgrade();
        let count_weak = count_lbl.downgrade();
        let binds_state = Rc::clone(&binds_state);
        search_entry.connect_search_changed(move |entry| {
            if let (Some(lb), Some(cl)) = (list_weak.upgrade(), count_weak.upgrade()) {
                let binds = binds_state.borrow();
                render_bind_rows(&lb, &cl, &binds, &entry.text(), lang);
            }
        });
    }

    // Refresh clicked
    {
        let trigger = Rc::clone(&trigger_reload);
        refresh_btn.connect_clicked(move |_| {
            trigger();
        });
    }

    // Open keybinds.lua clicked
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

    // Cleanup on destroy to invalidate pending background tasks and free state
    {
        let generation = Rc::clone(&generation);
        let binds_state = Rc::clone(&binds_state);
        card.connect_destroy(move |_| {
            generation.set(generation.get().wrapping_add(1));
            binds_state.borrow_mut().clear();
        });
    }

    // Initial load
    trigger_reload();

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
    fn test_filter_binds_multi_word_case_insensitive() {
        let binds = vec![
            HyprBind {
                modmask: 64,
                key: "Space".to_string(),
                description: "Toggle application launcher".to_string(),
                dispatcher: "HL.Dispatcher(exec_cmd)".to_string(),
                ..Default::default()
            },
            HyprBind {
                modmask: 64 | 4,
                key: "code:11".to_string(),
                description: "Focus monitor 2".to_string(),
                dispatcher: "HL.Dispatcher(focus)".to_string(),
                submap: "monitors".to_string(),
                ..Default::default()
            },
        ];

        let res1 = filter_binds(&binds, "SUPER launcher");
        assert_eq!(res1.len(), 1);
        assert_eq!(res1[0].key, "Space");

        let res2 = filter_binds(&binds, "ctrl MONITORS 2");
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].key, "code:11");

        let res_all = filter_binds(&binds, "   ");
        assert_eq!(res_all.len(), 2);
    }
}
