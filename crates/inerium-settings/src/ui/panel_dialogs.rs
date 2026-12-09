#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Entry, EventControllerKey, GestureClick, Label, Orientation, PolicyType,
    Revealer, RevealerTransitionType, ScrolledWindow, Stack, StackTransitionType, ToggleButton,
    Window, gdk, glib,
};
use inerium_tools::bar::{BUILTIN_MODULES, BarConfig, CustomModuleConfig, CustomReturnType};

use crate::i18n::{Lang, tr};
use crate::ui::panel_tab::format_module_label;

const MAX_CUSTOM_ID_LEN: usize = 32;

/// Normalizes and validates a `[custom.<id>]` identifier:
/// trimmed, ASCII-lowercased, spaces replaced with `-`, non-empty, `<= 32` chars,
/// and restricted to `[a-z0-9_-]`.
pub fn normalize_custom_id(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().to_ascii_lowercase().replace(' ', "-");
    if normalized.is_empty() {
        return Err("ID must not be empty".to_string());
    }
    if normalized.len() > MAX_CUSTOM_ID_LEN {
        return Err(format!("ID must be at most {MAX_CUSTOM_ID_LEN} characters"));
    }
    if !normalized
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err("ID may only contain a-z, 0-9, '_' and '-'".to_string());
    }
    Ok(normalized)
}

/// Validates and constructs a `CustomModuleConfig` from builder form fields.
/// At least one of `label` or `exec` must be non-empty.
pub fn build_custom_module_config(
    label: &str,
    on_click: &str,
    tooltip: &str,
    exec: &str,
    interval: Option<u64>,
) -> Result<CustomModuleConfig, String> {
    let label = label.trim();
    let on_click = on_click.trim();
    let tooltip = tooltip.trim();
    let exec = exec.trim();

    if exec.is_empty() && label.is_empty() {
        return Err("Provide button text/icon or a script command".to_string());
    }

    Ok(CustomModuleConfig {
        exec: exec.to_string(),
        interval: if exec.is_empty() {
            None
        } else {
            interval.filter(|&v| v > 0)
        },
        return_type: CustomReturnType::Text,
        format: (!label.is_empty()).then(|| label.to_string()),
        tooltip: (!tooltip.is_empty()).then(|| tooltip.to_string()),
        on_click: (!on_click.is_empty()).then(|| on_click.to_string()),
        ..Default::default()
    })
}

/// Removes `[custom.<id>]` from `cfg.custom` and strips `"custom/<id>"` from all
/// top-level zones, groups, and per-output zone overrides.
pub fn delete_custom_module(cfg: &mut BarConfig, id: &str) -> bool {
    let existed = cfg.custom.remove(id).is_some();
    let token = format!("custom/{id}");

    let mut removed_from_zones = false;
    let strip = |list: &mut Vec<String>| -> bool {
        let before = list.len();
        list.retain(|item| item != &token);
        list.len() != before
    };

    removed_from_zones |= strip(&mut cfg.left);
    removed_from_zones |= strip(&mut cfg.center);
    removed_from_zones |= strip(&mut cfg.right);

    for group in cfg.groups.values_mut() {
        removed_from_zones |= strip(&mut group.modules);
    }

    for output in cfg.outputs.values_mut() {
        if let Some(ref mut left) = output.left {
            removed_from_zones |= strip(left);
        }
        if let Some(ref mut center) = output.center {
            removed_from_zones |= strip(center);
        }
        if let Some(ref mut right) = output.right {
            removed_from_zones |= strip(right);
        }
    }

    existed || removed_from_zones
}

/// Returns `(icon_glyph, short_description)` for each built-in module in `BUILTIN_MODULES`.
pub fn builtin_module_meta(id: &str, lang: Lang) -> (&'static str, &'static str) {
    match id {
        "launcher" => (
            "󰣇",
            tr(lang, "App launcher and clipboard menu", "Меню приложений и буфер обмена"),
        ),
        "workspaces" => (
            "󰍹",
            tr(lang, "Hyprland workspace switcher", "Переключатель рабочих столов Hyprland"),
        ),
        "hwmon" => (
            "󰍛",
            tr(lang, "CPU, GPU, and RAM telemetry", "Температура и нагрузка CPU/GPU/RAM"),
        ),
        "mpris" => (
            "󰎈",
            tr(lang, "Active media player controls", "Управление текущим медиаплеером"),
        ),
        "clock" => (
            "󰥔",
            tr(lang, "Time, date, and calendar popup", "Время, дата и всплывающий календарь"),
        ),
        "tray" => (
            "󰍜",
            tr(lang, "System tray app indicators", "Значки фоновых приложений (SNI)"),
        ),
        "layout" => (
            "󰌌",
            tr(lang, "Current keyboard layout indicator", "Индикатор текущей раскладки"),
        ),
        "audio" => (
            "󰕾",
            tr(lang, "Volume slider and audio mixer", "Громкость, микрофон и микшер"),
        ),
        "network" => (
            "󰖩",
            tr(lang, "Wi-Fi and Ethernet status", "Статус Wi-Fi и проводной сети"),
        ),
        "hotspot" => (
            "󱜠",
            tr(lang, "Wi-Fi hotspot toggle", "Переключатель точки доступа Wi-Fi"),
        ),
        "bluetooth" => (
            "󰂯",
            tr(lang, "Bluetooth devices quick menu", "Быстрое меню устройств Bluetooth"),
        ),
        "battery" => (
            "󰁹",
            tr(lang, "Battery charge and power profile", "Заряд батареи и профиль питания"),
        ),
        "dnd" => (
            "󰂚",
            tr(lang, "Do Not Disturb notifications toggle", "Режим «Не беспокоить» для уведомлений"),
        ),
        "control" => (
            "",
            tr(lang, "Control Center quick settings", "Быстрые настройки центра управления"),
        ),
        "power" => (
            "⏻",
            tr(lang, "Lock, suspend, reboot, and shutdown", "Блокировка, сон, перезагрузка и выключение"),
        ),
        "spacer" => (
            "󰇘",
            tr(lang, "Flexible empty space between modules", "Гибкий пустой разделитель между модулями"),
        ),
        _ => ("", ""),
    }
}

fn make_section_header(title: &str) -> Label {
    let lbl = Label::new(Some(title));
    lbl.add_css_class("section-label");
    lbl.set_xalign(0.0);
    lbl
}

fn make_form_label(title: &str) -> Label {
    let lbl = Label::new(Some(title));
    lbl.add_css_class("card-muted");
    lbl.set_xalign(0.0);
    lbl
}

fn make_picker_row(
    glyph: &str,
    title: &str,
    badge: &str,
    desc: &str,
    already_in_zone: bool,
    on_add: Rc<dyn Fn()>,
    extra_btn: Option<Button>,
) -> Box {
    let row = Box::new(Orientation::Horizontal, 8);
    row.add_css_class("kbd-row");

    if !glyph.is_empty() {
        let icon_lbl = Label::new(Some(glyph));
        icon_lbl.set_width_chars(2);
        icon_lbl.set_xalign(0.5);
        row.append(&icon_lbl);
    }

    let text_col = Box::new(Orientation::Vertical, 2);
    text_col.set_hexpand(true);

    let top_line = Box::new(Orientation::Horizontal, 6);
    let title_lbl = Label::new(Some(title));
    title_lbl.add_css_class("card-meta");
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    top_line.append(&title_lbl);

    let badge_lbl = Label::new(Some(badge));
    badge_lbl.add_css_class("kbd-badge");
    badge_lbl.set_valign(Align::Center);
    top_line.append(&badge_lbl);
    text_col.append(&top_line);

    if !desc.is_empty() {
        let desc_lbl = Label::new(Some(desc));
        desc_lbl.add_css_class("card-muted");
        desc_lbl.set_xalign(0.0);
        desc_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        text_col.append(&desc_lbl);
    }

    if !already_in_zone {
        let click = GestureClick::builder().button(1).build();
        let on_add_c = Rc::clone(&on_add);
        click.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            on_add_c();
        });
        text_col.add_controller(click);
    }

    row.append(&text_col);

    if let Some(btn) = extra_btn {
        row.append(&btn);
    }

    let add_btn = Button::with_label(if already_in_zone { "✓" } else { "+" });
    add_btn.add_css_class("panel-zone-btn");
    add_btn.set_valign(Align::Center);
    add_btn.set_sensitive(!already_in_zone);
    if !already_in_zone {
        let on_add_c = Rc::clone(&on_add);
        add_btn.connect_clicked(move |_| on_add_c());
    }
    row.append(&add_btn);

    row
}

/// Opens a modal dialog for picking a built-in module, group, or custom button/script
/// for `zone_title`, or creating a new `[custom.<id>]` entry inline.
#[allow(clippy::too_many_arguments)]
pub fn open_add_module_dialog(
    parent: Option<&Window>,
    zone_title: &str,
    cfg: &BarConfig,
    current_zone_items: &[String],
    lang: Lang,
    on_select: impl Fn(String) + 'static,
    on_create_custom: impl Fn(String, CustomModuleConfig) + 'static,
    on_delete_custom: impl Fn(String) + 'static,
) {
    let title = match lang {
        Lang::En => format!("Add module — {zone_title}"),
        Lang::Ru => format!("Добавить модуль — {zone_title}"),
    };

    let win = Window::builder()
        .title(&title)
        .modal(true)
        .default_width(500)
        .default_height(520)
        .resizable(true)
        .css_classes(["setup-window"])
        .build();
    if let Some(p) = parent {
        win.set_transient_for(Some(p));
    }

    // Close on Escape
    {
        let win_weak = win.downgrade();
        let key_ctrl = EventControllerKey::new();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(w) = win_weak.upgrade() {
                    w.close();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        win.add_controller(key_ctrl);
    }

    let on_select_rc: Rc<dyn Fn(String)> = Rc::new(on_select);
    let on_create_rc: Rc<dyn Fn(String, CustomModuleConfig)> = Rc::new(on_create_custom);
    let on_delete_rc: Rc<dyn Fn(String)> = Rc::new(on_delete_custom);
    let existing_custom_ids: Rc<RefCell<BTreeSet<String>>> =
        Rc::new(RefCell::new(cfg.custom.keys().cloned().collect()));

    let shell = Box::new(Orientation::Vertical, 0);
    shell.add_css_class("setup-shell");
    shell.set_margin_top(12);
    shell.set_margin_bottom(12);
    shell.set_margin_start(12);
    shell.set_margin_end(12);

    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");
    card.set_vexpand(true);

    let stack = Stack::builder()
        .transition_type(StackTransitionType::SlideLeftRight)
        .transition_duration(180)
        .vexpand(true)
        .hexpand(true)
        .build();

    // --- Page 1: Picker ---
    let picker_page = Box::new(Orientation::Vertical, 10);
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let list_root = Box::new(Orientation::Vertical, 12);
    list_root.set_margin_end(4);

    // 1. Built-in modules
    let builtins_box = Box::new(Orientation::Vertical, 6);
    builtins_box.add_css_class("setup-subcard");
    builtins_box.append(&make_section_header(tr(
        lang,
        "Built-in modules",
        "Встроенные модули",
    )));

    let mut builtin_count = 0usize;
    for &id in BUILTIN_MODULES {
        if id != "spacer" && current_zone_items.iter().any(|existing| existing == id) {
            continue;
        }
        builtin_count += 1;
        let (glyph, desc) = builtin_module_meta(id, lang);
        let label = format_module_label(id, lang);
        let win_weak = win.downgrade();
        let on_select_c = Rc::clone(&on_select_rc);
        let id_owned = id.to_string();
        let on_add: Rc<dyn Fn()> = Rc::new(move || {
            on_select_c(id_owned.clone());
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
        });
        builtins_box.append(&make_picker_row(
            glyph,
            &label,
            id,
            desc,
            false,
            on_add,
            None,
        ));
    }
    if builtin_count == 0 {
        let empty = Label::new(Some(tr(
            lang,
            "All built-in modules are already in this zone",
            "Все встроенные модули уже добавлены в эту зону",
        )));
        empty.add_css_class("card-muted");
        empty.set_xalign(0.0);
        builtins_box.append(&empty);
    }
    list_root.append(&builtins_box);

    // 2. Groups
    let available_groups: Vec<(&String, &inerium_tools::bar::BarGroupConfig)> = cfg
        .groups
        .iter()
        .filter(|(name, _)| {
            let token = format!("group/{name}");
            !current_zone_items.iter().any(|existing| existing == &token)
        })
        .collect();

    if !available_groups.is_empty() {
        let groups_box = Box::new(Orientation::Vertical, 6);
        groups_box.add_css_class("setup-subcard");
        groups_box.append(&make_section_header(tr(lang, "Groups", "Группы")));

        for (name, group_cfg) in available_groups {
            let token = format!("group/{name}");
            let label = format_module_label(&token, lang);
            let members = group_cfg.modules.join(", ");
            let win_weak = win.downgrade();
            let on_select_c = Rc::clone(&on_select_rc);
            let token_c = token.clone();
            let on_add: Rc<dyn Fn()> = Rc::new(move || {
                on_select_c(token_c.clone());
                if let Some(w) = win_weak.upgrade() {
                    w.close();
                }
            });
            groups_box.append(&make_picker_row(
                "󰮫",
                &label,
                &token,
                &members,
                false,
                on_add,
                None,
            ));
        }
        list_root.append(&groups_box);
    }

    // 3. Custom buttons & scripts
    let custom_box = Box::new(Orientation::Vertical, 6);
    custom_box.add_css_class("setup-subcard");
    custom_box.append(&make_section_header(tr(
        lang,
        "Custom buttons & scripts",
        "Мои кнопки и скрипты",
    )));

    let custom_rows = Box::new(Orientation::Vertical, 6);
    if cfg.custom.is_empty() {
        let empty = Label::new(Some(tr(
            lang,
            "No custom buttons yet",
            "Пока нет пользовательских кнопок",
        )));
        empty.add_css_class("card-muted");
        empty.set_xalign(0.0);
        custom_rows.append(&empty);
    } else {
        for (id, custom_cfg) in &cfg.custom {
            let token = format!("custom/{id}");
            let in_zone = current_zone_items.iter().any(|existing| existing == &token);
            let glyph = custom_cfg
                .format
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("󰆍");
            let desc = custom_cfg
                .on_click
                .as_deref()
                .or({
                    let exec = custom_cfg.exec.trim();
                    if exec.is_empty() { None } else { Some(exec) }
                })
                .unwrap_or("");
            let title_str = format_module_label(&token, lang);

            let win_weak = win.downgrade();
            let on_select_c = Rc::clone(&on_select_rc);
            let token_c = token.clone();
            let on_add: Rc<dyn Fn()> = Rc::new(move || {
                on_select_c(token_c.clone());
                if let Some(w) = win_weak.upgrade() {
                    w.close();
                }
            });

            let del_btn = Button::with_label("✕");
            del_btn.add_css_class("panel-zone-btn");
            del_btn.set_valign(Align::Center);
            del_btn.set_tooltip_text(Some(tr(
                lang,
                "Delete custom button",
                "Удалить кастомную кнопку",
            )));

            let row = make_picker_row(
                glyph,
                &title_str,
                &token,
                desc,
                in_zone,
                on_add,
                Some(del_btn.clone()),
            );

            let custom_rows_weak = custom_rows.downgrade();
            let row_weak = row.downgrade();
            let on_delete_c = Rc::clone(&on_delete_rc);
            let existing_ids_c = Rc::clone(&existing_custom_ids);
            let id_owned = id.clone();
            del_btn.connect_clicked(move |_| {
                on_delete_c(id_owned.clone());
                existing_ids_c.borrow_mut().remove(&id_owned);
                if let (Some(list), Some(r)) = (custom_rows_weak.upgrade(), row_weak.upgrade()) {
                    list.remove(&r);
                }
            });

            custom_rows.append(&row);
        }
    }
    custom_box.append(&custom_rows);

    let open_builder_btn = Button::with_label(tr(
        lang,
        "+ Create custom button",
        "+ Создать свою кнопку",
    ));
    open_builder_btn.add_css_class("btn-secondary");
    open_builder_btn.set_halign(Align::Start);
    {
        let stack_weak = stack.downgrade();
        open_builder_btn.connect_clicked(move |_| {
            if let Some(s) = stack_weak.upgrade() {
                s.set_visible_child_name("builder");
            }
        });
    }
    custom_box.append(&open_builder_btn);
    list_root.append(&custom_box);

    scroll.set_child(Some(&list_root));
    picker_page.append(&scroll);
    stack.add_named(&picker_page, Some("picker"));

    // --- Page 2: Custom Button Builder ---
    let builder_page = Box::new(Orientation::Vertical, 10);

    let back_row = Box::new(Orientation::Horizontal, 8);
    let back_btn = Button::with_label(tr(lang, "‹ Back", "‹ Назад"));
    back_btn.add_css_class("btn-secondary");
    {
        let stack_weak = stack.downgrade();
        back_btn.connect_clicked(move |_| {
            if let Some(s) = stack_weak.upgrade() {
                s.set_visible_child_name("picker");
            }
        });
    }
    back_row.append(&back_btn);

    let builder_title = Label::new(Some(tr(
        lang,
        "New custom button",
        "Новая кастомная кнопка",
    )));
    builder_title.add_css_class("section-label");
    builder_title.set_xalign(0.0);
    builder_title.set_hexpand(true);
    back_row.append(&builder_title);
    builder_page.append(&back_row);

    let builder_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let form = Box::new(Orientation::Vertical, 8);
    form.add_css_class("setup-subcard");

    form.append(&make_form_label(tr(lang, "Button ID", "ID кнопки")));
    let id_entry = Entry::builder()
        .placeholder_text("screenshot")
        .css_classes(["setup-entry"])
        .build();
    form.append(&id_entry);

    form.append(&make_form_label(tr(
        lang,
        "Icon or label text",
        "Иконка или текст",
    )));
    let label_entry = Entry::builder()
        .placeholder_text(tr(lang, "󰄀 or 󰄀 Shot", "󰄀 или 󰄀 Скриншот"))
        .css_classes(["setup-entry"])
        .build();
    form.append(&label_entry);

    form.append(&make_form_label(tr(
        lang,
        "Click command (optional)",
        "Команда при клике (необязательно)",
    )));
    let click_entry = Entry::builder()
        .placeholder_text("uwsm app -- hypr-screenshot area")
        .css_classes(["setup-entry"])
        .build();
    form.append(&click_entry);

    form.append(&make_form_label(tr(
        lang,
        "Tooltip (optional)",
        "Подсказка / Tooltip (необязательно)",
    )));
    let tooltip_entry = Entry::builder()
        .placeholder_text(tr(lang, "Take screenshot", "Сделать скриншот"))
        .css_classes(["setup-entry"])
        .build();
    form.append(&tooltip_entry);

    // Optional dynamic script section
    let script_toggle = ToggleButton::with_label(tr(
        lang,
        "Dynamic script (optional)",
        "Динамический скрипт (опционально)",
    ));
    script_toggle.add_css_class("btn-secondary");
    script_toggle.set_halign(Align::Start);
    form.append(&script_toggle);

    let script_revealer = Revealer::builder()
        .transition_type(RevealerTransitionType::SlideDown)
        .reveal_child(false)
        .build();

    let script_box = Box::new(Orientation::Vertical, 6);
    script_box.append(&make_form_label(tr(
        lang,
        "Script command (exec)",
        "Команда скрипта (exec)",
    )));
    let exec_entry = Entry::builder()
        .placeholder_text("echo '{\"text\":\"OK\"}'")
        .css_classes(["setup-entry"])
        .build();
    script_box.append(&exec_entry);

    script_box.append(&make_form_label(tr(
        lang,
        "Interval in seconds (empty or 0 = streaming)",
        "Интервал в секундах (пусто или 0 = потоковый режим)",
    )));
    let interval_entry = Entry::builder()
        .placeholder_text("5")
        .css_classes(["setup-entry"])
        .build();
    script_box.append(&interval_entry);

    script_revealer.set_child(Some(&script_box));
    form.append(&script_revealer);

    {
        let rev_weak = script_revealer.downgrade();
        script_toggle.connect_toggled(move |btn| {
            if let Some(rev) = rev_weak.upgrade() {
                rev.set_reveal_child(btn.is_active());
            }
        });
    }

    let err_lbl = Label::new(None);
    err_lbl.add_css_class("status-msg");
    err_lbl.add_css_class("err");
    err_lbl.set_xalign(0.0);
    err_lbl.set_wrap(true);
    err_lbl.set_visible(false);
    form.append(&err_lbl);

    builder_scroll.set_child(Some(&form));
    builder_page.append(&builder_scroll);

    let create_row = Box::new(Orientation::Horizontal, 8);
    create_row.set_halign(Align::End);
    let create_btn = Button::with_label(tr(
        lang,
        "Create & Add",
        "Создать и добавить",
    ));
    create_btn.add_css_class("btn-primary");
    create_row.append(&create_btn);
    builder_page.append(&create_row);

    {
        let win_weak = win.downgrade();
        let existing_ids_c = Rc::clone(&existing_custom_ids);
        let on_create_c = Rc::clone(&on_create_rc);
        create_btn.connect_clicked(move |_| {
            let show_err = |msg: &str| {
                err_lbl.set_text(msg);
                err_lbl.set_visible(true);
            };

            let id = match normalize_custom_id(&id_entry.text()) {
                Ok(id) => id,
                Err(_) => {
                    show_err(tr(
                        lang,
                        "Invalid ID: use 1–32 chars [a-z0-9_-]",
                        "Некорректный ID: используйте 1–32 символа [a-z0-9_-]",
                    ));
                    return;
                }
            };

            if existing_ids_c.borrow().contains(&id) {
                show_err(tr(
                    lang,
                    "A custom module with this ID already exists",
                    "Модуль с таким ID уже существует",
                ));
                return;
            }

            let raw_interval = interval_entry.text();
            let trimmed_interval = raw_interval.trim();
            let interval = if trimmed_interval.is_empty() {
                None
            } else {
                match trimmed_interval.parse::<u64>() {
                    Ok(v) => Some(v),
                    Err(_) => {
                        show_err(tr(
                            lang,
                            "Interval must be a non-negative integer",
                            "Интервал должен быть целым неотрицательным числом",
                        ));
                        return;
                    }
                }
            };

            let custom_cfg = match build_custom_module_config(
                &label_entry.text(),
                &click_entry.text(),
                &tooltip_entry.text(),
                &exec_entry.text(),
                interval,
            ) {
                Ok(cfg) => cfg,
                Err(_) => {
                    show_err(tr(
                        lang,
                        "Enter button text/icon or a script command",
                        "Укажите текст/иконку кнопки или команду скрипта",
                    ));
                    return;
                }
            };

            err_lbl.set_visible(false);
            on_create_c(id, custom_cfg);
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
        });
    }

    stack.add_named(&builder_page, Some("builder"));
    stack.set_visible_child_name("picker");

    card.append(&stack);
    shell.append(&card);
    win.set_child(Some(&shell));
    win.present();
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use inerium_tools::bar::{BarGroupConfig, OutputOverrideConfig};

    use super::*;

    #[test]
    fn normalize_custom_id_validates_and_normalizes() {
        assert_eq!(
            normalize_custom_id("  My Shot_01  "),
            Ok("my-shot_01".to_string())
        );
        assert!(normalize_custom_id("   ").is_err());
        assert!(normalize_custom_id("bad/id").is_err());
        assert!(normalize_custom_id(&"a".repeat(33)).is_err());
        assert_eq!(normalize_custom_id(&"a".repeat(32)), Ok("a".repeat(32)));
    }

    #[test]
    fn build_custom_module_config_handles_static_and_script_modes() {
        assert!(build_custom_module_config("   ", "notify-send hi", "", "  ", None).is_err());

        let static_cfg = build_custom_module_config(
            " 󰄀 ",
            " hypr-screenshot area ",
            " Screenshot ",
            "  ",
            Some(10),
        )
        .expect("static config");
        assert_eq!(static_cfg.exec, "");
        assert_eq!(static_cfg.interval, None);
        assert_eq!(static_cfg.format.as_deref(), Some("󰄀"));
        assert_eq!(
            static_cfg.on_click.as_deref(),
            Some("hypr-screenshot area")
        );
        assert_eq!(static_cfg.tooltip.as_deref(), Some("Screenshot"));
        assert_eq!(static_cfg.return_type, CustomReturnType::Text);

        let stream_cfg =
            build_custom_module_config("", "", "", "echo hi", Some(0)).expect("stream config");
        assert_eq!(stream_cfg.exec, "echo hi");
        assert_eq!(stream_cfg.interval, None);
        assert_eq!(stream_cfg.format, None);

        let polled_cfg =
            build_custom_module_config("{}", "", "", "echo hi", Some(5)).expect("polled config");
        assert_eq!(polled_cfg.interval, Some(5));
    }

    #[test]
    fn delete_custom_module_removes_definition_and_all_references() {
        let mut cfg = BarConfig::default();
        cfg.custom
            .insert("shot".to_string(), CustomModuleConfig::default());
        cfg.left.push("custom/shot".to_string());
        cfg.center.push("custom/shot".to_string());
        cfg.right.push("custom/shot".to_string());
        cfg.groups.insert(
            "tools".to_string(),
            BarGroupConfig {
                modules: vec!["clock".to_string(), "custom/shot".to_string()],
            },
        );
        cfg.outputs.insert(
            "DP-1".to_string(),
            OutputOverrideConfig {
                left: Some(vec!["custom/shot".to_string()]),
                center: Some(vec!["clock".to_string(), "custom/shot".to_string()]),
                right: Some(vec!["custom/shot".to_string()]),
                ..Default::default()
            },
        );

        assert!(delete_custom_module(&mut cfg, "shot"));
        assert!(!cfg.custom.contains_key("shot"));
        assert!(!cfg.left.contains(&"custom/shot".to_string()));
        assert!(!cfg.center.contains(&"custom/shot".to_string()));
        assert!(!cfg.right.contains(&"custom/shot".to_string()));
        assert_eq!(cfg.groups["tools"].modules, vec!["clock".to_string()]);
        assert!(cfg.outputs["DP-1"].left.as_ref().unwrap().is_empty());
        assert_eq!(
            cfg.outputs["DP-1"].center.as_ref().unwrap(),
            &vec!["clock".to_string()]
        );
        assert!(cfg.outputs["DP-1"].right.as_ref().unwrap().is_empty());

        assert!(!delete_custom_module(&mut cfg, "shot"));

        let mut orphan_cfg = BarConfig {
            left: vec!["custom/orphan".to_string()],
            custom: BTreeMap::new(),
            ..Default::default()
        };
        assert!(delete_custom_module(&mut orphan_cfg, "orphan"));
        assert!(orphan_cfg.left.is_empty());
    }

    #[test]
    fn builtin_module_meta_covers_all_16_modules_in_en_and_ru() {
        for &id in BUILTIN_MODULES {
            let (glyph_en, desc_en) = builtin_module_meta(id, Lang::En);
            let (glyph_ru, desc_ru) = builtin_module_meta(id, Lang::Ru);
            assert!(!glyph_en.is_empty(), "missing glyph for {id}");
            assert_eq!(glyph_en, glyph_ru);
            assert!(!desc_en.is_empty(), "missing EN desc for {id}");
            assert!(!desc_ru.is_empty(), "missing RU desc for {id}");
        }
        assert_eq!(builtin_module_meta("unknown", Lang::En), ("", ""));
    }
}
