use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, AlertDialog, ApplicationWindow, Box, Button, CheckButton, DropDown, FlowBox, Label,
    Orientation, PolicyType, ScrolledWindow, SelectionMode, StringList, gio, glib,
};
use inerium_tools::desktop::{build_terminal_args, resolve_terminal};
use inerium_tools::tools::init::{
    CURRENT_STATE_VERSION, configs as init_configs, read_state_version, resolve_asset_root,
    state_dir,
};
use inerium_tools::tools::updates::{
    UpdatesCache, detect_upgrade_helper, has_arch_update_tools, perform_check, read_cache,
};

use crate::i18n::{Lang, tr};
use crate::model::{
    BrowserEntry, EDITOR_CANDIDATES, FILE_MANAGER_CANDIDATES, FirstLoginStep, SetupPaths,
    TERMINAL_CANDIDATES, VariablesApps, apply_system_language, detect_installed_options,
    discover_browsers, get_default_browser, parse_variables_lua, save_variables_apps,
    set_default_browser,
};
use crate::ui::{RebuildWeakCb, StatusCallback};

fn format_updates_summary(cache: Option<&UpdatesCache>, lang: Lang) -> String {
    let Some(c) = cache else {
        return tr(
            lang,
            "No cached update info yet. Click Recheck to query repositories.",
            "Кэш обновлений пуст. Нажмите «Проверить» для опроса репозиториев.",
        )
        .to_string();
    };
    if c.total == 0 {
        return tr(lang, "System is up to date (0 pending updates)", "Система обновлена (0 доступных обновлений)")
            .to_string();
    }
    let header = match lang {
        Lang::En => format!("Available updates: {} total ({} repo / {} AUR)", c.total, c.repo, c.aur),
        Lang::Ru => format!("Доступно обновлений: {} всего ({} repo / {} AUR)", c.total, c.repo, c.aur),
    };
    if c.sample_packages.is_empty() {
        header
    } else {
        let preview: Vec<&str> = c.sample_packages.iter().take(6).map(String::as_str).collect();
        let suffix = if c.total > preview.len() { ", …" } else { "" };
        format!("{header}\n{}{suffix}", preview.join(", "))
    }
}

fn update_state_badge(badge: &Label, lang: Lang) {
    let ver = read_state_version(&state_dir());
    badge.remove_css_class("pill-ok");
    badge.remove_css_class("pill-pending");
    match ver {
        Some(v) if v >= CURRENT_STATE_VERSION => {
            badge.add_css_class("pill-ok");
            badge.set_text(&match lang {
                Lang::En => format!("state v{v} (up to date)"),
                Lang::Ru => format!("state v{v} (актуальна)"),
            });
        }
        Some(v) => {
            badge.add_css_class("pill-pending");
            badge.set_text(&match lang {
                Lang::En => format!("state v{v} → v{CURRENT_STATE_VERSION}"),
                Lang::Ru => format!("state v{v} → v{CURRENT_STATE_VERSION}"),
            });
        }
        None => {
            badge.add_css_class("pill-pending");
            badge.set_text(&match lang {
                Lang::En => format!("state missing → v{CURRENT_STATE_VERSION}"),
                Lang::Ru => format!("state отсутствует → v{CURRENT_STATE_VERSION}"),
            });
        }
    }
}

/// Build the System tab (Language, System Updates, System Health & State).
pub fn build_system_tab(
    win: ApplicationWindow,
    paths: SetupPaths,
    status_cb: StatusCallback,
    lang: Lang,
    active_vte_step: Rc<RefCell<Option<FirstLoginStep>>>,
    rebuild_ref: RebuildWeakCb,
) -> ScrolledWindow {
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let root = Box::new(Orientation::Vertical, 12);
    root.set_margin_end(4);

    // 1. Language Card
    let lang_card = Box::new(Orientation::Vertical, 8);
    lang_card.add_css_class("setup-card");

    let lang_row = Box::new(Orientation::Horizontal, 12);
    let lang_title_box = Box::new(Orientation::Vertical, 2);
    lang_title_box.set_hexpand(true);

    let lang_title = Label::new(Some(tr(lang, "Language", "Язык интерфейса")));
    lang_title.add_css_class("card-title");
    lang_title.set_xalign(0.0);
    lang_title_box.append(&lang_title);

    let lang_sub = Label::new(Some(tr(
        lang,
        "Switches UI language and updates system locale configuration",
        "Переключает язык интерфейса и обновляет конфигурацию локали системы",
    )));
    lang_sub.add_css_class("card-muted");
    lang_sub.set_xalign(0.0);
    lang_sub.set_wrap(true);
    lang_title_box.append(&lang_sub);
    lang_row.append(&lang_title_box);

    let lang_seg = Box::new(Orientation::Horizontal, 2);
    lang_seg.add_css_class("seg-group");
    lang_seg.set_valign(Align::Center);
    let btn_en = Button::with_label("EN");
    let btn_ru = Button::with_label("RU");
    btn_en.add_css_class("seg-btn");
    btn_ru.add_css_class("seg-btn");
    match lang {
        Lang::En => btn_en.add_css_class("active"),
        Lang::Ru => btn_ru.add_css_class("active"),
    }
    lang_seg.append(&btn_en);
    lang_seg.append(&btn_ru);
    lang_row.append(&lang_seg);
    lang_card.append(&lang_row);

    for (btn, target_lang) in [(btn_en, Lang::En), (btn_ru, Lang::Ru)] {
        let rebuild_ref = rebuild_ref.clone();
        let paths_l = paths.clone();
        let active_vte_c = active_vte_step.clone();
        let status_cb_l = status_cb.clone();
        btn.connect_clicked(move |_| {
            if target_lang == lang {
                return;
            }
            if active_vte_c.borrow().is_some() {
                status_cb_l.warn(tr(
                    lang,
                    "Stop or finish the running terminal step before switching language",
                    "Остановите или завершите шаг в терминале перед сменой языка",
                ));
                return;
            }
            if let Some(rc_cb) = rebuild_ref.upgrade()
                && let Some(ref f) = *rc_cb.borrow()
            {
                let res = apply_system_language(&paths_l, target_lang);
                f(target_lang, Some(res));
            }
        });
    }
    root.append(&lang_card);

    // 1.5. Default Applications Card
    let apps_card = build_default_apps_card(&paths, &status_cb, lang);
    root.append(&apps_card);

    // 2. System Updates Card (only on Arch/CachyOS with pacman + checkupdates)
    if has_arch_update_tools() {
        let upd_card = Box::new(Orientation::Vertical, 10);
        upd_card.add_css_class("setup-card");

        let upd_title = Label::new(Some(tr(lang, "System Updates", "Обновления системы")));
        upd_title.add_css_class("card-title");
        upd_title.set_xalign(0.0);
        upd_card.append(&upd_title);

        let initial_cache = read_cache();
        let upd_summary = Label::new(Some(&format_updates_summary(initial_cache.as_ref(), lang)));
        upd_summary.add_css_class("card-meta");
        upd_summary.set_xalign(0.0);
        upd_summary.set_wrap(true);
        upd_card.append(&upd_summary);

        let upd_actions = FlowBox::new();
        upd_actions.set_selection_mode(SelectionMode::None);
        upd_actions.set_min_children_per_line(1);
        upd_actions.set_max_children_per_line(2);
        upd_actions.set_row_spacing(8);
        upd_actions.set_column_spacing(8);
        let recheck_btn = Button::with_label(tr(lang, "󰑐 Recheck", "󰑐 Проверить"));
        recheck_btn.add_css_class("btn-secondary");
        upd_actions.insert(&recheck_btn, -1);

        let upgrade_btn = Button::with_label(tr(lang, "󰚰 Update System", "󰚰 Обновить систему"));
        upgrade_btn.add_css_class("btn-primary");
        upd_actions.insert(&upgrade_btn, -1);
        upd_card.append(&upd_actions);

        {
            let recheck_btn_c = recheck_btn.clone();
            let upd_summary_c = upd_summary.clone();
            let status_cb_c = status_cb.clone();
            recheck_btn.connect_clicked(move |_| {
                recheck_btn_c.set_sensitive(false);
                status_cb_c.warn(tr(
                    lang,
                    "Checking for system updates...",
                    "Проверка обновлений системы...",
                ));
                let recheck_done = recheck_btn_c.clone();
                let upd_summary_done = upd_summary_c.clone();
                let status_cb_done = status_cb_c.clone();
                glib::MainContext::default().spawn_local(async move {
                    let res = gio::spawn_blocking(perform_check).await;
                    recheck_done.set_sensitive(true);
                    match res {
                        Ok(cache) => {
                            upd_summary_done.set_text(&format_updates_summary(Some(&cache), lang));
                            status_cb_done.ok(&match lang {
                                Lang::En => format!("Updates checked: {} available", cache.total),
                                Lang::Ru => format!("Обновления проверены: доступно {}", cache.total),
                            });
                        }
                        Err(e) => {
                            status_cb_done.error(&format!("Update check failed: {e:?}"));
                        }
                    }
                });
            });
        }

        {
            let status_cb_c = status_cb.clone();
            upgrade_btn.connect_clicked(move |_| {
                let Some(helper) = detect_upgrade_helper() else {
                    status_cb_c.error(tr(
                        lang,
                        "No supported package manager found (paru, yay, pacman)",
                        "Не найден пакетный менеджер (paru, yay, pacman)",
                    ));
                    return;
                };
                let Some(term) = resolve_terminal() else {
                    status_cb_c.error(tr(
                        lang,
                        "No terminal emulator found to run system upgrade",
                        "Не найден эмулятор терминала для обновления системы",
                    ));
                    return;
                };
                let prompt = tr(
                    lang,
                    "Press Enter to close...",
                    "Нажмите Enter для закрытия...",
                );
                let shell_cmd = format!(
                    "{}; echo; printf '%s' '{}'; read -r _",
                    helper.shell_cmd(),
                    prompt
                );
                let title = tr(lang, "System Update", "Обновление системы");
                let args = build_terminal_args(&term, Some(title), &["sh", "-c", &shell_cmd]);
                match Command::new(&term).args(&args).spawn() {
                    Ok(mut child) => {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                        status_cb_c.ok(&match lang {
                            Lang::En => format!("Started system update via {} in {}", helper.label(), term),
                            Lang::Ru => format!("Запущено обновление через {} в {}", helper.label(), term),
                        });
                    }
                    Err(e) => status_cb_c.error(&format!("Failed to launch {term}: {e}")),
                }
            });
        }

        root.append(&upd_card);
    }

    // 3. System Health & State Card
    let health_card = Box::new(Orientation::Vertical, 10);
    health_card.add_css_class("setup-card");

    let health_head = Box::new(Orientation::Horizontal, 8);
    let health_title = Label::new(Some(tr(
        lang,
        "System Health & State",
        "Диагностика и состояние",
    )));
    health_title.add_css_class("card-title");
    health_title.set_xalign(0.0);
    health_title.set_hexpand(true);
    health_head.append(&health_title);

    let state_badge = Label::new(None);
    state_badge.add_css_class("pill");
    state_badge.set_valign(Align::Center);
    update_state_badge(&state_badge, lang);
    health_head.append(&state_badge);
    health_card.append(&health_head);

    let health_sub = Label::new(Some(tr(
        lang,
        "Verify configuration symlinks, systemd services, and state migrations via inerium check",
        "Проверка симлинков конфигурации, сервисов systemd и миграций состояния через inerium check",
    )));
    health_sub.add_css_class("card-muted");
    health_sub.set_xalign(0.0);
    health_sub.set_wrap(true);
    health_card.append(&health_sub);

    let health_actions = FlowBox::new();
    health_actions.set_selection_mode(SelectionMode::None);
    health_actions.set_min_children_per_line(1);
    health_actions.set_max_children_per_line(2);
    health_actions.set_row_spacing(8);
    health_actions.set_column_spacing(8);
    let check_btn = Button::with_label(tr(lang, "󰁨 Run check", "󰁨 Диагностика"));
    check_btn.add_css_class("btn-secondary");
    health_actions.insert(&check_btn, -1);

    let fix_btn = Button::with_label(tr(
        lang,
        "󰁪 Fix issues (check --fix)",
        "󰁪 Исправить (check --fix)",
    ));
    fix_btn.add_css_class("btn-primary");
    health_actions.insert(&fix_btn, -1);
    health_card.append(&health_actions);

    let out_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Automatic)
        .min_content_height(160)
        .max_content_height(220)
        .visible(false)
        .build();
    let out_lbl = Label::new(None);
    out_lbl.add_css_class("check-output");
    out_lbl.set_selectable(true);
    out_lbl.set_wrap(true);
    out_lbl.set_xalign(0.0);
    out_lbl.set_valign(Align::Start);
    out_scroll.set_child(Some(&out_lbl));
    health_card.append(&out_scroll);

    let run_check = {
        let check_btn = check_btn.clone();
        let fix_btn = fix_btn.clone();
        let out_scroll = out_scroll.clone();
        let out_lbl = out_lbl.clone();
        let state_badge = state_badge.clone();
        let status_cb = status_cb.clone();

        Rc::new(move |fix: bool| {
            check_btn.set_sensitive(false);
            fix_btn.set_sensitive(false);
            status_cb.warn(if fix {
                tr(lang, "Running inerium check --fix...", "Выполняется inerium check --fix...")
            } else {
                tr(lang, "Running inerium check...", "Выполняется inerium check...")
            });

            let check_btn_done = check_btn.clone();
            let fix_btn_done = fix_btn.clone();
            let out_scroll_done = out_scroll.clone();
            let out_lbl_done = out_lbl.clone();
            let state_badge_done = state_badge.clone();
            let status_cb_done = status_cb.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let mut cmd = Command::new("inerium");
                    cmd.arg("check");
                    if fix {
                        cmd.arg("--fix");
                    }
                    cmd.output()
                })
                .await;

                check_btn_done.set_sensitive(true);
                fix_btn_done.set_sensitive(true);
                update_state_badge(&state_badge_done, lang);

                match res {
                    Ok(Ok(output)) => {
                        let stdout = String::from_utf8_lossy(&output.stdout);
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
                            (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
                            (false, true) => stdout.trim_end().to_string(),
                            (true, false) => stderr.trim_end().to_string(),
                            (true, true) => "(no output)".to_string(),
                        };
                        out_lbl_done.set_text(&combined);
                        out_scroll_done.set_visible(true);
                        if output.status.success() {
                            status_cb_done.ok(tr(
                                lang,
                                "System check completed",
                                "Диагностика системы завершена",
                            ));
                        } else {
                            status_cb_done.warn(tr(
                                lang,
                                "System check reported issues (see output below)",
                                "Диагностика выявила проблемы (см. вывод ниже)",
                            ));
                        }
                    }
                    Ok(Err(e)) => {
                        out_lbl_done.set_text(&format!("Failed to execute inerium check: {e}"));
                        out_scroll_done.set_visible(true);
                        status_cb_done.error(&format!("Failed to run inerium check: {e}"));
                    }
                    Err(e) => {
                        status_cb_done.error(&format!("Check task failed: {e:?}"));
                    }
                }
            });
        })
    };

    {
        let run_check_c = run_check.clone();
        check_btn.connect_clicked(move |_| run_check_c(false));
    }
    {
        let run_check_c = run_check.clone();
        fix_btn.connect_clicked(move |_| run_check_c(true));
    }

    root.append(&health_card);
    root.append(&build_sync_assets_card(&win, &status_cb, lang));

    scroll.set_child(Some(&root));
    scroll
}

fn build_sync_assets_card(
    win: &ApplicationWindow,
    status_cb: &StatusCallback,
    lang: Lang,
) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let title = Label::new(Some(tr(
        lang,
        "Default Configs & Assets",
        "Стандартные конфиги и ассеты",
    )));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    card.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Updates built-in configs, themes, and wallpapers from /usr/share/inerium-shell/ without removing your custom files",
        "Обновляет встроенные конфиги, темы и обои из /usr/share/inerium-shell/, не удаляя ваши собственные файлы",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    card.append(&sub);

    let overwrite_chk = CheckButton::with_label(tr(
        lang,
        "Overwrite manually modified built-in files (creates backup)",
        "Перезаписать также изменённые вручную (с резервной копией)",
    ));
    overwrite_chk.set_active(false);
    card.append(&overwrite_chk);

    let actions = FlowBox::new();
    actions.set_selection_mode(SelectionMode::None);
    actions.set_min_children_per_line(1);
    actions.set_max_children_per_line(2);
    actions.set_row_spacing(8);
    actions.set_column_spacing(8);

    let dry_btn = Button::with_label(tr(lang, "󰈈 Preview (Dry-run)", "󰈈 Проверить (Dry-run)"));
    dry_btn.add_css_class("btn-secondary");
    actions.insert(&dry_btn, -1);

    let sync_btn = Button::with_label(tr(lang, "󰚰 Update Configs & Assets", "󰚰 Обновить конфиги и ассеты"));
    sync_btn.add_css_class("btn-primary");
    actions.insert(&sync_btn, -1);
    card.append(&actions);

    let out_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Automatic)
        .min_content_height(140)
        .max_content_height(220)
        .visible(false)
        .build();
    let out_lbl = Label::new(None);
    out_lbl.add_css_class("check-output");
    out_lbl.set_selectable(true);
    out_lbl.set_wrap(true);
    out_lbl.set_xalign(0.0);
    out_lbl.set_valign(Align::Start);
    out_scroll.set_child(Some(&out_lbl));
    card.append(&out_scroll);

    let run_sync = {
        let dry_btn = dry_btn.clone();
        let sync_btn = sync_btn.clone();
        let overwrite_chk = overwrite_chk.clone();
        let out_scroll = out_scroll.clone();
        let out_lbl = out_lbl.clone();
        let status_cb = status_cb.clone();

        Rc::new(move |dry_run: bool| {
            let overwrite_modified = overwrite_chk.is_active();
            dry_btn.set_sensitive(false);
            sync_btn.set_sensitive(false);
            status_cb.warn(if dry_run {
                tr(lang, "Checking built-in configs & assets...", "Проверка встроенных конфигов и ассетов...")
            } else {
                tr(lang, "Updating built-in configs & assets...", "Обновление встроенных конфигов и ассетов...")
            });

            let dry_btn_d = dry_btn.clone();
            let sync_btn_d = sync_btn.clone();
            let out_scroll_d = out_scroll.clone();
            let out_lbl_d = out_lbl.clone();
            let status_cb_d = status_cb.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || {
                    let root = resolve_asset_root().ok_or_else(|| {
                        "Asset root not found ($INERIUM_SHELL_DIR or /usr/share/inerium-shell)."
                            .to_string()
                    })?;
                    let home = inerium_hw::sysfs::home_dir();
                    let cfg_dir = inerium_hw::sysfs::config_dir();
                    let data_dir = inerium_hw::sysfs::data_dir();
                    let st_dir = state_dir();
                    init_configs::sync_builtin_assets(
                        &root,
                        &cfg_dir,
                        &data_dir,
                        &home,
                        &st_dir,
                        &init_configs::SyncOptions {
                            dry_run,
                            overwrite_modified,
                        },
                    )
                })
                .await;

                dry_btn_d.set_sensitive(true);
                sync_btn_d.set_sensitive(true);

                match res {
                    Ok(Ok(report)) => {
                        out_lbl_d.set_text(&report.format_text(dry_run));
                        out_scroll_d.set_visible(true);
                        let changed = report.created.len() + report.updated.len();
                        let skipped = report.skipped_modified.len();
                        if dry_run {
                            status_cb_d.ok(&match lang {
                                Lang::En => format!("Preview: {changed} to update, {skipped} modified skipped"),
                                Lang::Ru => format!("Проверка: к обновлению {changed}, пропущено (изменены) {skipped}"),
                            });
                        } else if skipped > 0 {
                            status_cb_d.warn(&match lang {
                                Lang::En => format!("Updated {changed} files; skipped {skipped} modified"),
                                Lang::Ru => format!("Обновлено файлов: {changed}; пропущено изменённых: {skipped}"),
                            });
                        } else {
                            status_cb_d.ok(&match lang {
                                Lang::En => format!("Configs & assets synced ({changed} updated)"),
                                Lang::Ru => format!("Конфиги и ассеты обновлены (обновлено: {changed})"),
                            });
                        }
                    }
                    Ok(Err(e)) => {
                        out_lbl_d.set_text(&e);
                        out_scroll_d.set_visible(true);
                        status_cb_d.error(&e);
                    }
                    Err(e) => {
                        status_cb_d.error(&format!("Sync task failed: {e:?}"));
                    }
                }
            });
        })
    };

    {
        let run_sync_c = run_sync.clone();
        dry_btn.connect_clicked(move |_| run_sync_c(true));
    }
    {
        let win_weak = win.downgrade();
        let overwrite_chk_c = overwrite_chk.clone();
        let run_sync_c = run_sync.clone();
        sync_btn.connect_clicked(move |_| {
            if !overwrite_chk_c.is_active() {
                run_sync_c(false);
                return;
            }
            let dialog = AlertDialog::builder()
                .message(tr(
                    lang,
                    "Overwrite modified built-in files?",
                    "Перезаписать изменённые встроенные файлы?",
                ))
                .detail(tr(
                    lang,
                    "Your manually edited built-in configs will be replaced with defaults. Backups will be saved to ~/.local/state/inerium/backups/.",
                    "Изменённые вручную встроенные конфиги будут заменены стандартными. Резервные копии сохранятся в ~/.local/state/inerium/backups/.",
                ))
                .buttons([
                    tr(lang, "Cancel", "Отмена"),
                    tr(lang, "Overwrite", "Перезаписать"),
                ])
                .cancel_button(0)
                .default_button(1)
                .modal(true)
                .build();
            let run_sync_d = run_sync_c.clone();
            let parent = win_weak.upgrade();
            dialog.choose(parent.as_ref(), gio::Cancellable::NONE, move |choice| {
                if choice == Ok(1) {
                    run_sync_d(false);
                }
            });
        });
    }

    card
}

struct AppsCardState {
    loaded: bool,
    is_saving: bool,
    browser_ids: Vec<String>,
    initial_browser: Option<String>,
    terminal_cmds: Vec<String>,
    file_manager_cmds: Vec<String>,
    editor_cmds: Vec<String>,
    initial_vars: VariablesApps,
}

struct LoadedAppsData {
    browsers: Vec<BrowserEntry>,
    current_browser: Option<String>,
    terminals: Vec<(String, String)>,
    file_managers: Vec<(String, String)>,
    editors: Vec<(String, String)>,
    vars_apps: VariablesApps,
}

fn make_app_dropdown_row(label_text: &str) -> (Box, DropDown) {
    let row = Box::new(Orientation::Vertical, 4);
    let lbl = Label::new(Some(label_text));
    lbl.add_css_class("card-meta");
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    row.append(&lbl);

    let dd = DropDown::new(Some(StringList::new(&[])), gtk4::Expression::NONE);
    dd.add_css_class("setup-dropdown");
    dd.set_hexpand(true);
    dd.set_sensitive(false);
    row.append(&dd);

    (row, dd)
}

fn populate_dropdown(dd: &DropDown, items: &[(String, String)], selected_val: Option<&str>) {
    let labels: Vec<&str> = items.iter().map(|(_, label)| label.as_str()).collect();
    let model = StringList::new(&labels);
    dd.set_model(Some(&model));
    let idx = selected_val
        .and_then(|sel| items.iter().position(|(val, _)| val == sel))
        .unwrap_or(0);
    dd.set_selected(idx as u32);
    dd.set_sensitive(!items.is_empty());
}

fn build_default_apps_card(
    paths: &SetupPaths,
    status_cb: &StatusCallback,
    lang: Lang,
) -> Box {
    let card = Box::new(Orientation::Vertical, 10);
    card.add_css_class("setup-card");

    let title = Label::new(Some(tr(
        lang,
        "Default Applications",
        "Приложения по умолчанию",
    )));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    card.append(&title);

    let sub = Label::new(Some(tr(
        lang,
        "Web browser is managed via xdg-settings; terminal, file manager, and editor are stored in ~/.config/hypr/config/variables.lua",
        "Браузер настраивается через xdg-settings, остальные — в ~/.config/hypr/config/variables.lua",
    )));
    sub.add_css_class("card-muted");
    sub.set_xalign(0.0);
    sub.set_wrap(true);
    card.append(&sub);

    let (browser_row, browser_dd) =
        make_app_dropdown_row(tr(lang, "Web Browser", "Веб-браузер"));
    let (term_row, term_dd) = make_app_dropdown_row(tr(lang, "Terminal", "Терминал"));
    let (fm_row, fm_dd) =
        make_app_dropdown_row(tr(lang, "File Manager", "Файловый менеджер"));
    let (editor_row, editor_dd) =
        make_app_dropdown_row(tr(lang, "Text Editor", "Текстовый редактор"));

    card.append(&browser_row);
    card.append(&term_row);
    card.append(&fm_row);
    card.append(&editor_row);

    let actions = Box::new(Orientation::Horizontal, 8);
    let apply_btn = Button::with_label(tr(lang, "󰄬 Apply", "󰄬 Применить"));
    apply_btn.add_css_class("btn-primary");
    apply_btn.set_sensitive(false);
    actions.append(&apply_btn);
    card.append(&actions);

    let state = Rc::new(RefCell::new(AppsCardState {
        loaded: false,
        is_saving: false,
        browser_ids: Vec::new(),
        initial_browser: None,
        terminal_cmds: Vec::new(),
        file_manager_cmds: Vec::new(),
        editor_cmds: Vec::new(),
        initial_vars: VariablesApps::default(),
    }));

    // Async initial discovery
    {
        let paths_bg = paths.clone();
        let state_c = state.clone();
        let browser_dd_w = browser_dd.downgrade();
        let term_dd_w = term_dd.downgrade();
        let fm_dd_w = fm_dd.downgrade();
        let editor_dd_w = editor_dd.downgrade();
        let apply_btn_w = apply_btn.downgrade();

        glib::MainContext::default().spawn_local(async move {
            let res = gio::spawn_blocking(move || {
                let vars_content =
                    std::fs::read_to_string(paths_bg.variables_lua_path()).unwrap_or_default();
                let vars_apps = parse_variables_lua(&vars_content);
                let mut browsers = discover_browsers(lang);
                let current_browser = get_default_browser();
                if let Some(ref cur) = current_browser
                    && !browsers.iter().any(|b| &b.desktop_id == cur)
                {
                    browsers.push(BrowserEntry {
                        desktop_id: cur.clone(),
                        name: cur.clone(),
                    });
                }
                let terminals =
                    detect_installed_options(TERMINAL_CANDIDATES, &vars_apps.terminal);
                let file_managers =
                    detect_installed_options(FILE_MANAGER_CANDIDATES, &vars_apps.file_manager);
                let editors = detect_installed_options(EDITOR_CANDIDATES, &vars_apps.editor);
                LoadedAppsData {
                    browsers,
                    current_browser,
                    terminals,
                    file_managers,
                    editors,
                    vars_apps,
                }
            })
            .await;

            let Ok(data) = res else {
                return;
            };
            let (
                Some(b_dd),
                Some(t_dd),
                Some(f_dd),
                Some(e_dd),
                Some(btn),
            ) = (
                browser_dd_w.upgrade(),
                term_dd_w.upgrade(),
                fm_dd_w.upgrade(),
                editor_dd_w.upgrade(),
                apply_btn_w.upgrade(),
            )
            else {
                return;
            };

            let browser_items: Vec<(String, String)> = data
                .browsers
                .iter()
                .map(|b| (b.desktop_id.clone(), b.name.clone()))
                .collect();
            populate_dropdown(&b_dd, &browser_items, data.current_browser.as_deref());
            populate_dropdown(&t_dd, &data.terminals, Some(&data.vars_apps.terminal));
            populate_dropdown(
                &f_dd,
                &data.file_managers,
                Some(&data.vars_apps.file_manager),
            );
            populate_dropdown(&e_dd, &data.editors, Some(&data.vars_apps.editor));

            {
                let mut st = state_c.borrow_mut();
                st.loaded = true;
                st.browser_ids = browser_items.into_iter().map(|(id, _)| id).collect();
                st.initial_browser = data.current_browser;
                st.terminal_cmds = data.terminals.into_iter().map(|(cmd, _)| cmd).collect();
                st.file_manager_cmds =
                    data.file_managers.into_iter().map(|(cmd, _)| cmd).collect();
                st.editor_cmds = data.editors.into_iter().map(|(cmd, _)| cmd).collect();
                st.initial_vars = data.vars_apps;
            }
            btn.set_sensitive(true);
        });
    }

    // Apply handler
    {
        let paths_c = paths.clone();
        let status_cb_c = status_cb.clone();
        let state_c = state.clone();
        let browser_dd_c = browser_dd.clone();
        let term_dd_c = term_dd.clone();
        let fm_dd_c = fm_dd.clone();
        let editor_dd_c = editor_dd.clone();
        let apply_btn_w = apply_btn.downgrade();

        apply_btn.connect_clicked(move |btn| {
            let (new_browser, new_vars, save_vars) = {
                let mut st = state_c.borrow_mut();
                if !st.loaded || st.is_saving {
                    return;
                }
                let selected_browser = st
                    .browser_ids
                    .get(browser_dd_c.selected() as usize)
                    .cloned();
                let new_browser = selected_browser
                    .filter(|id| st.initial_browser.as_ref() != Some(id));

                let new_vars = VariablesApps {
                    terminal: st
                        .terminal_cmds
                        .get(term_dd_c.selected() as usize)
                        .cloned()
                        .unwrap_or_else(|| st.initial_vars.terminal.clone()),
                    file_manager: st
                        .file_manager_cmds
                        .get(fm_dd_c.selected() as usize)
                        .cloned()
                        .unwrap_or_else(|| st.initial_vars.file_manager.clone()),
                    editor: st
                        .editor_cmds
                        .get(editor_dd_c.selected() as usize)
                        .cloned()
                        .unwrap_or_else(|| st.initial_vars.editor.clone()),
                };
                let save_vars = new_vars != st.initial_vars || new_browser.is_none();
                st.is_saving = true;
                (new_browser, new_vars, save_vars)
            };

            btn.set_sensitive(false);
            let paths_bg = paths_c.clone();
            let status_cb_done = status_cb_c.clone();
            let state_done = state_c.clone();
            let apply_btn_done = apply_btn_w.clone();
            let vars_to_save = new_vars.clone();
            let browser_to_save = new_browser.clone();

            glib::MainContext::default().spawn_local(async move {
                let res = gio::spawn_blocking(move || -> Result<(), String> {
                    if let Some(ref bid) = browser_to_save {
                        set_default_browser(bid)?;
                    }
                    if save_vars {
                        save_variables_apps(&paths_bg, &vars_to_save)?;
                    }
                    Ok(())
                })
                .await;

                {
                    let mut st = state_done.borrow_mut();
                    st.is_saving = false;
                    if matches!(res, Ok(Ok(()))) {
                        if let Some(bid) = new_browser {
                            st.initial_browser = Some(bid);
                        }
                        if save_vars {
                            st.initial_vars = new_vars;
                        }
                    }
                }

                if let Some(b) = apply_btn_done.upgrade() {
                    b.set_sensitive(true);
                }

                match res {
                    Ok(Ok(())) => status_cb_done.ok(tr(
                        lang,
                        "Default applications updated",
                        "Приложения по умолчанию обновлены",
                    )),
                    Ok(Err(e)) => status_cb_done.error(&e),
                    Err(e) => status_cb_done.error(&format!("Task failed: {e:?}")),
                }
            });
        });
    }

    card
}
