use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gio::prelude::*;
use gtk4::prelude::*;
use inerium_i18n::tr;
use inerium_theme::{DRAGON_VARS, LOTUS_VARS};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc;

use crate::events::{AuthenticationAgentEvent, AuthenticationUserEvent};

const APP_ID: &str = "org.inerium.polkit";
const RELOAD_DEBOUNCE_MS: u64 = 120;

pub const POLKIT_CSS_RULES: &str = r#"
window {
    font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace;
}

window.inerium-polkit-window {
    background-color: transparent;
}

.inerium-card {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 16px;
    padding: 22px 24px;
    box-shadow: 0 16px 48px @cc_shadow;
    color: @cc_fg;
}

.polkit-icon {
    color: @cc_primary;
    font-size: 26px;
    margin-right: 6px;
}

.polkit-title {
    font-size: 14px;
    font-weight: 700;
    color: @cc_fg_bright;
}

.polkit-subtitle {
    font-size: 11px;
    color: @cc_fg_muted;
}

.polkit-message-box {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 10px 14px;
    margin-top: 14px;
    margin-bottom: 12px;
}

.polkit-message {
    font-size: 12px;
    color: @cc_fg;
    line-height: 1.35;
}

.polkit-error {
    font-size: 11px;
    color: @cc_red;
    font-weight: 600;
    margin-bottom: 8px;
}

.inerium-input {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    color: @cc_fg_bright;
    padding: 8px 12px;
    font-size: 13px;
    min-height: 38px;
}

.inerium-input:focus-within {
    border-color: @cc_primary;
    box-shadow: 0 0 0 1px @cc_primary;
}

.inerium-dropdown {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 8px;
    color: @cc_fg;
    font-size: 12px;
    margin-bottom: 10px;
}

.btn-cancel {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    color: @cc_fg;
    font-size: 12px;
    font-weight: 600;
    padding: 8px 20px;
    min-height: 36px;
    min-width: 90px;
    transition: all 120ms ease;
}

.btn-cancel:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.btn-confirm {
    background-color: @cc_primary;
    border: 1px solid @cc_primary_border;
    border-radius: 10px;
    color: @cc_fg_on_accent;
    font-size: 12px;
    font-weight: 700;
    padding: 8px 22px;
    min-height: 36px;
    min-width: 110px;
    transition: all 120ms ease;
}

.btn-confirm:hover {
    opacity: 0.9;
}

.btn-confirm:disabled {
    opacity: 0.45;
}
"#;

#[derive(Clone)]
struct ThemeProviders {
    base: gtk4::CssProvider,
    user: gtk4::CssProvider,
}

impl ThemeProviders {
    fn new() -> Self {
        Self {
            base: gtk4::CssProvider::new(),
            user: gtk4::CssProvider::new(),
        }
    }
}

struct ThemeWatcher {
    monitors: Rc<RefCell<Vec<gio::FileMonitor>>>,
    pending_source: Rc<RefCell<Option<glib::SourceId>>>,
}

impl ThemeWatcher {
    fn cancel(&self) {
        if let Some(source_id) = self.pending_source.borrow_mut().take() {
            source_id.remove();
        }
        let monitors: Vec<gio::FileMonitor> = self.monitors.borrow_mut().drain(..).collect();
        for monitor in monitors {
            monitor.cancel();
        }
    }
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
struct AuthState {
    cookie: Option<String>,
    authenticating: bool,
}

#[derive(Clone)]
struct DialogWidgets {
    window: gtk4::ApplicationWindow,
    message_label: gtk4::Label,
    error_label: gtk4::Label,
    identity_dropdown: gtk4::DropDown,
    password_entry: gtk4::PasswordEntry,
    confirm_button: gtk4::Button,
}

#[derive(Default)]
struct AppRuntimeState {
    hold_guard: Option<gio::ApplicationHoldGuard>,
    theme_providers: Option<ThemeProviders>,
    theme_watcher: Option<ThemeWatcher>,
}

fn config_root_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg);
    }
    inerium_theme::get_home().join(".config")
}

fn inerium_config_dir() -> PathBuf {
    config_root_dir().join("inerium")
}

fn polkit_style_path() -> PathBuf {
    config_root_dir().join("inerium-polkit/style.css")
}

fn fallback_vars(is_dark: bool) -> &'static str {
    if is_dark { DRAGON_VARS } else { LOTUS_VARS }
}

fn build_polkit_css(vars_css: Option<&str>, appearance_css: Option<&str>, is_dark: bool) -> String {
    let vars = match vars_css {
        Some(s) if !s.trim().is_empty() => s,
        _ => fallback_vars(is_dark),
    };
    let mut css = format!("{vars}\n{POLKIT_CSS_RULES}");
    if let Some(app_css) = appearance_css
        && !app_css.trim().is_empty()
    {
        css.push('\n');
        css.push_str(app_css);
    }
    css
}

fn load_theme_snapshot_blocking() -> (bool, String, Option<String>) {
    let is_dark = inerium_theme::is_dark_theme();
    let vars_raw = inerium_theme::read_theme_vars_css();
    let app_raw = inerium_theme::read_appearance_css();
    let base_css = build_polkit_css(vars_raw.as_deref(), app_raw.as_deref(), is_dark);

    let user_path = polkit_style_path();
    let user_css = std::fs::read_to_string(&user_path)
        .ok()
        .filter(|s| !s.trim().is_empty());

    (is_dark, base_css, user_css)
}

fn apply_theme_to_gtk(
    providers: &ThemeProviders,
    is_dark: bool,
    base_css: &str,
    user_css: Option<&str>,
) {
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(is_dark);
    }
    providers.base.load_from_data(base_css);
    match user_css {
        Some(css) if !css.trim().is_empty() => providers.user.load_from_data(css),
        _ => providers.user.load_from_data(""),
    }
}

fn reload_theme_async(providers: ThemeProviders) {
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(load_theme_snapshot_blocking).await {
            Ok((is_dark, base_css, user_css)) => {
                apply_theme_to_gtk(&providers, is_dark, &base_css, user_css.as_deref());
            }
            Err(err) => {
                tracing::warn!("Failed to reload polkit theme in background: {:?}", err);
            }
        }
    });
}

fn is_watched_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css")
            || name == Path::new("appearance.css")
            || name == Path::new("current.json")
    })
}

fn is_relevant_monitor_event(event: gio::FileMonitorEvent) -> bool {
    matches!(
        event,
        gio::FileMonitorEvent::ChangesDoneHint
            | gio::FileMonitorEvent::Created
            | gio::FileMonitorEvent::MovedIn
            | gio::FileMonitorEvent::Renamed
            | gio::FileMonitorEvent::Changed
            | gio::FileMonitorEvent::Deleted
            | gio::FileMonitorEvent::MovedOut
    )
}

fn is_generated_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css") || name == Path::new("appearance.css")
    })
}

fn schedule_theme_reload(
    pending_source: &Rc<RefCell<Option<glib::SourceId>>>,
    providers: &ThemeProviders,
) {
    if let Some(source_id) = pending_source.borrow_mut().take() {
        source_id.remove();
    }

    let pending_clone = Rc::clone(pending_source);
    let providers_clone = providers.clone();
    let source_id = glib::timeout_add_local_once(
        Duration::from_millis(RELOAD_DEBOUNCE_MS),
        move || {
            *pending_clone.borrow_mut() = None;
            reload_theme_async(providers_clone);
        },
    );
    *pending_source.borrow_mut() = Some(source_id);
}

fn start_theme_watcher(providers: ThemeProviders) -> Option<ThemeWatcher> {
    let gdir = gio::File::for_path(inerium_config_dir());
    let monitor = gdir
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .ok()?;

    let monitors: Rc<RefCell<Vec<gio::FileMonitor>>> = Rc::new(RefCell::new(vec![monitor.clone()]));
    let pending_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let pending_for_monitor = Rc::clone(&pending_source);
    let providers_for_monitor = providers.clone();

    monitor.connect_changed(move |_, file, other_file, event| {
        if !is_relevant_monitor_event(event) {
            return;
        }

        if !(is_watched_theme_file(file) || other_file.is_some_and(is_watched_theme_file)) {
            return;
        }

        schedule_theme_reload(&pending_for_monitor, &providers_for_monitor);
    });

    let monitors_weak = Rc::downgrade(&monitors);
    let pending_for_gen = Rc::clone(&pending_source);
    glib::spawn_future_local(async move {
        let Ok(gen_dir) = gio::spawn_blocking(|| {
            let dir = inerium_theme::generated_dir();
            let _ = std::fs::create_dir_all(&dir);
            dir
        })
        .await
        else {
            return;
        };
        let Some(monitors_rc) = monitors_weak.upgrade() else {
            return;
        };
        let gdir = gio::File::for_path(&gen_dir);
        if let Ok(gen_monitor) =
            gdir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        {
            gen_monitor.connect_changed(move |_, file, other_file, event| {
                if !is_relevant_monitor_event(event) {
                    return;
                }
                if !(is_generated_theme_file(file)
                    || other_file.is_some_and(is_generated_theme_file))
                {
                    return;
                }
                schedule_theme_reload(&pending_for_gen, &providers);
            });
            monitors_rc.borrow_mut().push(gen_monitor);
        }
    });

    Some(ThemeWatcher {
        monitors,
        pending_source,
    })
}

fn select_identity_index(identities: &[String], current_user: Option<&str>) -> u32 {
    let Some(user) = current_user else {
        return 0;
    };
    identities
        .iter()
        .position(|name| name == user)
        .and_then(|idx| u32::try_from(idx).ok())
        .unwrap_or(0)
}

fn current_username() -> Option<String> {
    etc_passwd::Passwd::current_user()
        .ok()
        .flatten()
        .and_then(|p| p.name.into_string().ok())
}

fn fallback_username() -> String {
    std::env::var("USER").unwrap_or_else(|_| "root".to_string())
}

fn selected_username(dropdown: &gtk4::DropDown) -> String {
    dropdown
        .selected_item()
        .and_then(|item| item.dynamic_cast::<gtk4::StringObject>().ok())
        .map(|obj| obj.string().to_string())
        .unwrap_or_else(fallback_username)
}

fn send_user_event(
    rt_handle: &TokioHandle,
    tx: &mpsc::Sender<AuthenticationUserEvent>,
    event: AuthenticationUserEvent,
) {
    let tx_clone = tx.clone();
    rt_handle.spawn(async move {
        let _ = tx_clone.send(event).await;
    });
}

fn reset_and_hide_dialog(state: &Rc<RefCell<AuthState>>, widgets: &DialogWidgets) {
    {
        let mut st = state.borrow_mut();
        st.cookie = None;
        st.authenticating = false;
    }

    widgets.password_entry.set_text("");
    widgets.password_entry.set_editable(true);
    widgets.confirm_button.set_sensitive(true);
    widgets.error_label.set_label("");
    widgets.error_label.set_visible(false);
    widgets.message_label.set_label("");
    widgets
        .identity_dropdown
        .set_model(None::<&gtk4::StringList>);
    widgets.identity_dropdown.set_visible(false);
    widgets.window.set_visible(false);
}

fn cancel_authentication(
    state: &Rc<RefCell<AuthState>>,
    widgets: &DialogWidgets,
    user_tx: &mpsc::Sender<AuthenticationUserEvent>,
    rt_handle: &TokioHandle,
) {
    let active_cookie = { state.borrow_mut().cookie.take() };
    if let Some(cookie) = active_cookie {
        send_user_event(
            rt_handle,
            user_tx,
            AuthenticationUserEvent::Canceled { cookie },
        );
    }
    reset_and_hide_dialog(state, widgets);
}

fn confirm_authentication(
    state: &Rc<RefCell<AuthState>>,
    widgets: &DialogWidgets,
    user_tx: &mpsc::Sender<AuthenticationUserEvent>,
    rt_handle: &TokioHandle,
) {
    let active_cookie = {
        let mut st = state.borrow_mut();
        if st.authenticating {
            return;
        }
        let Some(cookie) = st.cookie.clone() else {
            return;
        };
        st.authenticating = true;
        cookie
    };

    let username = selected_username(&widgets.identity_dropdown);
    let password = widgets.password_entry.text().to_string();
    widgets.password_entry.set_text("");
    widgets.password_entry.set_editable(false);
    widgets.confirm_button.set_sensitive(false);
    widgets
        .error_label
        .set_label(tr("Verifying password...", "Проверка пароля..."));
    widgets.error_label.set_visible(true);

    send_user_event(
        rt_handle,
        user_tx,
        AuthenticationUserEvent::ProvidedPassword {
            cookie: active_cookie,
            username,
            password,
        },
    );
}

fn handle_agent_event(
    event: &AuthenticationAgentEvent,
    state: &Rc<RefCell<AuthState>>,
    widgets: &DialogWidgets,
) {
    match event {
        AuthenticationAgentEvent::Started {
            cookie,
            message,
            names,
        } => {
            {
                let mut st = state.borrow_mut();
                if st.cookie.is_some() {
                    return;
                }
                st.cookie = Some(cookie.clone());
                st.authenticating = false;
            }

            widgets.message_label.set_label(message);
            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let model = gtk4::StringList::new(&name_refs);
            widgets.identity_dropdown.set_model(Some(&model));
            let selected = select_identity_index(names, current_username().as_deref());
            widgets.identity_dropdown.set_selected(selected);
            widgets.identity_dropdown.set_visible(names.len() > 1);

            widgets.error_label.set_label("");
            widgets.error_label.set_visible(false);
            widgets.password_entry.set_text("");
            widgets.password_entry.set_editable(true);
            widgets.confirm_button.set_sensitive(true);

            widgets.window.present();
            widgets.password_entry.grab_focus();
        }
        AuthenticationAgentEvent::Canceled { cookie } => {
            let matches = { state.borrow().cookie.as_deref() == Some(cookie.as_str()) };
            if matches {
                reset_and_hide_dialog(state, widgets);
            }
        }
        AuthenticationAgentEvent::AuthorizationSucceeded { cookie } => {
            let matches = { state.borrow().cookie.as_deref() == Some(cookie.as_str()) };
            if matches {
                tracing::debug!("Authorization succeeded, closing dialog.");
                reset_and_hide_dialog(state, widgets);
            }
        }
        AuthenticationAgentEvent::AuthorizationRetry {
            cookie,
            retry_message,
        } => {
            {
                let mut st = state.borrow_mut();
                if st.cookie.as_deref() != Some(cookie.as_str()) {
                    return;
                }
                st.authenticating = false;
            }

            let msg = retry_message.clone().unwrap_or_else(|| {
                tr(
                    "Incorrect password. Please try again.",
                    "Неверный пароль. Повторите попытку.",
                )
                .to_string()
            });
            widgets.error_label.set_label(&format!("󰅚 {msg}"));
            widgets.error_label.set_visible(true);
            widgets.password_entry.set_text("");
            widgets.password_entry.set_editable(true);
            widgets.confirm_button.set_sensitive(true);
            widgets.password_entry.grab_focus();
        }
    }
}

fn build_dialog_window(app: &gtk4::Application) -> (DialogWidgets, gtk4::Button) {
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(tr("Action Authentication", "Подтверждение действия"))
        .default_width(440)
        .resizable(false)
        .modal(false)
        .hide_on_close(true)
        .visible(false)
        .build();
    window.add_css_class("inerium-polkit-window");

    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    card.add_css_class("inerium-card");

    // Header
    let header = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .margin_bottom(4)
        .build();

    let icon = gtk4::Label::builder().label("󰌾").build();
    icon.add_css_class("polkit-icon");
    header.append(&icon);

    let titles = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .valign(gtk4::Align::Center)
        .build();

    let title_label = gtk4::Label::builder()
        .label(tr("Action Authentication", "Подтверждение действия"))
        .xalign(0.0)
        .build();
    title_label.add_css_class("polkit-title");

    let subtitle_label = gtk4::Label::builder()
        .label(tr(
            "Superuser privilege elevation",
            "Повышение привилегий суперпользователя",
        ))
        .xalign(0.0)
        .build();
    subtitle_label.add_css_class("polkit-subtitle");

    titles.append(&title_label);
    titles.append(&subtitle_label);
    header.append(&titles);
    card.append(&header);

    // Action message box
    let message_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    message_box.add_css_class("polkit-message-box");

    let message_label = gtk4::Label::builder().wrap(true).xalign(0.0).build();
    message_label.add_css_class("polkit-message");
    message_box.append(&message_label);
    card.append(&message_box);

    // Error / status label
    let error_label = gtk4::Label::builder()
        .xalign(0.0)
        .visible(false)
        .wrap(true)
        .build();
    error_label.add_css_class("polkit-error");
    card.append(&error_label);

    // Identity selector (shown only when > 1 user)
    let identity_dropdown = gtk4::DropDown::builder().visible(false).build();
    identity_dropdown.add_css_class("inerium-dropdown");
    card.append(&identity_dropdown);

    // Password input
    let password_entry = gtk4::PasswordEntry::builder()
        .hexpand(true)
        .placeholder_text(tr(
            "Enter administrator password...",
            "Введите пароль администратора...",
        ))
        .show_peek_icon(true)
        .build();
    password_entry.add_css_class("inerium-input");
    card.append(&password_entry);

    // Action buttons
    let actions = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .halign(gtk4::Align::End)
        .spacing(12)
        .margin_top(18)
        .build();

    let cancel_button = gtk4::Button::builder()
        .label(tr("Cancel", "Отмена"))
        .build();
    cancel_button.add_css_class("btn-cancel");

    let confirm_button = gtk4::Button::builder()
        .label(tr("Authenticate", "Подтвердить"))
        .build();
    confirm_button.add_css_class("btn-confirm");

    actions.append(&cancel_button);
    actions.append(&confirm_button);
    card.append(&actions);

    window.set_child(Some(&card));

    let widgets = DialogWidgets {
        window,
        message_label,
        error_label,
        identity_dropdown,
        password_entry,
        confirm_button,
    };
    (widgets, cancel_button)
}

pub fn run_app(
    user_sender: mpsc::Sender<AuthenticationUserEvent>,
    agent_receiver: mpsc::Receiver<AuthenticationAgentEvent>,
    rt_handle: TokioHandle,
) -> glib::ExitCode {
    let app = gtk4::Application::builder()
        .application_id(APP_ID)
        .build();

    let runtime_state = Rc::new(RefCell::new(AppRuntimeState::default()));
    let agent_rx_slot = Rc::new(RefCell::new(Some(agent_receiver)));

    let startup_state = Rc::clone(&runtime_state);
    app.connect_startup(move |_| {
        let providers = ThemeProviders::new();
        // Apply in-memory fallback immediately so widgets never render unstyled,
        // then load disk theme-vars.css / style.css off the GTK main thread.
        apply_theme_to_gtk(&providers, true, &build_polkit_css(None, None, true), None);

        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &providers.base,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 100,
            );
            gtk4::style_context_add_provider_for_display(
                &display,
                &providers.user,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 110,
            );
        }

        reload_theme_async(providers.clone());
        let watcher = start_theme_watcher(providers.clone());

        let mut st = startup_state.borrow_mut();
        st.theme_providers = Some(providers);
        st.theme_watcher = watcher;
    });

    let activate_state = Rc::clone(&runtime_state);
    let rx_slot_activate = Rc::clone(&agent_rx_slot);
    app.connect_activate(move |app| {
        static ACTIVATED: AtomicBool = AtomicBool::new(false);
        if ACTIVATED.swap(true, Ordering::SeqCst) {
            return;
        }

        {
            let mut st = activate_state.borrow_mut();
            st.hold_guard = Some(app.hold());
        }

        let auth_state = Rc::new(RefCell::new(AuthState::default()));
        let (widgets, cancel_button) = build_dialog_window(app);

        // Close button / compositor close request
        {
            let st = Rc::clone(&auth_state);
            let w = widgets.clone();
            let tx = user_sender.clone();
            let rt = rt_handle.clone();
            widgets.window.connect_close_request(move |_| {
                cancel_authentication(&st, &w, &tx, &rt);
                glib::Propagation::Stop
            });
        }

        // Escape key cancels authentication
        let key_controller = gtk4::EventControllerKey::new();
        {
            let st = Rc::clone(&auth_state);
            let w = widgets.clone();
            let tx = user_sender.clone();
            let rt = rt_handle.clone();
            key_controller.connect_key_pressed(move |_, key, _, _| {
                if key == gdk4::Key::Escape {
                    cancel_authentication(&st, &w, &tx, &rt);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        widgets.window.add_controller(key_controller);

        // Cancel button
        {
            let st = Rc::clone(&auth_state);
            let w = widgets.clone();
            let tx = user_sender.clone();
            let rt = rt_handle.clone();
            cancel_button.connect_clicked(move |_| {
                cancel_authentication(&st, &w, &tx, &rt);
            });
        }

        // Confirm button
        {
            let st = Rc::clone(&auth_state);
            let w = widgets.clone();
            let tx = user_sender.clone();
            let rt = rt_handle.clone();
            widgets.confirm_button.connect_clicked(move |_| {
                confirm_authentication(&st, &w, &tx, &rt);
            });
        }

        // Enter in password field triggers confirmation
        {
            let st = Rc::clone(&auth_state);
            let w = widgets.clone();
            let tx = user_sender.clone();
            let rt = rt_handle.clone();
            widgets.password_entry.connect_activate(move |_| {
                confirm_authentication(&st, &w, &tx, &rt);
            });
        }

        // Receive Polkit D-Bus agent events on the GTK main loop
        if let Some(mut agent_rx) = rx_slot_activate.borrow_mut().take() {
            let st = Rc::clone(&auth_state);
            let w = widgets.clone();
            glib::spawn_future_local(async move {
                while let Some(event) = agent_rx.recv().await {
                    tracing::debug!("received event {:#?}", event);
                    handle_agent_event(&event, &st, &w);
                }
                tracing::debug!("Polkit agent event channel closed.");
            });
        }
    });

    let shutdown_state = Rc::clone(&runtime_state);
    app.connect_shutdown(move |_| {
        let mut st = shutdown_state.borrow_mut();
        if let Some(watcher) = st.theme_watcher.take() {
            watcher.cancel();
        }
        st.hold_guard.take();
        st.theme_providers.take();
    });

    app.run_with_args::<&str>(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_polkit_css_uses_dark_and_light_fallbacks_with_semantic_tokens() {
        let dark_css = build_polkit_css(None, None, true);
        assert!(dark_css.contains(DRAGON_VARS));
        assert!(dark_css.contains("@cc_bg"));
        assert!(dark_css.contains("@cc_primary"));
        assert!(dark_css.contains("@cc_red"));

        let light_css = build_polkit_css(Some("   \n  "), None, false);
        assert!(light_css.contains(LOTUS_VARS));
        assert!(light_css.contains("@cc_fg_on_accent"));
    }

    #[test]
    fn build_polkit_css_prefers_custom_vars_when_non_empty() {
        let custom = "@define-color cc_bg #112233;";
        let css = build_polkit_css(Some(custom), None, true);
        assert!(css.starts_with(custom));
        assert!(!css.contains(DRAGON_VARS));
        assert!(css.contains(".inerium-card"));
    }

    #[test]
    fn select_identity_index_picks_current_user_or_zero() {
        let users = vec![
            "root".to_string(),
            "alice".to_string(),
            "wheel".to_string(),
        ];
        assert_eq!(select_identity_index(&users, Some("alice")), 1);
        assert_eq!(select_identity_index(&users, Some("unknown")), 0);
        assert_eq!(select_identity_index(&users, None), 0);
        assert_eq!(select_identity_index(&[], Some("alice")), 0);
    }
}
