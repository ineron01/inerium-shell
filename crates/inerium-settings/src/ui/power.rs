use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Box, Button, DropDown, Label, Orientation, PolicyType, ScrolledWindow, StringList, Switch,
};

use crate::i18n::{Lang, tr};
use crate::model::{
    IdleConfig, SetupPaths, detect_battery_charge_threshold, parse_hypridle_conf,
    set_battery_charge_threshold,
};
use crate::system::{apply_hypridle, reset_power_overrides};
use crate::ui::StatusCallback;
use crate::ui::interface::input_overrides::make_switch_row;

pub const IDLE_PRESETS: &[(&str, &str, u32, u32, u32)] = &[
    ("5 min (3m dim / 5m lock / 8m off)", "5 мин (3м экран / 5м блок / 8м выкл)", 180, 300, 480),
    ("10 min (5m dim / 10m lock / 15m off)", "10 мин (5м экран / 10м блок / 15м выкл)", 300, 600, 900),
    ("15 min (10m dim / 15m lock / 20m off)", "15 мин (10м экран / 15м блок / 20м выкл)", 600, 900, 1200),
    ("Never (disabled)", "Никогда (отключить автоблокировку)", 0, 0, 0),
];

/// Build the Power & Idle settings card with local Save & Apply and Reset actions.
pub fn build_power_card(
    paths: &SetupPaths,
    status_cb: &StatusCallback,
    lang: Lang,
) -> (Box, Rc<dyn Fn() -> Result<(), String>>) {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let title_box = Box::new(Orientation::Vertical, 2);
    let title = Label::new(Some(tr(lang, "Power & Idle", "Питание и автоблокировка")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title_box.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Saved to ~/.config/hypr/hypridle_local.conf",
        "Сохраняется в ~/.config/hypr/hypridle_local.conf",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    title_box.append(&sub);
    card.append(&title_box);

    let saved_idle = std::fs::read_to_string(paths.hypridle_local_conf_path())
        .or_else(|_| std::fs::read_to_string(paths.hypr_dir().join("hypridle.conf")))
        .map(|s| parse_hypridle_conf(&s))
        .unwrap_or_default();

    // --- Section: Screen & Power ---
    let pwr_section = Box::new(Orientation::Vertical, 6);
    pwr_section.add_css_class("setup-subcard");

    let pwr_sec_title = Label::new(Some(tr(lang, "Screen & Power", "Экран и электропитание")));
    pwr_sec_title.add_css_class("card-meta");
    pwr_sec_title.set_xalign(0.0);
    pwr_section.append(&pwr_sec_title);

    // Autolock row
    let idle_row = Box::new(Orientation::Horizontal, 12);
    let idle_lbl = Label::new(Some(tr(
        lang,
        "Screen lock timeout (hypridle):",
        "Тайм-аут автоблокировки экрана:",
    )));
    idle_lbl.add_css_class("card-meta");
    idle_row.append(&idle_lbl);

    let idle_dirty = Rc::new(Cell::new(false));
    let bat_dirty = Rc::new(Cell::new(false));

    let mut idle_options: Vec<(String, IdleConfig)> = Vec::new();
    let is_custom = saved_idle.enabled
        && !IDLE_PRESETS[..3].iter().any(|&(_, _, d, l, dp)| {
            d == saved_idle.dim_secs && l == saved_idle.lock_secs && dp == saved_idle.dpms_secs
        });

    if is_custom {
        let label = format!(
            "{} ({}s / {}s / {}s)",
            tr(lang, "Current", "Текущий"),
            saved_idle.dim_secs,
            saved_idle.lock_secs,
            saved_idle.dpms_secs
        );
        idle_options.push((label, saved_idle.clone()));
    }

    for &(en, ru, d, l, dp) in IDLE_PRESETS {
        let label = tr(lang, en, ru).to_string();
        let cfg = IdleConfig {
            enabled: d > 0 || l > 0 || dp > 0,
            dim_secs: d,
            lock_secs: l,
            dpms_secs: dp,
        };
        idle_options.push((label, cfg));
    }

    let idle_labels: Vec<&str> = idle_options.iter().map(|(l, _)| l.as_str()).collect();
    let idle_dd = DropDown::new(Some(StringList::new(&idle_labels)), gtk4::Expression::NONE);
    idle_dd.add_css_class("setup-dropdown");
    idle_dd.set_hexpand(true);

    let idle_idx = if is_custom {
        0
    } else if !saved_idle.enabled {
        idle_options.len().saturating_sub(1)
    } else {
        idle_options
            .iter()
            .position(|(_, c)| {
                c.enabled
                    && c.dim_secs == saved_idle.dim_secs
                    && c.lock_secs == saved_idle.lock_secs
                    && c.dpms_secs == saved_idle.dpms_secs
            })
            .unwrap_or(1)
    };
    idle_dd.set_selected(idle_idx as u32);

    {
        let idle_dirty = idle_dirty.clone();
        idle_dd.connect_selected_notify(move |_| {
            idle_dirty.set(true);
        });
    }

    let idle_options = Rc::new(idle_options);
    idle_row.append(&idle_dd);
    pwr_section.append(&idle_row);

    // Battery threshold row (if supported)
    let bat_supported = detect_battery_charge_threshold();
    let sw_bat_limit: Option<Switch> = if let Some((_, current_th)) = bat_supported {
        let sw = make_switch_row(
            &pwr_section,
            tr(
                lang,
                "Battery charge limit 80% (Preserves battery lifespan on AC)",
                "Лимит заряда батареи 80% (Продлевает срок службы аккумулятора)",
            ),
            current_th <= 85,
        );
        {
            let bat_dirty_c = bat_dirty.clone();
            sw.connect_state_set(move |_, _| {
                bat_dirty_c.set(true);
                gtk4::glib::Propagation::Proceed
            });
        }
        Some(sw)
    } else {
        None
    };

    card.append(&pwr_section);

    // Action buttons
    let actions = Box::new(Orientation::Horizontal, 8);
    let save_btn = Button::with_label(tr(lang, "󰄬 Save & Apply", "󰄬 Сохранить и применить"));
    save_btn.add_css_class("btn-primary");
    actions.append(&save_btn);

    let reset_btn = Button::with_label(tr(lang, "Reset power settings", "Сбросить питание"));
    reset_btn.add_css_class("btn-danger");
    actions.append(&reset_btn);
    card.append(&actions);

    let apply_power = {
        let paths = paths.clone();
        let idle_dd = idle_dd.clone();
        let idle_dirty = idle_dirty.clone();
        let idle_options = idle_options.clone();
        let sw_bat_limit = sw_bat_limit.clone();
        let bat_dirty = bat_dirty.clone();

        Rc::new(move |only_dirty: bool| -> Result<(), String> {
            if (!only_dirty || bat_dirty.get())
                && let Some(ref sw_bat) = sw_bat_limit
            {
                let target_th = if sw_bat.is_active() { 80 } else { 100 };
                set_battery_charge_threshold(target_th)?;
                bat_dirty.set(false);
            }

            if !only_dirty || idle_dirty.get() {
                let idx = idle_dd.selected() as usize;
                if let Some((_, idle_cfg)) = idle_options.get(idx) {
                    apply_hypridle(&paths, idle_cfg)?;
                    idle_dirty.set(false);
                }
            }
            Ok(())
        })
    };

    // Global / autostart save_fn: saves only dirty fields
    let save_fn: Rc<dyn Fn() -> Result<(), String>> = {
        let apply_power = apply_power.clone();
        Rc::new(move || apply_power(true))
    };

    // Local Save & Apply button: saves current values unconditionally
    {
        let apply_power = apply_power.clone();
        let status_cb = status_cb.clone();
        save_btn.connect_clicked(move |_| match apply_power(false) {
            Ok(()) => status_cb.ok(tr(
                lang,
                "Power & idle settings saved and applied",
                "Настройки питания и автоблокировки сохранены и применены",
            )),
            Err(e) => status_cb.error(&e),
        });
    }

    // Local Reset button
    {
        let paths = paths.clone();
        let status_cb = status_cb.clone();
        let idle_dd = idle_dd.clone();
        let idle_dirty = idle_dirty.clone();
        let bat_dirty = bat_dirty.clone();
        let idle_options = idle_options.clone();
        let sw_bat_limit = sw_bat_limit.clone();

        reset_btn.connect_clicked(move |_| match reset_power_overrides(&paths) {
            Ok(()) => {
                let def_idle_idx = idle_options
                    .iter()
                    .position(|(_, c)| c.enabled && c.dim_secs == 300 && c.lock_secs == 600)
                    .unwrap_or(1);
                idle_dd.set_selected(def_idle_idx as u32);
                idle_dirty.set(false);

                let mut bat_err = None;
                if let Some(ref sw_bat) = sw_bat_limit {
                    match set_battery_charge_threshold(80) {
                        Ok(()) => sw_bat.set_active(true),
                        Err(e) => bat_err = Some(e),
                    }
                }
                bat_dirty.set(false);

                if let Some(e) = bat_err {
                    status_cb.warn(&e);
                } else {
                    status_cb.ok(tr(
                        lang,
                        "Power settings reset to defaults",
                        "Настройки питания сброшены на значения по умолчанию",
                    ));
                }
            }
            Err(e) => status_cb.error(&e),
        });
    }

    (card, save_fn)
}

/// Build the standalone Power tab for the 6-section sidebar layout.
#[allow(dead_code)] // Used in 6-section sidebar (step 1A.4b)
pub fn build_power_tab(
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

    let (card, save_fn) = build_power_card(&paths, &status_cb, lang);
    root.append(&card);

    scroll.set_child(Some(&root));
    (scroll, save_fn)
}
