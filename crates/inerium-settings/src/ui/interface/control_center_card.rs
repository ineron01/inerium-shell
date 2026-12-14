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
    Align, Box, Button, Label, Orientation, Revealer, RevealerTransitionType, Switch, ToggleButton,
    Widget, gio, glib,
};
use inerium_tools::desktop::control_center::{
    ControlCenterConfig, load_control_center_config, save_control_center_config,
    send_reload_config,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

type ConfigGetter = fn(&ControlCenterConfig) -> bool;
type ConfigSetter = fn(&mut ControlCenterConfig, bool);
type HeaderBindings = Rc<RefCell<Vec<(glib::WeakRef<Switch>, ConfigGetter)>>>;

struct FieldSpec {
    en: &'static str,
    ru: &'static str,
    getter: ConfigGetter,
    setter: ConfigSetter,
}

const HEADER_FIELDS: &[FieldSpec] = &[
    FieldSpec {
        en: "Updates indicator",
        ru: "Индикатор обновлений",
        getter: |c| c.show_updates,
        setter: |c, v| c.show_updates = v,
    },
    FieldSpec {
        en: "Quick Share button",
        ru: "Кнопка Quick Share",
        getter: |c| c.show_quick_share,
        setter: |c, v| c.show_quick_share = v,
    },
    FieldSpec {
        en: "Settings & theme button",
        ru: "Кнопка настроек и темы",
        getter: |c| c.show_settings,
        setter: |c, v| c.show_settings = v,
    },
    FieldSpec {
        en: "Autolock toggle",
        ru: "Кнопка автоблокировки",
        getter: |c| c.show_autolock,
        setter: |c, v| c.show_autolock = v,
    },
    FieldSpec {
        en: "Lock screen",
        ru: "Блокировка экрана",
        getter: |c| c.show_lock,
        setter: |c, v| c.show_lock = v,
    },
    FieldSpec {
        en: "Power menu",
        ru: "Меню питания",
        getter: |c| c.show_power,
        setter: |c, v| c.show_power = v,
    },
];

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

/// Moves an element at `idx` by `delta` (`-1` or `+1`) within `items`.
pub fn move_order_item(items: &mut [String], idx: usize, delta: isize) -> bool {
    if idx >= items.len() || delta == 0 {
        return false;
    }
    let Some(target) = idx.checked_add_signed(delta) else {
        return false;
    };
    if target >= items.len() {
        return false;
    }
    items.swap(idx, target);
    true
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

#[derive(Clone)]
struct CardCtx {
    state: Rc<RefCell<ControlCenterConfig>>,
    syncing: Rc<Cell<bool>>,
    loaded: Rc<Cell<bool>>,
    pending: Rc<RefCell<Option<ControlCenterConfig>>>,
    in_flight: Rc<Cell<bool>>,
    status_cb: StatusCallback,
    header_bindings: HeaderBindings,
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

fn sync_header_switches(ctx: &CardCtx, cfg: &ControlCenterConfig, set_sensitive: Option<bool>) {
    ctx.syncing.set(true);
    for (sw_weak, getter) in ctx.header_bindings.borrow().iter() {
        if let Some(sw) = sw_weak.upgrade() {
            sw.set_active(getter(cfg));
            if let Some(sens) = set_sensitive {
                sw.set_sensitive(sens);
            }
        }
    }
    ctx.syncing.set(false);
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
    let header_items: Vec<&str> = HEADER_FIELDS
        .iter()
        .filter(|f| (f.getter)(cfg))
        .map(|f| tr(ctx.lang, f.en, f.ru))
        .collect();
    let header_line = Label::new(Some(&format!(
        "{} ({}/{}): {}",
        tr(ctx.lang, "Header", "Шапка"),
        header_items.len(),
        HEADER_FIELDS.len(),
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
                let visible_tiles: Vec<&str> = cfg
                    .tiles_order
                    .iter()
                    .filter_map(|id| {
                        let spec = tile_spec(id)?;
                        (spec.getter)(cfg).then(|| tr(ctx.lang, spec.en, spec.ru))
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
                    for chunk in visible_tiles.chunks(2) {
                        let row = Box::new(Orientation::Horizontal, 6);
                        row.set_homogeneous(true);
                        for &name in chunk {
                            let badge = Label::new(Some(name));
                            badge.add_css_class("kbd-badge");
                            badge.set_hexpand(true);
                            badge.set_xalign(0.5);
                            row.append(&badge);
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

fn rebuild_sections(ctx: &CardCtx, cfg: &ControlCenterConfig, sensitive: bool) {
    let Some(sections_box) = ctx.sections_box.upgrade() else {
        return;
    };
    clear_box_children(&sections_box);

    ctx.syncing.set(true);
    let total_sections = cfg.sections_order.len();

    for (sec_idx, section_id) in cfg.sections_order.iter().enumerate() {
        let sub = Box::new(Orientation::Vertical, 6);
        sub.add_css_class("setup-subcard");

        // Section header with reorder arrows
        let sec_head = Box::new(Orientation::Horizontal, 6);
        let lbl = Label::new(Some(section_title(section_id, ctx.lang)));
        lbl.add_css_class("section-label");
        lbl.set_xalign(0.0);
        lbl.set_hexpand(true);
        sec_head.append(&lbl);

        let up_btn = Button::with_label("↑");
        up_btn.add_css_class("panel-zone-btn");
        up_btn.set_sensitive(sensitive && sec_idx > 0);
        {
            let ctx_c = ctx.clone();
            up_btn.connect_clicked(move |_| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if !move_order_item(&mut st.sections_order, sec_idx, -1) {
                        return;
                    }
                    st.clone()
                };
                rebuild_sections(&ctx_c, &snapshot, true);
                render_preview(&ctx_c, &snapshot);
                enqueue_save(&ctx_c, snapshot);
            });
        }
        sec_head.append(&up_btn);

        let down_btn = Button::with_label("↓");
        down_btn.add_css_class("panel-zone-btn");
        down_btn.set_sensitive(sensitive && sec_idx + 1 < total_sections);
        {
            let ctx_c = ctx.clone();
            down_btn.connect_clicked(move |_| {
                if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                    return;
                }
                let snapshot = {
                    let mut st = ctx_c.state.borrow_mut();
                    if !move_order_item(&mut st.sections_order, sec_idx, 1) {
                        return;
                    }
                    st.clone()
                };
                rebuild_sections(&ctx_c, &snapshot, true);
                render_preview(&ctx_c, &snapshot);
                enqueue_save(&ctx_c, snapshot);
            });
        }
        sec_head.append(&down_btn);
        sub.append(&sec_head);

        match section_id.as_str() {
            "tiles" => {
                let total_tiles = cfg.tiles_order.len();
                for (tile_idx, tile_id) in cfg.tiles_order.iter().enumerate() {
                    let Some(spec) = tile_spec(tile_id) else {
                        continue;
                    };
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class("kbd-row");

                    let name_lbl = Label::new(Some(tr(ctx.lang, spec.en, spec.ru)));
                    name_lbl.add_css_class("card-meta");
                    name_lbl.set_xalign(0.0);
                    name_lbl.set_hexpand(true);
                    row.append(&name_lbl);

                    let t_up = Button::with_label("↑");
                    t_up.add_css_class("panel-zone-btn");
                    t_up.set_sensitive(sensitive && tile_idx > 0);
                    {
                        let ctx_c = ctx.clone();
                        t_up.connect_clicked(move |_| {
                            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                                return;
                            }
                            let snapshot = {
                                let mut st = ctx_c.state.borrow_mut();
                                if !move_order_item(&mut st.tiles_order, tile_idx, -1) {
                                    return;
                                }
                                st.clone()
                            };
                            rebuild_sections(&ctx_c, &snapshot, true);
                            render_preview(&ctx_c, &snapshot);
                            enqueue_save(&ctx_c, snapshot);
                        });
                    }
                    row.append(&t_up);

                    let t_down = Button::with_label("↓");
                    t_down.add_css_class("panel-zone-btn");
                    t_down.set_sensitive(sensitive && tile_idx + 1 < total_tiles);
                    {
                        let ctx_c = ctx.clone();
                        t_down.connect_clicked(move |_| {
                            if ctx_c.syncing.get() || !ctx_c.loaded.get() {
                                return;
                            }
                            let snapshot = {
                                let mut st = ctx_c.state.borrow_mut();
                                if !move_order_item(&mut st.tiles_order, tile_idx, 1) {
                                    return;
                                }
                                st.clone()
                            };
                            rebuild_sections(&ctx_c, &snapshot, true);
                            render_preview(&ctx_c, &snapshot);
                            enqueue_save(&ctx_c, snapshot);
                        });
                    }
                    row.append(&t_down);

                    let sw = Switch::builder()
                        .active((spec.getter)(cfg))
                        .valign(Align::Center)
                        .sensitive(sensitive)
                        .build();
                    attach_switch_handler(ctx, &sw, spec.setter);
                    row.append(&sw);

                    sub.append(&row);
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

    let header_bindings: HeaderBindings = Rc::new(RefCell::new(Vec::new()));

    // 3. Reorderable sections container
    let sections_box = Box::new(Orientation::Vertical, 10);

    let ctx = CardCtx {
        state: Rc::clone(&state),
        syncing: Rc::clone(&syncing),
        loaded: Rc::clone(&loaded),
        pending: Rc::clone(&pending),
        in_flight: Rc::clone(&in_flight),
        status_cb: status_cb.clone(),
        header_bindings: Rc::clone(&header_bindings),
        preview_box: preview_box.downgrade(),
        sections_box: sections_box.downgrade(),
        lang,
    };

    for spec in HEADER_FIELDS {
        let sw = super::input_overrides::make_switch_row(
            &header_sub,
            tr(lang, spec.en, spec.ru),
            (spec.getter)(&initial_cfg),
        );
        sw.set_sensitive(false);
        header_bindings.borrow_mut().push((sw.downgrade(), spec.getter));
        attach_switch_handler(&ctx, &sw, spec.setter);
    }
    body.append(&header_sub);
    body.append(&sections_box);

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
            sync_header_switches(&ctx_c, &fresh, None);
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
            sync_header_switches(&ctx_c, &cfg, Some(true));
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
    fn move_order_item_swaps_within_bounds_only() {
        let mut items = vec!["tiles".to_string(), "sliders".to_string(), "power".to_string()];
        assert!(!move_order_item(&mut items, 0, -1));
        assert!(!move_order_item(&mut items, 2, 1));
        assert!(!move_order_item(&mut items, 3, -1));
        assert!(!move_order_item(&mut items, 1, 0));

        assert!(move_order_item(&mut items, 2, -1));
        assert_eq!(items, vec!["tiles", "power", "sliders"]);

        assert!(move_order_item(&mut items, 0, 1));
        assert_eq!(items, vec!["power", "tiles", "sliders"]);
    }
}
