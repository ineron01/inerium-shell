//! Native `inerium init [--dry-run] [--no-systemd]` implementation.

pub mod configs;
pub mod hw;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use inerium_i18n::tr;

pub const CURRENT_STATE_VERSION: u32 = 7;

pub struct InitOptions {
    pub dry_run: bool,
    pub no_systemd: bool,
}

/// Resolves the Inerium state directory (`$XDG_STATE_HOME/inerium`, fallback `~/.local/state/inerium`).
pub fn state_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_STATE_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("inerium");
        }
    }
    inerium_hw::sysfs::home_dir().join(".local/state/inerium")
}

/// Reads the persisted schema version from `state_dir/state_version`.
pub fn read_state_version(state_dir: &Path) -> Option<u32> {
    fs::read_to_string(state_dir.join("state_version"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

/// Atomically writes `state_dir/state_version`, or logs `[CREATE]` when `dry_run` is true.
pub fn write_state_version(state_dir: &Path, version: u32, dry_run: bool) -> Result<(), String> {
    let path = state_dir.join("state_version");
    if dry_run {
        println!("[CREATE] {} ({version})", path.display());
        return Ok(());
    }
    fs::create_dir_all(state_dir).map_err(|e| format!("mkdir {}: {e}", state_dir.display()))?;
    let tmp = state_dir.join(format!(".state_version.tmp.{}", std::process::id()));
    fs::write(&tmp, format!("{version}\n"))
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), path.display())
    })?;
    Ok(())
}

const USER_UNITS_ENABLE: &[&str] = &[
    "cliphist.service",
    "cliphist-images.service",
    "hyprpaper.service",
    "hypridle.service",
    "inerium-bar.service",
    "inerium-polkit.service",
    "inerium-popups.service",
    "inerium-updates.timer",
    "inerium-notify.service",
];

const USER_UNITS_MASK: &[&str] = &[
    "hyprpolkitagent.service",
    "at-spi2-registryd.service",
    "at-spi-dbus-bus.service",
];

/// Resolves the root directory containing `config/`, `themes/`, and assets:
/// `$INERIUM_SHELL_DIR` -> dev repository root -> `/usr/share/inerium-shell`.
pub fn resolve_asset_root() -> Option<PathBuf> {
    if let Some(val) = env::var_os("INERIUM_SHELL_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(val);
        if p.join("config").is_dir() {
            return Some(p);
        }
    }

    if let Ok(exe) = env::current_exe() {
        let mut cur = fs::canonicalize(&exe).unwrap_or(exe);
        while let Some(parent) = cur.parent() {
            if parent.join("config").is_dir() && parent.join("Cargo.toml").is_file() {
                return Some(parent.to_path_buf());
            }
            cur = parent.to_path_buf();
        }
    }

    let sys = PathBuf::from("/usr/share/inerium-shell");
    if sys.join("config").is_dir() {
        return Some(sys);
    }

    None
}

fn ensure_zone2_theme(cfg_dir: &Path, dry_run: bool) {
    let cur_json = cfg_dir.join("inerium/current.json");
    let hypr_colors_ok = inerium_theme::hypr_colors_lua_path().is_file()
        || cfg_dir.join("hypr/config/colors.lua").is_file();
    let theme_files_ok = cur_json.is_file() && hypr_colors_ok;

    if theme_files_ok {
        if dry_run {
            println!("[SKIP existing] Zone 2 theme files");
        }
        return;
    }

    let theme_id = inerium_theme::get_current_theme_id();
    if dry_run {
        println!("[CREATE] Zone 2 theme tokens for '{theme_id}'");
    } else if let Err(e) = inerium_theme::set_theme_by_id(&theme_id) {
        eprintln!("[WARN] Failed to apply theme '{theme_id}': {e}");
    }
}

fn enable_systemd_units(root: &Path, cfg_dir: &Path, opts: &InitOptions) {
    if opts.no_systemd || opts.dry_run {
        return;
    }

    // Ensure user unit symlinks exist when running from repo / non-packaged setup
    let units_src = root.join("config/systemd/user");
    let units_dst = cfg_dir.join("systemd/user");
    let sys_units_dir = Path::new("/usr/lib/systemd/user");
    if units_src.is_dir() && fs::create_dir_all(&units_dst).is_ok() {
        for sub in ["hypridle.service.d"] {
            if let Ok(entries) = fs::read_dir(units_src.join(sub)) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    if sys_units_dir.join(sub).join(&name).exists() {
                        continue;
                    }
                    let _ = fs::create_dir_all(units_dst.join(sub));
                    let dst = units_dst.join(sub).join(&name);
                    if !dst.exists() && !dst.is_symlink() {
                        let _ = std::os::unix::fs::symlink(entry.path(), &dst);
                    }
                }
            }
        }
        if let Ok(entries) = fs::read_dir(&units_src) {
            for entry in entries.flatten() {
                let p = entry.path();
                let name = entry.file_name();
                let name_s = name.to_string_lossy();
                if name_s == "gdrive.service" || name_s == "inerium-rclone@.service" {
                    continue;
                }
                if sys_units_dir.join(&name).exists() {
                    continue;
                }
                if p.is_file() {
                    let dst = units_dst.join(&name);
                    if !dst.exists() && !dst.is_symlink() {
                        let _ = std::os::unix::fs::symlink(&p, &dst);
                    }
                }
            }
        }
    }

    let has_dbus = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
        .is_ok_and(|o| o.status.success());

    if !has_dbus {
        println!(
            "[WARN] {}",
            tr(
                "systemd --user D-Bus session unavailable; skipping unit enable",
                "Пользовательская D-Bus сессия systemd недоступна; пропуск включения юнитов"
            )
        );
        return;
    }

    let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).status();
    let _ = Command::new("systemctl")
        .args(["--user", "mask"])
        .args(USER_UNITS_MASK)
        .status();
    for &unit in USER_UNITS_ENABLE {
        let _ = Command::new("systemctl")
            .args(["--user", "enable", unit])
            .status();
    }
}

pub fn run_init_with_root(opts: &InitOptions, root: &Path) -> Result<(), String> {
    let home = inerium_hw::sysfs::home_dir();
    let cfg_dir = inerium_hw::sysfs::config_dir();
    let data_dir = inerium_hw::sysfs::data_dir();

    configs::sync_zone1(root, &cfg_dir, opts.dry_run)?;
    let z3 = configs::deploy_zone3_configs(root, &cfg_dir, &home, opts.dry_run)?;
    configs::deploy_conditional_addons(root, &cfg_dir, opts.dry_run, crate::desktop::command_in_path)?;
    configs::deploy_assets_with_sentinels(root, &cfg_dir, &data_dir, opts.dry_run)?;
    hw::detect_and_generate_overlays(&cfg_dir, z3.input_created, z3.monitors_created, opts.dry_run)?;

    ensure_zone2_theme(&cfg_dir, opts.dry_run);
    enable_systemd_units(root, &cfg_dir, opts);
    write_state_version(&state_dir(), CURRENT_STATE_VERSION, opts.dry_run)?;

    Ok(())
}

pub fn run_sync(args: &[String]) {
    let opts = configs::SyncOptions {
        dry_run: args.iter().any(|a| a == "--dry-run"),
    };

    let Some(root) = resolve_asset_root() else {
        eprintln!(
            "[inerium] {}",
            tr(
                "Error: asset root not found ($INERIUM_SHELL_DIR or /usr/share/inerium-shell).",
                "Ошибка: каталог ассетов не найден ($INERIUM_SHELL_DIR или /usr/share/inerium-shell)."
            )
        );
        std::process::exit(1);
    };

    let home = inerium_hw::sysfs::home_dir();
    let cfg_dir = inerium_hw::sysfs::config_dir();
    let data_dir = inerium_hw::sysfs::data_dir();

    match configs::sync_builtin_assets(&root, &cfg_dir, &data_dir, &home, &opts) {
        Ok(report) => println!("{}", report.format_text(opts.dry_run)),
        Err(e) => {
            eprintln!("[inerium] sync failed: {e}");
            std::process::exit(1);
        }
    }
}

pub fn run_init(args: &[String]) {
    let opts = InitOptions {
        dry_run: args.iter().any(|a| a == "--dry-run"),
        no_systemd: args.iter().any(|a| a == "--no-systemd"),
    };

    let Some(root) = resolve_asset_root() else {
        eprintln!(
            "[inerium] {}",
            tr(
                "Error: asset root not found ($INERIUM_SHELL_DIR or /usr/share/inerium-shell).",
                "Ошибка: каталог ассетов не найден ($INERIUM_SHELL_DIR или /usr/share/inerium-shell)."
            )
        );
        std::process::exit(1);
    };

    if let Err(e) = run_init_with_root(&opts, &root) {
        eprintln!("[inerium] init failed: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(super) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) struct EnvGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        vars: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvGuard {
        pub(super) fn set(pairs: &[(&'static str, &Path)]) -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut vars = Vec::new();
            for &(k, v) in pairs {
                vars.push((k, env::var_os(k)));
                unsafe { env::set_var(k, v) };
            }
            vars.push((
                "HYPRLAND_INSTANCE_SIGNATURE",
                env::var_os("HYPRLAND_INSTANCE_SIGNATURE"),
            ));
            unsafe { env::remove_var("HYPRLAND_INSTANCE_SIGNATURE") };
            Self { _lock: lock, vars }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, old) in self.vars.drain(..) {
                match old {
                    Some(v) => unsafe { env::set_var(k, v) },
                    None => unsafe { env::remove_var(k) },
                }
            }
        }
    }

    #[test]
    fn test_init_three_zone_ownership_and_dry_run() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let base = env::temp_dir().join(format!("inerium-init-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);

        // 1. Dry-run leaves empty HOME untouched
        let dry_home = base.join("dry_home");
        fs::create_dir_all(&dry_home).unwrap();
        {
            let cfg = dry_home.join(".config");
            let data = dry_home.join(".local/share");
            let state = dry_home.join(".local/state");
            let _g = EnvGuard::set(&[
                ("HOME", &dry_home),
                ("XDG_CONFIG_HOME", &cfg),
                ("XDG_DATA_HOME", &data),
                ("XDG_STATE_HOME", &state),
            ]);
            run_init_with_root(
                &InitOptions {
                    dry_run: true,
                    no_systemd: true,
                },
                repo_root,
            )
            .unwrap();
            assert!(!cfg.exists(), "dry-run must not create ~/.config");
            assert!(
                !state.join("inerium/state_version").exists(),
                "dry-run must not create state_version"
            );
        }

        // 2. First init creates Zone 1, Zone 3, templates, sentinels, and Zone 2
        let home = base.join("home");
        let cfg = home.join(".config");
        let data = home.join(".local/share");
        let state = home.join(".local/state");
        fs::create_dir_all(&home).unwrap();
        {
            let _g = EnvGuard::set(&[
                ("HOME", &home),
                ("XDG_CONFIG_HOME", &cfg),
                ("XDG_DATA_HOME", &data),
                ("XDG_STATE_HOME", &state),
            ]);
            run_init_with_root(
                &InitOptions {
                    dry_run: false,
                    no_systemd: true,
                },
                repo_root,
            )
            .unwrap();

            assert_eq!(
                read_state_version(&state.join("inerium")),
                Some(CURRENT_STATE_VERSION)
            );

            assert!(cfg.join("hypr/inerium/rules.lua").is_file());
            assert!(cfg.join("kitty/kitty.conf").is_file());
            assert!(cfg.join("hypr/hyprpaper.conf").is_file());
            assert!(data.join("inerium/wallpapers/.wallpapers_initialized").is_file());
            assert!(cfg.join("inerium/current.json").is_file());
            assert!(cfg.join("inerium/generated/colors.lua").is_file());
            assert!(!cfg.join("waybar").exists());

            // Modify Zone 3 user file and tamper with Zone 1
            fs::write(cfg.join("kitty/kitty.conf"), "# user custom kitty\n").unwrap();
            fs::write(cfg.join("hypr/inerium/rules.lua"), "-- stale\n").unwrap();

            // 3. Second init preserves Zone 3, but updates Zone 1
            run_init_with_root(
                &InitOptions {
                    dry_run: false,
                    no_systemd: true,
                },
                repo_root,
            )
            .unwrap();

            assert_eq!(
                fs::read_to_string(cfg.join("kitty/kitty.conf")).unwrap(),
                "# user custom kitty\n"
            );
            assert_ne!(
                fs::read_to_string(cfg.join("hypr/inerium/rules.lua")).unwrap(),
                "-- stale\n"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }
}
