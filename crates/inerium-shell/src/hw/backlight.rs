#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

use std::process::Command;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

pub use inerium_hw::backlight::has_external_monitor;

// -------------------------------------------------------------
// DDC/CI (External Monitor via ddcutil)
// -------------------------------------------------------------
enum DdcCmd {
    Set(u32),
    Refresh,
}

static DDC_TX: OnceLock<Sender<DdcCmd>> = OnceLock::new();
static DDC_CACHE: Mutex<u32> = Mutex::new(50);
static DDC_BUS: Mutex<Option<String>> = Mutex::new(None);
static DDC_NEG_CACHE_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

const DDC_NEG_CACHE_TTL: Duration = Duration::from_secs(30);

pub(crate) fn parse_ddc_bus(output: &str) -> Option<String> {
    let mut in_valid_display = false;
    for line in output.lines() {
        let trimmed = line.trim_start();
        if !line.starts_with(char::is_whitespace) && !trimmed.is_empty() {
            in_valid_display = trimmed
                .strip_prefix("Display ")
                .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_ascii_digit()));
        }
        if in_valid_display && let Some((_, rest)) = line.split_once("/dev/i2c-") {
            let num: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if !num.is_empty() {
                return Some(num);
            }
        }
    }
    None
}

fn detect_ddc_bus() -> Option<String> {
    let output = Command::new("ddcutil")
        .args(["detect", "--terse"])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout);
    parse_ddc_bus(&s)
}

fn get_ddc_bus() -> Option<String> {
    {
        let guard = DDC_BUS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref bus) = *guard {
            return Some(bus.clone());
        }
    }
    {
        let neg = DDC_NEG_CACHE_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = *neg
            && Instant::now() < until
        {
            return None;
        }
    }
    match detect_ddc_bus() {
        Some(detected) => {
            *DDC_BUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(detected.clone());
            *DDC_NEG_CACHE_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            Some(detected)
        }
        None => {
            *DDC_NEG_CACHE_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(Instant::now() + DDC_NEG_CACHE_TTL);
            None
        }
    }
}

fn invalidate_ddc_bus() {
    *DDC_BUS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn parse_ddc_getvcp_brief(output: &str) -> Option<u32> {
    let mut parts = output.split_whitespace();
    let cur = parts.nth(3).and_then(|s| s.parse::<u32>().ok())?;
    let pct = if let Some(max) = parts.next().and_then(|s| s.parse::<u32>().ok())
        && max > 0
        && max != 100
    {
        ((cur as f64 / max as f64) * 100.0).round() as u32
    } else {
        cur
    };
    Some(pct.clamp(0, 100))
}

fn apply_ddc_set(val: u32) {
    let Some(bus) = get_ddc_bus() else {
        return;
    };
    let ok = Command::new("ddcutil")
        .args(["setvcp", "10", &val.to_string(), "--bus", &bus])
        .env("LC_ALL", "C")
        .output()
        .is_ok_and(|o| o.status.success());
    if ok {
        *DDC_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = val;
    } else {
        invalidate_ddc_bus();
    }
}

fn perform_ddc_refresh() {
    let Some(bus) = get_ddc_bus() else {
        return;
    };
    if let Ok(output) = Command::new("ddcutil")
        .args(["getvcp", "10", "--bus", &bus, "--brief"])
        .env("LC_ALL", "C")
        .output()
    {
        if !output.status.success() {
            invalidate_ddc_bus();
            return;
        }
        let s = String::from_utf8_lossy(&output.stdout);
        if let Some(v) = parse_ddc_getvcp_brief(&s) {
            *DDC_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = v;
            glib::MainContext::default().invoke(move || {
                crate::notify_control_center(
                    crate::views::control_center::ControlCenterMsg::DdcUpdated(v),
                );
            });
        }
    }
}

fn init_ddc_worker() -> Sender<DdcCmd> {
    let (tx, rx) = channel::<DdcCmd>();
    thread::spawn(move || {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                DdcCmd::Set(mut val) => {
                    while let Ok(newer) = rx.try_recv() {
                        if let DdcCmd::Set(v) = newer {
                            val = v;
                        }
                    }
                    apply_ddc_set(val);
                }
                DdcCmd::Refresh => {
                    let mut pending_set = None;
                    while let Ok(newer) = rx.try_recv() {
                        if let DdcCmd::Set(v) = newer {
                            pending_set = Some(v);
                        }
                    }
                    if let Some(val) = pending_set {
                        apply_ddc_set(val);
                    } else {
                        perform_ddc_refresh();
                    }
                }
            }
        }
    });
    tx
}

pub fn get_cached_ddc_brightness() -> u32 {
    *DDC_CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn refresh_ddc_brightness_async() {
    if !has_external_monitor() {
        return;
    }
    let tx = DDC_TX.get_or_init(init_ddc_worker);
    let _ = tx.send(DdcCmd::Refresh);
}

#[allow(dead_code)]
pub fn get_ddc_brightness() -> u32 {
    get_cached_ddc_brightness()
}

pub fn set_ddc_brightness_async(val: u32) {
    if !has_external_monitor() {
        return;
    }
    let tx = DDC_TX.get_or_init(init_ddc_worker);
    let _ = tx.send(DdcCmd::Set(val.clamp(0, 100)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ddc_bus_ignores_invalid_display_before_and_after() {
        let sample_before = "\
Invalid display
   I2C bus:             /dev/i2c-5
   DRM connector:       card2-eDP-2
   Monitor:             AUO:1234

Display 1
   I2C bus:             /dev/i2c-7
   DRM connector:       card2-HDMI-A-1
   Monitor:             DEL:Dell U2723QE
";
        assert_eq!(parse_ddc_bus(sample_before).as_deref(), Some("7"));

        let sample_after = "\
Display 1
   DRM connector:       card2-HDMI-A-1

Invalid display
   I2C bus:             /dev/i2c-5
   DRM connector:       card2-eDP-2
";
        assert_eq!(parse_ddc_bus(sample_after), None);
    }
}
