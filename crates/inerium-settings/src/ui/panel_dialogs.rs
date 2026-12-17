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
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DropDown, Entry, EventControllerKey, FlowBox, GestureClick, Label,
    Orientation, PolicyType, Revealer, RevealerTransitionType, ScrolledWindow, SelectionMode,
    Stack, StackTransitionType, StringList, Switch, ToggleButton, Window, gdk, glib,
};
use inerium_tools::bar::{
    BUILTIN_MODULES, BarConfig, BarPosition, CustomModuleConfig, CustomReturnType,
    OutputOverrideConfig,
};

use crate::i18n::{Lang, tr};
use crate::ui::panel_tab::format_module_label;

const MAX_CUSTOM_ID_LEN: usize = 32;
const MAX_SUGGESTED_BASE_LEN: usize = 28;

/// Splits a combined custom button label into `(icon, text)` for prefilling the editor.
pub fn split_custom_label(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    if let Some((first, rest)) = trimmed.split_once(' ') {
        let first_is_icon = !first.is_empty() && !first.chars().any(|c| c.is_ascii_alphanumeric());
        if first_is_icon {
            return (first.to_string(), rest.trim().to_string());
        }
    } else if !trimmed.chars().any(|c| c.is_ascii_alphanumeric()) && trimmed.chars().count() <= 3 {
        return (trimmed.to_string(), String::new());
    }
    (String::new(), trimmed.to_string())
}

/// Merges edited builder fields into `existing` (preserving advanced fields like `signal`/`return_type`).
pub fn merge_edited_custom_config(
    existing: Option<&CustomModuleConfig>,
    edited: CustomModuleConfig,
) -> CustomModuleConfig {
    let Some(prev) = existing else {
        return edited;
    };
    CustomModuleConfig {
        exec: edited.exec,
        interval: edited.interval,
        return_type: prev.return_type,
        signal: prev.signal.clone(),
        format: edited.format,
        tooltip: edited.tooltip,
        on_click: edited.on_click,
        on_click_right: prev.on_click_right.clone(),
        on_click_middle: prev.on_click_middle.clone(),
        on_scroll_up: prev.on_scroll_up.clone(),
        on_scroll_down: prev.on_scroll_down.clone(),
    }
}

fn is_output_override_empty(ov: &OutputOverrideConfig) -> bool {
    ov.enabled.is_none()
        && ov.position.is_none()
        && ov.height.is_none()
        && ov.margin_top.is_none()
        && ov.margin_bottom.is_none()
        && ov.window_gap.is_none()
        && ov.margin_x.is_none()
        && ov.left.is_none()
        && ov.center.is_none()
        && ov.right.is_none()
}

/// Applies `enabled` and `position` override for `connector`, pruning empty entries.
pub fn apply_output_override(
    outputs: &mut BTreeMap<String, OutputOverrideConfig>,
    connector: &str,
    enabled: bool,
    position: Option<BarPosition>,
) {
    let mut entry = outputs.remove(connector).unwrap_or_default();
    entry.enabled = if enabled { None } else { Some(false) };
    entry.position = position;
    if !is_output_override_empty(&entry) {
        outputs.insert(connector.to_string(), entry);
    }
}

/// Combines optional icon glyph and optional label text into a single bar label.
pub fn compose_custom_label(icon: &str, text: &str) -> String {
    let icon = icon.trim();
    let text = text.trim();
    match (icon.is_empty(), text.is_empty()) {
        (false, false) => format!("{icon} {text}"),
        (false, true) => icon.to_string(),
        (true, false) => text.to_string(),
        (true, true) => String::new(),
    }
}

fn slugify_ascii(raw: &str, max_len: usize) -> String {
    let mut slug = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if ch == '_' || ch == '-' {
            if !slug.is_empty() && !slug.ends_with(['-', '_']) {
                slug.push(ch);
            }
        } else if !slug.is_empty() && !slug.ends_with(['-', '_']) {
            slug.push('-');
        }
        if slug.len() >= max_len {
            break;
        }
    }
    while slug.ends_with(['-', '_']) {
        slug.pop();
    }
    slug
}

fn first_cmd_token(cmd: &str) -> Option<&str> {
    for raw in cmd.split_whitespace() {
        let token = raw.trim_matches(|c| c == '"' || c == '\'');
        if token.is_empty()
            || matches!(
                token,
                "uwsm" | "app" | "--" | "env" | "sh" | "-c" | "bash"
            )
        {
            continue;
        }
        let base = token.rsplit('/').next().unwrap_or(token);
        if !base.is_empty() {
            return Some(base);
        }
    }
    None
}

/// Suggests a unique `[custom.<id>]` identifier from `text` or `cmd`, avoiding collisions
/// in `existing` by appending `-2`, `-3`, ... within `MAX_CUSTOM_ID_LEN`.
pub fn suggest_custom_id(text: &str, cmd: &str, existing: &BTreeSet<String>) -> String {
    let from_text = if text.chars().any(|c| c.is_ascii_alphanumeric()) {
        let s = slugify_ascii(text, MAX_SUGGESTED_BASE_LEN);
        (!s.is_empty()).then_some(s)
    } else {
        None
    };

    let base = from_text
        .or_else(|| {
            first_cmd_token(cmd)
                .map(|tok| slugify_ascii(tok, MAX_SUGGESTED_BASE_LEN))
                .filter(|s| s.chars().any(|c| c.is_ascii_alphanumeric()))
        })
        .unwrap_or_else(|| "button".to_string());

    if !existing.contains(&base) {
        return base;
    }

    for n in 2usize.. {
        let suffix = format!("-{n}");
        let prefix_max = MAX_CUSTOM_ID_LEN.saturating_sub(suffix.len());
        let prefix: String = base.chars().take(prefix_max).collect();
        let prefix = prefix.trim_end_matches(['-', '_']);
        let candidate = if prefix.is_empty() {
            format!("button{suffix}")
        } else {
            format!("{prefix}{suffix}")
        };
        if !existing.contains(&candidate) {
            return candidate;
        }
    }

    "button".to_string()
}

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
        "window" => (
            "󰖯",
            tr(lang, "Active window title", "Заголовок активного окна"),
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
        "notifications" => (
            "󰂚",
            tr(
                lang,
                "Bell with unread badge · LMB: Notification Center, RMB: DND",
                "Колокольчик с бейджем · ЛКМ: центр уведомлений, ПКМ: Не беспокоить",
            ),
        ),
        "dnd" => (
            "󰂚",
            tr(
                lang,
                "Quick Do Not Disturb toggle · RMB: Notification Center",
                "Переключатель «Не беспокоить» · ПКМ: центр уведомлений",
            ),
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
            tr(
                lang,
                "Optional flexible space between modules",
                "Опциональный гибкий отступ между модулями",
            ),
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
    extra_btns: Vec<Button>,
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

    for btn in extra_btns {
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
    on_update_custom: impl Fn(String, CustomModuleConfig) + 'static,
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
    let on_update_rc: Rc<dyn Fn(String, CustomModuleConfig)> = Rc::new(on_update_custom);
    let on_delete_rc: Rc<dyn Fn(String)> = Rc::new(on_delete_custom);
    let existing_custom_ids: Rc<RefCell<BTreeSet<String>>> =
        Rc::new(RefCell::new(cfg.custom.keys().cloned().collect()));
    let custom_map: Rc<RefCell<BTreeMap<String, CustomModuleConfig>>> =
        Rc::new(RefCell::new(cfg.custom.clone()));
    let editing_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let shell = Box::new(Orientation::Vertical, 0);
    shell.add_css_class("setup-shell");
    shell.set_margin_top(12);
    shell.set_margin_bottom(12);
    shell.set_margin_start(12);
    shell.set_margin_end(12);

    let stack = Stack::builder()
        .transition_type(StackTransitionType::SlideLeftRight)
        .transition_duration(180)
        .vexpand(true)
        .hexpand(true)
        .build();

    // --- Page 1: Picker ---
    let picker_page = Box::new(Orientation::Vertical, 10);

    let picker_header = Box::new(Orientation::Horizontal, 8);
    let zone_lbl = Label::new(Some(zone_title));
    zone_lbl.add_css_class("section-label");
    zone_lbl.set_xalign(0.0);
    zone_lbl.set_hexpand(true);
    picker_header.append(&zone_lbl);

    let open_builder_btn = Button::with_label(tr(
        lang,
        "+ Custom button",
        "+ Своя кнопка",
    ));
    open_builder_btn.add_css_class("btn-primary");
    open_builder_btn.set_valign(Align::Center);
    picker_header.append(&open_builder_btn);
    picker_page.append(&picker_header);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let list_root = Box::new(Orientation::Vertical, 12);
    list_root.set_margin_end(4);

    // 1. Custom buttons & scripts (shown first when non-empty)
    let mut edit_buttons: Vec<(String, Button)> = Vec::new();
    if !cfg.custom.is_empty() {
        let custom_box = Box::new(Orientation::Vertical, 6);
        custom_box.add_css_class("setup-subcard");
        custom_box.append(&make_section_header(tr(
            lang,
            "Custom buttons & scripts",
            "Мои кнопки и скрипты",
        )));

        let custom_rows = Box::new(Orientation::Vertical, 6);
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

            let edit_btn = Button::with_label("✎");
            edit_btn.add_css_class("panel-zone-btn");
            edit_btn.set_valign(Align::Center);
            edit_btn.set_tooltip_text(Some(tr(
                lang,
                "Edit custom button",
                "Редактировать кнопку",
            )));
            edit_buttons.push((id.clone(), edit_btn.clone()));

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
                vec![edit_btn, del_btn.clone()],
            );

            let custom_rows_weak = custom_rows.downgrade();
            let row_weak = row.downgrade();
            let on_delete_c = Rc::clone(&on_delete_rc);
            let existing_ids_c = Rc::clone(&existing_custom_ids);
            let custom_map_c = Rc::clone(&custom_map);
            let id_owned = id.clone();
            del_btn.connect_clicked(move |_| {
                on_delete_c(id_owned.clone());
                existing_ids_c.borrow_mut().remove(&id_owned);
                custom_map_c.borrow_mut().remove(&id_owned);
                if let (Some(list), Some(r)) = (custom_rows_weak.upgrade(), row_weak.upgrade()) {
                    list.remove(&r);
                }
            });

            custom_rows.append(&row);
        }
        custom_box.append(&custom_rows);
        list_root.append(&custom_box);
    }

    // 2. Built-in modules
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
            Vec::new(),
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

    // 3. Groups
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
                Vec::new(),
            ));
        }
        list_root.append(&groups_box);
    }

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
        "New panel button",
        "Новая кнопка для панели",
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

    let form = Box::new(Orientation::Vertical, 10);
    form.add_css_class("setup-subcard");

    // Live panel pill preview
    let preview_wrap = Box::new(Orientation::Horizontal, 0);
    preview_wrap.set_halign(Align::Center);
    let preview_lbl = Label::new(Some(tr(lang, "Preview", "Предпросмотр")));
    preview_lbl.add_css_class("custom-preview-pill");
    preview_lbl.add_css_class("card-muted");
    preview_wrap.append(&preview_lbl);
    form.append(&preview_wrap);

    // Entries created upfront so presets, icon palette, and preview can wire cleanly
    let icon_entry = Entry::builder()
        .width_chars(6)
        .placeholder_text("󰄀 / ★")
        .css_classes(["setup-entry"])
        .build();
    let text_entry = Entry::builder()
        .hexpand(true)
        .placeholder_text(tr(lang, "Text (optional)", "Текст (необязательно)"))
        .css_classes(["setup-entry"])
        .build();
    let click_entry = Entry::builder()
        .placeholder_text("uwsm app -- hypr-screenshot area")
        .css_classes(["setup-entry"])
        .build();
    let tooltip_entry = Entry::builder()
        .placeholder_text(tr(lang, "Take screenshot", "Сделать скриншот"))
        .css_classes(["setup-entry"])
        .build();
    let id_entry = Entry::builder()
        .placeholder_text("screenshot")
        .css_classes(["setup-entry"])
        .build();

    let id_manual = Rc::new(Cell::new(false));
    let syncing_id = Rc::new(Cell::new(false));

    // Quick templates (1 click)
    form.append(&make_form_label(tr(
        lang,
        "Quick templates",
        "Быстрые шаблоны",
    )));
    let presets_flow = FlowBox::builder()
        .selection_mode(SelectionMode::None)
        .min_children_per_line(2)
        .max_children_per_line(4)
        .row_spacing(6)
        .column_spacing(6)
        .build();

    struct ButtonPreset {
        chip_en: &'static str,
        chip_ru: &'static str,
        icon: &'static str,
        text: &'static str,
        cmd: &'static str,
        tooltip_en: &'static str,
        tooltip_ru: &'static str,
        id: &'static str,
    }
    const PRESETS: [ButtonPreset; 4] = [
        ButtonPreset {
            chip_en: "󰄀 Screenshot",
            chip_ru: "󰄀 Скриншот",
            icon: "󰄀",
            text: "",
            cmd: "uwsm app -- hypr-screenshot area",
            tooltip_en: "Area screenshot",
            tooltip_ru: "Скриншот области",
            id: "screenshot",
        },
        ButtonPreset {
            chip_en: "󰆍 Terminal",
            chip_ru: "󰆍 Терминал",
            icon: "󰆍",
            text: "",
            cmd: "uwsm app -- kitty",
            tooltip_en: "Terminal",
            tooltip_ru: "Терминал",
            id: "terminal",
        },
        ButtonPreset {
            chip_en: "󰉋 Files",
            chip_ru: "󰉋 Файлы",
            icon: "󰉋",
            text: "",
            cmd: "uwsm app -- dolphin",
            tooltip_en: "File manager",
            tooltip_ru: "Файловый менеджер",
            id: "files",
        },
        ButtonPreset {
            chip_en: "󰅌 Clipboard",
            chip_ru: "󰅌 Буфер",
            icon: "󰅌",
            text: "",
            cmd: "uwsm app -- inerium-clipboard",
            tooltip_en: "Clipboard history",
            tooltip_ru: "История буфера",
            id: "clipboard",
        },
    ];

    for preset in PRESETS {
        let chip = Button::with_label(tr(lang, preset.chip_en, preset.chip_ru));
        chip.add_css_class("bg-preset-chip");
        let icon_w = icon_entry.downgrade();
        let text_w = text_entry.downgrade();
        let click_w = click_entry.downgrade();
        let tooltip_w = tooltip_entry.downgrade();
        let id_w = id_entry.downgrade();
        let existing_c = Rc::clone(&existing_custom_ids);
        let id_manual_c = Rc::clone(&id_manual);
        let syncing_c = Rc::clone(&syncing_id);
        chip.connect_clicked(move |_| {
            if let Some(e) = icon_w.upgrade() {
                e.set_text(preset.icon);
            }
            if let Some(e) = text_w.upgrade() {
                e.set_text(preset.text);
            }
            if let Some(e) = click_w.upgrade() {
                e.set_text(preset.cmd);
            }
            if let Some(e) = tooltip_w.upgrade() {
                e.set_text(tr(lang, preset.tooltip_en, preset.tooltip_ru));
            }
            if let Some(e) = id_w.upgrade() {
                let suggested = suggest_custom_id(preset.id, preset.cmd, &existing_c.borrow());
                syncing_c.set(true);
                e.set_text(&suggested);
                syncing_c.set(false);
                id_manual_c.set(false);
            }
        });
        presets_flow.insert(&chip, -1);
    }
    form.append(&presets_flow);

    // Icon + Text row
    form.append(&make_form_label(tr(
        lang,
        "Icon and label text",
        "Символ и текст кнопки",
    )));
    let label_row = Box::new(Orientation::Horizontal, 6);
    label_row.append(&icon_entry);

    let clear_icon_btn = Button::with_label("✕");
    clear_icon_btn.add_css_class("panel-zone-btn");
    clear_icon_btn.set_valign(Align::Center);
    clear_icon_btn.set_tooltip_text(Some(tr(lang, "Clear icon", "Очистить иконку")));
    {
        let icon_w = icon_entry.downgrade();
        clear_icon_btn.connect_clicked(move |_| {
            if let Some(e) = icon_w.upgrade() {
                e.set_text("");
            }
        });
    }
    label_row.append(&clear_icon_btn);
    label_row.append(&text_entry);
    form.append(&label_row);

    // 20-icon palette
    let icon_palette = FlowBox::builder()
        .selection_mode(SelectionMode::None)
        .min_children_per_line(6)
        .max_children_per_line(10)
        .row_spacing(4)
        .column_spacing(4)
        .build();

    const ICON_CHOICES: [(&str, &str, &str); 20] = [
        ("󰄀", "Screenshot / Camera", "Скриншот / Камера"),
        ("󰆍", "Terminal", "Терминал"),
        ("󰉋", "Files / Folder", "Файлы / Папка"),
        ("󰅌", "Clipboard", "Буфер обмена"),
        ("󰖟", "Browser / Web", "Браузер / Сеть"),
        ("󰎈", "Media / Music", "Медиа / Музыка"),
        ("󰕾", "Audio / Volume", "Звук / Громкость"),
        ("󰌾", "Lock", "Блокировка"),
        ("⏻", "Power", "Питание"),
        ("󰒓", "Settings", "Настройки"),
        ("󰍉", "Search", "Поиск"),
        ("󰂚", "Notifications", "Уведомления"),
        ("󰖩", "Wi-Fi / Network", "Wi-Fi / Сеть"),
        ("󰂯", "Bluetooth", "Bluetooth"),
        ("󰍹", "Display", "Экран"),
        ("󰃭", "Calendar", "Календарь"),
        ("󰈙", "Notes / Document", "Заметки / Документ"),
        ("󰑐", "Refresh / Sync", "Обновить / Синхронизация"),
        ("󰓎", "Star / Favorite", "Избранное"),
        ("󰐊", "Run / Play", "Запуск / Воспроизведение"),
    ];

    for (glyph, tip_en, tip_ru) in ICON_CHOICES {
        let pick_btn = Button::with_label(glyph);
        pick_btn.add_css_class("icon-pick-btn");
        pick_btn.set_tooltip_text(Some(tr(lang, tip_en, tip_ru)));
        let icon_w = icon_entry.downgrade();
        pick_btn.connect_clicked(move |_| {
            if let Some(e) = icon_w.upgrade() {
                e.set_text(glyph);
            }
        });
        icon_palette.insert(&pick_btn, -1);
    }
    form.append(&icon_palette);

    // Live preview updates
    let update_preview = {
        let icon_w = icon_entry.downgrade();
        let text_w = text_entry.downgrade();
        let preview_w = preview_lbl.downgrade();
        Rc::new(move || {
            let (Some(i_e), Some(t_e), Some(p_l)) =
                (icon_w.upgrade(), text_w.upgrade(), preview_w.upgrade())
            else {
                return;
            };
            let composed = compose_custom_label(&i_e.text(), &t_e.text());
            if composed.is_empty() {
                p_l.set_text(tr(lang, "Preview", "Предпросмотр"));
                p_l.add_css_class("card-muted");
            } else {
                p_l.set_text(&composed);
                p_l.remove_css_class("card-muted");
            }
        })
    };
    {
        let upd = Rc::clone(&update_preview);
        icon_entry.connect_changed(move |_| upd());
    }

    // Action & details
    form.append(&make_form_label(tr(
        lang,
        "Click command (optional)",
        "Команда при клике",
    )));
    form.append(&click_entry);

    form.append(&make_form_label(tr(
        lang,
        "Hover tooltip (optional)",
        "Подсказка при наведении",
    )));
    form.append(&tooltip_entry);

    form.append(&make_form_label(tr(
        lang,
        "Button ID (bar.toml)",
        "ID кнопки (bar.toml)",
    )));
    form.append(&id_entry);

    // Auto-suggest ID while user hasn't edited id_entry manually
    {
        let id_manual_c = Rc::clone(&id_manual);
        let syncing_c = Rc::clone(&syncing_id);
        id_entry.connect_changed(move |e| {
            if !syncing_c.get() {
                id_manual_c.set(!e.text().trim().is_empty());
            }
        });
    }

    let refresh_suggested_id = {
        let text_w = text_entry.downgrade();
        let click_w = click_entry.downgrade();
        let id_w = id_entry.downgrade();
        let existing_c = Rc::clone(&existing_custom_ids);
        let id_manual_c = Rc::clone(&id_manual);
        let syncing_c = Rc::clone(&syncing_id);
        Rc::new(move || {
            if id_manual_c.get() {
                return;
            }
            let (Some(t_e), Some(c_e), Some(i_e)) =
                (text_w.upgrade(), click_w.upgrade(), id_w.upgrade())
            else {
                return;
            };
            let suggested = suggest_custom_id(&t_e.text(), &c_e.text(), &existing_c.borrow());
            syncing_c.set(true);
            i_e.set_text(&suggested);
            syncing_c.set(false);
        })
    };
    {
        let upd = Rc::clone(&update_preview);
        let ref_id = Rc::clone(&refresh_suggested_id);
        text_entry.connect_changed(move |_| {
            upd();
            ref_id();
        });
    }
    {
        let ref_id = Rc::clone(&refresh_suggested_id);
        click_entry.connect_changed(move |_| ref_id());
    }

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
        .placeholder_text("echo OK")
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
        let custom_map_c = Rc::clone(&custom_map);
        let editing_id_c = Rc::clone(&editing_id);
        let on_create_c = Rc::clone(&on_create_rc);
        let on_update_c = Rc::clone(&on_update_rc);
        let icon_e = icon_entry.clone();
        let text_e = text_entry.clone();
        let click_e = click_entry.clone();
        let tip_e = tooltip_entry.clone();
        let id_e = id_entry.clone();
        let exec_e = exec_entry.clone();
        let int_e = interval_entry.clone();
        let err_l = err_lbl.clone();
        create_btn.connect_clicked(move |_| {
            let show_err = |msg: &str| {
                err_l.set_text(msg);
                err_l.set_visible(true);
            };

            let editing_target = editing_id_c.borrow().clone();
            let id = if let Some(ref existing_id) = editing_target {
                existing_id.clone()
            } else {
                let raw_id = id_e.text();
                let id_candidate = if raw_id.trim().is_empty() {
                    suggest_custom_id(&text_e.text(), &click_e.text(), &existing_ids_c.borrow())
                } else {
                    raw_id.to_string()
                };

                let normalized = match normalize_custom_id(&id_candidate) {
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

                if existing_ids_c.borrow().contains(&normalized) {
                    show_err(tr(
                        lang,
                        "A custom module with this ID already exists",
                        "Модуль с таким ID уже существует",
                    ));
                    return;
                }
                normalized
            };

            let raw_interval = int_e.text();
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

            let label = compose_custom_label(&icon_e.text(), &text_e.text());
            let built_cfg = match build_custom_module_config(
                &label,
                &click_e.text(),
                &tip_e.text(),
                &exec_e.text(),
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

            err_l.set_visible(false);
            if editing_target.is_some() {
                let merged = merge_edited_custom_config(custom_map_c.borrow().get(&id), built_cfg);
                on_update_c(id, merged);
            } else {
                on_create_c(id, built_cfg);
            }
            if let Some(w) = win_weak.upgrade() {
                w.close();
            }
        });
    }

    // Wire "+ Custom button" and row "Edit" buttons to populate the builder page cleanly
    {
        let stack_w = stack.downgrade();
        let editing_c = Rc::clone(&editing_id);
        let title_w = builder_title.downgrade();
        let btn_w = create_btn.downgrade();
        let icon_w = icon_entry.downgrade();
        let text_w = text_entry.downgrade();
        let click_w = click_entry.downgrade();
        let tip_w = tooltip_entry.downgrade();
        let id_w = id_entry.downgrade();
        let exec_w = exec_entry.downgrade();
        let int_w = interval_entry.downgrade();
        let toggle_w = script_toggle.downgrade();
        let err_w = err_lbl.downgrade();
        let id_man_c = Rc::clone(&id_manual);
        let sync_c = Rc::clone(&syncing_id);

        open_builder_btn.connect_clicked(move |_| {
            *editing_c.borrow_mut() = None;
            if let Some(t) = title_w.upgrade() {
                t.set_text(tr(lang, "New panel button", "Новая кнопка для панели"));
            }
            if let Some(b) = btn_w.upgrade() {
                b.set_label(tr(lang, "Create & Add", "Создать и добавить"));
            }
            if let Some(e) = icon_w.upgrade() { e.set_text(""); }
            if let Some(e) = text_w.upgrade() { e.set_text(""); }
            if let Some(e) = click_w.upgrade() { e.set_text(""); }
            if let Some(e) = tip_w.upgrade() { e.set_text(""); }
            if let Some(e) = exec_w.upgrade() { e.set_text(""); }
            if let Some(e) = int_w.upgrade() { e.set_text(""); }
            if let Some(t) = toggle_w.upgrade() { t.set_active(false); }
            if let Some(l) = err_w.upgrade() { l.set_visible(false); }
            if let Some(e) = id_w.upgrade() {
                sync_c.set(true);
                e.set_text("");
                e.set_sensitive(true);
                sync_c.set(false);
                id_man_c.set(false);
            }
            if let Some(s) = stack_w.upgrade() {
                s.set_visible_child_name("builder");
            }
        });
    }

    for (id, edit_btn) in edit_buttons {
        let stack_w = stack.downgrade();
        let editing_c = Rc::clone(&editing_id);
        let custom_map_c = Rc::clone(&custom_map);
        let title_w = builder_title.downgrade();
        let btn_w = create_btn.downgrade();
        let icon_w = icon_entry.downgrade();
        let text_w = text_entry.downgrade();
        let click_w = click_entry.downgrade();
        let tip_w = tooltip_entry.downgrade();
        let id_w = id_entry.downgrade();
        let exec_w = exec_entry.downgrade();
        let int_w = interval_entry.downgrade();
        let toggle_w = script_toggle.downgrade();
        let err_w = err_lbl.downgrade();
        let id_man_c = Rc::clone(&id_manual);
        let sync_c = Rc::clone(&syncing_id);

        edit_btn.connect_clicked(move |_| {
            let Some(cfg_item) = custom_map_c.borrow().get(&id).cloned() else {
                return;
            };
            *editing_c.borrow_mut() = Some(id.clone());
            if let Some(t) = title_w.upgrade() {
                t.set_text(&format!(
                    "{}: custom/{id}",
                    tr(lang, "Edit button", "Редактирование")
                ));
            }
            if let Some(b) = btn_w.upgrade() {
                b.set_label(tr(lang, "Save changes", "Сохранить"));
            }
            let (ico, txt) = split_custom_label(cfg_item.format.as_deref().unwrap_or(""));
            if let Some(e) = icon_w.upgrade() { e.set_text(&ico); }
            if let Some(e) = text_w.upgrade() { e.set_text(&txt); }
            if let Some(e) = click_w.upgrade() {
                e.set_text(cfg_item.on_click.as_deref().unwrap_or(""));
            }
            if let Some(e) = tip_w.upgrade() {
                e.set_text(cfg_item.tooltip.as_deref().unwrap_or(""));
            }
            let has_exec = !cfg_item.exec.trim().is_empty();
            if let Some(e) = exec_w.upgrade() { e.set_text(&cfg_item.exec); }
            if let Some(e) = int_w.upgrade() {
                e.set_text(&cfg_item.interval.map(|v| v.to_string()).unwrap_or_default());
            }
            if let Some(t) = toggle_w.upgrade() { t.set_active(has_exec); }
            if let Some(l) = err_w.upgrade() { l.set_visible(false); }
            if let Some(e) = id_w.upgrade() {
                sync_c.set(true);
                e.set_text(&id);
                e.set_sensitive(false);
                sync_c.set(false);
                id_man_c.set(true);
            }
            if let Some(s) = stack_w.upgrade() {
                s.set_visible_child_name("builder");
            }
        });
    }

    stack.add_named(&builder_page, Some("builder"));
    stack.set_visible_child_name("picker");

    shell.append(&stack);
    win.set_child(Some(&shell));
    win.present();
}

/// Opens a direct edit dialog for an existing `[custom.<id>]` module.
pub fn open_edit_custom_dialog(
    parent: Option<&Window>,
    id: &str,
    existing: &CustomModuleConfig,
    lang: Lang,
    on_save: impl Fn(String, CustomModuleConfig) + 'static,
) {
    let title = format!(
        "{}: custom/{id}",
        tr(lang, "Edit button", "Редактирование кнопки")
    );
    let win = Window::builder()
        .title(&title)
        .modal(true)
        .default_width(480)
        .default_height(460)
        .resizable(true)
        .css_classes(["setup-window"])
        .build();
    if let Some(p) = parent {
        win.set_transient_for(Some(p));
    }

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

    let shell = Box::new(Orientation::Vertical, 10);
    shell.add_css_class("setup-shell");
    shell.set_margin_top(14);
    shell.set_margin_bottom(14);
    shell.set_margin_start(14);
    shell.set_margin_end(14);

    let form = Box::new(Orientation::Vertical, 8);
    form.add_css_class("setup-subcard");

    let (init_ico, init_txt) = split_custom_label(existing.format.as_deref().unwrap_or(""));
    form.append(&make_form_label(tr(
        lang,
        "Icon and label text",
        "Символ и текст кнопки",
    )));
    let label_row = Box::new(Orientation::Horizontal, 6);
    let icon_entry = Entry::builder()
        .width_chars(6)
        .text(&init_ico)
        .placeholder_text("󰄀 / ★")
        .css_classes(["setup-entry"])
        .build();
    let text_entry = Entry::builder()
        .hexpand(true)
        .text(&init_txt)
        .placeholder_text(tr(lang, "Text (optional)", "Текст (необязательно)"))
        .css_classes(["setup-entry"])
        .build();
    label_row.append(&icon_entry);
    label_row.append(&text_entry);
    form.append(&label_row);

    form.append(&make_form_label(tr(
        lang,
        "Click command (optional)",
        "Команда при клике",
    )));
    let click_entry = Entry::builder()
        .text(existing.on_click.as_deref().unwrap_or(""))
        .css_classes(["setup-entry"])
        .build();
    form.append(&click_entry);

    form.append(&make_form_label(tr(
        lang,
        "Hover tooltip (optional)",
        "Подсказка при наведении",
    )));
    let tooltip_entry = Entry::builder()
        .text(existing.tooltip.as_deref().unwrap_or(""))
        .css_classes(["setup-entry"])
        .build();
    form.append(&tooltip_entry);

    form.append(&make_form_label(tr(
        lang,
        "Script command (exec, optional)",
        "Команда скрипта (exec, опционально)",
    )));
    let exec_entry = Entry::builder()
        .text(&existing.exec)
        .css_classes(["setup-entry"])
        .build();
    form.append(&exec_entry);

    form.append(&make_form_label(tr(
        lang,
        "Interval in seconds (empty or 0 = streaming)",
        "Интервал в секундах (пусто или 0 = потоковый режим)",
    )));
    let interval_entry = Entry::builder()
        .text(existing.interval.map(|v| v.to_string()).unwrap_or_default())
        .css_classes(["setup-entry"])
        .build();
    form.append(&interval_entry);

    let err_lbl = Label::new(None);
    err_lbl.add_css_class("status-msg");
    err_lbl.add_css_class("err");
    err_lbl.set_xalign(0.0);
    err_lbl.set_wrap(true);
    err_lbl.set_visible(false);
    form.append(&err_lbl);

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .child(&form)
        .build();
    shell.append(&scroll);

    let actions = Box::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    let cancel_btn = Button::with_label(tr(lang, "Cancel", "Отмена"));
    cancel_btn.add_css_class("btn-secondary");
    {
        let win_w = win.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(w) = win_w.upgrade() {
                w.close();
            }
        });
    }
    let save_btn = Button::with_label(tr(lang, "Save", "Сохранить"));
    save_btn.add_css_class("btn-primary");
    actions.append(&cancel_btn);
    actions.append(&save_btn);
    shell.append(&actions);

    let id_owned = id.to_string();
    let prev_cfg = existing.clone();
    let win_w = win.downgrade();
    save_btn.connect_clicked(move |_| {
        let trimmed_int = interval_entry.text().trim().to_string();
        let interval = if trimmed_int.is_empty() {
            None
        } else if let Ok(v) = trimmed_int.parse::<u64>() {
            Some(v)
        } else {
            err_lbl.set_text(tr(
                lang,
                "Interval must be a non-negative integer",
                "Интервал должен быть целым неотрицательным числом",
            ));
            err_lbl.set_visible(true);
            return;
        };
        let label = compose_custom_label(&icon_entry.text(), &text_entry.text());
        match build_custom_module_config(
            &label,
            &click_entry.text(),
            &tooltip_entry.text(),
            &exec_entry.text(),
            interval,
        ) {
            Ok(built) => {
                let merged = merge_edited_custom_config(Some(&prev_cfg), built);
                on_save(id_owned.clone(), merged);
                if let Some(w) = win_w.upgrade() {
                    w.close();
                }
            }
            Err(_) => {
                err_lbl.set_text(tr(
                    lang,
                    "Enter button text/icon or a script command",
                    "Укажите текст/иконку кнопки или команду скрипта",
                ));
                err_lbl.set_visible(true);
            }
        }
    });

    win.set_child(Some(&shell));
    win.present();
}

/// Opens a modal dialog for configuring `[outputs.*]` overrides (visibility and position per monitor).
pub fn open_outputs_dialog(
    parent: Option<&Window>,
    cfg: &BarConfig,
    connected_monitors: &[String],
    lang: Lang,
    on_save: impl Fn(BTreeMap<String, OutputOverrideConfig>) + 'static,
) {
    let win = Window::builder()
        .title(tr(
            lang,
            "Monitor Overrides ([outputs.*])",
            "Настройка по мониторам ([outputs.*])",
        ))
        .modal(true)
        .default_width(520)
        .default_height(380)
        .resizable(true)
        .css_classes(["setup-window"])
        .build();
    if let Some(p) = parent {
        win.set_transient_for(Some(p));
    }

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

    let mut all_outputs: BTreeSet<String> = connected_monitors.iter().cloned().collect();
    for k in cfg.outputs.keys() {
        all_outputs.insert(k.clone());
    }
    let connected_set: BTreeSet<&str> = connected_monitors.iter().map(String::as_str).collect();

    let shell = Box::new(Orientation::Vertical, 10);
    shell.add_css_class("setup-shell");
    shell.set_margin_top(14);
    shell.set_margin_bottom(14);
    shell.set_margin_start(14);
    shell.set_margin_end(14);

    let hint = Label::new(Some(tr(
        lang,
        "Override bar position or hide the panel on individual monitors.",
        "Переопределите положение панели или скройте её на отдельных мониторах.",
    )));
    hint.add_css_class("card-muted");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    shell.append(&hint);

    let list_box = Box::new(Orientation::Vertical, 8);
    let pos_labels = [
        tr(lang, "Global (default)", "Общая (по умолчанию)"),
        tr(lang, "Top", "Верх"),
        tr(lang, "Bottom", "Низ"),
        tr(lang, "Left", "Слева"),
        tr(lang, "Right", "Справа"),
    ];

    let mut row_controls: Vec<(String, Switch, DropDown)> = Vec::new();
    if all_outputs.is_empty() {
        let empty = Label::new(Some(tr(
            lang,
            "No connected monitors detected.",
            "Подключённые мониторы не найдены.",
        )));
        empty.add_css_class("card-muted");
        empty.set_xalign(0.0);
        list_box.append(&empty);
    } else {
        for connector in all_outputs {
            let ov = cfg.outputs.get(&connector);
            let row = Box::new(Orientation::Horizontal, 10);
            row.add_css_class("kbd-row");

            let name_col = Box::new(Orientation::Vertical, 2);
            name_col.set_hexpand(true);
            let name_lbl = Label::new(Some(&connector));
            name_lbl.add_css_class("card-meta");
            name_lbl.set_xalign(0.0);
            let state_lbl = Label::new(Some(if connected_set.contains(connector.as_str()) {
                tr(lang, "Connected", "Подключён")
            } else {
                tr(lang, "Disconnected (saved)", "Отключён (сохранён)")
            }));
            state_lbl.add_css_class("card-muted");
            state_lbl.set_xalign(0.0);
            name_col.append(&name_lbl);
            name_col.append(&state_lbl);
            row.append(&name_col);

            let pos_dd = DropDown::new(Some(StringList::new(&pos_labels)), gtk4::Expression::NONE);
            pos_dd.add_css_class("setup-dropdown");
            pos_dd.set_valign(Align::Center);
            let sel_idx = match ov.and_then(|o| o.position) {
                None => 0,
                Some(BarPosition::Top) => 1,
                Some(BarPosition::Bottom) => 2,
                Some(BarPosition::Left) => 3,
                Some(BarPosition::Right) => 4,
            };
            pos_dd.set_selected(sel_idx);
            row.append(&pos_dd);

            let vis_sw = Switch::new();
            vis_sw.set_active(ov.and_then(|o| o.enabled).unwrap_or(true));
            vis_sw.set_valign(Align::Center);
            vis_sw.set_tooltip_text(Some(tr(
                lang,
                "Show bar on this monitor",
                "Показывать панель на этом мониторе",
            )));
            row.append(&vis_sw);

            list_box.append(&row);
            row_controls.push((connector, vis_sw, pos_dd));
        }
    }

    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .child(&list_box)
        .build();
    shell.append(&scroll);

    let actions = Box::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    let cancel_btn = Button::with_label(tr(lang, "Cancel", "Отмена"));
    cancel_btn.add_css_class("btn-secondary");
    {
        let win_w = win.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(w) = win_w.upgrade() {
                w.close();
            }
        });
    }
    let save_btn = Button::with_label(tr(lang, "Apply", "Применить"));
    save_btn.add_css_class("btn-primary");
    actions.append(&cancel_btn);
    actions.append(&save_btn);
    shell.append(&actions);

    let initial_outputs = cfg.outputs.clone();
    let win_w = win.downgrade();
    save_btn.connect_clicked(move |_| {
        let mut next_outputs = initial_outputs.clone();
        for (connector, vis_sw, pos_dd) in &row_controls {
            let enabled = vis_sw.is_active();
            let pos = match pos_dd.selected() {
                1 => Some(BarPosition::Top),
                2 => Some(BarPosition::Bottom),
                3 => Some(BarPosition::Left),
                4 => Some(BarPosition::Right),
                _ => None,
            };
            apply_output_override(&mut next_outputs, connector, enabled, pos);
        }
        on_save(next_outputs);
        if let Some(w) = win_w.upgrade() {
            w.close();
        }
    });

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

    #[test]
    fn compose_custom_label_joins_and_trims_parts() {
        assert_eq!(compose_custom_label(" 󰄀 ", " Shot "), "󰄀 Shot");
        assert_eq!(compose_custom_label(" 󰄀 ", "   "), "󰄀");
        assert_eq!(compose_custom_label("  ", " Shot "), "Shot");
        assert_eq!(compose_custom_label("  ", "  "), "");
    }

    #[test]
    fn suggest_custom_id_uses_text_or_cmd_and_resolves_collisions() {
        let mut existing = BTreeSet::new();
        assert_eq!(
            suggest_custom_id("My Shot!", "uwsm app -- hypr-screenshot area", &existing),
            "my-shot"
        );
        assert_eq!(
            suggest_custom_id("Скриншот", "uwsm app -- hypr-screenshot area", &existing),
            "hypr-screenshot"
        );
        assert_eq!(
            suggest_custom_id("", "env sh -c /usr/bin/kitty --title hi", &existing),
            "kitty"
        );
        assert_eq!(suggest_custom_id("", "   ", &existing), "button");

        existing.insert("hypr-screenshot".to_string());
        existing.insert("hypr-screenshot-2".to_string());
        assert_eq!(
            suggest_custom_id("", "uwsm app -- hypr-screenshot area", &existing),
            "hypr-screenshot-3"
        );

        let long_text = "abcdefghijklmnopqrstuvwxyz0123456789";
        let first_long = suggest_custom_id(long_text, "", &existing);
        assert!(first_long.len() <= 28);
        existing.insert(first_long.clone());
        let second_long = suggest_custom_id(long_text, "", &existing);
        assert!(second_long.len() <= MAX_CUSTOM_ID_LEN);
        assert!(second_long.ends_with("-2"));
    }

    #[test]
    fn split_custom_label_and_output_override_helpers() {
        assert_eq!(split_custom_label("󰄀 Shot"), ("󰄀".to_string(), "Shot".to_string()));
        assert_eq!(split_custom_label("󰄀"), ("󰄀".to_string(), String::new()));
        assert_eq!(split_custom_label("CPU"), (String::new(), "CPU".to_string()));

        let mut outputs = BTreeMap::new();
        apply_output_override(&mut outputs, "DP-1", false, Some(BarPosition::Bottom));
        assert_eq!(outputs["DP-1"].enabled, Some(false));
        assert_eq!(outputs["DP-1"].position, Some(BarPosition::Bottom));

        // Resetting both back to defaults removes the empty entry cleanly.
        apply_output_override(&mut outputs, "DP-1", true, None);
        assert!(!outputs.contains_key("DP-1"));
    }
}
