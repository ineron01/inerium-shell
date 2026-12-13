#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! `inerium-notifyd` — D-Bus notification daemon and IPC server for Inerium Shell.

pub mod dbus;
pub mod ipc;
pub mod model;

use std::fs;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;

use inerium_tools::notifications::notifyd_sock_path;
use tokio::sync::{Mutex, Notify};

use crate::dbus::{BarRefreshNotifier, run_signal_loop, start_dbus_service};
use crate::ipc::{IpcContext, bind_ipc_listener, run_ipc_server};
use crate::model::{
    DaemonSignal, NotifyStore, UiEvent, cleanup_icon_cache_dir, icon_cache_dir,
};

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
pub fn start_backend(ui_tx: async_channel::Sender<UiEvent>) -> Result<BackendHandle, String> {
    let (sig_tx, sig_rx) = async_channel::unbounded::<DaemonSignal>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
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

                let store = Arc::new(Mutex::new(NotifyStore::new(icon_dir.clone())));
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

                let _ = ready_tx.send(Ok(()));

                let bar_task =
                    tokio::spawn(Arc::clone(&bar).run_loop(Arc::clone(&shutdown_thread)));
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
                let _ = ipc_task.await;
                let _ = bar_task.await;
                let _ = fs::remove_file(&sock_path);
                cleanup_icon_cache_dir(&icon_dir);
            });
        })
        .map_err(|e| format!("failed to spawn backend thread: {e}"))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(BackendHandle {
            sig_tx,
            shutdown,
            thread: Some(thread),
        }),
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

fn main() -> ExitCode {
    let (ui_tx, ui_rx) = async_channel::unbounded::<UiEvent>();
    let handle = match start_backend(ui_tx) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("inerium-notifyd: {err}");
            return ExitCode::FAILURE;
        }
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("inerium-notifyd: failed to build main runtime: {err}");
            handle.shutdown();
            return ExitCode::FAILURE;
        }
    };

    rt.block_on(async move {
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                res = ui_rx.recv() => {
                    if res.is_err() {
                        break;
                    }
                }
            }
        }
    });

    handle.shutdown();
    ExitCode::SUCCESS
}
