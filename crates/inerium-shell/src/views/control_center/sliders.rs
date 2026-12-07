#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation, Scale, Switch};
use inerium_i18n::tr;

use super::{ControlCenterMsg, ControlCenterState};
use crate::hw;

pub struct SlidersWidgets {
    pub root: gtk4::Box,
    pub vol_row: gtk4::Box,
    pub vol_mute_btn: Button,
    pub vol_sc: Scale,
    pub vol_pct_lbl: Label,
    pub laptop_br_row: gtk4::Box,
    pub br_sc: Scale,
    pub br_pct_lbl: Label,
    pub ext_br_row: gtk4::Box,
    pub ext_sc: Scale,
    pub ext_pct_lbl: Label,
    pub nl_row: gtk4::Box,
    pub nl_ico_btn: Button,
    pub nl_meta_lbl: Label,
    pub nl_switch: Switch,
}

pub fn build_sliders(
    state: &ControlCenterState,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> SlidersWidgets {
    let root = gtk4::Box::new(Orientation::Vertical, 4);
    root.add_css_class("cc-card");

    // Volume Slider
    let vol_row = gtk4::Box::new(Orientation::Horizontal, 6);

    let vol_mute_btn = Button::new();
    vol_mute_btn.add_css_class("cc-slider-ico");
    vol_mute_btn.set_tooltip_text(Some("Mute"));
    {
        let tx_m = tx.clone();
        vol_mute_btn.connect_clicked(move |_| {
            let _ = tx_m.try_send(ControlCenterMsg::ToggleVolumeMute);
        });
    }
    vol_row.append(&vol_mute_btn);

    let vol_sc = Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 1.0);
    vol_sc.add_css_class("cc-scale");
    vol_sc.set_hexpand(true);
    {
        let tx_v = tx.clone();
        let syncing = Rc::clone(&state.syncing_ui);
        vol_sc.connect_value_changed(move |sc| {
            if syncing.get() {
                return;
            }
            let _ = tx_v.try_send(ControlCenterMsg::SetVolume(sc.value().round() as u32));
        });
    }
    vol_row.append(&vol_sc);

    let vol_pct_lbl = Label::new(None);
    vol_pct_lbl.add_css_class("cc-pct");
    vol_pct_lbl.set_xalign(1.0);
    vol_row.append(&vol_pct_lbl);

    let vol_nav_btn = Button::with_label("›");
    vol_nav_btn.add_css_class("cc-slider-ico");
    vol_nav_btn.set_tooltip_text(Some(tr("Audio Devices", "Аудиоустройства")));
    {
        let tx_a = tx.clone();
        vol_nav_btn.connect_clicked(move |_| {
            let _ = tx_a.try_send(ControlCenterMsg::NavAudio);
        });
    }
    vol_row.append(&vol_nav_btn);
    root.append(&vol_row);

    // Laptop Brightness Slider
    let laptop_br_row = gtk4::Box::new(Orientation::Horizontal, 6);

    let br_ico_btn = Button::with_label("󰖨");
    br_ico_btn.add_css_class("cc-slider-ico");
    br_ico_btn.set_tooltip_text(Some(tr(
        "Laptop display brightness",
        "Яркость экрана ноутбука",
    )));
    laptop_br_row.append(&br_ico_btn);

    let br_sc = Scale::with_range(Orientation::Horizontal, 5.0, 100.0, 1.0);
    br_sc.add_css_class("cc-scale");
    br_sc.set_hexpand(true);
    {
        let tx_b = tx.clone();
        let syncing = Rc::clone(&state.syncing_ui);
        br_sc.connect_value_changed(move |sc| {
            if syncing.get() {
                return;
            }
            let _ = tx_b.try_send(ControlCenterMsg::SetLaptopBrightness(
                sc.value().round() as u32,
            ));
        });
    }
    laptop_br_row.append(&br_sc);

    let br_pct_lbl = Label::new(None);
    br_pct_lbl.add_css_class("cc-pct");
    br_pct_lbl.set_xalign(1.0);
    laptop_br_row.append(&br_pct_lbl);

    let br_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    br_spacer.set_size_request(28, 28);
    laptop_br_row.append(&br_spacer);
    root.append(&laptop_br_row);

    // External DDC Brightness Slider
    let ext_br_row = gtk4::Box::new(Orientation::Horizontal, 6);

    let ext_ico_btn = Button::with_label("󰍹");
    ext_ico_btn.add_css_class("cc-slider-ico");
    ext_ico_btn.set_tooltip_text(Some(tr(
        "External monitor brightness (DDC)",
        "Яркость внешнего монитора (DDC)",
    )));
    ext_br_row.append(&ext_ico_btn);

    let ext_sc = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    ext_sc.add_css_class("cc-scale");
    ext_sc.add_css_class("amber");
    ext_sc.set_hexpand(true);
    {
        let tx_e = tx.clone();
        let syncing = Rc::clone(&state.syncing_ui);
        ext_sc.connect_value_changed(move |sc| {
            if syncing.get() {
                return;
            }
            let _ = tx_e.try_send(ControlCenterMsg::SetDdcBrightness(
                sc.value().round() as u32,
            ));
        });
    }
    ext_br_row.append(&ext_sc);

    let ext_pct_lbl = Label::new(None);
    ext_pct_lbl.add_css_class("cc-pct");
    ext_pct_lbl.set_xalign(1.0);
    ext_br_row.append(&ext_pct_lbl);

    let ext_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    ext_spacer.set_size_request(28, 28);
    ext_br_row.append(&ext_spacer);
    root.append(&ext_br_row);

    // Night Light Compact Row
    let nl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    nl_row.set_margin_top(2);

    let nl_ico_btn = Button::new();
    nl_ico_btn.add_css_class("cc-slider-ico");
    nl_ico_btn.set_tooltip_text(Some(tr("Night Light", "Ночной свет")));
    {
        let tx_n = tx.clone();
        nl_ico_btn.connect_clicked(move |_| {
            let _ = tx_n.try_send(ControlCenterMsg::NavNightLight);
        });
    }
    nl_row.append(&nl_ico_btn);

    let nl_title_lbl = Label::new(Some(tr("Night Light", "Ночной свет")));
    nl_title_lbl.add_css_class("cc-tile-title");
    nl_title_lbl.set_xalign(0.0);
    nl_row.append(&nl_title_lbl);

    let nl_meta_lbl = Label::new(None);
    nl_meta_lbl.add_css_class("cc-meta");
    nl_meta_lbl.set_xalign(0.0);
    nl_meta_lbl.set_hexpand(true);
    nl_row.append(&nl_meta_lbl);

    let nl_switch = Switch::new();
    nl_switch.set_valign(Align::Center);
    {
        let tx_s = tx.clone();
        let syncing = Rc::clone(&state.syncing_ui);
        nl_switch.connect_state_set(move |_, active| {
            if syncing.get() {
                return glib::Propagation::Proceed;
            }
            let _ = tx_s.try_send(ControlCenterMsg::SetNightLightEnabled(active));
            glib::Propagation::Proceed
        });
    }
    nl_row.append(&nl_switch);

    let nl_nav_btn = Button::with_label("›");
    nl_nav_btn.add_css_class("cc-slider-ico");
    nl_nav_btn.set_tooltip_text(Some(tr(
        "Night Light & Color Temperature",
        "Теплота экрана и расписание",
    )));
    {
        let tx_nn = tx.clone();
        nl_nav_btn.connect_clicked(move |_| {
            let _ = tx_nn.try_send(ControlCenterMsg::NavNightLight);
        });
    }
    nl_row.append(&nl_nav_btn);
    root.append(&nl_row);

    let widgets = SlidersWidgets {
        root,
        vol_row,
        vol_mute_btn,
        vol_sc,
        vol_pct_lbl,
        laptop_br_row,
        br_sc,
        br_pct_lbl,
        ext_br_row,
        ext_sc,
        ext_pct_lbl,
        nl_row,
        nl_ico_btn,
        nl_meta_lbl,
        nl_switch,
    };
    sync_sliders(&widgets, state);
    widgets
}

pub fn sync_sliders(widgets: &SlidersWidgets, state: &ControlCenterState) {
    let vol_vis = state.cfg.show_volume;
    let br_vis = state.cfg.show_brightness && state.has_backlight;
    let ddc_vis = state.cfg.show_ddc && state.has_external_monitor;
    let nl_vis = state.cfg.show_night_light;

    widgets.vol_row.set_visible(vol_vis);
    widgets.laptop_br_row.set_visible(br_vis);
    widgets.ext_br_row.set_visible(ddc_vis);
    widgets.nl_row.set_visible(nl_vis);
    widgets
        .root
        .set_visible(vol_vis || br_vis || ddc_vis || nl_vis);

    state.syncing_ui.set(true);
    if widgets.vol_sc.value().round() as u32 != state.volume {
        widgets.vol_sc.set_value(state.volume as f64);
    }
    if widgets.br_sc.value().round() as u32 != state.laptop_brightness {
        widgets.br_sc.set_value(state.laptop_brightness as f64);
    }
    if widgets.ext_sc.value().round() as u32 != state.ddc_brightness {
        widgets.ext_sc.set_value(state.ddc_brightness as f64);
    }
    if widgets.nl_switch.is_active() != state.night_light_enabled {
        widgets.nl_switch.set_active(state.night_light_enabled);
    }
    state.syncing_ui.set(false);

    widgets
        .vol_mute_btn
        .set_label(if state.volume_muted { "󰝟" } else { "󰕾" });
    widgets
        .vol_pct_lbl
        .set_label(&format!("{}%", state.volume));
    widgets
        .br_pct_lbl
        .set_label(&format!("{}%", state.laptop_brightness));
    widgets
        .ext_pct_lbl
        .set_label(&format!("{}%", state.ddc_brightness));

    widgets
        .nl_ico_btn
        .set_label(if state.night_light_enabled {
            "󰖔"
        } else {
            "󰌵"
        });
    widgets
        .nl_meta_lbl
        .set_label(&if state.night_light_enabled {
            format!("{}K", state.night_light_temp)
        } else if state.night_light_schedule {
            state.night_light_schedule_str.clone()
        } else {
            tr("Off", "Выкл").to_string()
        });
}

pub fn handle_sliders_msg(state: &mut ControlCenterState, msg: &ControlCenterMsg) -> bool {
    match msg {
        ControlCenterMsg::ToggleVolumeMute => {
            state.volume_muted = !state.volume_muted;
            super::update_cached_volume_muted(state.volume_muted);
            hw::toggle_volume_mute();
            true
        }
        ControlCenterMsg::SetVolume(val) => {
            if state.volume == *val {
                return true;
            }
            state.volume = *val;
            super::update_cached_volume(state.volume);
            hw::set_volume(*val);
            true
        }
        ControlCenterMsg::SetLaptopBrightness(val) => {
            if state.laptop_brightness == *val {
                return true;
            }
            state.laptop_brightness = *val;
            hw::set_laptop_brightness(*val);
            true
        }
        ControlCenterMsg::SetDdcBrightness(val) => {
            if state.ddc_brightness == *val {
                return true;
            }
            state.ddc_brightness = *val;
            hw::set_ddc_brightness_async(*val);
            true
        }
        ControlCenterMsg::DdcUpdated(val) => {
            state.ddc_brightness = *val;
            true
        }
        ControlCenterMsg::SetNightLightEnabled(enabled) => {
            if state.night_light_enabled == *enabled {
                return true;
            }
            let cfg = hw::night_light::set_enabled(*enabled);
            state.night_light_enabled = cfg.enabled;
            state.night_light_temp = cfg.temperature;
            state.night_light_schedule = cfg.schedule_enabled;
            state.night_light_schedule_str = format!(
                "{:02}:{:02}–{:02}:{:02}",
                cfg.start_hour, cfg.start_minute, cfg.end_hour, cfg.end_minute
            );
            true
        }
        ControlCenterMsg::NavNightLight => {
            (state.close_cb)();
            crate::spawn_inerium_settings(Some("appearance"));
            true
        }
        _ => false,
    }
}
