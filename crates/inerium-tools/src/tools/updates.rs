//! Inerium Dragon — Native Rust Updates Checker & Cache Manager
//! - Checks official repos via `checkupdates` and AUR via `paru -Qua`
//! - Fast cache in /run/user/<uid>/inerium-updates-cache.json
//! - Instant read (< 1ms) for Center of Control and scripts

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use inerium_tools::ipc::PidRegistry;
use inerium_tools::sys::posix::SIGUSR1;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeHelper {
    Paru,
    Yay,
    Pacman,
}

impl UpgradeHelper {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paru => "paru",
            Self::Yay => "yay",
            Self::Pacman => "pacman",
        }
    }

    pub fn shell_cmd(self) -> &'static str {
        match self {
            Self::Paru => "paru",
            Self::Yay => "yay",
            Self::Pacman => "sudo pacman -Syu",
        }
    }
}

pub fn detect_upgrade_helper_with(exists: impl Fn(&str) -> bool) -> Option<UpgradeHelper> {
    if exists("paru") {
        Some(UpgradeHelper::Paru)
    } else if exists("yay") {
        Some(UpgradeHelper::Yay)
    } else if exists("pacman") {
        Some(UpgradeHelper::Pacman)
    } else {
        None
    }
}

pub fn detect_upgrade_helper() -> Option<UpgradeHelper> {
    detect_upgrade_helper_with(crate::desktop::command_in_path)
}

pub fn has_arch_update_tools() -> bool {
    crate::desktop::command_in_path("pacman") && crate::desktop::command_in_path("checkupdates")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdatesCache {
    pub total: usize,
    pub repo: usize,
    pub aur: usize,
    pub timestamp: u64,
    pub sample_packages: Vec<String>,
}

pub fn get_cache_path() -> PathBuf {
    crate::sys::runtime_dir().join("inerium-updates-cache.json")
}

pub fn read_cache() -> Option<UpdatesCache> {
    let path = get_cache_path();
    if let Ok(data) = fs::read_to_string(&path)
        && let Ok(cache) = serde_json::from_str::<UpdatesCache>(&data)
    {
        return Some(cache);
    }
    None
}

struct UpdatesLockGuard(PathBuf);

impl Drop for UpdatesLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn acquire_updates_lock() -> Option<UpdatesLockGuard> {
    let lock_path = crate::sys::runtime_dir().join("inerium-updates.lock");
    for attempt in 0..2 {
        match OpenOptions::new().write(true).create_new(true).open(&lock_path) {
            Ok(_) => return Some(UpdatesLockGuard(lock_path)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && attempt == 0 => {
                let is_stale = fs::metadata(&lock_path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|modified| SystemTime::now().duration_since(modified).ok())
                    .is_some_and(|elapsed| elapsed.as_secs() > 150);
                if is_stale {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    None
}

pub fn perform_check() -> UpdatesCache {
    if !has_arch_update_tools() {
        return UpdatesCache::default();
    }

    let Some(_lock) = acquire_updates_lock() else {
        return read_cache().unwrap_or_default();
    };

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut repo_pkgs = Vec::new();
    if let Ok(output) = Command::new("timeout")
        .env("LC_ALL", "C")
        .args(["60", "checkupdates"])
        .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                let pkg = trimmed.split_whitespace().next().unwrap_or(trimmed);
                repo_pkgs.push(pkg.to_string());
            }
        }
    }

    let mut aur_pkgs = Vec::new();
    let aur_helper = match detect_upgrade_helper() {
        Some(UpgradeHelper::Paru) => Some("paru"),
        Some(UpgradeHelper::Yay) => Some("yay"),
        _ => None,
    };
    if let Some(helper) = aur_helper
        && let Ok(output) = Command::new("timeout")
            .env("LC_ALL", "C")
            .args(["60", helper, "-Qua"])
            .output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                let pkg = trimmed.split_whitespace().next().unwrap_or(trimmed);
                aur_pkgs.push(pkg.to_string());
            }
        }
    }

    let repo_count = repo_pkgs.len();
    let aur_count = aur_pkgs.len();
    let total = repo_count + aur_count;

    let mut sample = Vec::new();
    for p in repo_pkgs.iter().take(5) {
        sample.push(p.clone());
    }
    for p in aur_pkgs.iter().take(3) {
        sample.push(format!("{} (aur)", p));
    }

    let cache = UpdatesCache {
        total,
        repo: repo_count,
        aur: aur_count,
        timestamp: now,
        sample_packages: sample,
    };

    let cache_path = get_cache_path();
    if let Ok(serialized) = serde_json::to_string(&cache) {
        let tmp = cache_path.with_extension(format!("json.tmp.{}", std::process::id()));
        if fs::write(&tmp, serialized).is_ok() && fs::rename(&tmp, &cache_path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }

    let _ = PidRegistry::notify_all("updates", SIGUSR1);

    cache
}

pub fn run(args: &[String]) {
    if args.iter().any(|a| a == "--check" || a == "-c") {
        let res = perform_check();
        println!("{}", res.total);
        return;
    }

    if args.iter().any(|a| a == "--json") {
        let cache = read_cache().unwrap_or_else(|| {
            // If cache doesn't exist, trigger check in background or synchronously
            perform_check()
        });
        if let Ok(s) = serde_json::to_string_pretty(&cache) {
            println!("{}", s);
        }
        return;
    }

    // Default: read cache or print 0 if missing (non-blocking)
    if let Some(c) = read_cache() {
        println!("{}", c.total);
    } else {
        println!("0");
        // Start background check so next time it's available
        let _ = Command::new(&args[0]).arg("--check").spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_upgrade_helper_with() {
        assert_eq!(
            detect_upgrade_helper_with(|c| matches!(c, "paru" | "yay" | "pacman")),
            Some(UpgradeHelper::Paru)
        );
        assert_eq!(
            detect_upgrade_helper_with(|c| matches!(c, "yay" | "pacman")),
            Some(UpgradeHelper::Yay)
        );
        assert_eq!(
            detect_upgrade_helper_with(|c| c == "pacman"),
            Some(UpgradeHelper::Pacman)
        );
        assert_eq!(detect_upgrade_helper_with(|_| false), None);
    }
}
