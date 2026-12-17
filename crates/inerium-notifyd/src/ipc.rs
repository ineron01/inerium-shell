#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Unix domain socket IPC server (`inerium-notifyd.sock`) on Tokio.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use inerium_tools::notifications::{
    NotifyRequest, NotifyResponse, parse_notify_request,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, Notify};

use crate::dbus::{BarRefreshNotifier, emit_action_invoked, emit_notification_closed};
use crate::model::{CloseReason, NotifyStore, UiEvent};

const IPC_IO_TIMEOUT: Duration = Duration::from_secs(2);
const STALE_PROBE_TIMEOUT: Duration = Duration::from_millis(200);
const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// Shared state passed to each IPC connection handler.
#[derive(Clone)]
pub struct IpcContext {
    pub store: Arc<Mutex<NotifyStore>>,
    pub ui_tx: async_channel::Sender<UiEvent>,
    pub conn: Option<zbus::Connection>,
    pub bar: Arc<BarRefreshNotifier>,
}

/// Binds `sock_path` after verifying no live `inerium-notifyd` instance is already listening.
pub async fn bind_ipc_listener(sock_path: &Path) -> Result<UnixListener, String> {
    if let Some(parent) = sock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }

    if let Ok(meta) = fs::symlink_metadata(sock_path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to bind over symlink at {}",
                sock_path.display()
            ));
        }
        let probe = tokio::time::timeout(STALE_PROBE_TIMEOUT, UnixStream::connect(sock_path)).await;
        if matches!(probe, Ok(Ok(_))) {
            return Err(format!(
                "inerium-notifyd is already running at {}",
                sock_path.display()
            ));
        }
        fs::remove_file(sock_path)
            .map_err(|e| format!("failed to remove stale socket {}: {e}", sock_path.display()))?;
    }

    UnixListener::bind(sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))
}

/// Accepts and serves IPC clients on `listener` until `shutdown` is triggered.
pub async fn run_ipc_server(listener: UnixListener, ctx: IpcContext, shutdown: Arc<Notify>) {
    loop {
        tokio::select! {
            _ = shutdown.notified() => break,
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _)) => {
                        let conn_ctx = ctx.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, conn_ctx).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        }
    }
}

async fn handle_connection(stream: UnixStream, ctx: IpcContext) {
    let (read_half, mut write_half) = stream.into_split();
    let limited = read_half.take(MAX_REQUEST_BYTES as u64);
    let mut reader = BufReader::new(limited);
    let mut line = String::new();

    let read_res = tokio::time::timeout(IPC_IO_TIMEOUT, reader.read_line(&mut line)).await;
    let resp = match read_res {
        Ok(Ok(0)) => return,
        Ok(Ok(n)) if n >= MAX_REQUEST_BYTES && !line.ends_with('\n') => NotifyResponse::Error {
            message: "request exceeds 64 KiB limit".to_string(),
        },
        Ok(Ok(_)) => match parse_notify_request(&line) {
            Ok(req) => dispatch_request(req, &ctx).await,
            Err(err) => NotifyResponse::Error { message: err },
        },
        Ok(Err(err)) => NotifyResponse::Error {
            message: format!("failed to read IPC request: {err}"),
        },
        Err(_) => NotifyResponse::Error {
            message: "IPC request read timed out".to_string(),
        },
    };

    let Ok(mut encoded) = serde_json::to_string(&resp) else {
        return;
    };
    encoded.push('\n');

    let _ = tokio::time::timeout(IPC_IO_TIMEOUT, async {
        let _ = write_half.write_all(encoded.as_bytes()).await;
        let _ = write_half.flush().await;
    })
    .await;
}

async fn dispatch_request(req: NotifyRequest, ctx: &IpcContext) -> NotifyResponse {
    match req {
        NotifyRequest::Status => {
            let store = ctx.store.lock().await;
            NotifyResponse::Status(store.status())
        }
        NotifyRequest::List => {
            let store = ctx.store.lock().await;
            let (status, items) = store.list();
            NotifyResponse::List { status, items }
        }
        NotifyRequest::SetDnd { enabled } => {
            let (status, changed, expired_ids) = {
                let mut store = ctx.store.lock().await;
                let (status, changed) = store.set_dnd(enabled);
                let expired_ids = if enabled {
                    store.expire_non_critical_open()
                } else {
                    Vec::new()
                };
                (status, changed, expired_ids)
            };
            if enabled {
                let _ = ctx.ui_tx.send(UiEvent::ClearNonCriticalToasts).await;
                if let Some(conn) = ctx.conn.as_ref() {
                    for id in expired_ids {
                        emit_notification_closed(conn, id, CloseReason::Expired).await;
                    }
                }
            }
            if changed {
                ctx.bar.notify_both();
            }
            NotifyResponse::Status(status)
        }
        NotifyRequest::ToggleDnd => {
            let (status, expired_ids) = {
                let mut store = ctx.store.lock().await;
                let status = store.toggle_dnd();
                let expired_ids = if status.dnd {
                    store.expire_non_critical_open()
                } else {
                    Vec::new()
                };
                (status, expired_ids)
            };
            if status.dnd {
                let _ = ctx.ui_tx.send(UiEvent::ClearNonCriticalToasts).await;
                if let Some(conn) = ctx.conn.as_ref() {
                    for id in expired_ids {
                        emit_notification_closed(conn, id, CloseReason::Expired).await;
                    }
                }
            }
            ctx.bar.notify_both();
            NotifyResponse::Status(status)
        }
        NotifyRequest::Dismiss { id } => {
            let should_emit = {
                let mut store = ctx.store.lock().await;
                store.dismiss(id)
            };
            let _ = ctx.ui_tx.send(UiEvent::HideToast { id }).await;
            if should_emit && let Some(conn) = ctx.conn.as_ref() {
                emit_notification_closed(conn, id, CloseReason::Dismissed).await;
            }
            ctx.bar.notify_notifications();
            NotifyResponse::Ok
        }
        NotifyRequest::ClearAll => {
            let closed_ids = {
                let mut store = ctx.store.lock().await;
                store.clear_all()
            };
            let _ = ctx.ui_tx.send(UiEvent::ClearToasts).await;
            if let Some(conn) = ctx.conn.as_ref() {
                for id in closed_ids {
                    emit_notification_closed(conn, id, CloseReason::Dismissed).await;
                }
            }
            ctx.bar.notify_notifications();
            NotifyResponse::Ok
        }
        NotifyRequest::MarkAllRead => {
            let changed = {
                let mut store = ctx.store.lock().await;
                store.mark_all_read()
            };
            if changed {
                ctx.bar.notify_notifications();
            }
            NotifyResponse::Ok
        }
        NotifyRequest::InvokeAction { id, action_key } => {
            if let Some(conn) = ctx.conn.as_ref() {
                emit_action_invoked(conn, id, &action_key).await;
            }
            let (resident, should_emit) = {
                let mut store = ctx.store.lock().await;
                let resident = store.is_resident(id);
                let emit = if !resident { store.dismiss(id) } else { false };
                (resident, emit)
            };
            if !resident {
                let _ = ctx.ui_tx.send(UiEvent::HideToast { id }).await;
                if should_emit && let Some(conn) = ctx.conn.as_ref() {
                    emit_notification_closed(conn, id, CloseReason::Dismissed).await;
                }
                ctx.bar.notify_notifications();
            }
            NotifyResponse::Ok
        }
        NotifyRequest::ReloadTheme => {
            let _ = ctx.ui_tx.send(UiEvent::ReloadTheme).await;
            NotifyResponse::Ok
        }
        NotifyRequest::ReloadAppearance => {
            let _ = ctx.ui_tx.send(UiEvent::ReloadAppearance).await;
            NotifyResponse::Ok
        }
        NotifyRequest::ReloadConfig => {
            let cfg = tokio::task::spawn_blocking(
                inerium_tools::notifications::load_notifications_config,
            )
            .await
            .unwrap_or_default();
            let changed = {
                let mut store = ctx.store.lock().await;
                store.apply_config(cfg.clone())
            };
            let _ = ctx.ui_tx.send(UiEvent::ReloadConfig(cfg)).await;
            if changed {
                ctx.bar.notify_notifications();
            }
            NotifyResponse::Ok
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use inerium_tools::notifications::send_request_to;

    use crate::model::{IncomingNotification, ParsedHints};

    struct TempSockDir(PathBuf);

    impl TempSockDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "inerium-notifyd-ipc-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp ipc dir");
            Self(path)
        }
    }

    impl Drop for TempSockDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn ipc_server_roundtrip_all_commands() {
        let dir = TempSockDir::new("roundtrip");
        let sock_path = dir.0.join("notifyd.sock");
        let listener = bind_ipc_listener(&sock_path).await.expect("bind listener");

        let store = Arc::new(Mutex::new(NotifyStore::new(dir.0.join("icons"))));
        {
            let mut guard = store.lock().await;
            guard.push_notify(IncomingNotification {
                replaces_id: 0,
                app_name: "app".to_string(),
                app_icon: String::new(),
                summary: "hello".to_string(),
                body: "world".to_string(),
                actions: Vec::new(),
                hints: ParsedHints::default(),
                expire_timeout: -1,
            });
        }

        let (ui_tx, ui_rx) = async_channel::unbounded();
        let bar = BarRefreshNotifier::new();
        let shutdown = Arc::new(Notify::new());
        let ctx = IpcContext {
            store,
            ui_tx,
            conn: None,
            bar,
        };

        let server_task = tokio::spawn(run_ipc_server(listener, ctx, Arc::clone(&shutdown)));

        let p = sock_path.clone();
        let status_resp =
            tokio::task::spawn_blocking(move || send_request_to(&p, &NotifyRequest::Status))
                .await
                .expect("join")
                .expect("status");
        assert!(matches!(status_resp, NotifyResponse::Status(s) if !s.dnd && s.total == 1));

        let p = sock_path.clone();
        let dnd_resp = tokio::task::spawn_blocking(move || {
            send_request_to(&p, &NotifyRequest::SetDnd { enabled: true })
        })
        .await
        .expect("join")
        .expect("set_dnd");
        assert!(matches!(dnd_resp, NotifyResponse::Status(s) if s.dnd));
        assert_eq!(
            ui_rx.recv().await.expect("ClearNonCriticalToasts"),
            UiEvent::ClearNonCriticalToasts
        );

        let p = sock_path.clone();
        let list_resp =
            tokio::task::spawn_blocking(move || send_request_to(&p, &NotifyRequest::List))
                .await
                .expect("join")
                .expect("list");
        match list_resp {
            NotifyResponse::List { status, items } => {
                assert!(status.dnd);
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].summary, "hello");
            }
            other => panic!("unexpected list response: {other:?}"),
        }

        let p = sock_path.clone();
        let dismiss_resp = tokio::task::spawn_blocking(move || {
            send_request_to(&p, &NotifyRequest::Dismiss { id: 1 })
        })
        .await
        .expect("join")
        .expect("dismiss");
        assert_eq!(dismiss_resp, NotifyResponse::Ok);
        assert_eq!(
            ui_rx.recv().await.expect("HideToast"),
            UiEvent::HideToast { id: 1 }
        );

        let p = sock_path.clone();
        let clear_resp =
            tokio::task::spawn_blocking(move || send_request_to(&p, &NotifyRequest::ClearAll))
                .await
                .expect("join")
                .expect("clear_all");
        assert_eq!(clear_resp, NotifyResponse::Ok);
        assert_eq!(ui_rx.recv().await.expect("ClearToasts"), UiEvent::ClearToasts);

        let p = sock_path.clone();
        let reload_resp =
            tokio::task::spawn_blocking(move || send_request_to(&p, &NotifyRequest::ReloadTheme))
                .await
                .expect("join")
                .expect("reload_theme");
        assert_eq!(reload_resp, NotifyResponse::Ok);
        assert_eq!(ui_rx.recv().await.expect("ReloadTheme"), UiEvent::ReloadTheme);

        let p = sock_path.clone();
        let cfg_resp =
            tokio::task::spawn_blocking(move || send_request_to(&p, &NotifyRequest::ReloadConfig))
                .await
                .expect("join")
                .expect("reload_config");
        assert_eq!(cfg_resp, NotifyResponse::Ok);
        assert!(matches!(
            ui_rx.recv().await.expect("ReloadConfig"),
            UiEvent::ReloadConfig(_)
        ));

        shutdown.notify_waiters();
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn bind_ipc_listener_rejects_live_instance() {
        let dir = TempSockDir::new("live");
        let sock_path = dir.0.join("notifyd.sock");
        let _first = bind_ipc_listener(&sock_path).await.expect("first bind");
        let second = bind_ipc_listener(&sock_path).await;
        assert!(second.is_err());
    }
}
