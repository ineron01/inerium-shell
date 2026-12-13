#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Synchronous IPC protocol and client for `inerium-notifyd`.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const IPC_TIMEOUT: Duration = Duration::from_millis(300);
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

/// Returns the IPC socket path for `inerium-notifyd`.
pub fn notifyd_sock_path() -> PathBuf {
    crate::sys::runtime_dir().join("inerium-notifyd.sock")
}

/// Notification urgency level aligned with the freedesktop specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum NotificationUrgency {
    Low = 0,
    #[default]
    Normal = 1,
    Critical = 2,
}

impl NotificationUrgency {
    /// Converts a raw freedesktop urgency byte into `NotificationUrgency`.
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Low,
            2 => Self::Critical,
            _ => Self::Normal,
        }
    }
}

/// Action button attached to a notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAction {
    pub key: String,
    pub label: String,
}

/// Stored notification entry exchanged over `inerium-notifyd` IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredNotification {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub app_icon: String,
    #[serde(default)]
    pub image_path: Option<String>,
    #[serde(default)]
    pub urgency: NotificationUrgency,
    #[serde(default)]
    pub progress: Option<u8>,
    #[serde(default)]
    pub timestamp: u64,
    #[serde(default)]
    pub actions: Vec<NotificationAction>,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub resident: bool,
}

/// Current status summary of `inerium-notifyd`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NotifyStatus {
    pub dnd: bool,
    pub unread: usize,
    pub total: usize,
}

/// IPC request messages accepted by `inerium-notifyd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum NotifyRequest {
    Status,
    List,
    SetDnd { enabled: bool },
    ToggleDnd,
    Dismiss { id: u32 },
    ClearAll,
    MarkAllRead,
    InvokeAction { id: u32, action_key: String },
    ReloadTheme,
    ReloadAppearance,
}

/// IPC response messages returned by `inerium-notifyd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotifyResponse {
    Ok,
    Status(NotifyStatus),
    List {
        status: NotifyStatus,
        items: Vec<StoredNotification>,
    },
    Error {
        message: String,
    },
}

/// Parses an incoming IPC request line (JSON or plain-text reload command).
pub fn parse_notify_request(line: &str) -> Result<NotifyRequest, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err("empty notification IPC request".to_string());
    }
    match trimmed {
        "reload-theme" => Ok(NotifyRequest::ReloadTheme),
        "reload-appearance" => Ok(NotifyRequest::ReloadAppearance),
        _ => serde_json::from_str::<NotifyRequest>(trimmed)
            .map_err(|e| format!("invalid notification IPC request: {e}")),
    }
}

/// Sends a request to the given `inerium-notifyd` Unix socket path.
pub fn send_request_to(sock_path: &Path, req: &NotifyRequest) -> Result<NotifyResponse, String> {
    let mut stream = UnixStream::connect(sock_path)
        .map_err(|e| format!("failed to connect to {}: {e}", sock_path.display()))?;
    stream
        .set_write_timeout(Some(IPC_TIMEOUT))
        .map_err(|e| format!("failed to set write timeout: {e}"))?;
    stream
        .set_read_timeout(Some(IPC_TIMEOUT))
        .map_err(|e| format!("failed to set read timeout: {e}"))?;

    let mut payload =
        serde_json::to_string(req).map_err(|e| format!("failed to serialize request: {e}"))?;
    payload.push('\n');

    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("failed to write request: {e}"))?;

    let mut reader = BufReader::new(stream.take(MAX_RESPONSE_BYTES));
    let mut line = String::new();
    let bytes_read = reader
        .read_line(&mut line)
        .map_err(|e| format!("failed to read response: {e}"))?;

    if bytes_read == 0 {
        return Err("empty response from inerium-notifyd".to_string());
    }

    serde_json::from_str::<NotifyResponse>(line.trim())
        .map_err(|e| format!("invalid response from inerium-notifyd: {e}"))
}

/// Sends a request to the default `inerium-notifyd` socket.
pub fn send_request(req: &NotifyRequest) -> Result<NotifyResponse, String> {
    send_request_to(&notifyd_sock_path(), req)
}

fn expect_ok(resp: NotifyResponse) -> Result<(), String> {
    match resp {
        NotifyResponse::Ok => Ok(()),
        NotifyResponse::Error { message } => Err(message),
        other => Err(format!("unexpected response from inerium-notifyd: {other:?}")),
    }
}

fn expect_status(resp: NotifyResponse) -> Result<NotifyStatus, String> {
    match resp {
        NotifyResponse::Status(status) => Ok(status),
        NotifyResponse::Error { message } => Err(message),
        other => Err(format!("unexpected response from inerium-notifyd: {other:?}")),
    }
}

/// Queries the current DND and notification counts from `inerium-notifyd`.
pub fn get_status() -> Result<NotifyStatus, String> {
    expect_status(send_request(&NotifyRequest::Status)?)
}

/// Fetches the current status and stored notifications from `inerium-notifyd`.
pub fn list_notifications() -> Result<(NotifyStatus, Vec<StoredNotification>), String> {
    match send_request(&NotifyRequest::List)? {
        NotifyResponse::List { status, items } => Ok((status, items)),
        NotifyResponse::Error { message } => Err(message),
        other => Err(format!("unexpected response from inerium-notifyd: {other:?}")),
    }
}

/// Explicitly enables or disables Do Not Disturb mode.
pub fn set_dnd(enabled: bool) -> Result<NotifyStatus, String> {
    expect_status(send_request(&NotifyRequest::SetDnd { enabled })?)
}

/// Toggles Do Not Disturb mode and returns the updated status.
pub fn toggle_dnd() -> Result<NotifyStatus, String> {
    expect_status(send_request(&NotifyRequest::ToggleDnd)?)
}

/// Dismisses a single notification by ID.
pub fn dismiss_notification(id: u32) -> Result<(), String> {
    expect_ok(send_request(&NotifyRequest::Dismiss { id })?)
}

/// Clears all notifications from `inerium-notifyd`.
pub fn clear_all() -> Result<(), String> {
    expect_ok(send_request(&NotifyRequest::ClearAll)?)
}

/// Marks all stored notifications as read.
pub fn mark_all_read() -> Result<(), String> {
    expect_ok(send_request(&NotifyRequest::MarkAllRead)?)
}

/// Invokes a notification action button by notification ID and action key.
pub fn invoke_action(id: u32, action_key: &str) -> Result<(), String> {
    expect_ok(send_request(&NotifyRequest::InvokeAction {
        id,
        action_key: action_key.to_string(),
    })?)
}

/// Asks `inerium-notifyd` to reload theme styles, returning `true` on `Ok`.
pub fn send_reload_theme() -> bool {
    matches!(send_request(&NotifyRequest::ReloadTheme), Ok(NotifyResponse::Ok))
}

/// Asks `inerium-notifyd` to reload appearance settings, returning `true` on `Ok`.
pub fn send_reload_appearance() -> bool {
    matches!(
        send_request(&NotifyRequest::ReloadAppearance),
        Ok(NotifyResponse::Ok)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempSocketGuard(PathBuf);

    impl Drop for TempSocketGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn unique_temp_sock(label: &str) -> TempSocketGuard {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        TempSocketGuard(std::env::temp_dir().join(format!(
            "inerium_notifyd_test_{label}_{}_{}.sock",
            std::process::id(),
            nanos
        )))
    }

    #[test]
    fn roundtrip_all_notify_requests() {
        let requests = [
            NotifyRequest::Status,
            NotifyRequest::List,
            NotifyRequest::SetDnd { enabled: true },
            NotifyRequest::SetDnd { enabled: false },
            NotifyRequest::ToggleDnd,
            NotifyRequest::Dismiss { id: 42 },
            NotifyRequest::ClearAll,
            NotifyRequest::MarkAllRead,
            NotifyRequest::InvokeAction {
                id: 7,
                action_key: "default".to_string(),
            },
            NotifyRequest::ReloadTheme,
            NotifyRequest::ReloadAppearance,
        ];

        for req in &requests {
            let json = serde_json::to_string(req).expect("serialize NotifyRequest");
            let parsed: NotifyRequest =
                serde_json::from_str(&json).expect("deserialize NotifyRequest");
            assert_eq!(&parsed, req);
        }
    }

    #[test]
    fn roundtrip_all_notify_responses() {
        let status = NotifyStatus {
            dnd: true,
            unread: 3,
            total: 5,
        };
        let item = StoredNotification {
            id: 10,
            app_name: "Telegram".to_string(),
            summary: "New message".to_string(),
            body: "Hello world".to_string(),
            app_icon: "telegram".to_string(),
            image_path: Some("/tmp/avatar.png".to_string()),
            urgency: NotificationUrgency::Critical,
            progress: Some(75),
            timestamp: 1_700_000_000,
            actions: vec![NotificationAction {
                key: "reply".to_string(),
                label: "Reply".to_string(),
            }],
            read: false,
            resident: true,
        };

        let responses = [
            NotifyResponse::Ok,
            NotifyResponse::Status(status.clone()),
            NotifyResponse::List {
                status,
                items: vec![item],
            },
            NotifyResponse::Error {
                message: "boom".to_string(),
            },
        ];

        for resp in &responses {
            let json = serde_json::to_string(resp).expect("serialize NotifyResponse");
            let parsed: NotifyResponse =
                serde_json::from_str(&json).expect("deserialize NotifyResponse");
            assert_eq!(&parsed, resp);
        }
    }

    #[test]
    fn parse_notify_request_handles_json_plaintext_and_invalid() {
        assert_eq!(
            parse_notify_request(r#"{"op":"toggle_dnd"}"#).expect("valid JSON"),
            NotifyRequest::ToggleDnd
        );
        assert_eq!(
            parse_notify_request("reload-theme").expect("plain reload-theme"),
            NotifyRequest::ReloadTheme
        );
        assert_eq!(
            parse_notify_request(" reload-appearance \n").expect("trimmed reload-appearance"),
            NotifyRequest::ReloadAppearance
        );
        assert!(parse_notify_request("").is_err());
        assert!(parse_notify_request("   \n\t ").is_err());
        assert!(parse_notify_request("{not valid json").is_err());
        assert!(parse_notify_request("unknown-command").is_err());
    }

    #[test]
    fn urgency_from_u8_maps_expected_values() {
        assert_eq!(NotificationUrgency::from_u8(0), NotificationUrgency::Low);
        assert_eq!(NotificationUrgency::from_u8(1), NotificationUrgency::Normal);
        assert_eq!(
            NotificationUrgency::from_u8(2),
            NotificationUrgency::Critical
        );
        assert_eq!(NotificationUrgency::from_u8(99), NotificationUrgency::Normal);
    }

    #[test]
    fn send_request_to_roundtrip_and_missing_socket_error() {
        let missing = unique_temp_sock("missing");
        let err = send_request_to(&missing.0, &NotifyRequest::Status)
            .expect_err("missing socket should return Err");
        assert!(!err.is_empty());

        let sock = unique_temp_sock("roundtrip");
        let listener = UnixListener::bind(&sock.0).expect("bind temp UnixListener");

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).expect("read request line");

            let req = parse_notify_request(&line).expect("parse request");
            assert_eq!(req, NotifyRequest::SetDnd { enabled: true });

            let resp = NotifyResponse::Status(NotifyStatus {
                dnd: true,
                unread: 2,
                total: 4,
            });
            let mut json = serde_json::to_string(&resp).expect("serialize response");
            json.push('\n');
            stream
                .write_all(json.as_bytes())
                .expect("write response line");
        });

        let resp = send_request_to(&sock.0, &NotifyRequest::SetDnd { enabled: true })
            .expect("send_request_to succeeds");
        assert_eq!(
            resp,
            NotifyResponse::Status(NotifyStatus {
                dnd: true,
                unread: 2,
                total: 4,
            })
        );

        server.join().expect("server thread finishes");
    }
}
