mod config;
mod greetd;
mod selector;
mod sessions;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use gdk4::prelude::*;
use gtk4::prelude::*;
use gtk4::{glib, pango};
use inerium_i18n::tr;

use config::{load_config, load_state, save_state, Config, State, DEFAULT_CONFIG_PATH, DEFAULT_STATE_PATH, DEMO_STATE_PATH};
use selector::SessionSelector;
use sessions::{read_sessions_filtered, Session};

const CSS: &str = r#"
* { font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace; color: #c5c9c5; }
window {
    background-color: #1a1918;
    background-image: radial-gradient(ellipse at center, #262423 0%, #161515 100%);
}

.clock { font-family: "JetBrainsMono Nerd Font", monospace; font-size: 76px; font-weight: 800; color: #e6e2cc; }
.date  { font-size: 15px; font-weight: 700; color: #c4b28a; }

.card {
    background-color: rgba(24, 22, 22, 0.92);
    border: 1px solid rgba(197, 201, 197, 0.10);
    border-radius: 22px;
    padding: 24px;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.55);
}
.user { font-size: 15px; font-weight: 700; color: #e6e2cc; }
.user-sub { font-size: 12px; color: #737c73; }
.avatar {
    min-width: 48px; min-height: 48px; border-radius: 14px;
    background-color: rgba(135, 169, 135, 0.18); color: #87a987; font-size: 22px;
}

entry.password,
.password-input,
passwordentry {
    min-height: 48px; padding: 0 16px; border-radius: 12px;
    background-color: #221f1f; background-image: none; color: #e6e2cc; font-size: 14px;
    border: 1px solid rgba(197, 201, 197, 0.12); box-shadow: none; outline: none;
}
entry.password text,
.password-input text {
    color: #e6e2cc;
    background-color: transparent;
    background-image: none;
}
entry.password:focus-within,
.password-input:focus-within { border-color: rgba(135, 169, 135, 0.65); }
entry.password.error,
.password-input.error { border-color: rgba(196, 116, 110, 0.85); }
entry.password placeholder,
entry.password text placeholder,
.password-input placeholder { color: #737c73; }
entry.password image,
.password-input image { color: #737c73; }
entry.password image:hover,
.password-input image:hover { color: #e6e2cc; }

.session-btn {
    min-height: 42px; padding: 0 14px; border-radius: 12px;
    background-color: #221f1f; background-image: none; box-shadow: none;
    border: 1px solid rgba(197, 201, 197, 0.08);
}
.session-btn:hover { border-color: rgba(197, 201, 197, 0.22); }
.session-btn .arrow { color: #737c73; font-size: 14px; }

.session-menu {
    background-color: rgba(20, 18, 18, 0.98);
    border: 1px solid rgba(197, 201, 197, 0.10);
    border-radius: 12px; padding: 4px;
    margin-top: 4px;
}
.session-item {
    min-height: 38px; padding: 0 12px; border-radius: 8px;
    background: transparent; border: none; box-shadow: none;
}
.session-item label { color: #c5c9c5; font-size: 13.5px; }
.session-item .check { color: #87a987; font-size: 14px; font-weight: bold; }
.session-item:hover {
    background-color: rgba(135, 169, 135, 0.14);
}
.session-item:hover label { color: #e6e2cc; }
.session-item.selected {
    background-color: rgba(135, 169, 135, 0.20);
}
.session-item.selected label {
    color: #87a987;
    font-weight: 700;
}

.go {
    min-width: 48px; min-height: 48px; padding: 0; border-radius: 12px;
    background-color: #87a987; background-image: none; border: none; box-shadow: none;
    color: #181616; font-size: 20px;
}
.go label { color: #181616; }
.go:hover { background-color: #98ba98; }
.go:disabled { opacity: 0.6; }

.label { font-size: 10.5px; font-weight: 700; color: #737c73; letter-spacing: 1px; }
.status { font-size: 11.5px; color: #737c73; }
.status.error { color: #c4746e; }
.status.warn { color: #c4b28a; }

.end {
    min-height: 34px; padding: 0 14px; border-radius: 12px; box-shadow: none; background-image: none;
    background-color: rgba(24, 22, 22, 0.85);
    border: 1px solid rgba(196, 116, 110, 0.35);
    font-size: 12px; font-weight: 600;
}
.end label { color: #c4746e; }
.end:hover { background-color: #c4746e; }
.end:hover label { color: #181616; }
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusKind {
    Normal,
    Warn,
    Error,
}

thread_local! {
    static GLOBAL_STATE: RefCell<Option<Rc<RefCell<GreeterState>>>> = const { RefCell::new(None) };
    static GLOBAL_APP: RefCell<Option<gtk4::Application>> = const { RefCell::new(None) };
}

struct GreeterState {
    demo: bool,
    _cfg: Config,
    _state: State,
    state_path: &'static str,
    user: String,
    sessions: Vec<Session>,
    busy: bool,
    has_error: bool,
    syncing_pw: bool,
    syncing_sess: bool,

    pws: Vec<gtk4::PasswordEntry>,
    gos: Vec<gtk4::Button>,
    sesses: Vec<SessionSelector>,
    statuses: Vec<gtk4::Label>,
    clocks: Vec<gtk4::Label>,
    dates: Vec<gtk4::Label>,
}

impl GreeterState {
    fn set_status(&self, text: &str, kind: StatusKind) {
        for st in &self.statuses {
            st.set_label(text);
            st.set_visible(!text.is_empty());
            st.remove_css_class("error");
            st.remove_css_class("warn");
            match kind {
                StatusKind::Error => st.add_css_class("error"),
                StatusKind::Warn => st.add_css_class("warn"),
                StatusKind::Normal => {}
            }
        }
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        for pw in &self.pws {
            pw.set_sensitive(!busy);
        }
        for go in &self.gos {
            go.set_sensitive(!busy);
        }
        for s in &self.sesses {
            s.set_sensitive(!busy);
        }
    }

    fn get_password(&self) -> String {
        for pw in &self.pws {
            let t = pw.text().to_string();
            if !t.is_empty() {
                return t;
            }
        }
        String::new()
    }

    fn focus_pw(&self) {
        for pw in &self.pws {
            if pw.has_focus() {
                return;
            }
        }
        if let Some(first) = self.pws.first() {
            first.grab_focus();
        }
    }

    fn update_caps(&self) {
        if self.busy || self.has_error {
            return;
        }

        let is_caps = check_caps_lock();
        if is_caps {
            self.set_status(tr("󰘲  Caps Lock is ON", "󰘲  Включён Caps Lock"), StatusKind::Warn);
        } else {
            self.set_status("", StatusKind::Normal);
        }
    }
}

fn check_caps_lock() -> bool {
    if let Some(display) = gdk4::Display::default()
        && let Some(seat) = display.default_seat()
        && let Some(kb) = seat.keyboard()
    {
        return kb.is_caps_locked();
    }
    false
}

fn format_datetime() -> (String, String) {
    let now = glib::DateTime::now_local().unwrap_or_else(|_| glib::DateTime::from_unix_local(0).unwrap());
    let time_str = format!("{:02}:{:02}", now.hour(), now.minute());

    let day_idx = match now.day_of_week() {
        1 => 0, // Monday
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6, // Sunday
        _ => 0,
    };
    let month_idx = (now.month() - 1).clamp(0, 11) as usize;

    const DAYS_RU: [&str; 7] = ["Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота", "Воскресенье"];
    const DAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

    const MONTHS_RU: [&str; 12] = [
        "января", "февраля", "марта", "апреля", "мая", "июня",
        "июля", "августа", "сентября", "октября", "ноября", "декабря"
    ];
    const MONTHS_EN: [&str; 12] = [
        "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December"
    ];

    let date_str = match inerium_i18n::Lang::get() {
        inerium_i18n::Lang::Ru => format!("{}, {} {}", DAYS_RU[day_idx], now.day_of_month(), MONTHS_RU[month_idx]),
        inerium_i18n::Lang::En => format!("{}, {} {}", DAYS_EN[day_idx], MONTHS_EN[month_idx], now.day_of_month()),
    };
    (time_str, date_str)
}

fn system_action(cmd: &[&str], demo: bool) {
    if demo {
        println!("DEMO system action: {:?}", cmd);
        return;
    }
    if let Some((first, rest)) = cmd.split_first() {
        let _ = Command::new(first).args(rest).spawn();
    }
}

/// Selects the freshest non-empty CSS file from `primary_candidates` by modification time
/// (breaking ties in list order), falling back to the first non-empty file in `fallback_candidates`.
fn pick_freshest_css_path(
    primary_candidates: &[&Path],
    fallback_candidates: &[&Path],
) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for path in primary_candidates {
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let replace = match &best {
            None => true,
            Some((best_mtime, _)) => mtime > *best_mtime,
        };
        if replace {
            best = Some((mtime, (*path).to_path_buf()));
        }
    }
    if let Some((_, path)) = best {
        return Some(path);
    }
    for path in fallback_candidates {
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        if let Ok(content) = fs::read_to_string(path)
            && !content.trim().is_empty()
        {
            return Some((*path).to_path_buf());
        }
    }
    None
}

fn load_theme_css() -> String {
    let primary_candidates = [
        Path::new("/var/cache/inerium/greeter-theme.css"),
        Path::new("/var/tmp/inerium/greeter-theme.css"),
    ];
    let fallback_candidates = [Path::new("/etc/greetd/inerium-greeter.css")];
    if let Some(path) = pick_freshest_css_path(&primary_candidates, &fallback_candidates)
        && let Ok(content) = fs::read_to_string(path)
    {
        let trimmed = content.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    CSS.to_string()
}

fn resolve_background_path(configured: &str) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    let p = Path::new(trimmed);
    if p.is_file() {
        return Some(p.to_path_buf());
    }
    None
}

fn build_ui(app: &gtk4::Application, demo: bool) {
    // 1. Применяем глобальный CSS (с подтягиванием темы)
    let provider = gtk4::CssProvider::new();
    let parse_error: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let err_slot = Rc::clone(&parse_error);
    provider.connect_parsing_error(move |_, section, err| {
        let mut slot = err_slot.borrow_mut();
        if slot.is_none() {
            let loc = section.start_location();
            *slot = Some(format!(
                "greeter-theme.css:{}:{}: {}",
                loc.lines() + 1,
                loc.line_chars() + 1,
                err.message()
            ));
        }
    });
    let theme_css = load_theme_css();
    provider.load_from_data(&theme_css);
    if let Some(disp) = gdk4::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &disp,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let parse_err = parse_error.borrow_mut().take();
    let is_dark = if let Some(err) = parse_err {
        eprintln!("[inerium-greeter] CSS parse error ({err}), falling back to built-in theme");
        provider.load_from_data(CSS);
        true
    } else {
        !theme_css.contains("variant: light")
    };
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(is_dark);
    }

    let cfg = load_config(DEFAULT_CONFIG_PATH);
    let state_path = if demo { DEMO_STATE_PATH } else { DEFAULT_STATE_PATH };
    let saved_state = load_state(state_path);
    let user = saved_state.user.clone().unwrap_or_else(|| cfg.user.clone());
    let sessions = read_sessions_filtered(&cfg.hide_sessions, &cfg.default_session);

    let win = gtk4::ApplicationWindow::new(app);
    win.set_title(Some("inerium-greeter"));

    let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    win.set_child(Some(&root));

    // Обнаружение и сортировка мониторов
    let display = gdk4::Display::default().expect("Wayland display must be available");
    let gdk_mons = display.monitors();
    let n_mons = gdk_mons.n_items();
    let mut monitors = Vec::new();
    for i in 0..n_mons {
        if let Some(m) = gdk_mons.item(i).and_downcast::<gdk4::Monitor>() {
            monitors.push(m);
        }
    }
    monitors.sort_by_key(|m| m.geometry().x());

    let multi = monitors.len() > 1;
    let session_names: Vec<String> = sessions.iter().map(|s| s.name.clone()).collect();

    let initial_session_idx = sessions::resolve_initial_session_index(
        &session_names,
        saved_state.session.as_deref(),
        &cfg.default_session,
    );

    let state = Rc::new(RefCell::new(GreeterState {
        demo,
        _cfg: cfg.clone(),
        _state: saved_state,
        state_path,
        user: user.clone(),
        sessions: sessions.clone(),
        busy: false,
        has_error: false,
        syncing_pw: false,
        syncing_sess: false,
        pws: Vec::new(),
        gos: Vec::new(),
        sesses: Vec::new(),
        statuses: Vec::new(),
        clocks: Vec::new(),
        dates: Vec::new(),
    }));

    let num_panels = if monitors.is_empty() { 1 } else { monitors.len() };
    let resolved_bg = resolve_background_path(&cfg.background);

    for i in 0..num_panels {
        let overlay = gtk4::Overlay::new();
        if multi {
            if let Some(m) = monitors.get(i) {
                let geom = m.geometry();
                overlay.set_size_request(geom.width(), -1);
                overlay.set_hexpand(false);
            } else {
                overlay.set_hexpand(true);
            }
        } else {
            overlay.set_hexpand(true);
        }
        overlay.set_vexpand(true);

        // Фоновое изображение (или мягкий процедурный fallback окна)
        if let Some(ref bg_path) = resolved_bg {
            let bg = gtk4::Picture::for_filename(bg_path);
            bg.set_content_fit(gtk4::ContentFit::Cover);
            bg.set_can_shrink(true);
            overlay.set_child(Some(&bg));
        } else {
            overlay.set_child(None::<&gtk4::Widget>);
        }

        // Центральный блок
        let center = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        center.set_halign(gtk4::Align::Center);
        center.set_valign(gtk4::Align::Center);
        overlay.add_overlay(&center);

        let clock = gtk4::Label::new(None);
        clock.add_css_class("clock");

        let date = gtk4::Label::new(None);
        date.add_css_class("date");
        date.set_margin_bottom(28);

        center.append(&clock);
        center.append(&date);
        state.borrow_mut().clocks.push(clock);
        state.borrow_mut().dates.push(date);

        // Карточка авторизации
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        card.add_css_class("card");
        card.set_size_request(420, -1);
        center.append(&card);

        // Верх: Аватарка + Имя пользователя
        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
        let avatar = gtk4::Label::new(Some("󰀉"));
        avatar.add_css_class("avatar");
        top.append(&avatar);

        let names_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        names_box.set_valign(gtk4::Align::Center);
        let user_lbl = gtk4::Label::new(Some(&user));
        user_lbl.add_css_class("user");
        user_lbl.set_xalign(0.0);
        let sub_lbl = gtk4::Label::new(Some(tr("Authorization", "Авторизация")));
        sub_lbl.add_css_class("user-sub");
        sub_lbl.set_xalign(0.0);
        names_box.append(&user_lbl);
        names_box.append(&sub_lbl);
        top.append(&names_box);
        card.append(&top);

        // Поле пароля + кнопка входа
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let pw = gtk4::PasswordEntry::new();
        pw.add_css_class("password-input");
        pw.set_show_peek_icon(true);
        pw.set_hexpand(true);
        pw.set_placeholder_text(Some(tr("Password", "Пароль")));
        row.append(&pw);

        let go = gtk4::Button::with_label("󰁔");
        go.add_css_class("go");
        go.set_tooltip_text(Some(tr("Sign in (Enter)", "Войти (Enter)")));
        row.append(&go);
        card.append(&row);

        // Синхронизация ввода пароля между мониторами
        let state_for_pw = state.clone();
        let pw_clone = pw.clone();
        pw.connect_changed(move |_| {
            let Ok(mut s) = state_for_pw.try_borrow_mut() else {
                return;
            };
            if s.syncing_pw {
                return;
            }
            s.syncing_pw = true;
            let text = pw_clone.text().to_string();
            let others: Vec<_> = s.pws.iter().filter(|o| *o != &pw_clone).cloned().collect();
            drop(s);

            for other in others {
                if other.text().as_str() != text {
                    other.set_text(&text);
                }
            }

            if let Ok(mut s) = state_for_pw.try_borrow_mut() {
                s.syncing_pw = false;
            }
        });

        // Нажатие Enter или кнопки "Войти"
        let state_for_login = state.clone();
        pw.connect_activate(move |_| {
            trigger_login(state_for_login.clone());
        });

        let state_for_go = state.clone();
        go.connect_clicked(move |_| {
            trigger_login(state_for_go.clone());
        });

        state.borrow_mut().pws.push(pw);
        state.borrow_mut().gos.push(go);

        // Сессия
        let sess_lbl = gtk4::Label::new(Some(tr("SESSION", "СЕССИЯ")));
        sess_lbl.add_css_class("label");
        sess_lbl.set_xalign(0.0);
        card.append(&sess_lbl);

        let state_for_sess = state.clone();
        let sess_idx = i;
        let selector = SessionSelector::new(
            session_names.clone(),
            initial_session_idx,
            move |idx| {
                if state_for_sess.borrow().syncing_sess {
                    return;
                }
                state_for_sess.borrow_mut().syncing_sess = true;
                for (other_i, other_sel) in state_for_sess.borrow().sesses.iter().enumerate() {
                    if other_i != sess_idx {
                        other_sel.set_selected(idx);
                    }
                }
                state_for_sess.borrow_mut().syncing_sess = false;
            },
        );
        card.append(selector.widget());
        state.borrow_mut().sesses.push(selector);

        // Статус
        let status = gtk4::Label::new(None);
        status.add_css_class("status");
        status.set_xalign(0.0);
        status.set_wrap(true);
        status.set_ellipsize(pango::EllipsizeMode::End);
        status.set_visible(false);
        card.append(&status);
        state.borrow_mut().statuses.push(status);

        // Кнопки выключения / перезагрузки внизу
        let bottom = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        bottom.set_halign(gtk4::Align::Center);
        bottom.set_valign(gtk4::Align::End);
        bottom.set_margin_bottom(28);

        let btn_reboot = gtk4::Button::with_label(&format!("󰜉  {}", tr("Restart", "Перезагрузка")));
        btn_reboot.add_css_class("end");
        btn_reboot.connect_clicked(move |_| {
            system_action(&["systemctl", "reboot"], demo);
        });

        let btn_poweroff = gtk4::Button::with_label(&format!("󰐥  {}", tr("Shut Down", "Выключение")));
        btn_poweroff.add_css_class("end");
        btn_poweroff.connect_clicked(move |_| {
            system_action(&["systemctl", "poweroff"], demo);
        });

        bottom.append(&btn_reboot);
        bottom.append(&btn_poweroff);
        overlay.add_overlay(&bottom);

        root.append(&overlay);
    }

    // Клавиатурный контроллер для авто-фокуса и отслеживания Caps Lock
    let key_ctrl = gtk4::EventControllerKey::new();
    let state_for_keys = state.clone();
    key_ctrl.connect_key_pressed(move |_, _, _, _| {
        state_for_keys.borrow().focus_pw();
        let st = state_for_keys.clone();
        glib::idle_add_local_once(move || {
            st.borrow().update_caps();
        });
        glib::Propagation::Proceed
    });

    let state_for_release = state.clone();
    key_ctrl.connect_key_released(move |_, _, _, _| {
        state_for_release.borrow().update_caps();
    });
    win.add_controller(key_ctrl);

    // Первоначальное обновление часов и таймер 1с
    update_time(&state);
    let state_for_tick = state.clone();
    glib::timeout_add_seconds_local(1, move || {
        update_time(&state_for_tick);
        glib::ControlFlow::Continue
    });

    win.fullscreen();
    win.present();
    state.borrow().focus_pw();

    GLOBAL_STATE.with(|gs| *gs.borrow_mut() = Some(state.clone()));
    GLOBAL_APP.with(|ga| *ga.borrow_mut() = Some(app.clone()));

    // Первоначальная проверка Caps Lock
    let state_for_init_caps = state.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
        state_for_init_caps.borrow().update_caps();
    });
}

fn update_time(state: &Rc<RefCell<GreeterState>>) {
    let (time_str, date_str) = format_datetime();
    let st = state.borrow();
    for c in &st.clocks {
        c.set_label(&time_str);
    }
    for d in &st.dates {
        d.set_label(&date_str);
    }
}

fn trigger_login(state: Rc<RefCell<GreeterState>>) {
    if state.borrow().busy {
        return;
    }

    // Закрываем открытые селекторы
    for s in &state.borrow().sesses {
        s.close();
    }

    let password = state.borrow().get_password();
    if password.is_empty() {
        state.borrow().set_status(tr("Enter password", "Введите пароль"), StatusKind::Warn);
        return;
    }

    if state.borrow().sessions.is_empty() {
        state.borrow().set_status(tr("No sessions in /usr/share/wayland-sessions", "Нет сессий в /usr/share/wayland-sessions"), StatusKind::Error);
        return;
    }

    let idx = state.borrow().sesses.first().map(|s| s.get_selected()).unwrap_or(0);
    let session = state.borrow().sessions.get(idx).cloned()
        .unwrap_or_else(|| state.borrow().sessions[0].clone());

    state.borrow_mut().set_busy(true);
    state.borrow().set_status(tr("Signing in…", "Вход…"), StatusKind::Normal);

    let demo = state.borrow().demo;
    let username = state.borrow().user.clone();
    let cmd = session.cmd.clone();
    let env = session.env.clone();
    let session_name = session.name.clone();
    let state_path = state.borrow().state_path;

    std::thread::spawn(move || {
        let auth_result = if demo {
            let mut client = greetd::DemoGreetd::new();
            greetd::authenticate(&mut client, &username, &password, &cmd, &env)
        } else {
            match greetd::RealGreetd::connect() {
                Ok(mut client) => greetd::authenticate(&mut client, &username, &password, &cmd, &env),
                Err(e) => Err(e),
            }
        };

        glib::MainContext::default().invoke(move || {
            on_auth_complete(auth_result, &username, &session_name, state_path);
        });
    });
}

fn on_auth_complete(
    res: Result<(), String>,
    username: &str,
    session_name: &str,
    state_path: &'static str,
) {
    GLOBAL_STATE.with(|gs| {
        let state_opt = gs.borrow();
        let Some(state) = state_opt.as_ref() else { return };

        match res {
            Ok(()) => {
                let _ = save_state(state_path, username, session_name);
                GLOBAL_APP.with(|app_cell| {
                    if let Some(app) = app_cell.borrow().as_ref() {
                        app.quit();
                    }
                });
            }
            Err(err_msg) => {
                let pws = {
                    let mut s = state.borrow_mut();
                    s.set_busy(false);
                    s.has_error = true;
                    s.pws.clone()
                };

                for pw in &pws {
                    pw.set_text("");
                    pw.add_css_class("error");
                }
                state.borrow().set_status(&format!("󰅙  {}", err_msg), StatusKind::Error);
                state.borrow().focus_pw();

                let state_for_clear = state.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || {
                    state_for_clear.borrow_mut().has_error = false;
                    for pw in &state_for_clear.borrow().pws {
                        pw.remove_css_class("error");
                    }
                    for st in &state_for_clear.borrow().statuses {
                        st.remove_css_class("error");
                    }
                    state_for_clear.borrow().update_caps();
                });
            }
        }
    });
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("inerium-greeter — GTK4 Login Screen for greetd\n\nUsage: inerium-greeter [--demo] [--help] [--version]");
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("inerium-greeter {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    let demo = args.iter().any(|a| a == "--demo");

    let app = gtk4::Application::builder()
        .application_id("org.inerium.greeter")
        .build();

    app.connect_activate(move |a| {
        build_ui(a, demo);
    });

    app.run_with_args(&Vec::<String>::new())
}

#[cfg(test)]
mod tests {
    use super::pick_freshest_css_path;
    use std::fs;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn test_pick_freshest_css_path_prefers_newer_and_skips_empty() {
        let dir = std::env::temp_dir().join(format!("test_greeter_css_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let cache_css = dir.join("cache.css");
        let tmp_css = dir.join("tmp.css");
        let empty_css = dir.join("empty.css");
        let fallback_css = dir.join("fallback.css");

        fs::write(&cache_css, "window { color: #111; }").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(&tmp_css, "window { color: #222; }").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(&empty_css, "   \n  ").unwrap();
        fs::write(&fallback_css, "window { color: #333; }").unwrap();

        let picked = pick_freshest_css_path(
            &[&cache_css, &tmp_css, &empty_css],
            &[&fallback_css],
        );
        assert_eq!(picked.as_deref(), Some(tmp_css.as_path()));

        // When primary candidates are missing or empty, fallback is chosen
        let missing = dir.join("missing.css");
        let picked_fallback = pick_freshest_css_path(
            &[&missing, &empty_css],
            &[&fallback_css],
        );
        assert_eq!(picked_fallback.as_deref(), Some(fallback_css.as_path()));

        let _ = fs::remove_dir_all(&dir);
    }
}
