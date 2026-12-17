use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box, Button, DropDown, Entry, FlowBox, Label, Orientation,
    PolicyType, ScrolledWindow, SelectionMode, StringList, Switch,
};

use crate::i18n::{Lang, tr};
use crate::model::{
    HyprMonitor, LayoutPreset, MAX_WORKSPACES_PER_MONITOR, MIN_WORKSPACES_PER_MONITOR,
    MonitorConfig, MonitorWorkspaces, SetupPaths, apply_layout_preset, format_scale,
    is_valid_monitor_position, merge_monitors, parse_monitors_lua, resolve_monitor_workspaces,
    workspace_ranges,
};
use crate::system::{
    is_managed_monitors_overlay, load_workspaces_state, query_hypr_monitors,
    reset_monitors_to_auto, save_and_reload_monitors, save_and_reload_workspaces,
};
use crate::ui::StatusCallback;

fn format_ws_range_label(output: &str, start_ws: u16, end_ws: u16, lang: Lang) -> String {
    let name = if output.trim().is_empty() {
        tr(lang, "Default", "По умолчанию")
    } else {
        output.trim()
    };
    if start_ws == end_ws {
        format!("{name} → WS {start_ws}")
    } else {
        format!("{name} → WS {start_ws}–{end_ws}")
    }
}

#[derive(Clone, Debug)]
pub struct ModeMapping {
    pub resolution: String,
    pub refresh_rates: Vec<String>,
}

fn group_available_modes(modes: &[String]) -> Vec<ModeMapping> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in modes {
        if m == "preferred" {
            continue;
        }
        if let Some((res, hz)) = m.split_once('@') {
            let entry = map.entry(res.to_string()).or_default();
            if !entry.contains(&hz.to_string()) {
                entry.push(hz.to_string());
            }
        } else {
            let entry = map.entry(m.clone()).or_default();
            if !entry.contains(&"Auto".to_string()) {
                entry.push("Auto".to_string());
            }
        }
    }
    let mut result = vec![ModeMapping {
        resolution: "preferred".to_string(),
        refresh_rates: vec!["Auto".to_string()],
    }];
    let mut modes: Vec<(String, Vec<String>)> = map.into_iter().collect();
    modes.sort_by(|(res_a, _), (res_b, _)| {
        let parse_dim = |s: &str| -> (u64, u64) {
            let mut parts = s.split('x');
            let w = parts.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            let h = parts.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            (w, h)
        };
        let (wa, ha) = parse_dim(res_a);
        let (wb, hb) = parse_dim(res_b);
        (wb * hb, wb, hb).cmp(&(wa * ha, wa, ha))
    });
    for (res, mut hzs) in modes {
        hzs.sort_by(|a, b| {
            let num_a = a.trim_end_matches("Hz").parse::<f64>().unwrap_or(0.0);
            let num_b = b.trim_end_matches("Hz").parse::<f64>().unwrap_or(0.0);
            num_b.total_cmp(&num_a)
        });
        result.push(ModeMapping {
            resolution: res,
            refresh_rates: hzs,
        });
    }
    result
}

pub fn clamp_window_to_screen(win: &ApplicationWindow) {
    if let Some(display) = gdk4::Display::default() {
        let monitors = display.monitors();
        if let Some(mon) = monitors.item(0).and_then(|m| m.downcast::<gdk4::Monitor>().ok()) {
            let geom = mon.geometry();
            let max_w = (geom.width() - 32).max(460);
            let max_h = (geom.height() - 48).max(380);
            let target_w = 880.min(max_w);
            let target_h = 580.min(max_h);
            win.set_default_size(target_w, target_h);
        }
    }
}

struct MonitorRowWidgets {
    output: String,
    modes: Vec<ModeMapping>,
    res_dd: DropDown,
    hz_dd: DropDown,
    current_hz_options: Rc<RefCell<Vec<String>>>,
    scale_options: Vec<f64>,
    scale_dd: DropDown,
    pos_entry: Entry,
    vrr_switch: Switch,
}

pub fn build_displays_tab(
    win: ApplicationWindow,
    paths: SetupPaths,
    status_cb: StatusCallback,
    lang: Lang,
) -> (ScrolledWindow, Rc<dyn Fn() -> Result<(), String>>) {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let root = Box::new(Orientation::Vertical, 12);
    root.set_margin_end(4);

    // 1. Workspaces per monitor card
    let ws_card = Box::new(Orientation::Vertical, 8);
    ws_card.add_css_class("setup-card");

    let ws_title_box = Box::new(Orientation::Vertical, 2);
    ws_title_box.set_hexpand(true);

    let ws_title = Label::new(Some(tr(
        lang,
        "Workspaces per monitor",
        "Рабочие столы на монитор",
    )));
    ws_title.add_css_class("card-title");
    ws_title.set_xalign(0.0);
    ws_title_box.append(&ws_title);

    let ws_sub = Label::new(Some(tr(
        lang,
        "Saved to ~/.config/hypr/config/workspaces.lua with luac -p validation",
        "Сохраняется в ~/.config/hypr/config/workspaces.lua с проверкой luac -p",
    )));
    ws_sub.add_css_class("card-muted");
    ws_sub.set_xalign(0.0);
    ws_sub.set_wrap(true);
    ws_title_box.append(&ws_sub);
    ws_card.append(&ws_title_box);

    let ws_list_box = Box::new(Orientation::Vertical, 8);
    let ws_loading = Label::new(Some(tr(
        lang,
        "Loading workspaces...",
        "Загрузка рабочих столов...",
    )));
    ws_loading.add_css_class("card-muted");
    ws_loading.set_xalign(0.0);
    ws_list_box.append(&ws_loading);
    ws_card.append(&ws_list_box);

    let ws_overflow_hint = Label::new(Some(tr(
        lang,
        "Note: Super+1..9 shortcuts cover the first 9 workspaces (1–9); workspaces 10+ are accessible via Super+Ctrl+Arrows or the panel.",
        "Подсказка: хоткеи Super+1..9 покрывают первые 9 рабочих столов (1–9); столы 10+ доступны через Super+Ctrl+Стрелки или панель.",
    )));
    ws_overflow_hint.add_css_class("card-muted");
    ws_overflow_hint.set_xalign(0.0);
    ws_overflow_hint.set_wrap(true);
    ws_overflow_hint.set_visible(false);
    ws_card.append(&ws_overflow_hint);

    root.append(&ws_card);

    // 2. Monitors card
    let mon_card = Box::new(Orientation::Vertical, 10);
    mon_card.add_css_class("setup-card");
    mon_card.set_vexpand(true);

    let mon_head = Box::new(Orientation::Vertical, 8);
    let mon_title_box = Box::new(Orientation::Vertical, 2);
    mon_title_box.set_hexpand(true);

    let mon_title = Label::new(Some(tr(
        lang,
        "Connected displays",
        "Подключённые мониторы",
    )));
    mon_title.add_css_class("card-title");
    mon_title.set_xalign(0.0);
    mon_title_box.append(&mon_title);

    let managed_overlay = is_managed_monitors_overlay(&paths);
    let mon_sub_text = if managed_overlay {
        tr(
            lang,
            "Managed by overlay (monitors.lua is a symlink / workspace rules), overwriting disabled",
            "Управляется оверлеем (monitors.lua — симлинк / правила воркспейсов), перезапись отключена",
        )
    } else {
        tr(
            lang,
            "Saved to ~/.config/hypr/config/monitors.lua with luac -p validation",
            "Сохраняется в ~/.config/hypr/config/monitors.lua с проверкой luac -p",
        )
    };
    let mon_sub = Label::new(Some(mon_sub_text));
    mon_sub.add_css_class("card-muted");
    mon_sub.set_xalign(0.0);
    mon_sub.set_wrap(true);
    mon_title_box.append(&mon_sub);
    mon_head.append(&mon_title_box);

    let mon_actions = Box::new(Orientation::Horizontal, 6);
    mon_actions.set_halign(Align::Start);

    let refresh_btn = crate::ui::icon_button("󰑐", tr(lang, "Refresh", "Обновить"));
    refresh_btn.add_css_class("btn-secondary");
    mon_actions.append(&refresh_btn);

    let open_cfg_btn = crate::ui::icon_button("󰏫", tr(lang, "Open config", "Конфиг"));
    open_cfg_btn.add_css_class("btn-secondary");
    open_cfg_btn.set_tooltip_text(Some(tr(
        lang,
        "Open ~/.config/hypr/config/monitors.lua in default editor",
        "Открыть ~/.config/hypr/config/monitors.lua в редакторе",
    )));
    {
        let paths_clone = paths.clone();
        open_cfg_btn.connect_clicked(move |_| {
            let p = paths_clone.monitors_lua_path();
            if !p.exists() {
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(
                    &p,
                    "-- Universal monitor configuration\nhl.monitor({\n    output   = \"\",\n    mode     = \"preferred\",\n    position = \"auto\",\n    scale    = 1.0,\n})\n",
                );
            }
            std::thread::spawn(move || {
                if let Ok(mut child) = std::process::Command::new("xdg-open").arg(&p).spawn() {
                    let _ = child.wait();
                }
            });
        });
    }
    mon_actions.append(&open_cfg_btn);
    mon_head.append(&mon_actions);
    mon_card.append(&mon_head);

    // Layout preset bar
    let preset_row = Box::new(Orientation::Horizontal, 6);
    preset_row.set_halign(Align::Start);
    preset_row.set_valign(Align::Center);
    let preset_lbl = Label::new(Some(tr(lang, "Layout:", "Расположение:")));
    preset_lbl.add_css_class("card-meta");
    preset_row.append(&preset_lbl);

    let btn_auto = Button::with_label(tr(lang, "Auto", "Авто"));
    let btn_htop = Button::with_label(tr(lang, "Side by side (top)", "Рядом (верх)"));
    let btn_hbot = Button::with_label(tr(lang, "Side by side (bottom)", "Рядом (низ)"));
    let btn_vert = Button::with_label(tr(lang, "Vertical", "Вертикально"));
    for b in [&btn_auto, &btn_htop, &btn_hbot, &btn_vert] {
        b.add_css_class("btn-secondary");
        if managed_overlay {
            b.set_sensitive(false);
        }
        preset_row.append(b);
    }
    mon_card.append(&preset_row);

    // Visual preview strip
    let preview_box = FlowBox::new();
    preview_box.set_selection_mode(SelectionMode::None);
    preview_box.set_min_children_per_line(1);
    preview_box.set_max_children_per_line(4);
    preview_box.set_row_spacing(8);
    preview_box.set_column_spacing(8);
    preview_box.add_css_class("layout-preview");
    mon_card.append(&preview_box);

    // Scrollable monitor cards container
    let list_box = Box::new(Orientation::Vertical, 8);
    mon_card.append(&list_box);

    // Bottom action row for monitors
    let action_row = Box::new(Orientation::Horizontal, 8);
    let save_btn = crate::ui::icon_button("󰄬", tr(lang, "Save & Apply", "Сохранить и применить"));
    save_btn.add_css_class("btn-primary");
    if managed_overlay {
        save_btn.set_sensitive(false);
    }
    action_row.append(&save_btn);

    let reset_btn = Button::with_label(tr(
        lang,
        "Reset to auto-detect",
        "Сбросить на автоопределение",
    ));
    reset_btn.add_css_class("btn-danger");
    if managed_overlay {
        reset_btn.set_sensitive(false);
    }
    action_row.append(&reset_btn);
    mon_card.append(&action_row);

    root.append(&mon_card);

    let live_monitors: Rc<RefCell<Vec<HyprMonitor>>> = Rc::new(RefCell::new(Vec::new()));
    let row_widgets: Rc<RefCell<Vec<MonitorRowWidgets>>> = Rc::new(RefCell::new(Vec::new()));
    let ws_allocations: Rc<RefCell<Vec<MonitorWorkspaces>>> = Rc::new(RefCell::new(Vec::new()));
    let ws_save_gen: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let rebuild_ws_rows = {
        let ws_list_box_w = ws_list_box.downgrade();
        let ws_overflow_w = ws_overflow_hint.downgrade();
        let ws_allocations = ws_allocations.clone();
        let ws_save_gen = ws_save_gen.clone();
        let paths = paths.clone();
        let status_cb = status_cb.clone();
        Rc::new(move || {
            let (Some(ws_list_box), Some(overflow_lbl)) =
                (ws_list_box_w.upgrade(), ws_overflow_w.upgrade())
            else {
                return;
            };
            while let Some(child) = ws_list_box.first_child() {
                ws_list_box.remove(&child);
            }

            let allocs = ws_allocations.borrow().clone();
            let ranges = workspace_ranges(&allocs);
            let total_ws: u16 = allocs.iter().map(|a| u16::from(a.count)).sum();
            overflow_lbl.set_visible(total_ws > 9);

            let range_labels: Rc<RefCell<Vec<Label>>> = Rc::new(RefCell::new(Vec::new()));

            for (idx, (alloc, (_, start_ws, end_ws))) in
                allocs.iter().zip(ranges.iter()).enumerate()
            {
                let row = Box::new(Orientation::Horizontal, 10);
                let range_lbl = Label::new(Some(&format_ws_range_label(
                    &alloc.output,
                    *start_ws,
                    *end_ws,
                    lang,
                )));
                range_lbl.add_css_class("card-meta");
                range_lbl.set_xalign(0.0);
                range_lbl.set_hexpand(true);
                range_lbl.set_valign(Align::Center);
                range_labels.borrow_mut().push(range_lbl.clone());
                row.append(&range_lbl);

                let seg = Box::new(Orientation::Horizontal, 2);
                seg.add_css_class("seg-group");
                seg.set_halign(Align::End);
                seg.set_valign(Align::Center);

                let row_buttons: Rc<RefCell<Vec<(u8, Button)>>> = Rc::new(RefCell::new(Vec::new()));
                for n in MIN_WORKSPACES_PER_MONITOR..=MAX_WORKSPACES_PER_MONITOR {
                    let btn = Button::with_label(&n.to_string());
                    btn.add_css_class("seg-btn");
                    btn.add_css_class("ws-seg-btn");
                    if n == alloc.count {
                        btn.add_css_class("active");
                    }
                    row_buttons.borrow_mut().push((n, btn.clone()));
                    seg.append(&btn);
                }

                for (n, btn) in row_buttons.borrow().iter() {
                    let n = *n;
                    let ws_allocs_c = ws_allocations.clone();
                    let row_btns_c = row_buttons.clone();
                    let range_lbls_c = range_labels.clone();
                    let overflow_w = ws_overflow_w.clone();
                    let ws_gen_c = ws_save_gen.clone();
                    let paths_c = paths.clone();
                    let status_c = status_cb.clone();
                    let list_w = ws_list_box_w.clone();

                    btn.connect_clicked(move |_| {
                        let snapshot = {
                            let mut guard = ws_allocs_c.borrow_mut();
                            if let Some(entry) = guard.get_mut(idx) {
                                entry.count = n;
                            }
                            guard.clone()
                        };

                        for (val, b) in row_btns_c.borrow().iter() {
                            if *val == n {
                                b.add_css_class("active");
                            } else {
                                b.remove_css_class("active");
                            }
                        }

                        let new_ranges = workspace_ranges(&snapshot);
                        for (lbl, (out, s, e)) in
                            range_lbls_c.borrow().iter().zip(new_ranges.iter())
                        {
                            lbl.set_text(&format_ws_range_label(out, *s, *e, lang));
                        }
                        let new_total: u16 = snapshot.iter().map(|a| u16::from(a.count)).sum();
                        if let Some(ov) = overflow_w.upgrade() {
                            ov.set_visible(new_total > 9);
                        }

                        let next_save = ws_gen_c.get().wrapping_add(1);
                        ws_gen_c.set(next_save);
                        let paths_bg = paths_c.clone();
                        let ws_gen_bg = ws_gen_c.clone();
                        let list_w2 = list_w.clone();
                        let status_c2 = status_c.clone();
                        let hold = gtk4::gio::Application::default().map(|a| a.hold());
                        glib::MainContext::default().spawn_local(async move {
                            let _hold = hold;
                            let res = gtk4::gio::spawn_blocking(move || {
                                save_and_reload_workspaces(&paths_bg, &snapshot)
                            })
                            .await;
                            if list_w2.upgrade().is_none() || ws_gen_bg.get() != next_save {
                                return;
                            }
                            match res {
                                Ok(Ok(())) => status_c2.ok(tr(
                                    lang,
                                    "Workspaces saved to workspaces.lua and applied",
                                    "Рабочие столы сохранены в workspaces.lua и применены",
                                )),
                                Ok(Err(e)) => status_c2.error(&e),
                                Err(e) => status_c2.error(&format!("Task error: {e:?}")),
                            }
                        });
                    });
                }

                row.append(&seg);
                ws_list_box.append(&row);
            }
        })
    };

    let read_current_configs = {
        let row_widgets = row_widgets.clone();
        move || -> Vec<MonitorConfig> {
            row_widgets
                .borrow()
                .iter()
                .map(|w| {
                    let res_idx = w.res_dd.selected() as usize;
                    let res = w
                        .modes
                        .get(res_idx)
                        .map(|m| m.resolution.as_str())
                        .unwrap_or("preferred");
                    let mode = if res == "preferred" {
                        "preferred".to_string()
                    } else {
                        let hz_idx = w.hz_dd.selected() as usize;
                        let hz_opts = w.current_hz_options.borrow();
                        if let Some(hz) = hz_opts.get(hz_idx) {
                            if hz == "Auto" {
                                res.to_string()
                            } else {
                                format!("{res}@{hz}")
                            }
                        } else {
                            res.to_string()
                        }
                    };

                    let scale_idx = w.scale_dd.selected() as usize;
                    let scale = w.scale_options.get(scale_idx).copied().unwrap_or(1.0);
                    let pos_raw = w.pos_entry.text().trim().to_string();
                    let position = if pos_raw.is_empty() {
                        "auto".to_string()
                    } else {
                        pos_raw
                    };
                    MonitorConfig {
                        output: w.output.clone(),
                        mode,
                        position,
                        scale,
                        vrr: w.vrr_switch.is_active(),
                    }
                })
                .collect()
        }
    };

    let rebuild_preview = {
        let preview_box_w = preview_box.downgrade();
        let live_monitors = live_monitors.clone();
        move |configs: &[MonitorConfig]| {
            let Some(preview_box) = preview_box_w.upgrade() else {
                return;
            };
            while let Some(child) = preview_box.first_child() {
                preview_box.remove(&child);
            }
            if configs.is_empty() {
                let lbl = Label::new(Some(tr(
                    lang,
                    "No displays detected (no response from hyprctl)",
                    "Мониторы не обнаружены (нет ответа hyprctl)",
                )));
                lbl.add_css_class("card-muted");
                preview_box.insert(&lbl, -1);
                return;
            }
            let live = live_monitors.borrow();
            for cfg in configs {
                let card = Box::new(Orientation::Vertical, 2);
                card.add_css_class("mon-box");
                if live
                    .iter()
                    .find(|m| m.name == cfg.output)
                    .is_some_and(|m| m.focused)
                {
                    card.add_css_class("focused");
                }
                let title = Label::new(Some(&cfg.output));
                title.add_css_class("card-title");
                title.set_xalign(0.0);
                card.append(&title);

                let details = Label::new(Some(&format!(
                    "{} · ×{} · {}",
                    cfg.mode,
                    format_scale(cfg.scale),
                    cfg.position
                )));
                details.add_css_class("card-muted");
                details.set_xalign(0.0);
                card.append(&details);
                preview_box.insert(&card, -1);
            }
        }
    };

    let displays_dirty = Rc::new(Cell::new(false));
    let populate = {
        let list_box_w = list_box.downgrade();
        let preview_box_w = preview_box.downgrade();
        let win_w = win.downgrade();
        let refresh_btn_w = refresh_btn.downgrade();
        let live_monitors = live_monitors.clone();
        let row_widgets = row_widgets.clone();
        let generation = generation.clone();
        let paths = paths.clone();
        let status_cb = status_cb.clone();
        let rebuild_preview = rebuild_preview.clone();
        let rebuild_ws_rows = rebuild_ws_rows.clone();
        let ws_allocations = ws_allocations.clone();
        let read_current_configs = read_current_configs.clone();
        let displays_dirty = displays_dirty.clone();

        Rc::new(move || {
            let my_gen = generation.get().wrapping_add(1);
            generation.set(my_gen);

            let (Some(list_box), Some(refresh_btn)) =
                (list_box_w.upgrade(), refresh_btn_w.upgrade())
            else {
                return;
            };

            refresh_btn.set_sensitive(false);
            if list_box.first_child().is_none() {
                let loading = Label::new(Some(tr(
                    lang,
                    "Loading displays...",
                    "Загрузка мониторов...",
                )));
                loading.add_css_class("card-muted");
                loading.set_margin_top(18);
                list_box.append(&loading);
            }

            let list_box_w = list_box_w.clone();
            let preview_box_w = preview_box_w.clone();
            let win_w = win_w.clone();
            let refresh_btn_w = refresh_btn_w.clone();
            let live_monitors = live_monitors.clone();
            let row_widgets = row_widgets.clone();
            let generation = generation.clone();
            let paths_bg = paths.clone();
            let status_cb = status_cb.clone();
            let rebuild_preview = rebuild_preview.clone();
            let rebuild_ws_rows = rebuild_ws_rows.clone();
            let ws_allocations = ws_allocations.clone();
            let read_current_configs = read_current_configs.clone();
            let displays_dirty = displays_dirty.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let live_res = query_hypr_monitors();
                    let saved = std::fs::read_to_string(paths_bg.monitors_lua_path())
                        .or_else(|_| std::fs::read_to_string(paths_bg.monitors_local_path()))
                        .map(|s| parse_monitors_lua(&s))
                        .unwrap_or_default();
                    let (parsed_ws, legacy_ws_count) = load_workspaces_state(&paths_bg);
                    let (live, err) = match live_res {
                        Ok(m) => (m, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    let configs = merge_monitors(&live, &saved);
                    let ws_allocs =
                        resolve_monitor_workspaces(&live, &parsed_ws, legacy_ws_count);
                    (live, configs, ws_allocs, err)
                })
                .await;

                if generation.get() != my_gen {
                    return;
                }

                let (Some(list_box), Some(_preview_box), Some(win), Some(refresh_btn)) = (
                    list_box_w.upgrade(),
                    preview_box_w.upgrade(),
                    win_w.upgrade(),
                    refresh_btn_w.upgrade(),
                ) else {
                    return;
                };
                refresh_btn.set_sensitive(true);

                let Ok((live, configs, ws_allocs, err)) = res else {
                    return;
                };
                if let Some(e) = err {
                    status_cb.warn(&e);
                }

                *ws_allocations.borrow_mut() = ws_allocs;
                rebuild_ws_rows();

                while let Some(child) = list_box.first_child() {
                    list_box.remove(&child);
                }
                row_widgets.borrow_mut().clear();
                *live_monitors.borrow_mut() = live.clone();

                if configs.is_empty() {
                    let empty = Label::new(Some(tr(
                        lang,
                        "Could not get display list from hyprctl monitors -j",
                        "Не удалось получить список мониторов от hyprctl monitors -j",
                    )));
                    empty.add_css_class("card-muted");
                    empty.set_margin_top(18);
                    list_box.append(&empty);
                    rebuild_preview(&[]);
                    return;
                }

                for cfg in &configs {
                    let live_m = live.iter().find(|m| m.name == cfg.output);
                    let card = Box::new(Orientation::Vertical, 8);
                    card.add_css_class("setup-subcard");

                    // Card header
                    let hdr = Box::new(Orientation::Horizontal, 8);
                    let name_lbl = Label::new(Some(&cfg.output));
                    name_lbl.add_css_class("card-title");
                    name_lbl.set_xalign(0.0);
                    hdr.append(&name_lbl);

                    if let Some(lm) = live_m {
                        let desc = Label::new(Some(&format!(
                            "{} ({}x{}@{:.0}Hz)",
                            lm.description, lm.width, lm.height, lm.refresh_rate
                        )));
                        desc.add_css_class("card-muted");
                        desc.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        desc.set_hexpand(true);
                        desc.set_xalign(0.0);
                        hdr.append(&desc);

                        if lm.focused {
                            let pill = Label::new(Some(tr(lang, "Active", "Активный")));
                            pill.add_css_class("pill");
                            pill.add_css_class("pill-ok");
                            hdr.append(&pill);
                        }
                    }
                    card.append(&hdr);

                    // Controls FlowBox (adapts cleanly to narrow tiling windows)
                    let controls = FlowBox::new();
                    controls.set_selection_mode(SelectionMode::None);
                    controls.set_min_children_per_line(1);
                    controls.set_max_children_per_line(3);
                    controls.set_row_spacing(8);
                    controls.set_column_spacing(10);

                    // Split Mode into Resolution and Refresh Rate dropdowns
                    let mut raw_modes = vec!["preferred".to_string()];
                    if let Some(lm) = live_m {
                        for m in &lm.available_modes {
                            if !raw_modes.contains(m) {
                                raw_modes.push(m.clone());
                            }
                        }
                    }
                    if !raw_modes.contains(&cfg.mode) {
                        raw_modes.push(cfg.mode.clone());
                    }

                    let mode_mappings = group_available_modes(&raw_modes);
                    let res_options: Vec<String> =
                        mode_mappings.iter().map(|m| m.resolution.clone()).collect();
                    let res_labels: Vec<String> = res_options
                        .iter()
                        .map(|r| {
                            if r == "preferred" {
                                tr(lang, "preferred (Auto)", "preferred (Авто)").to_string()
                            } else {
                                r.clone()
                            }
                        })
                        .collect();
                    let res_refs: Vec<&str> = res_labels.iter().map(|s| s.as_str()).collect();

                    let (curr_res, curr_hz) = if cfg.mode == "preferred" {
                        ("preferred".to_string(), "Auto".to_string())
                    } else if let Some((r, h)) = cfg.mode.split_once('@') {
                        (r.to_string(), h.to_string())
                    } else {
                        (cfg.mode.clone(), "Auto".to_string())
                    };

                    let res_idx = res_options.iter().position(|r| r == &curr_res).unwrap_or(0);
                    let res_dd =
                        DropDown::new(Some(StringList::new(&res_refs)), gtk4::Expression::NONE);
                    res_dd.add_css_class("setup-dropdown");
                    res_dd.set_selected(res_idx as u32);
                    res_dd.set_hexpand(true);

                    let current_hz_options = Rc::new(RefCell::new(
                        mode_mappings
                            .get(res_idx)
                            .map(|m| m.refresh_rates.clone())
                            .unwrap_or_else(|| vec!["Auto".to_string()]),
                    ));

                    let make_hz_labels = move |hzs: &[String]| -> Vec<String> {
                        hzs.iter()
                            .map(|h| {
                                if h == "Auto" {
                                    tr(lang, "Auto Hz", "Авто Гц").to_string()
                                } else {
                                    let num =
                                        h.trim_end_matches("Hz").split('.').next().unwrap_or(h);
                                    format!("{num} Hz ({h})")
                                }
                            })
                            .collect()
                    };

                    let initial_hzs = current_hz_options.borrow().clone();
                    let hz_labels = make_hz_labels(&initial_hzs);
                    let hz_refs: Vec<&str> = hz_labels.iter().map(|s| s.as_str()).collect();
                    let hz_dd =
                        DropDown::new(Some(StringList::new(&hz_refs)), gtk4::Expression::NONE);
                    hz_dd.add_css_class("setup-dropdown");
                    let hz_idx = initial_hzs.iter().position(|h| h == &curr_hz).unwrap_or(0);
                    hz_dd.set_selected(hz_idx as u32);
                    hz_dd.set_sensitive(curr_res != "preferred" && !managed_overlay);

                    // Wire dynamic refresh rate filtering on resolution change
                    {
                        let mode_mappings = mode_mappings.clone();
                        let hz_dd = hz_dd.clone();
                        let current_hz_options = current_hz_options.clone();
                        let rebuild_preview_c = rebuild_preview.clone();
                        let read_c = read_current_configs.clone();
                        let dirty_c = displays_dirty.clone();
                        res_dd.connect_selected_notify(move |dd| {
                            dirty_c.set(true);
                            let sel_res_idx = dd.selected() as usize;
                            let mapping = mode_mappings.get(sel_res_idx);
                            let new_hzs = mapping
                                .map(|m| m.refresh_rates.clone())
                                .unwrap_or_else(|| vec!["Auto".to_string()]);
                            *current_hz_options.borrow_mut() = new_hzs.clone();
                            let labels = make_hz_labels(&new_hzs);
                            let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                            hz_dd.set_model(Some(&StringList::new(&refs)));
                            hz_dd.set_selected(0);
                            let is_pref =
                                mapping.map(|m| m.resolution == "preferred").unwrap_or(false);
                            hz_dd.set_sensitive(!is_pref && !managed_overlay);
                            rebuild_preview_c(&read_c());
                        });
                    }

                    controls.insert(
                        &labeled_field(tr(lang, "Resolution", "Разрешение"), &res_dd),
                        -1,
                    );
                    controls.insert(
                        &labeled_field(tr(lang, "Refresh rate", "Частота"), &hz_dd),
                        -1,
                    );

                    // Scale dropdown
                    let mut scale_options = vec![1.0, 1.25, 1.5, 1.75, 2.0];
                    if !scale_options
                        .iter()
                        .any(|&s| (s - cfg.scale).abs() < 0.01)
                    {
                        scale_options.push(cfg.scale);
                        scale_options.sort_by(|a, b| a.total_cmp(b));
                    }
                    let scale_labels: Vec<String> =
                        scale_options.iter().map(|&s| format_scale(s)).collect();
                    let scale_refs: Vec<&str> = scale_labels.iter().map(|s| s.as_str()).collect();
                    let scale_dd =
                        DropDown::new(Some(StringList::new(&scale_refs)), gtk4::Expression::NONE);
                    scale_dd.add_css_class("setup-dropdown");
                    let scale_idx = scale_options
                        .iter()
                        .position(|&s| (s - cfg.scale).abs() < 0.01)
                        .unwrap_or(0);
                    scale_dd.set_selected(scale_idx as u32);
                    controls.insert(&labeled_field(tr(lang, "Scale", "Масштаб"), &scale_dd), -1);

                    // Position entry
                    let pos_entry = Entry::new();
                    pos_entry.add_css_class("setup-entry");
                    pos_entry.set_width_chars(10);
                    pos_entry.set_text(&cfg.position);
                    controls.insert(
                        &labeled_field(tr(lang, "Position (XxY)", "Позиция (XxY)"), &pos_entry),
                        -1,
                    );

                    // VRR switch
                    let vrr_switch = Switch::new();
                    vrr_switch.add_css_class("setup-switch");
                    vrr_switch.set_active(cfg.vrr);
                    vrr_switch.set_valign(Align::Center);
                    vrr_switch.set_halign(Align::Start);
                    controls.insert(&labeled_field("VRR", &vrr_switch), -1);

                    if managed_overlay {
                        res_dd.set_sensitive(false);
                        hz_dd.set_sensitive(false);
                        scale_dd.set_sensitive(false);
                        pos_entry.set_sensitive(false);
                        vrr_switch.set_sensitive(false);
                    }

                    card.append(&controls);
                    list_box.append(&card);

                    // Keep preview live when editing
                    let rebuild_preview_c = rebuild_preview.clone();
                    let read_c = read_current_configs.clone();
                    let dirty_c = displays_dirty.clone();
                    hz_dd.connect_selected_notify(move |_| {
                        dirty_c.set(true);
                        rebuild_preview_c(&read_c());
                    });

                    let rebuild_preview_c = rebuild_preview.clone();
                    let read_c = read_current_configs.clone();
                    let win_w_c = win.downgrade();
                    let dirty_c = displays_dirty.clone();
                    scale_dd.connect_selected_notify(move |_| {
                        dirty_c.set(true);
                        rebuild_preview_c(&read_c());
                        if let Some(w) = win_w_c.upgrade() {
                            clamp_window_to_screen(&w);
                        }
                    });

                    let rebuild_preview_c = rebuild_preview.clone();
                    let read_c = read_current_configs.clone();
                    let dirty_c = displays_dirty.clone();
                    pos_entry.connect_changed(move |_| {
                        dirty_c.set(true);
                        rebuild_preview_c(&read_c());
                    });

                    let dirty_c = displays_dirty.clone();
                    vrr_switch.connect_state_set(move |_, _| {
                        dirty_c.set(true);
                        glib::Propagation::Proceed
                    });

                    row_widgets.borrow_mut().push(MonitorRowWidgets {
                        output: cfg.output.clone(),
                        modes: mode_mappings,
                        res_dd,
                        hz_dd,
                        current_hz_options,
                        scale_options,
                        scale_dd,
                        pos_entry,
                        vrr_switch,
                    });
                }

                rebuild_preview(&configs);
            });
        })
    };

    {
        let gen_destroy = generation.clone();
        let row_widgets_destroy = row_widgets.clone();
        root.connect_destroy(move |_| {
            gen_destroy.set(gen_destroy.get().wrapping_add(1));
            row_widgets_destroy.borrow_mut().clear();
        });
    }

    populate();

    // Preset click wiring
    for (btn, preset) in [
        (btn_auto, LayoutPreset::Auto),
        (btn_htop, LayoutPreset::HorizontalTop),
        (btn_hbot, LayoutPreset::HorizontalBottom),
        (btn_vert, LayoutPreset::Vertical),
    ] {
        let read_current_configs = read_current_configs.clone();
        let live_monitors = live_monitors.clone();
        let row_widgets = row_widgets.clone();
        let rebuild_preview = rebuild_preview.clone();
        let dirty_c = displays_dirty.clone();
        btn.connect_clicked(move |_| {
            dirty_c.set(true);
            let mut configs = read_current_configs();
            apply_layout_preset(&mut configs, &live_monitors.borrow(), preset);
            for (w, cfg) in row_widgets.borrow().iter().zip(configs.iter()) {
                w.pos_entry.set_text(&cfg.position);
            }
            rebuild_preview(&configs);
        });
    }

    // Refresh
    {
        let populate = populate.clone();
        let status_cb = status_cb.clone();
        let displays_dirty = displays_dirty.clone();
        refresh_btn.connect_clicked(move |_| {
            displays_dirty.set(false);
            populate();
            status_cb.ok(tr(lang, "Display list refreshed", "Список мониторов обновлён"));
        });
    }

    // Save & Apply
    let apply_displays = {
        let read_current_configs = read_current_configs.clone();
        let paths = paths.clone();
        let populate = populate.clone();
        let win_c = win.clone();
        let displays_dirty = displays_dirty.clone();
        Rc::new(move |only_dirty: bool| -> Result<(), String> {
            if is_managed_monitors_overlay(&paths) || (only_dirty && !displays_dirty.get()) {
                return Ok(());
            }
            let configs = read_current_configs();
            if configs.is_empty() {
                return Ok(());
            }
            for cfg in &configs {
                if !is_valid_monitor_position(&cfg.position) {
                    return Err(match lang {
                        Lang::En => format!(
                            "Invalid position '{}' for {} (expected 'auto', 'auto-*', or 'XxY')",
                            cfg.position, cfg.output
                        ),
                        Lang::Ru => format!(
                            "Некорректная позиция «{}» для {} (ожидается 'auto', 'auto-*' или 'XxY')",
                            cfg.position, cfg.output
                        ),
                    });
                }
            }
            save_and_reload_monitors(&paths, &configs)?;
            displays_dirty.set(false);
            clamp_window_to_screen(&win_c);
            populate();
            Ok(())
        })
    };

    let save_fn: Rc<dyn Fn() -> Result<(), String>> = {
        let apply_displays = apply_displays.clone();
        Rc::new(move || apply_displays(true))
    };

    // Local Save & Apply
    {
        let apply_displays = apply_displays.clone();
        let status_cb = status_cb.clone();
        save_btn.connect_clicked(move |_| match apply_displays(false) {
            Ok(()) => status_cb.ok(tr(
                lang,
                "Display settings saved and applied",
                "Настройки мониторов сохранены и применены",
            )),
            Err(e) => status_cb.error(&e),
        });
    }

    // Reset to auto-detection
    {
        let paths = paths.clone();
        let status_cb = status_cb.clone();
        let populate = populate.clone();
        let win_c = win.clone();
        let displays_dirty = displays_dirty.clone();
        reset_btn.connect_clicked(move |_| match reset_monitors_to_auto(&paths) {
            Ok(()) => {
                displays_dirty.set(false);
                clamp_window_to_screen(&win_c);
                status_cb.ok(tr(
                    lang,
                    "Display config reset to auto-detect",
                    "Конфиг мониторов сброшен на автоопределение",
                ));
                populate();
            }
            Err(e) => status_cb.error(&e),
        });
    }

    scroll.set_child(Some(&root));
    (scroll, save_fn)
}

fn labeled_field(label: &str, widget: &impl IsA<gtk4::Widget>) -> Box {
    let bx = Box::new(Orientation::Vertical, 4);
    let lbl = Label::new(Some(label));
    lbl.add_css_class("card-muted");
    lbl.set_xalign(0.0);
    bx.append(&lbl);
    bx.append(widget);
    bx
}
