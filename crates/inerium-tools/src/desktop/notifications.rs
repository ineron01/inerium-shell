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
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const DEFAULT_MAX_HISTORY: usize = 50;
pub const MIN_MAX_HISTORY: usize = 5;
pub const MAX_MAX_HISTORY: usize = 200;

pub const DEFAULT_MARGIN_X: i32 = 12;
pub const DEFAULT_MARGIN_Y: i32 = 10;
pub const MIN_MARGIN: i32 = 0;
pub const MAX_MARGIN: i32 = 200;

pub const DEFAULT_WIDTH: i32 = 320;
pub const MIN_WIDTH: i32 = 240;
pub const MAX_WIDTH: i32 = 600;

pub const DEFAULT_COMPACT: bool = true;

const IPC_TIMEOUT: Duration = Duration::from_millis(300);
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

/// Screen anchor position for notification toast overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationPosition {
    #[default]
    TopRight,
    TopLeft,
    TopCenter,
    BottomRight,
    BottomLeft,
    BottomCenter,
}

impl NotificationPosition {
    /// All supported positions in UI display order.
    pub const ALL: [Self; 6] = [
        Self::TopRight,
        Self::TopLeft,
        Self::TopCenter,
        Self::BottomRight,
        Self::BottomLeft,
        Self::BottomCenter,
    ];
}

fn default_true() -> bool {
    true
}

fn default_max_history() -> usize {
    DEFAULT_MAX_HISTORY
}

fn default_margin_x() -> i32 {
    DEFAULT_MARGIN_X
}

fn default_margin_y() -> i32 {
    DEFAULT_MARGIN_Y
}

fn default_width() -> i32 {
    DEFAULT_WIDTH
}

/// Configuration for `inerium-notifyd` (`~/.config/inerium/notifications.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    #[serde(default = "default_true")]
    pub history_enabled: bool,
    #[serde(default = "default_max_history")]
    pub max_history: usize,
    pub position: NotificationPosition,
    #[serde(default = "default_margin_x")]
    pub margin_x: i32,
    #[serde(default = "default_margin_y")]
    pub margin_y: i32,
    #[serde(default = "default_width")]
    pub width: i32,
    #[serde(default = "default_true")]
    pub compact: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            history_enabled: true,
            max_history: DEFAULT_MAX_HISTORY,
            position: NotificationPosition::default(),
            margin_x: DEFAULT_MARGIN_X,
            margin_y: DEFAULT_MARGIN_Y,
            width: DEFAULT_WIDTH,
            compact: DEFAULT_COMPACT,
        }
    }
}

impl NotificationsConfig {
    /// Clamps numeric settings into valid bounds.
    pub fn normalized(mut self) -> Self {
        self.max_history = self.max_history.clamp(MIN_MAX_HISTORY, MAX_MAX_HISTORY);
        self.margin_x = self.margin_x.clamp(MIN_MARGIN, MAX_MARGIN);
        self.margin_y = self.margin_y.clamp(MIN_MARGIN, MAX_MARGIN);
        self.width = self.width.clamp(MIN_WIDTH, MAX_WIDTH);
        self
    }
}

/// Returns the default path to `notifications.toml`.
pub fn notifications_toml_path() -> PathBuf {
    inerium_hw::sysfs::config_dir().join("inerium/notifications.toml")
}

/// Parses a `NotificationsConfig` from a TOML string and normalizes limits.
pub fn parse_notifications_toml(raw: &str) -> Result<NotificationsConfig, String> {
    toml::from_str::<NotificationsConfig>(raw)
        .map(NotificationsConfig::normalized)
        .map_err(|e| format!("Failed to parse notifications.toml: {e}"))
}

/// Loads `NotificationsConfig` from `path`, falling back to `Default` on missing/invalid files.
pub fn load_notifications_config_from(path: &Path) -> NotificationsConfig {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => return NotificationsConfig::default(),
        Err(err) => {
            eprintln!(
                "inerium-tools: failed to read {}: {err}; using default NotificationsConfig",
                path.display()
            );
            return NotificationsConfig::default();
        }
    };

    match parse_notifications_toml(&raw) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!(
                "inerium-tools: {err} ({}); using default NotificationsConfig",
                path.display()
            );
            NotificationsConfig::default()
        }
    }
}

/// Loads `NotificationsConfig` from the default config path.
pub fn load_notifications_config() -> NotificationsConfig {
    load_notifications_config_from(&notifications_toml_path())
}

fn ensure_not_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("Refusing to write through symlink: {}", path.display()))
        }
        Ok(_) | Err(_) => Ok(()),
    }
}

/// Atomically writes `cfg` as TOML to `path` via a unique temporary file in the same directory.
pub fn save_notifications_config_to(path: &Path, cfg: &NotificationsConfig) -> Result<(), String> {
    ensure_not_symlink(path)?;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create config directory {}: {e}", parent.display()))?;

    let normalized = cfg.clone().normalized();
    let toml_str = toml::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize NotificationsConfig: {e}"))?;

    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("notifications.toml");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(toml_str.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save {}: {err}", path.display()));
    }

    if let Err(err) = ensure_not_symlink(path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save {}: {err}", path.display()));
    }

    Ok(())
}

/// Saves `cfg` to the default `notifications.toml` path.
pub fn save_notifications_config(cfg: &NotificationsConfig) -> Result<(), String> {
    save_notifications_config_to(&notifications_toml_path(), cfg)
}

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyStatus {
    pub dnd: bool,
    pub unread: usize,
    pub total: usize,
    #[serde(default = "default_true")]
    pub history_enabled: bool,
}

impl Default for NotifyStatus {
    fn default() -> Self {
        Self {
            dnd: false,
            unread: 0,
            total: 0,
            history_enabled: true,
        }
    }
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
    ReloadConfig,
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
        "reload-config" => Ok(NotifyRequest::ReloadConfig),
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

/// Asks `inerium-notifyd` to reload `notifications.toml`, returning `true` on `Ok`.
pub fn send_reload_config() -> bool {
    matches!(
        send_request(&NotifyRequest::ReloadConfig),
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
            NotifyRequest::ReloadConfig,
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
            history_enabled: false,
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
        assert_eq!(
            parse_notify_request("reload-config").expect("plain reload-config"),
            NotifyRequest::ReloadConfig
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
                history_enabled: true,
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
                history_enabled: true,
            })
        );

        server.join().expect("server thread finishes");
    }

    #[test]
    fn parse_notifications_toml_defaults_partial_and_clamping() {
        let empty = parse_notifications_toml("").expect("empty TOML parses");
        assert_eq!(empty, NotificationsConfig::default());
        assert!(empty.history_enabled);
        assert_eq!(empty.max_history, DEFAULT_MAX_HISTORY);

        let partial = parse_notifications_toml("history_enabled = false\n").expect("partial TOML");
        assert!(!partial.history_enabled);
        assert_eq!(partial.max_history, DEFAULT_MAX_HISTORY);

        let low = parse_notifications_toml(
            "max_history = 1\nmargin_x = -20\nmargin_y = -5\nwidth = 100\n",
        )
        .expect("low values clamp");
        assert_eq!(low.max_history, MIN_MAX_HISTORY);
        assert_eq!(low.margin_x, MIN_MARGIN);
        assert_eq!(low.margin_y, MIN_MARGIN);
        assert_eq!(low.width, MIN_WIDTH);

        let high = parse_notifications_toml(
            "max_history = 999\nmargin_x = 999\nmargin_y = 500\nwidth = 1200\n",
        )
        .expect("high values clamp");
        assert_eq!(high.max_history, MAX_MAX_HISTORY);
        assert_eq!(high.margin_x, MAX_MARGIN);
        assert_eq!(high.margin_y, MAX_MARGIN);
        assert_eq!(high.width, MAX_WIDTH);
    }

    #[test]
    fn parse_legacy_notifications_toml_preserves_defaults_and_position_kebab_case() {
        let legacy_toml = "history_enabled = false\nmax_history = 80\n";
        let cfg = parse_notifications_toml(legacy_toml).expect("legacy TOML parses");
        assert!(!cfg.history_enabled);
        assert_eq!(cfg.max_history, 80);
        assert_eq!(cfg.position, NotificationPosition::TopRight);
        assert_eq!(cfg.margin_x, DEFAULT_MARGIN_X);
        assert_eq!(cfg.margin_y, DEFAULT_MARGIN_Y);
        assert_eq!(cfg.width, DEFAULT_WIDTH);
        assert!(cfg.compact);

        for (raw, expected) in [
            ("top-right", NotificationPosition::TopRight),
            ("top-left", NotificationPosition::TopLeft),
            ("top-center", NotificationPosition::TopCenter),
            ("bottom-right", NotificationPosition::BottomRight),
            ("bottom-left", NotificationPosition::BottomLeft),
            ("bottom-center", NotificationPosition::BottomCenter),
        ] {
            let parsed =
                parse_notifications_toml(&format!("position = \"{raw}\"\n")).expect("position");
            assert_eq!(parsed.position, expected);
        }
    }

    #[test]
    fn save_and_load_notifications_config_roundtrip_and_rejects_symlink() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "inerium_notif_cfg_test_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("create temp dir");

        let cfg_path = dir.join("notifications.toml");
        let missing = load_notifications_config_from(&cfg_path);
        assert_eq!(missing, NotificationsConfig::default());

        let custom = NotificationsConfig {
            history_enabled: false,
            max_history: 120,
            position: NotificationPosition::BottomLeft,
            margin_x: 24,
            margin_y: 16,
            width: 380,
            compact: false,
        };
        save_notifications_config_to(&cfg_path, &custom).expect("save config");
        let loaded = load_notifications_config_from(&cfg_path);
        assert_eq!(loaded, custom);

        let target = dir.join("real.toml");
        fs::write(&target, "").expect("create symlink target");
        let symlink_path = dir.join("symlink.toml");
        std::os::unix::fs::symlink(&target, &symlink_path).expect("create symlink");
        let err = save_notifications_config_to(&symlink_path, &custom)
            .expect_err("refuse to write through symlink");
        assert!(err.contains("symlink"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn notify_status_legacy_json_defaults_history_enabled_true() {
        let legacy = r#"{"dnd":false,"unread":1,"total":2}"#;
        let parsed: NotifyStatus = serde_json::from_str(legacy).expect("parse legacy status");
        assert_eq!(
            parsed,
            NotifyStatus {
                dnd: false,
                unread: 1,
                total: 2,
                history_enabled: true,
            }
        );
    }
}
