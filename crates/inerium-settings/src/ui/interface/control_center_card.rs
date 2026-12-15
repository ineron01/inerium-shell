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
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DragSource, DropTarget, Entry, EventControllerKey, FlowBox, Label,
    Orientation, Revealer, RevealerTransitionType, SelectionMode, Switch, ToggleButton, Widget,
    WidgetPaintable, Window, gdk, gio, glib,
};
use inerium_tools::desktop::control_center::{
    ControlCenterConfig, CustomTileConfig, EXTRA_BUILTIN_TILES, custom_tile_key,
    is_extra_builtin_tile, load_control_center_config, normalize_tiles_order, pack_tile_rows,
    parse_custom_tile_key, sanitize_custom_tile_id, save_control_center_config, send_reload_config,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

type ConfigGetter = fn(&ControlCenterConfig) -> bool;
type ConfigSetter = fn(&mut ControlCenterConfig, bool);

#[derive(Clone, Copy)]
struct FieldSpec {
    en: &'static str,
    ru: &'static str,
    getter: ConfigGetter,
    setter: ConfigSetter,
}

const UPDATES_FIELD: FieldSpec = FieldSpec {
    en: "Updates indicator",
    ru: "Индикатор обновлений",
    getter: |c| c.show_updates,
    setter: |c, v| c.show_updates = v,
};

fn header_button_spec(id: &str) -> Option<FieldSpec> {
    match id {
        "quick_share" => Some(FieldSpec {
            en: "Quick Share button",
            ru: "Кнопка Quick Share",
            getter: |c| c.show_quick_share,
            setter: |c, v| c.show_quick_share = v,
        }),
        "settings" => Some(FieldSpec {
            en: "Settings & theme button",
            ru: "Кнопка настроек и темы",
            getter: |c| c.show_settings,
            setter: |c, v| c.show_settings = v,
        }),
        "autolock" => Some(FieldSpec {
            en: "Autolock toggle",
            ru: "Кнопка автоблокировки",
            getter: |c| c.show_autolock,
            setter: |c, v| c.show_autolock = v,
        }),
        "lock" => Some(FieldSpec {
            en: "Lock screen",
            ru: "Блокировка экрана",
            getter: |c| c.show_lock,
            setter: |c, v| c.show_lock = v,
        }),
        "power" => Some(FieldSpec {
            en: "Power menu",
            ru: "Меню питания",
            getter: |c| c.show_power,
            setter: |c, v| c.show_power = v,
        }),
        _ => None,
    }
}

fn header_button_icon(id: &str) -> &'static str {
    match id {
        "quick_share" => "󰕓",
        "settings" => "󰒓",
        "autolock" => "󰒳",
        "lock" => "󰌾",
        "power" => "⏻",
        _ => "•",
    }
}

const SLIDER_DISPLAY_FIELDS: &[FieldSpec] = &[
    FieldSpec {
        en: "Volume",
        ru: "Громкость",
        getter: |c| c.show_volume,
        setter: |c, v| c.show_volume = v,
    },
    FieldSpec {
        en: "Laptop brightness",
        ru: "Яркость экрана ноутбука",
        getter: |c| c.show_brightness,
        setter: |c, v| c.show_brightness = v,
    },
    FieldSpec {
        en: "External monitor brightness (DDC)",
        ru: "Яркость внешнего монитора (DDC)",
        getter: |c| c.show_ddc,
        setter: |c, v| c.show_ddc = v,
    },
    FieldSpec {
        en: "Night Light",
        ru: "Ночной свет",
        getter: |c| c.show_night_light,
        setter: |c, v| c.show_night_light = v,
    },
];

const POWER_COOLING_FIELDS: &[FieldSpec] = &[
    FieldSpec {
        en: "Power profiles",
        ru: "Профили питания",
        getter: |c| c.show_power_profiles,
        setter: |c, v| c.show_power_profiles = v,
    },
    FieldSpec {
        en: "Fan telemetry",
        ru: "Телеметрия кулеров",
        getter: |c| c.show_fan_telemetry,
        setter: |c, v| c.show_fan_telemetry = v,
    },
    FieldSpec {
        en: "Cooler Boost",
        ru: "Cooler Boost",
        getter: |c| c.show_cooler_boost,
        setter: |c, v| c.show_cooler_boost = v,
    },
    FieldSpec {
        en: "Battery charge limit",
        ru: "Лимит заряда батареи",
        getter: |c| c.show_battery_limit,
        setter: |c, v| c.show_battery_limit = v,
    },
];

const SEC_DND_PREFIX: &str = "cc-sec:";
const TILE_DND_PREFIX: &str = "cc-tile:";

const QUICK_TILE_ICONS: [(&str, &str, &str); 12] = [
    ("󰆍", "Terminal", "Терминал"),
    ("󰄀", "Screenshot", "Скриншот"),
    ("󰉋", "Files", "Файлы"),
    ("󰖟", "Browser", "Браузер"),
    ("󰅌", "Clipboard", "Буфер обмена"),
    ("󰎈", "Media", "Медиа"),
    ("󰒓", "Settings", "Настройки"),
    ("󰌾", "Lock", "Блокировка"),
    ("󰑐", "Refresh / Sync", "Обновить"),
    ("󰈙", "Notes", "Заметки"),
    ("󰓎", "Favorite", "Избранное"),
    ("󰐊", "Run action", "Запуск"),
];

/// Encodes a section ID as an isolated DnD payload (`"cc-sec:<id>"`).
pub fn encode_section_payload(id: &str) -> String {
    format!("{SEC_DND_PREFIX}{id}")
}

/// Decodes a section DnD payload produced by [`encode_section_payload`].
pub fn decode_section_payload(raw: &str) -> Option<&str> {
    raw.trim()
        .strip_prefix(SEC_DND_PREFIX)
        .filter(|s| !s.is_empty())
}

/// Encodes a tile ID as an isolated DnD payload (`"cc-tile:<id>"`).
pub fn encode_tile_payload(id: &str) -> String {
    format!("{TILE_DND_PREFIX}{id}")
}

/// Decodes a tile DnD payload produced by [`encode_tile_payload`].
pub fn decode_tile_payload(raw: &str) -> Option<&str> {
    raw.trim()
        .strip_prefix(TILE_DND_PREFIX)
        .filter(|s| !s.is_empty())
}

/// Moves `from_id` to `to_id`'s index inside `items`, returning `false` on self-drop or unknown IDs.
pub fn dnd_reorder_ids(items: &mut Vec<String>, from_id: &str, to_id: &str) -> bool {
    if from_id == to_id {
        return false;
    }
    let Some(from_idx) = items.iter().position(|id| id == from_id) else {
        return false;
    };
    let Some(to_idx) = items.iter().position(|id| id == to_id) else {
        return false;
    };
    let item = items.remove(from_idx);
    let insert_idx = to_idx.min(items.len());
    items.insert(insert_idx, item);
    true
}

/// Creates or updates a custom quick tile in `cfg` and normalizes `cfg.tiles_order`.
pub fn upsert_custom_tile(
    cfg: &mut ControlCenterConfig,
    edit_id: Option<&str>,
    tile: CustomTileConfig,
) -> Result<String, String> {
    let label = tile.label.trim().to_string();
    let command = tile.command.trim().to_string();
    if label.is_empty() {
        return Err("Tile label must not be empty".to_string());
    }
    if command.is_empty() {
        return Err("Tile command must not be empty".to_string());
    }

    let cleaned = CustomTileConfig {
        label,
        icon: tile.icon.trim().to_string(),
        command,
        enabled: tile.enabled,
    };

    let id = match edit_id {
        Some(existing) => existing.to_string(),
        None => {
            let base = sanitize_custom_tile_id(&cleaned.label);
            if !cfg.custom_tiles.contains_key(&base) {
                base
            } else {
                let mut chosen = base.clone();
                for n in 2usize.. {
                    let candidate = format!("{base}-{n}");
                    if !cfg.custom_tiles.contains_key(&candidate) {
                        chosen = candidate;
                        break;
                    }
                }
                chosen
            }
        }
    };

    cfg.custom_tiles.insert(id.clone(), cleaned);
    if edit_id.is_none() {
        let key = custom_tile_key(&id);
        if !cfg.tiles_order.iter().any(|existing| existing == &key) {
            cfg.tiles_order.push(key);
        }
    }
    cfg.tiles_order = normalize_tiles_order(&cfg.tiles_order, &cfg.custom_tiles);
    Ok(id)
}

/// Removes a custom quick tile from `cfg.custom_tiles`, `cfg.tiles_order`, and `cfg.tile_spans`.
pub fn delete_custom_tile(cfg: &mut ControlCenterConfig, id: &str) -> bool {
    let removed = cfg.custom_tiles.remove(id).is_some();
    let key = custom_tile_key(id);
    let before = cfg.tiles_order.len();
    cfg.tiles_order.retain(|item| item != &key);
    let span_removed = cfg.tile_spans.remove(&key).is_some();
    removed || span_removed || cfg.tiles_order.len() != before
}

/// Moves a header button at `idx` earlier (`move_earlier = true`) or later (`false`).
pub fn move_header_item(order: &mut [String], idx: usize, move_earlier: bool) -> bool {
    if move_earlier {
        if idx == 0 || idx >= order.len() {
            return false;
        }
        order.swap(idx - 1, idx);
        true
    } else {
        if idx + 1 >= order.len() {
            return false;
        }
        order.swap(idx, idx + 1);
        true
    }
}

/// Adds an opt-in extra built-in tile ID to `cfg.tiles_order` if not already present.
pub fn add_extra_builtin_tile(cfg: &mut ControlCenterConfig, id: &str) -> bool {
    if !is_extra_builtin_tile(id) || cfg.tiles_order.iter().any(|existing| existing == id) {
        return false;
    }
    cfg.tiles_order.push(id.to_string());
    cfg.tiles_order = normalize_tiles_order(&cfg.tiles_order, &cfg.custom_tiles);
    true
}

/// Removes an opt-in extra built-in tile ID from `cfg.tiles_order` and `cfg.tile_spans`.
pub fn remove_extra_builtin_tile(cfg: &mut ControlCenterConfig, id: &str) -> bool {
    if !is_extra_builtin_tile(id) {
        return false;
    }
    let before = cfg.tiles_order.len();
    cfg.tiles_order.retain(|item| item != id);
    let span_removed = cfg.tile_spans.remove(id).is_some();
    span_removed || cfg.tiles_order.len() != before
}

fn builtin_tile_icon(id: &str) -> &'static str {
    match id {
        "wifi" => "󰤨",
        "bluetooth" => "󰂯",
        "dnd" => "󰂛",
        "mic" => "󰍬",
        "notifications" => "󰂚",
        "autolock" => "󰒳",
        "night_light" => "󰖔",
        "theme" => "󰔎",
        "quick_share" => "󰕓",
        "settings" => "󰒓",
        "lock" => "󰌾",
        "power" => "⏻",
        _ => "󰆍",
    }
}

fn extra_tile_label(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        "notifications" => Some(("Notifications", "Уведомления")),
        "autolock" => Some(("Autolock", "Автоблокировка")),
        "night_light" => Some(("Night Light", "Ночной свет")),
        "theme" => Some(("Theme", "Тема")),
        "quick_share" => Some(("Quick Share", "Quick Share")),
        "settings" => Some(("Settings", "Настройки")),
        "lock" => Some(("Lock", "Блокировка")),
        "power" => Some(("Power", "Питание")),
        _ => None,
    }
}

fn tile_spec(id: &str) -> Option<FieldSpec> {
    match id {
        "wifi" => Some(FieldSpec {
            en: "Wi-Fi",
            ru: "Wi-Fi",
            getter: |c| c.show_wifi,
            setter: |c, v| c.show_wifi = v,
        }),
        "bluetooth" => Some(FieldSpec {
            en: "Bluetooth",
            ru: "Bluetooth",
            getter: |c| c.show_bluetooth,
            setter: |c, v| c.show_bluetooth = v,
        }),
        "dnd" => Some(FieldSpec {
            en: "Do Not Disturb",
            ru: "Не беспокоить",
            getter: |c| c.show_dnd,
            setter: |c, v| c.show_dnd = v,
        }),
        "mic" => Some(FieldSpec {
            en: "Microphone",
            ru: "Микрофон",
            getter: |c| c.show_mic,
            setter: |c, v| c.show_mic = v,
        }),
        _ => None,
    }
}

fn section_title(id: &str, lang: Lang) -> &'static str {
    match id {
        "tiles" => tr(lang, "Quick Tiles", "Быстрые плитки"),
        "sliders" => tr(lang, "Sliders & Display", "Ползунки и экран"),
        "power" => tr(lang, "Power & Cooling", "Питание и охлаждение"),
        _ => "",
    }
}

fn clear_box_children(container: &Box) {
    let mut child: Option<Widget> = container.first_child();
    while let Some(w) = child {
        child = w.next_sibling();
        container.remove(&w);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveDrag {
    None,
    Section,
    Tile,
}

#[derive(Clone)]
struct CardCtx {
    state: Rc<RefCell<ControlCenterConfig>>,
    syncing: Rc<Cell<bool>>,
    loaded: Rc<Cell<bool>>,
    pending: Rc<RefCell<Option<ControlCenterConfig>>>,
    in_flight: Rc<Cell<bool>>,
    active_drag: Rc<Cell<ActiveDrag>>,
    status_cb: StatusCallback,
    updates_switch: glib::WeakRef<Switch>,
    header_buttons_box: glib::WeakRef<Box>,
    preview_box: glib::WeakRef<Box>,
    sections_box: glib::WeakRef<Box>,
    lang: Lang,
}

fn enqueue_save(ctx: &CardCtx, cfg: ControlCenterConfig) {
    *ctx.pending.borrow_mut() = Some(cfg);
    if ctx.in_flight.get() {
        return;
    }
    ctx.in_flight.set(true);

    let pending_c = Rc::clone(&ctx.pending);
    let in_flight_c = Rc::clone(&ctx.in_flight);
    let status_c = ctx.status_cb.clone();
    let lang = ctx.lang;
    // Hold the application so closing the window right after a toggle cannot abort the disk write.
    let hold = gio::Application::default().map(|a| a.hold());

    glib::MainContext::default().spawn_local(async move {
        let _hold = hold;
        loop {
            let next_cfg = pending_c.borrow_mut().take();
            let Some(next_cfg) = next_cfg else {
                break;
            };
            let res = gio::spawn_blocking(move || {
                save_control_center_config(&next_cfg)?;
                let _ = send_reload_config();
                Ok::<(), String>(())
            })
            .await;

            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => status_c.error(&format!(
                    "{}: {e}",
                    tr(
                        lang,
                        "Failed to save Control Center settings",
                        "Ошибка сохранения настроек Центра управления"
                    )
                )),
                Err(e) => status_c.error(&format!("Task error: {e:?}")),
            }
        }
        in_flight_c.set(false);
    });
}

fn rebuild_header_buttons(ctx: &CardCtx, cfg: &ControlCenterConfig, sensitive: bool) {
    let Some(header_buttons_box) = ctx.header_buttons_box.upgrade() else {
        return;
    };
    clear_box_children(&header_buttons_box);

    ctx.syncing.set(true);
    let total = cfg.header_order.len();
    for (idx, id) in cfg.header_order.iter().enumerate() {
        let Some(spec) = header_button_spec(id) else {
            continue;
        };

        let row = Box::new(Orientation::Horizontal, 6);

        let ico_lbl = Label::new(Some(header_button_icon(id)));
        ico_lbl.add_css_class("card-meta");
        ico_lbl.set_valign(Align::Center);
        row.append(&ico_lbl);

        let lbl = Label::new(Some(tr(ctx.lang, spec.en, spec.ru)));
        lbl.add_css_class("card-meta");
        lbl.set_xalign(0.0);
        lbl.set_hexpand(true);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        row.append(&lbl);

        let up_btn = Button::with_label("↑");
        up_btn.add_css_class("kbd-action-btn");
        up_btn.set_valign(Align::Center);
        up_btn.set_sensitive(sensitive && idx > 0);
        up_btn.set_tooltip_text(Some(tr(
            ctx.lang,
            "Move earlier",
            "Переместить левее / выше",
        )));
        {
            let ctx_c = ctx.clone();
            up_btn.connect_clicked(move |_| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if !move_header_item(&mut st.header_order, idx, true) {
                        return;
                    }
                    st.clone()
                };
                rebuild_header_buttons(&ctx_c, &snapshot, true);
                render_preview(&ctx_c, &snapshot);
                enqueue_save(&ctx_c, snapshot);
            });
        }
        row.append(&up_btn);

        let down_btn = Button::with_label("↓");
        down_btn.add_css_class("kbd-action-btn");
        down_btn.set_valign(Align::Center);
        down_btn.set_sensitive(sensitive && idx + 1 < total);
        down_btn.set_tooltip_text(Some(tr(
            ctx.lang,
            "Move later",
            "Переместить правее / ниже",
        )));
        {
            let ctx_c = ctx.clone();
            down_btn.connect_clicked(move |_| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if !move_header_item(&mut st.header_order, idx, false) {
                        return;
                    }
                    st.clone()
                };
                rebuild_header_buttons(&ctx_c, &snapshot, true);
                render_preview(&ctx_c, &snapshot);
                enqueue_save(&ctx_c, snapshot);
            });
        }
        row.append(&down_btn);

        let sw = Switch::builder()
            .active((spec.getter)(cfg))
            .valign(Align::Center)
            .sensitive(sensitive)
            .build();
        attach_switch_handler(ctx, &sw, spec.setter);
        row.append(&sw);

        header_buttons_box.append(&row);
    }
    ctx.syncing.set(false);
}

fn sync_header_controls(ctx: &CardCtx, cfg: &ControlCenterConfig, sensitive: bool) {
    ctx.syncing.set(true);
    if let Some(sw) = ctx.updates_switch.upgrade() {
        sw.set_active(cfg.show_updates);
        sw.set_sensitive(sensitive);
    }
    ctx.syncing.set(false);
    rebuild_header_buttons(ctx, cfg, sensitive);
}

fn render_preview(ctx: &CardCtx, cfg: &ControlCenterConfig) {
    let Some(preview_box) = ctx.preview_box.upgrade() else {
        return;
    };
    clear_box_children(&preview_box);

    let title = Label::new(Some(tr(
        ctx.lang,
        "Layout Preview",
        "Предпросмотр структуры",
    )));
    title.add_css_class("section-label");
    title.set_xalign(0.0);
    preview_box.append(&title);

    // Header summary
    let mut header_items: Vec<&str> = Vec::new();
    if cfg.show_updates {
        header_items.push(tr(ctx.lang, UPDATES_FIELD.en, UPDATES_FIELD.ru));
    }
    for id in &cfg.header_order {
        if let Some(spec) = header_button_spec(id)
            && (spec.getter)(cfg)
        {
            header_items.push(tr(ctx.lang, spec.en, spec.ru));
        }
    }
    let total_header_items = 1 + cfg.header_order.len();
    let header_line = Label::new(Some(&format!(
        "{} ({}/{}): {}",
        tr(ctx.lang, "Header", "Шапка"),
        header_items.len(),
        total_header_items,
        if header_items.is_empty() {
            tr(ctx.lang, "hidden", "скрыта").to_string()
        } else {
            header_items.join(" • ")
        }
    )));
    header_line.add_css_class("card-muted");
    header_line.set_xalign(0.0);
    header_line.set_wrap(true);
    preview_box.append(&header_line);

    // Ordered sections
    for section_id in &cfg.sections_order {
        match section_id.as_str() {
            "tiles" => {
                let visible_tiles: Vec<(String, u8)> = cfg
                    .tiles_order
                    .iter()
                    .filter_map(|id| {
                        let span = cfg.tile_span(id);
                        if let Some(spec) = tile_spec(id) {
                            return (spec.getter)(cfg)
                                .then(|| (tr(ctx.lang, spec.en, spec.ru).to_string(), span));
                        }
                        if let Some((en, ru)) = extra_tile_label(id) {
                            return Some((
                                format!("{} {}", builtin_tile_icon(id), tr(ctx.lang, en, ru)),
                                span,
                            ));
                        }
                        let cid = parse_custom_tile_key(id)?;
                        let tile = cfg.custom_tiles.get(cid)?;
                        if !tile.enabled {
                            return None;
                        }
                        let ico = tile.icon.trim();
                        let lbl = tile.label.trim();
                        let text = if lbl.is_empty() { cid } else { lbl };
                        let formatted = if ico.is_empty() {
                            text.to_string()
                        } else {
                            format!("{ico} {text}")
                        };
                        Some((formatted, span))
                    })
                    .collect();

                if visible_tiles.is_empty() {
                    let muted = Label::new(Some(&format!(
                        "{}: {}",
                        section_title("tiles", ctx.lang),
                        tr(ctx.lang, "hidden", "скрыта")
                    )));
                    muted.add_css_class("card-muted");
                    muted.set_xalign(0.0);
                    preview_box.append(&muted);
                } else {
                    for row_items in pack_tile_rows(&visible_tiles, |(_, span)| *span) {
                        let row = Box::new(Orientation::Horizontal, 6);
                        row.set_homogeneous(true);
                        let is_single_1x = row_items.len() == 1
                            && row_items.first().is_some_and(|(_, span)| *span < 2);
                        for (name, _) in row_items {
                            let badge = Label::new(Some(name));
                            badge.add_css_class("kbd-badge");
                            badge.set_hexpand(true);
                            badge.set_xalign(0.5);
                            badge.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                            row.append(&badge);
                        }
                        if is_single_1x {
                            let spacer = Box::new(Orientation::Horizontal, 0);
                            spacer.set_hexpand(true);
                            row.append(&spacer);
                        }
                        preview_box.append(&row);
                    }
                }
            }
            "sliders" => {
                let visible: Vec<&str> = SLIDER_DISPLAY_FIELDS
                    .iter()
                    .filter(|f| (f.getter)(cfg))
                    .map(|f| tr(ctx.lang, f.en, f.ru))
                    .collect();
                let line = if visible.is_empty() {
                    format!(
                        "{}: {}",
                        section_title("sliders", ctx.lang),
                        tr(ctx.lang, "hidden", "скрыта")
                    )
                } else {
                    format!(
                        "{}: {}",
                        section_title("sliders", ctx.lang),
                        visible.join(" • ")
                    )
                };
                let lbl = Label::new(Some(&line));
                lbl.add_css_class("card-muted");
                lbl.set_xalign(0.0);
                lbl.set_wrap(true);
                preview_box.append(&lbl);
            }
            "power" => {
                let visible: Vec<&str> = POWER_COOLING_FIELDS
                    .iter()
                    .filter(|f| (f.getter)(cfg))
                    .map(|f| tr(ctx.lang, f.en, f.ru))
                    .collect();
                let line = if visible.is_empty() {
                    format!(
                        "{}: {}",
                        section_title("power", ctx.lang),
                        tr(ctx.lang, "hidden", "скрыта")
                    )
                } else {
                    format!(
                        "{}: {}",
                        section_title("power", ctx.lang),
                        visible.join(" • ")
                    )
                };
                let lbl = Label::new(Some(&line));
                lbl.add_css_class("card-muted");
                lbl.set_xalign(0.0);
                lbl.set_wrap(true);
                preview_box.append(&lbl);
            }
            _ => {}
        }
    }
}

fn attach_switch_handler(ctx: &CardCtx, sw: &Switch, setter: ConfigSetter) {
    let ctx_c = ctx.clone();
    sw.connect_state_set(move |_, active| {
        if ctx_c.syncing.get() || !ctx_c.loaded.get() {
            return glib::Propagation::Proceed;
        }
        let snapshot = {
            let mut st = ctx_c.state.borrow_mut();
            setter(&mut st, active);
            st.clone()
        };
        render_preview(&ctx_c, &snapshot);
        enqueue_save(&ctx_c, snapshot);
        glib::Propagation::Proceed
    });
}

fn refresh_ui_and_save(ctx: &CardCtx, snapshot: ControlCenterConfig) {
    rebuild_sections(ctx, &snapshot, true);
    render_preview(ctx, &snapshot);
    enqueue_save(ctx, snapshot);
}

fn open_custom_tile_modal(
    ctx: &CardCtx,
    parent: Option<&Window>,
    edit_id: Option<String>,
    initial: Option<CustomTileConfig>,
) {
    let is_edit = edit_id.is_some();
    let title = if is_edit {
        tr(ctx.lang, "Edit custom tile", "Редактировать плитку")
    } else {
        tr(ctx.lang, "Add custom tile", "Новая быстрая плитка")
    };

    let win = Window::builder()
        .title(title)
        .modal(true)
        .default_width(420)
        .resizable(false)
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
    shell.set_margin_top(12);
    shell.set_margin_bottom(12);
    shell.set_margin_start(12);
    shell.set_margin_end(12);

    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let initial_cfg = initial.unwrap_or_else(|| CustomTileConfig {
        icon: "󰆍".to_string(),
        enabled: true,
        ..Default::default()
    });

    let label_lbl = Label::new(Some(tr(ctx.lang, "Title", "Название")));
    label_lbl.add_css_class("card-muted");
    label_lbl.set_xalign(0.0);
    card.append(&label_lbl);

    let label_entry = Entry::builder()
        .text(&initial_cfg.label)
        .placeholder_text(tr(ctx.lang, "e.g. Terminal", "Например, Терминал"))
        .css_classes(["setup-entry"])
        .build();
    card.append(&label_entry);

    let icon_lbl = Label::new(Some(tr(ctx.lang, "Icon (Nerd Font)", "Иконка (Nerd Font)")));
    icon_lbl.add_css_class("card-muted");
    icon_lbl.set_xalign(0.0);
    card.append(&icon_lbl);

    let icon_entry = Entry::builder()
        .text(&initial_cfg.icon)
        .placeholder_text("󰆍")
        .css_classes(["setup-entry"])
        .build();
    card.append(&icon_entry);

    let icon_palette = FlowBox::builder()
        .selection_mode(SelectionMode::None)
        .min_children_per_line(6)
        .max_children_per_line(6)
        .row_spacing(4)
        .column_spacing(4)
        .build();
    for (glyph, tip_en, tip_ru) in QUICK_TILE_ICONS {
        let pick_btn = Button::with_label(glyph);
        pick_btn.add_css_class("icon-pick-btn");
        pick_btn.set_tooltip_text(Some(tr(ctx.lang, tip_en, tip_ru)));
        let icon_w = icon_entry.downgrade();
        pick_btn.connect_clicked(move |_| {
            if let Some(e) = icon_w.upgrade() {
                e.set_text(glyph);
            }
        });
        icon_palette.insert(&pick_btn, -1);
    }
    card.append(&icon_palette);

    let cmd_lbl = Label::new(Some(tr(ctx.lang, "Shell command", "Команда (sh -c)")));
    cmd_lbl.add_css_class("card-muted");
    cmd_lbl.set_xalign(0.0);
    card.append(&cmd_lbl);

    let cmd_entry = Entry::builder()
        .text(&initial_cfg.command)
        .placeholder_text("uwsm app -- kitty")
        .css_classes(["setup-entry"])
        .build();
    card.append(&cmd_entry);

    let enabled_row = Box::new(Orientation::Horizontal, 8);
    let enabled_lbl = Label::new(Some(tr(ctx.lang, "Visible in Control Center", "Показывать в панели")));
    enabled_lbl.add_css_class("card-meta");
    enabled_lbl.set_xalign(0.0);
    enabled_lbl.set_hexpand(true);
    enabled_row.append(&enabled_lbl);

    let enabled_sw = Switch::builder()
        .active(initial_cfg.enabled)
        .valign(Align::Center)
        .build();
    enabled_row.append(&enabled_sw);
    card.append(&enabled_row);

    let err_lbl = Label::new(None);
    err_lbl.add_css_class("status-msg");
    err_lbl.add_css_class("err");
    err_lbl.set_xalign(0.0);
    err_lbl.set_wrap(true);
    err_lbl.set_visible(false);
    card.append(&err_lbl);

    let footer = Box::new(Orientation::Horizontal, 8);
    footer.set_halign(Align::End);

    let cancel_btn = Button::with_label(tr(ctx.lang, "Cancel", "Отмена"));
    cancel_btn.add_css_class("btn-secondary");
    {
        let win_w = win.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(w) = win_w.upgrade() {
                w.close();
            }
        });
    }
    footer.append(&cancel_btn);

    let save_btn = Button::with_label(tr(ctx.lang, "Save", "Сохранить"));
    save_btn.add_css_class("btn-primary");
    {
        let ctx_c = ctx.clone();
        let win_w = win.downgrade();
        let label_w = label_entry.downgrade();
        let icon_w = icon_entry.downgrade();
        let cmd_w = cmd_entry.downgrade();
        let sw_w = enabled_sw.downgrade();
        let err_w = err_lbl.downgrade();
        save_btn.connect_clicked(move |_| {
            let (Some(le), Some(ie), Some(ce), Some(sw)) = (
                label_w.upgrade(),
                icon_w.upgrade(),
                cmd_w.upgrade(),
                sw_w.upgrade(),
            ) else {
                return;
            };
            let tile = CustomTileConfig {
                label: le.text().to_string(),
                icon: ie.text().to_string(),
                command: ce.text().to_string(),
                enabled: sw.is_active(),
            };
            let res = {
                let mut st = ctx_c.state.borrow_mut();
                upsert_custom_tile(&mut st, edit_id.as_deref(), tile).map(|_| st.clone())
            };
            match res {
                Ok(snapshot) => {
                    refresh_ui_and_save(&ctx_c, snapshot);
                    if let Some(w) = win_w.upgrade() {
                        w.close();
                    }
                }
                Err(_) => {
                    if let Some(lbl) = err_w.upgrade() {
                        lbl.set_text(tr(
                            ctx_c.lang,
                            "Provide both a tile title and a command.",
                            "Укажите название плитки и команду.",
                        ));
                        lbl.set_visible(true);
                    }
                }
            }
        });
    }
    footer.append(&save_btn);
    card.append(&footer);

    shell.append(&card);
    win.set_child(Some(&shell));
    win.present();
}

fn attach_section_dnd(
    ctx: &CardCtx,
    sub: &Box,
    sec_head: &Box,
    section_id: &str,
    sensitive: bool,
) {
    if sensitive {
        sec_head.set_cursor_from_name(Some("grab"));
    }

    let drag_source = DragSource::builder().actions(gdk::DragAction::MOVE).build();
    {
        let ctx_c = ctx.clone();
        let sec_owned = section_id.to_string();
        drag_source.connect_prepare(move |_, _, _| {
            if !sensitive || ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return None;
            }
            Some(gdk::ContentProvider::for_value(
                &encode_section_payload(&sec_owned).to_value(),
            ))
        });
    }
    {
        let ctx_c = ctx.clone();
        let sub_w = sub.downgrade();
        drag_source.connect_drag_begin(move |source, _| {
            ctx_c.active_drag.set(ActiveDrag::Section);
            if let Some(w) = sub_w.upgrade() {
                w.add_css_class("dragging");
                let paintable = WidgetPaintable::new(Some(&w));
                source.set_icon(Some(&paintable), 16, 12);
            }
        });
    }
    {
        let ctx_c = ctx.clone();
        let sub_w = sub.downgrade();
        drag_source.connect_drag_end(move |_, _, _| {
            ctx_c.active_drag.set(ActiveDrag::None);
            if let Some(w) = sub_w.upgrade() {
                w.remove_css_class("dragging");
            }
        });
    }
    sec_head.add_controller(drag_source);

    let drop_target = DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    {
        let ctx_c = ctx.clone();
        let sub_w = sub.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if ctx_c.syncing.get()
                || !ctx_c.loaded.get()
                || ctx_c.active_drag.get() != ActiveDrag::Section
            {
                return gdk::DragAction::empty();
            }
            if let Some(w) = sub_w.upgrade() {
                w.add_css_class("drop-hover");
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let sub_w = sub.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(w) = sub_w.upgrade() {
                w.remove_css_class("drop-hover");
            }
        });
    }
    {
        let ctx_c = ctx.clone();
        let sub_w = sub.downgrade();
        let target_id = section_id.to_string();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(w) = sub_w.upgrade() {
                w.remove_css_class("drop-hover");
            }
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return false;
            }
            let Ok(raw) = value.get::<String>() else {
                return false;
            };
            let Some(from_id) = decode_section_payload(&raw) else {
                return false;
            };
            if from_id == target_id {
                return true;
            }
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                if !dnd_reorder_ids(&mut st.sections_order, from_id, &target_id) {
                    return false;
                }
                st.clone()
            };
            refresh_ui_and_save(&ctx_c, snapshot);
            true
        });
    }
    sub.add_controller(drop_target);
}

fn attach_tile_dnd(ctx: &CardCtx, cell: &Box, tile_id: &str, sensitive: bool) {
    if sensitive {
        cell.set_cursor_from_name(Some("grab"));
    }

    let drag_source = DragSource::builder().actions(gdk::DragAction::MOVE).build();
    {
        let ctx_c = ctx.clone();
        let tile_owned = tile_id.to_string();
        drag_source.connect_prepare(move |_, _, _| {
            if !sensitive || ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return None;
            }
            Some(gdk::ContentProvider::for_value(
                &encode_tile_payload(&tile_owned).to_value(),
            ))
        });
    }
    {
        let ctx_c = ctx.clone();
        let cell_w = cell.downgrade();
        drag_source.connect_drag_begin(move |source, _| {
            ctx_c.active_drag.set(ActiveDrag::Tile);
            if let Some(w) = cell_w.upgrade() {
                w.add_css_class("dragging");
                let paintable = WidgetPaintable::new(Some(&w));
                source.set_icon(Some(&paintable), 16, 12);
            }
        });
    }
    {
        let ctx_c = ctx.clone();
        let cell_w = cell.downgrade();
        drag_source.connect_drag_end(move |_, _, _| {
            ctx_c.active_drag.set(ActiveDrag::None);
            if let Some(w) = cell_w.upgrade() {
                w.remove_css_class("dragging");
            }
        });
    }
    cell.add_controller(drag_source);

    let drop_target = DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    {
        let ctx_c = ctx.clone();
        let cell_w = cell.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if ctx_c.syncing.get()
                || !ctx_c.loaded.get()
                || ctx_c.active_drag.get() != ActiveDrag::Tile
            {
                return gdk::DragAction::empty();
            }
            if let Some(w) = cell_w.upgrade() {
                w.add_css_class("drop-hover");
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let cell_w = cell.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(w) = cell_w.upgrade() {
                w.remove_css_class("drop-hover");
            }
        });
    }
    {
        let ctx_c = ctx.clone();
        let cell_w = cell.downgrade();
        let target_id = tile_id.to_string();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(w) = cell_w.upgrade() {
                w.remove_css_class("drop-hover");
            }
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return false;
            }
            let Ok(raw) = value.get::<String>() else {
                return false;
            };
            let Some(from_id) = decode_tile_payload(&raw) else {
                return false;
            };
            if from_id == target_id {
                return true;
            }
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                if !dnd_reorder_ids(&mut st.tiles_order, from_id, &target_id) {
                    return false;
                }
                st.clone()
            };
            refresh_ui_and_save(&ctx_c, snapshot);
            true
        });
    }
    cell.add_controller(drop_target);
}

fn make_span_toggle_button(
    ctx: &CardCtx,
    cfg: &ControlCenterConfig,
    tile_id: &str,
    sensitive: bool,
) -> Button {
    let span = cfg.tile_span(tile_id);
    let span_btn = Button::with_label(if span >= 2 { "2×" } else { "1×" });
    span_btn.add_css_class("kbd-action-btn");
    if span >= 2 {
        span_btn.add_css_class("active");
    }
    span_btn.set_valign(Align::Center);
    span_btn.set_sensitive(sensitive);
    span_btn.set_tooltip_text(Some(tr(
        ctx.lang,
        "Toggle tile width (1× / 2×)",
        "Ширина плитки (1× / 2×)",
    )));
    {
        let ctx_c = ctx.clone();
        let id_owned = tile_id.to_string();
        span_btn.connect_clicked(move |_| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return;
            }
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                let next = if st.tile_span(&id_owned) >= 2 { 1 } else { 2 };
                st.set_tile_span(&id_owned, next);
                st.clone()
            };
            refresh_ui_and_save(&ctx_c, snapshot);
        });
    }
    span_btn
}

fn build_tile_cell(
    ctx: &CardCtx,
    cfg: &ControlCenterConfig,
    tile_id: &str,
    sensitive: bool,
) -> Option<Box> {
    let cell = Box::new(Orientation::Horizontal, 6);
    cell.add_css_class("cc-dnd-tile");

    let grip = Label::new(Some("⠿"));
    grip.add_css_class("panel-dnd-grip");
    grip.set_valign(Align::Center);
    cell.append(&grip);

    if let Some(spec) = tile_spec(tile_id) {
        let enabled = (spec.getter)(cfg);
        if !enabled {
            cell.add_css_class("cc-dnd-tile-disabled");
        }

        let ico_lbl = Label::new(Some(builtin_tile_icon(tile_id)));
        ico_lbl.add_css_class("card-meta");
        ico_lbl.set_valign(Align::Center);
        cell.append(&ico_lbl);

        let name_lbl = Label::new(Some(tr(ctx.lang, spec.en, spec.ru)));
        name_lbl.add_css_class("card-meta");
        name_lbl.set_xalign(0.0);
        name_lbl.set_hexpand(true);
        name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        cell.append(&name_lbl);

        cell.append(&make_span_toggle_button(ctx, cfg, tile_id, sensitive));

        let sw = Switch::builder()
            .active(enabled)
            .valign(Align::Center)
            .sensitive(sensitive)
            .build();
        let cell_w = cell.downgrade();
        let ctx_c = ctx.clone();
        sw.connect_state_set(move |_, active| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return glib::Propagation::Proceed;
            }
            if let Some(c) = cell_w.upgrade() {
                if active {
                    c.remove_css_class("cc-dnd-tile-disabled");
                } else {
                    c.add_css_class("cc-dnd-tile-disabled");
                }
            }
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                (spec.setter)(&mut st, active);
                st.clone()
            };
            render_preview(&ctx_c, &snapshot);
            enqueue_save(&ctx_c, snapshot);
            glib::Propagation::Proceed
        });
        cell.append(&sw);
    } else if let Some((en, ru)) = extra_tile_label(tile_id) {
        let ico_lbl = Label::new(Some(builtin_tile_icon(tile_id)));
        ico_lbl.add_css_class("card-meta");
        ico_lbl.set_valign(Align::Center);
        cell.append(&ico_lbl);

        let name_lbl = Label::new(Some(tr(ctx.lang, en, ru)));
        name_lbl.add_css_class("card-meta");
        name_lbl.set_xalign(0.0);
        name_lbl.set_hexpand(true);
        name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        cell.append(&name_lbl);

        cell.append(&make_span_toggle_button(ctx, cfg, tile_id, sensitive));

        let del_btn = Button::with_label("✕");
        del_btn.add_css_class("kbd-action-btn");
        del_btn.add_css_class("panel-dnd-remove");
        del_btn.set_valign(Align::Center);
        del_btn.set_sensitive(sensitive);
        del_btn.set_tooltip_text(Some(tr(ctx.lang, "Remove tile", "Убрать плитку")));
        {
            let ctx_c = ctx.clone();
            let id_owned = tile_id.to_string();
            del_btn.connect_clicked(move |_| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if !remove_extra_builtin_tile(&mut st, &id_owned) {
                        return;
                    }
                    st.clone()
                };
                refresh_ui_and_save(&ctx_c, snapshot);
            });
        }
        cell.append(&del_btn);
    } else {
        let custom_id = parse_custom_tile_key(tile_id)?;
        let tile = cfg.custom_tiles.get(custom_id)?;
        if !tile.enabled {
            cell.add_css_class("cc-dnd-tile-disabled");
        }

        let ico = tile.icon.trim();
        let ico_str = if ico.is_empty() { "󰆍" } else { ico };
        let ico_lbl = Label::new(Some(ico_str));
        ico_lbl.add_css_class("card-meta");
        ico_lbl.set_valign(Align::Center);
        cell.append(&ico_lbl);

        let title_str = if tile.label.trim().is_empty() {
            custom_id
        } else {
            tile.label.trim()
        };
        let name_lbl = Label::new(Some(title_str));
        name_lbl.add_css_class("card-meta");
        name_lbl.set_xalign(0.0);
        name_lbl.set_hexpand(true);
        name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        cell.append(&name_lbl);

        if !tile.command.trim().is_empty() {
            cell.set_tooltip_text(Some(tile.command.trim()));
        }

        cell.append(&make_span_toggle_button(ctx, cfg, tile_id, sensitive));

        let edit_btn = Button::with_label("󰏫");
        edit_btn.add_css_class("kbd-action-btn");
        edit_btn.set_valign(Align::Center);
        edit_btn.set_sensitive(sensitive);
        edit_btn.set_tooltip_text(Some(tr(ctx.lang, "Edit tile", "Редактировать плитку")));
        {
            let ctx_c = ctx.clone();
            let cid = custom_id.to_string();
            let tile_snap = tile.clone();
            edit_btn.connect_clicked(move |btn| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let parent = btn.root().and_then(|r| r.downcast::<Window>().ok());
                open_custom_tile_modal(
                    &ctx_c,
                    parent.as_ref(),
                    Some(cid.clone()),
                    Some(tile_snap.clone()),
                );
            });
        }
        cell.append(&edit_btn);

        let del_btn = Button::with_label("✕");
        del_btn.add_css_class("kbd-action-btn");
        del_btn.add_css_class("panel-dnd-remove");
        del_btn.set_valign(Align::Center);
        del_btn.set_sensitive(sensitive);
        del_btn.set_tooltip_text(Some(tr(ctx.lang, "Delete tile", "Удалить плитку")));
        {
            let ctx_c = ctx.clone();
            let cid = custom_id.to_string();
            del_btn.connect_clicked(move |_| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if !delete_custom_tile(&mut st, &cid) {
                        return;
                    }
                    st.clone()
                };
                refresh_ui_and_save(&ctx_c, snapshot);
            });
        }
        cell.append(&del_btn);

        let sw = Switch::builder()
            .active(tile.enabled)
            .valign(Align::Center)
            .sensitive(sensitive)
            .build();
        {
            let cell_w = cell.downgrade();
            let ctx_c = ctx.clone();
            let cid = custom_id.to_string();
            sw.connect_state_set(move |_, active| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return glib::Propagation::Proceed;
                }
                if let Some(c) = cell_w.upgrade() {
                    if active {
                        c.remove_css_class("cc-dnd-tile-disabled");
                    } else {
                        c.add_css_class("cc-dnd-tile-disabled");
                    }
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if let Some(t) = st.custom_tiles.get_mut(&cid) {
                        t.enabled = active;
                    }
                    st.clone()
                };
                render_preview(&ctx_c, &snapshot);
                enqueue_save(&ctx_c, snapshot);
                glib::Propagation::Proceed
            });
        }
        cell.append(&sw);
    }

    attach_tile_dnd(ctx, &cell, tile_id, sensitive);
    Some(cell)
}

fn rebuild_sections(ctx: &CardCtx, cfg: &ControlCenterConfig, sensitive: bool) {
    let Some(sections_box) = ctx.sections_box.upgrade() else {
        return;
    };
    clear_box_children(&sections_box);

    ctx.syncing.set(true);

    for section_id in &cfg.sections_order {
        let sub = Box::new(Orientation::Vertical, 6);
        sub.add_css_class("setup-subcard");
        sub.add_css_class("cc-dnd-section");

        // Section header with drag grip
        let sec_head = Box::new(Orientation::Horizontal, 6);
        let grip = Label::new(Some("⠿"));
        grip.add_css_class("panel-dnd-grip");
        grip.set_valign(Align::Center);
        sec_head.append(&grip);

        let lbl = Label::new(Some(section_title(section_id, ctx.lang)));
        lbl.add_css_class("section-label");
        lbl.set_xalign(0.0);
        lbl.set_hexpand(true);
        sec_head.append(&lbl);

        if section_id == "tiles" {
            let add_tile_btn = crate::ui::icon_button(
                "󰐕",
                tr(ctx.lang, "Add tile", "Плитка"),
            );
            add_tile_btn.add_css_class("flat-btn");
            add_tile_btn.set_valign(Align::Center);
            add_tile_btn.set_sensitive(sensitive);
            let ctx_c = ctx.clone();
            add_tile_btn.connect_clicked(move |btn| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let parent = btn.root().and_then(|r| r.downcast::<Window>().ok());
                open_custom_tile_modal(&ctx_c, parent.as_ref(), None, None);
            });
            sec_head.append(&add_tile_btn);
        }

        sub.append(&sec_head);
        attach_section_dnd(ctx, &sub, &sec_head, section_id, sensitive);

        match section_id.as_str() {
            "tiles" => {
                let grid_rows = Box::new(Orientation::Vertical, 6);
                let cells: Vec<(String, Box)> = cfg
                    .tiles_order
                    .iter()
                    .filter_map(|tile_id| {
                        build_tile_cell(ctx, cfg, tile_id, sensitive)
                            .map(|cell| (tile_id.clone(), cell))
                    })
                    .collect();

                for row_items in pack_tile_rows(&cells, |(id, _)| cfg.tile_span(id)) {
                    let row = Box::new(Orientation::Horizontal, 6);
                    row.set_homogeneous(true);
                    let is_single_1x = row_items.len() == 1
                        && row_items
                            .first()
                            .is_some_and(|(id, _)| cfg.tile_span(id) < 2);
                    for (_, cell) in row_items {
                        cell.set_hexpand(true);
                        row.append(cell);
                    }
                    if is_single_1x {
                        let spacer = Box::new(Orientation::Horizontal, 0);
                        spacer.set_hexpand(true);
                        row.append(&spacer);
                    }
                    grid_rows.append(&row);
                }
                sub.append(&grid_rows);

                let missing_extra: Vec<&str> = EXTRA_BUILTIN_TILES
                    .iter()
                    .copied()
                    .filter(|id| !cfg.tiles_order.iter().any(|t| t == id))
                    .collect();
                if !missing_extra.is_empty() {
                    let cat_lbl = Label::new(Some(tr(
                        ctx.lang,
                        "System Tiles",
                        "Системные плитки",
                    )));
                    cat_lbl.add_css_class("card-muted");
                    cat_lbl.set_xalign(0.0);
                    cat_lbl.set_margin_top(4);
                    sub.append(&cat_lbl);

                    let catalog_flow = FlowBox::builder()
                        .selection_mode(SelectionMode::None)
                        .row_spacing(6)
                        .column_spacing(6)
                        .homogeneous(false)
                        .build();
                    for id in missing_extra {
                        let Some((en, ru)) = extra_tile_label(id) else {
                            continue;
                        };
                        let add_btn = Button::with_label(&format!(
                            "+ {}",
                            tr(ctx.lang, en, ru)
                        ));
                        add_btn.add_css_class("kbd-action-btn");
                        add_btn.set_sensitive(sensitive);
                        let ctx_c = ctx.clone();
                        add_btn.connect_clicked(move |_| {
                            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                                return;
                            }
                            let snapshot = {
                                let mut st = ctx_c.state.borrow_mut();
                                if !add_extra_builtin_tile(&mut st, id) {
                                    return;
                                }
                                st.clone()
                            };
                            refresh_ui_and_save(&ctx_c, snapshot);
                        });
                        catalog_flow.insert(&add_btn, -1);
                    }
                    sub.append(&catalog_flow);
                }
            }
            "sliders" => {
                for spec in SLIDER_DISPLAY_FIELDS {
                    let sw = super::input_overrides::make_switch_row(
                        &sub,
                        tr(ctx.lang, spec.en, spec.ru),
                        (spec.getter)(cfg),
                    );
                    sw.set_sensitive(sensitive);
                    attach_switch_handler(ctx, &sw, spec.setter);
                }
            }
            "power" => {
                for spec in POWER_COOLING_FIELDS {
                    let sw = super::input_overrides::make_switch_row(
                        &sub,
                        tr(ctx.lang, spec.en, spec.ru),
                        (spec.getter)(cfg),
                    );
                    sw.set_sensitive(sensitive);
                    attach_switch_handler(ctx, &sw, spec.setter);
                }
            }
            _ => {}
        }

        sections_box.append(&sub);
    }

    ctx.syncing.set(false);
}

pub fn build_control_center_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 8);
    card.add_css_class("setup-card");

    let initial_cfg = ControlCenterConfig::default();
    let state = Rc::new(RefCell::new(initial_cfg.clone()));
    let syncing = Rc::new(Cell::new(true));
    let loaded = Rc::new(Cell::new(false));
    let pending: Rc<RefCell<Option<ControlCenterConfig>>> = Rc::new(RefCell::new(None));
    let in_flight = Rc::new(Cell::new(false));

    // Card header
    let head = Box::new(Orientation::Horizontal, 8);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(tr(lang, "Control Center", "Центр управления")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Configure element visibility and order (~/.config/inerium/control_center.toml)",
        "Видимость и порядок элементов (~/.config/inerium/control_center.toml)",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    info.append(&sub);
    head.append(&info);

    let toggle_btn = ToggleButton::builder()
        .label(tr(lang, "Customize ▾", "Настроить ▾"))
        .active(false)
        .valign(Align::Center)
        .build();
    toggle_btn.add_css_class("flat-btn");
    head.append(&toggle_btn);
    card.append(&head);

    // Collapsible body
    let revealer = Revealer::builder()
        .transition_type(RevealerTransitionType::SlideDown)
        .transition_duration(180)
        .reveal_child(false)
        .build();

    let body = Box::new(Orientation::Vertical, 10);
    body.set_margin_top(6);

    // 1. Live mini-preview
    let preview_box = Box::new(Orientation::Vertical, 6);
    preview_box.add_css_class("setup-subcard");
    body.append(&preview_box);

    // 2. Fixed Header subcard
    let header_sub = Box::new(Orientation::Vertical, 6);
    header_sub.add_css_class("setup-subcard");
    let header_lbl = Label::new(Some(tr(lang, "Header", "Шапка")));
    header_lbl.add_css_class("section-label");
    header_lbl.set_xalign(0.0);
    header_sub.append(&header_lbl);

    let updates_sw = super::input_overrides::make_switch_row(
        &header_sub,
        tr(lang, UPDATES_FIELD.en, UPDATES_FIELD.ru),
        initial_cfg.show_updates,
    );
    updates_sw.set_sensitive(false);

    let header_buttons_box = Box::new(Orientation::Vertical, 6);
    header_sub.append(&header_buttons_box);

    // 3. Reorderable sections container
    let sections_box = Box::new(Orientation::Vertical, 10);

    let ctx = CardCtx {
        state: Rc::clone(&state),
        syncing: Rc::clone(&syncing),
        loaded: Rc::clone(&loaded),
        pending: Rc::clone(&pending),
        in_flight: Rc::clone(&in_flight),
        active_drag: Rc::new(Cell::new(ActiveDrag::None)),
        status_cb: status_cb.clone(),
        updates_switch: updates_sw.downgrade(),
        header_buttons_box: header_buttons_box.downgrade(),
        preview_box: preview_box.downgrade(),
        sections_box: sections_box.downgrade(),
        lang,
    };

    attach_switch_handler(&ctx, &updates_sw, UPDATES_FIELD.setter);
    body.append(&header_sub);
    body.append(&sections_box);

    sync_header_controls(&ctx, &initial_cfg, false);
    render_preview(&ctx, &initial_cfg);
    rebuild_sections(&ctx, &initial_cfg, false);

    // 4. Bottom reset action
    let actions_row = Box::new(Orientation::Horizontal, 8);
    actions_row.set_halign(Align::End);
    let reset_btn = Button::with_label(tr(lang, "Reset to defaults", "Сбросить по умолчанию"));
    reset_btn.add_css_class("btn-secondary");
    reset_btn.set_sensitive(false);
    actions_row.append(&reset_btn);
    body.append(&actions_row);

    revealer.set_child(Some(&body));
    card.append(&revealer);

    // Toggle revealer
    {
        let rev_weak = revealer.downgrade();
        toggle_btn.connect_toggled(move |btn| {
            let expanded = btn.is_active();
            if let Some(rev) = rev_weak.upgrade() {
                rev.set_reveal_child(expanded);
            }
            btn.set_label(if expanded {
                tr(lang, "Hide ▴", "Скрыть ▴")
            } else {
                tr(lang, "Customize ▾", "Настроить ▾")
            });
        });
    }

    // Reset to defaults handler
    {
        let ctx_c = ctx.clone();
        reset_btn.connect_clicked(move |_| {
            if !ctx_c.loaded.get() {
                return;
            }
            let fresh = ControlCenterConfig::default();
            *ctx_c.state.borrow_mut() = fresh.clone();
            sync_header_controls(&ctx_c, &fresh, true);
            rebuild_sections(&ctx_c, &fresh, true);
            render_preview(&ctx_c, &fresh);
            enqueue_save(&ctx_c, fresh);
            ctx_c.status_cb.ok(tr(
                lang,
                "Control Center settings reset to defaults",
                "Настройки Центра управления сброшены по умолчанию",
            ));
        });
    }

    // Initial async load
    {
        let card_weak = card.downgrade();
        let reset_weak = reset_btn.downgrade();
        let ctx_c = ctx;

        glib::MainContext::default().spawn_local(async move {
            let Ok(cfg) = gio::spawn_blocking(|| load_control_center_config().normalized()).await
            else {
                return;
            };
            if card_weak.upgrade().is_none() {
                return;
            }
            *ctx_c.state.borrow_mut() = cfg.clone();
            sync_header_controls(&ctx_c, &cfg, true);
            rebuild_sections(&ctx_c, &cfg, true);
            render_preview(&ctx_c, &cfg);
            if let Some(btn) = reset_weak.upgrade() {
                btn.set_sensitive(true);
            }
            ctx_c.loaded.set(true);
        });
    }

    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dnd_payloads_encode_decode_and_isolate_channels() {
        let sec = encode_section_payload("tiles");
        let tile = encode_tile_payload("custom/term");

        assert_eq!(sec, "cc-sec:tiles");
        assert_eq!(tile, "cc-tile:custom/term");
        assert_eq!(decode_section_payload(&sec), Some("tiles"));
        assert_eq!(decode_tile_payload(&tile), Some("custom/term"));

        // Strict channel isolation
        assert_eq!(decode_section_payload(&tile), None);
        assert_eq!(decode_tile_payload(&sec), None);
        assert_eq!(decode_section_payload("cc-sec:"), None);
        assert_eq!(decode_tile_payload("cc-tile:  "), None);
        assert_eq!(decode_tile_payload("left:0"), None);
    }

    #[test]
    fn dnd_reorder_ids_handles_forward_backward_noop_and_unknown() {
        let mut items = vec![
            "wifi".to_string(),
            "bluetooth".to_string(),
            "dnd".to_string(),
            "mic".to_string(),
        ];

        assert!(dnd_reorder_ids(&mut items, "wifi", "dnd"));
        assert_eq!(items, vec!["bluetooth", "dnd", "wifi", "mic"]);

        assert!(dnd_reorder_ids(&mut items, "mic", "bluetooth"));
        assert_eq!(items, vec!["mic", "bluetooth", "dnd", "wifi"]);

        // Self-drop and unknown IDs are no-ops
        assert!(!dnd_reorder_ids(&mut items, "dnd", "dnd"));
        assert!(!dnd_reorder_ids(&mut items, "unknown", "wifi"));
        assert!(!dnd_reorder_ids(&mut items, "wifi", "unknown"));
        assert_eq!(items, vec!["mic", "bluetooth", "dnd", "wifi"]);
    }

    #[test]
    fn custom_tile_upsert_and_delete_update_config_and_order() {
        let mut cfg = ControlCenterConfig::default();

        // Validation rejects empty label or command
        assert!(upsert_custom_tile(
            &mut cfg,
            None,
            CustomTileConfig {
                label: "   ".to_string(),
                command: "kitty".to_string(),
                ..Default::default()
            }
        )
        .is_err());
        assert!(upsert_custom_tile(
            &mut cfg,
            None,
            CustomTileConfig {
                label: "Terminal".to_string(),
                command: "  ".to_string(),
                ..Default::default()
            }
        )
        .is_err());

        // Create two tiles with colliding labels
        let id1 = upsert_custom_tile(
            &mut cfg,
            None,
            CustomTileConfig {
                label: "Terminal".to_string(),
                icon: "󰆍".to_string(),
                command: "kitty".to_string(),
                enabled: true,
            },
        )
        .expect("create first tile");
        assert_eq!(id1, "terminal");

        let id2 = upsert_custom_tile(
            &mut cfg,
            None,
            CustomTileConfig {
                label: "Terminal".to_string(),
                icon: "󰆍".to_string(),
                command: "alacritty".to_string(),
                enabled: false,
            },
        )
        .expect("create second tile");
        assert_eq!(id2, "terminal-2");
        assert!(cfg.tiles_order.contains(&"custom/terminal".to_string()));
        assert!(cfg.tiles_order.contains(&"custom/terminal-2".to_string()));

        // Edit first tile
        let edited = upsert_custom_tile(
            &mut cfg,
            Some(&id1),
            CustomTileConfig {
                label: "Shell".to_string(),
                icon: "󰄀".to_string(),
                command: "foot".to_string(),
                enabled: true,
            },
        )
        .expect("edit tile");
        assert_eq!(edited, "terminal");
        assert_eq!(cfg.custom_tiles.get("terminal").map(|t| t.label.as_str()), Some("Shell"));

        // Delete tile
        assert!(delete_custom_tile(&mut cfg, "terminal"));
        assert!(!cfg.custom_tiles.contains_key("terminal"));
        assert!(!cfg.tiles_order.contains(&"custom/terminal".to_string()));
        assert!(!delete_custom_tile(&mut cfg, "terminal"));
    }

    #[test]
    fn extra_tiles_and_header_move_helpers_behave_cleanly() {
        let mut cfg = ControlCenterConfig::default();
        assert!(add_extra_builtin_tile(&mut cfg, "notifications"));
        assert!(!add_extra_builtin_tile(&mut cfg, "notifications"));
        assert!(!add_extra_builtin_tile(&mut cfg, "unknown_tile"));
        assert!(cfg.tiles_order.contains(&"notifications".to_string()));

        cfg.set_tile_span("notifications", 2);
        assert_eq!(cfg.tile_span("notifications"), 2);
        assert!(remove_extra_builtin_tile(&mut cfg, "notifications"));
        assert!(!cfg.tiles_order.contains(&"notifications".to_string()));
        assert_eq!(cfg.tile_span("notifications"), 1);
        assert!(!remove_extra_builtin_tile(&mut cfg, "wifi"));

        let mut order = vec![
            "quick_share".to_string(),
            "settings".to_string(),
            "autolock".to_string(),
        ];
        assert!(!move_header_item(&mut order, 0, true));
        assert!(!move_header_item(&mut order, 2, false));
        assert!(move_header_item(&mut order, 1, true));
        assert_eq!(order, vec!["settings", "quick_share", "autolock"]);
        assert!(move_header_item(&mut order, 1, false));
        assert_eq!(order, vec!["settings", "autolock", "quick_share"]);
    }
}
