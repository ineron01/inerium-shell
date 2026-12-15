#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DropDown, Entry, Label, Orientation, PasswordEntry, Revealer,
    RevealerTransitionType, StringList, ToggleButton, glib,
};
use inerium_hw::sysfs::{config_dir, home_dir};
use inerium_tools::desktop::{command_in_path, open_folder};
use inerium_tools::tools::init::resolve_asset_root;

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

type RefreshSlot = Rc<RefCell<Option<Weak<dyn Fn()>>>>;
type ActivePidSlot = Arc<Mutex<Option<u32>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudMountStatus {
    NotConnected,
    Mounted,
    Error,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebdavEntry {
    name: String,
    mount_path: PathBuf,
    status: CloudMountStatus,
}

#[derive(Debug, Clone)]
struct CloudSnapshot {
    rclone_installed: bool,
    gdrive_status: CloudMountStatus,
    gdrive_mount_path: PathBuf,
    webdav_remotes: Vec<WebdavEntry>,
}

/// Parses `rclone listremotes --long` output into `(name, remote_type)` pairs.
pub fn parse_rclone_remotes(output: &str) -> Vec<(String, String)> {
    let mut remotes = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(raw_name) = parts.next() else {
            continue;
        };
        let Some(remote_type) = parts.next() else {
            continue;
        };
        let Some(name) = raw_name.strip_suffix(':') else {
            continue;
        };
        if name.is_empty() || remote_type.is_empty() {
            continue;
        }
        remotes.push((name.to_string(), remote_type.to_string()));
    }
    remotes
}

/// Validates and normalizes a custom rclone remote name (`1..=32` chars `[a-z0-9_-]`, excluding `"gdrive"`).
pub fn normalize_remote_name(raw: &str) -> Result<String, String> {
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty() || name.len() > 32 {
        return Err("Remote name must be 1..=32 characters".to_string());
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err("Remote name may only contain [a-z0-9_-]".to_string());
    }
    if name == "gdrive" {
        return Err("Remote name 'gdrive' is reserved for Google Drive".to_string());
    }
    Ok(name)
}

/// Validates a WebDAV URL (`http://` or `https://`, no whitespace or control characters).
pub fn validate_webdav_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "URL must start with https:// or http://".to_string())?;
    if rest.is_empty() || rest.starts_with('/') {
        return Err("URL must include a hostname".to_string());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL must not contain whitespace or control characters".to_string());
    }
    Ok(url.to_string())
}

/// Maps remote existence, mount state, and systemd failure state to `CloudMountStatus`.
pub fn determine_mount_status(
    remote_exists: bool,
    is_mounted: bool,
    is_failed: bool,
) -> CloudMountStatus {
    if !remote_exists {
        CloudMountStatus::NotConnected
    } else if is_mounted {
        CloudMountStatus::Mounted
    } else if is_failed {
        CloudMountStatus::Error
    } else {
        CloudMountStatus::Disconnected
    }
}

fn is_mountpoint(path: &Path) -> bool {
    Command::new("mountpoint")
        .arg("-q")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn is_user_unit_failed(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", "is-failed", "--quiet", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn rclone_conf_path() -> PathBuf {
    config_dir().join("rclone/rclone.conf")
}

fn ensure_rclone_unit_and_filter(unit_name: &str) -> Result<(), String> {
    let cfg = config_dir();
    let rclone_dir = cfg.join("rclone");
    std::fs::create_dir_all(&rclone_dir)
        .map_err(|e| format!("Failed to create rclone config dir: {e}"))?;

    let filter_dst = rclone_dir.join("filter.txt");
    let asset_root = resolve_asset_root();

    if !filter_dst.exists() && !filter_dst.is_symlink() {
        if let Some(ref root) = asset_root {
            let filter_src = root.join("config/rclone/filter.txt");
            if filter_src.is_file() {
                std::fs::copy(&filter_src, &filter_dst)
                    .map_err(|e| format!("Failed to copy filter.txt: {e}"))?;
            }
        }
        if !filter_dst.exists() && !filter_dst.is_symlink() {
            std::fs::write(&filter_dst, b"")
                .map_err(|e| format!("Failed to create filter.txt: {e}"))?;
        }
    }

    let sys_unit = Path::new("/usr/lib/systemd/user").join(unit_name);
    let user_unit_dst = cfg.join("systemd/user").join(unit_name);
    if !sys_unit.exists()
        && !user_unit_dst.exists()
        && !user_unit_dst.is_symlink()
        && let Some(ref root) = asset_root
    {
        let unit_src = root.join("config/systemd/user").join(unit_name);
        if unit_src.is_file() {
            if let Some(parent) = user_unit_dst.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create systemd user dir: {e}"))?;
            }
            std::fs::copy(&unit_src, &user_unit_dst)
                .map_err(|e| format!("Failed to copy {unit_name}: {e}"))?;
        }
    }

    Ok(())
}

fn probe_cloud_snapshot() -> CloudSnapshot {
    let home = home_dir();
    let gdrive_mount_path = home.join("GoogleDrive");

    if !command_in_path("rclone") {
        return CloudSnapshot {
            rclone_installed: false,
            gdrive_status: CloudMountStatus::NotConnected,
            gdrive_mount_path,
            webdav_remotes: Vec::new(),
        };
    }

    let conf = rclone_conf_path();
    let remotes = if conf.is_file() {
        Command::new("rclone")
            .args(["listremotes", "--long", "--config"])
            .arg(&conf)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| parse_rclone_remotes(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let gdrive_exists = remotes
        .iter()
        .any(|(name, rtype)| name == "gdrive" && rtype == "drive");
    let gdrive_status = determine_mount_status(
        gdrive_exists,
        gdrive_exists && is_mountpoint(&gdrive_mount_path),
        gdrive_exists && is_user_unit_failed("gdrive.service"),
    );

    let mut webdav_remotes = Vec::new();
    for (name, rtype) in remotes {
        if rtype == "webdav" {
            let mount_path = home.join("Cloud").join(&name);
            let unit = format!("inerium-rclone@{name}.service");
            let status = determine_mount_status(
                true,
                is_mountpoint(&mount_path),
                is_user_unit_failed(&unit),
            );
            webdav_remotes.push(WebdavEntry {
                name,
                mount_path,
                status,
            });
        }
    }

    CloudSnapshot {
        rclone_installed: true,
        gdrive_status,
        gdrive_mount_path,
        webdav_remotes,
    }
}

fn status_pill_spec(status: CloudMountStatus, lang: Lang) -> (&'static str, &'static str) {
    match status {
        CloudMountStatus::Mounted => (tr(lang, "Mounted", "Смонтировано"), "pill-ok"),
        CloudMountStatus::Error => (tr(lang, "Error", "Ошибка"), "pill-pending"),
        CloudMountStatus::Disconnected => (tr(lang, "Not mounted", "Не смонтировано"), "pill-deferred"),
        CloudMountStatus::NotConnected => (tr(lang, "Not connected", "Не подключено"), "pill-deferred"),
    }
}

fn run_systemctl_user(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("systemctl --user {} failed: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("systemctl --user {} exited with {}", args.join(" "), out.status)
        } else {
            stderr
        })
    }
}

fn remount_unit(unit: &str) -> Result<(), String> {
    run_systemctl_user(&["daemon-reload"])?;
    let _ = Command::new("systemctl")
        .args(["--user", "reset-failed", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    run_systemctl_user(&["restart", unit])
}

fn disconnect_remote(unit: &str, mount_path: &Path, remote_name: &str) -> Result<(), String> {
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if is_mountpoint(mount_path) {
        let _ = Command::new("fusermount3")
            .arg("-uz")
            .arg(mount_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    let conf = rclone_conf_path();
    let out = Command::new("rclone")
        .args(["config", "delete", remote_name, "--config"])
        .arg(&conf)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("rclone config delete failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("rclone config delete {remote_name} failed")
        } else {
            stderr
        });
    }
    Ok(())
}

fn obscure_password(password: &str) -> Result<String, String> {
    let mut child = Command::new("rclone")
        .args(["obscure", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start rclone obscure: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(password.as_bytes())
            .map_err(|e| format!("Failed to write password to rclone obscure: {e}"))?;
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("rclone obscure failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "rclone obscure failed".to_string()
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn trigger_refresh(slot: &RefreshSlot) {
    let weak = slot.borrow().clone();
    if let Some(f) = weak.and_then(|w| w.upgrade()) {
        f();
    }
}

fn build_mount_action_buttons(
    mount_path: PathBuf,
    unit_name: String,
    remote_name: String,
    status: CloudMountStatus,
    status_cb: &StatusCallback,
    refresh_slot: &RefreshSlot,
    lang: Lang,
) -> Box {
    let row = Box::new(Orientation::Horizontal, 6);
    row.set_halign(Align::Start);

    let open_btn = Button::with_label(tr(lang, "Open", "Открыть"));
    open_btn.add_css_class("btn-secondary");
    open_btn.set_sensitive(status == CloudMountStatus::Mounted);
    {
        let mp = mount_path.clone();
        let scb = status_cb.clone();
        open_btn.connect_clicked(move |_| {
            let mp_bg = mp.clone();
            let scb_c = scb.clone();
            glib::MainContext::default().spawn_local(async move {
                match gio::spawn_blocking(move || open_folder(&mp_bg)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => scb_c.error(&e),
                    Err(_) => scb_c.error(tr(lang, "Background task failed", "Ошибка фоновой задачи")),
                }
            });
        });
    }
    row.append(&open_btn);

    let remount_btn = Button::with_label(tr(lang, "Remount", "Перемонтировать"));
    remount_btn.add_css_class("btn-secondary");
    {
        let unit = unit_name.clone();
        let scb = status_cb.clone();
        let rslot = refresh_slot.clone();
        remount_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let btn_w = btn.downgrade();
            let unit_bg = unit.clone();
            let scb_c = scb.clone();
            let rslot_c = rslot.clone();
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || remount_unit(&unit_bg)).await;
                if let Some(b) = btn_w.upgrade() {
                    b.set_sensitive(true);
                }
                match res {
                    Ok(Ok(())) => {
                        scb_c.ok(tr(lang, "Drive remounted", "Диск перемонтирован"));
                        trigger_refresh(&rslot_c);
                    }
                    Ok(Err(e)) => scb_c.error(&e),
                    Err(_) => scb_c.error(tr(lang, "Background task failed", "Ошибка фоновой задачи")),
                }
            });
        });
    }
    row.append(&remount_btn);

    let disconnect_btn = Button::with_label(tr(lang, "Disconnect", "Отключить"));
    disconnect_btn.add_css_class("btn-danger");
    {
        let unit = unit_name;
        let mp = mount_path;
        let rname = remote_name;
        let scb = status_cb.clone();
        let rslot = refresh_slot.clone();
        disconnect_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let btn_w = btn.downgrade();
            let unit_bg = unit.clone();
            let mp_bg = mp.clone();
            let rname_bg = rname.clone();
            let scb_c = scb.clone();
            let rslot_c = rslot.clone();
            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    disconnect_remote(&unit_bg, &mp_bg, &rname_bg)
                })
                .await;
                if let Some(b) = btn_w.upgrade() {
                    b.set_sensitive(true);
                }
                match res {
                    Ok(Ok(())) => {
                        scb_c.ok(tr(lang, "Drive disconnected", "Диск отключён"));
                        trigger_refresh(&rslot_c);
                    }
                    Ok(Err(e)) => scb_c.error(&e),
                    Err(_) => scb_c.error(tr(lang, "Background task failed", "Ошибка фоновой задачи")),
                }
            });
        });
    }
    row.append(&disconnect_btn);

    row
}

fn build_gdrive_subcard(
    snap: &CloudSnapshot,
    status_cb: &StatusCallback,
    refresh_slot: &RefreshSlot,
    oauth_pid: &ActivePidSlot,
    lang: Lang,
) -> Box {
    let sub = Box::new(Orientation::Vertical, 8);
    sub.add_css_class("setup-subcard");

    let top = Box::new(Orientation::Horizontal, 10);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some("Google Drive"));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let sub_text = if snap.gdrive_status == CloudMountStatus::NotConnected {
        tr(
            lang,
            "1-click OAuth mount to ~/GoogleDrive",
            "Монтирование в ~/GoogleDrive в 1 клик (OAuth)",
        )
        .to_string()
    } else {
        snap.gdrive_mount_path.display().to_string()
    };
    let meta = Label::new(Some(&sub_text));
    meta.add_css_class("card-muted");
    meta.set_xalign(0.0);
    meta.set_wrap(true);
    info.append(&meta);
    top.append(&info);

    let (pill_text, pill_class) = status_pill_spec(snap.gdrive_status, lang);
    let pill = Label::new(Some(pill_text));
    pill.add_css_class("pill");
    pill.add_css_class(pill_class);
    pill.set_valign(Align::Center);
    top.append(&pill);
    sub.append(&top);

    if snap.gdrive_status == CloudMountStatus::NotConnected {
        let actions = Box::new(Orientation::Horizontal, 8);
        actions.set_halign(Align::Start);

        let connect_btn = Button::with_label(tr(
            lang,
            "Connect Google Drive",
            "Подключить Google Drive",
        ));
        connect_btn.add_css_class("btn-primary");
        actions.append(&connect_btn);

        let adv_toggle = ToggleButton::with_label(tr(lang, "Advanced ▾", "Дополнительно ▾"));
        adv_toggle.add_css_class("btn-secondary");
        actions.append(&adv_toggle);
        sub.append(&actions);

        let revealer = Revealer::new();
        revealer.set_transition_type(RevealerTransitionType::SlideDown);
        revealer.set_reveal_child(false);

        let adv_box = Box::new(Orientation::Vertical, 6);
        adv_box.set_margin_top(4);

        let note = Label::new(Some(tr(
            lang,
            "Google Cloud Console test-mode OAuth tokens expire after 7 days. Publish the app ('In Production') or supply your own Client ID / Secret for permanent access.",
            "В тестовом режиме Google Cloud Console OAuth-токен истекает через 7 дней. Для постоянного доступа переведите приложение в «In Production» или укажите свои Client ID / Secret.",
        )));
        note.add_css_class("card-muted");
        note.set_wrap(true);
        note.set_xalign(0.0);
        adv_box.append(&note);

        let id_entry = Entry::new();
        id_entry.add_css_class("setup-entry");
        id_entry.set_placeholder_text(Some(tr(lang, "Client ID (optional)", "Client ID (необязательно)")));
        adv_box.append(&id_entry);

        let secret_entry = PasswordEntry::new();
        secret_entry.add_css_class("setup-entry");
        secret_entry.set_show_peek_icon(true);
        secret_entry.set_placeholder_text(Some(tr(
            lang,
            "Client Secret (optional)",
            "Client Secret (необязательно)",
        )));
        adv_box.append(&secret_entry);

        revealer.set_child(Some(&adv_box));
        sub.append(&revealer);

        {
            let rev_c = revealer.clone();
            adv_toggle.connect_toggled(move |btn| {
                let active = btn.is_active();
                rev_c.set_reveal_child(active);
                btn.set_label(if active {
                    tr(lang, "Advanced ▴", "Дополнительно ▴")
                } else {
                    tr(lang, "Advanced ▾", "Дополнительно ▾")
                });
            });
        }

        let scb = status_cb.clone();
        let rslot = refresh_slot.clone();
        let pid_slot = oauth_pid.clone();
        connect_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let btn_w = btn.downgrade();
            let cid = id_entry.text().trim().to_string();
            let csec = secret_entry.text().trim().to_string();
            let scb_c = scb.clone();
            let rslot_c = rslot.clone();
            let pid_c = pid_slot.clone();

            scb_c.ok(tr(
                lang,
                "Complete Google Drive authorization in your browser...",
                "Завершите авторизацию Google Drive в браузере...",
            ));

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || -> Result<(), String> {
                    ensure_rclone_unit_and_filter("gdrive.service")?;
                    let conf = rclone_conf_path();
                    let mut cmd = Command::new("rclone");
                    cmd.args(["config", "create", "gdrive", "drive", "--config"])
                        .arg(&conf)
                        .arg("scope=drive");
                    if !cid.is_empty() {
                        cmd.arg(format!("client_id={cid}"));
                    }
                    if !csec.is_empty() {
                        cmd.arg(format!("client_secret={csec}"));
                    }
                    let child = cmd
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .spawn()
                        .map_err(|e| format!("Failed to launch rclone: {e}"))?;

                    if let Ok(mut guard) = pid_c.lock() {
                        *guard = Some(child.id());
                    }
                    let out = child.wait_with_output();
                    if let Ok(mut guard) = pid_c.lock() {
                        *guard = None;
                    }

                    let out = out.map_err(|e| format!("rclone OAuth wait failed: {e}"))?;
                    if !out.status.success() {
                        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        return Err(if stderr.is_empty() {
                            "Google Drive authorization failed or was cancelled".to_string()
                        } else {
                            stderr
                        });
                    }

                    run_systemctl_user(&["daemon-reload"])?;
                    run_systemctl_user(&["enable", "--now", "gdrive.service"])?;
                    Ok(())
                })
                .await;

                if let Some(b) = btn_w.upgrade() {
                    b.set_sensitive(true);
                }

                match res {
                    Ok(Ok(())) => {
                        scb_c.ok(tr(
                            lang,
                            "Google Drive connected and mounted",
                            "Google Drive подключён и смонтирован",
                        ));
                        trigger_refresh(&rslot_c);
                    }
                    Ok(Err(e)) => scb_c.error(&e),
                    Err(_) => scb_c.error(tr(lang, "Background task failed", "Ошибка фоновой задачи")),
                }
            });
        });
    } else {
        let actions = build_mount_action_buttons(
            snap.gdrive_mount_path.clone(),
            "gdrive.service".to_string(),
            "gdrive".to_string(),
            snap.gdrive_status,
            status_cb,
            refresh_slot,
            lang,
        );
        sub.append(&actions);
    }

    sub
}

fn build_webdav_item_row(
    entry: &WebdavEntry,
    status_cb: &StatusCallback,
    refresh_slot: &RefreshSlot,
    lang: Lang,
) -> Box {
    let row_card = Box::new(Orientation::Vertical, 6);
    row_card.add_css_class("setup-subcard");

    let top = Box::new(Orientation::Horizontal, 10);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(&entry.name));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    info.append(&title);

    let path_lbl = Label::new(Some(&entry.mount_path.display().to_string()));
    path_lbl.add_css_class("card-muted");
    path_lbl.set_xalign(0.0);
    path_lbl.set_wrap(true);
    info.append(&path_lbl);
    top.append(&info);

    let (pill_text, pill_class) = status_pill_spec(entry.status, lang);
    let pill = Label::new(Some(pill_text));
    pill.add_css_class("pill");
    pill.add_css_class(pill_class);
    pill.set_valign(Align::Center);
    top.append(&pill);
    row_card.append(&top);

    let actions = build_mount_action_buttons(
        entry.mount_path.clone(),
        format!("inerium-rclone@{}.service", entry.name),
        entry.name.clone(),
        entry.status,
        status_cb,
        refresh_slot,
        lang,
    );
    row_card.append(&actions);

    row_card
}

fn build_webdav_add_section(
    status_cb: &StatusCallback,
    refresh_slot: &RefreshSlot,
    lang: Lang,
) -> Box {
    let wrap = Box::new(Orientation::Vertical, 6);

    let toggle = ToggleButton::with_label(tr(
        lang,
        "+ Add WebDAV (Yandex.Disk / Nextcloud) ▾",
        "+ Добавить WebDAV (Яндекс.Диск / Nextcloud) ▾",
    ));
    toggle.add_css_class("btn-secondary");
    toggle.set_halign(Align::Start);
    wrap.append(&toggle);

    let revealer = Revealer::new();
    revealer.set_transition_type(RevealerTransitionType::SlideDown);
    revealer.set_reveal_child(false);

    let form = Box::new(Orientation::Vertical, 6);
    form.add_css_class("setup-subcard");

    let providers = StringList::new(&[
        "Yandex.Disk (WebDAV)",
        "Nextcloud",
        tr(lang, "Custom WebDAV", "Другой WebDAV"),
    ]);
    let provider_dd = DropDown::new(Some(providers), gtk4::Expression::NONE);
    provider_dd.add_css_class("setup-dropdown");
    form.append(&provider_dd);

    let name_entry = Entry::new();
    name_entry.add_css_class("setup-entry");
    name_entry.set_placeholder_text(Some(tr(lang, "Remote name (e.g. yandex)", "Имя диска (например yandex)")));
    name_entry.set_text("yandex");
    form.append(&name_entry);

    let url_entry = Entry::new();
    url_entry.add_css_class("setup-entry");
    url_entry.set_placeholder_text(Some("https://webdav.yandex.ru"));
    url_entry.set_text("https://webdav.yandex.ru");
    form.append(&url_entry);

    let user_entry = Entry::new();
    user_entry.add_css_class("setup-entry");
    user_entry.set_placeholder_text(Some(tr(lang, "Username / login", "Логин / имя пользователя")));
    form.append(&user_entry);

    let pass_entry = PasswordEntry::new();
    pass_entry.add_css_class("setup-entry");
    pass_entry.set_show_peek_icon(true);
    pass_entry.set_placeholder_text(Some(tr(lang, "Password / app password", "Пароль / пароль приложения")));
    form.append(&pass_entry);

    let connect_btn = Button::with_label(tr(lang, "Connect WebDAV", "Подключить WebDAV"));
    connect_btn.add_css_class("btn-primary");
    connect_btn.set_halign(Align::Start);
    form.append(&connect_btn);

    revealer.set_child(Some(&form));
    wrap.append(&revealer);

    let name_edited = Rc::new(Cell::new(false));
    let url_edited = Rc::new(Cell::new(false));
    let updating = Rc::new(Cell::new(false));

    {
        let ne = name_edited.clone();
        let upd = updating.clone();
        name_entry.connect_changed(move |_| {
            if !upd.get() {
                ne.set(true);
            }
        });
    }
    {
        let ue = url_edited.clone();
        let upd = updating.clone();
        url_entry.connect_changed(move |_| {
            if !upd.get() {
                ue.set(true);
            }
        });
    }

    {
        let name_e = name_entry.clone();
        let url_e = url_entry.clone();
        let ne = name_edited.clone();
        let ue = url_edited.clone();
        let upd = updating.clone();
        provider_dd.connect_selected_notify(move |dd| {
            let (def_name, def_url) = match dd.selected() {
                0 => ("yandex", "https://webdav.yandex.ru"),
                1 => ("nextcloud", "https://cloud.example.com/remote.php/dav/files/USER/"),
                _ => ("webdav", "https://"),
            };
            upd.set(true);
            if !ne.get() {
                name_e.set_text(def_name);
            }
            if !ue.get() {
                url_e.set_text(def_url);
            }
            upd.set(false);
        });
    }

    {
        let rev_c = revealer.clone();
        toggle.connect_toggled(move |btn| {
            let active = btn.is_active();
            rev_c.set_reveal_child(active);
            btn.set_label(if active {
                tr(
                    lang,
                    "+ Add WebDAV (Yandex.Disk / Nextcloud) ▴",
                    "+ Добавить WebDAV (Яндекс.Диск / Nextcloud) ▴",
                )
            } else {
                tr(
                    lang,
                    "+ Add WebDAV (Yandex.Disk / Nextcloud) ▾",
                    "+ Добавить WebDAV (Яндекс.Диск / Nextcloud) ▾",
                )
            });
        });
    }

    {
        let scb = status_cb.clone();
        let rslot = refresh_slot.clone();
        connect_btn.connect_clicked(move |btn| {
            let name = match normalize_remote_name(&name_entry.text()) {
                Ok(n) => n,
                Err(e) => {
                    scb.error(&e);
                    return;
                }
            };
            let url = match validate_webdav_url(&url_entry.text()) {
                Ok(u) => u,
                Err(e) => {
                    scb.error(&e);
                    return;
                }
            };
            let user = user_entry.text().trim().to_string();
            let pass = pass_entry.text().to_string();
            if user.is_empty() || pass.is_empty() {
                scb.error(tr(
                    lang,
                    "Username and password are required",
                    "Укажите логин и пароль",
                ));
                return;
            }
            let vendor = match provider_dd.selected() {
                1 => "nextcloud",
                _ => "other",
            };

            btn.set_sensitive(false);
            let btn_w = btn.downgrade();
            let scb_c = scb.clone();
            let rslot_c = rslot.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || -> Result<(), String> {
                    ensure_rclone_unit_and_filter("inerium-rclone@.service")?;
                    let obscured = obscure_password(&pass)?;
                    let conf = rclone_conf_path();
                    let out = Command::new("rclone")
                        .args(["config", "create", &name, "webdav", "--config"])
                        .arg(&conf)
                        .arg(format!("url={url}"))
                        .arg(format!("vendor={vendor}"))
                        .arg(format!("user={user}"))
                        .arg(format!("pass={obscured}"))
                        .arg("--no-obscure")
                        .stdin(Stdio::null())
                        .output()
                        .map_err(|e| format!("Failed to launch rclone: {e}"))?;

                    if !out.status.success() {
                        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        return Err(if stderr.is_empty() {
                            "Failed to create WebDAV remote".to_string()
                        } else {
                            stderr
                        });
                    }

                    let unit = format!("inerium-rclone@{name}.service");
                    run_systemctl_user(&["daemon-reload"])?;
                    run_systemctl_user(&["enable", "--now", &unit])?;
                    Ok(())
                })
                .await;

                if let Some(b) = btn_w.upgrade() {
                    b.set_sensitive(true);
                }

                match res {
                    Ok(Ok(())) => {
                        scb_c.ok(tr(
                            lang,
                            "WebDAV drive connected and mounted",
                            "WebDAV-диск подключён и смонтирован",
                        ));
                        trigger_refresh(&rslot_c);
                    }
                    Ok(Err(e)) => scb_c.error(&e),
                    Err(_) => scb_c.error(tr(lang, "Background task failed", "Ошибка фоновой задачи")),
                }
            });
        });
    }

    wrap
}

pub fn build_cloud_section(status_cb: StatusCallback, lang: Lang) -> (Box, Rc<dyn Fn()>) {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let title = Label::new(Some(tr(lang, "Cloud Storage", "Облачные диски")));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    card.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Mount Google Drive and WebDAV drives (Yandex.Disk, Nextcloud) via rclone",
        "Монтирование Google Drive и WebDAV-дисков (Яндекс.Диск, Nextcloud) через rclone",
    )));
    sub.add_css_class("card-muted");
    sub.set_wrap(true);
    sub.set_xalign(0.0);
    card.append(&sub);

    let content_box = Box::new(Orientation::Vertical, 8);
    card.append(&content_box);

    let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    let refresh_slot: RefreshSlot = Rc::new(RefCell::new(None));
    let oauth_pid: ActivePidSlot = Arc::new(Mutex::new(None));

    let content_weak = content_box.downgrade();

    let refresh: Rc<dyn Fn()> = {
        let generation_c = generation.clone();
        let status_cb_c = status_cb.clone();
        let refresh_slot_c = refresh_slot.clone();
        let oauth_pid_c = oauth_pid.clone();

        Rc::new(move || {
            let next_gen = generation_c.get().wrapping_add(1);
            generation_c.set(next_gen);

            let gen_bg = generation_c.clone();
            let content_w = content_weak.clone();
            let scb = status_cb_c.clone();
            let rslot = refresh_slot_c.clone();
            let opid = oauth_pid_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let Ok(snap) = gio::spawn_blocking(probe_cloud_snapshot).await else {
                    return;
                };
                if gen_bg.get() != next_gen {
                    return;
                }
                let Some(container) = content_w.upgrade() else {
                    return;
                };

                while let Some(ch) = container.first_child() {
                    container.remove(&ch);
                }

                if !snap.rclone_installed {
                    let hint = Label::new(Some(tr(
                        lang,
                        "rclone is not installed. Install \"Cloud Storage (rclone)\" in the Modules card above to configure cloud mounts.",
                        "rclone не установлен. Установите модуль «Облачные диски (rclone)» в карточке модулей выше, чтобы настроить монтирование.",
                    )));
                    hint.add_css_class("card-muted");
                    hint.set_wrap(true);
                    hint.set_xalign(0.0);
                    container.append(&hint);
                    return;
                }

                let gdrive_box = build_gdrive_subcard(&snap, &scb, &rslot, &opid, lang);
                container.append(&gdrive_box);

                for entry in &snap.webdav_remotes {
                    let row = build_webdav_item_row(entry, &scb, &rslot, lang);
                    container.append(&row);
                }

                let add_webdav = build_webdav_add_section(&scb, &rslot, lang);
                container.append(&add_webdav);
            });
        })
    };

    *refresh_slot.borrow_mut() = Some(Rc::downgrade(&refresh));
    {
        let gen_d = generation.clone();
        let rslot_d = refresh_slot.clone();
        let opid_d = oauth_pid.clone();
        card.connect_destroy(move |_| {
            gen_d.set(gen_d.get().wrapping_add(1));
            *rslot_d.borrow_mut() = None;
            if let Ok(mut guard) = opid_d.lock()
                && let Some(pid) = guard.take()
            {
                std::thread::spawn(move || {
                    let _ = Command::new("kill")
                        .args(["-TERM", &pid.to_string()])
                        .status();
                });
            }
        });
    }

    refresh();
    (card, refresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_rclone_remotes() {
        let out = "\
gdrive:      drive
yandex:      webdav
my_cloud:    webdav   Nextcloud WebDAV
malformed_line
:            webdav
empty_type:
";
        assert_eq!(
            parse_rclone_remotes(out),
            vec![
                ("gdrive".to_string(), "drive".to_string()),
                ("yandex".to_string(), "webdav".to_string()),
                ("my_cloud".to_string(), "webdav".to_string()),
            ]
        );
    }

    #[test]
    fn test_normalize_remote_name() {
        assert_eq!(normalize_remote_name("  Yandex-1_a ").unwrap(), "yandex-1_a");
        assert!(normalize_remote_name("").is_err());
        assert!(normalize_remote_name("   ").is_err());
        assert!(normalize_remote_name("gdrive").is_err());
        assert!(normalize_remote_name("GDrive").is_err());
        assert!(normalize_remote_name("bad/name").is_err());
        assert!(normalize_remote_name("bad space").is_err());
        assert!(normalize_remote_name(&"a".repeat(33)).is_err());
        assert_eq!(normalize_remote_name(&"a".repeat(32)).unwrap(), "a".repeat(32));
    }

    #[test]
    fn test_validate_webdav_url() {
        assert_eq!(
            validate_webdav_url("  https://webdav.yandex.ru  ").unwrap(),
            "https://webdav.yandex.ru"
        );
        assert_eq!(
            validate_webdav_url("http://192.168.1.10:8080/dav").unwrap(),
            "http://192.168.1.10:8080/dav"
        );
        assert!(validate_webdav_url("ftp://example.com").is_err());
        assert!(validate_webdav_url("https://").is_err());
        assert!(validate_webdav_url("https:///path").is_err());
        assert!(validate_webdav_url("https://example.com/with space").is_err());
        assert!(validate_webdav_url("https://example.com/\npath").is_err());
        assert!(validate_webdav_url("https://example.com/\x07").is_err());
    }

    #[test]
    fn test_determine_mount_status() {
        assert_eq!(
            determine_mount_status(false, false, false),
            CloudMountStatus::NotConnected
        );
        assert_eq!(
            determine_mount_status(false, true, true),
            CloudMountStatus::NotConnected
        );
        assert_eq!(
            determine_mount_status(true, true, false),
            CloudMountStatus::Mounted
        );
        assert_eq!(
            determine_mount_status(true, true, true),
            CloudMountStatus::Mounted
        );
        assert_eq!(
            determine_mount_status(true, false, true),
            CloudMountStatus::Error
        );
        assert_eq!(
            determine_mount_status(true, false, false),
            CloudMountStatus::Disconnected
        );
    }
}
