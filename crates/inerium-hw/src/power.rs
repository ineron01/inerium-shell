use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread;

static HAS_POWER_PROFILES: AtomicBool = AtomicBool::new(false);
static POWER_PROFILE_TX: OnceLock<Sender<(String, bool)>> = OnceLock::new();

fn init_power_profile_worker() -> Sender<(String, bool)> {
    let (tx, rx) = channel::<(String, bool)>();
    thread::spawn(move || {
        while let Ok(mut item) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                item = newer;
            }
            let (p, msi_ec_present) = item;
            let _ = Command::new("powerprofilesctl").args(["set", &p]).output();
            if msi_ec_present {
                let shift = match p.as_str() {
                    "power-saver" => "eco",
                    "performance" => "turbo",
                    _ => "comfort",
                };
                let shift_path = Path::new("/sys/devices/platform/msi-ec/shift_mode");
                if shift_path.exists() {
                    let _ = fs::write(shift_path, format!("{}\n", shift));
                    crate::cooling::PlatformControl::probe().apply_balanced_fan_curve();
                }
            }
        }
    });
    tx
}

#[derive(Default, Debug, Clone)]
pub struct PowerBackend;

impl PowerBackend {
    pub fn probe() -> Self {
        Self
    }

    pub fn has_power_profiles(&self) -> bool {
        if HAS_POWER_PROFILES.load(Ordering::Acquire) {
            return true;
        }
        let ok = Command::new("powerprofilesctl")
            .arg("get")
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            HAS_POWER_PROFILES.store(true, Ordering::Release);
        }
        ok
    }

    pub fn get_power_profile(&self) -> String {
        if let Ok(output) = Command::new("powerprofilesctl").arg("get").output() {
            let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
        "balanced".to_string()
    }

    pub fn set_power_profile(&self, profile: &str, msi_ec_present: bool) {
        let tx = POWER_PROFILE_TX.get_or_init(init_power_profile_worker);
        let _ = tx.send((profile.to_string(), msi_ec_present));
    }
}
