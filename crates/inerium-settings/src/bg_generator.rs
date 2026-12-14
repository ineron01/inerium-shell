#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::fs;
use std::path::{Path, PathBuf};

use image::{ImageBuffer, Rgb};
use inerium_tools::desktop::wallpaper::{custom_bg_cache_dir, inerium_wallpapers_dir};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BgMode {
    Solid,
    Gradient,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientDirection {
    Vertical,   // Top to bottom
    Horizontal, // Left to right
    Diagonal,   // Top-left to bottom-right
    Radial,     // Center to edges
}

impl GradientDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "v",
            Self::Horizontal => "h",
            Self::Diagonal => "d",
            Self::Radial => "r",
        }
    }
}

pub const MIN_STOPS: usize = 2;
pub const MAX_STOPS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    pub pos: f32, // 0.0..=1.0
    pub color: (u8, u8, u8),
}

#[derive(Clone, Debug)]
pub struct BackgroundSpec {
    pub mode: BgMode,
    pub solid_color: (u8, u8, u8),
    pub stops: Vec<GradientStop>,
    pub direction: GradientDirection,
}

const DEFAULT_STOP_START: (u8, u8, u8) = (0x1f, 0x1f, 0x28);
const DEFAULT_STOP_END: (u8, u8, u8) = (0x2a, 0x2a, 0x37);

pub fn normalized_stops(stops: &[GradientStop]) -> Vec<GradientStop> {
    if stops.is_empty() {
        return vec![
            GradientStop {
                pos: 0.0,
                color: DEFAULT_STOP_START,
            },
            GradientStop {
                pos: 1.0,
                color: DEFAULT_STOP_END,
            },
        ];
    }

    let mut out: Vec<GradientStop> = stops
        .iter()
        .map(|s| GradientStop {
            pos: if s.pos.is_finite() {
                s.pos.clamp(0.0, 1.0)
            } else {
                0.0
            },
            color: s.color,
        })
        .collect();

    out.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    out.truncate(MAX_STOPS);

    if out.len() == 1
        && let Some(only) = out.first().copied()
    {
        return vec![
            GradientStop {
                pos: 0.0,
                color: only.color,
            },
            GradientStop {
                pos: 1.0,
                color: only.color,
            },
        ];
    }

    out
}

pub fn sample_gradient(sorted_stops: &[GradientStop], t: f32) -> (f32, f32, f32) {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let Some(first) = sorted_stops.first() else {
        return (
            f32::from(DEFAULT_STOP_START.0),
            f32::from(DEFAULT_STOP_START.1),
            f32::from(DEFAULT_STOP_START.2),
        );
    };

    if t <= first.pos {
        return (
            f32::from(first.color.0),
            f32::from(first.color.1),
            f32::from(first.color.2),
        );
    }

    if let Some(last) = sorted_stops.last()
        && t >= last.pos
    {
        return (
            f32::from(last.color.0),
            f32::from(last.color.1),
            f32::from(last.color.2),
        );
    }

    for pair in sorted_stops.windows(2) {
        if let (Some(a), Some(b)) = (pair.first(), pair.get(1))
            && t <= b.pos
        {
            let span = b.pos - a.pos;
            let local_t = if span <= 1e-6 {
                0.0
            } else {
                ((t - a.pos) / span).clamp(0.0, 1.0)
            };
            let ar = f32::from(a.color.0);
            let ag = f32::from(a.color.1);
            let ab = f32::from(a.color.2);
            let br = f32::from(b.color.0);
            let bg = f32::from(b.color.1);
            let bb = f32::from(b.color.2);
            return (
                ar + (br - ar) * local_t,
                ag + (bg - ag) * local_t,
                ab + (bb - ab) * local_t,
            );
        }
    }

    (
        f32::from(first.color.0),
        f32::from(first.color.1),
        f32::from(first.color.2),
    )
}

pub fn suggest_new_stop_pos(stops: &[GradientStop]) -> f32 {
    if stops.is_empty() {
        return 0.5;
    }

    let sorted = normalized_stops(stops);
    let mut best_gap = -1.0f32;
    let mut best_mid = 0.5f32;

    for pair in sorted.windows(2) {
        if let (Some(a), Some(b)) = (pair.first(), pair.get(1)) {
            let gap = b.pos - a.pos;
            if gap > best_gap {
                best_gap = gap;
                best_mid = (a.pos + b.pos) * 0.5;
            }
        }
    }

    if let Some(first) = sorted.first() {
        let gap = first.pos;
        if gap > best_gap {
            best_gap = gap;
            best_mid = first.pos * 0.5;
        }
    }

    if let Some(last) = sorted.last() {
        let gap = 1.0 - last.pos;
        if gap > best_gap {
            best_mid = (last.pos + 1.0) * 0.5;
        }
    }

    best_mid.clamp(0.0, 1.0)
}

const BAYER4: [[f32; 4]; 4] = [
    [0.0 / 16.0, 8.0 / 16.0, 2.0 / 16.0, 10.0 / 16.0],
    [12.0 / 16.0, 4.0 / 16.0, 14.0 / 16.0, 6.0 / 16.0],
    [3.0 / 16.0, 11.0 / 16.0, 1.0 / 16.0, 9.0 / 16.0],
    [15.0 / 16.0, 7.0 / 16.0, 13.0 / 16.0, 5.0 / 16.0],
];

impl BackgroundSpec {
    pub fn filename(&self) -> String {
        match self.mode {
            BgMode::Solid => {
                format!(
                    "solid_{:02x}{:02x}{:02x}.png",
                    self.solid_color.0, self.solid_color.1, self.solid_color.2
                )
            }
            BgMode::Gradient => {
                let sorted = normalized_stops(&self.stops);
                if sorted.len() == 2
                    && let (Some(s0), Some(s1)) = (sorted.first(), sorted.get(1))
                    && (s0.pos - 0.0).abs() < 0.005
                    && (s1.pos - 1.0).abs() < 0.005
                {
                    return format!(
                        "gradient_{}_{:02x}{:02x}{:02x}_{:02x}{:02x}{:02x}.png",
                        self.direction.as_str(),
                        s0.color.0,
                        s0.color.1,
                        s0.color.2,
                        s1.color.0,
                        s1.color.1,
                        s1.color.2
                    );
                }
                let stops_part: Vec<String> = sorted
                    .iter()
                    .map(|stop| {
                        let p = (stop.pos * 100.0).round() as u32;
                        format!(
                            "{p:03}_{:02x}{:02x}{:02x}",
                            stop.color.0, stop.color.1, stop.color.2
                        )
                    })
                    .collect();
                format!(
                    "gradient_{}_{}.png",
                    self.direction.as_str(),
                    stops_part.join("_")
                )
            }
        }
    }

    pub fn generate_in_cache(&self) -> Result<PathBuf, String> {
        self.generate_and_save(&custom_bg_cache_dir())
    }

    pub fn generate_in_wallpapers(&self) -> Result<PathBuf, String> {
        self.generate_and_save(&inerium_wallpapers_dir())
    }

    pub fn generate_and_save(&self, target_dir: &Path) -> Result<PathBuf, String> {
        fs::create_dir_all(target_dir)
            .map_err(|e| format!("Failed to create directory {}: {e}", target_dir.display()))?;
        let filename = self.filename();
        let target_path = target_dir.join(&filename);

        if target_path.exists() {
            return Ok(target_path);
        }

        let width = 1920u32;
        let height = 1080u32;

        let mut img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::new(width, height);

        match self.mode {
            BgMode::Solid => {
                let pixel = Rgb([self.solid_color.0, self.solid_color.1, self.solid_color.2]);
                for p in img.pixels_mut() {
                    *p = pixel;
                }
            }
            BgMode::Gradient => {
                let sorted = normalized_stops(&self.stops);
                let w_max = (width - 1) as f32;
                let h_max = (height - 1) as f32;
                let diag_denom = w_max * w_max + h_max * h_max;

                let cx = (width as f32) / 2.0;
                let cy = (height as f32) / 2.0;
                let max_r = (cx * cx + cy * cy).sqrt();

                for y in 0..height {
                    let y_f = y as f32;
                    let y_norm = y_f / h_max;
                    let bayer_row = BAYER4.get((y % 4) as usize).copied().unwrap_or([0.0; 4]);

                    for x in 0..width {
                        let x_f = x as f32;
                        let x_norm = x_f / w_max;

                        let t = match self.direction {
                            GradientDirection::Vertical => y_norm,
                            GradientDirection::Horizontal => x_norm,
                            GradientDirection::Diagonal => {
                                ((x_f * w_max + y_f * h_max) / diag_denom).clamp(0.0, 1.0)
                            }
                            GradientDirection::Radial => {
                                let dx = x_f - cx;
                                let dy = y_f - cy;
                                ((dx * dx + dy * dy).sqrt() / max_r).clamp(0.0, 1.0)
                            }
                        };

                        let bayer = bayer_row.get((x % 4) as usize).copied().unwrap_or(0.0);
                        let dither = (bayer - 0.5) * 1.5;

                        let (rf, gf, bf) = sample_gradient(&sorted, t);
                        let r = (rf + dither).clamp(0.0, 255.0) as u8;
                        let g = (gf + dither).clamp(0.0, 255.0) as u8;
                        let b = (bf + dither).clamp(0.0, 255.0) as u8;

                        img.put_pixel(x, y, Rgb([r, g, b]));
                    }
                }
            }
        }

        static BG_TMP_COUNTER: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = BG_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = target_path.with_file_name(format!(".bg.tmp.{pid}.{nanos}.{seq}.png"));

        if let Err(e) = img.save(&tmp_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to save background image: {e}"));
        }
        if let Err(e) = fs::rename(&tmp_path, &target_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to finalize background image: {e}"));
        }

        Ok(target_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_solid_generation() {
        let temp_dir =
            std::env::temp_dir().join(format!("inerium_bg_test_solid_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        let spec = BackgroundSpec {
            mode: BgMode::Solid,
            solid_color: (0x18, 0x16, 0x16),
            stops: Vec::new(),
            direction: GradientDirection::Vertical,
        };
        let path = spec
            .generate_and_save(&temp_dir)
            .expect("solid PNG generation should succeed");
        assert!(path.exists());
        assert_eq!(spec.filename(), "solid_181616.png");
        let dims =
            image::image_dimensions(&path).expect("generated PNG should have valid dimensions");
        assert_eq!(dims, (1920, 1080));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_gradient_generation() {
        let temp_dir =
            std::env::temp_dir().join(format!("inerium_bg_test_grad_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        let spec = BackgroundSpec {
            mode: BgMode::Gradient,
            solid_color: (0, 0, 0),
            stops: vec![
                GradientStop {
                    pos: 0.0,
                    color: (0x10, 0x10, 0x12),
                },
                GradientStop {
                    pos: 1.0,
                    color: (0x28, 0x28, 0x30),
                },
            ],
            direction: GradientDirection::Diagonal,
        };
        let path = spec
            .generate_and_save(&temp_dir)
            .expect("gradient PNG generation should succeed");
        assert!(path.exists());
        assert_eq!(spec.filename(), "gradient_d_101012_282830.png");
        let dims =
            image::image_dimensions(&path).expect("generated PNG should have valid dimensions");
        assert_eq!(dims, (1920, 1080));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_normalized_stops() {
        let empty = normalized_stops(&[]);
        assert_eq!(empty.len(), 2);
        assert_eq!(empty[0].pos, 0.0);
        assert_eq!(empty[1].pos, 1.0);

        let single = normalized_stops(&[GradientStop {
            pos: 0.42,
            color: (10, 20, 30),
        }]);
        assert_eq!(single.len(), 2);
        assert_eq!(single[0], GradientStop { pos: 0.0, color: (10, 20, 30) });
        assert_eq!(single[1], GradientStop { pos: 1.0, color: (10, 20, 30) });

        let raw = vec![
            GradientStop { pos: 1.5, color: (1, 1, 1) },
            GradientStop { pos: f32::NAN, color: (2, 2, 2) },
            GradientStop { pos: -0.3, color: (3, 3, 3) },
            GradientStop { pos: 0.5, color: (4, 4, 4) },
            GradientStop { pos: 0.2, color: (5, 5, 5) },
            GradientStop { pos: 0.8, color: (6, 6, 6) },
            GradientStop { pos: 0.9, color: (7, 7, 7) },
        ];
        let norm = normalized_stops(&raw);
        assert_eq!(norm.len(), MAX_STOPS);
        assert_eq!(norm[0].pos, 0.0);
        assert_eq!(norm[1].pos, 0.0);
        assert_eq!(norm[2].pos, 0.2);
        assert_eq!(norm[3].pos, 0.5);
        assert_eq!(norm[4].pos, 0.8);
        assert_eq!(norm[5].pos, 0.9);
    }

    #[test]
    fn test_sample_gradient() {
        let stops = vec![
            GradientStop { pos: 0.0, color: (0, 0, 0) },
            GradientStop { pos: 0.5, color: (100, 200, 50) },
            GradientStop { pos: 1.0, color: (200, 100, 150) },
        ];
        assert_eq!(sample_gradient(&stops, -0.5), (0.0, 0.0, 0.0));
        assert_eq!(sample_gradient(&stops, 0.0), (0.0, 0.0, 0.0));
        assert_eq!(sample_gradient(&stops, 0.25), (50.0, 100.0, 25.0));
        assert_eq!(sample_gradient(&stops, 0.5), (100.0, 200.0, 50.0));
        assert_eq!(sample_gradient(&stops, 0.75), (150.0, 150.0, 100.0));
        assert_eq!(sample_gradient(&stops, 1.5), (200.0, 100.0, 150.0));

        // Coincident stops should not produce NaN
        let coincident = vec![
            GradientStop { pos: 0.0, color: (0, 0, 0) },
            GradientStop { pos: 0.5, color: (10, 20, 30) },
            GradientStop { pos: 0.5, color: (40, 50, 60) },
            GradientStop { pos: 1.0, color: (100, 100, 100) },
        ];
        let sampled = sample_gradient(&coincident, 0.5);
        assert!(sampled.0.is_finite() && sampled.1.is_finite() && sampled.2.is_finite());
    }

    #[test]
    fn test_suggest_new_stop_pos() {
        assert!((suggest_new_stop_pos(&[]) - 0.5).abs() < 1e-5);

        let two = vec![
            GradientStop { pos: 0.0, color: (0, 0, 0) },
            GradientStop { pos: 1.0, color: (255, 255, 255) },
        ];
        assert!((suggest_new_stop_pos(&two) - 0.5).abs() < 1e-5);

        let skewed = vec![
            GradientStop { pos: 0.0, color: (0, 0, 0) },
            GradientStop { pos: 0.2, color: (128, 128, 128) },
            GradientStop { pos: 1.0, color: (255, 255, 255) },
        ];
        assert!((suggest_new_stop_pos(&skewed) - 0.6).abs() < 1e-5);

        let inner = vec![
            GradientStop { pos: 0.4, color: (0, 0, 0) },
            GradientStop { pos: 0.6, color: (255, 255, 255) },
        ];
        let suggested = suggest_new_stop_pos(&inner);
        assert!((suggested - 0.2).abs() < 1e-5 || (suggested - 0.8).abs() < 1e-5);
    }

    #[test]
    fn test_three_stop_gradient_generation() {
        let temp_dir =
            std::env::temp_dir().join(format!("inerium_bg_test_3stop_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        let spec = BackgroundSpec {
            mode: BgMode::Gradient,
            solid_color: (0, 0, 0),
            stops: vec![
                GradientStop { pos: 0.0, color: (0x10, 0x20, 0x30) },
                GradientStop { pos: 0.5, color: (0x80, 0x40, 0x90) },
                GradientStop { pos: 1.0, color: (0x20, 0xd0, 0xc0) },
            ],
            direction: GradientDirection::Horizontal,
        };
        assert_eq!(
            spec.filename(),
            "gradient_h_000_102030_050_804090_100_20d0c0.png"
        );
        let path = spec
            .generate_and_save(&temp_dir)
            .expect("3-stop gradient PNG generation should succeed");
        assert!(path.exists());
        let img = image::open(&path)
            .expect("generated PNG should open")
            .to_rgb8();
        assert_eq!(img.dimensions(), (1920, 1080));
        let left = img.get_pixel(0, 540).0;
        let mid = img.get_pixel(960, 540).0;
        let right = img.get_pixel(1919, 540).0;
        assert_ne!(left, mid);
        assert_ne!(mid, right);
        assert_ne!(left, right);
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
