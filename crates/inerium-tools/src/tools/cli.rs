//! Unified `inerium` CLI command (multicall tool in `inerium-ctl`).

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use inerium_i18n::tr;

use super::check::run_check;
use super::theme;

fn is_system_package_install() -> bool {
    env::current_exe()
        .ok()
        .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)))
        .is_some_and(|p| p.starts_with("/usr/bin"))
}

pub(super) fn is_repo_root(path: &Path) -> bool {
    path.join("Cargo.toml").is_file() && path.join("config/hypr/hyprland.lua").is_file()
}

pub(super) fn find_repo_dir() -> Option<PathBuf> {
    for var in ["INERIUM_SHELL_DIR", "INERIUM_DESKTOP_DIR"] {
        if let Some(val) = env::var_os(var).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(val);
            if is_repo_root(&p) {
                return Some(p);
            }
        }
    }

    let home = inerium_hw::sysfs::home_dir();
    let xdg_data = inerium_hw::sysfs::data_dir();

    let candidates = [
        xdg_data.join("inerium/shell"),
        xdg_data.join("inerium-shell"),
        home.join("inerium-shell"),
        home.join("Repos/inerium-shell"),
    ];
    candidates.into_iter().find(|p| is_repo_root(p))
}

fn is_dev_env_value(val: Option<&str>) -> bool {
    matches!(val, Some(v) if !v.is_empty() && v != "0")
}

pub fn resolve_canonical_distro_id(input: &str) -> Option<&'static str> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return Some("auto");
    }
    let glyph = inerium_tools::bar::resolve_distro_glyph(trimmed)?;
    inerium_tools::bar::DISTRO_ICONS
        .iter()
        .find(|&&(_, g, _)| g == glyph)
        .map(|&(id, _, _)| id)
}

fn cmd_distro(args: &[String]) {
    let target = args.first().map(|s| s.as_str()).unwrap_or("");
    if target.is_empty() || target == "list" || target == "-l" {
        let mut out = String::from(tr(
            "Available distro icons for Inerium panel:\n",
            "Доступные иконки дистрибутивов для панели Inerium:\n",
        ));
        for &(id, glyph, label) in inerium_tools::bar::DISTRO_ICONS {
            out.push_str(&format!("  {id:<12} {glyph}  {label}\n"));
        }
        out.push_str(tr(
            "\nSet with: inerium distro <name> (or 'auto' for auto-detection)",
            "\nУстановить: inerium distro <имя> (или 'auto' для автоопределения)",
        ));
        println!("{out}");
        return;
    }

    let Some(canonical_id) = resolve_canonical_distro_id(target) else {
        eprintln!(
            "{}: '{}' ({})",
            tr("Error: unknown distro", "Ошибка: неизвестный дистрибутив"),
            target,
            tr("run 'inerium distro list'", "запустите 'inerium distro list'")
        );
        process::exit(1);
    };

    if let Err(e) =
        inerium_tools::bar::update_bar_distro_icon_in(&inerium_tools::bar::bar_toml_path(), canonical_id)
    {
        eprintln!("[inerium] {e}");
        process::exit(1);
    }

    let _ = inerium_tools::bar::send_bar_command("reload-bar");
    println!(
        "[inerium] {}: {} ({})",
        tr(
            "Panel distro icon updated",
            "Иконка дистрибутива на панели обновлена"
        ),
        inerium_tools::bar::resolve_distro_glyph(canonical_id).unwrap_or("󰣇"),
        canonical_id
    );
}

fn cmd_status() {
    let cfg_dir = inerium_hw::sysfs::config_dir();
    let data_dir = inerium_hw::sysfs::data_dir();
    let repo_dir = find_repo_dir();
    let pkg_mode = is_system_package_install();

    let git_rev = repo_dir.as_ref().and_then(|r| {
        Command::new("git")
            .args(["-C", &r.to_string_lossy(), "rev-parse", "--short", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    });

    let version = match git_rev {
        Some(ref rev) => format!("v{} ({rev})", env!("CARGO_PKG_VERSION")),
        None => format!("v{}", env!("CARGO_PKG_VERSION")),
    };

    let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".to_string());
    let wayland = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "no socket".to_string());
    let active_theme = inerium_theme::get_current_theme_id();

    let has_greetd = Path::new("/etc/greetd/inerium-greeter.json").is_file()
        || fs::read_to_string("/etc/greetd/config.toml")
            .is_ok_and(|c| c.contains("inerium-greeter"));
    let has_novpn = crate::desktop::command_in_path("novpn");
    let has_gdrive = cfg_dir.join("systemd/user/gdrive.service").is_file()
        || Path::new("/usr/lib/systemd/user/gdrive.service").is_file();
    let has_dolphin =
        Path::new("/usr/share/kio/servicemenus/converter-document.desktop").is_file()
            || data_dir
                .join("kio/servicemenus/converter-document.desktop")
                .is_file();
    let has_msi = Path::new("/usr/lib/systemd/system/msi-fan-regulator.service").is_file()
        || Path::new("/etc/systemd/system/msi-fan-regulator.service").is_file()
        || Path::new("/usr/lib/modules-load.d/msi-fan-regulator.conf").is_file()
        || Path::new("/usr/lib/modules-load.d/msi-ec.conf").is_file()
        || Path::new("/etc/modules-load.d/msi-ec.conf").is_file();

    let mark = |b: bool| if b { "✓" } else { " " };

    println!(
        "{}",
        tr(
            "=== Inerium Shell — System Status ===",
            "=== Inerium Shell — Состояние системы ==="
        )
    );
    println!(
        "{:<20} {}",
        tr("Install mode:", "Режим установки:"),
        if pkg_mode { "pacman/AUR (/usr/bin)" } else { "local/repo (~/.local/bin)" }
    );
    println!("{:<20} {}", tr("Version:", "Версия:"), version);
    if let Some(ref r) = repo_dir {
        println!("{:<20} {}", tr("Repository:", "Каталог:"), r.display());
    }
    println!(
        "{:<20} {} ({})",
        tr("Wayland session:", "Сессия Wayland:"),
        desktop,
        wayland
    );
    println!("{:<20} {}", tr("Active theme:", "Активная тема:"), active_theme);
    println!("\n{}", tr("Installed modules:", "Установленные модули:"));
    println!("  [{}] Greetd (inerium-greeter)", mark(has_greetd));
    println!(
        "  [{}] {}",
        mark(has_novpn),
        tr("noVPN (Network Isolation)", "noVPN (Сетевая изоляция)")
    );
    println!("  [{}] Google Drive (rclone)", mark(has_gdrive));
    println!("  [{}] Dolphin Converter", mark(has_dolphin));
    println!(
        "  [{}] {}",
        mark(has_msi),
        tr("MSI Cooling (msi-ec)", "Охлаждение MSI (msi-ec)")
    );
}

fn cmd_update(args: &[String]) {
    let auto_yes = args.iter().any(|a| a == "-y" || a == "--noconfirm");
    if !auto_yes
        && (!io::stdin().is_terminal() || !io::stdout().is_terminal())
        && (env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some())
        && let Some(term) = crate::desktop::resolve_terminal()
    {
        let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("inerium"));
        let script = "\"$0\" update \"$@\" || { echo; echo \"Update failed / Ошибка обновления. Press Enter to exit / Нажмите Enter...\"; read -r; }";
        let mut exec_args: Vec<String> = vec![
            "bash".to_string(),
            "-c".to_string(),
            script.to_string(),
            exe.to_string_lossy().into_owned(),
        ];
        exec_args.extend(args.iter().cloned());
        let exec_refs: Vec<&str> = exec_args.iter().map(String::as_str).collect();
        let term_args =
            crate::desktop::build_terminal_args(&term, Some("Inerium Update"), &exec_refs);
        let _ = Command::new(&term).args(&term_args).exec();
    }

    if is_system_package_install() {
        println!(
            "{}",
            tr(
                "[inerium] Installation is managed by pacman/AUR (/usr/bin).",
                "[inerium] Установка управляется пакетом pacman/AUR (/usr/bin)."
            )
        );
        match super::updates::detect_upgrade_helper() {
            Some(helper) => {
                let cmd_label = match helper {
                    super::updates::UpgradeHelper::Paru => "paru -Syu",
                    super::updates::UpgradeHelper::Yay => "yay -Syu",
                    super::updates::UpgradeHelper::Pacman => "sudo pacman -Syu",
                };
                let confirmed = if auto_yes {
                    true
                } else {
                    print!(
                        "{} [y/N]: ",
                        tr("Run '{cmd}' now?", "Запустить '{cmd}' сейчас?").replace("{cmd}", cmd_label)
                    );
                    let _ = io::stdout().flush();
                    let mut input = String::new();
                    io::stdin().read_line(&mut input).is_ok()
                        && matches!(
                            input.trim().to_ascii_lowercase().as_str(),
                            "y" | "yes" | "д" | "да"
                        )
                };

                if confirmed {
                    let status = match helper {
                        super::updates::UpgradeHelper::Paru => Command::new("paru").arg("-Syu").status(),
                        super::updates::UpgradeHelper::Yay => Command::new("yay").arg("-Syu").status(),
                        super::updates::UpgradeHelper::Pacman => {
                            Command::new("sudo").args(["pacman", "-Syu"]).status()
                        }
                    };
                    if !status.is_ok_and(|s| s.success()) {
                        eprintln!(
                            "[inerium] {}",
                            tr("{cmd} failed.", "{cmd} завершился с ошибкой.")
                                .replace("{cmd}", cmd_label)
                        );
                        process::exit(1);
                    }
                }
            }
            None => {
                eprintln!(
                    "[inerium] {}",
                    tr(
                        "No supported package manager (paru/yay/pacman) found.",
                        "Поддерживаемый пакетный менеджер (paru/yay/pacman) не найден."
                    )
                );
            }
        }
        let code = run_check(false, false);
        if code != 0 {
            process::exit(code);
        }
        return;
    }

    let Some(repo_dir) = find_repo_dir() else {
        eprintln!(
            "{}",
            tr(
                "[inerium] Error: Inerium Shell repository directory not found.\n          Install from the [inerium] pacman repository (sudo pacman -Syu) or via bootstrap.sh.",
                "[inerium] Ошибка: Каталог репозитория Inerium Shell не найден.\n          Установите из pacman-репозитория [inerium] (sudo pacman -Syu) или через bootstrap.sh."
            )
        );
        process::exit(1);
    };

    println!(
        "[inerium] {} {}...",
        tr("Checking repository updates in", "Проверка обновлений репозитория в"),
        repo_dir.display()
    );

    if repo_dir.join(".git").is_dir() {
        let is_dev = is_dev_env_value(env::var("INERIUM_DEV").ok().as_deref())
            || repo_dir.to_string_lossy().contains("/Repos/inerium")
            || Command::new("git")
                .args(["-C", &repo_dir.to_string_lossy(), "status", "--porcelain"])
                .output()
                .is_ok_and(|o| !o.stdout.is_empty());

        if is_dev {
            println!(
                "[inerium] {} ({}). {}",
                tr(
                    "Development or modified working tree detected",
                    "Обнаружено рабочее дерево разработки"
                ),
                repo_dir.display(),
                tr("Skipping git pull.", "Пропуск git pull.")
            );
        } else {
            let old_rev = Command::new("git")
                .args(["-C", &repo_dir.to_string_lossy(), "rev-parse", "--short", "HEAD"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let pulled = Command::new("git")
                .args(["-C", &repo_dir.to_string_lossy(), "pull", "--ff-only", "--quiet"])
                .status()
                .is_ok_and(|s| s.success());
            if pulled {
                let new_rev = Command::new("git")
                    .args(["-C", &repo_dir.to_string_lossy(), "rev-parse", "--short", "HEAD"])
                    .output()
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                if old_rev == new_rev {
                    println!(
                        "[inerium] {} ({old_rev})",
                        tr("Repository is already up to date", "Репозиторий уже актуален")
                    );
                } else {
                    println!(
                        "[inerium] {}: {old_rev}..{new_rev}",
                        tr("Updated", "Обновлено")
                    );
                }
            } else {
                println!(
                    "[inerium] {}",
                    tr(
                        "Warning: Failed to fast-forward git repository (continuing with current copy).",
                        "Предупреждение: Не удалось обновить git репозиторий (продолжаем с текущей копией)."
                    )
                );
            }
        }
    }

    println!(
        "[inerium] {}",
        tr(
            "Tip: for updates, using the [inerium] pacman repository (sudo pacman -Syu) is recommended.\n          To build locally from source: cargo build --release --workspace -j 4",
            "Подсказка: для обновлений рекомендуется пакетный репозиторий [inerium] (sudo pacman -Syu).\n          Для локальной сборки из исходников: cargo build --release --workspace -j 4"
        )
    );

    let code = run_check(false, false);
    if code != 0 {
        process::exit(code);
    }
}

fn print_help() {
    println!(
        "{}",
        tr(
            "Usage: inerium <command> [options...]\n\nCommands:\n  init [FLAGS]    Initialize user configs, assets, hardware overlays, and units
  sync [FLAGS]    Restore missing default configs & regenerate theme (--dry-run)\n  greeter <CMD>   Configure or inspect inerium-greeter (enable|status)\n  update, up      Update Inerium Shell (pacman/AUR or local repo) + check\n  settings        Open configuration GUI (inerium-settings; aliases: setup, config)\n  theme [ARGS]    Manage desktop themes (delegates to inerium-theme)\n  bar <CMD>       Control inerium-bar (hide|show|toggle|reload|reload-theme) [output]\n  distro [ID]     View or select distro icon on the Inerium panel\n  check [--fix]   Diagnose ABI, shadowing, config bridges, and user units\n  abi             Check binary ABI compatibility only\n  status          Current system status and active modules\n  help, -h        Show this help message",
            "Использование: inerium <команда> [параметры...]\n\nКоманды:\n  init [FLAGS]    Инициализировать конфиги, ассеты, оверлеи железа и юниты
  sync [FLAGS]    Восстановить отсутствующие стандартные конфиги и тему (--dry-run)\n  greeter <CMD>   Настройка и статус inerium-greeter (enable|status)\n  update, up      Обновить Inerium Shell (pacman/AUR или локальный репо) + check\n  settings        Открыть графический интерфейс настроек (inerium-settings; алиасы: setup, config)\n  theme [ARGS]    Управление темами оформления (делегируется в inerium-theme)\n  bar <CMD>       Управление панелью inerium-bar (hide|show|toggle|reload|reload-theme) [выход]\n  distro [ID]     Выбор иконки дистрибутива на панели Inerium\n  check [--fix]   Диагностика ABI, теней, мостов конфигов и user-юнитов\n  abi             Проверка только ABI-совместимости бинарников\n  status          Текущее состояние системы и активных модулей\n  help, -h        Показать эту справку"
        )
    );
}

pub fn run(args: &[String]) {
    let sub = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let rest = if args.len() > 2 { &args[2..] } else { &[] };

    match sub {
        "" | "help" | "-h" | "--help" => print_help(),
        "init" => super::init::run_init(rest),
        "sync" => super::init::run_sync(rest),
        "greeter" => super::greeter::run(rest),
        "settings" | "setup" | "config" => {
            let err = Command::new("inerium-settings").args(rest).exec();
            eprintln!("[inerium] Failed to exec inerium-settings: {err}");
            process::exit(1);
        }
        "theme" => {
            let mut theme_args = vec!["inerium-theme".to_string()];
            theme_args.extend_from_slice(rest);
            theme::run(&theme_args);
        }
        "bar" => {
            if let Err(e) = run_bar_ctl(rest) {
                eprintln!("[inerium] {e}");
                process::exit(1);
            }
        }
        "distro" => cmd_distro(rest),
        "status" => cmd_status(),
        "check" => {
            let fix = rest.iter().any(|a| a == "--fix");
            let code = run_check(fix, false);
            if code != 0 {
                process::exit(code);
            }
        }
        "abi" => {
            let code = run_check(false, true);
            if code != 0 {
                process::exit(code);
            }
        }
        "update" | "up" => cmd_update(rest),
        other => {
            eprintln!(
                "{}: {other}",
                tr("Unknown command", "Неизвестная команда")
            );
            print_help();
            process::exit(1);
        }
    }
}

pub fn format_bar_ipc_command(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "Usage: inerium-ctl bar <hide|show|toggle|reload|reload-theme> [output]";
    let Some((action_raw, rest)) = args.split_first() else {
        return Err(USAGE.to_string());
    };
    let action = action_raw.trim().to_ascii_lowercase();
    if matches!(action.as_str(), "-h" | "--help" | "help") {
        return Err(USAGE.to_string());
    }
    match action.as_str() {
        "hide" | "show" | "toggle" => match rest {
            [] => Ok(action),
            [output] => {
                let out = output.trim();
                if out.is_empty() || out.chars().any(char::is_whitespace) {
                    Err(USAGE.to_string())
                } else {
                    Ok(format!("{action}:{out}"))
                }
            }
            _ => Err(USAGE.to_string()),
        },
        "reload" | "reload-bar" => {
            if rest.is_empty() {
                Ok("reload-bar".to_string())
            } else {
                Err(USAGE.to_string())
            }
        }
        "reload-theme" => {
            if rest.is_empty() {
                Ok("reload-theme".to_string())
            } else {
                Err(USAGE.to_string())
            }
        }
        _ => Err(USAGE.to_string()),
    }
}

pub fn run_bar_ctl(args: &[String]) -> Result<(), String> {
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
    {
        println!("Usage: inerium-ctl bar <hide|show|toggle|reload|reload-theme> [output]");
        return Ok(());
    }
    let cmd = format_bar_ipc_command(args)?;
    if crate::desktop::bar::send_bar_command(&cmd) {
        Ok(())
    } else {
        Err(format!(
            "inerium-bar IPC unavailable or rejected command '{cmd}' (is inerium-bar running?)"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_canonical_distro_id() {
        assert_eq!(resolve_canonical_distro_id("auto"), Some("auto"));
        assert_eq!(resolve_canonical_distro_id("AUTO"), Some("auto"));
        assert_eq!(resolve_canonical_distro_id("cachyos"), Some("cachyos"));
        assert_eq!(resolve_canonical_distro_id("arch"), Some("arch"));
        assert_eq!(resolve_canonical_distro_id("cachy"), Some("cachyos"));
        assert_eq!(resolve_canonical_distro_id("archlinux"), Some("arch"));
        assert_eq!(resolve_canonical_distro_id("eos"), Some("endeavouros"));
        assert_eq!(resolve_canonical_distro_id("unknown-distro"), None);
    }

    #[test]
    fn test_is_repo_root() {
        let base = std::env::temp_dir().join(format!("inerium_test_repo_root_{}", process::id()));
        let _ = fs::remove_dir_all(&base);

        let valid = base.join("valid");
        fs::create_dir_all(valid.join("config/hypr")).unwrap();
        fs::write(valid.join("Cargo.toml"), "").unwrap();
        fs::write(valid.join("config/hypr/hyprland.lua"), "").unwrap();
        assert!(is_repo_root(&valid));

        let install_only = base.join("install_only");
        fs::create_dir_all(&install_only).unwrap();
        fs::write(install_only.join("install.sh"), "").unwrap();
        assert!(!is_repo_root(&install_only));

        let cargo_only = base.join("cargo_only");
        fs::create_dir_all(&cargo_only).unwrap();
        fs::write(cargo_only.join("Cargo.toml"), "").unwrap();
        assert!(!is_repo_root(&cargo_only));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_is_dev_env_value() {
        assert!(!is_dev_env_value(None));
        assert!(!is_dev_env_value(Some("")));
        assert!(!is_dev_env_value(Some("0")));
        assert!(is_dev_env_value(Some("1")));
        assert!(is_dev_env_value(Some("true")));
    }

    #[test]
    fn test_format_bar_ipc_command() {
        let s = |vals: &[&str]| vals.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();
        assert_eq!(format_bar_ipc_command(&s(&["hide"])).as_deref(), Ok("hide"));
        assert_eq!(format_bar_ipc_command(&s(&["show", "DP-1"])).as_deref(), Ok("show:DP-1"));
        assert_eq!(
            format_bar_ipc_command(&s(&["toggle", "HDMI-A-1"])).as_deref(),
            Ok("toggle:HDMI-A-1")
        );
        assert_eq!(
            format_bar_ipc_command(&s(&["reload"])).as_deref(),
            Ok("reload-bar")
        );
        assert_eq!(
            format_bar_ipc_command(&s(&["reload-theme"])).as_deref(),
            Ok("reload-theme")
        );
        assert!(format_bar_ipc_command(&s(&[])).is_err());
        assert!(format_bar_ipc_command(&s(&["reload", "DP-1"])).is_err());
        assert!(format_bar_ipc_command(&s(&["unknown"])).is_err());
    }
}
