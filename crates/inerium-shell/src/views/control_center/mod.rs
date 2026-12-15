#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod header;
pub mod power_cooling;
pub mod sliders;
pub mod tiles;

pub use header::get_theme_info;
pub use power_cooling::compute_fan_string;
pub use tiles::get_wifi_sub;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Orientation, PolicyType};
use inerium_i18n::tr;
use inerium_tools::desktop::control_center::{
    ControlCenterConfig, load_control_center_config, pack_tile_rows,
};
use inerium_tools::notifications::NotifyStatus;

use crate::hw;

#[derive(Clone, Default)]
struct CliStateSnapshot {
    has_ppd: bool,
    current_profile: String,
    is_wifi: bool,
    wifi_sub: String,
    has_bluetooth: bool,
    is_bt: bool,
    notify_status: NotifyStatus,
    is_mic_muted: bool,
    is_idle_active: bool,
    volume: u32,
    volume_muted: bool,
}

static LAST_CLI_STATE: Mutex<Option<CliStateSnapshot>> = Mutex::new(None);
static WARMUP_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

fn query_cli_state_snapshot() -> CliStateSnapshot {
    let has_ppd = hw::has_power_profiles();
    let current_profile = if has_ppd {
        hw::get_power_profile()
    } else {
        String::new()
    };
    let is_wifi = hw::is_wifi_enabled();
    let wifi_sub = get_wifi_sub(is_wifi);
    let has_bluetooth = hw::has_bluetooth();
    let is_bt = if has_bluetooth {
        hw::is_bluetooth_enabled()
    } else {
        false
    };
    let notify_status = inerium_tools::notifications::get_status().unwrap_or_else(|_| NotifyStatus {
        dnd: hw::is_dnd_active(),
        ..NotifyStatus::default()
    });
    let is_mic_muted = hw::is_mic_muted();
    let is_idle_active = hw::is_hypridle_active();
    let (volume, volume_muted) = hw::get_sink_volume_state().unwrap_or((75, false));

    CliStateSnapshot {
        has_ppd,
        current_profile,
        is_wifi,
        wifi_sub,
        has_bluetooth,
        is_bt,
        notify_status,
        is_mic_muted,
        is_idle_active,
        volume,
        volume_muted,
    }
}

pub fn warmup_cli_state() {
    if WARMUP_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    std::thread::spawn(|| {
        let snap = query_cli_state_snapshot();
        {
            let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
            *g = Some(snap);
        }
        WARMUP_IN_FLIGHT.store(false, Ordering::Release);
    });
}

pub(super) fn update_cached_bt(is_bt: bool) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.is_bt = is_bt;
    }
}

pub(super) fn update_cached_wifi(is_wifi: bool, wifi_sub: String) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.is_wifi = is_wifi;
        snap.wifi_sub = wifi_sub;
    }
}

pub(super) fn update_cached_dnd(is_dnd: bool) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.notify_status.dnd = is_dnd;
    }
}

pub(super) fn update_cached_mic_muted(is_mic_muted: bool) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.is_mic_muted = is_mic_muted;
    }
}

pub(super) fn update_cached_idle_active(is_idle_active: bool) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.is_idle_active = is_idle_active;
    }
}

pub(super) fn update_cached_volume(volume: u32) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.volume = volume;
    }
}

pub(super) fn update_cached_volume_muted(volume_muted: bool) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.volume_muted = volume_muted;
    }
}

pub(super) fn update_cached_profile(profile: &str) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.current_profile = profile.to_string();
    }
}

pub struct ControlCenterState {
    pub cfg: ControlCenterConfig,
    pub hostname: String,
    pub battery_line: String,
    pub uptime_line: String,
    pub updates: hw::SystemUpdates,
    pub has_updates_tool: bool,
    pub quick_share_available: bool,
    pub upgrade_helper_name: &'static str,
    pub is_updating_check: bool,

    // Toggles
    pub is_wifi: bool,
    pub wifi_sub: String,
    pub has_bluetooth: bool,
    pub is_bt: bool,
    pub is_dnd: bool,
    pub notify_status: NotifyStatus,
    pub is_mic_muted: bool,
    pub is_idle_active: bool,
    pub is_dark_theme: bool,
    pub theme_name: String,
    pub theme_author: String,

    // Sliders
    pub volume: u32,
    pub volume_muted: bool,
    pub has_backlight: bool,
    pub laptop_brightness: u32,
    pub has_external_monitor: bool,
    pub ddc_brightness: u32,

    // Night Light
    pub night_light_enabled: bool,
    pub night_light_temp: u32,
    pub night_light_schedule: bool,
    pub night_light_schedule_str: String,

    // Power & Cooling
    pub has_ppd: bool,
    pub current_profile: String,
    pub has_fan_telem: bool,
    pub fan_str: String,
    pub has_ec: bool,
    pub cooler_boost: bool,
    pub has_bat_thresh: bool,
    pub battery_threshold: u32,

    pub syncing_ui: Rc<Cell<bool>>,
    pub nav_cb: Box<dyn Fn(&str) + 'static>,
    pub close_cb: Box<dyn Fn() + 'static>,
}

#[derive(Debug)]
pub enum ControlCenterMsg {
    CliStateLoaded {
        has_ppd: bool,
        current_profile: String,
        initial_wifi: bool,
        is_wifi: bool,
        wifi_sub: String,
        has_bluetooth: bool,
        initial_bt: bool,
        is_bt: bool,
        initial_dnd: bool,
        notify_status: NotifyStatus,
        initial_mic_muted: bool,
        is_mic_muted: bool,
        initial_idle_active: bool,
        is_idle_active: bool,
        initial_volume: u32,
        initial_volume_muted: bool,
        volume: u32,
        volume_muted: bool,
    },
    // Header
    CheckUpdates,
    UpdatesChecked(hw::SystemUpdates),
    LaunchUpdateTerminal,
    ToggleHypridle,
    ToggleTheme,
    ThemeUpdated {
        is_dark: bool,
        name: String,
        author: String,
    },
    LockScreen,
    PowerMenu,
    OpenQuickShare,
    OpenSettings,

    // Quick Tiles
    ToggleWifi,
    WifiToggled(bool, String),
    ToggleBt,
    ToggleDnd,
    ToggleMic,
    NavNetwork,
    NavBluetooth,
    NavAudio,
    NavNotifications,

    // Sliders
    ToggleVolumeMute,
    SetVolume(u32),
    SetLaptopBrightness(u32),
    SetDdcBrightness(u32),
    DdcUpdated(u32),
    SetNightLightEnabled(bool),
    NightLightStateUpdated(hw::night_light::NightLightConfig),
    NavNightLight,

    // Power & Cooling
    SetProfile(String),
    RefreshFanTelemetry,
    ToggleCoolerBoost,
    ToggleBatteryThreshold,
}

#[allow(clippy::too_many_arguments)]
fn compute_control_center_height(
    cfg: &ControlCenterConfig,
    has_bluetooth: bool,
    has_backlight: bool,
    has_external_monitor: bool,
    has_ppd: bool,
    has_fan_telem: bool,
    has_ec: bool,
    has_bat_thresh: bool,
) -> i32 {
    let mut h = 98;

    let visible_tiles = tiles::ordered_visible_tiles(cfg, has_bluetooth);
    let tile_rows = pack_tile_rows(&visible_tiles, |id| cfg.tile_span(id)).len() as i32;
    h += tile_rows * 64;

    let slider_count = [
        cfg.show_volume,
        cfg.show_brightness && has_backlight,
        cfg.show_ddc && has_external_monitor,
        cfg.show_night_light,
    ]
    .into_iter()
    .filter(|&v| v)
    .count() as i32;
    if slider_count > 0 {
        h += 24 + 38 * slider_count;
    }

    let ppd_vis = cfg.show_power_profiles && has_ppd;
    let fan_vis = cfg.show_fan_telemetry && has_fan_telem;
    let chips_vis = (cfg.show_cooler_boost && has_ec) || (cfg.show_battery_limit && has_bat_thresh);

    if ppd_vis || fan_vis || chips_vis {
        h += 30;
    }
    if ppd_vis {
        h += 46;
    }
    if fan_vis {
        h += 28;
    }
    if chips_vis {
        h += 40;
    }

    h
}

pub fn build_control_center<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, async_channel::Sender<ControlCenterMsg>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let cfg = load_control_center_config().normalized();

    let hostname = hw::get_hostname();
    let battery_line = hw::get_battery_line();
    let uptime_line = hw::get_uptime_line();
    let has_updates_tool = inerium_tools::tools::updates::has_arch_update_tools();
    let quick_share_available = inerium_tools::desktop::detect_quick_share_client().is_some();
    let upgrade_helper_name = inerium_tools::tools::updates::detect_upgrade_helper()
        .map(|h| h.label())
        .unwrap_or("pacman");
    let updates = if has_updates_tool {
        hw::get_updates_info()
    } else {
        hw::SystemUpdates::default()
    };

    let (is_dark_theme, theme_name, theme_author) = get_theme_info();

    let has_bluetooth = hw::has_bluetooth();
    let has_backlight = hw::has_backlight();
    let laptop_brightness = if has_backlight {
        hw::get_laptop_brightness()
    } else {
        100
    };
    let has_external_monitor = hw::has_external_monitor();
    let ddc_brightness = if has_external_monitor {
        hw::get_cached_ddc_brightness()
    } else {
        0
    };

    let (
        cached_has_ppd,
        current_profile,
        is_wifi,
        wifi_sub,
        is_bt,
        notify_status,
        is_mic_muted,
        is_idle_active,
        volume,
        volume_muted,
    ) = {
        let guard = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref snap) = *guard {
            (
                Some(snap.has_ppd),
                snap.current_profile.clone(),
                snap.is_wifi,
                snap.wifi_sub.clone(),
                snap.is_bt,
                snap.notify_status.clone(),
                snap.is_mic_muted,
                snap.is_idle_active,
                snap.volume,
                snap.volume_muted,
            )
        } else {
            (
                None,
                String::new(),
                false,
                tr("Disabled", "Выключен").to_string(),
                false,
                NotifyStatus::default(),
                false,
                true,
                75,
                false,
            )
        }
    };
    let is_dnd = notify_status.dnd;

    let has_ppd = cached_has_ppd
        .unwrap_or_else(|| std::path::Path::new("/usr/bin/powerprofilesctl").is_file());
    let has_fan_telem = hw::has_fan_telemetry();
    let has_ec = hw::has_msi_ec();
    let cooler_boost = if has_ec { hw::get_cooler_boost() } else { false };
    let fan_str = if has_fan_telem {
        compute_fan_string(cooler_boost)
    } else {
        String::new()
    };

    let has_bat_thresh = hw::has_battery_threshold();
    let battery_threshold = if has_bat_thresh {
        hw::get_battery_threshold()
    } else {
        100
    };

    let req_h = compute_control_center_height(
        &cfg,
        has_bluetooth,
        has_backlight,
        has_external_monitor,
        has_ppd,
        has_fan_telem,
        has_ec,
        has_bat_thresh,
    );

    let nl_cfg = hw::night_light::load_config();
    let (tx, rx) = async_channel::unbounded::<ControlCenterMsg>();

    let mut state = ControlCenterState {
        cfg,
        hostname,
        battery_line,
        uptime_line,
        updates,
        has_updates_tool,
        quick_share_available,
        upgrade_helper_name,
        is_updating_check: false,

        is_wifi,
        wifi_sub,
        has_bluetooth,
        is_bt,
        is_dnd,
        notify_status,
        is_mic_muted,
        is_idle_active,
        is_dark_theme,
        theme_name,
        theme_author,

        volume,
        volume_muted,
        has_backlight,
        laptop_brightness,
        has_external_monitor,
        ddc_brightness,

        night_light_enabled: nl_cfg.enabled,
        night_light_temp: nl_cfg.temperature,
        night_light_schedule: nl_cfg.schedule_enabled,
        night_light_schedule_str: format!(
            "{:02}:{:02}–{:02}:{:02}",
            nl_cfg.start_hour, nl_cfg.start_minute, nl_cfg.end_hour, nl_cfg.end_minute
        ),

        has_ppd,
        current_profile,
        has_fan_telem,
        fan_str,
        has_ec,
        cooler_boost,
        has_bat_thresh,
        battery_threshold,

        syncing_ui: Rc::new(Cell::new(false)),
        nav_cb: Box::new(nav_cb),
        close_cb: Box::new(close_cb),
    };

    // Build UI hierarchy
    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.add_css_class("cc");
    root.set_size_request(384, -1);

    let header_widgets = header::build_header(&state, &tx);
    root.append(&header_widgets.root);

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_hscrollbar_policy(PolicyType::Never);
    scrolled.set_vscrollbar_policy(PolicyType::External);
    scrolled.set_overlay_scrolling(false);
    scrolled.set_propagate_natural_width(true);
    scrolled.set_vexpand(true);
    scrolled.set_hexpand(true);

    let body_box = gtk4::Box::new(Orientation::Vertical, 8);
    body_box.set_vexpand(true);
    body_box.set_hexpand(true);

    let tiles_widgets = tiles::build_tiles(&state, &tx);
    let sliders_widgets = sliders::build_sliders(&state, &tx);
    let power_widgets = power_cooling::build_power_cooling(&state, &tx);

    let mut added_tiles = false;
    let mut added_sliders = false;
    let mut added_power = false;
    for section in &state.cfg.sections_order {
        match section.as_str() {
            "tiles" if !added_tiles => {
                body_box.append(&tiles_widgets.root);
                added_tiles = true;
            }
            "sliders" if !added_sliders => {
                body_box.append(&sliders_widgets.root);
                added_sliders = true;
            }
            "power" if !added_power => {
                body_box.append(&power_widgets.root);
                added_power = true;
            }
            _ => {}
        }
    }

    scrolled.set_child(Some(&body_box));
    root.append(&scrolled);

    // Trigger asynchronous DDC hardware refresh if external monitor exists and DDC slider is enabled
    if state.cfg.show_ddc && state.has_external_monitor {
        hw::refresh_ddc_brightness_async();
    }

    // Background CLI state refresh
    {
        let tx_cli = tx.clone();
        std::thread::spawn(move || {
            let snap = query_cli_state_snapshot();
            {
                let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
                *g = Some(snap.clone());
            }

            let _ = tx_cli.send_blocking(ControlCenterMsg::CliStateLoaded {
                has_ppd: snap.has_ppd,
                current_profile: snap.current_profile,
                initial_wifi: is_wifi,
                is_wifi: snap.is_wifi,
                wifi_sub: snap.wifi_sub,
                has_bluetooth: snap.has_bluetooth,
                initial_bt: is_bt,
                is_bt: snap.is_bt,
                initial_dnd: is_dnd,
                notify_status: snap.notify_status,
                initial_mic_muted: is_mic_muted,
                is_mic_muted: snap.is_mic_muted,
                initial_idle_active: is_idle_active,
                is_idle_active: snap.is_idle_active,
                initial_volume: volume,
                initial_volume_muted: volume_muted,
                volume: snap.volume,
                volume_muted: snap.volume_muted,
            });
        });
    }

    // Fan telemetry 1-second timer while root widget is alive
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let need_fan_timer = (state.has_fan_telem && state.cfg.show_fan_telemetry)
        || (state.has_ec && state.cfg.show_cooler_boost);
    if need_fan_timer {
        let root_weak = root.downgrade();
        let tx_timer = tx.clone();
        let timer_id_cb = Rc::clone(&timer_id);
        let source_id = glib::timeout_add_local(Duration::from_millis(1000), move || {
            let Some(r) = root_weak.upgrade() else {
                timer_id_cb.borrow_mut().take();
                return glib::ControlFlow::Break;
            };
            if r.is_mapped()
                && let Err(async_channel::TrySendError::Closed(_)) =
                    tx_timer.try_send(ControlCenterMsg::RefreshFanTelemetry)
            {
                timer_id_cb.borrow_mut().take();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *timer_id.borrow_mut() = Some(source_id);
    }

    // Event loop on GTK main thread
    {
        let tx_loop = tx.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    ControlCenterMsg::CliStateLoaded {
                        has_ppd,
                        current_profile,
                        initial_wifi,
                        is_wifi,
                        wifi_sub,
                        has_bluetooth,
                        initial_bt,
                        is_bt,
                        initial_dnd,
                        notify_status,
                        initial_mic_muted,
                        is_mic_muted,
                        initial_idle_active,
                        is_idle_active,
                        initial_volume,
                        initial_volume_muted,
                        volume,
                        volume_muted,
                    } => {
                        state.has_ppd = has_ppd;
                        state.current_profile = current_profile;
                        state.has_bluetooth = has_bluetooth;
                        if state.is_wifi == initial_wifi {
                            state.is_wifi = is_wifi;
                            state.wifi_sub = wifi_sub;
                        }
                        if state.is_bt == initial_bt {
                            state.is_bt = is_bt;
                        }
                        if state.is_dnd == initial_dnd {
                            state.is_dnd = notify_status.dnd;
                        }
                        state.notify_status = NotifyStatus {
                            dnd: state.is_dnd,
                            ..notify_status
                        };
                        if state.is_mic_muted == initial_mic_muted {
                            state.is_mic_muted = is_mic_muted;
                        }
                        if state.is_idle_active == initial_idle_active {
                            state.is_idle_active = is_idle_active;
                        }
                        if state.volume == initial_volume {
                            state.volume = volume;
                        }
                        if state.volume_muted == initial_volume_muted {
                            state.volume_muted = volume_muted;
                        }
                    }
                    ControlCenterMsg::WifiToggled(actual_wifi, sub) => {
                        state.is_wifi = actual_wifi;
                        state.wifi_sub = sub.clone();
                        let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(ref mut snap) = *g {
                            snap.is_wifi = actual_wifi;
                            snap.wifi_sub = sub;
                        }
                    }
                    ControlCenterMsg::NightLightStateUpdated(cfg) => {
                        state.night_light_enabled = cfg.enabled;
                        state.night_light_temp = cfg.temperature;
                        state.night_light_schedule = cfg.schedule_enabled;
                        state.night_light_schedule_str = format!(
                            "{:02}:{:02}–{:02}:{:02}",
                            cfg.start_hour, cfg.start_minute, cfg.end_hour, cfg.end_minute
                        );
                    }
                    other => {
                        let _ = header::handle_header_msg(&mut state, &other, &tx_loop)
                            || tiles::handle_tiles_msg(&mut state, &other, &tx_loop)
                            || sliders::handle_sliders_msg(&mut state, &other)
                            || power_cooling::handle_power_cooling_msg(&mut state, &other);
                    }
                }

                header::sync_header(&header_widgets, &state);
                tiles::sync_tiles(&tiles_widgets, &state);
                sliders::sync_sliders(&sliders_widgets, &state);
                power_cooling::sync_power_cooling(&power_widgets, &state);
            }
        });
    }

    // Clean up timer and close channel on widget destroy
    let tx_ret = tx.clone();
    root.connect_destroy(move |_| {
        if let Some(id) = timer_id.borrow_mut().take() {
            id.remove();
        }
        tx.close();
    });

    (root, 384, req_h, tx_ret)
}

#[cfg(test)]
mod tests {
    use inerium_tools::desktop::control_center::ControlCenterConfig;

    use super::compute_control_center_height;

    #[test]
    fn height_bare_desktop() {
        let cfg = ControlCenterConfig::default();
        assert_eq!(
            compute_control_center_height(&cfg, false, false, false, false, false, false, false),
            326
        );
    }

    #[test]
    fn height_standard_laptop() {
        let cfg = ControlCenterConfig::default();
        assert_eq!(
            compute_control_center_height(&cfg, true, true, false, true, false, false, false),
            440
        );
    }

    #[test]
    fn height_full_msi_laptop() {
        let cfg = ControlCenterConfig::default();
        assert_eq!(
            compute_control_center_height(&cfg, true, true, true, true, true, true, true),
            546
        );
    }

    #[test]
    fn height_hide_one_tile_row() {
        let cfg_no_row1 = ControlCenterConfig {
            show_wifi: false,
            show_bluetooth: false,
            ..ControlCenterConfig::default()
        };
        assert_eq!(
            compute_control_center_height(
                &cfg_no_row1,
                true,
                false,
                false,
                false,
                false,
                false,
                false
            ),
            326 - 64
        );

        let cfg_no_row2 = ControlCenterConfig {
            show_dnd: false,
            show_mic: false,
            ..ControlCenterConfig::default()
        };
        assert_eq!(
            compute_control_center_height(
                &cfg_no_row2,
                true,
                false,
                false,
                false,
                false,
                false,
                false
            ),
            326 - 64
        );
    }

    #[test]
    fn height_hide_wifi_with_and_without_bt() {
        let cfg = ControlCenterConfig {
            show_wifi: false,
            ..ControlCenterConfig::default()
        };
        // BT present -> row1 stays visible
        assert_eq!(
            compute_control_center_height(&cfg, true, false, false, false, false, false, false),
            326
        );
        // BT absent -> 2 visible tiles (dnd + mic) -> 1 row
        assert_eq!(
            compute_control_center_height(&cfg, false, false, false, false, false, false, false),
            326 - 64
        );
    }

    #[test]
    fn height_packs_two_tiles_from_different_default_rows_into_one_row() {
        let cfg = ControlCenterConfig {
            show_bluetooth: false,
            show_mic: false,
            ..ControlCenterConfig::default()
        };
        assert_eq!(
            compute_control_center_height(&cfg, true, false, false, false, false, false, false),
            326 - 64
        );
    }

    #[test]
    fn height_hide_all_sliders() {
        let cfg = ControlCenterConfig {
            show_volume: false,
            show_brightness: false,
            show_ddc: false,
            show_night_light: false,
            ..ControlCenterConfig::default()
        };
        // bare desktop (326) minus sliders card (24 + 38*2 = 100)
        assert_eq!(
            compute_control_center_height(&cfg, false, true, true, false, false, false, false),
            226
        );
    }

    #[test]
    fn height_hide_partial_sliders() {
        let cfg = ControlCenterConfig {
            show_volume: false,
            ..ControlCenterConfig::default()
        };
        // bare desktop with 1 visible slider (night light): 98 + 64 + 64 + (24 + 38) = 288
        assert_eq!(
            compute_control_center_height(&cfg, false, false, false, false, false, false, false),
            288
        );
    }

    #[test]
    fn height_power_header_visible_when_only_ec() {
        let cfg = ControlCenterConfig::default();
        // bare desktop (326) + power header (30) + chips row (40)
        assert_eq!(
            compute_control_center_height(&cfg, false, false, false, false, false, true, false),
            326 + 30 + 40
        );
    }

    #[test]
    fn height_all_body_disabled() {
        let cfg = ControlCenterConfig {
            show_wifi: false,
            show_bluetooth: false,
            show_dnd: false,
            show_mic: false,
            show_volume: false,
            show_brightness: false,
            show_ddc: false,
            show_night_light: false,
            show_power_profiles: false,
            show_fan_telemetry: false,
            show_cooler_boost: false,
            show_battery_limit: false,
            ..ControlCenterConfig::default()
        };
        assert_eq!(
            compute_control_center_height(&cfg, true, true, true, true, true, true, true),
            98
        );
    }

    #[test]
    fn height_accounts_for_2x_tile_spans_and_extra_builtin_tiles() {
        let mut cfg = ControlCenterConfig::default();
        cfg.set_tile_span("wifi", 2);
        // [wifi(2x)], [bluetooth(1x), dnd(1x)], [mic(1x)] -> 3 rows instead of 2
        assert_eq!(
            compute_control_center_height(&cfg, true, false, false, false, false, false, false),
            326 + 64
        );

        let mut cfg_extra = ControlCenterConfig {
            tiles_order: vec![
                "wifi".to_string(),
                "bluetooth".to_string(),
                "dnd".to_string(),
                "mic".to_string(),
                "notifications".to_string(),
                "theme".to_string(),
            ],
            ..ControlCenterConfig::default()
        };
        // 6 x 1x tiles -> 3 rows
        assert_eq!(
            compute_control_center_height(
                &cfg_extra, true, false, false, false, false, false, false
            ),
            326 + 64
        );

        cfg_extra.set_tile_span("notifications", 2);
        // [wifi, bluetooth], [dnd, mic], [notifications(2x)], [theme] -> 4 rows
        assert_eq!(
            compute_control_center_height(
                &cfg_extra, true, false, false, false, false, false, false
            ),
            326 + 128
        );
    }
}
