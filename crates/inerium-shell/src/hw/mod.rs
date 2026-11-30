use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

pub mod audio;
pub mod backlight;
pub mod network;
pub mod night_light;
pub mod system;

pub use inerium_hw::battery;
pub use inerium_hw::cooling;
pub fn spawn_reaped(mut cmd: std::process::Command) -> std::io::Result<()> {
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub use inerium_hw::gpu::{query_gpu_mode, switch_gpu_mode};
pub use inerium_hw::power;
pub use inerium_hw::sysfs;
pub use inerium_tools::desktop::open_folder;

// Re-export common structs
pub use audio::{AudioSink, AudioSource};
pub use sysfs::{cache_dir, home_dir};
pub use system::{MonitorTarget, SystemUpdates, WallpaperItem};

pub struct HardwareContext {
    pub cooling: cooling::CoolingSubsystem,
    pub battery: battery::BatteryBackend,
    pub backlight: inerium_hw::backlight::BacklightBackend,
    pub power: power::PowerBackend,
}

static HW: OnceLock<HardwareContext> = OnceLock::new();

pub fn ctx() -> &'static HardwareContext {
    HW.get_or_init(|| HardwareContext {
        cooling: cooling::CoolingSubsystem::probe(),
        battery: battery::BatteryBackend::probe(),
        backlight: inerium_hw::backlight::BacklightBackend::probe(),
        power: power::PowerBackend::probe(),
    })
}

// ============================================================================
// 1. COOLING & FAN TELEMETRY FACADE
// ============================================================================
pub fn has_msi_ec() -> bool {
    ctx().cooling.control.has_msi_ec()
}

#[allow(dead_code)]
pub fn has_msi_ec_at(path: &Path) -> bool {
    path.exists()
}

pub fn has_fan_telemetry() -> bool {
    ctx().cooling.has_fan_telemetry()
}

pub fn get_cooler_boost() -> bool {
    ctx().cooling.control.get_cooler_boost()
}

pub fn set_cooler_boost(on: bool) {
    ctx().cooling.control.set_cooler_boost(on);
}

#[allow(dead_code)]
pub fn get_fan_mode() -> String {
    ctx().cooling.control.get_fan_mode()
}

#[allow(dead_code)]
pub fn format_fan_meta() -> String {
    ctx().cooling.format_fan_meta()
}

#[allow(dead_code)]
pub fn apply_balanced_fan_curve() {
    ctx().cooling.control.apply_balanced_fan_curve();
}

pub fn get_fan_telemetry() -> (Option<u32>, Option<u32>, Option<u32>, Option<u32>) {
    ctx().cooling.get_telemetry()
}

#[allow(dead_code)]
pub fn format_fan_telemetry() -> String {
    ctx().cooling.format_fan_telemetry()
}

// ============================================================================
// 2. BATTERY & THRESHOLDS FACADE
// ============================================================================
pub fn has_battery_threshold() -> bool {
    ctx().battery.has_threshold()
}

pub fn get_battery_threshold() -> u32 {
    ctx().battery.get_threshold()
}

pub fn set_battery_threshold(thresh: u32) {
    if let Err(e) = ctx().battery.set_threshold(thresh) {
        eprintln!("[inerium-shell] Failed to set battery threshold: {e}");
    }
}

pub fn get_battery_line() -> String {
    ctx().battery.get_battery_line()
}

// ============================================================================
// 3. POWER PROFILES FACADE
// ============================================================================
pub fn has_power_profiles() -> bool {
    ctx().power.has_power_profiles()
}

pub fn get_power_profile() -> String {
    ctx().power.get_power_profile()
}

pub fn set_power_profile(profile: &str) {
    ctx().power.set_power_profile(profile, has_msi_ec());
}

// ============================================================================
// 4. BACKLIGHT & DDC/CI FACADE
// ============================================================================
pub fn has_backlight() -> bool {
    ctx().backlight.has_backlight()
}

pub fn get_laptop_brightness() -> u32 {
    ctx().backlight.get_brightness()
}

pub fn set_laptop_brightness(pct: u32) {
    ctx().backlight.set_brightness(pct);
}

pub fn has_external_monitor() -> bool {
    inerium_hw::backlight::has_external_monitor()
}

pub fn get_cached_ddc_brightness() -> u32 {
    backlight::get_cached_ddc_brightness()
}

pub fn refresh_ddc_brightness_async() {
    backlight::refresh_ddc_brightness_async();
}

#[allow(dead_code)]
pub fn get_ddc_brightness() -> u32 {
    backlight::get_ddc_brightness()
}

pub fn set_ddc_brightness_async(val: u32) {
    backlight::set_ddc_brightness_async(val);
}

// ============================================================================
// 5. AUDIO PIPEWIRE / WIREPLUMBER FACADE
// ============================================================================
pub fn get_sink_volume_state() -> Option<(u32, bool)> {
    audio::get_sink_volume_state()
}

#[allow(dead_code)]
pub fn get_volume() -> u32 {
    audio::get_volume()
}

#[allow(dead_code)]
pub fn is_volume_muted() -> bool {
    audio::is_volume_muted()
}

pub fn set_volume(pct: u32) {
    audio::set_volume(pct);
}

pub fn toggle_volume_mute_sync() {
    audio::toggle_volume_mute_sync();
}

pub fn toggle_volume_mute() {
    audio::toggle_volume_mute();
}

pub fn get_source_volume_state() -> Option<(u32, bool)> {
    audio::get_source_volume_state()
}

pub fn is_mic_muted() -> bool {
    audio::is_mic_muted()
}

pub fn toggle_mic_mute_sync() {
    audio::toggle_mic_mute_sync();
}

pub fn toggle_mic_mute() {
    audio::toggle_mic_mute();
}

#[allow(dead_code)]
pub fn get_mic_volume() -> u32 {
    audio::get_mic_volume()
}

pub fn set_mic_volume(pct: u32) {
    audio::set_mic_volume(pct);
}

pub fn list_audio_devices() -> (Vec<AudioSink>, Vec<AudioSource>) {
    audio::list_audio_devices()
}

#[allow(dead_code)]
pub fn list_audio_sinks() -> Vec<AudioSink> {
    audio::list_audio_sinks()
}

pub fn set_default_sink_sync(id: u32) {
    audio::set_default_sink_sync(id);
}

#[allow(dead_code)]
pub fn set_default_sink(id: u32) {
    audio::set_default_sink(id);
}

#[allow(dead_code)]
pub fn list_audio_sources() -> Vec<AudioSource> {
    audio::list_audio_sources()
}

pub fn set_default_source_sync(id: u32) {
    audio::set_default_source_sync(id);
}

#[allow(dead_code)]
pub fn set_default_source(id: u32) {
    audio::set_default_source(id);
}

// ============================================================================
// 6. NETWORK & BLUETOOTH FACADE
// ============================================================================
pub fn is_wifi_enabled() -> bool {
    network::is_wifi_enabled()
}

pub fn set_wifi_enabled_sync(enable: bool) {
    network::set_wifi_enabled_sync(enable);
}

#[allow(dead_code)]
pub fn is_wifi_device_ready() -> bool {
    network::is_wifi_device_ready()
}

pub fn wait_for_wifi_ready(timeout: std::time::Duration) -> bool {
    network::wait_for_wifi_ready(timeout)
}

pub fn get_active_wifi_ssid() -> Option<String> {
    network::get_active_wifi_ssid()
}

pub fn toggle_wifi(enable: bool) {
    network::toggle_wifi(enable);
}

pub fn notify_network_changed() {
    network::notify_network_changed();
}

pub fn is_hotspot_active() -> bool {
    network::is_hotspot_active()
}

pub fn connect_enterprise_wifi(
    ssid: &str,
    identity: &str,
    password: &str,
    no_ca_cert: bool,
) -> Result<(), String> {
    network::connect_enterprise_wifi(ssid, identity, password, no_ca_cert)
}

pub fn has_bluetooth() -> bool {
    network::has_bluetooth()
}

pub use network::{
    get_network_connectivity, get_wifi_connection_status, open_captive_portal,
    refresh_network_connectivity, split_nmcli_escaped, ActiveWifiDetails, NetworkConnectivity,
};

pub fn is_bluetooth_rfkill_unblocked() -> bool {
    network::is_bluetooth_rfkill_unblocked()
}

pub fn is_bluetooth_enabled() -> bool {
    network::is_bluetooth_enabled()
}

pub fn set_bluetooth_enabled_sync(enable: bool) {
    network::set_bluetooth_enabled_sync(enable);
}

pub fn wait_for_bluetooth_ready(timeout: std::time::Duration) -> bool {
    network::wait_for_bluetooth_ready(timeout)
}

pub fn toggle_bluetooth(enable: bool) {
    network::toggle_bluetooth(enable);
}

#[allow(dead_code)]
pub fn get_active_wifi_details() -> Option<network::ActiveWifiDetails> {
    network::get_active_wifi_details()
}

pub fn set_connection_autoconnect(uuid: &str, enable: bool) -> bool {
    network::set_connection_autoconnect(uuid, enable)
}

pub fn delete_connection(uuid: &str) -> bool {
    network::delete_connection(uuid)
}

pub fn get_bluetooth_device_meta(mac: &str) -> (bool, Option<u8>, Option<String>) {
    network::get_bluetooth_device_meta(mac)
}

pub fn set_bluetooth_trusted(mac: &str, trust: bool) -> bool {
    network::set_bluetooth_trusted(mac, trust)
}

pub fn remove_bluetooth_device(mac: &str) -> bool {
    network::remove_bluetooth_device(mac)
}

// ============================================================================
// 7. SYSTEM & SESSION FACADE
// ============================================================================
pub fn is_hypridle_active() -> bool {
    system::is_hypridle_active()
}

pub fn toggle_hypridle(enable: bool) {
    system::toggle_hypridle(enable);
}

pub fn list_connected_monitors() -> Vec<MonitorTarget> {
    system::list_connected_monitors()
}

pub fn get_active_wallpapers() -> HashMap<String, String> {
    system::get_active_wallpapers()
}

#[allow(dead_code)]
pub fn get_active_wallpaper() -> String {
    system::get_active_wallpaper()
}

pub fn custom_bg_cache_dir() -> std::path::PathBuf {
    system::custom_bg_cache_dir()
}

pub fn invalidate_wallpaper_thumb(filename: &std::ffi::OsStr) {
    system::invalidate_wallpaper_thumb(filename);
}

pub fn list_available_wallpapers() -> Vec<WallpaperItem> {
    system::list_available_wallpapers()
}

pub fn inerium_wallpapers_dir() -> std::path::PathBuf {
    system::inerium_wallpapers_dir()
}

pub fn set_wallpaper_async(path: String, monitor: Option<String>) {
    system::set_wallpaper_async(path, monitor);
}

pub fn is_dnd_active() -> bool {
    system::is_dnd_active()
}

pub fn toggle_dnd() {
    system::toggle_dnd();
}

pub fn get_updates_info() -> SystemUpdates {
    system::get_updates_info()
}

pub fn get_hostname() -> String {
    system::get_hostname()
}

pub fn get_uptime_line() -> String {
    system::get_uptime_line()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_capability_detection_nonexistent_paths() {
        assert!(!has_msi_ec_at(Path::new("/nonexistent/msi-ec")));
    }
}
