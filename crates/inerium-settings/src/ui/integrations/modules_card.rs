#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{Align, Box, Button, Label, Orientation};
use inerium_tools::desktop::{build_terminal_args, command_in_path, resolve_terminal};
use inerium_tools::tools::init::{configs::deploy_conditional_addons, resolve_asset_root};
use inerium_tools::tools::updates::{UpgradeHelper, detect_upgrade_helper};

use crate::i18n::{Lang, tr};
use crate::model::SetupPaths;
use crate::ui::StatusCallback;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleId {
    IneriumGreeter,
    IneriumCamera,
    IneriumConverter,
    IneriumNovpn,
    IneriumMsiCooling,
    Rclone,
    GithubCli,
}

const ALL_MODULES: [ModuleId; 7] = [
    ModuleId::IneriumGreeter,
    ModuleId::IneriumCamera,
    ModuleId::IneriumConverter,
    ModuleId::IneriumNovpn,
    ModuleId::IneriumMsiCooling,
    ModuleId::Rclone,
    ModuleId::GithubCli,
];

impl ModuleId {
    pub fn base_pkg(self) -> &'static str {
        match self {
            Self::IneriumGreeter => "inerium-greeter",
            Self::IneriumCamera => "inerium-camera",
            Self::IneriumConverter => "inerium-converter",
            Self::IneriumNovpn => "inerium-novpn",
            Self::IneriumMsiCooling => "inerium-msi-cooling",
            Self::Rclone => "rclone",
            Self::GithubCli => "github-cli",
        }
    }

    pub fn repo_pkg(self, has_inerium_repo: bool) -> &'static str {
        if has_inerium_repo {
            match self {
                Self::IneriumGreeter => "inerium-greeter-bin",
                Self::IneriumCamera => "inerium-camera-bin",
                Self::IneriumConverter => "inerium-converter-bin",
                Self::IneriumMsiCooling => "inerium-msi-cooling-bin",
                Self::IneriumNovpn => "inerium-novpn",
                Self::Rclone => "rclone",
                Self::GithubCli => "github-cli",
            }
        } else {
            self.base_pkg()
        }
    }

    pub fn title(self, lang: Lang) -> &'static str {
        match self {
            Self::IneriumGreeter => "Inerium Greeter",
            Self::IneriumCamera => "Inerium Camera",
            Self::IneriumConverter => "Inerium Converter",
            Self::IneriumNovpn => "Inerium noVPN",
            Self::IneriumMsiCooling => "MSI Cooling",
            Self::Rclone => tr(lang, "rclone (Google Drive)", "rclone (Google Диск)"),
            Self::GithubCli => "GitHub CLI (gh)",
        }
    }

    pub fn description(self, lang: Lang) -> &'static str {
        match self {
            Self::IneriumGreeter => tr(
                lang,
                "Wayland login greeter (greetd)",
                "Wayland-экран входа в систему (greetd)",
            ),
            Self::IneriumCamera => tr(
                lang,
                "Virtual webcam bridge (Android ADB -> /dev/video0, DKMS v4l2loopback-dkms)",
                "Виртуальная веб-камера (Android ADB -> /dev/video0, DKMS v4l2loopback-dkms)",
            ),
            Self::IneriumConverter => tr(
                lang,
                "Dolphin KIO media & document converter",
                "Конвертер файлов и медиа для Dolphin KIO",
            ),
            Self::IneriumNovpn => tr(
                lang,
                "Split-tunneling helper (novpn)",
                "Помощник split-tunneling в обход VPN (novpn)",
            ),
            Self::IneriumMsiCooling => tr(
                lang,
                "MSI EC fan regulator daemon + AUR msi-ec-dkms-git",
                "Демон управления кулерами MSI EC + AUR msi-ec-dkms-git",
            ),
            Self::Rclone => tr(
                lang,
                "Google Drive & cloud storage sync",
                "Синхронизация с Google Drive и облаками",
            ),
            Self::GithubCli => tr(
                lang,
                "GitHub CLI (gh) for repository & auth integration",
                "GitHub CLI (gh) для авторизации и работы с репозиториями",
            ),
        }
    }
}

#[derive(Debug, Clone)]
enum ModuleStatus {
    NotInstalled,
    Greeter { enabled: bool },
    Camera { active: bool },
    Novpn { active: bool },
    MsiCooling { has_msi_ec: bool, active: bool },
    SimpleInstalled,
}

#[derive(Debug, Clone)]
struct ModuleEntryState {
    id: ModuleId,
    status: ModuleStatus,
}

#[derive(Debug, Clone)]
struct ModulesSnapshot {
    has_inerium_repo: bool,
    headers_pkg: String,
    aur_helper: Option<UpgradeHelper>,
    modules: Vec<ModuleEntryState>,
    addons_deployed: bool,
}

pub fn has_inerium_pacman_repo(pacman_conf: &str) -> bool {
    pacman_conf.lines().any(|line| {
        let code = line.split('#').next().unwrap_or("").trim();
        code == "[inerium]"
    })
}

pub fn detect_kernel_headers_pkg_from(
    osrelease: Option<&str>,
    pkgbase_reader: impl Fn(&Path) -> Option<String>,
) -> String {
    if let Some(rel) = osrelease.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from("/usr/lib/modules").join(rel).join("pkgbase");
        if let Some(pkgbase) = pkgbase_reader(&path)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return format!("{pkgbase}-headers");
        }
    }
    "linux-headers".to_string()
}

pub fn detect_kernel_headers_pkg() -> String {
    let osrelease = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok();
    detect_kernel_headers_pkg_from(osrelease.as_deref(), |path| {
        std::fs::read_to_string(path).ok()
    })
}

pub fn build_install_command(
    module: ModuleId,
    has_inerium_repo: bool,
    headers_pkg: &str,
    aur_helper: Option<UpgradeHelper>,
) -> String {
    let pkg = module.repo_pkg(has_inerium_repo);
    match module {
        ModuleId::IneriumCamera => format!("sudo pacman -Syu --needed {headers_pkg} {pkg}"),
        ModuleId::IneriumMsiCooling => {
            let base = format!("sudo pacman -Syu --needed {headers_pkg} {pkg}");
            if let Some(helper @ (UpgradeHelper::Paru | UpgradeHelper::Yay)) = aur_helper {
                format!("{base} && {} -S --needed msi-ec-dkms-git", helper.label())
            } else {
                base
            }
        }
        _ => format!("sudo pacman -Syu --needed {pkg}"),
    }
}

fn systemctl_quiet(args: &[&str]) -> bool {
    Command::new("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn is_module_installed(id: ModuleId, has_pacman: bool) -> bool {
    if has_pacman
        && Command::new("pacman")
            .args(["-T", id.base_pkg()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return true;
    }

    match id {
        ModuleId::IneriumGreeter => {
            Path::new("/usr/bin/inerium-greeter").exists()
                || Path::new("/usr/local/bin/inerium-greeter").exists()
        }
        ModuleId::IneriumCamera => {
            Path::new("/usr/lib/systemd/user/inerium-camera-bridge.service").exists()
                || command_in_path("inerium-camera")
        }
        ModuleId::IneriumConverter => {
            Path::new("/usr/share/kio/servicemenus/converter-document.desktop").exists()
                || command_in_path("dolphin-convert")
        }
        ModuleId::IneriumNovpn => {
            command_in_path("novpn") || Path::new("/usr/lib/systemd/system/novpn.service").exists()
        }
        ModuleId::IneriumMsiCooling => {
            Path::new("/usr/lib/systemd/system/msi-fan-regulator.service").exists()
                || Path::new("/etc/systemd/system/msi-fan-regulator.service").exists()
                || Path::new("/usr/lib/modules-load.d/msi-ec.conf").exists()
        }
        ModuleId::Rclone => command_in_path("rclone"),
        ModuleId::GithubCli => command_in_path("gh"),
    }
}

fn probe_module_status(id: ModuleId, has_pacman: bool) -> ModuleStatus {
    if !is_module_installed(id, has_pacman) {
        return ModuleStatus::NotInstalled;
    }

    match id {
        ModuleId::IneriumGreeter => {
            let enabled = Path::new("/etc/greetd/inerium-greeter.json").exists()
                && systemctl_quiet(&["is-enabled", "--quiet", "greetd.service"]);
            ModuleStatus::Greeter { enabled }
        }
        ModuleId::IneriumCamera => {
            let active =
                systemctl_quiet(&["--user", "is-active", "--quiet", "inerium-camera-bridge.service"]);
            ModuleStatus::Camera { active }
        }
        ModuleId::IneriumNovpn => {
            let active = systemctl_quiet(&["is-active", "--quiet", "novpn.service"]);
            ModuleStatus::Novpn { active }
        }
        ModuleId::IneriumMsiCooling => {
            let has_msi_ec = Path::new("/sys/devices/platform/msi-ec").exists();
            let active = systemctl_quiet(&["is-active", "--quiet", "msi-fan-regulator.service"]);
            ModuleStatus::MsiCooling { has_msi_ec, active }
        }
        ModuleId::IneriumConverter | ModuleId::Rclone | ModuleId::GithubCli => {
            ModuleStatus::SimpleInstalled
        }
    }
}

fn try_deploy_addons(config_home: &Path) -> bool {
    let Some(root) = resolve_asset_root() else {
        return false;
    };
    let first_login_dir = config_home.join("inerium/first-login.d");
    let tracked = ["10-github", "20-gdrive", "30-novpn"];
    let existed_before = [
        first_login_dir.join("10-github").exists(),
        first_login_dir.join("20-gdrive").exists(),
        first_login_dir.join("30-novpn").exists(),
    ];
    if deploy_conditional_addons(&root, config_home, false, command_in_path).is_err() {
        return false;
    }
    tracked
        .iter()
        .zip(existed_before.iter())
        .any(|(name, &was_there)| !was_there && first_login_dir.join(name).exists())
}

fn probe_modules(paths: &SetupPaths) -> ModulesSnapshot {
    let addons_deployed = try_deploy_addons(&paths.config_home);
    let pacman_conf = std::fs::read_to_string("/etc/pacman.conf").unwrap_or_default();
    let has_inerium_repo = has_inerium_pacman_repo(&pacman_conf);
    let headers_pkg = detect_kernel_headers_pkg();
    let aur_helper = detect_upgrade_helper();
    let has_pacman = command_in_path("pacman");

    let modules = ALL_MODULES
        .iter()
        .map(|&id| ModuleEntryState {
            id,
            status: probe_module_status(id, has_pacman),
        })
        .collect();

    ModulesSnapshot {
        has_inerium_repo,
        headers_pkg,
        aur_helper,
        modules,
        addons_deployed,
    }
}

fn copy_to_clipboard(text: &str, status_cb: &StatusCallback, lang: Lang) {
    if let Some(display) = gdk4::Display::default() {
        display.clipboard().set_text(text);
        status_cb.ok(tr(
            lang,
            "Command copied to clipboard",
            "Команда скопирована в буфер обмена",
        ));
    } else {
        status_cb.error(tr(
            lang,
            "Clipboard is unavailable",
            "Буфер обмена недоступен",
        ));
    }
}

fn run_in_external_terminal(cmd: &str, title: &str, status_cb: &StatusCallback, lang: Lang) {
    let Some(term) = resolve_terminal() else {
        status_cb.error(tr(
            lang,
            "No terminal emulator found",
            "Не найден эмулятор терминала",
        ));
        return;
    };
    let prompt = tr(
        lang,
        "Press Enter to close...",
        "Нажмите Enter для закрытия...",
    );
    let shell_cmd = format!("{cmd}; echo; printf '%s' '{prompt}'; read -r _");
    let args = build_terminal_args(&term, Some(title), &["sh", "-c", &shell_cmd]);
    match Command::new(&term).args(&args).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            status_cb.ok(&match lang {
                Lang::En => format!("Opened '{title}' in {term}"),
                Lang::Ru => format!("Запущено «{title}» в {term}"),
            });
        }
        Err(e) => status_cb.error(&format!("Failed to launch {term}: {e}")),
    }
}

fn launch_detached(cmd: &str, status_cb: &StatusCallback, lang: Lang) {
    match Command::new(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            status_cb.ok(&match lang {
                Lang::En => format!("Launched {cmd}"),
                Lang::Ru => format!("Запущено: {cmd}"),
            });
        }
        Err(e) => status_cb.error(&format!("Failed to launch {cmd}: {e}")),
    }
}

fn append_command_row(
    parent: &Box,
    cmd: &str,
    term_title: &str,
    allow_terminal: bool,
    status_cb: &StatusCallback,
    lang: Lang,
) {
    let cmd_lbl = Label::new(Some(cmd));
    cmd_lbl.add_css_class("card-muted");
    cmd_lbl.set_selectable(true);
    cmd_lbl.set_wrap(true);
    cmd_lbl.set_xalign(0.0);
    parent.append(&cmd_lbl);

    let btn_row = Box::new(Orientation::Horizontal, 8);

    let copy_btn = Button::with_label(tr(lang, "📋 Copy", "📋 Копировать"));
    copy_btn.add_css_class("btn-secondary");
    {
        let cmd_c = cmd.to_string();
        let status_c = status_cb.clone();
        copy_btn.connect_clicked(move |_| {
            copy_to_clipboard(&cmd_c, &status_c, lang);
        });
    }
    btn_row.append(&copy_btn);

    if allow_terminal {
        let term_btn = Button::with_label(tr(lang, "󰆍 Terminal", "󰆍 В терминал"));
        term_btn.add_css_class("btn-primary");
        let cmd_c = cmd.to_string();
        let title_c = term_title.to_string();
        let status_c = status_cb.clone();
        term_btn.connect_clicked(move |_| {
            run_in_external_terminal(&cmd_c, &title_c, &status_c, lang);
        });
        btn_row.append(&term_btn);
    }

    parent.append(&btn_row);
}

fn build_module_subcard(
    entry: &ModuleEntryState,
    snapshot: &ModulesSnapshot,
    status_cb: &StatusCallback,
    lang: Lang,
) -> Box {
    let card = Box::new(Orientation::Vertical, 8);
    card.add_css_class("setup-subcard");

    let top_row = Box::new(Orientation::Horizontal, 10);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(entry.id.title(lang)));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title.set_wrap(true);
    info.append(&title);

    let desc = Label::new(Some(entry.id.description(lang)));
    desc.add_css_class("card-muted");
    desc.set_xalign(0.0);
    desc.set_wrap(true);
    info.append(&desc);
    top_row.append(&info);

    let (pill_text, pill_class) = match entry.status {
        ModuleStatus::NotInstalled => (tr(lang, "Not installed", "Не установлен"), "pill-deferred"),
        ModuleStatus::Greeter { enabled: true } => (tr(lang, "Enabled", "Включён"), "pill-ok"),
        ModuleStatus::Greeter { enabled: false } => {
            (tr(lang, "Needs setup", "Требует настройки"), "pill-pending")
        }
        ModuleStatus::Camera { active: true } => (tr(lang, "Active", "Активен"), "pill-ok"),
        ModuleStatus::Camera { active: false } => (tr(lang, "Installed", "Установлен"), "pill-ok"),
        ModuleStatus::Novpn { active: true } => (tr(lang, "Active", "Активен"), "pill-ok"),
        ModuleStatus::Novpn { active: false } => {
            (tr(lang, "Needs setup", "Требует настройки"), "pill-pending")
        }
        ModuleStatus::MsiCooling {
            has_msi_ec: true,
            active: true,
        } => (tr(lang, "Active", "Активен"), "pill-ok"),
        ModuleStatus::MsiCooling { .. } => {
            (tr(lang, "Needs setup", "Требует настройки"), "pill-pending")
        }
        ModuleStatus::SimpleInstalled => (tr(lang, "Installed", "Установлен"), "pill-ok"),
    };

    let pill = Label::new(Some(pill_text));
    pill.add_css_class("pill");
    pill.add_css_class(pill_class);
    pill.set_valign(Align::Center);
    top_row.append(&pill);
    card.append(&top_row);

    match entry.status {
        ModuleStatus::NotInstalled => {
            let cmd = build_install_command(
                entry.id,
                snapshot.has_inerium_repo,
                &snapshot.headers_pkg,
                snapshot.aur_helper,
            );
            let term_title = match lang {
                Lang::En => format!("Install {}", entry.id.title(lang)),
                Lang::Ru => format!("Установка {}", entry.id.title(lang)),
            };
            append_command_row(&card, &cmd, &term_title, true, status_cb, lang);

            if entry.id == ModuleId::IneriumMsiCooling
                && !matches!(
                    snapshot.aur_helper,
                    Some(UpgradeHelper::Paru | UpgradeHelper::Yay)
                )
            {
                let aur_note = Label::new(Some(tr(
                    lang,
                    "Note: AUR helper (paru/yay) not found — install msi-ec-dkms-git from AUR manually.",
                    "Примечание: AUR-хелпер (paru/yay) не найден — доустановите msi-ec-dkms-git из AUR вручную.",
                )));
                aur_note.add_css_class("card-muted");
                aur_note.set_wrap(true);
                aur_note.set_xalign(0.0);
                card.append(&aur_note);
            }
        }
        ModuleStatus::Greeter { enabled: false } => {
            let action_row = Box::new(Orientation::Horizontal, 8);
            let enable_btn = Button::with_label(tr(lang, "Enable Greeter", "Включить Greeter"));
            enable_btn.add_css_class("btn-primary");
            let status_c = status_cb.clone();
            enable_btn.connect_clicked(move |_| {
                run_in_external_terminal(
                    "sudo inerium greeter enable",
                    tr(lang, "Enable Greeter", "Включение Greeter"),
                    &status_c,
                    lang,
                );
            });
            action_row.append(&enable_btn);
            card.append(&action_row);
        }
        ModuleStatus::Camera { .. } => {
            let action_row = Box::new(Orientation::Horizontal, 8);
            let open_btn = Button::with_label(tr(lang, "Open Camera", "Открыть камеру"));
            open_btn.add_css_class("btn-primary");
            let status_c = status_cb.clone();
            open_btn.connect_clicked(move |_| {
                launch_detached("inerium-camera", &status_c, lang);
            });
            action_row.append(&open_btn);
            card.append(&action_row);
        }
        ModuleStatus::MsiCooling {
            has_msi_ec: false, ..
        } => {
            let hint = Label::new(Some(tr(
                lang,
                "Kernel module msi-ec is not loaded (/sys/devices/platform/msi-ec missing). Install msi-ec-dkms-git from AUR:",
                "Модуль ядра msi-ec не загружен (отсутствует /sys/devices/platform/msi-ec). Установите msi-ec-dkms-git из AUR:",
            )));
            hint.add_css_class("card-muted");
            hint.set_wrap(true);
            hint.set_xalign(0.0);
            card.append(&hint);

            let aur_cmd = match snapshot.aur_helper {
                Some(helper @ (UpgradeHelper::Paru | UpgradeHelper::Yay)) => {
                    format!("{} -S --needed msi-ec-dkms-git", helper.label())
                }
                _ => "paru -S --needed msi-ec-dkms-git".to_string(),
            };
            let has_aur_helper = matches!(
                snapshot.aur_helper,
                Some(UpgradeHelper::Paru | UpgradeHelper::Yay)
            );
            append_command_row(
                &card,
                &aur_cmd,
                tr(lang, "Install msi-ec-dkms-git", "Установка msi-ec-dkms-git"),
                has_aur_helper,
                status_cb,
                lang,
            );
        }
        ModuleStatus::MsiCooling {
            has_msi_ec: true,
            active: false,
        } => {
            let hint = Label::new(Some(tr(
                lang,
                "Service msi-fan-regulator.service is inactive. Enable and start it:",
                "Сервис msi-fan-regulator.service не активен. Включите и запустите его:",
            )));
            hint.add_css_class("card-muted");
            hint.set_wrap(true);
            hint.set_xalign(0.0);
            card.append(&hint);

            append_command_row(
                &card,
                "sudo systemctl enable --now msi-fan-regulator.service",
                tr(lang, "Enable MSI Cooling", "Запуск MSI Cooling"),
                true,
                status_cb,
                lang,
            );
        }
        ModuleStatus::Novpn { .. } => {
            let note = Label::new(Some(tr(
                lang,
                "Configuration is available in the \"Accounts & Setup Steps\" section below.",
                "Настройка доступна в секции «Аккаунты и шаги настройки» ниже.",
            )));
            note.add_css_class("card-muted");
            note.set_wrap(true);
            note.set_xalign(0.0);
            card.append(&note);
        }
        ModuleStatus::Greeter { enabled: true }
        | ModuleStatus::MsiCooling {
            has_msi_ec: true,
            active: true,
        } => {}
        ModuleStatus::SimpleInstalled => {
            if matches!(entry.id, ModuleId::Rclone | ModuleId::GithubCli) {
                let note = Label::new(Some(tr(
                    lang,
                    "Configuration is available in the \"Accounts & Setup Steps\" section below.",
                    "Настройка доступна в секции «Аккаунты и шаги настройки» ниже.",
                )));
                note.add_css_class("card-muted");
                note.set_wrap(true);
                note.set_xalign(0.0);
                card.append(&note);
            }
        }
    }

    card
}

pub fn build_modules_card<FAddons>(
    paths: SetupPaths,
    status_cb: StatusCallback,
    lang: Lang,
    on_addons_deployed: FAddons,
) -> (Box, Rc<dyn Fn()>)
where
    FAddons: Fn() + 'static,
{
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let title = Label::new(Some(tr(lang, "Optional Modules", "Опциональные модули")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    card.append(&title);

    let warn = Label::new(Some(tr(
        lang,
        "Installing packages runs pacman -Syu in an external terminal (never inside the embedded terminal).",
        "Установка пакетов выполняет pacman -Syu во внешнем терминале (без запуска во встроенном терминале).",
    )));
    warn.add_css_class("card-muted");
    warn.set_wrap(true);
    warn.set_xalign(0.0);
    card.append(&warn);

    let list_container = Box::new(Orientation::Vertical, 8);
    let loading_lbl = Label::new(Some(tr(
        lang,
        "Checking installed modules...",
        "Проверка установленных модулей...",
    )));
    loading_lbl.add_css_class("card-muted");
    loading_lbl.set_xalign(0.0);
    list_container.append(&loading_lbl);
    card.append(&list_container);

    let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    let on_addons_rc: Rc<dyn Fn()> = Rc::new(on_addons_deployed);
    let container_weak = list_container.downgrade();

    let refresh_modules: Rc<dyn Fn()> = {
        Rc::new(move || {
            let next_gen = generation.get().wrapping_add(1);
            generation.set(next_gen);

            let paths_bg = paths.clone();
            let status_c = status_cb.clone();
            let gen_c = generation.clone();
            let on_addons_c = on_addons_rc.clone();
            let weak_c = container_weak.clone();

            glib::MainContext::default().spawn_local(async move {
                let Ok(snapshot) = gio::spawn_blocking(move || probe_modules(&paths_bg)).await
                else {
                    return;
                };
                if gen_c.get() != next_gen {
                    return;
                }
                let Some(container) = weak_c.upgrade() else {
                    return;
                };

                while let Some(child) = container.first_child() {
                    container.remove(&child);
                }
                for entry in &snapshot.modules {
                    let subcard = build_module_subcard(entry, &snapshot, &status_c, lang);
                    container.append(&subcard);
                }

                if snapshot.addons_deployed {
                    on_addons_c();
                }
            });
        })
    };

    refresh_modules();
    (card, refresh_modules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_has_inerium_pacman_repo() {
        let with_repo = "\
[options]
HoldPkg = pacman glibc

# [inerium]
[core]
Include = /etc/pacman.d/mirrorlist

[inerium]
SigLevel = Optional TrustAll
Server = https://example.com/$arch
";
        assert!(has_inerium_pacman_repo(with_repo));

        let commented_only = "\
[core]
# [inerium]
#Server = https://example.com/$arch
[inerium-testing]
";
        assert!(!has_inerium_pacman_repo(commented_only));
        assert!(!has_inerium_pacman_repo(""));
    }

    #[test]
    fn test_detect_kernel_headers_pkg_from() {
        let pkg = detect_kernel_headers_pkg_from(Some("6.12.1-2-cachyos\n"), |path| {
            assert_eq!(
                path,
                Path::new("/usr/lib/modules/6.12.1-2-cachyos/pkgbase")
            );
            Some("linux-cachyos\n".to_string())
        });
        assert_eq!(pkg, "linux-cachyos-headers");

        let fallback_missing =
            detect_kernel_headers_pkg_from(Some("6.12.1-2-cachyos"), |_| None);
        assert_eq!(fallback_missing, "linux-headers");

        let fallback_no_osrelease = detect_kernel_headers_pkg_from(None, |_| Some("linux-zen".into()));
        assert_eq!(fallback_no_osrelease, "linux-headers");
    }

    #[test]
    fn test_build_install_command() {
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                true,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ),
            "sudo pacman -Syu --needed inerium-greeter-bin"
        );
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                false,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ),
            "sudo pacman -Syu --needed inerium-greeter"
        );
        assert_eq!(
            build_install_command(
                ModuleId::IneriumNovpn,
                true,
                "linux-headers",
                None,
            ),
            "sudo pacman -Syu --needed inerium-novpn"
        );
        assert_eq!(
            build_install_command(
                ModuleId::IneriumCamera,
                true,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ),
            "sudo pacman -Syu --needed linux-cachyos-headers inerium-camera-bin"
        );
        assert_eq!(
            build_install_command(
                ModuleId::IneriumMsiCooling,
                true,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ),
            "sudo pacman -Syu --needed linux-cachyos-headers inerium-msi-cooling-bin && paru -S --needed msi-ec-dkms-git"
        );
        assert_eq!(
            build_install_command(
                ModuleId::IneriumMsiCooling,
                false,
                "linux-headers",
                Some(UpgradeHelper::Pacman),
            ),
            "sudo pacman -Syu --needed linux-headers inerium-msi-cooling"
        );
        assert_eq!(
            build_install_command(ModuleId::Rclone, true, "linux-headers", None),
            "sudo pacman -Syu --needed rclone"
        );
        assert_eq!(
            build_install_command(ModuleId::GithubCli, false, "linux-headers", None),
            "sudo pacman -Syu --needed github-cli"
        );
    }
}
