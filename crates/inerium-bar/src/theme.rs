use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4::CssProvider;

pub use inerium_theme::{DRAGON_VARS, LOTUS_VARS, ThemeMode, detect_theme};

const RELOAD_DEBOUNCE_MS: u64 = 120;

/// Reads theme CSS variables from `~/.config/inerium/theme-vars.css` with
/// fallback to built-in Kanagawa Dragon/Lotus tokens, then appends bar CSS.
pub fn get_theme_css(mode: ThemeMode) -> String {
    let vars_path = inerium_theme::get_home().join(".config/inerium/theme-vars.css");
    let vars = match std::fs::read_to_string(&vars_path) {
        Ok(s) if !s.trim().is_empty() => s,
        _ => fallback_vars(mode).to_string(),
    };
    format!("{vars}\n{BAR_CSS_RULES}")
}

fn fallback_vars(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => DRAGON_VARS,
        ThemeMode::Light => LOTUS_VARS,
    }
}

/// Applies the theme mode and compiled CSS to GTK settings and the bar's `CssProvider`.
pub fn apply_theme_to_gtk(provider: &CssProvider, mode: ThemeMode, css: &str) {
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(mode == ThemeMode::Dark);
    }
    provider.load_from_data(css);
}

/// Schedules a non-blocking reload of theme tokens and CSS off the GTK main thread.
fn reload_theme_async(provider: CssProvider) {
    let (tx, rx) = async_channel::bounded::<(ThemeMode, String)>(1);
    std::thread::spawn(move || {
        let mode = detect_theme();
        let css = get_theme_css(mode);
        let _ = tx.send_blocking((mode, css));
    });

    glib::spawn_future_local(async move {
        if let Ok((mode, css)) = rx.recv().await {
            apply_theme_to_gtk(&provider, mode, &css);
        }
    });
}

/// Keeps the directory monitor alive for `~/.config/inerium/` and cancels
/// pending debounced reloads on drop.
pub struct ThemeWatcher {
    monitor: gio::FileMonitor,
    pending_source: Rc<RefCell<Option<glib::SourceId>>>,
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        let pending = self.pending_source.borrow_mut().take();
        if let Some(source_id) = pending {
            source_id.remove();
        }
        self.monitor.cancel();
    }
}

/// Starts watching `~/.config/inerium/` for `theme-vars.css` and `current.json`
/// changes with a 120 ms debounce, without leaking timers or reentering `RefCell`.
pub fn start_theme_watcher(provider: CssProvider) -> Option<ThemeWatcher> {
    let config_dir: PathBuf = inerium_theme::get_home().join(".config/inerium");
    let gdir = gio::File::for_path(&config_dir);
    let monitor = gdir
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .ok()?;

    let pending_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    let pending_for_monitor = Rc::clone(&pending_source);
    monitor.connect_changed(move |_, file, other_file, event| {
        let is_target = is_theme_file(file)
            || other_file.is_some_and(is_theme_file);

        if !is_target
            || !matches!(
                event,
                gio::FileMonitorEvent::ChangesDoneHint
                    | gio::FileMonitorEvent::Created
                    | gio::FileMonitorEvent::MovedIn
                    | gio::FileMonitorEvent::Renamed
                    | gio::FileMonitorEvent::Changed
            )
        {
            return;
        }

        let prev = pending_for_monitor.borrow_mut().take();
        if let Some(source_id) = prev {
            source_id.remove();
        }

        let pending_clone = Rc::clone(&pending_for_monitor);
        let provider_clone = provider.clone();
        let source_id = glib::timeout_add_local_once(
            Duration::from_millis(RELOAD_DEBOUNCE_MS),
            move || {
                *pending_clone.borrow_mut() = None;
                reload_theme_async(provider_clone);
            },
        );
        *pending_for_monitor.borrow_mut() = Some(source_id);
    });

    Some(ThemeWatcher {
        monitor,
        pending_source,
    })
}

fn is_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css") || name == Path::new("current.json")
    })
}

pub const BAR_CSS_RULES: &str = r#"
window.bar-window,
window.bar-window.background,
window.bar-window decoration {
    background: transparent;
    background-color: transparent;
    border: none;
    box-shadow: none;
    color: @cc_fg;
    font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace;
    font-size: 12.5px;
    font-weight: 600;
}

.bar-root {
    min-height: 32px;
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
    background-color: alpha(@cc_amber, 0.12);
    border-color: alpha(@cc_amber, 0.35);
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
"#;
