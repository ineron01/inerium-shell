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
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use gtk4::{Align, Box, Button, DropDown, Label, Orientation, StringList, Switch, glib};
use inerium_tools::desktop::command_in_path;

use crate::i18n::{Lang, tr};
use crate::ui::StatusCallback;

type RefreshSlot = Rc<RefCell<Option<Weak<dyn Fn()>>>>;

#[derive(serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct BrowserItem {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectShortcut {
    pub path: PathBuf,
    pub file_name: String,
    pub display_name: String,
}

#[derive(Debug, Clone)]
struct NovpnSnapshot {
    installed: bool,
    active: bool,
    shortcuts: Vec<DirectShortcut>,
    browsers: Option<(String, Vec<BrowserItem>)>,
}

pub fn detect_installed_browsers() -> Option<(String, Vec<BrowserItem>)> {
    for helper in [
        "novpn-desktop",
        "/usr/bin/novpn-desktop",
        "/usr/local/bin/novpn-desktop",
    ] {
        if let Ok(out) = Command::new(helper)
            .arg("--json")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            && out.status.success()
            && let Ok(list) = serde_json::from_slice::<Vec<BrowserItem>>(&out.stdout)
            && !list.is_empty()
        {
            return Some((helper.to_string(), list));
        }
    }
    None
}

fn is_novpn_installed() -> bool {
    command_in_path("novpn") || Path::new("/usr/lib/systemd/system/novpn.service").exists()
}

fn is_novpn_active() -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", "novpn.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn direct_apps_dir() -> PathBuf {
    inerium_hw::sysfs::data_dir().join("applications")
}

/// Parses `Name=` (or `Name[ru]=` for `Lang::Ru`) strictly within `[Desktop Entry]`,
/// stopping at any subsequent section header such as `[Desktop Action ...]`.
pub fn parse_direct_desktop_name(content: &str, lang: Lang) -> Option<String> {
    let mut in_desktop_entry = false;
    let mut name_default: Option<String> = None;
    let mut name_ru: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if line == "[Desktop Entry]" {
                in_desktop_entry = true;
                continue;
            }
            if in_desktop_entry {
                break;
            }
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some(val) = line.strip_prefix("Name=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                name_default = Some(trimmed.to_string());
            }
        } else if let Some(val) = line.strip_prefix("Name[ru]=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                name_ru = Some(trimmed.to_string());
            }
        }
    }

    match lang {
        Lang::Ru => name_ru.or(name_default),
        Lang::En => name_default,
    }
}

/// Scans `apps_dir` for regular `*-direct.desktop` files, skipping symlinks and directories,
/// and returns them sorted by display name (then file name).
pub fn scan_direct_shortcuts_in(apps_dir: &Path, lang: Lang) -> Vec<DirectShortcut> {
    let Ok(entries) = std::fs::read_dir(apps_dir) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(file_name_os) = path.file_name() else {
            continue;
        };
        let file_name = file_name_os.to_string_lossy().into_owned();
        if !file_name.ends_with("-direct.desktop") {
            continue;
        }
        let display_name = std::fs::read_to_string(&path)
            .ok()
            .and_then(|c| parse_direct_desktop_name(&c, lang))
            .unwrap_or_else(|| file_name.clone());

        items.push(DirectShortcut {
            path,
            file_name,
            display_name,
        });
    }

    items.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    items
}

/// Safely removes a `*-direct.desktop` file inside `apps_dir`, refusing symlinks,
/// non-regular files, files outside `apps_dir`, and files without `-direct.desktop` suffix.
pub fn remove_direct_shortcut_in(apps_dir: &Path, path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Failed to inspect {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "Refusing to remove non-regular file or symlink: {}",
            path.display()
        ));
    }

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if !file_name.ends_with("-direct.desktop") {
        return Err(format!(
            "Refusing to remove file without -direct.desktop suffix: {}",
            path.display()
        ));
    }

    let canon_apps = apps_dir
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize {}: {e}", apps_dir.display()))?;
    let parent = path
        .parent()
        .ok_or_else(|| format!("Missing parent directory for {}", path.display()))?;
    let canon_parent = parent
        .canonicalize()
        .map_err(|e| format!("Failed to canonicalize {}: {e}", parent.display()))?;

    if canon_parent != canon_apps {
        return Err(format!(
            "Refusing to remove file outside {}: {}",
            canon_apps.display(),
            path.display()
        ));
    }

    std::fs::remove_file(path).map_err(|e| format!("Failed to remove {}: {e}", path.display()))
}

fn update_service_pill(pill: &Label, active: bool, lang: Lang) {
    pill.remove_css_class("pill-ok");
    pill.remove_css_class("pill-deferred");
    if active {
        pill.set_text(tr(lang, "Active", "Активна"));
        pill.add_css_class("pill-ok");
    } else {
        pill.set_text(tr(lang, "Stopped", "Остановлена"));
        pill.add_css_class("pill-deferred");
    }
}

fn probe_novpn_snapshot(lang: Lang) -> NovpnSnapshot {
    let installed = is_novpn_installed();
    if !installed {
        return NovpnSnapshot {
            installed: false,
            active: false,
            shortcuts: Vec::new(),
            browsers: None,
        };
    }
    let active = is_novpn_active();
    let apps_dir = direct_apps_dir();
    let shortcuts = scan_direct_shortcuts_in(&apps_dir, lang);
    let browsers = detect_installed_browsers();
    NovpnSnapshot {
        installed: true,
        active,
        shortcuts,
        browsers,
    }
}

pub fn build_novpn_section(status_cb: StatusCallback, lang: Lang) -> (Box, Rc<dyn Fn()>) {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");
    card.set_visible(false);

    // Header row: title + status pill + service switch
    let top_row = Box::new(Orientation::Horizontal, 10);
    let info = Box::new(Orientation::Vertical, 2);
    info.set_hexpand(true);

    let title = Label::new(Some(tr(
        lang,
        "noVPN (Direct Internet)",
        "noVPN (Прямой интернет)",
    )));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title.set_wrap(true);
    info.append(&title);

    let subtitle = Label::new(Some(tr(
        lang,
        "Split-tunneling service & direct browser shortcuts bypassing VPN",
        "Служба split-tunneling и ярлыки браузеров в обход VPN",
    )));
    subtitle.add_css_class("card-muted");
    subtitle.set_xalign(0.0);
    subtitle.set_wrap(true);
    info.append(&subtitle);
    top_row.append(&info);

    let pill = Label::new(Some(tr(lang, "Stopped", "Остановлена")));
    pill.add_css_class("pill");
    pill.add_css_class("pill-deferred");
    pill.set_valign(Align::Center);
    top_row.append(&pill);

    let service_sw = Switch::new();
    service_sw.add_css_class("setup-switch");
    service_sw.set_valign(Align::Center);
    top_row.append(&service_sw);
    card.append(&top_row);

    // Created shortcuts section
    let shortcuts_heading = Label::new(Some(tr(
        lang,
        "Direct Browser Shortcuts",
        "Ярлыки браузеров «Без VPN»",
    )));
    shortcuts_heading.add_css_class("card-meta");
    shortcuts_heading.set_xalign(0.0);
    card.append(&shortcuts_heading);

    let shortcuts_box = Box::new(Orientation::Vertical, 6);
    card.append(&shortcuts_box);

    // Create shortcut section
    let browser_slot = Box::new(Orientation::Vertical, 6);
    browser_slot.set_margin_top(2);
    card.append(&browser_slot);

    let syncing = Rc::new(Cell::new(false));
    let busy = Rc::new(Cell::new(false));
    let generation = Rc::new(Cell::new(0u64));
    let refresh_slot: RefreshSlot = Rc::new(RefCell::new(None));

    // Switch handler with syncing + busy guard
    {
        let syncing_c = syncing.clone();
        let busy_c = busy.clone();
        let status_cb_c = status_cb.clone();
        let pill_weak = pill.downgrade();

        service_sw.connect_state_set(move |sw, target| {
            if syncing_c.get() {
                return glib::Propagation::Proceed;
            }
            if busy_c.get() {
                return glib::Propagation::Stop;
            }

            busy_c.set(true);
            sw.set_sensitive(false);

            let sw_weak = sw.downgrade();
            let pill_weak = pill_weak.clone();
            let syncing_done = syncing_c.clone();
            let busy_done = busy_c.clone();
            let status_cb_done = status_cb_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let (cmd_ok, actual) = gio::spawn_blocking(move || {
                    let shell_cmd = if target {
                        "rm -f /run/novpn.manual-stop && systemctl enable --now novpn.service"
                    } else {
                        "touch /run/novpn.manual-stop && systemctl disable --now novpn.service"
                    };
                    let cmd_ok = Command::new("pkexec")
                        .args(["sh", "-c", shell_cmd])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .is_ok_and(|s| s.success());
                    let actual = is_novpn_active();
                    (cmd_ok, actual)
                })
                .await
                .unwrap_or((false, !target));

                busy_done.set(false);
                if let Some(sw) = sw_weak.upgrade() {
                    sw.set_sensitive(true);
                    syncing_done.set(true);
                    sw.set_active(actual);
                    syncing_done.set(false);
                }
                if let Some(p) = pill_weak.upgrade() {
                    update_service_pill(&p, actual, lang);
                }

                if !cmd_ok || actual != target {
                    status_cb_done.error(tr(
                        lang,
                        "Failed to change novpn.service state (polkit cancelled or error)",
                        "Не удалось изменить состояние novpn.service (отмена polkit или ошибка)",
                    ));
                } else if actual {
                    status_cb_done.ok(tr(
                        lang,
                        "novpn.service enabled and started",
                        "Служба novpn.service включена и запущена",
                    ));
                } else {
                    status_cb_done.ok(tr(
                        lang,
                        "novpn.service stopped and disabled",
                        "Служба novpn.service остановлена и отключена",
                    ));
                }
            });

            glib::Propagation::Proceed
        });
    }

    let refresh: Rc<dyn Fn()> = {
        let card_weak = card.downgrade();
        let pill_weak = pill.downgrade();
        let sw_weak = service_sw.downgrade();
        let shortcuts_weak = shortcuts_box.downgrade();
        let browser_weak = browser_slot.downgrade();
        let syncing_c = syncing.clone();
        let busy_c = busy.clone();
        let generation_c = generation.clone();
        let status_cb_c = status_cb.clone();
        let refresh_slot_c = refresh_slot.clone();

        Rc::new(move || {
            let gen_id = generation_c.get().wrapping_add(1);
            generation_c.set(gen_id);

            let card_weak = card_weak.clone();
            let pill_weak = pill_weak.clone();
            let sw_weak = sw_weak.clone();
            let shortcuts_weak = shortcuts_weak.clone();
            let browser_weak = browser_weak.clone();
            let syncing_c = syncing_c.clone();
            let busy_c = busy_c.clone();
            let generation_c = generation_c.clone();
            let status_cb_c = status_cb_c.clone();
            let refresh_slot_c = refresh_slot_c.clone();

            glib::MainContext::default().spawn_local(async move {
                let Ok(snap) = gio::spawn_blocking(move || probe_novpn_snapshot(lang)).await
                else {
                    return;
                };
                if generation_c.get() != gen_id {
                    return;
                }
                let Some(card) = card_weak.upgrade() else {
                    return;
                };

                if !snap.installed {
                    card.set_visible(false);
                    return;
                }
                card.set_visible(true);

                if let Some(p) = pill_weak.upgrade() {
                    update_service_pill(&p, snap.active, lang);
                }
                if !busy_c.get()
                    && let Some(sw) = sw_weak.upgrade()
                {
                    syncing_c.set(true);
                    sw.set_active(snap.active);
                    syncing_c.set(false);
                }

                // Render shortcuts list
                if let Some(sbox) = shortcuts_weak.upgrade() {
                    while let Some(ch) = sbox.first_child() {
                        sbox.remove(&ch);
                    }
                    if snap.shortcuts.is_empty() {
                        let empty_lbl = Label::new(Some(tr(
                            lang,
                            "No direct browser shortcuts created yet",
                            "Ярлыки браузеров «Без VPN» ещё не созданы",
                        )));
                        empty_lbl.add_css_class("card-muted");
                        empty_lbl.set_xalign(0.0);
                        empty_lbl.set_wrap(true);
                        sbox.append(&empty_lbl);
                    } else {
                        for item in snap.shortcuts {
                            let row = Box::new(Orientation::Horizontal, 8);
                            row.add_css_class("setup-subcard");

                            let row_info = Box::new(Orientation::Vertical, 2);
                            row_info.set_hexpand(true);

                            let name_lbl = Label::new(Some(&item.display_name));
                            name_lbl.set_xalign(0.0);
                            name_lbl.set_wrap(true);
                            row_info.append(&name_lbl);

                            let file_lbl = Label::new(Some(&item.file_name));
                            file_lbl.add_css_class("card-muted");
                            file_lbl.set_xalign(0.0);
                            file_lbl.set_wrap(true);
                            row_info.append(&file_lbl);
                            row.append(&row_info);

                            let del_btn = Button::with_label("✕");
                            del_btn.add_css_class("btn-danger");
                            del_btn.set_valign(Align::Center);
                            del_btn.set_tooltip_text(Some(tr(
                                lang,
                                "Remove desktop shortcut",
                                "Удалить ярлык",
                            )));

                            let del_path = item.path.clone();
                            let del_name = item.display_name.clone();
                            let status_cb_del = status_cb_c.clone();
                            let refresh_slot_del = refresh_slot_c.clone();
                            del_btn.connect_clicked(move |btn| {
                                btn.set_sensitive(false);
                                let btn_weak = btn.downgrade();
                                let path_bg = del_path.clone();
                                let name_c = del_name.clone();
                                let status_cb_done = status_cb_del.clone();
                                let refresh_slot_done = refresh_slot_del.clone();
                                glib::MainContext::default().spawn_local(async move {
                                    let res = gio::spawn_blocking(move || {
                                        let apps_dir = direct_apps_dir();
                                        remove_direct_shortcut_in(&apps_dir, &path_bg)?;
                                        let _ = Command::new("update-desktop-database")
                                            .arg(&apps_dir)
                                            .stdin(Stdio::null())
                                            .stdout(Stdio::null())
                                            .stderr(Stdio::null())
                                            .status();
                                        Ok::<(), String>(())
                                    })
                                    .await;

                                    if let Some(b) = btn_weak.upgrade() {
                                        b.set_sensitive(true);
                                    }

                                    match res {
                                        Ok(Ok(())) => {
                                            status_cb_done.ok(&match lang {
                                                Lang::En => format!("Removed shortcut '{name_c}'"),
                                                Lang::Ru => format!("Ярлык «{name_c}» удалён"),
                                            });
                                            let cb_weak = refresh_slot_done.borrow().clone();
                                            if let Some(f) = cb_weak.and_then(|w| w.upgrade()) {
                                                f();
                                            }
                                        }
                                        Ok(Err(err)) => {
                                            status_cb_done.error(&err);
                                        }
                                        Err(_) => {
                                            status_cb_done.error(tr(
                                                lang,
                                                "Failed to remove shortcut",
                                                "Не удалось удалить ярлык",
                                            ));
                                        }
                                    }
                                });
                            });

                            row.append(&del_btn);
                            sbox.append(&row);
                        }
                    }
                }

                // Render browser selector & create button
                if let Some(slot) = browser_weak.upgrade() {
                    while let Some(ch) = slot.first_child() {
                        slot.remove(&ch);
                    }
                    match snap.browsers {
                        None => {
                            let warn_lbl = Label::new(Some(tr(
                                lang,
                                "No web browsers detected in PATH. Install a browser (Chrome, Firefox, Brave, etc.) first, then create the direct profile.",
                                "В системе не обнаружен ни один браузер. Сначала установите браузер (Chrome, Firefox, Brave и др.), затем создайте профиль.",
                            )));
                            warn_lbl.add_css_class("card-muted");
                            warn_lbl.set_wrap(true);
                            warn_lbl.set_xalign(0.0);
                            slot.append(&warn_lbl);
                        }
                        Some((helper_path, list)) => {
                            let browser_row = Box::new(Orientation::Horizontal, 8);
                            browser_row.set_valign(Align::Center);

                            let lbl = Label::new(Some(tr(lang, "Browser:", "Браузер:")));
                            lbl.add_css_class("card-muted");
                            browser_row.append(&lbl);

                            let dd_labels: Vec<String> = list
                                .iter()
                                .map(|b| format!("{} ({})", b.name, b.id))
                                .collect();
                            let dd_items: Vec<&str> =
                                dd_labels.iter().map(|s| s.as_str()).collect();
                            let browser_dd = DropDown::new(
                                Some(StringList::new(&dd_items)),
                                gtk4::Expression::NONE,
                            );
                            browser_dd.add_css_class("setup-dropdown");
                            browser_dd.set_hexpand(true);
                            browser_row.append(&browser_dd);
                            slot.append(&browser_row);

                            let create_btn = Button::with_label(tr(
                                lang,
                                "Create Shortcut",
                                "Создать ярлык «Без VPN»",
                            ));
                            create_btn.add_css_class("btn-primary");
                            create_btn.set_halign(Align::Start);
                            slot.append(&create_btn);

                            let status_cb_click = status_cb_c.clone();
                            let refresh_slot_click = refresh_slot_c.clone();
                            create_btn.connect_clicked(move |btn| {
                                let idx = browser_dd.selected() as usize;
                                if let Some(target_b) = list.get(idx) {
                                    btn.set_sensitive(false);
                                    let btn_weak = btn.downgrade();
                                    let target = target_b.id.clone();
                                    let helper = helper_path.clone();
                                    let status_cb_done = status_cb_click.clone();
                                    let refresh_slot_done = refresh_slot_click.clone();

                                    glib::MainContext::default().spawn_local(async move {
                                        let res = gio::spawn_blocking(move || {
                                            Command::new(&helper)
                                                .arg(&target)
                                                .stdin(Stdio::null())
                                                .stdout(Stdio::null())
                                                .stderr(Stdio::null())
                                                .status()
                                        })
                                        .await;

                                        if let Some(b) = btn_weak.upgrade() {
                                            b.set_sensitive(true);
                                        }

                                        match res {
                                            Ok(Ok(st)) if st.success() => {
                                                status_cb_done.ok(tr(
                                                    lang,
                                                    "Direct shortcut created successfully in application menu!",
                                                    "Ярлык прямого доступа успешно создан в меню приложений!",
                                                ));
                                                let cb_weak = refresh_slot_done.borrow().clone();
                                                if let Some(f) = cb_weak.and_then(|w| w.upgrade()) {
                                                    f();
                                                }
                                            }
                                            _ => {
                                                status_cb_done.error(tr(
                                                    lang,
                                                    "Failed to generate shortcut. Try 'novpn make-desktop' in terminal.",
                                                    "Ошибка при создании ярлыка. Попробуйте 'novpn make-desktop' в терминале.",
                                                ));
                                            }
                                        }
                                    });
                                }
                            });
                        }
                    }
                }
            });
        })
    };

    *refresh_slot.borrow_mut() = Some(Rc::downgrade(&refresh));
    {
        let generation_d = generation.clone();
        let refresh_slot_d = refresh_slot.clone();
        card.connect_destroy(move |_| {
            generation_d.set(generation_d.get().wrapping_add(1));
            *refresh_slot_d.borrow_mut() = None;
        });
    }
    refresh();

    (card, refresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn test_parse_direct_desktop_name_lang_and_actions() {
        let content = "\
# comment
[Desktop Entry]
Type=Application
Name=Firefox (Direct)
Name[ru]=Firefox (Без VPN)
Exec=novpn firefox

[Desktop Action new-window]
Name=New Window
Name[ru]=Новое окно
";
        assert_eq!(
            parse_direct_desktop_name(content, Lang::En).as_deref(),
            Some("Firefox (Direct)")
        );
        assert_eq!(
            parse_direct_desktop_name(content, Lang::Ru).as_deref(),
            Some("Firefox (Без VPN)")
        );

        let en_only = "\
[Desktop Entry]
Name=Chromium Direct
[Desktop Action private]
Name[ru]=Игнорируется
";
        assert_eq!(
            parse_direct_desktop_name(en_only, Lang::Ru).as_deref(),
            Some("Chromium Direct")
        );

        let no_entry_name = "\
[Desktop Action test]
Name=Action Only
";
        assert_eq!(parse_direct_desktop_name(no_entry_name, Lang::En), None);
    }

    #[test]
    fn test_scan_direct_shortcuts_in_filters_and_sorts() {
        let base = std::env::temp_dir().join(format!("inerium-novpn-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        std::fs::write(
            base.join("zeta-direct.desktop"),
            "[Desktop Entry]\nName=Zeta Browser\nName[ru]=Зета\n",
        )
        .unwrap();
        std::fs::write(
            base.join("alpha-direct.desktop"),
            "[Desktop Entry]\nName=Alpha Browser\nName[ru]=Альфа\n",
        )
        .unwrap();
        std::fs::write(
            base.join("regular.desktop"),
            "[Desktop Entry]\nName=Regular App\n",
        )
        .unwrap();
        std::fs::create_dir_all(base.join("subdir-direct.desktop")).unwrap();
        symlink(
            base.join("alpha-direct.desktop"),
            base.join("link-direct.desktop"),
        )
        .unwrap();

        let en_list = scan_direct_shortcuts_in(&base, Lang::En);
        let en_names: Vec<&str> = en_list.iter().map(|s| s.display_name.as_str()).collect();
        assert_eq!(en_names, vec!["Alpha Browser", "Zeta Browser"]);

        let ru_list = scan_direct_shortcuts_in(&base, Lang::Ru);
        let ru_names: Vec<&str> = ru_list.iter().map(|s| s.display_name.as_str()).collect();
        assert_eq!(ru_names, vec!["Альфа", "Зета"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_remove_direct_shortcut_in_safety_checks() {
        let base = std::env::temp_dir().join(format!("inerium-novpn-rm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let apps = base.join("apps");
        let outside = base.join("outside");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let valid = apps.join("firefox-direct.desktop");
        let regular = apps.join("firefox.desktop");
        let link = apps.join("link-direct.desktop");
        let external = outside.join("ext-direct.desktop");

        std::fs::write(&valid, b"[Desktop Entry]\nName=Firefox\n").unwrap();
        std::fs::write(&regular, b"[Desktop Entry]\nName=Firefox\n").unwrap();
        std::fs::write(&external, b"[Desktop Entry]\nName=External\n").unwrap();
        symlink(&valid, &link).unwrap();

        // Refuses symlink
        assert!(remove_direct_shortcut_in(&apps, &link).is_err());
        assert!(valid.exists());

        // Refuses file without -direct.desktop suffix
        assert!(remove_direct_shortcut_in(&apps, &regular).is_err());
        assert!(regular.exists());

        // Refuses file outside apps_dir
        assert!(remove_direct_shortcut_in(&apps, &external).is_err());
        assert!(external.exists());

        // Removes valid *-direct.desktop inside apps_dir
        assert!(remove_direct_shortcut_in(&apps, &valid).is_ok());
        assert!(!valid.exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
