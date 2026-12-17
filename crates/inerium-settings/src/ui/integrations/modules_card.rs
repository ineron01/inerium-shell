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
    IneriumConverter,
    IneriumNovpn,
    IneriumMsiCooling,
    Rclone,
}

const ALL_MODULES: [ModuleId; 5] = [
    ModuleId::IneriumGreeter,
    ModuleId::IneriumConverter,
    ModuleId::IneriumNovpn,
    ModuleId::IneriumMsiCooling,
    ModuleId::Rclone,
];

impl ModuleId {
    pub fn base_pkg(self) -> &'static str {
        match self {
            Self::IneriumGreeter => "inerium-greeter",
            Self::IneriumConverter => "inerium-converter",
            Self::IneriumNovpn => "inerium-novpn",
            Self::IneriumMsiCooling => "inerium-msi-cooling",
            Self::Rclone => "rclone",
        }
    }

    pub fn repo_pkg(self, has_inerium_repo: bool) -> &'static str {
        if has_inerium_repo {
            match self {
                Self::IneriumGreeter => "inerium-greeter-bin",
                Self::IneriumConverter => "inerium-converter-bin",
                Self::IneriumMsiCooling => "inerium-msi-cooling-bin",
                Self::IneriumNovpn => "inerium-novpn-bin",
                Self::Rclone => "rclone",
            }
        } else {
            self.base_pkg()
        }
    }

    pub fn title(self, lang: Lang) -> &'static str {
        match self {
            Self::IneriumGreeter => "Inerium Greeter",
            Self::IneriumConverter => "Inerium Converter",
            Self::IneriumNovpn => "Inerium noVPN",
            Self::IneriumMsiCooling => "MSI Cooling",
            Self::Rclone => tr(lang, "rclone (Google Drive)", "rclone (Google Диск)"),
        }
    }

    pub fn description(self, lang: Lang) -> &'static str {
        match self {
            Self::IneriumGreeter => tr(
                lang,
                "Wayland login greeter (greetd)",
                "Wayland-экран входа в систему (greetd)",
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
        }
    }
}

#[derive(Debug, Clone)]
enum ModuleStatus {
    NotInstalled,
    Greeter { enabled: bool },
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
    quick_share_client: Option<inerium_tools::desktop::QuickShareClient>,
    quick_share_kio_enabled: bool,
    has_flatpak: bool,
    installed_qs_sys_pkg: Option<&'static str>,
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
) -> Option<String> {
    let pkg = module.repo_pkg(has_inerium_repo);
    if module == ModuleId::Rclone {
        return Some(format!("sudo pacman -Syu --needed {pkg}"));
    }

    if has_inerium_repo {
        return Some(match module {
            ModuleId::IneriumMsiCooling => {
                let base = format!("sudo pacman -Syu --needed {headers_pkg} {pkg}");
                if let Some(helper @ (UpgradeHelper::Paru | UpgradeHelper::Yay)) = aur_helper {
                    format!("{base} && {} -S --needed msi-ec-dkms-git", helper.label())
                } else {
                    base
                }
            }
            _ => format!("sudo pacman -Syu --needed {pkg}"),
        });
    }

    let helper = match aur_helper {
        Some(h @ (UpgradeHelper::Paru | UpgradeHelper::Yay)) => h,
        _ => return None,
    };

    Some(match module {
        ModuleId::IneriumMsiCooling => format!(
            "{} -S --needed {headers_pkg} {pkg} msi-ec-dkms-git",
            helper.label()
        ),
        _ => format!("{} -S --needed {pkg}", helper.label()),
    })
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
                || Path::new("/usr/lib/modules-load.d/msi-fan-regulator.conf").exists()
                || Path::new("/usr/lib/modules-load.d/msi-ec.conf").exists()
        }
        ModuleId::Rclone => command_in_path("rclone"),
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
        ModuleId::IneriumNovpn => {
            let active = systemctl_quiet(&["is-active", "--quiet", "novpn.service"]);
            ModuleStatus::Novpn { active }
        }
        ModuleId::IneriumMsiCooling => {
            let has_msi_ec = Path::new("/sys/devices/platform/msi-ec").exists();
            let active = systemctl_quiet(&["is-active", "--quiet", "msi-fan-regulator.service"]);
            ModuleStatus::MsiCooling { has_msi_ec, active }
        }
        ModuleId::IneriumConverter | ModuleId::Rclone => ModuleStatus::SimpleInstalled,
    }
}

fn try_deploy_addons(config_home: &Path) -> bool {
    let Some(root) = resolve_asset_root() else {
        return false;
    };
    let filter_txt = config_home.join("rclone/filter.txt");
    let existed_before = filter_txt.exists();
    if deploy_conditional_addons(&root, config_home, false, command_in_path).is_err() {
        return false;
    }
    !existed_before && filter_txt.exists()
}

pub fn is_msi_host_from(sys_vendor: Option<&str>, has_msi_ec: bool) -> bool {
    if has_msi_ec {
        return true;
    }
    sys_vendor.is_some_and(|v| {
        let lower = v.trim().to_ascii_lowercase();
        lower.contains("msi") || lower.contains("micro-star")
    })
}

fn is_msi_host() -> bool {
    let sys_vendor = std::fs::read_to_string("/sys/devices/virtual/dmi/id/sys_vendor").ok();
    let has_msi_ec = Path::new("/sys/devices/platform/msi-ec").exists();
    is_msi_host_from(sys_vendor.as_deref(), has_msi_ec)
}

fn probe_modules(paths: &SetupPaths) -> ModulesSnapshot {
    let addons_deployed = try_deploy_addons(&paths.config_home);
    let pacman_conf = std::fs::read_to_string("/etc/pacman.conf").unwrap_or_default();
    let has_inerium_repo = has_inerium_pacman_repo(&pacman_conf);
    let headers_pkg = detect_kernel_headers_pkg();
    let aur_helper = detect_upgrade_helper();
    let has_pacman = command_in_path("pacman");
    let msi_host = is_msi_host();

    let modules = ALL_MODULES
        .iter()
        .copied()
        .filter(|&id| id != ModuleId::IneriumMsiCooling || msi_host)
        .map(|id| ModuleEntryState {
            id,
            status: probe_module_status(id, has_pacman),
        })
        .collect();

    let quick_share_client = inerium_tools::desktop::detect_quick_share_client();
    if quick_share_client.is_some() {
        let _ = inerium_tools::desktop::sync_quick_share_kio_if_enabled(quick_share_client);
    }
    let quick_share_kio_enabled = inerium_tools::desktop::is_quick_share_kio_enabled();
    let has_flatpak = command_in_path("flatpak");
    let installed_qs_sys_pkg = if has_pacman {
        [
            "packet",
            "rquickshare-x-bin",
            "rquickshare-x",
            "rquickshare-next-git",
            "rquickshare-next",
            "rquickshare-bin",
            "rquickshare",
        ]
        .into_iter()
        .find(|pkg| {
            Command::new("pacman")
                .args(["-Q", pkg])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
    } else {
        None
    };

    ModulesSnapshot {
        has_inerium_repo,
        headers_pkg,
        aur_helper,
        modules,
        addons_deployed,
        quick_share_client,
        quick_share_kio_enabled,
        has_flatpak,
        installed_qs_sys_pkg,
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

    let copy_btn = crate::ui::icon_button("📋", tr(lang, "Copy", "Копировать"));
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
        let term_btn = crate::ui::icon_button("󰆍", tr(lang, "Terminal", "В терминал"));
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
            if let Some(cmd) = build_install_command(
                entry.id,
                snapshot.has_inerium_repo,
                &snapshot.headers_pkg,
                snapshot.aur_helper,
            ) {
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
            } else {
                let hint = Label::new(Some(tr(
                    lang,
                    "Add the [inerium] repository to /etc/pacman.conf or install paru/yay to install this module.",
                    "Добавьте репозиторий [inerium] в /etc/pacman.conf или установите paru/yay для установки этого модуля.",
                )));
                hint.add_css_class("card-muted");
                hint.set_wrap(true);
                hint.set_xalign(0.0);
                card.append(&hint);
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
                "Manage service and direct browser shortcuts in the noVPN section below.",
                "Управление службой и ярлыками браузеров — в секции noVPN ниже.",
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
            if entry.id == ModuleId::Rclone {
                let note = Label::new(Some(tr(
                    lang,
                    "Manage Google Drive and WebDAV mounts in the Cloud Storage section below.",
                    "Управление Google Drive и WebDAV — в секции «Облачные диски» ниже.",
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

fn build_quick_share_subcard(
    snapshot: &ModulesSnapshot,
    status_cb: &StatusCallback,
    lang: Lang,
    generation: &Rc<Cell<u64>>,
) -> Box {
    let sub = Box::new(Orientation::Vertical, 8);
    sub.add_css_class("setup-subcard");

    let header = Box::new(Orientation::Horizontal, 8);
    let title = Label::new(Some("Quick Share (Packet / RQuickShare)"));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    header.append(&title);

    let status_text = if snapshot.quick_share_client.is_some() {
        tr(lang, "Installed", "Установлен")
    } else {
        tr(lang, "Not installed", "Не установлен")
    };
    let badge = Label::new(Some(status_text));
    badge.add_css_class("pill");
    badge.add_css_class(if snapshot.quick_share_client.is_some() {
        "pill-ok"
    } else {
        "pill-deferred"
    });
    badge.set_valign(Align::Center);
    header.append(&badge);
    sub.append(&header);

    let desc_text = match snapshot.quick_share_client {
        Some(client) => match lang {
            Lang::En => format!(
                "Wireless file sharing with Android devices (detected: {}).",
                client.display_name()
            ),
            Lang::Ru => format!(
                "Беспроводная передача файлов с Android-устройствами (клиент: {}).",
                client.display_name()
            ),
        },
        None => tr(
            lang,
            "Wireless file sharing with Android devices (Quick Share / Nearby Share).",
            "Беспроводная передача файлов с Android-устройствами (Quick Share / Nearby Share).",
        )
        .to_string(),
    };
    let desc = Label::new(Some(&desc_text));
    desc.add_css_class("card-meta");
    desc.set_xalign(0.0);
    desc.set_wrap(true);
    sub.append(&desc);

    let kio_row = Box::new(Orientation::Horizontal, 10);
    let kio_lbl = Label::new(Some(tr(
        lang,
        "Dolphin context menu (Send via Quick Share)",
        "Пункт в меню Dolphin (Отправить через Quick Share)",
    )));
    kio_lbl.add_css_class("card-meta");
    kio_lbl.set_xalign(0.0);
    kio_lbl.set_hexpand(true);
    kio_lbl.set_wrap(true);
    kio_row.append(&kio_lbl);

    let kio_sw = gtk4::Switch::new();
    kio_sw.set_valign(Align::Center);
    kio_sw.set_active(snapshot.quick_share_kio_enabled);
    kio_sw.set_sensitive(
        snapshot.quick_share_client.is_some() || snapshot.quick_share_kio_enabled,
    );
    kio_row.append(&kio_sw);
    sub.append(&kio_row);

    let kio_hint = Label::new(Some(tr(
        lang,
        "Tip: right-click a file in Dolphin (“Send via Quick Share” or under “Actions”).",
        "Подсказка: ПКМ по файлу в Dolphin («Отправить через Quick Share» или в «Действия»).",
    )));
    kio_hint.add_css_class("card-muted");
    kio_hint.set_xalign(0.0);
    kio_hint.set_wrap(true);
    sub.append(&kio_hint);

    let syncing_kio = Rc::new(Cell::new(false));
    let sub_weak = sub.downgrade();
    let kio_sw_weak = kio_sw.downgrade();

    {
        let gen_c = Rc::clone(generation);
        let expected_gen = gen_c.get();
        let sub_w = sub_weak.clone();
        let sw_w = kio_sw_weak.clone();
        let sync_c = Rc::clone(&syncing_kio);
        let status_c = status_cb.clone();

        kio_sw.connect_state_set(move |_, desired| {
            if sync_c.get() {
                return glib::Propagation::Proceed;
            }
            let gen_c2 = Rc::clone(&gen_c);
            let sub_w2 = sub_w.clone();
            let sw_w2 = sw_w.clone();
            let sync_c2 = Rc::clone(&sync_c);
            let status_c2 = status_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    inerium_tools::desktop::set_quick_share_kio_enabled(desired)
                })
                .await;
                if sub_w2.upgrade().is_none() || gen_c2.get() != expected_gen {
                    return;
                }
                match res {
                    Ok(Ok(())) => status_c2.ok(if desired {
                        tr(
                            lang,
                            "Dolphin Quick Share menu enabled",
                            "Пункт Quick Share в Dolphin включён",
                        )
                    } else {
                        tr(
                            lang,
                            "Dolphin Quick Share menu removed",
                            "Пункт Quick Share в Dolphin удалён",
                        )
                    }),
                    Ok(Err(e)) => {
                        if let Some(sw) = sw_w2.upgrade() {
                            sync_c2.set(true);
                            sw.set_active(!desired);
                            sync_c2.set(false);
                        }
                        status_c2.error(&e);
                    }
                    Err(e) => status_c2.error(&format!("Task failed: {e:?}")),
                }
            });
            glib::Propagation::Proceed
        });
    }

    let btn_row = Box::new(Orientation::Horizontal, 8);
    btn_row.set_halign(Align::End);

    if let Some(client) = snapshot.quick_share_client {
        let open_btn = Button::with_label(tr(lang, "Launch", "Запустить"));
        open_btn.add_css_class("btn-secondary");
        {
            let status_c = status_cb.clone();
            open_btn.connect_clicked(move |_| {
                let status_c2 = status_c.clone();
                glib::MainContext::default().spawn_local(async move {
                    let res = gio::spawn_blocking(|| {
                        inerium_tools::desktop::launch_quick_share(&[]).map(|_| ())
                    })
                    .await;
                    if let Ok(Err(e)) = res {
                        status_c2.error(&e);
                    }
                });
            });
        }
        btn_row.append(&open_btn);

        let remove_btn = Button::with_label(tr(lang, "Remove", "Удалить"));
        remove_btn.add_css_class("flat-btn");
        {
            let gen_c = Rc::clone(generation);
            let expected_gen = gen_c.get();
            let sub_w = sub_weak.clone();
            let sw_w = kio_sw_weak.clone();
            let sync_c = Rc::clone(&syncing_kio);
            let status_c = status_cb.clone();
            let sys_pkg = snapshot.installed_qs_sys_pkg;

            remove_btn.connect_clicked(move |_| {
                let cmd = match client {
                    inerium_tools::desktop::QuickShareClient::PacketFlatpak => {
                        Some("flatpak uninstall -y io.github.nozwock.Packet".to_string())
                    }
                    inerium_tools::desktop::QuickShareClient::RQuickShareFlatpak(app_id) => {
                        Some(format!("flatpak uninstall -y {app_id}"))
                    }
                    inerium_tools::desktop::QuickShareClient::PacketNative
                    | inerium_tools::desktop::QuickShareClient::RQuickShareX
                    | inerium_tools::desktop::QuickShareClient::RQuickShareNext
                    | inerium_tools::desktop::QuickShareClient::RQuickShare => {
                        sys_pkg.map(|pkg| format!("sudo pacman -Rs {pkg}"))
                    }
                };
                let Some(remove_cmd) = cmd else {
                    status_c.error(tr(
                        lang,
                        "Package is not managed by pacman/flatpak; remove it manually.",
                        "Пакет установлен не через pacman/flatpak; удалите его вручную.",
                    ));
                    return;
                };

                let gen_c2 = Rc::clone(&gen_c);
                let sub_w2 = sub_w.clone();
                let sw_w2 = sw_w.clone();
                let sync_c2 = Rc::clone(&sync_c);
                glib::MainContext::default().spawn_local(async move {
                    let _ = gio::spawn_blocking(|| {
                        inerium_tools::desktop::set_quick_share_kio_enabled(false)
                    })
                    .await;
                    if sub_w2.upgrade().is_some()
                        && gen_c2.get() == expected_gen
                        && let Some(sw) = sw_w2.upgrade()
                    {
                        sync_c2.set(true);
                        sw.set_active(false);
                        sync_c2.set(false);
                    }
                });

                run_in_external_terminal(
                    &remove_cmd,
                    tr(lang, "Remove Quick Share", "Удаление Quick Share"),
                    &status_c,
                    lang,
                );
            });
        }
        btn_row.append(&remove_btn);
    } else {
        let install_btn = Button::with_label(tr(lang, "Install", "Установить"));
        install_btn.add_css_class("btn-primary");
        {
            let has_flatpak = snapshot.has_flatpak;
            let aur_cmd = match snapshot.aur_helper {
                Some(UpgradeHelper::Paru) => Some("paru"),
                Some(UpgradeHelper::Yay) => Some("yay"),
                _ => None,
            };
            let status_c = status_cb.clone();
            install_btn.connect_clicked(move |_| {
                let cmd = if has_flatpak {
                    "flatpak remote-add --if-not-exists --user flathub https://dl.flathub.org/repo/flathub.flatpakrepo && flatpak install -y --user flathub io.github.nozwock.Packet".to_string()
                } else if let Some(aur) = aur_cmd {
                    format!("{aur} -S --needed rquickshare-x-bin")
                } else {
                    status_c.error(tr(
                        lang,
                        "Install flatpak or an AUR helper (paru/yay) to install Quick Share.",
                        "Установите flatpak или AUR-помощник (paru/yay) для установки Quick Share.",
                    ));
                    return;
                };
                run_in_external_terminal(
                    &cmd,
                    tr(lang, "Install Quick Share", "Установка Quick Share"),
                    &status_c,
                    lang,
                );
            });
        }
        btn_row.append(&install_btn);
    }

    sub.append(&btn_row);
    sub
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
                let qs_subcard = build_quick_share_subcard(&snapshot, &status_c, lang, &gen_c);
                container.append(&qs_subcard);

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
        // [inerium] repo present -> pacman
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                true,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ).as_deref(),
            Some("sudo pacman -Syu --needed inerium-greeter-bin")
        );
        // [inerium] absent + paru -> paru
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                false,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ).as_deref(),
            Some("paru -S --needed inerium-greeter")
        );
        // [inerium] absent + yay -> yay
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                false,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Yay),
            ).as_deref(),
            Some("yay -S --needed inerium-greeter")
        );
        // [inerium] absent + no AUR helper -> None
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                false,
                "linux-cachyos-headers",
                None,
            ),
            None
        );
        assert_eq!(
            build_install_command(
                ModuleId::IneriumGreeter,
                false,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Pacman),
            ),
            None
        );
        // [inerium] present + no AUR helper -> pacman
        assert_eq!(
            build_install_command(
                ModuleId::IneriumNovpn,
                true,
                "linux-headers",
                None,
            ).as_deref(),
            Some("sudo pacman -Syu --needed inerium-novpn-bin")
        );
        // MSI cooling with [inerium] + paru
        assert_eq!(
            build_install_command(
                ModuleId::IneriumMsiCooling,
                true,
                "linux-cachyos-headers",
                Some(UpgradeHelper::Paru),
            ).as_deref(),
            Some("sudo pacman -Syu --needed linux-cachyos-headers inerium-msi-cooling-bin && paru -S --needed msi-ec-dkms-git")
        );
        // MSI cooling without [inerium] + yay
        assert_eq!(
            build_install_command(
                ModuleId::IneriumMsiCooling,
                false,
                "linux-headers",
                Some(UpgradeHelper::Yay),
            ).as_deref(),
            Some("yay -S --needed linux-headers inerium-msi-cooling msi-ec-dkms-git")
        );
        // MSI cooling without [inerium] + no AUR helper -> None
        assert_eq!(
            build_install_command(
                ModuleId::IneriumMsiCooling,
                false,
                "linux-headers",
                Some(UpgradeHelper::Pacman),
            ),
            None
        );
        // Official repo package works even without [inerium] or AUR helper
        assert_eq!(
            build_install_command(ModuleId::Rclone, true, "linux-headers", None).as_deref(),
            Some("sudo pacman -Syu --needed rclone")
        );
        assert_eq!(
            build_install_command(ModuleId::Rclone, false, "linux-headers", None).as_deref(),
            Some("sudo pacman -Syu --needed rclone")
        );
    }

    #[test]
    fn test_is_msi_host_from() {
        assert!(is_msi_host_from(Some("MSI\n"), false));
        assert!(is_msi_host_from(Some("Micro-Star International Co., Ltd."), false));
        assert!(is_msi_host_from(None, true));
        assert!(!is_msi_host_from(Some("ASUSTeK COMPUTER INC."), false));
        assert!(!is_msi_host_from(None, false));
    }
}
