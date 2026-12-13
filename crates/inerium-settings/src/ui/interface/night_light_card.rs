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
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Entry, Label, Orientation, Scale, Switch, gio, glib,
};
use inerium_tools::desktop::night_light::{
    DEFAULT_DAY_TEMP, DEFAULT_NIGHT_TEMP, MAX_TEMP, MIN_DAY_TEMP, MIN_NIGHT_TEMP, NightLightConfig,
    notify_daemon_or_apply_async, parse_hhmm, reload_config_from_disk, update_config_only,
};

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

#[derive(Clone)]
struct NightLightRefs {
    enabled_sw: glib::WeakRef<Switch>,
    night_scale: glib::WeakRef<Scale>,
    night_val_lbl: glib::WeakRef<Label>,
    day_scale: glib::WeakRef<Scale>,
    day_val_lbl: glib::WeakRef<Label>,
    sched_sw: glib::WeakRef<Switch>,
    start_entry: glib::WeakRef<Entry>,
    end_entry: glib::WeakRef<Entry>,
}

fn format_temp(temp: u32) -> String {
    format!("{temp} K")
}

fn format_hhmm(hour: u8, minute: u8) -> String {
    format!("{hour:02}:{minute:02}")
}

fn round_temp_step(val: f64, min: u32, max: u32) -> u32 {
    let stepped = ((val / 100.0).round() * 100.0) as u32;
    stepped.clamp(min, max)
}

fn apply_config_to_ui(cfg: &NightLightConfig, refs: &NightLightRefs, syncing: &Cell<bool>) {
    syncing.set(true);
    if let Some(sw) = refs.enabled_sw.upgrade() {
        sw.set_active(cfg.enabled);
    }
    if let Some(scale) = refs.night_scale.upgrade() {
        scale.set_value(f64::from(cfg.temperature));
    }
    if let Some(lbl) = refs.night_val_lbl.upgrade() {
        lbl.set_text(&format_temp(cfg.temperature));
    }
    if let Some(scale) = refs.day_scale.upgrade() {
        scale.set_value(f64::from(cfg.day_temperature));
    }
    if let Some(lbl) = refs.day_val_lbl.upgrade() {
        lbl.set_text(&format_temp(cfg.day_temperature));
    }
    if let Some(sw) = refs.sched_sw.upgrade() {
        sw.set_active(cfg.schedule_enabled);
    }
    if let Some(entry) = refs.start_entry.upgrade() {
        entry.set_text(&format_hhmm(cfg.start_hour, cfg.start_minute));
    }
    if let Some(entry) = refs.end_entry.upgrade() {
        entry.set_text(&format_hhmm(cfg.end_hour, cfg.end_minute));
    }
    syncing.set(false);
}

fn spawn_mutate(mutate: impl FnOnce(&mut NightLightConfig) + Send + 'static) {
    glib::MainContext::default().spawn_local(async move {
        let _ = gio::spawn_blocking(move || {
            let cfg = update_config_only(mutate);
            notify_daemon_or_apply_async(&cfg);
        })
        .await;
    });
}

fn schedule_debounced_temp(
    timer_slot: &Rc<RefCell<Option<glib::SourceId>>>,
    temp: u32,
    is_night: bool,
) {
    if let Some(old) = timer_slot.borrow_mut().take() {
        old.remove();
    }
    let slot_clear = Rc::clone(timer_slot);
    let source_id = glib::timeout_add_local_once(Duration::from_millis(100), move || {
        *slot_clear.borrow_mut() = None;
        spawn_mutate(move |cfg| {
            if is_night {
                cfg.set_temperature_value(temp);
            } else {
                cfg.set_day_temperature_value(temp);
            }
        });
    });
    *timer_slot.borrow_mut() = Some(source_id);
}

pub fn build_night_light_card(status_cb: &StatusCallback, lang: Lang) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let syncing = Rc::new(Cell::new(false));
    let night_debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let day_debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    // Header + Master Switch
    let head = Box::new(Orientation::Horizontal, 8);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(tr(lang, "Night Light", "Ночной свет")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Warm screen color temperature via hyprsunset",
        "Тёплая цветовая температура экрана через hyprsunset",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    info.append(&sub);
    head.append(&info);

    let enabled_sw = Switch::new();
    enabled_sw.add_css_class("setup-switch");
    enabled_sw.set_valign(Align::Center);
    head.append(&enabled_sw);
    card.append(&head);

    // Night temperature slider
    let night_row = Box::new(Orientation::Horizontal, 10);
    let night_lbl = Label::new(Some(tr(lang, "Night temperature", "Ночная температура")));
    night_lbl.add_css_class("card-meta");
    night_lbl.set_xalign(0.0);
    night_lbl.set_width_chars(15);
    night_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let night_scale = Scale::with_range(
        Orientation::Horizontal,
        f64::from(MIN_NIGHT_TEMP),
        f64::from(MAX_TEMP),
        100.0,
    );
    night_scale.set_increments(100.0, 500.0);
    night_scale.set_draw_value(false);
    night_scale.set_hexpand(true);
    night_scale.set_value(f64::from(DEFAULT_NIGHT_TEMP));
    crate::ui::guard_scale_scroll(&night_scale);

    let night_val_lbl = Label::new(Some(&format_temp(DEFAULT_NIGHT_TEMP)));
    night_val_lbl.add_css_class("nl-temp-badge");
    night_val_lbl.set_width_chars(6);
    night_val_lbl.set_xalign(1.0);

    night_row.append(&night_lbl);
    night_row.append(&night_scale);
    night_row.append(&night_val_lbl);
    card.append(&night_row);

    // Day temperature slider
    let day_row = Box::new(Orientation::Horizontal, 10);
    let day_lbl = Label::new(Some(tr(lang, "Day temperature", "Дневная температура")));
    day_lbl.add_css_class("card-meta");
    day_lbl.set_xalign(0.0);
    day_lbl.set_width_chars(15);
    day_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let day_scale = Scale::with_range(
        Orientation::Horizontal,
        f64::from(MIN_DAY_TEMP),
        f64::from(MAX_TEMP),
        100.0,
    );
    day_scale.set_increments(100.0, 500.0);
    day_scale.set_draw_value(false);
    day_scale.set_hexpand(true);
    day_scale.set_value(f64::from(DEFAULT_DAY_TEMP));
    crate::ui::guard_scale_scroll(&day_scale);

    let day_val_lbl = Label::new(Some(&format_temp(DEFAULT_DAY_TEMP)));
    day_val_lbl.add_css_class("nl-temp-badge");
    day_val_lbl.set_width_chars(6);
    day_val_lbl.set_xalign(1.0);

    day_row.append(&day_lbl);
    day_row.append(&day_scale);
    day_row.append(&day_val_lbl);
    card.append(&day_row);

    // Schedule row
    let sched_box = Box::new(Orientation::Vertical, 8);
    sched_box.add_css_class("setup-subcard");

    let sched_head = Box::new(Orientation::Horizontal, 8);
    let sched_lbl = Label::new(Some(tr(lang, "Schedule", "Расписание")));
    sched_lbl.add_css_class("card-meta");
    sched_lbl.set_xalign(0.0);
    sched_lbl.set_hexpand(true);
    sched_head.append(&sched_lbl);

    let sched_sw = Switch::new();
    sched_sw.add_css_class("setup-switch");
    sched_sw.set_valign(Align::Center);
    sched_head.append(&sched_sw);
    sched_box.append(&sched_head);

    let time_row = Box::new(Orientation::Horizontal, 8);
    let start_lbl = Label::new(Some(tr(lang, "Start", "Начало")));
    start_lbl.add_css_class("card-muted");
    let start_entry = Entry::builder()
        .text("22:00")
        .placeholder_text("HH:MM")
        .max_length(5)
        .width_chars(6)
        .build();
    start_entry.add_css_class("setup-entry");

    let end_lbl = Label::new(Some(tr(lang, "End", "Конец")));
    end_lbl.add_css_class("card-muted");
    let end_entry = Entry::builder()
        .text("07:00")
        .placeholder_text("HH:MM")
        .max_length(5)
        .width_chars(6)
        .build();
    end_entry.add_css_class("setup-entry");

    let apply_sched_btn = Button::with_label(tr(lang, "Apply schedule", "Применить расписание"));
    apply_sched_btn.add_css_class("btn-secondary");
    apply_sched_btn.set_halign(Align::End);

    time_row.append(&start_lbl);
    time_row.append(&start_entry);
    time_row.append(&end_lbl);
    time_row.append(&end_entry);
    sched_box.append(&time_row);
    sched_box.append(&apply_sched_btn);
    card.append(&sched_box);

    let refs = NightLightRefs {
        enabled_sw: enabled_sw.downgrade(),
        night_scale: night_scale.downgrade(),
        night_val_lbl: night_val_lbl.downgrade(),
        day_scale: day_scale.downgrade(),
        day_val_lbl: day_val_lbl.downgrade(),
        sched_sw: sched_sw.downgrade(),
        start_entry: start_entry.downgrade(),
        end_entry: end_entry.downgrade(),
    };

    // Initial async config load
    {
        let refs_init = refs.clone();
        let syncing_init = Rc::clone(&syncing);
        glib::MainContext::default().spawn_local(async move {
            if let Ok(cfg) = gio::spawn_blocking(reload_config_from_disk).await {
                apply_config_to_ui(&cfg, &refs_init, &syncing_init);
            }
        });
    }

    // Master switch signal
    {
        let syncing_c = Rc::clone(&syncing);
        enabled_sw.connect_state_set(move |_, active| {
            if !syncing_c.get() {
                spawn_mutate(move |cfg| {
                    cfg.set_enabled_state(active);
                });
            }
            glib::Propagation::Proceed
        });
    }

    // Night temperature slider signal (debounced 100ms)
    {
        let syncing_c = Rc::clone(&syncing);
        let debounce_c = Rc::clone(&night_debounce);
        let lbl_w = night_val_lbl.downgrade();
        night_scale.connect_value_changed(move |scale| {
            let temp = round_temp_step(scale.value(), MIN_NIGHT_TEMP, MAX_TEMP);
            if let Some(lbl) = lbl_w.upgrade() {
                lbl.set_text(&format_temp(temp));
            }
            if !syncing_c.get() {
                schedule_debounced_temp(&debounce_c, temp, true);
            }
        });
    }

    // Day temperature slider signal (debounced 100ms)
    {
        let syncing_c = Rc::clone(&syncing);
        let debounce_c = Rc::clone(&day_debounce);
        let lbl_w = day_val_lbl.downgrade();
        day_scale.connect_value_changed(move |scale| {
            let temp = round_temp_step(scale.value(), MIN_DAY_TEMP, MAX_TEMP);
            if let Some(lbl) = lbl_w.upgrade() {
                lbl.set_text(&format_temp(temp));
            }
            if !syncing_c.get() {
                schedule_debounced_temp(&debounce_c, temp, false);
            }
        });
    }

    // Schedule switch signal
    {
        let syncing_c = Rc::clone(&syncing);
        let enabled_w = enabled_sw.downgrade();
        sched_sw.connect_state_set(move |_, active| {
            if !syncing_c.get() {
                let syncing_bg = Rc::clone(&syncing_c);
                let enabled_bg = enabled_w.clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Ok(cfg) = gio::spawn_blocking(move || {
                        let cfg = update_config_only(move |cfg| {
                            cfg.set_schedule_enabled_state(active);
                        });
                        notify_daemon_or_apply_async(&cfg);
                        cfg
                    })
                    .await
                        && let Some(sw) = enabled_bg.upgrade()
                    {
                        syncing_bg.set(true);
                        sw.set_active(cfg.enabled);
                        syncing_bg.set(false);
                    }
                });
            }
            glib::Propagation::Proceed
        });
    }

    // Apply schedule action (shared by button click and Entry::activate)
    let apply_schedule: Rc<dyn Fn()> = {
        let start_w = start_entry.downgrade();
        let end_w = end_entry.downgrade();
        let enabled_w = enabled_sw.downgrade();
        let syncing_c = Rc::clone(&syncing);
        let status_c = status_cb.clone();
        Rc::new(move || {
            let (Some(start_e), Some(end_e)) = (start_w.upgrade(), end_w.upgrade()) else {
                return;
            };
            let start_raw = start_e.text();
            let end_raw = end_e.text();
            let Some((sh, sm)) = parse_hhmm(&start_raw) else {
                status_c.error(tr(
                    lang,
                    "Invalid start time (expected HH:MM)",
                    "Некорректное время начала (ожидается HH:MM)",
                ));
                return;
            };
            let Some((eh, em)) = parse_hhmm(&end_raw) else {
                status_c.error(tr(
                    lang,
                    "Invalid end time (expected HH:MM)",
                    "Некорректное время окончания (ожидается HH:MM)",
                ));
                return;
            };

            start_e.set_text(&format_hhmm(sh, sm));
            end_e.set_text(&format_hhmm(eh, em));
            let syncing_bg = Rc::clone(&syncing_c);
            let enabled_bg = enabled_w.clone();
            glib::MainContext::default().spawn_local(async move {
                if let Ok(cfg) = gio::spawn_blocking(move || {
                    let cfg = update_config_only(move |cfg| {
                        cfg.set_schedule_times_value(sh, sm, eh, em);
                    });
                    notify_daemon_or_apply_async(&cfg);
                    cfg
                })
                .await
                    && let Some(sw) = enabled_bg.upgrade()
                {
                    syncing_bg.set(true);
                    sw.set_active(cfg.enabled);
                    syncing_bg.set(false);
                }
            });
            status_c.ok(tr(
                lang,
                "Night Light schedule updated",
                "Расписание ночного света обновлено",
            ));
        })
    };

    {
        let apply_c = Rc::clone(&apply_schedule);
        apply_sched_btn.connect_clicked(move |_| apply_c());
    }
    {
        let apply_c = Rc::clone(&apply_schedule);
        start_entry.connect_activate(move |_| apply_c());
    }
    {
        let apply_c = Rc::clone(&apply_schedule);
        end_entry.connect_activate(move |_| apply_c());
    }

    // Theme listener: re-read Night Light config asynchronously when theme changes
    {
        let card_w = card.downgrade();
        let refs_theme = refs;
        let syncing_theme = Rc::clone(&syncing);
        crate::theme::add_theme_listener(move || {
            if card_w.upgrade().is_none() {
                return false;
            }
            let refs_bg = refs_theme.clone();
            let syncing_bg = Rc::clone(&syncing_theme);
            glib::MainContext::default().spawn_local(async move {
                if let Ok(cfg) = gio::spawn_blocking(reload_config_from_disk).await {
                    apply_config_to_ui(&cfg, &refs_bg, &syncing_bg);
                }
            });
            true
        });
    }

    // Clean up pending debounce timers on destroy
    {
        let night_cleanup = Rc::clone(&night_debounce);
        let day_cleanup = Rc::clone(&day_debounce);
        card.connect_destroy(move |_| {
            if let Some(id) = night_cleanup.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = day_cleanup.borrow_mut().take() {
                id.remove();
            }
        });
    }

    card
}
