use std::cell::RefCell;

use gio::prelude::*;

thread_local! {
    static CSS_PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
    static LISTENERS: RefCell<Vec<Box<dyn Fn() -> bool>>> = const { RefCell::new(Vec::new()) };
    static FILE_MONITORS: RefCell<Vec<gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
    static DEBOUNCE_SOURCE: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
}

fn config_inerium_dir() -> std::path::PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return std::path::PathBuf::from(xdg).join("inerium");
    }
    let home = std::env::var("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    home.join(".config/inerium")
}

pub use inerium_theme::{
    is_dark_theme,
    DRAGON_VARS as FALLBACK_DRAGON_VARS, LOTUS_VARS as FALLBACK_LIGHT_VARS,
    THEME_ALIASES,
};

pub fn get_setup_css() -> String {
    let is_dark = is_dark_theme();
    let vars = inerium_theme::read_theme_vars_css().unwrap_or_else(|| {
        if is_dark {
            FALLBACK_DRAGON_VARS.to_string()
        } else {
            FALLBACK_LIGHT_VARS.to_string()
        }
    });
    let mut css = format!("{vars}\n{THEME_ALIASES}\n{SETUP_CSS_RULES}");
    if let Some(app_css) = inerium_theme::read_appearance_css()
        && !app_css.trim().is_empty()
    {
        css.push('\n');
        css.push_str(&app_css);
    }
    css
}

fn is_relevant_monitor_event(event: gio::FileMonitorEvent) -> bool {
    matches!(
        event,
        gio::FileMonitorEvent::Changed
            | gio::FileMonitorEvent::Created
            | gio::FileMonitorEvent::ChangesDoneHint
            | gio::FileMonitorEvent::MovedIn
            | gio::FileMonitorEvent::Renamed
    )
}

fn schedule_settings_reload() {
    DEBOUNCE_SOURCE.with(|cell| {
        if let Some(id) = cell.borrow_mut().take() {
            id.remove();
        }
        let new_id = glib::timeout_add_local_once(std::time::Duration::from_millis(120), || {
            DEBOUNCE_SOURCE.with(|c| {
                *c.borrow_mut() = None;
            });
            reload_theme();
        });
        *cell.borrow_mut() = Some(new_id);
    });
}

pub fn init_theme(provider: &gtk4::CssProvider) {
    CSS_PROVIDER.with(|p| {
        *p.borrow_mut() = Some(provider.clone());
    });
    apply_theme(provider);

    FILE_MONITORS.with(|m| {
        let old: Vec<gio::FileMonitor> = m.borrow_mut().drain(..).collect();
        for mon in old {
            mon.cancel();
        }
    });

    let cfg_dir = gio::File::for_path(config_inerium_dir());
    if let Ok(mon) =
        cfg_dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    {
        mon.connect_changed(move |_, file, other_file, event| {
            let is_theme_file = |f: &gio::File| {
                f.basename()
                    .is_some_and(|n| matches!(n.to_string_lossy().as_ref(), "theme-vars.css" | "current.json"))
            };
            if is_relevant_monitor_event(event)
                && (is_theme_file(file) || other_file.is_some_and(is_theme_file))
            {
                schedule_settings_reload();
            }
        });
        FILE_MONITORS.with(|m| {
            m.borrow_mut().push(mon);
        });
    }

    glib::MainContext::default().spawn_local(async {
        let Ok(gen_dir) = gio::spawn_blocking(|| {
            let dir = inerium_theme::generated_dir();
            let _ = std::fs::create_dir_all(&dir);
            dir
        })
        .await
        else {
            return;
        };
        let gdir = gio::File::for_path(&gen_dir);
        if let Ok(gen_mon) =
            gdir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        {
            gen_mon.connect_changed(move |_, file, other_file, event| {
                let is_vars = |f: &gio::File| {
                    f.basename()
                        .is_some_and(|n| n == std::path::Path::new("theme-vars.css"))
                };
                if is_relevant_monitor_event(event)
                    && (is_vars(file) || other_file.is_some_and(is_vars))
                {
                    schedule_settings_reload();
                }
            });
            FILE_MONITORS.with(|m| {
                m.borrow_mut().push(gen_mon);
            });
        }
    });
}

pub fn apply_theme(provider: &gtk4::CssProvider) {
    let is_dark = is_dark_theme();
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(is_dark);
    }
    provider.load_from_data(&get_setup_css());
    notify_theme_changed();
}

pub fn reload_theme() {
    CSS_PROVIDER.with(|p| {
        if let Some(ref provider) = *p.borrow() {
            apply_theme(provider);
        }
    });
}

pub fn add_theme_listener<F: Fn() -> bool + 'static>(f: F) {
    LISTENERS.with(|l| l.borrow_mut().push(Box::new(f)));
}

fn notify_theme_changed() {
    LISTENERS.with(|l| {
        l.borrow_mut().retain(|listener| listener());
    });
}

pub const SETUP_CSS_RULES: &str = r#"
window {
    font-family: "Inter", "JetBrainsMono Nerd Font", sans-serif, monospace;
}

window.setup-window {
    background-color: @cc_bg;
    color: @cc_fg;
}

.setup-shell {
    background-color: @cc_bg;
    color: @cc_fg;
    padding: 12px 14px 12px 14px;
}

.setup-header {
    padding-bottom: 12px;
    border-bottom: 1px solid @cc_line;
}

.setup-brand-ico {
    min-width: 38px;
    min-height: 38px;
    border-radius: 11px;
    background-color: @cc_primary_bg;
    border: 1px solid @cc_primary_border;
    color: @cc_primary;
    font-size: 18px;
}

.setup-title {
    font-size: 16px;
    font-weight: 800;
    color: @cc_fg_bright;
}

.setup-subtitle {
    font-size: 11.5px;
    color: @cc_fg_muted;
}

/* Left Sidebar Navigation */
.setup-sidebar {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 14px;
    padding: 8px;
}

.sidebar-btn {
    min-height: 36px;
    padding: 8px 12px;
    border-radius: 9px;
    border: 1px solid transparent;
    background-image: none;
    background-color: transparent;
    box-shadow: none;
    color: @cc_fg_subtle;
    font-size: 12px;
    font-weight: 600;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
}

.sidebar-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.sidebar-btn.active {
    background-image: none;
    background-color: @cc_primary_bg;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}

.setup-badge {
    min-width: 18px;
    min-height: 18px;
    padding: 0 6px;
    border-radius: 99px;
    background-color: @cc_amber_bg;
    border: 1px solid @cc_amber_border;
    color: @cc_amber;
    font-size: 10.5px;
    font-weight: 700;
}

/* Cards & Sections */
.setup-card {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 14px;
    padding: 12px 14px;
}

.setup-subcard {
    background-color: @cc_surface_active;
    border: 1px solid @cc_line;
    border-radius: 12px;
    padding: 12px 14px;
}

.section-label {
    font-size: 11px;
    font-weight: 700;
    color: @cc_fg_muted;
    letter-spacing: 0.8px;
}

.card-title {
    font-size: 13.5px;
    font-weight: 700;
    color: @cc_fg_bright;
}

.card-meta {
    font-size: 11.5px;
    color: @cc_fg_subtle;
}

.card-muted {
    font-size: 11px;
    color: @cc_fg_muted;
}

/* Buttons */
.btn-primary {
    min-height: 34px;
    padding: 6px 14px;
    border-radius: 10px;
    border: 1px solid @cc_primary_border;
    background-image: none;
    background-color: @cc_primary;
    box-shadow: none;
    color: @cc_fg_on_accent;
    font-size: 12px;
    font-weight: 700;
}
.btn-primary label {
    color: @cc_fg_on_accent;
}
.btn-primary:hover {
    background-image: none;
    opacity: 0.9;
}
.btn-primary:disabled {
    opacity: 0.55;
}

.btn-secondary {
    min-height: 34px;
    padding: 6px 14px;
    border-radius: 10px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_surface_hover;
    box-shadow: none;
    color: @cc_fg;
    font-size: 12px;
    font-weight: 600;
}
.btn-secondary:hover {
    background-image: none;
    background-color: @cc_surface_active;
    color: @cc_fg_bright;
}

.flat-btn {
    min-height: 30px;
    padding: 4px 10px;
    border-radius: 8px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: transparent;
    box-shadow: none;
    color: @cc_fg;
    font-size: 12px;
    font-weight: 600;
}
.flat-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

.btn-danger {
    min-height: 34px;
    padding: 6px 14px;
    border-radius: 10px;
    border: 1px solid @cc_red_border;
    background-image: none;
    background-color: @cc_red_bg;
    box-shadow: none;
    color: @cc_red;
    font-size: 12px;
    font-weight: 600;
}
.btn-danger label {
    color: @cc_red;
}
.btn-danger:hover {
    background-image: none;
    background-color: @cc_red;
    color: @cc_fg_on_accent;
}
.btn-danger:hover label {
    color: @cc_fg_on_accent;
}

.seg-group {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 3px;
}

.seg-btn {
    min-height: 28px;
    min-width: 30px;
    padding: 4px 10px;
    border-radius: 8px;
    border: none;
    background-image: none;
    background-color: transparent;
    box-shadow: none;
    color: @cc_fg_subtle;
    font-size: 12px;
    font-weight: 600;
}
.seg-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}
.seg-btn.active {
    background-image: none;
    background-color: @cc_primary_bg;
    color: @cc_fg_bright;
}
.ws-seg-btn {
    min-width: 20px;
    padding: 4px 6px;
}

/* Inputs & Dropdowns */
entry.setup-entry {
    min-height: 34px;
    padding: 0 10px;
    border-radius: 9px;
    background-color: @cc_bg;
    background-image: none;
    color: @cc_fg_bright;
    border: 1px solid @cc_line;
    box-shadow: none;
    font-size: 12px;
}
entry.setup-entry:focus-within {
    border-color: @cc_primary;
}

dropdown.setup-dropdown > button {
    min-height: 34px;
    padding: 4px 10px;
    border-radius: 9px;
    background-color: @cc_bg;
    background-image: none;
    color: @cc_fg_bright;
    border: 1px solid @cc_line;
    box-shadow: none;
    font-size: 12px;
}
dropdown.setup-dropdown > button:hover {
    background-image: none;
    border-color: @cc_line_light;
}

spinbutton.setup-spin {
    min-height: 32px;
    border-radius: 9px;
    background-color: @cc_bg;
    background-image: none;
    color: @cc_fg_bright;
    border: 1px solid @cc_line;
    box-shadow: none;
    font-size: 12px;
}
spinbutton.setup-spin:focus-within {
    border-color: @cc_primary;
}
spinbutton.setup-spin > text {
    background-color: transparent;
    color: @cc_fg_bright;
    padding: 0 8px;
    min-width: 44px;
}
spinbutton.setup-spin > button {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    color: @cc_fg_subtle;
    min-width: 26px;
}
spinbutton.setup-spin > button:hover {
    background-color: @cc_surface_hover;
    color: @cc_fg_bright;
}

popover.background > contents {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 10px;
    color: @cc_fg;
}

switch {
    background-image: none;
    background-color: @cc_surface_hover;
    border: 1px solid @cc_line_light;
    border-radius: 99px;
    padding: 0;
    min-width: 44px;
    min-height: 24px;
}
switch:hover {
    background-color: @cc_surface_active;
}
switch:checked {
    background-image: none;
    background-color: @cc_primary;
    border-color: @cc_primary;
}
switch slider {
    background-image: none;
    background-color: @cc_fg_muted;
    border: none;
    box-shadow: none;
    border-radius: 99px;
    margin: 2px;
    min-width: 18px;
    min-height: 18px;
}
switch:checked slider {
    background-color: @cc_fg_on_accent;
}

scrollbar {
    background-color: transparent;
    border: none;
}
scrollbar trough {
    background-color: transparent;
    border: none;
}
scrollbar.vertical slider {
    min-width: 6px;
    border-radius: 99px;
    background-color: @cc_surface_active;
}
scrollbar.horizontal slider {
    min-height: 6px;
    border-radius: 99px;
    background-color: @cc_surface_active;
}
scrollbar slider:hover {
    background-color: @cc_primary;
}

/* Wallpaper Cards */
.wall-card {
    background-color: @cc_surface;
    background-image: none;
    border: 1px solid @cc_line;
    border-radius: 12px;
    padding: 6px;
    box-shadow: none;
}
.wall-card:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
}
.wall-card.active {
    background-image: none;
    border: 2px solid @cc_primary;
    background-color: @cc_primary_bg;
}
.wall-thumb {
    border-radius: 8px;
}
.wall-name {
    font-size: 10.5px;
    color: @cc_fg;
}
.wall-delete-btn {
    min-width: 22px;
    min-height: 22px;
    padding: 0;
    margin: 4px;
    border-radius: 99px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    color: @cc_fg_muted;
    font-size: 11px;
    font-weight: 700;
}
.wall-delete-btn:hover {
    background-image: none;
    background-color: @cc_red;
    border-color: @cc_red_border;
    color: @cc_fg_on_accent;
}

/* Background Studio & Night Light */
.bg-preview-frame {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 10px;
}
.bg-preset-chip {
    min-height: 26px;
    padding: 2px 10px;
    border-radius: 99px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    color: @cc_fg_subtle;
    font-size: 11px;
    font-weight: 600;
}
.bg-preset-chip:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}
.bg-stop-chip {
    padding: 4px 6px;
    border-radius: 9px;
    background-color: @cc_bg;
    border: 1px solid @cc_line;
}
.bg-stop-chip.selected {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}
.nl-temp-badge {
    font-size: 11.5px;
    font-weight: 700;
    color: @cc_amber;
}

/* Monitor Layout Preview */
.layout-preview {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 8px 12px;
}
.mon-box {
    background-color: @cc_blue_bg;
    border: 1px solid @cc_blue_border;
    border-radius: 8px;
    padding: 6px 10px;
}
.mon-box.focused {
    background-color: @cc_primary_bg;
    border-color: @cc_primary_border;
}

/* Status Pills */
.pill {
    padding: 3px 9px;
    border-radius: 99px;
    font-size: 10.5px;
    font-weight: 700;
}
.pill-ok {
    background-color: @cc_green_bg;
    border: 1px solid @cc_green_border;
    color: @cc_green;
}
.pill-pending {
    background-color: @cc_amber_bg;
    border: 1px solid @cc_amber_border;
    color: @cc_amber;
}
.pill-deferred {
    background-color: @cc_line;
    border: 1px solid @cc_line;
    color: @cc_fg_subtle;
}

/* Sliders */
scale trough {
    min-height: 6px;
    border-radius: 99px;
    background-color: @cc_slider_trough;
}
scale highlight {
    border-radius: 99px;
    background-color: @cc_slider_fill;
}
scale slider {
    min-width: 14px;
    min-height: 14px;
    margin: -5px;
    border-radius: 99px;
    background-color: @cc_slider_thumb;
    border: none;
    box-shadow: none;
}

.check-output {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 10px 12px;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 11px;
    color: @cc_fg;
}

/* Footer & Toast */
.setup-footer {
    padding-top: 10px;
    border-top: 1px solid @cc_line;
}
.status-msg {
    font-size: 11.5px;
    color: @cc_amber;
}
.status-msg.ok {
    color: @cc_green;
}
.status-msg.err {
    color: @cc_red;
}

/* Active Keybindings Card */
.kbd-search {
    min-height: 32px;
    padding: 4px 10px;
    border-radius: 9px;
    border: 1px solid @cc_line;
    background-color: @cc_bg;
    color: @cc_fg_bright;
    font-size: 11.5px;
}
.kbd-row {
    padding: 5px 8px;
    border-radius: 8px;
    background-color: @cc_surface_active;
    border: 1px solid @cc_line;
}
.kbd-row:hover {
    background-color: @cc_surface_hover;
}
.kbd-pill {
    padding: 2px 8px;
    border-radius: 6px;
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    color: @cc_fg_bright;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 10.5px;
    font-weight: 700;
}
.kbd-badge {
    padding: 1px 6px;
    border-radius: 99px;
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    color: @cc_fg_muted;
    font-size: 10px;
    font-weight: 600;
}
.kbd-badge-modified {
    background-color: @cc_amber_bg;
    border-color: @cc_amber_border;
    color: @cc_amber;
}
.kbd-badge-custom {
    background-color: @cc_primary_bg;
    border-color: @cc_primary_border;
    color: @cc_primary;
}
.kbd-capture-recording {
    background-image: none;
    background-color: @cc_primary_bg;
    border-color: @cc_primary;
    color: @cc_fg_bright;
}
.kbd-conflict-warn {
    padding: 6px 10px;
    border-radius: 8px;
    background-color: @cc_amber_bg;
    border: 1px solid @cc_amber_border;
    color: @cc_amber;
    font-size: 11px;
    font-weight: 600;
}
.kbd-action-btn {
    min-width: 24px;
    min-height: 24px;
    padding: 2px 6px;
    border-radius: 6px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    color: @cc_fg;
    font-size: 11px;
}
.kbd-action-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}
.kbd-action-btn:disabled {
    opacity: 0.4;
}
.kbd-action-btn.active {
    background-color: @cc_primary_bg;
    border-color: @cc_primary_border;
    color: @cc_primary;
    font-weight: 700;
}
.kbd-action-btn.btn-danger {
    background-color: @cc_red_bg;
    border-color: @cc_red_border;
    color: @cc_red;
}
.kbd-action-btn.btn-danger:hover {
    background-color: @cc_red;
    border-color: @cc_red_border;
    color: @cc_fg_on_accent;
}

/* Panel Tab */
.panel-warn-banner {
    background-color: @cc_amber_bg;
    border: 1px solid @cc_amber_border;
    border-radius: 10px;
    padding: 8px 12px;
    color: @cc_amber;
    font-size: 11.5px;
    font-weight: 600;
}
.panel-zone-btn {
    min-height: 24px;
    min-width: 24px;
    padding: 2px 6px;
    border-radius: 6px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    color: @cc_fg;
    font-size: 11px;
    font-weight: 700;
}
.panel-zone-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}
.panel-zone-btn:disabled {
    opacity: 0.4;
}
.panel-dnd-bar {
    background-color: @cc_bg;
    border: 1px solid @cc_line;
    border-radius: 12px;
    padding: 8px;
}
.panel-dnd-bar-vertical {
    padding: 10px;
}
.panel-dnd-zone {
    background-color: @cc_surface_active;
    border: 1px solid @cc_line;
    border-radius: 10px;
    padding: 8px;
    min-height: 68px;
    transition: border-color 140ms ease, background-color 140ms ease;
}
.panel-dnd-zone.drop-hover {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}
.panel-dnd-chip {
    padding: 4px 8px;
    border-radius: 8px;
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    transition: border-color 120ms ease, background-color 120ms ease, opacity 120ms ease;
}
.panel-dnd-chip:hover {
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
}
.panel-dnd-chip.dragging {
    opacity: 0.45;
    border-color: @cc_primary;
}
.panel-dnd-chip.drop-hover {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}
.panel-dnd-chip-spacer {
    background-color: @cc_bg;
}
.panel-dnd-grip {
    color: @cc_fg_muted;
    font-size: 12px;
    padding-right: 2px;
}
.panel-dnd-remove {
    min-height: 20px;
    min-width: 20px;
    padding: 0 4px;
    font-size: 10px;
    border-radius: 6px;
}
.panel-dnd-remove:hover {
    background-color: @cc_red_bg;
    border-color: @cc_red_border;
    color: @cc_red;
}
.cc-dnd-section {
    transition: border-color 140ms ease, background-color 140ms ease, opacity 120ms ease;
}
.cc-dnd-section.dragging {
    opacity: 0.45;
    border-color: @cc_primary;
}
.cc-dnd-section.drop-hover {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}
.cc-dnd-tile {
    padding: 6px 8px;
    border-radius: 9px;
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    transition: border-color 120ms ease, background-color 120ms ease, opacity 120ms ease;
}
.cc-dnd-tile:hover {
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
}
.cc-dnd-tile.dragging {
    opacity: 0.45;
    border-color: @cc_primary;
}
.cc-dnd-tile.drop-hover {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}
.cc-dnd-tile-disabled {
    opacity: 0.6;
}

/* Custom Color Picker */
.color-picker-btn {
    min-height: 28px;
    padding: 3px 4px;
    border-radius: 8px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    transition: border-color 140ms ease, background-color 140ms ease;
}
.color-picker-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
}
.color-picker-btn:disabled {
    opacity: 0.45;
}
.color-picker-btn.drop-hover {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}

.color-eyedropper-btn {
    min-width: 30px;
    min-height: 30px;
    padding: 0 6px;
    border-radius: 8px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    color: @cc_fg_subtle;
    font-size: 14px;
}
.color-eyedropper-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary_border;
    color: @cc_fg_bright;
}

.theme-swatch-strip {
    margin-bottom: 4px;
}

.studio-entry-btn {
    padding: 10px 12px;
    border-radius: 10px;
    border: 1px solid @cc_primary_border;
    background-image: none;
    background-color: @cc_primary_bg;
    box-shadow: none;
    color: @cc_fg_bright;
    transition: background-color 140ms ease, border-color 140ms ease;
}
.studio-entry-btn:hover {
    border-color: @cc_primary;
    background-color: @cc_surface_hover;
}
.studio-entry-btn:checked {
    border-color: @cc_primary;
    background-color: @cc_primary_bg;
}

.studio-entry-ico {
    min-width: 30px;
    min-height: 30px;
    border-radius: 8px;
    background-color: @cc_primary;
    color: @cc_fg_on_accent;
    font-size: 15px;
}

.studio-entry-arrow {
    color: @cc_primary;
    font-size: 13px;
    font-weight: 700;
}

popover.color-popover > contents {
    background-color: @cc_surface;
    border: 1px solid @cc_line;
    border-radius: 12px;
    padding: 12px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.28);
}

.color-sv-area {
    border-radius: 8px;
    border: 1px solid @cc_line;
}

.color-hue-area {
    border-radius: 6px;
    border: 1px solid @cc_line;
}

.color-preset-btn {
    min-width: 20px;
    min-height: 20px;
    padding: 2px;
    border-radius: 6px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    transition: border-color 120ms ease, background-color 120ms ease;
}
.color-preset-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary;
}

.custom-preview-pill {
    min-height: 28px;
    padding: 4px 14px;
    border-radius: 10px;
    background-color: @cc_surface;
    border: 1px solid @cc_primary_border;
    color: @cc_fg_bright;
    font-weight: 600;
}

.icon-pick-btn {
    min-width: 28px;
    min-height: 28px;
    padding: 2px;
    border-radius: 7px;
    border: 1px solid @cc_line;
    background-image: none;
    background-color: @cc_bg;
    box-shadow: none;
    color: @cc_fg;
    font-size: 14px;
    transition: border-color 120ms ease, background-color 120ms ease, color 120ms ease;
}
.icon-pick-btn:hover {
    background-image: none;
    background-color: @cc_surface_hover;
    border-color: @cc_primary;
    color: @cc_fg_bright;
}
"#;

#[allow(dead_code)]
pub const SETUP_CSS: &str = SETUP_CSS_RULES;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_setup_css_contains_semantic_tokens() {
        let css = get_setup_css();
        assert!(!css.is_empty());
        assert!(css.contains("@define-color cc_bg"));
        assert!(css.contains("window.setup-window"));
        assert!(css.contains(".setup-card"));
        assert!(css.contains(".btn-primary"));
    }
}
