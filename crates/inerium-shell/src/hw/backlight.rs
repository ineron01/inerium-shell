use std::process::Command;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;

pub use inerium_hw::backlight::has_external_monitor;

// -------------------------------------------------------------
// DDC/CI (External Monitor via ddcutil)
// -------------------------------------------------------------
enum DdcCmd {
    Set(u32),
}

static DDC_TX: OnceLock<Sender<DdcCmd>> = OnceLock::new();
static DDC_CACHE: Mutex<u32> = Mutex::new(50);
static DDC_BUS: Mutex<Option<String>> = Mutex::new(None);

fn detect_ddc_bus() -> Option<String> {
    let output = Command::new("ddcutil")
        .args(["detect", "--terse"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout);
    for line in s.lines() {
        if let Some(pos) = line.find("/dev/i2c-") {
            let num: String = line[pos + 9..]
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

fn get_ddc_bus() -> Option<String> {
    if let Ok(guard) = DDC_BUS.lock()
        && let Some(ref bus) = *guard
    {
        return Some(bus.clone());
    }
    let detected = detect_ddc_bus()?;
    if let Ok(mut guard) = DDC_BUS.lock() {
        *guard = Some(detected.clone());
    }
    Some(detected)
}

fn invalidate_ddc_bus() {
    if let Ok(mut guard) = DDC_BUS.lock() {
        *guard = None;
    }
}

fn init_ddc_worker() -> Sender<DdcCmd> {
    let (tx, rx) = channel::<DdcCmd>();
    thread::spawn(move || {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                DdcCmd::Set(mut val) => {
                    while let Ok(DdcCmd::Set(newer)) = rx.try_recv() {
                        val = newer;
                    }
                    let Some(bus) = get_ddc_bus() else {
                        continue;
                    };
                    let ok = Command::new("ddcutil")
                        .args(["setvcp", "10", &val.to_string(), "--bus", &bus])
                        .output()
                        .is_ok_and(|o| o.status.success());
                    if ok {
                        if let Ok(mut g) = DDC_CACHE.lock() {
                            *g = val;
                        }
                    } else {
                        invalidate_ddc_bus();
                    }
                }
            }
        }
    });
    tx
}

pub fn get_cached_ddc_brightness() -> u32 {
    DDC_CACHE.lock().map(|g| *g).unwrap_or(50)
}

pub fn refresh_ddc_brightness_async() {
    if !has_external_monitor() {
        return;
    }
    thread::spawn(move || {
        let Some(bus) = get_ddc_bus() else {
            return;
        };
        if let Ok(output) = Command::new("ddcutil")
            .args(["getvcp", "10", "--bus", &bus, "--brief"])
            .output()
        {
            if !output.status.success() {
                invalidate_ddc_bus();
                return;
            }
            let s = String::from_utf8_lossy(&output.stdout);
            let parts: Vec<&str> = s.split_whitespace().collect();
            if parts.len() >= 4
                && let Ok(v) = parts[3].parse::<u32>()
            {
                if let Ok(mut g) = DDC_CACHE.lock() {
                    *g = v;
                }
                glib::MainContext::default().invoke(move || {
                    crate::views::control_center::on_ddc_updated(v);
                });
            }
        }
    });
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
