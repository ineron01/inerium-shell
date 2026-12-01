use std::sync::atomic::{AtomicBool, Ordering};

use inerium_i18n::tr;
use relm4::ComponentSender;

use super::{ControlCenterModel, ControlCenterMsg};
use crate::hw;

static WIFI_TOGGLE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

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

pub fn handle_tiles_msg(
    model: &mut ControlCenterModel,
    msg: &ControlCenterMsg,
    sender: &ComponentSender<ControlCenterModel>,
) -> bool {
    match msg {
        ControlCenterMsg::ToggleWifi => {
            if WIFI_TOGGLE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                return true;
            }
            model.is_wifi = !model.is_wifi;
            let target_wifi = model.is_wifi;
            model.wifi_sub = if target_wifi {
                tr("Enabled", "Включен").to_string()
            } else {
                tr("Disabled", "Выключен").to_string()
            };
            let s = sender.clone();
            std::thread::spawn(move || {
                hw::set_wifi_enabled_sync(target_wifi);
                if target_wifi {
                    let _ = hw::wait_for_wifi_ready(std::time::Duration::from_secs(2));
                }
                let actual_wifi = hw::is_wifi_enabled();
                let sub = get_wifi_sub(actual_wifi);
                super::update_cached_wifi(actual_wifi, sub.clone());
                WIFI_TOGGLE_IN_FLIGHT.store(false, Ordering::Release);
                let _ = s.input_sender().send(ControlCenterMsg::WifiToggled(actual_wifi, sub));
            });
            true
        }
        ControlCenterMsg::ToggleBt => {
            model.is_bt = !model.is_bt;
            super::update_cached_bt(model.is_bt);
            hw::toggle_bluetooth(model.is_bt);
            true
        }
        ControlCenterMsg::ToggleDnd => {
            model.is_dnd = !model.is_dnd;
            super::update_cached_dnd(model.is_dnd);
            hw::toggle_dnd();
            true
        }
        ControlCenterMsg::ToggleMic => {
            model.is_mic_muted = !model.is_mic_muted;
            super::update_cached_mic_muted(model.is_mic_muted);
            hw::toggle_mic_mute();
            true
        }
        ControlCenterMsg::NavNetwork => {
            (model.nav_cb)("network");
            true
        }
        ControlCenterMsg::NavBluetooth => {
            (model.nav_cb)("bluetooth");
            true
        }
        ControlCenterMsg::NavAudio => {
            (model.nav_cb)("audio");
            true
        }
        _ => false,
    }
}
