#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use inerium_tools::tools::clipboard::{
    ImageMetaItem, MAX_HISTORY_ITEMS, cleanup_thumbs, extract_dimensions,
    format_current_timestamp, load_metadata, meta_file_path, save_metadata_to, thumbs_dir,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::search::{expand_query_variants, score_text_match};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const TEXT_PREVIEW_MAX_CHARS: usize = 90;
const THUMB_MAX_DIM: u32 = 256;

/// Clipboard history item from `cliphist`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntry {
    pub id: String,
    pub raw_line: String,
    pub preview: String,
    pub is_image: bool,
    pub dimensions: String,
    pub thumb_path: Option<PathBuf>,
    pub is_pinned: bool,
    pub pin_key: Option<String>,
    pub full_text: Option<String>,
}

/// Persisted pinned text entry stored in `~/.local/state/inerium/clipboard_pins.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedClipboardItem {
    pub key: String,
    pub text: String,
    pub preview: String,
    #[serde(default)]
    pub source_id: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
struct CachedLabel {
    label: String,
}

fn sanitize_text_preview(content: &str) -> String {
    let cleaned: String = content
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (count, ch) in collapsed.chars().enumerate() {
        if count == TEXT_PREVIEW_MAX_CHARS {
            out.push('…');
            return out;
        }
        out.push(ch);
    }
    out
}

fn read_cached_label(id: &str) -> Option<String> {
    let path = thumbs_dir().join(format!("{id}.json"));
    if path.is_symlink() || !path.is_file() {
        return None;
    }
    let content = fs::read_to_string(&path).ok()?;
    let parsed: CachedLabel = serde_json::from_str(&content).ok()?;
    let trimmed = parsed.label.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn write_atomic_bytes(out_path: &Path, bytes: &[u8], prefix: &str) -> Result<(), String> {
    if out_path.is_symlink() {
        return Err(format!(
            "Refusing to overwrite symlinked file: {}",
            out_path.display()
        ));
    }

    let Some(parent) = out_path.parent() else {
        return Err(format!("Invalid output path: {}", out_path.display()));
    };
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;

    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{prefix}.{}.{seq}.tmp", std::process::id()));

    let write_res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        });

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write temp file: {err}"));
    }

    if let Err(err) = fs::rename(&tmp_path, out_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to replace {}: {err}",
            out_path.display()
        ));
    }

    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Returns the path to the pinned clipboard entries JSON file (`~/.local/state/inerium/clipboard_pins.json`).
pub fn pins_file_path() -> PathBuf {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| inerium_hw::sysfs::home_dir().join(".local/state"));
    state_home.join("inerium/clipboard_pins.json")
}

/// Loads pinned clipboard items from `path`, returning an empty list on missing/invalid/symlinked files.
pub fn load_pins_from(path: &Path) -> Vec<PinnedClipboardItem> {
    if path.is_symlink() || !path.is_file() {
        return Vec::new();
    }
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

/// Atomically writes `pins` to `path`, refusing symlinks.
pub fn save_pins_to(path: &Path, pins: &[PinnedClipboardItem]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(pins)
        .map_err(|e| format!("Failed to serialize clipboard pins: {e}"))?;
    write_atomic_bytes(path, json.as_bytes(), "clipboard-pins")
}

/// Pins `text` at the top of `path` (deduplicating by content hash) and returns the updated list.
pub fn pin_text_to(
    path: &Path,
    text: String,
    source_id: Option<String>,
) -> Result<Vec<PinnedClipboardItem>, String> {
    let key = sha256_hex(text.as_bytes());
    let preview = sanitize_text_preview(&text);
    let mut pins = load_pins_from(path);
    pins.retain(|p| p.key != key);
    pins.insert(
        0,
        PinnedClipboardItem {
            key,
            text,
            preview,
            source_id,
        },
    );
    save_pins_to(path, &pins)?;
    Ok(pins)
}

/// Removes the pinned item identified by `key` from `path` and returns the updated list.
pub fn unpin_key_from(path: &Path, key: &str) -> Result<Vec<PinnedClipboardItem>, String> {
    let mut pins = load_pins_from(path);
    pins.retain(|p| p.key != key);
    save_pins_to(path, &pins)?;
    Ok(pins)
}

/// Merges pinned text items at the top of `clip_entries`, deduplicating entries whose `id` matches a pin's `source_id`.
pub fn merge_pins_and_cliphist(
    pins: &[PinnedClipboardItem],
    clip_entries: Vec<ClipboardEntry>,
) -> Vec<ClipboardEntry> {
    let pinned_source_ids: HashSet<&str> = pins
        .iter()
        .filter_map(|p| p.source_id.as_deref())
        .collect();

    let mut merged = Vec::with_capacity(pins.len() + clip_entries.len());
    for pin in pins {
        merged.push(ClipboardEntry {
            id: format!("pin:{}", pin.key),
            raw_line: String::new(),
            preview: pin.preview.clone(),
            is_image: false,
            dimensions: String::new(),
            thumb_path: None,
            is_pinned: true,
            pin_key: Some(pin.key.clone()),
            full_text: Some(pin.text.clone()),
        });
    }

    for entry in clip_entries {
        if !entry.is_image && pinned_source_ids.contains(entry.id.as_str()) {
            continue;
        }
        merged.push(entry);
    }

    merged
}

/// Parses `cliphist list` output into [`ClipboardEntry`] items.
pub fn parse_cliphist_list(raw: &str, images_only: bool) -> Vec<ClipboardEntry> {
    let mut entries = Vec::new();
    let mut total_seen = 0usize;

    for line in raw.lines() {
        let Some((raw_id, content)) = line.split_once('\t') else {
            continue;
        };
        let id = raw_id.trim();
        if id.is_empty() {
            continue;
        }
        total_seen += 1;
        if total_seen > MAX_HISTORY_ITEMS {
            break;
        }

        let is_image = content.starts_with("[[ binary data");
        if images_only && !is_image {
            continue;
        }

        if is_image {
            let dimensions = extract_dimensions(content);
            let preview = read_cached_label(id).unwrap_or_else(|| {
                if dimensions.is_empty() {
                    "Image".to_string()
                } else {
                    format!("Image {dimensions}")
                }
            });
            entries.push(ClipboardEntry {
                id: id.to_string(),
                raw_line: line.to_string(),
                preview,
                is_image: true,
                dimensions,
                thumb_path: None,
                is_pinned: false,
                pin_key: None,
                full_text: None,
            });
        } else {
            entries.push(ClipboardEntry {
                id: id.to_string(),
                raw_line: line.to_string(),
                preview: sanitize_text_preview(content),
                is_image: false,
                dimensions: String::new(),
                thumb_path: None,
                is_pinned: false,
                pin_key: None,
                full_text: None,
            });
        }
    }

    entries
}

/// Queries `cliphist list`, cleans stale thumbnails, populates thumbnail paths, and prepends pinned text entries.
pub fn list_clipboard_entries(images_only: bool) -> Vec<ClipboardEntry> {
    let mut entries = match Command::new("timeout")
        .args(["3", "cliphist", "list"])
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout);
            parse_cliphist_list(&raw, images_only)
        }
        _ => Vec::new(),
    };

    let active_cids: HashSet<&str> = entries
        .iter()
        .filter(|e| e.is_image)
        .map(|e| e.id.as_str())
        .collect();
    cleanup_thumbs(&active_cids);

    let thumbs = thumbs_dir();
    for entry in &mut entries {
        if entry.is_image {
            let thumb = thumbs.join(format!("{}.png", entry.id));
            if !thumb.is_symlink() && thumb.is_file() {
                entry.thumb_path = Some(thumb);
            }
        }
    }

    if images_only {
        entries
    } else {
        let pins = load_pins_from(&pins_file_path());
        merge_pins_and_cliphist(&pins, entries)
    }
}

/// Decodes a text `cliphist` entry into a UTF-8 `String` (for previewing or pinning).
pub fn decode_clipboard_text(id: &str) -> Option<String> {
    let output = Command::new("timeout")
        .args(["2", "cliphist", "decode", id])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Wipes `cliphist` history and cached thumbnails (pinned entries in `clipboard_pins.json` are preserved).
pub fn wipe_clipboard_history() -> Result<(), String> {
    let status = Command::new("cliphist")
        .arg("wipe")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("Failed to spawn cliphist wipe: {e}"))?;
    if !status.success() {
        return Err(format!("cliphist wipe exited with {status}"));
    }
    cleanup_thumbs(&HashSet::new());
    Ok(())
}

/// Decodes `img_bytes`, scales down proportionally to fit within `max_dim`,
/// and atomically writes a PNG file to `out_path`.
pub fn generate_thumbnail_png(
    img_bytes: &[u8],
    out_path: &Path,
    max_dim: u32,
) -> Result<(), String> {
    if out_path.is_symlink() {
        return Err(format!(
            "Refusing to overwrite symlinked thumbnail: {}",
            out_path.display()
        ));
    }

    let img = image::load_from_memory(img_bytes)
        .map_err(|e| format!("Failed to decode image bytes: {e}"))?;

    let thumb = if img.width() > max_dim || img.height() > max_dim {
        img.thumbnail(max_dim, max_dim)
    } else {
        img
    };

    let mut png_bytes = Vec::new();
    thumb
        .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .map_err(|e| format!("Failed to encode PNG thumbnail: {e}"))?;

    write_atomic_bytes(out_path, &png_bytes, "thumb")
}

/// Resolves (or lazily generates) the thumbnail PNG and cached label for an image entry.
/// Must be called from a background thread, never on the GTK main thread.
pub fn resolve_image_entry(entry: &ClipboardEntry) -> Option<(PathBuf, String)> {
    if !entry.is_image {
        return None;
    }

    let thumbs = thumbs_dir();
    let thumb_path = thumbs.join(format!("{}.png", entry.id));
    let label_path = thumbs.join(format!("{}.json", entry.id));

    if !thumb_path.is_symlink()
        && thumb_path.is_file()
        && let Some(cached) = read_cached_label(&entry.id)
    {
        return Some((thumb_path, cached));
    }

    let output = Command::new("timeout")
        .args(["5", "cliphist", "decode", &entry.id])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }

    let digest = Sha256::digest(&output.stdout);
    let hash_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();

    let mut meta = load_metadata();
    let label = if let Some(item) = meta.get(&hash_hex) {
        if entry.dimensions.is_empty() {
            format!("{} • {}", item.filename, item.datetime)
        } else {
            format!("{} {} • {}", item.filename, entry.dimensions, item.datetime)
        }
    } else {
        let (datetime, filename) = format_current_timestamp();
        let new_item = ImageMetaItem {
            filename: filename.clone(),
            datetime: datetime.clone(),
            path: None,
            item_type: "clipboard".to_string(),
        };
        meta.insert(hash_hex.clone(), new_item);
        let _ = save_metadata_to(
            &meta_file_path(),
            meta,
            MAX_HISTORY_ITEMS,
            Some(&hash_hex),
        );
        if entry.dimensions.is_empty() {
            format!("{filename} • {datetime}")
        } else {
            format!("{filename} {} • {datetime}", entry.dimensions)
        }
    };

    generate_thumbnail_png(&output.stdout, &thumb_path, THUMB_MAX_DIM).ok()?;

    if let Ok(json) = serde_json::to_string(&CachedLabel {
        label: label.clone(),
    }) {
        let _ = write_atomic_bytes(&label_path, json.as_bytes(), "thumb-label");
    }

    Some((thumb_path, label))
}

/// Copies the `cliphist` entry identified by `id` into the Wayland clipboard via `wl-copy`.
pub fn copy_clipboard_entry(id: &str) -> Result<(), String> {
    let mut dec_child = Command::new("cliphist")
        .args(["decode", id])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn cliphist decode: {e}"))?;

    let dec_stdout = dec_child
        .stdout
        .take()
        .ok_or_else(|| "Missing cliphist decode stdout".to_string())?;

    let mut wl_child = Command::new("wl-copy")
        .stdin(dec_stdout)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn wl-copy: {e}"))?;

    let dec_status = dec_child
        .wait()
        .map_err(|e| format!("Failed waiting for cliphist decode: {e}"))?;
    let wl_status = wl_child
        .wait()
        .map_err(|e| format!("Failed waiting for wl-copy: {e}"))?;

    if !dec_status.success() {
        return Err(format!("cliphist decode exited with {dec_status}"));
    }
    if !wl_status.success() {
        return Err(format!("wl-copy exited with {wl_status}"));
    }
    Ok(())
}

/// Deletes an entry from `cliphist` and removes its cached thumbnail files.
pub fn delete_clipboard_entry(raw_line: &str, id: &str) -> Result<(), String> {
    let mut child = Command::new("cliphist")
        .arg("delete")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn cliphist delete: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = raw_line.to_string();
        if !payload.ends_with('\n') {
            payload.push('\n');
        }
        stdin
            .write_all(payload.as_bytes())
            .map_err(|e| format!("Failed to write to cliphist delete stdin: {e}"))?;
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for cliphist delete: {e}"))?;
    if !status.success() {
        return Err(format!("cliphist delete exited with {status}"));
    }

    let thumbs = thumbs_dir();
    for ext in ["png", "json"] {
        let path = thumbs.join(format!("{id}.{ext}"));
        if !path.is_symlink() && path.is_file() {
            let _ = fs::remove_file(&path);
        }
    }

    Ok(())
}

/// Filters and sorts clipboard entries using layout-independent text matching.
pub fn filter_clipboard_entries<'a>(
    entries: &'a [ClipboardEntry],
    query: &str,
) -> Vec<&'a ClipboardEntry> {
    let variants = expand_query_variants(query);
    if variants.is_empty() {
        return entries.iter().collect();
    }

    let mut scored: Vec<(u32, usize, &'a ClipboardEntry)> = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let secondary = [entry.dimensions.as_str()];
        if let Some(score) = score_text_match(&variants, &entry.preview, &secondary) {
            scored.push((score, idx, entry));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, entry)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn make_temp_dir(label: &str) -> PathBuf {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "inerium-clip-test-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn test_parse_cliphist_list_truncation_and_images_only() {
        let long_text = "a".repeat(120);
        let raw = format!(
            "10\thello\t\x07world\n11\t{long_text}\n12\t[[ binary data 42 KiB png 400x200 ]]\n"
        );

        let all = parse_cliphist_list(&raw, false);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].preview, "hello world");
        assert!(!all[0].is_image);
        assert_eq!(all[1].preview.chars().count(), 91);
        assert!(all[1].preview.ends_with('…'));
        assert!(all[2].is_image);
        assert_eq!(all[2].dimensions, "(400x200)");

        let imgs = parse_cliphist_list(&raw, true);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].id, "12");
        assert_eq!(imgs[0].dimensions, "(400x200)");
    }

    #[test]
    fn test_generate_thumbnail_png_scales_and_protects_symlink() {
        let root = make_temp_dir("thumb");

        // Build an in-memory 400x200 PNG.
        let img = image::RgbaImage::new(400, 200);
        let mut src_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut src_bytes), image::ImageFormat::Png)
            .unwrap();

        let out_png = root.join("thumb.png");
        generate_thumbnail_png(&src_bytes, &out_png, 256).unwrap();

        let decoded = image::open(&out_png).unwrap();
        assert_eq!(decoded.width(), 256);
        assert_eq!(decoded.height(), 128);

        // Symlink protection.
        let victim = root.join("victim.png");
        fs::write(&victim, b"keep").unwrap();
        let sym = root.join("sym.png");
        symlink(&victim, &sym).unwrap();
        assert!(generate_thumbnail_png(&src_bytes, &sym, 256).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"keep");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_filter_clipboard_entries() {
        let entries = vec![
            ClipboardEntry {
                id: "1".to_string(),
                raw_line: "1\tcargo test".to_string(),
                preview: "cargo test --workspace".to_string(),
                is_image: false,
                dimensions: String::new(),
                thumb_path: None,
                is_pinned: false,
                pin_key: None,
                full_text: None,
            },
            ClipboardEntry {
                id: "2".to_string(),
                raw_line: "2\t[[ binary data ]]".to_string(),
                preview: "screenshot_2026.png (1920x1080)".to_string(),
                is_image: true,
                dimensions: "(1920x1080)".to_string(),
                thumb_path: None,
                is_pinned: false,
                pin_key: None,
                full_text: None,
            },
        ];

        assert_eq!(filter_clipboard_entries(&entries, "").len(), 2);
        let matched = filter_clipboard_entries(&entries, "сфкпщ");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].id, "1");
    }

    #[test]
    fn test_pins_roundtrip_merge_and_symlink_protection() {
        let root = make_temp_dir("pins");
        let pins_path = root.join("clipboard_pins.json");

        assert!(load_pins_from(&pins_path).is_empty());

        let pins = pin_text_to(
            &pins_path,
            "multi\nline\npinned secret".to_string(),
            Some("42".to_string()),
        )
        .expect("pin item");
        assert_eq!(pins.len(), 1);

        let loaded = load_pins_from(&pins_path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].text, "multi\nline\npinned secret");
        assert_eq!(loaded[0].source_id.as_deref(), Some("42"));

        // Merge with cliphist list containing id 42 (deduped) and id 43.
        let clip = parse_cliphist_list("42\tmulti line pinned secret\n43\tother entry\n", false);
        let merged = merge_pins_and_cliphist(&loaded, clip);
        assert_eq!(merged.len(), 2);
        assert!(merged[0].is_pinned);
        assert_eq!(merged[0].full_text.as_deref(), Some("multi\nline\npinned secret"));
        assert!(!merged[1].is_pinned);
        assert_eq!(merged[1].id, "43");

        // After cliphist wipe (empty cliphist), pinned item remains at top.
        let after_wipe = merge_pins_and_cliphist(&loaded, Vec::new());
        assert_eq!(after_wipe.len(), 1);
        assert!(after_wipe[0].is_pinned);

        // Unpin removes it.
        let after_unpin = unpin_key_from(&pins_path, &loaded[0].key).expect("unpin");
        assert!(after_unpin.is_empty());

        // Symlink guard.
        let target = root.join("victim.json");
        fs::write(&target, "keep").unwrap();
        let sym = root.join("sym_pins.json");
        symlink(&target, &sym).unwrap();
        assert!(pin_text_to(&sym, "hack".to_string(), None).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");

        let _ = fs::remove_dir_all(&root);
    }
}
