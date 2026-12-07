use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Label, Orientation, PolicyType, ScrolledWindow, gio, glib,
};
use inerium_tools::desktop::{build_terminal_args, resolve_terminal};
use inerium_tools::tools::init::{CURRENT_STATE_VERSION, read_state_version, state_dir};
use inerium_tools::tools::updates::{
    UpdatesCache, detect_upgrade_helper, has_arch_update_tools, perform_check, read_cache,
};

use crate::i18n::{Lang, tr};
use crate::model::{FirstLoginStep, SetupPaths, apply_system_language};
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

        let upd_actions = Box::new(Orientation::Horizontal, 8);
        let recheck_btn = Button::with_label(tr(lang, "󰑐 Recheck", "󰑐 Проверить"));
        recheck_btn.add_css_class("btn-secondary");
        upd_actions.append(&recheck_btn);

        let upgrade_btn = Button::with_label(tr(lang, "󰚰 Update System", "󰚰 Обновить систему"));
        upgrade_btn.add_css_class("btn-primary");
        upd_actions.append(&upgrade_btn);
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

    let health_actions = Box::new(Orientation::Horizontal, 8);
    let check_btn = Button::with_label(tr(lang, "󰁨 Run check", "󰁨 Диагностика"));
    check_btn.add_css_class("btn-secondary");
    health_actions.append(&check_btn);

    let fix_btn = Button::with_label(tr(
        lang,
        "󰁪 Fix issues (check --fix)",
        "󰁪 Исправить (check --fix)",
    ));
    fix_btn.add_css_class("btn-primary");
    health_actions.append(&fix_btn);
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

    scroll.set_child(Some(&root));
    scroll
}
