//! `inerium greeter` subcommands: `enable` and `status`.
//!
//! Configures `greetd` + `inerium-greeter` from packaged templates without
//! conflicting with files owned by Arch's `greetd` package.

use std::env;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::{SystemTime, UNIX_EPOCH};

use inerium_i18n::tr;

const GREETER_SHARE_DIR: &str = "/usr/share/inerium-shell/greeter";
const TMPFILES_CONF: &str = "/usr/lib/tmpfiles.d/inerium-greeter.conf";
const CACHE_DIR: &str = "/var/cache/inerium";
const STATE_DIR: &str = "/var/lib/inerium-greeter";

#[derive(Debug, Clone)]
pub struct GreeterPaths {
    pub template_dir: PathBuf,
    pub pam_template_path: PathBuf,
    pub greetd_etc_dir: PathBuf,
    pub pam_etc_path: PathBuf,
    pub tmpfiles_conf: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl Default for GreeterPaths {
    fn default() -> Self {
        Self {
            template_dir: PathBuf::from(GREETER_SHARE_DIR),
            pam_template_path: PathBuf::from(GREETER_SHARE_DIR).join("pam.d-greetd"),
            greetd_etc_dir: PathBuf::from("/etc/greetd"),
            pam_etc_path: PathBuf::from("/etc/pam.d/greetd"),
            tmpfiles_conf: PathBuf::from(TMPFILES_CONF),
            cache_dir: PathBuf::from(CACHE_DIR),
            state_dir: PathBuf::from(STATE_DIR),
        }
    }
}

fn is_root() -> bool {
    // SAFETY: geteuid() has no preconditions and always succeeds.
    unsafe { libc::geteuid() == 0 }
}

fn resolve_target_user_from(
    explicit: Option<&str>,
    sudo_user: Option<&str>,
    user: Option<&str>,
) -> Option<String> {
    if let Some(u) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(u.to_string());
    }
    if let Some(su) = sudo_user
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "root")
    {
        return Some(su.to_string());
    }
    if let Some(u) = user
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "root")
    {
        return Some(u.to_string());
    }
    None
}

fn resolve_target_user(explicit: Option<&str>) -> Option<String> {
    let sudo_user = env::var("SUDO_USER").ok();
    let user = env::var("USER").ok();
    resolve_target_user_from(explicit, sudo_user.as_deref(), user.as_deref())
}

fn resolve_template_sources(repo_dir: Option<&Path>) -> (PathBuf, PathBuf) {
    let packaged_dir = PathBuf::from(GREETER_SHARE_DIR);
    let packaged_pam = packaged_dir.join("pam.d-greetd");
    if packaged_dir.join("config.toml").is_file() {
        return (packaged_dir, packaged_pam);
    }

    if let Some(repo) = repo_dir {
        let sys_greetd = repo.join("system/etc/greetd");
        let sys_pam = repo.join("system/etc/pam.d/greetd");
        if sys_greetd.join("config.toml").is_file() {
            return (sys_greetd, sys_pam);
        }
    }

    (packaged_dir, packaged_pam)
}

/// Renders `inerium-greeter.json.template` for a specific user (no `__HOME__`).
pub fn render_greeter_json(template: &str, user: &str) -> String {
    template.replace("__USER__", user)
}

fn timestamp_suffix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn backup_and_install_file(
    src: &Path,
    dst: &Path,
    stamp: u64,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let content = fs::read_to_string(src)
        .map_err(|e| format!("failed to read template {}: {e}", src.display()))?;
    install_content_with_backup(&content, dst, stamp, dry_run, actions)
}

fn install_content_with_backup(
    content: &str,
    dst: &Path,
    stamp: u64,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let needs_backup = match fs::read_to_string(dst) {
        Ok(existing) => existing != content,
        Err(_) => false,
    };

    if needs_backup {
        let bak = PathBuf::from(format!("{}.bak.{}", dst.display(), stamp));
        if dry_run {
            actions.push(format!("[DRY-RUN] backup {} -> {}", dst.display(), bak.display()));
        } else {
            fs::copy(dst, &bak)
                .map_err(|e| format!("failed to backup {} -> {}: {e}", dst.display(), bak.display()))?;
            actions.push(format!("Backed up {} -> {}", dst.display(), bak.display()));
        }
    }

    if dry_run {
        actions.push(format!("[DRY-RUN] install 0644 {}", dst.display()));
        return Ok(());
    }

    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::write(dst, content).map_err(|e| format!("failed to write {}: {e}", dst.display()))?;
    fs::set_permissions(dst, fs::Permissions::from_mode(0o644))
        .map_err(|e| format!("failed to chmod {}: {e}", dst.display()))?;
    actions.push(format!("Installed {}", dst.display()));
    Ok(())
}

/// Core `enable` implementation parameterized over paths and `dry_run` for unit testing.
pub fn enable_greeter_with_paths(
    paths: &GreeterPaths,
    user: &str,
    dry_run: bool,
    run_system_cmds: bool,
) -> Result<Vec<String>, String> {
    let mut actions = Vec::new();
    let stamp = timestamp_suffix();

    // Validate templates exist before mutating anything
    let cfg_src = paths.template_dir.join("config.toml");
    let env_src = paths.template_dir.join("environments");
    let json_tpl_src = paths.template_dir.join("inerium-greeter.json.template");

    for req in [&cfg_src, &env_src, &json_tpl_src] {
        if !req.is_file() {
            return Err(format!("greeter template not found: {}", req.display()));
        }
    }

    // a) Apply systemd-tmpfiles or create /var/cache/inerium with 2775 root:greeter
    if paths.tmpfiles_conf.is_file() {
        if dry_run {
            actions.push(format!(
                "[DRY-RUN] systemd-tmpfiles --create {}",
                paths.tmpfiles_conf.display()
            ));
        } else if run_system_cmds {
            let status = Command::new("systemd-tmpfiles")
                .args(["--create", &paths.tmpfiles_conf.to_string_lossy()])
                .status()
                .map_err(|e| format!("failed to run systemd-tmpfiles: {e}"))?;
            if !status.success() {
                return Err(format!("systemd-tmpfiles exited with {status}"));
            }
            actions.push(format!("Applied tmpfiles {}", paths.tmpfiles_conf.display()));
        }
    } else if dry_run {
        actions.push(format!(
            "[DRY-RUN] install -d -m 2775 -o root -g greeter {}",
            paths.cache_dir.display()
        ));
    } else if run_system_cmds {
        let status = Command::new("install")
            .args([
                "-d",
                "-m",
                "2775",
                "-o",
                "root",
                "-g",
                "greeter",
                &paths.cache_dir.to_string_lossy(),
            ])
            .status()
            .map_err(|e| format!("failed to create {}: {e}", paths.cache_dir.display()))?;
        if !status.success() {
            return Err(format!("install -d {} failed with {status}", paths.cache_dir.display()));
        }
        actions.push(format!("Created {} (2775 root:greeter)", paths.cache_dir.display()));
    }

    // Ensure /var/lib/inerium-greeter exists
    if dry_run {
        actions.push(format!(
            "[DRY-RUN] install -d -m 0755 -o greeter -g greeter {}",
            paths.state_dir.display()
        ));
    } else if run_system_cmds {
        let _ = Command::new("install")
            .args([
                "-d",
                "-m",
                "0755",
                "-o",
                "greeter",
                "-g",
                "greeter",
                &paths.state_dir.to_string_lossy(),
            ])
            .status();
    }

    // b) Add user to `greeter` group
    if dry_run {
        actions.push(format!("[DRY-RUN] usermod -aG greeter {user}"));
    } else if run_system_cmds {
        let status = Command::new("usermod")
            .args(["-aG", "greeter", user])
            .status()
            .map_err(|e| format!("failed to run usermod: {e}"))?;
        if !status.success() {
            return Err(format!("usermod -aG greeter {user} exited with {status}"));
        }
        actions.push(format!("Added user '{user}' to group 'greeter'"));
    }

    // c) Backup & install greetd config.toml, environments, pam.d/greetd, and rendered inerium-greeter.json
    backup_and_install_file(
        &cfg_src,
        &paths.greetd_etc_dir.join("config.toml"),
        stamp,
        dry_run,
        &mut actions,
    )?;
    backup_and_install_file(
        &env_src,
        &paths.greetd_etc_dir.join("environments"),
        stamp,
        dry_run,
        &mut actions,
    )?;
    if paths.pam_template_path.is_file() {
        backup_and_install_file(
            &paths.pam_template_path,
            &paths.pam_etc_path,
            stamp,
            dry_run,
            &mut actions,
        )?;
    }

    let json_tpl = fs::read_to_string(&json_tpl_src)
        .map_err(|e| format!("failed to read {}: {e}", json_tpl_src.display()))?;
    let rendered_json = render_greeter_json(&json_tpl, user);
    install_content_with_backup(
        &rendered_json,
        &paths.greetd_etc_dir.join("inerium-greeter.json"),
        stamp,
        dry_run,
        &mut actions,
    )?;

    // d) Enable greetd.service
    if dry_run {
        actions.push("[DRY-RUN] systemctl enable --force greetd.service".to_string());
    } else if run_system_cmds {
        let status = Command::new("systemctl")
            .args(["enable", "--force", "greetd.service"])
            .status()
            .map_err(|e| format!("failed to run systemctl: {e}"))?;
        if !status.success() {
            return Err(format!("systemctl enable greetd.service exited with {status}"));
        }
        actions.push("Enabled greetd.service".to_string());
    }

    Ok(actions)
}

fn cmd_enable(args: &[String]) {
    let mut dry_run = false;
    let mut explicit_user: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => dry_run = true,
            "--user" => {
                if let Some(val) = args.get(i + 1) {
                    explicit_user = Some(val.clone());
                    i += 1;
                } else {
                    eprintln!("[inerium] --user requires a username");
                    process::exit(2);
                }
            }
            other if other.starts_with("--user=") => {
                explicit_user = Some(other.trim_start_matches("--user=").to_string());
            }
            other => {
                eprintln!("[inerium] Unknown option for greeter enable: {other}");
                process::exit(2);
            }
        }
        i += 1;
    }

    let target_user = match resolve_target_user(explicit_user.as_deref()) {
        Some(user) => user,
        None => {
            eprintln!(
                "{}",
                tr(
                    "[inerium] Error: target user could not be determined. Pass --user <name>.",
                    "[inerium] Ошибка: не удалось определить целевого пользователя. Укажите --user <name>."
                )
            );
            process::exit(1);
        }
    };

    if !dry_run && !is_root() {
        eprintln!(
            "{}",
            tr(
                "Root privileges required to configure greetd and /var/cache/inerium.",
                "Для настройки greetd и /var/cache/inerium требуются права root."
            )
        );
        eprintln!("Run: sudo inerium greeter enable --user {target_user}");
        process::exit(1);
    }

    let repo_dir = super::cli::find_repo_dir();
    let (template_dir, pam_template_path) = resolve_template_sources(repo_dir.as_deref());
    let paths = GreeterPaths {
        template_dir,
        pam_template_path,
        ..GreeterPaths::default()
    };

    match enable_greeter_with_paths(&paths, &target_user, dry_run, true) {
        Ok(actions) => {
            for line in actions {
                println!("{line}");
            }
            if !dry_run {
                println!(
                    "{}",
                    tr(
                        "Greeter enabled. Re-login or reboot for group 'greeter' membership to take effect.",
                        "Greeter включён. Перезайдите в сессию или перезагрузите ПК, чтобы применилась группа 'greeter'."
                    )
                );
            }
        }
        Err(err) => {
            eprintln!("[inerium] Error: {err}");
            process::exit(1);
        }
    }
}

fn cmd_status() {
    let bin_ok = Path::new("/usr/bin/inerium-greeter").is_file()
        || Path::new("/usr/local/bin/inerium-greeter").is_file();
    let cfg_ok = Path::new("/etc/greetd/inerium-greeter.json").is_file()
        && fs::read_to_string("/etc/greetd/config.toml")
            .is_ok_and(|c| c.contains("inerium-greeter"));
    let cache_meta = fs::metadata(CACHE_DIR).ok();
    let cache_ok = cache_meta.is_some();
    let svc_ok = Command::new("systemctl")
        .args(["is-enabled", "--quiet", "greetd.service"])
        .status()
        .is_ok_and(|s| s.success());

    let target_user = resolve_target_user(None);
    let in_greeter_group = target_user.as_deref().is_some_and(|user| {
        Command::new("id")
            .args(["-Gn", user])
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .any(|g| g == "greeter")
            })
    });

    let mark = |ok: bool| if ok { "✓" } else { "✗" };
    println!("inerium-greeter status:");
    println!("  [{}] Binary (/usr/bin/inerium-greeter)", mark(bin_ok));
    println!("  [{}] Config (/etc/greetd/config.toml + inerium-greeter.json)", mark(cfg_ok));
    if let Some(m) = cache_meta {
        println!(
            "  [✓] Cache dir ({CACHE_DIR}, mode {:04o})",
            m.mode() & 0o7777
        );
    } else {
        println!("  [{}] Cache dir ({CACHE_DIR})", mark(cache_ok));
    }
    if let Some(user) = &target_user {
        println!("  [{}] User '{user}' in group 'greeter'", mark(in_greeter_group));
    } else {
        println!("  [✗] Target user unknown (set USER/SUDO_USER)");
    }
    println!("  [{}] greetd.service enabled", mark(svc_ok));
}

fn print_help() {
    println!(
        "{}",
        tr(
            "Usage: inerium greeter <enable|status> [options]\n\nSubcommands:\n  enable [--dry-run] [--user <name>]  Configure greetd, tmpfiles.d, group 'greeter', and enable service\n  status                              Show current inerium-greeter configuration status",
            "Использование: inerium greeter <enable|status> [параметры]\n\nПодкоманды:\n  enable [--dry-run] [--user <name>]  Настроить greetd, tmpfiles.d, группу 'greeter' и включить службу\n  status                              Показать текущее состояние inerium-greeter"
        )
    );
}

pub fn run(args: &[String]) {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("");
    let rest = if args.len() > 1 { &args[1..] } else { &[] };

    match sub {
        "enable" => cmd_enable(rest),
        "status" => cmd_status(),
        "" | "help" | "-h" | "--help" => print_help(),
        other => {
            eprintln!("[inerium] Unknown greeter subcommand: {other}");
            print_help();
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!(
            "inerium-greeter-test-{label}-{}-{nanos}",
            process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_render_greeter_json_replaces_user_without_home() {
        let tpl = "{\n  \"user\": \"__USER__\",\n  \"background\": \"\"\n}\n";
        let rendered = render_greeter_json(tpl, "alice");
        assert!(rendered.contains("\"user\": \"alice\""));
        assert!(!rendered.contains("__USER__"));
        assert!(!rendered.contains("__HOME__"));
    }

    #[test]
    fn test_enable_greeter_dry_run_does_not_mutate_target() {
        let root = make_temp_dir("dryrun");
        let tpl_dir = root.join("tpl");
        let etc_greetd = root.join("etc/greetd");
        let pam_tpl = root.join("pam.d-greetd");
        let pam_etc = root.join("etc/pam.d/greetd");
        fs::create_dir_all(&tpl_dir).unwrap();
        fs::write(tpl_dir.join("config.toml"), "command = \"cage -s -- /usr/bin/inerium-greeter\"\n").unwrap();
        fs::write(tpl_dir.join("environments"), "/usr/bin/Hyprland\n").unwrap();
        fs::write(tpl_dir.join("inerium-greeter.json.template"), "{\"user\":\"__USER__\"}\n").unwrap();
        fs::write(&pam_tpl, "#%PAM-1.0\n").unwrap();

        let paths = GreeterPaths {
            template_dir: tpl_dir,
            pam_template_path: pam_tpl,
            greetd_etc_dir: etc_greetd.clone(),
            pam_etc_path: pam_etc.clone(),
            tmpfiles_conf: root.join("missing.conf"),
            cache_dir: root.join("var/cache/inerium"),
            state_dir: root.join("var/lib/inerium-greeter"),
        };

        let actions = enable_greeter_with_paths(&paths, "bob", true, false).unwrap();
        assert!(actions.iter().any(|a| a.contains("usermod -aG greeter bob")));
        assert!(actions.iter().any(|a| a.contains("systemctl enable --force greetd.service")));
        assert!(!etc_greetd.join("inerium-greeter.json").exists());
        assert!(!pam_etc.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_enable_greeter_renders_and_backups_into_temp_target() {
        let root = make_temp_dir("apply");
        let tpl_dir = root.join("tpl");
        let etc_greetd = root.join("etc/greetd");
        let pam_tpl = root.join("pam.d-greetd");
        let pam_etc = root.join("etc/pam.d/greetd");
        fs::create_dir_all(&tpl_dir).unwrap();
        fs::create_dir_all(&etc_greetd).unwrap();
        fs::write(tpl_dir.join("config.toml"), "new-config\n").unwrap();
        fs::write(tpl_dir.join("environments"), "/usr/bin/Hyprland\n").unwrap();
        fs::write(tpl_dir.join("inerium-greeter.json.template"), "{\"user\":\"__USER__\"}\n").unwrap();
        fs::write(&pam_tpl, "#%PAM-1.0\n").unwrap();
        fs::write(etc_greetd.join("config.toml"), "old-config\n").unwrap();

        let paths = GreeterPaths {
            template_dir: tpl_dir,
            pam_template_path: pam_tpl,
            greetd_etc_dir: etc_greetd.clone(),
            pam_etc_path: pam_etc.clone(),
            tmpfiles_conf: root.join("missing.conf"),
            cache_dir: root.join("var/cache/inerium"),
            state_dir: root.join("var/lib/inerium-greeter"),
        };

        let actions = enable_greeter_with_paths(&paths, "alice", false, false).unwrap();
        assert!(actions.iter().any(|a| a.contains("Backed up")));
        assert_eq!(
            fs::read_to_string(etc_greetd.join("inerium-greeter.json")).unwrap(),
            "{\"user\":\"alice\"}\n"
        );
        assert_eq!(
            fs::read_to_string(etc_greetd.join("config.toml")).unwrap(),
            "new-config\n"
        );
        assert!(pam_etc.is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_resolve_target_user_from() {
        assert_eq!(
            resolve_target_user_from(Some(" alice "), Some("bob"), Some("carol")),
            Some("alice".to_string())
        );
        assert_eq!(
            resolve_target_user_from(Some("  "), Some(" bob "), Some("carol")),
            Some("bob".to_string())
        );
        assert_eq!(
            resolve_target_user_from(None, Some("root"), Some(" carol ")),
            Some("carol".to_string())
        );
        assert_eq!(
            resolve_target_user_from(None, Some("root"), Some("root")),
            None
        );
        assert_eq!(resolve_target_user_from(None, None, Some("")), None);
    }
}
