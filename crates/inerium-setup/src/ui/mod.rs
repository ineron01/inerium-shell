pub mod displays;
pub mod integrations;
pub mod interface;

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box, Button, Label, Orientation, Stack,
    StackTransitionType, glib,
};

use crate::i18n::{Lang, tr};
use crate::model::{
    FirstLoginStep, SetupPaths, StepStatus, apply_system_language, list_executable_steps,
    mark_setup_done,
};
use crate::system::evaluate_steps;

#[derive(Clone)]
pub struct StatusCallback {
    label: Label,
}

impl StatusCallback {
    pub fn new(label: Label) -> Self {
        Self { label }
    }

    pub fn ok(&self, msg: &str) {
        self.label.remove_css_class("err");
        self.label.add_css_class("ok");
        self.label.set_text(&format!("✓ {msg}"));
    }

    pub fn warn(&self, msg: &str) {
        self.label.remove_css_class("ok");
        self.label.remove_css_class("err");
        self.label.set_text(&format!("• {msg}"));
    }

    pub fn error(&self, msg: &str) {
        self.label.remove_css_class("ok");
        self.label.add_css_class("err");
        self.label.set_text(&format!("✕ {msg}"));
    }
}

pub fn build_main_window(
    app: &Application,
    paths: SetupPaths,
    autostart_mode: bool,
    initial_tab: Option<String>,
) -> ApplicationWindow {
    let lang = Lang::get();
    let win = ApplicationWindow::builder()
        .application(app)
        .title(tr(lang, "Inerium Setup", "Настройка Inerium"))
        .default_width(840)
        .default_height(560)
        .resizable(true)
        .build();
    win.add_css_class("setup-window");
    displays::clamp_window_to_screen(&win);

    win.connect_close_request(|_| {
        crate::update::clear_active_update_btn();
        glib::Propagation::Proceed
    });

    let tab_name = match initial_tab.as_deref() {
        Some("interface") => "interface",
        Some("integrations") => "integrations",
        _ => "displays",
    };
    let initial_tab = Rc::new(RefCell::new(tab_name.to_string()));

    let rebuild: RebuildCb = Rc::new(RefCell::new(None));
    let rebuild_weak: RebuildWeakCb = Rc::downgrade(&rebuild);
    let win_weak = win.downgrade();
    let rebuild_fn: RebuildFn = {
        let paths = paths.clone();
        let active_tab = initial_tab.clone();
        let rebuild_ref = rebuild_weak;
        Rc::new(move |new_lang: Lang, init_status: InitialStatus| {
            let Some(win) = win_weak.upgrade() else {
                return;
            };
            win.set_title(Some(tr(new_lang, "Inerium Setup", "Настройка Inerium")));
            let (shell, status_cb) = build_shell(
                &win,
                &paths,
                autostart_mode,
                active_tab.clone(),
                new_lang,
                rebuild_ref.clone(),
            );
            if let Some(res) = init_status {
                match res {
                    Ok(Some(warn)) => status_cb.warn(&warn),
                    Err(e) => status_cb.error(&e),
                    _ => {}
                }
            }
            win.set_child(Some(&shell));
        })
    };
    *rebuild.borrow_mut() = Some(rebuild_fn.clone());
    rebuild_fn(lang, None);

    let rebuild_cleanup = rebuild;
    win.connect_destroy(move |_| {
        *rebuild_cleanup.borrow_mut() = None;
    });

    win
}

type InitialStatus = Option<Result<Option<String>, String>>;
type RebuildFn = Rc<dyn Fn(Lang, InitialStatus)>;
type RebuildCb = Rc<RefCell<Option<RebuildFn>>>;
type RebuildWeakCb = Weak<RefCell<Option<RebuildFn>>>;

fn build_shell(
    win: &ApplicationWindow,
    paths: &SetupPaths,
    autostart_mode: bool,
    active_tab: Rc<RefCell<String>>,
    lang: Lang,
    rebuild_ref: RebuildWeakCb,
) -> (Box, StatusCallback) {
    let shell = Box::new(Orientation::Vertical, 12);
    shell.add_css_class("setup-shell");

    // Header
    let header = Box::new(Orientation::Horizontal, 12);
    header.add_css_class("setup-header");

    let brand_ico = Label::new(Some("󰒓"));
    brand_ico.add_css_class("setup-brand-ico");
    brand_ico.set_halign(Align::Center);
    brand_ico.set_valign(Align::Center);
    header.append(&brand_ico);

    let title_box = Box::new(Orientation::Vertical, 2);
    title_box.set_hexpand(true);
    title_box.set_valign(Align::Center);
    let title = Label::new(Some(tr(lang, "Inerium Setup", "Настройка Inerium")));
    title.add_css_class("setup-title");
    title.set_xalign(0.0);
    title_box.append(&title);

    let subtitle_text = if autostart_mode {
        tr(
            lang,
            "First-time Hyprland desktop setup",
            "Первичная настройка рабочего окружения Hyprland",
        )
    } else {
        tr(
            lang,
            "Displays, workspaces, interface, wallpapers & integrations",
            "Мониторы, рабочие столы, профиль, обои и интеграции",
        )
    };
    let subtitle = Label::new(Some(subtitle_text));
    subtitle.add_css_class("setup-subtitle");
    subtitle.set_xalign(0.0);
    title_box.append(&subtitle);
    header.append(&title_box);

    // Update button (hidden by default, shown only if newer version is available)
    let update_btn = Button::new();
    update_btn.add_css_class("update-btn");
    update_btn.set_valign(Align::Center);
    update_btn.set_visible(false);
    header.append(&update_btn);

    // Initial check from fast cache, or schedule background check
    crate::update::attach_update_checker(&update_btn, lang);

    // Language toggle (EN / RU)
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
    header.append(&lang_seg);

    // Navigation Tabs
    let tabs_bar = Box::new(Orientation::Horizontal, 4);
    tabs_bar.add_css_class("setup-tabs");
    tabs_bar.set_valign(Align::Center);

    let tab_displays_btn = Button::with_label(tr(
        lang,
        "󰍹 Displays & Workspaces",
        "󰍹 Рабочие столы и мониторы",
    ));
    let tab_interface_btn = Button::with_label(tr(
        lang,
        "󰸉 Interface & Profile",
        "󰸉 Интерфейс и профиль",
    ));
    let tab_int_btn = Button::new();

    for b in [&tab_displays_btn, &tab_interface_btn, &tab_int_btn] {
        b.add_css_class("setup-tab-btn");
    }

    let initial_steps = list_executable_steps(&paths.first_login_steps_dir());
    let initial_pending = initial_steps
        .iter()
        .filter(|s| {
            let is_optional =
                s.id.contains("gdrive") || s.id.contains("rclone") || s.id.contains("novpn");
            s.status == StepStatus::Pending && !is_optional
        })
        .count();
    let has_steps = !initial_steps.is_empty();

    let int_btn_inner = Box::new(Orientation::Horizontal, 6);
    let int_btn_lbl = Label::new(Some(tr(
        lang,
        "󰌆 Accounts & Integrations",
        "󰌆 Аккаунты и интеграции",
    )));
    let int_badge = Label::new(Some(&initial_pending.to_string()));
    int_badge.add_css_class("setup-badge");
    int_badge.set_visible(initial_pending > 0);
    int_btn_inner.append(&int_btn_lbl);
    int_btn_inner.append(&int_badge);
    tab_int_btn.set_child(Some(&int_btn_inner));
    tab_int_btn.set_visible(has_steps);

    tabs_bar.append(&tab_displays_btn);
    tabs_bar.append(&tab_interface_btn);
    tabs_bar.append(&tab_int_btn);
    header.append(&tabs_bar);
    shell.append(&header);

    // Footer status + action buttons
    let footer = Box::new(Orientation::Horizontal, 10);
    footer.add_css_class("setup-footer");

    let status_lbl = Label::new(Some(tr(lang, "Ready", "Готово к настройке")));
    status_lbl.add_css_class("status-msg");
    status_lbl.set_xalign(0.0);
    status_lbl.set_hexpand(true);
    status_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    footer.append(&status_lbl);

    let status_cb = StatusCallback::new(status_lbl);

    {
        let status_cb_upd = status_cb.clone();
        update_btn.connect_clicked(move |_| {
            match std::process::Command::new("kitty")
                .args([
                    "--title",
                    "Inerium Update",
                    "-e",
                    "sh",
                    "-c",
                    "inerium update || { echo; read -r _; }",
                ])
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                Err(e) => {
                    status_cb_upd.error(&match lang {
                        Lang::En => format!("Failed to launch kitty for update: {e}"),
                        Lang::Ru => format!("Не удалось запустить kitty для обновления: {e}"),
                    });
                }
            }
        });
    }

    // Content Stack
    let stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .transition_duration(140)
        .vexpand(true)
        .hexpand(true)
        .build();

    let (displays_page, save_displays) = displays::build_displays_tab(win.clone(), paths.clone(), status_cb.clone(), lang);
    let (interface_page, save_interface) = interface::build_interface_tab(win.clone(), paths.clone(), status_cb.clone(), lang);

    let active_vte_step: Rc<RefCell<Option<FirstLoginStep>>> = Rc::new(RefCell::new(None));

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
    let (integrations_page, update_steps_cb) = integrations::build_integrations_tab(
        paths.clone(),
        initial_steps,
        active_vte_step.clone(),
        status_cb.clone(),
        lang,
        {
            let int_badge = int_badge.clone();
            move |pending| {
                int_badge.set_text(&pending.to_string());
                int_badge.set_visible(pending > 0);
            }
        },
    );

    // Evaluate first-login step statuses asynchronously without blocking UI startup
    if has_steps {
        let paths_bg = paths.clone();
        let tab_int_btn_c = tab_int_btn.clone();
        let update_steps_c = update_steps_cb.clone();
        glib::MainContext::default().spawn_local(async move {
            let evaluated = gio::spawn_blocking(move || evaluate_steps(&paths_bg))
                .await
                .unwrap_or_default();
            tab_int_btn_c.set_visible(!evaluated.is_empty());
            update_steps_c(evaluated);
        });
    }

    stack.add_named(&displays_page, Some("displays"));
    stack.add_named(&interface_page, Some("interface"));
    stack.add_named(&integrations_page, Some("integrations"));
    shell.append(&stack);

    let tab_buttons: Rc<RefCell<Vec<(&'static str, Button)>>> = Rc::new(RefCell::new(vec![
        ("displays", tab_displays_btn.clone()),
        ("interface", tab_interface_btn.clone()),
        ("integrations", tab_int_btn.clone()),
    ]));

    let select_tab = {
        let stack = stack.clone();
        let tab_buttons = tab_buttons.clone();
        let active_tab = active_tab.clone();
        Rc::new(move |name: &str| {
            *active_tab.borrow_mut() = name.to_string();
            stack.set_visible_child_name(name);
            for (n, b) in tab_buttons.borrow().iter() {
                if *n == name {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
        })
    };

    for (name, btn) in tab_buttons.borrow().iter() {
        let select_tab = select_tab.clone();
        let name = *name;
        btn.connect_clicked(move |_| select_tab(name));
    }

    let current_tab = active_tab.borrow().clone();
    if current_tab == "integrations" && has_steps {
        select_tab("integrations");
    } else if current_tab == "interface" {
        select_tab("interface");
    } else {
        select_tab("displays");
    }

    // Unified Save & Apply Action Button
    let save_all_btn = Button::with_label(tr(lang, "󰄬 Save & Apply", "󰄬 Сохранить и применить"));
    save_all_btn.add_css_class("btn-primary");
    {
        let save_displays = save_displays.clone();
        let save_interface = save_interface.clone();
        let status_cb = status_cb.clone();
        save_all_btn.connect_clicked(move |_| {
            if let Err(e) = save_displays() {
                status_cb.error(&e);
                return;
            }
            if let Err(e) = save_interface() {
                status_cb.error(&e);
                return;
            }
            status_cb.ok(tr(
                lang,
                "All settings saved and applied",
                "Все настройки успешно сохранены и применены",
            ));
        });
    }

    // Footer buttons
    if autostart_mode {
        let later_btn = Button::with_label(tr(lang, "Setup Later", "Настроить позже"));
        later_btn.add_css_class("btn-secondary");
        let win_c = win.clone();
        later_btn.connect_clicked(move |_| {
            win_c.close();
        });
        footer.append(&later_btn);
        footer.append(&save_all_btn);

        let finish_btn = Button::with_label(tr(lang, "Finish Setup", "Завершить настройку"));
        finish_btn.add_css_class("btn-secondary");
        let win_c = win.clone();
        let paths_c = paths.clone();
        let save_displays = save_displays.clone();
        let save_interface = save_interface.clone();
        let status_cb = status_cb.clone();
        finish_btn.connect_clicked(move |_| {
            if let Err(e) = save_displays() {
                status_cb.error(&e);
                return;
            }
            if let Err(e) = save_interface() {
                status_cb.error(&e);
                return;
            }
            if !paths_c.locale_conf_path().exists() {
                let _ = apply_system_language(&paths_c, lang);
            }
            if let Err(e) = mark_setup_done(&paths_c) {
                status_cb.error(&e);
                return;
            }
            win_c.close();
        });
        footer.append(&finish_btn);
    } else {
        let close_btn = Button::with_label(tr(lang, "Close", "Закрыть"));
        close_btn.add_css_class("btn-secondary");
        let win_c = win.clone();
        close_btn.connect_clicked(move |_| {
            win_c.close();
        });
        footer.append(&close_btn);
        footer.append(&save_all_btn);
    }

    shell.append(&footer);
    (shell, status_cb)
}
