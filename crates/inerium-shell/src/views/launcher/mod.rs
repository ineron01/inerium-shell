#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod calc;
pub mod clipboard;
pub mod desktop;
pub mod search;
pub mod ui;
pub mod windows;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use gio::prelude::*;

struct LauncherIndexCache {
    apps: Vec<desktop::DesktopApp>,
    history: HashMap<String, u32>,
    path_bins: Vec<String>,
    has_novpn: bool,
    initialized: bool,
}

static INDEX_CACHE: LazyLock<RwLock<LauncherIndexCache>> = LazyLock::new(|| {
    RwLock::new(LauncherIndexCache {
        apps: Vec::new(),
        history: HashMap::new(),
        path_bins: Vec::new(),
        has_novpn: false,
        initialized: false,
    })
});

static SCAN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static RESCAN_PENDING: AtomicBool = AtomicBool::new(false);

/// Returns whether the in-memory desktop index cache has completed its initial scan.
pub fn is_index_initialized() -> bool {
    INDEX_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .initialized
}

/// Triggers an initial background index scan if not yet initialized.
pub fn warmup_index() {
    if !is_index_initialized() {
        refresh_index_async();
    }
}

/// Scans `.desktop` entries, frecency history, and `novpn` availability in a background thread.
pub fn refresh_index_async() {
    if SCAN_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        RESCAN_PENDING.store(true, Ordering::Release);
        return;
    }

    std::thread::spawn(|| {
        loop {
            RESCAN_PENDING.store(false, Ordering::Release);

            let apps = desktop::scan_desktop_apps();
            let history = desktop::load_history_from(&desktop::history_file_path());
            let path_bins = calc::scan_path_executables();
            let has_novpn = inerium_tools::desktop::command_in_path("novpn");

            {
                let mut guard = INDEX_CACHE.write().unwrap_or_else(|e| e.into_inner());
                guard.apps = apps;
                guard.history = history;
                guard.path_bins = path_bins;
                guard.has_novpn = has_novpn;
                guard.initialized = true;
            }

            if !RESCAN_PENDING.swap(false, Ordering::AcqRel) {
                SCAN_IN_FLIGHT.store(false, Ordering::Release);
                if RESCAN_PENDING.load(Ordering::Acquire)
                    && SCAN_IN_FLIGHT
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    continue;
                }
                break;
            }
        }
    });
}

/// Returns a snapshot of `(apps, history, has_novpn)` from the in-memory cache without I/O.
pub fn get_cached_snapshot() -> (Vec<desktop::DesktopApp>, HashMap<String, u32>, bool) {
    let guard = INDEX_CACHE.read().unwrap_or_else(|e| e.into_inner());
    (guard.apps.clone(), guard.history.clone(), guard.has_novpn)
}

/// Returns the cached `$PATH` executable list without performing filesystem I/O.
pub fn get_cached_path_bins() -> Vec<String> {
    INDEX_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .path_bins
        .clone()
}

/// Immediately increments `desktop_id` in memory and persists it asynchronously.
pub fn bump_history_in_memory(desktop_id: &str) {
    {
        let mut guard = INDEX_CACHE.write().unwrap_or_else(|e| e.into_inner());
        let entry = guard.history.entry(desktop_id.to_string()).or_insert(0);
        *entry = entry.saturating_add(1);
    }

    let id = desktop_id.to_string();
    std::thread::spawn(move || {
        let _ = desktop::record_launch_to(&desktop::history_file_path(), &id);
    });
}

/// Attaches debounced `gio::FileMonitor` watchers to existing XDG application directories.
pub fn start_desktop_monitors() -> Vec<gio::FileMonitor> {
    let mut monitors = Vec::new();
    let debounce_source: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));

    for dir in desktop::xdg_application_dirs() {
        if !dir.is_dir() {
            continue;
        }
        let gfile = gio::File::for_path(&dir);
        let Ok(monitor) =
            gfile.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        else {
            continue;
        };

        let debounce_ref = Rc::clone(&debounce_source);
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(prev) = debounce_ref.take() {
                prev.remove();
            }
            let inner_ref = Rc::clone(&debounce_ref);
            let src = glib::timeout_add_local_once(Duration::from_millis(250), move || {
                inner_ref.set(None);
                refresh_index_async();
            });
            debounce_ref.set(Some(src));
        });

        monitors.push(monitor);
    }

    monitors
}

/// Active mode of the native launcher popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherMode {
    Drun,
    Window,
    Clipboard,
    ClipboardImages,
}

impl LauncherMode {
    /// Parses a CLI/IPC mode string into a [`LauncherMode`].
    pub fn parse_mode(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "drun" | "launcher:drun" => Some(Self::Drun),
            "window" | "launcher:window" => Some(Self::Window),
            "clipboard" | "launcher:clipboard" => Some(Self::Clipboard),
            "clipboard-images" | "launcher:clipboard-images" => Some(Self::ClipboardImages),
            _ => None,
        }
    }

    /// Returns the IPC view name associated with this launcher mode.
    pub const fn as_view_name(self) -> &'static str {
        match self {
            Self::Drun => "launcher:drun",
            Self::Window => "launcher:window",
            Self::Clipboard => "launcher:clipboard",
            Self::ClipboardImages => "launcher:clipboard-images",
        }
    }
}

/// Parsed launcher search query with optional `novpn` prefix state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedQuery {
    pub raw: String,
    pub term: String,
    pub novpn_prefix: bool,
}

fn strip_prefix_case_insensitive<'a>(s: &'a str, prefix_lower: &str) -> Option<&'a str> {
    let mut s_chars = s.char_indices();
    for expected in prefix_lower.chars() {
        let (_, actual) = s_chars.next()?;
        if !actual.to_lowercase().eq(expected.to_lowercase()) {
            return None;
        }
    }
    match s_chars.next() {
        Some((idx, _)) => s.get(idx..),
        None => Some(""),
    }
}

/// Parses a launcher input string, detecting the `"novpn "` (or `"тщмзт "`) prefix
/// when `novpn_available` is true.
pub fn parse_launcher_query(input: &str, novpn_available: bool) -> ParsedQuery {
    if novpn_available {
        let trimmed_start = input.trim_start();
        if let Some(rest) = strip_prefix_case_insensitive(trimmed_start, "novpn ")
            .or_else(|| strip_prefix_case_insensitive(trimmed_start, "тщмзт "))
        {
            return ParsedQuery {
                raw: input.to_string(),
                term: rest.trim().to_string(),
                novpn_prefix: true,
            };
        }
    }

    ParsedQuery {
        raw: input.to_string(),
        term: input.trim().to_string(),
        novpn_prefix: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_launcher_mode_roundtrip() {
        assert_eq!(LauncherMode::parse_mode("drun"), Some(LauncherMode::Drun));
        assert_eq!(
            LauncherMode::parse_mode("launcher:window"),
            Some(LauncherMode::Window)
        );
        assert_eq!(
            LauncherMode::parse_mode("clipboard"),
            Some(LauncherMode::Clipboard)
        );
        assert_eq!(
            LauncherMode::parse_mode("clipboard-images"),
            Some(LauncherMode::ClipboardImages)
        );
        assert_eq!(LauncherMode::parse_mode("unknown"), None);
        assert_eq!(LauncherMode::Drun.as_view_name(), "launcher:drun");
        assert_eq!(LauncherMode::Window.as_view_name(), "launcher:window");
        assert_eq!(LauncherMode::Clipboard.as_view_name(), "launcher:clipboard");
        assert_eq!(
            LauncherMode::ClipboardImages.as_view_name(),
            "launcher:clipboard-images"
        );
    }

    #[test]
    fn test_parse_launcher_query_novpn_variants() {
        let q1 = parse_launcher_query("novpn telegram", true);
        assert!(q1.novpn_prefix);
        assert_eq!(q1.term, "telegram");

        let q2 = parse_launcher_query("  NOVPN   chrome  ", true);
        assert!(q2.novpn_prefix);
        assert_eq!(q2.term, "chrome");

        let q3 = parse_launcher_query("тщмзт еудупкфь", true);
        assert!(q3.novpn_prefix);
        assert_eq!(q3.term, "еудупкфь");

        let q4 = parse_launcher_query("ТЩМЗТ ", true);
        assert!(q4.novpn_prefix);
        assert_eq!(q4.term, "");

        // Without trailing space, "novpn" is a normal search term.
        let q5 = parse_launcher_query("novpn", true);
        assert!(!q5.novpn_prefix);
        assert_eq!(q5.term, "novpn");

        let q6 = parse_launcher_query("тщмзт", true);
        assert!(!q6.novpn_prefix);
        assert_eq!(q6.term, "тщмзт");

        // Disabled novpn never activates the prefix.
        let q7 = parse_launcher_query("novpn telegram", false);
        assert!(!q7.novpn_prefix);
        assert_eq!(q7.term, "novpn telegram");
    }
}
