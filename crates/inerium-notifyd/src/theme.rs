#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Live CSS theming and `gio::FileMonitor` watcher for `inerium-notifyd`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4::CssProvider;

pub use inerium_theme::{DRAGON_VARS, LOTUS_VARS, ThemeMode, detect_theme};

const RELOAD_DEBOUNCE_MS: u64 = 120;

pub const NOTIFY_CSS_RULES: &str = r#"
window {
    font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace;
}

window.notify-window,
window.notify-window.background,
window.notify-window decoration {
    background: transparent;
    background-color: transparent;
    border: none;
    box-shadow: none;
    color: @cc_fg;
}

.notify-stack {
    background: transparent;
    padding: 0;
}

.notify-toast {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 14px;
    padding: 12px 14px;
    color: @cc_fg;
    box-shadow: none;
}

.notify-toast.compact {
    border-radius: 8px;
    padding: 8px 10px;
    border: 1px solid @cc_line;
}

.notify-toast.urgency-low {
    border-color: @cc_surface_hover;
    color: @cc_fg_subtle;
}

.notify-toast.urgency-critical {
    border-color: @cc_red;
    box-shadow: none;
}

.notify-icon {
    border-radius: 10px;
}

.notify-toast.compact .notify-icon {
    border-radius: 6px;
}

.notify-app {
    font-size: 11px;
    font-weight: 600;
    color: @cc_fg_muted;
}

.notify-toast.compact .notify-app {
    font-size: 10.5px;
    font-weight: 500;
}

.notify-summary {
    font-size: 13px;
    font-weight: 700;
    color: @cc_fg_bright;
}

.notify-toast.compact .notify-summary {
    font-size: 12.5px;
    font-weight: 600;
}

.notify-body {
    font-size: 12px;
    font-weight: 400;
    color: @cc_fg_subtle;
}

.notify-toast.compact .notify-body {
    font-size: 11.5px;
}

.notify-close-btn {
    background: transparent;
    background-image: none;
    box-shadow: none;
    border: none;
    border-radius: 8px;
    color: @cc_fg_muted;
    min-width: 22px;
    min-height: 22px;
    padding: 0 4px;
    font-size: 12px;
    font-weight: 700;
}

.notify-toast.compact .notify-close-btn {
    border-radius: 5px;
    min-width: 18px;
    min-height: 18px;
    padding: 0 3px;
    font-size: 11px;
}

.notify-close-btn:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.notify-progress trough {
    background-color: @cc_slider_trough;
    border-radius: 4px;
    min-height: 5px;
    border: none;
}

.notify-progress progress {
    background-color: @cc_slider_fill;
    border-radius: 4px;
    min-height: 5px;
}

.notify-action-btn {
    background-color: @cc_surface;
    background-image: none;
    box-shadow: none;
    border: 1px solid @cc_line;
    border-radius: 10px;
    color: @cc_fg;
    font-size: 11.5px;
    font-weight: 600;
    padding: 5px 10px;
    min-height: 26px;
}

.notify-toast.compact .notify-action-btn {
    border-radius: 6px;
    font-size: 11px;
    padding: 3px 8px;
    min-height: 22px;
}

.notify-action-btn:hover {
    background-color: @cc_primary_bg;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}
"#;

fn fallback_vars(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => DRAGON_VARS,
        ThemeMode::Light => LOTUS_VARS,
    }
}

/// Assembles the full notification CSS from optional `theme-vars.css` and `appearance.css`
/// strings, falling back to built-in Dragon (dark) or Lotus (light) tokens.
pub fn build_notify_css(
    vars_css: Option<&str>,
    appearance_css: Option<&str>,
    mode: ThemeMode,
) -> String {
    let vars = match vars_css {
        Some(v) if !v.trim().is_empty() => v,
        _ => fallback_vars(mode),
    };
    match appearance_css {
        Some(app) if !app.trim().is_empty() => format!("{vars}\n{NOTIFY_CSS_RULES}\n{app}"),
        _ => format!("{vars}\n{NOTIFY_CSS_RULES}"),
    }
}

/// Reads theme tokens and `appearance.css` off the GTK main thread via `gio::spawn_blocking`,
/// then applies dark/light preference and CSS on the GTK main thread.
pub fn reload_theme_async(provider: CssProvider) {
    glib::spawn_future_local(async move {
        let Ok((mode, css)) = gio::spawn_blocking(|| {
            let mode = detect_theme();
            let vars = inerium_theme::read_theme_vars_css();
            let appearance = inerium_theme::read_appearance_css();
            let css = build_notify_css(vars.as_deref(), appearance.as_deref(), mode);
            (mode, css)
        })
        .await
        else {
            return;
        };

        if let Some(settings) = gtk4::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(mode == ThemeMode::Dark);
        }
        provider.load_from_data(&css);
    });
}

/// Keeps directory monitors alive for `~/.config/inerium/` and `~/.config/inerium/generated/`,
/// cancelling pending debounced reloads and monitors on drop.
pub struct ThemeWatcher {
    monitors: Rc<RefCell<Vec<gio::FileMonitor>>>,
    pending_source: Rc<RefCell<Option<glib::SourceId>>>,
}

impl ThemeWatcher {
    /// Starts watching `~/.config/inerium/` (`theme-vars.css`, `appearance.css`, `current.json`)
    /// and `~/.config/inerium/generated/` (`theme-vars.css`, `appearance.css`) with a 120 ms debounce.
    pub fn start(provider: CssProvider) -> Option<Self> {
        let config_dir: PathBuf = inerium_theme::loader::config_root().join("inerium");
        let gdir = gio::File::for_path(&config_dir);
        let monitor = gdir
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok()?;

        let monitors = Rc::new(RefCell::new(vec![monitor.clone()]));
        let pending_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

        let pending_for_root = Rc::clone(&pending_source);
        let provider_for_root = provider.clone();
        monitor.connect_changed(move |_, file, other_file, event| {
            if !is_relevant_monitor_event(event) {
                return;
            }
            if is_root_theme_file(file) || other_file.is_some_and(is_root_theme_file) {
                schedule_theme_reload(&pending_for_root, &provider_for_root);
            }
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
                    if is_generated_theme_file(file)
                        || other_file.is_some_and(is_generated_theme_file)
                    {
                        schedule_theme_reload(&pending_for_gen, &provider);
                    }
                });
                monitors_rc.borrow_mut().push(gen_monitor);
            }
        });

        Some(Self {
            monitors,
            pending_source,
        })
    }
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        if let Some(source_id) = self.pending_source.borrow_mut().take() {
            source_id.remove();
        }
        let monitors: Vec<gio::FileMonitor> = self.monitors.borrow_mut().drain(..).collect();
        for monitor in monitors {
            monitor.cancel();
        }
    }
}

fn schedule_theme_reload(
    pending: &Rc<RefCell<Option<glib::SourceId>>>,
    provider: &CssProvider,
) {
    if let Some(source_id) = pending.borrow_mut().take() {
        source_id.remove();
    }

    let pending_clone = Rc::clone(pending);
    let provider_clone = provider.clone();
    let source_id = glib::timeout_add_local_once(
        Duration::from_millis(RELOAD_DEBOUNCE_MS),
        move || {
            *pending_clone.borrow_mut() = None;
            reload_theme_async(provider_clone);
        },
    );
    *pending.borrow_mut() = Some(source_id);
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

fn is_root_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css")
            || name == Path::new("appearance.css")
            || name == Path::new("current.json")
    })
}

fn is_generated_theme_file(file: &gio::File) -> bool {
    file.basename().is_some_and(|name| {
        name == Path::new("theme-vars.css") || name == Path::new("appearance.css")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_notify_css_uses_dark_and_light_fallbacks() {
        let dark = build_notify_css(None, None, ThemeMode::Dark);
        assert!(dark.contains(DRAGON_VARS));
        assert!(dark.contains(".notify-toast"));

        let light = build_notify_css(Some("   "), Some(""), ThemeMode::Light);
        assert!(light.contains(LOTUS_VARS));
        assert!(light.contains(".notify-toast"));
    }

    #[test]
    fn build_notify_css_includes_custom_vars_and_appearance() {
        let custom_vars = "@define-color cc_bg #112233;";
        let custom_app = ".notify-toast { border-radius: 8px; }";
        let css = build_notify_css(Some(custom_vars), Some(custom_app), ThemeMode::Dark);

        assert!(css.starts_with(custom_vars));
        assert!(css.contains(NOTIFY_CSS_RULES));
        assert!(css.ends_with(custom_app));
        assert!(!css.contains(DRAGON_VARS));
    }
}
