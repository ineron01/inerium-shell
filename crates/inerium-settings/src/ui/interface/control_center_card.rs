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
    gio, glib,
};
use inerium_tools::desktop::control_center::{
    ControlCenterConfig, load_control_center_config, save_control_center_config,
    send_reload_config,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

type ConfigGetter = fn(&ControlCenterConfig) -> bool;
type ConfigSetter = fn(&mut ControlCenterConfig, bool);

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

const QUICK_TILE_FIELDS: &[FieldSpec] = &[
    FieldSpec {
        en: "Wi-Fi",
        ru: "Wi-Fi",
        getter: |c| c.show_wifi,
        setter: |c, v| c.show_wifi = v,
    },
    FieldSpec {
        en: "Bluetooth",
        ru: "Bluetooth",
        getter: |c| c.show_bluetooth,
        setter: |c, v| c.show_bluetooth = v,
    },
    FieldSpec {
        en: "Do Not Disturb",
        ru: "Не беспокоить",
        getter: |c| c.show_dnd,
        setter: |c, v| c.show_dnd = v,
    },
    FieldSpec {
        en: "Microphone",
        ru: "Микрофон",
        getter: |c| c.show_mic,
        setter: |c, v| c.show_mic = v,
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

fn sync_switches(
    bindings: &[(glib::WeakRef<Switch>, ConfigGetter)],
    cfg: &ControlCenterConfig,
    syncing: &Cell<bool>,
    set_sensitive: Option<bool>,
) {
    syncing.set(true);
    for (sw_weak, getter) in bindings {
        if let Some(sw) = sw_weak.upgrade() {
            sw.set_active(getter(cfg));
            if let Some(sens) = set_sensitive {
                sw.set_sensitive(sens);
            }
        }
    }
    syncing.set(false);
}

fn enqueue_save(
    pending: &Rc<RefCell<Option<ControlCenterConfig>>>,
    in_flight: &Rc<Cell<bool>>,
    cfg: ControlCenterConfig,
    status_cb: &StatusCallback,
    lang: Lang,
) {
    *pending.borrow_mut() = Some(cfg);
    if in_flight.get() {
        return;
    }
    in_flight.set(true);

    let pending_c = Rc::clone(pending);
    let in_flight_c = Rc::clone(in_flight);
    let status_c = status_cb.clone();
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

struct SubcardContext<'a> {
    body: &'a Box,
    state: &'a Rc<RefCell<ControlCenterConfig>>,
    syncing: &'a Rc<Cell<bool>>,
    loaded: &'a Rc<Cell<bool>>,
    pending: &'a Rc<RefCell<Option<ControlCenterConfig>>>,
    in_flight: &'a Rc<Cell<bool>>,
    status_cb: &'a StatusCallback,
    bindings: &'a mut Vec<(glib::WeakRef<Switch>, ConfigGetter)>,
    lang: Lang,
}

fn add_section_subcard(ctx: &mut SubcardContext<'_>, title_text: &str, fields: &[FieldSpec]) {
    let sub = Box::new(Orientation::Vertical, 6);
    sub.add_css_class("setup-subcard");

    let lbl = Label::new(Some(title_text));
    lbl.add_css_class("section-label");
    lbl.set_xalign(0.0);
    sub.append(&lbl);

    let default_cfg = ControlCenterConfig::default();
    for spec in fields {
        let sw = super::input_overrides::make_switch_row(
            &sub,
            tr(ctx.lang, spec.en, spec.ru),
            (spec.getter)(&default_cfg),
        );
        sw.set_sensitive(false);
        ctx.bindings.push((sw.downgrade(), spec.getter));

        let state_c = Rc::clone(ctx.state);
        let syncing_c = Rc::clone(ctx.syncing);
        let loaded_c = Rc::clone(ctx.loaded);
        let pending_c = Rc::clone(ctx.pending);
        let in_flight_c = Rc::clone(ctx.in_flight);
        let status_c = ctx.status_cb.clone();
        let setter = spec.setter;
        let lang = ctx.lang;

        sw.connect_state_set(move |_, active| {
            if syncing_c.get() || !loaded_c.get() {
                return glib::Propagation::Proceed;
            }
            let cfg_snapshot = {
                let mut st = state_c.borrow_mut();
                setter(&mut st, active);
                st.clone()
            };
            enqueue_save(&pending_c, &in_flight_c, cfg_snapshot, &status_c, lang);
            glib::Propagation::Proceed
        });
    }

    ctx.body.append(&sub);
}

pub fn build_control_center_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 8);
    card.add_css_class("setup-card");

    let state = Rc::new(RefCell::new(ControlCenterConfig::default()));
    let syncing = Rc::new(Cell::new(true));
    let loaded = Rc::new(Cell::new(false));
    let pending: Rc<RefCell<Option<ControlCenterConfig>>> = Rc::new(RefCell::new(None));
    let in_flight = Rc::new(Cell::new(false));

    // Header
    let head = Box::new(Orientation::Horizontal, 8);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(tr(lang, "Control Center", "Центр управления")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Configure element visibility (~/.config/inerium/control_center.toml)",
        "Настройка видимости элементов (~/.config/inerium/control_center.toml)",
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

    let mut bindings: Vec<(glib::WeakRef<Switch>, ConfigGetter)> = Vec::new();
    {
        let mut ctx = SubcardContext {
            body: &body,
            state: &state,
            syncing: &syncing,
            loaded: &loaded,
            pending: &pending,
            in_flight: &in_flight,
            status_cb,
            bindings: &mut bindings,
            lang,
        };

        add_section_subcard(&mut ctx, tr(lang, "Header", "Шапка"), HEADER_FIELDS);
        add_section_subcard(
            &mut ctx,
            tr(lang, "Quick Tiles", "Быстрые плитки"),
            QUICK_TILE_FIELDS,
        );
        add_section_subcard(
            &mut ctx,
            tr(lang, "Sliders & Display", "Ползунки и экран"),
            SLIDER_DISPLAY_FIELDS,
        );
        add_section_subcard(
            &mut ctx,
            tr(lang, "Power & Cooling", "Питание и охлаждение"),
            POWER_COOLING_FIELDS,
        );
    }
    let bindings = Rc::new(bindings);

    // Bottom reset action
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
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let loaded_c = Rc::clone(&loaded);
        let pending_c = Rc::clone(&pending);
        let in_flight_c = Rc::clone(&in_flight);
        let bindings_c = Rc::clone(&bindings);
        let status_c = status_cb.clone();

        reset_btn.connect_clicked(move |_| {
            if !loaded_c.get() {
                return;
            }
            let fresh = ControlCenterConfig::default();
            *state_c.borrow_mut() = fresh.clone();
            sync_switches(&bindings_c, &fresh, &syncing_c, None);
            enqueue_save(&pending_c, &in_flight_c, fresh, &status_c, lang);
            status_c.ok(tr(
                lang,
                "Control Center visibility reset to defaults",
                "Видимость элементов Центра управления сброшена по умолчанию",
            ));
        });
    }

    // Initial async load
    {
        let card_weak = card.downgrade();
        let state_c = Rc::clone(&state);
        let syncing_c = Rc::clone(&syncing);
        let loaded_c = Rc::clone(&loaded);
        let bindings_c = Rc::clone(&bindings);
        let reset_weak = reset_btn.downgrade();

        glib::MainContext::default().spawn_local(async move {
            let Ok(cfg) = gio::spawn_blocking(load_control_center_config).await else {
                return;
            };
            if card_weak.upgrade().is_none() {
                return;
            }
            *state_c.borrow_mut() = cfg.clone();
            sync_switches(&bindings_c, &cfg, &syncing_c, Some(true));
            if let Some(btn) = reset_weak.upgrade() {
                btn.set_sensitive(true);
            }
            loaded_c.set(true);
        });
    }

    card
}
