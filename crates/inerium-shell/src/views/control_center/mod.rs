pub mod graphics;
pub mod header;
pub mod power_cooling;
pub mod sliders;
pub mod tiles;

pub use header::get_theme_info;
pub use power_cooling::compute_fan_string;
pub use tiles::get_wifi_sub;

use std::cell::RefCell;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Align, Orientation, PolicyType};
use inerium_i18n::{tr, tr_fmt, tr_plural};
use relm4::prelude::*;

use crate::hw;

thread_local! {
    static DDC_SENDER: RefCell<Option<(u64, ComponentSender<ControlCenterModel>)>> = const { RefCell::new(None) };
}
static DDC_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Default)]
struct CliStateSnapshot {
    has_ppd: bool,
    current_profile: String,
    has_envycontrol: bool,
    gpu_mode: String,
    is_wifi: bool,
    wifi_sub: String,
    has_bluetooth: bool,
    is_bt: bool,
    is_dnd: bool,
    is_mic_muted: bool,
    is_idle_active: bool,
    volume: u32,
    volume_muted: bool,
}

static LAST_CLI_STATE: std::sync::Mutex<Option<CliStateSnapshot>> = std::sync::Mutex::new(None);
static WARMUP_IN_FLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn query_cli_state_snapshot() -> CliStateSnapshot {
    let has_ppd = hw::has_power_profiles();
    let current_profile = if has_ppd {
        hw::get_power_profile()
    } else {
        String::new()
    };
    let (has_envycontrol, gpu_mode) = match hw::query_gpu_mode() {
        Some(mode) => (true, mode),
        None => (false, String::new()),
    };
    let is_wifi = hw::is_wifi_enabled();
    let wifi_sub = get_wifi_sub(is_wifi);
    let has_bluetooth = hw::has_bluetooth();
    let is_bt = if has_bluetooth {
        hw::is_bluetooth_enabled()
    } else {
        false
    };
    let is_dnd = hw::is_dnd_active();
    let is_mic_muted = hw::is_mic_muted();
    let is_idle_active = hw::is_hypridle_active();
    let (volume, volume_muted) = hw::get_sink_volume_state().unwrap_or((75, false));

    CliStateSnapshot {
        has_ppd,
        current_profile,
        has_envycontrol,
        gpu_mode,
        is_wifi,
        wifi_sub,
        has_bluetooth,
        is_bt,
        is_dnd,
        is_mic_muted,
        is_idle_active,
        volume,
        volume_muted,
    }
}

pub fn warmup_cli_state() {
    if WARMUP_IN_FLIGHT
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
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
        WARMUP_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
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
        snap.is_dnd = is_dnd;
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

pub fn on_night_light_updated(enabled: bool) {
    DDC_SENDER.with(|s| {
        if let Some((_, ref sender)) = *s.borrow() {
            let _ = sender
                .input_sender()
                .send(ControlCenterMsg::NightLightStateUpdated(enabled));
        }
    });
}

pub(super) fn update_cached_profile(profile: &str) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.current_profile = profile.to_string();
    }
}

pub(super) fn update_last_cli_gpu_mode(mode: &str) {
    let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut snap) = *g {
        snap.gpu_mode = mode.to_string();
        snap.has_envycontrol = true;
    }
}

pub fn on_ddc_updated(val: u32) {
    DDC_SENDER.with(|s| {
        if let Some((_, ref sender)) = *s.borrow() {
            let _ = sender.input_sender().send(ControlCenterMsg::DdcUpdated(val));
        }
    });
}

pub struct ControlCenterModel {
    pub hostname: String,
    pub battery_line: String,
    pub uptime_line: String,
    pub updates: hw::SystemUpdates,
    pub has_updates_tool: bool,
    pub upgrade_helper_name: &'static str,
    pub is_updating_check: bool,

    // Toggles
    pub is_wifi: bool,
    pub wifi_sub: String,
    pub has_bluetooth: bool,
    pub is_bt: bool,
    pub is_dnd: bool,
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

    // Graphics
    pub has_envycontrol: bool,
    pub gpu_mode: String,
    pub gpu_switching: bool,
    pub gpu_status_text: String,
    pub gpu_status_ok: bool,
    pub show_reboot: bool,

    pub nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    pub close_cb: std::boxed::Box<dyn Fn() + 'static>,
    pub instance_gen: u64,
}

#[derive(Debug)]
pub enum ControlCenterMsg {
    CliStateLoaded {
        has_ppd: bool,
        current_profile: String,
        has_envycontrol: bool,
        gpu_mode: String,
        initial_wifi: bool,
        is_wifi: bool,
        wifi_sub: String,
        has_bluetooth: bool,
        initial_bt: bool,
        is_bt: bool,
        initial_dnd: bool,
        is_dnd: bool,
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
    NavAppearance,

    // Quick Tiles
    ToggleWifi,
    WifiToggled(bool, String),
    ToggleBt,
    ToggleDnd,
    ToggleMic,
    NavNetwork,
    NavBluetooth,
    NavAudio,

    // Sliders
    ToggleVolumeMute,
    SetVolume(u32),
    SetLaptopBrightness(u32),
    SetDdcBrightness(u32),
    DdcUpdated(u32),
    SetNightLightEnabled(bool),
    NightLightStateUpdated(bool),
    NavNightLight,

    // Power & Cooling
    SetProfile(String),
    RefreshFanTelemetry,
    ToggleCoolerBoost,
    ToggleBatteryThreshold,

    // GPU
    SwitchGpuMode(&'static str),
    GpuSwitchFinished(bool, &'static str),
    Reboot,
}

pub struct ControlCenterInit {
    pub nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    pub close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

#[relm4::component(pub)]
impl SimpleComponent for ControlCenterModel {
    type Input = ControlCenterMsg;
    type Output = ();
    type Init = ControlCenterInit;

    view! {
        #[root]
        gtk4::Box {
            add_css_class: "cc",
            set_orientation: Orientation::Vertical,
            set_spacing: 10,
            set_size_request: (384, -1),

            // 1. Header (Hostname, battery/uptime/updates, icon buttons)
            gtk4::Box {
                add_css_class: "cc-head",
                set_orientation: Orientation::Horizontal,
                set_spacing: 8,
                set_valign: Align::Center,

                gtk4::Box {
                    set_orientation: Orientation::Vertical,
                    set_spacing: 2,
                    set_hexpand: true,
                    set_valign: Align::Center,

                    gtk4::Label {
                        add_css_class: "cc-host",
                        set_xalign: 0.0,
                        set_label: &model.hostname,
                    },

                    gtk4::Box {
                        set_orientation: Orientation::Horizontal,
                        set_spacing: 8,
                        set_valign: Align::Center,

                        gtk4::Label {
                            add_css_class: "cc-meta-accent",
                            set_xalign: 0.0,
                            #[watch]
                            set_label: &model.battery_line,
                        },

                        gtk4::Label {
                            add_css_class: "cc-meta",
                            set_xalign: 0.0,
                            #[watch]
                            set_label: &model.uptime_line,
                        },

                        #[name = "upd_btn"]
                        gtk4::Button {
                            add_css_class: "cc-meta-btn",
                            set_valign: Align::Center,
                            set_visible: model.has_updates_tool,
                            #[watch]
                            set_css_classes: if model.updates.total > 0 {
                                &["cc-meta-btn", "has-updates"]
                            } else {
                                &["cc-meta-btn"]
                            },
                            #[watch]
                            set_tooltip_text: Some(&{
                                if model.updates.total > 0 {
                                    let pkg_word = tr_plural(
                                        model.updates.total,
                                        "package",
                                        "packages",
                                        "пакет",
                                        "пакета",
                                        "пакетов",
                                    );
                                    let mut tt = tr_fmt!(
                                        "Ready to update: {total} {pkg_word}\n• Repositories: {repo}\n• AUR: {aur}",
                                        "Готово к обновлению: {total} {pkg_word}\n• Репозитории: {repo}\n• AUR: {aur}",
                                        total = model.updates.total,
                                        pkg_word = pkg_word,
                                        repo = model.updates.repo,
                                        aur = model.updates.aur,
                                    );
                                    if !model.updates.sample_packages.is_empty() {
                                        tt.push_str(tr("\n\nPackages:\n  ", "\n\nПакеты:\n  "));
                                        tt.push_str(&model.updates.sample_packages.join(", "));
                                    }
                                    tt.push_str(&tr_fmt!(
                                        "\n\nLMB: Update system ({helper})\nRMB: Recheck",
                                        "\n\nЛКМ: Обновить систему ({helper})\nПКМ: Перепроверить",
                                        helper = model.upgrade_helper_name,
                                    ));
                                    tt
                                } else {
                                    tr_fmt!(
                                        "All packages up to date\nLMB: Update ({helper})\nRMB: Recheck",
                                        "Все пакеты обновлены\nЛКМ: Обновить ({helper})\nПКМ: Перепроверить",
                                        helper = model.upgrade_helper_name,
                                    )
                                }
                            }),

                            gtk4::Label {
                                add_css_class: "cc-meta-btn-lbl",
                                set_xalign: 0.0,
                                #[watch]
                                set_label: &if model.is_updating_check {
                                    "󰑐 ...".to_string()
                                } else {
                                    format!("󰚰  {}", model.updates.total)
                                },
                            },
                        },
                    },
                },

                // Right icon buttons
                gtk4::Box {
                    set_orientation: Orientation::Horizontal,
                    set_spacing: 6,
                    set_valign: Align::Center,

                    #[name = "appearance_btn"]
                    gtk4::Button {
                        add_css_class: "cc-icon-btn",
                        set_valign: Align::Center,
                        set_label: "󰏘",
                        #[watch]
                        set_tooltip_text: Some(&format!(
                            "{}: {} — {}",
                            tr("Appearance", "Оформление"),
                            model.theme_name,
                            tr("LMB: themes & wallpapers, RMB: toggle theme", "ЛКМ: темы и обои, ПКМ: быстрая смена")
                        )),
                        connect_clicked => ControlCenterMsg::NavAppearance,
                    },

                    #[name = "idle_btn"]
                    gtk4::Button {
                        add_css_class: "cc-icon-btn",
                        set_valign: Align::Center,
                        #[watch]
                        set_css_classes: if model.is_idle_active {
                            &["cc-icon-btn"]
                        } else {
                            &["cc-icon-btn", "amber", "on"]
                        },
                        #[watch]
                        set_label: if model.is_idle_active { "󰒳" } else { "󰈈" },
                        #[watch]
                        set_tooltip_text: Some(if model.is_idle_active {
                            tr("Autolock: On", "Автоблокировка: вкл")
                        } else {
                            tr("Autolock: Off", "Автоблокировка: выкл")
                        }),
                        connect_clicked => ControlCenterMsg::ToggleHypridle,
                    },

                    gtk4::Button {
                        add_css_class: "cc-icon-btn",
                        set_valign: Align::Center,
                        set_label: "󰌾",
                        set_tooltip_text: Some(tr("Lock", "Заблокировать")),
                        connect_clicked => ControlCenterMsg::LockScreen,
                    },

                    gtk4::Button {
                        add_css_class: "cc-icon-btn",
                        add_css_class: "danger",
                        set_valign: Align::Center,
                        set_label: "⏻",
                        set_tooltip_text: Some(tr("Power menu", "Меню питания")),
                        connect_clicked => ControlCenterMsg::PowerMenu,
                    },
                },
            },

            // Scrolled Body
            gtk4::ScrolledWindow {
                set_hscrollbar_policy: PolicyType::Never,
                set_vscrollbar_policy: PolicyType::External,
                set_overlay_scrolling: false,
                set_propagate_natural_width: true,
                set_vexpand: true,
                set_hexpand: true,

                gtk4::Box {
                    set_orientation: Orientation::Vertical,
                    set_spacing: 8,
                    set_vexpand: true,
                    set_hexpand: true,

                    // 2. 2x2 Quick Tiles (Two homogeneous rows)
                    gtk4::Box {
                        set_orientation: Orientation::Vertical,
                        set_spacing: 8,

                        // Row 1: Wi-Fi & Bluetooth
                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 8,
                            set_homogeneous: true,

                            // Tile 1: Wi-Fi
                            #[name = "wifi_tile"]
                            gtk4::Box {
                                add_css_class: "cc-tile",
                                set_orientation: Orientation::Horizontal,
                                #[watch]
                                set_css_classes: if model.is_wifi {
                                    &["cc-tile", "on"]
                                } else {
                                    &["cc-tile"]
                                },

                                gtk4::Button {
                                    add_css_class: "cc-tile-main",
                                    set_hexpand: true,
                                    connect_clicked => ControlCenterMsg::ToggleWifi,

                                    gtk4::Box {
                                        set_orientation: Orientation::Horizontal,
                                        set_spacing: 9,

                                        gtk4::Label {
                                            add_css_class: "cc-tile-ico",
                                            set_xalign: 0.5,
                                            set_label: "󰤨",
                                        },

                                        gtk4::Box {
                                            set_orientation: Orientation::Vertical,
                                            set_spacing: 1,
                                            set_valign: Align::Center,

                                            gtk4::Label {
                                                add_css_class: "cc-tile-title",
                                                set_xalign: 0.0,
                                                set_label: "Wi-Fi",
                                            },

                                            gtk4::Label {
                                                add_css_class: "cc-tile-sub",
                                                set_xalign: 0.0,
                                                set_ellipsize: gtk4::pango::EllipsizeMode::End,
                                                set_max_width_chars: 14,
                                                #[watch]
                                                set_label: &model.wifi_sub,
                                            },
                                        },
                                    },
                                },

                                gtk4::Button {
                                    add_css_class: "cc-tile-more",
                                    set_label: "›",
                                    set_tooltip_text: Some(tr("Details", "Подробнее")),
                                    connect_clicked => ControlCenterMsg::NavNetwork,
                                },
                            },

                            // Tile 2: Bluetooth
                            #[name = "bt_tile"]
                            gtk4::Box {
                                add_css_class: "cc-tile",
                                add_css_class: "blue",
                                set_orientation: Orientation::Horizontal,
                                #[watch]
                                set_visible: model.has_bluetooth,
                                #[watch]
                                set_css_classes: if model.is_bt {
                                    &["cc-tile", "blue", "on"]
                                } else {
                                    &["cc-tile", "blue"]
                                },

                                gtk4::Button {
                                    add_css_class: "cc-tile-main",
                                    set_hexpand: true,
                                    connect_clicked => ControlCenterMsg::ToggleBt,

                                    gtk4::Box {
                                        set_orientation: Orientation::Horizontal,
                                        set_spacing: 9,

                                        gtk4::Label {
                                            add_css_class: "cc-tile-ico",
                                            set_xalign: 0.5,
                                            set_label: "󰂯",
                                        },

                                        gtk4::Box {
                                            set_orientation: Orientation::Vertical,
                                            set_spacing: 1,
                                            set_valign: Align::Center,

                                            gtk4::Label {
                                                add_css_class: "cc-tile-title",
                                                set_xalign: 0.0,
                                                set_label: "Bluetooth",
                                            },

                                            gtk4::Label {
                                                add_css_class: "cc-tile-sub",
                                                set_xalign: 0.0,
                                                set_ellipsize: gtk4::pango::EllipsizeMode::End,
                                                set_max_width_chars: 14,
                                                #[watch]
                                                set_label: if model.is_bt {
                                                    tr("Active", "Активен")
                                                } else {
                                                    tr("Disabled", "Выключен")
                                                },
                                            },
                                        },
                                    },
                                },

                                gtk4::Button {
                                    add_css_class: "cc-tile-more",
                                    set_label: "›",
                                    set_tooltip_text: Some(tr("Details", "Подробнее")),
                                    connect_clicked => ControlCenterMsg::NavBluetooth,
                                },
                            },
                        },

                        // Row 2: DND & Mic
                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 8,
                            set_homogeneous: true,

                            // Tile 3: DND
                            #[name = "dnd_tile"]
                            gtk4::Box {
                                add_css_class: "cc-tile",
                                add_css_class: "amber",
                                set_orientation: Orientation::Horizontal,
                                #[watch]
                                set_css_classes: if model.is_dnd {
                                    &["cc-tile", "amber", "on"]
                                } else {
                                    &["cc-tile", "amber"]
                                },

                                gtk4::Button {
                                    add_css_class: "cc-tile-main",
                                    set_hexpand: true,
                                    connect_clicked => ControlCenterMsg::ToggleDnd,

                                    gtk4::Box {
                                        set_orientation: Orientation::Horizontal,
                                        set_spacing: 9,

                                        gtk4::Label {
                                            add_css_class: "cc-tile-ico",
                                            set_xalign: 0.5,
                                            set_label: "󰂛",
                                        },

                                        gtk4::Box {
                                            set_orientation: Orientation::Vertical,
                                            set_spacing: 1,
                                            set_valign: Align::Center,

                                            gtk4::Label {
                                                add_css_class: "cc-tile-title",
                                                set_xalign: 0.0,
                                                set_label: tr("Do Not Disturb", "Не беспокоить"),
                                            },

                                            gtk4::Label {
                                                add_css_class: "cc-tile-sub",
                                                set_xalign: 0.0,
                                                set_ellipsize: gtk4::pango::EllipsizeMode::End,
                                                set_max_width_chars: 14,
                                                #[watch]
                                                set_label: if model.is_dnd {
                                                    tr("Notifications hidden", "Уведомления скрыты")
                                                } else {
                                                    tr("Off", "Выключено")
                                                },
                                            },
                                        },
                                    },
                                },
                            },

                            // Tile 4: Mic
                            #[name = "mic_tile"]
                            gtk4::Box {
                                add_css_class: "cc-tile",
                                add_css_class: "red",
                                set_orientation: Orientation::Horizontal,
                                #[watch]
                                set_css_classes: if model.is_mic_muted {
                                    &["cc-tile", "red", "on"]
                                } else {
                                    &["cc-tile", "red"]
                                },

                                gtk4::Button {
                                    add_css_class: "cc-tile-main",
                                    set_hexpand: true,
                                    connect_clicked => ControlCenterMsg::ToggleMic,

                                    gtk4::Box {
                                        set_orientation: Orientation::Horizontal,
                                        set_spacing: 9,

                                        gtk4::Label {
                                            add_css_class: "cc-tile-ico",
                                            set_xalign: 0.5,
                                            #[watch]
                                            set_label: if model.is_mic_muted { "󰍭" } else { "󰍬" },
                                        },

                                        gtk4::Box {
                                            set_orientation: Orientation::Vertical,
                                            set_spacing: 1,
                                            set_valign: Align::Center,

                                            gtk4::Label {
                                                add_css_class: "cc-tile-title",
                                                set_xalign: 0.0,
                                                set_label: tr("Microphone", "Микрофон"),
                                            },

                                            gtk4::Label {
                                                add_css_class: "cc-tile-sub",
                                                set_xalign: 0.0,
                                                set_ellipsize: gtk4::pango::EllipsizeMode::End,
                                                set_max_width_chars: 14,
                                                #[watch]
                                                set_label: if model.is_mic_muted {
                                                    tr("Muted", "Выключен")
                                                } else {
                                                    tr("Active", "Включен")
                                                },
                                            },
                                        },
                                    },
                                },
                            },
                        },
                    },

                    // 3. Sliders Card
                    gtk4::Box {
                        add_css_class: "cc-card",
                        set_orientation: Orientation::Vertical,
                        set_spacing: 4,

                        // Volume Slider
                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 6,

                            gtk4::Button {
                                add_css_class: "cc-slider-ico",
                                set_tooltip_text: Some("Mute"),
                                #[watch]
                                set_label: if model.volume_muted { "󰝟" } else { "󰕾" },
                                connect_clicked => ControlCenterMsg::ToggleVolumeMute,
                            },

                            #[name = "vol_sc"]
                            gtk4::Scale {
                                add_css_class: "cc-scale",
                                set_orientation: Orientation::Horizontal,
                                set_range: (0.0, 150.0),
                                set_hexpand: true,
                                set_value: model.volume as f64,
                                connect_value_changed[sender] => move |sc| {
                                    sender.input(ControlCenterMsg::SetVolume(sc.value() as u32));
                                },
                            },

                            gtk4::Label {
                                add_css_class: "cc-pct",
                                set_xalign: 1.0,
                                #[watch]
                                set_label: &format!("{}%", model.volume),
                            },

                            gtk4::Button {
                                add_css_class: "cc-slider-ico",
                                set_label: "›",
                                set_tooltip_text: Some(tr("Audio Devices", "Аудиоустройства")),
                                connect_clicked => ControlCenterMsg::NavAudio,
                            },
                        },

                        // Laptop Brightness Slider
                        #[name = "laptop_br_box"]
                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 6,
                            #[watch]
                            set_visible: model.has_backlight,

                            gtk4::Button {
                                add_css_class: "cc-slider-ico",
                                set_label: "󰖨",
                                set_tooltip_text: Some(tr(
                                    "Laptop display brightness",
                                    "Яркость экрана ноутбука",
                                )),
                            },

                            #[name = "br_sc"]
                            gtk4::Scale {
                                add_css_class: "cc-scale",
                                set_orientation: Orientation::Horizontal,
                                set_range: (5.0, 100.0),
                                set_hexpand: true,
                                set_value: model.laptop_brightness as f64,
                                connect_value_changed[sender] => move |sc| {
                                    sender.input(ControlCenterMsg::SetLaptopBrightness(sc.value() as u32));
                                },
                            },

                            gtk4::Label {
                                add_css_class: "cc-pct",
                                set_xalign: 1.0,
                                #[watch]
                                set_label: &format!("{}%", model.laptop_brightness),
                            },

                            gtk4::Box {
                                set_size_request: (28, 28),
                            },
                        },

                        // External DDC Brightness Slider
                        #[name = "ext_br_box"]
                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 6,
                            #[watch]
                            set_visible: model.has_external_monitor,

                            gtk4::Button {
                                add_css_class: "cc-slider-ico",
                                set_label: "󰍹",
                                set_tooltip_text: Some(tr(
                                    "External monitor brightness (DDC)",
                                    "Яркость внешнего монитора (DDC)",
                                )),
                            },

                            #[name = "ext_sc"]
                            gtk4::Scale {
                                add_css_class: "cc-scale",
                                add_css_class: "amber",
                                set_orientation: Orientation::Horizontal,
                                set_range: (0.0, 100.0),
                                set_hexpand: true,
                                set_value: model.ddc_brightness as f64,
                                connect_value_changed[sender] => move |sc| {
                                    sender.input(ControlCenterMsg::SetDdcBrightness(sc.value() as u32));
                                },
                            },

                            #[name = "ext_pct_lbl"]
                            gtk4::Label {
                                add_css_class: "cc-pct",
                                set_xalign: 1.0,
                                #[watch]
                                set_label: &format!("{}%", model.ddc_brightness),
                            },

                            gtk4::Box {
                                set_size_request: (28, 28),
                            },
                        },

                        // Night Light Compact Row
                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 6,
                            set_margin_top: 2,

                            gtk4::Button {
                                add_css_class: "cc-slider-ico",
                                #[watch]
                                set_label: if model.night_light_enabled { "󰖔" } else { "󰌵" },
                                set_tooltip_text: Some(tr("Night Light", "Ночной свет")),
                                connect_clicked => ControlCenterMsg::NavNightLight,
                            },

                            gtk4::Label {
                                add_css_class: "cc-tile-title",
                                set_xalign: 0.0,
                                set_label: tr("Night Light", "Ночной свет"),
                            },

                            gtk4::Label {
                                add_css_class: "cc-meta",
                                set_xalign: 0.0,
                                set_hexpand: true,
                                #[watch]
                                set_label: &if model.night_light_enabled {
                                    format!("{}K", model.night_light_temp)
                                } else if model.night_light_schedule {
                                    model.night_light_schedule_str.clone()
                                } else {
                                    tr("Off", "Выкл").to_string()
                                },
                            },

                            gtk4::Switch {
                                set_valign: Align::Center,
                                #[watch]
                                set_active: model.night_light_enabled,
                                connect_state_set[sender] => move |_, state| {
                                    sender.input(ControlCenterMsg::SetNightLightEnabled(state));
                                    glib::Propagation::Proceed
                                },
                            },

                            gtk4::Button {
                                add_css_class: "cc-slider-ico",
                                set_label: "›",
                                set_tooltip_text: Some(tr("Night Light & Color Temperature", "Теплота экрана и расписание")),
                                connect_clicked => ControlCenterMsg::NavNightLight,
                            },
                        },
                    },

                    // 4. Power & Cooling
                    gtk4::Label {
                        add_css_class: "cc-label",
                        set_xalign: 0.0,
                        #[watch]
                        set_visible: model.has_ppd || model.has_fan_telem || model.has_bat_thresh,
                        #[watch]
                        set_label: if model.has_fan_telem {
                            tr("POWER & COOLING", "ПИТАНИЕ И ОХЛАЖДЕНИЕ")
                        } else {
                            tr("POWER", "ПИТАНИЕ")
                        },
                    },

                    // Power Profiles Segment Bar
                    #[name = "ppd_seg"]
                    gtk4::Box {
                        add_css_class: "cc-seg",
                        set_orientation: Orientation::Horizontal,
                        set_spacing: 2,
                        set_homogeneous: true,
                        #[watch]
                        set_visible: model.has_ppd,

                        #[name = "eco_btn"]
                        gtk4::Button {
                            add_css_class: "eco",
                            #[watch]
                            set_css_classes: if model.current_profile == "power-saver" {
                                &["eco", "active"]
                            } else {
                                &["eco"]
                            },
                            set_label: &format!("󰌪  {}", tr("Eco", "Эконом")),
                            connect_clicked[sender] => move |_| {
                                sender.input(ControlCenterMsg::SetProfile("power-saver".to_string()));
                            },
                        },

                        #[name = "bal_btn"]
                        gtk4::Button {
                            #[watch]
                            set_css_classes: if model.current_profile == "balanced" {
                                &["active"]
                            } else {
                                &[]
                            },
                            set_label: &format!("󰾅  {}", tr("Balance", "Баланс")),
                            connect_clicked[sender] => move |_| {
                                sender.input(ControlCenterMsg::SetProfile("balanced".to_string()));
                            },
                        },

                        #[name = "turbo_btn"]
                        gtk4::Button {
                            add_css_class: "turbo",
                            #[watch]
                            set_css_classes: if model.current_profile == "performance" {
                                &["turbo", "active"]
                            } else {
                                &["turbo"]
                            },
                            set_label: &format!("󰓅  {}", tr("Turbo", "Турбо")),
                            connect_clicked[sender] => move |_| {
                                sender.input(ControlCenterMsg::SetProfile("performance".to_string()));
                            },
                        },
                    },

                    // Fan Telemetry Label
                    #[name = "fan_lbl"]
                    gtk4::Label {
                        add_css_class: "cc-meta",
                        set_xalign: 0.5,
                        set_margin_top: 2,
                        set_margin_bottom: 2,
                        #[watch]
                        set_visible: model.has_fan_telem,
                        #[watch]
                        set_label: &model.fan_str,
                    },

                    // Cooler Boost & Battery Threshold Chips
                    gtk4::Box {
                        set_orientation: Orientation::Horizontal,
                        set_spacing: 8,
                        set_homogeneous: true,
                        #[watch]
                        set_visible: model.has_ec || model.has_bat_thresh,

                        #[name = "cb_chip"]
                        gtk4::Button {
                            add_css_class: "cc-chip",
                            add_css_class: "red",
                            #[watch]
                            set_visible: model.has_ec,
                            #[watch]
                            set_css_classes: if model.cooler_boost {
                                &["cc-chip", "red", "on"]
                            } else {
                                &["cc-chip", "red"]
                            },
                            #[watch]
                            set_label: &format!(
                                "󰈐  {}: {}",
                                tr("Cooler Boost", "Cooler Boost"),
                                if model.cooler_boost { tr("on", "вкл") } else { tr("off", "выкл") }
                            ),
                            connect_clicked => ControlCenterMsg::ToggleCoolerBoost,
                        },

                        #[name = "bat_chip"]
                        gtk4::Button {
                            add_css_class: "cc-chip",
                            #[watch]
                            set_visible: model.has_bat_thresh,
                            #[watch]
                            set_css_classes: if model.battery_threshold < 100 {
                                &["cc-chip", "on"]
                            } else {
                                &["cc-chip"]
                            },
                            #[watch]
                            set_label: &if model.battery_threshold < 100 {
                                format!("󱈑  {}: {}%", tr("Battery Limit", "Лимит заряда"), model.battery_threshold)
                            } else {
                                format!("󱈑  {}", tr("Charge to 100%", "Заряд до 100%"))
                            },
                            connect_clicked => ControlCenterMsg::ToggleBatteryThreshold,
                        },
                    },

                    // 5. Graphics (EnvyControl)
                    #[name = "gpu_sec"]
                    gtk4::Box {
                        set_orientation: Orientation::Vertical,
                        set_spacing: 6,
                        #[watch]
                        set_visible: model.has_envycontrol,

                        gtk4::Box {
                            set_orientation: Orientation::Horizontal,
                            set_spacing: 8,
                            set_valign: Align::Center,

                            gtk4::Box {
                                set_orientation: Orientation::Vertical,
                                set_spacing: 2,
                                set_hexpand: true,
                                set_valign: Align::Center,

                                gtk4::Label {
                                    add_css_class: "cc-label",
                                    set_xalign: 0.0,
                                    set_label: tr("GRAPHICS", "ГРАФИКА"),
                                },

                                gtk4::Label {
                                    add_css_class: "cc-foot",
                                    set_xalign: 0.0,
                                    #[watch]
                                    set_label: if model.gpu_mode == "integrated" {
                                        tr("Integrated graphics only (iGPU)", "Только встроенная графика (iGPU)")
                                    } else {
                                        tr("Hybrid graphics (iGPU + dGPU)", "Гибридная графика (iGPU + dGPU)")
                                    },
                                },
                            },

                            gtk4::Box {
                                add_css_class: "cc-seg",
                                add_css_class: "cc-seg-wide",
                                set_orientation: Orientation::Horizontal,
                                set_spacing: 3,
                                set_valign: Align::Center,

                                gtk4::Button {
                                    #[watch]
                                    set_sensitive: !model.gpu_switching,
                                    #[watch]
                                    set_css_classes: if model.gpu_mode == "integrated" {
                                        &["active"]
                                    } else {
                                        &[]
                                    },
                                    set_label: "󰢮  iGPU",
                                    connect_clicked[sender] => move |_| {
                                        sender.input(ControlCenterMsg::SwitchGpuMode("integrated"));
                                    },
                                },

                                gtk4::Button {
                                    #[watch]
                                    set_sensitive: !model.gpu_switching,
                                    #[watch]
                                    set_css_classes: if model.gpu_mode != "integrated" {
                                        &["active"]
                                    } else {
                                        &[]
                                    },
                                    set_label: "󰾲  Hybrid",
                                    connect_clicked[sender] => move |_| {
                                        sender.input(ControlCenterMsg::SwitchGpuMode("hybrid"));
                                    },
                                },
                            },
                        },

                        gtk4::Label {
                            add_css_class: "cc-status",
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_visible: !model.gpu_status_text.is_empty(),
                            #[watch]
                            set_css_classes: if model.gpu_switching {
                                &["cc-status"]
                            } else if model.gpu_status_ok {
                                &["cc-status", "ok"]
                            } else {
                                &["cc-status", "err"]
                            },
                            #[watch]
                            set_label: &model.gpu_status_text,
                        },

                        gtk4::Button {
                            add_css_class: "cc-chip",
                            add_css_class: "on",
                            set_label: tr("󰜉  Reboot now", "󰜉  Перезагрузить сейчас"),
                            #[watch]
                            set_visible: model.show_reboot,
                            connect_clicked => ControlCenterMsg::Reboot,
                        },
                    },
                },
            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let hostname = hw::get_hostname();
        let battery_line = hw::get_battery_line();
        let uptime_line = hw::get_uptime_line();
        let has_updates_tool = inerium_tools::tools::updates::has_arch_update_tools();
        let upgrade_helper_name = inerium_tools::tools::updates::detect_upgrade_helper()
            .map(|h| h.label())
            .unwrap_or("pacman");
        let updates = if has_updates_tool {
            hw::get_updates_info()
        } else {
            hw::SystemUpdates::default()
        };

        let (is_dark_theme, theme_name, theme_author) = get_theme_info();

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
            has_ppd,
            current_profile,
            has_envycontrol,
            gpu_mode,
            is_wifi,
            wifi_sub,
            has_bluetooth,
            is_bt,
            is_dnd,
            is_mic_muted,
            is_idle_active,
            volume,
            volume_muted,
        ) = {
            let guard = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref snap) = *guard {
                (
                    snap.has_ppd,
                    snap.current_profile.clone(),
                    snap.has_envycontrol,
                    snap.gpu_mode.clone(),
                    snap.is_wifi,
                    snap.wifi_sub.clone(),
                    snap.has_bluetooth,
                    snap.is_bt,
                    snap.is_dnd,
                    snap.is_mic_muted,
                    snap.is_idle_active,
                    snap.volume,
                    snap.volume_muted,
                )
            } else {
                (
                    false,
                    String::new(),
                    false,
                    String::new(),
                    false,
                    tr("Disabled", "Выключен").to_string(),
                    false,
                    false,
                    false,
                    false,
                    true,
                    75,
                    false,
                )
            }
        };

        let sender_cli = sender.clone();
        std::thread::spawn(move || {
            let snap = query_cli_state_snapshot();
            {
                let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
                *g = Some(snap.clone());
            }

            let _ = sender_cli.input_sender().send(ControlCenterMsg::CliStateLoaded {
                has_ppd: snap.has_ppd,
                current_profile: snap.current_profile,
                has_envycontrol: snap.has_envycontrol,
                gpu_mode: snap.gpu_mode,
                initial_wifi: is_wifi,
                is_wifi: snap.is_wifi,
                wifi_sub: snap.wifi_sub,
                has_bluetooth: snap.has_bluetooth,
                initial_bt: is_bt,
                is_bt: snap.is_bt,
                initial_dnd: is_dnd,
                is_dnd: snap.is_dnd,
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

        let has_fan_telem = hw::has_fan_telemetry();
        let has_ec = hw::has_msi_ec();
        let cooler_boost = if has_ec {
            hw::get_cooler_boost()
        } else {
            false
        };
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

        let nl_cfg = hw::night_light::load_config();
        let instance_gen = DDC_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;

        let gpu_switching = graphics::GPU_SWITCH_IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire);
        let gpu_status_text = if gpu_switching {
            tr(
                "󰑐 Switching GPU mode: rebuilding initramfs...",
                "󰑐 Переключение режима GPU: пересборка initramfs...",
            )
            .to_string()
        } else {
            String::new()
        };

        let model = ControlCenterModel {
            hostname,
            battery_line,
            uptime_line,
            updates,
            has_updates_tool,
            upgrade_helper_name,
            is_updating_check: false,

            is_wifi,
            wifi_sub,
            has_bluetooth,
            is_bt,
            is_dnd,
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

            has_envycontrol,
            gpu_mode,
            gpu_switching,
            gpu_status_text,
            gpu_status_ok: false,
            show_reboot: false,

            nav_cb: init.nav_cb,
            close_cb: init.close_cb,
            instance_gen,
        };

        // Register DDC sender with generation in thread-local for hw/backlight.rs:on_ddc_updated
        DDC_SENDER.with(|s| {
            *s.borrow_mut() = Some((instance_gen, sender.clone()));
        });

        // Trigger asynchronous DDC hardware refresh if external monitor exists
        if has_external_monitor {
            hw::refresh_ddc_brightness_async();
        }

        let widgets = view_output!();

        let gen_dest = instance_gen;
        root.connect_destroy(move |_| {
            DDC_SENDER.with(|s| {
                let should_clear = s.borrow().as_ref().is_some_and(|(g, _)| *g == gen_dest);
                if should_clear {
                    *s.borrow_mut() = None;
                }
            });
        });

        // Updates button LMB / RMB gesture
        let s_upd = sender.clone();
        let click_gesture = gtk4::GestureClick::new();
        click_gesture.set_button(0);
        click_gesture.connect_pressed(move |gesture, _, _, _| {
            let btn = gesture.current_button();
            if btn == 1 {
                s_upd.input(ControlCenterMsg::LaunchUpdateTerminal);
            } else if btn == 3 {
                s_upd.input(ControlCenterMsg::CheckUpdates);
            }
        });
        widgets.upd_btn.add_controller(click_gesture);

        // Appearance button RMB gesture for quick theme toggle
        let s_app = sender.clone();
        let app_gesture = gtk4::GestureClick::new();
        app_gesture.set_button(3);
        app_gesture.connect_pressed(move |_, _, _, _| {
            s_app.input(ControlCenterMsg::ToggleTheme);
        });
        widgets.appearance_btn.add_controller(app_gesture);

        // Fan telemetry 1-second timer while root widget is mapped
        if has_fan_telem {
            let root_ref = root.clone();
            let s_fan = sender.clone();
            glib::timeout_add_local(Duration::from_millis(1000), move || {
                if !root_ref.is_mapped()
                    || s_fan.input_sender().send(ControlCenterMsg::RefreshFanTelemetry).is_err()
                {
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        }

        ComponentParts { model, widgets }
    }

    fn post_view() {
        if (vol_sc.value() as u32) != self.volume {
            vol_sc.set_value(self.volume as f64);
        }
        if self.has_external_monitor {
            let cur = ext_sc.value() as u32;
            if cur != self.ddc_brightness {
                ext_sc.set_value(self.ddc_brightness as f64);
            }
        }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        if let ControlCenterMsg::CliStateLoaded {
            has_ppd,
            current_profile,
            has_envycontrol,
            gpu_mode,
            initial_wifi,
            is_wifi,
            wifi_sub,
            has_bluetooth,
            initial_bt,
            is_bt,
            initial_dnd,
            is_dnd,
            initial_mic_muted,
            is_mic_muted,
            initial_idle_active,
            is_idle_active,
            initial_volume,
            initial_volume_muted,
            volume,
            volume_muted,
        } = msg
        {
            self.has_ppd = has_ppd;
            self.current_profile = current_profile;
            self.has_envycontrol = has_envycontrol;
            self.gpu_mode = gpu_mode;
            self.has_bluetooth = has_bluetooth;
            if self.is_wifi == initial_wifi {
                self.is_wifi = is_wifi;
                self.wifi_sub = wifi_sub;
            }
            if self.is_bt == initial_bt {
                self.is_bt = is_bt;
            }
            if self.is_dnd == initial_dnd {
                self.is_dnd = is_dnd;
            }
            if self.is_mic_muted == initial_mic_muted {
                self.is_mic_muted = is_mic_muted;
            }
            if self.is_idle_active == initial_idle_active {
                self.is_idle_active = is_idle_active;
            }
            if self.volume == initial_volume {
                self.volume = volume;
            }
            if self.volume_muted == initial_volume_muted {
                self.volume_muted = volume_muted;
            }
            return;
        }
        if let ControlCenterMsg::WifiToggled(actual_wifi, sub) = msg {
            self.is_wifi = actual_wifi;
            self.wifi_sub = sub.clone();
            let mut g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut snap) = *g {
                snap.is_wifi = actual_wifi;
                snap.wifi_sub = sub;
            }
            return;
        }
        if let ControlCenterMsg::NightLightStateUpdated(enabled) = msg {
            self.night_light_enabled = enabled;
            return;
        }
        if header::handle_header_msg(self, &msg, &sender) {
            return;
        }
        if tiles::handle_tiles_msg(self, &msg, &sender) {
            return;
        }
        if sliders::handle_sliders_msg(self, &msg) {
            return;
        }
        if power_cooling::handle_power_cooling_msg(self, &msg) {
            return;
        }
        graphics::handle_graphics_msg(self, &msg, &sender);
    }
}

impl Drop for ControlCenterModel {
    fn drop(&mut self) {
        let instance_gen = self.instance_gen;
        DDC_SENDER.with(|s| {
            let should_clear = s.borrow().as_ref().is_some_and(|(g, _)| *g == instance_gen);
            if should_clear {
                *s.borrow_mut() = None;
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_control_center_height(
    has_backlight: bool,
    has_external_monitor: bool,
    has_ppd: bool,
    has_fan_telem: bool,
    has_ec: bool,
    has_bat_thresh: bool,
    has_envycontrol: bool,
    gpu_switching: bool,
) -> i32 {
    let mut h = 304;
    if has_backlight {
        h += 34;
    }
    if has_external_monitor {
        h += 34;
    }
    if has_ppd || has_fan_telem || has_bat_thresh {
        h += 24;
    }
    if has_ppd {
        h += 42;
    }
    if has_fan_telem {
        h += 26;
    }
    if has_ec || has_bat_thresh {
        h += 38;
    }
    if has_envycontrol {
        h += 50;
        if gpu_switching {
            h += 28;
        }
    }
    h
}

pub fn build_control_center<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let (has_ppd, has_envycontrol) = {
        let g = LAST_CLI_STATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref snap) = *g {
            (snap.has_ppd, snap.has_envycontrol)
        } else {
            (
                std::path::Path::new("/usr/bin/powerprofilesctl").is_file(),
                std::path::Path::new("/usr/bin/envycontrol").is_file(),
            )
        }
    };
    let req_h = compute_control_center_height(
        hw::has_backlight(),
        hw::has_external_monitor(),
        has_ppd,
        hw::has_fan_telemetry(),
        hw::has_msi_ec(),
        hw::has_battery_threshold(),
        has_envycontrol,
        graphics::GPU_SWITCH_IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire),
    );

    let init = ControlCenterInit {
        nav_cb: std::boxed::Box::new(nav_cb),
        close_cb: std::boxed::Box::new(close_cb),
    };

    let controller = ControlCenterModel::builder().launch(init).detach();
    let root = controller.widget().clone();
    (root, 384, req_h, Box::new(controller))
}

#[cfg(test)]
mod tests {
    use super::compute_control_center_height;

    #[test]
    fn height_bare_desktop() {
        assert_eq!(
            compute_control_center_height(false, false, false, false, false, false, false, false),
            304
        );
    }

    #[test]
    fn height_standard_laptop() {
        assert_eq!(
            compute_control_center_height(true, false, true, false, false, false, false, false),
            304 + 34 + 24 + 42
        );
    }

    #[test]
    fn height_full_msi_laptop() {
        assert_eq!(
            compute_control_center_height(true, true, true, true, true, true, true, false),
            304 + 34 + 34 + 24 + 42 + 26 + 38 + 50
        );
        assert_eq!(
            compute_control_center_height(true, true, true, true, true, true, true, true),
            304 + 34 + 34 + 24 + 42 + 26 + 38 + 50 + 28
        );
    }
}
