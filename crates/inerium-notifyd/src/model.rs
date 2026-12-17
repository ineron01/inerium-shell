#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Domain model, freedesktop hint parsing, ring-buffer store, and PNG thumbnail cache.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use inerium_tools::notifications::{
    NotificationAction, NotificationUrgency, NotificationsConfig, NotifyStatus, StoredNotification,
};
use zbus::zvariant::{OwnedValue, Value};

pub const MAX_HISTORY: usize = 50;
pub const LOW_TIMEOUT_MS: u32 = 3000;
pub const NORMAL_TIMEOUT_MS: u32 = 5000;
pub const MAX_IMAGE_DIM: u32 = 96;
pub const MAX_RAW_IMAGE_BYTES: usize = 16 * 1024 * 1024;

/// Freedesktop `NotificationClosed` close reason codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    ClosedByCall = 3,
    Undefined = 4,
}

impl CloseReason {
    /// Returns the wire-protocol `u32` code for this close reason.
    pub fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Events emitted by the backend toward the GTK4 UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    ShowToast {
        notification: StoredNotification,
        timeout_ms: Option<u32>,
    },
    HideToast {
        id: u32,
    },
    ClearToasts,
    ClearNonCriticalToasts,
    ReloadTheme,
    ReloadAppearance,
    ReloadConfig(NotificationsConfig),
    Shutdown,
}

/// Signals sent from the GTK4 UI or IPC into the backend Tokio/D-Bus loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonSignal {
    ToastExpired { id: u32 },
    ToastDismissed { id: u32 },
    InvokeAction { id: u32, action_key: String },
    Shutdown,
}

/// Raw freedesktop `image-data` / `icon_data` pixel buffer (`(iiibiiay)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawImageData {
    pub width: i32,
    pub height: i32,
    pub rowstride: i32,
    pub has_alpha: bool,
    pub bits_per_sample: i32,
    pub channels: i32,
    pub data: Vec<u8>,
}

impl RawImageData {
    /// Validates the pixel buffer, downscales to `MAX_IMAGE_DIM` if needed,
    /// and atomically writes `{id}.png` into `dir`.
    pub fn save_thumbnail_png(&self, dir: &Path, id: u32) -> Result<PathBuf, String> {
        if self.width <= 0 || self.height <= 0 {
            return Err("invalid image dimensions".to_string());
        }
        if self.bits_per_sample != 8 {
            return Err(format!("unsupported bits_per_sample: {}", self.bits_per_sample));
        }
        if self.channels != 3 && self.channels != 4 {
            return Err(format!("unsupported channel count: {}", self.channels));
        }
        if self.data.len() > MAX_RAW_IMAGE_BYTES {
            return Err("raw image buffer exceeds MAX_RAW_IMAGE_BYTES".to_string());
        }

        let width = u32::try_from(self.width).map_err(|_| "width out of range".to_string())?;
        let height = u32::try_from(self.height).map_err(|_| "height out of range".to_string())?;
        let channels =
            usize::try_from(self.channels).map_err(|_| "channels out of range".to_string())?;
        let rowstride =
            usize::try_from(self.rowstride).map_err(|_| "rowstride out of range".to_string())?;

        let width_usize = usize::try_from(width).map_err(|_| "width overflow".to_string())?;
        let height_usize = usize::try_from(height).map_err(|_| "height overflow".to_string())?;
        let min_rowstride = width_usize
            .checked_mul(channels)
            .ok_or_else(|| "rowstride calculation overflow".to_string())?;

        if rowstride < min_rowstride {
            return Err("rowstride smaller than width * channels".to_string());
        }

        let last_row_offset = height_usize
            .checked_sub(1)
            .and_then(|rows| rows.checked_mul(rowstride))
            .ok_or_else(|| "image offset calculation overflow".to_string())?;
        let required_len = last_row_offset
            .checked_add(min_rowstride)
            .ok_or_else(|| "image buffer size calculation overflow".to_string())?;

        if self.data.len() < required_len {
            return Err("raw image buffer smaller than required by dimensions and rowstride".to_string());
        }

        let mut rgba = image::RgbaImage::new(width, height);
        for y in 0..height_usize {
            let row_start = y
                .checked_mul(rowstride)
                .ok_or_else(|| "row offset overflow".to_string())?;
            for x in 0..width_usize {
                let px_offset = x
                    .checked_mul(channels)
                    .and_then(|dx| row_start.checked_add(dx))
                    .ok_or_else(|| "pixel offset overflow".to_string())?;

                let r = *self
                    .data
                    .get(px_offset)
                    .ok_or_else(|| "pixel R out of bounds".to_string())?;
                let g = *self
                    .data
                    .get(px_offset + 1)
                    .ok_or_else(|| "pixel G out of bounds".to_string())?;
                let b = *self
                    .data
                    .get(px_offset + 2)
                    .ok_or_else(|| "pixel B out of bounds".to_string())?;
                let a = if channels == 4 && self.has_alpha {
                    *self
                        .data
                        .get(px_offset + 3)
                        .ok_or_else(|| "pixel A out of bounds".to_string())?
                } else {
                    255
                };

                let px_x = u32::try_from(x).map_err(|_| "pixel x out of range".to_string())?;
                let px_y = u32::try_from(y).map_err(|_| "pixel y out of range".to_string())?;
                rgba.put_pixel(px_x, px_y, image::Rgba([r, g, b, a]));
            }
        }

        let dynamic = if width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
            image::DynamicImage::ImageRgba8(rgba).thumbnail(MAX_IMAGE_DIM, MAX_IMAGE_DIM)
        } else {
            image::DynamicImage::ImageRgba8(rgba)
        };

        fs::create_dir_all(dir)
            .map_err(|e| format!("failed to create icon cache dir {}: {e}", dir.display()))?;

        let target = dir.join(format!("{id}.png"));
        ensure_not_symlink(&target)?;

        let tmp_path = dir.join(format!(".{id}.{}.tmp.png", std::process::id()));
        ensure_not_symlink(&tmp_path)?;

        let write_result = (|| -> Result<(), String> {
            let file = File::create(&tmp_path)
                .map_err(|e| format!("failed to create temp icon {}: {e}", tmp_path.display()))?;
            let mut writer = BufWriter::new(file);
            dynamic
                .write_to(&mut writer, image::ImageFormat::Png)
                .map_err(|e| format!("failed to encode PNG thumbnail: {e}"))?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        ensure_not_symlink(&target)?;
        if let Err(err) = fs::rename(&tmp_path, &target) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("failed to rename temp icon to {}: {err}", target.display()));
        }

        Ok(target)
    }
}

fn ensure_not_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("refusing to write through symlink: {}", path.display()))
        }
        Ok(_) | Err(_) => Ok(()),
    }
}

/// Returns the runtime directory used for cached notification thumbnails.
pub fn icon_cache_dir() -> PathBuf {
    inerium_tools::sys::runtime_dir().join("inerium-notifyd-icons")
}

/// Removes regular `*.png` files from `dir` without following symlinks.
pub fn cleanup_icon_cache_dir(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("png") {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Parsed subset of freedesktop notification hints.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedHints {
    pub urgency: NotificationUrgency,
    pub transient: bool,
    pub resident: bool,
    pub progress: Option<u8>,
    pub image_path: Option<String>,
    pub image_data: Option<RawImageData>,
}

fn unwrap_value<'a>(mut v: &'a Value<'a>) -> &'a Value<'a> {
    while let Value::Value(inner) = v {
        v = inner;
    }
    v
}

fn value_to_i64(v: &Value<'_>) -> Option<i64> {
    match unwrap_value(v) {
        Value::U8(x) => Some(i64::from(*x)),
        Value::I16(x) => Some(i64::from(*x)),
        Value::U16(x) => Some(i64::from(*x)),
        Value::I32(x) => Some(i64::from(*x)),
        Value::U32(x) => Some(i64::from(*x)),
        Value::I64(x) => Some(*x),
        Value::U64(x) => i64::try_from(*x).ok(),
        _ => None,
    }
}

fn value_to_bool(v: &Value<'_>) -> Option<bool> {
    match unwrap_value(v) {
        Value::Bool(b) => Some(*b),
        other => value_to_i64(other).map(|n| n != 0),
    }
}

fn value_to_str<'a>(v: &'a Value<'a>) -> Option<&'a str> {
    match unwrap_value(v) {
        Value::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes.get(idx) == Some(&b'%')
            && let (Some(&hi), Some(&lo)) = (bytes.get(idx + 1), bytes.get(idx + 2))
            && let (Some(h), Some(l)) = (hex_nibble(hi), hex_nibble(lo))
        {
            out.push((h << 4) | l);
            idx += 3;
            continue;
        }
        if let Some(&b) = bytes.get(idx) {
            out.push(b);
        }
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_image_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("file://localhost/") {
        return Some(percent_decode_path(&format!("/{rest}")));
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        return Some(percent_decode_path(rest));
    }
    Some(trimmed.to_string())
}

fn parse_raw_image_data(v: &Value<'_>) -> Option<RawImageData> {
    let Value::Structure(structure) = unwrap_value(v) else {
        return None;
    };
    let fields = structure.fields();
    let [f_w, f_h, f_stride, f_alpha, f_bps, f_ch, f_data] = fields else {
        return None;
    };

    let width = i32::try_from(value_to_i64(f_w)?).ok()?;
    let height = i32::try_from(value_to_i64(f_h)?).ok()?;
    let rowstride = i32::try_from(value_to_i64(f_stride)?).ok()?;
    let has_alpha = value_to_bool(f_alpha)?;
    let bits_per_sample = i32::try_from(value_to_i64(f_bps)?).ok()?;
    let channels = i32::try_from(value_to_i64(f_ch)?).ok()?;

    let Value::Array(arr) = unwrap_value(f_data) else {
        return None;
    };
    if arr.len() > MAX_RAW_IMAGE_BYTES {
        return None;
    }

    let mut data = Vec::with_capacity(arr.len());
    for item in arr.iter() {
        let Value::U8(byte) = unwrap_value(item) else {
            return None;
        };
        data.push(*byte);
    }

    Some(RawImageData {
        width,
        height,
        rowstride,
        has_alpha,
        bits_per_sample,
        channels,
        data,
    })
}

/// Parses freedesktop notification hints into [`ParsedHints`].
pub fn parse_hints(hints: &HashMap<String, OwnedValue>) -> ParsedHints {
    let urgency = hints
        .get("urgency")
        .and_then(|v| value_to_i64(v))
        .and_then(|n| u8::try_from(n).ok())
        .map(NotificationUrgency::from_u8)
        .unwrap_or_default();

    let transient = hints
        .get("transient")
        .and_then(|v| value_to_bool(v))
        .unwrap_or(false);

    let resident = hints
        .get("resident")
        .and_then(|v| value_to_bool(v))
        .unwrap_or(false);

    let progress = hints
        .get("value")
        .and_then(|v| value_to_i64(v))
        .map(|n| n.clamp(0, 100) as u8);

    let image_path = hints
        .get("image-path")
        .or_else(|| hints.get("image_path"))
        .and_then(|v| value_to_str(v))
        .and_then(normalize_image_path);

    let image_data = hints
        .get("image-data")
        .or_else(|| hints.get("image_data"))
        .or_else(|| hints.get("icon_data"))
        .and_then(|v| parse_raw_image_data(v));

    ParsedHints {
        urgency,
        transient,
        resident,
        progress,
        image_path,
        image_data,
    }
}

/// Parses freedesktop `[key, label, ...]` action pairs, skipping empty keys.
pub fn parse_actions(raw: &[String]) -> Vec<NotificationAction> {
    let mut actions = Vec::new();
    for [key, label] in raw.as_chunks::<2>().0 {
        if key.is_empty() {
            continue;
        }
        actions.push(NotificationAction {
            key: key.clone(),
            label: label.clone(),
        });
    }
    actions
}

/// Resolves the toast auto-expiration timeout in milliseconds.
pub fn resolve_timeout_ms(urgency: NotificationUrgency, expire_timeout: i32) -> Option<u32> {
    if expire_timeout == 0 {
        return None;
    }
    if expire_timeout > 0 {
        return u32::try_from(expire_timeout).ok();
    }
    match urgency {
        NotificationUrgency::Low => Some(LOW_TIMEOUT_MS),
        NotificationUrgency::Normal => Some(NORMAL_TIMEOUT_MS),
        NotificationUrgency::Critical => None,
    }
}

/// Normalized incoming notification passed to [`NotifyStore::push_notify`].
#[derive(Debug, Clone)]
pub struct IncomingNotification {
    pub replaces_id: u32,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<String>,
    pub hints: ParsedHints,
    pub expire_timeout: i32,
}

/// Result of inserting a notification into [`NotifyStore`].
#[derive(Debug, Clone)]
pub struct PushOutcome {
    pub notification: StoredNotification,
    pub timeout_ms: Option<u32>,
    pub show_toast: bool,
    pub immediate_close_reason: Option<CloseReason>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// In-memory ring-buffer store for notifications, DND state, and owned icon files.
#[derive(Debug)]
pub struct NotifyStore {
    next_id: u32,
    dnd: bool,
    history_enabled: bool,
    max_history: usize,
    history: VecDeque<StoredNotification>,
    owned_icons: HashMap<u32, PathBuf>,
    dbus_open_ids: HashMap<u32, NotificationUrgency>,
    icon_dir: PathBuf,
}

impl NotifyStore {
    /// Creates a new empty [`NotifyStore`] with default configuration.
    pub fn new(icon_dir: PathBuf) -> Self {
        Self::with_config(icon_dir, NotificationsConfig::default())
    }

    /// Creates a new empty [`NotifyStore`] using `icon_dir` and normalized `cfg`.
    pub fn with_config(icon_dir: PathBuf, cfg: NotificationsConfig) -> Self {
        let cfg = cfg.normalized();
        Self {
            next_id: 1,
            dnd: false,
            history_enabled: cfg.history_enabled,
            max_history: cfg.max_history,
            history: VecDeque::with_capacity(cfg.max_history),
            owned_icons: HashMap::new(),
            dbus_open_ids: HashMap::new(),
            icon_dir,
        }
    }

    /// Returns the current [`NotifyStatus`] summary.
    pub fn status(&self) -> NotifyStatus {
        let unread = self.history.iter().filter(|n| !n.read).count();
        NotifyStatus {
            dnd: self.dnd,
            unread,
            total: self.history.len(),
            history_enabled: self.history_enabled,
        }
    }

    /// Returns the current [`NotifyStatus`] and a snapshot of stored notifications (newest first).
    pub fn list(&self) -> (NotifyStatus, Vec<StoredNotification>) {
        (self.status(), self.history.iter().cloned().collect())
    }

    /// Inserts or replaces a notification and returns the resulting [`PushOutcome`].
    pub fn push_notify(&mut self, incoming: IncomingNotification) -> PushOutcome {
        let id = self.allocate_id(incoming.replaces_id);

        let image_path = if let Some(raw_img) = incoming.hints.image_data.as_ref() {
            match raw_img.save_thumbnail_png(&self.icon_dir, id) {
                Ok(path) => {
                    if let Some(prev) = self.owned_icons.insert(id, path.clone())
                        && prev != path
                    {
                        let _ = fs::remove_file(prev);
                    }
                    Some(path.to_string_lossy().into_owned())
                }
                Err(_) => {
                    self.remove_owned_icon(id);
                    incoming.hints.image_path
                }
            }
        } else {
            self.remove_owned_icon(id);
            incoming.hints.image_path
        };

        let timeout_ms = resolve_timeout_ms(incoming.hints.urgency, incoming.expire_timeout);
        let notification = StoredNotification {
            id,
            app_name: incoming.app_name,
            summary: incoming.summary,
            body: incoming.body,
            app_icon: incoming.app_icon,
            image_path,
            urgency: incoming.hints.urgency,
            progress: incoming.hints.progress,
            timestamp: now_unix_secs(),
            actions: parse_actions(&incoming.actions),
            read: false,
            resident: incoming.hints.resident,
        };

        if self.history_enabled && !incoming.hints.transient {
            if let Some(pos) = self.history.iter().position(|item| item.id == id) {
                let _ = self.history.remove(pos);
            }
            self.history.push_front(notification.clone());
            while self.history.len() > self.max_history {
                if let Some(evicted) = self.history.pop_back() {
                    self.remove_owned_icon(evicted.id);
                }
            }
        }

        self.dbus_open_ids.insert(id, notification.urgency);

        if self.dnd && notification.urgency != NotificationUrgency::Critical {
            self.dbus_open_ids.remove(&id);
            if !self.history_enabled || incoming.hints.transient {
                self.remove_owned_icon(id);
            }
            PushOutcome {
                notification,
                timeout_ms,
                show_toast: false,
                immediate_close_reason: Some(CloseReason::Expired),
            }
        } else {
            PushOutcome {
                notification,
                timeout_ms,
                show_toast: true,
                immediate_close_reason: None,
            }
        }
    }

    /// Handles `org.freedesktop.Notifications.CloseNotification(id)`.
    /// Returns `true` if `NotificationClosed(ClosedByCall)` should be emitted.
    pub fn close_by_dbus(&mut self, id: u32) -> bool {
        if let Some(pos) = self.history.iter().position(|item| item.id == id) {
            let _ = self.history.remove(pos);
        }
        self.remove_owned_icon(id);
        self.dbus_open_ids.remove(&id).is_some()
    }

    /// Marks an active toast as expired without removing the notification from history.
    /// Returns `true` if `NotificationClosed(Expired)` should be emitted.
    pub fn mark_toast_expired(&mut self, id: u32) -> bool {
        if !self.history.iter().any(|item| item.id == id) {
            self.remove_owned_icon(id);
        }
        self.dbus_open_ids.remove(&id).is_some()
    }

    /// Expires all currently open non-critical D-Bus notifications (e.g. when entering DND),
    /// preserving critical toasts and stored history while cleaning up transient owned icons.
    pub fn expire_non_critical_open(&mut self) -> Vec<u32> {
        let expired_ids: Vec<u32> = self
            .dbus_open_ids
            .iter()
            .filter_map(|(&id, &urgency)| {
                (urgency != NotificationUrgency::Critical).then_some(id)
            })
            .collect();
        for &id in &expired_ids {
            self.dbus_open_ids.remove(&id);
            if !self.history.iter().any(|item| item.id == id) {
                self.remove_owned_icon(id);
            }
        }
        expired_ids
    }

    /// Dismisses a notification from history and removes its owned icon if any.
    /// Returns `true` if `NotificationClosed(Dismissed)` should be emitted.
    pub fn dismiss(&mut self, id: u32) -> bool {
        if let Some(pos) = self.history.iter().position(|item| item.id == id) {
            let _ = self.history.remove(pos);
        }
        self.remove_owned_icon(id);
        self.dbus_open_ids.remove(&id).is_some()
    }

    /// Clears all notifications from history and returns all open D-Bus IDs
    /// that require `NotificationClosed(Dismissed)`.
    pub fn clear_all(&mut self) -> Vec<u32> {
        self.history.clear();
        let owned: Vec<PathBuf> = self.owned_icons.drain().map(|(_, p)| p).collect();
        for path in owned {
            let _ = fs::remove_file(path);
        }
        self.dbus_open_ids.drain().map(|(id, _)| id).collect()
    }

    /// Marks every stored notification as read. Returns `true` if any changed.
    pub fn mark_all_read(&mut self) -> bool {
        let mut changed = false;
        for item in &mut self.history {
            if !item.read {
                item.read = true;
                changed = true;
            }
        }
        changed
    }

    /// Sets Do Not Disturb mode, returning `(status, changed)`.
    pub fn set_dnd(&mut self, enabled: bool) -> (NotifyStatus, bool) {
        let changed = self.dnd != enabled;
        self.dnd = enabled;
        (self.status(), changed)
    }

    /// Toggles Do Not Disturb mode and returns the updated [`NotifyStatus`].
    pub fn toggle_dnd(&mut self) -> NotifyStatus {
        self.dnd = !self.dnd;
        self.status()
    }

    /// Applies a new [`NotificationsConfig`], clearing or trimming history as needed.
    /// Returns `true` if `history_enabled`, `max_history`, or history length changed.
    pub fn apply_config(&mut self, cfg: NotificationsConfig) -> bool {
        let cfg = cfg.normalized();
        let prev_enabled = self.history_enabled;
        let prev_max = self.max_history;
        let prev_len = self.history.len();

        self.history_enabled = cfg.history_enabled;
        self.max_history = cfg.max_history;

        if !self.history_enabled {
            self.history.clear();
            let stale_ids: Vec<u32> = self
                .owned_icons
                .keys()
                .copied()
                .filter(|id| !self.dbus_open_ids.contains_key(id))
                .collect();
            for id in stale_ids {
                self.remove_owned_icon(id);
            }
        } else {
            while self.history.len() > self.max_history {
                if let Some(evicted) = self.history.pop_back()
                    && !self.dbus_open_ids.contains_key(&evicted.id)
                {
                    self.remove_owned_icon(evicted.id);
                }
            }
        }

        prev_enabled != self.history_enabled
            || prev_max != self.max_history
            || prev_len != self.history.len()
    }

    /// Returns whether the stored notification with `id` has `resident == true`.
    pub fn is_resident(&self, id: u32) -> bool {
        self.history
            .iter()
            .find(|item| item.id == id)
            .is_some_and(|item| item.resident)
    }

    fn allocate_id(&mut self, replaces_id: u32) -> u32 {
        if replaces_id > 0 {
            if replaces_id >= self.next_id {
                self.next_id = replaces_id.wrapping_add(1);
                if self.next_id == 0 {
                    self.next_id = 1;
                }
            }
            return replaces_id;
        }
        let id = if self.next_id == 0 { 1 } else { self.next_id };
        self.next_id = id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        id
    }

    fn remove_owned_icon(&mut self, id: u32) {
        if let Some(path) = self.owned_icons.remove(&id) {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs as unix_fs;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "inerium-notifyd-model-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_incoming(summary: &str) -> IncomingNotification {
        IncomingNotification {
            replaces_id: 0,
            app_name: "test-app".to_string(),
            app_icon: String::new(),
            summary: summary.to_string(),
            body: String::new(),
            actions: Vec::new(),
            hints: ParsedHints::default(),
            expire_timeout: -1,
        }
    }

    #[test]
    fn replaces_id_updates_existing_and_moves_to_front() {
        let dir = TempDir::new("replaces");
        let mut store = NotifyStore::new(dir.0.clone());

        let first = store.push_notify(make_incoming("first"));
        let second = store.push_notify(make_incoming("second"));
        assert_eq!(first.notification.id, 1);
        assert_eq!(second.notification.id, 2);

        let mut replacement = make_incoming("first-updated");
        replacement.replaces_id = 1;
        let updated = store.push_notify(replacement);
        assert_eq!(updated.notification.id, 1);

        let (status, items) = store.list();
        assert_eq!(status.total, 2);
        assert_eq!(items[0].id, 1);
        assert_eq!(items[0].summary, "first-updated");
        assert_eq!(items[1].id, 2);
    }

    #[test]
    fn overflow_max_history_removes_owned_icons_but_preserves_external_paths() {
        let dir = TempDir::new("overflow");
        let external_file = dir.0.join("external-screenshot.png");
        fs::write(&external_file, b"keep-me").expect("write external file");

        let mut store = NotifyStore::new(dir.0.join("cache"));

        // Entry 1: owned icon from image_data
        let mut first = make_incoming("owned-1");
        first.hints.image_data = Some(RawImageData {
            width: 2,
            height: 2,
            rowstride: 6,
            has_alpha: false,
            bits_per_sample: 8,
            channels: 3,
            data: vec![255; 12],
        });
        let first_out = store.push_notify(first);
        let owned_path = PathBuf::from(first_out.notification.image_path.expect("owned path"));
        assert!(owned_path.exists());

        // Entry 2: external image_path (must never be deleted)
        let mut second = make_incoming("external-2");
        second.hints.image_path = Some(external_file.to_string_lossy().into_owned());
        store.push_notify(second);

        // Push MAX_HISTORY more notifications to evict both entry 1 and entry 2
        for idx in 0..MAX_HISTORY {
            store.push_notify(make_incoming(&format!("fill-{idx}")));
        }

        let (status, _) = store.list();
        assert_eq!(status.total, MAX_HISTORY);
        assert!(!owned_path.exists(), "owned icon should be removed on eviction");
        assert!(external_file.exists(), "external file must never be deleted");
    }

    #[test]
    fn transient_notification_is_not_stored_in_history() {
        let dir = TempDir::new("transient");
        let mut store = NotifyStore::new(dir.0.clone());

        let mut incoming = make_incoming("ephemeral");
        incoming.hints.transient = true;
        let out = store.push_notify(incoming);
        assert!(out.show_toast);
        assert_eq!(store.status().total, 0);
        assert!(store.mark_toast_expired(out.notification.id));
    }

    #[test]
    fn dnd_suppresses_toast_and_emits_immediate_close_reason() {
        let dir = TempDir::new("dnd");
        let mut store = NotifyStore::new(dir.0.clone());
        let (status, changed) = store.set_dnd(true);
        assert!(status.dnd);
        assert!(changed);

        let out = store.push_notify(make_incoming("during-dnd"));
        assert!(!out.show_toast);
        assert_eq!(out.immediate_close_reason, Some(CloseReason::Expired));
        assert_eq!(store.status().total, 1);
        // Should not emit a second NotificationClosed later
        assert!(!store.mark_toast_expired(out.notification.id));
    }

    #[test]
    fn mark_toast_expired_keeps_history_and_deduplicates_close() {
        let dir = TempDir::new("expired");
        let mut store = NotifyStore::new(dir.0.clone());

        let out = store.push_notify(make_incoming("persist"));
        let id = out.notification.id;

        assert!(store.mark_toast_expired(id));
        assert!(!store.mark_toast_expired(id));
        assert_eq!(store.status().total, 1);

        // Dismissing after expiration removes from history, but does not re-emit NotificationClosed
        assert!(!store.dismiss(id));
        assert_eq!(store.status().total, 0);
    }

    #[test]
    fn parse_actions_handles_odd_elements_and_empty_keys() {
        let raw = vec![
            "".to_string(),
            "Ignored".to_string(),
            "open".to_string(),
            "Open".to_string(),
            "dangling".to_string(),
        ];
        let parsed = parse_actions(&raw);
        assert_eq!(
            parsed,
            vec![NotificationAction {
                key: "open".to_string(),
                label: "Open".to_string()
            }]
        );
    }

    #[test]
    fn resolve_timeout_ms_matches_spec() {
        assert_eq!(resolve_timeout_ms(NotificationUrgency::Normal, 0), None);
        assert_eq!(resolve_timeout_ms(NotificationUrgency::Low, 1500), Some(1500));
        assert_eq!(resolve_timeout_ms(NotificationUrgency::Low, -1), Some(LOW_TIMEOUT_MS));
        assert_eq!(
            resolve_timeout_ms(NotificationUrgency::Normal, -1),
            Some(NORMAL_TIMEOUT_MS)
        );
        assert_eq!(resolve_timeout_ms(NotificationUrgency::Critical, -1), None);
    }

    #[test]
    fn raw_image_data_saves_rgb_rgba_padded_scaled_and_rejects_invalid() {
        let dir = TempDir::new("img");

        // 1. RGB 3 channels
        let rgb = RawImageData {
            width: 4,
            height: 3,
            rowstride: 12,
            has_alpha: false,
            bits_per_sample: 8,
            channels: 3,
            data: vec![100; 36],
        };
        let p1 = rgb.save_thumbnail_png(&dir.0, 1).expect("save rgb");
        assert_eq!(image::open(&p1).expect("open rgb").width(), 4);

        // 2. RGBA 4 channels with rowstride padding + >96px downscale
        let width = 192;
        let height = 96;
        let rowstride = width * 4 + 16;
        let rgba = RawImageData {
            width,
            height,
            rowstride,
            has_alpha: true,
            bits_per_sample: 8,
            channels: 4,
            data: vec![200; (rowstride * height) as usize],
        };
        let p2 = rgba.save_thumbnail_png(&dir.0, 2).expect("save scaled rgba");
        let decoded = image::open(&p2).expect("open scaled rgba");
        assert!(decoded.width() <= MAX_IMAGE_DIM);
        assert!(decoded.height() <= MAX_IMAGE_DIM);

        // 3. Symlink guard
        let target_real = dir.0.join("real.png");
        fs::write(&target_real, b"x").expect("write real");
        unix_fs::symlink(&target_real, dir.0.join("3.png")).expect("create symlink");
        assert!(rgb.save_thumbnail_png(&dir.0, 3).is_err());

        // 4. Invalid dimensions
        let bad = RawImageData {
            width: 0,
            height: 10,
            rowstride: 40,
            has_alpha: true,
            bits_per_sample: 8,
            channels: 4,
            data: vec![0; 400],
        };
        assert!(bad.save_thumbnail_png(&dir.0, 4).is_err());
    }

    #[test]
    fn dnd_allows_critical_notifications() {
        let dir = TempDir::new("dnd-critical");
        let mut store = NotifyStore::new(dir.0.clone());
        store.set_dnd(true);

        let mut incoming = make_incoming("critical-alert");
        incoming.hints.urgency = NotificationUrgency::Critical;

        let out = store.push_notify(incoming);
        assert!(out.show_toast);
        assert_eq!(out.immediate_close_reason, None);
        assert!(store.dismiss(out.notification.id));
    }

    #[test]
    fn expire_non_critical_open_preserves_critical_and_history() {
        let dir = TempDir::new("expire-non-critical");
        let mut store = NotifyStore::new(dir.0.join("cache"));

        let persistent_out = store.push_notify(make_incoming("persistent"));

        let mut transient = make_incoming("transient");
        transient.hints.transient = true;
        transient.hints.image_data = Some(RawImageData {
            width: 2,
            height: 2,
            rowstride: 6,
            has_alpha: false,
            bits_per_sample: 8,
            channels: 3,
            data: vec![128; 12],
        });
        let transient_out = store.push_notify(transient);
        let transient_icon = PathBuf::from(
            transient_out
                .notification
                .image_path
                .expect("transient owned icon"),
        );
        assert!(transient_icon.exists());

        let mut critical = make_incoming("critical");
        critical.hints.urgency = NotificationUrgency::Critical;
        let critical_out = store.push_notify(critical);

        let mut expired = store.expire_non_critical_open();
        expired.sort_unstable();
        assert_eq!(
            expired,
            vec![persistent_out.notification.id, transient_out.notification.id]
        );
        assert_eq!(store.status().total, 2);
        assert!(!transient_icon.exists());
        assert!(store.expire_non_critical_open().is_empty());
        assert!(store.dismiss(critical_out.notification.id));
    }

    #[test]
    fn parse_hints_extracts_all_supported_fields() {
        let mut hints: HashMap<String, OwnedValue> = HashMap::new();
        hints.insert("urgency".to_string(), OwnedValue::from(2u8));
        hints.insert("transient".to_string(), OwnedValue::from(true));
        hints.insert("resident".to_string(), OwnedValue::from(true));
        hints.insert("value".to_string(), OwnedValue::from(150i32));
        hints.insert(
            "image-path".to_string(),
            OwnedValue::try_from(Value::from("file:///tmp/my%20shot.png"))
                .expect("image-path OwnedValue"),
        );
        hints.insert(
            "image-data".to_string(),
            OwnedValue::try_from(Value::from((
                2i32,
                2i32,
                8i32,
                true,
                8i32,
                4i32,
                vec![1u8; 16],
            )))
            .expect("image-data OwnedValue"),
        );

        let parsed = parse_hints(&hints);
        assert_eq!(parsed.urgency, NotificationUrgency::Critical);
        assert!(parsed.transient);
        assert!(parsed.resident);
        assert_eq!(parsed.progress, Some(100));
        assert_eq!(parsed.image_path.as_deref(), Some("/tmp/my shot.png"));
        assert_eq!(
            parsed.image_data,
            Some(RawImageData {
                width: 2,
                height: 2,
                rowstride: 8,
                has_alpha: true,
                bits_per_sample: 8,
                channels: 4,
                data: vec![1u8; 16],
            })
        );

        let mut negative_val: HashMap<String, OwnedValue> = HashMap::new();
        negative_val.insert("value".to_string(), OwnedValue::from(-10i32));
        assert_eq!(parse_hints(&negative_val).progress, Some(0));
    }

    #[test]
    fn history_disabled_skips_storage_and_cleans_icons_on_expire() {
        let dir = TempDir::new("history-disabled");
        let cfg = NotificationsConfig {
            history_enabled: false,
            max_history: 50,
            ..NotificationsConfig::default()
        };
        let mut store = NotifyStore::with_config(dir.0.join("cache"), cfg);

        let mut incoming = make_incoming("toast-only");
        incoming.hints.image_data = Some(RawImageData {
            width: 2,
            height: 2,
            rowstride: 6,
            has_alpha: false,
            bits_per_sample: 8,
            channels: 3,
            data: vec![100; 12],
        });

        let out = store.push_notify(incoming);
        assert!(out.show_toast);
        let status = store.status();
        assert_eq!(status.total, 0);
        assert!(!status.history_enabled);

        let icon_path = PathBuf::from(out.notification.image_path.expect("owned icon path"));
        assert!(icon_path.exists());

        assert!(store.mark_toast_expired(out.notification.id));
        assert!(!icon_path.exists());
    }

    #[test]
    fn apply_config_disabling_history_clears_stored_items_and_keeps_open_toast_icon() {
        let dir = TempDir::new("apply-disable");
        let mut store = NotifyStore::new(dir.0.join("cache"));

        let mut first = make_incoming("first");
        first.hints.image_data = Some(RawImageData {
            width: 2,
            height: 2,
            rowstride: 6,
            has_alpha: false,
            bits_per_sample: 8,
            channels: 3,
            data: vec![50; 12],
        });
        let first_out = store.push_notify(first);
        let first_icon = PathBuf::from(first_out.notification.image_path.expect("first icon"));
        assert!(store.mark_toast_expired(first_out.notification.id));

        let mut second = make_incoming("second");
        second.hints.image_data = Some(RawImageData {
            width: 2,
            height: 2,
            rowstride: 6,
            has_alpha: false,
            bits_per_sample: 8,
            channels: 3,
            data: vec![80; 12],
        });
        let second_out = store.push_notify(second);
        let second_icon = PathBuf::from(second_out.notification.image_path.expect("second icon"));

        assert_eq!(store.status().total, 2);
        assert!(first_icon.exists());
        assert!(second_icon.exists());

        let changed = store.apply_config(NotificationsConfig {
            history_enabled: false,
            max_history: 50,
            ..NotificationsConfig::default()
        });
        assert!(changed);
        assert_eq!(store.status().total, 0);
        assert!(!store.status().history_enabled);
        assert!(!first_icon.exists());
        assert!(second_icon.exists());

        assert!(store.mark_toast_expired(second_out.notification.id));
        assert!(!second_icon.exists());
    }

    #[test]
    fn apply_config_shrinking_max_history_trims_oldest() {
        let dir = TempDir::new("apply-shrink");
        let mut store = NotifyStore::new(dir.0.join("cache"));

        for i in 1..=8 {
            let out = store.push_notify(make_incoming(&format!("n{i}")));
            assert!(store.mark_toast_expired(out.notification.id));
        }
        assert_eq!(store.status().total, 8);

        let changed = store.apply_config(NotificationsConfig {
            history_enabled: true,
            max_history: 5,
            ..NotificationsConfig::default()
        });
        assert!(changed);

        let (status, items) = store.list();
        assert_eq!(status.total, 5);
        assert_eq!(items.len(), 5);
        assert_eq!(items[0].summary, "n8");
        assert_eq!(items[4].summary, "n4");
    }
}
