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
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};

use gio::prelude::*;
use gtk4::Application;

mod clock;
mod ipc;
mod monitors;
mod theme;
mod tray;
mod workspaces;

#[derive(Default)]
struct BarState {
    hold_guard: Option<gio::ApplicationHoldGuard>,
    theme_providers: Option<theme::ThemeProviders>,
    theme_watcher: Option<theme::ThemeWatcher>,
    ipc_server: Option<ipc::BarIpcServer>,
    workspaces: Option<Rc<workspaces::WorkspacesController>>,
    clock: Option<Rc<clock::ClockController>>,
    tray: Option<Rc<tray::TrayController>>,
    monitor_manager: Option<Rc<monitors::MonitorManager>>,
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
        let base_css = theme::get_theme_css(mode);
        let user_css = theme::read_user_bar_css();

        let providers = theme::ThemeProviders::new();
        theme::apply_theme_to_gtk(&providers, mode, &base_css, user_css.as_deref());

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

        let mut st = state_startup.borrow_mut();
        st.theme_providers = Some(providers);
    });

    let state_activate = Rc::clone(&state);
    app.connect_activate(move |app| {
        static ACTIVATED: AtomicBool = AtomicBool::new(false);
        if ACTIVATED.swap(true, Ordering::SeqCst) {
            return;
        }

        let hold_guard = app.hold();
        let (bar_cfg, cfg_err) = inerium_tools::bar::load_bar_config();
        if let Some(err) = cfg_err {
            ipc::notify_bar_error("Inerium Bar Config Error", &err);
        }

        let (ipc_tx, ipc_rx) = async_channel::unbounded::<ipc::BarIpcCommand>();
        let ipc_server = ipc::BarIpcServer::start(ipc_tx.clone());

        let providers = state_activate.borrow().theme_providers.clone();
        let watcher = providers
            .as_ref()
            .and_then(|p| theme::start_theme_watcher(p.clone(), ipc_tx));

        let ws_controller = Rc::new(workspaces::WorkspacesController::new());
        let ws_attach = Rc::clone(&ws_controller);
        let clock_controller = clock::ClockController::new(app.clone());
        let clock_attach = Rc::clone(&clock_controller);
        let tray_controller = tray::TrayController::new();
        let tray_attach = Rc::clone(&tray_controller);
        let manager = monitors::MonitorManager::new(app.clone(), bar_cfg, move |ctx| {
            ws_attach.attach(&ctx.connector, &ctx.left_box);
            clock_attach.attach(&ctx.monitor, &ctx.center_box);
            tray_attach.attach(&ctx.window, &ctx.monitor, &ctx.right_box);
        })
        .map(Rc::new);

        let manager_for_ipc = manager.as_ref().map(Rc::downgrade);
        let providers_for_ipc = providers.clone();
        glib::spawn_future_local(async move {
            while let Ok(cmd) = ipc_rx.recv().await {
                match cmd {
                    ipc::BarIpcCommand::ReloadBar => {
                        let (cfg_tx, cfg_rx) = async_channel::bounded(1);
                        std::thread::spawn(move || {
                            let res = inerium_tools::bar::load_bar_config();
                            let _ = cfg_tx.send_blocking(res);
                        });
                        if let Ok((new_cfg, err_opt)) = cfg_rx.recv().await {
                            if let Some(err) = err_opt {
                                ipc::notify_bar_error("Inerium Bar Config Error", &err);
                            }
                            if let Some(mgr) = manager_for_ipc.as_ref().and_then(Weak::upgrade) {
                                mgr.reload_config(new_cfg);
                            }
                        }
                    }
                    ipc::BarIpcCommand::ReloadTheme => {
                        if let Some(ref p) = providers_for_ipc {
                            theme::reload_theme_async(p.clone());
                        }
                    }
                    ipc::BarIpcCommand::ReloadLocale => {
                        // Module label refresh will be wired in 3B.2B+.
                        inerium_i18n::Lang::reinit();
                    }
                    ipc::BarIpcCommand::Signal(_) | ipc::BarIpcCommand::Refresh(_) => {
                        // Handled by custom/builtin module registry in 3B.4–3B.6.
                    }
                }
            }
        });

        let mut st = state_activate.borrow_mut();
        st.hold_guard = Some(hold_guard);
        st.theme_watcher = watcher;
        st.ipc_server = ipc_server;
        st.workspaces = Some(ws_controller);
        st.clock = Some(clock_controller);
        st.tray = Some(tray_controller);
        st.monitor_manager = manager;
    });

    let state_shutdown = Rc::clone(&state);
    app.connect_shutdown(move |_| {
        let mut st = state_shutdown.borrow_mut();
        st.ipc_server = None;
        st.theme_watcher = None;
        st.tray = None;
        st.monitor_manager = None;
        st.clock = None;
        st.workspaces = None;
        st.theme_providers = None;
        st.hold_guard = None;
    });

    app.run()
}
