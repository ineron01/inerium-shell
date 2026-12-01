use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use image::{imageops, GenericImageView, GrayImage, Luma};
use ort::session::Session;
use ort::value::Tensor;
use sha2::{Digest, Sha256};

use crate::collision::ReservedFile;

static SESSION: OnceLock<Mutex<Session>> = OnceLock::new();

const SILUETA_URL: &str =
    "https://github.com/danielgatis/rembg/releases/download/v0.0.0/silueta.onnx";
const SILUETA_SHA256: &str = "75da6c8d2f8096ec743d071951be73b4a8bc7b3e51d9a6625d63644f90ffeedb";

fn compute_sha256_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Не удалось открыть {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("Ошибка чтения {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), String> {
    let actual = compute_sha256_hex(path)?;
    if actual != expected_hex {
        return Err(format!(
            "Несовпадение SHA256 для {}: получено {actual}, ожидалось {expected_hex}",
            path.display()
        ));
    }
    Ok(())
}

fn find_existing_model_path() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("DOLPHIN_CONVERT_MODEL") {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }

    let primary = inerium_hw::sysfs::data_dir().join("inerium/models/silueta.onnx");
    if primary.is_file() {
        return Some(primary);
    }

    for dir in inerium_hw::asset_search_dirs("models") {
        let candidate = dir.join("silueta.onnx");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

/// Resolves or lazily downloads `silueta.onnx` with SHA256 verification.
fn get_model_path() -> Result<PathBuf, String> {
    if let Some(existing) = find_existing_model_path() {
        return Ok(existing);
    }

    let models_dir = inerium_hw::sysfs::data_dir().join("inerium/models");
    fs::create_dir_all(&models_dir)
        .map_err(|e| format!("Не удалось создать каталог моделей {}: {e}", models_dir.display()))?;

    let final_path = models_dir.join("silueta.onnx");
    let part_path = models_dir.join("silueta.onnx.part");
    let _ = fs::remove_file(&part_path);

    eprintln!("[dolphin-convert] Модель silueta.onnx не найдена. Загрузка (~43 МБ)...");
    let status = Command::new("curl")
        .args(["-fSL", "--retry", "2", "-o"])
        .arg(&part_path)
        .arg(SILUETA_URL)
        .status()
        .map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("Не удалось запустить curl для загрузки silueta.onnx: {e}")
        })?;

    if !status.success() {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "Ошибка загрузки silueta.onnx с {SILUETA_URL} (код выхода curl: {:?}). Вы можете скачать модель вручную в {} или указать DOLPHIN_CONVERT_MODEL.",
            status.code(),
            final_path.display()
        ));
    }

    if let Err(e) = verify_sha256_file(&part_path, SILUETA_SHA256) {
        let _ = fs::remove_file(&part_path);
        return Err(e);
    }

    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        format!("Не удалось сохранить модель в {}: {e}", final_path.display())
    })?;

    Ok(final_path)
}

/// Initializes and returns the global ONNX Runtime session lazily.
/// Only triggered when neural background removal is explicitly requested.
fn get_session() -> Result<&'static Mutex<Session>, String> {
    if let Some(session) = SESSION.get() {
        return Ok(session);
    }

    let model_path = get_model_path()?;
    let lib_path = if Path::new("/usr/lib/libonnxruntime.so").exists() {
        "/usr/lib/libonnxruntime.so"
    } else {
        "libonnxruntime.so"
    };

    let env = ort::init_from(lib_path)
        .map_err(|e| format!("Не удалось инициализировать ONNX Runtime из {}: {}", lib_path, e))?
        .build()
        .map_err(|e| format!("Ошибка создания окружения ONNX Runtime: {}", e))?;

    let session = Session::builder(&env)
        .map_err(|e| format!("Ошибка Session::builder: {}", e))?
        .with_intra_threads(4)
        .map_err(|e| format!("Ошибка with_intra_threads: {}", e))?
        .commit_from_file(&model_path)
        .map_err(|e| format!("Не удалось загрузить модель {:?}: {}", model_path, e))?;

    let _ = SESSION.set(Mutex::new(session));
    Ok(SESSION.get().unwrap())
}

/// Removes background from the input image using Silueta ONNX segmentation model.
/// Saves the result into a transparent RGBA PNG with safe atomic file reservation.
pub fn remove_background(
    input_path: &Path,
    parent_dir: &Path,
    stem: &str,
) -> Result<Vec<PathBuf>, String> {
    let output_stem = format!("{}_nobg", stem);
    let reserved = ReservedFile::new(parent_dir, &output_stem, "png")?;

    let img = image::open(input_path)
        .map_err(|e| format!("Не удалось открыть изображение {:?}: {}", input_path, e))?;

    let (orig_width, orig_height) = img.dimensions();
    let mut rgba_img = img.to_rgba8();

    // 1. Resize copy to 320x320 model input
    let resized = imageops::resize(&rgba_img, 320, 320, imageops::FilterType::Triangle);

    // 2. Preprocess: ImageNet mean/std normalization and NCHW layout
    let mut input_data = vec![0.0f32; 3 * 320 * 320];
    let channel_stride = 320 * 320;
    let mean = [0.485f32, 0.456f32, 0.406f32];
    let std = [0.229f32, 0.224f32, 0.225f32];

    for y in 0..320 {
        for x in 0..320 {
            let p = resized.get_pixel(x, y);
            let idx = (y * 320 + x) as usize;
            input_data[idx] = ((p[0] as f32 / 255.0) - mean[0]) / std[0];
            input_data[channel_stride + idx] = ((p[1] as f32 / 255.0) - mean[1]) / std[1];
            input_data[2 * channel_stride + idx] = ((p[2] as f32 / 255.0) - mean[2]) / std[2];
        }
    }

    // 3. Inference
    let tensor = Tensor::from_array(([1, 3, 320, 320], input_data))
        .map_err(|e| format!("Ошибка создания входного тензора ONNX: {}", e))?;

    let session_mutex = get_session()?;
    let mut session = session_mutex
        .lock()
        .map_err(|e| format!("Ошибка блокировки сессии ONNX: {}", e))?;

    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(|e| format!("Ошибка инференса модели: {}", e))?;

    let (_shape, mask_slice) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("Ошибка извлечения тензора маски: {}", e))?;

    // 4. Min-max normalization of output mask
    let mut min_val = f32::INFINITY;
    let mut max_val = f32::NEG_INFINITY;
    for &v in mask_slice {
        if v < min_val {
            min_val = v;
        }
        if v > max_val {
            max_val = v;
        }
    }
    let range = if (max_val - min_val).abs() > 1e-6 {
        max_val - min_val
    } else {
        1.0
    };

    let mut mask_320 = GrayImage::new(320, 320);
    for y in 0..320 {
        for x in 0..320 {
            let v = mask_slice[(y * 320 + x) as usize];
            let norm = ((v - min_val) / range * 255.0).clamp(0.0, 255.0) as u8;
            mask_320.put_pixel(x, y, Luma([norm]));
        }
    }

    // 5. Upscale mask back to original dimensions
    let mask_full = imageops::resize(
        &mask_320,
        orig_width,
        orig_height,
        imageops::FilterType::Triangle,
    );

    // 6. Apply mask into alpha channel
    for y in 0..orig_height {
        for x in 0..orig_width {
            let alpha = mask_full.get_pixel(x, y)[0];
            let p = rgba_img.get_pixel_mut(x, y);
            p[3] = ((p[3] as u16 * alpha as u16) / 255) as u8;
        }
    }

    // 7. Save output PNG
    rgba_img
        .save(&reserved.path)
        .map_err(|e| format!("Не удалось сохранить PNG файл {:?}: {}", reserved.path, e))?;

    let final_path = reserved.path.clone();
    reserved.commit();
    Ok(vec![final_path])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sha256_verification_and_model_path_lookup() {
        let base = std::env::temp_dir().join(format!("dolphin-model-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let models = base.join("inerium/models");
        fs::create_dir_all(&models).unwrap();

        let model_file = models.join("silueta.onnx");
        fs::write(&model_file, b"hello-onnx").unwrap();

        let expected = compute_sha256_hex(&model_file).unwrap();
        assert!(verify_sha256_file(&model_file, &expected).is_ok());
        assert!(verify_sha256_file(&model_file, SILUETA_SHA256).is_err());

        let old_xdg = std::env::var_os("XDG_DATA_HOME");
        unsafe { std::env::set_var("XDG_DATA_HOME", &base) };
        let found = find_existing_model_path();
        match old_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_DATA_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_DATA_HOME") },
        }
        assert_eq!(found.as_deref(), Some(model_file.as_path()));

        let _ = fs::remove_dir_all(&base);
    }
}
