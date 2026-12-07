//! Night Light & Display Temperature controller with schedule synchronization via `hyprsunset`.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const DEFAULT_DAY_TEMP: u32 = 6500;
pub const MIN_DAY_TEMP: u32 = 4000;
pub const DEFAULT_NIGHT_TEMP: u32 = 4000;
pub const MIN_NIGHT_TEMP: u32 = 2500;
pub const MAX_TEMP: u32 = 6500;

fn default_day_temp() -> u32 {
    DEFAULT_DAY_TEMP
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NightLightConfig {
    pub enabled: bool,
    #[serde(default = "default_day_temp")]
    pub day_temperature: u32,
    pub temperature: u32,
    pub schedule_enabled: bool,
    pub start_hour: u8,
    pub start_minute: u8,
    pub end_hour: u8,
    pub end_minute: u8,
    #[serde(default)]
    pub manual_override_phase: Option<bool>,
}

impl Default for NightLightConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            day_temperature: DEFAULT_DAY_TEMP,
            temperature: DEFAULT_NIGHT_TEMP,
            schedule_enabled: false,
            start_hour: 22,
            start_minute: 0,
            end_hour: 7,
            end_minute: 0,
            manual_override_phase: None,
        }
    }
}

static CONFIG_CACHE: Mutex<Option<NightLightConfig>> = Mutex::new(None);
static NL_TX: OnceLock<Sender<NightLightConfig>> = OnceLock::new();
static NL_NOTIFY_TX: OnceLock<Sender<NightLightConfig>> = OnceLock::new();

fn config_path() -> PathBuf {
    inerium_hw::sysfs::config_dir().join("inerium/night_light.json")
}

fn read_config_from_path(path: &Path) -> NightLightConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return NightLightConfig::default();
    };
    let mut cfg: NightLightConfig = serde_json::from_str(&raw).unwrap_or_default();
    cfg.day_temperature = cfg.day_temperature.clamp(MIN_DAY_TEMP, MAX_TEMP);
    cfg.temperature = cfg.temperature.clamp(MIN_NIGHT_TEMP, MAX_TEMP);
    cfg.start_hour = cfg.start_hour.min(23);
    cfg.start_minute = cfg.start_minute.min(59);
    cfg.end_hour = cfg.end_hour.min(23);
    cfg.end_minute = cfg.end_minute.min(59);
    cfg
}

fn save_config_to_path(path: &Path, cfg: &NightLightConfig) {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("night_light.json");
        let tmp = path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
        if fs::write(&tmp, json).is_ok() {
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

pub fn reload_config_from_disk() -> NightLightConfig {
    let cfg = read_config_from_path(&config_path());
    let mut guard = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(cfg.clone());
    cfg
}

pub fn load_config() -> NightLightConfig {
    {
        let guard = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref cfg) = *guard {
            return cfg.clone();
        }
    }
    reload_config_from_disk()
}

pub fn save_config(cfg: &NightLightConfig) {
    save_config_to_path(&config_path(), cfg);
    let mut guard = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(cfg.clone());
}

/// Parses flexible time inputs (`"22:00"`, `"22.00"`, `"22,00"`, `"22 00"`, `"2200"`, `"730"`, `"22"`)
/// into `(hour, minute)`.
pub fn parse_hhmm(input: &str) -> Option<(u8, u8)> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }

    let (h, m): (u8, u8) = if let Some(sep_idx) = s.find(|c: char| !c.is_ascii_digit()) {
        let (left, right) = s.split_at(sep_idx);
        let right = right.trim_start_matches(|c: char| !c.is_ascii_digit());
        if left.is_empty() || right.is_empty() || !right.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        (left.parse().ok()?, right.parse().ok()?)
    } else {
        let n: u16 = s.parse().ok()?;
        match s.len() {
            1 | 2 => (u8::try_from(n).ok()?, 0),
            3 | 4 => (u8::try_from(n / 100).ok()?, u8::try_from(n % 100).ok()?),
            _ => return None,
        }
    };

    (h <= 23 && m <= 59).then_some((h, m))
}

/// Returns `true` if `(hour, minute)` falls inside `[start, end)`,
/// supporting overnight windows (e.g. `22:00` -> `07:00`).
pub fn is_in_schedule_window(cfg: &NightLightConfig, hour: u8, minute: u8) -> bool {
    let now = u16::from(hour) * 60 + u16::from(minute);
    let start = u16::from(cfg.start_hour) * 60 + u16::from(cfg.start_minute);
    let end = u16::from(cfg.end_hour) * 60 + u16::from(cfg.end_minute);

    if start == end {
        false
    } else if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

pub fn current_local_hm() -> Option<(u8, u8)> {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let time_t = i64::try_from(secs).ok()?;
    let tm = crate::sys::posix::posix_localtime_r(&time_t);
    let h = u8::try_from(tm.tm_hour).ok()?;
    let m = u8::try_from(tm.tm_min).ok()?;
    Some((h, m))
}

pub fn active_temperature(cfg: &NightLightConfig) -> u32 {
    if cfg.enabled {
        cfg.temperature.clamp(MIN_NIGHT_TEMP, MAX_TEMP)
    } else {
        cfg.day_temperature.clamp(MIN_DAY_TEMP, MAX_TEMP)
    }
}

fn is_hyprsunset_running() -> bool {
    let uid = crate::sys::posix::posix_getuid().to_string();
    Command::new("pgrep")
        .args(["-u", &uid, "-x", "hyprsunset"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Applies the effective color temperature via `hyprsunset` IPC,
/// spawning the daemon lazily if a non-identity temperature is needed.
pub fn apply_config(cfg: &NightLightConfig) {
    let target = active_temperature(cfg);
    if target < MAX_TEMP {
        let ok = Command::new("hyprctl")
            .args(["hyprsunset", "temperature", &target.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());

        if !ok {
            if is_hyprsunset_running() {
                thread::sleep(Duration::from_millis(150));
                let retry_ok = Command::new("hyprctl")
                    .args(["hyprsunset", "temperature", &target.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if !retry_ok {
                    eprintln!("[night_light] hyprctl IPC retry failed for {target}K");
                }
            } else {
                eprintln!("[night_light] hyprctl IPC failed for {target}K, spawning hyprsunset");
                let mut cmd = Command::new("setsid");
                cmd.args(["hyprsunset", "-t", &target.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                match cmd.spawn() {
                    Ok(mut child) => {
                        thread::spawn(move || {
                            let _ = child.wait();
                        });
                        thread::sleep(Duration::from_millis(150));
                    }
                    Err(e) => {
                        eprintln!("[night_light] failed to spawn hyprsunset: {e}");
                    }
                }
            }
        }
    } else if is_hyprsunset_running() {
        let out = Command::new("hyprctl")
            .args(["hyprsunset", "identity"])
            .output();
        if let Ok(o) = out
            && !o.status.success()
        {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            let msg = [stdout.trim(), stderr.trim()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" | ");
            eprintln!("[night_light] hyprctl identity failed: {msg}");
        }
    }
}

fn init_nl_worker() -> Sender<NightLightConfig> {
    let (tx, rx) = channel::<NightLightConfig>();
    thread::spawn(move || {
        while let Ok(mut cfg) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                cfg = newer;
            }
            apply_config(&cfg);
        }
    });
    tx
}

pub fn apply_config_async(cfg: &NightLightConfig) {
    let tx = NL_TX.get_or_init(init_nl_worker);
    let _ = tx.send(cfg.clone());
}

/// Sends a `night-light-sync` command to `inerium-popups.sock` with 300ms timeouts.
pub fn send_night_light_sync() -> bool {
    let sock_path = crate::sys::runtime_dir().join("inerium-popups.sock");
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    if stream.write_all(b"night-light-sync\n").is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    stream.read(&mut buf).is_ok_and(|n| n > 0)
}

fn init_nl_notify_worker() -> Sender<NightLightConfig> {
    let (tx, rx) = channel::<NightLightConfig>();
    thread::spawn(move || {
        while let Ok(mut cfg) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                cfg = newer;
            }
            if !send_night_light_sync() {
                apply_config(&cfg);
            }
        }
    });
    tx
}

/// Coalesces notifications to the popups daemon, falling back to `apply_config` if the socket is unavailable.
pub fn notify_daemon_or_apply_async(cfg: &NightLightConfig) {
    let tx = NL_NOTIFY_TX.get_or_init(init_nl_notify_worker);
    let _ = tx.send(cfg.clone());
}

/// Reconciles `cfg` against `(hour, minute)`. Returns `true` if `cfg` changed.
pub fn reconcile_schedule_at(cfg: &mut NightLightConfig, hour: u8, minute: u8) -> bool {
    if !cfg.schedule_enabled {
        return false;
    }
    let in_window = is_in_schedule_window(cfg, hour, minute);
    if cfg.manual_override_phase == Some(in_window) {
        return false;
    }

    let mut changed = false;
    if cfg.manual_override_phase.is_some() {
        cfg.manual_override_phase = None;
        changed = true;
    }
    if cfg.enabled != in_window {
        cfg.enabled = in_window;
        changed = true;
    }
    changed
}

pub fn init_on_startup() {
    let mut cfg = load_config();
    if let Some((h, m)) = current_local_hm()
        && reconcile_schedule_at(&mut cfg, h, m)
    {
        save_config(&cfg);
    }
    apply_config_async(&cfg);
}

pub fn sync_from_disk() -> NightLightConfig {
    {
        let mut guard = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
    let cfg = load_config();
    apply_config_async(&cfg);
    cfg
}

pub fn sync_schedule_tick() -> Option<NightLightConfig> {
    let mut cfg = load_config();
    if !cfg.schedule_enabled {
        return None;
    }
    let (h, m) = current_local_hm()?;
    let was_enabled = cfg.enabled;
    if reconcile_schedule_at(&mut cfg, h, m) {
        save_config(&cfg);
        if cfg.enabled != was_enabled {
            apply_config_async(&cfg);
            return Some(cfg);
        }
    }
    None
}

pub fn update_config_only(mutate: impl FnOnce(&mut NightLightConfig)) -> NightLightConfig {
    let mut cfg = reload_config_from_disk();
    mutate(&mut cfg);
    save_config(&cfg);
    cfg
}

fn update_and_apply(mutate: impl FnOnce(&mut NightLightConfig)) -> NightLightConfig {
    let cfg = update_config_only(mutate);
    apply_config_async(&cfg);
    cfg
}

impl NightLightConfig {
    fn sync_enabled_with_schedule_at(&mut self, now_hm: Option<(u8, u8)>) {
        self.manual_override_phase = None;
        if self.schedule_enabled
            && let Some((h, m)) = now_hm
        {
            self.enabled = is_in_schedule_window(self, h, m);
        }
    }

    pub fn set_enabled_state_at(&mut self, enabled: bool, now_hm: Option<(u8, u8)>) {
        self.enabled = enabled;
        if self.schedule_enabled
            && let Some((h, m)) = now_hm
        {
            let in_window = is_in_schedule_window(self, h, m);
            self.manual_override_phase = (enabled != in_window).then_some(in_window);
        } else {
            self.manual_override_phase = None;
        }
    }

    pub fn set_enabled_state(&mut self, enabled: bool) {
        self.set_enabled_state_at(enabled, current_local_hm());
    }

    pub fn set_day_temperature_value(&mut self, temp: u32) {
        self.day_temperature = temp.clamp(MIN_DAY_TEMP, MAX_TEMP);
    }

    pub fn set_temperature_value(&mut self, temp: u32) {
        self.temperature = temp.clamp(MIN_NIGHT_TEMP, MAX_TEMP);
    }

    pub fn set_schedule_enabled_state_at(
        &mut self,
        schedule_enabled: bool,
        now_hm: Option<(u8, u8)>,
    ) {
        self.schedule_enabled = schedule_enabled;
        self.sync_enabled_with_schedule_at(now_hm);
    }

    pub fn set_schedule_enabled_state(&mut self, schedule_enabled: bool) {
        self.set_schedule_enabled_state_at(schedule_enabled, current_local_hm());
    }

    pub fn set_schedule_times_value(
        &mut self,
        start_hour: u8,
        start_minute: u8,
        end_hour: u8,
        end_minute: u8,
    ) {
        self.start_hour = start_hour.min(23);
        self.start_minute = start_minute.min(59);
        self.end_hour = end_hour.min(23);
        self.end_minute = end_minute.min(59);
        self.sync_enabled_with_schedule_at(current_local_hm());
    }
}

pub fn set_enabled(enabled: bool) -> NightLightConfig {
    update_and_apply(|cfg| cfg.set_enabled_state(enabled))
}

pub fn set_day_temperature(temp: u32) -> NightLightConfig {
    update_and_apply(|cfg| cfg.set_day_temperature_value(temp))
}

pub fn set_temperature(temp: u32) -> NightLightConfig {
    update_and_apply(|cfg| cfg.set_temperature_value(temp))
}

pub fn set_schedule_enabled(schedule_enabled: bool) -> NightLightConfig {
    update_and_apply(|cfg| cfg.set_schedule_enabled_state(schedule_enabled))
}

pub fn set_schedule_times(
    start_hour: u8,
    start_minute: u8,
    end_hour: u8,
    end_minute: u8,
) -> NightLightConfig {
    update_and_apply(|cfg| {
        cfg.set_schedule_times_value(start_hour, start_minute, end_hour, end_minute);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overnight_window_checks() {
        let cfg = NightLightConfig {
            start_hour: 22,
            start_minute: 0,
            end_hour: 7,
            end_minute: 0,
            ..Default::default()
        };
        assert!(!is_in_schedule_window(&cfg, 21, 59));
        assert!(is_in_schedule_window(&cfg, 22, 0));
        assert!(is_in_schedule_window(&cfg, 23, 30));
        assert!(is_in_schedule_window(&cfg, 0, 0));
        assert!(is_in_schedule_window(&cfg, 6, 59));
        assert!(!is_in_schedule_window(&cfg, 7, 0));
    }

    #[test]
    fn daytime_window_checks() {
        let cfg = NightLightConfig {
            start_hour: 9,
            start_minute: 30,
            end_hour: 18,
            end_minute: 15,
            ..Default::default()
        };
        assert!(!is_in_schedule_window(&cfg, 9, 29));
        assert!(is_in_schedule_window(&cfg, 9, 30));
        assert!(is_in_schedule_window(&cfg, 18, 14));
        assert!(!is_in_schedule_window(&cfg, 18, 15));
    }

    #[test]
    fn manual_override_persists_until_phase_changes() {
        let mut cfg = NightLightConfig {
            enabled: false,
            schedule_enabled: true,
            start_hour: 22,
            start_minute: 0,
            end_hour: 7,
            end_minute: 0,
            manual_override_phase: Some(true),
            ..Default::default()
        };

        assert!(!reconcile_schedule_at(&mut cfg, 23, 0));
        assert!(!cfg.enabled);

        assert!(reconcile_schedule_at(&mut cfg, 7, 0));
        assert!(!cfg.enabled);
        assert_eq!(cfg.manual_override_phase, None);

        assert!(reconcile_schedule_at(&mut cfg, 22, 0));
        assert!(cfg.enabled);
    }

    #[test]
    fn parse_hhmm_variants() {
        assert_eq!(parse_hhmm("22:00"), Some((22, 0)));
        assert_eq!(parse_hhmm("20.08"), Some((20, 8)));
        assert_eq!(parse_hhmm("20,08"), Some((20, 8)));
        assert_eq!(parse_hhmm("20 08"), Some((20, 8)));
        assert_eq!(parse_hhmm("7:05"), Some((7, 5)));
        assert_eq!(parse_hhmm("0730"), Some((7, 30)));
        assert_eq!(parse_hhmm("730"), Some((7, 30)));
        assert_eq!(parse_hhmm("22"), Some((22, 0)));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);
        assert_eq!(parse_hhmm("abc"), None);
    }

    #[test]
    fn parse_hhmm_non_ascii_and_invalid() {
        assert_eq!(parse_hhmm(""), None);
        assert_eq!(parse_hhmm("   "), None);
        assert_eq!(parse_hhmm("привет"), None);
        assert_eq!(parse_hhmm("12:п"), None);
        assert_eq!(parse_hhmm("12:3п"), None);
        assert_eq!(parse_hhmm("١٢:٣٠"), None);
        assert_eq!(parse_hhmm("12：30"), Some((12, 30)));
        assert_eq!(parse_hhmm("12345"), None);
        assert_eq!(parse_hhmm("2400"), None);
        assert_eq!(parse_hhmm("1260"), None);
    }

    #[test]
    fn save_and_load_roundtrip_in_tempdir() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "inerium-nl-test-{}-{}",
            std::process::id(),
            nanos
        ));
        let path = dir.join("night_light.json");

        let cfg = NightLightConfig {
            enabled: true,
            day_temperature: 6000,
            temperature: 3400,
            schedule_enabled: true,
            start_hour: 21,
            start_minute: 30,
            end_hour: 6,
            end_minute: 45,
            manual_override_phase: Some(false),
        };

        save_config_to_path(&path, &cfg);
        assert!(path.is_file());
        let loaded = read_config_from_path(&path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_enabled_and_schedule_state_manage_manual_override() {
        let mut cfg = NightLightConfig {
            schedule_enabled: true,
            start_hour: 22,
            start_minute: 0,
            end_hour: 7,
            end_minute: 0,
            ..Default::default()
        };

        // Inside night window (23:00), disabling sets manual_override_phase = Some(true)
        cfg.set_enabled_state_at(false, Some((23, 0)));
        assert!(!cfg.enabled);
        assert_eq!(cfg.manual_override_phase, Some(true));

        // Re-enabling inside night window clears manual_override_phase
        cfg.set_enabled_state_at(true, Some((23, 0)));
        assert!(cfg.enabled);
        assert_eq!(cfg.manual_override_phase, None);

        // Outside night window (12:00), enabling sets manual_override_phase = Some(false)
        cfg.set_enabled_state_at(true, Some((12, 0)));
        assert!(cfg.enabled);
        assert_eq!(cfg.manual_override_phase, Some(false));

        // Toggling schedule_enabled resets manual_override_phase and syncs enabled with window
        cfg.set_schedule_enabled_state_at(true, Some((12, 0)));
        assert!(!cfg.enabled);
        assert_eq!(cfg.manual_override_phase, None);
    }
}
