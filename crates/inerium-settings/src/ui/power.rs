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
use std::sync::Arc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, AlertDialog, Box, Button, DropDown, FlowBox, Label, Orientation, PolicyType,
    ScrolledWindow, SelectionMode, StringList, Switch,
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
    sub.set_wrap(true);
    sub.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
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
    let idle_row = Box::new(Orientation::Vertical, 4);
    let idle_lbl = Label::new(Some(tr(
        lang,
        "Screen lock timeout (hypridle):",
        "Тайм-аут автоблокировки экрана:",
    )));
    idle_lbl.add_css_class("card-meta");
    idle_lbl.set_xalign(0.0);
    idle_lbl.set_wrap(true);
    idle_row.append(&idle_lbl);

    let idle_dirty = Rc::new(Cell::new(false));
    let bat_dirty = Rc::new(Cell::new(false));

    let mut idle_options: Vec<(String, IdleConfig)> = Vec::new();
    let is_custom = saved_idle.enabled
        && !IDLE_PRESETS.iter().take(3).any(|&(_, _, d, l, dp)| {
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
    let actions = FlowBox::new();
    actions.set_selection_mode(SelectionMode::None);
    actions.set_min_children_per_line(1);
    actions.set_max_children_per_line(2);
    actions.set_row_spacing(8);
    actions.set_column_spacing(8);
    let save_btn = crate::ui::icon_button("󰄬", tr(lang, "Save & Apply", "Сохранить и применить"));
    save_btn.add_css_class("btn-primary");
    actions.insert(&save_btn, -1);

    let reset_btn = Button::with_label(tr(lang, "Reset power settings", "Сбросить питание"));
    reset_btn.add_css_class("btn-danger");
    actions.insert(&reset_btn, -1);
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

/// Format CPU temperature, fan telemetry, and MSI EC state into a concise status line.
pub fn format_cooling_telemetry(
    cpu_temp: Option<i32>,
    telemetry: (Option<u32>, Option<u32>, Option<u32>, Option<u32>),
    fan_mode: Option<&str>,
    cooler_boost: bool,
    lang: Lang,
) -> String {
    let (cpu_rpm, gpu_rpm, cpu_pct, gpu_pct) = telemetry;
    let has_fans =
        cpu_rpm.is_some() || gpu_rpm.is_some() || cpu_pct.is_some() || gpu_pct.is_some();

    if cpu_temp.is_none() && !has_fans && fan_mode.is_none() {
        return tr(
            lang,
            "No fan or temperature sensors detected",
            "Датчики температуры и кулеров не обнаружены",
        )
        .to_string();
    }

    let mut parts: Vec<String> = Vec::new();

    if let Some(temp) = cpu_temp {
        parts.push(format!("CPU {temp}°C"));
    }

    if has_fans {
        if cpu_pct.is_some() || gpu_pct.is_some() {
            let c_pct = cpu_pct.unwrap_or(0);
            let g_pct = gpu_pct.unwrap_or(0);
            let c_rpm = cpu_rpm.unwrap_or(0);
            let g_rpm = gpu_rpm.unwrap_or(0);
            parts.push(format!(
                "{}: CPU {c_pct}% ({c_rpm} RPM) · GPU {g_pct}% ({g_rpm} RPM)",
                tr(lang, "Fans", "Кулеры")
            ));
        } else {
            let mut fan_parts: Vec<String> = Vec::new();
            if let Some(r1) = cpu_rpm {
                fan_parts.push(format!("Fan 1: {r1} RPM"));
            }
            if let Some(r2) = gpu_rpm {
                fan_parts.push(format!("Fan 2: {r2} RPM"));
            }
            if !fan_parts.is_empty() {
                parts.push(format!(
                    "{}: {}",
                    tr(lang, "Fans", "Кулеры"),
                    fan_parts.join(" · ")
                ));
            }
        }
    }

    if let Some(mode) = fan_mode {
        let boost_suffix = if cooler_boost {
            tr(lang, " · Cooler Boost ON", " · Cooler Boost ВКЛ")
        } else {
            ""
        };
        parts.push(format!("msi-ec: {mode}{boost_suffix}"));
    }

    parts.join("  ·  ")
}

fn set_seg_active(buttons: &[(&'static str, glib::WeakRef<Button>)], active_id: &str) {
    for &(id, ref weak) in buttons {
        if let Some(btn) = weak.upgrade() {
            if id == active_id {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
        }
    }
}

struct HardwareProbeSnapshot {
    has_ppd: bool,
    current_profile: Option<String>,
    gpu_mode: Option<String>,
    cooling: Arc<inerium_hw::CoolingSubsystem>,
    has_msi_ec: bool,
    has_fan_telem: bool,
    telemetry: (Option<u32>, Option<u32>, Option<u32>, Option<u32>),
    cooler_boost: bool,
    fan_mode: Option<String>,
    cpu_temp: Option<i32>,
}

/// Build the standalone Power tab for the 6-section sidebar layout.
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

    // 1. Power Profile Card (power-profiles-daemon + optional msi-ec sync)
    let ppd_card = Box::new(Orientation::Vertical, 10);
    ppd_card.add_css_class("setup-card");
    ppd_card.set_visible(false);

    let ppd_title_box = Box::new(Orientation::Vertical, 2);
    let ppd_title = Label::new(Some(tr(lang, "Power Profile", "Профиль питания")));
    ppd_title.add_css_class("card-title");
    ppd_title.set_xalign(0.0);
    ppd_title_box.append(&ppd_title);

    let ppd_sub = Label::new(Some("power-profiles-daemon"));
    ppd_sub.add_css_class("card-muted");
    ppd_sub.set_xalign(0.0);
    ppd_title_box.append(&ppd_sub);
    ppd_card.append(&ppd_title_box);

    let ppd_seg = Box::new(Orientation::Horizontal, 2);
    ppd_seg.add_css_class("seg-group");
    ppd_seg.set_halign(Align::Start);

    let has_msi_ec_flag = Rc::new(Cell::new(false));
    let mut ppd_btns: Vec<(&'static str, glib::WeakRef<Button>)> = Vec::with_capacity(3);
    let ppd_specs = [
        ("power-saver", tr(lang, " Eco", " Эконом")),
        ("balanced", tr(lang, " Balance", " Баланс")),
        ("performance", tr(lang, " Turbo", " Турбо")),
    ];
    for (id, label) in ppd_specs {
        let btn = Button::with_label(label);
        btn.add_css_class("seg-btn");
        ppd_seg.append(&btn);
        ppd_btns.push((id, btn.downgrade()));
    }
    let ppd_btns = Rc::new(ppd_btns);
    for &(id, ref weak) in ppd_btns.iter() {
        if let Some(btn) = weak.upgrade() {
            let ppd_btns_c = ppd_btns.clone();
            let has_msi_ec_c = has_msi_ec_flag.clone();
            let status_cb_c = status_cb.clone();
            btn.connect_clicked(move |_| {
                set_seg_active(&ppd_btns_c, id);
                inerium_hw::PowerBackend::probe().set_power_profile(id, has_msi_ec_c.get());
                let msg = match lang {
                    Lang::En => format!("Power profile set to {id}"),
                    Lang::Ru => format!("Профиль питания переключён на {id}"),
                };
                status_cb_c.ok(&msg);
            });
        }
    }
    ppd_card.append(&ppd_seg);
    root.append(&ppd_card);

    // 2. Power & Idle Card (hypridle + battery threshold)
    let (power_card, save_fn) = build_power_card(&paths, &status_cb, lang);
    root.append(&power_card);

    // 3. Hybrid GPU Card (envycontrol)
    let gpu_card = Box::new(Orientation::Vertical, 10);
    gpu_card.add_css_class("setup-card");
    gpu_card.set_visible(false);

    let gpu_header = Box::new(Orientation::Horizontal, 8);
    let gpu_title = Label::new(Some(tr(lang, "Hybrid GPU", "Видеокарта (Hybrid GPU)")));
    gpu_title.add_css_class("card-title");
    gpu_title.set_xalign(0.0);
    gpu_title.set_hexpand(true);
    gpu_header.append(&gpu_title);

    let gpu_pill = Label::new(None);
    gpu_pill.add_css_class("pill");
    gpu_pill.add_css_class("pill-ok");
    gpu_pill.set_valign(Align::Center);
    gpu_header.append(&gpu_pill);
    gpu_card.append(&gpu_header);

    let gpu_sub = Label::new(Some(tr(
        lang,
        "Switched via envycontrol; requires a reboot to take effect",
        "Переключается через envycontrol; для применения требуется перезагрузка",
    )));
    gpu_sub.add_css_class("card-muted");
    gpu_sub.set_xalign(0.0);
    gpu_sub.set_wrap(true);
    gpu_card.append(&gpu_sub);

    let gpu_seg = Box::new(Orientation::Horizontal, 2);
    gpu_seg.add_css_class("seg-group");
    gpu_seg.set_halign(Align::Start);

    let current_gpu_mode = Rc::new(RefCell::new(String::new()));
    let gpu_switching = Rc::new(Cell::new(false));
    let mut gpu_btns: Vec<(&'static str, glib::WeakRef<Button>)> = Vec::with_capacity(3);
    for mode in ["integrated", "hybrid", "nvidia"] {
        let btn = Button::with_label(mode);
        btn.add_css_class("seg-btn");
        gpu_seg.append(&btn);
        gpu_btns.push((mode, btn.downgrade()));
    }
    let gpu_btns = Rc::new(gpu_btns);
    for &(target_mode, ref weak) in gpu_btns.iter() {
        if let Some(btn) = weak.upgrade() {
            let gpu_btns_c = gpu_btns.clone();
            let current_mode_c = current_gpu_mode.clone();
            let gpu_switching_c = gpu_switching.clone();
            let gpu_pill_weak = gpu_pill.downgrade();
            let status_cb_c = status_cb.clone();
            btn.connect_clicked(move |clicked_btn| {
                if gpu_switching_c.get() {
                    return;
                }
                if current_mode_c.borrow().as_str() == target_mode {
                    return;
                }

                let parent_win = clicked_btn
                    .root()
                    .and_then(|r| r.downcast::<gtk4::Window>().ok());
                let detail = match lang {
                    Lang::En => format!(
                        "Switch GPU mode to '{target_mode}' via envycontrol?\nA system reboot is required for the change to take effect."
                    ),
                    Lang::Ru => format!(
                        "Переключить режим видеокарты на «{target_mode}» через envycontrol?\nДля вступления изменений в силу потребуется перезагрузка."
                    ),
                };
                let dialog = AlertDialog::builder()
                    .message(tr(lang, "Switch GPU mode?", "Переключить режим видеокарты?"))
                    .detail(detail)
                    .buttons([
                        tr(lang, "Cancel", "Отмена"),
                        tr(lang, "Switch", "Переключить"),
                    ])
                    .cancel_button(0)
                    .default_button(1)
                    .modal(true)
                    .build();

                let gpu_btns_d = gpu_btns_c.clone();
                let current_mode_d = current_mode_c.clone();
                let gpu_switching_d = gpu_switching_c.clone();
                let gpu_pill_d = gpu_pill_weak.clone();
                let status_cb_d = status_cb_c.clone();

                dialog.choose(parent_win.as_ref(), gio::Cancellable::NONE, move |choice| {
                    if choice != Ok(1) || gpu_switching_d.get() {
                        return;
                    }
                    gpu_switching_d.set(true);
                    for (_, w) in gpu_btns_d.iter() {
                        if let Some(b) = w.upgrade() {
                            b.set_sensitive(false);
                        }
                    }
                    status_cb_d.warn(&match lang {
                        Lang::En => format!("Switching GPU mode to {target_mode}..."),
                        Lang::Ru => format!("Переключение видеокарты в режим {target_mode}..."),
                    });

                    glib::MainContext::default().spawn_local(async move {
                        let (ok, refreshed) = gio::spawn_blocking(move || {
                            let ok = inerium_hw::gpu::switch_gpu_mode(target_mode);
                            let refreshed = inerium_hw::gpu::query_gpu_mode();
                            (ok, refreshed)
                        })
                        .await
                        .unwrap_or((false, None));

                        gpu_switching_d.set(false);
                        for (_, w) in gpu_btns_d.iter() {
                            if let Some(b) = w.upgrade() {
                                b.set_sensitive(true);
                            }
                        }

                        if let Some(actual) = refreshed {
                            set_seg_active(&gpu_btns_d, &actual);
                            if let Some(pill) = gpu_pill_d.upgrade() {
                                pill.set_text(&actual);
                            }
                            *current_mode_d.borrow_mut() = actual;
                        }

                        if ok {
                            status_cb_d.ok(&match lang {
                                Lang::En => format!(
                                    "GPU mode switched to {target_mode}. Reboot required."
                                ),
                                Lang::Ru => format!(
                                    "Режим видеокарты переключён на {target_mode}. Требуется перезагрузка."
                                ),
                            });
                        } else {
                            status_cb_d.error(tr(
                                lang,
                                "GPU mode switch failed or authentication was cancelled",
                                "Не удалось переключить режим видеокарты или аутентификация отменена",
                            ));
                        }
                    });
                });
            });
        }
    }
    gpu_card.append(&gpu_seg);
    root.append(&gpu_card);

    // 4. Cooling & Fans Card (hwmon / MSI EC)
    let cooling_card = Box::new(Orientation::Vertical, 10);
    cooling_card.add_css_class("setup-card");
    cooling_card.set_visible(false);

    let cooling_title_box = Box::new(Orientation::Vertical, 2);
    let cooling_title = Label::new(Some(tr(lang, "Cooling & Fans", "Охлаждение и кулеры")));
    cooling_title.add_css_class("card-title");
    cooling_title.set_xalign(0.0);
    cooling_title_box.append(&cooling_title);

    let cooling_sub = Label::new(Some(tr(
        lang,
        "Live hardware telemetry (hwmon / MSI EC)",
        "Живая телеметрия оборудования (hwmon / MSI EC)",
    )));
    cooling_sub.add_css_class("card-muted");
    cooling_sub.set_xalign(0.0);
    cooling_sub.set_wrap(true);
    cooling_title_box.append(&cooling_sub);
    cooling_card.append(&cooling_title_box);

    let telem_box = Box::new(Orientation::Vertical, 6);
    telem_box.add_css_class("setup-subcard");
    let telem_lbl = Label::new(None);
    telem_lbl.add_css_class("card-meta");
    telem_lbl.set_xalign(0.0);
    telem_lbl.set_wrap(true);
    telem_box.append(&telem_lbl);
    cooling_card.append(&telem_box);

    let cb_box = Box::new(Orientation::Vertical, 0);
    cb_box.set_visible(false);
    let sw_cb = make_switch_row(
        &cb_box,
        tr(
            lang,
            "Cooler Boost (Max fan speed)",
            "Cooler Boost (Максимальные обороты)",
        ),
        false,
    );
    cooling_card.append(&cb_box);
    root.append(&cooling_card);

    let cooling_ref: Rc<RefCell<Option<Arc<inerium_hw::CoolingSubsystem>>>> =
        Rc::new(RefCell::new(None));
    let telem_available = Rc::new(Cell::new(false));
    let cb_syncing = Rc::new(Cell::new(false));
    let cb_busy = Rc::new(Cell::new(false));
    let poll_in_flight = Rc::new(Cell::new(false));
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    {
        let cooling_ref_c = cooling_ref.clone();
        let cb_syncing_c = cb_syncing.clone();
        let cb_busy_c = cb_busy.clone();
        let status_cb_c = status_cb.clone();
        sw_cb.connect_state_set(move |sw, target| {
            if cb_syncing_c.get() {
                return glib::Propagation::Proceed;
            }
            if cb_busy_c.get() {
                return glib::Propagation::Stop;
            }
            let Some(cooling_arc) = cooling_ref_c.borrow().clone() else {
                return glib::Propagation::Stop;
            };

            cb_busy_c.set(true);
            sw.set_sensitive(false);
            let sw_weak = sw.downgrade();
            let cb_syncing_done = cb_syncing_c.clone();
            let cb_busy_done = cb_busy_c.clone();
            let status_cb_done = status_cb_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let actual = gio::spawn_blocking(move || {
                    cooling_arc.control.set_cooler_boost(target);
                    cooling_arc.control.get_cooler_boost()
                })
                .await
                .unwrap_or(!target);

                cb_busy_done.set(false);
                if let Some(sw) = sw_weak.upgrade() {
                    sw.set_sensitive(true);
                    cb_syncing_done.set(true);
                    sw.set_active(actual);
                    cb_syncing_done.set(false);
                }

                if actual != target {
                    status_cb_done.error(tr(
                        lang,
                        "Failed to toggle Cooler Boost (check sysfs permissions / wheel group)",
                        "Не удалось переключить Cooler Boost (проверьте права sysfs / группу wheel)",
                    ));
                } else {
                    status_cb_done.ok(if actual {
                        tr(lang, "Cooler Boost enabled", "Cooler Boost включён")
                    } else {
                        tr(lang, "Cooler Boost disabled", "Cooler Boost выключен")
                    });
                }
            });

            glib::Propagation::Proceed
        });
    }

    let trigger_refresh: Rc<dyn Fn()> = {
        let cooling_ref_c = cooling_ref.clone();
        let poll_in_flight_c = poll_in_flight.clone();
        let has_msi_ec_c = has_msi_ec_flag.clone();
        let cb_busy_c = cb_busy.clone();
        let cb_syncing_c = cb_syncing.clone();
        let telem_lbl_weak = telem_lbl.downgrade();
        let sw_cb_weak = sw_cb.downgrade();

        Rc::new(move || {
            if poll_in_flight_c.get() {
                return;
            }
            let Some(cooling_arc) = cooling_ref_c.borrow().clone() else {
                return;
            };
            poll_in_flight_c.set(true);

            let poll_flag = poll_in_flight_c.clone();
            let has_msi_ec_done = has_msi_ec_c.clone();
            let cb_busy_done = cb_busy_c.clone();
            let cb_syncing_done = cb_syncing_c.clone();
            let telem_lbl_done = telem_lbl_weak.clone();
            let sw_cb_done = sw_cb_weak.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let has_msi = cooling_arc.control.has_msi_ec();
                    let telemetry = cooling_arc.get_telemetry();
                    let cooler_boost = cooling_arc.control.get_cooler_boost();
                    let fan_mode = if has_msi {
                        Some(cooling_arc.control.get_fan_mode())
                    } else {
                        None
                    };
                    let cpu_temp = inerium_hw::cooling::read_cpu_temp();
                    (cpu_temp, telemetry, fan_mode, cooler_boost)
                })
                .await;

                poll_flag.set(false);
                if let Ok((cpu_temp, telemetry, fan_mode, cooler_boost)) = res {
                    if let Some(lbl) = telem_lbl_done.upgrade() {
                        lbl.set_text(&format_cooling_telemetry(
                            cpu_temp,
                            telemetry,
                            fan_mode.as_deref(),
                            cooler_boost,
                            lang,
                        ));
                    }
                    if has_msi_ec_done.get()
                        && !cb_busy_done.get()
                        && let Some(sw) = sw_cb_done.upgrade()
                    {
                        cb_syncing_done.set(true);
                        sw.set_active(cooler_boost);
                        cb_syncing_done.set(false);
                    }
                }
            });
        })
    };

    {
        let telem_available_c = telem_available.clone();
        let timer_id_c = timer_id.clone();
        let trigger_c = trigger_refresh.clone();
        let card_weak = cooling_card.downgrade();
        cooling_card.connect_map(move |_| {
            if !telem_available_c.get() {
                return;
            }
            trigger_c();
            if timer_id_c.borrow().is_none() {
                let trigger_tick = trigger_c.clone();
                let card_tick = card_weak.clone();
                let sid = glib::timeout_add_local(Duration::from_millis(1500), move || {
                    if card_tick.upgrade().is_none() {
                        return glib::ControlFlow::Break;
                    }
                    trigger_tick();
                    glib::ControlFlow::Continue
                });
                *timer_id_c.borrow_mut() = Some(sid);
            }
        });
    }

    {
        let timer_id_c = timer_id.clone();
        cooling_card.connect_unmap(move |_| {
            if let Some(id) = timer_id_c.borrow_mut().take() {
                id.remove();
            }
        });
    }

    {
        let timer_id_c = timer_id.clone();
        cooling_card.connect_destroy(move |_| {
            if let Some(id) = timer_id_c.borrow_mut().take() {
                id.remove();
            }
        });
    }

    // Single background probe for all hardware cards
    {
        let ppd_card_weak = ppd_card.downgrade();
        let ppd_sub_weak = ppd_sub.downgrade();
        let ppd_btns_c = ppd_btns.clone();
        let has_msi_ec_c = has_msi_ec_flag.clone();

        let gpu_card_weak = gpu_card.downgrade();
        let gpu_pill_weak = gpu_pill.downgrade();
        let gpu_btns_c = gpu_btns.clone();
        let current_gpu_mode_c = current_gpu_mode.clone();

        let cooling_card_weak = cooling_card.downgrade();
        let telem_lbl_weak = telem_lbl.downgrade();
        let cb_box_weak = cb_box.downgrade();
        let sw_cb_weak = sw_cb.downgrade();
        let cooling_ref_c = cooling_ref.clone();
        let telem_available_c = telem_available.clone();
        let cb_syncing_c = cb_syncing.clone();

        glib::MainContext::default().spawn_local(async move {
            let Ok(snap) = gio::spawn_blocking(move || {
                let power = inerium_hw::PowerBackend::probe();
                let has_ppd = power.has_power_profiles();
                let current_profile = if has_ppd {
                    Some(power.get_power_profile())
                } else {
                    None
                };

                let gpu_mode = inerium_hw::gpu::query_gpu_mode();

                let cooling = Arc::new(inerium_hw::CoolingSubsystem::probe());
                let has_msi_ec = cooling.control.has_msi_ec();
                let has_fan_telem = cooling.has_fan_telemetry();
                let telemetry = cooling.get_telemetry();
                let cooler_boost = cooling.control.get_cooler_boost();
                let fan_mode = if has_msi_ec {
                    Some(cooling.control.get_fan_mode())
                } else {
                    None
                };
                let cpu_temp = inerium_hw::cooling::read_cpu_temp();

                HardwareProbeSnapshot {
                    has_ppd,
                    current_profile,
                    gpu_mode,
                    cooling,
                    has_msi_ec,
                    has_fan_telem,
                    telemetry,
                    cooler_boost,
                    fan_mode,
                    cpu_temp,
                }
            })
            .await
            else {
                return;
            };

            has_msi_ec_c.set(snap.has_msi_ec);

            if snap.has_ppd
                && let Some(card) = ppd_card_weak.upgrade()
            {
                if snap.has_msi_ec
                    && let Some(sub) = ppd_sub_weak.upgrade()
                {
                    sub.set_text(tr(
                        lang,
                        "power-profiles-daemon (synced with msi-ec)",
                        "power-profiles-daemon (синхронизировано с msi-ec)",
                    ));
                }
                if let Some(ref prof) = snap.current_profile {
                    set_seg_active(&ppd_btns_c, prof);
                }
                card.set_visible(true);
            }

            if let Some(ref mode) = snap.gpu_mode
                && let Some(card) = gpu_card_weak.upgrade()
            {
                *current_gpu_mode_c.borrow_mut() = mode.clone();
                set_seg_active(&gpu_btns_c, mode);
                if let Some(pill) = gpu_pill_weak.upgrade() {
                    pill.set_text(mode);
                }
                card.set_visible(true);
            }

            let show_cooling = snap.has_msi_ec || snap.has_fan_telem;
            if show_cooling && let Some(card) = cooling_card_weak.upgrade() {
                *cooling_ref_c.borrow_mut() = Some(snap.cooling);
                telem_available_c.set(true);

                if let Some(lbl) = telem_lbl_weak.upgrade() {
                    lbl.set_text(&format_cooling_telemetry(
                        snap.cpu_temp,
                        snap.telemetry,
                        snap.fan_mode.as_deref(),
                        snap.cooler_boost,
                        lang,
                    ));
                }

                if snap.has_msi_ec {
                    if let Some(sw) = sw_cb_weak.upgrade() {
                        cb_syncing_c.set(true);
                        sw.set_active(snap.cooler_boost);
                        cb_syncing_c.set(false);
                    }
                    if let Some(cb) = cb_box_weak.upgrade() {
                        cb.set_visible(true);
                    }
                }

                card.set_visible(true);
            }
        });
    }

    scroll.set_child(Some(&root));
    (scroll, save_fn)
}

#[cfg(test)]
mod tests {
    use super::format_cooling_telemetry;
    use crate::i18n::Lang;

    #[test]
    fn format_telemetry_msi_ec_with_cooler_boost() {
        let out = format_cooling_telemetry(
            Some(48),
            (Some(2400), Some(1800), Some(45), Some(30)),
            Some("advanced"),
            true,
            Lang::En,
        );
        assert!(out.contains("CPU 48°C"));
        assert!(out.contains("CPU 45% (2400 RPM)"));
        assert!(out.contains("GPU 30% (1800 RPM)"));
        assert!(out.contains("msi-ec: advanced"));
        assert!(out.contains("Cooler Boost ON"));
    }

    #[test]
    fn format_telemetry_plain_hwmon_without_percent() {
        let out = format_cooling_telemetry(
            Some(52),
            (Some(1500), None, None, None),
            None,
            false,
            Lang::En,
        );
        assert!(out.contains("CPU 52°C"));
        assert!(out.contains("Fan 1: 1500 RPM"));
        assert!(!out.contains('%'));
        assert!(!out.contains("msi-ec"));
    }

    #[test]
    fn format_telemetry_no_sensors() {
        let out_en = format_cooling_telemetry(None, (None, None, None, None), None, false, Lang::En);
        assert_eq!(out_en, "No fan or temperature sensors detected");

        let out_ru = format_cooling_telemetry(None, (None, None, None, None), None, false, Lang::Ru);
        assert_eq!(out_ru, "Датчики температуры и кулеров не обнаружены");
    }
}
