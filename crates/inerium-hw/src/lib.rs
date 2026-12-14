//! inerium-hw — Unified hardware abstraction and sysfs telemetry library.
//! Portable across generic Linux platforms with dynamic vendor discovery and feature gates.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod sysfs;
pub mod battery;
pub mod cooling;
pub mod power;
pub mod backlight;
pub mod gpu;
pub mod audio;
pub mod rfkill;
pub mod network;

pub use sysfs::*;
pub use battery::{discover_ac_supplies, discover_power_supplies, BatteryBackend};
pub use cooling::{CoolingSubsystem, FanSensor, FanTelemetry, PlatformControl};
pub use power::PowerBackend;
pub use backlight::{has_external_monitor, BacklightBackend};
pub use gpu::{get_gpu_mode, has_envycontrol, scan_gpus, switch_gpu_mode, GpuDevice, GpuVendor};
pub use audio::{
    adjust_volume_step_sync, get_volume_state, parse_wpctl_volume, set_default_sync,
    set_volume_sync, toggle_mute_sync,
};
pub use rfkill::{is_rfkill_unblocked, is_rfkill_unblocked_in};
pub use network::{
    has_ethernet_carrier, has_wifi_device, list_wifi_interfaces, parse_iw_info_is_ap,
    parse_iw_info_ssid, primary_wifi_interface, query_iw_info, run_cmd_timeout, run_iw, run_nmcli,
    split_nmcli_escaped,
};
