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
mod modules;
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
    modules: Option<Rc<modules::BarModules>>,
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

        let bar_modules = modules::BarModules::new(app.clone());
        bar_modules.sync_config(&bar_cfg);
        let modules_attach = Rc::clone(&bar_modules);
        let manager = monitors::MonitorManager::new(app.clone(), bar_cfg, move |ctx| {
            modules_attach.attach_window(ctx);
        })
        .map(Rc::new);

        let manager_for_ipc = manager.as_ref().map(Rc::downgrade);
        let modules_for_ipc = Rc::downgrade(&bar_modules);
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
                            if let Some(mods) = modules_for_ipc.upgrade() {
                                mods.sync_config(&new_cfg);
                            }
                            if let Some(mgr) = manager_for_ipc.as_ref().and_then(Weak::upgrade) {
                                mgr.reload_config(new_cfg);
                            }
                        }
                    }
                    ipc::BarIpcCommand::ReloadTheme | ipc::BarIpcCommand::ReloadAppearance => {
                        if let Some(ref p) = providers_for_ipc {
                            theme::reload_theme_async(p.clone());
                        }
                    }
                    ipc::BarIpcCommand::ReloadLocale => {
                        inerium_i18n::Lang::reinit();
                        if let Some(mods) = modules_for_ipc.upgrade() {
                            mods.refresh_locale();
                        }
                    }
                    ipc::BarIpcCommand::Hide(output) => {
                        if let Some(mgr) = manager_for_ipc.as_ref().and_then(Weak::upgrade) {
                            mgr.set_visible(output.as_deref(), false);
                        }
                    }
                    ipc::BarIpcCommand::Show(output) => {
                        if let Some(mgr) = manager_for_ipc.as_ref().and_then(Weak::upgrade) {
                            mgr.set_visible(output.as_deref(), true);
                        }
                    }
                    ipc::BarIpcCommand::Toggle(output) => {
                        if let Some(mgr) = manager_for_ipc.as_ref().and_then(Weak::upgrade) {
                            mgr.toggle_visible(output.as_deref());
                        }
                    }
                    ipc::BarIpcCommand::Signal(sig) => {
                        if let Some(mods) = modules_for_ipc.upgrade() {
                            mods.handle_signal(&sig);
                        }
                    }
                    ipc::BarIpcCommand::Refresh(module) => {
                        if let Some(mods) = modules_for_ipc.upgrade() {
                            mods.handle_refresh(&module);
                        }
                    }
                }
            }
        });

        let mut st = state_activate.borrow_mut();
        st.hold_guard = Some(hold_guard);
        st.theme_watcher = watcher;
        st.ipc_server = ipc_server;
        st.modules = Some(bar_modules);
        st.monitor_manager = manager;
    });

    let state_shutdown = Rc::clone(&state);
    app.connect_shutdown(move |_| {
        let mut st = state_shutdown.borrow_mut();
        st.ipc_server = None;
        st.theme_watcher = None;
        st.monitor_manager = None;
        st.modules = None;
        st.theme_providers = None;
        st.hold_guard = None;
    });

    app.run()
}
