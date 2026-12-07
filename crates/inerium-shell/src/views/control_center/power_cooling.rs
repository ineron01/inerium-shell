#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use gtk4::prelude::*;
use gtk4::{Button, Label, Orientation};
use inerium_i18n::tr;

use super::{ControlCenterMsg, ControlCenterState};
use crate::hw;

pub struct PowerCoolingWidgets {
    pub root: gtk4::Box,
    pub power_label: Label,
    pub ppd_seg: gtk4::Box,
    pub eco_btn: Button,
    pub bal_btn: Button,
    pub turbo_btn: Button,
    pub fan_lbl: Label,
    pub chips_row: gtk4::Box,
    pub cb_chip: Button,
    pub bat_chip: Button,
}

pub fn compute_fan_string(is_cb: bool) -> String {
    let (cpu_rpm, gpu_rpm, cpu_pct, gpu_pct) = hw::get_fan_telemetry();
    let c_pct = cpu_pct.unwrap_or(0);
    let g_pct = gpu_pct.unwrap_or(0);

    if is_cb {
        match (cpu_rpm, gpu_rpm) {
            (Some(cr), Some(gr)) if cr > 0 && gr > 0 => {
                format!("󰈐 Cooler Boost: CPU {} RPM  ·  GPU {} RPM", cr, gr)
            }
            _ => tr(
                "󰈐 Cooler Boost: maximum speed (100%)",
                "󰈐 Cooler Boost: максимальные обороты (100%)",
            )
            .to_string(),
        }
    } else {
        let mut parts = Vec::new();
        if let Some(cr) = cpu_rpm {
            if cr > 0 {
                if cpu_pct.is_some() {
                    parts.push(format!("CPU {}% ({} RPM)", c_pct, cr));
                } else {
                    parts.push(format!("Fan 1: {} RPM", cr));
                }
            } else if cpu_pct.is_some() {
                parts.push(format!("CPU {}%", c_pct));
            }
        } else if cpu_pct.is_some() {
            parts.push(format!("CPU {}%", c_pct));
        }

        if let Some(gr) = gpu_rpm {
            if gr > 0 {
                if gpu_pct.is_some() {
                    parts.push(format!("GPU {}% ({} RPM)", g_pct, gr));
                } else {
                    parts.push(format!("Fan 2: {} RPM", gr));
                }
            } else if gpu_pct.is_some() {
                parts.push(format!("GPU {}%", g_pct));
            }
        } else if gpu_pct.is_some() {
            parts.push(format!("GPU {}%", g_pct));
        }

        if parts.is_empty() {
            tr("󰈨  Fans: active", "󰈨  Кулеры: активный режим").to_string()
        } else {
            format!("󰈨  {}: {}", tr("Fans", "Кулеры"), parts.join(" · "))
        }
    }
}

pub fn build_power_cooling(
    state: &ControlCenterState,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> PowerCoolingWidgets {
    let root = gtk4::Box::new(Orientation::Vertical, 8);

    let power_label = Label::new(None);
    power_label.add_css_class("cc-label");
    power_label.set_xalign(0.0);
    root.append(&power_label);

    // Power Profiles Segment Bar
    let ppd_seg = gtk4::Box::new(Orientation::Horizontal, 2);
    ppd_seg.add_css_class("cc-seg");
    ppd_seg.set_homogeneous(true);

    let eco_btn = Button::with_label(&format!("󰌪  {}", tr("Eco", "Эконом")));
    {
        let tx_e = tx.clone();
        eco_btn.connect_clicked(move |_| {
            let _ = tx_e.try_send(ControlCenterMsg::SetProfile("power-saver".to_string()));
        });
    }
    ppd_seg.append(&eco_btn);

    let bal_btn = Button::with_label(&format!("󰾅  {}", tr("Balance", "Баланс")));
    {
        let tx_b = tx.clone();
        bal_btn.connect_clicked(move |_| {
            let _ = tx_b.try_send(ControlCenterMsg::SetProfile("balanced".to_string()));
        });
    }
    ppd_seg.append(&bal_btn);

    let turbo_btn = Button::with_label(&format!("󰓅  {}", tr("Turbo", "Турбо")));
    {
        let tx_t = tx.clone();
        turbo_btn.connect_clicked(move |_| {
            let _ = tx_t.try_send(ControlCenterMsg::SetProfile("performance".to_string()));
        });
    }
    ppd_seg.append(&turbo_btn);

    root.append(&ppd_seg);

    // Fan Telemetry Label
    let fan_lbl = Label::new(None);
    fan_lbl.add_css_class("cc-meta");
    fan_lbl.set_xalign(0.5);
    fan_lbl.set_margin_top(2);
    fan_lbl.set_margin_bottom(2);
    root.append(&fan_lbl);

    // Cooler Boost & Battery Threshold Chips
    let chips_row = gtk4::Box::new(Orientation::Horizontal, 8);
    chips_row.set_homogeneous(true);

    let cb_chip = Button::new();
    {
        let tx_c = tx.clone();
        cb_chip.connect_clicked(move |_| {
            let _ = tx_c.try_send(ControlCenterMsg::ToggleCoolerBoost);
        });
    }
    chips_row.append(&cb_chip);

    let bat_chip = Button::new();
    {
        let tx_bt = tx.clone();
        bat_chip.connect_clicked(move |_| {
            let _ = tx_bt.try_send(ControlCenterMsg::ToggleBatteryThreshold);
        });
    }
    chips_row.append(&bat_chip);

    root.append(&chips_row);

    let widgets = PowerCoolingWidgets {
        root,
        power_label,
        ppd_seg,
        eco_btn,
        bal_btn,
        turbo_btn,
        fan_lbl,
        chips_row,
        cb_chip,
        bat_chip,
    };
    sync_power_cooling(&widgets, state);
    widgets
}

pub fn sync_power_cooling(widgets: &PowerCoolingWidgets, state: &ControlCenterState) {
    let ppd_vis = state.cfg.show_power_profiles && state.has_ppd;
    let fan_vis = state.cfg.show_fan_telemetry && state.has_fan_telem;
    let cb_vis = state.cfg.show_cooler_boost && state.has_ec;
    let bat_vis = state.cfg.show_battery_limit && state.has_bat_thresh;
    let chips_vis = cb_vis || bat_vis;
    let any_vis = ppd_vis || fan_vis || chips_vis;

    widgets.root.set_visible(any_vis);
    widgets.power_label.set_visible(any_vis);
    widgets
        .power_label
        .set_label(if fan_vis || cb_vis {
            tr("POWER & COOLING", "ПИТАНИЕ И ОХЛАЖДЕНИЕ")
        } else {
            tr("POWER", "ПИТАНИЕ")
        });

    widgets.ppd_seg.set_visible(ppd_vis);
    widgets.eco_btn.set_css_classes(
        if state.current_profile == "power-saver" {
            &["eco", "active"]
        } else {
            &["eco"]
        },
    );
    widgets
        .bal_btn
        .set_css_classes(if state.current_profile == "balanced" {
            &["active"]
        } else {
            &[]
        });
    widgets.turbo_btn.set_css_classes(
        if state.current_profile == "performance" {
            &["turbo", "active"]
        } else {
            &["turbo"]
        },
    );

    widgets.fan_lbl.set_visible(fan_vis);
    widgets.fan_lbl.set_label(&state.fan_str);

    widgets.chips_row.set_visible(chips_vis);
    widgets.cb_chip.set_visible(cb_vis);
    widgets.cb_chip.set_css_classes(if state.cooler_boost {
        &["cc-chip", "red", "on"]
    } else {
        &["cc-chip", "red"]
    });
    widgets.cb_chip.set_label(&format!(
        "󰈐  {}: {}",
        tr("Cooler Boost", "Cooler Boost"),
        if state.cooler_boost {
            tr("on", "вкл")
        } else {
            tr("off", "выкл")
        }
    ));

    widgets.bat_chip.set_visible(bat_vis);
    widgets
        .bat_chip
        .set_css_classes(if state.battery_threshold < 100 {
            &["cc-chip", "on"]
        } else {
            &["cc-chip"]
        });
    widgets
        .bat_chip
        .set_label(&if state.battery_threshold < 100 {
            format!(
                "󱈑  {}: {}%",
                tr("Battery Limit", "Лимит заряда"),
                state.battery_threshold
            )
        } else {
            format!("󱈑  {}", tr("Charge to 100%", "Заряд до 100%"))
        });
}

pub fn handle_power_cooling_msg(state: &mut ControlCenterState, msg: &ControlCenterMsg) -> bool {
    match msg {
        ControlCenterMsg::SetProfile(profile) => {
            state.current_profile = profile.clone();
            super::update_cached_profile(profile);
            hw::set_power_profile(profile);
            true
        }
        ControlCenterMsg::RefreshFanTelemetry => {
            if state.has_ec && (state.cfg.show_cooler_boost || state.cfg.show_fan_telemetry) {
                state.cooler_boost = hw::get_cooler_boost();
            }
            if state.has_fan_telem && state.cfg.show_fan_telemetry {
                state.fan_str = compute_fan_string(state.cooler_boost);
            }
            true
        }
        ControlCenterMsg::ToggleCoolerBoost => {
            state.cooler_boost = !state.cooler_boost;
            hw::set_cooler_boost(state.cooler_boost);
            state.cooler_boost = hw::get_cooler_boost();
            if state.has_fan_telem && state.cfg.show_fan_telemetry {
                state.fan_str = compute_fan_string(state.cooler_boost);
            }
            true
        }
        ControlCenterMsg::ToggleBatteryThreshold => {
            let next = if state.battery_threshold < 100 {
                100
            } else {
                80
            };
            hw::set_battery_threshold(next);
            state.battery_threshold = hw::get_battery_threshold();
            true
        }
        _ => false,
    }
}
