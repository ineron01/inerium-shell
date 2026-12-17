#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! `inerium-notifyd` — D-Bus notification daemon, IPC server, and GTK4 Layer-Shell toast UI.

pub mod dbus;
pub mod ipc;
pub mod model;
pub mod theme;
pub mod ui;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use gio::prelude::*;
use gtk4::CssProvider;
use inerium_tools::notifications::{NotificationsConfig, notifyd_sock_path};
use tokio::sync::{Mutex, Notify};

use crate::dbus::{BarRefreshNotifier, run_signal_loop, start_dbus_service};
use crate::ipc::{IpcContext, bind_ipc_listener, run_ipc_server};
use crate::model::{
    DaemonSignal, NotifyStore, UiEvent, cleanup_icon_cache_dir, icon_cache_dir,
};
use crate::theme::{ThemeMode, ThemeWatcher, build_notify_css, reload_theme_async};
use crate::ui::ToastManager;

const APP_ID: &str = "org.inerium.notifyd";

/// Handle to the running Tokio/D-Bus/IPC backend thread.
pub struct BackendHandle {
    pub sig_tx: async_channel::Sender<DaemonSignal>,
    shutdown: Arc<Notify>,
    thread: Option<JoinHandle<()>>,
}

impl BackendHandle {
    /// Signals the backend thread to shut down and waits for it to exit.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.sig_tx.try_send(DaemonSignal::Shutdown);
        self.shutdown.notify_waiters();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for BackendHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the Tokio runtime, D-Bus `org.freedesktop.Notifications` service,
/// and `inerium-notifyd.sock` IPC server on a dedicated background thread.
pub fn start_backend(
    ui_tx: async_channel::Sender<UiEvent>,
) -> Result<(BackendHandle, NotificationsConfig), String> {
    let (sig_tx, sig_rx) = async_channel::unbounded::<DaemonSignal>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<NotificationsConfig, String>>(1);
    let shutdown = Arc::new(Notify::new());
    let shutdown_thread = Arc::clone(&shutdown);

    let thread = std::thread::Builder::new()
        .name("notifyd-backend".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("failed to build tokio runtime: {err}")));
                    return;
                }
            };

            rt.block_on(async move {
                let icon_dir = icon_cache_dir();
                cleanup_icon_cache_dir(&icon_dir);

                let sock_path = notifyd_sock_path();
                let listener = match bind_ipc_listener(&sock_path).await {
                    Ok(listener) => listener,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };

                let cfg = inerium_tools::notifications::load_notifications_config();
                let store = Arc::new(Mutex::new(NotifyStore::with_config(
                    icon_dir.clone(),
                    cfg.clone(),
                )));
                let bar = BarRefreshNotifier::new();

                let conn = match start_dbus_service(
                    Arc::clone(&store),
                    ui_tx.clone(),
                    Arc::clone(&bar),
                )
                .await
                {
                    Ok(conn) => conn,
                    Err(err) => {
                        let _ = fs::remove_file(&sock_path);
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };

                let _ = ready_tx.send(Ok(cfg));

                let bar_task =
                    tokio::spawn(Arc::clone(&bar).run_loop(Arc::clone(&shutdown_thread)));
                let signal_task = tokio::spawn({
                    let ui_tx = ui_tx.clone();
                    let shutdown_sig = Arc::clone(&shutdown_thread);
                    async move {
                        let mut sigterm =
                            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                                .ok();
                        let mut sigint =
                            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                                .ok();
                        tokio::select! {
                            _ = shutdown_sig.notified() => {}
                            _ = async {
                                if let Some(ref mut s) = sigterm {
                                    s.recv().await;
                                } else {
                                    std::future::pending::<()>().await;
                                }
                            } => {
                                let _ = ui_tx.try_send(UiEvent::Shutdown);
                            }
                            _ = async {
                                if let Some(ref mut s) = sigint {
                                    s.recv().await;
                                } else {
                                    std::future::pending::<()>().await;
                                }
                            } => {
                                let _ = ui_tx.try_send(UiEvent::Shutdown);
                            }
                        }
                    }
                });
                let ipc_ctx = IpcContext {
                    store: Arc::clone(&store),
                    ui_tx: ui_tx.clone(),
                    conn: Some(conn.clone()),
                    bar: Arc::clone(&bar),
                };
                let ipc_task = tokio::spawn(run_ipc_server(
                    listener,
                    ipc_ctx,
                    Arc::clone(&shutdown_thread),
                ));

                run_signal_loop(
                    sig_rx,
                    store,
                    ui_tx,
                    conn,
                    bar,
                    Arc::clone(&shutdown_thread),
                )
                .await;

                shutdown_thread.notify_waiters();
                let _ = signal_task.await;
                let _ = ipc_task.await;
                let _ = bar_task.await;
                let _ = fs::remove_file(&sock_path);
                cleanup_icon_cache_dir(&icon_dir);
            });
        })
        .map_err(|e| format!("failed to spawn backend thread: {e}"))?;

    match ready_rx.recv() {
        Ok(Ok(initial_cfg)) => Ok((
            BackendHandle {
                sig_tx,
                shutdown,
                thread: Some(thread),
            },
            initial_cfg,
        )),
        Ok(Err(err)) => {
            let _ = thread.join();
            Err(err)
        }
        Err(_) => {
            let _ = thread.join();
            Err("backend thread exited before signaling readiness".to_string())
        }
    }
}

struct StartupState {
    provider: CssProvider,
    _watcher: Option<ThemeWatcher>,
}

struct RuntimeState {
    _hold: gio::ApplicationHoldGuard,
    _toast_manager: Rc<ToastManager>,
    _backend: BackendHandle,
}

fn print_help() {
    println!(
        "inerium-notifyd {}\n\
         Notification daemon and GTK4 Layer-Shell toast UI for Inerium Shell.\n\n\
         USAGE:\n\
             inerium-notifyd [OPTIONS]\n\n\
         OPTIONS:\n\
             -h, --help       Print help information\n\
             -V, --version    Print version information",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> glib::ExitCode {
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return glib::ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("inerium-notifyd {}", env!("CARGO_PKG_VERSION"));
                return glib::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("inerium-notifyd: unknown argument '{other}' (try --help)");
                return glib::ExitCode::FAILURE;
            }
        }
    }

    // Isolate styling from external GTK_THEME overrides, and default to Cairo renderer
    // to keep PSS/RSS low unless the user explicitly overrides GSK_RENDERER.
    // SAFETY: Called on the main thread before spawning any threads or initializing GTK.
    unsafe {
        std::env::remove_var("GTK_THEME");
        if std::env::var_os("GSK_RENDERER").is_none() {
            std::env::set_var("GSK_RENDERER", "cairo");
        }
    }

    let app = gtk4::Application::builder().application_id(APP_ID).build();

    let startup_state: Rc<RefCell<Option<StartupState>>> = Rc::new(RefCell::new(None));
    let runtime_state: Rc<RefCell<Option<RuntimeState>>> = Rc::new(RefCell::new(None));
    let activated = Rc::new(AtomicBool::new(false));
    let exit_failed = Rc::new(AtomicBool::new(false));

    let startup_slot = Rc::clone(&startup_state);
    app.connect_startup(move |_| {
        let provider = CssProvider::new();
        let fallback = build_notify_css(None, None, ThemeMode::Dark);
        provider.load_from_data(&fallback);

        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 100,
            );
        }

        reload_theme_async(provider.clone());
        let watcher = ThemeWatcher::start(provider.clone());

        *startup_slot.borrow_mut() = Some(StartupState {
            provider,
            _watcher: watcher,
        });
    });

    let startup_for_act = Rc::clone(&startup_state);
    let runtime_for_act = Rc::clone(&runtime_state);
    let activated_flag = Rc::clone(&activated);
    let exit_failed_flag = Rc::clone(&exit_failed);
    app.connect_activate(move |app| {
        if activated_flag.swap(true, Ordering::SeqCst) {
            return;
        }

        let hold = app.hold();
        let (ui_tx, ui_rx) = async_channel::unbounded::<UiEvent>();
        let (backend, initial_cfg) = match start_backend(ui_tx) {
            Ok(res) => res,
            Err(err) => {
                eprintln!("inerium-notifyd: {err}");
                exit_failed_flag.store(true, Ordering::SeqCst);
                drop(hold);
                app.quit();
                return;
            }
        };

        let toast_manager = Rc::new(ToastManager::new(
            app.clone(),
            backend.sig_tx.clone(),
            initial_cfg,
        ));
        let toast_weak = Rc::downgrade(&toast_manager);
        let provider_opt = startup_for_act
            .borrow()
            .as_ref()
            .map(|s| s.provider.clone());
        let app_ev = app.clone();

        glib::spawn_future_local(async move {
            while let Ok(ev) = ui_rx.recv().await {
                match ev {
                    UiEvent::ReloadTheme | UiEvent::ReloadAppearance => {
                        if let Some(ref provider) = provider_opt {
                            reload_theme_async(provider.clone());
                        }
                    }
                    UiEvent::Shutdown => {
                        app_ev.quit();
                        break;
                    }
                    other => {
                        if let Some(tm) = toast_weak.upgrade() {
                            tm.handle_event(other);
                        }
                    }
                }
            }
        });

        *runtime_for_act.borrow_mut() = Some(RuntimeState {
            _hold: hold,
            _toast_manager: toast_manager,
            _backend: backend,
        });
    });

    let startup_for_shut = Rc::clone(&startup_state);
    let runtime_for_shut = Rc::clone(&runtime_state);
    app.connect_shutdown(move |_| {
        let _ = runtime_for_shut.borrow_mut().take();
        let _ = startup_for_shut.borrow_mut().take();
    });

    let code = app.run_with_args(&Vec::<String>::new());
    if exit_failed.load(Ordering::SeqCst) {
        return glib::ExitCode::FAILURE;
    }
    code
}
