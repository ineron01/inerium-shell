use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DropDown, Entry, FlowBox, Label, Orientation, Scale, SelectionMode,
    StringList, Switch, glib,
};

use crate::i18n::{Lang, tr};
use crate::model::{InputOverrides, SetupPaths, parse_inputs_lua_with_fallback};
use crate::system::{query_live_inputs, reset_input_overrides, save_inputs_and_reload};
use crate::ui::StatusCallback;

pub const KB_TOGGLE_OPTIONS: &[(&str, &str, &str)] = &[
    ("grp:alt_shift_toggle", "Alt + Shift (Default)", "Alt + Shift (По умолчанию)"),
    ("grp:caps_toggle", "Caps Lock", "Caps Lock"),
    ("grp:ctrl_shift_toggle", "Ctrl + Shift", "Ctrl + Shift"),
    ("grp:win_space_toggle", "Super + Space", "Super + Space"),
];

pub fn build_input_overrides_card(
    paths: &SetupPaths,
    status_cb: &StatusCallback,
    lang: Lang,
) -> (Box, Rc<dyn Fn() -> Result<(), String>>) {
    // 3. Keyboard, Mouse & Touchpad Overrides Card
    let ovr_card = Box::new(Orientation::Vertical, 10);
    ovr_card.add_css_class("setup-card");

    let ovr_head = Box::new(Orientation::Vertical, 6);
    let ovr_title_box = Box::new(Orientation::Vertical, 2);
    ovr_title_box.set_hexpand(true);

    let ovr_title = Label::new(Some(tr(
        lang,
        "Input & keyboard settings",
        "Настройки клавиатуры и ввода",
    )));
    ovr_title.add_css_class("card-title");
    ovr_title.set_xalign(0.0);
    ovr_title_box.append(&ovr_title);

    let ovr_sub = Label::new(Some(tr(
        lang,
        "Saved to ~/.config/hypr/config/input.lua",
        "Сохраняется в ~/.config/hypr/config/input.lua",
    )));
    ovr_sub.add_css_class("card-muted");
    ovr_sub.set_xalign(0.0);
    ovr_sub.set_wrap(true);
    ovr_title_box.append(&ovr_sub);
    ovr_head.append(&ovr_title_box);

    let open_binds_btn = Button::builder()
        .label(tr(lang, "󰌌 Keybinds", "󰌌 Хоткеи"))
        .build();
    open_binds_btn.add_css_class("flat-btn");
    open_binds_btn.set_halign(Align::Start);
    open_binds_btn.set_tooltip_text(Some(tr(
        lang,
        "Open ~/.config/hypr/config/keybinds.lua in default editor",
        "Открыть ~/.config/hypr/config/keybinds.lua в редакторе",
    )));
    {
        let paths_clone = paths.clone();
        open_binds_btn.connect_clicked(move |_| {
            let p = paths_clone.keybinds_lua_path();
            if p.exists() {
                std::thread::spawn(move || {
                    if let Ok(mut child) = std::process::Command::new("xdg-open").arg(&p).spawn() {
                        let _ = child.wait();
                    }
                });
            }
        });
    }
    ovr_head.append(&open_binds_btn);
    ovr_card.append(&ovr_head);

    let default_inputs = InputOverrides::default();
    let syncing = Rc::new(Cell::new(false));
    let loaded = Rc::new(Cell::new(false));
    let generation = Rc::new(Cell::new(0u64));

    // --- Section: Keyboard ---
    let kb_section = Box::new(Orientation::Vertical, 6);
    kb_section.add_css_class("setup-subcard");

    let kb_sec_title = Label::new(Some(tr(lang, "Keyboard layout & shortcuts", "Раскладка клавиатуры и хоткеи")));
    kb_sec_title.add_css_class("card-meta");
    kb_sec_title.set_xalign(0.0);
    kb_section.append(&kb_sec_title);

    let kb_row = Box::new(Orientation::Vertical, 8);
    let kb_layout_box = Box::new(Orientation::Vertical, 4);
    kb_layout_box.set_hexpand(true);
    let kb_lbl = Label::new(Some(tr(
        lang,
        "Layouts (kb_layout)",
        "Раскладки (kb_layout)",
    )));
    kb_lbl.add_css_class("card-muted");
    kb_lbl.set_xalign(0.0);
    kb_layout_box.append(&kb_lbl);

    let kb_entry_row = Box::new(Orientation::Vertical, 6);
    let kb_entry = Entry::new();
    kb_entry.add_css_class("setup-entry");
    kb_entry.set_hexpand(true);
    kb_entry.set_text(&default_inputs.kb_layout);
    kb_entry_row.append(&kb_entry);

    let kb_presets_row = Box::new(Orientation::Horizontal, 6);
    kb_presets_row.set_halign(Align::Start);
    for preset in ["us,ru", "us", "us,ru,ua"] {
        let pbtn = Button::with_label(preset);
        pbtn.add_css_class("btn-secondary");
        let e_clone = kb_entry.clone();
        pbtn.connect_clicked(move |_| e_clone.set_text(preset));
        kb_presets_row.append(&pbtn);
    }
    kb_entry_row.append(&kb_presets_row);
    kb_layout_box.append(&kb_entry_row);
    kb_row.append(&kb_layout_box);

    // Layout switch shortcut dropdown
    let opt_box = Box::new(Orientation::Vertical, 4);
    let opt_lbl = Label::new(Some(tr(
        lang,
        "Layout switch shortcut",
        "Переключение раскладки",
    )));
    opt_lbl.add_css_class("card-muted");
    opt_lbl.set_xalign(0.0);
    opt_box.append(&opt_lbl);

    let inputs_dirty = Rc::new(Cell::new(false));

    let kb_opt_values: Vec<String> = KB_TOGGLE_OPTIONS
        .iter()
        .map(|(val, _, _)| (*val).to_string())
        .collect();
    let opt_labels: Vec<String> = KB_TOGGLE_OPTIONS
        .iter()
        .map(|(_, en, ru)| tr(lang, en, ru).to_string())
        .collect();
    let kb_opt_values = Rc::new(RefCell::new(kb_opt_values));
    let opt_label_refs: Vec<&str> = opt_labels.iter().map(|s| s.as_str()).collect();
    let opt_dd = DropDown::new(Some(StringList::new(&opt_label_refs)), gtk4::Expression::NONE);
    opt_dd.add_css_class("setup-dropdown");
    let opt_idx = kb_opt_values
        .borrow()
        .iter()
        .position(|val| val == &default_inputs.kb_options)
        .unwrap_or(0);
    opt_dd.set_selected(opt_idx as u32);
    opt_box.append(&opt_dd);
    kb_row.append(&opt_box);
    kb_section.append(&kb_row);

    // Dynamic conflict warning
    let conflict_box = Box::new(Orientation::Vertical, 4);
    conflict_box.add_css_class("setup-subcard");
    conflict_box.set_margin_top(4);

    let conflict_warn_lbl = Label::new(Some(tr(
        lang,
        "󰀦 Super + Space is bound to layout toggle. You can change the Application Launcher shortcut manually in keybinds.lua (Keybinds button above).",
        "󰀦 Super + Space занят сменой языка. Хоткей лаунчера можно изменить вручную в keybinds.lua (кнопка «Хоткеи» выше).",
    )));
    conflict_warn_lbl.add_css_class("card-title");
    conflict_warn_lbl.set_xalign(0.0);
    conflict_warn_lbl.set_wrap(true);
    conflict_box.append(&conflict_warn_lbl);

    conflict_box.set_visible(default_inputs.kb_options == "grp:win_space_toggle");

    {
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();
        kb_entry.connect_changed(move |_| {
            if !syncing_c.get() {
                inputs_dirty_c.set(true);
            }
        });
    }

    {
        let conflict_box_c = conflict_box.clone();
        let kb_opt_values_c = kb_opt_values.clone();
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();
        opt_dd.connect_selected_notify(move |dd| {
            if !syncing_c.get() {
                inputs_dirty_c.set(true);
            }
            let idx = dd.selected() as usize;
            let is_win_space = kb_opt_values_c
                .borrow()
                .get(idx)
                .is_some_and(|s| s == "grp:win_space_toggle");
            conflict_box_c.set_visible(is_win_space);
        });
    }

    kb_section.append(&conflict_box);
    ovr_card.append(&kb_section);

    // --- Section: Mouse ---
    let mouse_section = Box::new(Orientation::Vertical, 6);
    mouse_section.add_css_class("setup-subcard");

    let mouse_sec_title = Label::new(Some(tr(lang, "Mouse settings", "Настройки мыши")));
    mouse_sec_title.add_css_class("card-meta");
    mouse_sec_title.set_xalign(0.0);
    mouse_section.append(&mouse_sec_title);

    // Sensitivity slider [-1.0 .. 1.0]
    let sens_box = Box::new(Orientation::Vertical, 4);
    let sens_lbl = Label::new(Some(tr(
        lang,
        "Sensitivity [-1.0 .. 1.0]:",
        "Чувствительность [-1.0 .. 1.0]:",
    )));
    sens_lbl.add_css_class("card-meta");
    sens_lbl.set_xalign(0.0);
    sens_box.append(&sens_lbl);

    let sens_row = Box::new(Orientation::Horizontal, 10);

    let sens_scale = Scale::with_range(Orientation::Horizontal, -1.0, 1.0, 0.05);
    sens_scale.set_hexpand(true);
    sens_scale.set_value(default_inputs.sensitivity);
    crate::ui::guard_scale_scroll(&sens_scale);
    sens_row.append(&sens_scale);

    let sens_val_lbl = Label::new(Some(&format!("{:.2}", default_inputs.sensitivity)));
    sens_val_lbl.add_css_class("card-meta");
    sens_val_lbl.set_width_chars(5);
    sens_row.append(&sens_val_lbl);

    let sens_reset_btn = Button::with_label("⟲ 0.0");
    sens_reset_btn.add_css_class("btn-secondary");
    sens_reset_btn.set_tooltip_text(Some(tr(lang, "Reset to default (0.0)", "Сбросить на 0.0")));
    {
        let sens_scale_c = sens_scale.clone();
        sens_reset_btn.connect_clicked(move |_| {
            sens_scale_c.set_value(0.0);
        });
    }
    sens_row.append(&sens_reset_btn);

    {
        let sens_val_lbl_c = sens_val_lbl.clone();
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();
        sens_scale.connect_value_changed(move |sc| {
            if !syncing_c.get() {
                inputs_dirty_c.set(true);
            }
            sens_val_lbl_c.set_text(&format!("{:.2}", sc.value()));
        });
    }
    sens_box.append(&sens_row);
    mouse_section.append(&sens_box);

    // Mouse Accel profile switch
    let sw_flat = make_switch_row(
        &mouse_section,
        tr(
            lang,
            "Flat profile (No acceleration — recommended for gaming)",
            "Без ускорения (Flat profile — идеально для игр)",
        ),
        default_inputs.accel_profile == "flat",
    );
    {
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();
        sw_flat.connect_state_set(move |_, _| {
            if !syncing_c.get() {
                inputs_dirty_c.set(true);
            }
            glib::Propagation::Proceed
        });
    }

    // Scroll speed slider [0.2 .. 3.0]
    let scroll_box = Box::new(Orientation::Vertical, 4);
    let scroll_lbl = Label::new(Some(tr(
        lang,
        "Scroll speed [0.2 .. 3.0]:",
        "Скорость прокрутки [0.2 .. 3.0]:",
    )));
    scroll_lbl.add_css_class("card-meta");
    scroll_lbl.set_xalign(0.0);
    scroll_box.append(&scroll_lbl);

    let scroll_row = Box::new(Orientation::Horizontal, 10);

    let scroll_scale = Scale::with_range(Orientation::Horizontal, 0.2, 3.0, 0.1);
    scroll_scale.set_hexpand(true);
    scroll_scale.set_value(default_inputs.scroll_factor);
    crate::ui::guard_scale_scroll(&scroll_scale);
    scroll_row.append(&scroll_scale);

    let scroll_val_lbl = Label::new(Some(&format!("{:.1}", default_inputs.scroll_factor)));
    scroll_val_lbl.add_css_class("card-meta");
    scroll_val_lbl.set_width_chars(5);
    scroll_row.append(&scroll_val_lbl);

    let scroll_reset_btn = Button::with_label("⟲ 1.0");
    scroll_reset_btn.add_css_class("btn-secondary");
    scroll_reset_btn.set_tooltip_text(Some(tr(lang, "Reset to default (1.0)", "Сбросить на 1.0")));
    {
        let scroll_scale_c = scroll_scale.clone();
        scroll_reset_btn.connect_clicked(move |_| {
            scroll_scale_c.set_value(1.0);
        });
    }
    scroll_row.append(&scroll_reset_btn);

    {
        let scroll_val_lbl_c = scroll_val_lbl.clone();
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();
        scroll_scale.connect_value_changed(move |sc| {
            if !syncing_c.get() {
                inputs_dirty_c.set(true);
            }
            scroll_val_lbl_c.set_text(&format!("{:.1}", sc.value()));
        });
    }
    scroll_box.append(&scroll_row);
    mouse_section.append(&scroll_box);

    ovr_card.append(&mouse_section);

    // --- Section: Touchpad ---
    let tp_section = Box::new(Orientation::Vertical, 6);
    tp_section.add_css_class("setup-subcard");

    let tp_sec_title = Label::new(Some(tr(lang, "Touchpad settings", "Настройки тачпада")));
    tp_sec_title.add_css_class("card-meta");
    tp_sec_title.set_xalign(0.0);
    tp_section.append(&tp_sec_title);

    let sw_natural = make_switch_row(
        &tp_section,
        tr(
            lang,
            "Natural scrolling (content follows fingers, smartphone-like)",
            "Естественная прокрутка (инверсия как на смартфоне)",
        ),
        default_inputs.natural_scroll,
    );
    let sw_tap = make_switch_row(
        &tp_section,
        tr(lang, "Tap to click", "Касание для клика (Tap-to-click)"),
        default_inputs.tap_to_click,
    );
    let sw_dwt = make_switch_row(
        &tp_section,
        tr(lang, "Disable while typing", "Отключать при наборе текста (Disable while typing)"),
        default_inputs.disable_while_typing,
    );
    for sw in [&sw_natural, &sw_tap, &sw_dwt] {
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();
        sw.connect_state_set(move |_, _| {
            if !syncing_c.get() {
                inputs_dirty_c.set(true);
            }
            glib::Propagation::Proceed
        });
    }
    ovr_card.append(&tp_section);

    // Action buttons for settings
    let ovr_actions = FlowBox::new();
    ovr_actions.set_selection_mode(SelectionMode::None);
    ovr_actions.set_min_children_per_line(1);
    ovr_actions.set_max_children_per_line(2);
    ovr_actions.set_row_spacing(8);
    ovr_actions.set_column_spacing(8);
    let ovr_save_btn = Button::with_label(tr(lang, "󰄬 Save & Apply", "󰄬 Сохранить и применить"));
    ovr_save_btn.add_css_class("btn-primary");
    ovr_save_btn.set_sensitive(false);
    ovr_actions.insert(&ovr_save_btn, -1);

    let ovr_reset_btn = Button::with_label(tr(lang, "Reset settings", "Сбросить настройки"));
    ovr_reset_btn.add_css_class("btn-danger");
    ovr_reset_btn.set_sensitive(false);
    ovr_actions.insert(&ovr_reset_btn, -1);
    ovr_card.append(&ovr_actions);

    let apply_to_ui = {
        let kb_entry_w = kb_entry.downgrade();
        let opt_dd_w = opt_dd.downgrade();
        let conflict_box_w = conflict_box.downgrade();
        let kb_opt_values_c = kb_opt_values.clone();
        let sens_scale_w = sens_scale.downgrade();
        let sens_val_lbl_w = sens_val_lbl.downgrade();
        let sw_flat_w = sw_flat.downgrade();
        let scroll_scale_w = scroll_scale.downgrade();
        let scroll_val_lbl_w = scroll_val_lbl.downgrade();
        let sw_natural_w = sw_natural.downgrade();
        let sw_tap_w = sw_tap.downgrade();
        let sw_dwt_w = sw_dwt.downgrade();
        let inputs_dirty_c = inputs_dirty.clone();
        let syncing_c = syncing.clone();

        Rc::new(move |cfg: &InputOverrides| {
            let (
                Some(kb_entry),
                Some(opt_dd),
                Some(conflict_box),
                Some(sens_scale),
                Some(sens_val_lbl),
                Some(sw_flat),
                Some(scroll_scale),
                Some(scroll_val_lbl),
                Some(sw_natural),
                Some(sw_tap),
                Some(sw_dwt),
            ) = (
                kb_entry_w.upgrade(),
                opt_dd_w.upgrade(),
                conflict_box_w.upgrade(),
                sens_scale_w.upgrade(),
                sens_val_lbl_w.upgrade(),
                sw_flat_w.upgrade(),
                scroll_scale_w.upgrade(),
                scroll_val_lbl_w.upgrade(),
                sw_natural_w.upgrade(),
                sw_tap_w.upgrade(),
                sw_dwt_w.upgrade(),
            )
            else {
                return;
            };

            syncing_c.set(true);
            kb_entry.set_text(&cfg.kb_layout);

            if !cfg.kb_options.is_empty()
                && !kb_opt_values_c
                    .borrow()
                    .iter()
                    .any(|val| val == &cfg.kb_options)
            {
                let mut new_vals: Vec<String> = KB_TOGGLE_OPTIONS
                    .iter()
                    .map(|(val, _, _)| (*val).to_string())
                    .collect();
                let mut new_labels: Vec<String> = KB_TOGGLE_OPTIONS
                    .iter()
                    .map(|(_, en, ru)| tr(lang, en, ru).to_string())
                    .collect();
                new_labels.push(format!(
                    "{} ({})",
                    tr(lang, "Custom", "Другое"),
                    cfg.kb_options
                ));
                new_vals.push(cfg.kb_options.clone());
                *kb_opt_values_c.borrow_mut() = new_vals;
                let refs: Vec<&str> = new_labels.iter().map(|s| s.as_str()).collect();
                opt_dd.set_model(Some(&StringList::new(&refs)));
            }

            let opt_idx = kb_opt_values_c
                .borrow()
                .iter()
                .position(|val| val == &cfg.kb_options)
                .unwrap_or(0);
            opt_dd.set_selected(opt_idx as u32);
            conflict_box.set_visible(cfg.kb_options == "grp:win_space_toggle");

            sens_scale.set_value(cfg.sensitivity);
            sens_val_lbl.set_text(&format!("{:.2}", cfg.sensitivity));
            sw_flat.set_active(cfg.accel_profile == "flat");
            scroll_scale.set_value(cfg.scroll_factor);
            scroll_val_lbl.set_text(&format!("{:.1}", cfg.scroll_factor));
            sw_natural.set_active(cfg.natural_scroll);
            sw_tap.set_active(cfg.tap_to_click);
            sw_dwt.set_active(cfg.disable_while_typing);

            inputs_dirty_c.set(false);
            syncing_c.set(false);
        })
    };

    // Async initial load of live + saved inputs
    {
        let my_gen = generation.get().wrapping_add(1);
        generation.set(my_gen);
        let generation_c = generation.clone();
        let loaded_c = loaded.clone();
        let paths_bg = paths.clone();
        let apply_to_ui_c = apply_to_ui.clone();
        let ovr_save_w = ovr_save_btn.downgrade();
        let ovr_reset_w = ovr_reset_btn.downgrade();

        glib::MainContext::default().spawn_local(async move {
            let res = gio::spawn_blocking(move || {
                let live_inputs = query_live_inputs();
                std::fs::read_to_string(paths_bg.input_lua_path())
                    .or_else(|_| std::fs::read_to_string(paths_bg.inputs_local_path()))
                    .map(|s| parse_inputs_lua_with_fallback(&s, live_inputs.clone()))
                    .unwrap_or(live_inputs)
            })
            .await;

            if generation_c.get() != my_gen {
                return;
            }
            let Ok(saved_inputs) = res else {
                return;
            };
            apply_to_ui_c(&saved_inputs);
            loaded_c.set(true);
            if let Some(btn) = ovr_save_w.upgrade() {
                btn.set_sensitive(true);
            }
            if let Some(btn) = ovr_reset_w.upgrade() {
                btn.set_sensitive(true);
            }
        });
    }

    let apply_inputs = {
        let paths = paths.clone();
        let kb_entry = kb_entry.clone();
        let opt_dd = opt_dd.clone();
        let sens_scale = sens_scale.clone();
        let sw_flat = sw_flat.clone();
        let scroll_scale = scroll_scale.clone();
        let sw_natural = sw_natural.clone();
        let sw_tap = sw_tap.clone();
        let sw_dwt = sw_dwt.clone();
        let kb_opt_values_save = kb_opt_values.clone();
        let inputs_dirty_save = inputs_dirty.clone();
        let loaded_save = loaded.clone();

        Rc::new(move |only_dirty: bool| -> Result<(), String> {
            if !loaded_save.get() || (only_dirty && !inputs_dirty_save.get()) {
                return Ok(());
            }
            let layout = kb_entry.text().trim().to_string();
            if layout.is_empty() {
                return Err(match lang {
                    Lang::En => "kb_layout cannot be empty".to_string(),
                    Lang::Ru => "Поле kb_layout не может быть пустым".to_string(),
                });
            }
            let opt_idx = opt_dd.selected() as usize;
            let kb_options = kb_opt_values_save
                .borrow()
                .get(opt_idx)
                .cloned()
                .unwrap_or_else(|| "grp:alt_shift_toggle".to_string());

            let input_cfg = InputOverrides {
                kb_layout: layout,
                kb_options,
                natural_scroll: sw_natural.is_active(),
                tap_to_click: sw_tap.is_active(),
                disable_while_typing: sw_dwt.is_active(),
                sensitivity: sens_scale.value(),
                accel_profile: if sw_flat.is_active() {
                    "flat".to_string()
                } else {
                    "adaptive".to_string()
                },
                scroll_factor: scroll_scale.value(),
            };

            save_inputs_and_reload(&paths, &input_cfg)?;
            inputs_dirty_save.set(false);
            Ok(())
        })
    };

    let save_fn: Rc<dyn Fn() -> Result<(), String>> = {
        let apply_inputs = apply_inputs.clone();
        Rc::new(move || apply_inputs(true))
    };

    // Wire local Save & Apply
    {
        let apply_inputs = apply_inputs.clone();
        let status_cb = status_cb.clone();
        ovr_save_btn.connect_clicked(move |_| match apply_inputs(false) {
            Ok(()) => status_cb.ok(tr(
                lang,
                "Input settings saved and applied",
                "Настройки ввода сохранены и применены",
            )),
            Err(e) => status_cb.error(&e),
        });
    }

    // Wire Reset Overrides
    {
        let paths = paths.clone();
        let status_cb = status_cb.clone();
        let apply_to_ui_c = apply_to_ui.clone();
        let generation_c = generation.clone();
        let ovr_save_w = ovr_save_btn.downgrade();
        let ovr_reset_w = ovr_reset_btn.downgrade();

        ovr_reset_btn.connect_clicked(move |_| {
            let my_gen = generation_c.get().wrapping_add(1);
            generation_c.set(my_gen);
            if let Some(btn) = ovr_save_w.upgrade() {
                btn.set_sensitive(false);
            }
            if let Some(btn) = ovr_reset_w.upgrade() {
                btn.set_sensitive(false);
            }

            let paths_bg = paths.clone();
            let status_cb = status_cb.clone();
            let apply_to_ui_c = apply_to_ui_c.clone();
            let generation_c = generation_c.clone();
            let ovr_save_w = ovr_save_w.clone();
            let ovr_reset_w = ovr_reset_w.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || -> Result<InputOverrides, String> {
                    reset_input_overrides(&paths_bg)?;
                    Ok(query_live_inputs())
                })
                .await;

                if generation_c.get() != my_gen {
                    return;
                }
                if let Some(btn) = ovr_save_w.upgrade() {
                    btn.set_sensitive(true);
                }
                if let Some(btn) = ovr_reset_w.upgrade() {
                    btn.set_sensitive(true);
                }

                match res {
                    Ok(Ok(def_in)) => {
                        apply_to_ui_c(&def_in);
                        status_cb.ok(tr(
                            lang,
                            "Input overrides reset to base config",
                            "Настройки ввода сброшены на базовый конфиг",
                        ));
                    }
                    Ok(Err(e)) => status_cb.error(&e),
                    Err(e) => status_cb.error(&format!("Task error: {e:?}")),
                }
            });
        });
    }

    {
        let gen_destroy = generation.clone();
        ovr_card.connect_destroy(move |_| {
            gen_destroy.set(gen_destroy.get().wrapping_add(1));
        });
    }

    (ovr_card, save_fn)
}

pub(crate) fn make_switch_row(parent: &Box, label: &str, active: bool) -> Switch {
    let row = Box::new(Orientation::Horizontal, 8);
    row.set_hexpand(true);
    let lbl = Label::new(Some(label));
    lbl.add_css_class("card-meta");
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    lbl.set_wrap(true);
    row.append(&lbl);

    let sw = Switch::new();
    sw.add_css_class("setup-switch");
    sw.set_active(active);
    sw.set_valign(Align::Center);
    row.append(&sw);
    parent.append(&row);
    sw
}
