#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! D-Bus `org.freedesktop.Notifications` service and background signal/bar-sync workers.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::{Mutex, Notify};
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;

use crate::model::{
    CloseReason, DaemonSignal, IncomingNotification, NotifyStore, UiEvent, parse_hints,
};

pub const DBUS_NAME: &str = "org.freedesktop.Notifications";
pub const DBUS_PATH: &str = "/org/freedesktop/Notifications";

/// Coalesces bar refresh commands onto a background blocking worker so
/// missing or slow `inerium-bar.sock` never stalls the Tokio/D-Bus runtime.
#[derive(Debug, Default)]
pub struct BarRefreshNotifier {
    pending_notifications: AtomicBool,
    pending_dnd: AtomicBool,
    notify: Notify,
}

impl BarRefreshNotifier {
    /// Creates a new [`BarRefreshNotifier`].
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Schedules a `refresh notifications` command to `inerium-bar`.
    pub fn notify_notifications(&self) {
        self.pending_notifications.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    /// Schedules a `refresh dnd` command to `inerium-bar`.
    pub fn notify_dnd(&self) {
        self.pending_dnd.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    /// Schedules both `refresh dnd` and `refresh notifications`.
    pub fn notify_both(&self) {
        self.pending_dnd.store(true, Ordering::Release);
        self.pending_notifications.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    /// Runs the coalescing worker loop until `shutdown` is triggered.
    pub async fn run_loop(self: Arc<Self>, shutdown: Arc<Notify>) {
        loop {
            tokio::select! {
                _ = shutdown.notified() => break,
                _ = self.notify.notified() => {}
            }

            let dnd = self.pending_dnd.swap(false, Ordering::AcqRel);
            let notifications = self.pending_notifications.swap(false, Ordering::AcqRel);

            if !dnd && !notifications {
                continue;
            }

            let _ = tokio::task::spawn_blocking(move || {
                if dnd {
                    let _ = inerium_tools::bar::send_bar_command("refresh dnd");
                }
                if notifications {
                    let _ = inerium_tools::bar::send_bar_command("refresh notifications");
                }
            })
            .await;
        }
    }
}

/// D-Bus object implementing `org.freedesktop.Notifications`.
pub struct NotificationDaemon {
    store: Arc<Mutex<NotifyStore>>,
    ui_tx: async_channel::Sender<UiEvent>,
    bar: Arc<BarRefreshNotifier>,
}

impl NotificationDaemon {
    /// Creates a new [`NotificationDaemon`] instance.
    pub fn new(
        store: Arc<Mutex<NotifyStore>>,
        ui_tx: async_channel::Sender<UiEvent>,
        bar: Arc<BarRefreshNotifier>,
    ) -> Self {
        Self { store, ui_tx, bar }
    }
}

#[interface(name = "org.freedesktop.Notifications")]
impl NotificationDaemon {
    async fn get_capabilities(&self) -> Vec<String> {
        vec![
            "body".to_string(),
            "actions".to_string(),
            "icon-static".to_string(),
            "persistence".to_string(),
        ]
    }

    async fn get_server_information(&self) -> (String, String, String, String) {
        (
            "inerium-notifyd".to_string(),
            "Inerium".to_string(),
            env!("CARGO_PKG_VERSION").to_string(),
            "1.2".to_string(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let parsed_hints = parse_hints(&hints);
        let incoming = IncomingNotification {
            replaces_id,
            app_name,
            app_icon,
            summary,
            body,
            actions,
            hints: parsed_hints,
            expire_timeout,
        };

        let outcome = {
            let mut store = self.store.lock().await;
            store.push_notify(incoming)
        };

        let id = outcome.notification.id;

        if outcome.show_toast {
            let _ = self
                .ui_tx
                .send(UiEvent::ShowToast {
                    notification: outcome.notification,
                    timeout_ms: outcome.timeout_ms,
                })
                .await;
        }

        if let Some(reason) = outcome.immediate_close_reason {
            let _ = Self::notification_closed(&emitter, id, reason.as_u32()).await;
        }

        self.bar.notify_notifications();
        id
    }

    async fn close_notification(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        id: u32,
    ) -> zbus::fdo::Result<()> {
        let should_emit = {
            let mut store = self.store.lock().await;
            store.close_by_dbus(id)
        };

        let _ = self.ui_tx.send(UiEvent::HideToast { id }).await;

        if should_emit {
            let _ = Self::notification_closed(
                &emitter,
                id,
                CloseReason::ClosedByCall.as_u32(),
            )
            .await;
        }

        self.bar.notify_notifications();
        Ok(())
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
}

/// Emits `NotificationClosed(id, reason)` via the registered D-Bus interface if available.
pub async fn emit_notification_closed(conn: &zbus::Connection, id: u32, reason: CloseReason) {
    if let Ok(iface) = conn
        .object_server()
        .interface::<_, NotificationDaemon>(DBUS_PATH)
        .await
    {
        let _ = NotificationDaemon::notification_closed(
            iface.signal_emitter(),
            id,
            reason.as_u32(),
        )
        .await;
    }
}

/// Emits `ActionInvoked(id, action_key)` via the registered D-Bus interface if available.
pub async fn emit_action_invoked(conn: &zbus::Connection, id: u32, action_key: &str) {
    if let Ok(iface) = conn
        .object_server()
        .interface::<_, NotificationDaemon>(DBUS_PATH)
        .await
    {
        let _ = NotificationDaemon::action_invoked(iface.signal_emitter(), id, action_key).await;
    }
}

/// Registers `org.freedesktop.Notifications` on the session bus and returns the active connection.
pub async fn start_dbus_service(
    store: Arc<Mutex<NotifyStore>>,
    ui_tx: async_channel::Sender<UiEvent>,
    bar: Arc<BarRefreshNotifier>,
) -> Result<zbus::Connection, String> {
    let daemon = NotificationDaemon::new(store, ui_tx, bar);
    let builder = zbus::connection::Builder::session()
        .map_err(|e| format!("failed to connect to session D-Bus: {e}"))?;
    let builder = builder
        .name(DBUS_NAME)
        .map_err(|e| format!("failed to request D-Bus name {DBUS_NAME}: {e}"))?;
    let builder = builder
        .serve_at(DBUS_PATH, daemon)
        .map_err(|e| format!("failed to serve D-Bus object at {DBUS_PATH}: {e}"))?;
    builder
        .build()
        .await
        .map_err(|e| format!("failed to build D-Bus connection: {e}"))
}

/// Processes [`DaemonSignal`] events from the GTK4 UI or IPC until `Shutdown` or channel close.
pub async fn run_signal_loop(
    sig_rx: async_channel::Receiver<DaemonSignal>,
    store: Arc<Mutex<NotifyStore>>,
    ui_tx: async_channel::Sender<UiEvent>,
    conn: zbus::Connection,
    bar: Arc<BarRefreshNotifier>,
    shutdown: Arc<Notify>,
) {
    while let Ok(signal) = sig_rx.recv().await {
        match signal {
            DaemonSignal::ToastExpired { id } => {
                let should_emit = {
                    let mut guard = store.lock().await;
                    guard.mark_toast_expired(id)
                };
                if should_emit {
                    emit_notification_closed(&conn, id, CloseReason::Expired).await;
                }
            }
            DaemonSignal::ToastDismissed { id } => {
                let should_emit = {
                    let mut guard = store.lock().await;
                    guard.dismiss(id)
                };
                let _ = ui_tx.send(UiEvent::HideToast { id }).await;
                if should_emit {
                    emit_notification_closed(&conn, id, CloseReason::Dismissed).await;
                }
                bar.notify_notifications();
            }
            DaemonSignal::InvokeAction { id, action_key } => {
                emit_action_invoked(&conn, id, &action_key).await;
                let (resident, should_emit) = {
                    let mut guard = store.lock().await;
                    let resident = guard.is_resident(id);
                    let emit = if !resident { guard.dismiss(id) } else { false };
                    (resident, emit)
                };
                if !resident {
                    let _ = ui_tx.send(UiEvent::HideToast { id }).await;
                    if should_emit {
                        emit_notification_closed(&conn, id, CloseReason::Dismissed).await;
                    }
                    bar.notify_notifications();
                }
            }
            DaemonSignal::Shutdown => {
                shutdown.notify_waiters();
                break;
            }
        }
    }
}
