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

pub(super) fn find_repo_dir() -> Option<PathBuf> {
    for var in ["INERIUM_SHELL_DIR", "INERIUM_DESKTOP_DIR"] {
        if let Ok(val) = env::var(var) {
            let p = PathBuf::from(val);
            if p.join("install.sh").is_file() {
                return Some(p);
            }
        }
    }

    let home = inerium_hw::sysfs::home_dir();
    let state_dir = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"))
        .join("inerium");

    for name in ["install-manifest", "installed.manifest"] {
        let mf = state_dir.join(name);
        if let Ok(content) = fs::read_to_string(&mf) {
            for line in content.lines() {
                if let Some(repo) = line.strip_prefix("# REPO ") {
                    let p = PathBuf::from(repo.trim());
                    if p.join("install.sh").is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }

    let xdg_data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));

    let candidates = [
        xdg_data.join("inerium/shell"),
        xdg_data.join("inerium-shell"),
        home.join("inerium-shell"),
        home.join("Repos/inerium-shell"),
    ];
    candidates.into_iter().find(|p| p.join("install.sh").is_file())
}

fn command_exists(name: &str) -> bool {
    Command::new("which")
        .arg(name)
        .output()
        .is_ok_and(|o| o.status.success())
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
    let home = inerium_hw::sysfs::home_dir();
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

    let state_dir = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"))
        .join("inerium");
    let manifest_content = fs::read_to_string(state_dir.join("install-manifest"))
        .or_else(|_| fs::read_to_string(state_dir.join("installed.manifest")))
        .unwrap_or_default();

    let has_greetd = Path::new("/etc/greetd/inerium-greeter.json").is_file()
        || fs::read_to_string("/etc/greetd/config.toml")
            .is_ok_and(|c| c.contains("inerium-greeter"));
    let has_novpn = command_exists("novpn");
    let has_gdrive = home.join(".config/systemd/user/gdrive.service").is_file();
    let has_dolphin = home
        .join(".local/share/kio/servicemenus/converter-document.desktop")
        .is_file();
    let has_camera = home
        .join(".config/systemd/user/inerium-camera-bridge.service")
        .is_file();
    let has_msi = Path::new("/etc/systemd/system/msi-fan-regulator.service").is_file()
        || Path::new("/etc/modules-load.d/msi-ec.conf").is_file();
    let has_gh = command_exists("gh")
        && (home.join(".config/inerium/first-login.d/10-github").exists()
            || manifest_content
                .lines()
                .any(|l| l.starts_with("ADDON") && l.contains("github")));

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
    if is_system_package_install() {
        println!(
            "{}",
            tr(
                "[inerium] Installation is managed by pacman/AUR (/usr/bin).",
                "[inerium] Установка управляется пакетом pacman/AUR (/usr/bin)."
            )
        );
        let auto_yes = args.iter().any(|a| a == "-y" || a == "--noconfirm");
        let confirmed = if auto_yes {
            true
        } else {
            print!(
                "{} [y/N]: ",
                tr("Run 'paru -Syu' now?", "Запустить 'paru -Syu' сейчас?")
            );
            let _ = io::stdout().flush();
            let mut input = String::new();
            io::stdin().read_line(&mut input).is_ok()
                && matches!(input.trim().to_ascii_lowercase().as_str(), "y" | "yes" | "д" | "да")
        };

        if confirmed {
            let status = Command::new("paru").arg("-Syu").status();
            if !status.is_ok_and(|s| s.success()) {
                eprintln!("[inerium] {}", tr("paru -Syu failed.", "paru -Syu завершился с ошибкой."));
                process::exit(1);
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
                "[inerium] Error: Inerium Shell repository directory not found.\n          Install: git clone https://github.com/ineron01/inerium-shell && cd inerium-shell && ./install.sh",
                "[inerium] Ошибка: Каталог Inerium Shell не найден.\n          Установите: git clone https://github.com/ineron01/inerium-shell && cd inerium-shell && ./install.sh"
            )
        );
        process::exit(1);
    };

    if (!io::stdin().is_terminal() || !io::stdout().is_terminal())
        && (env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some())
    {
        let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("inerium"));
        let script = "\"$0\" update \"$@\" || { echo; echo \"Update failed / Ошибка обновления. Press Enter to exit / Нажмите Enter...\"; read -r; }";
        if command_exists("kitty") {
            let _ = Command::new("kitty")
                .args(["--title", "Inerium Update", "-e", "bash", "-c", script])
                .arg(&exe)
                .args(args)
                .exec();
        } else if command_exists("xdg-terminal-exec") {
            let _ = Command::new("xdg-terminal-exec")
                .args(["bash", "-c", script])
                .arg(&exe)
                .args(args)
                .exec();
        }
    }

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

    let install_sh = repo_dir.join("install.sh");
    let status = Command::new(&install_sh)
        .arg("--update")
        .args(args)
        .status();
    if !status.is_ok_and(|s| s.success()) {
        process::exit(1);
    }

    let code = run_check(false, false);
    if code != 0 {
        process::exit(code);
    }
}

fn print_help() {
    println!(
        "{}",
        tr(
            "Usage: inerium <command> [options...]\n\nCommands:\n  init [FLAGS]    Initialize user configs, assets, hardware overlays, and units\n  greeter <CMD>   Configure or inspect inerium-greeter (enable|status)\n  update, up      Update Inerium Shell (pacman/AUR or local repo) + check\n  setup, config   Open configuration GUI (inerium-setup)\n  theme [ARGS]    Manage desktop themes (delegates to inerium-theme)\n  distro [ID]     View or select distro icon on the Waybar panel\n  check [--fix]   Diagnose ABI, shadowing, config bridges, and user units\n  abi             Check binary ABI compatibility only\n  status          Current system status and active modules\n  help, -h        Show this help message",
            "Использование: inerium <команда> [параметры...]\n\nКоманды:\n  init [FLAGS]    Инициализировать конфиги, ассеты, оверлеи железа и юниты\n  greeter <CMD>   Настройка и статус inerium-greeter (enable|status)\n  update, up      Обновить Inerium Shell (pacman/AUR или локальный репо) + check\n  setup, config   Открыть графический интерфейс настроек (inerium-setup)\n  theme [ARGS]    Управление темами оформления (делегируется в inerium-theme)\n  distro [ID]     Выбор иконки дистрибутива на панели Waybar\n  check [--fix]   Диагностика ABI, теней, мостов конфигов и user-юнитов\n  abi             Проверка только ABI-совместимости бинарников\n  status          Текущее состояние системы и активных модулей\n  help, -h        Показать эту справку"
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
        "setup" | "config" => {
            let err = Command::new("inerium-setup").args(rest).exec();
            eprintln!("[inerium] Failed to exec inerium-setup: {err}");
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
}
