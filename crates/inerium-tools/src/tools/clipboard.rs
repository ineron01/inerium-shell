//! Inerium Dragon — Native Rust Clipboard Manager for Rofi & cliphist
//! - Instant startup, zero Python runtime overhead
//! - Reads cliphist history and generates 56x56 thumbnails via ImageMagick streaming pipe
//! - Integrates with screenshot metadata (~/.cache/cliphist/image-meta.json)

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use inerium_i18n::tr;
use inerium_tools::sys::posix::posix_localtime_r;

const THUMB_SIZE: u32 = 256;
pub const MAX_HISTORY_ITEMS: usize = 100;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ImageMetaItem {
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub datetime: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(rename = "type", default)]
    pub item_type: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct CachedLabel {
    label: String,
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
}

fn cache_dir() -> PathBuf {
    inerium_hw::sysfs::cache_dir().join("cliphist")
}

pub fn thumbs_dir() -> PathBuf {
    cache_dir().join("thumbs")
}

pub fn meta_file_path() -> PathBuf {
    cache_dir().join("image-meta.json")
}

pub fn load_metadata_from(path: &Path) -> BTreeMap<String, ImageMetaItem> {
    if let Ok(data) = fs::read_to_string(path)
        && let Ok(map) = serde_json::from_str(&data)
    {
        return map;
    }
    BTreeMap::new()
}

pub fn load_metadata() -> BTreeMap<String, ImageMetaItem> {
    load_metadata_from(&meta_file_path())
}

pub fn save_metadata_to(
    path: &Path,
    mut meta: BTreeMap<String, ImageMetaItem>,
    max_items: usize,
    preserve_key: Option<&str>,
) -> Result<(), String> {
    if path.is_symlink() {
        return Err(format!(
            "Refusing to overwrite symlinked metadata file: {}",
            path.display()
        ));
    }

    if meta.len() > max_items {
        let mut entries: Vec<(String, String)> = meta
            .iter()
            .filter(|(k, _)| preserve_key != Some(k.as_str()))
            .map(|(k, v)| (k.clone(), v.datetime.clone()))
            .collect();
        // Sort by datetime ascending, tie-break by key ascending
        entries.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let keys_to_remove = meta.len().saturating_sub(max_items);
        for (k, _) in entries.into_iter().take(keys_to_remove) {
            meta.remove(&k);
        }
    }

    let parent = path
        .parent()
        .ok_or_else(|| format!("Metadata path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create metadata dir {}: {e}", parent.display()))?;

    let json = serde_json::to_string_pretty(&meta)
        .map_err(|e| format!("Failed to serialize metadata: {e}"))?;

    let tmp_name = format!(".image-meta.json.tmp.{}", std::process::id());
    let tmp_path = parent.join(tmp_name);
    if let Err(e) = fs::write(&tmp_path, json) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to write temp metadata {}: {e}",
            tmp_path.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to rename metadata to {}: {e}",
            path.display()
        ));
    }
    Ok(())
}

fn save_metadata(meta: BTreeMap<String, ImageMetaItem>) {
    let _ = save_metadata_to(&meta_file_path(), meta, MAX_HISTORY_ITEMS, None);
}

fn rotate_screenshots(filepath: &Path, max_items: usize) {
    let Some(parent) = filepath.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };

    let mut shots: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_symlink() || !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("screenshot_") || !name.ends_with(".png") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        shots.push((mtime, name.to_string(), p));
    }

    if shots.len() <= max_items {
        return;
    }

    shots.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let cur_real = fs::canonicalize(filepath).unwrap_or_else(|_| filepath.to_path_buf());
    let to_remove = shots.len().saturating_sub(max_items);

    for (_, _, p) in shots.into_iter().take(to_remove) {
        let p_real = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if p_real != cur_real {
            let _ = fs::remove_file(p);
        }
    }
}

pub fn register_screenshot_in(
    filepath: &Path,
    filename: Option<&str>,
    human_date: Option<&str>,
    meta_path: &Path,
    max_items: usize,
) -> Result<(), String> {
    let bytes = fs::read(filepath)
        .map_err(|e| format!("Failed to read screenshot {}: {e}", filepath.display()))?;
    let hash = format!("{:x}", Sha256::digest(&bytes));

    let resolved_filename = filename
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            filepath
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string()
        });

    let resolved_date = human_date
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format_current_timestamp().0);

    let mut meta = load_metadata_from(meta_path);
    meta.insert(
        hash.clone(),
        ImageMetaItem {
            filename: resolved_filename,
            datetime: resolved_date,
            path: Some(filepath.to_string_lossy().into_owned()),
            item_type: "screenshot".to_string(),
        },
    );

    save_metadata_to(meta_path, meta, max_items, Some(&hash))?;
    rotate_screenshots(filepath, max_items);
    Ok(())
}

pub fn run_register_screenshot(args: &[String]) -> Result<(), String> {
    let Some(filepath) = args.first().filter(|s| !s.is_empty()) else {
        return Err("Usage: inerium-ctl screenshot-meta <filepath> [filename] [datetime]".to_string());
    };
    let filename = args.get(1).map(String::as_str);
    let human_date = args.get(2).map(String::as_str);
    register_screenshot_in(
        Path::new(filepath),
        filename,
        human_date,
        &meta_file_path(),
        MAX_HISTORY_ITEMS,
    )
}

pub fn cleanup_thumbs(active_cids: &HashSet<&str>) {
    let dir = thumbs_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_symlink() || !path.is_file() {
            continue;
        }

        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if ext != "png" && ext != "json" {
            continue;
        }

        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && !active_cids.contains(stem)
        {
            let _ = fs::remove_file(&path);
        }
    }
}

fn get_cliphist_items() -> Vec<(String, String)> {
    let output = match Command::new("cliphist").arg("list").output() {
        Ok(out) if out.status.success() => out.stdout,
        _ => return Vec::new(),
    };

    let text = String::from_utf8_lossy(&output);
    let mut items = Vec::new();

    for line in text.lines() {
        if let Some((cid, content)) = line.split_once('\t') {
            items.push((cid.trim().to_string(), content.to_string()));
            if items.len() >= MAX_HISTORY_ITEMS {
                break;
            }
        }
    }

    items
}

pub fn extract_dimensions(content: &str) -> String {
    // "[[ binary data 168 KiB png 720x920 ]]"
    for word in content.split_whitespace() {
        if let Some((w, h)) = word.split_once('x')
            && !w.is_empty()
                && !h.is_empty()
                && w.chars().all(|c| c.is_ascii_digit())
                && h.chars().all(|c| c.is_ascii_digit())
            {
                return format!("({}x{})", w, h);
            }
    }
    String::new()
}

pub fn format_current_timestamp() -> (String, String) {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let tm = posix_localtime_r(&now);

    let year = tm.tm_year + 1900;
    let month = tm.tm_mon + 1;
    let day = tm.tm_mday;
    let hour = tm.tm_hour;
    let min = tm.tm_min;
    let sec = tm.tm_sec;

    let human = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        year, month, day, hour, min, sec
    );
    let fname = format!(
        "image_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}.png",
        year, month, day, hour, min, sec
    );

    (human, fname)
}

fn process_image_item(
    cid: &str,
    content: &str,
    meta_registry: &mut BTreeMap<String, ImageMetaItem>,
    meta_modified: &mut bool,
) -> (String, String) {
    let thumbs = thumbs_dir();
    let thumb_path = thumbs.join(format!("{}.png", cid));
    let meta_cache_path = thumbs.join(format!("{}.json", cid));

    // Fast path: thumbnail and label are already cached
    if thumb_path.exists() && meta_cache_path.exists()
        && let Ok(c) = fs::read_to_string(&meta_cache_path)
            && let Ok(cached) = serde_json::from_str::<CachedLabel>(&c) {
                return (cached.label, thumb_path.to_string_lossy().into_owned());
            }

    let dim_str = extract_dimensions(content);

    // Decode image from cliphist
    let img_data = match Command::new("cliphist").args(["decode", cid]).output() {
        Ok(out) if out.status.success() => out.stdout,
        _ => {
            let label = if dim_str.is_empty() {
                format!("󰋩  [{}]", tr("Image", "Изображение"))
            } else {
                format!("󰋩  [{} {}]", tr("Image", "Изображение"), dim_str)
            };
            return (label, "image-x-generic".to_string());
        }
    };

    if img_data.is_empty() {
        return (format!("󰋩  [{}]", tr("Empty image", "Пустое изображение")), "image-x-generic".to_string());
    }

    // Generate thumbnail using ImageMagick
    if !thumb_path.exists() {
        let size_arg = format!("{}x{}", THUMB_SIZE, THUMB_SIZE);
        if let Ok(mut child) = Command::new("timeout")
            .args(["5", "magick", "-", "-thumbnail", &size_arg, thumb_path.to_str().unwrap_or("")])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&img_data);
            }
            let _ = child.wait();
        }
    }

    // SHA256 of original image
    let hash = format!("{:x}", Sha256::digest(&img_data));

    let label = if let Some(info) = meta_registry.get(&hash) {
        if !info.filename.is_empty() && !info.filename.starts_with("screenshot_") {
            format!("󰋩  {}  {}", info.filename, dim_str).trim().to_string()
        } else if !info.datetime.is_empty() {
            format!("󰋩  {} {}  {}", tr("Screenshot", "Скриншот"), info.datetime, dim_str).trim().to_string()
        } else {
            format!("󰋩  {}  {}", info.filename, dim_str).trim().to_string()
        }
    } else {
        let (now_str, fname) = format_current_timestamp();
        meta_registry.insert(
            hash,
            ImageMetaItem {
                filename: fname,
                datetime: now_str.clone(),
                path: None,
                item_type: "image".to_string(),
            },
        );
        *meta_modified = true;
        format!("󰋩  {} {}  {}", tr("Image", "Изображение"), now_str, dim_str).trim().to_string()
    };

    // Cache computed label
    let _ = fs::write(
        &meta_cache_path,
        serde_json::to_string(&CachedLabel {
            label: label.clone(),
        })
        .unwrap_or_default(),
    );

    let icon = if thumb_path.exists() {
        thumb_path.to_string_lossy().into_owned()
    } else {
        "image-x-generic".to_string()
    };

    (label, icon)
}

fn process_text_item(content: &str) -> (String, &'static str) {
    let mut clean = String::with_capacity(content.len());
    let mut last_was_space = false;

    for c in content.chars() {
        if c.is_whitespace() {
            if !last_was_space && !clean.is_empty() {
                clean.push(' ');
                last_was_space = true;
            }
        } else if !c.is_control() {
            clean.push(c);
            last_was_space = false;
        }
    }

    let trimmed = clean.trim();
    let char_count = trimmed.chars().count();
    let label = if char_count > 85 {
        let truncated: String = trimmed.chars().take(82).collect();
        format!("{}...", truncated)
    } else {
        trimmed.to_string()
    };

    (label, "text-x-generic")
}

pub fn run(args: &[String]) {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("inerium-clipboard — Native Rust Clipboard Manager for Rofi & cliphist\n\nUsage: inerium-clipboard [--images|-i]");
        return;
    }

    let images_only = args.iter().any(|a| a == "--images" || a == "-i");
    let target = if images_only {
        crate::tools::rofi::RofiKind::ClipboardImages
    } else {
        crate::tools::rofi::RofiKind::Clipboard
    };
    if crate::tools::rofi::toggle_or_close_other_rofi(target) {
        return;
    }

    let mut items = get_cliphist_items();
    if images_only {
        items.retain(|(_, content)| content.starts_with("[[ binary data"));
    }

    if items.is_empty() {
        if images_only {
            let _ = Command::new("notify-send")
                .args([
                    "-a",
                    tr("Clipboard", "Буфер обмена"),
                    "-u",
                    "low",
                    tr("No images in clipboard history", "В истории буфера нет изображений"),
                ])
                .status();
        }
        return;
    }

    let _ = fs::create_dir_all(thumbs_dir());
    let active_cids: HashSet<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
    cleanup_thumbs(&active_cids);

    let mut meta_registry = load_metadata();
    let mut meta_modified = false;

    let mut rofi_input = Vec::new();

    for (cid, content) in &items {
        if content.starts_with("[[ binary data") {
            let (label, icon) =
                process_image_item(cid, content, &mut meta_registry, &mut meta_modified);
            rofi_input.push(format!("{}\0icon\x1f{}\n", label, icon));
        } else {
            let (label, icon) = process_text_item(content);
            rofi_input.push(format!("{}\0icon\x1f{}\n", label, icon));
        }
    }

    if meta_modified {
        save_metadata(meta_registry);
    }

    let (prompt, theme_name, placeholder) = if images_only {
        (
            format!("󰋩  {}", tr("Screenshots & Media", "Галерея скриншотов")),
            "clipboard-grid.rasi",
            tr("Search screenshot gallery…", "Поиск в галерее скриншотов…"),
        )
    } else {
        (
            format!("󰅍  {}", tr("Clipboard", "Буфер обмена")),
            "clipboard.rasi",
            tr("Search clipboard history…", "Поиск в истории буфера…"),
        )
    };
    let theme_file = home_dir().join(".config/rofi").join(theme_name);
    let theme_str = format!("entry {{ placeholder: \"{}\"; }}", placeholder);

    let mut rofi_cmd = Command::new("rofi");
    rofi_cmd.args([
        "-dmenu",
        "-i",
        "-p",
        &prompt,
        "-format",
        "i",
        "-theme",
        theme_file.to_str().unwrap_or(""),
        "-theme-str",
        &theme_str,
        "-show-icons",
    ]);

    let mut child = match rofi_cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[inerium-clipboard] Failed to spawn rofi: {e}");
            return;
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        for line in rofi_input {
            let _ = stdin.write_all(line.as_bytes());
        }
    }

    let output = match child.wait_with_output() {
        Ok(out) => out,
        Err(_) => return,
    };

    if output.status.success() {
        let out_str = String::from_utf8_lossy(&output.stdout);
        if let Ok(idx) = out_str.trim().parse::<usize>()
            && idx < items.len() {
                let selected_id = &items[idx].0;

                // Decode from cliphist and copy to Wayland clipboard
                if let Ok(mut dec_child) = Command::new("cliphist")
                    .args(["decode", selected_id])
                    .stdout(Stdio::piped())
                    .spawn()
                {
                    if let Some(dec_out) = dec_child.stdout.take() {
                        let _ = Command::new("wl-copy")
                            .stdin(dec_out)
                            .status();
                    }
                    let _ = dec_child.wait();
                }
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::thread;
    use std::time::Duration;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "inerium_clipboard_test_{}_{}",
                name,
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn register_screenshot_writes_meta_and_sha256() {
        let dir = TempDir::new("sha256");
        let shot = dir.0.join("screenshot_2026-01-01_00-00-00.png");
        let payload = b"fake-png-bytes";
        fs::write(&shot, payload).unwrap();
        let expected_hash = format!("{:x}", Sha256::digest(payload));

        let meta_path = dir.0.join("cliphist/image-meta.json");
        register_screenshot_in(&shot, None, Some("2026-01-01 00:00:00"), &meta_path, 10).unwrap();

        let meta = load_metadata_from(&meta_path);
        assert_eq!(meta.len(), 1);
        let item = meta.get(&expected_hash).expect("hash entry must exist");
        assert_eq!(item.filename, "screenshot_2026-01-01_00-00-00.png");
        assert_eq!(item.datetime, "2026-01-01 00:00:00");
        assert_eq!(item.item_type, "screenshot");
        assert_eq!(item.path.as_deref(), Some(shot.to_string_lossy().as_ref()));
    }

    #[test]
    fn register_screenshot_trims_oldest_and_keeps_fresh() {
        let dir = TempDir::new("trim");
        let meta_path = dir.0.join("image-meta.json");

        let mut initial = BTreeMap::new();
        initial.insert(
            "old1".to_string(),
            ImageMetaItem {
                filename: "a.png".to_string(),
                datetime: "2025-01-01 00:00:00".to_string(),
                path: None,
                item_type: "screenshot".to_string(),
            },
        );
        initial.insert(
            "old2".to_string(),
            ImageMetaItem {
                filename: "b.png".to_string(),
                datetime: "2025-01-02 00:00:00".to_string(),
                path: None,
                item_type: "screenshot".to_string(),
            },
        );
        save_metadata_to(&meta_path, initial, 10, None).unwrap();

        let shot = dir.0.join("screenshot_new.png");
        let payload = b"new-shot";
        fs::write(&shot, payload).unwrap();
        let new_hash = format!("{:x}", Sha256::digest(payload));

        // Even if the fresh item has an older datetime, it must be preserved
        register_screenshot_in(&shot, None, Some("2020-01-01 00:00:00"), &meta_path, 2).unwrap();

        let meta = load_metadata_from(&meta_path);
        assert_eq!(meta.len(), 2);
        assert!(meta.contains_key(&new_hash));
        assert!(!meta.contains_key("old1"));
        assert!(meta.contains_key("old2"));
    }

    #[test]
    fn rotate_screenshots_keeps_current_and_ignores_other_files() {
        let dir = TempDir::new("rotate");
        let meta_path = dir.0.join("image-meta.json");

        let s1 = dir.0.join("screenshot_1.png");
        let s2 = dir.0.join("screenshot_2.png");
        let s3 = dir.0.join("screenshot_3.png");
        let unrelated = dir.0.join("notes.png");

        fs::write(&s1, b"1").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(&s2, b"2").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(&s3, b"3").unwrap();
        fs::write(&unrelated, b"keep").unwrap();

        register_screenshot_in(&s3, None, Some("2026-01-01 00:00:00"), &meta_path, 2).unwrap();

        assert!(!s1.exists(), "oldest screenshot should be removed");
        assert!(s2.exists(), "second screenshot should remain");
        assert!(s3.exists(), "current screenshot must remain");
        assert!(unrelated.exists(), "unrelated file must be ignored");
    }

    #[test]
    fn refuses_to_overwrite_symlink_metadata() {
        let dir = TempDir::new("symlink");
        let target = dir.0.join("real.json");
        fs::write(&target, b"{}").unwrap();
        let meta_path = dir.0.join("image-meta.json");
        symlink(&target, &meta_path).unwrap();

        let shot = dir.0.join("screenshot_1.png");
        fs::write(&shot, b"data").unwrap();

        let res = register_screenshot_in(&shot, None, Some("2026-01-01 00:00:00"), &meta_path, 10);
        assert!(res.is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
    }

    #[test]
    fn recovers_from_corrupted_json() {
        let dir = TempDir::new("corrupt");
        let meta_path = dir.0.join("image-meta.json");
        fs::write(&meta_path, b"{not valid json").unwrap();

        let shot = dir.0.join("screenshot_1.png");
        fs::write(&shot, b"data").unwrap();

        register_screenshot_in(&shot, None, Some("2026-01-01 00:00:00"), &meta_path, 10).unwrap();
        let meta = load_metadata_from(&meta_path);
        assert_eq!(meta.len(), 1);
    }
}
