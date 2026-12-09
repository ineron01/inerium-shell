#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation};
use inerium_i18n::tr;
use inerium_tools::desktop::control_center::{ControlCenterConfig, DEFAULT_TILES_ORDER};

use super::{ControlCenterMsg, ControlCenterState};
use crate::hw;

static WIFI_TOGGLE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct FlagGuard(&'static AtomicBool);

impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct TilesWidgets {
    pub root: gtk4::Box,
    pub row1_box: gtk4::Box,
    pub row2_box: gtk4::Box,
    pub wifi_tile: gtk4::Box,
    pub wifi_sub_lbl: Label,
    pub bt_tile: gtk4::Box,
    pub bt_sub_lbl: Label,
    pub dnd_tile: gtk4::Box,
    pub dnd_sub_lbl: Label,
    pub mic_tile: gtk4::Box,
    pub mic_ico_lbl: Label,
    pub mic_sub_lbl: Label,
    pub last_layout: RefCell<Vec<&'static str>>,
}

/// Returns visible quick-tile IDs in `cfg.tiles_order` (falling back to `DEFAULT_TILES_ORDER`).
pub fn ordered_visible_tiles(cfg: &ControlCenterConfig, has_bluetooth: bool) -> Vec<&'static str> {
    let mut out = Vec::with_capacity(DEFAULT_TILES_ORDER.len());
    let source: Vec<&str> = if cfg.tiles_order.is_empty() {
        DEFAULT_TILES_ORDER.to_vec()
    } else {
        cfg.tiles_order.iter().map(String::as_str).collect()
    };
    for raw in source {
        let id = match raw {
            "wifi" if cfg.show_wifi => Some("wifi"),
            "bluetooth" if cfg.show_bluetooth && has_bluetooth => Some("bluetooth"),
            "dnd" if cfg.show_dnd => Some("dnd"),
            "mic" if cfg.show_mic => Some("mic"),
            _ => None,
        };
        if let Some(id) = id
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

pub fn get_wifi_sub(wifi_on: bool) -> String {
    if wifi_on {
        if hw::is_hotspot_active() {
            tr("Hotspot", "Точка доступа").to_string()
        } else if let Some(ref ssid) = hw::get_active_wifi_ssid() {
            ssid.clone()
        } else {
            tr("Enabled", "Включен").to_string()
        }
    } else {
        tr("Disabled", "Выключен").to_string()
    }
}

fn build_tile_content(
    ico: &str,
    title: &str,
) -> (gtk4::Box, Label, Label) {
    let content = gtk4::Box::new(Orientation::Horizontal, 9);

    let ico_lbl = Label::new(Some(ico));
    ico_lbl.add_css_class("cc-tile-ico");
    ico_lbl.set_xalign(0.5);
    content.append(&ico_lbl);

    let text_box = gtk4::Box::new(Orientation::Vertical, 1);
    text_box.set_valign(Align::Center);

    let title_lbl = Label::new(Some(title));
    title_lbl.add_css_class("cc-tile-title");
    title_lbl.set_xalign(0.0);
    text_box.append(&title_lbl);

    let sub_lbl = Label::new(None);
    sub_lbl.add_css_class("cc-tile-sub");
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(EllipsizeMode::End);
    sub_lbl.set_max_width_chars(14);
    text_box.append(&sub_lbl);

    content.append(&text_box);
    (content, ico_lbl, sub_lbl)
}

pub fn build_tiles(
    state: &ControlCenterState,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> TilesWidgets {
    let root = gtk4::Box::new(Orientation::Vertical, 8);

    // Row 1: Wi-Fi & Bluetooth
    let row1_box = gtk4::Box::new(Orientation::Horizontal, 8);
    row1_box.set_homogeneous(true);

    // Tile 1: Wi-Fi
    let wifi_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    wifi_tile.add_css_class("cc-tile");

    let wifi_main = Button::new();
    wifi_main.add_css_class("cc-tile-main");
    wifi_main.set_hexpand(true);
    let (wifi_content, _, wifi_sub_lbl) = build_tile_content("󰤨", "Wi-Fi");
    wifi_main.set_child(Some(&wifi_content));
    {
        let tx_w = tx.clone();
        wifi_main.connect_clicked(move |_| {
            let _ = tx_w.try_send(ControlCenterMsg::ToggleWifi);
        });
    }
    wifi_tile.append(&wifi_main);

    let wifi_more = Button::with_label("›");
    wifi_more.add_css_class("cc-tile-more");
    wifi_more.set_tooltip_text(Some(tr("Details", "Подробнее")));
    {
        let tx_wn = tx.clone();
        wifi_more.connect_clicked(move |_| {
            let _ = tx_wn.try_send(ControlCenterMsg::NavNetwork);
        });
    }
    wifi_tile.append(&wifi_more);

    // Tile 2: Bluetooth
    let bt_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    bt_tile.add_css_class("cc-tile");
    bt_tile.add_css_class("blue");

    let bt_main = Button::new();
    bt_main.add_css_class("cc-tile-main");
    bt_main.set_hexpand(true);
    let (bt_content, _, bt_sub_lbl) = build_tile_content("󰂯", "Bluetooth");
    bt_main.set_child(Some(&bt_content));
    {
        let tx_b = tx.clone();
        bt_main.connect_clicked(move |_| {
            let _ = tx_b.try_send(ControlCenterMsg::ToggleBt);
        });
    }
    bt_tile.append(&bt_main);

    let bt_more = Button::with_label("›");
    bt_more.add_css_class("cc-tile-more");
    bt_more.set_tooltip_text(Some(tr("Details", "Подробнее")));
    {
        let tx_bn = tx.clone();
        bt_more.connect_clicked(move |_| {
            let _ = tx_bn.try_send(ControlCenterMsg::NavBluetooth);
        });
    }
    bt_tile.append(&bt_more);

    root.append(&row1_box);

    // Row 2: DND & Mic
    let row2_box = gtk4::Box::new(Orientation::Horizontal, 8);
    row2_box.set_homogeneous(true);

    // Tile 3: DND
    let dnd_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    dnd_tile.add_css_class("cc-tile");
    dnd_tile.add_css_class("amber");

    let dnd_main = Button::new();
    dnd_main.add_css_class("cc-tile-main");
    dnd_main.set_hexpand(true);
    let (dnd_content, _, dnd_sub_lbl) =
        build_tile_content("󰂛", tr("Do Not Disturb", "Не беспокоить"));
    dnd_main.set_child(Some(&dnd_content));
    {
        let tx_d = tx.clone();
        dnd_main.connect_clicked(move |_| {
            let _ = tx_d.try_send(ControlCenterMsg::ToggleDnd);
        });
    }
    dnd_tile.append(&dnd_main);

    // Tile 4: Mic
    let mic_tile = gtk4::Box::new(Orientation::Horizontal, 0);
    mic_tile.add_css_class("cc-tile");
    mic_tile.add_css_class("red");

    let mic_main = Button::new();
    mic_main.add_css_class("cc-tile-main");
    mic_main.set_hexpand(true);
    let (mic_content, mic_ico_lbl, mic_sub_lbl) =
        build_tile_content("󰍬", tr("Microphone", "Микрофон"));
    mic_main.set_child(Some(&mic_content));
    {
        let tx_m = tx.clone();
        mic_main.connect_clicked(move |_| {
            let _ = tx_m.try_send(ControlCenterMsg::ToggleMic);
        });
    }
    mic_tile.append(&mic_main);

    root.append(&row2_box);

    let widgets = TilesWidgets {
        root,
        row1_box,
        row2_box,
        wifi_tile,
        wifi_sub_lbl,
        bt_tile,
        bt_sub_lbl,
        dnd_tile,
        dnd_sub_lbl,
        mic_tile,
        mic_ico_lbl,
        mic_sub_lbl,
        last_layout: RefCell::new(Vec::new()),
    };
    sync_tiles(&widgets, state);
    widgets
}

fn detach_from_parent(widget: &gtk4::Box) {
    if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk4::Box>().ok()) {
        parent.remove(widget);
    }
}

pub fn sync_tiles(widgets: &TilesWidgets, state: &ControlCenterState) {
    let visible = ordered_visible_tiles(&state.cfg, state.has_bluetooth);
    let layout_changed = *widgets.last_layout.borrow() != visible;

    if layout_changed {
        detach_from_parent(&widgets.wifi_tile);
        detach_from_parent(&widgets.bt_tile);
        detach_from_parent(&widgets.dnd_tile);
        detach_from_parent(&widgets.mic_tile);

        for (idx, &id) in visible.iter().enumerate() {
            let tile = match id {
                "wifi" => &widgets.wifi_tile,
                "bluetooth" => &widgets.bt_tile,
                "dnd" => &widgets.dnd_tile,
                "mic" => &widgets.mic_tile,
                _ => continue,
            };
            if idx < 2 {
                widgets.row1_box.append(tile);
            } else {
                widgets.row2_box.append(tile);
            }
        }
        *widgets.last_layout.borrow_mut() = visible.clone();
    }

    let visible_count = visible.len();
    let wifi_vis = state.cfg.show_wifi;
    let bt_vis = state.cfg.show_bluetooth && state.has_bluetooth;
    let dnd_vis = state.cfg.show_dnd;
    let mic_vis = state.cfg.show_mic;

    widgets.wifi_tile.set_visible(wifi_vis);
    widgets.wifi_tile.set_css_classes(if state.is_wifi {
        &["cc-tile", "on"]
    } else {
        &["cc-tile"]
    });
    widgets.wifi_sub_lbl.set_label(&state.wifi_sub);

    widgets.bt_tile.set_visible(bt_vis);
    widgets.bt_tile.set_css_classes(if state.is_bt {
        &["cc-tile", "blue", "on"]
    } else {
        &["cc-tile", "blue"]
    });
    widgets.bt_sub_lbl.set_label(if state.is_bt {
        tr("Active", "Активен")
    } else {
        tr("Disabled", "Выключен")
    });

    widgets.dnd_tile.set_visible(dnd_vis);
    widgets.dnd_tile.set_css_classes(if state.is_dnd {
        &["cc-tile", "amber", "on"]
    } else {
        &["cc-tile", "amber"]
    });
    widgets.dnd_sub_lbl.set_label(if state.is_dnd {
        tr("Notifications hidden", "Уведомления скрыты")
    } else {
        tr("Off", "Выключено")
    });

    widgets.mic_tile.set_visible(mic_vis);
    widgets.mic_tile.set_css_classes(if state.is_mic_muted {
        &["cc-tile", "red", "on"]
    } else {
        &["cc-tile", "red"]
    });
    widgets
        .mic_ico_lbl
        .set_label(if state.is_mic_muted { "󰍭" } else { "󰍬" });
    widgets.mic_sub_lbl.set_label(if state.is_mic_muted {
        tr("Muted", "Выключен")
    } else {
        tr("Active", "Включен")
    });

    widgets.row1_box.set_visible(visible_count > 0);
    widgets.row2_box.set_visible(visible_count > 2);
    widgets.root.set_visible(visible_count > 0);
}

pub fn handle_tiles_msg(
    state: &mut ControlCenterState,
    msg: &ControlCenterMsg,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> bool {
    match msg {
        ControlCenterMsg::ToggleWifi => {
            if WIFI_TOGGLE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                return true;
            }
            state.is_wifi = !state.is_wifi;
            let target_wifi = state.is_wifi;
            state.wifi_sub = if target_wifi {
                tr("Enabled", "Включен").to_string()
            } else {
                tr("Disabled", "Выключен").to_string()
            };
            let s = tx.clone();
            std::thread::spawn(move || {
                let _guard = FlagGuard(&WIFI_TOGGLE_IN_FLIGHT);
                hw::set_wifi_enabled_sync(target_wifi);
                if target_wifi {
                    let _ = hw::wait_for_wifi_ready(std::time::Duration::from_secs(2));
                }
                let actual_wifi = hw::is_wifi_enabled();
                let sub = get_wifi_sub(actual_wifi);
                super::update_cached_wifi(actual_wifi, sub.clone());
                let _ = s.send_blocking(ControlCenterMsg::WifiToggled(actual_wifi, sub));
            });
            true
        }
        ControlCenterMsg::ToggleBt => {
            state.is_bt = !state.is_bt;
            super::update_cached_bt(state.is_bt);
            hw::toggle_bluetooth(state.is_bt);
            true
        }
        ControlCenterMsg::ToggleDnd => {
            state.is_dnd = !state.is_dnd;
            super::update_cached_dnd(state.is_dnd);
            hw::toggle_dnd();
            true
        }
        ControlCenterMsg::ToggleMic => {
            state.is_mic_muted = !state.is_mic_muted;
            super::update_cached_mic_muted(state.is_mic_muted);
            hw::toggle_mic_mute();
            true
        }
        ControlCenterMsg::NavNetwork => {
            (state.nav_cb)("network");
            true
        }
        ControlCenterMsg::NavBluetooth => {
            (state.nav_cb)("bluetooth");
            true
        }
        ControlCenterMsg::NavAudio => {
            (state.nav_cb)("audio");
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_visible_tiles_respects_order_and_hardware_visibility() {
        let cfg = ControlCenterConfig {
            tiles_order: vec![
                "mic".to_string(),
                "bluetooth".to_string(),
                "dnd".to_string(),
                "wifi".to_string(),
            ],
            show_dnd: false,
            ..ControlCenterConfig::default()
        };

        assert_eq!(ordered_visible_tiles(&cfg, true), vec!["mic", "bluetooth", "wifi"]);
        assert_eq!(ordered_visible_tiles(&cfg, false), vec!["mic", "wifi"]);
    }
}
