#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

//! Linux sysfs rfkill discovery and block-state inspection (`/sys/class/rfkill`).

use std::fs;
use std::path::{Path, PathBuf};

use crate::sysfs::read_sysfs_str;

/// Checks whether at least one rfkill node of `kind` in `rfkill_dir` is unblocked.
///
/// Returns `None` if `rfkill_dir` cannot be read or contains no matching nodes.
pub fn is_rfkill_unblocked_in(rfkill_dir: &Path, kind: &str) -> Option<bool> {
    let entries = fs::read_dir(rfkill_dir).ok()?;
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();

    let mut found = false;
    let mut any_unblocked = false;

    for entry in dirs {
        if read_sysfs_str(&entry.join("type")) != kind {
            continue;
        }
        found = true;

        let soft_path = entry.join("soft");
        let hard_path = entry.join("hard");
        let unblocked = if soft_path.exists() || hard_path.exists() {
            read_sysfs_str(&soft_path) != "1" && read_sysfs_str(&hard_path) != "1"
        } else {
            read_sysfs_str(&entry.join("state")) == "1"
        };

        if unblocked {
            any_unblocked = true;
        }
    }

    if found {
        Some(any_unblocked)
    } else {
        None
    }
}

/// Checks whether at least one `/sys/class/rfkill` node of `kind` is unblocked.
pub fn is_rfkill_unblocked(kind: &str) -> Option<bool> {
    is_rfkill_unblocked_in(Path::new("/sys/class/rfkill"), kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_rfkill_dir(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "inerium_rfkill_test_{}_{}_{}",
            label,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_missing_dir_and_no_matching_kind() {
        let missing = Path::new("/nonexistent/inerium/rfkill/path");
        assert_eq!(is_rfkill_unblocked_in(missing, "wlan"), None);

        let dir = temp_rfkill_dir("no_match");
        let node = dir.join("rfkill0");
        fs::create_dir_all(&node).unwrap();
        fs::write(node.join("type"), "bluetooth\n").unwrap();
        fs::write(node.join("soft"), "0\n").unwrap();
        fs::write(node.join("hard"), "0\n").unwrap();

        assert_eq!(is_rfkill_unblocked_in(&dir, "wlan"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_soft_and_hard_flags() {
        let dir = temp_rfkill_dir("soft_hard");
        let node = dir.join("rfkill0");
        fs::create_dir_all(&node).unwrap();
        fs::write(node.join("type"), "wlan\n").unwrap();

        fs::write(node.join("soft"), "0\n").unwrap();
        fs::write(node.join("hard"), "0\n").unwrap();
        assert_eq!(is_rfkill_unblocked_in(&dir, "wlan"), Some(true));

        fs::write(node.join("soft"), "1\n").unwrap();
        assert_eq!(is_rfkill_unblocked_in(&dir, "wlan"), Some(false));

        fs::write(node.join("soft"), "0\n").unwrap();
        fs::write(node.join("hard"), "1\n").unwrap();
        assert_eq!(is_rfkill_unblocked_in(&dir, "wlan"), Some(false));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_state_only_fallback() {
        let dir = temp_rfkill_dir("state_only");
        let node = dir.join("rfkill0");
        fs::create_dir_all(&node).unwrap();
        fs::write(node.join("type"), "bluetooth\n").unwrap();

        fs::write(node.join("state"), "1\n").unwrap();
        assert_eq!(is_rfkill_unblocked_in(&dir, "bluetooth"), Some(true));

        fs::write(node.join("state"), "0\n").unwrap();
        assert_eq!(is_rfkill_unblocked_in(&dir, "bluetooth"), Some(false));

        // State 2 is hard-blocked, not unblocked.
        fs::write(node.join("state"), "2\n").unwrap();
        assert_eq!(is_rfkill_unblocked_in(&dir, "bluetooth"), Some(false));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_multiple_nodes_one_unblocked() {
        let dir = temp_rfkill_dir("multi");
        let n0 = dir.join("rfkill0");
        let n1 = dir.join("rfkill1");
        fs::create_dir_all(&n0).unwrap();
        fs::create_dir_all(&n1).unwrap();

        fs::write(n0.join("type"), "wlan\n").unwrap();
        fs::write(n0.join("soft"), "1\n").unwrap();
        fs::write(n0.join("hard"), "0\n").unwrap();

        fs::write(n1.join("type"), "wlan\n").unwrap();
        fs::write(n1.join("soft"), "0\n").unwrap();
        fs::write(n1.join("hard"), "0\n").unwrap();

        assert_eq!(is_rfkill_unblocked_in(&dir, "wlan"), Some(true));
        let _ = fs::remove_dir_all(&dir);
    }
}
