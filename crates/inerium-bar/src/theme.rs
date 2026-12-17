use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4::CssProvider;

pub use inerium_theme::{DRAGON_VARS, LOTUS_VARS, ThemeMode, detect_theme};

use crate::ipc::BarIpcCommand;

const RELOAD_DEBOUNCE_MS: u64 = 120;

/// Pair of GTK CSS providers: base bar theme and optional user `bar.css` override.
#[derive(Clone)]
pub struct ThemeProviders {
    pub base: CssProvider,
    pub user: CssProvider,
    user_parse_error: Rc<RefCell<Option<String>>>,
}

impl ThemeProviders {
    /// Creates base and user CSS providers and attaches a parsing-error handler to `user`.
    pub fn new() -> Self {
        let base = CssProvider::new();
        let user = CssProvider::new();
        let user_parse_error: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

        let err_slot = Rc::clone(&user_parse_error);
        user.connect_parsing_error(move |_, section, err| {
            let mut slot = err_slot.borrow_mut();
            if slot.is_none() {
                let loc = section.start_location();
                *slot = Some(format!(
                    "bar.css:{}:{}: {}",
                    loc.lines() + 1,
                    loc.line_chars() + 1,
                    err.message()
                ));
            }
        });

        Self {
            base,
            user,
            user_parse_error,
        }
    }

    fn clear_user_error(&self) {
        self.user_parse_error.borrow_mut().take();
    }

    fn take_user_error(&self) -> Option<String> {
        self.user_parse_error.borrow_mut().take()
    }
}

/// Reads theme CSS variables from `~/.config/inerium/generated/theme-vars.css`
/// (with legacy fallback) or built-in Kanagawa Dragon/Lotus tokens, then appends
/// bar CSS and optional `appearance.css`.
pub fn get_theme_css(mode: ThemeMode) -> String {
    let vars = inerium_theme::read_theme_vars_css()
        .unwrap_or_else(|| fallback_vars(mode).to_string());
    let appearance = inerium_theme::read_appearance_css().unwrap_or_default();
    if appearance.is_empty() {
        format!("{vars}\n{BAR_CSS_RULES}")
    } else {
        format!("{vars}\n{BAR_CSS_RULES}\n{appearance}")
    }
}

/// Reads optional user overrides from `~/.config/inerium/bar.css`.
pub fn read_user_bar_css() -> Option<String> {
    let path = inerium_tools::bar::bar_css_path();
    match std::fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => Some(s),
        _ => None,
    }
}

fn fallback_vars(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => DRAGON_VARS,
        ThemeMode::Light => LOTUS_VARS,
    }
}

/// Applies the theme mode, base CSS, and optional user `bar.css` (with syntax-error fallback).
pub fn apply_theme_to_gtk(
    providers: &ThemeProviders,
    mode: ThemeMode,
    base_css: &str,
    user_css: Option<&str>,
) {
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(mode == ThemeMode::Dark);
    }
    providers.base.load_from_data(base_css);

    providers.clear_user_error();
    match user_css {
        Some(css) if !css.trim().is_empty() => {
            providers.user.load_from_data(css);
            if let Some(err_msg) = providers.take_user_error() {
                providers.user.load_from_data("");
                crate::ipc::notify_bar_error("Inerium Bar CSS Error", &err_msg);
            }
        }
        _ => {
            providers.user.load_from_data("");
        }
    }
}

/// Schedules a non-blocking reload of theme tokens, base CSS, and user `bar.css` off the GTK main thread.
pub fn reload_theme_async(providers: ThemeProviders) {
    let (tx, rx) = async_channel::bounded::<(ThemeMode, String, Option<String>)>(1);
    std::thread::spawn(move || {
        let mode = detect_theme();
        let base_css = get_theme_css(mode);
        let user_css = read_user_bar_css();
        let _ = tx.send_blocking((mode, base_css, user_css));
    });

    glib::spawn_future_local(async move {
        if let Ok((mode, base_css, user_css)) = rx.recv().await {
            apply_theme_to_gtk(&providers, mode, &base_css, user_css.as_deref());
        }
    });
}

/// Keeps directory monitors alive for `~/.config/inerium/` and `generated/`,
/// and cancels pending debounced reloads on drop.
pub struct ThemeWatcher {
    monitors: Rc<RefCell<Vec<gio::FileMonitor>>>,
    pending_theme_source: Rc<RefCell<Option<glib::SourceId>>>,
    pending_bar_source: Rc<RefCell<Option<glib::SourceId>>>,
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        if let Some(source_id) = self.pending_theme_source.borrow_mut().take() {
            source_id.remove();
        }
        if let Some(source_id) = self.pending_bar_source.borrow_mut().take() {
            source_id.remove();
        }
        let monitors: Vec<gio::FileMonitor> = self.monitors.borrow_mut().drain(..).collect();
        for monitor in monitors {
            monitor.cancel();
        }
    }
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

fn schedule_theme_reload(
    pending_theme: &Rc<RefCell<Option<glib::SourceId>>>,
    providers: &ThemeProviders,
) {
    if let Some(source_id) = pending_theme.borrow_mut().take() {
        source_id.remove();
    }

    let pending_clone = Rc::clone(pending_theme);
    let providers_clone = providers.clone();
    let source_id = glib::timeout_add_local_once(
        Duration::from_millis(RELOAD_DEBOUNCE_MS),
        move || {
            *pending_clone.borrow_mut() = None;
            reload_theme_async(providers_clone);
        },
    );
    *pending_theme.borrow_mut() = Some(source_id);
}

/// Starts watching `~/.config/inerium/` and `generated/` for theme files (`theme-vars.css`,
/// `appearance.css`, `current.json`, `bar.css`) and `bar.toml` changes with a 120 ms debounce,
/// without leaking timers or reentering `RefCell`.
pub fn start_theme_watcher(
    providers: ThemeProviders,
    ipc_tx: async_channel::Sender<BarIpcCommand>,
) -> Option<ThemeWatcher> {
    let config_dir: PathBuf = inerium_tools::bar::bar_toml_path()
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| inerium_theme::loader::config_root().join("inerium"));
    let gdir = gio::File::for_path(&config_dir);
    let monitor = gdir
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .ok()?;

    let monitors: Rc<RefCell<Vec<gio::FileMonitor>>> = Rc::new(RefCell::new(vec![monitor.clone()]));
    let pending_theme_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let pending_bar_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    let pending_theme_for_monitor = Rc::clone(&pending_theme_source);
    let pending_bar_for_monitor = Rc::clone(&pending_bar_source);
    let providers_for_monitor = providers.clone();
    monitor.connect_changed(move |_, file, other_file, event| {
        if !is_relevant_monitor_event(event) {
            return;
        }

        let is_theme = is_theme_file(file) || other_file.is_some_and(is_theme_file);
        if is_theme {
            schedule_theme_reload(&pending_theme_for_monitor, &providers_for_monitor);
        }

        let is_bar_toml = is_bar_toml_file(file) || other_file.is_some_and(is_bar_toml_file);
        if is_bar_toml {
            if let Some(source_id) = pending_bar_for_monitor.borrow_mut().take() {
                source_id.remove();
            }

            let pending_clone = Rc::clone(&pending_bar_for_monitor);
            let tx_clone = ipc_tx.clone();
            let source_id = glib::timeout_add_local_once(
                Duration::from_millis(RELOAD_DEBOUNCE_MS),
                move || {
                    *pending_clone.borrow_mut() = None;
                    let _ = tx_clone.try_send(BarIpcCommand::ReloadBar);
                },
            );
            *pending_bar_for_monitor.borrow_mut() = Some(source_id);
        }
    });

    let (gen_tx, gen_rx) = async_channel::bounded::<PathBuf>(1);
    let gen_dir_bg = inerium_theme::generated_dir();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&gen_dir_bg);
        let _ = gen_tx.send_blocking(gen_dir_bg);
    });

    let monitors_weak = Rc::downgrade(&monitors);
    let pending_theme_for_gen = Rc::clone(&pending_theme_source);
    glib::spawn_future_local(async move {
        let Ok(gen_dir) = gen_rx.recv().await else {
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
                if is_generated_theme_file(file)
                    || other_file.is_some_and(is_generated_theme_file)
                {
                    schedule_theme_reload(&pending_theme_for_gen, &providers);
                }
            });
            monitors_rc.borrow_mut().push(gen_monitor);
        }
    });

    Some(ThemeWatcher {
        monitors,
        pending_theme_source,
        pending_bar_source,
    })
}

fn is_generated_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css") || name == Path::new("appearance.css")
    })
}

fn is_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css")
            || name == Path::new("current.json")
            || name == Path::new("bar.css")
            || name == Path::new("appearance.css")
    })
}

fn is_bar_toml_file(file: &gio::File) -> bool {
    file.basename()
        .is_some_and(|name| name == Path::new("bar.toml"))
}

pub const BAR_CSS_RULES: &str = r#"
window {
    font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace;
}

window.bar-window,
window.bar-window.background,
window.bar-window decoration {
    background: transparent;
    background-color: transparent;
    border: none;
    box-shadow: none;
    color: @cc_fg;
    font-size: 12.5px;
    font-weight: 600;
}

.bar-root {
    background: transparent;
}

.bar-left,
.bar-center,
.bar-right {
    background: transparent;
}

.bar-island {
    background-color: alpha(@cc_surface, 0.88);
    border: 1px solid @cc_line;
    border-radius: 10px;
    margin: 2px 3px;
    transition: background-color 200ms ease, border-color 200ms ease, color 200ms ease;
}

.group-island {
    padding: 0 3px;
}

.group-session {
    margin-right: 0;
}

.group-status .bar-item {
    padding: 0 8px;
}

.bar-item {
    min-width: 0;
    min-height: 0;
    padding: 0 9px;
    margin: 2px 0;
    border-radius: 7px;
    border: none;
    background-color: transparent;
    background-image: none;
    box-shadow: none;
    transition: background-color 200ms ease, color 200ms ease;
}

.bar-island.launcher-btn,
.bar-island.notifications-btn,
.bar-island.dnd-btn,
.bar-island.audio-btn,
.bar-island.hwmon-btn,
.bar-island.battery-btn,
.bar-island.layout-btn,
.bar-island.network-btn,
.bar-island.hotspot-btn,
.bar-island.bluetooth-btn,
.bar-island.custom-btn,
.bar-island.window-btn,
.bar-island.control-btn,
.bar-island.power-btn {
    min-height: 0;
    min-width: 0;
    background-image: none;
    box-shadow: none;
}

.bar-island.audio-btn {
    padding: 0 10px;
}

.bar-island.hwmon-btn {
    padding: 0 11px;
}

.bar-island.layout-btn {
    padding: 0 10px;
}

.layout-btn {
    color: @cc_fg;
    font-size: 0.95em;
    font-weight: 700;
}

.layout-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.bar-island.network-btn,
.bar-island.hotspot-btn,
.bar-island.bluetooth-btn,
.bar-island.custom-btn,
.bar-island.window-btn {
    padding: 0 10px;
}

.window-btn {
    color: @cc_fg;
}

.window-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.network-btn {
    color: @cc_fg;
}

.network-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.network-btn.disconnected {
    color: @cc_fg_muted;
}

.network-btn.connecting {
    color: @cc_amber;
}

.hotspot-btn {
    color: @cc_fg_muted;
    font-size: 1.1em;
}

.hotspot-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.hotspot-btn.active {
    color: @cc_green;
}

.hotspot-btn.starting,
.hotspot-btn.stopping {
    color: @cc_amber;
}

.bluetooth-btn {
    color: @cc_fg;
}

.bluetooth-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.bluetooth-btn.off {
    color: @cc_fg_muted;
}

.bluetooth-btn.connected {
    color: @cc_blue;
}

.custom-btn {
    color: @cc_fg;
}

.custom-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.audio-btn {
    color: @cc_fg;
}

.audio-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.audio-btn.muted {
    color: @cc_fg_muted;
}

.hwmon-btn {
    color: @cc_fg;
}

.hwmon-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.hwmon-muted {
    color: @cc_fg_muted;
}

.hwmon-btn.warning {
    color: @cc_amber;
}

.hwmon-btn.critical {
    color: @cc_red;
}

.battery-btn {
    color: @cc_fg;
}

.battery-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.battery-btn.charging,
.battery-btn.plugged {
    color: @cc_green;
}

.battery-btn.warning {
    color: @cc_amber;
}

.battery-btn.critical {
    color: @cc_red;
    font-weight: 700;
}

.bar-island.mpris-btn {
    min-height: 0;
    min-width: 0;
    background-image: none;
    box-shadow: none;
    padding: 0 12px;
}

.mpris-btn.playing {
    color: @cc_primary;
}

.mpris-btn.paused {
    color: @cc_fg_muted;
}

.mpris-btn.paused .mpris-title {
    font-style: italic;
}

.mpris-btn:hover {
    background-color: @cc_surface_hover;
    border-color: alpha(@cc_primary, 0.38);
    color: @cc_fg_bright;
}

.launcher-btn {
    padding: 0 13px 0 10px;
    font-size: 1.12em;
    color: @cc_primary;
}

.launcher-btn.launcher-wide {
    padding: 0 15px 0 9px;
}

.bar-island.launcher-btn {
    margin-left: 0;
}

.launcher-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.bar-island.launcher-btn:hover {
    border-color: @cc_line_light;
}

.dnd-btn {
    font-size: 1.1em;
    color: @cc_fg_subtle;
}

.dnd-btn.on {
    color: @cc_amber;
}

.dnd-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.notifications-btn {
    font-size: 1.05em;
    color: @cc_fg_subtle;
}

.notifications-btn.has-unread {
    color: @cc_primary;
}

.notifications-btn.on {
    color: @cc_amber;
}

.notifications-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.control-btn {
    font-size: 1.1em;
    color: @cc_primary;
}

.control-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.power-btn {
    font-size: 1.1em;
    color: @cc_red;
}

.power-btn:hover {
    background-color: @cc_red_bg;
    color: @cc_red;
}

.bar-spacer {
    background: transparent;
    min-width: 1px;
    min-height: 1px;
}

.workspaces-island {
    padding: 0 3px;
}

.ws-btn {
    min-width: 22px;
    min-height: 0;
    padding: 0 6px;
    margin: 2px 1px;
    border-radius: 7px;
    border: none;
    background-image: none;
    box-shadow: none;
    color: @cc_fg_muted;
    background-color: transparent;
    transition: all 220ms cubic-bezier(0.4, 0, 0.2, 1);
}

.ws-btn.empty {
    color: alpha(@cc_fg_muted, 0.55);
}

.ws-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.ws-btn.active {
    min-width: 34px;
    background-color: alpha(@cc_primary, 0.24);
    color: @cc_fg_bright;
}

.ws-btn.urgent {
    background-color: alpha(@cc_red, 0.28);
    color: @cc_red;
}

.ws-btn.special {
    color: @cc_amber;
    background-color: alpha(@cc_amber, 0.12);
}

.ws-btn.special:hover {
    background-color: alpha(@cc_amber, 0.20);
    color: @cc_fg_bright;
}

.ws-btn.special.active {
    min-width: 28px;
    background-color: alpha(@cc_amber, 0.28);
    color: @cc_fg_bright;
}

.clock-btn {
    min-height: 0;
    min-width: 0;
    padding: 0 16px;
    background-image: none;
    box-shadow: none;
    font-weight: 700;
    color: @cc_fg_bright;
}

.clock-btn:hover {
    background-color: @cc_surface_hover;
    border-color: @cc_line_light;
}

.tray-box {
    padding: 0 6px;
}

.tray-item {
    min-width: 20px;
    min-height: 0;
    padding: 2px 3px;
    margin: 2px 0;
    border-radius: 7px;
    border: none;
    background-color: transparent;
    background-image: none;
    box-shadow: none;
    transition: background-color 160ms ease, color 160ms ease;
}

.tray-item:hover {
    background-color: @cc_surface_hover;
}

.tray-item.needs-attention {
    background-color: alpha(@cc_red, 0.24);
}

popover.tray-popover > contents {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 4px;
    color: @cc_fg;
    box-shadow: 0 6px 18px @cc_shadow;
}

popover.tray-popover modelbutton {
    min-height: 24px;
    padding: 4px 10px;
    border-radius: 7px;
    color: @cc_fg;
    font-size: 12px;
    font-weight: 500;
}

popover.tray-popover modelbutton:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

popover.tray-popover separator {
    background-color: @cc_line;
    margin: 3px 6px;
}

tooltip {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 12px;
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.18);
}

tooltip label {
    color: @cc_fg;
    padding: 8px 12px;
    font-weight: 500;
}

window.calendar-backdrop,
window.calendar-backdrop.background,
window.calendar-backdrop decoration {
    background: transparent;
    background-color: transparent;
    border: none;
    box-shadow: none;
}

.calendar-popup {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 16px;
    padding: 14px;
    box-shadow: 0 8px 24px @cc_shadow;
    color: @cc_fg;
}

.cal-date-btn {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    border-radius: 8px;
    padding: 4px 10px;
    color: @cc_primary;
    font-size: 13px;
    font-weight: 700;
}

.cal-date-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.cal-nav-btn {
    min-width: 28px;
    min-height: 28px;
    padding: 0 8px;
    border-radius: 8px;
    border: 1px solid @cc_line;
    background-color: @cc_surface;
    background-image: none;
    box-shadow: none;
    color: @cc_fg;
    font-size: 15px;
    font-weight: 700;
}

.cal-nav-btn:hover {
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}

.cal-month-title {
    color: @cc_fg_bright;
    font-size: 13px;
    font-weight: 700;
}

.cal-weekday {
    min-width: 32px;
    padding: 4px 0;
    color: @cc_fg_muted;
    font-size: 11.5px;
    font-weight: 700;
}

.cal-weekday.weekend {
    color: @cc_red;
}

.cal-day {
    min-width: 32px;
    min-height: 28px;
    border-radius: 8px;
    border: 1px solid transparent;
    color: @cc_fg;
    font-size: 12.5px;
    font-weight: 500;
}

.cal-day.weekend {
    color: @cc_red;
}

.cal-day.other-month {
    color: @cc_fg_subtle;
    opacity: 0.55;
}

.cal-day.today {
    background-color: @cc_primary_bg;
    border: 1px solid @cc_primary_border;
    color: @cc_fg_bright;
    font-weight: 700;
}

.cal-hint {
    margin-top: 2px;
    color: @cc_fg_muted;
    font-size: 11px;
    font-weight: 500;
}
.bar-window.vertical .bar-island {
    margin: 3px 2px;
}

.bar-window.vertical .group-island {
    padding: 3px 0;
}

.bar-window.vertical .group-session {
    margin-right: 2px;
    margin-bottom: 0;
}

.bar-window.vertical .bar-item {
    min-width: 0;
    padding: 5px 3px;
    margin: 1px 2px;
}

.bar-window.vertical .group-status .bar-item {
    padding: 5px 3px;
}

.bar-window.vertical .bar-island.launcher-btn {
    margin-left: 2px;
    margin-top: 0;
    padding: 6px 3px;
}

.bar-window.vertical .launcher-btn,
.bar-window.vertical .launcher-btn.launcher-wide,
.bar-window.vertical .bar-island.audio-btn,
.bar-window.vertical .bar-island.hwmon-btn,
.bar-window.vertical .bar-island.layout-btn,
.bar-window.vertical .bar-island.network-btn,
.bar-window.vertical .bar-island.hotspot-btn,
.bar-window.vertical .bar-island.bluetooth-btn,
.bar-window.vertical .bar-island.custom-btn,
.bar-window.vertical .bar-island.mpris-btn,
.bar-window.vertical .bar-island.battery-btn,
.bar-window.vertical .bar-island.notifications-btn,
.bar-window.vertical .bar-island.dnd-btn,
.bar-window.vertical .bar-island.control-btn,
.bar-window.vertical .bar-island.power-btn {
    min-width: 0;
    padding: 5px 3px;
}

.bar-window.vertical .audio-btn,
.bar-window.vertical .battery-btn,
.bar-window.vertical .hwmon-btn,
.bar-window.vertical .layout-btn,
.bar-window.vertical .notifications-btn,
.bar-window.vertical .bluetooth-btn,
.bar-window.vertical .custom-btn {
    font-size: 10.5px;
}

.bar-window.vertical .clock-btn {
    min-width: 0;
    padding: 6px 3px;
    font-size: 11px;
}

.bar-window.vertical .workspaces-island {
    padding: 3px 0;
}

.bar-window.vertical .ws-btn {
    min-width: 0;
    min-height: 22px;
    padding: 4px 2px;
    margin: 1px 2px;
}

.bar-window.vertical .ws-btn.active {
    min-width: 0;
    min-height: 30px;
}

.bar-window.vertical .ws-btn.special.active {
    min-width: 0;
    min-height: 26px;
}

.bar-window.vertical .tray-box {
    padding: 6px 0;
}

.bar-window.vertical .tray-item {
    min-width: 0;
    min-height: 20px;
    padding: 3px 2px;
    margin: 0 2px;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_css_rules_include_vertical_typography_and_padding() {
        assert!(BAR_CSS_RULES.contains(".bar-window.vertical .clock-btn"));
        assert!(BAR_CSS_RULES.contains("font-size: 11px;"));
        assert!(BAR_CSS_RULES.contains("font-size: 10.5px;"));
        assert!(BAR_CSS_RULES.contains(".bar-window.vertical .bar-item {\n    min-width: 0;\n    padding: 5px 3px;\n    margin: 1px 2px;\n}"));
        assert!(BAR_CSS_RULES.contains(".bar-window.vertical .audio-btn"));
        assert!(BAR_CSS_RULES.contains(".bar-window.vertical .battery-btn"));
        assert!(BAR_CSS_RULES.contains(".bar-window.vertical .hwmon-btn"));
        assert!(BAR_CSS_RULES.contains(".bar-window.vertical .layout-btn"));
    }

    #[test]
    fn get_theme_css_includes_base_vars_and_vertical_rules() {
        let dark = get_theme_css(ThemeMode::Dark);
        assert!(dark.contains(".bar-window.vertical .clock-btn"));
        assert!(dark.contains("window.bar-window"));
    }
}
