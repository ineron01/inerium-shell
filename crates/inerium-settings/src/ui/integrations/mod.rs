pub mod gdrive_card;
pub mod modules_card;
pub mod novpn_card;
pub mod step_card;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, Label, Orientation, PolicyType, ScrolledWindow, glib, pango,
};
use vte4::prelude::*;
use vte4::Terminal;

use crate::i18n::{Lang, tr};
use crate::model::{
    FirstLoginStep, SetupPaths, StepStatus, mark_step_done,
};
use crate::system::{evaluate_steps, run_step_check};
use crate::ui::StatusCallback;

pub type RenderStepsCb = Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>;
pub type UpdateStepsCb = Rc<dyn Fn(Vec<FirstLoginStep>)>;

pub fn build_integrations_tab<FPending>(
    paths: SetupPaths,
    initial_steps: Vec<FirstLoginStep>,
    active_step: Rc<RefCell<Option<FirstLoginStep>>>,
    status_cb: StatusCallback,
    lang: Lang,
    on_pending_changed: FPending,
) -> (Box, UpdateStepsCb)
where
    FPending: Fn(usize) + 'static + Clone,
{
    let root = Box::new(Orientation::Vertical, 10);

    // Header card
    let head_card = Box::new(Orientation::Vertical, 8);
    head_card.add_css_class("setup-card");

    let head_info = Box::new(Orientation::Vertical, 2);
    head_info.set_hexpand(true);
    let head_title = Label::new(Some(tr(
        lang,
        "Modules & Integrations",
        "Модули и интеграции",
    )));
    head_title.add_css_class("card-title");
    head_title.set_xalign(0.0);
    head_title.set_wrap(true);
    head_info.append(&head_title);

    let head_sub = Label::new(Some(tr(
        lang,
        "Optional system modules and ~/.config/inerium/first-login.d/ setup steps",
        "Опциональные модули системы и шаги настройки из ~/.config/inerium/first-login.d/",
    )));
    head_sub.add_css_class("card-muted");
    head_sub.set_xalign(0.0);
    head_sub.set_wrap(true);
    head_info.append(&head_sub);
    head_card.append(&head_info);

    let head_actions = Box::new(Orientation::Horizontal, 6);
    head_actions.set_halign(Align::Start);

    let vte_toggle_btn = Button::with_label(tr(lang, "Hide terminal", "Скрыть терминал"));
    vte_toggle_btn.add_css_class("btn-secondary");
    vte_toggle_btn.set_visible(false);
    head_actions.append(&vte_toggle_btn);

    let recheck_btn = Button::with_label(tr(lang, "󰑐 Recheck", "󰑐 Проверить снова"));
    recheck_btn.add_css_class("btn-secondary");
    head_actions.append(&recheck_btn);
    head_card.append(&head_actions);
    root.append(&head_card);

    // Modules & steps scroll
    let scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let scroll_content = Box::new(Orientation::Vertical, 12);
    let render_steps: RenderStepsCb = Rc::new(RefCell::new(None));

    let (modules_widget, refresh_modules) = modules_card::build_modules_card(
        paths.clone(),
        status_cb.clone(),
        lang,
        {
            let render_steps = render_steps.clone();
            move || {
                if let Some(ref f) = *render_steps.borrow() {
                    f(true);
                }
            }
        },
    );
    scroll_content.append(&modules_widget);

    let steps_section = Box::new(Orientation::Vertical, 10);
    steps_section.add_css_class("setup-card");
    let steps_title = Label::new(Some(tr(
        lang,
        "Accounts & Setup Steps",
        "Аккаунты и шаги настройки",
    )));
    steps_title.add_css_class("card-title");
    steps_title.set_xalign(0.0);
    steps_section.append(&steps_title);

    let steps_sub = Label::new(Some(tr(
        lang,
        "Executable steps from ~/.config/inerium/first-login.d/ (checked via --check)",
        "Исполняемые шаги из ~/.config/inerium/first-login.d/ (проверка через --check)",
    )));
    steps_sub.add_css_class("card-muted");
    steps_sub.set_xalign(0.0);
    steps_sub.set_wrap(true);
    steps_section.append(&steps_sub);

    let list_box = Box::new(Orientation::Vertical, 8);
    steps_section.append(&list_box);
    scroll_content.append(&steps_section);
    scroll.set_child(Some(&scroll_content));
    root.append(&scroll);

    // Collapsible Embedded VTE-4 Terminal Drawer
    let vte_box = Box::new(Orientation::Vertical, 6);
    vte_box.add_css_class("vte-frame");
    vte_box.set_visible(false);

    let vte_head = Box::new(Orientation::Horizontal, 8);
    let vte_title = Label::new(Some(tr(lang, "Embedded terminal", "Встроенный терминал")));
    vte_title.add_css_class("card-meta");
    vte_title.set_hexpand(true);
    vte_title.set_xalign(0.0);
    vte_head.append(&vte_title);

    let vte_stop_btn = Button::with_label(tr(lang, "■ Stop", "■ Остановить"));
    vte_stop_btn.add_css_class("btn-danger");
    vte_stop_btn.set_visible(false);
    vte_head.append(&vte_stop_btn);

    let vte_close_btn = Button::with_label(tr(lang, "Hide", "Скрыть"));
    vte_close_btn.add_css_class("btn-secondary");
    vte_head.append(&vte_close_btn);
    vte_box.append(&vte_head);

    let terminal = Terminal::new();
    terminal.set_hexpand(true);
    terminal.set_vexpand(false);
    terminal.set_size_request(-1, 220);
    terminal.set_scrollback_lines(2000);
    let font_desc = pango::FontDescription::from_string("JetBrainsMono Nerd Font 11");
    terminal.set_font(Some(&font_desc));
    crate::theme::update_terminal_palette(&terminal);

    {
        let terminal_weak = terminal.downgrade();
        crate::theme::add_theme_listener(move || {
            if let Some(term) = terminal_weak.upgrade() {
                crate::theme::update_terminal_palette(&term);
                true
            } else {
                false
            }
        });
    }

    let vte_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .build();
    vte_scroll.set_size_request(-1, 220);
    vte_scroll.set_child(Some(&terminal));
    vte_box.append(&vte_scroll);
    root.append(&vte_box);

    let deferred_ids: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
    let active_pid: Rc<RefCell<Option<glib::Pid>>> = Rc::new(RefCell::new(None));
    let stopping: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let cached_steps: Rc<RefCell<Vec<FirstLoginStep>>> = Rc::new(RefCell::new(initial_steps));

    let sync_vte_controls: Rc<dyn Fn()> = {
        let active_step = active_step.clone();
        let stopping = stopping.clone();
        let vte_box = vte_box.clone();
        let vte_stop_btn = vte_stop_btn.clone();
        let vte_toggle_btn = vte_toggle_btn.clone();
        Rc::new(move || {
            let running = active_step.borrow().is_some();
            vte_stop_btn.set_visible(running);
            vte_stop_btn.set_sensitive(running && !stopping.get());
            vte_toggle_btn.set_visible(running);
            if vte_box.is_visible() {
                vte_toggle_btn.set_label(tr(lang, "Hide terminal", "Скрыть терминал"));
            } else {
                vte_toggle_btn.set_label(tr(lang, "Show terminal", "Показать терминал"));
            }
        })
    };

    {
        let vte_box_c = vte_box.clone();
        let sync_c = sync_vte_controls.clone();
        vte_close_btn.connect_clicked(move |_| {
            vte_box_c.set_visible(false);
            sync_c();
        });
    }

    {
        let vte_box_c = vte_box.clone();
        let sync_c = sync_vte_controls.clone();
        vte_toggle_btn.connect_clicked(move |_| {
            vte_box_c.set_visible(!vte_box_c.is_visible());
            sync_c();
        });
    }

    {
        let active_step_c = active_step.clone();
        let active_pid_c = active_pid.clone();
        let stopping_c = stopping.clone();
        let sync_c = sync_vte_controls.clone();
        let vte_title_c = vte_title.clone();
        let status_cb_c = status_cb.clone();
        vte_stop_btn.connect_clicked(move |btn| {
            if stopping_c.get() {
                return;
            }
            stopping_c.set(true);
            btn.set_sensitive(false);

            if let Some(pid) = *active_pid_c.borrow() {
                let pgid_arg = format!("-{}", pid.0);
                std::thread::spawn(move || {
                    let _ = std::process::Command::new("kill")
                        .args(["-TERM", "--", &pgid_arg])
                        .status();
                    let deadline =
                        std::time::Instant::now() + std::time::Duration::from_millis(1500);
                    while std::time::Instant::now() < deadline {
                        let alive = std::process::Command::new("kill")
                            .args(["-0", "--", &pgid_arg])
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false);
                        if !alive {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", "--", &pgid_arg])
                        .status();
                });
            }

            if let Some(ref step) = *active_step_c.borrow() {
                let s_title = step.title(lang);
                vte_title_c.set_text(&match lang {
                    Lang::En => format!("Stopping: {s_title}..."),
                    Lang::Ru => format!("Остановка: {s_title}..."),
                });
                status_cb_c.warn(&match lang {
                    Lang::En => format!("Stopping '{s_title}'..."),
                    Lang::Ru => format!("Остановка «{s_title}»..."),
                });
            }
            sync_c();
        });
    }

    // Handle VTE child exit once
    {
        let active_step = active_step.clone();
        let active_pid = active_pid.clone();
        let stopping = stopping.clone();
        let sync_vte_controls = sync_vte_controls.clone();
        let paths = paths.clone();
        let status_cb = status_cb.clone();
        let render_steps = render_steps.clone();
        let cached_steps = cached_steps.clone();
        let vte_title = vte_title.clone();

        terminal.connect_child_exited(move |_, wait_status| {
            *active_pid.borrow_mut() = None;
            let was_stopping = stopping.replace(false);
            let Some(step) = active_step.borrow_mut().take() else {
                sync_vte_controls();
                return;
            };
            sync_vte_controls();
            let exited_zero = wait_status == 0;
            let exit_code = if wait_status >= 0 && (wait_status & 0x7f) == 0 {
                (wait_status >> 8) & 0xff
            } else {
                wait_status
            };
            let paths_bg = paths.clone();
            let step_path = step.path.clone();
            let step_id = step.id.clone();
            let s_title = step.title(lang).to_string();
            let status_cb = status_cb.clone();
            let render_steps = render_steps.clone();
            let cached_steps = cached_steps.clone();
            let vte_title = vte_title.clone();

            glib::MainContext::default().spawn_local(async move {
                let (ok, updated_steps) = gio::spawn_blocking(move || {
                    if was_stopping {
                        let steps = evaluate_steps(&paths_bg);
                        return (false, steps);
                    }
                    let checked_ok = run_step_check(&step_path);
                    let ok = exited_zero || checked_ok;
                    if ok {
                        let _ = mark_step_done(&paths_bg.first_login_state_dir(), &step_id);
                    }
                    let steps = evaluate_steps(&paths_bg);
                    (ok, steps)
                })
                .await
                .unwrap_or((exited_zero && !was_stopping, Vec::new()));

                if was_stopping {
                    vte_title.set_text(&match lang {
                        Lang::En => format!("Stopped: {s_title}"),
                        Lang::Ru => format!("Остановлено: {s_title}"),
                    });
                    status_cb.warn(&match lang {
                        Lang::En => format!("Step '{s_title}' stopped"),
                        Lang::Ru => format!("Шаг «{s_title}» остановлен"),
                    });
                } else if ok {
                    vte_title.set_text(&match lang {
                        Lang::En => format!("Completed: {s_title}"),
                        Lang::Ru => format!("Завершено: {s_title}"),
                    });
                    status_cb.ok(&match lang {
                        Lang::En => format!("Step '{s_title}' completed"),
                        Lang::Ru => format!("Шаг «{s_title}» завершён"),
                    });
                } else {
                    vte_title.set_text(&match lang {
                        Lang::En => format!("Incomplete: {s_title}"),
                        Lang::Ru => format!("Не завершено: {s_title}"),
                    });
                    status_cb.warn(&match lang {
                        Lang::En => format!(
                            "Step '{s_title}' did not finish (code {exit_code}) — you can retry"
                        ),
                        Lang::Ru => format!(
                            "Шаг «{s_title}» не завершён (код {exit_code}) — можно повторить"
                        ),
                    });
                }
                if !updated_steps.is_empty() {
                    *cached_steps.borrow_mut() = updated_steps;
                }
                if let Some(ref f) = *render_steps.borrow() {
                    f(false);
                }
            });
        });
    }

    let render_fn: Rc<dyn Fn(bool)> = {
        let list_box = list_box.clone();
        let cached_steps = cached_steps.clone();
        let deferred_ids = deferred_ids.clone();
        let active_step = active_step.clone();
        let active_pid = active_pid.clone();
        let sync_vte_controls = sync_vte_controls.clone();
        let paths = paths.clone();
        let on_pending_changed = on_pending_changed.clone();
        let terminal = terminal.clone();
        let vte_box = vte_box.clone();
        let vte_title = vte_title.clone();
        let render_steps_ref = render_steps.clone();
        let status_cb = status_cb.clone();
        let recheck_btn = recheck_btn.clone();

        Rc::new(move |rescan: bool| {
            if rescan {
                recheck_btn.set_sensitive(false);
                let recheck_c = recheck_btn.clone();
                let paths_bg = paths.clone();
                let cached_c = cached_steps.clone();
                let render_c = render_steps_ref.clone();
                glib::MainContext::default().spawn_local(async move {
                    let steps = gio::spawn_blocking(move || evaluate_steps(&paths_bg))
                        .await
                        .unwrap_or_default();
                    *cached_c.borrow_mut() = steps;
                    recheck_c.set_sensitive(true);
                    if let Some(ref f) = *render_c.borrow() {
                        f(false);
                    }
                });
                return;
            }
            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }

            let mut steps = cached_steps.borrow().clone();
            let deferred = deferred_ids.borrow();
            let mut pending_count = 0usize;

            for step in &mut steps {
                if step.status == StepStatus::Pending && deferred.contains(&step.id) {
                    step.status = StepStatus::Deferred;
                }
                let is_optional = step.id.contains("gdrive") || step.id.contains("rclone") || step.id.contains("novpn");
                // Cloud storage and noVPN are optional by default; don't count towards blocking pending
                if step.status == StepStatus::Pending && !is_optional {
                    pending_count += 1;
                }
            }
            on_pending_changed(pending_count);

            if steps.is_empty() {
                let empty_card = Box::new(Orientation::Vertical, 6);
                empty_card.add_css_class("setup-subcard");
                let lbl = Label::new(Some(tr(
                    lang,
                    "No extra integration steps",
                    "Дополнительных шагов интеграции нет",
                )));
                lbl.add_css_class("card-title");
                lbl.set_xalign(0.0);
                empty_card.append(&lbl);

                let sub = Label::new(Some(tr(
                    lang,
                    "No executable scripts found in ~/.config/inerium/first-login.d/.",
                    "В ~/.config/inerium/first-login.d/ не найдено исполняемых скриптов.",
                )));
                sub.add_css_class("card-muted");
                sub.set_xalign(0.0);
                empty_card.append(&sub);
                list_box.append(&empty_card);
                return;
            }

            for step in steps {
                let is_gdrive = step.id.contains("gdrive") || step.id.contains("rclone");
                if is_gdrive && step.status != StepStatus::Configured {
                    let card = gdrive_card::build_gdrive_card(
                        &step,
                        &paths,
                        &status_cb,
                        lang,
                        &deferred_ids,
                        &render_steps_ref,
                        &active_step,
                        &active_pid,
                        &sync_vte_controls,
                        &terminal,
                        &vte_box,
                        &vte_title,
                    );
                    list_box.append(&card);
                    continue;
                }

                let is_novpn = step.id.contains("novpn");
                if is_novpn && step.status != StepStatus::Configured {
                    let card = novpn_card::build_novpn_card(
                        &step,
                        &paths,
                        &status_cb,
                        lang,
                        &deferred_ids,
                        &render_steps_ref,
                    );
                    list_box.append(&card);
                    continue;
                }

                let card = step_card::build_generic_step_card(
                    &step,
                    &paths,
                    &status_cb,
                    lang,
                    &deferred_ids,
                    &render_steps_ref,
                    &active_step,
                    &active_pid,
                    &sync_vte_controls,
                    &terminal,
                    &vte_box,
                    &vte_title,
                );
                list_box.append(&card);
            }
        })
    };

    *render_steps.borrow_mut() = Some(render_fn.clone());
    render_fn(false);

    {
        let paths_recheck = paths.clone();
        let cached_recheck = cached_steps.clone();
        let render_recheck = render_steps.clone();
        let refresh_modules_c = refresh_modules;
        let status_cb = status_cb.clone();
        recheck_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            refresh_modules_c();
            let btn_c = btn.clone();
            let paths_bg = paths_recheck.clone();
            let cached_c = cached_recheck.clone();
            let render_c = render_recheck.clone();
            let status_c = status_cb.clone();
            glib::MainContext::default().spawn_local(async move {
                let steps = gio::spawn_blocking(move || evaluate_steps(&paths_bg))
                    .await
                    .unwrap_or_default();
                *cached_c.borrow_mut() = steps;
                btn_c.set_sensitive(true);
                if let Some(ref f) = *render_c.borrow() {
                    f(false);
                }
                status_c.ok(tr(lang, "Modules and step status refreshed", "Статус модулей и шагов обновлён"));
            });
        });
    }

    let update_steps_cb: Rc<dyn Fn(Vec<FirstLoginStep>)> = {
        let cached_c = cached_steps.clone();
        let render_c = render_steps.clone();
        Rc::new(move |steps: Vec<FirstLoginStep>| {
            *cached_c.borrow_mut() = steps;
            if let Some(ref f) = *render_c.borrow() {
                f(false);
            }
        })
    };

    (root, update_steps_cb)
}
