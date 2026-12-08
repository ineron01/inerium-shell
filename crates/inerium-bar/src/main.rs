#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use gio::prelude::*;
use gtk4::{Application, CssProvider};

mod clock;
mod monitors;
mod theme;
mod tray;
mod workspaces;

#[derive(Default)]
struct BarState {
    hold_guard: Option<gio::ApplicationHoldGuard>,
    css_provider: Option<CssProvider>,
    theme_watcher: Option<theme::ThemeWatcher>,
    workspaces: Option<Rc<workspaces::WorkspacesController>>,
    clock: Option<Rc<clock::ClockController>>,
    tray: Option<Rc<tray::TrayController>>,
    monitor_manager: Option<monitors::MonitorManager>,
}

fn main() -> glib::ExitCode {
    // Isolate bar styling from external GTK_THEME overrides, and default to Cairo renderer
    // to keep PSS/RSS low unless the user explicitly overrides GSK_RENDERER.
    // SAFETY: Called on the main thread before spawning any threads or initializing GTK.
    unsafe {
        std::env::remove_var("GTK_THEME");
        if std::env::var_os("GSK_RENDERER").is_none() {
            std::env::set_var("GSK_RENDERER", "cairo");
        }
    }

    let app = Application::builder()
        .application_id("org.inerium.bar")
        .build();

    let state = Rc::new(RefCell::new(BarState::default()));

    let state_startup = Rc::clone(&state);
    app.connect_startup(move |_| {
        let mode = theme::detect_theme();
        let css = theme::get_theme_css(mode);

        let provider = CssProvider::new();
        theme::apply_theme_to_gtk(&provider, mode, &css);

        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 100,
            );
        }

        let watcher = theme::start_theme_watcher(provider.clone());
        let mut st = state_startup.borrow_mut();
        st.css_provider = Some(provider);
        st.theme_watcher = watcher;
    });

    let state_activate = Rc::clone(&state);
    app.connect_activate(move |app| {
        static ACTIVATED: AtomicBool = AtomicBool::new(false);
        if ACTIVATED.swap(true, Ordering::SeqCst) {
            return;
        }

        let hold_guard = app.hold();
        let ws_controller = Rc::new(workspaces::WorkspacesController::new());
        let ws_attach = Rc::clone(&ws_controller);
        let clock_controller = clock::ClockController::new(app.clone());
        let clock_attach = Rc::clone(&clock_controller);
        let tray_controller = tray::TrayController::new();
        let tray_attach = Rc::clone(&tray_controller);
        let manager = monitors::MonitorManager::new(app.clone(), move |ctx| {
            ws_attach.attach(&ctx.connector, &ctx.left_box);
            clock_attach.attach(&ctx.monitor, &ctx.center_box);
            tray_attach.attach(&ctx.window, &ctx.monitor, &ctx.right_box);
        });

        let mut st = state_activate.borrow_mut();
        st.hold_guard = Some(hold_guard);
        st.workspaces = Some(ws_controller);
        st.clock = Some(clock_controller);
        st.tray = Some(tray_controller);
        st.monitor_manager = manager;
    });

    let state_shutdown = Rc::clone(&state);
    app.connect_shutdown(move |_| {
        let mut st = state_shutdown.borrow_mut();
        st.tray = None;
        st.monitor_manager = None;
        st.clock = None;
        st.workspaces = None;
        st.theme_watcher = None;
        st.css_provider = None;
        st.hold_guard = None;
    });

    app.run()
}
