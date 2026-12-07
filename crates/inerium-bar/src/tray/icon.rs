use std::path::{Path, PathBuf};

use gtk4::Image;
use system_tray::item::{IconPixmap, Status, StatusNotifierItem};

/// Logical pixel size for tray icons in the bar.
pub const TRAY_ICON_SIZE: i32 = 16;

const FALLBACK_ICON_NAME: &str = "application-x-executable-symbolic";

/// Validates pixmap dimensions and byte length without overflow or panics.
fn is_valid_pixmap(pixmap: &IconPixmap) -> bool {
    if pixmap.width <= 0 || pixmap.height <= 0 {
        return false;
    }
    let expected = (pixmap.width as usize)
        .checked_mul(pixmap.height as usize)
        .and_then(|px| px.checked_mul(4));
    expected == Some(pixmap.pixels.len())
}

/// Selects the best matching `IconPixmap` for `target_px`.
///
/// Filters out invalid/empty/corrupted pixmaps. Among valid pixmaps with
/// `min(width, height) >= target_px`, picks the smallest one; otherwise picks
/// the largest available valid pixmap.
pub fn select_best_pixmap(pixmaps: &[IconPixmap], target_px: i32) -> Option<&IconPixmap> {
    let valid = pixmaps.iter().filter(|p| is_valid_pixmap(p));

    let best_ge = valid
        .clone()
        .filter(|p| p.width.min(p.height) >= target_px)
        .min_by_key(|p| {
            let min_dim = p.width.min(p.height);
            let area = (p.width as i64).saturating_mul(p.height as i64);
            (min_dim, area)
        });

    if best_ge.is_some() {
        return best_ge;
    }

    valid.max_by_key(|p| {
        let min_dim = p.width.min(p.height);
        let area = (p.width as i64).saturating_mul(p.height as i64);
        (min_dim, area)
    })
}

/// Converts big-endian ARGB32 (`[A, R, G, B]`) pixel data to RGBA8888 (`[R, G, B, A]`).
///
/// Returns `None` if `src` is empty or its length is not a multiple of 4.
pub fn argb32_be_to_rgba8888(src: &[u8]) -> Option<Vec<u8>> {
    let (chunks, remainder) = src.as_chunks::<4>();
    if src.is_empty() || !remainder.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(src.len());
    for &[a, r, g, b] in chunks {
        out.extend_from_slice(&[r, g, b, a]);
    }
    Some(out)
}

/// Resolves and applies the best available icon for `item` onto `image`.
pub fn resolve_tray_icon(image: &Image, item: &StatusNotifierItem, scale_factor: i32) {
    image.set_pixel_size(TRAY_ICON_SIZE);

    let theme_path = item.icon_theme_path.as_deref();
    let target_px = TRAY_ICON_SIZE.saturating_mul(scale_factor.max(2));

    if item.status == Status::NeedsAttention
        && try_apply_icon_pair(
            image,
            item.attention_icon_name.as_deref(),
            item.attention_icon_pixmap.as_deref(),
            theme_path,
            target_px,
        )
    {
        return;
    }

    if try_apply_icon_pair(
        image,
        item.icon_name.as_deref(),
        item.icon_pixmap.as_deref(),
        theme_path,
        target_px,
    ) {
        return;
    }

    image.set_icon_name(Some(FALLBACK_ICON_NAME));
}

/// Searches for an icon file in `base` following common `icon_theme_path` layouts.
pub fn find_icon_in_theme_path(base: &Path, name: &str) -> Option<PathBuf> {
    let check_dir = |dir: &Path| -> Option<PathBuf> {
        [
            dir.join(format!("{name}.svg")),
            dir.join(format!("{name}.png")),
            dir.join(name),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    };

    if let Some(found) = check_dir(base) {
        return Some(found);
    }

    for sub in ["apps", "status"] {
        if let Some(found) = check_dir(&base.join(sub)) {
            return Some(found);
        }
    }

    let sizes = ["scalable", "48x48", "32x32", "24x24", "22x22", "16x16"];
    for root in [base.to_path_buf(), base.join("hicolor")] {
        for size in sizes {
            let size_dir = root.join(size);
            for sub in ["apps", "status"] {
                if let Some(found) = check_dir(&size_dir.join(sub)) {
                    return Some(found);
                }
            }
            if let Some(found) = check_dir(&size_dir) {
                return Some(found);
            }
        }
    }

    None
}

fn try_apply_icon_pair(
    image: &Image,
    icon_name: Option<&str>,
    icon_pixmap: Option<&[IconPixmap]>,
    theme_path: Option<&str>,
    target_px: i32,
) -> bool {
    let trimmed_name = icon_name.map(str::trim).filter(|s| !s.is_empty());

    // a) Absolute path to an existing file.
    if let Some(name) = trimmed_name {
        let path = Path::new(name);
        if path.is_absolute() && path.is_file() {
            image.set_from_file(Some(path));
            return true;
        }
    }

    // b) Direct file lookup in `icon_theme_path` without mutating global IconTheme.
    if let (Some(name), Some(base_dir)) = (
        trimmed_name,
        theme_path.map(str::trim).filter(|s| !s.is_empty()),
    ) && let Some(found) = find_icon_in_theme_path(Path::new(base_dir), name)
    {
        image.set_from_file(Some(&found));
        return true;
    }

    // c) ARGB32 pixmap via gdk4::MemoryTexture.
    if let Some(pixmaps) = icon_pixmap
        && let Some(best) = select_best_pixmap(pixmaps, target_px)
        && let Some(rgba) = argb32_be_to_rgba8888(&best.pixels)
        && let Some(stride) = (best.width as usize).checked_mul(4)
    {
        let bytes = glib::Bytes::from_owned(rgba);
        let texture = gdk4::MemoryTexture::new(
            best.width,
            best.height,
            gdk4::MemoryFormat::R8g8b8a8,
            &bytes,
            stride,
        );
        image.set_paintable(Some(&texture));
        return true;
    }

    // d) System gtk4::IconTheme::for_display lookup.
    if let Some(name) = trimmed_name
        && let Some(display) = gdk4::Display::default()
    {
        let icon_theme = gtk4::IconTheme::for_display(&display);
        if icon_theme.has_icon(name) {
            image.set_icon_name(Some(name));
            return true;
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pixmap(width: i32, height: i32) -> IconPixmap {
        let len = (width.max(0) as usize) * (height.max(0) as usize) * 4;
        IconPixmap {
            width,
            height,
            pixels: vec![0xAA; len],
        }
    }

    #[test]
    fn argb32_be_to_rgba8888_valid_buffer() {
        let src = [0x11, 0x22, 0x33, 0x44, 0xFF, 0x10, 0x20, 0x30];
        let converted = argb32_be_to_rgba8888(&src);
        assert_eq!(
            converted,
            Some(vec![0x22, 0x33, 0x44, 0x11, 0x10, 0x20, 0x30, 0xFF])
        );
    }

    #[test]
    fn argb32_be_to_rgba8888_empty_returns_none() {
        assert_eq!(argb32_be_to_rgba8888(&[]), None);
    }

    #[test]
    fn argb32_be_to_rgba8888_unaligned_returns_none() {
        assert_eq!(argb32_be_to_rgba8888(&[1, 2, 3]), None);
        assert_eq!(argb32_be_to_rgba8888(&[1, 2, 3, 4, 5]), None);
    }

    #[test]
    fn select_best_pixmap_picks_smallest_ge_target_for_hidpi() {
        let pixmaps = vec![
            make_pixmap(16, 16),
            make_pixmap(24, 24),
            make_pixmap(32, 32),
            make_pixmap(64, 64),
        ];

        // 1.25x / 2x scale -> target_px = 32
        let best = select_best_pixmap(&pixmaps, 32).expect("should find 32x32");
        assert_eq!((best.width, best.height), (32, 32));
    }

    #[test]
    fn select_best_pixmap_falls_back_to_largest_when_all_smaller() {
        let pixmaps = vec![make_pixmap(12, 12), make_pixmap(16, 16), make_pixmap(24, 24)];
        let best = select_best_pixmap(&pixmaps, 32).expect("should fall back to 24x24");
        assert_eq!((best.width, best.height), (24, 24));
    }

    #[test]
    fn select_best_pixmap_filters_invalid_zero_negative_and_truncated() {
        let pixmaps = vec![
            IconPixmap {
                width: 0,
                height: 32,
                pixels: vec![],
            },
            IconPixmap {
                width: -16,
                height: 16,
                pixels: vec![0; 1024],
            },
            IconPixmap {
                width: 32,
                height: 32,
                pixels: vec![0; 100], // truncated
            },
            IconPixmap {
                width: i32::MAX,
                height: i32::MAX,
                pixels: vec![0; 16], // overflow
            },
            make_pixmap(16, 16),
        ];

        let best = select_best_pixmap(&pixmaps, 32).expect("should pick valid 16x16");
        assert_eq!((best.width, best.height), (16, 16));
    }

    #[test]
    fn select_best_pixmap_returns_none_when_all_invalid() {
        let pixmaps = vec![IconPixmap {
            width: 16,
            height: 16,
            pixels: vec![0; 10],
        }];
        assert!(select_best_pixmap(&pixmaps, 16).is_none());
    }

    #[test]
    fn find_icon_in_theme_path_finds_root_and_hicolor_nested() {
        let tmp = std::env::temp_dir().join(format!(
            "inerium-bar-icon-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);

        let nested_dir = tmp.join("hicolor/32x32/apps");
        std::fs::create_dir_all(&nested_dir).expect("create nested dir");
        let nested_icon = nested_dir.join("my-app.png");
        std::fs::write(&nested_icon, b"png").expect("write nested icon");

        assert_eq!(
            find_icon_in_theme_path(&tmp, "my-app"),
            Some(nested_icon)
        );

        let root_icon = tmp.join("my-root-app.svg");
        std::fs::write(&root_icon, b"svg").expect("write root icon");
        assert_eq!(
            find_icon_in_theme_path(&tmp, "my-root-app"),
            Some(root_icon)
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
