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
        if let Ok(val) = env::var(var) {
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

fn atomic_write_follow_symlink(path: &Path, content: &str) -> Result<(), String> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parent = target
        .parent()
        .ok_or_else(|| format!("no parent dir for {}", target.display()))?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        target.file_name().and_then(|n| n.to_str()).unwrap_or("cfg"),
        process::id()
    ));
    fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), target.display())
    })
}

fn distro_icon_and_padding(key: &str) -> Option<(&'static str, &'static str)> {
    match key {
        "cachyos" | "cachy" => Some(("", "0 13px 0 10px")),
        "arch" | "archlinux" => Some(("󰣇", "0 13px 0 10px")),
        "arch-classic" | "classic" => Some(("", "0 14px 0 9px")),
        "endeavouros" | "endeavour" | "eos" => Some(("", "0 15px 0 9px")),
        "manjaro" => Some(("", "0 15px 0 9px")),
        "garuda" => Some(("", "0 15px 0 9px")),
        "artix" => Some(("", "0 15px 0 9px")),
        "archcraft" => Some(("", "0 15px 0 9px")),
        "arcolinux" | "arco" => Some(("", "0 15px 0 9px")),
        "blackarch" => Some(("", "0 14px 0 9px")),
        "tux" | "linux" => Some(("", "0 13px 0 11px")),
        _ => None,
    }
}

pub fn update_waybar_launcher_format(content: &str, icon: &str) -> Option<String> {
    let mut in_launcher = false;
    let mut brace_depth = 0i32;
    let mut replaced = false;
    let mut out = Vec::new();

    for line in content.lines() {
        let mut new_line = line.to_string();
        if !in_launcher && line.contains("\"custom/launcher\"") && line.contains('{') {
            in_launcher = true;
            brace_depth = 1;
        } else if in_launcher {
            for ch in line.chars() {
                if ch == '{' {
                    brace_depth += 1;
                } else if ch == '}' {
                    brace_depth -= 1;
                }
            }
            if !replaced
                && let Some(idx) = line.find("\"format\"")
                && let Some(colon) = line[idx..].find(':')
            {
                let after_colon = &line[idx + colon + 1..];
                if let Some(q1) = after_colon.find('"')
                    && let Some(q2) = after_colon[q1 + 1..].find('"')
                {
                    let prefix_end = idx + colon + 1 + q1 + 1;
                    let suffix_start = prefix_end + q2;
                    new_line = format!("{}{}{}", &line[..prefix_end], icon, &line[suffix_start..]);
                    replaced = true;
                }
            }
            if brace_depth <= 0 {
                in_launcher = false;
            }
        }
        out.push(new_line);
    }

    if replaced {
        let mut res = out.join("\n");
        if content.ends_with('\n') {
            res.push('\n');
        }
        Some(res)
    } else {
        None
    }
}

pub fn update_waybar_launcher_padding(content: &str, padding: &str) -> Option<String> {
    let mut in_launcher = false;
    let mut replaced = false;
    let mut out = Vec::new();

    for line in content.lines() {
        let mut new_line = line.to_string();
        let trimmed = line.trim();
        if !in_launcher && trimmed.starts_with("#custom-launcher") && trimmed.contains('{') {
            in_launcher = true;
        } else if in_launcher {
            if !replaced && trimmed.starts_with("padding:") && let Some(colon) = line.find(':') && let Some(semi) = line[colon + 1..].find(';') {
                new_line = format!("{}: {}{}", &line[..colon], padding, &line[colon + 1 + semi..]);
                replaced = true;
            }
            if trimmed.contains('}') {
                in_launcher = false;
            }
        }
        out.push(new_line);
    }

    if replaced {
        let mut res = out.join("\n");
        if content.ends_with('\n') {
            res.push('\n');
        }
        Some(res)
    } else {
        None
    }
}

fn cmd_distro(args: &[String]) {
    let target = args.first().map(|s| s.as_str()).unwrap_or("");
    if target.is_empty() || target == "list" || target == "-l" {
        println!(
            "{}",
            tr(
                "Available distro icons for Waybar panel:\n  cachyos        CachyOS\n  arch         󰣇  Arch Linux\n  arch-classic   Arch Linux (Classic)\n  endeavouros    EndeavourOS\n  manjaro        Manjaro Linux\n  garuda         Garuda Linux\n  artix          Artix Linux\n  archcraft      Archcraft\n  arcolinux      ArcoLinux\n  blackarch      BlackArch\n  tux            Linux (Tux)\n\nSet with: inerium distro <name> (or 'auto' for auto-detection)",
                "Доступные иконки дистрибутивов для панели Waybar:\n  cachyos        CachyOS\n  arch         󰣇  Arch Linux\n  arch-classic   Arch Linux (Classic)\n  endeavouros    EndeavourOS\n  manjaro        Manjaro Linux\n  garuda         Garuda Linux\n  artix          Artix Linux\n  archcraft      Archcraft\n  arcolinux      ArcoLinux\n  blackarch      BlackArch\n  tux            Linux (Tux)\n\nУстановить: inerium distro <имя> (или 'auto' для автоопределения)"
            )
        );
        return;
    }

    let key = if target == "auto" {
        fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|c| {
                c.lines()
                    .find(|l| l.starts_with("ID="))
                    .map(|l| l.trim_start_matches("ID=").trim_matches('"').to_ascii_lowercase())
            })
            .unwrap_or_else(|| "arch".to_string())
    } else {
        target.to_ascii_lowercase()
    };

    let Some((icon, pad)) = distro_icon_and_padding(&key) else {
        if target == "auto" {
            let (icon, pad) = ("󰣇", "0 13px 0 10px");
            apply_distro_to_waybar(icon, pad, target);
            return;
        }
        eprintln!(
            "{}: '{}' ({})",
            tr("Error: unknown distro", "Ошибка: неизвестный дистрибутив"),
            target,
            tr("run 'inerium distro list'", "запустите 'inerium distro list'")
        );
        process::exit(1);
    };

    apply_distro_to_waybar(icon, pad, target);
}

pub fn apply_auto_distro_to_waybar_dir(cfg_dir: &Path) {
    let os_id = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|c| {
            c.lines()
                .find(|l| l.starts_with("ID="))
                .map(|l| l.trim_start_matches("ID=").trim_matches('"').to_ascii_lowercase())
        })
        .unwrap_or_else(|| "arch".to_string());
    let (icon, pad) = distro_icon_and_padding(&os_id).unwrap_or(("󰣇", "0 13px 0 10px"));

    let cfg = cfg_dir.join("waybar/config.jsonc");
    if cfg.is_file()
        && !cfg.is_symlink()
        && let Ok(content) = fs::read_to_string(&cfg)
        && let Some(updated) = update_waybar_launcher_format(&content, icon)
    {
        let _ = atomic_write_follow_symlink(&cfg, &updated);
    }

    let css = cfg_dir.join("waybar/style.css");
    if css.is_file()
        && !css.is_symlink()
        && let Ok(css_content) = fs::read_to_string(&css)
        && let Some(updated_css) = update_waybar_launcher_padding(&css_content, pad)
    {
        let _ = atomic_write_follow_symlink(&css, &updated_css);
    }
}

fn apply_distro_to_waybar(icon: &str, pad: &str, label: &str) {
    let home = inerium_hw::sysfs::home_dir();
    let mut cfg = home.join(".config/waybar/config.jsonc");
    if !cfg.is_file() && let Some(repo) = find_repo_dir() {
        cfg = repo.join("config/waybar/config.jsonc");
    }

    if !cfg.is_file() {
        eprintln!("[inerium] Waybar config not found: {}", cfg.display());
        process::exit(1);
    }

    match fs::read_to_string(&cfg) {
        Ok(content) => {
            if let Some(updated) = update_waybar_launcher_format(&content, icon)
                && let Err(e) = atomic_write_follow_symlink(&cfg, &updated)
            {
                eprintln!("[inerium] {e}");
                process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("[inerium] Failed to read {}: {e}", cfg.display());
            process::exit(1);
        }
    }

    let mut css = home.join(".config/waybar/style.css");
    if !css.is_file() && let Some(repo) = find_repo_dir() {
        css = repo.join("config/waybar/style.css");
    }
    if css.is_file()
        && let Ok(css_content) = fs::read_to_string(&css)
        && let Some(updated_css) = update_waybar_launcher_padding(&css_content, pad)
    {
        let _ = atomic_write_follow_symlink(&css, &updated_css);
    }

    let _ = Command::new("pkill").args(["-SIGUSR2", "waybar"]).status();
    println!(
        "[inerium] {}: {} ({})",
        tr("Panel distro icon updated", "Иконка дистрибутива на панели обновлена"),
        icon,
        label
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
    let has_camera = Path::new("/usr/lib/systemd/user/inerium-camera-bridge.service").is_file()
        || cfg_dir
            .join("systemd/user/inerium-camera-bridge.service")
            .is_file();
    let has_msi = Path::new("/usr/lib/systemd/system/msi-fan-regulator.service").is_file()
        || Path::new("/etc/systemd/system/msi-fan-regulator.service").is_file()
        || Path::new("/usr/lib/modules-load.d/msi-ec.conf").is_file()
        || Path::new("/etc/modules-load.d/msi-ec.conf").is_file();
    let has_gh = crate::desktop::command_in_path("gh")
        && (cfg_dir.join("inerium/first-login.d/10-github").exists()
            || cfg_dir.join("gh/hosts.yml").is_file());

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
    println!("  [{}] Inerium Camera (v4l2loopback)", mark(has_camera));
    println!(
        "  [{}] {}",
        mark(has_msi),
        tr("MSI Cooling (msi-ec)", "Охлаждение MSI (msi-ec)")
    );
    println!("  [{}] GitHub CLI (gh)", mark(has_gh));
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
        let is_dev = env::var_os("INERIUM_DEV").is_some()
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
            "Usage: inerium <command> [options...]\n\nCommands:\n  init [FLAGS]    Initialize user configs, assets, hardware overlays, and units\n  greeter <CMD>   Configure or inspect inerium-greeter (enable|status)\n  update, up      Update Inerium Shell (pacman/AUR or local repo) + check\n  settings        Open configuration GUI (inerium-settings; aliases: setup, config)\n  theme [ARGS]    Manage desktop themes (delegates to inerium-theme)\n  distro [ID]     View or select distro icon on the Waybar panel\n  check [--fix]   Diagnose ABI, shadowing, config bridges, and user units\n  abi             Check binary ABI compatibility only\n  status          Current system status and active modules\n  help, -h        Show this help message",
            "Использование: inerium <команда> [параметры...]\n\nКоманды:\n  init [FLAGS]    Инициализировать конфиги, ассеты, оверлеи железа и юниты\n  greeter <CMD>   Настройка и статус inerium-greeter (enable|status)\n  update, up      Обновить Inerium Shell (pacman/AUR или локальный репо) + check\n  settings        Открыть графический интерфейс настроек (inerium-settings; алиасы: setup, config)\n  theme [ARGS]    Управление темами оформления (делегируется в inerium-theme)\n  distro [ID]     Выбор иконки дистрибутива на панели Waybar\n  check [--fix]   Диагностика ABI, теней, мостов конфигов и user-юнитов\n  abi             Проверка только ABI-совместимости бинарников\n  status          Текущее состояние системы и активных модулей\n  help, -h        Показать эту справку"
        )
    );
}

pub fn run(args: &[String]) {
    let sub = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let rest = if args.len() > 2 { &args[2..] } else { &[] };

    match sub {
        "" | "help" | "-h" | "--help" => print_help(),
        "init" => super::init::run_init(rest),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_update_waybar_launcher_format_and_padding() {
        let jsonc = r#"{
  "custom/launcher": {
    "format": "󰣇",
    "on-click": "rofi -show drun"
  }
}"#;
        let updated = update_waybar_launcher_format(jsonc, "").unwrap();
        assert!(updated.contains("\"format\": \"\""));
        assert!(updated.contains("\"on-click\": \"rofi -show drun\""));

        let css = "#custom-launcher {\n  padding: 0 13px 0 10px;\n  color: #fff;\n}\n";
        let updated_css = update_waybar_launcher_padding(css, "0 15px 0 9px").unwrap();
        assert!(updated_css.contains("padding: 0 15px 0 9px;"));
        assert!(updated_css.contains("color: #fff;"));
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
}
