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
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DragSource, DropDown, DropTarget, Label, Orientation, PolicyType, Scale,
    ScrolledWindow, StringList, WidgetPaintable, gio, glib,
};
use inerium_tools::bar::{
    BarConfig, BarPosition, DISTRO_ICONS, WINDOW_GAP_MAX, WINDOW_GAP_MIN, bar_css_path,
    bar_toml_path, load_bar_config, resolve_distro_glyph, save_bar_config, send_bar_command,
};
use inerium_tools::desktop::get_connected_monitors;

use crate::i18n::{Lang, tr};
use crate::ui::{StatusCallback, panel_dialogs};

const SLIDER_DEBOUNCE_MS: u64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneKind {
    Left,
    Center,
    Right,
}

impl ZoneKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    fn from_str(raw: &str) -> Option<Self> {
        match raw {
            "left" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    fn title(self, lang: Lang, vertical: bool) -> &'static str {
        if vertical {
            match self {
                Self::Left => tr(lang, "Top", "Верх"),
                Self::Center => tr(lang, "Middle", "Середина"),
                Self::Right => tr(lang, "Bottom", "Низ"),
            }
        } else {
            match self {
                Self::Left => tr(lang, "Left", "Левая"),
                Self::Center => tr(lang, "Center", "Центр"),
                Self::Right => tr(lang, "Right", "Правая"),
            }
        }
    }

    fn items(self, cfg: &BarConfig) -> &[String] {
        match self {
            Self::Left => &cfg.left,
            Self::Center => &cfg.center,
            Self::Right => &cfg.right,
        }
    }

    fn items_mut(self, cfg: &mut BarConfig) -> &mut Vec<String> {
        match self {
            Self::Left => &mut cfg.left,
            Self::Center => &mut cfg.center,
            Self::Right => &mut cfg.right,
        }
    }
}

/// Encodes `(zone, idx)` as a compact DnD string payload (e.g. `"left:2"`).
pub fn encode_dnd_payload(zone: ZoneKind, idx: usize) -> String {
    format!("{}:{idx}", zone.as_str())
}

/// Decodes a DnD string payload produced by [`encode_dnd_payload`].
pub fn decode_dnd_payload(raw: &str) -> Option<(ZoneKind, usize)> {
    let (zone_raw, idx_raw) = raw.trim().split_once(':')?;
    let zone = ZoneKind::from_str(zone_raw)?;
    let idx = idx_raw.parse::<usize>().ok()?;
    Some((zone, idx))
}

/// Moves a bar module from `(from_zone, from_idx)` to `(to_zone, to_idx)`.
///
/// - `to_idx == Some(target)` places the module at `target` (returning `false` on no-op).
/// - `to_idx == None` appends the module to the end of `to_zone`.
pub fn dnd_move_module(
    cfg: &mut BarConfig,
    from_zone: ZoneKind,
    from_idx: usize,
    to_zone: ZoneKind,
    to_idx: Option<usize>,
) -> bool {
    let src_len = from_zone.items(cfg).len();
    if from_zone.items(cfg).get(from_idx).is_none() {
        return false;
    }

    if from_zone == to_zone {
        let target = match to_idx {
            Some(t) => {
                if t > src_len || t == from_idx || (t == src_len && from_idx + 1 == src_len) {
                    return false;
                }
                t
            }
            None => {
                if from_idx + 1 == src_len {
                    return false;
                }
                src_len
            }
        };
        let items = from_zone.items_mut(cfg);
        let item = items.remove(from_idx);
        let insert_idx = target.min(items.len());
        items.insert(insert_idx, item);
        return true;
    }

    let dst_len = to_zone.items(cfg).len();
    let insert_idx = match to_idx {
        Some(t) if t <= dst_len => t,
        Some(_) => return false,
        None => dst_len,
    };

    let item = from_zone.items_mut(cfg).remove(from_idx);
    to_zone.items_mut(cfg).insert(insert_idx, item);
    true
}

pub fn add_zone_item(items: &mut Vec<String>, item: &str) -> bool {
    let trimmed = item.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed != "spacer" && items.iter().any(|existing| existing == trimmed) {
        return false;
    }
    items.push(trimmed.to_string());
    true
}

pub fn remove_zone_item(items: &mut Vec<String>, idx: usize) -> bool {
    if idx >= items.len() {
        return false;
    }
    items.remove(idx);
    true
}

#[cfg(test)]
pub fn available_zone_candidates(cfg: &BarConfig, current_zone: &[String]) -> Vec<String> {
    use inerium_tools::bar::BUILTIN_MODULES;
    let mut pool: Vec<String> = BUILTIN_MODULES.iter().map(|m| (*m).to_string()).collect();
    for name in cfg.groups.keys() {
        pool.push(format!("group/{name}"));
    }
    for id in cfg.custom.keys() {
        pool.push(format!("custom/{id}"));
    }

    pool.into_iter()
        .filter(|candidate| {
            candidate == "spacer" || !current_zone.iter().any(|existing| existing == candidate)
        })
        .collect()
}

pub fn resolve_distro_dropdown_index(raw: &str) -> usize {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return 0;
    }
    let Some(glyph) = resolve_distro_glyph(trimmed) else {
        return 0;
    };
    DISTRO_ICONS
        .iter()
        .position(|(_, g, _)| *g == glyph)
        .map(|idx| idx + 1)
        .unwrap_or(0)
}

fn distro_id_for_dropdown_index(index: usize) -> &'static str {
    if index == 0 {
        return "auto";
    }
    DISTRO_ICONS
        .get(index - 1)
        .map(|(id, _, _)| *id)
        .unwrap_or("auto")
}

pub fn format_module_label(id: &str, lang: Lang) -> String {
    match id {
        "launcher" => tr(lang, "App Launcher", "Меню приложений").to_string(),
        "workspaces" => tr(lang, "Workspaces", "Рабочие столы").to_string(),
        "window" => tr(lang, "Active Window", "Активное окно").to_string(),
        "hwmon" => tr(lang, "System Monitor", "Монитор системы").to_string(),
        "mpris" => tr(lang, "Media Player", "Медиаплеер").to_string(),
        "clock" => tr(lang, "Clock", "Часы").to_string(),
        "tray" => tr(lang, "System Tray", "Системный трей").to_string(),
        "layout" => tr(lang, "Keyboard Layout", "Раскладка").to_string(),
        "audio" => tr(lang, "Audio", "Звук").to_string(),
        "network" => tr(lang, "Network", "Сеть").to_string(),
        "hotspot" => tr(lang, "Hotspot", "Точка доступа").to_string(),
        "bluetooth" => tr(lang, "Bluetooth", "Bluetooth").to_string(),
        "battery" => tr(lang, "Battery", "Батарея").to_string(),
        "notifications" => tr(lang, "Notifications", "Уведомления").to_string(),
        "dnd" => tr(lang, "Do Not Disturb", "Не беспокоить").to_string(),
        "control" => tr(lang, "Control Center", "Центр управления").to_string(),
        "power" => tr(lang, "Power Menu", "Меню питания").to_string(),
        "spacer" => tr(lang, "Spacer", "Разделитель").to_string(),
        _ if id.starts_with("group/") => {
            let name = id.trim_start_matches("group/");
            match lang {
                Lang::En => format!("Group: {name}"),
                Lang::Ru => format!("Группа: {name}"),
            }
        }
        _ if id.starts_with("custom/") => {
            let name = id.trim_start_matches("custom/");
            match lang {
                Lang::En => format!("Custom: {name}"),
                Lang::Ru => format!("Скрипт: {name}"),
            }
        }
        _ => id.to_string(),
    }
}

fn open_with_xdg(path: &Path) -> Result<(), String> {
    let mut child = match Command::new("gio").arg("open").arg(path).spawn() {
        Ok(child) => child,
        Err(_) => Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open {}: {e}", path.display()))?,
    };
    let _ = child.wait();
    Ok(())
}

fn save_and_reload(cfg: &BarConfig) -> Result<(), String> {
    save_bar_config(cfg)?;
    let _ = send_bar_command("reload-bar");
    Ok(())
}

#[derive(Clone)]
struct ZoneUiRefs {
    zone_box: glib::WeakRef<Box>,
    title_lbl: glib::WeakRef<Label>,
    count_lbl: glib::WeakRef<Label>,
    chips_scroll: glib::WeakRef<ScrolledWindow>,
    chips_box: glib::WeakRef<Box>,
    add_btn: glib::WeakRef<Button>,
}

#[derive(Clone)]
struct UiRefs {
    warn_banner: glib::WeakRef<Box>,
    warn_label: glib::WeakRef<Label>,
    top_btn: glib::WeakRef<Button>,
    bottom_btn: glib::WeakRef<Button>,
    left_btn: glib::WeakRef<Button>,
    right_btn: glib::WeakRef<Button>,
    distro_dd: glib::WeakRef<DropDown>,
    height_lbl: glib::WeakRef<Label>,
    height_scale: glib::WeakRef<Scale>,
    height_val: glib::WeakRef<Label>,
    margin_top_scale: glib::WeakRef<Scale>,
    margin_top_val: glib::WeakRef<Label>,
    mtop_row: glib::WeakRef<Box>,
    margin_bottom_scale: glib::WeakRef<Scale>,
    margin_bottom_val: glib::WeakRef<Label>,
    mbot_row: glib::WeakRef<Box>,
    window_gap_scale: glib::WeakRef<Scale>,
    window_gap_val: glib::WeakRef<Label>,
    margin_x_lbl: glib::WeakRef<Label>,
    margin_x_scale: glib::WeakRef<Scale>,
    margin_x_val: glib::WeakRef<Label>,
    spacing_scale: glib::WeakRef<Scale>,
    spacing_val: glib::WeakRef<Label>,
    outputs_btn: glib::WeakRef<Button>,
    outputs_hint: glib::WeakRef<Label>,
    editor_vert_btn: glib::WeakRef<Button>,
    editor_horiz_btn: glib::WeakRef<Button>,
    bar_strip: glib::WeakRef<Box>,
    left_zone: ZoneUiRefs,
    center_zone: ZoneUiRefs,
    right_zone: ZoneUiRefs,
    open_toml_btn: glib::WeakRef<Button>,
    open_css_btn: glib::WeakRef<Button>,
    reset_btn: glib::WeakRef<Button>,
}

impl UiRefs {
    fn zone_refs(&self, zone: ZoneKind) -> &ZoneUiRefs {
        match zone {
            ZoneKind::Left => &self.left_zone,
            ZoneKind::Center => &self.center_zone,
            ZoneKind::Right => &self.right_zone,
        }
    }
}

#[derive(Clone)]
struct SharedCtx {
    state: Rc<RefCell<BarConfig>>,
    connected_monitors: Rc<RefCell<Vec<String>>>,
    editor_vertical: Rc<Cell<bool>>,
    syncing: Rc<Cell<bool>>,
    loaded: Rc<Cell<bool>>,
    pending_save: Rc<RefCell<Option<BarConfig>>>,
    in_flight: Rc<Cell<bool>>,
    save_timer: Rc<RefCell<Option<glib::SourceId>>>,
    status_cb: StatusCallback,
    refs: UiRefs,
    lang: Lang,
}

fn cancel_slider_timer(timer: &Rc<RefCell<Option<glib::SourceId>>>) {
    if let Some(id) = timer.borrow_mut().take() {
        id.remove();
    }
}

fn hide_warn_banner(refs: &UiRefs) {
    if let Some(banner) = refs.warn_banner.upgrade() {
        banner.set_visible(false);
    }
}

fn enqueue_save(ctx: &SharedCtx, cfg: BarConfig) {
    cancel_slider_timer(&ctx.save_timer);
    hide_warn_banner(&ctx.refs);
    *ctx.pending_save.borrow_mut() = Some(cfg);
    if ctx.in_flight.get() {
        return;
    }
    ctx.in_flight.set(true);

    let pending_c = Rc::clone(&ctx.pending_save);
    let in_flight_c = Rc::clone(&ctx.in_flight);
    let status_c = ctx.status_cb.clone();
    let lang = ctx.lang;
    let hold = gio::Application::default().map(|a| a.hold());

    glib::MainContext::default().spawn_local(async move {
        let _hold = hold;
        loop {
            let next_cfg = pending_c.borrow_mut().take();
            let Some(next_cfg) = next_cfg else {
                break;
            };
            let res = gio::spawn_blocking(move || save_and_reload(&next_cfg)).await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => status_c.error(&format!(
                    "{}: {e}",
                    tr(
                        lang,
                        "Failed to save bar settings",
                        "Ошибка сохранения настроек панели"
                    )
                )),
                Err(e) => status_c.error(&format!("Task error: {e:?}")),
            }
        }
        in_flight_c.set(false);
    });
}

fn schedule_slider_save(ctx: &SharedCtx) {
    cancel_slider_timer(&ctx.save_timer);
    hide_warn_banner(&ctx.refs);

    let ctx_c = ctx.clone();
    let new_id = glib::timeout_add_local_once(Duration::from_millis(SLIDER_DEBOUNCE_MS), move || {
        *ctx_c.save_timer.borrow_mut() = None;
        let snapshot = ctx_c.state.borrow().clone();
        enqueue_save(&ctx_c, snapshot);
    });
    *ctx.save_timer.borrow_mut() = Some(new_id);
}

fn clear_box_children(container: &Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn apply_dnd_drop(
    ctx: &SharedCtx,
    from_zone: ZoneKind,
    from_idx: usize,
    to_zone: ZoneKind,
    to_idx: Option<usize>,
) -> bool {
    if ctx.syncing.get() || !ctx.loaded.get() {
        return false;
    }
    let snapshot = {
        let mut st = ctx.state.borrow_mut();
        if !dnd_move_module(&mut st, from_zone, from_idx, to_zone, to_idx) {
            return false;
        }
        st.clone()
    };
    ctx.syncing.set(true);
    sync_zone(ctx, from_zone, &snapshot, true);
    if from_zone != to_zone {
        sync_zone(ctx, to_zone, &snapshot, true);
    }
    ctx.syncing.set(false);
    enqueue_save(ctx, snapshot);
    true
}

fn attach_drop_target(
    widget: &impl IsA<gtk4::Widget>,
    ctx: &SharedCtx,
    to_zone: ZoneKind,
    to_idx: Option<usize>,
) {
    let drop_target = DropTarget::new(glib::Type::STRING, gdk4::DragAction::MOVE);

    {
        let w_weak = widget.downgrade();
        let ctx_c = ctx.clone();
        drop_target.connect_enter(move |_, _, _| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return gdk4::DragAction::empty();
            }
            if let Some(w) = w_weak.upgrade() {
                w.add_css_class("drop-hover");
            }
            gdk4::DragAction::MOVE
        });
    }

    {
        let w_weak = widget.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(w) = w_weak.upgrade() {
                w.remove_css_class("drop-hover");
            }
        });
    }

    {
        let w_weak = widget.downgrade();
        let ctx_c = ctx.clone();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(w) = w_weak.upgrade() {
                w.remove_css_class("drop-hover");
            }
            let Ok(raw) = value.get::<String>() else {
                return false;
            };
            let Some((from_zone, from_idx)) = decode_dnd_payload(&raw) else {
                return false;
            };
            if from_zone == to_zone && to_idx == Some(from_idx) {
                return true;
            }
            apply_dnd_drop(&ctx_c, from_zone, from_idx, to_zone, to_idx)
        });
    }

    widget.add_controller(drop_target);
}

fn module_chip_display(
    cfg: &BarConfig,
    item_id: &str,
    lang: Lang,
) -> (&'static str, String, String) {
    let label = format_module_label(item_id, lang);
    if let Some(custom_id) = item_id.strip_prefix("custom/") {
        let formatted = cfg
            .custom
            .get(custom_id)
            .and_then(|c| c.format.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (glyph, text) = match formatted {
            Some(fmt) => ("", fmt),
            None => ("󰆍", label),
        };
        let tooltip = format!("{text} ({item_id})");
        return (glyph, text, tooltip);
    }
    if item_id.starts_with("group/") {
        let tooltip = format!("{label} ({item_id})");
        return ("󰮫", label, tooltip);
    }
    let (glyph, desc) = panel_dialogs::builtin_module_meta(item_id, lang);
    let tooltip = if desc.is_empty() {
        format!("{label} ({item_id})")
    } else {
        format!("{label} ({item_id}) — {desc}")
    };
    (glyph, label, tooltip)
}

fn build_module_chip(
    ctx: &SharedCtx,
    cfg: &BarConfig,
    zone: ZoneKind,
    idx: usize,
    item_id: &str,
    sensitive: bool,
) -> Box {
    let vertical = ctx.editor_vertical.get();
    let chip = Box::new(Orientation::Horizontal, 5);
    chip.add_css_class("panel-dnd-chip");
    if item_id == "spacer" {
        chip.add_css_class("panel-dnd-chip-spacer");
    }
    chip.set_valign(Align::Center);
    if sensitive {
        chip.set_cursor_from_name(Some("grab"));
    }

    let (glyph, text, tooltip) = module_chip_display(cfg, item_id, ctx.lang);
    chip.set_tooltip_text(Some(&tooltip));

    let grip = Label::new(Some("⠿"));
    grip.add_css_class("panel-dnd-grip");
    grip.set_valign(Align::Center);
    chip.append(&grip);

    if !glyph.is_empty() {
        let icon_lbl = Label::new(Some(glyph));
        icon_lbl.add_css_class("card-meta");
        icon_lbl.set_valign(Align::Center);
        chip.append(&icon_lbl);
    }

    let name_lbl = Label::new(Some(&text));
    name_lbl.add_css_class("card-meta");
    name_lbl.set_xalign(0.0);
    if vertical {
        name_lbl.set_hexpand(true);
        name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    }
    chip.append(&name_lbl);

    if let Some(custom_id) = item_id.strip_prefix("custom/")
        && let Some(custom_cfg) = cfg.custom.get(custom_id).cloned()
    {
        let edit_btn = Button::with_label("✎");
        edit_btn.add_css_class("panel-zone-btn");
        edit_btn.set_valign(Align::Center);
        edit_btn.set_sensitive(sensitive);
        edit_btn.set_tooltip_text(Some(tr(
            ctx.lang,
            "Edit custom button",
            "Редактировать кнопку",
        )));
        let ctx_edit = ctx.clone();
        let id_owned = custom_id.to_string();
        edit_btn.connect_clicked(move |btn| {
            if ctx_edit.syncing.get() || !ctx_edit.loaded.get() {
                return;
            }
            let parent = btn.root().and_then(|r| r.downcast::<gtk4::Window>().ok());
            let ctx_save = ctx_edit.clone();
            panel_dialogs::open_edit_custom_dialog(
                parent.as_ref(),
                &id_owned,
                &custom_cfg,
                ctx_edit.lang,
                move |saved_id, updated_cfg| {
                    let snapshot = {
                        let mut st = ctx_save.state.borrow_mut();
                        st.custom.insert(saved_id.clone(), updated_cfg);
                        st.clone()
                    };
                    ctx_save.syncing.set(true);
                    sync_all_ui(&ctx_save, &snapshot, None);
                    ctx_save.syncing.set(false);
                    enqueue_save(&ctx_save, snapshot);
                    let msg = match ctx_save.lang {
                        Lang::En => format!("Updated custom/{saved_id}"),
                        Lang::Ru => format!("Обновлена кнопка custom/{saved_id}"),
                    };
                    ctx_save.status_cb.ok(&msg);
                },
            );
        });
        chip.append(&edit_btn);
    }

    let remove_btn = Button::with_label("✕");
    remove_btn.add_css_class("panel-zone-btn");
    remove_btn.add_css_class("panel-dnd-remove");
    remove_btn.set_valign(Align::Center);
    remove_btn.set_sensitive(sensitive);
    remove_btn.set_tooltip_text(Some(tr(ctx.lang, "Remove module", "Убрать модуль")));
    {
        let ctx_c = ctx.clone();
        remove_btn.connect_clicked(move |_| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return;
            }
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                if !remove_zone_item(zone.items_mut(&mut st), idx) {
                    return;
                }
                st.clone()
            };
            ctx_c.syncing.set(true);
            sync_zone(&ctx_c, zone, &snapshot, true);
            ctx_c.syncing.set(false);
            enqueue_save(&ctx_c, snapshot);
        });
    }
    chip.append(&remove_btn);

    let drag_source = DragSource::builder().actions(gdk4::DragAction::MOVE).build();
    {
        let ctx_c = ctx.clone();
        drag_source.connect_prepare(move |_, _, _| {
            if !sensitive || ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return None;
            }
            Some(gdk4::ContentProvider::for_value(
                &encode_dnd_payload(zone, idx).to_value(),
            ))
        });
    }
    {
        let chip_weak = chip.downgrade();
        drag_source.connect_drag_begin(move |source, _| {
            if let Some(w) = chip_weak.upgrade() {
                w.add_css_class("dragging");
                let paintable = WidgetPaintable::new(Some(&w));
                source.set_icon(Some(&paintable), 16, 12);
            }
        });
    }
    {
        let chip_weak = chip.downgrade();
        drag_source.connect_drag_end(move |_, _, _| {
            if let Some(w) = chip_weak.upgrade() {
                w.remove_css_class("dragging");
            }
        });
    }
    chip.add_controller(drag_source);

    attach_drop_target(&chip, ctx, zone, Some(idx));

    chip
}

fn sync_zone(ctx: &SharedCtx, zone: ZoneKind, cfg: &BarConfig, sensitive: bool) {
    let zrefs = ctx.refs.zone_refs(zone);
    let current = zone.items(cfg);
    let bar_vertical = cfg.bar.position.is_vertical();
    let editor_vertical = ctx.editor_vertical.get();

    if let Some(lbl) = zrefs.title_lbl.upgrade() {
        lbl.set_text(zone.title(ctx.lang, bar_vertical));
    }
    if let Some(count) = zrefs.count_lbl.upgrade() {
        count.set_text(&current.len().to_string());
    }
    if let Some(scroll) = zrefs.chips_scroll.upgrade() {
        if editor_vertical {
            scroll.set_policy(PolicyType::Never, PolicyType::Never);
            scroll.set_propagate_natural_width(true);
        } else {
            scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
            scroll.set_propagate_natural_width(false);
        }
    }

    if let Some(chips_box) = zrefs.chips_box.upgrade() {
        chips_box.set_orientation(if editor_vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        });
        chips_box.set_valign(if editor_vertical {
            Align::Fill
        } else {
            Align::Center
        });
        clear_box_children(&chips_box);

        if current.is_empty() {
            let empty_lbl = Label::new(Some(tr(
                ctx.lang,
                "Drop module here",
                "Перетащите модуль сюда",
            )));
            empty_lbl.add_css_class("card-muted");
            empty_lbl.set_xalign(0.0);
            chips_box.append(&empty_lbl);
        } else {
            for (idx, item_id) in current.iter().enumerate() {
                let chip = build_module_chip(ctx, cfg, zone, idx, item_id, sensitive);
                chips_box.append(&chip);
            }
        }
    }

    if let Some(btn) = zrefs.add_btn.upgrade() {
        btn.set_sensitive(sensitive);
    }
}

fn sync_all_ui(ctx: &SharedCtx, cfg: &BarConfig, sensitive: Option<bool>) {
    ctx.syncing.set(true);

    let set_sens = sensitive.unwrap_or_else(|| ctx.loaded.get());

    for (btn_ref, pos) in [
        (&ctx.refs.top_btn, BarPosition::Top),
        (&ctx.refs.bottom_btn, BarPosition::Bottom),
        (&ctx.refs.left_btn, BarPosition::Left),
        (&ctx.refs.right_btn, BarPosition::Right),
    ] {
        if let Some(btn) = btn_ref.upgrade() {
            if cfg.bar.position == pos {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
            if let Some(s) = sensitive {
                btn.set_sensitive(s);
            }
        }
    }
    if let Some(mtop_row) = ctx.refs.mtop_row.upgrade() {
        mtop_row.set_visible(matches!(
            cfg.bar.position,
            BarPosition::Top | BarPosition::Left | BarPosition::Right
        ));
    }
    if let Some(mbot_row) = ctx.refs.mbot_row.upgrade() {
        mbot_row.set_visible(matches!(
            cfg.bar.position,
            BarPosition::Bottom | BarPosition::Left | BarPosition::Right
        ));
    }
    let is_vertical = cfg.bar.position.is_vertical();
    if let Some(lbl) = ctx.refs.height_lbl.upgrade() {
        lbl.set_text(if is_vertical {
            tr(ctx.lang, "Width", "Ширина")
        } else {
            tr(ctx.lang, "Height", "Высота")
        });
    }
    if let Some(lbl) = ctx.refs.margin_x_lbl.upgrade() {
        lbl.set_text(if is_vertical {
            tr(ctx.lang, "Edge margin", "Отступ от края")
        } else {
            tr(ctx.lang, "Horizontal margin", "Боковые отступы")
        });
    }

    if let Some(dd) = ctx.refs.distro_dd.upgrade() {
        dd.set_selected(resolve_distro_dropdown_index(&cfg.bar.distro_icon) as u32);
        if let Some(s) = sensitive {
            dd.set_sensitive(s);
        }
    }

    let sync_slider = |scale_w: &glib::WeakRef<Scale>, val_w: &glib::WeakRef<Label>, val: i32| {
        if let Some(scale) = scale_w.upgrade() {
            scale.set_value(f64::from(val));
            if let Some(s) = sensitive {
                scale.set_sensitive(s);
            }
        }
        if let Some(lbl) = val_w.upgrade() {
            lbl.set_text(&val.to_string());
        }
    };

    sync_slider(
        &ctx.refs.height_scale,
        &ctx.refs.height_val,
        cfg.bar.height as i32,
    );
    sync_slider(
        &ctx.refs.margin_top_scale,
        &ctx.refs.margin_top_val,
        cfg.bar.margin_top,
    );
    sync_slider(
        &ctx.refs.margin_bottom_scale,
        &ctx.refs.margin_bottom_val,
        cfg.bar.margin_bottom,
    );
    sync_slider(
        &ctx.refs.window_gap_scale,
        &ctx.refs.window_gap_val,
        cfg.bar.window_gap,
    );
    sync_slider(
        &ctx.refs.margin_x_scale,
        &ctx.refs.margin_x_val,
        cfg.bar.margin_x,
    );
    sync_slider(
        &ctx.refs.spacing_scale,
        &ctx.refs.spacing_val,
        cfg.bar.spacing,
    );

    if let Some(btn) = ctx.refs.outputs_btn.upgrade()
        && let Some(s) = sensitive
    {
        btn.set_sensitive(s);
    }
    if let Some(hint) = ctx.refs.outputs_hint.upgrade() {
        if cfg.outputs.is_empty() {
            hint.set_visible(false);
        } else {
            let summary: Vec<String> = cfg
                .outputs
                .iter()
                .map(|(mon, ov)| {
                    let mut parts = Vec::new();
                    if ov.enabled == Some(false) {
                        parts.push(tr(ctx.lang, "hidden", "скрыта").to_string());
                    }
                    if let Some(pos) = ov.position {
                        let pos_name = match pos {
                            BarPosition::Top => tr(ctx.lang, "top", "верх"),
                            BarPosition::Bottom => tr(ctx.lang, "bottom", "низ"),
                            BarPosition::Left => tr(ctx.lang, "left", "слева"),
                            BarPosition::Right => tr(ctx.lang, "right", "справа"),
                        };
                        parts.push(pos_name.to_string());
                    }
                    if parts.is_empty() {
                        mon.clone()
                    } else {
                        format!("{mon}: {}", parts.join(", "))
                    }
                })
                .collect();
            hint.set_text(&summary.join(" · "));
            hint.set_visible(true);
        }
    }

    let editor_vertical = ctx.editor_vertical.get();
    if let Some(btn) = ctx.refs.editor_vert_btn.upgrade() {
        if editor_vertical {
            btn.add_css_class("active");
        } else {
            btn.remove_css_class("active");
        }
    }
    if let Some(btn) = ctx.refs.editor_horiz_btn.upgrade() {
        if !editor_vertical {
            btn.add_css_class("active");
        } else {
            btn.remove_css_class("active");
        }
    }

    if let Some(strip) = ctx.refs.bar_strip.upgrade() {
        strip.set_orientation(if editor_vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        });
        strip.set_homogeneous(!editor_vertical);
        if editor_vertical {
            strip.add_css_class("panel-dnd-bar-vertical");
        } else {
            strip.remove_css_class("panel-dnd-bar-vertical");
        }
    }

    sync_zone(ctx, ZoneKind::Left, cfg, set_sens);
    sync_zone(ctx, ZoneKind::Center, cfg, set_sens);
    sync_zone(ctx, ZoneKind::Right, cfg, set_sens);

    if let Some(s) = sensitive {
        if let Some(btn) = ctx.refs.open_toml_btn.upgrade() {
            btn.set_sensitive(s);
        }
        if let Some(btn) = ctx.refs.open_css_btn.upgrade() {
            btn.set_sensitive(s);
        }
        if let Some(btn) = ctx.refs.reset_btn.upgrade() {
            btn.set_sensitive(s);
        }
    }

    ctx.syncing.set(false);
}

fn build_slider_row(title: &str, min: f64, max: f64) -> (Box, Label, Scale, Label) {
    let row = Box::new(Orientation::Horizontal, 10);

    let lbl = Label::new(Some(title));
    lbl.add_css_class("card-meta");
    lbl.set_xalign(0.0);
    lbl.set_width_chars(15);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&lbl);

    let scale = Scale::with_range(Orientation::Horizontal, min, max, 1.0);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_round_digits(0);
    scale.set_sensitive(false);
    crate::ui::guard_scale_scroll(&scale);
    row.append(&scale);

    let val_lbl = Label::new(Some("0"));
    val_lbl.add_css_class("card-title");
    val_lbl.set_width_chars(4);
    val_lbl.set_xalign(1.0);
    row.append(&val_lbl);

    (row, lbl, scale, val_lbl)
}

fn connect_position_btn(btn: &Button, pos: BarPosition, ctx: &SharedCtx) {
    let ctx_c = ctx.clone();
    btn.connect_clicked(move |_| {
        if ctx_c.syncing.get() || !ctx_c.loaded.get() {
            return;
        }
        let snapshot = {
            let mut st = ctx_c.state.borrow_mut();
            if st.bar.position == pos {
                return;
            }
            st.bar.position = pos;
            st.clone()
        };
        sync_all_ui(&ctx_c, &snapshot, None);
        enqueue_save(&ctx_c, snapshot);
    });
}

fn build_zone_panel(parent: &Box, zone: ZoneKind, lang: Lang) -> ZoneUiRefs {
    let zone_box = Box::new(Orientation::Vertical, 6);
    zone_box.add_css_class("panel-dnd-zone");
    zone_box.set_hexpand(true);

    let header = Box::new(Orientation::Horizontal, 6);
    let title_lbl = Label::new(Some(zone.title(lang, false)));
    title_lbl.add_css_class("section-label");
    title_lbl.set_xalign(0.0);
    title_lbl.set_hexpand(true);
    title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    header.append(&title_lbl);

    let count_lbl = Label::new(Some("0"));
    count_lbl.add_css_class("kbd-badge");
    count_lbl.set_valign(Align::Center);
    header.append(&count_lbl);

    let add_btn = Button::with_label("+");
    add_btn.add_css_class("panel-zone-btn");
    add_btn.set_valign(Align::Center);
    add_btn.set_tooltip_text(Some(tr(lang, "Add module", "Добавить модуль")));
    add_btn.set_sensitive(false);
    header.append(&add_btn);
    zone_box.append(&header);

    let chips_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Never)
        .overlay_scrolling(false)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .hexpand(true)
        .build();

    let chips_box = Box::new(Orientation::Vertical, 6);
    chips_box.set_valign(Align::Fill);
    chips_scroll.set_child(Some(&chips_box));
    zone_box.append(&chips_scroll);

    parent.append(&zone_box);

    ZoneUiRefs {
        zone_box: zone_box.downgrade(),
        title_lbl: title_lbl.downgrade(),
        count_lbl: count_lbl.downgrade(),
        chips_scroll: chips_scroll.downgrade(),
        chips_box: chips_box.downgrade(),
        add_btn: add_btn.downgrade(),
    }
}

fn connect_zone_dnd(ctx: &SharedCtx, zone: ZoneKind) {
    if let Some(zone_box) = ctx.refs.zone_refs(zone).zone_box.upgrade() {
        attach_drop_target(&zone_box, ctx, zone, None);
    }
}

fn connect_slider(
    scale: &Scale,
    val_lbl: &Label,
    ctx: &SharedCtx,
    setter: fn(&mut BarConfig, i32),
) {
    let ctx_c = ctx.clone();
    let val_weak = val_lbl.downgrade();
    scale.connect_value_changed(move |s| {
        let v = s.value().round() as i32;
        if let Some(lbl) = val_weak.upgrade() {
            lbl.set_text(&v.to_string());
        }
        if ctx_c.syncing.get() || !ctx_c.loaded.get() {
            return;
        }
        {
            let mut st = ctx_c.state.borrow_mut();
            setter(&mut st, v);
        }
        schedule_slider_save(&ctx_c);
    });
}

fn connect_zone_add(ctx: &SharedCtx, zone: ZoneKind) {
    let zrefs = ctx.refs.zone_refs(zone);
    let Some(add_btn) = zrefs.add_btn.upgrade() else {
        return;
    };
    let ctx_c = ctx.clone();

    add_btn.connect_clicked(move |btn| {
        if ctx_c.syncing.get() || !ctx_c.loaded.get() {
            return;
        }
        let parent = btn.root().and_then(|r| r.downcast::<gtk4::Window>().ok());
        let cfg_snapshot = ctx_c.state.borrow().clone();
        let current_items = zone.items(&cfg_snapshot).to_vec();
        let is_vertical = cfg_snapshot.bar.position.is_vertical();

        let ctx_select = ctx_c.clone();
        let ctx_create = ctx_c.clone();
        let ctx_update = ctx_c.clone();
        let ctx_delete = ctx_c.clone();

        panel_dialogs::open_add_module_dialog(
            parent.as_ref(),
            zone.title(ctx_c.lang, is_vertical),
            &cfg_snapshot,
            &current_items,
            ctx_c.lang,
            move |chosen| {
                let snapshot = {
                    let mut st = ctx_select.state.borrow_mut();
                    if !add_zone_item(zone.items_mut(&mut st), &chosen) {
                        return;
                    }
                    st.clone()
                };
                ctx_select.syncing.set(true);
                sync_zone(&ctx_select, zone, &snapshot, true);
                ctx_select.syncing.set(false);
                enqueue_save(&ctx_select, snapshot);
            },
            move |id, custom_cfg| {
                let token = format!("custom/{id}");
                let snapshot = {
                    let mut st = ctx_create.state.borrow_mut();
                    st.custom.insert(id.clone(), custom_cfg);
                    add_zone_item(zone.items_mut(&mut st), &token);
                    st.clone()
                };
                ctx_create.syncing.set(true);
                sync_all_ui(&ctx_create, &snapshot, None);
                ctx_create.syncing.set(false);
                enqueue_save(&ctx_create, snapshot);
                let msg = match ctx_create.lang {
                    Lang::En => format!("Created and added custom/{id}"),
                    Lang::Ru => format!("Создана и добавлена кнопка custom/{id}"),
                };
                ctx_create.status_cb.ok(&msg);
            },
            move |id, custom_cfg| {
                let snapshot = {
                    let mut st = ctx_update.state.borrow_mut();
                    st.custom.insert(id.clone(), custom_cfg);
                    st.clone()
                };
                ctx_update.syncing.set(true);
                sync_all_ui(&ctx_update, &snapshot, None);
                ctx_update.syncing.set(false);
                enqueue_save(&ctx_update, snapshot);
                let msg = match ctx_update.lang {
                    Lang::En => format!("Updated custom/{id}"),
                    Lang::Ru => format!("Обновлена кнопка custom/{id}"),
                };
                ctx_update.status_cb.ok(&msg);
            },
            move |id| {
                let snapshot = {
                    let mut st = ctx_delete.state.borrow_mut();
                    if !panel_dialogs::delete_custom_module(&mut st, &id) {
                        return;
                    }
                    st.clone()
                };
                ctx_delete.syncing.set(true);
                sync_all_ui(&ctx_delete, &snapshot, None);
                ctx_delete.syncing.set(false);
                enqueue_save(&ctx_delete, snapshot);
                let msg = match ctx_delete.lang {
                    Lang::En => format!("Deleted custom/{id}"),
                    Lang::Ru => format!("Удалена кнопка custom/{id}"),
                };
                ctx_delete.status_cb.ok(&msg);
            },
        );
    });
}

pub fn build_panel_tab(status_cb: StatusCallback, lang: Lang) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let root = Box::new(Orientation::Vertical, 12);
    root.set_margin_end(4);

    // Warning banner for malformed bar.toml (hidden by default)
    let warn_banner = Box::new(Orientation::Horizontal, 8);
    warn_banner.add_css_class("panel-warn-banner");
    warn_banner.set_visible(false);
    let warn_label = Label::new(None);
    warn_label.set_xalign(0.0);
    warn_label.set_wrap(true);
    warn_label.set_hexpand(true);
    warn_banner.append(&warn_label);
    root.append(&warn_banner);

    // 1. Position & Geometry Card
    let geom_card = Box::new(Orientation::Vertical, 10);
    geom_card.add_css_class("setup-card");

    let geom_title = Label::new(Some(tr(
        lang,
        "Position & Geometry",
        "Положение и геометрия",
    )));
    geom_title.add_css_class("card-title");
    geom_title.set_xalign(0.0);
    geom_card.append(&geom_title);

    // Position segmented buttons
    let pos_row = Box::new(Orientation::Horizontal, 10);
    let pos_lbl = Label::new(Some(tr(lang, "Position", "Положение")));
    pos_lbl.add_css_class("card-meta");
    pos_lbl.set_xalign(0.0);
    pos_lbl.set_hexpand(true);
    pos_row.append(&pos_lbl);

    let pos_seg = Box::new(Orientation::Horizontal, 4);
    pos_seg.add_css_class("seg-group");
    let top_btn = Button::with_label(tr(lang, "Top", "Верх"));
    top_btn.add_css_class("seg-btn");
    top_btn.set_sensitive(false);
    let bottom_btn = Button::with_label(tr(lang, "Bottom", "Низ"));
    bottom_btn.add_css_class("seg-btn");
    bottom_btn.set_sensitive(false);
    let left_btn = Button::with_label(tr(lang, "Left", "Слева"));
    left_btn.add_css_class("seg-btn");
    left_btn.set_sensitive(false);
    let right_btn = Button::with_label(tr(lang, "Right", "Справа"));
    right_btn.add_css_class("seg-btn");
    right_btn.set_sensitive(false);
    pos_seg.append(&top_btn);
    pos_seg.append(&bottom_btn);
    pos_seg.append(&left_btn);
    pos_seg.append(&right_btn);
    pos_row.append(&pos_seg);
    geom_card.append(&pos_row);

    // Distro icon dropdown
    let distro_row = Box::new(Orientation::Horizontal, 10);
    let distro_lbl = Label::new(Some(tr(lang, "Distro icon", "Иконка дистрибутива")));
    distro_lbl.add_css_class("card-meta");
    distro_lbl.set_xalign(0.0);
    distro_lbl.set_hexpand(true);
    distro_row.append(&distro_lbl);

    let mut distro_labels: Vec<String> = Vec::with_capacity(1 + DISTRO_ICONS.len());
    distro_labels.push(tr(lang, "Auto (system)", "Авто (система)").to_string());
    for (_, glyph, label) in DISTRO_ICONS {
        distro_labels.push(format!("{glyph}  {label}"));
    }
    let distro_label_refs: Vec<&str> = distro_labels.iter().map(String::as_str).collect();
    let distro_dd = DropDown::new(
        Some(StringList::new(&distro_label_refs)),
        gtk4::Expression::NONE,
    );
    distro_dd.add_css_class("setup-dropdown");
    distro_dd.set_sensitive(false);
    distro_row.append(&distro_dd);
    geom_card.append(&distro_row);

    // Sliders
    let (height_row, height_lbl, height_scale, height_val) =
        build_slider_row(tr(lang, "Height", "Высота"), 24.0, 64.0);
    geom_card.append(&height_row);

    let (mtop_row, _, margin_top_scale, margin_top_val) =
        build_slider_row(tr(lang, "Top margin", "Отступ сверху"), 0.0, 32.0);
    geom_card.append(&mtop_row);

    let (mbot_row, _, margin_bottom_scale, margin_bottom_val) =
        build_slider_row(tr(lang, "Bottom margin", "Отступ снизу"), 0.0, 32.0);
    geom_card.append(&mbot_row);

    let (wgap_row, _, window_gap_scale, window_gap_val) = build_slider_row(
        tr(lang, "Window gap", "Отступ до окон"),
        f64::from(WINDOW_GAP_MIN),
        f64::from(WINDOW_GAP_MAX),
    );
    window_gap_scale.set_has_origin(false);
    window_gap_scale.add_mark(0.0, gtk4::PositionType::Bottom, None);
    wgap_row.set_tooltip_text(Some(tr(
        lang,
        "Adjusts space between the bar and tiled windows (negative values pull windows closer; 0 uses compositor outer gaps).",
        "Регулирует зазор между панелью и окнами (отрицательные значения подтягивают окна ближе; 0 — стандартный внешний отступ Hyprland).",
    )));
    geom_card.append(&wgap_row);

    let (mx_row, margin_x_lbl, margin_x_scale, margin_x_val) =
        build_slider_row(tr(lang, "Horizontal margin", "Боковые отступы"), 0.0, 64.0);
    geom_card.append(&mx_row);

    let (sp_row, _, spacing_scale, spacing_val) =
        build_slider_row(tr(lang, "Module spacing", "Интервал модулей"), 0.0, 24.0);
    geom_card.append(&sp_row);

    let outputs_row = Box::new(Orientation::Horizontal, 10);
    let outputs_lbl = Label::new(Some(tr(
        lang,
        "Per-monitor overrides ([outputs.*])",
        "Переопределения по мониторам ([outputs.*])",
    )));
    outputs_lbl.add_css_class("card-meta");
    outputs_lbl.set_xalign(0.0);
    outputs_lbl.set_hexpand(true);
    outputs_row.append(&outputs_lbl);

    let outputs_btn = Button::with_label(tr(lang, "Configure…", "Настроить…"));
    outputs_btn.add_css_class("btn-secondary");
    outputs_btn.set_sensitive(false);
    outputs_row.append(&outputs_btn);
    geom_card.append(&outputs_row);

    let outputs_hint = Label::new(None);
    outputs_hint.add_css_class("card-muted");
    outputs_hint.set_xalign(0.0);
    outputs_hint.set_wrap(true);
    outputs_hint.set_visible(false);
    geom_card.append(&outputs_hint);

    root.append(&geom_card);

    // 2. Modules by Zone Card (Visual DnD Bar Strip)
    let zones_card = Box::new(Orientation::Vertical, 10);
    zones_card.add_css_class("setup-card");

    let zones_header = Box::new(Orientation::Horizontal, 10);
    let zones_title = Label::new(Some(tr(lang, "Modules by Zone", "Модули по зонам")));
    zones_title.add_css_class("card-title");
    zones_title.set_xalign(0.0);
    zones_title.set_hexpand(true);
    zones_header.append(&zones_title);

    let view_seg = Box::new(Orientation::Horizontal, 4);
    view_seg.add_css_class("seg-group");
    let editor_vert_btn = Button::with_label(tr(lang, "Vertical", "Вертикально"));
    editor_vert_btn.add_css_class("seg-btn");
    editor_vert_btn.add_css_class("active");
    let editor_horiz_btn = Button::with_label(tr(lang, "Horizontal", "Горизонтально"));
    editor_horiz_btn.add_css_class("seg-btn");
    view_seg.append(&editor_vert_btn);
    view_seg.append(&editor_horiz_btn);
    zones_header.append(&view_seg);
    zones_card.append(&zones_header);

    let zones_hint = Label::new(Some(tr(
        lang,
        "Drag modules to reorder or move between zones",
        "Перетаскивайте модули для сортировки и переноса между зонами",
    )));
    zones_hint.add_css_class("card-muted");
    zones_hint.set_xalign(0.0);
    zones_hint.set_wrap(true);
    zones_card.append(&zones_hint);

    let bar_strip = Box::new(Orientation::Vertical, 8);
    bar_strip.add_css_class("panel-dnd-bar");
    bar_strip.add_css_class("panel-dnd-bar-vertical");
    bar_strip.set_homogeneous(false);

    let left_zone = build_zone_panel(&bar_strip, ZoneKind::Left, lang);
    let center_zone = build_zone_panel(&bar_strip, ZoneKind::Center, lang);
    let right_zone = build_zone_panel(&bar_strip, ZoneKind::Right, lang);
    zones_card.append(&bar_strip);

    root.append(&zones_card);

    // 3. Control Center Card
    let cc_card = crate::ui::interface::control_center_card::build_control_center_card(&status_cb, lang);
    root.append(&cc_card);

    // 4. Notifications Card
    let notif_card = crate::ui::notifications_card::build_notifications_card(&status_cb, lang);
    root.append(&notif_card);

    // 3. Configuration & Reset Card
    let cfg_card = Box::new(Orientation::Vertical, 10);
    cfg_card.add_css_class("setup-card");

    let cfg_title = Label::new(Some(tr(
        lang,
        "Configuration & Reset",
        "Конфигурация и сброс",
    )));
    cfg_title.add_css_class("card-title");
    cfg_title.set_xalign(0.0);
    cfg_card.append(&cfg_title);

    let cfg_sub = Label::new(Some(tr(
        lang,
        "Edit ~/.config/inerium/bar.toml or custom CSS overrides in ~/.config/inerium/bar.css.",
        "Редактируйте ~/.config/inerium/bar.toml или пользовательские стили ~/.config/inerium/bar.css.",
    )));
    cfg_sub.add_css_class("card-muted");
    cfg_sub.set_xalign(0.0);
    cfg_sub.set_wrap(true);
    cfg_card.append(&cfg_sub);

    let files_row = Box::new(Orientation::Horizontal, 8);
    let open_toml_btn = Button::with_label(tr(lang, "Open bar.toml", "Открыть bar.toml"));
    open_toml_btn.add_css_class("btn-secondary");
    open_toml_btn.set_sensitive(false);

    let open_css_btn = Button::with_label(tr(lang, "Open bar.css", "Открыть bar.css"));
    open_css_btn.add_css_class("btn-secondary");
    open_css_btn.set_sensitive(false);

    files_row.append(&open_toml_btn);
    files_row.append(&open_css_btn);
    cfg_card.append(&files_row);

    let reset_btn = Button::with_label(tr(lang, "Reset to defaults", "Сбросить на дефолт"));
    reset_btn.add_css_class("btn-danger");
    reset_btn.set_sensitive(false);
    reset_btn.set_halign(Align::Start);
    cfg_card.append(&reset_btn);

    root.append(&cfg_card);

    let refs = UiRefs {
        warn_banner: warn_banner.downgrade(),
        warn_label: warn_label.downgrade(),
        top_btn: top_btn.downgrade(),
        bottom_btn: bottom_btn.downgrade(),
        left_btn: left_btn.downgrade(),
        right_btn: right_btn.downgrade(),
        distro_dd: distro_dd.downgrade(),
        height_lbl: height_lbl.downgrade(),
        height_scale: height_scale.downgrade(),
        height_val: height_val.downgrade(),
        margin_top_scale: margin_top_scale.downgrade(),
        margin_top_val: margin_top_val.downgrade(),
        mtop_row: mtop_row.downgrade(),
        margin_bottom_scale: margin_bottom_scale.downgrade(),
        margin_bottom_val: margin_bottom_val.downgrade(),
        mbot_row: mbot_row.downgrade(),
        window_gap_scale: window_gap_scale.downgrade(),
        window_gap_val: window_gap_val.downgrade(),
        margin_x_lbl: margin_x_lbl.downgrade(),
        margin_x_scale: margin_x_scale.downgrade(),
        margin_x_val: margin_x_val.downgrade(),
        spacing_scale: spacing_scale.downgrade(),
        spacing_val: spacing_val.downgrade(),
        outputs_btn: outputs_btn.downgrade(),
        outputs_hint: outputs_hint.downgrade(),
        editor_vert_btn: editor_vert_btn.downgrade(),
        editor_horiz_btn: editor_horiz_btn.downgrade(),
        bar_strip: bar_strip.downgrade(),
        left_zone,
        center_zone,
        right_zone,
        open_toml_btn: open_toml_btn.downgrade(),
        open_css_btn: open_css_btn.downgrade(),
        reset_btn: reset_btn.downgrade(),
    };

    let ctx = SharedCtx {
        state: Rc::new(RefCell::new(BarConfig::default())),
        connected_monitors: Rc::new(RefCell::new(Vec::new())),
        editor_vertical: Rc::new(Cell::new(true)),
        syncing: Rc::new(Cell::new(true)),
        loaded: Rc::new(Cell::new(false)),
        pending_save: Rc::new(RefCell::new(None)),
        in_flight: Rc::new(Cell::new(false)),
        save_timer: Rc::new(RefCell::new(None)),
        status_cb,
        refs,
        lang,
    };

    // Position segmented button handlers
    connect_position_btn(&top_btn, BarPosition::Top, &ctx);
    connect_position_btn(&bottom_btn, BarPosition::Bottom, &ctx);
    connect_position_btn(&left_btn, BarPosition::Left, &ctx);
    connect_position_btn(&right_btn, BarPosition::Right, &ctx);

    // Editor view mode segmented button handlers (UI-only, does not alter bar config)
    for (btn, target_vertical) in [(&editor_vert_btn, true), (&editor_horiz_btn, false)] {
        let ctx_c = ctx.clone();
        btn.connect_clicked(move |_| {
            if ctx_c.editor_vertical.get() == target_vertical {
                return;
            }
            ctx_c.editor_vertical.set(target_vertical);
            let snapshot = ctx_c.state.borrow().clone();
            let sensitive = ctx_c.loaded.get();
            ctx_c.syncing.set(true);
            if let Some(b) = ctx_c.refs.editor_vert_btn.upgrade() {
                if target_vertical {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            if let Some(b) = ctx_c.refs.editor_horiz_btn.upgrade() {
                if !target_vertical {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            if let Some(strip) = ctx_c.refs.bar_strip.upgrade() {
                strip.set_orientation(if target_vertical {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                });
                strip.set_homogeneous(!target_vertical);
                if target_vertical {
                    strip.add_css_class("panel-dnd-bar-vertical");
                } else {
                    strip.remove_css_class("panel-dnd-bar-vertical");
                }
            }
            sync_zone(&ctx_c, ZoneKind::Left, &snapshot, sensitive);
            sync_zone(&ctx_c, ZoneKind::Center, &snapshot, sensitive);
            sync_zone(&ctx_c, ZoneKind::Right, &snapshot, sensitive);
            ctx_c.syncing.set(false);
        });
    }

    // Distro icon dropdown handler
    {
        let ctx_c = ctx.clone();
        distro_dd.connect_selected_notify(move |dd| {
            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                return;
            }
            let next_id = distro_id_for_dropdown_index(dd.selected() as usize);
            let snapshot = {
                let mut st = ctx_c.state.borrow_mut();
                if st.bar.distro_icon == next_id {
                    return;
                }
                st.bar.distro_icon = next_id.to_string();
                st.clone()
            };
            enqueue_save(&ctx_c, snapshot);
        });
    }

    // Slider handlers
    connect_slider(&height_scale, &height_val, &ctx, |c, v| {
        c.bar.height = v.clamp(24, 64) as u32;
    });
    connect_slider(&margin_top_scale, &margin_top_val, &ctx, |c, v| {
        c.bar.margin_top = v.clamp(0, 32);
    });
    connect_slider(&margin_bottom_scale, &margin_bottom_val, &ctx, |c, v| {
        c.bar.margin_bottom = v.clamp(0, 32);
    });
    connect_slider(&window_gap_scale, &window_gap_val, &ctx, |c, v| {
        c.bar.window_gap = v.clamp(WINDOW_GAP_MIN, WINDOW_GAP_MAX);
    });
    connect_slider(&margin_x_scale, &margin_x_val, &ctx, |c, v| {
        c.bar.margin_x = v.clamp(0, 64);
    });
    connect_slider(&spacing_scale, &spacing_val, &ctx, |c, v| {
        c.bar.spacing = v.clamp(0, 24);
    });

    // Zone "+ Add" & DnD drop handlers
    for zone in [ZoneKind::Left, ZoneKind::Center, ZoneKind::Right] {
        connect_zone_add(&ctx, zone);
        connect_zone_dnd(&ctx, zone);
    }

    // Per-monitor [outputs.*] dialog
    {
        let ctx_c = ctx.clone();
        outputs_btn.connect_clicked(move |btn| {
            if !ctx_c.loaded.get() {
                return;
            }
            let parent = btn.root().and_then(|r| r.downcast::<gtk4::Window>().ok());
            let cfg_snap = ctx_c.state.borrow().clone();
            let mons_snap = ctx_c.connected_monitors.borrow().clone();
            let ctx_save = ctx_c.clone();
            panel_dialogs::open_outputs_dialog(
                parent.as_ref(),
                &cfg_snap,
                &mons_snap,
                ctx_c.lang,
                move |next_outputs| {
                    let snapshot = {
                        let mut st = ctx_save.state.borrow_mut();
                        st.outputs = next_outputs;
                        st.clone()
                    };
                    ctx_save.syncing.set(true);
                    sync_all_ui(&ctx_save, &snapshot, None);
                    ctx_save.syncing.set(false);
                    enqueue_save(&ctx_save, snapshot);
                    ctx_save.status_cb.ok(tr(
                        ctx_save.lang,
                        "Monitor overrides updated",
                        "Настройки по мониторам обновлены",
                    ));
                },
            );
        });
    }

    // Open bar.toml
    {
        let ctx_c = ctx.clone();
        open_toml_btn.connect_clicked(move |_| {
            if !ctx_c.loaded.get() {
                return;
            }
            let snapshot = ctx_c.state.borrow().clone();
            let status_c = ctx_c.status_cb.clone();
            let lang = ctx_c.lang;
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || -> Result<(), String> {
                    let path = bar_toml_path();
                    if !path.exists() {
                        save_bar_config(&snapshot)?;
                    }
                    open_with_xdg(&path)
                })
                .await;
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => status_c.error(&format!(
                        "{}: {e}",
                        tr(lang, "Failed to open bar.toml", "Не удалось открыть bar.toml")
                    )),
                    Err(e) => status_c.error(&format!("Task error: {e:?}")),
                }
            });
        });
    }

    // Open bar.css
    {
        let ctx_c = ctx.clone();
        open_css_btn.connect_clicked(move |_| {
            if !ctx_c.loaded.get() {
                return;
            }
            let status_c = ctx_c.status_cb.clone();
            let lang = ctx_c.lang;
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || -> Result<(), String> {
                    let path = bar_css_path();
                    if !path.exists() {
                        if let Some(parent) = path.parent()
                            && !parent.as_os_str().is_empty()
                        {
                            std::fs::create_dir_all(parent).map_err(|e| {
                                format!("Failed to create directory {}: {e}", parent.display())
                            })?;
                        }
                        std::fs::write(
                            &path,
                            "/* Custom CSS overrides for inerium-bar\n * Reloads automatically on save.\n */\n",
                        )
                        .map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
                    }
                    open_with_xdg(&path)
                })
                .await;
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => status_c.error(&format!(
                        "{}: {e}",
                        tr(lang, "Failed to open bar.css", "Не удалось открыть bar.css")
                    )),
                    Err(e) => status_c.error(&format!("Task error: {e:?}")),
                }
            });
        });
    }

    // Reset to defaults
    {
        let ctx_c = ctx.clone();
        reset_btn.connect_clicked(move |_| {
            if !ctx_c.loaded.get() {
                return;
            }
            let fresh = BarConfig::default();
            *ctx_c.state.borrow_mut() = fresh.clone();
            sync_all_ui(&ctx_c, &fresh, None);
            enqueue_save(&ctx_c, fresh);
            ctx_c.status_cb.ok(tr(
                ctx_c.lang,
                "Panel settings reset to defaults",
                "Настройки панели сброшены на дефолт",
            ));
        });
    }

    // Flush pending debounced slider save on destroy
    {
        let timer_destroy = Rc::clone(&ctx.save_timer);
        let state_destroy = Rc::clone(&ctx.state);
        root.connect_destroy(move |_| {
            if let Some(id) = timer_destroy.borrow_mut().take() {
                id.remove();
                let cfg = state_destroy.borrow().clone();
                let hold = gio::Application::default().map(|a| a.hold());
                glib::MainContext::default().spawn_local(async move {
                    let _hold = hold;
                    let _ = gio::spawn_blocking(move || save_and_reload(&cfg)).await;
                });
            }
        });
    }

    // Initial async load
    {
        let root_weak = root.downgrade();
        let ctx_c = ctx;
        glib::MainContext::default().spawn_local(async move {
            let Ok((cfg, err, connected)) = gio::spawn_blocking(|| {
                let (cfg, err) = load_bar_config();
                let mons = get_connected_monitors();
                (cfg, err, mons)
            })
            .await
            else {
                return;
            };
            if root_weak.upgrade().is_none() {
                return;
            }

            *ctx_c.connected_monitors.borrow_mut() = connected;

            if let Some(err_msg) = err
                && let Some(banner) = ctx_c.refs.warn_banner.upgrade()
                && let Some(lbl) = ctx_c.refs.warn_label.upgrade()
            {
                let text = match ctx_c.lang {
                    Lang::En => format!(
                        "Warning: bar.toml could not be parsed ({err_msg}). Using defaults without overwriting the file until you make a change."
                    ),
                    Lang::Ru => format!(
                        "Внимание: не удалось прочитать bar.toml ({err_msg}). Показаны значения по умолчанию; файл не будет перезаписан до первого изменения."
                    ),
                };
                lbl.set_text(&text);
                banner.set_visible(true);
            }

            *ctx_c.state.borrow_mut() = cfg.clone();
            sync_all_ui(&ctx_c, &cfg, Some(true));
            ctx_c.loaded.set(true);
        });
    }

    scroll.set_child(Some(&root));
    scroll
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dnd_payload_roundtrip_and_malformed_input() {
        for (zone, idx, expected) in [
            (ZoneKind::Left, 0, "left:0"),
            (ZoneKind::Center, 3, "center:3"),
            (ZoneKind::Right, 12, "right:12"),
        ] {
            let encoded = encode_dnd_payload(zone, idx);
            assert_eq!(encoded, expected);
            assert_eq!(decode_dnd_payload(&encoded), Some((zone, idx)));
        }

        assert_eq!(decode_dnd_payload("  center:2 \n"), Some((ZoneKind::Center, 2)));
        assert_eq!(decode_dnd_payload(""), None);
        assert_eq!(decode_dnd_payload("left"), None);
        assert_eq!(decode_dnd_payload("top:0"), None);
        assert_eq!(decode_dnd_payload("left:-1"), None);
        assert_eq!(decode_dnd_payload("left:abc"), None);
        assert_eq!(decode_dnd_payload("left:1:2"), None);
    }

    #[test]
    fn dnd_move_module_intra_zone_reorders_and_detects_noops() {
        let mut cfg = BarConfig {
            left: vec!["a".into(), "b".into(), "c".into()],
            ..Default::default()
        };

        // Forward move (from_idx < target)
        assert!(dnd_move_module(&mut cfg, ZoneKind::Left, 0, ZoneKind::Left, Some(2)));
        assert_eq!(cfg.left, vec!["b", "c", "a"]);

        // Forward move to adjacent slot (from_idx = 0 -> target = 1)
        assert!(dnd_move_module(&mut cfg, ZoneKind::Left, 0, ZoneKind::Left, Some(1)));
        assert_eq!(cfg.left, vec!["c", "b", "a"]);

        // Backward move (from_idx > target)
        assert!(dnd_move_module(&mut cfg, ZoneKind::Left, 2, ZoneKind::Left, Some(0)));
        assert_eq!(cfg.left, vec!["a", "c", "b"]);

        // Same position drop is a no-op
        assert!(!dnd_move_module(&mut cfg, ZoneKind::Left, 1, ZoneKind::Left, Some(1)));
        assert_eq!(cfg.left, vec!["a", "c", "b"]);

        // Append to end via None
        assert!(dnd_move_module(&mut cfg, ZoneKind::Left, 0, ZoneKind::Left, None));
        assert_eq!(cfg.left, vec!["c", "b", "a"]);

        // Append last item to end is a no-op
        assert!(!dnd_move_module(&mut cfg, ZoneKind::Left, 2, ZoneKind::Left, None));
        assert_eq!(cfg.left, vec!["c", "b", "a"]);
    }

    #[test]
    fn dnd_move_module_cross_zone_and_bounds_safety() {
        let mut cfg = BarConfig {
            left: vec!["launcher".into(), "workspaces".into()],
            center: Vec::new(),
            right: vec!["clock".into(), "power".into()],
            ..Default::default()
        };

        // Move into empty zone via None
        assert!(dnd_move_module(&mut cfg, ZoneKind::Left, 1, ZoneKind::Center, None));
        assert_eq!(cfg.left, vec!["launcher"]);
        assert_eq!(cfg.center, vec!["workspaces"]);

        // Move to specific index in another zone
        assert!(dnd_move_module(&mut cfg, ZoneKind::Center, 0, ZoneKind::Right, Some(1)));
        assert!(cfg.center.is_empty());
        assert_eq!(cfg.right, vec!["clock", "workspaces", "power"]);

        // Out-of-bounds source or target indices safely return false
        assert!(!dnd_move_module(&mut cfg, ZoneKind::Left, 5, ZoneKind::Right, None));
        assert!(!dnd_move_module(&mut cfg, ZoneKind::Center, 0, ZoneKind::Right, None));
        assert!(!dnd_move_module(&mut cfg, ZoneKind::Left, 0, ZoneKind::Left, Some(99)));
        assert!(!dnd_move_module(&mut cfg, ZoneKind::Left, 0, ZoneKind::Right, Some(99)));
        assert_eq!(cfg.left, vec!["launcher"]);
        assert_eq!(cfg.right, vec!["clock", "workspaces", "power"]);
    }

    #[test]
    fn add_and_remove_zone_item_respects_spacer_and_duplicates() {
        let mut items = vec!["clock".to_string(), "spacer".to_string()];
        assert!(!add_zone_item(&mut items, "clock"));
        assert!(!add_zone_item(&mut items, "   "));
        assert!(add_zone_item(&mut items, "spacer"));
        assert!(add_zone_item(&mut items, "tray"));
        assert_eq!(items, vec!["clock", "spacer", "spacer", "tray"]);

        assert!(!remove_zone_item(&mut items, 10));
        assert!(remove_zone_item(&mut items, 1));
        assert_eq!(items, vec!["clock", "spacer", "tray"]);
    }

    #[test]
    fn available_zone_candidates_includes_builtins_groups_custom_and_spacer() {
        let mut cfg = BarConfig::default();
        cfg.custom
            .insert("weather".to_string(), Default::default());
        let current = vec![
            "clock".to_string(),
            "spacer".to_string(),
            "group/status".to_string(),
        ];
        let candidates = available_zone_candidates(&cfg, &current);

        assert!(candidates.contains(&"launcher".to_string()));
        assert!(candidates.contains(&"spacer".to_string()));
        assert!(candidates.contains(&"group/session".to_string()));
        assert!(candidates.contains(&"custom/weather".to_string()));
        assert!(!candidates.contains(&"clock".to_string()));
        assert!(!candidates.contains(&"group/status".to_string()));
    }

    #[test]
    fn resolve_distro_dropdown_index_handles_aliases_and_unknown() {
        assert_eq!(resolve_distro_dropdown_index("auto"), 0);
        assert_eq!(resolve_distro_dropdown_index(""), 0);
        assert_eq!(resolve_distro_dropdown_index("cachyos"), 1);
        assert_eq!(resolve_distro_dropdown_index("cachy"), 1);
        assert_eq!(resolve_distro_dropdown_index("arch"), 2);
        assert_eq!(resolve_distro_dropdown_index("archlinux"), 2);
        assert_eq!(resolve_distro_dropdown_index("eos"), 4);
        assert_eq!(resolve_distro_dropdown_index("unknown-distro"), 0);
    }

    #[test]
    fn format_module_label_formats_builtins_groups_and_custom() {
        assert_eq!(format_module_label("clock", Lang::En), "Clock");
        assert_eq!(format_module_label("clock", Lang::Ru), "Часы");
        assert_eq!(
            format_module_label("group/status", Lang::En),
            "Group: status"
        );
        assert_eq!(
            format_module_label("group/status", Lang::Ru),
            "Группа: status"
        );
        assert_eq!(
            format_module_label("custom/weather", Lang::En),
            "Custom: weather"
        );
        assert_eq!(
            format_module_label("custom/weather", Lang::Ru),
            "Скрипт: weather"
        );
    }
}
