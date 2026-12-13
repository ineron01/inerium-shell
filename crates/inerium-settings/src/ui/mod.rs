pub mod color_picker;
pub mod displays;
pub mod integrations;
pub mod interface;
pub mod keybinds_card;
pub mod notifications_card;
pub mod panel_dialogs;
pub mod panel_tab;
pub mod power;
pub mod system_tab;

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box, Button, Label, Orientation, PolicyType,
    ScrolledWindow, Stack, StackTransitionType, glib,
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

pub type TabSelectCb = Rc<dyn Fn(&str)>;
pub type TabSelectSlot = Rc<RefCell<Option<TabSelectCb>>>;

fn compute_scroll_delta(dy: f64, is_surface: bool, step_inc: f64) -> f64 {
    if is_surface {
        dy
    } else {
        dy * step_inc.max(48.0)
    }
}

/// Prevents unfocused `gtk4::Scale` widgets from changing value on wheel scroll,
/// forwarding vertical scroll events to the nearest scrollable ancestor instead.
/// Holding Ctrl or focusing the scale allows normal slider scrolling.
pub fn guard_scale_scroll(scale: &gtk4::Scale) {
    let scroll_ctrl = gtk4::EventControllerScroll::builder()
        .flags(gtk4::EventControllerScrollFlags::VERTICAL)
        .propagation_phase(gtk4::PropagationPhase::Capture)
        .build();
    let scale_weak = scale.downgrade();
    scroll_ctrl.connect_scroll(move |ctrl, _dx, dy| {
        let Some(scale) = scale_weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let ctrl_held = ctrl
            .current_event_state()
            .contains(gdk4::ModifierType::CONTROL_MASK);
        if scale.has_focus() || ctrl_held {
            return glib::Propagation::Proceed;
        }
        let mut cur: Option<gtk4::Widget> = scale.parent();
        while let Some(widget) = cur {
            if let Some(scrolled) = widget.downcast_ref::<ScrolledWindow>() {
                let vadj = scrolled.vadjustment();
                if vadj.upper() > vadj.page_size() {
                    let is_surface = ctrl.unit() == gdk4::ScrollUnit::Surface;
                    let delta = compute_scroll_delta(dy, is_surface, vadj.step_increment());
                    let max_val = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                    vadj.set_value((vadj.value() + delta).clamp(vadj.lower(), max_val));
                    return glib::Propagation::Stop;
                }
            }
            cur = widget.parent();
        }
        glib::Propagation::Stop
    });
    scale.add_controller(scroll_ctrl);
}

pub fn normalize_tab_name(raw: &str) -> &'static str {
    match raw {
        "displays" => "displays",
        "appearance" | "interface" => "appearance",
        "panel" | "bar" => "panel",
        "input" | "keybinds" => "input",
        "power" | "hardware" => "power",
        "modules" | "integrations" => "modules",
        "system" => "system",
        _ => "displays",
    }
}

pub fn build_main_window(
    app: &Application,
    paths: SetupPaths,
    autostart_mode: bool,
    initial_tab: Option<String>,
) -> (ApplicationWindow, TabSelectCb) {
    let lang = Lang::get();
    let win = ApplicationWindow::builder()
        .application(app)
        .title(tr(lang, "Inerium Settings", "Настройки Inerium"))
        .default_width(880)
        .default_height(580)
        .resizable(true)
        .build();
    win.add_css_class("setup-window");
    displays::clamp_window_to_screen(&win);

    let tab_name = initial_tab
        .as_deref()
        .map(normalize_tab_name)
        .unwrap_or("displays");
    let initial_tab = Rc::new(RefCell::new(tab_name.to_string()));

    let current_select_tab: TabSelectSlot = Rc::new(RefCell::new(None));
    let rebuild: RebuildCb = Rc::new(RefCell::new(None));
    let rebuild_weak: RebuildWeakCb = Rc::downgrade(&rebuild);
    let win_weak = win.downgrade();
    let rebuild_fn: RebuildFn = {
        let paths = paths.clone();
        let active_tab = initial_tab.clone();
        let rebuild_ref = rebuild_weak;
        let current_select_tab_ref = current_select_tab.clone();
        Rc::new(move |new_lang: Lang, init_status: InitialStatus| {
            let Some(win) = win_weak.upgrade() else {
                return;
            };
            win.set_title(Some(tr(new_lang, "Inerium Settings", "Настройки Inerium")));
            let (shell, status_cb, select_tab) = build_shell(
                &win,
                &paths,
                autostart_mode,
                active_tab.clone(),
                new_lang,
                rebuild_ref.clone(),
            );
            *current_select_tab_ref.borrow_mut() = Some(select_tab);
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
    let select_tab_cleanup = current_select_tab.clone();
    win.connect_destroy(move |_| {
        *rebuild_cleanup.borrow_mut() = None;
        *select_tab_cleanup.borrow_mut() = None;
    });

    let select_tab_outer: TabSelectCb = Rc::new(move |raw_tab: &str| {
        let normalized = normalize_tab_name(raw_tab);
        if let Some(cb) = current_select_tab.borrow().as_ref() {
            cb(normalized);
        }
    });

    (win, select_tab_outer)
}

type InitialStatus = Option<Result<Option<String>, String>>;
type RebuildFn = Rc<dyn Fn(Lang, InitialStatus)>;
type RebuildCb = Rc<RefCell<Option<RebuildFn>>>;
pub(crate) type RebuildWeakCb = Weak<RefCell<Option<RebuildFn>>>;

fn make_sidebar_btn(text: &str) -> Button {
    let btn = Button::new();
    btn.add_css_class("sidebar-btn");
    btn.set_tooltip_text(Some(text));
    let lbl = Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    btn.set_child(Some(&lbl));
    btn
}

fn build_shell(
    win: &ApplicationWindow,
    paths: &SetupPaths,
    autostart_mode: bool,
    active_tab: Rc<RefCell<String>>,
    lang: Lang,
    rebuild_ref: RebuildWeakCb,
) -> (Box, StatusCallback, TabSelectCb) {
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
    let title = Label::new(Some(tr(lang, "Inerium Settings", "Настройки Inerium")));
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
            "Displays, appearance, panel, input, power, modules & system",
            "Мониторы, оформление, панель, ввод, питание, модули и система",
        )
    };
    let subtitle = Label::new(Some(subtitle_text));
    subtitle.add_css_class("setup-subtitle");
    subtitle.set_xalign(0.0);
    subtitle.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    subtitle.set_tooltip_text(Some(subtitle_text));
    title_box.append(&subtitle);
    header.append(&title_box);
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

    // Body: Left Sidebar + Right Content Stack
    let body = Box::new(Orientation::Horizontal, 14);
    body.set_vexpand(true);
    body.set_hexpand(true);

    let sidebar = Box::new(Orientation::Vertical, 4);
    sidebar.add_css_class("setup-sidebar");
    sidebar.set_width_request(152);
    sidebar.set_vexpand(true);
    sidebar.set_hexpand(false);

    let tab_displays_btn = make_sidebar_btn(tr(lang, "󰍹  Displays", "󰍹  Мониторы"));
    let tab_appearance_btn = make_sidebar_btn(tr(lang, "󰸉  Appearance", "󰸉  Оформление"));
    let tab_panel_btn = make_sidebar_btn(tr(lang, "󰕮  Panel", "󰕮  Панель"));
    let tab_input_btn = make_sidebar_btn(tr(lang, "󰌌  Input & Keybinds", "󰌌  Ввод и хоткеи"));
    let tab_power_btn = make_sidebar_btn(tr(lang, "󰁹  Power & Hardware", "󰁹  Питание и железо"));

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

    let mod_label_text = tr(lang, "󰌆  Modules", "󰌆  Модули");
    let tab_modules_btn = Button::new();
    tab_modules_btn.add_css_class("sidebar-btn");
    tab_modules_btn.set_tooltip_text(Some(mod_label_text));
    let mod_btn_inner = Box::new(Orientation::Horizontal, 6);
    let mod_btn_lbl = Label::new(Some(mod_label_text));
    mod_btn_lbl.set_xalign(0.0);
    mod_btn_lbl.set_hexpand(true);
    mod_btn_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let int_badge = Label::new(Some(&initial_pending.to_string()));
    int_badge.add_css_class("setup-badge");
    int_badge.set_visible(initial_pending > 0);
    mod_btn_inner.append(&mod_btn_lbl);
    mod_btn_inner.append(&int_badge);
    tab_modules_btn.set_child(Some(&mod_btn_inner));

    let tab_system_btn = make_sidebar_btn(tr(lang, "󰒓  System", "󰒓  Система"));

    for b in [
        &tab_displays_btn,
        &tab_appearance_btn,
        &tab_panel_btn,
        &tab_input_btn,
        &tab_power_btn,
        &tab_modules_btn,
        &tab_system_btn,
    ] {
        sidebar.append(b);
    }
    let sidebar_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(false)
        .propagate_natural_width(true)
        .build();
    sidebar_scroll.set_child(Some(&sidebar));
    body.append(&sidebar_scroll);

    // Content Stack
    let stack = Stack::builder()
        .transition_type(StackTransitionType::Crossfade)
        .transition_duration(140)
        .hhomogeneous(false)
        .vhomogeneous(false)
        .vexpand(true)
        .hexpand(true)
        .build();

    let (displays_page, save_displays) =
        displays::build_displays_tab(win.clone(), paths.clone(), status_cb.clone(), lang);
    let appearance_page =
        interface::build_appearance_tab(win.clone(), status_cb.clone(), lang);
    let panel_page = panel_tab::build_panel_tab(status_cb.clone(), lang);

    let input_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();
    let input_root = Box::new(Orientation::Vertical, 12);
    input_root.set_margin_end(4);
    let (input_card, save_input) =
        interface::input_overrides::build_input_overrides_card(paths, &status_cb, lang);
    input_root.append(&input_card);
    let keybinds_card = keybinds_card::build_keybinds_card(paths, &status_cb, lang);
    input_root.append(&keybinds_card);
    input_scroll.set_child(Some(&input_root));

    let (power_page, save_power) =
        power::build_power_tab(paths.clone(), status_cb.clone(), lang);

    let active_vte_step: Rc<RefCell<Option<FirstLoginStep>>> = Rc::new(RefCell::new(None));
    let (modules_page, update_steps_cb) = integrations::build_integrations_tab(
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
        let update_steps_c = update_steps_cb.clone();
        glib::MainContext::default().spawn_local(async move {
            let evaluated = gio::spawn_blocking(move || evaluate_steps(&paths_bg))
                .await
                .unwrap_or_default();
            update_steps_c(evaluated);
        });
    }

    let system_page = system_tab::build_system_tab(
        win.clone(),
        paths.clone(),
        status_cb.clone(),
        lang,
        active_vte_step,
        rebuild_ref,
    );

    stack.add_named(&displays_page, Some("displays"));
    stack.add_named(&appearance_page, Some("appearance"));
    stack.add_named(&panel_page, Some("panel"));
    stack.add_named(&input_scroll, Some("input"));
    stack.add_named(&power_page, Some("power"));
    stack.add_named(&modules_page, Some("modules"));
    stack.add_named(&system_page, Some("system"));
    body.append(&stack);
    shell.append(&body);

    let tab_buttons: Rc<RefCell<Vec<(&'static str, Button)>>> = Rc::new(RefCell::new(vec![
        ("displays", tab_displays_btn),
        ("appearance", tab_appearance_btn),
        ("panel", tab_panel_btn),
        ("input", tab_input_btn),
        ("power", tab_power_btn),
        ("modules", tab_modules_btn),
        ("system", tab_system_btn),
    ]));

    let select_tab = {
        let stack = stack.clone();
        let tab_buttons = tab_buttons.clone();
        let active_tab = active_tab.clone();
        Rc::new(move |name: &str| {
            let normalized = normalize_tab_name(name);
            *active_tab.borrow_mut() = normalized.to_string();
            stack.set_visible_child_name(normalized);
            for (n, b) in tab_buttons.borrow().iter() {
                if *n == normalized {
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
    select_tab(&current_tab);

    // Footer buttons
    if autostart_mode {
        let later_btn = Button::with_label(tr(lang, "Setup Later", "Настроить позже"));
        later_btn.add_css_class("btn-secondary");
        let win_c = win.clone();
        later_btn.connect_clicked(move |_| {
            win_c.close();
        });
        footer.append(&later_btn);

        let finish_btn = Button::with_label(tr(lang, "Finish Setup", "Завершить настройку"));
        finish_btn.add_css_class("btn-primary");
        let win_c = win.clone();
        let paths_c = paths.clone();
        let status_cb = status_cb.clone();
        finish_btn.connect_clicked(move |_| {
            if let Err(e) = save_displays() {
                status_cb.error(&e);
                return;
            }
            if let Err(e) = save_input() {
                status_cb.error(&e);
                return;
            }
            if let Err(e) = save_power() {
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
    }

    shell.append(&footer);
    (shell, status_cb, select_tab)
}

#[cfg(test)]
mod tests {
    use super::compute_scroll_delta;

    #[test]
    fn compute_scroll_delta_surface_and_discrete() {
        assert!((compute_scroll_delta(12.5, true, 16.0) - 12.5).abs() < f64::EPSILON);
        assert!((compute_scroll_delta(-7.0, true, 64.0) - (-7.0)).abs() < f64::EPSILON);
        assert!((compute_scroll_delta(1.0, false, 16.0) - 48.0).abs() < f64::EPSILON);
        assert!((compute_scroll_delta(-2.0, false, 32.0) - (-96.0)).abs() < f64::EPSILON);
        assert!((compute_scroll_delta(1.5, false, 64.0) - 96.0).abs() < f64::EPSILON);
    }
}
